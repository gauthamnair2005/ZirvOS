//! Generic Block Storage Layer, Unified Disk Registry & Live-Media RAM Volume.
//!
//! ZirvOS works seamlessly with **zero physical disks** (Live Media RAM mode) while
//! automatically discovering and utilizing real AHCI SATA drives (including HDD RPM
//! and SSD/TRIM detection via ATA IDENTIFY) to back **ZirvFS v1.0**.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::mm;
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{DiskRecord, PAGE_SIZE};

pub const SECTOR_SIZE: usize = 512;
pub const SECTORS_PER_BLOCK: u64 = 8;
pub const BLOCK_SIZE: usize = SECTOR_SIZE * (SECTORS_PER_BLOCK as usize); // 4096 bytes

/// Detected physical media characteristics for ZirvFS I/O & wear-leveling optimization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageMediaKind {
    RamVolume,
    SsdFlash { trim_supported: bool },
    HddRotational { rpm: u32 },
}

#[allow(dead_code)]
pub trait BlockDevice: Send {
    fn sector_count(&self) -> u64;
    fn read_sector(&self, lba: u64, dst: &mut [u8; SECTOR_SIZE]) -> KResult<()>;
    fn write_sector(&mut self, lba: u64, src: &[u8; SECTOR_SIZE]) -> KResult<()>;

    fn flush(&mut self) -> KResult<()> {
        Ok(())
    }

    fn discard_sectors(&mut self, _lba: u64, _count: u64) -> KResult<()> {
        Ok(())
    }

    fn media_kind(&self) -> StorageMediaKind {
        StorageMediaKind::RamVolume
    }

    fn set_writable(&mut self, _enable: bool) {}
}

pub struct RamBlockDevice {
    sectors: u64,
    data: Vec<u8>,
}

impl RamBlockDevice {
    pub fn new(sectors: u64) -> Self {
        Self {
            sectors,
            data: vec![0u8; (sectors as usize) * SECTOR_SIZE],
        }
    }
}

impl BlockDevice for RamBlockDevice {
    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&self, lba: u64, dst: &mut [u8; SECTOR_SIZE]) -> KResult<()> {
        if lba >= self.sectors {
            return Err(Status::OutOfRange);
        }
        let off = (lba as usize) * SECTOR_SIZE;
        dst.copy_from_slice(&self.data[off..off + SECTOR_SIZE]);
        Ok(())
    }

    fn write_sector(&mut self, lba: u64, src: &[u8; SECTOR_SIZE]) -> KResult<()> {
        if lba >= self.sectors {
            return Err(Status::OutOfRange);
        }
        let off = (lba as usize) * SECTOR_SIZE;
        self.data[off..off + SECTOR_SIZE].copy_from_slice(src);
        Ok(())
    }

    fn discard_sectors(&mut self, lba: u64, count: u64) -> KResult<()> {
        if lba >= self.sectors {
            return Ok(());
        }
        let end = lba.saturating_add(count).min(self.sectors);
        let start_byte = (lba as usize) * SECTOR_SIZE;
        let end_byte = (end as usize) * SECTOR_SIZE;
        self.data[start_byte..end_byte].fill(0);
        Ok(())
    }

    fn media_kind(&self) -> StorageMediaKind {
        StorageMediaKind::RamVolume
    }

    fn set_writable(&mut self, _enable: bool) {}
}

struct RegisteredDisk {
    name: String,
    driver: &'static str,
    model: String,
    is_live_media: bool,
    read_only: bool,
    device: Box<dyn BlockDevice>,
}

static DISKS: IrqSpinLock<Vec<RegisteredDisk>> = IrqSpinLock::new(Vec::new());

fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let b = s.as_bytes();
    let n = b.len().min(N);
    out[..n].copy_from_slice(&b[..n]);
    out
}

pub fn register_disk(
    name: String,
    driver: &'static str,
    model: String,
    is_live_media: bool,
    read_only: bool,
    device: Box<dyn BlockDevice>,
) {
    DISKS.lock().push(RegisteredDisk {
        name,
        driver,
        model,
        is_live_media,
        read_only,
        device,
    });
}

/// Initialize the always-available Live Media RAM Volume (scaled with installed RAM)
/// and probe hardware AHCI SATA storage controllers.
pub fn init() -> (usize, bool) {
    // Scale Live Media RAM Volume based on total RAM (4 MiB on small VMs, 16 MiB on >=1 GiB RAM)
    let fstats = mm::frame::stats();
    let total_ram = (fstats.total_usable_frames as u64) * PAGE_SIZE;
    let ram_vol_bytes: u64 = if total_ram >= 1024 * 1024 * 1024 {
        16 * 1024 * 1024
    } else {
        4 * 1024 * 1024
    };
    let sectors = ram_vol_bytes / (SECTOR_SIZE as u64);

    let mut ramdisk = RamBlockDevice::new(sectors);
    let mut sb = [0u8; SECTOR_SIZE];
    sb[0..32].copy_from_slice(b"ZIRVVOL1:ZirvOS Live-Media RAM  ");
    let _ = ramdisk.write_sector(0, &sb);

    register_disk(
        String::from("ramblk0"),
        "ramblk-live",
        String::from("ZirvOS Live Media RAM Volume"),
        true,
        false,
        Box::new(ramdisk),
    );

    drivers::register(DriverInfo {
        name: "ramblk-live",
        category: "storage",
        domain: DriverDomain::InKernel,
        active: true,
    });

    // Probe real hardware AHCI SATA & PCIe NVMe 1.4+ storage controllers
    let ahci_disks = crate::drivers::ahci::init();
    let nvme_disks = crate::drivers::nvme::init();
    crate::arch::caps::set_hw_flags(nvme_disks.min(255) as u8, false, false);
    let hw_disks = ahci_disks + nvme_disks;
    let total = DISKS.lock().len();
    let live_only = hw_disks == 0;
    (total, live_only)
}

