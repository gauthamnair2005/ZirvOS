; =============================================================================
; Zirvium Multi-Core SMP Application Processor (AP) Wakeup Trampoline (NASM)
; =============================================================================
; Copied verbatim by BSP to physical address 0x8000 (SIPI vector 0x08).
; Transitions each waking AP cleanly:
;   16-bit Real Mode -> 32-bit Protected Mode -> 64-bit Long Mode -> ap_rust_entry
;
; Mailbox layout at physical 0x8F00:
;   +0x00 (u32): pml4_32 (<4 GiB PML4 physical address)
;   +0x08 (u64): stack_top (16 KiB Ring-0 AP stack)
;   +0x10 (u64): entry_virt (ap_rust_entry higher-half virtual address)
;   +0x18 (u64): cpu_index
;   +0x20 (u32): started flag
; =============================================================================

%define TRAMP_BASE   0x8000
%define MAILBOX_BASE 0x8F00

section .rodata align=16

global ap_trampoline_start
global ap_trampoline_end

ap_trampoline_start:
bits 16
    cli
    cld
    xor     ax, ax
    mov     ds, ax
    mov     es, ax
    mov     ss, ax

    lgdt    [TRAMP_BASE + (ap_gdt_desc - ap_trampoline_start)]

    mov     eax, cr0
    or      eax, 1              ; CR0.PE = 1 (Protected Mode)
    mov     cr0, eax
    jmp     dword 0x08:(TRAMP_BASE + (ap_pm32 - ap_trampoline_start))

bits 32
ap_pm32:
    mov     ax, 0x10
    mov     ds, ax
    mov     es, ax
    mov     ss, ax
    mov     fs, ax
    mov     gs, ax

    ; Enable PAE (CR4 bit 5)
    mov     eax, cr4
    or      eax, (1 << 5)
    mov     cr4, eax

    ; Load <4 GiB PML4 from mailbox [0x8F00]
    mov     eax, [MAILBOX_BASE]
    mov     cr3, eax

    ; Enable Long Mode (LME = bit 8) + No-Execute (NXE = bit 11) in IA32_EFER
    mov     ecx, 0xC0000080
    rdmsr
    or      eax, ((1 << 8) | (1 << 11))
    wrmsr

    ; Enable Paging (CR0.PG = bit 31) + Write Protect (CR0.WP = bit 16)
    mov     eax, cr0
    or      eax, ((1 << 31) | (1 << 16))
    mov     cr0, eax

    jmp     0x18:(TRAMP_BASE + (ap_lm64 - ap_trampoline_start))

bits 64
ap_lm64:
    mov     ax, 0x10
    mov     ds, ax
    mov     es, ax
    mov     ss, ax
    xor     eax, eax
    mov     fs, ax
    mov     gs, ax

    ; Load AP stack, cpu_index (rdi), and higher-half Rust entry point from 0x8F00
    mov     ebx, MAILBOX_BASE
    mov     rsp, [rbx + 8]
    xor     ebp, ebp
    mov     rdi, [rbx + 24]
    mov     rax, [rbx + 16]
    jmp     rax

align 8
ap_gdt:
    dq 0x0000000000000000       ; 0x00: Null
    dq 0x00CF9A000000FFFF       ; 0x08: 32-bit Flat Code
    dq 0x00CF92000000FFFF       ; 0x10: 32/64-bit Flat Data
    dq 0x00AF9A000000FFFF       ; 0x18: 64-bit Long Mode Code
ap_gdt_desc:
    dw (ap_gdt_desc - ap_gdt - 1)
    dd (TRAMP_BASE + (ap_gdt - ap_trampoline_start))
ap_trampoline_end:

section .note.GNU-stack noalloc noexec nowrite progbits
