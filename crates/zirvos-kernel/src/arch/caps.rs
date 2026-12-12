//! Runtime Hardware Capability Prober (`CpuCaps` + Dynamic Dispatch).
//!
//! Enforces ZirvOS's strict non-mandatory AVX2 policy:
//! - Probes full x86_64 ISA feature bitmap via NASM `zirv_asm_cpuid` + `CR4.OSXSAVE` + `xgetbv(0)`.
//! - NEVER sets AVX/AVX2/AVX-512 flags unless BOTH CPUID AND OS `XCR0` confirm full state support.
//! - Exposes fast atomic dispatch helpers for SSE4.2 hardware CRC32C, ERMS memcpy, and
//!   runtime-selected SSE2 vs AVX2 parity/math routines.

use crate::sync::IrqSpinLock;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use zirvos_abi::{CpuCaps, CpuFeatFlags};

extern "C" {
    fn zirv_asm_cpuid(leaf: u32, subleaf: u32, out: *mut u32);
    fn zirv_asm_xgetbv0() -> u64;
    fn zirv_asm_read_cr4() -> u64;
    fn zirv_asm_crc32c_sse42(init: u32, data: *const u8, len: usize) -> u32;
    fn zirv_asm_memcpy_erms(dst: *mut u8, src: *const u8, len: usize);
    fn zirv_asm_xor_blocks_sse2(dst: *mut u8, a: *const u8, b: *const u8, len: usize);
    fn zirv_asm_xor_blocks_avx2(dst: *mut u8, a: *const u8, b: *const u8, len: usize);
}

static CAPS: IrqSpinLock<CpuCaps> = IrqSpinLock::new(CpuCaps {
    features: CpuFeatFlags::SSE2,
    xcr0: 0,
    simd_tier: 0,
    xsave_active: 0,
    crc32_hw_active: 0,
    erms_active: 0,
    cache_line_bytes: 64,
    edid_max_hz: 60,
    edid_width_mm: 344,
    edid_height_mm: 194,
    edid_present: 0,
    wifi_present: 0,
    bt_present: 0,
    nvme_count: 0,
    touchpad_kind: 0,
    _pad0: 0,
    pointer_speed_pct: 100,
    l1d_kb: 32,
    l2_kb: 256,
    l3_kb: 2048,
    cpu_tier_name: [0; 32],
    gpu_tier_name: [0; 32],
    monitor_name: [0; 32],
});

static HAS_CRC32_HW: AtomicBool = AtomicBool::new(false);
static HAS_ERMS: AtomicBool = AtomicBool::new(false);
static HAS_AVX2_SAFE: AtomicBool = AtomicBool::new(false);
static SIMD_TIER: AtomicU8 = AtomicU8::new(0);

#[inline]
fn cpuid_query(leaf: u32, subleaf: u32) -> [u32; 4] {
    let mut regs = [0u32; 4];
    unsafe { zirv_asm_cpuid(leaf, subleaf, regs.as_mut_ptr()) };
    regs
}

fn copy_fixed<const N: usize>(dst: &mut [u8; N], src: &str) {
    dst.fill(0);
    let b = src.as_bytes();
    let n = b.len().min(N);
    dst[..n].copy_from_slice(&b[..n]);
}

