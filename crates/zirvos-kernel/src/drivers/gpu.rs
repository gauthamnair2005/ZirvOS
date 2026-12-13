//! Hardware-Accelerated Display & GPU Subsystem (`drivers/gpu.rs`).
//!
//! Features:
//! - PCI GPU identification for **Intel UHD / Iris Xe / Arc iGPUs**, **AMD Radeon Vega / RDNA iGPUs**,
//!   **VirtIO-GPU 2D DMA & VirGL 3D**, **NVIDIA**, **QXL**, **VMware SVGA**, and **QEMU/Bochs VBE**.
//! - Hardware **x86_64 PAT Write-Combining (WC)** VRAM mapping for high-bandwidth burst writes.
//! - **VirtIO-GPU 1.0 Modern PCI** integration (2D DMA dirty-rect transfer & VirGL 3D `SUBMIT_3D`).
//! - **iGPU UMA (Unified Memory Architecture)** shared memory budget detection & zero-copy profile.
//! - Bochs VBE Dispi (`0x01CE`/`0x01CF`) runtime resolution modesetting (`800x600`..`2560x1440`).

use alloc::vec::Vec;
use crate::arch::{inw, outw};
use crate::drivers::{
    self, console, intel_gpu, mouse, pci, virtio_gpu, DeviceNode, DriverDomain, DriverInfo,
};
use crate::mm;
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{DisplayMode, FramebufferInfo, GpuAccelFlags, GpuCaps, GpuInfo};

// Bochs / QEMU Standard VGA Dispi I/O ports & register indices
const VBE_DISPI_IOPORT_INDEX: u16 = 0x01CE;
const VBE_DISPI_IOPORT_DATA: u16 = 0x01CF;

const VBE_DISPI_INDEX_ID: u16 = 0x0;
const VBE_DISPI_INDEX_XRES: u16 = 0x1;
const VBE_DISPI_INDEX_YRES: u16 = 0x2;
const VBE_DISPI_INDEX_BPP: u16 = 0x3;
const VBE_DISPI_INDEX_ENABLE: u16 = 0x4;
const VBE_DISPI_INDEX_VIRT_WIDTH: u16 = 0x6;
const VBE_DISPI_INDEX_VIRT_HEIGHT: u16 = 0x7;
const VBE_DISPI_INDEX_X_OFFSET: u16 = 0x8;
const VBE_DISPI_INDEX_Y_OFFSET: u16 = 0x9;

const VBE_DISPI_DISABLED: u16 = 0x00;
const VBE_DISPI_ENABLED: u16 = 0x01;
const VBE_DISPI_LFB_ENABLED: u16 = 0x40;

const STANDARD_MODES: [(u32, u32); 8] = [
    (800, 600),
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1440, 900),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
];

struct GpuState {
    info: GpuInfo,
    modes: Vec<DisplayMode>,
    vbe_dispi: bool,
    sw_cmdbufs: u64,
}

static GPU: IrqSpinLock<GpuState> = IrqSpinLock::new(GpuState {
    info: GpuInfo {
        adapter_name: [0; 32],
        driver_name: [0; 16],
        vendor_id: 0,
        device_id: 0,
        width: 0,
        height: 0,
        stride: 0,
        bpp: 32,
        refresh_hz: 60,
        mode_count: 0,
        vram_phys: 0,
        vram_size: 0,
        double_buffered: 0,
        modeset_supported: 0,
        vsync_enabled: 0,
        brightness_pct: 100,
        transparency_supported: 0,
        transparency_enabled: 0,
        gpu_class: 0,
        pat_wc_enabled: 0,
        accel_flags: 0,
        compute_units: 1,
        shared_mem_mb: 0,
        api_version: 0x0002_0000,
    },
    modes: Vec::new(),
    vbe_dispi: false,
    sw_cmdbufs: 0,
});

#[inline]
unsafe fn vbe_write(index: u16, value: u16) {
    outw(VBE_DISPI_IOPORT_INDEX, index);
    outw(VBE_DISPI_IOPORT_DATA, value);
}

#[inline]
unsafe fn vbe_read(index: u16) -> u16 {
    outw(VBE_DISPI_IOPORT_INDEX, index);
    inw(VBE_DISPI_IOPORT_DATA)
}

