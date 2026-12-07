//! x86_64 SMP (Symmetric Multi-Processing) Multi-Core CPU Bring-Up.
//!
//! Wakes all Application Processors (APs) discovered via ACPI MADT using
//! Intel MP INIT-SIPI-SIPI protocol and a 16-bit -> 32-bit -> 64-bit trampoline
//! placed at physical address `0x8000`.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use crate::arch::{self, apic, enable_cpu_controls, gdt, idt, write_cr3, CpuFeatures, Timeout};
use crate::mm::{frame, kernel_pml4_phys, phys_to_virt};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use zirvos_abi::PAGE_SIZE;

pub const MAX_CPUS: usize = 32;

const TRAMPOLINE_PHYS: u64 = 0x8000;
const TRAMPOLINE_VECTOR_PAGE: u8 = (TRAMPOLINE_PHYS / PAGE_SIZE) as u8;
const MAILBOX_PHYS: u64 = 0x8F00;

#[repr(C)]
struct ApMailbox {
    pml4_32: u32,
    _pad0: u32,
    stack_top: u64,
    entry_virt: u64,
    cpu_index: u64,
    started: AtomicU32,
}

static CPUS_DETECTED: AtomicU32 = AtomicU32::new(1);
static CPUS_ONLINE: AtomicU32 = AtomicU32::new(1);
static AP_FEATURES_READY: AtomicBool = AtomicBool::new(false);
static mut AP_FEATURES: (bool, bool, bool, bool, bool, bool, bool) =
    (false, false, false, false, false, false, false);

// 16-bit Real Mode -> 32-bit Protected Mode -> 64-bit Long Mode AP trampoline
// assembled via NASM from `asm/ap_trampoline.asm`.
extern "C" {
    static ap_trampoline_start: u8;
    static ap_trampoline_end: u8;
}

/// 64-bit Rust entry point executed by every waking Application Processor (AP).
extern "C" fn ap_rust_entry(_cpu_idx: u64) -> ! {
    // 1. Switch to full 64-bit kernel PML4 and enable modern CPU features
    unsafe {
        write_cr3(kernel_pml4_phys());
    }
    if AP_FEATURES_READY.load(Ordering::Acquire) {
        let (fxsr, smep, smap, umip, nx, syscall, pat) = unsafe { AP_FEATURES };
        enable_cpu_controls(fxsr, smep, smap, umip, nx, syscall, pat);
    }

    // 2. Load shared 64-bit kernel GDT & IDT and enable this core's Local APIC
    gdt::load_kernel_segments_on_ap();
    idt::load_on_ap();
    let _lapic_id = apic::enable_on_ap();
    crate::syscall::init();

    // 3. Signal BSP that this CPU core is online
    CPUS_ONLINE.fetch_add(1, Ordering::SeqCst);
    unsafe {
        let mailbox = &*(phys_to_virt(MAILBOX_PHYS) as *const ApMailbox);
        mailbox.started.store(1, Ordering::Release);
    }

    // 4. Enter low-power SMP idle loop (ready for future IPI / work-stealing dispatch)
    crate::arch::enable_interrupts();
    loop {
        crate::arch::hlt();
    }
}

