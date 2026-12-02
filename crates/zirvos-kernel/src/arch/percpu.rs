//! Per-CPU control block addressed via `GS` (`IA32_GS_BASE` in Ring 0, swapped via `SWAPGS`).
//!
//! Fixed offsets in `PerCpu` are referenced directly by the `SYSCALL` assembly entry stub:
//! - offset `0x00`: `kernel_rsp` (top of current thread's kernel stack)
//! - offset `0x08`: `user_rsp_scratch` (temporary save slot for Ring-3 RSP on SYSCALL)

use crate::arch::{wrmsr, MSR_GS_BASE, MSR_KERNEL_GS_BASE};
use core::sync::atomic::{AtomicU64, Ordering};

/// Per-CPU state block.
///
/// Field ordering at offsets 0 and 8 is ABI-fixed for `syscall/mod.rs` assembly.
#[repr(C, align(64))]
pub struct PerCpu {
    /// Offset 0x00: Current thread's Ring-0 kernel stack top.
    pub kernel_rsp: AtomicU64,
    /// Offset 0x08: Scratch slot storing Ring-3 RSP during `syscall` entry.
    pub user_rsp_scratch: AtomicU64,
    /// Offset 0x10: Logical CPU ID (0 for BSP).
    pub cpu_id: u32,
    /// Offset 0x14: Hardware Local APIC ID.
    pub lapic_id: u32,
    /// Offset 0x18: Monotonic timer ticks on this CPU.
    pub ticks: AtomicU64,
    /// Offset 0x20: Currently running ThreadId.
    pub current_thread: AtomicU64,
    /// Offset 0x28: Currently running TaskId.
    pub current_task: AtomicU64,
}

static mut BSP_PERCPU: PerCpu = PerCpu {
    kernel_rsp: AtomicU64::new(0),
    user_rsp_scratch: AtomicU64::new(0),
    cpu_id: 0,
    lapic_id: 0,
    ticks: AtomicU64::new(0),
    current_thread: AtomicU64::new(0),
    current_task: AtomicU64::new(0),
};

/// Initialize BSP `PerCpu` and load `IA32_GS_BASE` (Ring 0) and `IA32_KERNEL_GS_BASE` (0 for Ring 3).
pub fn init_bsp(initial_kernel_rsp: u64) {
    unsafe {
        let ptr = core::ptr::addr_of_mut!(BSP_PERCPU);
        (*ptr).kernel_rsp.store(initial_kernel_rsp, Ordering::Relaxed);
        wrmsr(MSR_GS_BASE, ptr as u64);
        wrmsr(MSR_KERNEL_GS_BASE, 0);
    }
}

/// Access the BSP per-CPU structure.
#[inline]
pub fn current() -> &'static PerCpu {
    unsafe { &*core::ptr::addr_of!(BSP_PERCPU) }
}

/// Update both the per-CPU `kernel_rsp` (for `SYSCALL`) and TSS `rsp0` (for Ring-3 IRQs/traps).
#[inline]
pub fn set_kernel_stack(stack_top: u64) {
    current().kernel_rsp.store(stack_top, Ordering::Relaxed);
    crate::arch::gdt::set_rsp0(stack_top);
}
