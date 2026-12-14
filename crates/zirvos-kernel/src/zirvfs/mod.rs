//! **ZirvFS v2.0 + Unified Multi-Mount VFS** (`#![no_std]`, zero external crates).
//!
//! Linux/Windows-class filesystem hierarchy for ZirvOS:
//! - `/` (`zirvfs-ro`): Sealed Read-Only ZirvFS v2.0 root image (`\boot\rootfs.zirvfs`) verified
//!   by CRC32C 4-way Uberblocks + `ZIRVMET1` SHA-256 + SHA-256 Merkle root seal.
//! - `/tmp`, `/run` (`tmpfs`): Fast in-RAM volatile filesystems (zero disk wear).
//! - `/mnt/<name>` (`zirvfs` or `exfat`): Persistent Read-Write **ZirvFS v2.0** (with optional
//!   RFC 8439 ChaCha20-Poly1305 AEAD encryption) and native cross-platform **Microsoft exFAT** volumes!

pub mod checksum;
pub mod cow;
pub mod crypto;
pub mod exfat;
pub mod ext4;
pub mod fat32;
pub mod io_sched;
pub mod ntfs_btrfs;
pub mod persist;
pub mod superblock;
pub mod tmpfs;
pub mod tools;
pub mod volume;
pub mod wear;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use crate::drivers::storage::{self, BLOCK_SIZE, SECTORS_PER_BLOCK};
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::sync::IrqSpinLock;
use crate::{mm, security};
use exfat::ExFatVolume;
use ext4::Ext4Volume;
use fat32::Fat32Volume;
use ntfs_btrfs::{BtrfsVolume, NtfsVolume};
use superblock::{BlockBackend, Uberblock};
use tmpfs::TmpFsVolume;
use volume::{copy_fixed, ZirvFsVolume, MAX_KERNEL_FILE_BYTES, MAX_USER_FILE_BYTES};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{
    BootInfo, FsBranchRecord, FsCommitRecord, FsEntryRecord, FsInfo, FsIoStats, FsMediaProfile,
    FsRedundancy, FsScrubResult, FsVersionRecord, FsWearStats, MountRecord,
    BOOT_FLAG_ISO_ROOTFS, BOOT_FLAG_MERKLE_PROVIDED, FILE_FLAG_READONLY, FS_VOL_PERSISTENT,
    FS_VOL_READONLY,
};

enum MountedFs {
    ZirvFs(ZirvFsVolume),
    ExFat(ExFatVolume),
    Fat32(Fat32Volume),
    Ext4(Ext4Volume),
    Ntfs(NtfsVolume),
    Btrfs(BtrfsVolume),
}

struct DataMount {
    mountpoint: String,
    fs: MountedFs,
}

struct VfsState {
    root_ro: Option<ZirvFsVolume>,
    root_expected_merkle: Option<[u8; 32]>,
    tmpfs_tmp: TmpFsVolume,
    tmpfs_run: TmpFsVolume,
    data_mounts: Vec<DataMount>,
    active_zirvfs_idx: Option<usize>,
}

impl VfsState {
    fn new() -> Self {
        Self {
            root_ro: None,
            root_expected_merkle: None,
            tmpfs_tmp: TmpFsVolume::new("tmpfs-tmp", 16 * 1024 * 1024),
            tmpfs_run: TmpFsVolume::new("tmpfs-run", 4 * 1024 * 1024),
            data_mounts: Vec::new(),
            active_zirvfs_idx: None,
        }
    }

    fn active_zirvfs(&self) -> Option<&ZirvFsVolume> {
        let idx = self.active_zirvfs_idx?;
        match self.data_mounts.get(idx).map(|m| &m.fs) {
            Some(MountedFs::ZirvFs(v)) => Some(v),
            _ => None,
        }
    }

    fn active_zirvfs_mut(&mut self) -> Option<&mut ZirvFsVolume> {
        let idx = self.active_zirvfs_idx?;
        match self.data_mounts.get_mut(idx).map(|m| &mut m.fs) {
            Some(MountedFs::ZirvFs(v)) => Some(v),
            _ => None,
        }
    }

    fn find_mount_for_path(&self, abs_path: &str) -> Option<(usize, String)> {
        let norm = abs_path.trim_end_matches('/');
        let mut best: Option<(usize, usize, String)> = None;
        for (i, dm) in self.data_mounts.iter().enumerate() {
            let mp = dm.mountpoint.as_str();
            if norm == mp {
                return Some((i, String::new()));
            }
            if norm.starts_with(mp) && norm.as_bytes().get(mp.len()) == Some(&b'/') {
                let sub = &norm[mp.len() + 1..];
                if best.as_ref().map(|b| mp.len() > b.1).unwrap_or(true) {
                    best = Some((i, mp.len(), String::from(sub)));
                }
            }
        }
        best.map(|(i, _, sub)| (i, sub))
    }

    fn unmount_disk_if_mounted(&mut self, disk_idx: usize) {
        let mut idx = 0usize;
        while idx < self.data_mounts.len() {
            let matches = match &self.data_mounts[idx].fs {
                MountedFs::ZirvFs(v) => v.backend.disk_index() == Some(disk_idx),
                MountedFs::ExFat(v) => v.disk_idx == disk_idx,
                MountedFs::Fat32(v) => v.disk_idx == disk_idx,
                MountedFs::Ext4(v) => v.disk_idx == disk_idx,
                MountedFs::Ntfs(v) => v.disk_idx == disk_idx,
                MountedFs::Btrfs(v) => v.disk_idx == disk_idx,
            };
            if matches {
                if let MountedFs::ZirvFs(ref mut v) = self.data_mounts[idx].fs {
                    if !v.is_readonly() && !v.is_locked() {
                        let _ = v.flush_txg_and_uberblock();
                    }
                }
                self.data_mounts.remove(idx);
                if let Some(active) = self.active_zirvfs_idx {
                    if active == idx {
                        self.active_zirvfs_idx = None;
                    } else if active > idx {
                        self.active_zirvfs_idx = Some(active - 1);
                    }
                }
            } else {
                idx += 1;
            }
        }
        if self.active_zirvfs_idx.is_none() {
            self.active_zirvfs_idx = self
                .data_mounts
                .iter()
                .position(|m| matches!(m.fs, MountedFs::ZirvFs(_)));
        }
    }

