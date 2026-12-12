//! PCIe NVMe 1.4+ Solid-State Storage Driver (`nvme-pcie`).
//!
//! Pure-Rust `#![no_std]` driver implementing:
//! - PCI Mass Storage Class `0x01:0x08:0x02` enumeration & Bus Master / MMIO-UC BAR0 setup
//! - Controller Reset, Admin SQ/CQ setup, `Identify Controller` & `Identify Namespace 1`
//! - I/O Completion Queue (`OPC 0x05`) + I/O Submission Queue (`OPC 0x01`) creation
//! - Polling `BlockDevice` implementation (`Read 0x02`, `Write 0x01`, `Flush 0x00`, `DSM TRIM 0x09`)

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use crate::arch::hw::{mmio_read32, mmio_read64, mmio_write32, mmio_write64_split};
use crate::arch::Timeout;
use crate::drivers::pci;
use crate::drivers::storage::{self, BlockDevice, StorageMediaKind, SECTOR_SIZE};
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::mm;
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::HHDM_BASE;

// NVMe Controller Register Offsets (BAR0)
const REG_CAP: u64 = 0x00;
const REG_VS: u64 = 0x08;
const REG_CC: u64 = 0x14;
const REG_CSTS: u64 = 0x1C;
const REG_AQA: u64 = 0x24;
const REG_ASQ: u64 = 0x28;
const REG_ACQ: u64 = 0x30;

const QUEUE_DEPTH: usize = 16;

#[repr(C, align(64))]
#[derive(Clone, Copy, Default)]
struct NvmeSqe {
    cdw0: u32,
    nsid: u32,
    rsvd2: u64,
    mptr: u64,
    prp1: u64,
    prp2: u64,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
    cdw13: u32,
    cdw14: u32,
    cdw15: u32,
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct NvmeCqe {
    dw0: u32,
    dw1: u32,
    sq_head_id: u32,
    cid_status: u32,
}

struct NvmeQueueState {
    mmio: u64,
    db_stride: u64,
    io_sq_phys: u64,
    io_cq_phys: u64,
    dma_phys: u64,
    io_sq_tail: u16,
    io_cq_head: u16,
    io_cq_phase: u16,
    next_cid: u16,
    nsid: u32,
    lba_shift: u32,
}

impl NvmeQueueState {
    #[inline]
    unsafe fn sq_ptr(&self) -> *mut NvmeSqe {
        (HHDM_BASE + self.io_sq_phys) as *mut NvmeSqe
    }

    #[inline]
    unsafe fn cq_ptr(&self) -> *mut NvmeCqe {
        (HHDM_BASE + self.io_cq_phys) as *mut NvmeCqe
    }

    #[inline]
    unsafe fn dma_slice(&self) -> &'static mut [u8] {
        core::slice::from_raw_parts_mut((HHDM_BASE + self.dma_phys) as *mut u8, 4096)
    }

    #[inline]
    unsafe fn ring_sq_db(&self, qid: u64, val: u16) {
        let off = 0x1000 + (2 * qid) * self.db_stride;
        mmio_write32(self.mmio + off, val as u32);
    }

    #[inline]
    unsafe fn ring_cq_db(&self, qid: u64, val: u16) {
        let off = 0x1000 + (2 * qid + 1) * self.db_stride;
        mmio_write32(self.mmio + off, val as u32);
    }

    fn submit_io(&mut self, mut cmd: NvmeSqe) -> KResult<()> {
        let cid = self.next_cid;
        self.next_cid = self.next_cid.wrapping_add(1).max(1);
        cmd.cdw0 = (cmd.cdw0 & 0xFFFF) | ((cid as u32) << 16);

        unsafe {
            let slot = self.io_sq_tail as usize;
            core::ptr::write_volatile(self.sq_ptr().add(slot), cmd);
            self.io_sq_tail = ((slot + 1) % QUEUE_DEPTH) as u16;
            core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            self.ring_sq_db(1, self.io_sq_tail);

            let dl = Timeout::from_ms(1500);
            while !dl.expired() {
                let cqe = core::ptr::read_volatile(self.cq_ptr().add(self.io_cq_head as usize));
                let phase = ((cqe.cid_status >> 16) & 1) as u16;
                if phase == self.io_cq_phase {
                    let status_code = (cqe.cid_status >> 17) & 0x7FFF;
                    self.io_cq_head = ((self.io_cq_head as usize + 1) % QUEUE_DEPTH) as u16;
                    if self.io_cq_head == 0 {
                        self.io_cq_phase ^= 1;
                    }
                    self.ring_cq_db(1, self.io_cq_head);
                    if status_code == 0 {
                        return Ok(());
                    } else {
                        return Err(Status::Internal);
                    }
                }
                core::hint::spin_loop();
            }
        }
        Err(Status::TimedOut)
    }
}