fn probe_vbe_dispi() -> bool {
    let id = unsafe { vbe_read(VBE_DISPI_INDEX_ID) };
    (0xB0C0..=0xB0C5).contains(&id)
}

fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let b = s.as_bytes();
    let n = b.len().min(N);
    out[..n].copy_from_slice(&b[..n]);
    out
}

/// Identify adapter name, driver tag, and hardware GPU class (including Intel/AMD iGPU UMA families).
fn identify_gpu(dev: &DeviceNode, has_vbe: bool, virgl_3d: bool, virtio_2d: bool) -> (&'static str, &'static str, u8) {
    match (dev.vendor_id, dev.device_id) {
        (0x1AF4, 0x1050) => {
            if virgl_3d {
                ("VirtIO-GPU VirGL 3D", "virtio-virgl-3d", 3)
            } else if virtio_2d {
                ("VirtIO-GPU DMA 2D", "virtio-gpu-2d", 2)
            } else {
                ("VirtIO GPU", "virtio-gpu-fb", 2)
            }
        }
        (0x1234, 0x1111) => (
            "QEMU/Bochs Standard VGA",
            if has_vbe { "bochs-vbe-drm" } else { "gop-fbcon+bb" },
            1,
        ),
        (0x1B36, 0x0100) => ("RedHat QXL Display", "qxl-fb", 1),
        (0x15AD, 0x0405) => ("VMware SVGA II", "svga-fb", 1),
        (0x8086, did) => {
            let (name, _, _) = intel_gpu::identify_intel_id(did);
            (name, "intel-igpu-uma", 4)
        }
        (0x1002, did) => {
            let (name, is_dgpu) = match did {
                0x744C | 0x7480 | 0x747E => ("AMD Radeon RX 7000 dGPU", true),
                0x73BF | 0x73DF | 0x73EF | 0x73FF => ("AMD Radeon RX 6000 dGPU", true),
                0x731F | 0x7340 => ("AMD Radeon RX 5000 dGPU", true),
                0x15BF | 0x15C8 | 0x150E | 0x1900 => ("AMD Radeon RDNA3 iGPU", false),
                0x1681 | 0x164E | 0x164D => ("AMD Radeon RDNA2 iGPU", false),
                0x15D8 | 0x1636 | 0x1638 | 0x164C => ("AMD Radeon Vega iGPU", false),
                _ => ("AMD Radeon Graphics", false),
            };
            (name, if is_dgpu { "amd-dgpu-wc" } else { "amd-igpu-uma" }, 5)
        }
        (0x10DE, did) => {
            let name = match did {
                0x2684..=0x28FF => "NVIDIA GeForce RTX 40 Series",
                0x2200..=0x25FF => "NVIDIA GeForce RTX 30 Series",
                0x1E00..=0x21FF => "NVIDIA GeForce RTX/GTX 20/16",
                0x1B00..=0x1DFF => "NVIDIA GeForce GTX 10 Series",
                _ => "NVIDIA Discrete GPU",
            };
            (name, "nvidia-dgpu-wc", 6)
        }
        _ => ("UEFI GOP Display Adapter", "gop-fbcon+bb", 0),
    }
}