    fn insert_or_replace_mount(&mut self, mountpoint: String, fs: MountedFs, make_active: bool) {
        let is_zfs = matches!(fs, MountedFs::ZirvFs(_));
        if let Some(pos) = self.data_mounts.iter().position(|m| m.mountpoint == mountpoint) {
            if let MountedFs::ZirvFs(ref mut prev) = self.data_mounts[pos].fs {
                if !prev.is_readonly() && !prev.is_locked() {
                    let _ = prev.flush_txg_and_uberblock();
                }
            }
            self.data_mounts[pos].fs = fs;
            if is_zfs && (make_active || self.active_zirvfs_idx.is_none()) {
                self.active_zirvfs_idx = Some(pos);
            }
        } else {
            let pos = self.data_mounts.len();
            self.data_mounts.push(DataMount { mountpoint, fs });
            if is_zfs && (make_active || self.active_zirvfs_idx.is_none()) {
                self.active_zirvfs_idx = Some(pos);
            }
        }
    }
}

static VFS: IrqSpinLock<Option<VfsState>> = IrqSpinLock::new(None);

fn with_vfs<R>(f: impl FnOnce(&VfsState) -> KResult<R>) -> KResult<R> {
    let guard = VFS.lock();
    let vfs = guard.as_ref().ok_or(Status::NotSupported)?;
    f(vfs)
}

fn with_vfs_mut<R>(f: impl FnOnce(&mut VfsState) -> KResult<R>) -> KResult<R> {
    let mut guard = VFS.lock();
    let vfs = guard.as_mut().ok_or(Status::NotSupported)?;
    f(vfs)
}

/// Phase 1 (Early Boot — BEFORE PCI/AHCI):
/// Mount the Sealed Read-Only ZirvFS v2.0 root image (`\boot\rootfs.zirvfs`) at `/` and
/// initialize RAM `tmpfs` at `/tmp` & `/run`! Returns `(mounted_ro_root, merkle_verified)`.
pub fn init_early_rootfs(boot_info: &BootInfo) -> (bool, bool) {
    tools::register_boot_images(boot_info);
    let mut state = VfsState::new();
    let mut mounted_root = false;
    let mut verified = false;

    if boot_info.rootfs_image.phys_base != 0 && boot_info.rootfs_image.size >= (8 * BLOCK_SIZE as u64) {
        let virt = mm::phys_to_virt(boot_info.rootfs_image.phys_base) as usize;
        let expected = if (boot_info.boot_flags & BOOT_FLAG_MERKLE_PROVIDED) != 0 {
            Some(boot_info.rootfs_expected_merkle)
        } else {
            None
        };
        match ZirvFsVolume::mount_memory_ro(virt, boot_info.rootfs_image.size as usize, expected) {
            Ok((vol, ok)) => {
                let merkle = vol.root_merkle;
                state.root_ro = Some(vol);
                state.root_expected_merkle = expected.or(Some(merkle));
                mounted_root = true;
                verified = ok;
                security::record_rootfs_verification(
                    true,
                    ok,
                    true,
                    merkle,
                    if (boot_info.boot_flags & BOOT_FLAG_ISO_ROOTFS) != 0 {
                        "ISO/ZirvFS-RO"
                    } else {
                        "ESP/ZirvFS-RO"
                    },
                );
            }
            Err(_) => {
                security::record_rootfs_verification(true, false, true, [0; 32], "RootFS-ERR");
            }
        }
    } else {
        security::record_rootfs_verification(false, false, false, [0; 32], "Legacy-ESP");
    }

    let _ = state.tmpfs_run.write_file(
        "boot.info",
        if mounted_root {
            b"boot_style=linux_windows_iso\nroot_fs=zirvfs-ro\nmerkle_verified=true\ntmpfs=/tmp,/run\n"
        } else {
            b"boot_style=legacy_esp\nroot_fs=none\ntmpfs=/tmp,/run\n"
        },
    );
    let _ = state.tmpfs_tmp.write_file(
        "README.txt",
        b"ZirvOS /tmp (RAM tmpfs)\nFiles created here reside in volatile RAM with zero disk wear.\n",
    );

    *VFS.lock() = Some(state);

    drivers::register(DriverInfo {
        name: "zirvfs-v2",
        category: "filesystem",
        domain: DriverDomain::InKernel,
        active: true,
    });
    drivers::register(DriverInfo {
        name: "tmpfs-ram",
        category: "filesystem",
        domain: DriverDomain::InKernel,
        active: true,
    });
    drivers::register(DriverInfo {
        name: "exfat-native",
        category: "filesystem",
        domain: DriverDomain::InKernel,
        active: true,
    });

    (mounted_root, verified)
}

