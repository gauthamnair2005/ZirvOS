//! VirtIO-GPU 1.0 Modern PCI Hardware 2D DMA & VirGL 3D Accelerator Driver (`#![no_std]`).
//!
//! Supports:
//! - QEMU `virtio-vga`, `virtio-gpu-pci` (Hardware 2D DMA dirty-rect transfer & scanout flush)
//! - QEMU `virtio-vga-gl`, `virtio-gpu-gl-pci` (`VIRTIO_GPU_F_VIRGL`: Host iGPU/dGPU 3D command submission!)
//!
//! Zero heap allocations on the hot present/submit path; uses pre-allocated DMA rings & staging pages.

use crate::drivers::{self, pci, DriverDomain, DriverInfo};
use crate::mm::{self, frame, phys_to_virt};
use crate::sync::IrqSpinLock;
use core::sync::atomic::{fence, Ordering};
use zirvos_abi::status::{KResult, Status};

const VIRTIO_VENDOR: u16 = 0x1AF4;
const VIRTIO_DEV_GPU: u16 = 0x1050;

const VIRTIO_PCI_CAP_COMMON_CFG: u8 = 1;
const VIRTIO_PCI_CAP_NOTIFY_CFG: u8 = 2;

const VIRTIO_STATUS_ACKNOWLEDGE: u8 = 1;
const VIRTIO_STATUS_DRIVER: u8 = 2;
const VIRTIO_STATUS_DRIVER_OK: u8 = 4;
const VIRTIO_STATUS_FEATURES_OK: u8 = 8;

const VIRTIO_GPU_F_VIRGL: u32 = 1 << 0;

// VirtIO-GPU 2D & 3D Control Queue Commands (VirtIO Spec §5.7.6)
const VIRTIO_GPU_CMD_GET_DISPLAY_INFO: u32 = 0x0100;
const VIRTIO_GPU_CMD_RESOURCE_CREATE_2D: u32 = 0x0101;
const VIRTIO_GPU_CMD_SET_SCANOUT: u32 = 0x0103;
const VIRTIO_GPU_CMD_RESOURCE_FLUSH: u32 = 0x0104;
const VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D: u32 = 0x0105;
const VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING: u32 = 0x0106;
const VIRTIO_GPU_CMD_CTX_CREATE: u32 = 0x0200;
const VIRTIO_GPU_CMD_SUBMIT_3D: u32 = 0x0207;

const VIRTIO_GPU_RESP_OK_NODATA: u32 = 0x1100;
const VIRTIO_GPU_RESP_OK_DISPLAY_INFO: u32 = 0x1101;
const VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM: u32 = 2;

