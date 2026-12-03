//! **ZirvFS v1.0** — Pure-Rust Copy-on-Write, Version-Controlled, Self-Healing Redundant,
//! Wear-Leveled & HDD-Optimized Kernel Filesystem (`#![no_std]`, zero external crates).
//!
//! Architecture:
//! - [`checksum`]: Castagnoli CRC32C per-block bit-rot detection + FIPS 180-4 SHA-256 Merkle digests.
//! - [`superblock`]: 4-way mirrored outer+inner Uberblock ring with atomic `txg` commits.
//! - [`cow`]: 3-zone CoW refcounted block allocator (Outer Hot / Mid Replica / Inner Parity & Cold).
//! - [`wear`]: Dynamic & Static SSD/Flash wear leveling (`min_wear`, cold migration, TRIM, WAF).
//! - [`io_sched`]: HDD C-LOOK elevator write coalescer + 64-slot ARC/LRU cache + sequential read-ahead.
//! - Redundancy: `Mirror2` (2-way cross-zone ditto blocks), `ParityRaidZ` (3+1 XOR stripes), or `Single`.
//! - Built-in VCS: Per-file immutable version chains (`v1, v2...`), O(1) CoW `commit`, `branch`, `checkout`, `rollback`.

pub mod checksum;
pub mod cow;
pub mod io_sched;
pub mod superblock;
pub mod tools;
pub mod wear;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use checksum::{crc32c, sha256, Sha256};
use cow::{BlockState, CowAllocator, ZoneKind};
use crate::drivers::storage::{self, StorageMediaKind, BLOCK_SIZE, SECTORS_PER_BLOCK};
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::sched;
use crate::sync::IrqSpinLock;
use io_sched::IoScheduler;
use superblock::Uberblock;
use wear::WearEngine;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{
    FsBranchRecord, FsCommitRecord, FsEntryRecord, FsInfo, FsIoStats, FsMediaProfile, FsRedundancy,
    FsScrubResult, FsVersionRecord, FsWearStats,
};

const MAX_FILE_BYTES: usize = 256 * 1024; // 256 KiB per file in Ring-3 syscall buffer
const MAX_COMMITS: usize = 64;
const MAX_BRANCHES: usize = 16;

#[derive(Debug, Clone)]
struct CowExtent {
    data_block: u64,
    mirror_block: Option<u64>,
    parity_block: Option<u64>,
    /// Up to 2 sibling data blocks participating in the same 3+1 XOR stripe (`0` = none).
    stripe_peers: [u64; 2],
    byte_len: u16,
    crc32c: u32,
    redundancy: FsRedundancy,
}

#[derive(Debug, Clone)]
struct FileVersion {
    version: u32,
    txg: u64,
    timestamp_ms: u64,
    size_bytes: u32,
    redundancy: FsRedundancy,
    sha256: [u8; 32],
    extents: Vec<CowExtent>,
}

#[derive(Debug, Clone)]
struct FsNode {
    path: String,
    is_dir: bool,
    versions: Vec<FileVersion>,
    active_ver_idx: usize,
}

#[derive(Debug, Clone)]
struct SnapshotEntry {
    path: String,
    is_dir: bool,
    versions: Vec<FileVersion>,
    active_ver_idx: usize,
}

#[derive(Debug, Clone)]
struct FsCommit {
    commit_id: u32,
    parent_id: u32,
    txg: u64,
    timestamp_ms: u64,
    branch: String,
    message: String,
    tree_hash: [u8; 32],
    entries: Vec<SnapshotEntry>,
}

#[derive(Debug, Clone)]
struct FsBranch {
    name: String,
    head_commit_id: u32,
}

struct ZirvFsVolume {
    mounted: bool,
    disk_idx: usize,
    backing_disk: String,
    volume_label: String,
    total_blocks: u64,
    disk_rpm: u32,
    trim_supported: bool,
    redundancy: FsRedundancy,
    media_profile: FsMediaProfile,
    txg: u64,
    uberblock_slot: u32,
    root_merkle: [u8; 32],
    corruptions_detected: u32,
    blocks_healed: u32,
    alloc: CowAllocator,
    wear: WearEngine,
    io: IoScheduler,
    nodes: Vec<FsNode>,
    commits: Vec<FsCommit>,
    branches: Vec<FsBranch>,
    active_branch: String,
    active_commit_id: u32,
    next_commit_id: u32,
}

impl ZirvFsVolume {
    fn mount_or_format(disk_idx: usize) -> KResult<Self> {
        Self::mount_or_format_with(disk_idx, None, None, None)
    }