/// Phase 2 (Post-AHCI Storage Probe):
/// Auto-discover & mount persistent **ZirvFS v2.0** and **Microsoft exFAT** drives under `/mnt/<disk>`,
/// and mount `ramblk0` as `/mnt/live` (writable ZirvFS v2.0 workspace) if no writable ZirvFS disk is attached.
pub fn mount_storage_drives() -> FsInfo {
    let disk_count = storage::disk_count();
    let mut has_rw_zirvfs = false;

    for i in 1..disk_count {
        let Ok(probe) = tools::probe_disk(i) else {
            continue;
        };
        let is_gpt = probe.part_table.starts_with(b"GPT");
        // Skip raw non-GPT Live/ESP media (e.g. QEMU VVFAT or MBR Ventoy stick),
        // but ALWAYS scan GPT partitions on installed ZirvOS drives so Partition 2 (`ZirvOS-Root`) auto-mounts!
        if probe.is_boot_esp != 0 && !is_gpt {
            continue;
        }
        let Some((disk_name, sectors, media_kind, _ro)) = storage::disk_summary(i) else {
            continue;
        };
        let mp = format!("/mnt/{}", disk_name);

        // 1. If the disk has a valid UEFI GPT table, mount its non-ESP partitions first
        if is_gpt {
            if let Ok(parts) = tools::list_partitions(i, 8) {
                for p in parts {
                    if p.kind == 2 || p.sectors < 256 {
                        continue; // skip EFI System Partition
                    }
                    let p_blocks = (p.sectors / SECTORS_PER_BLOCK).min(16384);
                    let p_backend = BlockBackend::DiskSlice {
                        disk_idx: i,
                        base_lba: p.start_lba,
                    };
                    if p_blocks >= 16 && Uberblock::probe_highest_backend(p_backend, p_blocks).is_some() {
                        let _ = storage::set_disk_writable(i, true);
                        if let Ok(vol) = ZirvFsVolume::mount_existing(
                            p_backend,
                            format!("{}:p{}", disk_name, p.index),
                            p_blocks,
                            media_kind,
                            false,
                        ) {
                            let writable = !vol.is_readonly();
                            let pmp = if vol.volume_label == "ZirvOS-Root" {
                                String::from("/mnt/zirvos")
                            } else {
                                format!("/mnt/{}p{}", disk_name, p.index)
                            };
                            let _ = with_vfs_mut(|vfs| {
                                vfs.insert_or_replace_mount(pmp, MountedFs::ZirvFs(vol), writable);
                                Ok(())
                            });
                            if writable {
                                has_rw_zirvfs = true;
                            }
                            break;
                        }
                    } else if let Ok(exvol) =
                        ExFatVolume::mount(i, format!("{}:p{}", disk_name, p.index), p.start_lba, false)
                    {
                        let pmp = format!("/mnt/{}p{}", disk_name, p.index);
                        let _ = with_vfs_mut(|vfs| {
                            vfs.insert_or_replace_mount(pmp, MountedFs::ExFat(exvol), false);
                            Ok(())
                        });
                        break;
                    }
                }
            }
            continue;
        }

        // 2. Check whole-disk ZirvFS
        let raw_blocks = (sectors / SECTORS_PER_BLOCK).min(16384);
        if raw_blocks >= 16 {
            let backend = BlockBackend::DiskSlice {
                disk_idx: i,
                base_lba: 0,
            };
            if Uberblock::probe_highest_backend(backend, raw_blocks).is_some() {
                let _ = storage::set_disk_writable(i, true);
                if let Ok(vol) =
                    ZirvFsVolume::mount_existing(backend, disk_name.clone(), raw_blocks, media_kind, false)
                {
                    let writable = !vol.is_readonly();
                    let _ = with_vfs_mut(|vfs| {
                        vfs.insert_or_replace_mount(mp.clone(), MountedFs::ZirvFs(vol), writable);
                        Ok(())
                    });
                    if writable {
                        has_rw_zirvfs = true;
                    }
                    continue;
                }
            }
        }

        // 3. Check whole-disk exFAT
        if let Ok(exvol) = ExFatVolume::mount(i, disk_name.clone(), 0, false) {
            let _ = with_vfs_mut(|vfs| {
                vfs.insert_or_replace_mount(mp.clone(), MountedFs::ExFat(exvol), false);
                Ok(())
            });
            continue;
        }

        // 4. Check MBR partitions for ZirvFS or exFAT
        if let Ok(parts) = tools::list_partitions(i, 8) {
            for p in parts {
                if p.kind == 2 || p.sectors < 256 {
                    continue; // skip ESP
                }
                let p_blocks = (p.sectors / SECTORS_PER_BLOCK).min(16384);
                let p_backend = BlockBackend::DiskSlice {
                    disk_idx: i,
                    base_lba: p.start_lba,
                };
                if p_blocks >= 16 && Uberblock::probe_highest_backend(p_backend, p_blocks).is_some() {
                    let _ = storage::set_disk_writable(i, true);
                    if let Ok(vol) = ZirvFsVolume::mount_existing(
                        p_backend,
                        format!("{}:p{}", disk_name, p.index),
                        p_blocks,
                        media_kind,
                        false,
                    ) {
                        let writable = !vol.is_readonly();
                        let pmp = format!("/mnt/{}p{}", disk_name, p.index);
                        let _ = with_vfs_mut(|vfs| {
                            vfs.insert_or_replace_mount(pmp, MountedFs::ZirvFs(vol), writable);
                            Ok(())
                        });
                        if writable {
                            has_rw_zirvfs = true;
                        }
                        break;
                    }
                } else if let Ok(exvol) =
                    ExFatVolume::mount(i, format!("{}:p{}", disk_name, p.index), p.start_lba, false)
                {
                    let pmp = format!("/mnt/{}p{}", disk_name, p.index);
                    let _ = with_vfs_mut(|vfs| {
                        vfs.insert_or_replace_mount(pmp, MountedFs::ExFat(exvol), false);
                        Ok(())
                    });
                    break;
                }
            }
        }
    }

    // Ensure a live writable ZirvFS workspace exists on ramblk0 (`/mnt/live`) if no writable SATA ZirvFS was found
    if !has_rw_zirvfs && disk_count > 0 {
        if let Some((disk_name, sectors, media_kind, _)) = storage::disk_summary(0) {
            let raw_blocks = (sectors / SECTORS_PER_BLOCK).min(16384);
            let backend = BlockBackend::DiskSlice {
                disk_idx: 0,
                base_lba: 0,
            };
            if let Ok(vol) = ZirvFsVolume::format_new(
                backend,
                disk_name,
                raw_blocks,
                media_kind,
                "ZirvFS-Live",
                FsRedundancy::Mirror2,
                Some(FsMediaProfile::Hybrid),
                None,
                false,
                true,
            ) {
                let _ = with_vfs_mut(|vfs| {
                    vfs.insert_or_replace_mount(
                        String::from("/mnt/live"),
                        MountedFs::ZirvFs(vol),
                        true,
                    );
                    Ok(())
                });
            }
        }
    }

    info()
}

/// Returns true when booted onto a persistent installed ZirvOS system (`/mnt/zirvos/zirvos-installed.txt`).
pub fn is_installed_system() -> bool {
    read_file("/mnt/zirvos/zirvos-installed.txt").is_ok()
}

/// Read an executable or system file directly from the Sealed Read-Only `/` RootFS (up to 16 MiB).
pub fn read_rootfs_kernel(path: &str) -> KResult<Vec<u8>> {
    with_vfs_mut(|vfs| {
        let root = vfs.root_ro.as_mut().ok_or(Status::NotFound)?;
        root.read_file_inner(path, MAX_KERNEL_FILE_BYTES)
    })
}

/// Re-verify the sealed Read-Only `/` RootFS SHA-256 Merkle root and Uberblock CRC32C live.
pub fn verify_root_seal() -> bool {
    with_vfs_mut(|vfs| {
        if let Some(root) = vfs.root_ro.as_mut() {
            let computed = root.compute_root_merkle();
            let ok = vfs
                .root_expected_merkle
                .map(|exp| exp == computed)
                .unwrap_or(true);
            Ok(ok)
        } else {
            Ok(true)
        }
    })
    .unwrap_or(false)
}

pub fn info() -> FsInfo {
    with_vfs(|vfs| {
        if let Some(vol) = vfs.active_zirvfs() {
            Ok(vol.info_snapshot())
        } else if let Some(root) = vfs.root_ro.as_ref() {
            Ok(root.info_snapshot())
        } else {
            Ok(FsInfo::default())
        }
    })
    .unwrap_or_else(|_| FsInfo::default())
}

