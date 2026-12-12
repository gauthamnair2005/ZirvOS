//! x86_64 Architecture Abstraction Layer.
//!
//! Provides low-level CPU primitives (port I/O, MSRs, CRs, CPUID, SSE/NXE/SMEP),
//! GDT/TSS, IDT with full TrapFrame stubs, ACPI/APIC interrupt controller & timer,
//! per-CPU GS-base storage, and context switching.

#![allow(dead_code)]

pub mod apic;
pub mod caps;
pub mod context;
pub mod gdt;
pub mod hw;
pub mod idt;
pub mod percpu;
pub mod smp;

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const MSR_EFER: u32 = 0xC000_0080;
pub const MSR_STAR: u32 = 0xC000_0081;
pub const MSR_LSTAR: u32 = 0xC000_0082;
pub const MSR_CSTAR: u32 = 0xC000_0083;
pub const MSR_FMASK: u32 = 0xC000_0084;
pub const MSR_FS_BASE: u32 = 0xC000_0100;
pub const MSR_GS_BASE: u32 = 0xC000_0101;
pub const MSR_KERNEL_GS_BASE: u32 = 0xC000_0102;
pub const MSR_APIC_BASE: u32 = 0x0000_001B;
pub const MSR_IA32_PAT: u32 = 0x0000_0277;

static HAS_FXSR: AtomicBool = AtomicBool::new(false);
static HAS_SSE2: AtomicBool = AtomicBool::new(false);
static HAS_PAT_WC: AtomicBool = AtomicBool::new(false);
static SMAP_ACTIVE: AtomicBool = AtomicBool::new(false);
static HAS_RDRAND: AtomicBool = AtomicBool::new(false);
static HAS_RDSEED: AtomicBool = AtomicBool::new(false);
static TSC_PER_US: AtomicU64 = AtomicU64::new(0);

#[inline]
pub fn has_fxsr() -> bool {
    HAS_FXSR.load(Ordering::Relaxed)
}

#[inline]
pub fn has_sse2() -> bool {
    HAS_SSE2.load(Ordering::Relaxed)
}

#[inline]
pub fn has_pat_wc() -> bool {
    HAS_PAT_WC.load(Ordering::Relaxed)
}

#[inline]
pub fn smap_enabled() -> bool {
    SMAP_ACTIVE.load(Ordering::Relaxed)
}

/// Temporarily allow Ring-0 supervisor accesses to user-mode pages when `CR4.SMAP` is active.
#[inline(always)]
pub unsafe fn smap_stac() {
    if SMAP_ACTIVE.load(Ordering::Relaxed) {
        asm!("stac", options(nomem, nostack));
    }
}

/// Immediately revoke Ring-0 supervisor accesses to user-mode pages when `CR4.SMAP` is active.
#[inline(always)]
pub unsafe fn smap_clac() {
    if SMAP_ACTIVE.load(Ordering::Relaxed) {
        asm!("clac", options(nomem, nostack));
    }
}

/// Sample 64 bits of hardware entropy via `RDRAND` if supported by CPU.
pub fn try_rdrand64() -> Option<u64> {
    if !HAS_RDRAND.load(Ordering::Relaxed) {
        return None;
    }
    for _ in 0..8 {
        let val: u64;
        let ok: u8;
        unsafe {
            asm!(
                "rdrand {val}",
                "setc {ok}",
                val = out(reg) val,
                ok = out(reg_byte) ok,
                options(nomem, nostack)
            );
        }
        if ok != 0 {
            return Some(val);
        }
    }
    None
}

/// Sample 64 bits of hardware seed entropy via `RDSEED` if supported by CPU.
pub fn try_rdseed64() -> Option<u64> {
    if !HAS_RDSEED.load(Ordering::Relaxed) {
        return None;
    }
    for _ in 0..8 {
        let val: u64;
        let ok: u8;
        unsafe {
            asm!(
                "rdseed {val}",
                "setc {ok}",
                val = out(reg) val,
                ok = out(reg_byte) ok,
                options(nomem, nostack)
            );
        }
        if ok != 0 {
            return Some(val);
        }
    }
    None
}

/// Read a 64-bit Model-Specific Register.
#[inline]
pub unsafe fn rdmsr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    asm!(
        "rdmsr",
        in("ecx") msr,
        out("eax") low,
        out("edx") high,
        options(nomem, nostack, preserves_flags)
    );
    ((high as u64) << 32) | (low as u64)
}

/// Write a 64-bit Model-Specific Register.
#[inline]
pub unsafe fn wrmsr(msr: u32, val: u64) {
    let low = val as u32;
    let high = (val >> 32) as u32;
    asm!(
        "wrmsr",
        in("ecx") msr,
        in("eax") low,
        in("edx") high,
        options(nomem, nostack, preserves_flags)
    );
}

