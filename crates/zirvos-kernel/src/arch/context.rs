//! Low-level x86_64 thread context switch, FPU/SSE2 preservation, and Ring-3 entry transitions.
//!
//! Backed by native NASM routines in `asm/syscall_context.asm`.

use crate::arch::gdt::{USER_CS, USER_DS};

/// 16-byte aligned 512-byte x87/SSE2 (`FXSAVE64` / `FXRSTOR64`) save area per thread.
/// Preserves all 16 XMM registers (`xmm0..xmm15`) and `MXCSR` across preemptive context switches.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct FpuState {
    pub data: [u8; 512],
}

impl FpuState {
    pub const fn new_clean() -> Self {
        let mut data = [0u8; 512];
        // Default x87 FCW = 0x037F (all exceptions masked, 64-bit precision)
        data[0] = 0x7F;
        data[1] = 0x03;
        // Default SSE MXCSR = 0x1F80 (all SIMD exceptions masked, round-to-nearest)
        data[24] = 0x80;
        data[25] = 0x1F;
        Self { data }
    }
}

#[inline]
pub unsafe fn fpu_save(dst: *mut FpuState) {
    zirvos_fpu_save(dst);
}

#[inline]
pub unsafe fn fpu_restore(src: *const FpuState) {
    zirvos_fpu_restore(src);
}

/// Initial frame laid out on a brand-new thread's kernel stack so that
/// `switch_context` seamlessly pops into `zirvos_thread_trampoline`.
#[repr(C)]
pub struct InitialContextFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64, // arg passed to entry_fn
    pub rbx: u64, // entry_fn pointer
    pub rbp: u64,
    pub rip: u64, // zirvos_thread_trampoline
}

extern "C" {
    pub fn zirvos_switch_context(old_rsp: *mut u64, new_rsp: u64);
    pub fn zirvos_thread_trampoline();
    fn zirvos_fpu_save(dst: *mut FpuState);
    fn zirvos_fpu_restore(src: *const FpuState);
    fn zirvos_enter_userspace(
        user_rip: u64,
        user_rsp: u64,
        user_arg0: u64,
        user_cs: u64,
        user_ds: u64,
        clear_xmm: u64,
    ) -> !;
}

/// Drop privileges from Ring 0 into Ring 3 at `(user_rip, user_rsp)` passing `arg0` in `rdi`.
///
/// # Safety
/// The target task's `AddressSpace` must already be active in `CR3`, and `PerCpu::set_kernel_stack`
/// must point to this thread's valid Ring-0 kernel stack.
pub unsafe fn enter_userspace(user_rip: u64, user_rsp: u64, arg0: u64) -> ! {
    let clear_xmm = if crate::arch::has_sse2() && crate::arch::has_fxsr() {
        1u64
    } else {
        0u64
    };
    zirvos_enter_userspace(
        user_rip,
        user_rsp,
        arg0,
        USER_CS as u64,
        USER_DS as u64,
        clear_xmm,
    )
}