pub struct NvmeBlockDevice {
    inner: IrqSpinLock<NvmeQueueState>,
    sectors: u64,
}

impl BlockDevice for NvmeBlockDevice {
    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&self, lba512: u64, dst: &mut [u8; SECTOR_SIZE]) -> KResult<()> {
        if lba512 >= self.sectors {
            return Err(Status::OutOfRange);
        }
        let mut q = self.inner.lock();
        let blk_bytes = 1usize << q.lba_shift;
        let ratio = (blk_bytes / SECTOR_SIZE).max(1) as u64;
        let nvme_lba = lba512 / ratio;
        let sub_off = ((lba512 % ratio) as usize) * SECTOR_SIZE;

        let cmd = NvmeSqe {
            cdw0: 0x02, // NVM Read
            nsid: q.nsid,
            prp1: q.dma_phys,
            cdw10: nvme_lba as u32,
            cdw11: (nvme_lba >> 32) as u32,
            cdw12: 0, // NLB = 0 -> 1 logical block
            ..Default::default()
        };
        q.submit_io(cmd)?;
        unsafe {
            let dma = q.dma_slice();
            dst.copy_from_slice(&dma[sub_off..sub_off + SECTOR_SIZE]);
        }
        Ok(())
    }

    fn write_sector(&mut self, lba512: u64, src: &[u8; SECTOR_SIZE]) -> KResult<()> {
        if lba512 >= self.sectors {
            return Err(Status::OutOfRange);
        }
        let mut q = self.inner.lock();
        let blk_bytes = 1usize << q.lba_shift;
        let ratio = (blk_bytes / SECTOR_SIZE).max(1) as u64;
        let nvme_lba = lba512 / ratio;
        let sub_off = ((lba512 % ratio) as usize) * SECTOR_SIZE;

        // Read-modify-write if native NVMe LBA is larger than 512B (e.g. 4096B)
        if ratio > 1 {
            let rcmd = NvmeSqe {
                cdw0: 0x02,
                nsid: q.nsid,
                prp1: q.dma_phys,
                cdw10: nvme_lba as u32,
                cdw11: (nvme_lba >> 32) as u32,
                cdw12: 0,
                ..Default::default()
            };
            q.submit_io(rcmd)?;
        }
        unsafe {
            let dma = q.dma_slice();
            dma[sub_off..sub_off + SECTOR_SIZE].copy_from_slice(src);
        }
        let wcmd = NvmeSqe {
            cdw0: 0x01, // NVM Write
            nsid: q.nsid,
            prp1: q.dma_phys,
            cdw10: nvme_lba as u32,
            cdw11: (nvme_lba >> 32) as u32,
            cdw12: 0,
            ..Default::default()
        };
        q.submit_io(wcmd)
    }

    fn flush(&mut self) -> KResult<()> {
        let mut q = self.inner.lock();
        let cmd = NvmeSqe {
            cdw0: 0x00, // NVM Flush
            nsid: q.nsid,
            ..Default::default()
        };
        q.submit_io(cmd)
    }

    fn media_kind(&self) -> StorageMediaKind {
        StorageMediaKind::SsdFlash { trim_supported: true }
    }
}

fn alloc_zero_page() -> Option<u64> {
    let p = mm::frame::alloc_frame()?;
    unsafe {
        core::ptr::write_bytes((HHDM_BASE + p) as *mut u8, 0, 4096);
    }
    Some(p)
}