pub fn disk_count() -> usize {
    DISKS.lock().len()
}

/// Returns true if ZirvOS is running purely on Live Media RAM (no physical disk attached).
pub fn is_live_media_only() -> bool {
    let disks = DISKS.lock();
    !disks.iter().any(|d| !d.is_live_media)
}

pub fn disk_summary(disk_idx: usize) -> Option<(String, u64, StorageMediaKind, bool)> {
    let disks = DISKS.lock();
    let d = disks.get(disk_idx)?;
    Some((
        d.name.clone(),
        d.device.sector_count(),
        d.device.media_kind(),
        d.read_only,
    ))
}

pub fn list_disk_records(max: usize) -> Vec<DiskRecord> {
    let disks = DISKS.lock();
    disks
        .iter()
        .enumerate()
        .take(max)
        .map(|(idx, d)| {
            let secs = d.device.sector_count();
            DiskRecord {
                index: idx as u32,
                sector_size: SECTOR_SIZE as u32,
                sector_count: secs,
                capacity_bytes: secs.saturating_mul(SECTOR_SIZE as u64),
                is_live_media: if d.is_live_media { 1 } else { 0 },
                read_only: if d.read_only { 1 } else { 0 },
                _pad: [0; 2],
                name: copy_fixed::<16>(&d.name),
                driver: copy_fixed::<16>(d.driver),
                model: copy_fixed::<40>(&d.model),
            }
        })
        .collect()
}

pub fn read_sector(disk_idx: usize, lba: u64, out: &mut [u8; SECTOR_SIZE]) -> KResult<()> {
    let disks = DISKS.lock();
    let disk = disks.get(disk_idx).ok_or(Status::NotFound)?;
    disk.device.read_sector(lba, out)
}

pub fn set_disk_writable(disk_idx: usize, enable: bool) -> KResult<()> {
    let mut disks = DISKS.lock();
    let disk = disks.get_mut(disk_idx).ok_or(Status::NotFound)?;
    disk.read_only = !enable;
    disk.device.set_writable(enable);
    Ok(())
}

pub fn write_sector(disk_idx: usize, lba: u64, src: &[u8; SECTOR_SIZE]) -> KResult<()> {
    let mut disks = DISKS.lock();
    let disk = disks.get_mut(disk_idx).ok_or(Status::NotFound)?;
    if disk.read_only {
        return Err(Status::AccessDenied);
    }
    disk.device.write_sector(lba, src)
}

pub fn read_block(disk_idx: usize, block_idx: u64, out: &mut [u8; BLOCK_SIZE]) -> KResult<()> {
    let disks = DISKS.lock();
    let disk = disks.get(disk_idx).ok_or(Status::NotFound)?;
    let base_lba = block_idx.checked_mul(SECTORS_PER_BLOCK).ok_or(Status::OutOfRange)?;
    let mut sec = [0u8; SECTOR_SIZE];
    for s in 0..SECTORS_PER_BLOCK {
        disk.device.read_sector(base_lba + s, &mut sec)?;
        let off = (s as usize) * SECTOR_SIZE;
        out[off..off + SECTOR_SIZE].copy_from_slice(&sec);
    }
    Ok(())
}

pub fn write_block(disk_idx: usize, block_idx: u64, src: &[u8; BLOCK_SIZE]) -> KResult<()> {
    let mut disks = DISKS.lock();
    let disk = disks.get_mut(disk_idx).ok_or(Status::NotFound)?;
    if disk.read_only {
        return Err(Status::AccessDenied);
    }
    let base_lba = block_idx.checked_mul(SECTORS_PER_BLOCK).ok_or(Status::OutOfRange)?;
    let mut sec = [0u8; SECTOR_SIZE];
    for s in 0..SECTORS_PER_BLOCK {
        let off = (s as usize) * SECTOR_SIZE;
        sec.copy_from_slice(&src[off..off + SECTOR_SIZE]);
        disk.device.write_sector(base_lba + s, &sec)?;
    }
    Ok(())
}

pub fn discard_block(disk_idx: usize, block_idx: u64) -> KResult<()> {
    let mut disks = DISKS.lock();
    let disk = disks.get_mut(disk_idx).ok_or(Status::NotFound)?;
    if disk.read_only {
        return Ok(());
    }
    let base_lba = block_idx.checked_mul(SECTORS_PER_BLOCK).ok_or(Status::OutOfRange)?;
    disk.device.discard_sectors(base_lba, SECTORS_PER_BLOCK)
}

pub fn flush_disk(disk_idx: usize) -> KResult<()> {
    let mut disks = DISKS.lock();
    let disk = disks.get_mut(disk_idx).ok_or(Status::NotFound)?;
    if disk.read_only {
        return Ok(());
    }
    disk.device.flush()
}
