//! SSD & Flash Wear-Leveling Engine for **ZirvFS v1.0**.
//!
//! Tracks per-block write counts and per-64 KiB erase-group wear cycles, drives
//! **Dynamic Wear Leveling** (selecting minimum-wear free blocks), triggers
//! **Static Wear Leveling** (migrating cold data off low-wear blocks), and tracks
//! batched **TRIM / Discard** reclamation + Write Amplification Factor (`WAF`).

use alloc::vec;
use alloc::vec::Vec;
use zirvos_abi::FsWearStats;

/// 16 × 4 KiB blocks = 64 KiB erase-group granularity (mirrors NAND flash erase blocks).
pub const BLOCKS_PER_ERASE_GROUP: usize = 16;

/// Wear spread threshold (`max_wear - min_wear`) before static wear leveling migrates cold data.
pub const STATIC_WEAR_THRESHOLD: u32 = 3;

/// Rated endurance scale for health percentage visualization.
const RATED_CYCLES: u32 = 3000;

pub struct WearEngine {
    block_writes: Vec<u32>,
    erase_group_cycles: Vec<u32>,
    pub logical_writes: u64,
    pub physical_writes: u64,
    pub static_migrations: u32,
    pub trim_reclaimed: u32,
}

impl WearEngine {
    pub fn new(total_blocks: usize) -> Self {
        let groups = (total_blocks + BLOCKS_PER_ERASE_GROUP - 1) / BLOCKS_PER_ERASE_GROUP;
        Self {
            block_writes: vec![0u32; total_blocks],
            erase_group_cycles: vec![0u32; groups.max(1)],
            logical_writes: 0,
            physical_writes: 0,
            static_migrations: 0,
            trim_reclaimed: 0,
        }
    }

    #[inline]
    pub fn block_wear(&self, blk: usize) -> u32 {
        self.block_writes.get(blk).copied().unwrap_or(0)
    }

    pub fn record_logical_write(&mut self, blocks: u64) {
        self.logical_writes = self.logical_writes.saturating_add(blocks);
    }

    pub fn record_physical_write(&mut self, blk: usize) {
        self.physical_writes = self.physical_writes.saturating_add(1);
        if blk < self.block_writes.len() {
            self.block_writes[blk] = self.block_writes[blk].saturating_add(1);
            let eg = blk / BLOCKS_PER_ERASE_GROUP;
            if eg < self.erase_group_cycles.len() {
                self.erase_group_cycles[eg] = self.erase_group_cycles[eg].saturating_add(1);
            }
        }
    }

    pub fn record_trim_reclaim(&mut self, count: u32) {
        self.trim_reclaimed = self.trim_reclaimed.saturating_add(count);
    }

    pub fn record_static_migration(&mut self) {
        self.static_migrations = self.static_migrations.saturating_add(1);
    }

    /// Compute `(min_wear, max_wear)` across all non-superblock data blocks (`2..N-2`).
    pub fn data_wear_bounds(&self) -> (u32, u32) {
        let n = self.block_writes.len();
        if n <= 4 {
            return (0, 0);
        }
        let mut min_w = u32::MAX;
        let mut max_w = 0u32;
        for &w in &self.block_writes[2..n - 2] {
            if w < min_w {
                min_w = w;
            }
            if w > max_w {
                max_w = w;
            }
        }
        (if min_w == u32::MAX { 0 } else { min_w }, max_w)
    }

    pub fn needs_static_leveling(&self) -> bool {
        let (min_w, max_w) = self.data_wear_bounds();
        max_w.saturating_sub(min_w) >= STATIC_WEAR_THRESHOLD
    }

    pub fn stats(&self, pending_trim: u32) -> FsWearStats {
        let n = self.block_writes.len();
        let data_slice = if n > 4 { &self.block_writes[2..n - 2] } else { &self.block_writes[..] };

        let mut min_w = u32::MAX;
        let mut max_w = 0u32;
        let mut sum: u64 = 0;
        for &w in data_slice {
            if w < min_w {
                min_w = w;
            }
            if w > max_w {
                max_w = w;
            }
            sum += w as u64;
        }
        if min_w == u32::MAX {
            min_w = 0;
        }

        let avg_x100 = if !data_slice.is_empty() {
            ((sum * 100) / (data_slice.len() as u64)) as u32
        } else {
            0
        };

        let waf_x100 = if self.logical_writes > 0 {
            ((self.physical_writes * 100) / self.logical_writes) as u32
        } else {
            100
        };

        let used_pct = (avg_x100 / RATED_CYCLES).min(99);
        let health_pct = (100u32.saturating_sub(used_pct)) as u8;

        // 8-bucket histogram over erase groups
        let mut histogram = [0u32; 8];
        let eg_max = self.erase_group_cycles.iter().copied().max().unwrap_or(0).max(1);
        for &c in &self.erase_group_cycles {
            let b = (((c as u64) * 7) / (eg_max as u64)).min(7) as usize;
            histogram[b] += 1;
        }

        FsWearStats {
            total_blocks: n as u32,
            erase_groups: self.erase_group_cycles.len() as u32,
            min_wear: min_w,
            max_wear: max_w,
            avg_wear_x100: avg_x100,
            wear_delta: max_w.saturating_sub(min_w),
            logical_writes: self.logical_writes,
            physical_writes: self.physical_writes,
            waf_x100,
            static_migrations: self.static_migrations,
            trim_reclaimed: self.trim_reclaimed,
            pending_trim,
            health_pct,
            _pad: [0; 3],
            histogram,
        }
    }
}