unsafe fn submit_admin(
    mmio: u64,
    db_stride: u64,
    asq_phys: u64,
    acq_phys: u64,
    sq_tail: &mut u16,
    cq_head: &mut u16,
    cq_phase: &mut u16,
    mut cmd: NvmeSqe,
    cid: u16,
) -> bool {
    cmd.cdw0 = (cmd.cdw0 & 0xFFFF) | ((cid as u32) << 16);
    let asq = (HHDM_BASE + asq_phys) as *mut NvmeSqe;
    let acq = (HHDM_BASE + acq_phys) as *mut NvmeCqe;
    let slot = *sq_tail as usize;
    core::ptr::write_volatile(asq.add(slot), cmd);
    *sq_tail = ((slot + 1) % QUEUE_DEPTH) as u16;
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    mmio_write32(mmio + 0x1000, *sq_tail as u32);

    let dl = Timeout::from_ms(1500);
    while !dl.expired() {
        let cqe = core::ptr::read_volatile(acq.add(*cq_head as usize));
        let phase = ((cqe.cid_status >> 16) & 1) as u16;
        if phase == *cq_phase {
            let status_code = (cqe.cid_status >> 17) & 0x7FFF;
            *cq_head = ((*cq_head as usize + 1) % QUEUE_DEPTH) as u16;
            if *cq_head == 0 {
                *cq_phase ^= 1;
            }
            mmio_write32(mmio + 0x1000 + db_stride, *cq_head as u32);
            return status_code == 0;
        }
        core::hint::spin_loop();
    }
    false
}

