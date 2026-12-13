//! Pure-Rust USB Mass Storage (Pendrive / Flash Drive) Driver (`#![no_std]`).
//!
//! Implements USB Mass Storage Class **Bulk-Only Transport (BOT)** (`0x08:0x06:0x50` /
//! `0x08:0x05:0x50`) with SCSI Transparent Command Set:
//! - `INQUIRY` (`0x12`) — vendor & product model identification
//! - `TEST UNIT READY` (`0x00`) & `REQUEST SENSE` (`0x03`) — spin-up & Unit Attention clearing
//! - `READ CAPACITY (10)` (`0x25`) — exact sector count & logical block size
//! - `READ (10)` (`0x28`) & `WRITE (10)` (`0x2A`) — 512-byte sector I/O
//! - `SYNCHRONIZE CACHE (10)` (`0x35`) — safe write flush
//!
//! Attached USB pendrives register as `usb0`, `usb1`, ... in `drivers::storage`
//! and auto-mount in ZirvFS/VFS (`/mnt/usb0`, supporting ZirvFS, exFAT, FAT32, ext4, NTFS, Btrfs).

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use crate::arch;
use crate::drivers::storage::{self, BlockDevice, StorageMediaKind, SECTOR_SIZE};
use crate::drivers::{self, xhci, DriverDomain, DriverInfo};
use crate::kprintln;
use crate::sync::IrqSpinLock;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use zirvos_abi::status::{KResult, Status};

const CBW_SIGNATURE: u32 = 0x4342_5355; // "USBC"
const CSW_SIGNATURE: u32 = 0x5342_5355; // "USBS"

static NEXT_USB_DISK_IDX: AtomicU32 = AtomicU32::new(0);
static NEXT_CBW_TAG: AtomicU32 = AtomicU32::new(1);
static DRIVER_REGISTERED: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
pub struct UsbDriveInfo {
    pub handle: u32,
    pub disk_name: String,
    pub model: String,
    pub vid: u16,
    pub pid: u16,
    pub capacity_bytes: u64,
    pub mounted: bool,
    pub boot_protected: bool,
}

static USB_DRIVES: IrqSpinLock<Vec<UsbDriveInfo>> = IrqSpinLock::new(Vec::new());

