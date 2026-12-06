//! ACPI MADT discovery, Legacy 8259 PIC masking, Local APIC (xAPIC UC-MMIO + x2APIC MSR)
//! & IOAPIC IRQ routing (with MADT Type 2 Interrupt Source Overrides) + 250 Hz Timer.
//!
//! Configures a clean 250 Hz (4 ms) preemptive scheduler tick using the Local APIC
//! timer calibrated against PIT Channel 2 (with automatic PIT fallback if APIC is absent).

use alloc::vec::Vec;
use crate::arch::idt::{
    IRQ_BASE, IRQ_KEYBOARD_VECTOR, IRQ_MOUSE_VECTOR, IRQ_SERIAL_VECTOR, IRQ_SPURIOUS_VECTOR,
    IRQ_TIMER_VECTOR,
};
use crate::arch::{inb, io_wait, outb, rdmsr, wrmsr, MSR_APIC_BASE};
use crate::mm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Scheduler tick frequency in Hz (250 Hz = 4 ms per tick for high-FPS fluid UI & input).
pub const TICK_HZ: u64 = 250;
/// Nanoseconds elapsed per scheduler tick.
pub const NS_PER_TICK: u64 = 1_000_000_000 / TICK_HZ;

static LAPIC_VIRT: AtomicU64 = AtomicU64::new(0);
static USING_LAPIC: AtomicBool = AtomicBool::new(false);
static USING_X2APIC: AtomicBool = AtomicBool::new(false);

// Local APIC register offsets (x2APIC MSR = 0x800 + (offset >> 4))
const LAPIC_ID: usize = 0x020;
const LAPIC_TPR: usize = 0x080;
const LAPIC_EOI: usize = 0x0B0;
const LAPIC_SVR: usize = 0x0F0;
const LAPIC_ICR_LOW: usize = 0x300;
const LAPIC_ICR_HIGH: usize = 0x310;
const LAPIC_LVT_TIMER: usize = 0x320;
const LAPIC_TIMER_INIT_COUNT: usize = 0x380;
const LAPIC_TIMER_CURR_COUNT: usize = 0x390;
const LAPIC_TIMER_DIV: usize = 0x3E0;

const X2APIC_MSR_BASE: u32 = 0x800;
const X2APIC_MSR_ICR: u32 = 0x830;

// ACPI minimal headers
#[repr(C, packed)]
struct Rsdp2 {
    signature: [u8; 8],
    checksum: u8,
    oem_id: [u8; 6],
    revision: u8,
    rsdt_addr: u32,
    length: u32,
    xsdt_addr: u64,
    ext_checksum: u8,
    _reserved: [u8; 3],
}

#[repr(C, packed)]
struct SdtHeader {
    signature: [u8; 4],
    length: u32,
    revision: u8,
    checksum: u8,
    oem_id: [u8; 6],
    oem_table_id: [u8; 8],
    oem_revision: u32,
    creator_id: u32,
    creator_revision: u32,
}

#[repr(C, packed)]
struct MadtHeader {
    hdr: SdtHeader,
    lapic_addr: u32,
    flags: u32,
}

#[derive(Debug, Clone, Copy)]
struct IsoOverride {
    gsi: u32,
    flags: u16,
}

struct MadtParsed {
    lapic_phys: Option<u64>,
    ioapic_phys: Option<u64>,
    ioapic_gsi_base: u32,
    cpus: Vec<u32>,
    isa_overrides: [IsoOverride; 16],
}

#[derive(Debug, Clone)]
pub struct ApicInfo {
    pub lapic_phys: u64,
    pub lapic_id: u32,
    pub ioapic_phys: Option<u64>,
    pub using_lapic_timer: bool,
    pub using_x2apic: bool,
    pub cpu_lapic_ids: Vec<u32>,
}

