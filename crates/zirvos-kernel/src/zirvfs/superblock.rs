//! 4-Way Mirrored Atomic Uberblock / Superblock Ring for **ZirvFS v2.0**
//! (backwards-compatible with v1.0).
//!
//! Stores 4 redundant superblock replicas spanning outer-track (Blocks `0`, `1`)
//! and inner-track (Blocks `N-2`, `N-1`) cylinders. Supports raw whole disks,
//! GPT partition slices (`base_lba`), and zero-copy read-only memory images
//! (`rootfs.zirvfs` loaded from the bootable OS ISO).

use super::checksum::crc32c;
use crate::drivers::storage::{self, BLOCK_SIZE, SECTORS_PER_BLOCK, SECTOR_SIZE};
use zirvos_abi::status::{KResult, Status};

pub const ZIRVFS_MAGIC: [u8; 8] = *b"ZIRVFS1\0";
pub const ZIRVFS_FORMAT_VER_V1: u32 = 1;
pub const ZIRVFS_FORMAT_VER: u32 = 2;
pub const ZIRVFS_DEFAULT_KDF_ITERS: u32 = 2048;

/// Unified backing store abstraction for ZirvFS v2.0 volumes.
#[derive(Debug, Clone, Copy)]
pub enum BlockBackend {
    /// Physical or RAM block device starting at `base_lba` (0 = whole disk, >0 = GPT partition).
    DiskSlice { disk_idx: usize, base_lba: u64 },
    /// Zero-copy read-only memory image (e.g., sealed `\boot\rootfs.zirvfs` from OS ISO in HHDM).
    MemoryRo { virt_addr: usize, byte_len: usize },
}

impl BlockBackend {
    pub fn disk_index(&self) -> Option<usize> {
        match *self {
            Self::DiskSlice { disk_idx, .. } => Some(disk_idx),
            Self::MemoryRo { .. } => None,
        }
    }

    pub fn base_lba(&self) -> u64 {
        match *self {
            Self::DiskSlice { base_lba, .. } => base_lba,
            Self::MemoryRo { .. } => 0,
        }
    }

    pub fn is_memory_ro(&self) -> bool {
        matches!(self, Self::MemoryRo { .. })
    }