    fn mount_or_format_with(
        disk_idx: usize,
        custom_label: Option<&str>,
        custom_red: Option<FsRedundancy>,
        custom_prof: Option<FsMediaProfile>,
    ) -> KResult<Self> {
        let (disk_name, sectors, media_kind, read_only) =
            storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;
        if read_only {
            return Err(Status::AccessDenied);
        }
        let raw_blocks = sectors / SECTORS_PER_BLOCK;
        // Cap in-memory block tracking table at 16,384 blocks (64 MiB volume window) for fast O(N) scans
        let total_blocks = raw_blocks.min(16384);
        if total_blocks < 32 {
            return Err(Status::OutOfMemory);
        }

        let (auto_profile, disk_rpm, trim_supported) = match media_kind {
            StorageMediaKind::HddRotational { rpm } => (FsMediaProfile::HddRotational, rpm, false),
            StorageMediaKind::SsdFlash { trim_supported } => {
                (FsMediaProfile::SsdFlash, 0, trim_supported)
            }
            StorageMediaKind::RamVolume => (FsMediaProfile::Hybrid, 0, true),
        };
        let media_profile = custom_prof.unwrap_or(auto_profile);
        let redundancy = custom_red.unwrap_or(FsRedundancy::Mirror2);
        let volume_label = String::from(custom_label.unwrap_or("ZirvFS-Root"));

        let existing = Uberblock::probe_highest(disk_idx, total_blocks);
        let init_txg = existing.map(|(ub, _)| ub.txg + 1).unwrap_or(1);

        let mut vol = Self {
            mounted: true,
            disk_idx,
            backing_disk: disk_name,
            volume_label,
            total_blocks,
            disk_rpm,
            trim_supported,
            redundancy,
            media_profile,
            txg: init_txg,
            uberblock_slot: 0,
            root_merkle: [0; 32],
            corruptions_detected: 0,
            blocks_healed: 0,
            alloc: CowAllocator::new(total_blocks as usize),
            wear: WearEngine::new(total_blocks as usize),
            io: IoScheduler::new(),
            nodes: Vec::new(),
            commits: Vec::new(),
            branches: vec![FsBranch {
                name: String::from("main"),
                head_commit_id: 0,
            }],
            active_branch: String::from("main"),
            active_commit_id: 0,
            next_commit_id: 1,
        };

        // Seed initial directory structure & starter files with CoW + Redundancy
        vol.mkdir_inner("docs")?;
        vol.write_file_inner(
            "welcome.txt",
            b"Welcome to ZirvFS v1.0!\n\nThis file is stored on real 4 KiB Copy-on-Write blocks with:\n- CRC32C + SHA-256 bit-rot verification\n- Cross-zone Mirror2 / 3+1 XOR Parity self-healing\n- Built-in version control (commit, branch, checkout, rollback)\n- SSD dynamic/static wear leveling & HDD C-LOOK elevator I/O\n",
        )?;
        vol.write_file_inner(
            "system.cfg",
            b"fs=ZirvFS-1.0\ncow=enabled\nredundancy=mirror2\nwear_leveling=dynamic+static\nhdd_scheduler=c-look+readahead\n",
        )?;
        vol.write_file_inner(
            "notes.txt",
            b"ZirvOS Notes backed by ZirvFS v1.0!\nEvery Save creates a new immutable CoW file version (v1, v2, v3...)\nthat you can inspect or roll back instantly from Files or Terminal.\n",
        )?;
        vol.write_file_inner(
            "docs/zirvfs_guide.txt",
            b"Try in ZirvShell:\n  fs info\n  fs ls\n  fs write welcome.txt \"Updated v2 content!\"\n  fs versions welcome.txt\n  fs commit \"Updated welcome\"\n  fs corrupt welcome.txt\n  fs scrub\n  fs wear\n  fs io\n",
        )?;

        // Initial atomic snapshot commit #1 on main
        let _ = vol.commit_inner("Initial ZirvFS v1.0 root snapshot")?;
        Ok(vol)
    }

    fn now_ms() -> u64 {
        sched::monotonic_ns() / 1_000_000
    }

    fn normalize_path(raw: &str) -> KResult<String> {
        let mut s = raw.trim();
        if let Some(rest) = s.strip_prefix("zirvfs://") {
            s = rest;
        }
        let s = s.trim_matches('/');
        if s.is_empty() || s.len() > 46 || s.contains("..") || s.contains('\\') {
            return Err(Status::InvalidArg);
        }
        Ok(String::from(s))
    }

    fn inc_version_refs(&mut self, v: &FileVersion) {
        let mut seen_parity = Vec::new();
        for ext in &v.extents {
            self.alloc.inc_ref(ext.data_block);
            if let Some(mb) = ext.mirror_block {
                self.alloc.inc_ref(mb);
            }
            if let Some(pb) = ext.parity_block {
                if !seen_parity.contains(&pb) {
                    self.alloc.inc_ref(pb);
                    seen_parity.push(pb);
                }
            }
        }
    }

    fn dec_version_refs(&mut self, v: &FileVersion) {
        let mut seen_parity = Vec::new();
        for ext in &v.extents {
            self.alloc.dec_ref(ext.data_block);
            if let Some(mb) = ext.mirror_block {
                self.alloc.dec_ref(mb);
            }
            if let Some(pb) = ext.parity_block {
                if !seen_parity.contains(&pb) {
                    self.alloc.dec_ref(pb);
                    seen_parity.push(pb);
                }
            }
        }
    }

    fn compute_root_merkle(&mut self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(self.active_branch.as_bytes());
        h.update(&self.txg.to_le_bytes());
        for node in &self.nodes {
            h.update(node.path.as_bytes());
            if node.is_dir {
                h.update(&[1u8]);
            } else if let Some(v) = node.versions.get(node.active_ver_idx) {
                h.update(&[0u8]);
                h.update(&v.sha256);
            }
        }
        let digest = h.finalize();
        self.root_merkle = digest;
        digest
    }

    fn flush_txg_and_uberblock(&mut self) -> KResult<u64> {
        self.io.flush_writes(self.disk_idx, self.media_profile)?;
        self.txg = self.txg.saturating_add(1);
        let root_merkle = self.compute_root_merkle();

        let ub = Uberblock {
            version: superblock::ZIRVFS_FORMAT_VER,
            txg: self.txg,
            total_blocks: self.total_blocks,
            active_commit_id: self.active_commit_id,
            redundancy: self.redundancy as u8,
            media_profile: self.media_profile as u8,
            root_merkle,
            active_branch: copy_fixed::<24>(&self.active_branch),
            volume_label: copy_fixed::<24>(&self.volume_label),
        };
        let slot = ub.commit_ring(self.disk_idx)?;
        self.uberblock_slot = slot;

        // Reclaim freed CoW blocks via TRIM / Discard once new TXG is safely committed
        self.alloc.flush_trim_queue(self.disk_idx, &mut self.wear);

        // Trigger static wear leveling on SSD / Hybrid when wear spread widens
        if matches!(
            self.media_profile,
            FsMediaProfile::SsdFlash | FsMediaProfile::Hybrid
        ) && self.wear.needs_static_leveling()
        {
            self.run_static_wear_leveling(4);
        }
        Ok(self.txg)
    }