#[inline]
pub unsafe fn outb(port: u16, val: u8) {
    asm!("out dx, al", in("dx") port, in("al") val, options(nomem, nostack, preserves_flags));
}

#[inline]
pub unsafe fn inb(port: u16) -> u8 {
    let val: u8;
    asm!("in al, dx", in("dx") port, out("al") val, options(nomem, nostack, preserves_flags));
    val
}

#[inline]
pub unsafe fn outw(port: u16, val: u16) {
    asm!("out dx, ax", in("dx") port, in("ax") val, options(nomem, nostack, preserves_flags));
}

#[inline]
pub unsafe fn inw(port: u16) -> u16 {
    let val: u16;
    asm!("in ax, dx", in("dx") port, out("ax") val, options(nomem, nostack, preserves_flags));
    val
}

#[inline]
pub unsafe fn outl(port: u16, val: u32) {
    asm!("out dx, eax", in("dx") port, in("eax") val, options(nomem, nostack, preserves_flags));
}

#[inline]
pub unsafe fn inl(port: u16) -> u32 {
    let val: u32;
    asm!("in eax, dx", in("dx") port, out("eax") val, options(nomem, nostack, preserves_flags));
    val
}

#[inline]
pub unsafe fn io_wait() {
    outb(0x80, 0);
}

#[inline]
pub fn disable_interrupts() {
    unsafe { asm!("cli", options(nomem, nostack)) };
}

#[inline]
pub fn enable_interrupts() {
    unsafe { asm!("sti", options(nomem, nostack)) };
}

#[inline]
pub fn interrupts_enabled() -> bool {
    let rflags: u64;
    unsafe {
        asm!("pushfq; pop {}", out(reg) rflags, options(nomem, preserves_flags));
    }
    (rflags & (1 << 9)) != 0
}

#[inline]
pub fn hlt() {
    unsafe { asm!("hlt", options(nomem, nostack)) };
}

#[inline]
pub fn read_cr2() -> u64 {
    let val: u64;
    unsafe { asm!("mov {}, cr2", out(reg) val, options(nomem, nostack, preserves_flags)) };
    val
}

#[inline]
pub fn read_cr3() -> u64 {
    let val: u64;
    unsafe { asm!("mov {}, cr3", out(reg) val, options(nomem, nostack, preserves_flags)) };
    val
}

#[inline]
pub unsafe fn write_cr3(pml4_phys: u64) {
    asm!("mov cr3, {}", in(reg) pml4_phys, options(nostack, preserves_flags));
}

#[inline]
pub unsafe fn invlpg(vaddr: u64) {
    asm!("invlpg [{}]", in(reg) vaddr, options(nostack, preserves_flags));
}

#[inline]
pub fn rdtsc() -> u64 {
    hw::rdtsc_serialized()
}

#[derive(Debug, Clone, Copy)]
pub struct CpuFeatures {
    pub has_apic: bool,
    pub has_x2apic: bool,
    pub has_smep: bool,
    pub has_smap: bool,
    pub has_umip: bool,
    pub has_rdrand: bool,
    pub has_rdseed: bool,
    pub has_nx: bool,
    pub has_syscall: bool,
    pub has_fxsr: bool,
    pub has_sse2: bool,
    pub has_pat: bool,
    pub has_1g_pages: bool,
    pub phys_addr_bits: u32,
    pub vendor: [u8; 12],
    pub brand: [u8; 48],
}

fn cpuid(leaf: u32, subleaf: u32) -> (u32, u32, u32, u32) {
    let (eax, ebx, ecx, edx): (u32, u32, u32, u32);
    unsafe {
        asm!(
            "push rbx",
            "cpuid",
            "mov {ebx_out:e}, ebx",
            "pop rbx",
            inout("eax") leaf => eax,
            inout("ecx") subleaf => ecx,
            ebx_out = out(reg) ebx,
            lateout("edx") edx,
            options(nomem, preserves_flags)
        );
    }
    (eax, ebx, ecx, edx)
}