/// Remap legacy 8259 PIC to vectors 32..47 and mask all IRQs (or unmask specific ones).
pub fn init_pic(unmask_timer: bool, unmask_keyboard: bool) {
    unsafe {
        outb(0x20, 0x11);
        io_wait();
        outb(0xA0, 0x11);
        io_wait();
        outb(0x21, IRQ_BASE);
        io_wait();
        outb(0xA1, IRQ_BASE + 8);
        io_wait();
        outb(0x21, 4);
        io_wait();
        outb(0xA1, 2);
        io_wait();
        outb(0x21, 0x01);
        io_wait();
        outb(0xA1, 0x01);
        io_wait();

        let mut master_mask: u8 = 0xFF;
        if unmask_timer {
            master_mask &= !(1 << 0);
        }
        if unmask_keyboard {
            master_mask &= !(1 << 1);
        }
        outb(0x21, master_mask);
        outb(0xA1, 0xFF);
    }
}

/// Program legacy PIT channel 0 to `hz` Hz.
fn init_pit(hz: u32) {
    let divisor = (1_193_182u32 / hz).clamp(1, 65535) as u16;
    unsafe {
        outb(0x43, 0x36); // Channel 0, lobyte/hibyte, square wave
        outb(0x40, (divisor & 0xFF) as u8);
        outb(0x40, (divisor >> 8) as u8);
    }
}

/// Parse ACPI RSDP -> XSDT/RSDT -> MADT ("APIC") to locate Local APIC, primary IOAPIC
/// (`gsi_base == 0`), MADT Type 2 Interrupt Source Overrides, and all CPU LAPIC/x2APIC IDs.
fn parse_madt(rsdp_phys: u64, hhdm: u64) -> MadtParsed {
    let mut isa_overrides = [IsoOverride { gsi: 0, flags: 0 }; 16];
    for i in 0..16 {
        isa_overrides[i] = IsoOverride {
            gsi: i as u32,
            flags: 0,
        };
    }

    let empty = MadtParsed {
        lapic_phys: None,
        ioapic_phys: None,
        ioapic_gsi_base: 0,
        cpus: Vec::new(),
        isa_overrides,
    };

    if rsdp_phys == 0 {
        return empty;
    }

    unsafe {
        let rsdp = &*((hhdm + rsdp_phys) as *const Rsdp2);
        if &rsdp.signature != b"RSD PTR " {
            return empty;
        }

        let madt_phys = if rsdp.revision >= 2 && rsdp.xsdt_addr != 0 {
            find_sdt_entry_64(rsdp.xsdt_addr, hhdm, b"APIC")
        } else if rsdp.rsdt_addr != 0 {
            find_sdt_entry_32(rsdp.rsdt_addr as u64, hhdm, b"APIC")
        } else {
            None
        };

        let Some(madt_p) = madt_phys else {
            return empty;
        };
        let madt = &*((hhdm + madt_p) as *const MadtHeader);
        let mut lapic_addr = madt.lapic_addr as u64;
        let total_len = madt.hdr.length as usize;
        let base_ptr = (hhdm + madt_p) as *const u8;
        let mut offset = core::mem::size_of::<MadtHeader>();
        let mut ioapic_addr: Option<u64> = None;
        let mut ioapic_gsi_base = u32::MAX;
        let mut cpus = Vec::new();

        while offset + 2 <= total_len {
            let entry_type = *base_ptr.add(offset);
            let entry_len = *base_ptr.add(offset + 1) as usize;
            if entry_len < 2 || offset + entry_len > total_len {
                break;
            }
            match entry_type {
                0 if entry_len >= 8 => {
                    // Processor Local APIC: apic_id at +3, flags at +4 (bit 0 = enabled, bit 1 = online-capable)
                    let apic_id = *base_ptr.add(offset + 3) as u32;
                    let flags = core::ptr::read_unaligned(base_ptr.add(offset + 4) as *const u32);
                    if (flags & 0x3) != 0 && !cpus.contains(&apic_id) {
                        cpus.push(apic_id);
                    }
                }
                1 if entry_len >= 12 => {
                    // I/O APIC structure: addr at +4, gsi_base at +8.
                    // Always prefer the IOAPIC handling GSI 0 (legacy ISA IRQs 0..15).
                    let addr = core::ptr::read_unaligned(base_ptr.add(offset + 4) as *const u32) as u64;
                    let gsi_base = core::ptr::read_unaligned(base_ptr.add(offset + 8) as *const u32);
                    if gsi_base == 0 || ioapic_addr.is_none() || gsi_base < ioapic_gsi_base {
                        ioapic_addr = Some(addr);
                        ioapic_gsi_base = gsi_base;
                    }
                }
                2 if entry_len >= 10 => {
                    // Interrupt Source Override (ISO): bus(+2), source(+3), gsi(+4), flags(+8)
                    let bus = *base_ptr.add(offset + 2);
                    let source = *base_ptr.add(offset + 3) as usize;
                    let gsi = core::ptr::read_unaligned(base_ptr.add(offset + 4) as *const u32);
                    let flags = core::ptr::read_unaligned(base_ptr.add(offset + 8) as *const u16);
                    if bus == 0 && source < 16 {
                        isa_overrides[source] = IsoOverride { gsi, flags };
                    }
                }
                5 if entry_len >= 12 => {
                    // Local APIC 64-bit Address Override
                    lapic_addr = core::ptr::read_unaligned(base_ptr.add(offset + 4) as *const u64);
                }
                9 if entry_len >= 16 => {
                    // Processor Local x2APIC: x2apic_id at +4, flags at +8
                    let x2_id = core::ptr::read_unaligned(base_ptr.add(offset + 4) as *const u32);
                    let flags = core::ptr::read_unaligned(base_ptr.add(offset + 8) as *const u32);
                    if (flags & 0x3) != 0 && !cpus.contains(&x2_id) {
                        cpus.push(x2_id);
                    }
                }
                _ => {}
            }
            offset += entry_len;
        }

        MadtParsed {
            lapic_phys: Some(lapic_addr),
            ioapic_phys: ioapic_addr,
            ioapic_gsi_base: if ioapic_gsi_base == u32::MAX { 0 } else { ioapic_gsi_base },
            cpus,
            isa_overrides,
        }
    }
}

