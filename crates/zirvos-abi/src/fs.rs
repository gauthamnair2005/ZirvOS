//! **ZirvFS v1.0** Shared ABI (`#![no_std]`) — CoW, Version Control, Redundancy,
//! SSD/HDD Wear Leveling & HDD-Optimized I/O Telemetry Records.

/// Redundancy & self-healing policy for ZirvFS blocks.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsRedundancy {
    /// Single checksummed copy (detects bit-rot, no replica healing).
    Single = 0,
    /// 2-way mirrored ditto blocks across physically separated allocation zones.
    Mirror2 = 1,
    /// 3+1 XOR stripe parity (`RAID-Z` style), surviving any single corrupted block per stripe.
    ParityRaidZ = 2,
}

impl FsRedundancy {
    pub const fn from_u64(v: u64) -> Option<Self> {
        match v {
            0 => Some(Self::Single),
            1 => Some(Self::Mirror2),
            2 => Some(Self::ParityRaidZ),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "Single (CRC32C)",
            Self::Mirror2 => "Mirror2 (2x Ditto)",
            Self::ParityRaidZ => "Parity (3+1 XOR)",
        }
    }
}

/// Storage media optimization profile controlling wear leveling & HDD elevator scheduling.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsMediaProfile {
    /// Spinning platter HDD: C-LOOK elevator sort, TXG sequential extent coalescing, outer-track hot zone, read-ahead.
    HddRotational = 0,
    /// Solid-State Flash / NVMe: Dynamic + Static wear leveling (`min_wear` allocator + cold migration) & batched TRIM.
    SsdFlash = 1,
    /// Hybrid / Live Media: Balanced C-LOOK sequential coalescing + dynamic/static wear leveling + read-ahead.
    Hybrid = 2,
}

impl FsMediaProfile {
    pub const fn from_u64(v: u64) -> Option<Self> {
        match v {
            0 => Some(Self::HddRotational),
            1 => Some(Self::SsdFlash),
            2 => Some(Self::Hybrid),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HddRotational => "HDD-Optimized",
            Self::SsdFlash => "SSD-WearLevel",
            Self::Hybrid => "Hybrid-Auto",
        }
    }
}

