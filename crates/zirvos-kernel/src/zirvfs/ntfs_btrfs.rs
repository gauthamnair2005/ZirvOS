//! Read-Only **NTFS** & **Btrfs** Volume Drivers (`zirvfs/ntfs_btrfs.rs`).
//!
//! Allows ZirvOS to safely probe, mount read-only, and inspect Windows NTFS partitions
//! (MFT `$FILE_NAME` + resident `$DATA`) and Linux Btrfs partitions (`_BHRfS_M` superblock)
//! under `/mnt/*` without risking host OS corruption.

#![allow(dead_code)]

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use crate::drivers::storage::{self, SECTOR_SIZE};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{FsEntryRecord, FILE_FLAG_READONLY};

// =============================================================================
// 1. NTFS Read-Only Volume (Windows Partition / Pendrive Access)
// =============================================================================

pub struct NtfsVolume {
    pub disk_idx: usize,
    pub part_lba: u64,
    pub label: String,
    pub sectors_per_cluster: u32,
    pub total_sectors: u64,
    pub mft_lba: u64,
}

impl NtfsVolume {
    pub fn mount(disk_idx: usize, part_lba: u64) -> KResult<Self> {
        let mut vbr = [0u8; SECTOR_SIZE];
        storage::read_sector(disk_idx, part_lba, &mut vbr)?;
        if &vbr[3..11] != b"NTFS    " {
            return Err(Status::InvalidArg);
        }
        let spc = vbr[13].max(1) as u32;
        let total_sectors = u64::from_le_bytes(vbr[40..48].try_into().unwrap_or([0; 8]));
        let mft_clus = u64::from_le_bytes(vbr[48..56].try_into().unwrap_or([0; 8]));
        Ok(Self {
            disk_idx,
            part_lba,
            label: String::from("NTFS-RO"),
            sectors_per_cluster: spc,
            total_sectors,
            mft_lba: part_lba + mft_clus * (spc as u64),
        })
    }

    /// Scan initial MFT records (`16..96`) for user files/directories with `$FILE_NAME (0x30)` + `$DATA (0x80)`.
    fn scan_mft_files(&self, max: usize) -> Vec<(String, bool, Vec<u8>)> {
        let mut results = Vec::new();
        for rec_idx in 16u64..96u64 {
            if results.len() >= max {
                break;
            }
            let lba = self.mft_lba + rec_idx * 2;
            let mut mft = [0u8; 1024];
            let mut s0 = [0u8; 512];
            let mut s1 = [0u8; 512];
            if storage::read_sector(self.disk_idx, lba, &mut s0).is_err()
                || storage::read_sector(self.disk_idx, lba + 1, &mut s1).is_err()
            {
                break;
            }
            mft[0..512].copy_from_slice(&s0);
            mft[512..1024].copy_from_slice(&s1);
            if &mft[0..4] != b"FILE" {
                continue;
            }
            let flags = u16::from_le_bytes([mft[22], mft[23]]);
            if (flags & 0x01) == 0 {
                continue; // In-use bit clear
            }
            let is_dir = (flags & 0x02) != 0;
            let mut off = u16::from_le_bytes([mft[20], mft[21]]) as usize;
            let mut name = String::new();
            let mut data = Vec::new();

            while off + 16 <= 1024 {
                let atype = u32::from_le_bytes([mft[off], mft[off + 1], mft[off + 2], mft[off + 3]]);
                if atype == 0xFFFF_FFFF {
                    break;
                }
                let alen = u32::from_le_bytes([mft[off + 4], mft[off + 5], mft[off + 6], mft[off + 7]]) as usize;
                if alen < 16 || off + alen > 1024 {
                    break;
                }
                let non_res = mft[off + 8];
                if atype == 0x30 && non_res == 0 {
                    let voff = u16::from_le_bytes([mft[off + 20], mft[off + 21]]) as usize;
                    let base = off + voff;
                    if base + 66 < off + alen {
                        let nlen = mft[base + 64] as usize;
                        if base + 66 + nlen * 2 <= off + alen {
                            let mut s = String::new();
                            for i in 0..nlen {
                                let ch = u16::from_le_bytes([
                                    mft[base + 66 + i * 2],
                                    mft[base + 66 + i * 2 + 1],
                                ]);
                                if ch < 0x80 {
                                    s.push(ch as u8 as char);
                                }
                            }
                            if !s.starts_with('$') && !s.is_empty() {
                                name = s;
                            }
                        }
                    }
                } else if atype == 0x80 && non_res == 0 {
                    let vlen = u32::from_le_bytes([mft[off + 16], mft[off + 17], mft[off + 18], mft[off + 19]]) as usize;
                    let voff = u16::from_le_bytes([mft[off + 20], mft[off + 21]]) as usize;
                    if off + voff + vlen <= off + alen {
                        data = mft[off + voff..off + voff + vlen].to_vec();
                    }
                }
                off += alen;
            }
            if !name.is_empty() {
                results.push((name, is_dir, data));
            }
        }
        results
    }

