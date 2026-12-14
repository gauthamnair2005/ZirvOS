//! Disk Formatting, Partitioning (UEFI GPT & MBR), Filesystem Probing (`blkid`/`lsblk`)
//! & Raw Block Benchmarking Tools for **ZirvOS** (`#![no_std]`, zero external crates).

use alloc::vec;
use alloc::vec::Vec;
use super::checksum::crc32_ieee;
use super::exfat::{self, EXFAT_OEM_NAME};
use super::superblock::{BlockBackend, Uberblock};
use crate::drivers::storage::{self, StorageMediaKind, BLOCK_SIZE, SECTORS_PER_BLOCK, SECTOR_SIZE};
use crate::sync::IrqSpinLock;
use crate::{mm, sched, security};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{
    BootInfo, DiskBenchResult, DiskProbeInfo, FormatRequest, FormatZirvFsExRequest, FsMediaProfile,
    FsRedundancy, PartAddRequest, PartitionRecord, BOOT_FLAG_MERKLE_PROVIDED, FS_VOL_ENCRYPTED,
    FS_VOL_READONLY,
};

#[derive(Clone, Copy)]
struct BootPayloadImages {
    boot_efi_phys: u64,
    boot_efi_size: usize,
    kernel_phys: u64,
    kernel_size: usize,
    rootfs_phys: u64,
    rootfs_size: usize,
    rootfs_merkle: [u8; 32],
    has_merkle: bool,
}

static BOOT_IMAGES: IrqSpinLock<Option<BootPayloadImages>> = IrqSpinLock::new(None);

/// Retain physical pointers to `BOOTX64.EFI`, `zirvium.elf`, `rootfs.zirvfs`, and `rootfs.sha256`
/// (in permanently reserved UEFI `LoaderData` frames) so `Install OS` can create standalone bootable drives.
pub fn register_boot_images(boot_info: &BootInfo) {
    *BOOT_IMAGES.lock() = Some(BootPayloadImages {
        boot_efi_phys: boot_info.boot_efi_image.phys_base,
        boot_efi_size: boot_info.boot_efi_image.size as usize,
        kernel_phys: boot_info.kernel_image.phys_base,
        kernel_size: boot_info.kernel_image.size as usize,
        rootfs_phys: boot_info.rootfs_image.phys_base,
        rootfs_size: boot_info.rootfs_image.size as usize,
        rootfs_merkle: boot_info.rootfs_expected_merkle,
        has_merkle: (boot_info.boot_flags & BOOT_FLAG_MERKLE_PROVIDED) != 0,
    });
}

// Mixed-endian UEFI GPT Type GUIDs
const GUID_ZIRVFS: [u8; 16] = [
    0x56, 0x52, 0x49, 0x5A, 0x53, 0x46, 0x4F, 0x43, 0x57, 0x31, 0x5A, 0x49, 0x52, 0x56, 0x4F, 0x53,
];
const GUID_ESP: [u8; 16] = [
    0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B,
];
const GUID_BASIC_DATA: [u8; 16] = [
    0xA2, 0xA0, 0xD0, 0xEB, 0xE5, 0xB9, 0x33, 0x44, 0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7,
];
const GUID_LINUX_FS: [u8; 16] = [
    0xAF, 0x3D, 0xC6, 0x0F, 0x83, 0x84, 0x72, 0x47, 0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4,
];

fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let b = s.as_bytes();
    let n = b.len().min(N);
    out[..n].copy_from_slice(&b[..n]);
    out
}

fn trim_cstr(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..end]).unwrap_or("").trim()
}