unsafe fn find_sdt_entry_64(xsdt_phys: u64, hhdm: u64, sig: &[u8; 4]) -> Option<u64> {
    let hdr = &*((hhdm + xsdt_phys) as *const SdtHeader);
    let entries_bytes = (hdr.length as usize).saturating_sub(core::mem::size_of::<SdtHeader>());
    let count = entries_bytes / 8;
    let base = (hhdm + xsdt_phys + core::mem::size_of::<SdtHeader>() as u64) as *const u64;
    for i in 0..count {
        let addr = core::ptr::read_unaligned(base.add(i));
        if addr == 0 {
            continue;
        }
        let entry_hdr = &*((hhdm + addr) as *const SdtHeader);
        if &entry_hdr.signature == sig {
            return Some(addr);
        }
    }
    None
}

unsafe fn find_sdt_entry_32(rsdt_phys: u64, hhdm: u64, sig: &[u8; 4]) -> Option<u64> {
    let hdr = &*((hhdm + rsdt_phys) as *const SdtHeader);
    let entries_bytes = (hdr.length as usize).saturating_sub(core::mem::size_of::<SdtHeader>());
    let count = entries_bytes / 4;
    let base = (hhdm + rsdt_phys + core::mem::size_of::<SdtHeader>() as u64) as *const u32;
    for i in 0..count {
        let addr = core::ptr::read_unaligned(base.add(i)) as u64;
        if addr == 0 {
            continue;
        }
        let entry_hdr = &*((hhdm + addr) as *const SdtHeader);
        if &entry_hdr.signature == sig {
            return Some(addr);
        }
    }
    None
}

#[inline]
unsafe fn lapic_read(offset: usize) -> u32 {
    if USING_X2APIC.load(Ordering::Relaxed) {
        rdmsr(X2APIC_MSR_BASE + (offset as u32 >> 4)) as u32
    } else {
        let base = LAPIC_VIRT.load(Ordering::Relaxed);
        core::ptr::read_volatile((base as usize + offset) as *const u32)
    }
}

