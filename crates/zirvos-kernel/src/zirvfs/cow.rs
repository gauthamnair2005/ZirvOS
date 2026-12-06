//! Copy-on-Write (CoW) Zone-Aware Block Allocator & Refcount Engine for **ZirvFS v1.0**.
//!
//! Partitions the physical volume into 3 cylinder zones:
//! - **Outer Zone (`2..N/3`)**: Highest linear velocity on spinning HDDs — active hot data & metadata.
//! - **Mid Zone (`N/3..2N/3`)**: Redundant Mirror2 ditto blocks & warm sequential extents.
//! - **Inner Zone (`2N/3..N-2`)**: Parity stripes, cold archives & static wear-leveling targets.
//!
//! Combines O(1) CoW refcounting (for instant snapshots/branches/rollbacks), HDD contiguous
//! run allocation, SSD minimum-wear block selection, and batched TRIM reclamation.

use alloc::vec;
use alloc::vec::Vec;
use super::superblock::BlockBackend;
use super::wear::WearEngine;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::FsMediaProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockState {
    ReservedSuperblock,
    Free,
    Data,
    Mirror,
    Parity,
    Metadata,
    PendingTrim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneKind {
    OuterHot,
    MidReplica,
    InnerParityCold,
}

pub struct CowAllocator {
    total_blocks: usize,
    states: Vec<BlockState>,
    refcounts: Vec<u16>,
    outer_end: usize,
    mid_end: usize,
    cursors: [usize; 3],
    pub outer_allocs: u32,
    pub mid_allocs: u32,
    pub inner_allocs: u32,
}

impl CowAllocator {
    pub fn new(total_blocks: usize) -> Self {
        let mut states = vec![BlockState::Free; total_blocks];
        let refcounts = vec![0u16; total_blocks];

        // Reserve 4 mirrored uberblock slots: 0, 1, N-2, N-1
        if total_blocks >= 4 {
            states[0] = BlockState::ReservedSuperblock;
            states[1] = BlockState::ReservedSuperblock;
            states[total_blocks - 2] = BlockState::ReservedSuperblock;
            states[total_blocks - 1] = BlockState::ReservedSuperblock;
        }

        let usable = total_blocks.saturating_sub(4);
        let outer_end = (2 + usable / 3).min(total_blocks.saturating_sub(2));
        let mid_end = (2 + (usable * 2) / 3).min(total_blocks.saturating_sub(2));

        Self {
            total_blocks,
            states,
            refcounts,
            outer_end,
            mid_end,
            cursors: [2, outer_end, mid_end],
            outer_allocs: 0,
            mid_allocs: 0,
            inner_allocs: 0,
        }
    }

    fn zone_range(&self, zone: ZoneKind) -> (usize, usize, usize) {
        let end_usable = self.total_blocks.saturating_sub(2);
        match zone {
            ZoneKind::OuterHot => (2, self.outer_end, 0),
            ZoneKind::MidReplica => (self.outer_end, self.mid_end, 1),
            ZoneKind::InnerParityCold => (self.mid_end, end_usable, 2),
        }
    }

    fn record_zone_alloc(&mut self, blk: usize) {
        if blk < self.outer_end {
            self.outer_allocs = self.outer_allocs.saturating_add(1);
        } else if blk < self.mid_end {
            self.mid_allocs = self.mid_allocs.saturating_add(1);
        } else {
            self.inner_allocs = self.inner_allocs.saturating_add(1);
        }
    }

    /// Allocate a single CoW block in `zone` (falling back across zones if full).
    /// - `HddRotational`: picks next sequential free block from zone cursor (minimal seek).
    /// - `SsdFlash`: scans for globally lowest wear cycle block (Dynamic Wear Leveling).
    /// - `Hybrid`: picks lowest wear block within `zone`, preferring cursor adjacency on ties.
    pub fn alloc_block(
        &mut self,
        zone: ZoneKind,
        kind: BlockState,
        profile: FsMediaProfile,
        wear: &WearEngine,
        preferred_next: Option<u64>,
    ) -> KResult<u64> {
        // Fast path for contiguous sequential HDD/Hybrid extents
        if matches!(profile, FsMediaProfile::HddRotational | FsMediaProfile::Hybrid) {
            if let Some(p) = preferred_next {
                let idx = p as usize;
                if idx >= 2
                    && idx < self.total_blocks.saturating_sub(2)
                    && self.states[idx] == BlockState::Free
                {
                    let (min_w, _) = wear.data_wear_bounds();
                    // Accept contiguous block on HDD unconditionally, or on Hybrid if within +1 of min wear
                    if profile == FsMediaProfile::HddRotational || wear.block_wear(idx) <= min_w + 1 {
                        return Ok(self.claim(idx, kind));
                    }
                }
            }
        }

        let order = match zone {
            ZoneKind::OuterHot => [ZoneKind::OuterHot, ZoneKind::MidReplica, ZoneKind::InnerParityCold],
            ZoneKind::MidReplica => [ZoneKind::MidReplica, ZoneKind::InnerParityCold, ZoneKind::OuterHot],
            ZoneKind::InnerParityCold => [ZoneKind::InnerParityCold, ZoneKind::MidReplica, ZoneKind::OuterHot],
        };

        for z in order {
            let (start, end, zidx) = self.zone_range(z);
            if start >= end {
                continue;
            }
            match profile {
                FsMediaProfile::HddRotational => {
                    let len = end - start;
                    let cur = self.cursors[zidx].clamp(start, end - 1);
                    for step in 0..len {
                        let cand = start + ((cur - start + step) % len);
                        if self.states[cand] == BlockState::Free {
                            self.cursors[zidx] = start + ((cand - start + 1) % len);
                            return Ok(self.claim(cand, kind));
                        }
                    }
                }
                FsMediaProfile::SsdFlash | FsMediaProfile::Hybrid => {
                    let mut best: Option<(usize, u32)> = None;
                    let len = end - start;
                    let cur = self.cursors[zidx].clamp(start, end - 1);
                    for step in 0..len {
                        let cand = start + ((cur - start + step) % len);
                        if self.states[cand] == BlockState::Free {
                            let w = wear.block_wear(cand);
                            if best.map(|(_, bw)| w < bw).unwrap_or(true) {
                                best = Some((cand, w));
                                if w == 0 {
                                    break;
                                }
                            }
                        }
                    }
                    if let Some((cand, _)) = best {
                        self.cursors[zidx] = start + ((cand - start + 1) % len);
                        return Ok(self.claim(cand, kind));
                    }
                }
            }
        }

        Err(Status::OutOfMemory)
    }

    /// Allocate a higher-wear free block as a static wear-leveling destination for cold data.
    pub fn alloc_high_wear_target(&mut self, kind: BlockState, wear: &WearEngine) -> Option<u64> {
        let mut best: Option<(usize, u32)> = None;
        for idx in 2..self.total_blocks.saturating_sub(2) {
            if self.states[idx] == BlockState::Free {
                let w = wear.block_wear(idx);
                if best.map(|(_, bw)| w > bw).unwrap_or(true) {
                    best = Some((idx, w));
                }
            }
        }
        best.map(|(idx, _)| self.claim(idx, kind))
    }

    fn claim(&mut self, idx: usize, kind: BlockState) -> u64 {
        self.states[idx] = kind;
        self.refcounts[idx] = 1;
        self.record_zone_alloc(idx);
        idx as u64
    }

    pub fn inc_ref(&mut self, blk: u64) {
        let i = blk as usize;
        if i < self.refcounts.len() {
            self.refcounts[i] = self.refcounts[i].saturating_add(1);
        }
    }

    /// Allocate `count` contiguous free blocks (used for CoW `ZIRVMET1` metadata checkpoints).
    pub fn alloc_contiguous(&mut self, count: usize, kind: BlockState) -> KResult<u64> {
        if count == 0 {
            return Err(Status::InvalidArg);
        }
        let end_usable = self.total_blocks.saturating_sub(2);
        if end_usable <= 2 || count > end_usable - 2 {
            return Err(Status::OutOfMemory);
        }
        // Scan OuterHot -> Mid -> Inner for a contiguous free run
        let mut run_start = 2usize;
        let mut run_len = 0usize;
        for idx in 2..end_usable {
            if self.states[idx] == BlockState::Free {
                if run_len == 0 {
                    run_start = idx;
                }
                run_len += 1;
                if run_len == count {
                    for b in run_start..run_start + count {
                        self.claim(b, kind);
                    }
                    return Ok(run_start as u64);
                }
            } else {
                run_len = 0;
            }
        }
        Err(Status::OutOfMemory)
    }

    /// Reconstruct block state & refcount directly from an on-disk `ZIRVMET1` checkpoint on mount.
    pub fn mark_allocated(&mut self, blk: u64, kind: BlockState) {
        let idx = blk as usize;
        if idx >= 2 && idx < self.total_blocks.saturating_sub(2) {
            if self.states[idx] == BlockState::Free {
                self.states[idx] = kind;
                self.refcounts[idx] = 1;
            } else if !matches!(self.states[idx], BlockState::ReservedSuperblock) {
                self.refcounts[idx] = self.refcounts[idx].saturating_add(1);
            }
        }
    }

    /// Decrement CoW refcount; moves unreferenced blocks to `PendingTrim` until TXG commits.
    pub fn dec_ref(&mut self, blk: u64) {
        let i = blk as usize;
        if i < self.refcounts.len() && self.refcounts[i] > 0 {
            self.refcounts[i] -= 1;
            if self.refcounts[i] == 0
                && !matches!(self.states[i], BlockState::ReservedSuperblock | BlockState::Free)
            {
                self.states[i] = BlockState::PendingTrim;
            }
        }
    }

    /// Reclaim all `PendingTrim` blocks via hardware/RAM discard and return reclaimed count.
    pub fn flush_trim_queue(&mut self, backend: BlockBackend, wear: &mut WearEngine) -> u32 {
        let mut reclaimed = 0u32;
        for idx in 2..self.total_blocks.saturating_sub(2) {
            if self.states[idx] == BlockState::PendingTrim {
                let _ = backend.discard_block(idx as u64);
                self.states[idx] = BlockState::Free;
                reclaimed += 1;
            }
        }
        if reclaimed > 0 {
            wear.record_trim_reclaim(reclaimed);
        }
        reclaimed
    }

    pub fn counts(&self) -> (u64, u64, u64, u32) {
        let mut used = 0u64;
        let mut free = 0u64;
        let mut cow_shared = 0u64;
        let mut pending_trim = 0u32;
        for i in 0..self.total_blocks {
            match self.states[i] {
                BlockState::Free => free += 1,
                BlockState::PendingTrim => {
                    free += 1;
                    pending_trim += 1;
                }
                BlockState::ReservedSuperblock | BlockState::Metadata => used += 1,
                BlockState::Data | BlockState::Mirror | BlockState::Parity => {
                    used += 1;
                    if self.refcounts[i] > 1 {
                        cow_shared += 1;
                    }
                }
            }
        }
        (used, free, cow_shared, pending_trim)
    }
}