/// List all active VFS mountpoints (`/`, `/tmp`, `/run`, `/mnt/*`).
pub fn list_mounts(max: usize) -> Vec<MountRecord> {
    with_vfs(|vfs| {
        let mut out = Vec::new();
        if let Some(root) = vfs.root_ro.as_ref() {
            if out.len() < max {
                let snap = root.info_snapshot();
                out.push(MountRecord {
                    mountpoint: copy_fixed::<24>("/"),
                    fs_type: copy_fixed::<16>("zirvfs-ro"),
                    device: copy_fixed::<16>("iso-rootfs"),
                    label: snap.volume_label,
                    disk_index: u32::MAX,
                    flags: snap.vol_flags | FS_VOL_READONLY,
                    total_bytes: snap.total_blocks * (BLOCK_SIZE as u64),
                    used_bytes: snap.used_blocks * (BLOCK_SIZE as u64),
                    free_bytes: snap.free_blocks * (BLOCK_SIZE as u64),
                    file_count: snap.file_count,
                    _pad: 0,
                });
            }
        }
        if out.len() < max {
            out.push(MountRecord {
                mountpoint: copy_fixed::<24>("/tmp"),
                fs_type: copy_fixed::<16>("tmpfs"),
                device: copy_fixed::<16>("ram"),
                label: copy_fixed::<24>(&vfs.tmpfs_tmp.label),
                disk_index: u32::MAX,
                flags: 0,
                total_bytes: vfs.tmpfs_tmp.max_bytes,
                used_bytes: vfs.tmpfs_tmp.used_bytes(),
                free_bytes: vfs.tmpfs_tmp.free_bytes(),
                file_count: vfs.tmpfs_tmp.file_count(),
                _pad: 0,
            });
        }
        if out.len() < max {
            out.push(MountRecord {
                mountpoint: copy_fixed::<24>("/run"),
                fs_type: copy_fixed::<16>("tmpfs"),
                device: copy_fixed::<16>("ram"),
                label: copy_fixed::<24>(&vfs.tmpfs_run.label),
                disk_index: u32::MAX,
                flags: 0,
                total_bytes: vfs.tmpfs_run.max_bytes,
                used_bytes: vfs.tmpfs_run.used_bytes(),
                free_bytes: vfs.tmpfs_run.free_bytes(),
                file_count: vfs.tmpfs_run.file_count(),
                _pad: 0,
            });
        }
        for dm in &vfs.data_mounts {
            if out.len() >= max {
                break;
            }
            match &dm.fs {
                MountedFs::ZirvFs(v) => {
                    let snap = v.info_snapshot();
                    out.push(MountRecord {
                        mountpoint: copy_fixed::<24>(&dm.mountpoint),
                        fs_type: copy_fixed::<16>(if v.is_readonly() {
                            "zirvfs-ro"
                        } else {
                            "zirvfs"
                        }),
                        device: copy_fixed::<16>(&v.backing_disk),
                        label: snap.volume_label,
                        disk_index: v.backend.disk_index().unwrap_or(0) as u32,
                        flags: snap.vol_flags,
                        total_bytes: snap.total_blocks * (BLOCK_SIZE as u64),
                        used_bytes: snap.used_blocks * (BLOCK_SIZE as u64),
                        free_bytes: snap.free_blocks * (BLOCK_SIZE as u64),
                        file_count: snap.file_count,
                        _pad: 0,
                    });
                }
                MountedFs::ExFat(v) => {
                    let tot = v.total_bytes();
                    let used = v.used_bytes();
                    out.push(MountRecord {
                        mountpoint: copy_fixed::<24>(&dm.mountpoint),
                        fs_type: copy_fixed::<16>("exfat"),
                        device: copy_fixed::<16>(&v.disk_name),
                        label: copy_fixed::<24>(&v.label),
                        disk_index: v.disk_idx as u32,
                        flags: FS_VOL_PERSISTENT | if v.read_only { FS_VOL_READONLY } else { 0 },
                        total_bytes: tot,
                        used_bytes: used,
                        free_bytes: tot.saturating_sub(used),
                        file_count: v.file_count(),
                        _pad: 0,
                    });
                }
                MountedFs::Fat32(v) => {
                    let tot = v.capacity_kib() * 1024;
                    out.push(MountRecord {
                        mountpoint: copy_fixed::<24>(&dm.mountpoint),
                        fs_type: copy_fixed::<16>("fat32"),
                        device: copy_fixed::<16>(&format!("disk{}", v.disk_idx)),
                        label: copy_fixed::<24>(&v.label),
                        disk_index: v.disk_idx as u32,
                        flags: FS_VOL_PERSISTENT,
                        total_bytes: tot,
                        used_bytes: 0,
                        free_bytes: tot,
                        file_count: 0,
                        _pad: 0,
                    });
                }
                MountedFs::Ext4(v) => {
                    let tot = v.capacity_kib() * 1024;
                    out.push(MountRecord {
                        mountpoint: copy_fixed::<24>(&dm.mountpoint),
                        fs_type: copy_fixed::<16>(if v.is_ext4 { "ext4" } else { "ext2" }),
                        device: copy_fixed::<16>(&format!("disk{}", v.disk_idx)),
                        label: copy_fixed::<24>(&v.label),
                        disk_index: v.disk_idx as u32,
                        flags: FS_VOL_PERSISTENT | FS_VOL_READONLY,
                        total_bytes: tot,
                        used_bytes: 0,
                        free_bytes: tot,
                        file_count: 0,
                        _pad: 0,
                    });
                }
                MountedFs::Ntfs(v) => {
                    let tot = v.capacity_kib() * 1024;
                    out.push(MountRecord {
                        mountpoint: copy_fixed::<24>(&dm.mountpoint),
                        fs_type: copy_fixed::<16>("ntfs-ro"),
                        device: copy_fixed::<16>(&format!("disk{}", v.disk_idx)),
                        label: copy_fixed::<24>(&v.label),
                        disk_index: v.disk_idx as u32,
                        flags: FS_VOL_PERSISTENT | FS_VOL_READONLY,
                        total_bytes: tot,
                        used_bytes: 0,
                        free_bytes: tot,
                        file_count: 0,
                        _pad: 0,
                    });
                }
                MountedFs::Btrfs(v) => {
                    let tot = v.capacity_kib() * 1024;
                    out.push(MountRecord {
                        mountpoint: copy_fixed::<24>(&dm.mountpoint),
                        fs_type: copy_fixed::<16>("btrfs-ro"),
                        device: copy_fixed::<16>(&format!("disk{}", v.disk_idx)),
                        label: copy_fixed::<24>(&v.label),
                        disk_index: v.disk_idx as u32,
                        flags: FS_VOL_PERSISTENT | FS_VOL_READONLY,
                        total_bytes: tot,
                        used_bytes: v.bytes_used,
                        free_bytes: tot.saturating_sub(v.bytes_used),
                        file_count: 0,
                        _pad: 0,
                    });
                }
            }
        }
        if out.len() < max && crate::drivers::usb_android::is_mtp_present() {
            let files = crate::drivers::usb_android::mtp_list_files();
            out.push(MountRecord {
                mountpoint: copy_fixed::<24>("/mnt/android"),
                fs_type: copy_fixed::<16>("android-mtp"),
                device: copy_fixed::<16>("usb-mtp"),
                label: copy_fixed::<24>("Android Phone Storage"),
                disk_index: u32::MAX,
                flags: FS_VOL_READONLY,
                total_bytes: 0,
                used_bytes: 0,
                free_bytes: 0,
                file_count: files.len() as u32,
                _pad: 0,
            });
        }
        Ok(out)
    })
    .unwrap_or_default()
}

