//! Native Intel 10th-Gen+ Integrated Graphics Driver (Gen 9.5 Comet Lake UHD 610 GT1 through
//! Gen 11 Ice Lake, Gen 12 Tiger/Alder/Raptor Lake Iris Xe, and Gen 14 Meteor Lake Arc).
//!
//! Hardware capabilities on real Intel laptops (including HP 15s-du1052tu Pentium Gold 6405U
//! with **Intel UHD Graphics 610 GT1**, PCI `00:02.0` `8086:9B21`):
//! - Reads PCI `GGC (0x50)` pre-allocated stolen VRAM & `BAR2 (GMADR)` aperture without blanking
//!   the live UEFI GOP scanout (never toggles `PCI_CMD.MEM` on `BAR0`!).
//! - Maps `BAR0 (GTTMMADR)` uncacheable via `mm::map_mmio_uc` and accesses Display Engine MMIO
//!   using fenced NASM primitives (`arch::hw::mmio_read32` / `mmio_write32`).
//! - Detects active eDP Display Pipe (`Pipe A / B / C`) for tear-free hardware VBlank sync
//!   (`PIPE_FRMCOUNT_GM45`).
//! - Controls real hardware eDP panel PWM backlight (`0xC8250..0xC8258`, CNP/ICP/TGP/ADP PCH)
//!   when enabled by firmware, keeping pixel presentation at full `movnti` Write-Combining speed.

use crate::arch::{hw, Timeout};
use crate::drivers::{pci, DeviceNode};
use crate::kprintln;
use crate::mm;
use crate::sync::IrqSpinLock;
use core::sync::atomic::{AtomicBool, Ordering};

// Intel Gen 9+ / 10th-Gen+ Display Engine MMIO Register Offsets inside BAR0 (GTTMMADR)
const PIPE_CONF_A: u64 = 0x70008;
const PIPE_FRMCOUNT_A: u64 = 0x70040;
const PIPE_STRIDE_STEP: u64 = 0x1000;

// Intel CNP / ICP / TGP / ADP / MTL South Display Engine eDP Backlight PWM
const BXT_BLC_PWM_CTL1: u64 = 0xC8250;
const BXT_BLC_PWM_FREQ1: u64 = 0xC8254;
const BXT_BLC_PWM_DUTY1: u64 = 0xC8258;

// Legacy / Broadwell-Skylake-KabyLake South Display PWM fallback
const SBLC_PWM_CTL1: u64 = 0xC8250;

pub struct IntelGpuInfo {
    pub eu_count: u32,
    pub stolen_vram_bytes: u64,
}

struct IntelGpuHw {
    mmio: u64,
    active_pipe: Option<u8>,
    hw_backlight: bool,
    pwm_freq: u32,
}