/// Wake all Application Processors discovered in ACPI MADT.
pub fn init(bsp_lapic_id: u32, cpu_lapic_ids: &[u32], features: &CpuFeatures) -> (u32, u32) {
    let detected = (cpu_lapic_ids.len() as u32).max(1).min(MAX_CPUS as u32);
    CPUS_DETECTED.store(detected, Ordering::Relaxed);
    CPUS_ONLINE.store(1, Ordering::Relaxed);

    if detected <= 1 {
        return (1, 1);
    }

    unsafe {
        AP_FEATURES = (
            features.has_fxsr,
            features.has_smep,
            features.has_smap,
            features.has_umip,
            features.has_nx,
            features.has_syscall,
            features.has_pat,
        );
    }
    AP_FEATURES_READY.store(true, Ordering::Release);

    // Prepare a <4 GiB copy of the kernel PML4 so 32-bit AP startup can load CR3 safely even on >4 GiB RAM!
    let k_pml4 = kernel_pml4_phys();
    let pml4_low_phys = if k_pml4 < 0x1_0000_0000 {
        k_pml4
    } else {
        let Some(low) = frame::alloc_zeroed_frame_below_4g() else {
            return (detected, 1);
        };
        unsafe {
            core::ptr::copy_nonoverlapping(
                phys_to_virt(k_pml4) as *const u8,
                phys_to_virt(low) as *mut u8,
                PAGE_SIZE as usize,
            );
        }
        low
    };

    // Copy 16/32/64-bit trampoline to physical 0x8000
    let start_ptr = core::ptr::addr_of!(ap_trampoline_start) as usize;
    let end_ptr = core::ptr::addr_of!(ap_trampoline_end) as usize;
    let tramp_len = end_ptr.saturating_sub(start_ptr);
    if tramp_len == 0 || tramp_len > 0xE00 {
        return (detected, 1);
    }
    unsafe {
        core::ptr::copy_nonoverlapping(
            start_ptr as *const u8,
            phys_to_virt(TRAMPOLINE_PHYS) as *mut u8,
            tramp_len,
        );
    }

    let mut cpu_idx = 1u64;
    let mut ap_stacks: Vec<Box<[u8]>> = Vec::new();

    for &lapic_id in cpu_lapic_ids {
        if lapic_id == bsp_lapic_id || (cpu_idx as usize) >= MAX_CPUS {
            continue;
        }

        // Allocate a dedicated 16 KiB Ring-0 stack for this AP and leak ownership permanently
        let mut stack = vec![0u8; 16 * 1024].into_boxed_slice();
        let stack_top = (stack.as_mut_ptr() as u64 + stack.len() as u64) & !0xF;
        ap_stacks.push(stack);

        unsafe {
            let mailbox = &mut *(phys_to_virt(MAILBOX_PHYS) as *mut ApMailbox);
            mailbox.pml4_32 = pml4_low_phys as u32;
            mailbox._pad0 = 0;
            mailbox.stack_top = stack_top;
            mailbox.entry_virt = ap_rust_entry as *const () as usize as u64;
            mailbox.cpu_index = cpu_idx;
            mailbox.started.store(0, Ordering::SeqCst);
        }

        // Standard Intel MP Spec §8.4.4 INIT -> 10 ms -> SIPI -> 200 us -> SIPI sequence
        apic::send_init_ipi(lapic_id);
        arch::busy_wait_ms(10);
        apic::send_sipi(lapic_id, TRAMPOLINE_VECTOR_PAGE);
        arch::busy_wait_us(200);

        let started = unsafe {
            let mailbox = &*(phys_to_virt(MAILBOX_PHYS) as *const ApMailbox);
            if mailbox.started.load(Ordering::Acquire) == 0 {
                apic::send_sipi(lapic_id, TRAMPOLINE_VECTOR_PAGE);
                let dl = Timeout::from_ms(100);
                while !dl.expired() {
                    if mailbox.started.load(Ordering::Acquire) != 0 {
                        break;
                    }
                    core::hint::spin_loop();
                }
            }
            mailbox.started.load(Ordering::Acquire) != 0
        };

        if started {
            cpu_idx += 1;
        }
    }

    // Keep AP stacks alive for the lifetime of the kernel
    core::mem::forget(ap_stacks);

    (detected, CPUS_ONLINE.load(Ordering::SeqCst))
}

#[inline]
pub fn cpus_detected() -> u32 {
    CPUS_DETECTED.load(Ordering::Relaxed)
}

#[inline]
pub fn cpus_online() -> u32 {
    CPUS_ONLINE.load(Ordering::Relaxed)
}
