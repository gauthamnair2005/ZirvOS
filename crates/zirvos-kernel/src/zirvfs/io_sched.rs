//! HDD-Optimized I/O Scheduler (C-LOOK Elevator + CoW Extent Coalescing + Adaptive Read-Ahead)
//! for **ZirvFS v2.0**.

use alloc::vec::Vec;
use super::superblock::BlockBackend;
use crate::drivers::storage::{BLOCK_SIZE, SECTORS_PER_BLOCK};
use zirvos_abi::status::KResult;
use zirvos_abi::{FsIoStats, FsMediaProfile};

const CACHE_SLOTS: usize = 64;
const READAHEAD_BLOCKS: u64 = 3;

struct CacheSlot {
    valid: bool,
    block: u64,
    stamp: u64,
    prefetched: bool,
    data: [u8; BLOCK_SIZE],
}

impl CacheSlot {
    const fn empty() -> Self {
        Self {
            valid: false,
            block: 0,
            stamp: 0,
            prefetched: false,
            data: [0; BLOCK_SIZE],
        }
    }
}

struct PendingWrite {
    block: u64,
    data: [u8; BLOCK_SIZE],
}

pub struct IoScheduler {
    cache: Vec<CacheSlot>,
    clock: u64,
    pending_writes: Vec<PendingWrite>,
    head_lba: u64,
    last_read_block: Option<u64>,
    pub dispatched_reads: u64,
    pub dispatched_writes: u64,
    pub coalesced_extents: u64,
    pub sequential_writes: u64,
    pub random_writes: u64,
    pub raw_seek_sectors: u64,
    pub opt_seek_sectors: u64,
    pub cache_hits: u32,
    pub cache_misses: u32,
    pub readahead_prefetches: u32,
    pub readahead_hits: u32,
}

impl IoScheduler {
    pub fn new() -> Self {
        let mut cache = Vec::with_capacity(CACHE_SLOTS);
        for _ in 0..CACHE_SLOTS {
            cache.push(CacheSlot::empty());
        }
        Self {
            cache,
            clock: 1,
            pending_writes: Vec::new(),
            head_lba: 0,
            last_read_block: None,
            dispatched_reads: 0,
            dispatched_writes: 0,
            coalesced_extents: 0,
            sequential_writes: 0,
            random_writes: 0,
            raw_seek_sectors: 0,
            opt_seek_sectors: 0,
            cache_hits: 0,
            cache_misses: 0,
            readahead_prefetches: 0,
            readahead_hits: 0,
        }
    }

    fn cache_lookup(&mut self, block: u64) -> Option<[u8; BLOCK_SIZE]> {
        for slot in &mut self.cache {
            if slot.valid && slot.block == block {
                self.clock += 1;
                slot.stamp = self.clock;
                self.cache_hits = self.cache_hits.saturating_add(1);
                if slot.prefetched {
                    self.readahead_hits = self.readahead_hits.saturating_add(1);
                    slot.prefetched = false;
                }
                return Some(slot.data);
            }
        }
        None
    }

    fn cache_insert(&mut self, block: u64, data: &[u8; BLOCK_SIZE], prefetched: bool) {
        self.clock += 1;
        let mut victim = 0usize;
        let mut oldest = u64::MAX;
        for (i, slot) in self.cache.iter().enumerate() {
            if slot.valid && slot.block == block {
                victim = i;
                break;
            }
            if !slot.valid {
                victim = i;
                break;
            }
            if slot.stamp < oldest {
                oldest = slot.stamp;
                victim = i;
            }
        }
        let s = &mut self.cache[victim];
        s.valid = true;
        s.block = block;
        s.stamp = self.clock;
        s.prefetched = prefetched;
        s.data.copy_from_slice(data);
    }

    pub fn invalidate_block(&mut self, block: u64) {
        for slot in &mut self.cache {
            if slot.valid && slot.block == block {
                slot.valid = false;
            }
        }
    }

    pub fn queue_write(&mut self, block: u64, data: [u8; BLOCK_SIZE]) {
        self.cache_insert(block, &data, false);
        for pw in &mut self.pending_writes {
            if pw.block == block {
                pw.data = data;
                return;
            }
        }
        self.pending_writes.push(PendingWrite { block, data });
    }