/// Probe CPU ISA capabilities safely using NASM `cpuid` + `cr4` + `xgetbv`.
/// Call once early during BSP boot right after `arch::init_cpu_features()`.
pub fn init() -> CpuCaps {
    let l0 = cpuid_query(0, 0);
    let max_leaf = l0[0];

    let mut feats = CpuFeatFlags::SSE2;
    let mut cache_line = 64u16;
    let mut xcr0 = 0u64;
    let mut xsave_active = 0u8;

    if max_leaf >= 1 {
        let l1 = cpuid_query(1, 0);
        let ecx1 = l1[2];
        let edx1 = l1[3];
        let clflush = ((l1[1] >> 8) & 0xFF) as u16 * 8;
        if clflush >= 32 && clflush <= 256 {
            cache_line = clflush;
        }
        if (edx1 & (1 << 26)) != 0 {
            feats |= CpuFeatFlags::SSE2;
        }
        if (ecx1 & (1 << 0)) != 0 {
            feats |= CpuFeatFlags::SSE3;
        }
        if (ecx1 & (1 << 1)) != 0 {
            feats |= CpuFeatFlags::PCLMULQDQ;
        }
        if (ecx1 & (1 << 9)) != 0 {
            feats |= CpuFeatFlags::SSSE3;
        }
        if (ecx1 & (1 << 19)) != 0 {
            feats |= CpuFeatFlags::SSE4_1;
        }
        if (ecx1 & (1 << 20)) != 0 {
            feats |= CpuFeatFlags::SSE4_2 | CpuFeatFlags::CRC32_HW;
        }
        if (ecx1 & (1 << 22)) != 0 {
            feats |= CpuFeatFlags::MOVBE;
        }
        if (ecx1 & (1 << 23)) != 0 {
            feats |= CpuFeatFlags::POPCNT;
        }
        if (ecx1 & (1 << 25)) != 0 {
            feats |= CpuFeatFlags::AES_NI;
        }
        if (ecx1 & (1 << 26)) != 0 {
            feats |= CpuFeatFlags::XSAVE;
        }
        if (ecx1 & (1 << 29)) != 0 {
            feats |= CpuFeatFlags::F16C;
        }
        if (ecx1 & (1 << 30)) != 0 {
            feats |= CpuFeatFlags::RDRAND;
        }
        if (ecx1 & (1 << 17)) != 0 {
            feats |= CpuFeatFlags::PCID;
        }

        // Verify CR4.OSXSAVE before reading XCR0!
        let cr4 = unsafe { zirv_asm_read_cr4() };
        let osxsave_hw = (ecx1 & (1 << 27)) != 0 && (cr4 & (1 << 18)) != 0;
        if osxsave_hw {
            feats |= CpuFeatFlags::OSXSAVE;
            xcr0 = unsafe { zirv_asm_xgetbv0() };
            // YMM (AVX/AVX2) requires XCR0 bits 1 (SSE) & 2 (AVX) both enabled
            let ymm_ok = (xcr0 & 0x06) == 0x06;
            if ymm_ok {
                xsave_active = 1;
                if (ecx1 & (1 << 28)) != 0 {
                    feats |= CpuFeatFlags::AVX;
                }
                if (ecx1 & (1 << 12)) != 0 {
                    feats |= CpuFeatFlags::FMA3;
                }
            }
        }
    }

    if max_leaf >= 7 {
        let l7 = cpuid_query(7, 0);
        let ebx7 = l7[1];
        let ecx7 = l7[2];
        let edx7 = l7[3];
        if (ebx7 & (1 << 3)) != 0 {
            feats |= CpuFeatFlags::BMI1;
        }
        if (ebx7 & (1 << 7)) != 0 {
            feats |= CpuFeatFlags::SMEP;
        }
        if (ebx7 & (1 << 8)) != 0 {
            feats |= CpuFeatFlags::BMI2;
        }
        if (ebx7 & (1 << 9)) != 0 {
            feats |= CpuFeatFlags::ERMS;
        }
        if (ebx7 & (1 << 10)) != 0 {
            feats |= CpuFeatFlags::INVPCID;
        }
        if (ebx7 & (1 << 18)) != 0 {
            feats |= CpuFeatFlags::RDSEED;
        }
        if (ebx7 & (1 << 20)) != 0 {
            feats |= CpuFeatFlags::SMAP;
        }
        if (ebx7 & (1 << 23)) != 0 {
            feats |= CpuFeatFlags::CLFLUSHOPT;
        }
        if (ebx7 & (1 << 24)) != 0 {
            feats |= CpuFeatFlags::CLWB;
        }
        if (ebx7 & (1 << 29)) != 0 {
            feats |= CpuFeatFlags::SHA_NI;
        }
        if (ecx7 & (1 << 2)) != 0 {
            feats |= CpuFeatFlags::UMIP;
        }
        if (edx7 & (1 << 4)) != 0 {
            feats |= CpuFeatFlags::FSRM;
        }

        // Strict AVX2 / AVX-512 gating via verified XCR0!
        let ymm_ok = (xcr0 & 0x06) == 0x06;
        let zmm_ok = (xcr0 & 0xE6) == 0xE6;
        if ymm_ok && (ebx7 & (1 << 5)) != 0 {
            feats |= CpuFeatFlags::AVX2;
        }
        if zmm_ok {
            if (ebx7 & (1 << 16)) != 0 {
                feats |= CpuFeatFlags::AVX512F;
            }
            if (ebx7 & (1 << 30)) != 0 {
                feats |= CpuFeatFlags::AVX512BW;
            }
            if (ebx7 & (1 << 31)) != 0 {
                feats |= CpuFeatFlags::AVX512VL;
            }
        }
    }

    if max_leaf >= 0x0D {
        let l13 = cpuid_query(0x0D, 1);
        if (l13[0] & 1) != 0 {
            feats |= CpuFeatFlags::XSAVEOPT;
        }
    }

    // Probe L1D / L2 / L3 cache sizes via deterministic cache leaf 0x04
    let mut l1d_kb = 32u32;
    let mut l2_kb = 256u32;
    let mut l3_kb = 2048u32;
    if max_leaf >= 4 {
        for sub in 0..8u32 {
            let c = cpuid_query(4, sub);
            let ctype = c[0] & 0x1F;
            if ctype == 0 {
                break;
            }
            let level = (c[0] >> 5) & 0x7;
            let ways = ((c[1] >> 22) & 0x3FF) + 1;
            let parts = ((c[1] >> 12) & 0x3FF) + 1;
            let line = (c[1] & 0xFFF) + 1;
            let sets = c[2] + 1;
            let kb = ((ways as u64 * parts as u64 * line as u64 * sets as u64) / 1024) as u32;
            if kb > 0 {
                match (level, ctype) {
                    (1, 1) | (1, 3) => l1d_kb = kb,
                    (2, _) => l2_kb = kb,
                    (3, _) => l3_kb = kb,
                    _ => {}
                }
            }
        }
    }

    let simd_tier = if (feats & CpuFeatFlags::AVX512F) != 0 {
        3
    } else if (feats & CpuFeatFlags::AVX2) != 0 {
        2
    } else if (feats & (CpuFeatFlags::SSE4_2 | CpuFeatFlags::SSE4_1 | CpuFeatFlags::SSSE3)) != 0 {
        1
    } else {
        0
    };

    let crc32_hw = (feats & CpuFeatFlags::CRC32_HW) != 0;
    let erms = (feats & CpuFeatFlags::ERMS) != 0;
    let avx2_safe = (feats & CpuFeatFlags::AVX2) != 0;

    HAS_CRC32_HW.store(crc32_hw, Ordering::Release);
    HAS_ERMS.store(erms, Ordering::Release);
    HAS_AVX2_SAFE.store(avx2_safe, Ordering::Release);
    SIMD_TIER.store(simd_tier, Ordering::Release);

    let tier_label = match simd_tier {
        3 => "Tier-3 AVX-512 (XCR0 Verified)",
        2 => {
            if (feats & CpuFeatFlags::FMA3) != 0 {
                "Tier-2 AVX2+FMA3 (XCR0)"
            } else {
                "Tier-2 AVX2 (XCR0)"
            }
        }
        1 => {
            if (feats & CpuFeatFlags::SSE4_2) != 0 {
                "Tier-1 SSE4.2 + HW-CRC32C"
            } else if (feats & CpuFeatFlags::SSE4_1) != 0 {
                "Tier-1 SSE4.1 + SSSE3"
            } else {
                "Tier-1 SSSE3"
            }
        }
        _ => "Tier-0 Baseline SSE2",
    };

    let mut caps = CAPS.lock();
    caps.features = feats;
    caps.xcr0 = xcr0;
    caps.simd_tier = simd_tier;
    caps.xsave_active = xsave_active;
    caps.crc32_hw_active = if crc32_hw { 1 } else { 0 };
    caps.erms_active = if erms { 1 } else { 0 };
    caps.cache_line_bytes = cache_line;
    caps.l1d_kb = l1d_kb;
    caps.l2_kb = l2_kb;
    caps.l3_kb = l3_kb;
    copy_fixed(&mut caps.cpu_tier_name, tier_label);
    copy_fixed(&mut caps.gpu_tier_name, "UEFI GOP / Baseline");
    copy_fixed(&mut caps.monitor_name, "Integrated Display");
    *caps
}