/// Execute a single USB Mass Storage BOT transaction (CBW -> optional Data -> CSW).
fn bot_command(
    handle: u32,
    iface_num: u8,
    cdb: &[u8],
    data_in: bool,
    data: &mut [u8],
) -> Result<usize, Status> {
    let tag = NEXT_CBW_TAG.fetch_add(1, Ordering::Relaxed);
    let mut cbw = [0u8; 31];
    cbw[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
    cbw[4..8].copy_from_slice(&tag.to_le_bytes());
    cbw[8..12].copy_from_slice(&(data.len() as u32).to_le_bytes());
    cbw[12] = if data_in { 0x80 } else { 0x00 };
    cbw[13] = 0; // LUN 0
    cbw[14] = (cdb.len().min(16)) as u8;
    cbw[15..15 + cdb.len().min(16)].copy_from_slice(&cdb[..cdb.len().min(16)]);

    if !xhci::bulk_out(handle, &cbw, 150) {
        bot_reset_recovery(handle, iface_num);
        return Err(Status::Internal);
    }

    let mut transferred = 0usize;
    if !data.is_empty() {
        if data_in {
            match xhci::bulk_in(handle, data, 350) {
                Some(n) => transferred = n,
                None => {
                    let _ = xhci::bulk_clear_stall(handle, true);
                }
            }
        } else if !xhci::bulk_out(handle, data, 350) {
            let _ = xhci::bulk_clear_stall(handle, false);
        } else {
            transferred = data.len();
        }
    }

    let mut csw = [0u8; 13];
    let csw_ok = match xhci::bulk_in(handle, &mut csw, 150) {
        Some(n) if n >= 13 => true,
        _ => {
            let _ = xhci::bulk_clear_stall(handle, true);
            xhci::bulk_in(handle, &mut csw, 150).is_some_and(|n| n >= 13)
        }
    };
    if !csw_ok {
        bot_reset_recovery(handle, iface_num);
        return Err(Status::Internal);
    }

    let sig = u32::from_le_bytes([csw[0], csw[1], csw[2], csw[3]]);
    let rtag = u32::from_le_bytes([csw[4], csw[5], csw[6], csw[7]]);
    let status = csw[12];
    if sig != CSW_SIGNATURE || rtag != tag || status == 2 {
        bot_reset_recovery(handle, iface_num);
        return Err(Status::Internal);
    }
    if status != 0 {
        return Err(Status::WouldBlock); // Command Failed (caller may issue REQUEST SENSE & retry)
    }
    Ok(transferred)
}

fn bot_reset_recovery(handle: u32, iface_num: u8) {
    // Bulk-Only Mass Storage Reset (Class, Interface, bRequest = 0xFF)
    if xhci::bulk_ctrl_xfer(handle, 0x21, 0xFF, 0, iface_num as u16, false, &mut []) {
        arch::busy_wait_ms(8);
        let _ = xhci::bulk_clear_stall(handle, true);
        let _ = xhci::bulk_clear_stall(handle, false);
    }
}

fn scsi_request_sense(handle: u32, iface_num: u8) -> u8 {
    let cdb = [0x03u8, 0, 0, 0, 18, 0];
    let mut sense = [0u8; 18];
    if bot_command(handle, iface_num, &cdb, true, &mut sense).is_ok() {
        sense[2] & 0x0F // Sense Key
    } else {
        0xFF
    }
}

fn scsi_inquiry(handle: u32, iface_num: u8) -> Option<String> {
    let cdb = [0x12u8, 0, 0, 0, 36, 0];
    let mut resp = [0u8; 36];
    bot_command(handle, iface_num, &cdb, true, &mut resp).ok()?;
    let mut out = String::new();
    for &b in &resp[8..16] {
        if (0x20..=0x7E).contains(&b) {
            out.push(b as char);
        }
    }
    let vendor = out.trim();
    let mut prod = String::new();
    for &b in &resp[16..32] {
        if (0x20..=0x7E).contains(&b) {
            prod.push(b as char);
        }
    }
    let prod = prod.trim();
    if !vendor.is_empty() && !prod.is_empty() {
        Some(format!("{} {}", vendor, prod))
    } else if !prod.is_empty() {
        Some(String::from(prod))
    } else if !vendor.is_empty() {
        Some(String::from(vendor))
    } else {
        None
    }
}

fn scsi_test_unit_ready(handle: u32, iface_num: u8) -> bool {
    let cdb = [0x00u8; 6];
    for _ in 0..2 {
        match bot_command(handle, iface_num, &cdb, true, &mut []) {
            Ok(_) => return true,
            Err(_) => {
                let _ = scsi_request_sense(handle, iface_num);
                arch::busy_wait_ms(12);
            }
        }
    }
    false
}

fn scsi_read_capacity_10(handle: u32, iface_num: u8) -> Option<(u64, u32)> {
    let cdb = [0x25u8, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut resp = [0u8; 8];
    for _ in 0..2 {
        if bot_command(handle, iface_num, &cdb, true, &mut resp).is_ok() {
            let last_lba = u32::from_be_bytes([resp[0], resp[1], resp[2], resp[3]]) as u64;
            let block_len = u32::from_be_bytes([resp[4], resp[5], resp[6], resp[7]]);
            if block_len >= 512 && last_lba > 0 {
                return Some((last_lba + 1, block_len));
            }
        }
        let _ = scsi_request_sense(handle, iface_num);
        arch::busy_wait_ms(10);
    }
    None
}

struct UsbMassStorageDisk {
    handle: u32,
    iface_num: u8,
    sectors_512: u64,
    hw_block_size: u32,
    writable: bool,
    err_streak: AtomicU32,
}

impl UsbMassStorageDisk {
    fn read_hw_block(&self, hw_lba: u32, dst: &mut [u8]) -> KResult<()> {
        // Circuit breaker: if the USB bulk pipe failed 3 times in a row, stop stalling boot/VFS!
        if self.err_streak.load(Ordering::Relaxed) >= 3 {
            return Err(Status::Internal);
        }
        let mut cdb = [0u8; 10];
        cdb[0] = 0x28; // READ(10)
        cdb[2..6].copy_from_slice(&hw_lba.to_be_bytes());
        cdb[7..9].copy_from_slice(&1u16.to_be_bytes());

        for attempt in 0..2 {
            match bot_command(self.handle, self.iface_num, &cdb, true, dst) {
                Ok(n) if n >= dst.len() => {
                    self.err_streak.store(0, Ordering::Relaxed);
                    return Ok(());
                }
                Err(Status::WouldBlock) if attempt == 0 => {
                    let _ = scsi_request_sense(self.handle, self.iface_num);
                    arch::busy_wait_ms(5);
                }
                _ => {
                    self.err_streak.fetch_add(1, Ordering::Relaxed);
                    return Err(Status::Internal);
                }
            }
        }
        self.err_streak.fetch_add(1, Ordering::Relaxed);
        Err(Status::Internal)
    }

    fn write_hw_block(&self, hw_lba: u32, src: &[u8]) -> KResult<()> {
        if self.err_streak.load(Ordering::Relaxed) >= 3 {
            return Err(Status::Internal);
        }
        let mut cdb = [0u8; 10];
        cdb[0] = 0x2A; // WRITE(10)
        cdb[2..6].copy_from_slice(&hw_lba.to_be_bytes());
        cdb[7..9].copy_from_slice(&1u16.to_be_bytes());

        let mut tmp = alloc::vec![0u8; src.len()];
        tmp.copy_from_slice(src);
        for attempt in 0..2 {
            match bot_command(self.handle, self.iface_num, &cdb, false, &mut tmp) {
                Ok(_) => {
                    self.err_streak.store(0, Ordering::Relaxed);
                    return Ok(());
                }
                Err(Status::WouldBlock) if attempt == 0 => {
                    let _ = scsi_request_sense(self.handle, self.iface_num);
                    arch::busy_wait_ms(5);
                }
                _ => {
                    self.err_streak.fetch_add(1, Ordering::Relaxed);
                    return Err(Status::Internal);
                }
            }
        }
        self.err_streak.fetch_add(1, Ordering::Relaxed);
        Err(Status::Internal)
    }
}

impl BlockDevice for UsbMassStorageDisk {
    fn sector_count(&self) -> u64 {
        self.sectors_512
    }

    fn read_sector(&self, lba: u64, dst: &mut [u8; SECTOR_SIZE]) -> KResult<()> {
        if lba >= self.sectors_512 {
            return Err(Status::OutOfRange);
        }
        if self.hw_block_size == 512 {
            self.read_hw_block(lba as u32, dst)
        } else if self.hw_block_size == 4096 {
            let hw_lba = (lba / 8) as u32;
            let sub = ((lba % 8) as usize) * 512;
            let mut blk = [0u8; 4096];
            self.read_hw_block(hw_lba, &mut blk)?;
            dst.copy_from_slice(&blk[sub..sub + 512]);
            Ok(())
        } else {
            Err(Status::NotSupported)
        }
    }

    fn write_sector(&mut self, lba: u64, src: &[u8; SECTOR_SIZE]) -> KResult<()> {
        if !self.writable {
            return Err(Status::AccessDenied);
        }
        if lba >= self.sectors_512 {
            return Err(Status::OutOfRange);
        }
        if self.hw_block_size == 512 {
            self.write_hw_block(lba as u32, src)
        } else if self.hw_block_size == 4096 {
            let hw_lba = (lba / 8) as u32;
            let sub = ((lba % 8) as usize) * 512;
            let mut blk = [0u8; 4096];
            self.read_hw_block(hw_lba, &mut blk)?;
            blk[sub..sub + 512].copy_from_slice(src);
            self.write_hw_block(hw_lba, &blk)
        } else {
            Err(Status::NotSupported)
        }
    }

    fn flush(&mut self) -> KResult<()> {
        let cdb = [0x35u8, 0, 0, 0, 0, 0, 0, 0, 0, 0]; // SYNCHRONIZE CACHE(10)
        let _ = bot_command(self.handle, self.iface_num, &cdb, false, &mut []);
        Ok(())
    }

    fn media_kind(&self) -> StorageMediaKind {
        StorageMediaKind::SsdFlash {
            trim_supported: false,
        }
    }

    fn set_writable(&mut self, enable: bool) {
        self.writable = enable;
    }
}

/// Called by xHCI (outside the `XHCI` lock!) whenever a USB Mass Storage pendrive attaches.
pub fn on_device_attached(
    handle: u32,
    vid: u16,
    pid: u16,
    iface_num: u8,
    port_id: u8,
    is_boot_init: bool,
) {
    // Query Get Max LUN (optional; some pendrives STALL if single-LUN)
    let mut lun_buf = [0u8; 1];
    let _ = xhci::bulk_ctrl_xfer(handle, 0xA1, 0xFE, 0, iface_num as u16, true, &mut lun_buf);

    let model = scsi_inquiry(handle, iface_num)
        .unwrap_or_else(|| format!("USB Flash Drive ({:04x}:{:04x})", vid, pid));
    let _ = scsi_test_unit_ready(handle, iface_num);

    let Some((hw_blocks, hw_block_size)) = scsi_read_capacity_10(handle, iface_num) else {
        kprintln!(
            "[usb-storage] port {} {:04x}:{:04x} '{}' READ CAPACITY failed (no media)",
            port_id,
            vid,
            pid,
            model
        );
        return;
    };

    let sectors_512 = if hw_block_size == 4096 {
        hw_blocks.saturating_mul(8)
    } else {
        hw_blocks
    };
    let cap_bytes = sectors_512.saturating_mul(SECTOR_SIZE as u64);

    let usb_num = NEXT_USB_DISK_IDX.fetch_add(1, Ordering::Relaxed);
    let disk_name = format!("usb{}", usb_num);

    if !DRIVER_REGISTERED.swap(true, Ordering::SeqCst) {
        drivers::register(DriverInfo {
            name: "usb-storage",
            category: "storage",
            domain: DriverDomain::InKernel,
            active: true,
        });
    }

    let disk_idx = storage::disk_count();
    let dev = UsbMassStorageDisk {
        handle,
        iface_num,
        sectors_512,
        hw_block_size,
        writable: true,
        err_streak: AtomicU32::new(0),
    };

    storage::register_disk(
        disk_name.clone(),
        "usb-storage",
        model.clone(),
        false,
        false,
        Box::new(dev),
    );

    // Protect Ventoy / ZirvOS Live USB boot media from accidental overwrite while keeping
    // ordinary USB pendrives fully read-write and auto-mounted in Files!
    let mut boot_protected = false;
    if let Ok(probe) = crate::zirvfs::tools::probe_disk(disk_idx) {
        if probe.is_boot_esp != 0 {
            boot_protected = true;
            let _ = storage::set_disk_writable(disk_idx, false);
        }
    }

    // During boot init, `main.rs` calls `zirvfs::mount_storage_drives()` right after `xhci::init()`,
    // so skip redundant synchronous mounting here; auto-mount immediately on runtime hot-plug!
    let mounted = if !boot_protected && !is_boot_init {
        crate::zirvfs::mount_disk(disk_idx).is_ok()
    } else {
        false
    };

    kprintln!(
        "[usb-storage] {} online (port {}, {:04x}:{:04x}, '{}', {} MiB, {})",
        disk_name,
        port_id,
        vid,
        pid,
        model,
        cap_bytes / (1024 * 1024),
        if boot_protected {
            "Boot USB (read-only)"
        } else if mounted {
            "auto-mounted"
        } else if is_boot_init {
            "ready for VFS mount"
        } else {
            "raw/unformatted"
        }
    );

    USB_DRIVES.lock().push(UsbDriveInfo {
        handle,
        disk_name,
        model,
        vid,
        pid,
        capacity_bytes: cap_bytes,
        mounted,
        boot_protected,
    });
}

pub fn on_device_detached(handle: u32) {
    USB_DRIVES.lock().retain(|d| d.handle != handle);
}

pub fn drive_count() -> usize {
    USB_DRIVES.lock().len()
}

pub fn summary_lines() -> Vec<String> {
    let list = USB_DRIVES.lock();
    list.iter()
        .map(|d| {
            format!(
                "{}: {} [{:04x}:{:04x}] ({} MiB, {})",
                d.disk_name,
                d.model,
                d.vid,
                d.pid,
                d.capacity_bytes / (1024 * 1024),
                if d.boot_protected {
                    "Boot USB"
                } else if d.mounted {
                    "Mounted"
                } else {
                    "Ready"
                }
            )
        })
        .collect()
}
