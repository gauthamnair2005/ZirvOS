; =============================================================================
; Zirvium x86_64 Hardware IDT / Exception / IRQ Trap Trampolines (NASM ELF64)
; =============================================================================
; - Full 15-GPR TrapFrame save/restore matching `arch::idt::TrapFrame`
; - Ring-3 <-> Ring-0 SWAPGS transition on CS.RPL != 0
; - Hardware-safe SMAP enforcement: clears RFLAGS.AC (bit 18) and DF (bit 10)
;   using RFLAGS masking so 10th-Gen+ Intel CPUs enforce SMAP inside nested IRQs
;   without risking #UD on CPUs lacking CLAC; `iretq` restores original RFLAGS.
; =============================================================================

bits 64
default rel

extern zirvos_trap_dispatch

section .text align=16

%macro ISR_NOERR 1
global isr_stub_%1
isr_stub_%1:
    push    qword 0
    push    qword %1
    jmp     isr_common_trampoline
%endmacro

%macro ISR_ERR 1
global isr_stub_%1
isr_stub_%1:
    push    qword %1
    jmp     isr_common_trampoline
%endmacro

; CPU Architectural Exceptions (0..31)
ISR_NOERR 0
ISR_NOERR 1
ISR_NOERR 2
ISR_NOERR 3
ISR_NOERR 4
ISR_NOERR 5
ISR_NOERR 6
ISR_NOERR 7
ISR_ERR   8
ISR_NOERR 9
ISR_ERR   10
ISR_ERR   11
ISR_ERR   12
ISR_ERR   13
ISR_ERR   14
ISR_NOERR 15
ISR_NOERR 16
ISR_ERR   17
ISR_NOERR 18
ISR_NOERR 19
ISR_NOERR 20
ISR_ERR   21
ISR_NOERR 22
ISR_NOERR 23
ISR_NOERR 24
ISR_NOERR 25
ISR_NOERR 26
ISR_NOERR 27
ISR_NOERR 28
ISR_ERR   29
ISR_ERR   30
ISR_NOERR 31

; Hardware External IRQs (32..47) + APIC Spurious Vector (255)
ISR_NOERR 32
ISR_NOERR 33
ISR_NOERR 34
ISR_NOERR 35
ISR_NOERR 36
ISR_NOERR 37
ISR_NOERR 38
ISR_NOERR 39
ISR_NOERR 40
ISR_NOERR 41
ISR_NOERR 42
ISR_NOERR 43
ISR_NOERR 44
ISR_NOERR 45
ISR_NOERR 46
ISR_NOERR 47
ISR_NOERR 255

align 16
isr_common_trampoline:
    push    rax
    push    rbx
    push    rcx
    push    rdx
    push    rsi
    push    rdi
    push    rbp
    push    r8
    push    r9
    push    r10
    push    r11
    push    r12
    push    r13
    push    r14
    push    r15

    ; Swap GS if trapping from Ring 3 (CS at offset 18 * 8 = 144)
    test    qword [rsp + 144], 3
    jz      .from_kernel
    swapgs
.from_kernel:
    ; Speculation barrier after conditional SWAPGS (Intel/AMD bare-metal hardening)
    lfence

    ; Clear RFLAGS.AC (bit 18 = 0x40000, SMAP safety) and RFLAGS.DF (bit 10 = 0x400, SysV ABI)
    pushfq
    and     qword [rsp], ~0x00040400
    popfq

    mov     rdi, rsp
    call    zirvos_trap_dispatch

    ; Swap GS back if returning to Ring 3
    test    qword [rsp + 144], 3
    jz      .to_kernel
    swapgs
.to_kernel:
    pop     r15
    pop     r14
    pop     r13
    pop     r12
    pop     r11
    pop     r10
    pop     r9
    pop     r8
    pop     rbp
    pop     rdi
    pop     rsi
    pop     rdx
    pop     rcx
    pop     rbx
    pop     rax
    add     rsp, 16             ; discard vector & error_code
    iretq

section .note.GNU-stack noalloc noexec nowrite progbits
