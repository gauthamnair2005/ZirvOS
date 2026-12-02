//! Generic Block Storage Layer, Unified Disk Registry & Live-Media RAM Volume.
//!
//! ZirvOS works seamlessly with **zero physical disks** (Live Media RAM mode) while
//! automatically discovering and utilizing real AHCI SATA / VirtIO-Blk drives when attached.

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

#[allow(dead_code)]
pub trait BlockDevice: Send {
    fn sector_count(&self) -> u64;
    fn read_sector(&self, lba: u64, dst: &mut [u8; SECTOR_SIZE]) -> KResult<()>;
    fn write_sector(&mut self, lba: u64, src: &[u8; SECTOR_SIZE]) -> KResult<()>;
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
    // Scale Live Media RAM Volume based on total RAM (2 MiB on small VMs, up to 16 MiB on >=1 GiB RAM)
    let fstats = mm::frame::stats();
    let total_ram = (fstats.total_usable_frames as u64) * PAGE_SIZE;
    let ram_vol_bytes: u64 = if total_ram >= 1024 * 1024 * 1024 {
        16 * 1024 * 1024
    } else {
        2 * 1024 * 1024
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

    // Probe real hardware AHCI SATA controllers (if present)
    let hw_disks = crate::drivers::ahci::init();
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