#[inline]
unsafe fn lapic_write(offset: usize, val: u32) {
    if USING_X2APIC.load(Ordering::Relaxed) {
        wrmsr(X2APIC_MSR_BASE + (offset as u32 >> 4), val as u64);
    } else {
        let base = LAPIC_VIRT.load(Ordering::Relaxed);
        core::ptr::write_volatile((base as usize + offset) as *mut u32, val);
    }
}

#[inline]
unsafe fn current_lapic_id() -> u32 {
    let raw = lapic_read(LAPIC_ID);
    if USING_X2APIC.load(Ordering::Relaxed) {
        raw
    } else {
        raw >> 24
    }
}

/// Calibrate the Local APIC timer for ~10 ms using PIT channel 2 one-shot (rising-edge gated).
unsafe fn calibrate_lapic_10ms() -> u32 {
    // 1. Disable PIT channel 2 gate & speaker first so output drops low cleanly on real Intel PCH
    let port61_init = inb(0x61);
    outb(0x61, port61_init & !0x03);
    io_wait();
    // 2. Program Channel 2, lobyte/hibyte, mode 0 (interrupt on terminal count)
    outb(0x43, 0xB0);
    // 10 ms at 1,193,182 Hz = 11,932 ticks
    let pit_count: u16 = 11_932;
    outb(0x42, (pit_count & 0xFF) as u8);
    outb(0x42, (pit_count >> 8) as u8);

    // 3. Arm LAPIC timer from 0xFFFF_FFFF with divider = 16
    lapic_write(LAPIC_TIMER_DIV, 0x3);
    lapic_write(LAPIC_LVT_TIMER, 1 << 16); // masked during calibration
    lapic_write(LAPIC_TIMER_INIT_COUNT, 0xFFFF_FFFF);

    // 4. Raise PIT channel 2 gate (bit 0) to start the 10 ms countdown
    outb(0x61, (port61_init & !0x02) | 0x01);

    // 5. Wait for PIT channel 2 output bit (bit 5 of port 0x61) to go high
    let mut guard = 0u32;
    while (inb(0x61) & 0x20) == 0 && guard < 20_000_000 {
        guard += 1;
        core::hint::spin_loop();
    }

    let remaining = lapic_read(LAPIC_TIMER_CURR_COUNT);
    lapic_write(LAPIC_TIMER_INIT_COUNT, 0);
    // Restore gate off
    outb(0x61, port61_init & !0x03);

    let elapsed = 0xFFFF_FFFFu32.saturating_sub(remaining);
    if elapsed < 1000 {
        // Fallback default for fast emulators where PIT channel 2 didn't toggle
        100_000
    } else {
        elapsed
    }
}

#[inline]
unsafe fn ioapic_read(ioapic_virt: u64, reg: u32) -> u32 {
    let regsel = ioapic_virt as *mut u32;
    let iowin = (ioapic_virt + 0x10) as *const u32;
    core::ptr::write_volatile(regsel, reg);
    core::ptr::read_volatile(iowin)
}

#[inline]
unsafe fn ioapic_write(ioapic_virt: u64, reg: u32, val: u32) {
    let regsel = ioapic_virt as *mut u32;
    let iowin = (ioapic_virt + 0x10) as *mut u32;
    core::ptr::write_volatile(regsel, reg);
    core::ptr::write_volatile(iowin, val);
}

