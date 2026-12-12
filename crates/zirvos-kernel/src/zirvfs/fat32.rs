//! Native FAT32 Read/Write Filesystem Driver (`zirvfs/fat32.rs`).
//!
//! Enables reading & writing standard FAT32 USB pendrives and UEFI EFI System Partitions
//! directly under `/mnt/*` alongside ZirvFS v2.0 and Microsoft exFAT.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use crate::drivers::storage::{self, SECTOR_SIZE};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::FsEntryRecord;

pub struct Fat32Volume {
    pub disk_idx: usize,
    pub part_lba: u64,
    pub label: String,
    pub sectors_per_cluster: u32,
    pub reserved_sectors: u32,
    pub num_fats: u32,
    pub fat_size_sectors: u32,
    pub root_cluster: u32,
    pub total_sectors: u32,
}

impl Fat32Volume {
    pub fn mount(disk_idx: usize, part_lba: u64) -> KResult<Self> {
        let mut vbr = [0u8; SECTOR_SIZE];
        storage::read_sector(disk_idx, part_lba, &mut vbr)?;
        if vbr[510] != 0x55 || vbr[511] != 0xAA {
            return Err(Status::InvalidArg);
        }
        let bps = u16::from_le_bytes([vbr[11], vbr[12]]);
        let spc = vbr[13] as u32;
        let rsvd = u16::from_le_bytes([vbr[14], vbr[15]]) as u32;
        let nfats = vbr[16] as u32;
        let fat16_sz = u16::from_le_bytes([vbr[22], vbr[23]]);
        let fat32_sz = u32::from_le_bytes([vbr[36], vbr[37], vbr[38], vbr[39]]);
        let root_clus = u32::from_le_bytes([vbr[44], vbr[45], vbr[46], vbr[47]]);
        let tot32 = u32::from_le_bytes([vbr[32], vbr[33], vbr[34], vbr[35]]);
        if bps != 512 || spc == 0 || rsvd == 0 || nfats == 0 || fat16_sz != 0 || fat32_sz == 0 || root_clus < 2 {
            return Err(Status::InvalidArg);
        }
        let label_raw = core::str::from_utf8(&vbr[71..82]).unwrap_or("FAT32").trim();
        let label = if label_raw.is_empty() {
            String::from("FAT32")
        } else {
            String::from(label_raw)
        };
        Ok(Self {
            disk_idx,
            part_lba,
            label,
            sectors_per_cluster: spc,
            reserved_sectors: rsvd,
            num_fats: nfats,
            fat_size_sectors: fat32_sz,
            root_cluster: root_clus,
            total_sectors: tot32,
        })
    }

    #[inline]
    fn first_data_lba(&self) -> u64 {
        self.part_lba + (self.reserved_sectors + self.num_fats * self.fat_size_sectors) as u64
    }

    #[inline]
    fn cluster_lba(&self, clus: u32) -> u64 {
        self.first_data_lba() + ((clus.saturating_sub(2) as u64) * (self.sectors_per_cluster as u64))
    }

    fn read_fat_next(&self, clus: u32) -> KResult<u32> {
        let fat_off = (clus as u64) * 4;
        let sec = self.part_lba + (self.reserved_sectors as u64) + (fat_off / 512);
        let idx = (fat_off % 512) as usize;
        let mut buf = [0u8; 512];
        storage::read_sector(self.disk_idx, sec, &mut buf)?;
        Ok(u32::from_le_bytes([buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]) & 0x0FFF_FFFF)
    }

    fn write_fat_entry(&self, clus: u32, val: u32) -> KResult<()> {
        let fat_off = (clus as u64) * 4;
        let sec_rel = fat_off / 512;
        let idx = (fat_off % 512) as usize;
        for f in 0..self.num_fats {
            let sec = self.part_lba
                + (self.reserved_sectors as u64)
                + (f as u64) * (self.fat_size_sectors as u64)
                + sec_rel;
            let mut buf = [0u8; 512];
            storage::read_sector(self.disk_idx, sec, &mut buf)?;
            let old_hi = buf[idx + 3] & 0xF0;
            let bytes = (val & 0x0FFF_FFFF).to_le_bytes();
            buf[idx] = bytes[0];
            buf[idx + 1] = bytes[1];
            buf[idx + 2] = bytes[2];
            buf[idx + 3] = (bytes[3] & 0x0F) | old_hi;
            storage::write_sector(self.disk_idx, sec, &buf)?;
        }
        Ok(())
    }