/// Sub-operations dispatched by `Syscall::FsOp`.
#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsOp {
    /// Query volume summary into `FsInfo` (`a1 = *mut FsInfo`).
    Info = 0,
    /// List entries in directory (`a1 = path_ptr`, `a2 = path_len`, `a3 = *mut FsEntryRecord`, `a4 = max`) -> `rdx = count`.
    List = 1,
    /// Read file content with live CRC32C & self-healing (`a1 = path_ptr`, `a2 = path_len`, `a3 = out_ptr`, `a4 = out_cap`) -> `rdx = bytes`.
    Read = 2,
    /// Copy-on-Write file write creating new immutable version (`a1 = path_ptr`, `a2 = path_len`, `a3 = data_ptr`, `a4 = data_len`) -> `rdx = new_version`.
    Write = 3,
    /// Remove file from working tree (historical snapshots remain intact) (`a1 = path_ptr`, `a2 = path_len`).
    Delete = 4,
    /// Create directory (`a1 = path_ptr`, `a2 = path_len`).
    Mkdir = 5,
    /// Create atomic CoW filesystem commit/snapshot (`a1 = msg_ptr`, `a2 = msg_len`) -> `rdx = commit_id`.
    Commit = 6,
    /// List commit history (`a1 = *mut FsCommitRecord`, `a2 = max`) -> `rdx = count`.
    Log = 7,
    /// Create new O(1) CoW branch at current commit (`a1 = name_ptr`, `a2 = name_len`).
    BranchCreate = 8,
    /// List branches (`a1 = *mut FsBranchRecord`, `a2 = max`) -> `rdx = count`.
    BranchList = 9,
    /// Checkout branch name or commit ID (`a1 = target_ptr`, `a2 = target_len`).
    Checkout = 10,
    /// List version history of a file (`a1 = path_ptr`, `a2 = path_len`, `a3 = *mut FsVersionRecord`, `a4 = max`) -> `rdx = count`.
    FileVersions = 11,
    /// O(1) CoW rollback of a file to version `a3` (`a1 = path_ptr`, `a2 = path_len`, `a3 = ver_num`) -> `rdx = new_ver`.
    RollbackFile = 12,
    /// Full cryptographic & CRC32C self-healing scrub (`a1 = *mut FsScrubResult`).
    Scrub = 13,
    /// Fault-injection test: corrupt primary replica sector on disk for `path` (`a1 = path_ptr`, `a2 = path_len`) -> `rdx = corrupted_lba`.
    InjectCorrupt = 14,
    /// Query SSD/HDD wear-leveling metrics (`a1 = *mut FsWearStats`).
    WearStats = 15,
    /// Query HDD C-LOOK elevator & read-ahead I/O stats (`a1 = *mut FsIoStats`).
    IoStats = 16,
    /// Switch media optimization profile (`a1 = FsMediaProfile as u64`).
    SetProfile = 17,
    /// Switch redundancy policy (`a1 = FsRedundancy as u64`).
    SetRedundancy = 18,
    /// Flush pending TXG writeback queue, commit Uberblock, run static wear leveling & TRIM (`a1 = 0`) -> `rdx = txg`.
    Sync = 19,
    /// Probe block device `a1` for filesystem, partition table, media & Uberblock metadata (`a2 = *mut DiskProbeInfo`).
    ProbeDisk = 20,
    /// Format a block device as **ZirvFS v1.0** (`a1 = *const FormatRequest`) -> `rdx = txg`.
    FormatZirvFs = 21,
    /// Format a block device as spec-compliant **FAT32** (`a1 = *const FormatRequest`) -> `rdx = total_clusters`.
    FormatFat32 = 22,
    /// Wipe MBR/GPT/superblock headers & issue TRIM (`a1 = disk_idx`, `a2 = force_flag`).
    WipeDisk = 23,
    /// Mount an existing ZirvFS volume from block device `a1`.
    MountDisk = 24,
    /// Flush pending TXG/Uberblock and safely unmount active ZirvFS volume.
    Unmount = 25,
    /// Initialize a UEFI-compliant Protective MBR + Primary & Backup GPT header (`a1 = disk_idx`, `a2 = force_flag`).
    PartInitGpt = 26,
    /// Parse & list GPT/MBR partitions on disk `a1` (`a2 = *mut PartitionRecord`, `a3 = max`) -> `rdx = count`.
    PartList = 27,
    /// Add a new aligned GPT partition entry (`a1 = *const PartAddRequest`) -> `rdx = partition_index`.
    PartAdd = 28,
    /// Run a live sequential 4 KiB block read benchmark on disk `a1` (`a2 = *mut DiskBenchResult`).
    DiskBench = 29,
    /// Format a block device as native Microsoft **exFAT** (`a1 = *const FormatRequest`) -> `rdx = total_clusters`.
    FormatExfat = 30,
    /// List all mounted VFS filesystems (`/`, `/tmp`, `/run`, `/mnt/*`) (`a1 = *mut MountRecord`, `a2 = max`) -> `rdx = count`.
    MountList = 31,
    /// Mount block device `a1` (auto-detecting ZirvFS v2 or exFAT) at mountpoint (`a2 = mp_ptr`, `a3 = mp_len`, `a4 = flags`) -> `rdx = fs_kind_code`.
    MountAt = 32,
    /// Unmount a VFS mountpoint (`a1 = mp_ptr`, `a2 = mp_len`).
    UnmountPath = 33,
    /// Unlock an AEAD-encrypted ZirvFS volume (`a1 = pass_ptr`, `a2 = pass_len`).
    UnlockVolume = 34,
    /// Zeroize volume encryption key in RAM and lock active encrypted ZirvFS volume.
    LockVolume = 35,
    /// Set per-file ACL / WORM flags (`a1 = path_ptr`, `a2 = path_len`, `a3 = acl_flags`).
    SetFileFlags = 36,
    /// Format a block device or GPT partition as **ZirvFS v2.0** with optional AEAD encryption (`a1 = *const FormatZirvFsExRequest`) -> `rdx = txg`.
    FormatZirvFsEx = 37,
    /// Format a GPT EFI System Partition (FAT32/FAT16 + VFAT LFN) and install ZirvOS UEFI boot files (`a1 = disk_idx`, `a2 = part_idx`, `a3 = flags`) -> `rdx = bytes_written`.
    InstallEsp = 38,
    /// Download full SHA-256-verified OS binaries (`BOOTX64.EFI`, `zirvium.elf`, `rootfs.zirvfs`, `rootfs.sha256`)
    /// from GitHub OTA over TLS 1.3 and atomically update the installed GPT EFI System Partition (`a1 = chan_ptr`, `a2 = chan_len`) -> `rdx = total_bytes`.
    ApplyOtaEsp = 39,
}