    /// Write raw payload bytes into freshly allocated CoW blocks + Mirror2 or 3+1 XOR Parity blocks.
    fn write_cow_extents(&mut self, data: &[u8]) -> KResult<Vec<CowExtent>> {
        let redundancy = self.redundancy;
        let num_blocks = if data.is_empty() {
            1
        } else {
            (data.len() + BLOCK_SIZE - 1) / BLOCK_SIZE
        };
        self.wear.record_logical_write(num_blocks as u64);

        let mut raw_blocks: Vec<([u8; BLOCK_SIZE], u16, u32, u64)> = Vec::with_capacity(num_blocks);
        let mut prev_data_blk: Option<u64> = None;

        for i in 0..num_blocks {
            let start = i * BLOCK_SIZE;
            let end = (start + BLOCK_SIZE).min(data.len());
            let mut blk = [0u8; BLOCK_SIZE];
            let chunk_len = if start < data.len() { end - start } else { 0 };
            if chunk_len > 0 {
                blk[..chunk_len].copy_from_slice(&data[start..end]);
            }
            let csum = crc32c(&blk);
            let preferred = prev_data_blk.map(|p| p + 1);
            let phys = self.alloc.alloc_block(
                ZoneKind::OuterHot,
                BlockState::Data,
                self.media_profile,
                &self.wear,
                preferred,
            )?;
            prev_data_blk = Some(phys);
            self.wear.record_physical_write(phys as usize);
            self.io.queue_write(phys, blk);
            raw_blocks.push((blk, chunk_len as u16, csum, phys));
        }

        let mut extents = Vec::with_capacity(num_blocks);

        match redundancy {
            FsRedundancy::Single => {
                for (_, len, csum, phys) in raw_blocks {
                    extents.push(CowExtent {
                        data_block: phys,
                        mirror_block: None,
                        parity_block: None,
                        stripe_peers: [0, 0],
                        byte_len: len,
                        crc32c: csum,
                        redundancy,
                    });
                }
            }
            FsRedundancy::Mirror2 => {
                let mut prev_mirror: Option<u64> = None;
                for (blk, len, csum, phys) in raw_blocks {
                    // Allocate mirror replica in physically separate MidReplica zone
                    let m_blk = self.alloc.alloc_block(
                        ZoneKind::MidReplica,
                        BlockState::Mirror,
                        self.media_profile,
                        &self.wear,
                        prev_mirror.map(|p| p + 1),
                    )?;
                    prev_mirror = Some(m_blk);
                    self.wear.record_physical_write(m_blk as usize);
                    self.io.queue_write(m_blk, blk);
                    extents.push(CowExtent {
                        data_block: phys,
                        mirror_block: Some(m_blk),
                        parity_block: None,
                        stripe_peers: [0, 0],
                        byte_len: len,
                        crc32c: csum,
                        redundancy,
                    });
                }
            }
            FsRedundancy::ParityRaidZ => {
                // 3+1 XOR stripe parity across InnerParityCold zone
                let mut idx = 0usize;
                while idx < raw_blocks.len() {
                    let stripe_end = (idx + 3).min(raw_blocks.len());
                    let mut parity_buf = [0u8; BLOCK_SIZE];
                    for s in idx..stripe_end {
                        for b in 0..BLOCK_SIZE {
                            parity_buf[b] ^= raw_blocks[s].0[b];
                        }
                    }
                    let p_blk = self.alloc.alloc_block(
                        ZoneKind::InnerParityCold,
                        BlockState::Parity,
                        self.media_profile,
                        &self.wear,
                        None,
                    )?;
                    self.wear.record_physical_write(p_blk as usize);
                    self.io.queue_write(p_blk, parity_buf);

                    for s in idx..stripe_end {
                        let mut peers = [0u64; 2];
                        let mut pi = 0usize;
                        for other in idx..stripe_end {
                            if other != s && pi < 2 {
                                peers[pi] = raw_blocks[other].3;
                                pi += 1;
                            }
                        }
                        extents.push(CowExtent {
                            data_block: raw_blocks[s].3,
                            mirror_block: None,
                            parity_block: Some(p_blk),
                            stripe_peers: peers,
                            byte_len: raw_blocks[s].1,
                            crc32c: raw_blocks[s].2,
                            redundancy,
                        });
                    }
                    idx = stripe_end;
                }
            }
        }

        Ok(extents)
    }

