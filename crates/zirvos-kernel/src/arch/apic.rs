//! ACPI MADT discovery, Legacy 8259 PIC masking, Local APIC + LAPIC/PIT Timer.
//!
//! Configures a clean 100 Hz (10 ms) preemptive scheduler tick using the Local APIC
//! timer calibrated against the PIT (with automatic PIT fallback if APIC is absent).

use alloc::vec::Vec;
use crate::arch::idt::{
    IRQ_BASE, IRQ_KEYBOARD_VECTOR, IRQ_MOUSE_VECTOR, IRQ_SERIAL_VECTOR, IRQ_SPURIOUS_VECTOR,
    IRQ_TIMER_VECTOR,
};
use crate::arch::{inb, io_wait, outb, rdmsr, MSR_APIC_BASE};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Scheduler tick frequency in Hz (250 Hz = 4 ms per tick for high-FPS fluid UI & input).
pub const TICK_HZ: u64 = 250;
/// Nanoseconds elapsed per scheduler tick.
pub const NS_PER_TICK: u64 = 1_000_000_000 / TICK_HZ;

static LAPIC_VIRT: AtomicU64 = AtomicU64::new(0);
static USING_LAPIC: AtomicBool = AtomicBool::new(false);

// Local APIC register offsets
const LAPIC_ID: usize = 0x020;
const LAPIC_EOI: usize = 0x0B0;
const LAPIC_SVR: usize = 0x0F0;
const LAPIC_ICR_LOW: usize = 0x300;
const LAPIC_ICR_HIGH: usize = 0x310;
const LAPIC_LVT_TIMER: usize = 0x320;
const LAPIC_TIMER_INIT_COUNT: usize = 0x380;
const LAPIC_TIMER_CURR_COUNT: usize = 0x390;
const LAPIC_TIMER_DIV: usize = 0x3E0;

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