impl FsOp {
    pub const fn from_u64(v: u64) -> Option<Self> {
        match v {
            0 => Some(Self::Info),
            1 => Some(Self::List),
            2 => Some(Self::Read),
            3 => Some(Self::Write),
            4 => Some(Self::Delete),
            5 => Some(Self::Mkdir),
            6 => Some(Self::Commit),
            7 => Some(Self::Log),
            8 => Some(Self::BranchCreate),
            9 => Some(Self::BranchList),
            10 => Some(Self::Checkout),
            11 => Some(Self::FileVersions),
            12 => Some(Self::RollbackFile),
            13 => Some(Self::Scrub),
            14 => Some(Self::InjectCorrupt),
            15 => Some(Self::WearStats),
            16 => Some(Self::IoStats),
            17 => Some(Self::SetProfile),
            18 => Some(Self::SetRedundancy),
            19 => Some(Self::Sync),
            20 => Some(Self::ProbeDisk),
            21 => Some(Self::FormatZirvFs),
            22 => Some(Self::FormatFat32),
            23 => Some(Self::WipeDisk),
            24 => Some(Self::MountDisk),
            25 => Some(Self::Unmount),
            26 => Some(Self::PartInitGpt),
            27 => Some(Self::PartList),
            28 => Some(Self::PartAdd),
            29 => Some(Self::DiskBench),
            30 => Some(Self::FormatExfat),
            31 => Some(Self::MountList),
            32 => Some(Self::MountAt),
            33 => Some(Self::UnmountPath),
            34 => Some(Self::UnlockVolume),
            35 => Some(Self::LockVolume),
            36 => Some(Self::SetFileFlags),
            37 => Some(Self::FormatZirvFsEx),
            38 => Some(Self::InstallEsp),
            39 => Some(Self::ApplyOtaEsp),
            _ => None,
        }
    }
}

/// ZirvFS v2.0 volume security & persistence flags.
pub const FS_VOL_READONLY: u32 = 1 << 0;
pub const FS_VOL_ENCRYPTED: u32 = 1 << 1;
pub const FS_VOL_LOCKED: u32 = 1 << 2;
pub const FS_VOL_SEALED: u32 = 1 << 3;
pub const FS_VOL_PERSISTENT: u32 = 1 << 4;
pub const FS_VOL_VERIFIED: u32 = 1 << 5;

/// Per-file ACL / WORM security flags stored in `FsEntryRecord::acl_flags`.
pub const FILE_FLAG_READONLY: u8 = 1 << 0;
pub const FILE_FLAG_IMMUTABLE: u8 = 1 << 1;
pub const FILE_FLAG_ENCRYPTED: u8 = 1 << 2;
pub const FILE_FLAG_SYSTEM_SEALED: u8 = 1 << 3;

/// Overall ZirvFS volume summary returned by `FsOp::Info`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FsInfo {
    pub mounted: u8,
    pub redundancy: u8,
    pub media_profile: u8,
    pub trim_supported: u8,
    pub disk_index: u32,
    pub block_size: u32,
    pub disk_rpm: u32,
    pub total_blocks: u64,
    pub used_blocks: u64,
    pub free_blocks: u64,
    pub cow_shared_blocks: u64,
    pub txg: u64,
    pub file_count: u32,
    pub dir_count: u32,
    pub commit_count: u32,
    pub branch_count: u32,
    pub active_commit_id: u32,
    pub corruptions_detected: u32,
    pub blocks_healed: u32,
    pub uberblock_slot: u32,
    pub root_hash_prefix: [u8; 8],
    pub active_branch: [u8; 24],
    pub volume_label: [u8; 24],
    pub backing_disk: [u8; 24],
    pub vol_flags: u32,
    pub format_ver: u16,
    pub _pad2: u16,
}

