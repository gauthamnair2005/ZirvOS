//! **ZirvFS v2.0** Volume Engine — True On-Disk Persistence (`ZIRVMET1`),
//! RFC 8439 ChaCha20-Poly1305 AEAD Volume Encryption, Sealed Read-Only RootFS Verification,
//! Per-File ACL / WORM Immutability, Self-Healing Mirror2 & 3+1 XOR Parity,
//! Built-in CoW Version Control, Wear Leveling, and HDD C-LOOK Scheduling.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use super::checksum::{crc32c, sha256, Sha256};
use super::cow::{BlockState, CowAllocator, ZoneKind};
use super::crypto;
use super::io_sched::IoScheduler;
use super::persist;
use super::superblock::{BlockBackend, Uberblock, ZIRVFS_DEFAULT_KDF_ITERS, ZIRVFS_FORMAT_VER};
use super::wear::WearEngine;
use crate::drivers::storage::{StorageMediaKind, BLOCK_SIZE};
use crate::{sched, security};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{
    FsBranchRecord, FsCommitRecord, FsEntryRecord, FsInfo, FsIoStats, FsMediaProfile, FsRedundancy,
    FsScrubResult, FsVersionRecord, FsWearStats, FILE_FLAG_ENCRYPTED, FILE_FLAG_IMMUTABLE,
    FILE_FLAG_READONLY, FILE_FLAG_SYSTEM_SEALED, FS_VOL_ENCRYPTED, FS_VOL_LOCKED,
    FS_VOL_PERSISTENT, FS_VOL_READONLY, FS_VOL_SEALED, FS_VOL_VERIFIED,
};

pub const MAX_USER_FILE_BYTES: usize = 256 * 1024; // 256 KiB via Ring-3 syscall
pub const MAX_KERNEL_FILE_BYTES: usize = 16 * 1024 * 1024; // 16 MiB for loading /bin/*.elf from RO rootfs
const MAX_COMMITS: usize = 64;
const MAX_BRANCHES: usize = 16;

#[derive(Debug, Clone)]
pub struct CowExtent {
    pub data_block: u64,
    pub mirror_block: Option<u64>,
    pub parity_block: Option<u64>,
    pub stripe_peers: [u64; 2],
    pub byte_len: u16,
    pub crc32c: u32,
    pub redundancy: FsRedundancy,
    pub encrypted: bool,
    pub aead_tag: [u8; 16],
    pub nonce_txg: u64,
}

#[derive(Debug, Clone)]
pub struct FileVersion {
    pub version: u32,
    pub txg: u64,
    pub timestamp_ms: u64,
    pub size_bytes: u32,
    pub redundancy: FsRedundancy,
    pub encrypted: bool,
    pub sha256: [u8; 32],
    pub extents: Vec<CowExtent>,
}

#[derive(Debug, Clone)]
pub struct FsNode {
    pub path: String,
    pub is_dir: bool,
    pub acl_flags: u8,
    pub versions: Vec<FileVersion>,
    pub active_ver_idx: usize,
}

#[derive(Debug, Clone)]
pub struct SnapshotEntry {
    pub path: String,
    pub is_dir: bool,
    pub acl_flags: u8,
    pub versions: Vec<FileVersion>,
    pub active_ver_idx: usize,
}

#[derive(Debug, Clone)]
pub struct FsCommit {
    pub commit_id: u32,
    pub parent_id: u32,
    pub txg: u64,
    pub timestamp_ms: u64,
    pub branch: String,
    pub message: String,
    pub tree_hash: [u8; 32],
    pub entries: Vec<SnapshotEntry>,
}

#[derive(Debug, Clone)]
pub struct FsBranch {
    pub name: String,
    pub head_commit_id: u32,
}

pub struct ZirvFsVolume {
    pub mounted: bool,
    pub backend: BlockBackend,
    pub backing_disk: String,
    pub volume_label: String,
    pub total_blocks: u64,
    pub disk_rpm: u32,
    pub trim_supported: bool,
    pub redundancy: FsRedundancy,
    pub media_profile: FsMediaProfile,
    pub vol_flags: u32,
    pub format_ver: u16,
    pub txg: u64,
    pub uberblock_slot: u32,
    pub root_merkle: [u8; 32],
    pub meta_start_block: u64,
    pub meta_block_count: u32,
    pub kdf_salt: [u8; 16],
    pub key_check_tag: [u8; 16],
    pub kdf_iterations: u32,
    /// Master 256-bit ChaCha20-Poly1305 volume key when unlocked (`None` when unencrypted or locked).
    volume_key: Option<[u8; 32]>,
    pub corruptions_detected: u32,
    pub blocks_healed: u32,
    pub alloc: CowAllocator,
    pub wear: WearEngine,
    pub io: IoScheduler,
    pub nodes: Vec<FsNode>,
    pub commits: Vec<FsCommit>,
    pub branches: Vec<FsBranch>,
    pub active_branch: String,
    pub active_commit_id: u32,
    pub next_commit_id: u32,
}

impl Drop for ZirvFsVolume {
    fn drop(&mut self) {
        if let Some(ref mut k) = self.volume_key {
            crypto::zeroize(k);
        }
    }
}

pub fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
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

fn extent_aad(path: &str, ext_idx: usize, byte_len: u16) -> [u8; 16] {
    let ph = sha256(path.as_bytes());
    let mut aad = [0u8; 16];
    aad[0..10].copy_from_slice(&ph[0..10]);
    aad[10..14].copy_from_slice(&(ext_idx as u32).to_le_bytes());
    aad[14..16].copy_from_slice(&byte_len.to_le_bytes());
    aad
}