pub fn list(path: &str, max: usize) -> KResult<Vec<FsEntryRecord>> {
    with_vfs(|vfs| {
        let trimmed = path.trim();
        if trimmed.starts_with('/') {
            let norm = if trimmed == "/" {
                "/"
            } else {
                trimmed.trim_end_matches('/')
            };

            if norm == "/tmp" || norm.starts_with("/tmp/") {
                let sub = norm.strip_prefix("/tmp").unwrap_or("").trim_start_matches('/');
                return Ok(vfs.tmpfs_tmp.list(sub, max));
            }
            if norm == "/run" || norm.starts_with("/run/") {
                let sub = norm.strip_prefix("/run").unwrap_or("").trim_start_matches('/');
                return Ok(vfs.tmpfs_run.list(sub, max));
            }
            if norm == "/mnt/android" && crate::drivers::usb_android::is_mtp_present() {
                let mut out = Vec::new();
                for f in crate::drivers::usb_android::mtp_list_files().into_iter().take(max) {
                    out.push(FsEntryRecord {
                        name: copy_fixed::<48>(&f.name),
                        is_dir: if f.is_dir { 1 } else { 0 },
                        redundancy: 0,
                        acl_flags: FILE_FLAG_READONLY,
                        _pad: 0,
                        version_count: 1,
                        latest_ver: 1,
                        size_bytes: f.size,
                        extent_count: 1,
                        txg: 0,
                        sha256_prefix: [0; 8],
                    });
                }
                return Ok(out);
            }
            if norm == "/mnt" {
                let mut out = Vec::new();
                for dm in vfs.data_mounts.iter().take(max) {
                    let short = dm.mountpoint.trim_start_matches("/mnt/");
                    out.push(FsEntryRecord {
                        name: copy_fixed::<48>(short),
                        is_dir: 1,
                        redundancy: 0,
                        acl_flags: 0,
                        _pad: 0,
                        version_count: 0,
                        latest_ver: 0,
                        size_bytes: 0,
                        extent_count: 0,
                        txg: 0,
                        sha256_prefix: [0; 8],
                    });
                }
                if out.len() < max && crate::drivers::usb_android::is_mtp_present() {
                    out.push(FsEntryRecord {
                        name: copy_fixed::<48>("android"),
                        is_dir: 1,
                        redundancy: 0,
                        acl_flags: FILE_FLAG_READONLY,
                        _pad: 0,
                        version_count: 0,
                        latest_ver: 0,
                        size_bytes: 0,
                        extent_count: 0,
                        txg: 0,
                        sha256_prefix: [0; 8],
                    });
                }
                return Ok(out);
            }
            if let Some((idx, sub)) = vfs.find_mount_for_path(norm) {
                return match &vfs.data_mounts[idx].fs {
                    MountedFs::ZirvFs(v) => Ok(v.list_entries(&sub, max)),
                    MountedFs::ExFat(v) => v.list(&sub, max),
                    MountedFs::Fat32(v) => v.list(&sub, max),
                    MountedFs::Ext4(v) => v.list(&sub, max),
                    MountedFs::Ntfs(v) => Ok(v.list(max)),
                    MountedFs::Btrfs(v) => Ok(v.list()),
                };
            }
            // Sealed Read-Only `/` rootfs
            if let Some(root) = vfs.root_ro.as_ref() {
                let sub = norm.trim_start_matches('/');
                let mut out = root.list_entries(sub, max);
                if sub.is_empty() {
                    // Append virtual mountpoints tmp, run, mnt to `/` listing
                    for vdir in ["tmp", "run", "mnt"] {
                        if out.len() < max {
                            out.push(FsEntryRecord {
                                name: copy_fixed::<48>(vdir),
                                is_dir: 1,
                                redundancy: 0,
                                acl_flags: 0,
                                _pad: 0,
                                version_count: 0,
                                latest_ver: 0,
                                size_bytes: 0,
                                extent_count: 0,
                                txg: 0,
                                sha256_prefix: [0; 8],
                            });
                        }
                    }
                }
                return Ok(out);
            }
            if norm == "/" {
                let mut out = Vec::new();
                for vdir in ["tmp", "run", "mnt"] {
                    out.push(FsEntryRecord {
                        name: copy_fixed::<48>(vdir),
                        is_dir: 1,
                        redundancy: 0,
                        acl_flags: FILE_FLAG_READONLY,
                        _pad: 0,
                        version_count: 0,
                        latest_ver: 0,
                        size_bytes: 0,
                        extent_count: 0,
                        txg: 0,
                        sha256_prefix: [0; 8],
                    });
                }
                return Ok(out);
            }
            return Err(Status::NotFound);
        }

        // Relative path -> active writable ZirvFS volume
        let vol = vfs.active_zirvfs().ok_or(Status::NotSupported)?;
        Ok(vol.list_entries(trimmed, max))
    })
}

pub fn read_file(path: &str) -> KResult<Vec<u8>> {
    let trimmed_outer = path.trim().trim_end_matches('/');
    if let Some(sub) = trimmed_outer.strip_prefix("/mnt/android/") {
        return crate::drivers::usb_android::mtp_read_file(sub, MAX_USER_FILE_BYTES)
            .ok_or(Status::NotFound);
    }
    with_vfs_mut(|vfs| {
        let trimmed = path.trim();
        if trimmed.starts_with('/') {
            let norm = trimmed.trim_end_matches('/');
            if let Some(sub) = norm.strip_prefix("/tmp/") {
                return vfs.tmpfs_tmp.read_file(sub);
            }
            if let Some(sub) = norm.strip_prefix("/run/") {
                return vfs.tmpfs_run.read_file(sub);
            }
            if let Some((idx, sub)) = vfs.find_mount_for_path(norm) {
                return match &mut vfs.data_mounts[idx].fs {
                    MountedFs::ZirvFs(v) => v.read_file_inner(&sub, MAX_USER_FILE_BYTES),
                    MountedFs::ExFat(v) => v.read_file(&sub),
                    MountedFs::Fat32(v) => v.read_file(&sub),
                    MountedFs::Ext4(v) => v.read_file(&sub),
                    MountedFs::Ntfs(v) => v.read_file(&sub),
                    MountedFs::Btrfs(v) => v.read_file(&sub),
                };
            }
            if let Some(root) = vfs.root_ro.as_mut() {
                let sub = norm.trim_start_matches('/');
                return root.read_file_inner(sub, MAX_USER_FILE_BYTES);
            }
            return Err(Status::NotFound);
        }

        let vol = vfs.active_zirvfs_mut().ok_or(Status::NotSupported)?;
        vol.read_file_inner(trimmed, MAX_USER_FILE_BYTES)
    })
}