const VIRTQ_DESC_F_NEXT: u16 = 1;
const VIRTQ_DESC_F_WRITE: u16 = 2;
const QUEUE_LEN: usize = 64;
const SCANOUT_RES_ID: u32 = 1;
const VIRGL_CTX_ID: u32 = 1;
const CMD_STAGE_BYTES: usize = 16 * 1024; // 16 KiB DMA staging buffer for VirGL 3D command packets

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct VirtqDesc {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

#[repr(C, align(2))]
struct VirtqAvail {
    flags: u16,
    idx: u16,
    ring: [u16; QUEUE_LEN],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VirtqUsedElem {
    id: u32,
    len: u32,
}

#[repr(C, align(4))]
struct VirtqUsed {
    flags: u16,
    idx: u16,
    ring: [VirtqUsedElem; QUEUE_LEN],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CtrlHdr {
    ty: u32,
    flags: u32,
    fence_id: u64,
    ctx_id: u32,
    ring_idx: u8,
    padding: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GpuRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct DisplayOne {
    r: GpuRect,
    enabled: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RespDisplayInfo {
    hdr: CtrlHdr,
    pmodes: [DisplayOne; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ResourceCreate2D {
    hdr: CtrlHdr,
    resource_id: u32,
    format: u32,
    width: u32,
    height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MemEntry {
    addr: u64,
    length: u32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AttachBackingOne {
    hdr: CtrlHdr,
    resource_id: u32,
    nr_entries: u32,
    entry: MemEntry,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SetScanout {
    hdr: CtrlHdr,
    r: GpuRect,
    scanout_id: u32,
    resource_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TransferToHost2D {
    hdr: CtrlHdr,
    r: GpuRect,
    offset: u64,
    resource_id: u32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ResourceFlush {
    hdr: CtrlHdr,
    r: GpuRect,
    resource_id: u32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CtxCreate {
    hdr: CtrlHdr,
    nlen: u32,
    context_init: u32,
    debug_name: [u8; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CmdSubmit3D {
    hdr: CtrlHdr,
    size: u32,
    padding: u32,
}

pub struct VirtioGpuCaps {
    pub active: bool,
    pub virgl_3d: bool,
    pub scanout_bound: bool,
    pub width: u32,
    pub height: u32,
    pub fb_virt: *mut u32,
    pub submitted_3d: u64,
    pub last_fence: u64,
}

struct VirtioGpuDev {
    active: bool,
    virgl_3d: bool,
    scanout_bound: bool,
    q_size: u16,
    desc_virt: u64,
    avail_virt: u64,
    used_virt: u64,
    notify_addr: u64,
    req_phys: u64,
    req_virt: u64,
    resp_phys: u64,
    resp_virt: u64,
    avail_idx: u16,
    last_used_idx: u16,
    width: u32,
    height: u32,
    fb_phys: u64,
    fb_virt: *mut u32,
    fb_bytes: usize,
    next_fence: u64,
    submitted_3d: u64,
}

unsafe impl Send for VirtioGpuDev {}

impl VirtioGpuDev {
    const fn empty() -> Self {
        Self {
            active: false,
            virgl_3d: false,
            scanout_bound: false,
            q_size: 0,
            desc_virt: 0,
            avail_virt: 0,
            used_virt: 0,
            notify_addr: 0,
            req_phys: 0,
            req_virt: 0,
            resp_phys: 0,
            resp_virt: 0,
            avail_idx: 0,
            last_used_idx: 0,
            width: 0,
            height: 0,
            fb_phys: 0,
            fb_virt: core::ptr::null_mut(),
            fb_bytes: 0,
            next_fence: 1,
            submitted_3d: 0,
        }
    }

    fn exec_raw(&mut self, req_len: usize, resp_len: usize) -> Option<u32> {
        if !self.active || self.q_size < 2 || req_len > CMD_STAGE_BYTES || resp_len > 4096 {
            return None;
        }
        unsafe {
            let desc = self.desc_virt as *mut VirtqDesc;
            let avail = &mut *(self.avail_virt as *mut VirtqAvail);
            let used = &*(self.used_virt as *const VirtqUsed);

            core::ptr::write_volatile(
                desc.add(0),
                VirtqDesc {
                    addr: self.req_phys,
                    len: req_len as u32,
                    flags: VIRTQ_DESC_F_NEXT,
                    next: 1,
                },
            );
            core::ptr::write_volatile(
                desc.add(1),
                VirtqDesc {
                    addr: self.resp_phys,
                    len: resp_len as u32,
                    flags: VIRTQ_DESC_F_WRITE,
                    next: 0,
                },
            );

            let slot = (self.avail_idx % self.q_size) as usize;
            core::ptr::write_volatile(&mut avail.ring[slot], 0);
            fence(Ordering::Release);
            self.avail_idx = self.avail_idx.wrapping_add(1);
            core::ptr::write_volatile(&mut avail.idx, self.avail_idx);
            fence(Ordering::SeqCst);
            core::ptr::write_volatile(self.notify_addr as *mut u16, 0);

            for _ in 0..2_000_000u32 {
                fence(Ordering::Acquire);
                if core::ptr::read_volatile(&used.idx) != self.last_used_idx {
                    self.last_used_idx = self.last_used_idx.wrapping_add(1);
                    let hdr = core::ptr::read_volatile(self.resp_virt as *const CtrlHdr);
                    return Some(hdr.ty);
                }
                core::hint::spin_loop();
            }
        }
        None
    }

    fn exec_cmd<Req: Copy>(&mut self, req: &Req, resp_len: usize) -> Option<u32> {
        let req_len = core::mem::size_of::<Req>();
        if req_len > CMD_STAGE_BYTES {
            return None;
        }
        unsafe {
            core::ptr::write_volatile(self.req_virt as *mut Req, *req);
            core::ptr::write_bytes(self.resp_virt as *mut u8, 0, resp_len.min(4096));
        }
        self.exec_raw(req_len, resp_len)
    }

    fn bind_scanout(&mut self, width: u32, height: u32) -> bool {
        let fb_bytes = (width as usize).saturating_mul(height as usize).saturating_mul(4);
        if fb_bytes == 0 || fb_bytes > 32 * 1024 * 1024 {
            return false;
        }
        let pages = (fb_bytes + 4095) / 4096;
        let Some(fb_phys) = frame::alloc_contiguous(pages) else {
            return false;
        };
        let fb_virt = phys_to_virt(fb_phys) as *mut u32;
        unsafe {
            core::ptr::write_bytes(fb_virt as *mut u8, 0, pages * 4096);
        }

        let create = ResourceCreate2D {
            hdr: CtrlHdr {
                ty: VIRTIO_GPU_CMD_RESOURCE_CREATE_2D,
                ..CtrlHdr::default()
            },
            resource_id: SCANOUT_RES_ID,
            format: VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM,
            width,
            height,
        };
        if self.exec_cmd(&create, core::mem::size_of::<CtrlHdr>()) != Some(VIRTIO_GPU_RESP_OK_NODATA)
        {
            return false;
        }

        let attach = AttachBackingOne {
            hdr: CtrlHdr {
                ty: VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING,
                ..CtrlHdr::default()
            },
            resource_id: SCANOUT_RES_ID,
            nr_entries: 1,
            entry: MemEntry {
                addr: fb_phys,
                length: fb_bytes as u32,
                padding: 0,
            },
        };
        if self.exec_cmd(&attach, core::mem::size_of::<CtrlHdr>()) != Some(VIRTIO_GPU_RESP_OK_NODATA)
        {
            return false;
        }

        let scanout = SetScanout {
            hdr: CtrlHdr {
                ty: VIRTIO_GPU_CMD_SET_SCANOUT,
                ..CtrlHdr::default()
            },
            r: GpuRect {
                x: 0,
                y: 0,
                width,
                height,
            },
            scanout_id: 0,
            resource_id: SCANOUT_RES_ID,
        };
        if self.exec_cmd(&scanout, core::mem::size_of::<CtrlHdr>())
            != Some(VIRTIO_GPU_RESP_OK_NODATA)
        {
            return false;
        }

        self.width = width;
        self.height = height;
        self.fb_phys = fb_phys;
        self.fb_virt = fb_virt;
        self.fb_bytes = fb_bytes;
        self.scanout_bound = true;
        true
    }

    fn flush_rect(&mut self, x: u32, y: u32, w: u32, h: u32) -> bool {
        if !self.active || !self.scanout_bound || w == 0 || h == 0 {
            return false;
        }
        let x0 = x.min(self.width);
        let y0 = y.min(self.height);
        let cw = w.min(self.width.saturating_sub(x0));
        let ch = h.min(self.height.saturating_sub(y0));
        if cw == 0 || ch == 0 {
            return false;
        }
        let rect = GpuRect {
            x: x0,
            y: y0,
            width: cw,
            height: ch,
        };
        let byte_off = ((y0 as u64) * (self.width as u64) + (x0 as u64)) * 4;
        let xfer = TransferToHost2D {
            hdr: CtrlHdr {
                ty: VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D,
                ..CtrlHdr::default()
            },
            r: rect,
            offset: byte_off,
            resource_id: SCANOUT_RES_ID,
            padding: 0,
        };
        let _ = self.exec_cmd(&xfer, core::mem::size_of::<CtrlHdr>());
        let flush = ResourceFlush {
            hdr: CtrlHdr {
                ty: VIRTIO_GPU_CMD_RESOURCE_FLUSH,
                ..CtrlHdr::default()
            },
            r: rect,
            resource_id: SCANOUT_RES_ID,
            padding: 0,
        };
        self.exec_cmd(&flush, core::mem::size_of::<CtrlHdr>()) == Some(VIRTIO_GPU_RESP_OK_NODATA)
    }

    fn create_virgl_ctx(&mut self) -> bool {
        let mut debug_name = [0u8; 64];
        let tag = b"zirv3d-v2-virgl";
        debug_name[..tag.len()].copy_from_slice(tag);
        let cmd = CtxCreate {
            hdr: CtrlHdr {
                ty: VIRTIO_GPU_CMD_CTX_CREATE,
                ctx_id: VIRGL_CTX_ID,
                ..CtrlHdr::default()
            },
            nlen: tag.len() as u32,
            context_init: 0,
            debug_name,
        };
        self.exec_cmd(&cmd, core::mem::size_of::<CtrlHdr>()) == Some(VIRTIO_GPU_RESP_OK_NODATA)
    }

    fn submit_3d(&mut self, payload: &[u8]) -> KResult<u64> {
        if !self.active || !self.virgl_3d {
            return Err(Status::NotSupported);
        }
        let hdr_sz = core::mem::size_of::<CmdSubmit3D>();
        if payload.is_empty() || payload.len() + hdr_sz > CMD_STAGE_BYTES || (payload.len() & 3) != 0
        {
            return Err(Status::InvalidArg);
        }
        let fence_id = self.next_fence;
        self.next_fence = self.next_fence.wrapping_add(1).max(1);
        let cmd = CmdSubmit3D {
            hdr: CtrlHdr {
                ty: VIRTIO_GPU_CMD_SUBMIT_3D,
                flags: 1, // VIRTIO_GPU_FLAG_FENCE
                fence_id,
                ctx_id: VIRGL_CTX_ID,
                ring_idx: 0,
                padding: [0; 3],
            },
            size: payload.len() as u32,
            padding: 0,
        };
        unsafe {
            core::ptr::write_volatile(self.req_virt as *mut CmdSubmit3D, cmd);
            core::ptr::copy_nonoverlapping(
                payload.as_ptr(),
                (self.req_virt as *mut u8).add(hdr_sz),
                payload.len(),
            );
            core::ptr::write_bytes(self.resp_virt as *mut u8, 0, core::mem::size_of::<CtrlHdr>());
        }
        if self.exec_raw(hdr_sz + payload.len(), core::mem::size_of::<CtrlHdr>())
            == Some(VIRTIO_GPU_RESP_OK_NODATA)
        {
            self.submitted_3d = self.submitted_3d.wrapping_add(1);
            Ok(fence_id)
        } else {
            Err(Status::Internal)
        }
    }
}

static VIRTIO_GPU: IrqSpinLock<VirtioGpuDev> = IrqSpinLock::new(VirtioGpuDev::empty());

/// Probe PCI for VirtIO-GPU (`1AF4:1050`), negotiate `VIRTIO_GPU_F_VIRGL` if present,
/// and bring up DMA 2D scanout + VirGL 3D hardware context.
pub fn init(fallback_w: u32, fallback_h: u32) -> VirtioGpuCaps {
    let devices = drivers::snapshot_devices();
    let Some(dev) = devices
        .iter()
        .find(|d| d.vendor_id == VIRTIO_VENDOR && d.device_id == VIRTIO_DEV_GPU)
    else {
        return caps();
    };

    pci::enable_bus_master(dev.bus, dev.slot, dev.func);
    let status = (pci::pci_read32(dev.bus, dev.slot, dev.func, 0x04) >> 16) as u16;
    if (status & 0x10) == 0 {
        return caps();
    }

    let mut cap_ptr = (pci::pci_read32(dev.bus, dev.slot, dev.func, 0x34) & 0xFC) as u8;
    let mut common_phys = 0u64;
    let mut notify_phys = 0u64;
    let mut notify_mult = 0u32;

    let mut guard = 0;
    while cap_ptr != 0 && guard < 64 {
        guard += 1;
        let dw0 = pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr);
        let cap_id = (dw0 & 0xFF) as u8;
        let cap_next = ((dw0 >> 8) & 0xFC) as u8;
        let cfg_type = ((dw0 >> 24) & 0xFF) as u8;

        if cap_id == 0x09 {
            let bar = (pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr + 4) & 0xFF) as u8;
            let offset = pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr + 8) as u64;
            let bar_base = pci::read_bar(dev.bus, dev.slot, dev.func, bar);
            if bar_base != 0 {
                if cfg_type == VIRTIO_PCI_CAP_COMMON_CFG {
                    common_phys = bar_base + offset;
                } else if cfg_type == VIRTIO_PCI_CAP_NOTIFY_CFG {
                    notify_phys = bar_base + offset;
                    notify_mult = pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr + 16);
                }
            }
        }
        cap_ptr = cap_next;
    }

    if common_phys == 0 || notify_phys == 0 {
        return caps();
    }
    mm::ensure_mmio_mapped(common_phys, 4096);
    mm::ensure_mmio_mapped(notify_phys, 4096);
    let common = phys_to_virt(common_phys) as usize;

    let Some(desc_phys) = frame::alloc_zeroed_frame_below_4g() else { return caps() };
    let Some(avail_phys) = frame::alloc_zeroed_frame_below_4g() else { return caps() };
    let Some(used_phys) = frame::alloc_zeroed_frame_below_4g() else { return caps() };
    let Some(req_phys) = frame::alloc_contiguous(CMD_STAGE_BYTES / 4096) else { return caps() };
    let Some(resp_phys) = frame::alloc_zeroed_frame_below_4g() else { return caps() };

    let virgl_ok: bool;
    let notify_addr: u64;
    let q_size: u16;

    unsafe {
        let status_ptr = (common + 0x14) as *mut u8;
        core::ptr::write_volatile(status_ptr, 0);
        fence(Ordering::SeqCst);
        core::ptr::write_volatile(status_ptr, VIRTIO_STATUS_ACKNOWLEDGE | VIRTIO_STATUS_DRIVER);

        // Read device features bank 0 & check VIRTIO_GPU_F_VIRGL (3D hardware offload!)
        core::ptr::write_volatile((common + 0x00) as *mut u32, 0);
        let feat0 = core::ptr::read_volatile((common + 0x04) as *const u32);
        let drv_feat0 = feat0 & VIRTIO_GPU_F_VIRGL;
        virgl_ok = drv_feat0 != 0;

        // Write driver features bank 0 + bank 1 (VIRTIO_F_VERSION_1)
        core::ptr::write_volatile((common + 0x08) as *mut u32, 0);
        core::ptr::write_volatile((common + 0x0C) as *mut u32, drv_feat0);
        core::ptr::write_volatile((common + 0x08) as *mut u32, 1);
        core::ptr::write_volatile((common + 0x0C) as *mut u32, 1);

        core::ptr::write_volatile(
            status_ptr,
            VIRTIO_STATUS_ACKNOWLEDGE | VIRTIO_STATUS_DRIVER | VIRTIO_STATUS_FEATURES_OK,
        );
        if (core::ptr::read_volatile(status_ptr) & VIRTIO_STATUS_FEATURES_OK) == 0 {
            return caps();
        }

        // Configure Queue 0 (controlq)
        core::ptr::write_volatile((common + 0x16) as *mut u16, 0);
        let max_q = core::ptr::read_volatile((common + 0x18) as *const u16);
        if max_q < 2 {
            return caps();
        }
        q_size = max_q.min(QUEUE_LEN as u16);
        core::ptr::write_volatile((common + 0x18) as *mut u16, q_size);
        core::ptr::write_volatile((common + 0x20) as *mut u32, desc_phys as u32);
        core::ptr::write_volatile((common + 0x24) as *mut u32, (desc_phys >> 32) as u32);
        core::ptr::write_volatile((common + 0x28) as *mut u32, avail_phys as u32);
        core::ptr::write_volatile((common + 0x2C) as *mut u32, (avail_phys >> 32) as u32);
        core::ptr::write_volatile((common + 0x30) as *mut u32, used_phys as u32);
        core::ptr::write_volatile((common + 0x34) as *mut u32, (used_phys >> 32) as u32);

        let notify_off = core::ptr::read_volatile((common + 0x1E) as *const u16) as u64;
        notify_addr = phys_to_virt(notify_phys + notify_off * (notify_mult as u64));

        core::ptr::write_volatile((common + 0x1C) as *mut u16, 1);
        fence(Ordering::SeqCst);
        core::ptr::write_volatile(
            status_ptr,
            VIRTIO_STATUS_ACKNOWLEDGE
                | VIRTIO_STATUS_DRIVER
                | VIRTIO_STATUS_FEATURES_OK
                | VIRTIO_STATUS_DRIVER_OK,
        );
        fence(Ordering::SeqCst);
    }

    let mut gpu = VIRTIO_GPU.lock();
    gpu.active = true;
    gpu.virgl_3d = virgl_ok;
    gpu.q_size = q_size;
    gpu.desc_virt = phys_to_virt(desc_phys);
    gpu.avail_virt = phys_to_virt(avail_phys);
    gpu.used_virt = phys_to_virt(used_phys);
    gpu.notify_addr = notify_addr;
    gpu.req_phys = req_phys;
    gpu.req_virt = phys_to_virt(req_phys);
    gpu.resp_phys = resp_phys;
    gpu.resp_virt = phys_to_virt(resp_phys);

    // Query host display scanout dimensions
    let mut disp_w = fallback_w.max(1024);
    let mut disp_h = fallback_h.max(768);
    let q_disp = CtrlHdr {
        ty: VIRTIO_GPU_CMD_GET_DISPLAY_INFO,
        ..CtrlHdr::default()
    };
    if gpu.exec_cmd(&q_disp, core::mem::size_of::<RespDisplayInfo>())
        == Some(VIRTIO_GPU_RESP_OK_DISPLAY_INFO)
    {
        let resp = unsafe { core::ptr::read_volatile(gpu.resp_virt as *const RespDisplayInfo) };
        if resp.pmodes[0].enabled != 0 && resp.pmodes[0].r.width >= 640 && resp.pmodes[0].r.height >= 480 {
            disp_w = resp.pmodes[0].r.width;
            disp_h = resp.pmodes[0].r.height;
        }
    }

    // Bind VirtIO 2D DMA scanout so dirty-rect presents transfer directly via VirtIO controlq!
    // Use GOP dimensions when already configured so framebuffer stride matches seamlessly.
    let target_w = if fallback_w > 0 { fallback_w } else { disp_w };
    let target_h = if fallback_h > 0 { fallback_h } else { disp_h };
    let _ = gpu.bind_scanout(target_w, target_h);

    if gpu.virgl_3d {
        if !gpu.create_virgl_ctx() {
            gpu.virgl_3d = false;
        }
    }

    let drv_name = if gpu.virgl_3d {
        "virtio-virgl-3d"
    } else {
        "virtio-gpu-2d"
    };
    drop(gpu);

    drivers::register(DriverInfo {
        name: drv_name,
        category: "gpu-accel",
        domain: DriverDomain::InKernel,
        active: true,
    });

    caps()
}

pub fn caps() -> VirtioGpuCaps {
    let g = VIRTIO_GPU.lock();
    VirtioGpuCaps {
        active: g.active,
        virgl_3d: g.virgl_3d,
        scanout_bound: g.scanout_bound,
        width: g.width,
        height: g.height,
        fb_virt: g.fb_virt,
        submitted_3d: g.submitted_3d,
        last_fence: g.next_fence.saturating_sub(1),
    }
}

/// Flush a dirty rectangle from the VirtIO-GPU scanout DMA backing buffer to the host display.
pub fn flush_rect(x: u32, y: u32, w: u32, h: u32) -> bool {
    let mut g = VIRTIO_GPU.lock();
    if !g.active || !g.scanout_bound {
        return false;
    }
    g.flush_rect(x, y, w, h)
}

/// Submit a hardware VirGL 3D Gallium command packet directly to the host GPU.
pub fn submit_3d(payload: &[u8]) -> KResult<u64> {
    VIRTIO_GPU.lock().submit_3d(payload)
}