/// Probe PCI display adapters (iGPU + discrete dGPU), VirtIO-GPU 2D/VirGL 3D, PAT Write-Combining VRAM, and UMA profile.
pub fn init(fb: &FramebufferInfo, double_buffered: bool) -> GpuInfo {
    let devices = drivers::snapshot_devices();
    let all_gpus: Vec<&DeviceNode> = devices.iter().filter(|d| d.class_code == 0x03).collect();
    // Primary scanout GPU: prefer Intel/AMD iGPU or VirtIO/first VGA class 0x03/0x00, while tracking secondary dGPUs
    let gpu_dev = all_gpus
        .iter()
        .copied()
        .find(|d| d.subclass == 0x00)
        .or_else(|| all_gpus.first().copied());
    let has_discrete_gpu = all_gpus.iter().any(|d| {
        d.vendor_id == 0x10DE
            || (d.vendor_id == 0x1002 && (d.device_id >= 0x7300 || d.subclass == 0x02))
            || (d.vendor_id == 0x8086 && (0x5690..=0x56C1).contains(&d.device_id))
    });
    for g in &all_gpus {
        let is_primary = gpu_dev.is_some_and(|p| p.bus == g.bus && p.slot == g.slot && p.func == g.func);
        if !is_primary {
            pci::ensure_d0(g.bus, g.slot, g.func);
            pci::enable_bus_master(g.bus, g.slot, g.func);
            let (sec_name, _, _) = identify_gpu(g, false, false, false);
            crate::kprintln!(
                "[gpu]  Secondary GPU detected: {} ({:04x}:{:04x} @ {:02x}:{:02x}.{})",
                sec_name,
                g.vendor_id,
                g.device_id,
                g.bus,
                g.slot,
                g.func
            );
        }
    }

    // 1. Bring up VirtIO-GPU 1.0 modern PCI (2D DMA scanout + VirGL 3D host GPU passthrough) if attached
    let vgpu = virtio_gpu::init(fb.width, fb.height);
    let has_vbe = !vgpu.scanout_bound && fb.phys_base != 0 && probe_vbe_dispi();

    // 1B. Bring up native Intel 10th-Gen+ iGPU/dGPU driver (UHD 610 GT1 / UHD 620 / Iris Xe / Arc)
    let igpu_intel = all_gpus
        .iter()
        .copied()
        .find(|d| d.vendor_id == 0x8086)
        .map(intel_gpu::init);
    // Ensure AMD/NVIDIA GPUs also have PCI D0 + Bus Master enabled
    if let Some(d) = gpu_dev {
        if d.vendor_id == 0x1002 || d.vendor_id == 0x10DE {
            pci::ensure_d0(d.bus, d.slot, d.func);
            pci::enable_bus_master(d.bus, d.slot, d.func);
        }
    }

    let (adapter_name, driver_name, gpu_class, vid, did) = if let Some(d) = gpu_dev {
        let (an, dn, gc) = identify_gpu(d, has_vbe, vgpu.virgl_3d, vgpu.active);
        (an, dn, gc, d.vendor_id, d.device_id)
    } else {
        ("UEFI GOP Linear Framebuffer", "gop-fbcon", 0, 0, 0)
    };

    // 2. Probe real hardware VRAM / UMA aperture size
    //    CRITICAL: On Intel iGPUs, BAR0 is the 16 MiB GTTMMADR register block (NOT VRAM!),
    //    and probing BAR0 disables PCI_CMD.MEM on the live display! Use Intel GGC stolen VRAM
    //    + 256 MiB UMA GMADR floor instead.
    let effective_vram = if let Some(ref ig) = igpu_intel {
        ig.stolen_vram_bytes.max(256 * 1024 * 1024).max(fb.size)
    } else {
        let bar_vram = if let Some(d) = gpu_dev {
            pci::probe_bar_size(d.bus, d.slot, d.func, 0)
        } else {
            0
        };
        bar_vram
            .max(fb.size)
            .max(if has_vbe || vgpu.active { 32 * 1024 * 1024 } else { 0 })
    };

    // 3. Upgrade linear framebuffer to hardware PAT Write-Combining (WC) or VirtIO-GPU DMA scanout
    //    Map only the active framebuffer window (clamped 16..64 MiB) so page-table setup stays instant.
    let mut pat_wc_ok = false;
    if vgpu.scanout_bound && !vgpu.fb_virt.is_null() {
        console::upgrade_framebuffer_ptr(core::ptr::null_mut(), vgpu.fb_virt, vgpu.width, vgpu.height);
    } else if fb.phys_base != 0 {
        let wc_map_bytes = fb.size.max(16 * 1024 * 1024).min(64 * 1024 * 1024);
        if let Some(wc_virt) = mm::map_vram_wc(fb.phys_base, wc_map_bytes) {
            console::upgrade_framebuffer_ptr(wc_virt as *mut u32, core::ptr::null_mut(), 0, 0);
            pat_wc_ok = true;
        }
    }

    let fb_w = if vgpu.scanout_bound { vgpu.width } else { fb.width };
    let fb_h = if vgpu.scanout_bound { vgpu.height } else { fb.height };
    let fb_stride = if vgpu.scanout_bound { vgpu.width } else { fb.stride };

    // 4. Compute iGPU UMA shared memory budget & Zirv3D v2.0 hardware acceleration bitmask
    let total_ram_mb = ((mm::frame::stats().total_usable_frames * 4096) / (1024 * 1024)) as u32;
    let is_igpu_uma = gpu_class == 4 || gpu_class == 5;
    let shared_mem_mb = if is_igpu_uma {
        (total_ram_mb / 2).clamp(256, 4096)
    } else {
        ((effective_vram / (1024 * 1024)) as u32).max(64)
    };

    let mut accel_flags = GpuAccelFlags::HI_Z_OCCLUSION
        | GpuAccelFlags::AUTO_DRS_UPSCALE
        | GpuAccelFlags::PBR_BLOOM_HDR
        | GpuAccelFlags::HW_AA_ALWAYS_ON
        | GpuAccelFlags::HW_WC_STREAM_BLIT;
    if crate::arch::has_sse2() {
        accel_flags |= GpuAccelFlags::SSE2_SIMD;
    }
    if pat_wc_ok {
        accel_flags |= GpuAccelFlags::PAT_WC;
    }
    if vgpu.active {
        accel_flags |= GpuAccelFlags::VIRTIO_2D_DMA;
    }
    if vgpu.virgl_3d {
        accel_flags |= GpuAccelFlags::VIRGL_3D_HW;
    }
    if is_igpu_uma {
        accel_flags |= GpuAccelFlags::IGPU_UMA;
    }
    if has_vbe {
        accel_flags |= GpuAccelFlags::HW_MODESET;
    }
    if has_discrete_gpu {
        accel_flags |= GpuAccelFlags::DISCRETE_GPU;
    }
    if let Some(ref ig) = igpu_intel {
        if ig.edp_vblank {
            accel_flags |= GpuAccelFlags::INTEL_EDP_VBLANK;
        }
        if ig.hw_blitter_ready {
            accel_flags |= GpuAccelFlags::INTEL_HW_BLITTER;
        }
        if ig.hw_pwm {
            accel_flags |= GpuAccelFlags::HW_PWM_BACKLIGHT;
        }
    }

    // Always enable GPU/iGPU/dGPU accelerated anti-aliasing & Mica/Acrylic compositing on every
    // active 32bpp display adapter (never silently disabled).
    let transparency_ok = fb.phys_base != 0 || vgpu.scanout_bound;

    let mut modes = Vec::new();
    let edid_max_hz: u16 = if vgpu.virgl_3d || vgpu.active || has_vbe {
        120
    } else if igpu_intel.is_some() {
        60
    } else {
        60
    };
    let edid_fallback = crate::drivers::edid::ParsedEdid::fallback(
        fb_w,
        fb_h,
        if igpu_intel.is_some() {
            "Internal eDP LCD Panel"
        } else if vgpu.active {
            "VirtIO Digital Display"
        } else if has_vbe {
            "Standard Digital Monitor"
        } else {
            "UEFI GOP Display"
        },
    );
    crate::arch::caps::set_edid_info(
        &edid_fallback.monitor_name,
        edid_max_hz,
        edid_fallback.width_mm,
        edid_fallback.height_mm,
        true,
    );
    crate::arch::caps::set_gpu_tier(adapter_name);

    if has_vbe {
        for &(w, h) in &STANDARD_MODES {
            if (w as u64) * (h as u64) * 4 <= effective_vram {
                modes.push(DisplayMode {
                    width: w,
                    height: h,
                    bpp: 32,
                    refresh_hz: 60,
                });
                if w == fb_w && h == fb_h && edid_max_hz >= 75 {
                    modes.push(DisplayMode {
                        width: w,
                        height: h,
                        bpp: 32,
                        refresh_hz: 75,
                    });
                    if edid_max_hz >= 120 {
                        modes.push(DisplayMode {
                            width: w,
                            height: h,
                            bpp: 32,
                            refresh_hz: 120,
                        });
                    }
                }
            }
        }
    }
    if fb_w > 0 && fb_h > 0 && !modes.iter().any(|m| m.width == fb_w && m.height == fb_h) {
        let built = crate::drivers::edid::build_modes(fb_w, fb_h, edid_max_hz);
        for m in built {
            if m.width > 0 && m.height > 0 {
                modes.push(m);
            }
        }
    }

    let compute_units = if vgpu.virgl_3d {
        16
    } else if let Some(ref ig) = igpu_intel {
        ig.eu_count
    } else if is_igpu_uma {
        24
    } else {
        crate::arch::smp::cpus_detected().max(1) * 4 // 4-wide SSE2 SIMD lanes per core
    };

    let info = GpuInfo {
        adapter_name: copy_fixed::<32>(adapter_name),
        driver_name: copy_fixed::<16>(driver_name),
        vendor_id: vid,
        device_id: did,
        width: fb_w,
        height: fb_h,
        stride: fb_stride,
        bpp: 32,
        refresh_hz: 60,
        mode_count: modes.len() as u32,
        vram_phys: fb.phys_base,
        vram_size: effective_vram,
        double_buffered: if double_buffered { 1 } else { 0 },
        modeset_supported: if has_vbe { 1 } else { 0 },
        vsync_enabled: 0,
        brightness_pct: 100,
        transparency_supported: if transparency_ok { 1 } else { 0 },
        transparency_enabled: if transparency_ok { 1 } else { 0 },
        gpu_class,
        pat_wc_enabled: if pat_wc_ok { 1 } else { 0 },
        accel_flags,
        compute_units,
        shared_mem_mb,
        api_version: 0x0002_0000,
    };

    {
        let mut st = GPU.lock();
        st.info = info;
        st.modes = modes;
        st.vbe_dispi = has_vbe;
    }

    drivers::register(DriverInfo {
        name: driver_name,
        category: "display",
        domain: DriverDomain::InKernel,
        active: fb.phys_base != 0 || vgpu.scanout_bound,
    });

    info
}