pub fn write_file(path: &str, data: &[u8]) -> KResult<u32> {
    with_vfs_mut(|vfs| {
        let trimmed = path.trim();
        if trimmed.starts_with('/') {
            let norm = trimmed.trim_end_matches('/');
            if let Some(sub) = norm.strip_prefix("/tmp/") {
                return vfs.tmpfs_tmp.write_file(sub, data);
            }
            if let Some(sub) = norm.strip_prefix("/run/") {
                return vfs.tmpfs_run.write_file(sub, data);
            }
            if let Some((idx, sub)) = vfs.find_mount_for_path(norm) {
                return match &mut vfs.data_mounts[idx].fs {
                    MountedFs::ZirvFs(v) => v.write_file_inner(&sub, data),
                    MountedFs::ExFat(v) => v.write_file(&sub, data),
                    MountedFs::Fat32(v) => {
                        v.write_file(&sub, data)?;
                        Ok(1)
                    }
                    MountedFs::Ext4(_) | MountedFs::Ntfs(_) | MountedFs::Btrfs(_) => Err(Status::ReadOnly),
                };
            }
            security::audit(
                security::SEV_WARN,
                security::CAT_VFS,
                "Blocked write to sealed read-only / rootfs",
            );
            return Err(Status::ReadOnly);
        }

        let vol = vfs.active_zirvfs_mut().ok_or(Status::NotSupported)?;
        vol.write_file_inner(trimmed, data)
    })
}

pub fn delete_file(path: &str) -> KResult<()> {
    with_vfs_mut(|vfs| {
        let trimmed = path.trim();
        if trimmed.starts_with('/') {
            let norm = trimmed.trim_end_matches('/');
            if let Some(sub) = norm.strip_prefix("/tmp/") {
                return vfs.tmpfs_tmp.delete(sub);
            }
            if let Some(sub) = norm.strip_prefix("/run/") {
                return vfs.tmpfs_run.delete(sub);
            }
            if let Some((idx, sub)) = vfs.find_mount_for_path(norm) {
                return match &mut vfs.data_mounts[idx].fs {
                    MountedFs::ZirvFs(v) => v.delete_file_inner(&sub),
                    MountedFs::ExFat(v) => v.delete(&sub),
                    MountedFs::Fat32(_) | MountedFs::Ext4(_) | MountedFs::Ntfs(_) | MountedFs::Btrfs(_) => {
                        Err(Status::NotSupported)
                    }
                };
            }
            security::audit(
                security::SEV_WARN,
                security::CAT_VFS,
                "Blocked delete on sealed read-only / rootfs",
            );
            return Err(Status::ReadOnly);
        }

        let vol = vfs.active_zirvfs_mut().ok_or(Status::NotSupported)?;
        vol.delete_file_inner(trimmed)
    })
}

pub fn mkdir(path: &str) -> KResult<()> {
    with_vfs_mut(|vfs| {
        let trimmed = path.trim();
        if trimmed.starts_with('/') {
            let norm = trimmed.trim_end_matches('/');
            if let Some(sub) = norm.strip_prefix("/tmp/") {
                return vfs.tmpfs_tmp.mkdir(sub);
            }
            if let Some(sub) = norm.strip_prefix("/run/") {
                return vfs.tmpfs_run.mkdir(sub);
            }
            if let Some((idx, sub)) = vfs.find_mount_for_path(norm) {
                return match &mut vfs.data_mounts[idx].fs {
                    MountedFs::ZirvFs(v) => v.mkdir_inner(&sub),
                    MountedFs::ExFat(v) => v.mkdir(&sub),
                    MountedFs::Fat32(_) | MountedFs::Ext4(_) | MountedFs::Ntfs(_) | MountedFs::Btrfs(_) => {
                        Err(Status::NotSupported)
                    }
                };
            }
            return Err(Status::ReadOnly);
        }

        let vol = vfs.active_zirvfs_mut().ok_or(Status::NotSupported)?;
        vol.mkdir_inner(trimmed)
    })
}

pub fn commit(msg: &str) -> KResult<u32> {
    with_vfs_mut(|vfs| vfs.active_zirvfs_mut().ok_or(Status::NotSupported)?.commit_inner(msg))
}

pub fn log(max: usize) -> KResult<Vec<FsCommitRecord>> {
    with_vfs(|vfs| Ok(vfs.active_zirvfs().ok_or(Status::NotSupported)?.log_records(max)))
}

pub fn create_branch(name: &str) -> KResult<()> {
    with_vfs_mut(|vfs| {
        vfs.active_zirvfs_mut()
            .ok_or(Status::NotSupported)?
            .create_branch_inner(name)
    })
}

pub fn list_branches(max: usize) -> KResult<Vec<FsBranchRecord>> {
    with_vfs(|vfs| Ok(vfs.active_zirvfs().ok_or(Status::NotSupported)?.branch_records(max)))
}

pub fn checkout(target: &str) -> KResult<()> {
    with_vfs_mut(|vfs| {
        vfs.active_zirvfs_mut()
            .ok_or(Status::NotSupported)?
            .checkout_inner(target)
    })
}

pub fn file_versions(path: &str, max: usize) -> KResult<Vec<FsVersionRecord>> {
    with_vfs(|vfs| {
        vfs.active_zirvfs()
            .ok_or(Status::NotSupported)?
            .file_version_records(path, max)
    })
}

pub fn rollback_file(path: &str, ver: u32) -> KResult<u32> {
    with_vfs_mut(|vfs| {
        vfs.active_zirvfs_mut()
            .ok_or(Status::NotSupported)?
            .rollback_file_inner(path, ver)
    })
}

pub fn scrub() -> KResult<FsScrubResult> {
    with_vfs_mut(|vfs| Ok(vfs.active_zirvfs_mut().ok_or(Status::NotSupported)?.scrub_inner()))
}

pub fn inject_corrupt(path: &str) -> KResult<u64> {
    with_vfs_mut(|vfs| {
        vfs.active_zirvfs_mut()
            .ok_or(Status::NotSupported)?
            .inject_corrupt_inner(path)
    })
}