/// Route an ISA IRQ through the IOAPIC honoring MADT Type 2 Interrupt Source Override flags.
unsafe fn ioapic_route_isa_irq(
    ioapic_virt: u64,
    ioapic_gsi_base: u32,
    iso: IsoOverride,
    vector: u8,
    lapic_id: u32,
) {
    if iso.gsi < ioapic_gsi_base {
        return;
    }
    let pin = iso.gsi - ioapic_gsi_base;
    let max_redir = (ioapic_read(ioapic_virt, 0x01) >> 16) & 0xFF;
    if pin > max_redir {
        return;
    }

    let low_reg = 0x10u32 + pin * 2;
    let high_reg = low_reg + 1;

    // Decode ACPI MADT MPS INTI flags:
    // bits 0..=1: polarity (00=bus default active-high, 01=active-high, 11=active-low)
    // bits 2..=3: trigger  (00=bus default edge,        01=edge,        11=level)
    let mut low_val = vector as u32;
    if (iso.flags & 0x03) == 0x03 {
        low_val |= 1 << 13; // Active Low
    }
    if ((iso.flags >> 2) & 0x03) == 0x03 {
        low_val |= 1 << 15; // Level Triggered
    }

    // Program masked first, write high destination, then unmask cleanly
    ioapic_write(ioapic_virt, low_reg, low_val | (1 << 16));
    ioapic_write(ioapic_virt, high_reg, (lapic_id & 0xFF) << 24);
    ioapic_write(ioapic_virt, low_reg, low_val);
}

/// Initialize APIC/PIC interrupt controller and start the 250 Hz periodic scheduler timer.
pub fn init(rsdp_phys: u64, hhdm: u64, has_apic: bool) -> ApicInfo {
    let mut madt = parse_madt(rsdp_phys, hhdm);
    let msr_val = unsafe { rdmsr(MSR_APIC_BASE) };
    let x2apic_active = (msr_val & (1 << 10)) != 0;
    let msr_lapic = msr_val & 0xFFFF_F000;
    let lapic_phys = madt
        .lapic_phys
        .unwrap_or(if msr_lapic != 0 { msr_lapic } else { 0xFEE0_0000 });

    if has_apic && (x2apic_active || lapic_phys != 0) {
        init_pic(false, madt.ioapic_phys.is_none());

        USING_X2APIC.store(x2apic_active, Ordering::SeqCst);

        if !x2apic_active {
            // Ensure LAPIC global enable bit (bit 11) is set in IA32_APIC_BASE
            if (msr_val & (1 << 11)) == 0 {
                unsafe { wrmsr(MSR_APIC_BASE, msr_val | (1 << 11)) };
            }
            // Map Local APIC registers strictly Uncacheable (UC) in dedicated MMIO arena!
            let lapic_virt = mm::map_mmio_uc(lapic_phys, 4096).unwrap_or(hhdm + lapic_phys);
            LAPIC_VIRT.store(lapic_virt, Ordering::SeqCst);
        }

        unsafe {
            // Clear Task Priority Register (TPR = 0) so stale UEFI TPL never masks IRQs 32..47!
            lapic_write(LAPIC_TPR, 0);
            // Enable Local APIC via Spurious Interrupt Vector Register (bit 8)
            lapic_write(LAPIC_SVR, (1 << 8) | (IRQ_SPURIOUS_VECTOR as u32));
            let lapic_id = current_lapic_id();
            if madt.cpus.is_empty() {
                madt.cpus.push(lapic_id);
            }

            // Route PS/2 Keyboard (IRQ1), COM1 Serial RX (IRQ4), and PS/2 Mouse (IRQ12) via UC-mapped IOAPIC
            if let Some(ioapic_phys) = madt.ioapic_phys {
                let ioapic_virt = mm::map_mmio_uc(ioapic_phys, 4096).unwrap_or(hhdm + ioapic_phys);
                ioapic_route_isa_irq(
                    ioapic_virt,
                    madt.ioapic_gsi_base,
                    madt.isa_overrides[1],
                    IRQ_KEYBOARD_VECTOR,
                    lapic_id,
                );
                ioapic_route_isa_irq(
                    ioapic_virt,
                    madt.ioapic_gsi_base,
                    madt.isa_overrides[4],
                    IRQ_SERIAL_VECTOR,
                    lapic_id,
                );
                ioapic_route_isa_irq(
                    ioapic_virt,
                    madt.ioapic_gsi_base,
                    madt.isa_overrides[12],
                    IRQ_MOUSE_VECTOR,
                    lapic_id,
                );
            }

            let ticks_per_10ms = calibrate_lapic_10ms();
            let ticks_per_tick = ((ticks_per_10ms as u64 * 100) / TICK_HZ).max(1000) as u32;
            lapic_write(LAPIC_TIMER_DIV, 0x3);
            lapic_write(LAPIC_LVT_TIMER, (1 << 17) | (IRQ_TIMER_VECTOR as u32));
            lapic_write(LAPIC_TIMER_INIT_COUNT, ticks_per_tick);

            USING_LAPIC.store(true, Ordering::SeqCst);
            ApicInfo {
                lapic_phys,
                lapic_id,
                ioapic_phys: madt.ioapic_phys,
                using_lapic_timer: true,
                using_x2apic: x2apic_active,
                cpu_lapic_ids: madt.cpus,
            }
        }
    } else {
        init_pic(true, true);
        init_pit(TICK_HZ as u32);
        USING_LAPIC.store(false, Ordering::SeqCst);
        USING_X2APIC.store(false, Ordering::SeqCst);
        if madt.cpus.is_empty() {
            madt.cpus.push(0);
        }
        ApicInfo {
            lapic_phys: 0,
            lapic_id: 0,
            ioapic_phys: madt.ioapic_phys,
            using_lapic_timer: false,
            using_x2apic: false,
            cpu_lapic_ids: madt.cpus,
        }
    }
}