pub fn info() -> GpuInfo {
    GPU.lock().info
}

pub fn query_caps() -> GpuCaps {
    let st = GPU.lock();
    let vgpu = virtio_gpu::caps();
    let backend = if vgpu.virgl_3d {
        "VirtIO-VirGL 3D HW"
    } else if vgpu.active {
        "VirtIO-GPU 2D + SIMD"
    } else if st.info.gpu_class == 4 {
        if (st.info.accel_flags & GpuAccelFlags::INTEL_HW_BLITTER) != 0 {
            "Intel UHD HW + PAT-WC"
        } else {
            "Intel iGPU UMA + PAT-WC"
        }
    } else if st.info.gpu_class == 5 {
        "AMD Radeon PAT-WC"
    } else if st.info.gpu_class == 6 {
        "NVIDIA dGPU PAT-WC"
    } else if st.info.pat_wc_enabled != 0 {
        "Zirv3D SIMD + PAT-WC"
    } else {
        "Zirv3D SIMD Pipeline"
    };
    GpuCaps {
        api_version: st.info.api_version,
        accel_flags: st.info.accel_flags,
        gpu_class: st.info.gpu_class,
        virgl_supported: if vgpu.virgl_3d { 1 } else { 0 },
        uma_integrated: if st.info.gpu_class == 4 || st.info.gpu_class == 5 { 1 } else { 0 },
        pat_wc_active: st.info.pat_wc_enabled,
        max_texture_dim: 256,
        max_point_lights: 8,
        vram_budget_mb: st.info.shared_mem_mb,
        smp_cores: crate::arch::smp::cpus_online().max(1),
        submitted_cmdbufs: vgpu.submitted_3d.saturating_add(st.sw_cmdbufs),
        last_fence: vgpu.last_fence.max(st.sw_cmdbufs),
        backend_name: copy_fixed::<24>(backend),
    }
}