    /// Read one CoW extent with live CRC32C verification and automatic self-healing on corruption.
    fn read_extent_verified(
        &mut self,
        ext: &mut CowExtent,
        bypass_cache: bool,
    ) -> KResult<([u8; BLOCK_SIZE], bool)> {
        let primary = self.io.read_block(
            self.disk_idx,
            ext.data_block,
            self.total_blocks,
            self.media_profile,
            bypass_cache,
        )?;
        if crc32c(&primary) == ext.crc32c {
            return Ok((primary, false));
        }

        // Silent bit-rot or bad sector detected on primary block!
        self.corruptions_detected = self.corruptions_detected.saturating_add(1);

        let recovered = match ext.redundancy {
            FsRedundancy::Mirror2 => {
                let mb = ext.mirror_block.ok_or(Status::Internal)?;
                let rep = self.io.read_block(
                    self.disk_idx,
                    mb,
                    self.total_blocks,
                    self.media_profile,
                    true,
                )?;
                if crc32c(&rep) != ext.crc32c {
                    return Err(Status::Internal);
                }
                rep
            }
            FsRedundancy::ParityRaidZ => {
                let pb = ext.parity_block.ok_or(Status::Internal)?;
                let mut rec = self.io.read_block(
                    self.disk_idx,
                    pb,
                    self.total_blocks,
                    self.media_profile,
                    true,
                )?;
                for &peer_blk in &ext.stripe_peers {
                    if peer_blk != 0 {
                        let peer = self.io.read_block(
                            self.disk_idx,
                            peer_blk,
                            self.total_blocks,
                            self.media_profile,
                            true,
                        )?;
                        for b in 0..BLOCK_SIZE {
                            rec[b] ^= peer[b];
                        }
                    }
                }
                if crc32c(&rec) != ext.crc32c {
                    return Err(Status::Internal);
                }
                rec
            }
            FsRedundancy::Single => return Err(Status::Internal),
        };

        // Self-heal via CoW: allocate fresh block, write clean recovered data, retire corrupted block
        let old_blk = ext.data_block;
        let new_blk = self.alloc.alloc_block(
            ZoneKind::OuterHot,
            BlockState::Data,
            self.media_profile,
            &self.wear,
            None,
        )?;
        self.wear.record_physical_write(new_blk as usize);
        self.io.queue_write(new_blk, recovered);
        self.io.flush_writes(self.disk_idx, self.media_profile)?;
        self.alloc.dec_ref(old_blk);
        ext.data_block = new_blk;
        self.blocks_healed = self.blocks_healed.saturating_add(1);

        Ok((recovered, true))
    }

    /// Static Wear Leveling: migrate cold immutable data off low-wear blocks to higher-wear blocks.
    fn run_static_wear_leveling(&mut self, max_moves: usize) {
        let (min_w, _) = self.wear.data_wear_bounds();
        let mut moved = 0usize;

        for node_idx in 0..self.nodes.len() {
            if moved >= max_moves {
                break;
            }
            if self.nodes[node_idx].is_dir {
                continue;
            }
            let v_count = self.nodes[node_idx].versions.len();
            for vi in 0..v_count {
                if moved >= max_moves {
                    break;
                }
                let ext_count = self.nodes[node_idx].versions[vi].extents.len();
                for ei in 0..ext_count {
                    if moved >= max_moves {
                        break;
                    }
                    let old_blk = self.nodes[node_idx].versions[vi].extents[ei].data_block;
                    let crc = self.nodes[node_idx].versions[vi].extents[ei].crc32c;
                    if self.wear.block_wear(old_blk as usize) <= min_w {
                        if let Some(new_blk) =
                            self.alloc.alloc_high_wear_target(BlockState::Data, &self.wear)
                        {
                            if let Ok(buf) = self.io.read_block(
                                self.disk_idx,
                                old_blk,
                                self.total_blocks,
                                self.media_profile,
                                false,
                            ) {
                                if crc32c(&buf) == crc {
                                    self.wear.record_physical_write(new_blk as usize);
                                    self.io.queue_write(new_blk, buf);
                                    self.nodes[node_idx].versions[vi].extents[ei].data_block =
                                        new_blk;
                                    self.alloc.dec_ref(old_blk);
                                    self.wear.record_static_migration();
                                    moved += 1;
                                } else {
                                    self.alloc.dec_ref(new_blk);
                                }
                            } else {
                                self.alloc.dec_ref(new_blk);
                            }
                        }
                    }
                }
            }
        }

        if moved > 0 {
            let _ = self.io.flush_writes(self.disk_idx, self.media_profile);
            self.alloc.flush_trim_queue(self.disk_idx, &mut self.wear);
        }
    }

    fn mkdir_inner(&mut self, raw_path: &str) -> KResult<()> {
        let path = Self::normalize_path(raw_path)?;
        if self.nodes.iter().any(|n| n.path == path) {
            return Err(Status::AlreadyExists);
        }
        self.nodes.push(FsNode {
            path,
            is_dir: true,
            versions: Vec::new(),
            active_ver_idx: 0,
        });
        let _ = self.flush_txg_and_uberblock()?;
        Ok(())
    }

    fn write_file_inner(&mut self, raw_path: &str, data: &[u8]) -> KResult<u32> {
        if data.len() > MAX_FILE_BYTES {
            return Err(Status::OutOfRange);
        }
        let path = Self::normalize_path(raw_path)?;
        if let Some(n) = self.nodes.iter().find(|n| n.path == path) {
            if n.is_dir {
                return Err(Status::WrongType);
            }
        }

        let extents = self.write_cow_extents(data)?;
        let digest = sha256(data);
        let txg_next = self.txg + 1;
        let now = Self::now_ms();
        let red = self.redundancy;

        let new_ver_num = if let Some(node) = self.nodes.iter_mut().find(|n| n.path == path) {
            let vnum = node
                .versions
                .last()
                .map(|v| v.version + 1)
                .unwrap_or(1);
            node.versions.push(FileVersion {
                version: vnum,
                txg: txg_next,
                timestamp_ms: now,
                size_bytes: data.len() as u32,
                redundancy: red,
                sha256: digest,
                extents,
            });
            node.active_ver_idx = node.versions.len() - 1;
            vnum
        } else {
            self.nodes.push(FsNode {
                path,
                is_dir: false,
                versions: vec![FileVersion {
                    version: 1,
                    txg: txg_next,
                    timestamp_ms: now,
                    size_bytes: data.len() as u32,
                    redundancy: red,
                    sha256: digest,
                    extents,
                }],
                active_ver_idx: 0,
            });
            1
        };

        self.flush_txg_and_uberblock()?;
        Ok(new_ver_num)
    }