/// Detect CPU features and enable modern x86_64 execution & security controls
/// (Write Protect, NXE, SSE/FXSR for userland, SMEP, SMAP, UMIP if supported).
pub fn init_cpu_features() -> CpuFeatures {
    let (_, b0, c0, d0) = cpuid(0, 0);
    let mut vendor = [0u8; 12];
    vendor[0..4].copy_from_slice(&b0.to_le_bytes());
    vendor[4..8].copy_from_slice(&d0.to_le_bytes());
    vendor[8..12].copy_from_slice(&c0.to_le_bytes());

    let (_, _, c1, d1) = cpuid(1, 0);
    let has_apic = (d1 & (1 << 9)) != 0;
    let has_pat = (d1 & (1 << 16)) != 0;
    let has_fxsr = (d1 & (1 << 24)) != 0;
    let has_sse2 = (d1 & (1 << 26)) != 0;
    let has_x2apic = (c1 & (1 << 21)) != 0;
    let has_rdrand = (c1 & (1 << 30)) != 0;

    let (max_leaf, _, _, _) = cpuid(0, 0);
    let (has_smep, has_smap, has_rdseed, has_umip) = if max_leaf >= 7 {
        let (_, b7, c7, _) = cpuid(7, 0);
        (
            (b7 & (1 << 7)) != 0,
            (b7 & (1 << 20)) != 0,
            (b7 & (1 << 18)) != 0,
            (c7 & (1 << 2)) != 0,
        )
    } else {
        (false, false, false, false)
    };

    let (max_ext, _, _, _) = cpuid(0x8000_0000, 0);
    let mut brand = [0u8; 48];
    if max_ext >= 0x8000_0004 {
        for (i, leaf) in [0x8000_0002u32, 0x8000_0003, 0x8000_0004].iter().enumerate() {
            let (a, b, c, d) = cpuid(*leaf, 0);
            let off = i * 16;
            brand[off..off + 4].copy_from_slice(&a.to_le_bytes());
            brand[off + 4..off + 8].copy_from_slice(&b.to_le_bytes());
            brand[off + 8..off + 12].copy_from_slice(&c.to_le_bytes());
            brand[off + 12..off + 16].copy_from_slice(&d.to_le_bytes());
        }
    }

    let (_, _, _, d_ext) = cpuid(0x8000_0001, 0);
    let has_syscall = (d_ext & (1 << 11)) != 0;
    let has_nx = (d_ext & (1 << 20)) != 0;
    let has_1g_pages = (d_ext & (1 << 26)) != 0;

    let phys_addr_bits = if max_ext >= 0x8000_0008 {
        let (a8, _, _, _) = cpuid(0x8000_0008, 0);
        let bits = a8 & 0xFF;
        if bits >= 32 && bits <= 52 { bits } else { 46 }
    } else {
        46
    };

    HAS_FXSR.store(has_fxsr, Ordering::Relaxed);
    HAS_SSE2.store(has_fxsr && has_sse2, Ordering::Relaxed);
    HAS_PAT_WC.store(has_pat, Ordering::Relaxed);
    HAS_RDRAND.store(has_rdrand, Ordering::Relaxed);
    HAS_RDSEED.store(has_rdseed, Ordering::Relaxed);
    SMAP_ACTIVE.store(has_smap, Ordering::Relaxed);

    enable_cpu_controls(has_fxsr, has_smep, has_smap, has_umip, has_nx, has_syscall, has_pat);

    CpuFeatures {
        has_apic,
        has_x2apic,
        has_smep,
        has_smap,
        has_umip,
        has_rdrand,
        has_rdseed,
        has_nx,
        has_syscall,
        has_fxsr,
        has_sse2,
        has_pat,
        has_1g_pages,
        phys_addr_bits,
        vendor,
        brand,
    }
}

/// Enable modern x86_64 execution & security controls on the calling CPU core (BSP or AP).
/// Also configures `IA32_PAT` entry `PA4 = 0x01` (Write-Combining) for high-bandwidth GPU VRAM bursts.
pub fn enable_cpu_controls(
    has_fxsr: bool,
    has_smep: bool,
    has_smap: bool,
    has_umip: bool,
    has_nx: bool,
    has_syscall: bool,
    has_pat: bool,
) {
    unsafe {
        // CR0: enable WP (bit 16), MP (bit 1), clear EM (bit 2) & TS (bit 3)
        let mut cr0: u64;
        asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
        cr0 |= (1 << 16) | (1 << 1);
        cr0 &= !((1 << 2) | (1 << 3));
        asm!("mov cr0, {}", in(reg) cr0, options(nostack));

        // CR4: enable OSFXSR (bit 9), OSXMMEXCPT (bit 10), PGE (bit 7),
        //      UMIP (bit 11), SMEP (bit 20), SMAP (bit 21)
        let mut cr4: u64;
        asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
        if has_fxsr {
            cr4 |= (1 << 9) | (1 << 10);
        }
        cr4 |= 1 << 7;
        if has_umip {
            cr4 |= 1 << 11;
        }
        if has_smep {
            cr4 |= 1 << 20;
        }
        if has_smap {
            cr4 |= 1 << 21;
        }
        asm!("mov cr4, {}", in(reg) cr4, options(nostack));
        if has_smap {
            asm!("clac", options(nomem, nostack));
        }

        // EFER: NXE (bit 11) + SCE (bit 0)
        let mut efer = rdmsr(MSR_EFER);
        if has_nx {
            efer |= 1 << 11;
        }
        if has_syscall {
            efer |= 1 << 0;
        }
        wrmsr(MSR_EFER, efer);

        // IA32_PAT: set PA4 (bits 32..39, selected by 4K PTE PAT=1,PCD=0,PWT=0) to Write-Combining (0x01)
        if has_pat {
            let mut pat = rdmsr(MSR_IA32_PAT);
            pat = (pat & !(0xFFu64 << 32)) | (0x01u64 << 32);
            wrmsr(MSR_IA32_PAT, pat);
        }
    }
}