    fn alloc_cluster(&self) -> KResult<u32> {
        let max_clus = (self.fat_size_sectors * 128).min(65536);
        for c in 2..max_clus {
            if self.read_fat_next(c)? == 0 {
                self.write_fat_entry(c, 0x0FFF_FFFF)?;
                return Ok(c);
            }
        }
        Err(Status::OutOfMemory)
    }

    fn read_chain(&self, start: u32, max_bytes: usize) -> KResult<Vec<u8>> {
        let mut out = Vec::new();
        let mut cur = start;
        let clus_bytes = (self.sectors_per_cluster as usize) * SECTOR_SIZE;
        let mut hops = 0usize;
        while cur >= 2 && cur < 0x0FFF_FFF8 && out.len() < max_bytes && hops < 4096 {
            let base = self.cluster_lba(cur);
            for s in 0..self.sectors_per_cluster {
                let mut sec = [0u8; 512];
                storage::read_sector(self.disk_idx, base + s as u64, &mut sec)?;
                let rem = max_bytes - out.len();
                let take = rem.min(512);
                out.extend_from_slice(&sec[..take]);
                if out.len() >= max_bytes {
                    break;
                }
            }
            if out.len() >= max_bytes || clus_bytes == 0 {
                break;
            }
            cur = self.read_fat_next(cur)?;
            hops += 1;
        }
        Ok(out)
    }

    fn decode_sfn(raw: &[u8]) -> String {
        let name = core::str::from_utf8(&raw[0..8]).unwrap_or("").trim_end();
        let ext = core::str::from_utf8(&raw[8..11]).unwrap_or("").trim_end();
        if ext.is_empty() {
            String::from(name)
        } else {
            let mut s = String::from(name);
            s.push('.');
            s.push_str(ext);
            s
        }
    }

    fn encode_sfn(name: &str) -> [u8; 11] {
        let mut out = [b' '; 11];
        let mut parts = name.splitn(2, '.');
        let base = parts.next().unwrap_or("");
        let ext = parts.next().unwrap_or("");
        for (i, b) in base.bytes().take(8).enumerate() {
            out[i] = b.to_ascii_uppercase();
        }
        for (i, b) in ext.bytes().take(3).enumerate() {
            out[8 + i] = b.to_ascii_uppercase();
        }
        out
    }

    fn parse_dir(&self, start_clus: u32) -> KResult<Vec<(String, bool, u32, u32)>> {
        let raw = self.read_chain(start_clus, 65536)?;
        let mut entries = Vec::new();
        let mut lfn_parts: Vec<(u8, String)> = Vec::new();

        for chunk in raw.chunks_exact(32) {
            if chunk[0] == 0x00 {
                break;
            }
            if chunk[0] == 0xE5 {
                lfn_parts.clear();
                continue;
            }
            let attr = chunk[11];
            if attr == 0x0F {
                // VFAT Long Filename entry
                let seq = chunk[0] & 0x1F;
                let mut part = String::new();
                for &off in &[1usize, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30] {
                    let ch = u16::from_le_bytes([chunk[off], chunk[off + 1]]);
                    if ch == 0 || ch == 0xFFFF {
                        break;
                    }
                    if ch < 0x80 {
                        part.push(ch as u8 as char);
                    }
                }
                lfn_parts.push((seq, part));
                continue;
            }
            if (attr & 0x08) != 0 {
                lfn_parts.clear();
                continue; // Volume label
            }
            let name = if !lfn_parts.is_empty() {
                lfn_parts.sort_by_key(|p| p.0);
                let mut full = String::new();
                for (_, p) in lfn_parts.drain(..) {
                    full.push_str(&p);
                }
                full
            } else {
                Self::decode_sfn(&chunk[0..11])
            };
            if name == "." || name == ".." {
                continue;
            }
            let is_dir = (attr & 0x10) != 0;
            let hi = u16::from_le_bytes([chunk[20], chunk[21]]) as u32;
            let lo = u16::from_le_bytes([chunk[26], chunk[27]]) as u32;
            let clus = (hi << 16) | lo;
            let size = u32::from_le_bytes([chunk[28], chunk[29], chunk[30], chunk[31]]);
            entries.push((name, is_dir, clus, size));
        }
        Ok(entries)
    }