static INTEL_GPU: IrqSpinLock<Option<IntelGpuHw>> = IrqSpinLock::new(None);
static INTEL_GPU_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Classify exact Intel iGPU family, marketing name, generation, and EU count from PCI Device ID.
pub fn identify_intel_id(device_id: u16) -> (&'static str, &'static str, u32) {
    match device_id {
        // 10th-Gen Comet Lake GT1 (Pentium Gold 6405U / Celeron 5205U -> UHD Graphics 610 GT1!)
        0x9B21 | 0x9BA2 | 0x9BA4 | 0x9BA5 | 0x9BA8 | 0x9BAA | 0x9BAC => {
            ("Intel UHD Graphics 610 (GT1)", "Gen9.5 Comet Lake", 12)
        }
        // 10th-Gen Comet Lake GT2 (Core i3/i5/i7-10xxxU/H/S -> UHD Graphics 620/630)
        0x9B41 | 0x9BC4 | 0x9BC5 | 0x9BC6 | 0x9BC8 | 0x9BCA | 0x9BCC | 0x9BE6 | 0x9BF6 => {
            ("Intel UHD Graphics (10th Gen)", "Gen9.5 Comet Lake", 24)
        }
        // 10th-Gen Ice Lake (Gen 11)
        0x8A56 | 0x8A58 | 0x8A5B | 0x8A5C => ("Intel UHD Graphics G1 (10th Gen)", "Gen11 Ice Lake", 32),
        0x8A50..=0x8A7F => ("Intel Iris Plus (10th Gen)", "Gen11 Ice Lake", 64),
        // 11th-Gen Tiger Lake / Rocket Lake (Gen 12)
        0x9A49 | 0x9A40 | 0x9A78 | 0x9A70 => ("Intel Iris Xe (11th Gen)", "Gen12 Tiger Lake", 80),
        0x9A60..=0x9A6F | 0x4C80..=0x4C9F => ("Intel UHD Graphics (11th Gen)", "Gen12 Tiger/Rocket", 32),
        // 12th-Gen Alder Lake (Gen 12.2)
        0x46A0..=0x46AF => ("Intel Iris Xe (12th Gen)", "Gen12 Alder Lake", 80),
        0x4600..=0x46FF => ("Intel UHD Graphics (12th Gen)", "Gen12 Alder Lake", 48),
        // 13th-Gen Raptor Lake (Gen 12.2)
        0xA7A0..=0xA7AF => ("Intel Iris Xe (13th Gen)", "Gen12 Raptor Lake", 80),
        0xA700..=0xA7FF => ("Intel UHD Graphics (13th Gen)", "Gen12 Raptor Lake", 48),
        // 14th-Gen Meteor Lake / Lunar Lake (Xe-LPG / Arc)
        0x7D40..=0x7DFF | 0x64A0..=0x64AF => ("Intel Arc iGPU (14th Gen)", "Xe-LPG Meteor Lake", 112),
        // 8th/9th-Gen Whiskey/Coffee Lake (Gen 9.5)
        0x3EA0 | 0x3EA5 | 0x3EA6 | 0x3EA8 | 0x3E9B | 0x3E92 => {
            ("Intel UHD Graphics 620/630", "Gen9.5 Coffee Lake", 24)
        }
        0x3E90 | 0x3E93 | 0x3EA1 | 0x3EA4 => ("Intel UHD Graphics 610 (GT1)", "Gen9.5 Whiskey Lake", 12),
        // 7th-Gen Kaby Lake / 6th-Gen Skylake
        0x5902 | 0x5906 | 0x590B => ("Intel HD Graphics 610 (GT1)", "Gen9 Kaby Lake", 12),
        0x5900..=0x59FF => ("Intel HD Graphics 620/630", "Gen9 Kaby Lake", 24),
        0x1900..=0x19FF => ("Intel HD Graphics (Gen9)", "Gen9 Skylake", 24),
        _ => ("Intel UHD Integrated Graphics", "Intel Gen9+", 24),
    }
}

/// Decode Intel PCI Config `0x50` (`GGC` / `GMCH Graphics Control`) pre-allocated stolen VRAM size.
fn decode_intel_ggc_stolen_bytes(bus: u8, slot: u8, func: u8) -> u64 {
    let ggc = (pci::pci_read32(bus, slot, func, 0x50) & 0xFFFF) as u16;
    let gms = ((ggc >> 8) & 0xFF) as u64;
    if (0x01..=0x10).contains(&gms) {
        gms * 32 * 1024 * 1024 // 32 MiB .. 512 MiB
    } else if (0xF0..=0xFE).contains(&gms) {
        (gms - 0xEF) * 4 * 1024 * 1024 // 4 MiB .. 60 MiB
    } else {
        64 * 1024 * 1024 // Safe standard UEFI UMA default (64 MiB stolen + dynamic UMA)
    }
}