/// Calibrate TSC ticks per microsecond using PIT Channel 2 (5 ms rising-edge gate)
/// with CPUID leaf 0x16 fallback. Safe to call early in boot before LAPIC init.
pub fn calibrate_tsc() -> u64 {
    let mut per_us: u64 = 0;

    unsafe {
        // 1. Gate off PIT channel 2 & speaker so output drops cleanly on Intel PCH
        let port61_init = inb(0x61);
        outb(0x61, port61_init & !0x03);
        io_wait();

        // 2. Program PIT Channel 2, lobyte/hibyte, mode 0 (interrupt on terminal count)
        //    5 ms at 1,193,182 Hz = 5,966 ticks
        outb(0x43, 0xB0);
        let pit_count: u16 = 5_966;
        outb(0x42, (pit_count & 0xFF) as u8);
        outb(0x42, (pit_count >> 8) as u8);

        // 3. Start countdown via rising edge on port 0x61 bit 0
        let t0 = rdtsc();
        outb(0x61, (port61_init & !0x02) | 0x01);

        let mut guard = 0u32;
        while (inb(0x61) & 0x20) == 0 && guard < 40_000_000 {
            guard += 1;
            core::hint::spin_loop();
        }
        let t1 = rdtsc();

        // Restore gate off
        outb(0x61, port61_init & !0x03);

        if guard < 40_000_000 && t1 > t0 {
            let measured = (t1 - t0) / 5_000;
            if (50..=10_000).contains(&measured) {
                per_us = measured;
            }
        }
    }

    if per_us == 0 {
        // Fallback: CPUID leaf 0x16 Processor Base Frequency (MHz == ticks/us)
        let (max_leaf, _, _, _) = cpuid(0, 0);
        if max_leaf >= 0x16 {
            let (base_mhz, _, _, _) = cpuid(0x16, 0);
            let mhz = (base_mhz & 0xFFFF) as u64;
            if (100..=10_000).contains(&mhz) {
                per_us = mhz;
            }
        }
    }

    if per_us == 0 {
        per_us = 2_000; // Safe 2.0 GHz default
    }

    TSC_PER_US.store(per_us, Ordering::Relaxed);
    per_us
}

#[inline]
pub fn tsc_per_us() -> u64 {
    let v = TSC_PER_US.load(Ordering::Relaxed);
    if v != 0 { v } else { 2_000 }
}

#[inline]
pub fn ticks_for_us(us: u64) -> u64 {
    us.saturating_mul(tsc_per_us())
}

/// Real wall-clock calibrated busy wait in microseconds (lock-free, IRQ-safe).
#[inline]
pub fn busy_wait_us(us: u64) {
    let start = rdtsc();
    let wait = ticks_for_us(us);
    while rdtsc().wrapping_sub(start) < wait {
        core::hint::spin_loop();
    }
}

/// Real wall-clock calibrated busy wait in milliseconds (lock-free, IRQ-safe).
#[inline]
pub fn busy_wait_ms(ms: u64) {
    busy_wait_us(ms.saturating_mul(1_000));
}

/// Monotonic wall-clock timeout backed by calibrated TSC (zero I/O port traffic).
#[derive(Clone, Copy)]
pub struct Timeout {
    start: u64,
    limit: u64,
}

impl Timeout {
    #[inline]
    pub fn from_us(us: u64) -> Self {
        Self {
            start: rdtsc(),
            limit: ticks_for_us(us),
        }
    }

    #[inline]
    pub fn from_ms(ms: u64) -> Self {
        Self::from_us(ms.saturating_mul(1_000))
    }

    #[inline]
    pub fn expired(&self) -> bool {
        rdtsc().wrapping_sub(self.start) >= self.limit
    }
}