impl Default for FsInfo {
    fn default() -> Self {
        Self {
            mounted: 0,
            redundancy: FsRedundancy::Mirror2 as u8,
            media_profile: FsMediaProfile::Hybrid as u8,
            trim_supported: 1,
            disk_index: 0,
            block_size: 4096,
            disk_rpm: 0,
            total_blocks: 0,
            used_blocks: 0,
            free_blocks: 0,
            cow_shared_blocks: 0,
            txg: 0,
            file_count: 0,
            dir_count: 0,
            commit_count: 0,
            branch_count: 0,
            active_commit_id: 0,
            corruptions_detected: 0,
            blocks_healed: 0,
            uberblock_slot: 0,
            root_hash_prefix: [0; 8],
            active_branch: [0; 24],
            volume_label: [0; 24],
            backing_disk: [0; 24],
            vol_flags: 0,
            format_ver: 2,
            _pad2: 0,
        }
    }
}

/// Directory or file entry returned by `FsOp::List`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FsEntryRecord {
    pub name: [u8; 48],
    pub is_dir: u8,
    pub redundancy: u8,
    /// Security ACL / WORM flags (`FILE_FLAG_*`).
    pub acl_flags: u8,
    pub _pad: u8,
    pub version_count: u32,
    pub latest_ver: u32,
    pub size_bytes: u32,
    pub extent_count: u32,
    pub txg: u64,
    pub sha256_prefix: [u8; 8],
}

impl Default for FsEntryRecord {
    fn default() -> Self {
        Self {
            name: [0; 48],
            is_dir: 0,
            redundancy: 1,
            acl_flags: 0,
            _pad: 0,
            version_count: 0,
            latest_ver: 0,
            size_bytes: 0,
            extent_count: 0,
            txg: 0,
            sha256_prefix: [0; 8],
        }
    }
}

/// Whole-filesystem CoW commit/snapshot record returned by `FsOp::Log`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FsCommitRecord {
    pub commit_id: u32,
    pub parent_id: u32,
    pub file_count: u32,
    pub _pad: u32,
    pub txg: u64,
    pub timestamp_ms: u64,
    pub tree_hash_prefix: [u8; 8],
    pub branch: [u8; 24],
    pub message: [u8; 64],
}

impl Default for FsCommitRecord {
    fn default() -> Self {
        Self {
            commit_id: 0,
            parent_id: 0,
            file_count: 0,
            _pad: 0,
            txg: 0,
            timestamp_ms: 0,
            tree_hash_prefix: [0; 8],
            branch: [0; 24],
            message: [0; 64],
        }
    }
}

/// Branch record returned by `FsOp::BranchList`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FsBranchRecord {
    pub name: [u8; 24],
    pub head_commit_id: u32,
    pub is_active: u8,
    pub _pad: [u8; 3],
}

impl Default for FsBranchRecord {
    fn default() -> Self {
        Self {
            name: [0; 24],
            head_commit_id: 0,
            is_active: 0,
            _pad: [0; 3],
        }
    }
}

/// Historical version of a single file returned by `FsOp::FileVersions`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FsVersionRecord {
    pub version: u32,
    pub size_bytes: u32,
    pub block_count: u32,
    pub intact: u8,
    pub redundancy: u8,
    pub _pad: [u8; 2],
    pub txg: u64,
    pub timestamp_ms: u64,
    pub sha256_prefix: [u8; 8],
}

/// Self-healing scrub summary returned by `FsOp::Scrub`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FsScrubResult {
    pub blocks_checked: u32,
    pub replicas_checked: u32,
    pub corruptions_found: u32,
    pub blocks_healed: u32,
    pub unrecoverable: u32,
    pub elapsed_us: u32,
}