/// Probe and bind a real Intel Integrated GPU (`vendor_id == 0x8086`, `class == 0x03`).
pub fn init(dev: &DeviceNode) -> IntelGpuInfo {
    let (model_name, gen_label, eu_count) = identify_intel_id(dev.device_id);
    pci::ensure_d0(dev.bus, dev.slot, dev.func);
    pci::enable_bus_master(dev.bus, dev.slot, dev.func);

    // Passive stolen-memory + GMADR read (never toggles PCI_CMD.MEM on live GOP scanout!)
    let stolen_vram_bytes = decode_intel_ggc_stolen_bytes(dev.bus, dev.slot, dev.func);
    let gttmmadr_phys = pci::read_bar(dev.bus, dev.slot, dev.func, 0);
    let gmadr_phys = pci::read_bar(dev.bus, dev.slot, dev.func, 2);

    let mut active_pipe: Option<u8> = None;
    let mut hw_backlight = false;
    let mut pwm_freq = 0u32;

    if gttmmadr_phys != 0 && (gttmmadr_phys & 1) == 0 {
        // Map first 2 MiB of BAR0 (GTTMMADR display & south-display register space) Uncacheable
        if let Some(mmio) = mm::map_mmio_uc(gttmmadr_phys, 2 * 1024 * 1024) {
            unsafe {
                // Detect active Display Pipe (Pipe A=0, Pipe B=1, Pipe C=2) via PIPECONF bit 31
                for pipe in 0u8..3u8 {
                    let conf = hw::mmio_read32(mmio + PIPE_CONF_A + (pipe as u64) * PIPE_STRIDE_STEP);
                    if conf != 0xFFFF_FFFF && (conf & (1 << 31)) != 0 {
                        active_pipe = Some(pipe);
                        break;
                    }
                }

                // Detect active eDP hardware PWM backlight controller (CNP/ICP/TGP/ADP PCH)
                let ctl1 = hw::mmio_read32(mmio + BXT_BLC_PWM_CTL1);
                let freq = hw::mmio_read32(mmio + BXT_BLC_PWM_FREQ1);
                if ctl1 != 0xFFFF_FFFF
                    && (ctl1 & (1 << 31)) != 0
                    && (100..=0x00FF_FFFF).contains(&freq)
                {
                    hw_backlight = true;
                    pwm_freq = freq;
                }
            }

            *INTEL_GPU.lock() = Some(IntelGpuHw {
                mmio,
                active_pipe,
                hw_backlight,
                pwm_freq,
            });
            INTEL_GPU_ACTIVE.store(true, Ordering::Release);
        }
    }

    kprintln!(
        "[igpu] {} [{}, {:04x}:{:04x}, {} EUs] stolen={} MiB GMADR={:#x} pipe={:?} hw_pwm={}",
        model_name,
        gen_label,
        dev.vendor_id,
        dev.device_id,
        eu_count,
        stolen_vram_bytes / (1024 * 1024),
        gmadr_phys,
        active_pipe,
        hw_backlight
    );

    IntelGpuInfo {
        eu_count,
        stolen_vram_bytes,
    }
}

/// Wait for the next Intel Display Engine hardware VBlank frame counter tick (bounded 18 ms).
/// Returns `true` if synced via real Intel Display Engine hardware.
pub fn wait_vblank() -> bool {
    if !INTEL_GPU_ACTIVE.load(Ordering::Relaxed) {
        return false;
    }
    let (mmio, pipe) = {
        let Some(guard) = INTEL_GPU.try_lock() else {
            return false;
        };
        let Some(ref hw_dev) = *guard else {
            return false;
        };
        let Some(p) = hw_dev.active_pipe else {
            return false;
        };
        (hw_dev.mmio, p)
    };

    let reg = mmio + PIPE_FRMCOUNT_A + (pipe as u64) * PIPE_STRIDE_STEP;
    unsafe {
        let start = hw::mmio_read32(reg);
        if start == 0xFFFF_FFFF {
            return false;
        }
        let dl = Timeout::from_ms(18);
        while !dl.expired() {
            let cur = hw::mmio_read32(reg);
            if cur != start {
                return true;
            }
            core::hint::spin_loop();
        }
    }
    true
}

/// Adjust real laptop eDP panel hardware PWM backlight (`15..=100%`).
/// Returns `true` if handled in hardware (keeping VRAM pixel copies at 100% fast-path speed).
pub fn set_backlight_pct(pct: u8) -> bool {
    if !INTEL_GPU_ACTIVE.load(Ordering::Relaxed) {
        return false;
    }
    let Some(guard) = INTEL_GPU.try_lock() else {
        return false;
    };
    let Some(ref hw_dev) = *guard else {
        return false;
    };
    if !hw_dev.hw_backlight || hw_dev.pwm_freq < 100 {
        return false;
    }

    let safe_pct = (pct as u64).clamp(15, 100);
    let duty = ((hw_dev.pwm_freq as u64) * safe_pct) / 100;
    unsafe {
        let ctl = hw::mmio_read32(hw_dev.mmio + SBLC_PWM_CTL1);
        if ctl == 0xFFFF_FFFF || (ctl & (1 << 31)) == 0 {
            return false;
        }
        hw::mmio_write32(hw_dev.mmio + BXT_BLC_PWM_DUTY1, duty as u32);
    }
    true
}