/// Enable the Local APIC on an Application Processor (AP).
pub fn enable_on_ap() -> u32 {
    if !USING_LAPIC.load(Ordering::Relaxed) {
        return 0;
    }
    unsafe {
        if USING_X2APIC.load(Ordering::Relaxed) {
            let msr = rdmsr(MSR_APIC_BASE);
            wrmsr(MSR_APIC_BASE, msr | (1 << 11) | (1 << 10));
        }
        lapic_write(LAPIC_TPR, 0);
        lapic_write(LAPIC_SVR, (1 << 8) | (IRQ_SPURIOUS_VECTOR as u32));
        current_lapic_id()
    }
}

/// Send an INIT IPI to target Local APIC ID.
pub fn send_init_ipi(target_lapic_id: u32) {
    if !USING_LAPIC.load(Ordering::Relaxed) {
        return;
    }
    unsafe {
        if USING_X2APIC.load(Ordering::Relaxed) {
            wrmsr(X2APIC_MSR_ICR, ((target_lapic_id as u64) << 32) | 0x0000_4500);
        } else {
            lapic_write(LAPIC_ICR_HIGH, target_lapic_id << 24);
            // Delivery Mode = INIT (101b = 0x500), Level = Assert (1 << 14)
            lapic_write(LAPIC_ICR_LOW, 0x0000_4500);
            wait_icr_idle();
        }
    }
}

/// Send a Startup IPI (SIPI) to target Local APIC ID with 4 KiB page vector `vector_page`.
pub fn send_sipi(target_lapic_id: u32, vector_page: u8) {
    if !USING_LAPIC.load(Ordering::Relaxed) {
        return;
    }
    unsafe {
        let cmd = 0x0000_4600u64 | (vector_page as u64);
        if USING_X2APIC.load(Ordering::Relaxed) {
            wrmsr(X2APIC_MSR_ICR, ((target_lapic_id as u64) << 32) | cmd);
        } else {
            lapic_write(LAPIC_ICR_HIGH, target_lapic_id << 24);
            lapic_write(LAPIC_ICR_LOW, cmd as u32);
            wait_icr_idle();
        }
    }
}

unsafe fn wait_icr_idle() {
    let mut guard = 0u32;
    while (lapic_read(LAPIC_ICR_LOW) & (1 << 12)) != 0 && guard < 100_000 {
        guard += 1;
        core::hint::spin_loop();
    }
}

/// Signal End-Of-Interrupt for the given vector.
#[inline]
pub fn eoi(vector: u8) {
    if USING_LAPIC.load(Ordering::Relaxed) {
        unsafe { lapic_write(LAPIC_EOI, 0) };
    } else {
        unsafe {
            if vector >= IRQ_BASE + 8 {
                outb(0xA0, 0x20);
            }
            outb(0x20, 0x20);
        }
    }
}