/// Snapshot current runtime-probed `CpuCaps` (safe to call from syscalls & drivers).
pub fn snapshot() -> CpuCaps {
    *CAPS.lock()
}

pub fn set_gpu_tier(name: &str) {
    copy_fixed(&mut CAPS.lock().gpu_tier_name, name);
}

pub fn set_edid_info(monitor_name: &str, max_hz: u16, width_mm: u16, height_mm: u16, present: bool) {
    let mut c = CAPS.lock();
    copy_fixed(&mut c.monitor_name, monitor_name);
    c.edid_max_hz = max_hz.max(60);
    c.edid_width_mm = width_mm;
    c.edid_height_mm = height_mm;
    c.edid_present = if present { 1 } else { 0 };
}

pub fn set_hw_flags(nvme_count: u8, wifi_present: bool, bt_present: bool) {
    let mut c = CAPS.lock();
    c.nvme_count = nvme_count;
    c.wifi_present = if wifi_present { 1 } else { 0 };
    c.bt_present = if bt_present { 1 } else { 0 };
}

pub fn set_touchpad_kind(kind: u8) {
    CAPS.lock().touchpad_kind = kind;
}

pub fn set_pointer_speed_pct(pct: u16) {
    CAPS.lock().pointer_speed_pct = pct.clamp(25, 300);
}