/// SSD & HDD wear-leveling telemetry returned by `FsOp::WearStats`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FsWearStats {
    pub total_blocks: u32,
    pub erase_groups: u32,
    pub min_wear: u32,
    pub max_wear: u32,
    pub avg_wear_x100: u32,
    pub wear_delta: u32,
    pub logical_writes: u64,
    pub physical_writes: u64,
    pub waf_x100: u32,
    pub static_migrations: u32,
    pub trim_reclaimed: u32,
    pub pending_trim: u32,
    pub health_pct: u8,
    pub _pad: [u8; 3],
    /// 8-bucket distribution of erase-group wear levels across the volume.
    pub histogram: [u32; 8],
}

/// HDD C-LOOK elevator & read-ahead I/O optimizer telemetry returned by `FsOp::IoStats`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FsIoStats {
    pub media_profile: u8,
    pub _pad: [u8; 3],
    pub head_lba: u64,
    pub dispatched_reads: u64,
    pub dispatched_writes: u64,
    pub coalesced_extents: u64,
    pub sequential_writes: u64,
    pub random_writes: u64,
    pub raw_seek_sectors: u64,
    pub opt_seek_sectors: u64,
    pub seek_reduction_pct: u32,
    pub cache_hits: u32,
    pub cache_misses: u32,
    pub readahead_prefetches: u32,
    pub readahead_hits: u32,
    pub outer_zone_allocs: u32,
    pub mid_zone_allocs: u32,
    pub inner_zone_allocs: u32,
}

/// On-disk filesystem, partition table & media probe result returned by `FsOp::ProbeDisk`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DiskProbeInfo {
    pub disk_index: u32,
    pub sector_size: u32,
    pub sector_count: u64,
    pub capacity_bytes: u64,
    /// `0` = RAM Volume, `1` = SSD Flash, `2` = HDD Rotational.
    pub media_kind: u8,
    pub trim_supported: u8,
    pub read_only: u8,
    pub is_boot_esp: u8,
    pub is_mounted_zirvfs: u8,
    pub uberblocks_valid: u8,
    pub part_count: u8,
    pub _pad: u8,
    pub disk_rpm: u32,
    pub txg: u64,
    pub disk_name: [u8; 16],
    pub fs_kind: [u8; 16],
    pub part_table: [u8; 8],
    pub label: [u8; 24],
    pub uuid_prefix: [u8; 8],
}

impl Default for DiskProbeInfo {
    fn default() -> Self {
        Self {
            disk_index: 0,
            sector_size: 512,
            sector_count: 0,
            capacity_bytes: 0,
            media_kind: 0,
            trim_supported: 0,
            read_only: 0,
            is_boot_esp: 0,
            is_mounted_zirvfs: 0,
            uberblocks_valid: 0,
            part_count: 0,
            _pad: 0,
            disk_rpm: 0,
            txg: 0,
            disk_name: [0; 16],
            fs_kind: [0; 16],
            part_table: [0; 8],
            label: [0; 24],
            uuid_prefix: [0; 8],
        }
    }
}

/// Parameters for `FsOp::FormatZirvFs` and `FsOp::FormatFat32`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FormatRequest {
    pub disk_index: u32,
    pub redundancy: u8,
    /// `0` = HDD, `1` = SSD, `2` = Hybrid, `255` = Auto-detect from drive media.
    pub media_profile: u8,
    /// Bit 0 = Force (override Boot-ESP guard), Bit 1 = Mount immediately after ZirvFS format.
    pub flags: u8,
    pub _pad: u8,
    pub label: [u8; 24],
}

impl Default for FormatRequest {
    fn default() -> Self {
        Self {
            disk_index: 0,
            redundancy: FsRedundancy::Mirror2 as u8,
            media_profile: 255,
            flags: 0x02,
            _pad: 0,
            label: [0; 24],
        }
    }
}

