//! Low-level x86_64 thread context switch and Ring-3 entry transitions.

use crate::arch::gdt::{USER_CS, USER_DS};
use core::arch::{asm, global_asm};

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
    asm!("fxsave64 [{}]", in(reg) dst, options(nostack, preserves_flags));
}

#[inline]
pub unsafe fn fpu_restore(src: *const FpuState) {
    asm!("fxrstor64 [{}]", in(reg) src, options(nostack, preserves_flags));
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

global_asm!(
    r#"
.global zirvos_switch_context
zirvos_switch_context:
    // rdi = *mut u64 (save current rsp), rsi = u64 (next rsp)
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    mov [rdi], rsp
    mov rsp, rsi
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret

.global zirvos_thread_trampoline
zirvos_thread_trampoline:
    // Unlock scheduler lock held across switch_context, re-enable IRQs, then call entry(arg)
    call zirvos_sched_post_switch
    mov rdi, r12
    call rbx
    // If a kernel thread returns cleanly, exit thread with status 0
    xor rdi, rdi
    call zirvos_sched_thread_return
1:
    cli
    hlt
    jmp 1b

.global zirvos_enter_userspace
zirvos_enter_userspace:
    // rdi = user_rip, rsi = user_rsp, rdx = user_arg0, rcx = user_cs, r8 = user_ds
    cli
    push r8             // SS
    push rsi            // RSP
    push 0x202          // RFLAGS (IF=1, reserved bit 1=1)
    push rcx            // CS
    push rdi            // RIP

    mov rdi, rdx        // First argument to user _start(bootstrap_handle)
    xor rax, rax
    xor rbx, rbx
    xor rcx, rcx
    xor rdx, rdx
    xor rsi, rsi
    xor rbp, rbp
    xor r8, r8
    xor r9, r9
    xor r10, r10
    xor r11, r11
    xor r12, r12
    xor r13, r13
    xor r14, r14
    xor r15, r15

    swapgs
    iretq
"#
);

extern "C" {
    pub fn zirvos_switch_context(old_rsp: *mut u64, new_rsp: u64);
    pub fn zirvos_thread_trampoline();
    fn zirvos_enter_userspace(
        user_rip: u64,
        user_rsp: u64,
        user_arg0: u64,
        user_cs: u64,
        user_ds: u64,
    ) -> !;
}

/// Drop privileges from Ring 0 into Ring 3 at `(user_rip, user_rsp)` passing `arg0` in `rdi`.
///
/// # Safety
/// The target task's `AddressSpace` must already be active in `CR3`, and `PerCpu::set_kernel_stack`
/// must point to this thread's valid Ring-0 kernel stack.
pub unsafe fn enter_userspace(user_rip: u64, user_rsp: u64, arg0: u64) -> ! {
    zirvos_enter_userspace(
        user_rip,
        user_rsp,
        arg0,
        USER_CS as u64,
        USER_DS as u64,
    )
}