impl ZirvFsVolume {
    /// Mount a zero-copy Sealed Read-Only ZirvFS v2.0 root image directly from HHDM RAM (`rootfs.zirvfs`).
    /// Verifies 4-way Uberblock CRC32C, `ZIRVMET1` SHA-256, and optional expected SHA-256 Merkle root!
    pub fn mount_memory_ro(
        virt_addr: usize,
        byte_len: usize,
        expected_merkle: Option<[u8; 32]>,
    ) -> KResult<(Self, bool)> {
        let total_blocks = (byte_len / BLOCK_SIZE) as u64;
        if total_blocks < 8 {
            return Err(Status::IntegrityError);
        }
        let backend = BlockBackend::MemoryRo {
            virt_addr,
            byte_len,
        };
        let (ub, slot) =
            Uberblock::probe_highest_backend(backend, total_blocks).ok_or(Status::IntegrityError)?;

        let mut vol = Self::load_from_uberblock(
            backend,
            String::from("iso-rootfs"),
            StorageMediaKind::RamVolume,
            true,
            ub,
            slot,
        )?;
        vol.vol_flags |= FS_VOL_READONLY | FS_VOL_SEALED;

        let computed = vol.compute_root_merkle();
        let ub_match = computed == ub.root_merkle;
        let ext_match = expected_merkle.map(|exp| exp == computed).unwrap_or(true);
        let verified = ub_match && ext_match;
        if !verified {
            return Err(Status::IntegrityError);
        }
        vol.vol_flags |= FS_VOL_VERIFIED;
        Ok((vol, verified))
    }

    /// Mount an existing on-disk ZirvFS v2.0 (or v1.0) volume, reloading ALL files, versions, commits & branches!
    pub fn mount_existing(
        backend: BlockBackend,
        disk_name: String,
        total_blocks: u64,
        media_kind: StorageMediaKind,
        read_only_hw: bool,
    ) -> KResult<Self> {
        let capped = total_blocks.min(16384);
        if capped < 8 {
            return Err(Status::OutOfMemory);
        }
        let (ub, slot) =
            Uberblock::probe_highest_backend(backend, capped).ok_or(Status::NotFound)?;
        let vol_blocks = ub.total_blocks.min(capped).max(8);
        let mut ub_adj = ub;
        ub_adj.total_blocks = vol_blocks;
        Self::load_from_uberblock(backend, disk_name, media_kind, read_only_hw, ub_adj, slot)
    }

    fn load_from_uberblock(
        backend: BlockBackend,
        disk_name: String,
        media_kind: StorageMediaKind,
        read_only_hw: bool,
        ub: Uberblock,
        slot: u32,
    ) -> KResult<Self> {
        let total_blocks = ub.total_blocks;
        let (auto_profile, disk_rpm, trim_supported) = match media_kind {
            StorageMediaKind::HddRotational { rpm } => (FsMediaProfile::HddRotational, rpm, false),
            StorageMediaKind::SsdFlash { trim_supported } => {
                (FsMediaProfile::SsdFlash, 0, trim_supported)
            }
            StorageMediaKind::RamVolume => (FsMediaProfile::Hybrid, 0, true),
        };
        let redundancy =
            FsRedundancy::from_u64(ub.redundancy as u64).unwrap_or(FsRedundancy::Mirror2);
        let media_profile =
            FsMediaProfile::from_u64(ub.media_profile as u64).unwrap_or(auto_profile);
        let label = core::str::from_utf8(&ub.volume_label)
            .unwrap_or("ZirvFS-Vol")
            .trim_end_matches('\0');
        let branch = core::str::from_utf8(&ub.active_branch)
            .unwrap_or("main")
            .trim_end_matches('\0');
        let branch_str = if branch.is_empty() { "main" } else { branch };

        let mut vol_flags = ub.vol_flags;
        if read_only_hw || backend.is_memory_ro() {
            vol_flags |= FS_VOL_READONLY;
        }
        if !backend.is_memory_ro() {
            vol_flags |= FS_VOL_PERSISTENT;
        }
        if (vol_flags & FS_VOL_ENCRYPTED) != 0 {
            vol_flags |= FS_VOL_LOCKED;
        }

        let mut alloc = CowAllocator::new(total_blocks as usize);
        let mut nodes = Vec::new();
        let mut branches = vec![FsBranch {
            name: String::from(branch_str),
            head_commit_id: ub.active_commit_id,
        }];
        let mut commits = Vec::new();
        let mut next_commit_id = ub.active_commit_id.saturating_add(1).max(1);

        // Load real on-disk ZIRVMET1 metadata checkpoint if present!
        if ub.version >= ZIRVFS_FORMAT_VER && ub.meta_block_count > 0 && ub.meta_byte_len > 0 {
            let max_meta_bytes = (ub.meta_block_count as usize).saturating_mul(BLOCK_SIZE);
            let meta_len = (ub.meta_byte_len as usize).min(max_meta_bytes);
            let mut raw = Vec::with_capacity(max_meta_bytes);
            let mut blk_buf = [0u8; BLOCK_SIZE];
            for i in 0..ub.meta_block_count {
                let bno = ub.meta_start_block + (i as u64);
                backend.read_block(bno, &mut blk_buf)?;
                alloc.mark_allocated(bno, BlockState::Metadata);
                raw.extend_from_slice(&blk_buf);
            }
            raw.truncate(meta_len);
            if sha256(&raw) != ub.meta_sha256 {
                return Err(Status::IntegrityError);
            }
            let decoded = persist::deserialize_checkpoint(&raw)?;
            nodes = decoded.nodes;
            if !decoded.branches.is_empty() {
                branches = decoded.branches;
            }
            commits = decoded.commits;
            next_commit_id = decoded.next_commit_id;

            // Reconstruct exact CoW block allocations & refcounts across working tree + all commits!
            for n in &nodes {
                for v in &n.versions {
                    Self::mark_version_alloc(&mut alloc, v);
                }
            }
            for c in &commits {
                for e in &c.entries {
                    for v in &e.versions {
                        Self::mark_version_alloc(&mut alloc, v);
                    }
                }
            }
        }

        let mut vol = Self {
            mounted: true,
            backend,
            backing_disk: disk_name,
            volume_label: String::from(if label.is_empty() { "ZirvFS-Vol" } else { label }),
            total_blocks,
            disk_rpm,
            trim_supported,
            redundancy,
            media_profile,
            vol_flags,
            format_ver: ub.version as u16,
            txg: ub.txg,
            uberblock_slot: slot,
            root_merkle: ub.root_merkle,
            meta_start_block: ub.meta_start_block,
            meta_block_count: ub.meta_block_count,
            kdf_salt: ub.kdf_salt,
            key_check_tag: ub.key_check_tag,
            kdf_iterations: if ub.kdf_iterations == 0 {
                ZIRVFS_DEFAULT_KDF_ITERS
            } else {
                ub.kdf_iterations
            },
            volume_key: None,
            corruptions_detected: 0,
            blocks_healed: 0,
            alloc,
            wear: WearEngine::new(total_blocks as usize),
            io: IoScheduler::new(),
            nodes,
            commits,
            branches,
            active_branch: String::from(branch_str),
            active_commit_id: ub.active_commit_id,
            next_commit_id,
        };
        if ub.root_merkle == [0; 32] {
            vol.compute_root_merkle();
        }
        Ok(vol)
    }