/// Parsed GPT or MBR partition record returned by `FsOp::PartList`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PartitionRecord {
    pub index: u32,
    /// `0` = Unknown, `1` = ZirvFS, `2` = EFI System, `3` = FAT32/Basic Data, `4` = Linux.
    pub kind: u8,
    pub is_gpt: u8,
    pub bootable: u8,
    pub _pad: u8,
    pub start_lba: u64,
    pub end_lba: u64,
    pub sectors: u64,
    pub type_name: [u8; 20],
    pub name: [u8; 32],
}

impl Default for PartitionRecord {
    fn default() -> Self {
        Self {
            index: 0,
            kind: 0,
            is_gpt: 0,
            bootable: 0,
            _pad: 0,
            start_lba: 0,
            end_lba: 0,
            sectors: 0,
            type_name: [0; 20],
            name: [0; 32],
        }
    }
}

/// Parameters for `FsOp::PartAdd`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PartAddRequest {
    pub disk_index: u32,
    /// `1` = ZirvFS, `2` = EFI System, `3` = FAT32/Basic Data, `4` = Linux.
    pub kind: u8,
    pub _pad: [u8; 3],
    /// Size in MiB (`0` = allocate all remaining free space).
    pub size_mib: u32,
    pub name: [u8; 32],
}

impl Default for PartAddRequest {
    fn default() -> Self {
        Self {
            disk_index: 0,
            kind: 1,
            _pad: [0; 3],
            size_mib: 0,
            name: [0; 32],
        }
    }
}

/// Sequential block-read benchmark result returned by `FsOp::DiskBench`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct DiskBenchResult {
    pub disk_index: u32,
    pub blocks_read: u32,
    pub bytes_read: u64,
    pub elapsed_us: u64,
    pub kib_per_sec: u64,
    pub iops: u32,
    pub _pad: u32,
}

/// Active VFS mountpoint summary returned by `FsOp::MountList`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MountRecord {
    pub mountpoint: [u8; 24],
    /// e.g. `"zirvfs-ro"`, `"tmpfs"`, `"zirvfs"`, `"exfat"`.
    pub fs_type: [u8; 16],
    /// e.g. `"iso-rootfs"`, `"ram"`, `"sata0"`, `"ramblk0"`.
    pub device: [u8; 16],
    pub label: [u8; 24],
    pub disk_index: u32,
    /// Bitmask of `FS_VOL_*` flags (`READONLY`, `ENCRYPTED`, `LOCKED`, `SEALED`, `PERSISTENT`, `VERIFIED`).
    pub flags: u32,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub file_count: u32,
    pub _pad: u32,
}

impl Default for MountRecord {
    fn default() -> Self {
        Self {
            mountpoint: [0; 24],
            fs_type: [0; 16],
            device: [0; 16],
            label: [0; 24],
            disk_index: 0,
            flags: 0,
            total_bytes: 0,
            used_bytes: 0,
            free_bytes: 0,
            file_count: 0,
            _pad: 0,
        }
    }
}

/// Extended parameters for `FsOp::FormatZirvFsEx` (supports AEAD encryption, GPT partition offset, and custom mountpoint).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FormatZirvFsExRequest {
    pub disk_index: u32,
    /// `0` = format entire raw disk; `1..=128` = format GPT partition `#part_index`.
    pub part_index: u32,
    pub redundancy: u8,
    /// `0` = HDD, `1` = SSD, `2` = Hybrid, `255` = Auto.
    pub media_profile: u8,
    /// Bit 0 = Force (Boot-ESP override), Bit 1 = Mount after format, Bit 2 = Enable ChaCha20-Poly1305 AEAD, Bit 3 = Read-only seal.
    pub flags: u8,
    pub pass_len: u8,
    pub label: [u8; 24],
    pub passphrase: [u8; 64],
    pub mountpoint: [u8; 24],
}

impl Default for FormatZirvFsExRequest {
    fn default() -> Self {
        Self {
            disk_index: 0,
            part_index: 0,
            redundancy: FsRedundancy::Mirror2 as u8,
            media_profile: 255,
            flags: 0x02,
            pass_len: 0,
            label: [0; 24],
            passphrase: [0; 64],
            mountpoint: [0; 24],
        }
    }
}
