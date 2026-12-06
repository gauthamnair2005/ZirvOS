//! Native Pure-Rust **Microsoft exFAT** Filesystem Driver & Formatter
//! (`#![no_std]`, zero external crates).
//!
//! Enables ZirvOS to natively format, mount, read, write, create directories, and delete
//! files on cross-platform **exFAT** storage drives (shared seamlessly with Windows, Linux,
//! and macOS) under `/mnt/<drive>`!
//!
//! Spec compliance:
//! - Main Boot Region (LBA 0..11) + Backup Boot Region (LBA 12..23)
//! - Spec-exact rolling 32-bit Boot Checksum (LBA 11 & LBA 23) skipping offsets 106, 107, 112
//! - Allocation Bitmap (`0x81`), Up-Case Table (`0x82` with rolling checksum), Volume Label (`0x83`)
//! - File Directory Entry (`0x85`), Stream Extension (`0xC0`), UTF-16LE File Name (`0xC1`)
//!   with exact 16-bit Entry Set Checksum and UTF-16 NameHash!

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use super::checksum::sha256;
use super::volume::copy_fixed;
use crate::drivers::storage::{self, SECTOR_SIZE};
use crate::sched;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::FsEntryRecord;

pub const EXFAT_OEM_NAME: &[u8; 8] = b"EXFAT   ";

const ENTRY_EOD: u8 = 0x00;
const ENTRY_ALLOC_BITMAP: u8 = 0x81;
const ENTRY_UPCASE_TABLE: u8 = 0x82;
const ENTRY_VOLUME_LABEL: u8 = 0x83;
const ENTRY_FILE: u8 = 0x85;
const ENTRY_STREAM_EXT: u8 = 0xC0;
const ENTRY_FILE_NAME: u8 = 0xC1;

const ATTR_DIRECTORY: u16 = 0x0010;
const ATTR_ARCHIVE: u16 = 0x0020;

const FAT_EOC: u32 = 0xFFFF_FFFF;
const MAX_EXFAT_FILE_BYTES: usize = 256 * 1024;

#[inline]
fn r_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

#[inline]
fn r_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

#[inline]
fn r_u64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

/// Microsoft exFAT Boot Region rolling checksum over sectors 0..11 (bytes 0..5632),
/// skipping VolumeFlags (106..=107) and PercentInUse (112).
pub fn exfat_boot_checksum(sectors_0_to_10: &[u8]) -> u32 {
    let mut sum = 0u32;
    for (idx, &byte) in sectors_0_to_10.iter().enumerate() {
        if idx == 106 || idx == 107 || idx == 112 {
            continue;
        }
        sum = sum.rotate_right(1).wrapping_add(byte as u32);
    }
    sum
}

/// Microsoft exFAT Up-Case Table rolling 32-bit checksum.
fn exfat_table_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    for &byte in data {
        sum = sum.rotate_right(1).wrapping_add(byte as u32);
    }
    sum
}

/// Microsoft exFAT 16-bit File Name Hash over uppercased UTF-16LE characters.
fn exfat_name_hash(name: &str) -> u16 {
    let mut hash = 0u16;
    for b in name.bytes() {
        let up = b.to_ascii_uppercase() as u16;
        let lo = (up & 0xFF) as u8;
        let hi = (up >> 8) as u8;
        hash = hash.rotate_right(1).wrapping_add(lo as u16);
        hash = hash.rotate_right(1).wrapping_add(hi as u16);
    }
    hash
}

/// Microsoft exFAT 16-bit Directory Entry Set Checksum over `0x85 + 0xC0 + 0xC1...`
/// (skipping bytes 2 and 3 of the primary `0x85` entry).
fn exfat_entry_set_checksum(entries: &[[u8; 32]]) -> u16 {
    let mut sum = 0u16;
    for (ei, ent) in entries.iter().enumerate() {
        for (bi, &byte) in ent.iter().enumerate() {
            if ei == 0 && (bi == 2 || bi == 3) {
                continue;
            }
            sum = sum.rotate_right(1).wrapping_add(byte as u16);
        }
    }
    sum
}

/// Build standard ASCII Up-Case Table (128 UTF-16LE entries = 256 bytes).
fn build_upcase_table() -> [u8; 256] {
    let mut tbl = [0u8; 256];
    for i in 0..128usize {
        let ch = if (b'a'..=b'z').contains(&(i as u8)) {
            (i as u8 - 32) as u16
        } else {
            i as u16
        };
        tbl[i * 2..i * 2 + 2].copy_from_slice(&ch.to_le_bytes());
    }
    tbl
}