    pub fn read_block(&self, block_idx: u64, out: &mut [u8; BLOCK_SIZE]) -> KResult<()> {
        match *self {
            Self::DiskSlice { disk_idx, base_lba } => {
                let start_lba = base_lba
                    .checked_add(block_idx.checked_mul(SECTORS_PER_BLOCK).ok_or(Status::OutOfRange)?)
                    .ok_or(Status::OutOfRange)?;
                let mut sec = [0u8; SECTOR_SIZE];
                for s in 0..SECTORS_PER_BLOCK {
                    storage::read_sector(disk_idx, start_lba + s, &mut sec)?;
                    let off = (s as usize) * SECTOR_SIZE;
                    out[off..off + SECTOR_SIZE].copy_from_slice(&sec);
                }
                Ok(())
            }
            Self::MemoryRo { virt_addr, byte_len } => {
                let byte_off = (block_idx as usize)
                    .checked_mul(BLOCK_SIZE)
                    .ok_or(Status::OutOfRange)?;
                let end = byte_off.checked_add(BLOCK_SIZE).ok_or(Status::OutOfRange)?;
                if end > byte_len {
                    return Err(Status::OutOfRange);
                }
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        (virt_addr + byte_off) as *const u8,
                        out.as_mut_ptr(),
                        BLOCK_SIZE,
                    );
                }
                Ok(())
            }
        }
    }

    pub fn write_block(&self, block_idx: u64, src: &[u8; BLOCK_SIZE]) -> KResult<()> {
        match *self {
            Self::DiskSlice { disk_idx, base_lba } => {
                let start_lba = base_lba
                    .checked_add(block_idx.checked_mul(SECTORS_PER_BLOCK).ok_or(Status::OutOfRange)?)
                    .ok_or(Status::OutOfRange)?;
                let mut sec = [0u8; SECTOR_SIZE];
                for s in 0..SECTORS_PER_BLOCK {
                    let off = (s as usize) * SECTOR_SIZE;
                    sec.copy_from_slice(&src[off..off + SECTOR_SIZE]);
                    storage::write_sector(disk_idx, start_lba + s, &sec)?;
                }
                Ok(())
            }
            Self::MemoryRo { .. } => Err(Status::ReadOnly),
        }
    }

    pub fn discard_block(&self, block_idx: u64) -> KResult<()> {
        match *self {
            Self::DiskSlice { disk_idx, base_lba } => {
                if base_lba == 0 {
                    storage::discard_block(disk_idx, block_idx)
                } else {
                    Ok(())
                }
            }
            Self::MemoryRo { .. } => Ok(()),
        }
    }

    pub fn flush(&self) -> KResult<()> {
        match *self {
            Self::DiskSlice { disk_idx, .. } => storage::flush_disk(disk_idx),
            Self::MemoryRo { .. } => Ok(()),
        }
    }
}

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
    // --- ZirvFS v2.0 Persistence & Security Extensions ---
    pub vol_flags: u32,
    pub meta_start_block: u64,
    pub meta_block_count: u32,
    pub meta_byte_len: u64,
    pub meta_sha256: [u8; 32],
    pub kdf_salt: [u8; 16],
    pub key_check_tag: [u8; 16],
    pub part_lba_offset: u64,
    pub kdf_iterations: u32,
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
        // v1 prefix CRC32C
        let csum_v1 = crc32c(&blk[0..116]);
        blk[116..120].copy_from_slice(&csum_v1.to_le_bytes());

        // v2 extended persistence & encryption metadata
        blk[120..124].copy_from_slice(&self.vol_flags.to_le_bytes());
        blk[124..128].copy_from_slice(&self.meta_block_count.to_le_bytes());
        blk[128..136].copy_from_slice(&self.meta_start_block.to_le_bytes());
        blk[136..144].copy_from_slice(&self.meta_byte_len.to_le_bytes());
        blk[144..160].copy_from_slice(&self.kdf_salt);
        blk[160..176].copy_from_slice(&self.key_check_tag);
        blk[176..208].copy_from_slice(&self.meta_sha256);
        blk[208..216].copy_from_slice(&self.part_lba_offset.to_le_bytes());
        blk[216..220].copy_from_slice(&self.kdf_iterations.to_le_bytes());

        // v2 full header CRC32C
        let csum_v2 = crc32c(&blk[0..252]);
        blk[252..256].copy_from_slice(&csum_v2.to_le_bytes());
        blk
    }

    pub fn decode(blk: &[u8; BLOCK_SIZE]) -> Option<Self> {
        if blk[0..8] != ZIRVFS_MAGIC {
            return None;
        }
        let stored_v1 = u32::from_le_bytes([blk[116], blk[117], blk[118], blk[119]]);
        if crc32c(&blk[0..116]) != stored_v1 {
            return None;
        }
        let version = u32::from_le_bytes([blk[8], blk[9], blk[10], blk[11]]);
        if version != ZIRVFS_FORMAT_VER_V1 && version != ZIRVFS_FORMAT_VER {
            return None;
        }
        if version == ZIRVFS_FORMAT_VER {
            let stored_v2 = u32::from_le_bytes([blk[252], blk[253], blk[254], blk[255]]);
            if crc32c(&blk[0..252]) != stored_v2 {
                return None;
            }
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

        let (
            vol_flags,
            meta_block_count,
            meta_start_block,
            meta_byte_len,
            kdf_salt,
            key_check_tag,
            meta_sha256,
            part_lba_offset,
            kdf_iterations,
        ) = if version == ZIRVFS_FORMAT_VER {
            let vf = u32::from_le_bytes([blk[120], blk[121], blk[122], blk[123]]);
            let mbc = u32::from_le_bytes([blk[124], blk[125], blk[126], blk[127]]);
            let msb = u64::from_le_bytes([
                blk[128], blk[129], blk[130], blk[131], blk[132], blk[133], blk[134], blk[135],
            ]);
            let mbl = u64::from_le_bytes([
                blk[136], blk[137], blk[138], blk[139], blk[140], blk[141], blk[142], blk[143],
            ]);
            let mut salt = [0u8; 16];
            salt.copy_from_slice(&blk[144..160]);
            let mut tag = [0u8; 16];
            tag.copy_from_slice(&blk[160..176]);
            let mut msha = [0u8; 32];
            msha.copy_from_slice(&blk[176..208]);
            let plo = u64::from_le_bytes([
                blk[208], blk[209], blk[210], blk[211], blk[212], blk[213], blk[214], blk[215],
            ]);
            let iters = u32::from_le_bytes([blk[216], blk[217], blk[218], blk[219]]);
            (vf, mbc, msb, mbl, salt, tag, msha, plo, iters)
        } else {
            (0, 0, 0, 0, [0; 16], [0; 16], [0; 32], 0, 0)
        };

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
            vol_flags,
            meta_start_block,
            meta_block_count,
            meta_byte_len,
            meta_sha256,
            kdf_salt,
            key_check_tag,
            part_lba_offset,
            kdf_iterations,
        })
    }

    /// Commit this uberblock atomically to the rotating outer+inner ring slot pair.
    pub fn commit_ring_backend(&self, backend: BlockBackend) -> KResult<u32> {
        let slots = Self::slot_blocks(self.total_blocks);
        let raw = self.encode();
        let primary_slot = (self.txg % 4) as usize;
        let mirror_slot = (primary_slot + 2) % 4;
        backend.write_block(slots[primary_slot], &raw)?;
        backend.write_block(slots[mirror_slot], &raw)?;
        backend.flush()?;
        Ok(primary_slot as u32)
    }

    /// Probe all 4 mirrored superblock slots on `backend` and return the highest valid CRC32C uberblock.
    pub fn probe_highest_backend(backend: BlockBackend, total_blocks: u64) -> Option<(Self, u32)> {
        if total_blocks < 8 {
            return None;
        }
        let slots = Self::slot_blocks(total_blocks);
        let mut best: Option<(Self, u32)> = None;
        let mut buf = [0u8; BLOCK_SIZE];
        for (idx, &blk_no) in slots.iter().enumerate() {
            if backend.read_block(blk_no, &mut buf).is_ok() {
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
