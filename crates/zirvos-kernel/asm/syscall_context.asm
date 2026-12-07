; =============================================================================
; Zirvium x86_64 SYSCALL/SYSRET, Context Switch, FPU/SSE2 & Ring-3 Entry (NASM)
; =============================================================================
; - Hardened SYSCALL entry with SWAPGS + LFENCE speculation barrier
; - Canonical user RIP validation prior to SYSRETQ (prevents Intel non-canonical
;   SYSRET #GP in Ring 0 with user RSP)
; - Callee-saved thread context switch & FXSAVE64/FXRSTOR64 SIMD preservation
; - Clean Ring-3 drop zeroing all GPRs and optionally XMM0..XMM15
; =============================================================================

bits 64
default rel

extern zirvos_syscall_dispatch
extern zirvos_sched_post_switch
extern zirvos_sched_thread_return

section .text align=16

; -----------------------------------------------------------------------------
; Fast x86_64 SYSCALL/SYSRET kernel entry (`IA32_LSTAR`)
; Per-CPU GS layout: [gs:0] = kernel_rsp, [gs:8] = saved_user_rsp
; -----------------------------------------------------------------------------
global zirvos_syscall_entry
align 16
zirvos_syscall_entry:
    swapgs
    lfence                      ; Block speculative execution across SWAPGS
    mov     [gs:8], rsp
    mov     rsp, [gs:0]

    push    qword [gs:8]        ; user_rsp (offset 120)
    push    r11                 ; user RFLAGS (offset 112)
    push    rcx                 ; user RIP (offset 104)
    push    r15
    push    r14
    push    r13
    push    r12
    push    rbp
    push    rbx
    push    r9
    push    r8
    push    r10
    push    rdx
    push    rsi
    push    rdi
    push    rax                 ; offset 0

    cld
    sti
    mov     rdi, rsp
    call    zirvos_syscall_dispatch

    cli
    ; Guard Intel bare-metal SYSRETQ: verify saved user RIP (frame.rcx at [rsp + 104])
    ; is a valid canonical user-space address (bits 47..63 == 0).
    mov     rax, [rsp + 104]
    shr     rax, 47
    test    rax, rax
    jnz     .sysret_fallback_iret

    pop     rax
    pop     rdi
    pop     rsi
    pop     rdx
    pop     r10
    pop     r8
    pop     r9
    pop     rbx
    pop     rbp
    pop     r12
    pop     r13
    pop     r14
    pop     r15
    pop     rcx
    pop     r11
    pop     rsp
    swapgs
    o64 sysret

; Safe IRETQ return path if user RIP was ever non-canonical
.sysret_fallback_iret:
    pop     rax
    pop     rdi
    pop     rsi
    pop     rdx
    pop     r10
    pop     r8
    pop     r9
    pop     rbx
    pop     rbp
    pop     r12
    pop     r13
    pop     r14
    pop     r15
    pop     rcx                 ; user RIP
    pop     r11                 ; user RFLAGS
    mov     [gs:8], rdx         ; temporarily stash rdx in per-CPU scratch slot
    mov     rdx, [rsp]          ; load saved user_rsp from kernel stack
    push    qword 0x1B          ; SS = USER_DS
    push    rdx                 ; RSP = user_rsp
    or      r11, 0x202          ; IF=1, reserved bit 1=1
    push    r11                 ; RFLAGS
    push    qword 0x23          ; CS = USER_CS
    push    rcx                 ; RIP = user RIP
    mov     rdx, [gs:8]         ; restore rdx
    swapgs
    iretq

; -----------------------------------------------------------------------------
; void zirvos_switch_context(u64 *old_rsp [rdi], u64 new_rsp [rsi])
; -----------------------------------------------------------------------------
global zirvos_switch_context
align 16
zirvos_switch_context:
    push    rbp
    push    rbx
    push    r12
    push    r13
    push    r14
    push    r15
    mov     [rdi], rsp
    mov     rsp, rsi
    pop     r15
    pop     r14
    pop     r13
    pop     r12
    pop     rbx
    pop     rbp
    ret

; -----------------------------------------------------------------------------
; Initial kernel/user thread trampoline popped by zirvos_switch_context
; rbx = entry_fn, r12 = arg
; -----------------------------------------------------------------------------
global zirvos_thread_trampoline
align 16
zirvos_thread_trampoline:
    call    zirvos_sched_post_switch
    mov     rdi, r12
    call    rbx
    xor     edi, edi
    call    zirvos_sched_thread_return
.halt_forever:
    cli
    hlt
    jmp     .halt_forever

; -----------------------------------------------------------------------------
; noreturn zirvos_enter_userspace(
;   rdi = user_rip, rsi = user_rsp, rdx = arg0, rcx = user_cs, r8 = user_ds, r9 = clear_xmm
; )
; -----------------------------------------------------------------------------
global zirvos_enter_userspace
align 16
zirvos_enter_userspace:
    cli
    push    r8                  ; SS
    push    rsi                 ; RSP
    push    qword 0x202         ; RFLAGS (IF=1, reserved bit 1=1)
    push    rcx                 ; CS
    push    rdi                 ; RIP

    test    r9, r9
    jz      .skip_xmm_clear
    pxor    xmm0,  xmm0
    pxor    xmm1,  xmm1
    pxor    xmm2,  xmm2
    pxor    xmm3,  xmm3
    pxor    xmm4,  xmm4
    pxor    xmm5,  xmm5
    pxor    xmm6,  xmm6
    pxor    xmm7,  xmm7
    pxor    xmm8,  xmm8
    pxor    xmm9,  xmm9
    pxor    xmm10, xmm10
    pxor    xmm11, xmm11
    pxor    xmm12, xmm12
    pxor    xmm13, xmm13
    pxor    xmm14, xmm14
    pxor    xmm15, xmm15
.skip_xmm_clear:

    mov     rdi, rdx            ; arg0 -> _start(arg0)
    xor     eax, eax
    xor     ebx, ebx
    xor     ecx, ecx
    xor     edx, edx
    xor     esi, esi
    xor     ebp, ebp
    xor     r8d, r8d
    xor     r9d, r9d
    xor     r10d, r10d
    xor     r11d, r11d
    xor     r12d, r12d
    xor     r13d, r13d
    xor     r14d, r14d
    xor     r15d, r15d

    swapgs
    iretq

; -----------------------------------------------------------------------------
; FPU / SSE2 512-byte FXSAVE64 / FXRSTOR64 helpers (rdi = 16-byte aligned ptr)
; -----------------------------------------------------------------------------
global zirvos_fpu_save
align 16
zirvos_fpu_save:
    fxsave64 [rdi]
    ret

global zirvos_fpu_restore
align 16
zirvos_fpu_restore:
    fxrstor64 [rdi]
    ret

section .note.GNU-stack noalloc noexec nowrite progbits