/// Format a block device (or partition slice starting at `base_lba`) as a spec-compliant
/// **Microsoft exFAT** filesystem! Returns total usable clusters.
pub fn format_exfat(
    disk_idx: usize,
    base_lba: u64,
    sector_count: u64,
    label: &str,
) -> KResult<u64> {
    if sector_count < 256 {
        return Err(Status::OutOfMemory);
    }
    storage::set_disk_writable(disk_idx, true)?;

    // Cluster size = 4 KiB (8 sectors, SectorsPerClusterShift = 3)
    let spc_shift: u8 = 3;
    let spc: u64 = 1u64 << spc_shift;
    let fat_offset: u32 = 24;

    // Calculate FAT size & cluster heap offset cleanly
    let est_clusters = sector_count.saturating_sub(64) / spc;
    let fat_bytes = (est_clusters + 2) * 4;
    let fat_length: u32 = ((fat_bytes + 511) / 512).max(8) as u32;
    let cluster_heap_offset: u32 = (((fat_offset + fat_length + 7) / 8) * 8).max(32);
    let data_sectors = sector_count.saturating_sub(cluster_heap_offset as u64);
    let cluster_count: u32 = (data_sectors / spc).min(u32::MAX as u64) as u32;
    if cluster_count < 8 {
        return Err(Status::OutOfMemory);
    }

    let bitmap_bytes = ((cluster_count as u64) + 7) / 8;
    let bitmap_clusters = ((bitmap_bytes + (spc * 512) - 1) / (spc * 512)).max(1) as u32;
    let bitmap_first_cluster: u32 = 2;
    let upcase_first_cluster: u32 = bitmap_first_cluster + bitmap_clusters;
    let root_first_cluster: u32 = upcase_first_cluster + 1;

    if root_first_cluster + 1 >= cluster_count + 2 {
        return Err(Status::OutOfMemory);
    }

    let vol_serial = (sched::monotonic_ns() as u32) ^ 0x4558_4654;

    // 1. Construct Main Boot Region (11 sectors 0..10 + Checksum sector 11)
    let mut boot_region = vec![0u8; 11 * SECTOR_SIZE];
    {
        let vbr = &mut boot_region[0..SECTOR_SIZE];
        vbr[0..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
        vbr[3..11].copy_from_slice(EXFAT_OEM_NAME);
        // Bytes 11..64 MUST be zero per exFAT spec
        vbr[64..72].copy_from_slice(&base_lba.to_le_bytes()); // PartitionOffset
        vbr[72..80].copy_from_slice(&sector_count.to_le_bytes()); // VolumeLength
        vbr[80..84].copy_from_slice(&fat_offset.to_le_bytes());
        vbr[84..88].copy_from_slice(&fat_length.to_le_bytes());
        vbr[88..92].copy_from_slice(&cluster_heap_offset.to_le_bytes());
        vbr[92..96].copy_from_slice(&cluster_count.to_le_bytes());
        vbr[96..100].copy_from_slice(&root_first_cluster.to_le_bytes());
        vbr[100..104].copy_from_slice(&vol_serial.to_le_bytes());
        vbr[104..106].copy_from_slice(&0x0100u16.to_le_bytes()); // FileSystemRevision 1.00
        vbr[106..108].copy_from_slice(&0u16.to_le_bytes()); // VolumeFlags
        vbr[108] = 9; // BytesPerSectorShift = 9 (512 bytes)
        vbr[109] = spc_shift; // SectorsPerClusterShift = 3 (4096 bytes)
        vbr[110] = 1; // NumberOfFats = 1
        vbr[111] = 0x80; // DriveSelect
        vbr[112] = 0; // PercentInUse
        vbr[510] = 0x55;
        vbr[511] = 0xAA;
    }
    // Extended Boot Sectors 1..=8 require 0x00 0x00 0x55 0xAA at bytes 508..512
    for ext_sec in 1..=8usize {
        let off = ext_sec * SECTOR_SIZE;
        boot_region[off + 510] = 0x55;
        boot_region[off + 511] = 0xAA;
    }
    // Sector 9 (OEM parameters) and Sector 10 (Reserved) stay zeroed

    let csum = exfat_boot_checksum(&boot_region);
    let mut csum_sec = [0u8; SECTOR_SIZE];
    for i in 0..(SECTOR_SIZE / 4) {
        csum_sec[i * 4..i * 4 + 4].copy_from_slice(&csum.to_le_bytes());
    }

    // Write Main Boot Region (LBA 0..11) and Backup Boot Region (LBA 12..23)
    let mut sec_buf = [0u8; SECTOR_SIZE];
    for s in 0..11usize {
        sec_buf.copy_from_slice(&boot_region[s * SECTOR_SIZE..(s + 1) * SECTOR_SIZE]);
        storage::write_sector(disk_idx, base_lba + s as u64, &sec_buf)?;
        storage::write_sector(disk_idx, base_lba + 12 + s as u64, &sec_buf)?;
    }
    storage::write_sector(disk_idx, base_lba + 11, &csum_sec)?;
    storage::write_sector(disk_idx, base_lba + 23, &csum_sec)?;

    // 2. Initialize FAT at base_lba + fat_offset
    let zero_sec = [0u8; SECTOR_SIZE];
    let clear_fat_secs = (fat_length as u64).min(64);
    for s in 0..clear_fat_secs {
        storage::write_sector(disk_idx, base_lba + (fat_offset as u64) + s, &zero_sec)?;
    }
    let mut fat0 = [0u8; SECTOR_SIZE];
    fat0[0..4].copy_from_slice(&0xFFFF_FFF8u32.to_le_bytes()); // Media entry 0
    fat0[4..8].copy_from_slice(&FAT_EOC.to_le_bytes()); // Reserved entry 1
    // Allocation bitmap cluster chain
    for c in 0..bitmap_clusters {
        let cid = (bitmap_first_cluster + c) as usize;
        if cid * 4 + 4 <= SECTOR_SIZE {
            let next_val = if c + 1 < bitmap_clusters {
                bitmap_first_cluster + c + 1
            } else {
                FAT_EOC
            };
            fat0[cid * 4..cid * 4 + 4].copy_from_slice(&next_val.to_le_bytes());
        }
    }
    // Up-Case Table cluster & Root Directory cluster
    let uc = upcase_first_cluster as usize;
    let rc = root_first_cluster as usize;
    if uc * 4 + 4 <= SECTOR_SIZE {
        fat0[uc * 4..uc * 4 + 4].copy_from_slice(&FAT_EOC.to_le_bytes());
    }
    if rc * 4 + 4 <= SECTOR_SIZE {
        fat0[rc * 4..rc * 4 + 4].copy_from_slice(&FAT_EOC.to_le_bytes());
    }
    storage::write_sector(disk_idx, base_lba + (fat_offset as u64), &fat0)?;

    let cluster_lba = |cluster: u32| -> u64 {
        base_lba + (cluster_heap_offset as u64) + ((cluster as u64).saturating_sub(2)) * spc
    };

    // 3. Write Allocation Bitmap cluster(s): mark bitmap, upcase, and root clusters allocated
    let total_used_clusters = (root_first_cluster - 2) + 1;
    let mut bmp_sec = [0u8; SECTOR_SIZE];
    for c in 0..total_used_clusters {
        let byte_i = (c / 8) as usize;
        let bit_i = (c % 8) as u8;
        if byte_i < SECTOR_SIZE {
            bmp_sec[byte_i] |= 1 << bit_i;
        }
    }
    for c in 0..bitmap_clusters {
        let lba0 = cluster_lba(bitmap_first_cluster + c);
        for s in 0..spc {
            storage::write_sector(
                disk_idx,
                lba0 + s,
                if c == 0 && s == 0 { &bmp_sec } else { &zero_sec },
            )?;
        }
    }

    // 4. Write Up-Case Table cluster
    let upcase_tbl = build_upcase_table();
    let upcase_csum = exfat_table_checksum(&upcase_tbl);
    let mut up_sec = [0u8; SECTOR_SIZE];
    up_sec[..upcase_tbl.len()].copy_from_slice(&upcase_tbl);
    let up_lba = cluster_lba(upcase_first_cluster);
    for s in 0..spc {
        storage::write_sector(
            disk_idx,
            up_lba + s,
            if s == 0 { &up_sec } else { &zero_sec },
        )?;
    }

    // 5. Write Root Directory cluster: Volume Label (0x83) + Alloc Bitmap (0x81) + Up-Case (0x82)
    let mut root_sec = [0u8; SECTOR_SIZE];
    let lbl_clean = if label.trim().is_empty() {
        "ZIRVOS_EXFAT"
    } else {
        label.trim()
    };
    let lbl_chars: Vec<u16> = lbl_clean.bytes().take(11).map(|b| b as u16).collect();
    // Entry 0: Volume Label (0x83)
    root_sec[0] = ENTRY_VOLUME_LABEL;
    root_sec[1] = lbl_chars.len() as u8;
    for (i, &ch) in lbl_chars.iter().enumerate() {
        root_sec[2 + i * 2..4 + i * 2].copy_from_slice(&ch.to_le_bytes());
    }
    // Entry 1: Allocation Bitmap (0x81)
    let e1 = &mut root_sec[32..64];
    e1[0] = ENTRY_ALLOC_BITMAP;
    e1[1] = 0; // First Allocation Bitmap
    e1[20..24].copy_from_slice(&bitmap_first_cluster.to_le_bytes());
    e1[24..32].copy_from_slice(&bitmap_bytes.to_le_bytes());

    // Entry 2: Up-Case Table (0x82)
    let e2 = &mut root_sec[64..96];
    e2[0] = ENTRY_UPCASE_TABLE;
    e2[4..8].copy_from_slice(&upcase_csum.to_le_bytes());
    e2[20..24].copy_from_slice(&upcase_first_cluster.to_le_bytes());
    e2[24..32].copy_from_slice(&(upcase_tbl.len() as u64).to_le_bytes());

    let root_lba = cluster_lba(root_first_cluster);
    for s in 0..spc {
        storage::write_sector(
            disk_idx,
            root_lba + s,
            if s == 0 { &root_sec } else { &zero_sec },
        )?;
    }

    // Also clear any leftover ZirvFS uberblock at the end of disk if base_lba == 0
    if base_lba == 0 {
        let capped_blocks = (sector_count / 8).min(16384);
        if capped_blocks >= 16 {
            let tail_lba = (capped_blocks - 2) * 8;
            for s in 0..16u64 {
                if tail_lba + s < sector_count {
                    let _ = storage::write_sector(disk_idx, tail_lba + s, &zero_sec);
                }
            }
        }
    }

    storage::flush_disk(disk_idx)?;
    Ok(cluster_count as u64)
}

#[derive(Debug, Clone)]
struct ExFatDirEntryInfo {
    name: String,
    is_dir: bool,
    first_cluster: u32,
    size_bytes: u64,
    no_fat_chain: bool,
    /// Cluster & slot index of the primary `0x85` entry inside its parent directory.
    dir_cluster: u32,
    entry_slot: usize,
    secondary_count: usize,
}

/// Mounted native **exFAT** volume backed directly by a ZirvOS block device (whole disk or GPT partition).
pub struct ExFatVolume {
    pub disk_idx: usize,
    pub disk_name: String,
    pub base_lba: u64,
    pub label: String,
    pub read_only: bool,
    fat_offset: u64,
    cluster_heap_offset: u64,
    cluster_count: u32,
    sectors_per_cluster: u64,
    cluster_bytes: usize,
    root_cluster: u32,
    bitmap_cluster: u32,
    bitmap_bytes: usize,
}

impl ExFatVolume {
    /// Probe & mount an existing exFAT volume at `(disk_idx, base_lba)`.
    pub fn mount(disk_idx: usize, disk_name: String, base_lba: u64, read_only: bool) -> KResult<Self> {
        let mut boot_region = vec![0u8; 11 * SECTOR_SIZE];
        let mut sec = [0u8; SECTOR_SIZE];
        for s in 0..11usize {
            storage::read_sector(disk_idx, base_lba + s as u64, &mut sec)?;
            boot_region[s * SECTOR_SIZE..(s + 1) * SECTOR_SIZE].copy_from_slice(&sec);
        }
        if &boot_region[3..11] != EXFAT_OEM_NAME {
            return Err(Status::NotFound);
        }
        if boot_region[510] != 0x55 || boot_region[511] != 0xAA {
            return Err(Status::IntegrityError);
        }
        let mut csum_sec = [0u8; SECTOR_SIZE];
        storage::read_sector(disk_idx, base_lba + 11, &mut csum_sec)?;
        let expected_csum = r_u32(&csum_sec, 0);
        if exfat_boot_checksum(&boot_region) != expected_csum {
            return Err(Status::IntegrityError);
        }

        let bps_shift = boot_region[108];
        let spc_shift = boot_region[109];
        if bps_shift != 9 || spc_shift > 10 {
            return Err(Status::NotSupported);
        }
        let sectors_per_cluster = 1u64 << spc_shift;
        let cluster_bytes = (sectors_per_cluster as usize) * SECTOR_SIZE;
        let fat_offset = r_u32(&boot_region, 80) as u64;
        let cluster_heap_offset = r_u32(&boot_region, 88) as u64;
        let cluster_count = r_u32(&boot_region, 92);
        let root_cluster = r_u32(&boot_region, 96);
        if cluster_count < 4 || root_cluster < 2 {
            return Err(Status::IntegrityError);
        }

        let mut vol = Self {
            disk_idx,
            disk_name,
            base_lba,
            label: String::from("exFAT-Vol"),
            read_only,
            fat_offset,
            cluster_heap_offset,
            cluster_count,
            sectors_per_cluster,
            cluster_bytes,
            root_cluster,
            bitmap_cluster: 2,
            bitmap_bytes: ((cluster_count as usize) + 7) / 8,
        };

        // Parse system metadata entries (0x81 Allocation Bitmap, 0x83 Volume Label) from root directory
        let root_data = vol.read_cluster_chain(root_cluster, false, cluster_bytes * 4)?;
        for chunk in root_data.chunks_exact(32) {
            match chunk[0] {
                ENTRY_EOD => break,
                ENTRY_VOLUME_LABEL => {
                    let count = (chunk[1] as usize).min(11);
                    let mut s = String::new();
                    for i in 0..count {
                        let ch = r_u16(chunk, 2 + i * 2);
                        if ch > 0 && ch < 128 {
                            s.push(ch as u8 as char);
                        }
                    }
                    if !s.is_empty() {
                        vol.label = s;
                    }
                }
                ENTRY_ALLOC_BITMAP => {
                    if (chunk[1] & 1) == 0 {
                        let fc = r_u32(chunk, 20);
                        let len = r_u64(chunk, 24) as usize;
                        if fc >= 2 && len > 0 {
                            vol.bitmap_cluster = fc;
                            vol.bitmap_bytes = len.min(vol.cluster_bytes * 16);
                        }
                    }
                }
                _ => {}
            }
        }

        if !read_only {
            let _ = storage::set_disk_writable(disk_idx, true);
        }
        Ok(vol)
    }

    pub fn total_bytes(&self) -> u64 {
        (self.cluster_count as u64) * (self.cluster_bytes as u64)
    }

    pub fn used_bytes(&self) -> u64 {
        let Ok(bmp) = self.read_cluster_chain(self.bitmap_cluster, false, self.bitmap_bytes) else {
            return 0;
        };
        let mut used_clusters = 0u64;
        for c in 0..(self.cluster_count as usize) {
            let bi = c / 8;
            let bit = c % 8;
            if bi < bmp.len() && (bmp[bi] & (1 << bit)) != 0 {
                used_clusters += 1;
            }
        }
        used_clusters * (self.cluster_bytes as u64)
    }

    fn cluster_lba(&self, cluster: u32) -> KResult<u64> {
        if cluster < 2 || cluster >= self.cluster_count + 2 {
            return Err(Status::OutOfRange);
        }
        Ok(self.base_lba + self.cluster_heap_offset + ((cluster - 2) as u64) * self.sectors_per_cluster)
    }

    fn read_cluster(&self, cluster: u32) -> KResult<Vec<u8>> {
        let lba = self.cluster_lba(cluster)?;
        let mut out = vec![0u8; self.cluster_bytes];
        let mut sec = [0u8; SECTOR_SIZE];
        for s in 0..self.sectors_per_cluster {
            storage::read_sector(self.disk_idx, lba + s, &mut sec)?;
            let off = (s as usize) * SECTOR_SIZE;
            out[off..off + SECTOR_SIZE].copy_from_slice(&sec);
        }
        Ok(out)
    }

    fn write_cluster(&self, cluster: u32, data: &[u8]) -> KResult<()> {
        if self.read_only {
            return Err(Status::ReadOnly);
        }
        let lba = self.cluster_lba(cluster)?;
        let mut sec = [0u8; SECTOR_SIZE];
        for s in 0..self.sectors_per_cluster {
            let off = (s as usize) * SECTOR_SIZE;
            sec.fill(0);
            if off < data.len() {
                let take = (data.len() - off).min(SECTOR_SIZE);
                sec[..take].copy_from_slice(&data[off..off + take]);
            }
            storage::write_sector(self.disk_idx, lba + s, &sec)?;
        }
        Ok(())
    }

    fn read_fat_entry(&self, cluster: u32) -> KResult<u32> {
        let byte_off = (cluster as u64) * 4;
        let sec_idx = byte_off / (SECTOR_SIZE as u64);
        let in_sec = (byte_off % (SECTOR_SIZE as u64)) as usize;
        let mut sec = [0u8; SECTOR_SIZE];
        storage::read_sector(self.disk_idx, self.base_lba + self.fat_offset + sec_idx, &mut sec)?;
        Ok(r_u32(&sec, in_sec))
    }

    fn write_fat_entry(&self, cluster: u32, val: u32) -> KResult<()> {
        if self.read_only {
            return Err(Status::ReadOnly);
        }
        let byte_off = (cluster as u64) * 4;
        let sec_idx = byte_off / (SECTOR_SIZE as u64);
        let in_sec = (byte_off % (SECTOR_SIZE as u64)) as usize;
        let lba = self.base_lba + self.fat_offset + sec_idx;
        let mut sec = [0u8; SECTOR_SIZE];
        storage::read_sector(self.disk_idx, lba, &mut sec)?;
        sec[in_sec..in_sec + 4].copy_from_slice(&val.to_le_bytes());
        storage::write_sector(self.disk_idx, lba, &sec)?;
        Ok(())
    }

    fn read_cluster_chain(&self, start_cluster: u32, no_fat_chain: bool, max_bytes: usize) -> KResult<Vec<u8>> {
        if start_cluster < 2 || max_bytes == 0 {
            return Ok(Vec::new());
        }
        let max_clusters = ((max_bytes + self.cluster_bytes - 1) / self.cluster_bytes).max(1);
        let mut out = Vec::with_capacity(max_bytes.min(self.cluster_bytes * max_clusters));
        let mut cur = start_cluster;
        for step in 0..max_clusters {
            if cur < 2 || cur >= self.cluster_count + 2 {
                break;
            }
            let cdata = self.read_cluster(cur)?;
            out.extend_from_slice(&cdata);
            if out.len() >= max_bytes {
                out.truncate(max_bytes);
                break;
            }
            if no_fat_chain {
                cur = start_cluster + (step as u32) + 1;
            } else {
                let next = self.read_fat_entry(cur)?;
                if next >= 0xFFFF_FFF8 || next < 2 {
                    break;
                }
                cur = next;
            }
        }
        Ok(out)
    }

    fn set_bitmap_bit(&self, cluster: u32, allocated: bool) -> KResult<()> {
        if cluster < 2 || cluster >= self.cluster_count + 2 {
            return Err(Status::OutOfRange);
        }
        let bit_idx = (cluster - 2) as usize;
        let byte_idx = bit_idx / 8;
        let bit = (bit_idx % 8) as u8;
        let c_off = byte_idx / self.cluster_bytes;
        let in_c = byte_idx % self.cluster_bytes;
        let target_cluster = self.bitmap_cluster + (c_off as u32);
        let mut cdata = self.read_cluster(target_cluster)?;
        if allocated {
            cdata[in_c] |= 1 << bit;
        } else {
            cdata[in_c] &= !(1 << bit);
        }
        self.write_cluster(target_cluster, &cdata)
    }

    fn alloc_clusters(&self, count: usize) -> KResult<Vec<u32>> {
        if self.read_only {
            return Err(Status::ReadOnly);
        }
        if count == 0 {
            return Ok(Vec::new());
        }
        let bmp = self.read_cluster_chain(self.bitmap_cluster, false, self.bitmap_bytes)?;
        let mut chosen = Vec::with_capacity(count);
        for c in 0..(self.cluster_count as usize) {
            let bi = c / 8;
            let bit = c % 8;
            if bi < bmp.len() && (bmp[bi] & (1 << bit)) == 0 {
                chosen.push((c as u32) + 2);
                if chosen.len() == count {
                    break;
                }
            }
        }
        if chosen.len() < count {
            return Err(Status::OutOfMemory);
        }
        for i in 0..chosen.len() {
            self.set_bitmap_bit(chosen[i], true)?;
            let next = if i + 1 < chosen.len() {
                chosen[i + 1]
            } else {
                FAT_EOC
            };
            self.write_fat_entry(chosen[i], next)?;
        }
        Ok(chosen)
    }

    fn free_chain(&self, start_cluster: u32, no_fat_chain: bool, size_bytes: u64) -> KResult<()> {
        if start_cluster < 2 {
            return Ok(());
        }
        if no_fat_chain {
            let cnt = ((size_bytes as usize) + self.cluster_bytes - 1) / self.cluster_bytes;
            for i in 0..cnt.max(1) {
                let c = start_cluster + (i as u32);
                if c < self.cluster_count + 2 {
                    let _ = self.set_bitmap_bit(c, false);
                    let _ = self.write_fat_entry(c, 0);
                }
            }
            return Ok(());
        }
        let mut cur = start_cluster;
        for _ in 0..1024 {
            if cur < 2 || cur >= self.cluster_count + 2 {
                break;
            }
            let next = self.read_fat_entry(cur).unwrap_or(FAT_EOC);
            let _ = self.set_bitmap_bit(cur, false);
            let _ = self.write_fat_entry(cur, 0);
            if next >= 0xFFFF_FFF8 || next < 2 {
                break;
            }
            cur = next;
        }
        Ok(())
    }

    fn list_dir_cluster(&self, dir_cluster: u32) -> KResult<Vec<ExFatDirEntryInfo>> {
        let mut out = Vec::new();
        let mut cur_cluster = dir_cluster;
        for _ in 0..16 {
            if cur_cluster < 2 || cur_cluster >= self.cluster_count + 2 {
                break;
            }
            let cdata = self.read_cluster(cur_cluster)?;
            let slots = cdata.len() / 32;
            let mut i = 0usize;
            while i < slots {
                let ent = &cdata[i * 32..(i + 1) * 32];
                let etype = ent[0];
                if etype == ENTRY_EOD {
                    return Ok(out);
                }
                if etype == ENTRY_FILE {
                    let sec_cnt = ent[1] as usize;
                    let attrs = r_u16(ent, 4);
                    if sec_cnt >= 2 && i + sec_cnt < slots {
                        let stream = &cdata[(i + 1) * 32..(i + 2) * 32];
                        if stream[0] == ENTRY_STREAM_EXT {
                            let no_fat_chain = (stream[1] & 0x02) != 0;
                            let name_len = stream[3] as usize;
                            let first_cluster = r_u32(stream, 20);
                            let data_len = r_u64(stream, 24);
                            let mut name = String::new();
                            for k in 2..=sec_cnt {
                                let fn_ent = &cdata[(i + k) * 32..(i + k + 1) * 32];
                                if fn_ent[0] != ENTRY_FILE_NAME {
                                    break;
                                }
                                for ci in 0..15 {
                                    if name.len() >= name_len {
                                        break;
                                    }
                                    let ch = r_u16(fn_ent, 2 + ci * 2);
                                    if ch == 0 {
                                        break;
                                    }
                                    name.push(if ch < 128 { ch as u8 as char } else { '?' });
                                }
                            }
                            if !name.is_empty() {
                                out.push(ExFatDirEntryInfo {
                                    name,
                                    is_dir: (attrs & ATTR_DIRECTORY) != 0,
                                    first_cluster,
                                    size_bytes: data_len,
                                    no_fat_chain,
                                    dir_cluster: cur_cluster,
                                    entry_slot: i,
                                    secondary_count: sec_cnt,
                                });
                            }
                        }
                        i += sec_cnt + 1;
                        continue;
                    }
                }
                i += 1;
            }
            let next = self.read_fat_entry(cur_cluster).unwrap_or(FAT_EOC);
            if next >= 0xFFFF_FFF8 || next < 2 {
                break;
            }
            cur_cluster = next;
        }
        Ok(out)
    }

    fn resolve_parent(&self, raw_path: &str) -> KResult<(u32, String)> {
        let clean = raw_path.trim().trim_matches('/');
        if clean.is_empty() || clean.contains("..") || clean.contains('\\') {
            return Err(Status::InvalidArg);
        }
        let parts: Vec<&str> = clean.split('/').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            return Err(Status::InvalidArg);
        }
        let mut dir_cluster = self.root_cluster;
        for &dir_name in &parts[..parts.len() - 1] {
            let entries = self.list_dir_cluster(dir_cluster)?;
            let found = entries
                .into_iter()
                .find(|e| e.is_dir && e.name.eq_ignore_ascii_case(dir_name))
                .ok_or(Status::NotFound)?;
            dir_cluster = found.first_cluster;
        }
        Ok((dir_cluster, String::from(parts[parts.len() - 1])))
    }

    fn resolve_dir(&self, prefix: &str) -> KResult<u32> {
        let clean = prefix.trim().trim_matches('/');
        if clean.is_empty() {
            return Ok(self.root_cluster);
        }
        let mut dir_cluster = self.root_cluster;
        for seg in clean.split('/').filter(|p| !p.is_empty()) {
            let entries = self.list_dir_cluster(dir_cluster)?;
            let found = entries
                .into_iter()
                .find(|e| e.is_dir && e.name.eq_ignore_ascii_case(seg))
                .ok_or(Status::NotFound)?;
            dir_cluster = found.first_cluster;
        }
        Ok(dir_cluster)
    }

    fn mark_entry_deleted(&self, entry: &ExFatDirEntryInfo) -> KResult<()> {
        let mut cdata = self.read_cluster(entry.dir_cluster)?;
        for s in 0..=entry.secondary_count {
            let off = (entry.entry_slot + s) * 32;
            if off < cdata.len() {
                cdata[off] &= 0x7F; // Clear InUse bit 7 (0x85 -> 0x05, 0xC0 -> 0x40, 0xC1 -> 0x41)
            }
        }
        self.write_cluster(entry.dir_cluster, &cdata)
    }

    fn append_dir_entry(
        &self,
        dir_cluster: u32,
        name: &str,
        is_dir: bool,
        first_cluster: u32,
        data_len: u64,
    ) -> KResult<()> {
        let name_bytes = name.as_bytes();
        if name_bytes.is_empty() || name_bytes.len() > 45 {
            return Err(Status::InvalidArg);
        }
        let name_entries = (name_bytes.len() + 14) / 15;
        let sec_count = 1 + name_entries; // StreamExt + FileName(s)
        let total_slots = 1 + sec_count;

        let mut set: Vec<[u8; 32]> = Vec::with_capacity(total_slots);
        // 1. File Entry (0x85)
        let mut f_ent = [0u8; 32];
        f_ent[0] = ENTRY_FILE;
        f_ent[1] = sec_count as u8;
        let attrs = if is_dir { ATTR_DIRECTORY } else { ATTR_ARCHIVE };
        f_ent[4..6].copy_from_slice(&attrs.to_le_bytes());
        set.push(f_ent);

        // 2. Stream Extension (0xC0)
        let mut s_ent = [0u8; 32];
        s_ent[0] = ENTRY_STREAM_EXT;
        s_ent[1] = 0x01; // AllocationPossible = 1, NoFatChain = 0 (always uses FAT chain)
        s_ent[3] = name_bytes.len() as u8;
        let nhash = exfat_name_hash(name);
        s_ent[4..6].copy_from_slice(&nhash.to_le_bytes());
        s_ent[8..16].copy_from_slice(&data_len.to_le_bytes()); // ValidDataLength
        s_ent[20..24].copy_from_slice(&first_cluster.to_le_bytes());
        s_ent[24..32].copy_from_slice(&data_len.to_le_bytes()); // DataLength
        set.push(s_ent);

        // 3. File Name Entries (0xC1)
        for chunk in name_bytes.chunks(15) {
            let mut n_ent = [0u8; 32];
            n_ent[0] = ENTRY_FILE_NAME;
            n_ent[1] = 0;
            for (ci, &ch) in chunk.iter().enumerate() {
                n_ent[2 + ci * 2] = ch;
                n_ent[3 + ci * 2] = 0;
            }
            set.push(n_ent);
        }

        // Compute exact 16-bit Entry Set Checksum and place at File Entry bytes 2..4
        let csum = exfat_entry_set_checksum(&set);
        set[0][2..4].copy_from_slice(&csum.to_le_bytes());

        // Find contiguous free/deleted/EOD slots in `dir_cluster`
        let mut cdata = self.read_cluster(dir_cluster)?;
        let slots = cdata.len() / 32;
        let mut run_start = 0usize;
        let mut run_len = 0usize;
        let mut found_slot: Option<usize> = None;

        for i in 0..slots {
            let etype = cdata[i * 32];
            if etype == ENTRY_EOD || (etype & 0x80) == 0 {
                if run_len == 0 {
                    run_start = i;
                }
                run_len += 1;
                if run_len == total_slots {
                    found_slot = Some(run_start);
                    break;
                }
            } else {
                run_len = 0;
            }
        }

        let start = found_slot.ok_or(Status::OutOfMemory)?;
        for (k, ent) in set.iter().enumerate() {
            let off = (start + k) * 32;
            cdata[off..off + 32].copy_from_slice(ent);
        }
        self.write_cluster(dir_cluster, &cdata)?;
        storage::flush_disk(self.disk_idx)?;
        Ok(())
    }

    pub fn list(&self, prefix: &str, max: usize) -> KResult<Vec<FsEntryRecord>> {
        let dir_cluster = self.resolve_dir(prefix)?;
        let norm_pref = prefix.trim().trim_matches('/');
        let entries = self.list_dir_cluster(dir_cluster)?;
        let mut out = Vec::new();
        for e in entries.into_iter().take(max) {
            let full = if norm_pref.is_empty() {
                e.name.clone()
            } else {
                let mut s = String::from(norm_pref);
                s.push('/');
                s.push_str(&e.name);
                s
            };
            out.push(FsEntryRecord {
                name: copy_fixed::<48>(&full),
                is_dir: if e.is_dir { 1 } else { 0 },
                redundancy: 0,
                acl_flags: 0,
                _pad: 0,
                version_count: 1,
                latest_ver: 1,
                size_bytes: e.size_bytes.min(u32::MAX as u64) as u32,
                extent_count: ((e.size_bytes + (self.cluster_bytes as u64) - 1)
                    / (self.cluster_bytes as u64)) as u32,
                txg: 0,
                sha256_prefix: [0; 8],
            });
        }
        Ok(out)
    }

    pub fn file_count(&self) -> u32 {
        self.list_dir_cluster(self.root_cluster)
            .map(|v| v.iter().filter(|e| !e.is_dir).count() as u32)
            .unwrap_or(0)
    }

    pub fn read_file(&self, raw_path: &str) -> KResult<Vec<u8>> {
        let (dir_cluster, name) = self.resolve_parent(raw_path)?;
        let entries = self.list_dir_cluster(dir_cluster)?;
        let target = entries
            .into_iter()
            .find(|e| !e.is_dir && e.name.eq_ignore_ascii_case(&name))
            .ok_or(Status::NotFound)?;
        let sz = (target.size_bytes as usize).min(MAX_EXFAT_FILE_BYTES);
        if sz == 0 || target.first_cluster < 2 {
            return Ok(Vec::new());
        }
        let mut data = self.read_cluster_chain(target.first_cluster, target.no_fat_chain, sz)?;
        data.truncate(sz);
        let _ = sha256(&data);
        Ok(data)
    }

    pub fn write_file(&mut self, raw_path: &str, data: &[u8]) -> KResult<u32> {
        if self.read_only {
            return Err(Status::ReadOnly);
        }
        if data.len() > MAX_EXFAT_FILE_BYTES {
            return Err(Status::OutOfRange);
        }
        let (dir_cluster, name) = self.resolve_parent(raw_path)?;
        let existing = self
            .list_dir_cluster(dir_cluster)?
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(&name));
        if let Some(prev) = existing {
            if prev.is_dir {
                return Err(Status::WrongType);
            }
            self.mark_entry_deleted(&prev)?;
            self.free_chain(prev.first_cluster, prev.no_fat_chain, prev.size_bytes)?;
        }

        let first_cluster = if data.is_empty() {
            0
        } else {
            let needed = (data.len() + self.cluster_bytes - 1) / self.cluster_bytes;
            let clusters = self.alloc_clusters(needed)?;
            for (i, &c) in clusters.iter().enumerate() {
                let s = i * self.cluster_bytes;
                let e = (s + self.cluster_bytes).min(data.len());
                self.write_cluster(c, &data[s..e])?;
            }
            clusters[0]
        };

        self.append_dir_entry(dir_cluster, &name, false, first_cluster, data.len() as u64)?;
        Ok(1)
    }

    pub fn mkdir(&mut self, raw_path: &str) -> KResult<()> {
        if self.read_only {
            return Err(Status::ReadOnly);
        }
        let (dir_cluster, name) = self.resolve_parent(raw_path)?;
        if self
            .list_dir_cluster(dir_cluster)?
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(&name))
        {
            return Err(Status::AlreadyExists);
        }
        let clusters = self.alloc_clusters(1)?;
        let zero = vec![0u8; self.cluster_bytes];
        self.write_cluster(clusters[0], &zero)?;
        self.append_dir_entry(dir_cluster, &name, true, clusters[0], self.cluster_bytes as u64)?;
        Ok(())
    }

    pub fn delete(&mut self, raw_path: &str) -> KResult<()> {
        if self.read_only {
            return Err(Status::ReadOnly);
        }
        let (dir_cluster, name) = self.resolve_parent(raw_path)?;
        let target = self
            .list_dir_cluster(dir_cluster)?
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(&name))
            .ok_or(Status::NotFound)?;
        self.mark_entry_deleted(&target)?;
        self.free_chain(target.first_cluster, target.no_fat_chain, target.size_bytes)?;
        storage::flush_disk(self.disk_idx)?;
        Ok(())
    }
}
