//! Generic AHCI 1.x SATA Controller & DMA Block Driver.
//!
//! Discovers PCI Class `0x01:0x06` (AHCI SATA) controllers, probes SATA ports,
//! runs `IDENTIFY DEVICE (0xEC)` to detect LBA48 capacity, nominal rotation rate
//! (Word 217: SSD vs HDD RPM) and hardware TRIM support (Word 169), and executes
//! real `READ DMA EXT (0x25)`, `WRITE DMA EXT (0x35)`, and `FLUSH CACHE EXT (0xEA)`.
//! Foreign disks remain read-safe unless formatted with a `ZIRVFS1` superblock.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use crate::arch::{hw, Timeout};
use crate::drivers::pci;
use crate::drivers::storage::{self, BlockDevice, StorageMediaKind, SECTOR_SIZE};
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::mm::{frame, phys_to_virt};
use zirvos_abi::status::{KResult, Status};

const SATA_SIG_ATA: u32 = 0x0000_0101;

// HBA Global Register offsets
const HBA_PI: usize = 0x0C;

// Per-Port Register offsets (base = 0x100 + port * 0x80)
const PORT_CLB: usize = 0x00;
const PORT_CLBU: usize = 0x04;
const PORT_FB: usize = 0x08;
const PORT_FBU: usize = 0x0C;
const PORT_IS: usize = 0x10;
const PORT_CMD: usize = 0x18;
const PORT_TFD: usize = 0x20;
const PORT_SIG: usize = 0x24;
const PORT_SSTS: usize = 0x28;
const PORT_SERR: usize = 0x30;
const PORT_CI: usize = 0x38;

const PORT_CMD_ST: u32 = 1 << 0;
const PORT_CMD_FRE: u32 = 1 << 4;
const PORT_CMD_FR: u32 = 1 << 14;
const PORT_CMD_CR: u32 = 1 << 15;

// ATA Commands
const ATA_CMD_READ_DMA_EXT: u8 = 0x25;
const ATA_CMD_WRITE_DMA_EXT: u8 = 0x35;
const ATA_CMD_FLUSH_CACHE_EXT: u8 = 0xEA;
const ATA_CMD_IDENTIFY: u8 = 0xEC;

#[repr(C)]
struct HbaCmdHeader {
    flags: u16,
    prdtl: u16,
    prdbc: u32,
    ctba: u32,
    ctbau: u32,
    _rsv: [u32; 4],
}

#[repr(C)]
struct HbaPrdtEntry {
    dba: u32,
    dbau: u32,
    _rsv: u32,
    dbc: u32,
}

#[repr(C)]
struct HbaCmdTable {
    cfis: [u8; 64],
    acmd: [u8; 16],
    _rsv: [u8; 48],
    prdt: [HbaPrdtEntry; 1],
}

/// Live AHCI SATA disk backed by hardware DMA registers.
pub struct AhciDisk {
    port_virt: u64,
    clb_phys: u64,
    cmd_tbl_phys: u64,
    dma_buf_phys: u64,
    sectors: u64,
    model: String,
    media: StorageMediaKind,
    writable: bool,
}

unsafe impl Send for AhciDisk {}

impl AhciDisk {
    #[inline]
    unsafe fn reg_read(&self, off: usize) -> u32 {
        hw::mmio_read32(self.port_virt + off as u64)
    }

    #[inline]
    unsafe fn reg_write(&self, off: usize, val: u32) {
        hw::mmio_write32(self.port_virt + off as u64, val);
    }