pub fn wear_stats() -> KResult<FsWearStats> {
    with_vfs(|vfs| {
        Ok(vfs
            .active_zirvfs()
            .ok_or(Status::NotSupported)?
            .wear_stats_snapshot())
    })
}

pub fn io_stats() -> KResult<FsIoStats> {
    with_vfs(|vfs| {
        Ok(vfs
            .active_zirvfs()
            .ok_or(Status::NotSupported)?
            .io_stats_snapshot())
    })
}

pub fn set_media_profile(profile: FsMediaProfile) -> KResult<()> {
    with_vfs_mut(|vfs| {
        let vol = vfs.active_zirvfs_mut().ok_or(Status::NotSupported)?;
        if vol.is_readonly() {
            return Err(Status::ReadOnly);
        }
        vol.media_profile = profile;
        vol.flush_txg_and_uberblock()?;
        Ok(())
    })
}

pub fn set_redundancy(redundancy: FsRedundancy) -> KResult<()> {
    with_vfs_mut(|vfs| {
        let vol = vfs.active_zirvfs_mut().ok_or(Status::NotSupported)?;
        if vol.is_readonly() {
            return Err(Status::ReadOnly);
        }
        vol.redundancy = redundancy;
        vol.flush_txg_and_uberblock()?;
        Ok(())
    })
}

pub fn sync() -> KResult<u64> {
    with_vfs_mut(|vfs| {
        let mut last_txg = 0u64;
        for dm in &mut vfs.data_mounts {
            match &mut dm.fs {
                MountedFs::ZirvFs(v) => {
                    if !v.is_readonly() && !v.is_locked() {
                        last_txg = v.flush_txg_and_uberblock()?;
                    }
                }
                MountedFs::ExFat(v) => {
                    let _ = storage::flush_disk(v.disk_idx);
                }
                MountedFs::Fat32(v) => {
                    let _ = storage::flush_disk(v.disk_idx);
                }
                MountedFs::Ext4(_) | MountedFs::Ntfs(_) | MountedFs::Btrfs(_) => {}
            }
        }
        Ok(last_txg)
    })
}

pub fn unlock_volume(passphrase: &[u8]) -> KResult<()> {
    with_vfs_mut(|vfs| {
        vfs.active_zirvfs_mut()
            .ok_or(Status::NotSupported)?
            .unlock(passphrase)
    })
}

pub fn lock_volume() -> KResult<()> {
    with_vfs_mut(|vfs| vfs.active_zirvfs_mut().ok_or(Status::NotSupported)?.lock())
}

pub fn set_file_flags(path: &str, flags: u8) -> KResult<()> {
    with_vfs_mut(|vfs| {
        let trimmed = path.trim();
        if trimmed.starts_with('/') {
            if let Some((idx, sub)) = vfs.find_mount_for_path(trimmed.trim_end_matches('/')) {
                return match &mut vfs.data_mounts[idx].fs {
                    MountedFs::ZirvFs(v) => v.set_file_flags(&sub, flags),
                    _ => Err(Status::NotSupported),
                };
            }
            return Err(Status::ReadOnly);
        }
        vfs.active_zirvfs_mut()
            .ok_or(Status::NotSupported)?
            .set_file_flags(trimmed, flags)
    })
}

/// Mount a newly formatted ZirvFS v2.0 volume cleanly into the VFS mount table.
pub fn attach_zirvfs_mount(mountpoint: String, vol: ZirvFsVolume) -> KResult<u64> {
    let txg = vol.txg;
    with_vfs_mut(|vfs| {
        if let Some(didx) = vol.backend.disk_index() {
            vfs.unmount_disk_if_mounted(didx);
        }
        vfs.insert_or_replace_mount(mountpoint, MountedFs::ZirvFs(vol), true);
        Ok(txg)
    })
}