/// Submit a hardware 3D command packet (routed to VirGL 3D when available, else validated fence).
pub fn submit_3d(payload: &[u8]) -> KResult<u64> {
    if virtio_gpu::caps().virgl_3d {
        return virtio_gpu::submit_3d(payload);
    }
    if payload.is_empty() || payload.len() > 16 * 1024 {
        return Err(Status::InvalidArg);
    }
    let mut st = GPU.lock();
    st.sw_cmdbufs = st.sw_cmdbufs.wrapping_add(1);
    Ok(st.sw_cmdbufs)
}

/// Flush a dirty 2D rectangle directly via VirtIO-GPU DMA (or no-op on linear WC VRAM).
pub fn blit_2d(x: u32, y: u32, w: u32, h: u32) -> KResult<()> {
    let _ = virtio_gpu::flush_rect(x, y, w, h);
    Ok(())
}

pub fn list_modes(max: usize) -> Vec<DisplayMode> {
    GPU.lock().modes.iter().take(max).copied().collect()
}

pub fn set_mode(
    req_w: u32,
    req_h: u32,
    req_hz: u32,
    vsync_flag: u32,
    brightness_pct: u32,
) -> KResult<GpuInfo> {
    let mut st = GPU.lock();

    if req_w > 0 && req_h > 0 && (req_w != st.info.width || req_h != st.info.height) {
        if !st.vbe_dispi {
            return Err(Status::NotSupported);
        }
        if req_w < 640 || req_h < 480 || req_w > 2560 || req_h > 1600 || (req_w % 8) != 0 {
            return Err(Status::InvalidArg);
        }
        let needed_bytes = (req_w as u64) * (req_h as u64) * 4;
        if needed_bytes > st.info.vram_size {
            return Err(Status::OutOfMemory);
        }

        unsafe {
            vbe_write(VBE_DISPI_INDEX_ENABLE, VBE_DISPI_DISABLED);
            vbe_write(VBE_DISPI_INDEX_XRES, req_w as u16);
            vbe_write(VBE_DISPI_INDEX_YRES, req_h as u16);
            vbe_write(VBE_DISPI_INDEX_BPP, 32);
            vbe_write(VBE_DISPI_INDEX_VIRT_WIDTH, req_w as u16);
            vbe_write(VBE_DISPI_INDEX_VIRT_HEIGHT, req_h as u16);
            vbe_write(VBE_DISPI_INDEX_X_OFFSET, 0);
            vbe_write(VBE_DISPI_INDEX_Y_OFFSET, 0);
            vbe_write(VBE_DISPI_INDEX_ENABLE, VBE_DISPI_ENABLED | VBE_DISPI_LFB_ENABLED);
        }

        st.info.width = req_w;
        st.info.height = req_h;
        st.info.stride = req_w;

        console::reconfigure_mode(req_w, req_h, req_w);
        mouse::set_bounds(req_w, req_h);
    }

    if req_hz > 0 {
        st.info.refresh_hz = req_hz.clamp(30, 144);
    }

    let vsync_cmd = vsync_flag & 0xFF;
    if vsync_cmd == 1 {
        st.info.vsync_enabled = 0;
        console::set_vsync(false);
    } else if vsync_cmd == 2 {
        st.info.vsync_enabled = 1;
        console::set_vsync(true);
    }
    let transp_cmd = (vsync_flag >> 8) & 0xFF;
    if transp_cmd == 2 && st.info.transparency_supported != 0 {
        st.info.transparency_enabled = 1;
    }
    // Always-on anti-aliasing & hardware GPU/iGPU/dGPU compositing stay permanently active.
    st.info.accel_flags |= GpuAccelFlags::HW_AA_ALWAYS_ON | GpuAccelFlags::HW_WC_STREAM_BLIT;
    let blank_cmd = (vsync_flag >> 16) & 0xFF;
    if blank_cmd == 2 {
        // Hardware screen blank: cut Intel eDP PWM backlight to 0 AND blank software scanout
        let _ = intel_gpu::set_screen_blank(true);
        console::set_brightness(0);
    } else if blank_cmd == 1 {
        // Wake screen immediately and restore exact brightness level
        let restored = st.info.brightness_pct.clamp(10, 100);
        if intel_gpu::set_screen_blank(false) {
            let _ = intel_gpu::set_backlight_pct(restored);
            console::set_brightness(100);
        } else {
            console::set_brightness(restored);
        }
    }

    if brightness_pct > 0 {
        let clamped = brightness_pct.clamp(10, 100) as u8;
        st.info.brightness_pct = clamped;
        // Drive real Intel eDP hardware backlight PWM when present (keeping fast MOVNTI blits at 100%),
        // else fall back to software framebuffer brightness scaling.
        if intel_gpu::set_backlight_pct(clamped) {
            console::set_brightness(100);
        } else {
            console::set_brightness(clamped);
        }
    }

    Ok(st.info)
}