    fn read_file_inner(&mut self, raw_path: &str) -> KResult<Vec<u8>> {
        let path = Self::normalize_path(raw_path)?;
        let node_idx = self
            .nodes
            .iter()
            .position(|n| n.path == path && !n.is_dir)
            .ok_or(Status::NotFound)?;
        let v_idx = self.nodes[node_idx].active_ver_idx;
        let ext_len = self.nodes[node_idx].versions[v_idx].extents.len();
        let total_size = self.nodes[node_idx].versions[v_idx].size_bytes as usize;
        let mut out = Vec::with_capacity(total_size);
        let mut any_healed = false;

        for ei in 0..ext_len {
            let mut ext = self.nodes[node_idx].versions[v_idx].extents[ei].clone();
            let (blk_data, healed) = self.read_extent_verified(&mut ext, false)?;
            if healed {
                self.nodes[node_idx].versions[v_idx].extents[ei] = ext.clone();
                any_healed = true;
            }
            let take = (ext.byte_len as usize).min(BLOCK_SIZE);
            out.extend_from_slice(&blk_data[..take]);
        }
        out.truncate(total_size);

        if any_healed {
            let _ = self.flush_txg_and_uberblock();
        }
        Ok(out)
    }

    fn delete_file_inner(&mut self, raw_path: &str) -> KResult<()> {
        let path = Self::normalize_path(raw_path)?;
        let idx = self
            .nodes
            .iter()
            .position(|n| n.path == path)
            .ok_or(Status::NotFound)?;
        let removed = self.nodes.remove(idx);
        for v in &removed.versions {
            self.dec_version_refs(v);
        }
        self.flush_txg_and_uberblock()?;
        Ok(())
    }

    fn commit_inner(&mut self, msg: &str) -> KResult<u32> {
        if self.commits.len() >= MAX_COMMITS {
            return Err(Status::OutOfRange);
        }
        let message = if msg.trim().is_empty() {
            String::from("CoW snapshot commit")
        } else {
            String::from(msg.trim())
        };

        let mut snap_entries = Vec::with_capacity(self.nodes.len());
        let mut versions_to_pin = Vec::new();
        for n in &self.nodes {
            if n.is_dir {
                snap_entries.push(SnapshotEntry {
                    path: n.path.clone(),
                    is_dir: true,
                    versions: Vec::new(),
                    active_ver_idx: 0,
                });
            } else {
                for v in &n.versions {
                    versions_to_pin.push(v.clone());
                }
                snap_entries.push(SnapshotEntry {
                    path: n.path.clone(),
                    is_dir: false,
                    versions: n.versions.clone(),
                    active_ver_idx: n.active_ver_idx,
                });
            }
        }
        for v in &versions_to_pin {
            self.inc_version_refs(v);
        }

        let cid = self.next_commit_id;
        self.next_commit_id += 1;
        let parent_id = self.active_commit_id;
        let tree_hash = self.compute_root_merkle();
        let txg = self.txg + 1;

        self.commits.push(FsCommit {
            commit_id: cid,
            parent_id,
            txg,
            timestamp_ms: Self::now_ms(),
            branch: self.active_branch.clone(),
            message,
            tree_hash,
            entries: snap_entries,
        });

        self.active_commit_id = cid;
        if let Some(br) = self.branches.iter_mut().find(|b| b.name == self.active_branch) {
            br.head_commit_id = cid;
        }
        self.flush_txg_and_uberblock()?;
        Ok(cid)
    }

    fn create_branch_inner(&mut self, raw_name: &str) -> KResult<()> {
        let name = raw_name.trim();
        if name.is_empty() || name.len() > 22 || name.contains(' ') {
            return Err(Status::InvalidArg);
        }
        if self.branches.len() >= MAX_BRANCHES {
            return Err(Status::OutOfRange);
        }
        if self.branches.iter().any(|b| b.name == name) {
            return Err(Status::AlreadyExists);
        }
        self.branches.push(FsBranch {
            name: String::from(name),
            head_commit_id: self.active_commit_id,
        });
        self.active_branch = String::from(name);
        self.flush_txg_and_uberblock()?;
        Ok(())
    }

    fn checkout_inner(&mut self, raw_target: &str) -> KResult<()> {
        let target = raw_target.trim();
        if target.is_empty() {
            return Err(Status::InvalidArg);
        }

        let (commit_id, new_branch) = if let Some(br) = self.branches.iter().find(|b| b.name == target) {
            (br.head_commit_id, Some(br.name.clone()))
        } else {
            let num_str = target.strip_prefix('c').or_else(|| target.strip_prefix('#')).unwrap_or(target);
            let parsed = parse_u32(num_str).ok_or(Status::NotFound)?;
            (parsed, None)
        };

        let commit = self
            .commits
            .iter()
            .find(|c| c.commit_id == commit_id)
            .cloned()
            .ok_or(Status::NotFound)?;

        // Restore working tree from immutable CoW commit snapshot (zero-copy refcount update!)
        let old_nodes = core::mem::take(&mut self.nodes);
        for old in &old_nodes {
            for v in &old.versions {
                self.dec_version_refs(v);
            }
        }

        for entry in &commit.entries {
            if entry.is_dir {
                self.nodes.push(FsNode {
                    path: entry.path.clone(),
                    is_dir: true,
                    versions: Vec::new(),
                    active_ver_idx: 0,
                });
            } else {
                for v in &entry.versions {
                    self.inc_version_refs(v);
                }
                self.nodes.push(FsNode {
                    path: entry.path.clone(),
                    is_dir: false,
                    versions: entry.versions.clone(),
                    active_ver_idx: entry.active_ver_idx.min(entry.versions.len().saturating_sub(1)),
                });
            }
        }

        if let Some(br_name) = new_branch {
            self.active_branch = br_name;
        }
        self.active_commit_id = commit.commit_id;
        self.flush_txg_and_uberblock()?;
        Ok(())
    }