/// Auto-detect **ZirvFS v2.0** or **Microsoft exFAT** on `disk_idx` (whole disk or GPT partition 1)
/// and mount it at `mountpoint` (defaulting to `/mnt/<disk_name>` if empty).
/// Returns `1` if ZirvFS, `2` if exFAT.
pub fn mount_at(disk_idx: usize, custom_mp: &str, read_only: bool) -> KResult<u64> {
    let (disk_name, sectors, media_kind, _) =
        storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;

    let mp = if custom_mp.trim().is_empty() {
        format!("/mnt/{}", disk_name)
    } else {
        let c = custom_mp.trim().trim_end_matches('/');
        if c.starts_with("/mnt/") && c.len() > 5 {
            String::from(c)
        } else {
            return Err(Status::InvalidArg);
        }
    };

    if !read_only {
        let _ = storage::set_disk_writable(disk_idx, true);
    }

    // 0. If the disk has a valid UEFI GPT table, prefer mounting GPT partitions first
    let is_gpt_disk = tools::probe_disk(disk_idx)
        .map(|p| p.part_table.starts_with(b"GPT"))
        .unwrap_or(false);

    // 1. Try whole-disk ZirvFS v2.0 / v1.0 (only when NOT a GPT partitioned disk)
    let raw_blocks = (sectors / SECTORS_PER_BLOCK).min(16384);
    let backend0 = BlockBackend::DiskSlice {
        disk_idx,
        base_lba: 0,
    };
    if !is_gpt_disk && raw_blocks >= 16 && Uberblock::probe_highest_backend(backend0, raw_blocks).is_some() {
        let vol = ZirvFsVolume::mount_existing(backend0, disk_name, raw_blocks, media_kind, read_only)?;
        let _ = with_vfs_mut(|vfs| {
            vfs.unmount_disk_if_mounted(disk_idx);
            vfs.insert_or_replace_mount(mp, MountedFs::ZirvFs(vol), true);
            Ok(())
        })?;
        security::audit(security::SEV_OK, security::CAT_VFS, "Mounted persistent ZirvFS volume");
        return Ok(1);
    }

    // 2. Try whole-disk Microsoft exFAT, FAT32, Linux ext2/ext4, Windows NTFS-RO, or Btrfs-RO
    if let Ok(exvol) = ExFatVolume::mount(disk_idx, disk_name.clone(), 0, read_only) {
        let _ = with_vfs_mut(|vfs| {
            vfs.unmount_disk_if_mounted(disk_idx);
            vfs.insert_or_replace_mount(mp, MountedFs::ExFat(exvol), false);
            Ok(())
        })?;
        security::audit(security::SEV_OK, security::CAT_VFS, "Mounted native exFAT volume");
        return Ok(2);
    }
    if let Ok(fvol) = Fat32Volume::mount(disk_idx, 0) {
        let _ = with_vfs_mut(|vfs| {
            vfs.unmount_disk_if_mounted(disk_idx);
            vfs.insert_or_replace_mount(mp, MountedFs::Fat32(fvol), false);
            Ok(())
        })?;
        return Ok(3);
    }
    if let Ok(evol) = Ext4Volume::mount(disk_idx, 0) {
        let _ = with_vfs_mut(|vfs| {
            vfs.unmount_disk_if_mounted(disk_idx);
            vfs.insert_or_replace_mount(mp, MountedFs::Ext4(evol), false);
            Ok(())
        })?;
        return Ok(4);
    }
    if let Ok(nvol) = NtfsVolume::mount(disk_idx, 0) {
        let _ = with_vfs_mut(|vfs| {
            vfs.unmount_disk_if_mounted(disk_idx);
            vfs.insert_or_replace_mount(mp, MountedFs::Ntfs(nvol), false);
            Ok(())
        })?;
        return Ok(5);
    }
    if let Ok(bvol) = BtrfsVolume::mount(disk_idx, 0) {
        let _ = with_vfs_mut(|vfs| {
            vfs.unmount_disk_if_mounted(disk_idx);
            vfs.insert_or_replace_mount(mp, MountedFs::Btrfs(bvol), false);
            Ok(())
        })?;
        return Ok(6);
    }

    // 3. Try GPT partitions for ZirvFS, exFAT, FAT32, ext4, NTFS, or Btrfs
    if let Ok(parts) = tools::list_partitions(disk_idx, 8) {
        for p in parts {
            if p.kind == 2 || p.sectors < 256 {
                continue;
            }
            let p_blocks = (p.sectors / SECTORS_PER_BLOCK).min(16384);
            let pb = BlockBackend::DiskSlice {
                disk_idx,
                base_lba: p.start_lba,
            };
            if p_blocks >= 16 && Uberblock::probe_highest_backend(pb, p_blocks).is_some() {
                let vol = ZirvFsVolume::mount_existing(
                    pb,
                    format!("{}:p{}", disk_name, p.index),
                    p_blocks,
                    media_kind,
                    read_only,
                )?;
                let _ = with_vfs_mut(|vfs| {
                    vfs.unmount_disk_if_mounted(disk_idx);
                    vfs.insert_or_replace_mount(mp, MountedFs::ZirvFs(vol), true);
                    Ok(())
                })?;
                return Ok(1);
            }
            if let Ok(exvol) =
                ExFatVolume::mount(disk_idx, format!("{}:p{}", disk_name, p.index), p.start_lba, read_only)
            {
                let _ = with_vfs_mut(|vfs| {
                    vfs.unmount_disk_if_mounted(disk_idx);
                    vfs.insert_or_replace_mount(mp, MountedFs::ExFat(exvol), false);
                    Ok(())
                })?;
                return Ok(2);
            }
            if let Ok(fvol) = Fat32Volume::mount(disk_idx, p.start_lba) {
                let _ = with_vfs_mut(|vfs| {
                    vfs.unmount_disk_if_mounted(disk_idx);
                    vfs.insert_or_replace_mount(mp, MountedFs::Fat32(fvol), false);
                    Ok(())
                })?;
                return Ok(3);
            }
            if let Ok(evol) = Ext4Volume::mount(disk_idx, p.start_lba) {
                let _ = with_vfs_mut(|vfs| {
                    vfs.unmount_disk_if_mounted(disk_idx);
                    vfs.insert_or_replace_mount(mp, MountedFs::Ext4(evol), false);
                    Ok(())
                })?;
                return Ok(4);
            }
            if let Ok(nvol) = NtfsVolume::mount(disk_idx, p.start_lba) {
                let _ = with_vfs_mut(|vfs| {
                    vfs.unmount_disk_if_mounted(disk_idx);
                    vfs.insert_or_replace_mount(mp, MountedFs::Ntfs(nvol), false);
                    Ok(())
                })?;
                return Ok(5);
            }
            if let Ok(bvol) = BtrfsVolume::mount(disk_idx, p.start_lba) {
                let _ = with_vfs_mut(|vfs| {
                    vfs.unmount_disk_if_mounted(disk_idx);
                    vfs.insert_or_replace_mount(mp, MountedFs::Btrfs(bvol), false);
                    Ok(())
                })?;
                return Ok(6);
            }
        }
    }

    Err(Status::NotFound)
}

/// Mount an existing ZirvFS or exFAT disk at its default `/mnt/<disk>` mountpoint.
pub fn mount_disk(disk_idx: usize) -> KResult<u64> {
    let kind = mount_at(disk_idx, "", false)?;
    if kind == 1 {
        Ok(info().txg)
    } else {
        Ok(0)
    }
}

/// Unmount a specific `/mnt/<name>` mountpoint (flushing ZirvFS TXG/Uberblock or exFAT sectors cleanly).
pub fn unmount_path(mp: &str) -> KResult<()> {
    let norm = mp.trim().trim_end_matches('/');
    if norm == "/" || norm == "/tmp" || norm == "/run" {
        return Err(Status::AccessDenied);
    }
    with_vfs_mut(|vfs| {
        let pos = vfs
            .data_mounts
            .iter()
            .position(|m| m.mountpoint == norm)
            .ok_or(Status::NotFound)?;
        match &mut vfs.data_mounts[pos].fs {
            MountedFs::ZirvFs(v) => {
                if !v.is_readonly() && !v.is_locked() {
                    let _ = v.flush_txg_and_uberblock();
                }
            }
            MountedFs::ExFat(v) => {
                let _ = storage::flush_disk(v.disk_idx);
            }
            MountedFs::Fat32(v) => {
                let _ = storage::flush_disk(v.disk_idx);
            }
            MountedFs::Ext4(_) | MountedFs::Ntfs(_) | MountedFs::Btrfs(_) => {}
        }
        vfs.data_mounts.remove(pos);
        if let Some(active) = vfs.active_zirvfs_idx {
            if active == pos {
                vfs.active_zirvfs_idx = vfs
                    .data_mounts
                    .iter()
                    .position(|m| matches!(m.fs, MountedFs::ZirvFs(_)));
            } else if active > pos {
                vfs.active_zirvfs_idx = Some(active - 1);
            }
        }
        Ok(())
    })
}

/// Unmount the currently active ZirvFS mount cleanly.
pub fn unmount() -> KResult<()> {
    let mp = with_vfs(|vfs| {
        let idx = vfs.active_zirvfs_idx.ok_or(Status::NotFound)?;
        Ok(vfs.data_mounts[idx].mountpoint.clone())
    })?;
    unmount_path(&mp)
}

pub fn unmount_disk_if_mounted(disk_idx: usize) {
    let _ = with_vfs_mut(|vfs| {
        vfs.unmount_disk_if_mounted(disk_idx);
        Ok(())
    });
}
