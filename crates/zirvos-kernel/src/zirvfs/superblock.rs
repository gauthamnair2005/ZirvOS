//! 4-Way Mirrored Atomic Uberblock / Superblock Ring for **ZirvFS v1.0**.
//!
//! Stores 4 redundant superblock replicas spanning both outer-track (Blocks `0`, `1`)
//! and inner-track (Blocks `N-2`, `N-1`) cylinders. Each atomic Transaction Group (`txg`)
//! commit rotates slots after all CoW data + parity/mirror writes have flushed, ensuring
//! crash-consistent rollback to the highest valid CRC32C-verified `txg`.

use super::checksum::crc32c;
use crate::drivers::storage::{self, BLOCK_SIZE};
use zirvos_abi::status::KResult;

pub const ZIRVFS_MAGIC: [u8; 8] = *b"ZIRVFS1\0";
pub const ZIRVFS_FORMAT_VER: u32 = 1;

#[derive(Debug, Clone, Copy)]
pub struct Uberblock {
    pub version: u32,
    pub txg: u64,
    pub total_blocks: u64,
    pub active_commit_id: u32,
    pub redundancy: u8,
    pub media_profile: u8,
    pub root_merkle: [u8; 32],
    pub active_branch: [u8; 24],
    pub volume_label: [u8; 24],
}

impl Uberblock {
    pub fn slot_blocks(total_blocks: u64) -> [u64; 4] {
        [
            0,
            1,
            total_blocks.saturating_sub(2),
            total_blocks.saturating_sub(1),
        ]
    }

    pub fn encode(&self) -> [u8; BLOCK_SIZE] {
        let mut blk = [0u8; BLOCK_SIZE];
        blk[0..8].copy_from_slice(&ZIRVFS_MAGIC);
        blk[8..12].copy_from_slice(&self.version.to_le_bytes());
        blk[12..16].copy_from_slice(&self.active_commit_id.to_le_bytes());
        blk[16..24].copy_from_slice(&self.txg.to_le_bytes());
        blk[24..32].copy_from_slice(&self.total_blocks.to_le_bytes());
        blk[32] = self.redundancy;
        blk[33] = self.media_profile;
        blk[36..68].copy_from_slice(&self.root_merkle);
        blk[68..92].copy_from_slice(&self.active_branch);
        blk[92..116].copy_from_slice(&self.volume_label);
        let csum = crc32c(&blk[0..116]);
        blk[116..120].copy_from_slice(&csum.to_le_bytes());
        blk
    }

    pub fn decode(blk: &[u8; BLOCK_SIZE]) -> Option<Self> {
        if blk[0..8] != ZIRVFS_MAGIC {
            return None;
        }
        let stored_crc = u32::from_le_bytes([blk[116], blk[117], blk[118], blk[119]]);
        if crc32c(&blk[0..116]) != stored_crc {
            return None;
        }
        let version = u32::from_le_bytes([blk[8], blk[9], blk[10], blk[11]]);
        if version != ZIRVFS_FORMAT_VER {
            return None;
        }
        let active_commit_id = u32::from_le_bytes([blk[12], blk[13], blk[14], blk[15]]);
        let txg = u64::from_le_bytes([
            blk[16], blk[17], blk[18], blk[19], blk[20], blk[21], blk[22], blk[23],
        ]);
        let total_blocks = u64::from_le_bytes([
            blk[24], blk[25], blk[26], blk[27], blk[28], blk[29], blk[30], blk[31],
        ]);
        let mut root_merkle = [0u8; 32];
        root_merkle.copy_from_slice(&blk[36..68]);
        let mut active_branch = [0u8; 24];
        active_branch.copy_from_slice(&blk[68..92]);
        let mut volume_label = [0u8; 24];
        volume_label.copy_from_slice(&blk[92..116]);

        Some(Self {
            version,
            txg,
            total_blocks,
            active_commit_id,
            redundancy: blk[32],
            media_profile: blk[33],
            root_merkle,
            active_branch,
            volume_label,
        })
    }

    /// Commit this uberblock atomically to the rotating outer+inner ring slot pair.
    pub fn commit_ring(&self, disk_idx: usize) -> KResult<u32> {
        let slots = Self::slot_blocks(self.total_blocks);
        let raw = self.encode();
        let primary_slot = (self.txg % 4) as usize;
        // Mirror to opposite cylinder pair (outer <-> inner) for dual-zone superblock survival
        let mirror_slot = (primary_slot + 2) % 4;
        storage::write_block(disk_idx, slots[primary_slot], &raw)?;
        storage::write_block(disk_idx, slots[mirror_slot], &raw)?;
        storage::flush_disk(disk_idx)?;
        Ok(primary_slot as u32)
    }

    /// Probe all 4 mirrored superblock slots and return the highest valid CRC32C uberblock.
    pub fn probe_highest(disk_idx: usize, total_blocks: u64) -> Option<(Self, u32)> {
        if total_blocks < 16 {
            return None;
        }
        let slots = Self::slot_blocks(total_blocks);
        let mut best: Option<(Self, u32)> = None;
        let mut buf = [0u8; BLOCK_SIZE];
        for (idx, &blk_no) in slots.iter().enumerate() {
            if storage::read_block(disk_idx, blk_no, &mut buf).is_ok() {
                if let Some(ub) = Self::decode(&buf) {
                    if best.map(|(b, _)| ub.txg > b.txg).unwrap_or(true) {
                        best = Some((ub, idx as u32));
                    }
                }
            }
        }
        best
    }
}
