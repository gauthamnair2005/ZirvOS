//! x86_64 SMP (Symmetric Multi-Processing) Multi-Core CPU Bring-Up.
//!
//! Wakes all Application Processors (APs) discovered via ACPI MADT using
//! Intel MP INIT-SIPI-SIPI protocol and a 16-bit -> 32-bit -> 64-bit trampoline
//! placed at physical address `0x8000`.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use crate::arch::{apic, enable_cpu_controls, gdt, idt, write_cr3, CpuFeatures};
use crate::mm::{frame, kernel_pml4_phys, phys_to_virt};
use core::arch::global_asm;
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

// 16-bit Real Mode -> 32-bit Protected Mode -> 64-bit Long Mode AP trampoline.
// Copied verbatim to physical 0x8000; uses AT&T syntax locally for exact 16/32-bit far jumps.
global_asm!(
    r#"
.section .rodata
.balign 16
.global ap_trampoline_start
.global ap_trampoline_end
ap_trampoline_start:
.code16
    cli
    cld
    xorw %ax, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    lgdt (0x8000 + (ap_gdt_desc - ap_trampoline_start))
    movl %cr0, %eax
    orl $1, %eax
    movl %eax, %cr0
    ljmp $0x08, $(0x8000 + (ap_pm32 - ap_trampoline_start))

.code32
ap_pm32:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw %ax, %fs
    movw %ax, %gs
    movl %cr4, %eax
    orl $(1 << 5), %eax
    movl %eax, %cr4
    movl 0x8F00, %eax
    movl %eax, %cr3
    movl $0xC0000080, %ecx
    rdmsr
    orl $((1 << 8) | (1 << 11)), %eax
    wrmsr
    movl %cr0, %eax
    orl $((1 << 31) | (1 << 16)), %eax
    movl %eax, %cr0
    ljmp $0x18, $(0x8000 + (ap_lm64 - ap_trampoline_start))

.code64
ap_lm64:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    xorw %ax, %ax
    movw %ax, %fs
    movw %ax, %gs
    movq 0x8F08, %rsp
    xorq %rbp, %rbp
    movq 0x8F18, %rdi
    movq 0x8F10, %rax
    jmp *%rax

.balign 8
ap_gdt:
    .quad 0x0000000000000000
    .quad 0x00CF9A000000FFFF
    .quad 0x00CF92000000FFFF
    .quad 0x00AF9A000000FFFF
ap_gdt_desc:
    .word (ap_gdt_desc - ap_gdt - 1)
    .long (0x8000 + (ap_gdt - ap_trampoline_start))
ap_trampoline_end:
.text
.code64
"#,
    options(att_syntax)
);

extern "C" {
    static ap_trampoline_start: u8;
    static ap_trampoline_end: u8;
}

fn busy_delay_loops(iters: u32) {
    for _ in 0..iters {
        core::hint::spin_loop();
    }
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

        // Standard Intel MP INIT -> SIPI -> SIPI sequence
        apic::send_init_ipi(lapic_id);
        busy_delay_loops(500_000);
        apic::send_sipi(lapic_id, TRAMPOLINE_VECTOR_PAGE);
        busy_delay_loops(200_000);

        let started = unsafe {
            let mailbox = &*(phys_to_virt(MAILBOX_PHYS) as *const ApMailbox);
            if mailbox.started.load(Ordering::Acquire) == 0 {
                apic::send_sipi(lapic_id, TRAMPOLINE_VECTOR_PAGE);
                for _ in 0..2_000_000 {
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