    pub fn flush_writes(
        &mut self,
        backend: BlockBackend,
        profile: FsMediaProfile,
    ) -> KResult<usize> {
        if self.pending_writes.is_empty() {
            return Ok(0);
        }

        let mut fifo_head = self.head_lba;
        for pw in &self.pending_writes {
            let lba = pw.block * SECTORS_PER_BLOCK;
            self.raw_seek_sectors = self.raw_seek_sectors.saturating_add(fifo_head.abs_diff(lba));
            fifo_head = lba + SECTORS_PER_BLOCK;
        }

        let use_clook = matches!(profile, FsMediaProfile::HddRotational | FsMediaProfile::Hybrid);
        if use_clook && self.pending_writes.len() > 1 {
            let cur_blk = self.head_lba / SECTORS_PER_BLOCK;
            self.pending_writes.sort_unstable_by_key(|pw| {
                if pw.block >= cur_blk {
                    (0u8, pw.block)
                } else {
                    (1u8, pw.block)
                }
            });
        }

        let count = self.pending_writes.len();
        let mut prev_blk: Option<u64> = None;
        let mut in_coalesced_run = false;

        let batch = core::mem::take(&mut self.pending_writes);
        for pw in batch {
            let lba = pw.block * SECTORS_PER_BLOCK;
            self.opt_seek_sectors = self.opt_seek_sectors.saturating_add(self.head_lba.abs_diff(lba));
            self.head_lba = lba + SECTORS_PER_BLOCK;

            if let Some(pb) = prev_blk {
                if pw.block == pb + 1 {
                    self.sequential_writes += 1;
                    if !in_coalesced_run {
                        self.coalesced_extents += 1;
                        in_coalesced_run = true;
                    }
                } else {
                    self.random_writes += 1;
                    in_coalesced_run = false;
                }
            } else {
                self.sequential_writes += 1;
            }
            prev_blk = Some(pw.block);

            backend.write_block(pw.block, &pw.data)?;
            self.dispatched_writes += 1;
        }

        backend.flush()?;
        Ok(count)
    }

    pub fn read_block(
        &mut self,
        backend: BlockBackend,
        block: u64,
        total_blocks: u64,
        profile: FsMediaProfile,
        bypass_cache: bool,
    ) -> KResult<[u8; BLOCK_SIZE]> {
        if !bypass_cache {
            for pw in &self.pending_writes {
                if pw.block == block {
                    return Ok(pw.data);
                }
            }
            if let Some(hit) = self.cache_lookup(block) {
                self.last_read_block = Some(block);
                return Ok(hit);
            }
        }

        self.cache_misses = self.cache_misses.saturating_add(1);
        let lba = block * SECTORS_PER_BLOCK;
        let delta = self.head_lba.abs_diff(lba);
        self.raw_seek_sectors = self.raw_seek_sectors.saturating_add(delta);
        self.opt_seek_sectors = self.opt_seek_sectors.saturating_add(delta);
        self.head_lba = lba + SECTORS_PER_BLOCK;

        let mut buf = [0u8; BLOCK_SIZE];
        backend.read_block(block, &mut buf)?;
        self.dispatched_reads += 1;
        if !bypass_cache {
            self.cache_insert(block, &buf, false);
        }

        let sequential_stride = self.last_read_block.map(|p| block == p + 1).unwrap_or(false);
        self.last_read_block = Some(block);
        if !bypass_cache
            && sequential_stride
            && !backend.is_memory_ro()
            && matches!(profile, FsMediaProfile::HddRotational | FsMediaProfile::Hybrid)
        {
            for step in 1..=READAHEAD_BLOCKS {
                let next_blk = block + step;
                if next_blk >= total_blocks.saturating_sub(2) {
                    break;
                }
                let already = self.cache.iter().any(|s| s.valid && s.block == next_blk);
                if !already {
                    let mut pf = [0u8; BLOCK_SIZE];
                    if backend.read_block(next_blk, &mut pf).is_ok() {
                        self.cache_insert(next_blk, &pf, true);
                        self.readahead_prefetches = self.readahead_prefetches.saturating_add(1);
                        self.dispatched_reads += 1;
                        self.head_lba = (next_blk + 1) * SECTORS_PER_BLOCK;
                    }
                }
            }
        }

        Ok(buf)
    }

    pub fn inject_raw_bitrot(&mut self, backend: BlockBackend, block: u64) -> KResult<u64> {
        self.invalidate_block(block);
        let mut raw = [0u8; BLOCK_SIZE];
        backend.read_block(block, &mut raw)?;
        raw[0] ^= 0xFF;
        raw[17] ^= 0xA5;
        raw[64] ^= 0x5A;
        backend.write_block(block, &raw)?;
        backend.flush()?;
        Ok(backend.base_lba() + block * SECTORS_PER_BLOCK)
    }

    pub fn stats(
        &self,
        profile: FsMediaProfile,
        outer_allocs: u32,
        mid_allocs: u32,
        inner_allocs: u32,
    ) -> FsIoStats {
        let seek_reduction_pct = if self.raw_seek_sectors > self.opt_seek_sectors && self.raw_seek_sectors > 0 {
            (((self.raw_seek_sectors - self.opt_seek_sectors) * 100) / self.raw_seek_sectors) as u32
        } else {
            0
        };
        FsIoStats {
            media_profile: profile as u8,
            _pad: [0; 3],
            head_lba: self.head_lba,
            dispatched_reads: self.dispatched_reads,
            dispatched_writes: self.dispatched_writes,
            coalesced_extents: self.coalesced_extents,
            sequential_writes: self.sequential_writes,
            random_writes: self.random_writes,
            raw_seek_sectors: self.raw_seek_sectors,
            opt_seek_sectors: self.opt_seek_sectors,
            seek_reduction_pct,
            cache_hits: self.cache_hits,
            cache_misses: self.cache_misses,
            readahead_prefetches: self.readahead_prefetches,
            readahead_hits: self.readahead_hits,
            outer_zone_allocs: outer_allocs,
            mid_zone_allocs: mid_allocs,
            inner_zone_allocs: inner_allocs,
        }
    }
}