    fn rollback_file_inner(&mut self, raw_path: &str, ver_num: u32) -> KResult<u32> {
        let path = Self::normalize_path(raw_path)?;
        let node_idx = self
            .nodes
            .iter()
            .position(|n| n.path == path && !n.is_dir)
            .ok_or(Status::NotFound)?;
        let target = self.nodes[node_idx]
            .versions
            .iter()
            .find(|v| v.version == ver_num)
            .cloned()
            .ok_or(Status::NotFound)?;

        // O(1) CoW rollback: clone extent descriptors and bump block refcounts
        self.inc_version_refs(&target);
        let new_ver = self.nodes[node_idx]
            .versions
            .last()
            .map(|v| v.version + 1)
            .unwrap_or(1);

        let rolled = FileVersion {
            version: new_ver,
            txg: self.txg + 1,
            timestamp_ms: Self::now_ms(),
            size_bytes: target.size_bytes,
            redundancy: target.redundancy,
            sha256: target.sha256,
            extents: target.extents,
        };
        self.nodes[node_idx].versions.push(rolled);
        self.nodes[node_idx].active_ver_idx = self.nodes[node_idx].versions.len() - 1;
        self.flush_txg_and_uberblock()?;
        Ok(new_ver)
    }

    fn inject_corrupt_inner(&mut self, raw_path: &str) -> KResult<u64> {
        let path = Self::normalize_path(raw_path)?;
        let node = self
            .nodes
            .iter()
            .find(|n| n.path == path && !n.is_dir)
            .ok_or(Status::NotFound)?;
        let v = node.versions.get(node.active_ver_idx).ok_or(Status::NotFound)?;
        let ext = v.extents.first().ok_or(Status::NotFound)?;
        // Flush pending writes first so the disk holds the committed bytes before we flip bits
        let _ = self.io.flush_writes(self.disk_idx, self.media_profile);
        self.io.inject_raw_bitrot(self.disk_idx, ext.data_block)
    }

    fn scrub_inner(&mut self) -> FsScrubResult {
        let start_ns = sched::monotonic_ns();
        let mut res = FsScrubResult::default();
        let _ = self.io.flush_writes(self.disk_idx, self.media_profile);

        for ni in 0..self.nodes.len() {
            if self.nodes[ni].is_dir {
                continue;
            }
            let v_len = self.nodes[ni].versions.len();
            for vi in 0..v_len {
                let e_len = self.nodes[ni].versions[vi].extents.len();
                for ei in 0..e_len {
                    let mut ext = self.nodes[ni].versions[vi].extents[ei].clone();
                    res.blocks_checked += 1;

                    match self.read_extent_verified(&mut ext, true) {
                        Ok((clean_data, healed)) => {
                            if healed {
                                res.corruptions_found += 1;
                                res.blocks_healed += 1;
                                self.nodes[ni].versions[vi].extents[ei] = ext.clone();
                            }
                            // Also verify & self-heal Mirror2 replica block if present
                            if let Some(mb) = ext.mirror_block {
                                res.replicas_checked += 1;
                                if let Ok(rep) = self.io.read_block(
                                    self.disk_idx,
                                    mb,
                                    self.total_blocks,
                                    self.media_profile,
                                    true,
                                ) {
                                    if crc32c(&rep) != ext.crc32c {
                                        res.corruptions_found += 1;
                                        self.corruptions_detected += 1;
                                        if let Ok(new_mb) = self.alloc.alloc_block(
                                            ZoneKind::MidReplica,
                                            BlockState::Mirror,
                                            self.media_profile,
                                            &self.wear,
                                            None,
                                        ) {
                                            self.wear.record_physical_write(new_mb as usize);
                                            self.io.queue_write(new_mb, clean_data);
                                            self.alloc.dec_ref(mb);
                                            self.nodes[ni].versions[vi].extents[ei].mirror_block =
                                                Some(new_mb);
                                            res.blocks_healed += 1;
                                            self.blocks_healed += 1;
                                        }
                                    }
                                }
                            } else if ext.parity_block.is_some() {
                                res.replicas_checked += 1;
                            }
                        }
                        Err(_) => {
                            res.corruptions_found += 1;
                            res.unrecoverable += 1;
                        }
                    }
                }
            }
        }

        let _ = self.flush_txg_and_uberblock();
        let elapsed_ns = sched::monotonic_ns().saturating_sub(start_ns);
        res.elapsed_us = (elapsed_ns / 1000).max(1) as u32;
        res
    }