    unsafe fn stop_port(&self) {
        let mut cmd = self.reg_read(PORT_CMD);
        cmd &= !(PORT_CMD_ST | PORT_CMD_FRE);
        self.reg_write(PORT_CMD, cmd);
        let dl = Timeout::from_ms(500);
        while !dl.expired() {
            let c = self.reg_read(PORT_CMD);
            if (c & (PORT_CMD_FR | PORT_CMD_CR)) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
    }

    unsafe fn start_port(&self) {
        let dl = Timeout::from_ms(500);
        while !dl.expired() {
            if (self.reg_read(PORT_CMD) & PORT_CMD_CR) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        let mut cmd = self.reg_read(PORT_CMD);
        cmd |= PORT_CMD_FRE | PORT_CMD_ST;
        self.reg_write(PORT_CMD, cmd);
    }

    unsafe fn exec_ata_cmd(
        &self,
        ata_cmd: u8,
        lba: u64,
        sector_count: u16,
        is_write: bool,
        has_data: bool,
    ) -> KResult<()> {
        self.reg_write(PORT_IS, 0xFFFF_FFFF);
        self.reg_write(PORT_SERR, 0xFFFF_FFFF);

        // Wait for port idle (BSY=0x80, DRQ=0x08 clear) with calibrated wall-clock timeout
        let idle_dl = Timeout::from_ms(1_000);
        while (self.reg_read(PORT_TFD) & 0x88) != 0 {
            if idle_dl.expired() {
                return Err(Status::TimedOut);
            }
            core::hint::spin_loop();
        }

        let hdr = &mut *(phys_to_virt(self.clb_phys) as *mut HbaCmdHeader);
        hdr.flags = 5 | if is_write { 1 << 6 } else { 0 }; // CFL = 5 dwords, bit 6 = Write
        hdr.prdtl = if has_data { 1 } else { 0 };
        hdr.prdbc = 0;
        hdr.ctba = self.cmd_tbl_phys as u32;
        hdr.ctbau = (self.cmd_tbl_phys >> 32) as u32;

        let tbl = &mut *(phys_to_virt(self.cmd_tbl_phys) as *mut HbaCmdTable);
        core::ptr::write_bytes(
            tbl as *mut HbaCmdTable as *mut u8,
            0,
            core::mem::size_of::<HbaCmdTable>(),
        );
        tbl.cfis[0] = 0x27; // FIS_TYPE_REG_H2D
        tbl.cfis[1] = 0x80; // Command flag
        tbl.cfis[2] = ata_cmd;
        tbl.cfis[4] = (lba & 0xFF) as u8;
        tbl.cfis[5] = ((lba >> 8) & 0xFF) as u8;
        tbl.cfis[6] = ((lba >> 16) & 0xFF) as u8;
        tbl.cfis[7] = if ata_cmd == ATA_CMD_READ_DMA_EXT || ata_cmd == ATA_CMD_WRITE_DMA_EXT {
            1 << 6 // LBA48 mode
        } else {
            0
        };
        tbl.cfis[8] = ((lba >> 24) & 0xFF) as u8;
        tbl.cfis[9] = ((lba >> 32) & 0xFF) as u8;
        tbl.cfis[10] = ((lba >> 40) & 0xFF) as u8;
        tbl.cfis[12] = (sector_count & 0xFF) as u8;
        tbl.cfis[13] = ((sector_count >> 8) & 0xFF) as u8;

        if has_data {
            tbl.prdt[0] = HbaPrdtEntry {
                dba: self.dma_buf_phys as u32,
                dbau: (self.dma_buf_phys >> 32) as u32,
                _rsv: 0,
                dbc: (SECTOR_SIZE as u32) - 1,
            };
        }

        hw::clflush_range(phys_to_virt(self.clb_phys) as *const u8, core::mem::size_of::<HbaCmdHeader>());
        hw::clflush_range(phys_to_virt(self.cmd_tbl_phys) as *const u8, core::mem::size_of::<HbaCmdTable>());
        if has_data && is_write {
            hw::clflush_range(phys_to_virt(self.dma_buf_phys) as *const u8, SECTOR_SIZE);
        }
        hw::dma_mb();

        self.reg_write(PORT_CI, 1);
        let cmd_dl = Timeout::from_ms(2_500);
        while (self.reg_read(PORT_CI) & 1) != 0 {
            if (self.reg_read(PORT_IS) & (1 << 30)) != 0 {
                return Err(Status::Internal);
            }
            if cmd_dl.expired() {
                return Err(Status::TimedOut);
            }
            core::hint::spin_loop();
        }
        if (self.reg_read(PORT_IS) & (1 << 30)) != 0 {
            return Err(Status::Internal);
        }
        if has_data && !is_write {
            hw::dma_rmb();
        }
        Ok(())
    }

    fn probe_port(abar_virt: u64, port_num: usize) -> Option<Self> {
        let port_virt = abar_virt + 0x100 + (port_num as u64) * 0x80;
        unsafe {
            let ssts = core::ptr::read_volatile((port_virt as usize + PORT_SSTS) as *const u32);
            let det = ssts & 0x0F;
            let ipm = (ssts >> 8) & 0x0F;
            if det != 3 || ipm != 1 {
                return None;
            }
            let sig = core::ptr::read_volatile((port_virt as usize + PORT_SIG) as *const u32);
            if sig != SATA_SIG_ATA {
                return None;
            }

            let clb_phys = frame::alloc_zeroed_frame_below_4g()?;
            let fb_phys = frame::alloc_zeroed_frame_below_4g()?;
            let cmd_tbl_phys = frame::alloc_zeroed_frame_below_4g()?;
            let dma_buf_phys = frame::alloc_zeroed_frame_below_4g()?;

            let mut disk = Self {
                port_virt,
                clb_phys,
                cmd_tbl_phys,
                dma_buf_phys,
                sectors: 0,
                model: String::from("SATA Disk"),
                media: StorageMediaKind::HddRotational { rpm: 7200 },
                writable: false,
            };

            disk.stop_port();
            disk.reg_write(PORT_CLB, clb_phys as u32);
            disk.reg_write(PORT_CLBU, (clb_phys >> 32) as u32);
            disk.reg_write(PORT_FB, fb_phys as u32);
            disk.reg_write(PORT_FBU, (fb_phys >> 32) as u32);
            disk.start_port();

            if disk.exec_ata_cmd(ATA_CMD_IDENTIFY, 0, 1, false, true).is_err() {
                return None;
            }

            let words = core::slice::from_raw_parts(phys_to_virt(dma_buf_phys) as *const u16, 256);

            let mut model_bytes = [0u8; 40];
            for i in 0..20 {
                let w = words[27 + i];
                model_bytes[i * 2] = (w >> 8) as u8;
                model_bytes[i * 2 + 1] = (w & 0xFF) as u8;
            }
            let model_str = core::str::from_utf8(&model_bytes)
                .unwrap_or("Generic SATA Drive")
                .trim();
            disk.model = String::from(if model_str.is_empty() {
                "Generic SATA Drive"
            } else {
                model_str
            });

            let lba48 = (words[100] as u64)
                | ((words[101] as u64) << 16)
                | ((words[102] as u64) << 32)
                | ((words[103] as u64) << 48);
            let lba28 = (words[60] as u64) | ((words[61] as u64) << 16);
            disk.sectors = if lba48 > 0 { lba48 } else { lba28 };

            // Word 217: Nominal Media Rotation Rate (1 = SSD non-rotating, 0x0401..=0xFFFE = HDD RPM)
            // Word 169 bit 0: DATA SET MANAGEMENT (TRIM) supported
            let rpm_word = words[217];
            let trim_ok = (words[169] & 1) != 0;
            let model_upper_ssd = disk.model.contains("SSD") || disk.model.contains("NVMe");
            disk.media = if rpm_word == 1 || model_upper_ssd {
                StorageMediaKind::SsdFlash {
                    trim_supported: trim_ok,
                }
            } else if (0x0401..=0xFFFE).contains(&rpm_word) {
                StorageMediaKind::HddRotational {
                    rpm: rpm_word as u32,
                }
            } else {
                StorageMediaKind::HddRotational { rpm: 7200 }
            };

            // Probe sector 0: enable DMA writes ONLY on disks carrying a native ZIRVFS1 signature
            let mut sec0 = [0u8; SECTOR_SIZE];
            if disk.read_sector(0, &mut sec0).is_ok() && &sec0[0..8] == b"ZIRVFS1\0" {
                disk.writable = true;
            }

            Some(disk)
        }
    }
}

impl BlockDevice for AhciDisk {
    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&self, lba: u64, dst: &mut [u8; SECTOR_SIZE]) -> KResult<()> {
        if self.sectors > 0 && lba >= self.sectors {
            return Err(Status::OutOfRange);
        }
        unsafe {
            self.exec_ata_cmd(ATA_CMD_READ_DMA_EXT, lba, 1, false, true)?;
            core::ptr::copy_nonoverlapping(
                phys_to_virt(self.dma_buf_phys) as *const u8,
                dst.as_mut_ptr(),
                SECTOR_SIZE,
            );
        }
        Ok(())
    }

    fn write_sector(&mut self, lba: u64, src: &[u8; SECTOR_SIZE]) -> KResult<()> {
        if !self.writable {
            return Err(Status::AccessDenied);
        }
        if self.sectors > 0 && lba >= self.sectors {
            return Err(Status::OutOfRange);
        }
        unsafe {
            core::ptr::copy_nonoverlapping(
                src.as_ptr(),
                phys_to_virt(self.dma_buf_phys) as *mut u8,
                SECTOR_SIZE,
            );
            self.exec_ata_cmd(ATA_CMD_WRITE_DMA_EXT, lba, 1, true, true)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> KResult<()> {
        if !self.writable {
            return Ok(());
        }
        unsafe { self.exec_ata_cmd(ATA_CMD_FLUSH_CACHE_EXT, 0, 0, false, false) }
    }

    fn media_kind(&self) -> StorageMediaKind {
        self.media
    }

    fn set_writable(&mut self, enable: bool) {
        self.writable = enable;
    }
}

/// Probe all PCI AHCI SATA controllers and register discovered SATA drives.
pub fn init() -> usize {
    let devices = drivers::snapshot_devices();
    let mut found_controllers = 0usize;
    let mut found_disks = 0usize;

    for dev in &devices {
        if dev.class_code == 0x01 && dev.subclass == 0x06 {
            pci::ensure_d0(dev.bus, dev.slot, dev.func);
            pci::enable_bus_master(dev.bus, dev.slot, dev.func);
            let abar_phys = pci::read_bar(dev.bus, dev.slot, dev.func, 5);
            if abar_phys == 0 {
                continue;
            }
            found_controllers += 1;
            let abar_virt = crate::mm::map_mmio_uc(abar_phys, 0x2000).unwrap_or_else(|| phys_to_virt(abar_phys));
            let pi = unsafe { core::ptr::read_volatile((abar_virt as usize + HBA_PI) as *const u32) };

            for port in 0..32 {
                if (pi & (1u32 << port)) != 0 {
                    if let Some(disk) = AhciDisk::probe_port(abar_virt, port) {
                        let name = format!("sata{}", found_disks);
                        let model = disk.model.clone();
                        let read_only = !disk.writable;
                        storage::register_disk(
                            name,
                            "ahci-sata",
                            model,
                            false,
                            read_only,
                            Box::new(disk),
                        );
                        found_disks += 1;
                    }
                }
            }
        }
    }

    if found_controllers > 0 {
        drivers::register(DriverInfo {
            name: "ahci-sata",
            category: "storage",
            domain: DriverDomain::InKernel,
            active: found_disks > 0,
        });
    }

    found_disks
}