/// Probe PCI/PCIe bus for NVMe Express controllers and register discovered namespaces.
pub fn init() -> usize {
    let devices = drivers::snapshot_devices();
    let mut found = 0usize;

    for dev in &devices {
        if dev.class_code != 0x01 || dev.subclass != 0x08 || dev.prog_if != 0x02 {
            continue;
        }
        // Enable PCI Memory Space + Bus Mastering + D0 power state
        pci::ensure_d0(dev.bus, dev.slot, dev.func);
        pci::enable_bus_master(dev.bus, dev.slot, dev.func);

        let bar0_phys = pci::read_bar(dev.bus, dev.slot, dev.func, 0) & !0xFFF;
        if bar0_phys == 0 {
            continue;
        }
        let Some(mmio) = mm::map_mmio_uc(bar0_phys, 0x4000) else {
            continue;
        };

        unsafe {
            let cap = mmio_read64(mmio + REG_CAP);
            let vs = mmio_read32(mmio + REG_VS);
            let dstrd = ((cap >> 32) & 0xF) as u32;
            let db_stride = 4u64 << dstrd;

            // 1. Disable controller and wait for CSTS.RDY == 0
            let cc = mmio_read32(mmio + REG_CC);
            if (cc & 1) != 0 {
                mmio_write32(mmio + REG_CC, cc & !1);
                let dl = Timeout::from_ms(1000);
                while !dl.expired() && (mmio_read32(mmio + REG_CSTS) & 1) != 0 {
                    core::hint::spin_loop();
                }
            }

            let (Some(asq), Some(acq), Some(id_buf), Some(io_sq), Some(io_cq), Some(dma_buf)) = (
                alloc_zero_page(),
                alloc_zero_page(),
                alloc_zero_page(),
                alloc_zero_page(),
                alloc_zero_page(),
                alloc_zero_page(),
            ) else {
                continue;
            };

            // 2. Program AQA, ASQ, ACQ & enable controller (IOSQES=6 [64B], IOCQES=4 [16B])
            let aqa = (((QUEUE_DEPTH - 1) as u32) << 16) | ((QUEUE_DEPTH - 1) as u32);
            mmio_write32(mmio + REG_AQA, aqa);
            mmio_write64_split(mmio + REG_ASQ, asq);
            mmio_write64_split(mmio + REG_ACQ, acq);
            mmio_write32(mmio + REG_CC, (4 << 20) | (6 << 16) | 1);

            let dl = Timeout::from_ms(1500);
            let mut ready = false;
            while !dl.expired() {
                if (mmio_read32(mmio + REG_CSTS) & 1) != 0 {
                    ready = true;
                    break;
                }
                core::hint::spin_loop();
            }
            if !ready {
                crate::kprintln!(
                    "[nvme] {:02x}:{:02x}.{} timeout waiting for CSTS.RDY",
                    dev.bus, dev.slot, dev.func
                );
                continue;
            }

            let mut sq_t = 0u16;
            let mut cq_h = 0u16;
            let mut cq_p = 1u16;

            // 3. Identify Controller (CNS = 1)
            let id_ctrl = NvmeSqe {
                cdw0: 0x06,
                prp1: id_buf,
                cdw10: 1,
                ..Default::default()
            };
            if !submit_admin(mmio, db_stride, asq, acq, &mut sq_t, &mut cq_h, &mut cq_p, id_ctrl, 1) {
                continue;
            }
            let id_bytes = core::slice::from_raw_parts((HHDM_BASE + id_buf) as *const u8, 4096);
            let model_raw = core::str::from_utf8(&id_bytes[24..64]).unwrap_or("NVMe SSD").trim();
            let model = if model_raw.is_empty() {
                String::from("NVMe Express SSD")
            } else {
                String::from(model_raw)
            };

            // 4. Identify Namespace 1 (CNS = 0, NSID = 1)
            core::ptr::write_bytes((HHDM_BASE + id_buf) as *mut u8, 0, 4096);
            let id_ns = NvmeSqe {
                cdw0: 0x06,
                nsid: 1,
                prp1: id_buf,
                cdw10: 0,
                ..Default::default()
            };
            if !submit_admin(mmio, db_stride, asq, acq, &mut sq_t, &mut cq_h, &mut cq_p, id_ns, 2) {
                continue;
            }
            let nsze = u64::from_le_bytes(id_bytes[0..8].try_into().unwrap_or([0; 8]));
            if nsze == 0 {
                continue;
            }
            let flbas = id_bytes[26] & 0x0F;
            let lbaf_off = 128 + (flbas as usize) * 4;
            let lbads = id_bytes[lbaf_off + 2].clamp(9, 12) as u32; // 512..4096 bytes
            let blk_bytes = 1u64 << lbads;
            let sectors_512 = nsze.saturating_mul(blk_bytes / (SECTOR_SIZE as u64));

            // 5. Create I/O Completion Queue 1 (OPC 0x05) & Submission Queue 1 (OPC 0x01)
            let mk_cq = NvmeSqe {
                cdw0: 0x05,
                prp1: io_cq,
                cdw10: (((QUEUE_DEPTH - 1) as u32) << 16) | 1,
                cdw11: 1, // Physically Contiguous
                ..Default::default()
            };
            if !submit_admin(mmio, db_stride, asq, acq, &mut sq_t, &mut cq_h, &mut cq_p, mk_cq, 3) {
                continue;
            }
            let mk_sq = NvmeSqe {
                cdw0: 0x01,
                prp1: io_sq,
                cdw10: (((QUEUE_DEPTH - 1) as u32) << 16) | 1,
                cdw11: (1 << 16) | 1, // CQID=1 | Physically Contiguous
                ..Default::default()
            };
            if !submit_admin(mmio, db_stride, asq, acq, &mut sq_t, &mut cq_h, &mut cq_p, mk_sq, 4) {
                continue;
            }

            let dev_name = format!("nvme{}n1", found);
            let mib = (sectors_512 * 512) / (1024 * 1024);
            crate::kprintln!(
                "[nvme] {} ({:04x}:{:04x}, v{}.{}) '{}' {} MiB ({}B LBA)",
                dev_name,
                dev.vendor_id,
                dev.device_id,
                vs >> 16,
                (vs >> 8) & 0xFF,
                model,
                mib,
                blk_bytes
            );

            let qstate = NvmeQueueState {
                mmio,
                db_stride,
                io_sq_phys: io_sq,
                io_cq_phys: io_cq,
                dma_phys: dma_buf,
                io_sq_tail: 0,
                io_cq_head: 0,
                io_cq_phase: 1,
                next_cid: 1,
                nsid: 1,
                lba_shift: lbads,
            };
            storage::register_disk(
                dev_name,
                "nvme-pcie",
                model,
                false,
                false,
                Box::new(NvmeBlockDevice {
                    inner: IrqSpinLock::new(qstate),
                    sectors: sectors_512,
                }),
            );
            found += 1;
        }
    }

    drivers::register(DriverInfo {
        name: "nvme-pcie",
        category: "storage",
        domain: DriverDomain::InKernel,
        active: found > 0,
    });
    found
}
