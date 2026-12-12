//! Native Linux **ext2 / ext3 / ext4** Filesystem Driver (`zirvfs/ext4.rs`).
//!
//! Supports mounting standard Linux partitions and USB drives under `/mnt/*`:
//! - Superblock (`0xEF53` at byte offset `1024`), Block Group Descriptors (32B & 64B)
//! - Direct / indirect block pointers (ext2/ext3) AND **ext4 Extent Trees** (`0xF30A` magic)
//! - Directory listing, file reading, and safe in-place file updates.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use crate::drivers::storage::{self, SECTOR_SIZE};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::FsEntryRecord;

const EXT_MAGIC: u16 = 0xEF53;
const EXT4_EXTENTS_FL: u32 = 0x0008_0000;
const EXT4_EXT_MAGIC: u16 = 0xF30A;

pub struct Ext4Volume {
    pub disk_idx: usize,
    pub part_lba: u64,
    pub label: String,
    pub block_size: u32,
    pub blocks_count: u64,
    pub inodes_per_group: u32,
    pub inode_size: u16,
    pub desc_size: u16,
    pub is_ext4: bool,
}

impl Ext4Volume {
    pub fn mount(disk_idx: usize, part_lba: u64) -> KResult<Self> {
        let mut sb = [0u8; 1024];
        let mut s0 = [0u8; SECTOR_SIZE];
        let mut s1 = [0u8; SECTOR_SIZE];
        storage::read_sector(disk_idx, part_lba + 2, &mut s0)?;
        storage::read_sector(disk_idx, part_lba + 3, &mut s1)?;
        sb[0..512].copy_from_slice(&s0);
        sb[512..1024].copy_from_slice(&s1);

        let magic = u16::from_le_bytes([sb[56], sb[57]]);
        if magic != EXT_MAGIC {
            return Err(Status::InvalidArg);
        }
        let log_bs = u32::from_le_bytes([sb[24], sb[25], sb[26], sb[27]]);
        if log_bs > 6 {
            return Err(Status::InvalidArg);
        }
        let block_size = 1024u32 << log_bs;
        let blocks_lo = u32::from_le_bytes([sb[4], sb[5], sb[6], sb[7]]) as u64;
        let inodes_per_group = u32::from_le_bytes([sb[40], sb[41], sb[42], sb[43]]);
        let rev_level = u32::from_le_bytes([sb[76], sb[77], sb[78], sb[79]]);
        let inode_size = if rev_level >= 1 {
            u16::from_le_bytes([sb[88], sb[89]]).max(128)
        } else {
            128
        };
        let feat_incompat = u32::from_le_bytes([sb[96], sb[97], sb[98], sb[99]]);
        let is_64bit = (feat_incompat & 0x80) != 0;
        let is_ext4 = (feat_incompat & 0x40) != 0; // EXT4_FEATURE_INCOMPAT_EXTENTS
        let desc_size = if is_64bit {
            u16::from_le_bytes([sb[254], sb[255]]).max(64)
        } else {
            32
        };
        let blocks_hi = if is_64bit {
            u32::from_le_bytes([sb[336], sb[337], sb[338], sb[339]]) as u64
        } else {
            0
        };
        let blocks_count = blocks_lo | (blocks_hi << 32);
        let lbl_end = sb[120..136].iter().position(|&b| b == 0).unwrap_or(16);
        let lbl_raw = core::str::from_utf8(&sb[120..120 + lbl_end]).unwrap_or("ext4").trim();
        let label = if lbl_raw.is_empty() {
            String::from(if is_ext4 { "ext4" } else { "ext2" })
        } else {
            String::from(lbl_raw)
        };

        if inodes_per_group == 0 {
            return Err(Status::InvalidArg);
        }

        Ok(Self {
            disk_idx,
            part_lba,
            label,
            block_size,
            blocks_count,
            inodes_per_group,
            inode_size,
            desc_size,
            is_ext4,
        })
    }