#[inline]
pub fn has_crc32_hw() -> bool {
    HAS_CRC32_HW.load(Ordering::Relaxed)
}

#[inline]
pub fn simd_tier() -> u8 {
    SIMD_TIER.load(Ordering::Relaxed)
}

/// Runtime-dispatched Castagnoli CRC32C: uses SSE4.2 hardware instruction when verified!
#[inline]
pub fn crc32c_hw(init: u32, data: &[u8]) -> Option<u32> {
    if !HAS_CRC32_HW.load(Ordering::Relaxed) {
        return None;
    }
    Some(unsafe { zirv_asm_crc32c_sse42(init, data.as_ptr(), data.len()) })
}

/// Runtime-dispatched fast memory copy using ERMS when available.
#[inline]
#[allow(dead_code)]
pub fn fast_copy(dst: &mut [u8], src: &[u8]) {
    let n = dst.len().min(src.len());
    if n >= 64 && HAS_ERMS.load(Ordering::Relaxed) {
        unsafe { zirv_asm_memcpy_erms(dst.as_mut_ptr(), src.as_ptr(), n) };
    } else {
        dst[..n].copy_from_slice(&src[..n]);
    }
}

/// Runtime-dispatched block XOR for ZirvFS RAID-Z Parity (AVX2 only when verified, else SSE2).
#[inline]
#[allow(dead_code)]
pub fn xor_blocks(dst: &mut [u8], a: &[u8], b: &[u8]) {
    let n = dst.len().min(a.len()).min(b.len());
    if HAS_AVX2_SAFE.load(Ordering::Relaxed) && n >= 32 {
        unsafe { zirv_asm_xor_blocks_avx2(dst.as_mut_ptr(), a.as_ptr(), b.as_ptr(), n) };
    } else {
        unsafe { zirv_asm_xor_blocks_sse2(dst.as_mut_ptr(), a.as_ptr(), b.as_ptr(), n) };
    }
}