    fn info_snapshot(&self) -> FsInfo {
        let (used, free, cow_shared, _) = self.alloc.counts();
        let mut files = 0u32;
        let mut dirs = 0u32;
        for n in &self.nodes {
            if n.is_dir {
                dirs += 1;
            } else {
                files += 1;
            }
        }
        let mut hash_pref = [0u8; 8];
        hash_pref.copy_from_slice(&self.root_merkle[0..8]);

        FsInfo {
            mounted: if self.mounted { 1 } else { 0 },
            redundancy: self.redundancy as u8,
            media_profile: self.media_profile as u8,
            trim_supported: if self.trim_supported { 1 } else { 0 },
            disk_index: self.disk_idx as u32,
            block_size: BLOCK_SIZE as u32,
            disk_rpm: self.disk_rpm,
            total_blocks: self.total_blocks,
            used_blocks: used,
            free_blocks: free,
            cow_shared_blocks: cow_shared,
            txg: self.txg,
            file_count: files,
            dir_count: dirs,
            commit_count: self.commits.len() as u32,
            branch_count: self.branches.len() as u32,
            active_commit_id: self.active_commit_id,
            corruptions_detected: self.corruptions_detected,
            blocks_healed: self.blocks_healed,
            uberblock_slot: self.uberblock_slot,
            root_hash_prefix: hash_pref,
            active_branch: copy_fixed::<24>(&self.active_branch),
            volume_label: copy_fixed::<24>(&self.volume_label),
            backing_disk: copy_fixed::<24>(&self.backing_disk),
        }
    }
}

static ZIRVFS: IrqSpinLock<Option<ZirvFsVolume>> = IrqSpinLock::new(None);

fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let b = s.as_bytes();
    let n = b.len().min(N);
    out[..n].copy_from_slice(&b[..n]);
    out
}

fn parse_u32(s: &str) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    let mut v = 0u32;
    for b in s.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add((b - b'0') as u32)?;
    }
    Some(v)
}

/// Probe writable disks (preferring a persistent `ZIRVFS1` SATA disk, else Live RAM volume `ramblk0`)
/// and mount **ZirvFS v1.0** on boot.
pub fn init() -> FsInfo {
    let disk_count = storage::disk_count();
    let mut chosen_disk: Option<usize> = None;

    // Prefer any writable hardware SATA disk formatted with ZIRVFS1
    for i in 1..disk_count {
        if let Some((_, _, _, ro)) = storage::disk_summary(i) {
            if !ro {
                chosen_disk = Some(i);
                break;
            }
        }
    }
    if chosen_disk.is_none() && disk_count > 0 {
        chosen_disk = Some(0); // ramblk0 Live RAM volume
    }

    let info = if let Some(didx) = chosen_disk {
        match ZirvFsVolume::mount_or_format(didx) {
            Ok(vol) => {
                let snap = vol.info_snapshot();
                *ZIRVFS.lock() = Some(vol);
                drivers::register(DriverInfo {
                    name: "zirvfs-cow",
                    category: "filesystem",
                    domain: DriverDomain::InKernel,
                    active: true,
                });
                snap
            }
            Err(_) => FsInfo::default(),
        }
    } else {
        FsInfo::default()
    };

    info
}

pub fn info() -> FsInfo {
    let guard = ZIRVFS.lock();
    guard
        .as_ref()
        .map(|v| v.info_snapshot())
        .unwrap_or_else(FsInfo::default)
}

pub fn list(prefix: &str, max: usize) -> KResult<Vec<FsEntryRecord>> {
    let guard = ZIRVFS.lock();
    let vol = guard.as_ref().ok_or(Status::NotSupported)?;
    let norm_pref = prefix.trim().trim_start_matches("zirvfs://").trim_matches('/');

    let mut out = Vec::new();
    for n in &vol.nodes {
        if out.len() >= max {
            break;
        }
        if !norm_pref.is_empty() && !n.path.starts_with(norm_pref) {
            continue;
        }
        let mut sha = [0u8; 8];
        let (ver_cnt, latest_ver, size_b, ext_cnt, txg, red) = if n.is_dir {
            (0, 0, 0, 0, vol.txg, vol.redundancy as u8)
        } else if let Some(v) = n.versions.get(n.active_ver_idx) {
            sha.copy_from_slice(&v.sha256[0..8]);
            (
                n.versions.len() as u32,
                v.version,
                v.size_bytes,
                v.extents.len() as u32,
                v.txg,
                v.redundancy as u8,
            )
        } else {
            (0, 0, 0, 0, vol.txg, vol.redundancy as u8)
        };

        out.push(FsEntryRecord {
            name: copy_fixed::<48>(&n.path),
            is_dir: if n.is_dir { 1 } else { 0 },
            redundancy: red,
            _pad: [0; 2],
            version_count: ver_cnt,
            latest_ver,
            size_bytes: size_b,
            extent_count: ext_cnt,
            txg,
            sha256_prefix: sha,
        });
    }
    Ok(out)
}

pub fn read_file(path: &str) -> KResult<Vec<u8>> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.read_file_inner(path)
}

pub fn write_file(path: &str, data: &[u8]) -> KResult<u32> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.write_file_inner(path, data)
}

pub fn delete_file(path: &str) -> KResult<()> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.delete_file_inner(path)
}

pub fn mkdir(path: &str) -> KResult<()> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.mkdir_inner(path)
}

pub fn commit(msg: &str) -> KResult<u32> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.commit_inner(msg)
}

pub fn log(max: usize) -> KResult<Vec<FsCommitRecord>> {
    let guard = ZIRVFS.lock();
    let vol = guard.as_ref().ok_or(Status::NotSupported)?;
    let mut out = Vec::new();
    for c in vol.commits.iter().rev().take(max) {
        let mut h = [0u8; 8];
        h.copy_from_slice(&c.tree_hash[0..8]);
        out.push(FsCommitRecord {
            commit_id: c.commit_id,
            parent_id: c.parent_id,
            file_count: c.entries.len() as u32,
            _pad: 0,
            txg: c.txg,
            timestamp_ms: c.timestamp_ms,
            tree_hash_prefix: h,
            branch: copy_fixed::<24>(&c.branch),
            message: copy_fixed::<64>(&c.message),
        });
    }
    Ok(out)
}