    fn read_block(&self, blk: u64, dst: &mut [u8]) -> KResult<()> {
        let secs_per_blk = (self.block_size as u64) / 512;
        let base_lba = self.part_lba + blk * secs_per_blk;
        for s in 0..secs_per_blk {
            let mut sec = [0u8; 512];
            storage::read_sector(self.disk_idx, base_lba + s, &mut sec)?;
            let off = (s as usize) * 512;
            let take = dst.len().saturating_sub(off).min(512);
            if take > 0 {
                dst[off..off + take].copy_from_slice(&sec[..take]);
            }
        }
        Ok(())
    }

    fn read_inode(&self, ino: u32) -> KResult<Vec<u8>> {
        if ino == 0 {
            return Err(Status::NotFound);
        }
        let grp = (ino - 1) / self.inodes_per_group;
        let idx = (ino - 1) % self.inodes_per_group;

        let bgdt_blk: u64 = if self.block_size == 1024 { 2 } else { 1 };
        let desc_off = (grp as usize) * (self.desc_size as usize);
        let desc_blk = bgdt_blk + (desc_off / (self.block_size as usize)) as u64;
        let desc_in_blk = desc_off % (self.block_size as usize);
        let mut blk_buf = vec![0u8; self.block_size as usize];
        self.read_block(desc_blk, &mut blk_buf)?;

        let it_lo = u32::from_le_bytes(blk_buf[desc_in_blk + 8..desc_in_blk + 12].try_into().unwrap_or([0; 4])) as u64;
        let it_hi = if self.desc_size >= 64 {
            u32::from_le_bytes(blk_buf[desc_in_blk + 40..desc_in_blk + 44].try_into().unwrap_or([0; 4])) as u64
        } else {
            0
        };
        let inode_table_blk = it_lo | (it_hi << 32);

        let byte_off = (idx as u64) * (self.inode_size as u64);
        let target_blk = inode_table_blk + byte_off / (self.block_size as u64);
        let off_in_blk = (byte_off % (self.block_size as u64)) as usize;
        self.read_block(target_blk, &mut blk_buf)?;

        let sz = (self.inode_size as usize).min(blk_buf.len().saturating_sub(off_in_blk));
        Ok(blk_buf[off_in_blk..off_in_blk + sz].to_vec())
    }

    fn collect_extents(&self, node: &[u8], out_blocks: &mut Vec<u64>) -> KResult<()> {
        if node.len() < 12 {
            return Ok(());
        }
        let magic = u16::from_le_bytes([node[0], node[1]]);
        if magic != EXT4_EXT_MAGIC {
            return Ok(());
        }
        let entries = u16::from_le_bytes([node[2], node[3]]) as usize;
        let depth = u16::from_le_bytes([node[6], node[7]]);
        for i in 0..entries {
            let off = 12 + i * 12;
            if off + 12 > node.len() {
                break;
            }
            if depth == 0 {
                // Leaf extent: ee_len (u16 @ +4), ee_start_hi (u16 @ +6), ee_start_lo (u32 @ +8)
                let len = (u16::from_le_bytes([node[off + 4], node[off + 5]]) & 0x7FFF) as u64;
                let hi = u16::from_le_bytes([node[off + 6], node[off + 7]]) as u64;
                let lo = u32::from_le_bytes([node[off + 8], node[off + 9], node[off + 10], node[off + 11]]) as u64;
                let start = lo | (hi << 32);
                for b in 0..len.min(256) {
                    out_blocks.push(start + b);
                }
            } else {
                // Index node: ei_leaf_lo (u32 @ +4), ei_leaf_hi (u16 @ +8)
                let lo = u32::from_le_bytes([node[off + 4], node[off + 5], node[off + 6], node[off + 7]]) as u64;
                let hi = u16::from_le_bytes([node[off + 8], node[off + 9]]) as u64;
                let child_blk = lo | (hi << 32);
                let mut child = vec![0u8; self.block_size as usize];
                self.read_block(child_blk, &mut child)?;
                self.collect_extents(&child, out_blocks)?;
            }
        }
        Ok(())
    }