fn read_u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn read_u64_le(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

/// Detect whether `disk_idx` actually holds ZirvOS's live UEFI Boot medium (e.g. QEMU VVFAT,
/// ZirvOS ESP USB, or Ventoy USB). Never misclassify an internal local SATA/NVMe disk merely
/// because it has a standard Windows/Linux GPT EFI System Partition!
fn detect_boot_esp(disk_idx: usize, sec0: &[u8; SECTOR_SIZE], sec1: &[u8; SECTOR_SIZE]) -> bool {
    // Live RAM disk (disk 0) is never the firmware boot media
    if disk_idx == 0 {
        return false;
    }
    let has_zirv_or_ventoy = |s: &str| -> bool {
        s.contains("QEMU")
            || s.contains("ZIRVOS")
            || s.contains("VENTOY")
            || s.contains("VTOYEFI")
    };
    // Check QEMU VVFAT / ZirvOS / Ventoy OEM or FAT volume label on LBA 0
    if let Ok(oem) = core::str::from_utf8(&sec0[3..11]) {
        if oem.contains("QEMU") || oem.contains("ZIRVOS") {
            return true;
        }
    }
    if &sec0[82..87] == b"FAT32" {
        if let Ok(lbl) = core::str::from_utf8(&sec0[71..82]) {
            if has_zirv_or_ventoy(lbl) {
                return true;
            }
        }
    }
    if &sec0[54..59] == b"FAT16" {
        if let Ok(lbl) = core::str::from_utf8(&sec0[43..54]) {
            if has_zirv_or_ventoy(lbl) {
                return true;
            }
        }
    }
    // Check MBR partition table for Ventoy / ZirvOS / QEMU FAT boot partition labels
    if sec0[510] == 0x55 && sec0[511] == 0xAA {
        for p in 0..4usize {
            let off = 446 + p * 16;
            let p_type = sec0[off + 4];
            let p_lba = read_u32_le(sec0, off + 8) as u64;
            if (p_type == 0xEF || p_type == 0x0B || p_type == 0x0C || p_type == 0x06 || p_type == 0x07) && p_lba > 0 {
                let mut vbr = [0u8; SECTOR_SIZE];
                if storage::read_sector(disk_idx, p_lba, &mut vbr).is_ok() {
                    if let Ok(oem) = core::str::from_utf8(&vbr[3..11]) {
                        if has_zirv_or_ventoy(oem) {
                            return true;
                        }
                    }
                    if let Ok(lbl) = core::str::from_utf8(&vbr[43..54]) {
                        if has_zirv_or_ventoy(lbl) {
                            return true;
                        }
                    }
                    if let Ok(lbl32) = core::str::from_utf8(&vbr[71..82]) {
                        if has_zirv_or_ventoy(lbl32) {
                            return true;
                        }
                    }
                }
            }
        }
    }
    // Check GPT entries: ONLY flag if the ESP partition itself carries a ZirvOS / Ventoy label
    if &sec1[0..8] == b"EFI PART" {
        let mut ent = [0u8; SECTOR_SIZE];
        if storage::read_sector(disk_idx, 2, &mut ent).is_ok() {
            for e in 0..4usize {
                let eoff = e * 128;
                if ent[eoff..eoff + 16] == GUID_ESP {
                    let start_lba = read_u64_le(&ent, eoff + 32);
                    if start_lba > 0 {
                        let mut vbr = [0u8; SECTOR_SIZE];
                        if storage::read_sector(disk_idx, start_lba, &mut vbr).is_ok() {
                            if let Ok(oem) = core::str::from_utf8(&vbr[3..11]) {
                                if has_zirv_or_ventoy(oem) {
                                    return true;
                                }
                            }
                            if let Ok(lbl) = core::str::from_utf8(&vbr[71..82]) {
                                if has_zirv_or_ventoy(lbl) {
                                    return true;
                                }
                            }
                            if let Ok(lbl16) = core::str::from_utf8(&vbr[43..54]) {
                                if has_zirv_or_ventoy(lbl16) {
                                    return true;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    false
}

/// Probe block device `disk_idx` for media traits, filesystem signature, Uberblock ring & partitions.
pub fn probe_disk(disk_idx: usize) -> KResult<DiskProbeInfo> {
    let (name, sectors, media_kind, read_only) =
        storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;

    let mut info = DiskProbeInfo::default();
    info.disk_index = disk_idx as u32;
    info.sector_size = SECTOR_SIZE as u32;
    info.sector_count = sectors;
    info.capacity_bytes = sectors.saturating_mul(SECTOR_SIZE as u64);
    info.read_only = if read_only { 1 } else { 0 };
    info.disk_name = copy_fixed::<16>(&name);

    match media_kind {
        StorageMediaKind::RamVolume => {
            info.media_kind = 0;
            info.trim_supported = 1;
            info.disk_rpm = 0;
        }
        StorageMediaKind::SsdFlash { trim_supported } => {
            info.media_kind = 1;
            info.trim_supported = if trim_supported { 1 } else { 0 };
            info.disk_rpm = 0;
        }
        StorageMediaKind::HddRotational { rpm } => {
            info.media_kind = 2;
            info.trim_supported = 0;
            info.disk_rpm = rpm;
        }
    }

    let cur_fs = super::info();
    if cur_fs.mounted != 0 && cur_fs.disk_index == disk_idx as u32 {
        info.is_mounted_zirvfs = 1;
    }

    let mut sec0 = [0u8; SECTOR_SIZE];
    let mut sec1 = [0u8; SECTOR_SIZE];
    let _ = storage::read_sector(disk_idx, 0, &mut sec0);
    if sectors > 1 {
        let _ = storage::read_sector(disk_idx, 1, &mut sec1);
    }

    info.is_boot_esp = if detect_boot_esp(disk_idx, &sec0, &sec1) {
        1
    } else {
        0
    };

    // 1. Check UEFI GPT first (a GPT disk uses LBA 0 Protective MBR + LBA 1 "EFI PART",
    //    so it must take precedence over any stale whole-disk ZirvFS Uberblocks from an earlier format!)
    if &sec1[0..8] == b"EFI PART" {
        info.part_table = copy_fixed::<8>("GPT");
        info.fs_kind = copy_fixed::<16>("GPT-Disk");
        info.uuid_prefix.copy_from_slice(&sec1[56..64]);
        let parts = list_partitions(disk_idx, 32).unwrap_or_default();
        info.part_count = parts.len().min(255) as u8;
        if let Some(first) = parts.first() {
            let tn = trim_cstr(&first.type_name);
            if !tn.is_empty() {
                info.label = copy_fixed::<24>(trim_cstr(&first.name));
            }
        }
        return Ok(info);
    }

    // 2. Check 4-way whole-disk ZirvFS Uberblock Ring
    let raw_blocks = (sectors / SECTORS_PER_BLOCK).min(16384);
    let mut valid_ubs = 0u8;
    let mut best_ub: Option<Uberblock> = None;
    if raw_blocks >= 16 {
        let slots = Uberblock::slot_blocks(raw_blocks);
        let mut blk_buf = [0u8; BLOCK_SIZE];
        for &b in &slots {
            if storage::read_block(disk_idx, b, &mut blk_buf).is_ok() {
                if let Some(ub) = Uberblock::decode(&blk_buf) {
                    valid_ubs += 1;
                    if best_ub.map(|x| ub.txg > x.txg).unwrap_or(true) {
                        best_ub = Some(ub);
                    }
                }
            }
        }
    }

    if let Some(ub) = best_ub {
        info.uberblocks_valid = valid_ubs;
        info.txg = ub.txg;
        let kind_str = if ub.version >= 2 {
            if (ub.vol_flags & FS_VOL_ENCRYPTED) != 0 {
                "ZirvFS2[ENC]"
            } else if (ub.vol_flags & FS_VOL_READONLY) != 0 {
                "ZirvFS2[RO]"
            } else {
                "ZirvFS v2.0"
            }
        } else {
            "ZirvFS v1.0"
        };
        info.fs_kind = copy_fixed::<16>(kind_str);
        info.part_table = copy_fixed::<8>("ZFS-UB");
        info.label = ub.volume_label;
        info.uuid_prefix.copy_from_slice(&ub.root_merkle[0..8]);
        return Ok(info);
    }

    // 3. Check Microsoft exFAT / FAT32 / FAT16 VBR on LBA 0
    if sec0[510] == 0x55 && sec0[511] == 0xAA {
        if &sec0[3..11] == EXFAT_OEM_NAME {
            info.part_table = copy_fixed::<8>("VBR");
            info.fs_kind = copy_fixed::<16>("exFAT");
            info.uuid_prefix[0..4].copy_from_slice(&sec0[100..104]);
            if let Ok(exvol) = exfat::ExFatVolume::mount(disk_idx, name.clone(), 0, true) {
                info.label = copy_fixed::<24>(&exvol.label);
            } else {
                info.label = copy_fixed::<24>("EXFAT");
            }
            return Ok(info);
        }
        if &sec0[82..87] == b"FAT32" {
            info.part_table = copy_fixed::<8>("VBR");
            info.fs_kind = copy_fixed::<16>("FAT32");
            let lbl = core::str::from_utf8(&sec0[71..82]).unwrap_or("NO NAME").trim();
            info.label = copy_fixed::<24>(lbl);
            info.uuid_prefix[0..4].copy_from_slice(&sec0[67..71]);
            return Ok(info);
        }
        if &sec0[54..59] == b"FAT16" || &sec0[54..59] == b"FAT12" {
            info.part_table = copy_fixed::<8>("VBR");
            info.fs_kind = copy_fixed::<16>("FAT16");
            let lbl = core::str::from_utf8(&sec0[43..54]).unwrap_or("NO NAME").trim();
            info.label = copy_fixed::<24>(lbl);
            info.uuid_prefix[0..4].copy_from_slice(&sec0[39..43]);
            return Ok(info);
        }

        // Classic MBR
        info.part_table = copy_fixed::<8>("MBR");
        let parts = list_partitions(disk_idx, 4).unwrap_or_default();
        info.part_count = parts.len() as u8;
        if info.is_boot_esp != 0 {
            info.fs_kind = copy_fixed::<16>("UEFI-ESP");
            info.label = copy_fixed::<24>("ZIRVOS-BOOT");
        } else if !parts.is_empty() {
            info.fs_kind = copy_fixed::<16>("MBR-Parts");
        } else {
            info.fs_kind = copy_fixed::<16>("MBR-Empty");
        }
        return Ok(info);
    }

    info.part_table = copy_fixed::<8>("None");
    info.fs_kind = copy_fixed::<16>("Raw/Unformatted");
    Ok(info)
}

fn guard_boot_esp(disk_idx: usize, force: bool) -> KResult<()> {
    if force {
        return Ok(());
    }
    let probe = probe_disk(disk_idx)?;
    if probe.is_boot_esp != 0 {
        security::audit(
            security::SEV_ALERT,
            security::CAT_STORAGE,
            "Boot-ESP Guard blocked destructive format/wipe!",
        );
        return Err(Status::AccessDenied);
    }
    Ok(())
}

/// Wipe MBR, GPT, and ZirvFS superblock headers from `disk_idx` & discard freed blocks.
pub fn wipe_disk(disk_idx: usize, force: bool) -> KResult<()> {
    guard_boot_esp(disk_idx, force)?;
    let (_, sectors, _, _) = storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;

    super::unmount_disk_if_mounted(disk_idx);

    storage::set_disk_writable(disk_idx, true)?;
    let zero_sec = [0u8; SECTOR_SIZE];
    let head_end = 34u64.min(sectors);
    for lba in 0..head_end {
        storage::write_sector(disk_idx, lba, &zero_sec)?;
    }
    let tail_start = sectors.saturating_sub(34);
    for lba in tail_start..sectors {
        storage::write_sector(disk_idx, lba, &zero_sec)?;
    }
    let capped_blocks = (sectors / SECTORS_PER_BLOCK).min(16384);
    if capped_blocks >= 16 {
        let zero_blk = [0u8; BLOCK_SIZE];
        for &b in &Uberblock::slot_blocks(capped_blocks) {
            let _ = storage::write_block(disk_idx, b, &zero_blk);
        }
    }
    storage::flush_disk(disk_idx)?;
    security::audit(security::SEV_WARN, security::CAT_STORAGE, "Wiped disk partition/FS headers");
    Ok(())
}

/// Format `disk_idx` (or GPT partition) as persistent **ZirvFS v2.0** with optional ChaCha20-Poly1305 AEAD encryption.
pub fn format_zirvfs_ex(req: &FormatZirvFsExRequest) -> KResult<u64> {
    let disk_idx = req.disk_index as usize;
    let force = (req.flags & 0x01) != 0;
    let mount_after = (req.flags & 0x02) != 0;
    let encrypt = (req.flags & 0x04) != 0;
    let readonly_seal = (req.flags & 0x08) != 0;
    guard_boot_esp(disk_idx, force)?;

    let (disk_name, sectors, media_kind, _) =
        storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;

    let (base_lba, slice_sectors, display_name) = if req.part_index > 0 {
        let parts = list_partitions(disk_idx, 32)?;
        let part = parts
            .into_iter()
            .find(|p| p.index == req.part_index)
            .ok_or(Status::NotFound)?;
        (
            part.start_lba,
            part.sectors,
            alloc::format!("{}:p{}", disk_name, part.index),
        )
    } else {
        (0, sectors, disk_name.clone())
    };

    let total_blocks = (slice_sectors / SECTORS_PER_BLOCK).min(16384);
    if total_blocks < 32 {
        return Err(Status::OutOfMemory);
    }

    let redundancy =
        FsRedundancy::from_u64(req.redundancy as u64).unwrap_or(FsRedundancy::Mirror2);
    let custom_prof = if req.media_profile == 255 {
        None
    } else {
        FsMediaProfile::from_u64(req.media_profile as u64)
    };

    let lbl_str = trim_cstr(&req.label);
    let label = if lbl_str.is_empty() {
        "ZirvFS-Vol"
    } else {
        lbl_str
    };

    let pass_slice = if encrypt && req.pass_len > 0 {
        let plen = (req.pass_len as usize).min(req.passphrase.len());
        Some(&req.passphrase[..plen])
    } else {
        None
    };

    super::unmount_disk_if_mounted(disk_idx);
    storage::set_disk_writable(disk_idx, true)?;

    let backend = BlockBackend::DiskSlice { disk_idx, base_lba };
    let vol = super::volume::ZirvFsVolume::format_new(
        backend,
        display_name,
        total_blocks,
        media_kind,
        label,
        redundancy,
        custom_prof,
        pass_slice,
        readonly_seal,
        true,
    )?;
    let txg = vol.txg;

    security::audit(
        security::SEV_OK,
        security::CAT_STORAGE,
        if encrypt {
            "Formatted ZirvFS v2.0 volume (ChaCha20-Poly1305 AEAD)"
        } else {
            "Formatted persistent ZirvFS v2.0 volume"
        },
    );

    if mount_after {
        let custom_mp = trim_cstr(&req.mountpoint);
        let mp = if custom_mp.starts_with("/mnt/") && custom_mp.len() > 5 {
            alloc::string::String::from(custom_mp)
        } else if req.part_index > 0 {
            alloc::format!("/mnt/{}p{}", disk_name, req.part_index)
        } else {
            alloc::format!("/mnt/{}", disk_name)
        };
        super::attach_zirvfs_mount(mp, vol)
    } else {
        Ok(txg)
    }
}

/// Format `disk_idx` as persistent **ZirvFS v2.0** (backwards-compatible `FormatRequest` entrypoint).
pub fn format_zirvfs(req: &FormatRequest) -> KResult<u64> {
    let ex = FormatZirvFsExRequest {
        disk_index: req.disk_index,
        part_index: 0,
        redundancy: req.redundancy,
        media_profile: req.media_profile,
        flags: req.flags,
        pass_len: 0,
        label: req.label,
        passphrase: [0; 64],
        mountpoint: [0; 24],
    };
    format_zirvfs_ex(&ex)
}

/// Format `disk_idx` as a spec-compliant **Microsoft exFAT** volume and optionally mount it under `/mnt/<disk>`.
pub fn format_exfat(req: &FormatRequest) -> KResult<u64> {
    let disk_idx = req.disk_index as usize;
    let force = (req.flags & 0x01) != 0;
    let mount_after = (req.flags & 0x02) != 0;
    guard_boot_esp(disk_idx, force)?;

    let (_, sectors, _, _) = storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;
    if sectors < 256 {
        return Err(Status::OutOfMemory);
    }

    super::unmount_disk_if_mounted(disk_idx);
    let lbl = trim_cstr(&req.label);
    let clusters = exfat::format_exfat(disk_idx, 0, sectors, lbl)?;
    security::audit(
        security::SEV_OK,
        security::CAT_STORAGE,
        "Formatted native Microsoft exFAT volume",
    );
    if mount_after {
        let _ = super::mount_at(disk_idx, "", false);
    }
    Ok(clusters)
}

/// Format `disk_idx` as a spec-compliant **FAT32** filesystem (VBR + Backup VBR + FSInfo + FAT1/FAT2 + Root Label).
pub fn format_fat32(req: &FormatRequest) -> KResult<u64> {
    let disk_idx = req.disk_index as usize;
    let force = (req.flags & 0x01) != 0;
    guard_boot_esp(disk_idx, force)?;

    let (_, sectors, _, _) = storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;
    if sectors < 4096 {
        return Err(Status::OutOfMemory);
    }

    super::unmount_disk_if_mounted(disk_idx);

    storage::set_disk_writable(disk_idx, true)?;

    // Wipe previous ZirvFS / GPT headers so blkid sees clean FAT32
    let zero_sec = [0u8; SECTOR_SIZE];
    let capped_blocks = (sectors / SECTORS_PER_BLOCK).min(16384);
    if capped_blocks >= 16 {
        let zero_blk = [0u8; BLOCK_SIZE];
        for &b in &Uberblock::slot_blocks(capped_blocks) {
            let _ = storage::write_block(disk_idx, b, &zero_blk);
        }
    }

    let total_sectors = sectors.min(u32::MAX as u64) as u32;
    let reserved_sectors: u16 = 32;
    let num_fats: u8 = 2;
    let sectors_per_cluster: u8 = if total_sectors >= 524_288 { 8 } else { 1 };
    let approx_clusters = total_sectors.saturating_sub(reserved_sectors as u32) / (sectors_per_cluster as u32);
    let fat_size_sectors: u32 = ((approx_clusters * 4) + 511) / 512;
    let data_start_lba = (reserved_sectors as u32) + (num_fats as u32) * fat_size_sectors;
    let data_sectors = total_sectors.saturating_sub(data_start_lba);
    let total_clusters = data_sectors / (sectors_per_cluster as u32);
    if total_clusters < 16 {
        return Err(Status::OutOfMemory);
    }

    // Build 11-byte uppercase FAT volume label
    let raw_lbl = trim_cstr(&req.label);
    let lbl_src = if raw_lbl.is_empty() { "ZIRVOSFAT32" } else { raw_lbl };
    let mut fat_lbl = [b' '; 11];
    for (i, b) in lbl_src.bytes().take(11).enumerate() {
        fat_lbl[i] = b.to_ascii_uppercase();
    }

    // Deterministic volume serial derived from monotonic clock
    let vol_id = (sched::monotonic_ns() as u32) ^ 0x5A56_3332;

    // LBA 0: FAT32 VBR (BPB + Extended BPB)
    let mut vbr = [0u8; SECTOR_SIZE];
    vbr[0] = 0xEB;
    vbr[1] = 0x58;
    vbr[2] = 0x90;
    vbr[3..11].copy_from_slice(b"ZIRVOS  ");
    vbr[11..13].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
    vbr[13] = sectors_per_cluster;
    vbr[14..16].copy_from_slice(&reserved_sectors.to_le_bytes());
    vbr[16] = num_fats;
    vbr[21] = 0xF8; // Fixed disk media descriptor
    vbr[24..26].copy_from_slice(&63u16.to_le_bytes()); // Sectors per track
    vbr[26..28].copy_from_slice(&255u16.to_le_bytes()); // Heads
    vbr[32..36].copy_from_slice(&total_sectors.to_le_bytes());
    vbr[36..40].copy_from_slice(&fat_size_sectors.to_le_bytes());
    vbr[44..48].copy_from_slice(&2u32.to_le_bytes()); // Root dir cluster = 2
    vbr[48..50].copy_from_slice(&1u16.to_le_bytes()); // FSInfo sector = 1
    vbr[50..52].copy_from_slice(&6u16.to_le_bytes()); // Backup boot sector = 6
    vbr[64] = 0x80; // Drive number
    vbr[66] = 0x29; // Extended boot signature
    vbr[67..71].copy_from_slice(&vol_id.to_le_bytes());
    vbr[71..82].copy_from_slice(&fat_lbl);
    vbr[82..90].copy_from_slice(b"FAT32   ");
    vbr[510] = 0x55;
    vbr[511] = 0xAA;

    // LBA 1: FAT32 FSInfo sector
    let mut fsinfo = [0u8; SECTOR_SIZE];
    fsinfo[0..4].copy_from_slice(&0x4161_5252u32.to_le_bytes()); // RRaA
    fsinfo[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes()); // rrAa
    let free_clusters = total_clusters.saturating_sub(1);
    fsinfo[488..492].copy_from_slice(&free_clusters.to_le_bytes());
    fsinfo[492..496].copy_from_slice(&3u32.to_le_bytes()); // Next free cluster hint
    fsinfo[510] = 0x55;
    fsinfo[511] = 0xAA;

    // Write reserved area + VBR + FSInfo + Backup VBR
    for s in 0..(reserved_sectors as u64) {
        storage::write_sector(disk_idx, s, &zero_sec)?;
    }
    storage::write_sector(disk_idx, 0, &vbr)?;
    storage::write_sector(disk_idx, 1, &fsinfo)?;
    storage::write_sector(disk_idx, 6, &vbr)?;

    // Initialize FAT1 and FAT2 (first 16 sectors zeroed + reserved cluster entries 0,1,2)
    let mut fat0 = [0u8; SECTOR_SIZE];
    fat0[0..4].copy_from_slice(&0x0FFF_FFF8u32.to_le_bytes()); // Media descriptor
    fat0[4..8].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes()); // EOC
    fat0[8..12].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes()); // Root cluster 2 EOC

    for f in 0..(num_fats as u64) {
        let fat_lba = (reserved_sectors as u64) + f * (fat_size_sectors as u64);
        let clear_secs = (fat_size_sectors as u64).min(32);
        for s in 1..clear_secs {
            storage::write_sector(disk_idx, fat_lba + s, &zero_sec)?;
        }
        storage::write_sector(disk_idx, fat_lba, &fat0)?;
    }

    // Write Root Directory Cluster 2 with Volume Label entry (ATTR_VOLUME_ID = 0x08)
    let mut root_sec = [0u8; SECTOR_SIZE];
    root_sec[0..11].copy_from_slice(&fat_lbl);
    root_sec[11] = 0x08;
    for s in 0..(sectors_per_cluster as u64) {
        storage::write_sector(
            disk_idx,
            (data_start_lba as u64) + s,
            if s == 0 { &root_sec } else { &zero_sec },
        )?;
    }
    storage::flush_disk(disk_idx)?;
    Ok(total_clusters as u64)
}

/// Write a UEFI-compliant Protective MBR + Primary & Backup GPT Headers + Partition Entry Arrays.
fn write_gpt_tables(disk_idx: usize, sectors: u64, disk_guid: [u8; 16], entries_bytes: &[u8]) -> KResult<()> {
    let part_crc = crc32_ieee(entries_bytes);
    let first_usable = 34u64;
    let last_usable = sectors.saturating_sub(34);
    let backup_lba = sectors - 1;
    let backup_entries_lba = sectors - 33;

    // 1. Protective MBR at LBA 0
    let mut pmbr = [0u8; SECTOR_SIZE];
    pmbr[446 + 4] = 0xEE; // GPT Protective Partition
    pmbr[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    let pmbr_secs = (sectors - 1).min(u32::MAX as u64) as u32;
    pmbr[446 + 12..446 + 16].copy_from_slice(&pmbr_secs.to_le_bytes());
    pmbr[510] = 0x55;
    pmbr[511] = 0xAA;
    storage::write_sector(disk_idx, 0, &pmbr)?;

    // Helper to build primary or backup GPT header
    let build_hdr = |my_lba: u64, alt_lba: u64, ent_lba: u64| -> [u8; SECTOR_SIZE] {
        let mut h = [0u8; SECTOR_SIZE];
        h[0..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes()); // Rev 1.0
        h[12..16].copy_from_slice(&92u32.to_le_bytes()); // Header size
        h[24..32].copy_from_slice(&my_lba.to_le_bytes());
        h[32..40].copy_from_slice(&alt_lba.to_le_bytes());
        h[40..48].copy_from_slice(&first_usable.to_le_bytes());
        h[48..56].copy_from_slice(&last_usable.to_le_bytes());
        h[56..72].copy_from_slice(&disk_guid);
        h[72..80].copy_from_slice(&ent_lba.to_le_bytes());
        h[80..84].copy_from_slice(&128u32.to_le_bytes()); // 128 partition entries
        h[84..88].copy_from_slice(&128u32.to_le_bytes()); // 128 bytes each
        h[88..92].copy_from_slice(&part_crc.to_le_bytes());
        let h_crc = crc32_ieee(&h[0..92]);
        h[16..20].copy_from_slice(&h_crc.to_le_bytes());
        h
    };

    // 2. Write Primary & Backup Partition Entry Arrays (32 sectors = 16,384 bytes)
    let mut sec = [0u8; SECTOR_SIZE];
    for s in 0..32usize {
        let off = s * SECTOR_SIZE;
        sec.copy_from_slice(&entries_bytes[off..off + SECTOR_SIZE]);
        storage::write_sector(disk_idx, 2 + s as u64, &sec)?;
        storage::write_sector(disk_idx, backup_entries_lba + s as u64, &sec)?;
    }

    // 3. Write Primary & Backup GPT Headers
    let pri_hdr = build_hdr(1, backup_lba, 2);
    let bak_hdr = build_hdr(backup_lba, 1, backup_entries_lba);
    storage::write_sector(disk_idx, 1, &pri_hdr)?;
    storage::write_sector(disk_idx, backup_lba, &bak_hdr)?;
    storage::flush_disk(disk_idx)?;
    Ok(())
}

/// Initialize a fresh UEFI GPT partition table on `disk_idx`.
pub fn part_init_gpt(disk_idx: usize, force: bool) -> KResult<()> {
    guard_boot_esp(disk_idx, force)?;
    let (_, sectors, _, _) = storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;
    if sectors < 256 {
        return Err(Status::OutOfMemory);
    }

    super::unmount_disk_if_mounted(disk_idx);

    storage::set_disk_writable(disk_idx, true)?;

    // Clear any stale whole-disk ZirvFS Uberblock slots so GPT partition probing is unambiguous
    let capped_blocks = (sectors / SECTORS_PER_BLOCK).min(16384);
    if capped_blocks >= 16 {
        let zero_blk = [0u8; BLOCK_SIZE];
        for &b in &Uberblock::slot_blocks(capped_blocks) {
            let _ = storage::write_block(disk_idx, b, &zero_blk);
        }
    }

    // Generate unique deterministic disk GUID from clock + disk index
    let ts = sched::monotonic_ns();
    let mut guid = [0u8; 16];
    guid[0..8].copy_from_slice(&ts.to_le_bytes());
    guid[8..16].copy_from_slice(&(0x5A49_5256_0000_0000u64 | (disk_idx as u64)).to_le_bytes());
    guid[6] = (guid[6] & 0x0F) | 0x40; // UUIDv4 version nibble
    guid[8] = (guid[8] & 0x3F) | 0x80; // RFC 4122 variant

    let empty_entries = vec![0u8; 32 * SECTOR_SIZE];
    write_gpt_tables(disk_idx, sectors, guid, &empty_entries)
}

fn classify_gpt_guid(g: &[u8]) -> (u8, &'static str) {
    if g == GUID_ZIRVFS {
        (1, "ZirvFS Data")
    } else if g == GUID_ESP {
        (2, "EFI System")
    } else if g == GUID_BASIC_DATA {
        (3, "Basic Data/FAT32")
    } else if g == GUID_LINUX_FS {
        (4, "Linux FS")
    } else {
        (0, "Unknown GPT")
    }
}

/// Parse GPT (or fallback MBR) partitions on `disk_idx`.
pub fn list_partitions(disk_idx: usize, max: usize) -> KResult<Vec<PartitionRecord>> {
    let (_, sectors, _, _) = storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;
    let mut sec0 = [0u8; SECTOR_SIZE];
    let mut sec1 = [0u8; SECTOR_SIZE];
    storage::read_sector(disk_idx, 0, &mut sec0)?;
    if sectors > 1 {
        let _ = storage::read_sector(disk_idx, 1, &mut sec1);
    }

    let mut out = Vec::new();

    // GPT mode
    if &sec1[0..8] == b"EFI PART" {
        let ent_lba = read_u64_le(&sec1, 72);
        let num_ent = read_u32_le(&sec1, 80).min(128) as usize;
        let mut sec = [0u8; SECTOR_SIZE];
        for i in 0..num_ent {
            if out.len() >= max {
                break;
            }
            if i % 4 == 0 {
                if storage::read_sector(disk_idx, ent_lba + (i / 4) as u64, &mut sec).is_err() {
                    break;
                }
            }
            let off = (i % 4) * 128;
            let type_guid = &sec[off..off + 16];
            if type_guid.iter().all(|&b| b == 0) {
                continue;
            }
            let start_lba = read_u64_le(&sec, off + 32);
            let end_lba = read_u64_le(&sec, off + 40);
            let (kind, tname) = classify_gpt_guid(type_guid);

            // Decode UTF-16LE partition name (bytes 56..128) to ASCII
            let mut pname = [0u8; 32];
            for ch in 0..32 {
                let lo = sec[off + 56 + ch * 2];
                let hi = sec[off + 56 + ch * 2 + 1];
                if lo == 0 && hi == 0 {
                    break;
                }
                pname[ch] = if hi == 0 && (0x20..=0x7E).contains(&lo) { lo } else { b'?' };
            }

            out.push(PartitionRecord {
                index: (i + 1) as u32,
                kind,
                is_gpt: 1,
                bootable: if kind == 2 { 1 } else { 0 },
                _pad: 0,
                start_lba,
                end_lba,
                sectors: end_lba.saturating_sub(start_lba).saturating_add(1),
                type_name: copy_fixed::<20>(tname),
                name: pname,
            });
        }
        return Ok(out);
    }

    // Classic MBR fallback
    if sec0[510] == 0x55 && sec0[511] == 0xAA {
        for i in 0..4 {
            if out.len() >= max {
                break;
            }
            let off = 446 + i * 16;
            let ptype = sec0[off + 4];
            let start_lba = read_u32_le(&sec0, off + 8) as u64;
            let count = read_u32_le(&sec0, off + 12) as u64;
            if ptype == 0 || count == 0 {
                continue;
            }
            let (kind, tname) = match ptype {
                0x5A => (1, "ZirvFS MBR"),
                0xEF => (2, "EFI System"),
                0x0B | 0x0C => (3, "FAT32 LBA"),
                0x06 | 0x0E => (3, "FAT16 LBA"),
                0x83 => (4, "Linux"),
                0xEE => (0, "GPT Protective"),
                _ => (0, "MBR Partition"),
            };
            out.push(PartitionRecord {
                index: (i + 1) as u32,
                kind,
                is_gpt: 0,
                bootable: if sec0[off] == 0x80 { 1 } else { 0 },
                _pad: 0,
                start_lba,
                end_lba: start_lba.saturating_add(count).saturating_sub(1),
                sectors: count,
                type_name: copy_fixed::<20>(tname),
                name: copy_fixed::<32>(tname),
            });
        }
    }

    Ok(out)
}

/// Append a new aligned GPT partition entry to `req.disk_index` and update both GPT headers' CRC32s.
pub fn part_add(req: &PartAddRequest) -> KResult<u32> {
    let disk_idx = req.disk_index as usize;
    let (_, sectors, _, _) = storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;
    let mut hdr = [0u8; SECTOR_SIZE];
    storage::read_sector(disk_idx, 1, &mut hdr)?;
    if &hdr[0..8] != b"EFI PART" {
        return Err(Status::BadState);
    }

    let first_usable = read_u64_le(&hdr, 40).max(34);
    let last_usable = read_u64_le(&hdr, 48).min(sectors.saturating_sub(34));
    let mut disk_guid = [0u8; 16];
    disk_guid.copy_from_slice(&hdr[56..72]);

    let mut entries = vec![0u8; 32 * SECTOR_SIZE];
    let mut sec = [0u8; SECTOR_SIZE];
    for s in 0..32usize {
        storage::read_sector(disk_idx, 2 + s as u64, &mut sec)?;
        entries[s * SECTOR_SIZE..(s + 1) * SECTOR_SIZE].copy_from_slice(&sec);
    }

    let mut free_slot: Option<usize> = None;
    let mut next_start = first_usable;
    for i in 0..128usize {
        let off = i * 128;
        if entries[off..off + 16].iter().all(|&b| b == 0) {
            if free_slot.is_none() {
                free_slot = Some(i);
            }
            continue;
        }
        let end = read_u64_le(&entries, off + 40);
        if end + 1 > next_start {
            next_start = end + 1;
        }
    }

    let slot = free_slot.ok_or(Status::OutOfRange)?;
    // Align start LBA to 1 MiB (2048 sectors) on >=64 MiB disks, or 4 KiB (8 sectors) on smaller volumes
    let align = if sectors >= 131_072 { 2048u64 } else { 8u64 };
    let aligned_start = ((next_start + align - 1) / align) * align;
    if aligned_start >= last_usable {
        return Err(Status::OutOfMemory);
    }

    let req_sectors = if req.size_mib == 0 {
        last_usable - aligned_start + 1
    } else {
        (req.size_mib as u64) * 2048
    };
    let end_lba = aligned_start
        .saturating_add(req_sectors)
        .saturating_sub(1)
        .min(last_usable);
    if end_lba <= aligned_start {
        return Err(Status::OutOfMemory);
    }

    let type_guid = match req.kind {
        1 => GUID_ZIRVFS,
        2 => GUID_ESP,
        3 => GUID_BASIC_DATA,
        4 => GUID_LINUX_FS,
        _ => return Err(Status::InvalidArg),
    };

    let off = slot * 128;
    entries[off..off + 16].copy_from_slice(&type_guid);

    // Unique partition GUID
    let ts = sched::monotonic_ns().wrapping_add((slot as u64) * 0x9E37_79B9);
    entries[off + 16..off + 24].copy_from_slice(&ts.to_le_bytes());
    entries[off + 24..off + 32].copy_from_slice(&(0x5A46_5350_0000_0000u64 | (slot as u64)).to_le_bytes());
    entries[off + 32..off + 40].copy_from_slice(&aligned_start.to_le_bytes());
    entries[off + 40..off + 48].copy_from_slice(&end_lba.to_le_bytes());

    let raw_name = trim_cstr(&req.name);
    let pname = if raw_name.is_empty() {
        match req.kind {
            1 => "ZirvFS",
            2 => "EFI System",
            3 => "FAT32 Data",
            _ => "Linux Data",
        }
    } else {
        raw_name
    };
    for (ci, b) in pname.bytes().take(32).enumerate() {
        entries[off + 56 + ci * 2] = b;
        entries[off + 56 + ci * 2 + 1] = 0;
    }

    storage::set_disk_writable(disk_idx, true)?;
    write_gpt_tables(disk_idx, sectors, disk_guid, &entries)?;
    Ok((slot + 1) as u32)
}

/// Run a live sequential 4 KiB block-read throughput & IOPS benchmark on `disk_idx`.
pub fn disk_bench(disk_idx: usize) -> KResult<DiskBenchResult> {
    let (_, sectors, _, _) = storage::disk_summary(disk_idx).ok_or(Status::NotFound)?;
    let total_blocks = sectors / SECTORS_PER_BLOCK;
    if total_blocks == 0 {
        return Err(Status::OutOfRange);
    }
    let blocks_to_read = total_blocks.min(256); // Up to 1 MiB sequential read burst
    let mut buf = [0u8; BLOCK_SIZE];
    let start_ns = sched::monotonic_ns();
    for b in 0..blocks_to_read {
        storage::read_block(disk_idx, b, &mut buf)?;
    }
    let elapsed_ns = sched::monotonic_ns().saturating_sub(start_ns).max(1_000);
    let elapsed_us = (elapsed_ns / 1_000).max(1);
    let bytes_read = blocks_to_read * (BLOCK_SIZE as u64);
    let kib_per_sec = ((bytes_read / 1024) * 1_000_000) / elapsed_us;
    let iops = ((blocks_to_read * 1_000_000) / elapsed_us) as u32;

    Ok(DiskBenchResult {
        disk_index: disk_idx as u32,
        blocks_read: blocks_to_read as u32,
        bytes_read,
        elapsed_us,
        kib_per_sec,
        iops,
        _pad: 0,
    })
}

// ============================================================================
// Standalone UEFI Bootable ESP Installer (FAT32 / FAT16 + VFAT LFN)
// ============================================================================

fn lfn_checksum(short11: &[u8; 11]) -> u8 {
    let mut sum = 0u8;
    for &b in short11 {
        sum = sum.rotate_right(1).wrapping_add(b);
    }
    sum
}

fn make_short_83(name: &str) -> ([u8; 11], bool) {
    let mut out = [b' '; 11];
    let (base, ext) = match name.rfind('.') {
        Some(dot) => (&name[..dot], &name[dot + 1..]),
        None => (name, ""),
    };
    let simple = base.len() <= 8
        && ext.len() <= 3
        && !name.contains(' ')
        && name.bytes().all(|b| !b.is_ascii_lowercase());
    if simple {
        for (i, b) in base.bytes().enumerate() {
            out[i] = b;
        }
        for (i, b) in ext.bytes().enumerate() {
            out[8 + i] = b;
        }
        (out, false)
    } else {
        let mut bi = 0usize;
        for b in base.bytes() {
            if b == b'.' || b == b' ' {
                continue;
            }
            if bi < 6 {
                out[bi] = b.to_ascii_uppercase();
                bi += 1;
            }
        }
        out[bi] = b'~';
        out[bi + 1] = b'1';
        let mut ei = 0usize;
        for b in ext.bytes() {
            if b == b'.' || b == b' ' {
                continue;
            }
            if ei < 3 {
                out[8 + ei] = b.to_ascii_uppercase();
                ei += 1;
            }
        }
        (out, true)
    }
}

fn write_vfat_entry(
    dir_buf: &mut [u8],
    pos: &mut usize,
    name: &str,
    attr: u8,
    first_clus: u32,
    size: u32,
    is_fat32: bool,
) {
    let (short11, needs_lfn) = make_short_83(name);
    if needs_lfn {
        let csum = lfn_checksum(&short11);
        let nb = name.as_bytes();
        let num_entries = (nb.len() + 12) / 13;
        const CHAR_OFFS: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
        for seq in (1..=num_entries).rev() {
            let off = *pos;
            *pos += 32;
            dir_buf[off] = (seq as u8) | if seq == num_entries { 0x40 } else { 0x00 };
            dir_buf[off + 11] = 0x0F;
            dir_buf[off + 12] = 0x00;
            dir_buf[off + 13] = csum;
            dir_buf[off + 26] = 0x00;
            dir_buf[off + 27] = 0x00;
            let base_idx = (seq - 1) * 13;
            for (ci, &co) in CHAR_OFFS.iter().enumerate() {
                let ni = base_idx + ci;
                let ch: u16 = if ni < nb.len() {
                    nb[ni] as u16
                } else if ni == nb.len() {
                    0x0000
                } else {
                    0xFFFF
                };
                let b2 = ch.to_le_bytes();
                dir_buf[off + co] = b2[0];
                dir_buf[off + co + 1] = b2[1];
            }
        }
    }
    let eoff = *pos;
    *pos += 32;
    dir_buf[eoff..eoff + 11].copy_from_slice(&short11);
    dir_buf[eoff + 11] = attr;
    if is_fat32 {
        dir_buf[eoff + 20..eoff + 22].copy_from_slice(&((first_clus >> 16) as u16).to_le_bytes());
    }
    dir_buf[eoff + 26..eoff + 28].copy_from_slice(&((first_clus & 0xFFFF) as u16).to_le_bytes());
    dir_buf[eoff + 28..eoff + 32].copy_from_slice(&size.to_le_bytes());
}

fn write_dot_entries(dir_buf: &mut [u8], pos: &mut usize, self_clus: u32, parent_clus: u32, is_fat32: bool) {
    let o1 = *pos;
    *pos += 32;
    dir_buf[o1..o1 + 11].copy_from_slice(b".          ");
    dir_buf[o1 + 11] = 0x10;
    if is_fat32 {
        dir_buf[o1 + 20..o1 + 22].copy_from_slice(&((self_clus >> 16) as u16).to_le_bytes());
    }
    dir_buf[o1 + 26..o1 + 28].copy_from_slice(&((self_clus & 0xFFFF) as u16).to_le_bytes());

    let o2 = *pos;
    *pos += 32;
    dir_buf[o2..o2 + 11].copy_from_slice(b"..         ");
    dir_buf[o2 + 11] = 0x10;
    if is_fat32 {
        dir_buf[o2 + 20..o2 + 22].copy_from_slice(&((parent_clus >> 16) as u16).to_le_bytes());
    }
    dir_buf[o2 + 26..o2 + 28].copy_from_slice(&((parent_clus & 0xFFFF) as u16).to_le_bytes());
}

fn write_cluster_stream(
    disk_idx: usize,
    data_start_lba: u64,
    spc: u64,
    first_clus: u32,
    data: &[u8],
) -> KResult<()> {
    let clus_bytes = (spc as usize) * SECTOR_SIZE;
    let n_clus = ((data.len() + clus_bytes - 1) / clus_bytes).max(1);
    let total_secs = n_clus * (spc as usize);
    let base_lba = data_start_lba + (first_clus.saturating_sub(2) as u64) * spc;
    let mut sec = [0u8; SECTOR_SIZE];
    for s in 0..total_secs {
        sec.fill(0);
        let off = s * SECTOR_SIZE;
        if off < data.len() {
            let take = (data.len() - off).min(SECTOR_SIZE);
            sec[..take].copy_from_slice(&data[off..off + take]);
        }
        storage::write_sector(disk_idx, base_lba + s as u64, &sec)?;
    }
    Ok(())
}

fn encode_hex32(bytes: &[u8; 32]) -> [u8; 64] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; 64];
    for i in 0..32 {
        out[i * 2] = HEX[(bytes[i] >> 4) as usize];
        out[i * 2 + 1] = HEX[(bytes[i] & 0x0F) as usize];
    }
    out
}

/// Format GPT Partition `part_index` (must be `EFI System`, kind = 2) as spec-compliant
/// **FAT32** (>=34 MiB) or **FAT16** (8-33 MiB) with VFAT Long File Names, and write
/// `\EFI\BOOT\BOOTX64.EFI`, `\boot\zirvium.elf`, `\boot\rootfs.zirvfs`, and `\boot\rootfs.sha256`.
fn write_esp_payload(
    disk_idx: usize,
    part_index: u32,
    boot_efi: &[u8],
    kernel: &[u8],
    rootfs: &[u8],
    sha_hex: &[u8; 64],
    has_merkle: bool,
) -> KResult<u64> {
    let parts = list_partitions(disk_idx, 32)?;
    let part = parts
        .into_iter()
        .find(|p| p.index == part_index)
        .ok_or(Status::NotFound)?;
    if part.kind != 2 || part.sectors < 16_384 {
        return Err(Status::InvalidArg);
    }

    storage::set_disk_writable(disk_idx, true)?;

    let part_lba = part.start_lba;
    let total_secs = part.sectors;
    let zero_sec = [0u8; SECTOR_SIZE];
    let vol_id = (sched::monotonic_ns() as u32) ^ 0x5A49_5256;

    if total_secs >= 68_000 {
        let rsvd: u32 = 32;
        let num_fats: u32 = 2;
        let spc: u32 = if total_secs >= 540_000 { 8 } else { 1 };
        let clus_bytes = (spc as usize) * SECTOR_SIZE;
        let approx_clus = (total_secs.saturating_sub(rsvd as u64)) / (spc as u64);
        let fat_secs = (((approx_clus + 2) * 4 + 511) / 512) as u32;
        let data_start_rel = (rsvd + num_fats * fat_secs) as u64;
        let data_clusters = (total_secs.saturating_sub(data_start_rel) / (spc as u64)) as u32;
        if data_clusters < 65_525 {
            return Err(Status::OutOfMemory);
        }

        let clus_cnt = |len: usize| -> u32 { ((len + clus_bytes - 1) / clus_bytes).max(1) as u32 };
        let clus_root: u32 = 2;
        let clus_efi: u32 = 3;
        let clus_efi_boot: u32 = 4;
        let clus_boot: u32 = 5;
        let c_bootx64 = 6u32;
        let n_bootx64 = clus_cnt(boot_efi.len());
        let c_kernel = c_bootx64 + n_bootx64;
        let n_kernel = clus_cnt(kernel.len());
        let c_rootfs = c_kernel + n_kernel;
        let n_rootfs = clus_cnt(rootfs.len());
        let c_sha = c_rootfs + n_rootfs;
        let n_sha = clus_cnt(sha_hex.len());
        let next_free = c_sha + n_sha;
        if (next_free - 2) > data_clusters {
            return Err(Status::OutOfMemory);
        }

        let mut vbr = [0u8; SECTOR_SIZE];
        vbr[0] = 0xEB;
        vbr[1] = 0x58;
        vbr[2] = 0x90;
        vbr[3..11].copy_from_slice(b"ZIRVOS  ");
        vbr[11..13].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
        vbr[13] = spc as u8;
        vbr[14..16].copy_from_slice(&(rsvd as u16).to_le_bytes());
        vbr[16] = num_fats as u8;
        vbr[21] = 0xF8;
        vbr[24..26].copy_from_slice(&63u16.to_le_bytes());
        vbr[26..28].copy_from_slice(&255u16.to_le_bytes());
        vbr[28..32].copy_from_slice(&(part_lba.min(u32::MAX as u64) as u32).to_le_bytes());
        vbr[32..36].copy_from_slice(&(total_secs.min(u32::MAX as u64) as u32).to_le_bytes());
        vbr[36..40].copy_from_slice(&fat_secs.to_le_bytes());
        vbr[44..48].copy_from_slice(&clus_root.to_le_bytes());
        vbr[48..50].copy_from_slice(&1u16.to_le_bytes());
        vbr[50..52].copy_from_slice(&6u16.to_le_bytes());
        vbr[64] = 0x80;
        vbr[66] = 0x29;
        vbr[67..71].copy_from_slice(&vol_id.to_le_bytes());
        vbr[71..82].copy_from_slice(b"ZIRVOS_ESP ");
        vbr[82..90].copy_from_slice(b"FAT32   ");
        vbr[510] = 0x55;
        vbr[511] = 0xAA;

        let mut fsinfo = [0u8; SECTOR_SIZE];
        fsinfo[0..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
        fsinfo[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
        let free_clus = data_clusters.saturating_sub(next_free - 2);
        fsinfo[488..492].copy_from_slice(&free_clus.to_le_bytes());
        fsinfo[492..496].copy_from_slice(&next_free.to_le_bytes());
        fsinfo[510] = 0x55;
        fsinfo[511] = 0xAA;

        for s in 0..(rsvd as u64) {
            storage::write_sector(disk_idx, part_lba + s, &zero_sec)?;
        }
        storage::write_sector(disk_idx, part_lba + 0, &vbr)?;
        storage::write_sector(disk_idx, part_lba + 1, &fsinfo)?;
        storage::write_sector(disk_idx, part_lba + 6, &vbr)?;
        storage::write_sector(disk_idx, part_lba + 7, &fsinfo)?;

        let chains: [(u32, u32); 4] = [
            (c_bootx64, n_bootx64),
            (c_kernel, n_kernel),
            (c_rootfs, n_rootfs),
            (c_sha, n_sha),
        ];
        let fat_val = |c: u32| -> u32 {
            match c {
                0 => 0x0FFF_FFF8,
                1 => 0x0FFF_FFFF,
                2 | 3 | 4 | 5 => 0x0FFF_FFFF,
                _ => {
                    for &(start, cnt) in &chains {
                        if c >= start && c < start + cnt {
                            return if c + 1 < start + cnt { c + 1 } else { 0x0FFF_FFFF };
                        }
                    }
                    0
                }
            }
        };
        let mut fsec = [0u8; SECTOR_SIZE];
        for s in 0..fat_secs {
            let base_c = s * 128;
            if base_c >= next_free {
                storage::write_sector(disk_idx, part_lba + (rsvd + s) as u64, &zero_sec)?;
                storage::write_sector(disk_idx, part_lba + (rsvd + fat_secs + s) as u64, &zero_sec)?;
            } else {
                for j in 0..128u32 {
                    let v = fat_val(base_c + j).to_le_bytes();
                    let o = (j as usize) * 4;
                    fsec[o..o + 4].copy_from_slice(&v);
                }
                storage::write_sector(disk_idx, part_lba + (rsvd + s) as u64, &fsec)?;
                storage::write_sector(disk_idx, part_lba + (rsvd + fat_secs + s) as u64, &fsec)?;
            }
        }

        let data_lba = part_lba + data_start_rel;
        let mut dir_buf = [0u8; SECTOR_SIZE];

        dir_buf.fill(0);
        dir_buf[0..11].copy_from_slice(b"ZIRVOS_ESP ");
        dir_buf[11] = 0x08;
        let mut pos = 32usize;
        write_vfat_entry(&mut dir_buf, &mut pos, "EFI", 0x10, clus_efi, 0, true);
        write_vfat_entry(&mut dir_buf, &mut pos, "boot", 0x10, clus_boot, 0, true);
        write_cluster_stream(disk_idx, data_lba, spc as u64, clus_root, &dir_buf)?;

        dir_buf.fill(0);
        pos = 0;
        write_dot_entries(&mut dir_buf, &mut pos, clus_efi, 0, true);
        write_vfat_entry(&mut dir_buf, &mut pos, "BOOT", 0x10, clus_efi_boot, 0, true);
        write_cluster_stream(disk_idx, data_lba, spc as u64, clus_efi, &dir_buf)?;

        dir_buf.fill(0);
        pos = 0;
        write_dot_entries(&mut dir_buf, &mut pos, clus_efi_boot, clus_efi, true);
        write_vfat_entry(&mut dir_buf, &mut pos, "BOOTX64.EFI", 0x20, c_bootx64, boot_efi.len() as u32, true);
        write_cluster_stream(disk_idx, data_lba, spc as u64, clus_efi_boot, &dir_buf)?;

        dir_buf.fill(0);
        pos = 0;
        write_dot_entries(&mut dir_buf, &mut pos, clus_boot, 0, true);
        write_vfat_entry(&mut dir_buf, &mut pos, "zirvium.elf", 0x20, c_kernel, kernel.len() as u32, true);
        write_vfat_entry(&mut dir_buf, &mut pos, "rootfs.zirvfs", 0x20, c_rootfs, rootfs.len() as u32, true);
        if has_merkle {
            write_vfat_entry(&mut dir_buf, &mut pos, "rootfs.sha256", 0x20, c_sha, sha_hex.len() as u32, true);
        }
        write_cluster_stream(disk_idx, data_lba, spc as u64, clus_boot, &dir_buf)?;

        write_cluster_stream(disk_idx, data_lba, spc as u64, c_bootx64, boot_efi)?;
        write_cluster_stream(disk_idx, data_lba, spc as u64, c_kernel, kernel)?;
        write_cluster_stream(disk_idx, data_lba, spc as u64, c_rootfs, rootfs)?;
        if has_merkle {
            write_cluster_stream(disk_idx, data_lba, spc as u64, c_sha, sha_hex)?;
        }
    } else {
        let rsvd: u32 = 4;
        let num_fats: u32 = 2;
        let root_ents: u32 = 512;
        let root_secs: u32 = (root_ents * 32) / (SECTOR_SIZE as u32);
        let spc: u32 = if total_secs <= 65_535 { 2 } else { 4 };
        let clus_bytes = (spc as usize) * SECTOR_SIZE;
        let approx_clus = (total_secs.saturating_sub((rsvd + root_secs) as u64)) / (spc as u64);
        let fat_secs = (((approx_clus + 2) * 2 + 511) / 512) as u32;
        let root_start_rel = (rsvd + num_fats * fat_secs) as u64;
        let data_start_rel = root_start_rel + (root_secs as u64);
        let data_clusters = (total_secs.saturating_sub(data_start_rel) / (spc as u64)) as u32;

        let clus_cnt = |len: usize| -> u32 { ((len + clus_bytes - 1) / clus_bytes).max(1) as u32 };
        let clus_efi: u32 = 2;
        let clus_efi_boot: u32 = 3;
        let clus_boot: u32 = 4;
        let c_bootx64 = 5u32;
        let n_bootx64 = clus_cnt(boot_efi.len());
        let c_kernel = c_bootx64 + n_bootx64;
        let n_kernel = clus_cnt(kernel.len());
        let c_rootfs = c_kernel + n_kernel;
        let n_rootfs = clus_cnt(rootfs.len());
        let c_sha = c_rootfs + n_rootfs;
        let n_sha = clus_cnt(sha_hex.len());
        let next_free = c_sha + n_sha;
        if (next_free - 2) > data_clusters || next_free >= 0xFFF0 {
            return Err(Status::OutOfMemory);
        }

        let mut vbr = [0u8; SECTOR_SIZE];
        vbr[0] = 0xEB;
        vbr[1] = 0x3C;
        vbr[2] = 0x90;
        vbr[3..11].copy_from_slice(b"ZIRVOS  ");
        vbr[11..13].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
        vbr[13] = spc as u8;
        vbr[14..16].copy_from_slice(&(rsvd as u16).to_le_bytes());
        vbr[16] = num_fats as u8;
        vbr[17..19].copy_from_slice(&(root_ents as u16).to_le_bytes());
        if total_secs < 65_536 {
            vbr[19..21].copy_from_slice(&(total_secs as u16).to_le_bytes());
        } else {
            vbr[32..36].copy_from_slice(&(total_secs as u32).to_le_bytes());
        }
        vbr[21] = 0xF8;
        vbr[22..24].copy_from_slice(&(fat_secs as u16).to_le_bytes());
        vbr[24..26].copy_from_slice(&63u16.to_le_bytes());
        vbr[26..28].copy_from_slice(&255u16.to_le_bytes());
        vbr[28..32].copy_from_slice(&(part_lba.min(u32::MAX as u64) as u32).to_le_bytes());
        vbr[36] = 0x80;
        vbr[38] = 0x29;
        vbr[39..43].copy_from_slice(&vol_id.to_le_bytes());
        vbr[43..54].copy_from_slice(b"ZIRVOS_ESP ");
        vbr[54..62].copy_from_slice(b"FAT16   ");
        vbr[510] = 0x55;
        vbr[511] = 0xAA;

        for s in 0..(rsvd as u64) {
            storage::write_sector(disk_idx, part_lba + s, if s == 0 { &vbr } else { &zero_sec })?;
        }

        let chains: [(u32, u32); 4] = [
            (c_bootx64, n_bootx64),
            (c_kernel, n_kernel),
            (c_rootfs, n_rootfs),
            (c_sha, n_sha),
        ];
        let fat_val = |c: u32| -> u16 {
            match c {
                0 => 0xFFF8,
                1 => 0xFFFF,
                2 | 3 | 4 => 0xFFFF,
                _ => {
                    for &(start, cnt) in &chains {
                        if c >= start && c < start + cnt {
                            return if c + 1 < start + cnt { (c + 1) as u16 } else { 0xFFFF };
                        }
                    }
                    0
                }
            }
        };
        let mut fsec = [0u8; SECTOR_SIZE];
        for s in 0..fat_secs {
            let base_c = s * 256;
            if base_c >= next_free {
                storage::write_sector(disk_idx, part_lba + (rsvd + s) as u64, &zero_sec)?;
                storage::write_sector(disk_idx, part_lba + (rsvd + fat_secs + s) as u64, &zero_sec)?;
            } else {
                for j in 0..256u32 {
                    let v = fat_val(base_c + j).to_le_bytes();
                    let o = (j as usize) * 2;
                    fsec[o..o + 2].copy_from_slice(&v);
                }
                storage::write_sector(disk_idx, part_lba + (rsvd + s) as u64, &fsec)?;
                storage::write_sector(disk_idx, part_lba + (rsvd + fat_secs + s) as u64, &fsec)?;
            }
        }

        let mut dir_buf = [0u8; SECTOR_SIZE];
        dir_buf[0..11].copy_from_slice(b"ZIRVOS_ESP ");
        dir_buf[11] = 0x08;
        let mut pos = 32usize;
        write_vfat_entry(&mut dir_buf, &mut pos, "EFI", 0x10, clus_efi, 0, false);
        write_vfat_entry(&mut dir_buf, &mut pos, "boot", 0x10, clus_boot, 0, false);
        for s in 0..(root_secs as u64) {
            storage::write_sector(
                disk_idx,
                part_lba + root_start_rel + s,
                if s == 0 { &dir_buf } else { &zero_sec },
            )?;
        }

        let data_lba = part_lba + data_start_rel;
        dir_buf.fill(0);
        pos = 0;
        write_dot_entries(&mut dir_buf, &mut pos, clus_efi, 0, false);
        write_vfat_entry(&mut dir_buf, &mut pos, "BOOT", 0x10, clus_efi_boot, 0, false);
        write_cluster_stream(disk_idx, data_lba, spc as u64, clus_efi, &dir_buf)?;

        dir_buf.fill(0);
        pos = 0;
        write_dot_entries(&mut dir_buf, &mut pos, clus_efi_boot, clus_efi, false);
        write_vfat_entry(&mut dir_buf, &mut pos, "BOOTX64.EFI", 0x20, c_bootx64, boot_efi.len() as u32, false);
        write_cluster_stream(disk_idx, data_lba, spc as u64, clus_efi_boot, &dir_buf)?;

        dir_buf.fill(0);
        pos = 0;
        write_dot_entries(&mut dir_buf, &mut pos, clus_boot, 0, false);
        write_vfat_entry(&mut dir_buf, &mut pos, "zirvium.elf", 0x20, c_kernel, kernel.len() as u32, false);
        write_vfat_entry(&mut dir_buf, &mut pos, "rootfs.zirvfs", 0x20, c_rootfs, rootfs.len() as u32, false);
        if has_merkle {
            write_vfat_entry(&mut dir_buf, &mut pos, "rootfs.sha256", 0x20, c_sha, sha_hex.len() as u32, false);
        }
        write_cluster_stream(disk_idx, data_lba, spc as u64, clus_boot, &dir_buf)?;

        write_cluster_stream(disk_idx, data_lba, spc as u64, c_bootx64, boot_efi)?;
        write_cluster_stream(disk_idx, data_lba, spc as u64, c_kernel, kernel)?;
        write_cluster_stream(disk_idx, data_lba, spc as u64, c_rootfs, rootfs)?;
        if has_merkle {
            write_cluster_stream(disk_idx, data_lba, spc as u64, c_sha, sha_hex)?;
        }
    }

    storage::flush_disk(disk_idx)?;
    Ok((boot_efi.len() + kernel.len() + rootfs.len() + if has_merkle { sha_hex.len() } else { 0 }) as u64)
}

/// Format GPT Partition `part_index` (must be `EFI System`, kind = 2) as spec-compliant
/// **FAT32** (>=34 MiB) or **FAT16** (8-33 MiB) with VFAT Long File Names, and install
/// `\EFI\BOOT\BOOTX64.EFI`, `\boot\zirvium.elf`, `\boot\rootfs.zirvfs`, and `\boot\rootfs.sha256`
/// so the drive boots directly on UEFI firmware with no LiveCD ISO attached.
pub fn install_uefi_esp(disk_idx: usize, part_index: u32, force: bool) -> KResult<u64> {
    guard_boot_esp(disk_idx, force)?;
    let imgs = (*BOOT_IMAGES.lock()).ok_or(Status::NotSupported)?;
    if imgs.boot_efi_phys == 0
        || imgs.boot_efi_size == 0
        || imgs.kernel_phys == 0
        || imgs.kernel_size == 0
        || imgs.rootfs_phys == 0
        || imgs.rootfs_size == 0
    {
        return Err(Status::NotFound);
    }

    let boot_efi = unsafe {
        core::slice::from_raw_parts(mm::phys_to_virt(imgs.boot_efi_phys) as *const u8, imgs.boot_efi_size)
    };
    let kernel = unsafe {
        core::slice::from_raw_parts(mm::phys_to_virt(imgs.kernel_phys) as *const u8, imgs.kernel_size)
    };
    let rootfs = unsafe {
        core::slice::from_raw_parts(mm::phys_to_virt(imgs.rootfs_phys) as *const u8, imgs.rootfs_size)
    };
    let sha_hex = encode_hex32(&imgs.rootfs_merkle);

    let written = write_esp_payload(
        disk_idx,
        part_index,
        boot_efi,
        kernel,
        rootfs,
        &sha_hex,
        imgs.has_merkle,
    )?;
    security::audit(
        security::SEV_OK,
        security::CAT_STORAGE,
        "Installed bootable UEFI ESP (BOOTX64.EFI + Zirvium + RootFS)",
    );
    Ok(written)
}

fn json_str_val<'a>(json: &'a str, key_quoted: &str) -> Option<&'a str> {
    let pos = json.find(key_quoted)?;
    let rest = &json[pos + key_quoted.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let stripped = after.strip_prefix('"')?;
    let end = stripped.find('"')?;
    Some(&stripped[..end])
}

fn json_usize_val(json: &str, key_quoted: &str) -> Option<usize> {
    let pos = json.find(key_quoted)?;
    let rest = &json[pos + key_quoted.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let mut val = 0usize;
    let mut any = false;
    for b in after.bytes() {
        if b.is_ascii_digit() {
            val = val.saturating_mul(10).saturating_add((b - b'0') as usize);
            any = true;
        } else {
            break;
        }
    }
    if any { Some(val) } else { None }
}

fn decode_hex32(hex: &str) -> Option<[u8; 32]> {
    let b = hex.as_bytes();
    if b.len() != 64 {
        return None;
    }
    let nib = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = (nib(b[i * 2])? << 4) | nib(b[i * 2 + 1])?;
    }
    Some(out)
}

/// Locate the installed GPT drive's `(disk_idx, esp_part_idx)`.
fn find_installed_esp() -> Option<(usize, u32)> {
    let cnt = storage::disk_count();
    for d in 1..cnt {
        if let Ok(parts) = list_partitions(d, 16) {
            let esp = parts.iter().find(|p| p.kind == 2 && p.sectors >= 16_384);
            let root = parts.iter().find(|p| p.kind == 1);
            if let (Some(e), Some(_)) = (esp, root) {
                return Some((d, e.index));
            }
        }
    }
    None
}

/// True Full-Binary Git-Backed OTA Upgrade:
/// Downloads the newly compiled `BOOTX64.EFI`, `zirvium.elf`, and `rootfs.zirvfs` directly
/// from `raw.githubusercontent.com/gauthamnair2005/ZirvOS/ota-bin/<channel>/` over TLS 1.3,
/// verifies every binary's FIPS 180-4 SHA-256 digest against `updates/channels.json`, takes a
/// ZirvFS v2.0 Pre-OTA snapshot, atomically rewrites Partition 1 (`ZirvOS-ESP`) while leaving
/// `/mnt/zirvos` user data 100% intact, and records the new version in `/mnt/zirvos/etc/os-version.conf`.
pub fn apply_full_ota_esp(channel: &str) -> KResult<u64> {
    const RAW_HOST: &str = "raw.githubusercontent.com";
    const CHANNELS_PATH: &str = "/gauthamnair2005/ZirvOS/main/updates/channels.json";

    let (disk_idx, esp_part_idx) = find_installed_esp().ok_or(Status::NotFound)?;
    let chan = match channel.trim() {
        "stable" => "stable",
        "nightly" => "nightly",
        _ => "beta",
    };
    let ch_key = alloc::format!("\"{}\"", chan);

    crate::kprintln!("[ota-esp] Checking {} channel on {}...", chan, RAW_HOST);
    let raw_ch = crate::zirvnet::https_get_range([0; 4], 443, RAW_HOST, CHANNELS_PATH, None, 8000, 12_288)?;
    let sep = raw_ch.windows(4).position(|w| w == b"\r\n\r\n").ok_or(Status::IntegrityError)?;
    let ch_txt = core::str::from_utf8(&raw_ch[sep + 4..]).map_err(|_| Status::IntegrityError)?;
    let slice = ch_txt.find(&ch_key).map(|i| &ch_txt[i..]).ok_or(Status::NotFound)?;

    let version = json_str_val(slice, "\"version\"").ok_or(Status::IntegrityError)?;
    let build_seq = json_usize_val(slice, "\"build_seq\"").unwrap_or(1);
    let commit = json_str_val(slice, "\"commit\"").unwrap_or("main");
    let bin_base = json_str_val(slice, "\"bin_base_path\"").ok_or(Status::NotSupported)?;
    let boot_sz = json_usize_val(slice, "\"boot_efi_bytes\"").ok_or(Status::NotSupported)?;
    let boot_sha = json_str_val(slice, "\"boot_efi_sha256\"").and_then(decode_hex32).ok_or(Status::IntegrityError)?;
    let kern_sz = json_usize_val(slice, "\"kernel_bytes\"").ok_or(Status::NotSupported)?;
    let kern_sha = json_str_val(slice, "\"kernel_sha256\"").and_then(decode_hex32).ok_or(Status::IntegrityError)?;
    let rf_sz = json_usize_val(slice, "\"rootfs_bytes\"").ok_or(Status::NotSupported)?;
    let rf_sha = json_str_val(slice, "\"rootfs_sha256\"").and_then(decode_hex32).ok_or(Status::IntegrityError)?;
    let merkle_str = json_str_val(slice, "\"rootfs_merkle\"").ok_or(Status::IntegrityError)?;
    if merkle_str.len() != 64 {
        return Err(Status::IntegrityError);
    }
    let mut sha_hex = [0u8; 64];
    sha_hex.copy_from_slice(merkle_str.as_bytes());

    let p_boot = alloc::format!("{}/BOOTX64.EFI", bin_base);
    let p_kern = alloc::format!("{}/zirvium.elf", bin_base);
    let p_rf = alloc::format!("{}/rootfs.zirvfs", bin_base);

    crate::kprintln!("[ota-esp] Downloading BOOTX64.EFI ({} B)...", boot_sz);
    let boot_efi = crate::zirvnet::https_download_verified(RAW_HOST, &p_boot, boot_sz, Some(boot_sha))?;
    crate::kprintln!("[ota-esp] Downloading zirvium.elf ({} B)...", kern_sz);
    let kernel = crate::zirvnet::https_download_verified(RAW_HOST, &p_kern, kern_sz, Some(kern_sha))?;
    crate::kprintln!("[ota-esp] Downloading rootfs.zirvfs ({} B)...", rf_sz);
    let rootfs = crate::zirvnet::https_download_verified(RAW_HOST, &p_rf, rf_sz, Some(rf_sha))?;

    crate::kprintln!(
        "[ota-esp] All 3 binaries SHA-256 VERIFIED! Flashing GPT disk {} p{} (ZirvOS-ESP)...",
        disk_idx,
        esp_part_idx
    );
    let _ = super::commit("Pre-Full-OTA Backup");
    let written = write_esp_payload(disk_idx, esp_part_idx, &boot_efi, &kernel, &rootfs, &sha_hex, true)?;

    let ver_conf = alloc::format!(
        "version={}\nchannel={}\nbuild_seq={}\ncommit={}\nrootfs_merkle={}\n",
        version, chan, build_seq, commit, merkle_str
    );
    let _ = super::mkdir("/mnt/zirvos/etc");
    let _ = super::write_file("/mnt/zirvos/etc/os-version.conf", ver_conf.as_bytes());
    let _ = super::sync();

    security::audit(
        security::SEV_OK,
        security::CAT_STORAGE,
        "Applied full SHA-256 verified binary OTA update to UEFI ESP",
    );
    crate::kprintln!(
        "[ota-esp] SUCCESS! Upgraded installed ZirvOS to {} build #{} ({} B flashed). Reboot to activate!",
        version,
        build_seq,
        written
    );
    Ok(written)
}