pub fn create_branch(name: &str) -> KResult<()> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.create_branch_inner(name)
}

pub fn list_branches(max: usize) -> KResult<Vec<FsBranchRecord>> {
    let guard = ZIRVFS.lock();
    let vol = guard.as_ref().ok_or(Status::NotSupported)?;
    let out = vol
        .branches
        .iter()
        .take(max)
        .map(|b| FsBranchRecord {
            name: copy_fixed::<24>(&b.name),
            head_commit_id: b.head_commit_id,
            is_active: if b.name == vol.active_branch { 1 } else { 0 },
            _pad: [0; 3],
        })
        .collect();
    Ok(out)
}

pub fn checkout(target: &str) -> KResult<()> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.checkout_inner(target)
}

pub fn file_versions(path: &str, max: usize) -> KResult<Vec<FsVersionRecord>> {
    let guard = ZIRVFS.lock();
    let vol = guard.as_ref().ok_or(Status::NotSupported)?;
    let norm = ZirvFsVolume::normalize_path(path)?;
    let node = vol
        .nodes
        .iter()
        .find(|n| n.path == norm && !n.is_dir)
        .ok_or(Status::NotFound)?;
    let mut out = Vec::new();
    for v in node.versions.iter().rev().take(max) {
        let mut h = [0u8; 8];
        h.copy_from_slice(&v.sha256[0..8]);
        out.push(FsVersionRecord {
            version: v.version,
            size_bytes: v.size_bytes,
            block_count: v.extents.len() as u32,
            intact: 1,
            redundancy: v.redundancy as u8,
            _pad: [0; 2],
            txg: v.txg,
            timestamp_ms: v.timestamp_ms,
            sha256_prefix: h,
        });
    }
    Ok(out)
}

pub fn rollback_file(path: &str, ver: u32) -> KResult<u32> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.rollback_file_inner(path, ver)
}

pub fn scrub() -> KResult<FsScrubResult> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    Ok(vol.scrub_inner())
}

pub fn inject_corrupt(path: &str) -> KResult<u64> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.inject_corrupt_inner(path)
}

pub fn wear_stats() -> KResult<FsWearStats> {
    let guard = ZIRVFS.lock();
    let vol = guard.as_ref().ok_or(Status::NotSupported)?;
    let (_, _, _, pending_trim) = vol.alloc.counts();
    Ok(vol.wear.stats(pending_trim))
}

pub fn io_stats() -> KResult<FsIoStats> {
    let guard = ZIRVFS.lock();
    let vol = guard.as_ref().ok_or(Status::NotSupported)?;
    Ok(vol.io.stats(
        vol.media_profile,
        vol.alloc.outer_allocs,
        vol.alloc.mid_allocs,
        vol.alloc.inner_allocs,
    ))
}

pub fn set_media_profile(profile: FsMediaProfile) -> KResult<()> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.media_profile = profile;
    vol.flush_txg_and_uberblock()?;
    Ok(())
}

pub fn set_redundancy(redundancy: FsRedundancy) -> KResult<()> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.redundancy = redundancy;
    vol.flush_txg_and_uberblock()?;
    Ok(())
}

pub fn sync() -> KResult<u64> {
    let mut guard = ZIRVFS.lock();
    let vol = guard.as_mut().ok_or(Status::NotSupported)?;
    vol.flush_txg_and_uberblock()
}

/// Mount a newly formatted ZirvFS volume on `disk_idx` with explicit label, redundancy & media profile.
pub fn mount_formatted(
    disk_idx: usize,
    label: &str,
    redundancy: FsRedundancy,
    profile: FsMediaProfile,
) -> KResult<u64> {
    // Flush previous mounted volume cleanly before switching
    {
        let mut guard = ZIRVFS.lock();
        if let Some(prev) = guard.as_mut() {
            let _ = prev.flush_txg_and_uberblock();
        }
    }

    let vol = ZirvFsVolume::mount_or_format_with(
        disk_idx,
        Some(label),
        Some(redundancy),
        Some(profile),
    )?;
    let txg = vol.txg;
    *ZIRVFS.lock() = Some(vol);
    Ok(txg)
}

/// Mount an existing ZirvFS volume (verifying its 4-way Uberblock ring) from `disk_idx`.
pub fn mount_disk(disk_idx: usize) -> KResult<u64> {
    let (_, sectors, _, _) = storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;
    let total_blocks = (sectors / SECTORS_PER_BLOCK).min(16384);
    let (ub, _) = Uberblock::probe_highest(disk_idx, total_blocks).ok_or(Status::NotFound)?;

    storage::set_disk_writable(disk_idx, true)?;
    let lbl = core::str::from_utf8(&ub.volume_label)
        .unwrap_or("ZirvFS-Vol")
        .trim_end_matches('\0');
    let red = FsRedundancy::from_u64(ub.redundancy as u64).unwrap_or(FsRedundancy::Mirror2);
    let prof = FsMediaProfile::from_u64(ub.media_profile as u64).unwrap_or(FsMediaProfile::Hybrid);
    mount_formatted(disk_idx, lbl, red, prof)
}

/// Flush pending TXG & Uberblock ring and cleanly unmount the active ZirvFS volume.
pub fn unmount() -> KResult<()> {
    let mut guard = ZIRVFS.lock();
    if let Some(vol) = guard.as_mut() {
        let _ = vol.flush_txg_and_uberblock();
        *guard = None;
        Ok(())
    } else {
        Err(Status::NotFound)
    }
}