    fn mark_version_alloc(alloc: &mut CowAllocator, v: &FileVersion) {
        let mut seen_parity = Vec::new();
        for ext in &v.extents {
            alloc.mark_allocated(ext.data_block, BlockState::Data);
            if let Some(mb) = ext.mirror_block {
                alloc.mark_allocated(mb, BlockState::Mirror);
            }
            if let Some(pb) = ext.parity_block {
                if !seen_parity.contains(&pb) {
                    alloc.mark_allocated(pb, BlockState::Parity);
                    seen_parity.push(pb);
                }
            }
        }
    }

    /// Format a brand-new persistent **ZirvFS v2.0** volume on `backend` with optional ChaCha20-Poly1305 AEAD encryption.
    pub fn format_new(
        backend: BlockBackend,
        disk_name: String,
        total_blocks: u64,
        media_kind: StorageMediaKind,
        label: &str,
        redundancy: FsRedundancy,
        custom_profile: Option<FsMediaProfile>,
        passphrase: Option<&[u8]>,
        readonly_seal: bool,
        seed_starter: bool,
    ) -> KResult<Self> {
        let capped = total_blocks.min(16384);
        if capped < 32 {
            return Err(Status::OutOfMemory);
        }

        let (auto_profile, disk_rpm, trim_supported) = match media_kind {
            StorageMediaKind::HddRotational { rpm } => (FsMediaProfile::HddRotational, rpm, false),
            StorageMediaKind::SsdFlash { trim_supported } => {
                (FsMediaProfile::SsdFlash, 0, trim_supported)
            }
            StorageMediaKind::RamVolume => (FsMediaProfile::Hybrid, 0, true),
        };
        let media_profile = custom_profile.unwrap_or(auto_profile);
        let label_clean = if label.trim().is_empty() {
            "ZirvFS-Vol"
        } else {
            label.trim()
        };
        let label_fixed = copy_fixed::<24>(label_clean);

        // Clear all 4 uberblock slots first (heap-backed buffer to keep kernel stack tiny)
        {
            let zero_blk = alloc::boxed::Box::new([0u8; BLOCK_SIZE]);
            for &b in &Uberblock::slot_blocks(capped) {
                backend.write_block(b, &zero_blk)?;
            }
        }

        let mut vol_flags = FS_VOL_PERSISTENT;
        let mut kdf_salt = [0u8; 16];
        let mut key_check_tag = [0u8; 16];
        let mut volume_key = None;
        let kdf_iterations = ZIRVFS_DEFAULT_KDF_ITERS;

        if let Some(pass) = passphrase {
            if !pass.is_empty() {
                security::random_bytes(&mut kdf_salt);
                let key = crypto::pbkdf2_hmac_sha256(pass, &kdf_salt, kdf_iterations);
                key_check_tag = crypto::compute_key_check_tag(&key, &label_fixed);
                volume_key = Some(key);
                vol_flags |= FS_VOL_ENCRYPTED;
            }
        }

        let mut vol = Self {
            mounted: true,
            backend,
            backing_disk: disk_name,
            volume_label: String::from(label_clean),
            total_blocks: capped,
            disk_rpm,
            trim_supported,
            redundancy,
            media_profile,
            vol_flags,
            format_ver: ZIRVFS_FORMAT_VER as u16,
            txg: 0,
            uberblock_slot: 0,
            root_merkle: [0; 32],
            meta_start_block: 0,
            meta_block_count: 0,
            kdf_salt,
            key_check_tag,
            kdf_iterations,
            volume_key,
            corruptions_detected: 0,
            blocks_healed: 0,
            alloc: CowAllocator::new(capped as usize),
            wear: WearEngine::new(capped as usize),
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

        if seed_starter {
            vol.mkdir_inner("docs")?;
            vol.write_file_inner(
                "welcome.txt",
                b"Welcome to ZirvFS v2.0!\n\nThis volume persists all files, versions, commits & branches to disk with:\n- On-disk ZIRVMET1 metadata checkpoints + 4-way CRC32C Uberblock ring\n- Optional RFC 8439 ChaCha20-Poly1305 AEAD block encryption\n- Cross-zone Mirror2 / 3+1 XOR Parity self-healing & SHA-256 Merkle root\n- Per-file READ_ONLY / IMMUTABLE (WORM) protection & SSD/HDD tuning\n",
            )?;
            vol.write_file_inner(
                "system.cfg",
                b"fs=ZirvFS-2.0\npersistence=ZIRVMET1\ncow=enabled\nsecurity=ChaCha20-Poly1305+SHA256+CRC32C\n",
            )?;
            vol.write_file_inner(
                "docs/zirvfs_guide.txt",
                b"ZirvFS v2.0 Commands:\n  mount / df / ls / /tmp /mnt/...\n  mkfs.zirvfs sata0 corpdata parity hdd --encrypt mysecret\n  mkfs.exfat sata1 EXFATDRV\n  fs lock / fs unlock <pass> / fs protect <file> immutable\n  sec status / sec audit / sec verify\n",
            )?;
            let _ = vol.commit_inner("Initial ZirvFS v2.0 volume snapshot")?;
        } else {
            let _ = vol.flush_txg_and_uberblock()?;
        }

        // Write all 4 Uberblock slots cleanly on initial format so any probe finds 4/4 valid replicas
        if readonly_seal {
            vol.vol_flags |= FS_VOL_READONLY | FS_VOL_SEALED;
        }
        {
            let ub = vol.build_uberblock_with_current_meta()?;
            let encoded = alloc::boxed::Box::new(ub.encode());
            for &b in &Uberblock::slot_blocks(vol.total_blocks) {
                vol.backend.write_block(b, &encoded)?;
            }
            vol.backend.flush()?;
        }

        Ok(vol)
    }

    pub fn is_readonly(&self) -> bool {
        (self.vol_flags & FS_VOL_READONLY) != 0 || self.backend.is_memory_ro()
    }

    pub fn is_encrypted(&self) -> bool {
        (self.vol_flags & FS_VOL_ENCRYPTED) != 0
    }

    pub fn is_locked(&self) -> bool {
        self.is_encrypted() && self.volume_key.is_none()
    }

    fn require_writable(&self) -> KResult<()> {
        if self.is_readonly() {
            security::audit(
                security::SEV_WARN,
                security::CAT_VFS,
                "Blocked write to read-only ZirvFS volume",
            );
            return Err(Status::ReadOnly);
        }
        if self.is_locked() {
            return Err(Status::Locked);
        }
        Ok(())
    }

    fn require_unlocked(&self) -> KResult<()> {
        if self.is_locked() {
            return Err(Status::Locked);
        }
        Ok(())
    }

    /// Unlock an AEAD-encrypted ZirvFS v2.0 volume using PBKDF2-HMAC-SHA256 + tag verification.
    pub fn unlock(&mut self, passphrase: &[u8]) -> KResult<()> {
        if !self.is_encrypted() {
            return Ok(());
        }
        let lbl = copy_fixed::<24>(&self.volume_label);
        let key = crypto::pbkdf2_hmac_sha256(passphrase, &self.kdf_salt, self.kdf_iterations);
        if !crypto::verify_key_check_tag(&key, &lbl, &self.key_check_tag) {
            let mut bad = key;
            crypto::zeroize(&mut bad);
            security::audit(
                security::SEV_ALERT,
                security::CAT_CRYPTO,
                "ZirvFS unlock failed: invalid passphrase tag",
            );
            return Err(Status::AccessDenied);
        }
        self.volume_key = Some(key);
        self.vol_flags &= !FS_VOL_LOCKED;
        security::audit(
            security::SEV_OK,
            security::CAT_CRYPTO,
            "ZirvFS AEAD encrypted volume unlocked",
        );
        Ok(())
    }

    /// Flush changes, volatile-zeroize master key in RAM, and lock the encrypted volume.
    pub fn lock(&mut self) -> KResult<()> {
        if !self.is_encrypted() {
            return Err(Status::BadState);
        }
        if !self.is_readonly() && self.volume_key.is_some() {
            let _ = self.flush_txg_and_uberblock();
        }
        if let Some(ref mut k) = self.volume_key {
            crypto::zeroize(k);
        }
        self.volume_key = None;
        self.vol_flags |= FS_VOL_LOCKED;
        security::audit(
            security::SEV_OK,
            security::CAT_CRYPTO,
            "ZirvFS encrypted volume locked & key zeroized",
        );
        Ok(())
    }

    pub fn set_file_flags(&mut self, raw_path: &str, flags: u8) -> KResult<()> {
        self.require_writable()?;
        let path = Self::normalize_path(raw_path)?;
        let node = self
            .nodes
            .iter_mut()
            .find(|n| n.path == path)
            .ok_or(Status::NotFound)?;
        // Once IMMUTABLE (WORM) is set on a file, it cannot be stripped without reformatting
        if (node.acl_flags & FILE_FLAG_IMMUTABLE) != 0 && (flags & FILE_FLAG_IMMUTABLE) == 0 {
            security::audit(
                security::SEV_WARN,
                security::CAT_VFS,
                "Denied removing IMMUTABLE (WORM) flag",
            );
            return Err(Status::ReadOnly);
        }
        let preserve_enc = node.acl_flags & (FILE_FLAG_ENCRYPTED | FILE_FLAG_SYSTEM_SEALED);
        node.acl_flags = (flags & (FILE_FLAG_READONLY | FILE_FLAG_IMMUTABLE)) | preserve_enc;
        self.flush_txg_and_uberblock()?;
        Ok(())
    }

    fn now_ms() -> u64 {
        sched::monotonic_ns() / 1_000_000
    }

    pub fn normalize_path(raw: &str) -> KResult<String> {
        let mut s = raw.trim();
        if let Some(rest) = s.strip_prefix("zirvfs://") {
            s = rest;
        }
        let s = s.trim_matches('/');
        if s.is_empty() || s.len() > 96 || s.contains("..") || s.contains('\\') {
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

    pub fn compute_root_merkle(&mut self) -> [u8; 32] {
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

    fn build_uberblock_with_current_meta(&mut self) -> KResult<Uberblock> {
        let meta_bytes = persist::serialize_checkpoint(
            self.next_commit_id,
            &self.nodes,
            &self.branches,
            &self.commits,
        );
        let meta_sha = sha256(&meta_bytes);
        let meta_blocks = ((meta_bytes.len() + BLOCK_SIZE - 1) / BLOCK_SIZE).max(1);

        let old_start = self.meta_start_block;
        let old_count = self.meta_block_count;

        let new_start = self
            .alloc
            .alloc_contiguous(meta_blocks, BlockState::Metadata)?;
        for i in 0..meta_blocks {
            let mut blk = [0u8; BLOCK_SIZE];
            let s = i * BLOCK_SIZE;
            let e = (s + BLOCK_SIZE).min(meta_bytes.len());
            if s < meta_bytes.len() {
                blk[..e - s].copy_from_slice(&meta_bytes[s..e]);
            }
            let bno = new_start + (i as u64);
            self.wear.record_physical_write(bno as usize);
            self.backend.write_block(bno, &blk)?;
        }
        self.backend.flush()?;

        self.meta_start_block = new_start;
        self.meta_block_count = meta_blocks as u32;

        // Retire previous CoW metadata checkpoint blocks now that new checkpoint is written
        if old_count > 0 && old_start >= 2 {
            for i in 0..old_count {
                self.alloc.dec_ref(old_start + (i as u64));
            }
        }

        let root_merkle = self.compute_root_merkle();
        let persisted_flags = self.vol_flags & !(FS_VOL_LOCKED | FS_VOL_VERIFIED);
        Ok(Uberblock {
            version: ZIRVFS_FORMAT_VER,
            txg: self.txg,
            total_blocks: self.total_blocks,
            active_commit_id: self.active_commit_id,
            redundancy: self.redundancy as u8,
            media_profile: self.media_profile as u8,
            root_merkle,
            active_branch: copy_fixed::<24>(&self.active_branch),
            volume_label: copy_fixed::<24>(&self.volume_label),
            vol_flags: persisted_flags,
            meta_start_block: new_start,
            meta_block_count: meta_blocks as u32,
            meta_byte_len: meta_bytes.len() as u64,
            meta_sha256: meta_sha,
            kdf_salt: self.kdf_salt,
            key_check_tag: self.key_check_tag,
            part_lba_offset: self.backend.base_lba(),
            kdf_iterations: self.kdf_iterations,
        })
    }

    pub fn flush_txg_and_uberblock(&mut self) -> KResult<u64> {
        if self.is_readonly() {
            return Ok(self.txg);
        }
        self.io.flush_writes(self.backend, self.media_profile)?;
        self.txg = self.txg.saturating_add(1);

        let ub = self.build_uberblock_with_current_meta()?;
        let slot = ub.commit_ring_backend(self.backend)?;
        self.uberblock_slot = slot;

        self.alloc.flush_trim_queue(self.backend, &mut self.wear);

        if matches!(
            self.media_profile,
            FsMediaProfile::SsdFlash | FsMediaProfile::Hybrid
        ) && self.wear.needs_static_leveling()
        {
            self.run_static_wear_leveling(4);
        }
        Ok(self.txg)
    }

    fn write_cow_extents(&mut self, path: &str, data: &[u8]) -> KResult<Vec<CowExtent>> {
        let redundancy = self.redundancy;
        let num_blocks = if data.is_empty() {
            1
        } else {
            (data.len() + BLOCK_SIZE - 1) / BLOCK_SIZE
        };
        self.wear.record_logical_write(num_blocks as u64);

        let enc_key = self.volume_key;
        let nonce_txg = self.txg.saturating_add(1);

        let mut raw_blocks: Vec<([u8; BLOCK_SIZE], u16, u32, u64, bool, [u8; 16])> =
            Vec::with_capacity(num_blocks);
        let mut prev_data_blk: Option<u64> = None;

        for i in 0..num_blocks {
            let start = i * BLOCK_SIZE;
            let end = (start + BLOCK_SIZE).min(data.len());
            let mut blk = [0u8; BLOCK_SIZE];
            let chunk_len = if start < data.len() { end - start } else { 0 };
            if chunk_len > 0 {
                blk[..chunk_len].copy_from_slice(&data[start..end]);
            }

            let preferred = prev_data_blk.map(|p| p + 1);
            let phys = self.alloc.alloc_block(
                ZoneKind::OuterHot,
                BlockState::Data,
                self.media_profile,
                &self.wear,
                preferred,
            )?;
            prev_data_blk = Some(phys);

            let (encrypted, aead_tag) = if let Some(ref key) = enc_key {
                let nonce = crypto::block_nonce(nonce_txg, phys);
                let aad = extent_aad(path, i, chunk_len as u16);
                let tag = crypto::aead_seal(key, &nonce, &aad, &mut blk);
                (true, tag)
            } else {
                (false, [0u8; 16])
            };

            // CRC32C covers on-disk bytes (ciphertext when encrypted) so Mirror2/Parity healing works transparently
            let csum = crc32c(&blk);
            self.wear.record_physical_write(phys as usize);
            self.io.queue_write(phys, blk);
            raw_blocks.push((blk, chunk_len as u16, csum, phys, encrypted, aead_tag));
        }

        let mut extents = Vec::with_capacity(num_blocks);

        match redundancy {
            FsRedundancy::Single => {
                for (_, len, csum, phys, encrypted, aead_tag) in raw_blocks {
                    extents.push(CowExtent {
                        data_block: phys,
                        mirror_block: None,
                        parity_block: None,
                        stripe_peers: [0, 0],
                        byte_len: len,
                        crc32c: csum,
                        redundancy,
                        encrypted,
                        aead_tag,
                        nonce_txg,
                    });
                }
            }
            FsRedundancy::Mirror2 => {
                let mut prev_mirror: Option<u64> = None;
                for (blk, len, csum, phys, encrypted, aead_tag) in raw_blocks {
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
                        encrypted,
                        aead_tag,
                        nonce_txg,
                    });
                }
            }
            FsRedundancy::ParityRaidZ => {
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
                            encrypted: raw_blocks[s].4,
                            aead_tag: raw_blocks[s].5,
                            nonce_txg,
                        });
                    }
                    idx = stripe_end;
                }
            }
        }

        Ok(extents)
    }

    fn read_extent_verified(
        &mut self,
        path: &str,
        ext_idx: usize,
        ext: &mut CowExtent,
        bypass_cache: bool,
    ) -> KResult<([u8; BLOCK_SIZE], bool)> {
        let orig_phys = ext.data_block;
        let mut raw = self.io.read_block(
            self.backend,
            ext.data_block,
            self.total_blocks,
            self.media_profile,
            bypass_cache,
        )?;
        let mut healed = false;

        if crc32c(&raw) != ext.crc32c {
            self.corruptions_detected = self.corruptions_detected.saturating_add(1);
            let recovered = match ext.redundancy {
                FsRedundancy::Mirror2 => {
                    let mb = ext.mirror_block.ok_or(Status::IntegrityError)?;
                    let rep = self.io.read_block(
                        self.backend,
                        mb,
                        self.total_blocks,
                        self.media_profile,
                        true,
                    )?;
                    if crc32c(&rep) != ext.crc32c {
                        return Err(Status::IntegrityError);
                    }
                    rep
                }
                FsRedundancy::ParityRaidZ => {
                    let pb = ext.parity_block.ok_or(Status::IntegrityError)?;
                    let mut rec = self.io.read_block(
                        self.backend,
                        pb,
                        self.total_blocks,
                        self.media_profile,
                        true,
                    )?;
                    for &peer_blk in &ext.stripe_peers {
                        if peer_blk != 0 {
                            let peer = self.io.read_block(
                                self.backend,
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
                        return Err(Status::IntegrityError);
                    }
                    rec
                }
                FsRedundancy::Single => return Err(Status::IntegrityError),
            };

            if !self.is_readonly() {
                if ext.encrypted {
                    // For encrypted extents, rewrite healed ciphertext in-place (preserving block_id in AEAD nonce)
                    // OR re-seal with new block_id if unlocked!
                    if let Some(ref key) = self.volume_key {
                        let mut pt = recovered;
                        let old_nonce = crypto::block_nonce(ext.nonce_txg, orig_phys);
                        let aad = extent_aad(path, ext_idx, ext.byte_len);
                        if !crypto::aead_open(key, &old_nonce, &aad, &mut pt, &ext.aead_tag) {
                            return Err(Status::IntegrityError);
                        }
                        let new_blk = self.alloc.alloc_block(
                            ZoneKind::OuterHot,
                            BlockState::Data,
                            self.media_profile,
                            &self.wear,
                            None,
                        )?;
                        let new_txg = self.txg.saturating_add(1);
                        let new_nonce = crypto::block_nonce(new_txg, new_blk);
                        let mut resealed = pt;
                        let new_tag = crypto::aead_seal(key, &new_nonce, &aad, &mut resealed);
                        let new_crc = crc32c(&resealed);
                        self.wear.record_physical_write(new_blk as usize);
                        self.io.queue_write(new_blk, resealed);
                        self.io.flush_writes(self.backend, self.media_profile)?;
                        self.alloc.dec_ref(orig_phys);
                        ext.data_block = new_blk;
                        ext.nonce_txg = new_txg;
                        ext.aead_tag = new_tag;
                        ext.crc32c = new_crc;
                        self.blocks_healed = self.blocks_healed.saturating_add(1);
                        security::audit(
                            security::SEV_OK,
                            security::CAT_STORAGE,
                            "ZirvFS healed encrypted bit-rot & re-sealed AEAD",
                        );
                        return Ok((pt, true));
                    } else {
                        // Locked scrub: rewrite verified ciphertext back to original block
                        self.wear.record_physical_write(orig_phys as usize);
                        self.io.queue_write(orig_phys, recovered);
                        self.io.flush_writes(self.backend, self.media_profile)?;
                        self.blocks_healed = self.blocks_healed.saturating_add(1);
                        return Ok((recovered, true));
                    }
                } else {
                    let new_blk = self.alloc.alloc_block(
                        ZoneKind::OuterHot,
                        BlockState::Data,
                        self.media_profile,
                        &self.wear,
                        None,
                    )?;
                    self.wear.record_physical_write(new_blk as usize);
                    self.io.queue_write(new_blk, recovered);
                    self.io.flush_writes(self.backend, self.media_profile)?;
                    self.alloc.dec_ref(orig_phys);
                    ext.data_block = new_blk;
                    self.blocks_healed = self.blocks_healed.saturating_add(1);
                    security::audit(
                        security::SEV_OK,
                        security::CAT_STORAGE,
                        "ZirvFS self-healed corrupted block via CoW replica",
                    );
                }
            }
            raw = recovered;
            healed = true;
        }

        // Layer 2: AEAD decrypt & authenticate if encrypted
        if ext.encrypted {
            let key = self.volume_key.as_ref().ok_or(Status::Locked)?;
            let nonce = crypto::block_nonce(ext.nonce_txg, ext.data_block);
            let aad = extent_aad(path, ext_idx, ext.byte_len);
            if !crypto::aead_open(key, &nonce, &aad, &mut raw, &ext.aead_tag) {
                security::audit(
                    security::SEV_ALERT,
                    security::CAT_CRYPTO,
                    "ChaCha20-Poly1305 AEAD tag verification FAILED!",
                );
                return Err(Status::IntegrityError);
            }
        }

        Ok((raw, healed))
    }

    fn run_static_wear_leveling(&mut self, max_moves: usize) {
        if self.is_readonly() || self.is_encrypted() {
            return;
        }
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
                                self.backend,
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
            let _ = self.io.flush_writes(self.backend, self.media_profile);
            self.alloc.flush_trim_queue(self.backend, &mut self.wear);
        }
    }

    pub fn mkdir_inner(&mut self, raw_path: &str) -> KResult<()> {
        self.require_writable()?;
        let path = Self::normalize_path(raw_path)?;
        if self.nodes.iter().any(|n| n.path == path) {
            return Err(Status::AlreadyExists);
        }
        self.nodes.push(FsNode {
            path,
            is_dir: true,
            acl_flags: 0,
            versions: Vec::new(),
            active_ver_idx: 0,
        });
        let _ = self.flush_txg_and_uberblock()?;
        Ok(())
    }

    pub fn write_file_inner(&mut self, raw_path: &str, data: &[u8]) -> KResult<u32> {
        self.require_writable()?;
        if data.len() > MAX_USER_FILE_BYTES {
            return Err(Status::OutOfRange);
        }
        let path = Self::normalize_path(raw_path)?;
        if let Some(n) = self.nodes.iter().find(|n| n.path == path) {
            if n.is_dir {
                return Err(Status::WrongType);
            }
            if (n.acl_flags & (FILE_FLAG_READONLY | FILE_FLAG_IMMUTABLE)) != 0 {
                security::audit(
                    security::SEV_WARN,
                    security::CAT_VFS,
                    "Blocked overwrite of READ_ONLY/IMMUTABLE file",
                );
                return Err(Status::ReadOnly);
            }
        }

        let extents = self.write_cow_extents(&path, data)?;
        let digest = sha256(data);
        let txg_next = self.txg + 1;
        let now = Self::now_ms();
        let red = self.redundancy;
        let encrypted = self.volume_key.is_some();

        let new_ver_num = if let Some(node) = self.nodes.iter_mut().find(|n| n.path == path) {
            let vnum = node.versions.last().map(|v| v.version + 1).unwrap_or(1);
            if encrypted {
                node.acl_flags |= FILE_FLAG_ENCRYPTED;
            }
            node.versions.push(FileVersion {
                version: vnum,
                txg: txg_next,
                timestamp_ms: now,
                size_bytes: data.len() as u32,
                redundancy: red,
                encrypted,
                sha256: digest,
                extents,
            });
            node.active_ver_idx = node.versions.len() - 1;
            vnum
        } else {
            self.nodes.push(FsNode {
                path,
                is_dir: false,
                acl_flags: if encrypted { FILE_FLAG_ENCRYPTED } else { 0 },
                versions: vec![FileVersion {
                    version: 1,
                    txg: txg_next,
                    timestamp_ms: now,
                    size_bytes: data.len() as u32,
                    redundancy: red,
                    encrypted,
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

    pub fn read_file_inner(&mut self, raw_path: &str, max_bytes: usize) -> KResult<Vec<u8>> {
        self.require_unlocked()?;
        let path = Self::normalize_path(raw_path)?;
        let node_idx = self
            .nodes
            .iter()
            .position(|n| n.path == path && !n.is_dir)
            .ok_or(Status::NotFound)?;
        let v_idx = self.nodes[node_idx].active_ver_idx;
        let ext_len = self.nodes[node_idx].versions[v_idx].extents.len();
        let total_size = self.nodes[node_idx].versions[v_idx].size_bytes as usize;
        if total_size > max_bytes {
            return Err(Status::OutOfRange);
        }
        let expected_sha = self.nodes[node_idx].versions[v_idx].sha256;
        let node_path = self.nodes[node_idx].path.clone();

        let mut out = Vec::with_capacity(total_size);
        let mut any_healed = false;

        for ei in 0..ext_len {
            let mut ext = self.nodes[node_idx].versions[v_idx].extents[ei].clone();
            let (blk_data, healed) = self.read_extent_verified(&node_path, ei, &mut ext, false)?;
            if healed {
                self.nodes[node_idx].versions[v_idx].extents[ei] = ext.clone();
                any_healed = true;
            }
            let take = (ext.byte_len as usize).min(BLOCK_SIZE);
            out.extend_from_slice(&blk_data[..take]);
        }
        out.truncate(total_size);

        if sha256(&out) != expected_sha {
            security::audit(
                security::SEV_ALERT,
                security::CAT_CRYPTO,
                "ZirvFS read SHA-256 content verification FAILED!",
            );
            return Err(Status::IntegrityError);
        }

        if any_healed && !self.is_readonly() {
            let _ = self.flush_txg_and_uberblock();
        }
        Ok(out)
    }

    pub fn delete_file_inner(&mut self, raw_path: &str) -> KResult<()> {
        self.require_writable()?;
        let path = Self::normalize_path(raw_path)?;
        let idx = self
            .nodes
            .iter()
            .position(|n| n.path == path)
            .ok_or(Status::NotFound)?;
        if (self.nodes[idx].acl_flags & (FILE_FLAG_READONLY | FILE_FLAG_IMMUTABLE)) != 0 {
            security::audit(
                security::SEV_WARN,
                security::CAT_VFS,
                "Blocked deletion of READ_ONLY/IMMUTABLE file",
            );
            return Err(Status::ReadOnly);
        }
        let removed = self.nodes.remove(idx);
        for v in &removed.versions {
            self.dec_version_refs(v);
        }
        self.flush_txg_and_uberblock()?;
        Ok(())
    }

    pub fn commit_inner(&mut self, msg: &str) -> KResult<u32> {
        self.require_writable()?;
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
                    acl_flags: n.acl_flags,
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
                    acl_flags: n.acl_flags,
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

    pub fn create_branch_inner(&mut self, raw_name: &str) -> KResult<()> {
        self.require_writable()?;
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

    pub fn checkout_inner(&mut self, raw_target: &str) -> KResult<()> {
        self.require_writable()?;
        let target = raw_target.trim();
        if target.is_empty() {
            return Err(Status::InvalidArg);
        }

        let (commit_id, new_branch) = if let Some(br) = self.branches.iter().find(|b| b.name == target) {
            (br.head_commit_id, Some(br.name.clone()))
        } else {
            let num_str = target
                .strip_prefix('c')
                .or_else(|| target.strip_prefix('#'))
                .unwrap_or(target);
            let parsed = parse_u32(num_str).ok_or(Status::NotFound)?;
            (parsed, None)
        };

        let commit = self
            .commits
            .iter()
            .find(|c| c.commit_id == commit_id)
            .cloned()
            .ok_or(Status::NotFound)?;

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
                    acl_flags: entry.acl_flags,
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
                    acl_flags: entry.acl_flags,
                    versions: entry.versions.clone(),
                    active_ver_idx: entry
                        .active_ver_idx
                        .min(entry.versions.len().saturating_sub(1)),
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

    pub fn rollback_file_inner(&mut self, raw_path: &str, ver_num: u32) -> KResult<u32> {
        self.require_writable()?;
        let path = Self::normalize_path(raw_path)?;
        let node_idx = self
            .nodes
            .iter()
            .position(|n| n.path == path && !n.is_dir)
            .ok_or(Status::NotFound)?;
        if (self.nodes[node_idx].acl_flags & FILE_FLAG_IMMUTABLE) != 0 {
            return Err(Status::ReadOnly);
        }
        let target = self.nodes[node_idx]
            .versions
            .iter()
            .find(|v| v.version == ver_num)
            .cloned()
            .ok_or(Status::NotFound)?;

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
            encrypted: target.encrypted,
            sha256: target.sha256,
            extents: target.extents,
        };
        self.nodes[node_idx].versions.push(rolled);
        self.nodes[node_idx].active_ver_idx = self.nodes[node_idx].versions.len() - 1;
        self.flush_txg_and_uberblock()?;
        Ok(new_ver)
    }

    pub fn inject_corrupt_inner(&mut self, raw_path: &str) -> KResult<u64> {
        if self.is_readonly() {
            return Err(Status::ReadOnly);
        }
        let path = Self::normalize_path(raw_path)?;
        let node = self
            .nodes
            .iter()
            .find(|n| n.path == path && !n.is_dir)
            .ok_or(Status::NotFound)?;
        let v = node
            .versions
            .get(node.active_ver_idx)
            .ok_or(Status::NotFound)?;
        let ext = v.extents.first().ok_or(Status::NotFound)?;
        let _ = self.io.flush_writes(self.backend, self.media_profile);
        self.io.inject_raw_bitrot(self.backend, ext.data_block)
    }

    pub fn scrub_inner(&mut self) -> FsScrubResult {
        let start_ns = sched::monotonic_ns();
        let mut res = FsScrubResult::default();
        if !self.is_readonly() {
            let _ = self.io.flush_writes(self.backend, self.media_profile);
        }

        for ni in 0..self.nodes.len() {
            if self.nodes[ni].is_dir {
                continue;
            }
            let node_path = self.nodes[ni].path.clone();
            let v_len = self.nodes[ni].versions.len();
            for vi in 0..v_len {
                let e_len = self.nodes[ni].versions[vi].extents.len();
                for ei in 0..e_len {
                    let mut ext = self.nodes[ni].versions[vi].extents[ei].clone();
                    res.blocks_checked += 1;

                    // Verify raw CRC32C (and AEAD if unlocked)
                    match self.read_extent_verified(&node_path, ei, &mut ext, true) {
                        Ok((_, healed)) => {
                            if healed {
                                res.corruptions_found += 1;
                                res.blocks_healed += 1;
                                self.nodes[ni].versions[vi].extents[ei] = ext.clone();
                            }
                            if let Some(mb) = ext.mirror_block {
                                res.replicas_checked += 1;
                                if let Ok(rep) = self.io.read_block(
                                    self.backend,
                                    mb,
                                    self.total_blocks,
                                    self.media_profile,
                                    true,
                                ) {
                                    if crc32c(&rep) != ext.crc32c {
                                        res.corruptions_found += 1;
                                        self.corruptions_detected += 1;
                                        if !self.is_readonly() {
                                            if let Ok(primary_raw) = self.io.read_block(
                                                self.backend,
                                                ext.data_block,
                                                self.total_blocks,
                                                self.media_profile,
                                                true,
                                            ) {
                                                if let Ok(new_mb) = self.alloc.alloc_block(
                                                    ZoneKind::MidReplica,
                                                    BlockState::Mirror,
                                                    self.media_profile,
                                                    &self.wear,
                                                    None,
                                                ) {
                                                    self.wear.record_physical_write(new_mb as usize);
                                                    self.io.queue_write(new_mb, primary_raw);
                                                    self.alloc.dec_ref(mb);
                                                    self.nodes[ni].versions[vi].extents[ei]
                                                        .mirror_block = Some(new_mb);
                                                    res.blocks_healed += 1;
                                                    self.blocks_healed += 1;
                                                }
                                            }
                                        }
                                    }
                                }
                            } else if ext.parity_block.is_some() {
                                res.replicas_checked += 1;
                            }
                        }
                        Err(Status::Locked) => {
                            // Encrypted volume is locked: still verify on-disk CRC32C integrity!
                            if let Ok(raw) = self.io.read_block(
                                self.backend,
                                ext.data_block,
                                self.total_blocks,
                                self.media_profile,
                                true,
                            ) {
                                if crc32c(&raw) != ext.crc32c {
                                    res.corruptions_found += 1;
                                    res.unrecoverable += 1;
                                }
                            } else {
                                res.corruptions_found += 1;
                                res.unrecoverable += 1;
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

        if !self.is_readonly() {
            let _ = self.flush_txg_and_uberblock();
        }
        let elapsed_ns = sched::monotonic_ns().saturating_sub(start_ns);
        res.elapsed_us = (elapsed_ns / 1000).max(1) as u32;
        res
    }

    pub fn list_entries(&self, prefix: &str, max: usize) -> Vec<FsEntryRecord> {
        let norm_pref = prefix.trim().trim_start_matches("zirvfs://").trim_matches('/');
        let mut out = Vec::new();
        for n in &self.nodes {
            if out.len() >= max {
                break;
            }
            if !norm_pref.is_empty() {
                if n.path == norm_pref {
                    continue;
                }
                if !n.path.starts_with(norm_pref) {
                    continue;
                }
                let rest = &n.path[norm_pref.len()..];
                if !rest.starts_with('/') {
                    continue;
                }
            }
            let mut sha = [0u8; 8];
            let (ver_cnt, latest_ver, size_b, ext_cnt, txg, red) = if n.is_dir {
                (0, 0, 0, 0, self.txg, self.redundancy as u8)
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
                (0, 0, 0, 0, self.txg, self.redundancy as u8)
            };

            let mut acl = n.acl_flags;
            if self.is_readonly() {
                acl |= FILE_FLAG_READONLY;
            }
            if (self.vol_flags & FS_VOL_SEALED) != 0 {
                acl |= FILE_FLAG_SYSTEM_SEALED;
            }

            out.push(FsEntryRecord {
                name: copy_fixed::<48>(&n.path),
                is_dir: if n.is_dir { 1 } else { 0 },
                redundancy: red,
                acl_flags: acl,
                _pad: 0,
                version_count: ver_cnt,
                latest_ver,
                size_bytes: size_b,
                extent_count: ext_cnt,
                txg,
                sha256_prefix: sha,
            });
        }
        out
    }

    pub fn log_records(&self, max: usize) -> Vec<FsCommitRecord> {
        let mut out = Vec::new();
        for c in self.commits.iter().rev().take(max) {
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
        out
    }

    pub fn branch_records(&self, max: usize) -> Vec<FsBranchRecord> {
        self.branches
            .iter()
            .take(max)
            .map(|b| FsBranchRecord {
                name: copy_fixed::<24>(&b.name),
                head_commit_id: b.head_commit_id,
                is_active: if b.name == self.active_branch { 1 } else { 0 },
                _pad: [0; 3],
            })
            .collect()
    }

    pub fn file_version_records(&self, path: &str, max: usize) -> KResult<Vec<FsVersionRecord>> {
        let norm = Self::normalize_path(path)?;
        let node = self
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

    pub fn wear_stats_snapshot(&self) -> FsWearStats {
        let (_, _, _, pending_trim) = self.alloc.counts();
        self.wear.stats(pending_trim)
    }

    pub fn io_stats_snapshot(&self) -> FsIoStats {
        self.io.stats(
            self.media_profile,
            self.alloc.outer_allocs,
            self.alloc.mid_allocs,
            self.alloc.inner_allocs,
        )
    }

    pub fn info_snapshot(&self) -> FsInfo {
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
            disk_index: self.backend.disk_index().unwrap_or(0) as u32,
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
            vol_flags: self.vol_flags,
            format_ver: self.format_ver,
            _pad2: 0,
        }
    }
}