    fn resolve_dir(&self, path: &str) -> KResult<u32> {
        let mut cur = self.root_cluster;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let list = self.parse_dir(cur)?;
            let found = list
                .into_iter()
                .find(|(n, is_dir, _, _)| *is_dir && n.eq_ignore_ascii_case(seg))
                .ok_or(Status::NotFound)?;
            cur = found.2;
        }
        Ok(cur)
    }

    pub fn list(&self, path: &str, max: usize) -> KResult<Vec<FsEntryRecord>> {
        let clus = self.resolve_dir(path)?;
        let raw = self.parse_dir(clus)?;
        let mut out = Vec::new();
        for (name, is_dir, _, size) in raw.into_iter().take(max) {
            let mut rec = FsEntryRecord::default();
            rec.is_dir = if is_dir { 1 } else { 0 };
            rec.size_bytes = size;
            let nb = name.as_bytes();
            let n = nb.len().min(rec.name.len());
            rec.name[..n].copy_from_slice(&nb[..n]);
            out.push(rec);
        }
        Ok(out)
    }

    pub fn read_file(&self, path: &str) -> KResult<Vec<u8>> {
        let clean = path.trim_matches('/');
        let (dir_p, file_n) = match clean.rfind('/') {
            Some(pos) => (&clean[..pos], &clean[pos + 1..]),
            None => ("", clean),
        };
        let dclus = self.resolve_dir(dir_p)?;
        let list = self.parse_dir(dclus)?;
        let (_, _, clus, size) = list
            .into_iter()
            .find(|(n, is_dir, _, _)| !*is_dir && n.eq_ignore_ascii_case(file_n))
            .ok_or(Status::NotFound)?;
        let mut data = self.read_chain(clus, size as usize)?;
        data.truncate(size as usize);
        Ok(data)
    }

    pub fn write_file(&mut self, path: &str, data: &[u8]) -> KResult<()> {
        let clean = path.trim_matches('/');
        let (dir_p, file_n) = match clean.rfind('/') {
            Some(pos) => (&clean[..pos], &clean[pos + 1..]),
            None => ("", clean),
        };
        let dclus = self.resolve_dir(dir_p)?;
        let clus_bytes = (self.sectors_per_cluster as usize) * SECTOR_SIZE;
        let needed = (data.len() + clus_bytes - 1).max(1) / clus_bytes;

        let mut chain = Vec::with_capacity(needed);
        for _ in 0..needed {
            chain.push(self.alloc_cluster()?);
        }
        for i in 0..chain.len() {
            let next = if i + 1 < chain.len() { chain[i + 1] } else { 0x0FFF_FFFF };
            self.write_fat_entry(chain[i], next)?;
            let base = self.cluster_lba(chain[i]);
            for s in 0..self.sectors_per_cluster {
                let mut sec = [0u8; 512];
                let off = i * clus_bytes + (s as usize) * 512;
                if off < data.len() {
                    let take = (data.len() - off).min(512);
                    sec[..take].copy_from_slice(&data[off..off + take]);
                }
                storage::write_sector(self.disk_idx, base + s as u64, &sec)?;
            }
        }

        // Write/overwrite SFN entry inside first cluster of target directory
        let sfn = Self::encode_sfn(file_n);
        let d_base = self.cluster_lba(dclus);
        let first_clus = chain[0];
        let mut placed = false;
        for s in 0..self.sectors_per_cluster {
            let mut sec = [0u8; 512];
            storage::read_sector(self.disk_idx, d_base + s as u64, &mut sec)?;
            for slot in 0..16 {
                let off = slot * 32;
                let existing_match = sec[off..off + 11] == sfn;
                let free_slot = sec[off] == 0x00 || sec[off] == 0xE5;
                if existing_match || free_slot {
                    sec[off..off + 11].copy_from_slice(&sfn);
                    sec[off + 11] = 0x20; // Archive attribute
                    sec[off + 20..off + 22].copy_from_slice(&((first_clus >> 16) as u16).to_le_bytes());
                    sec[off + 26..off + 28].copy_from_slice(&((first_clus & 0xFFFF) as u16).to_le_bytes());
                    sec[off + 28..off + 32].copy_from_slice(&(data.len() as u32).to_le_bytes());
                    storage::write_sector(self.disk_idx, d_base + s as u64, &sec)?;
                    placed = true;
                    break;
                }
            }
            if placed {
                break;
            }
        }
        if !placed {
            return Err(Status::OutOfMemory);
        }
        let _ = vec![0u8; 0];
        Ok(())
    }

    pub fn capacity_kib(&self) -> u64 {
        (self.total_sectors as u64) / 2
    }
}