#[derive(Debug, Clone)]
pub struct ApicInfo {
    pub lapic_phys: u64,
    pub lapic_id: u32,
    pub ioapic_phys: Option<u64>,
    pub using_lapic_timer: bool,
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

/// Parse ACPI RSDP -> XSDT/RSDT -> MADT ("APIC") to locate Local APIC, IOAPIC, and all CPU LAPIC IDs.
fn parse_madt(rsdp_phys: u64, hhdm: u64) -> (Option<u64>, Option<u64>, Vec<u32>) {
    if rsdp_phys == 0 {
        return (None, None, Vec::new());
    }
    unsafe {
        let rsdp = &*((hhdm + rsdp_phys) as *const Rsdp2);
        if &rsdp.signature != b"RSD PTR " {
            return (None, None, Vec::new());
        }

        let madt_phys = if rsdp.revision >= 2 && rsdp.xsdt_addr != 0 {
            find_sdt_entry_64(rsdp.xsdt_addr, hhdm, b"APIC")
        } else if rsdp.rsdt_addr != 0 {
            find_sdt_entry_32(rsdp.rsdt_addr as u64, hhdm, b"APIC")
        } else {
            None
        };

        let Some(madt_p) = madt_phys else {
            return (None, None, Vec::new());
        };
        let madt = &*((hhdm + madt_p) as *const MadtHeader);
        let lapic_addr = madt.lapic_addr as u64;
        let total_len = madt.hdr.length as usize;
        let base_ptr = (hhdm + madt_p) as *const u8;
        let mut offset = core::mem::size_of::<MadtHeader>();
        let mut ioapic_addr = None;
        let mut cpus = Vec::new();

        while offset + 2 <= total_len {
            let entry_type = *base_ptr.add(offset);
            let entry_len = *base_ptr.add(offset + 1) as usize;
            if entry_len < 2 || offset + entry_len > total_len {
                break;
            }
            if entry_type == 0 && entry_len >= 8 {
                // Processor Local APIC: apic_id at +3, flags at +4 (bit 0 = enabled, bit 1 = online-capable)
                let apic_id = *base_ptr.add(offset + 3) as u32;
                let flags = core::ptr::read_unaligned(base_ptr.add(offset + 4) as *const u32);
                if (flags & 0x3) != 0 {
                    cpus.push(apic_id);
                }
            } else if entry_type == 1 && entry_len >= 12 {
                // I/O APIC structure: addr at offset +4
                let addr = core::ptr::read_unaligned(base_ptr.add(offset + 4) as *const u32);
                ioapic_addr = Some(addr as u64);
            }
            offset += entry_len;
        }

        (Some(lapic_addr), ioapic_addr, cpus)
    }
}

unsafe fn find_sdt_entry_64(xsdt_phys: u64, hhdm: u64, sig: &[u8; 4]) -> Option<u64> {
    let hdr = &*((hhdm + xsdt_phys) as *const SdtHeader);
    let entries_bytes = (hdr.length as usize).saturating_sub(core::mem::size_of::<SdtHeader>());
    let count = entries_bytes / 8;
    let base = (hhdm + xsdt_phys + core::mem::size_of::<SdtHeader>() as u64) as *const u64;
    for i in 0..count {
        let addr = core::ptr::read_unaligned(base.add(i));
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
        let entry_hdr = &*((hhdm + addr) as *const SdtHeader);
        if &entry_hdr.signature == sig {
            return Some(addr);
        }
    }
    None
}

#[inline]
unsafe fn lapic_read(offset: usize) -> u32 {
    let base = LAPIC_VIRT.load(Ordering::Relaxed);
    core::ptr::read_volatile((base as usize + offset) as *const u32)
}

#[inline]
unsafe fn lapic_write(offset: usize, val: u32) {
    let base = LAPIC_VIRT.load(Ordering::Relaxed);
    core::ptr::write_volatile((base as usize + offset) as *mut u32, val);
}

/// Calibrate the Local APIC timer for ~10 ms using PIT channel 2 one-shot.
unsafe fn calibrate_lapic_10ms() -> u32 {
    // PIT channel 2 gate enable (port 0x61), speaker off
    let port61 = inb(0x61);
    outb(0x61, (port61 & !0x02) | 0x01);
    // Channel 2, lobyte/hibyte, mode 0 (one-shot)
    outb(0x43, 0xB0);
    // 10 ms at 1,193,182 Hz = 11,932 ticks
    let pit_count: u16 = 11_932;
    outb(0x42, (pit_count & 0xFF) as u8);
    outb(0x42, (pit_count >> 8) as u8);

    // Start LAPIC timer from 0xFFFF_FFFF with divider = 16
    lapic_write(LAPIC_TIMER_DIV, 0x3);
    lapic_write(LAPIC_LVT_TIMER, 1 << 16); // masked during calibration
    lapic_write(LAPIC_TIMER_INIT_COUNT, 0xFFFF_FFFF);

    // Wait for PIT channel 2 output bit (bit 5 of port 0x61) to go high
    let mut guard = 0u32;
    while (inb(0x61) & 0x20) == 0 && guard < 10_000_000 {
        guard += 1;
        core::hint::spin_loop();
    }

    let remaining = lapic_read(LAPIC_TIMER_CURR_COUNT);
    lapic_write(LAPIC_TIMER_INIT_COUNT, 0);

    let elapsed = 0xFFFF_FFFFu32.saturating_sub(remaining);
    if elapsed < 1000 {
        // Fallback default for fast emulators where PIT channel 2 didn't toggle
        100_000
    } else {
        elapsed
    }
}

/// Route an IOAPIC Global System Interrupt (`gsi`) to `vector` on `lapic_id`.
unsafe fn ioapic_route_irq(ioapic_phys: u64, hhdm: u64, gsi: u8, vector: u8, lapic_id: u32) {
    let regsel = (hhdm + ioapic_phys) as *mut u32;
    let iowin = (hhdm + ioapic_phys + 0x10) as *mut u32;
    let low_reg = 0x10u32 + (gsi as u32) * 2;
    let high_reg = low_reg + 1;

    // High 32 bits: destination LAPIC ID in bits 24..31
    core::ptr::write_volatile(regsel, high_reg);
    core::ptr::write_volatile(iowin, lapic_id << 24);

    // Low 32 bits: vector, fixed delivery mode (0), physical dest (0), active-high (0), edge (0), unmasked (0)
    core::ptr::write_volatile(regsel, low_reg);
    core::ptr::write_volatile(iowin, vector as u32);
}

/// Initialize APIC/PIC interrupt controller and start the 100 Hz periodic scheduler timer.
pub fn init(rsdp_phys: u64, hhdm: u64, has_apic: bool) -> ApicInfo {
    let (madt_lapic, ioapic_phys, mut cpu_lapic_ids) = parse_madt(rsdp_phys, hhdm);
    let msr_lapic = unsafe { rdmsr(MSR_APIC_BASE) & 0xFFFF_F000 };
    let lapic_phys = madt_lapic.unwrap_or(if msr_lapic != 0 { msr_lapic } else { 0xFEE0_0000 });

    if has_apic && lapic_phys != 0 {
        init_pic(false, ioapic_phys.is_none());

        let lapic_virt = hhdm + lapic_phys;
        LAPIC_VIRT.store(lapic_virt, Ordering::Relaxed);

        unsafe {
            lapic_write(LAPIC_SVR, (1 << 8) | (IRQ_SPURIOUS_VECTOR as u32));
            let lapic_id = lapic_read(LAPIC_ID) >> 24;
            if cpu_lapic_ids.is_empty() {
                cpu_lapic_ids.push(lapic_id);
            }

            // Route PS/2 Keyboard (IRQ1), COM1 Serial RX (IRQ4), and PS/2 Mouse (IRQ12) via IOAPIC
            if let Some(ioapic) = ioapic_phys {
                ioapic_route_irq(ioapic, hhdm, 1, IRQ_KEYBOARD_VECTOR, lapic_id);
                ioapic_route_irq(ioapic, hhdm, 4, IRQ_SERIAL_VECTOR, lapic_id);
                ioapic_route_irq(ioapic, hhdm, 12, IRQ_MOUSE_VECTOR, lapic_id);
            }

            let ticks_per_10ms = calibrate_lapic_10ms();
            let ticks_per_tick = ((ticks_per_10ms as u64 * 100) / TICK_HZ).max(1000) as u32;
            lapic_write(LAPIC_TIMER_DIV, 0x3);
            lapic_write(LAPIC_LVT_TIMER, (1 << 17) | (IRQ_TIMER_VECTOR as u32));
            lapic_write(LAPIC_TIMER_INIT_COUNT, ticks_per_tick);

            USING_LAPIC.store(true, Ordering::Relaxed);
            ApicInfo {
                lapic_phys,
                lapic_id,
                ioapic_phys,
                using_lapic_timer: true,
                cpu_lapic_ids,
            }
        }
    } else {
        init_pic(true, true);
        init_pit(TICK_HZ as u32);
        USING_LAPIC.store(false, Ordering::Relaxed);
        if cpu_lapic_ids.is_empty() {
            cpu_lapic_ids.push(0);
        }
        ApicInfo {
            lapic_phys: 0,
            lapic_id: 0,
            ioapic_phys,
            using_lapic_timer: false,
            cpu_lapic_ids,
        }
    }
}

/// Enable the Local APIC on an Application Processor (AP).
pub fn enable_on_ap() -> u32 {
    if !USING_LAPIC.load(Ordering::Relaxed) {
        return 0;
    }
    unsafe {
        lapic_write(LAPIC_SVR, (1 << 8) | (IRQ_SPURIOUS_VECTOR as u32));
        lapic_read(LAPIC_ID) >> 24
    }
}

/// Send an INIT IPI to target Local APIC ID.
pub fn send_init_ipi(target_lapic_id: u32) {
    if !USING_LAPIC.load(Ordering::Relaxed) {
        return;
    }
    unsafe {
        lapic_write(LAPIC_ICR_HIGH, target_lapic_id << 24);
        // Delivery Mode = INIT (101b = 0x500), Level = Assert (1 << 14)
        lapic_write(LAPIC_ICR_LOW, 0x0000_4500);
        wait_icr_idle();
    }
}

/// Send a Startup IPI (SIPI) to target Local APIC ID with 4 KiB page vector `vector_page`.
pub fn send_sipi(target_lapic_id: u32, vector_page: u8) {
    if !USING_LAPIC.load(Ordering::Relaxed) {
        return;
    }
    unsafe {
        lapic_write(LAPIC_ICR_HIGH, target_lapic_id << 24);
        // Delivery Mode = Startup (110b = 0x600) | vector page
        lapic_write(LAPIC_ICR_LOW, 0x0000_4600 | (vector_page as u32));
        wait_icr_idle();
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