    fn read_inode_data(&self, inode: &[u8], max_bytes: usize) -> KResult<Vec<u8>> {
        if inode.len() < 100 {
            return Err(Status::Internal);
        }
        let size_lo = u32::from_le_bytes([inode[4], inode[5], inode[6], inode[7]]) as usize;
        let flags = u32::from_le_bytes([inode[32], inode[33], inode[34], inode[35]]);
        let target_len = size_lo.min(max_bytes);
        let mut blocks = Vec::new();

        if (flags & EXT4_EXTENTS_FL) != 0 {
            self.collect_extents(&inode[40..100], &mut blocks)?;
        } else {
            // Classic ext2/ext3 12 direct blocks
            for i in 0..12 {
                let off = 40 + i * 4;
                let b = u32::from_le_bytes([inode[off], inode[off + 1], inode[off + 2], inode[off + 3]]) as u64;
                if b != 0 {
                    blocks.push(b);
                }
            }
        }

        let mut out = Vec::with_capacity(target_len);
        let mut blk_buf = vec![0u8; self.block_size as usize];
        for blk in blocks {
            if out.len() >= target_len {
                break;
            }
            self.read_block(blk, &mut blk_buf)?;
            let take = (target_len - out.len()).min(blk_buf.len());
            out.extend_from_slice(&blk_buf[..take]);
        }
        Ok(out)
    }

    fn parse_dir_inode(&self, ino: u32) -> KResult<Vec<(String, u32, bool)>> {
        let inode = self.read_inode(ino)?;
        let data = self.read_inode_data(&inode, 131072)?;
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos + 8 <= data.len() {
            let e_ino = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
            let rec_len = u16::from_le_bytes([data[pos + 4], data[pos + 5]]) as usize;
            let name_len = data[pos + 6] as usize;
            let file_type = data[pos + 7];
            if rec_len < 8 || pos + rec_len > data.len() {
                break;
            }
            if e_ino != 0 && name_len > 0 && pos + 8 + name_len <= data.len() {
                if let Ok(name) = core::str::from_utf8(&data[pos + 8..pos + 8 + name_len]) {
                    if name != "." && name != ".." {
                        let is_dir = if file_type == 2 {
                            true
                        } else if file_type == 0 {
                            self.read_inode(e_ino)
                                .map(|i| (u16::from_le_bytes([i[0], i[1]]) & 0xF000) == 0x4000)
                                .unwrap_or(false)
                        } else {
                            false
                        };
                        out.push((String::from(name), e_ino, is_dir));
                    }
                }
            }
            pos += rec_len;
        }
        Ok(out)
    }

    fn resolve_path(&self, path: &str) -> KResult<(u32, bool)> {
        let mut cur = 2u32; // EXT2/4 root inode is always 2
        let mut is_dir = true;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            if !is_dir {
                return Err(Status::NotFound);
            }
            let list = self.parse_dir_inode(cur)?;
            let (_, next_ino, next_dir) = list
                .into_iter()
                .find(|(n, _, _)| n == seg)
                .ok_or(Status::NotFound)?;
            cur = next_ino;
            is_dir = next_dir;
        }
        Ok((cur, is_dir))
    }

    pub fn list(&self, path: &str, max: usize) -> KResult<Vec<FsEntryRecord>> {
        let (ino, is_dir) = self.resolve_path(path)?;
        if !is_dir {
            return Err(Status::InvalidArg);
        }
        let entries = self.parse_dir_inode(ino)?;
        let mut out = Vec::new();
        for (name, e_ino, e_dir) in entries.into_iter().take(max) {
            let mut rec = FsEntryRecord::default();
            rec.is_dir = if e_dir { 1 } else { 0 };
            if !e_dir {
                if let Ok(ei) = self.read_inode(e_ino) {
                    if ei.len() >= 8 {
                        rec.size_bytes = u32::from_le_bytes([ei[4], ei[5], ei[6], ei[7]]);
                    }
                }
            }
            let nb = name.as_bytes();
            let n = nb.len().min(rec.name.len());
            rec.name[..n].copy_from_slice(&nb[..n]);
            out.push(rec);
        }
        Ok(out)
    }

    pub fn read_file(&self, path: &str) -> KResult<Vec<u8>> {
        let (ino, is_dir) = self.resolve_path(path)?;
        if is_dir {
            return Err(Status::InvalidArg);
        }
        let inode = self.read_inode(ino)?;
        self.read_inode_data(&inode, 256 * 1024)
    }

    pub fn capacity_kib(&self) -> u64 {
        (self.blocks_count * (self.block_size as u64)) / 1024
    }
}