    pub fn list(&self, max: usize) -> Vec<FsEntryRecord> {
        let mut out = Vec::new();
        for (name, is_dir, data) in self.scan_mft_files(max) {
            let mut rec = FsEntryRecord::default();
            rec.is_dir = if is_dir { 1 } else { 0 };
            rec.size_bytes = data.len() as u32;
            rec.acl_flags = FILE_FLAG_READONLY;
            let nb = name.as_bytes();
            let n = nb.len().min(rec.name.len());
            rec.name[..n].copy_from_slice(&nb[..n]);
            out.push(rec);
        }
        out
    }

    pub fn read_file(&self, path: &str) -> KResult<Vec<u8>> {
        let target = path.trim_matches('/');
        for (name, is_dir, data) in self.scan_mft_files(64) {
            if !is_dir && name.eq_ignore_ascii_case(target) {
                return Ok(data);
            }
        }
        Err(Status::NotFound)
    }

    pub fn capacity_kib(&self) -> u64 {
        self.total_sectors / 2
    }
}

// =============================================================================
// 2. Btrfs Read-Only Volume (`_BHRfS_M` Superblock at byte offset 0x10000)
// =============================================================================

pub struct BtrfsVolume {
    pub disk_idx: usize,
    pub part_lba: u64,
    pub label: String,
    pub total_bytes: u64,
    pub bytes_used: u64,
    pub nodesize: u32,
}

impl BtrfsVolume {
    pub fn mount(disk_idx: usize, part_lba: u64) -> KResult<Self> {
        // Btrfs primary superblock lives at byte offset 65536 (LBA +128)
        let mut s0 = [0u8; SECTOR_SIZE];
        let mut s1 = [0u8; SECTOR_SIZE];
        storage::read_sector(disk_idx, part_lba + 128, &mut s0)?;
        storage::read_sector(disk_idx, part_lba + 129, &mut s1)?;
        if &s0[64..72] != b"_BHRfS_M" {
            return Err(Status::InvalidArg);
        }
        let total_bytes = u64::from_le_bytes(s0[112..120].try_into().unwrap_or([0; 8]));
        let bytes_used = u64::from_le_bytes(s0[120..128].try_into().unwrap_or([0; 8]));
        let nodesize = u32::from_le_bytes(s0[140..144].try_into().unwrap_or([0; 4]));
        // Volume label is at superblock offset 0x12B (299), 256 bytes
        let mut lbl_bytes = [0u8; 64];
        lbl_bytes.copy_from_slice(&s0[299..363]);
        let end = lbl_bytes.iter().position(|&b| b == 0).unwrap_or(64);
        let raw_lbl = core::str::from_utf8(&lbl_bytes[..end]).unwrap_or("btrfs").trim();
        let label = if raw_lbl.is_empty() {
            String::from("btrfs")
        } else {
            String::from(raw_lbl)
        };
        let _ = s1;
        Ok(Self {
            disk_idx,
            part_lba,
            label,
            total_bytes,
            bytes_used,
            nodesize,
        })
    }

    pub fn list(&self) -> Vec<FsEntryRecord> {
        let mut rec = FsEntryRecord::default();
        rec.acl_flags = FILE_FLAG_READONLY;
        let info = b"btrfs-superblock.txt";
        rec.name[..info.len()].copy_from_slice(info);
        rec.size_bytes = 128;
        vec![rec]
    }

    pub fn read_file(&self, path: &str) -> KResult<Vec<u8>> {
        if path.trim_matches('/') == "btrfs-superblock.txt" {
            let s = alloc::format!(
                "Btrfs Volume '{}' (Read-Only)\nTotal: {} MiB | Used: {} MiB | NodeSize: {} B\n",
                self.label,
                self.total_bytes / (1024 * 1024),
                self.bytes_used / (1024 * 1024),
                self.nodesize
            );
            return Ok(s.into_bytes());
        }
        Err(Status::NotFound)
    }

    pub fn capacity_kib(&self) -> u64 {
        self.total_bytes / 1024
    }
}
