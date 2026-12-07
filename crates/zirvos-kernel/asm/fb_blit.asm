; =============================================================================
; Zirvium Write-Combining Non-Temporal VRAM Blitter (NASM ELF64)
; =============================================================================
; Accelerates linear framebuffer presents on real Intel UHD / AMD / UEFI GOP
; PAT Write-Combining (WC) memory using 64-byte unrolled `movnti` streaming
; stores + `sfence`.
;
; Key bare-metal advantage: `movnti` uses ONLY integer GPRs (ZERO XMM registers
; touched), so it NEVER clobbers Ring-3 SSE2 state during syscalls and never
; pollutes CPU L1/L2/L3 caches during 1080p desktop repaints.
; =============================================================================

bits 64
default rel

section .text align=16

; -----------------------------------------------------------------------------
; void hw_fb_copy_wc(u8 *dst [rdi], const u8 *src [rsi], usize bytes [rdx])
; -----------------------------------------------------------------------------
global hw_fb_copy_wc
align 16
hw_fb_copy_wc:
    test    rdx, rdx
    jz      .done

    ; Small transfers (< 64 bytes): skip alignment overhead and copy directly
    cmp     rdx, 64
    jb      .tail_qwords

    ; Align dst up to 8-byte boundary for clean 64-bit MOVNTI writes
    mov     rcx, rdi
    and     rcx, 7
    jz      .aligned64
    mov     r8, 8
    sub     r8, rcx             ; head bytes = 8 - (dst & 7)
.head_bytes:
    mov     al, [rsi]
    mov     [rdi], al
    inc     rsi
    inc     rdi
    dec     rdx
    dec     r8
    jnz     .head_bytes

.aligned64:
    cmp     rdx, 64
    jb      .tail_qwords

    ; Main 64-byte WC fill-buffer streaming loop (16 pixels per iteration)
align 16
.loop64:
    mov     rax, [rsi]
    mov     r8,  [rsi + 8]
    mov     r9,  [rsi + 16]
    mov     r10, [rsi + 24]
    movnti  [rdi],      rax
    movnti  [rdi + 8],  r8
    movnti  [rdi + 16], r9
    movnti  [rdi + 24], r10
    mov     rax, [rsi + 32]
    mov     r8,  [rsi + 40]
    mov     r9,  [rsi + 48]
    mov     r10, [rsi + 56]
    movnti  [rdi + 32], rax
    movnti  [rdi + 40], r8
    movnti  [rdi + 48], r9
    movnti  [rdi + 56], r10
    add     rsi, 64
    add     rdi, 64
    sub     rdx, 64
    cmp     rdx, 64
    jae     .loop64

.tail_qwords:
    cmp     rdx, 8
    jb      .tail_bytes
    ; Check dst alignment before MOVNTI qwords
    test    rdi, 7
    jnz     .tail_bytes
.loop8:
    mov     rax, [rsi]
    movnti  [rdi], rax
    add     rsi, 8
    add     rdi, 8
    sub     rdx, 8
    cmp     rdx, 8
    jae     .loop8

.tail_bytes:
    test    rdx, rdx
    jz      .fence_ret
.loop1:
    mov     al, [rsi]
    mov     [rdi], al
    inc     rsi
    inc     rdi
    dec     rdx
    jnz     .loop1

.fence_ret:
    sfence                      ; Flush all non-temporal WC store buffers to VRAM
.done:
    ret

; -----------------------------------------------------------------------------
; void hw_fb_fill32_wc(u32 *dst [rdi], u32 pixel [esi], usize pixel_count [rdx])
; -----------------------------------------------------------------------------
global hw_fb_fill32_wc
align 16
hw_fb_fill32_wc:
    test    rdx, rdx
    jz      .fill_done

    ; Pack pixel into both halves of 64-bit RAX
    mov     eax, esi
    mov     r8, rax
    shl     r8, 32
    or      rax, r8

    ; Handle leading unaligned pixel if dst % 8 != 0
    test    rdi, 4
    jz      .fill_aligned
    mov     dword [rdi], esi
    add     rdi, 4
    dec     rdx
    jz      .fill_fence

.fill_aligned:
    cmp     rdx, 16
    jb      .fill_pairs

align 16
.fill_loop16:
    movnti  [rdi],      rax
    movnti  [rdi + 8],  rax
    movnti  [rdi + 16], rax
    movnti  [rdi + 24], rax
    movnti  [rdi + 32], rax
    movnti  [rdi + 40], rax
    movnti  [rdi + 48], rax
    movnti  [rdi + 56], rax
    add     rdi, 64
    sub     rdx, 16
    cmp     rdx, 16
    jae     .fill_loop16

.fill_pairs:
    cmp     rdx, 2
    jb      .fill_last
.fill_loop2:
    movnti  [rdi], rax
    add     rdi, 8
    sub     rdx, 2
    cmp     rdx, 2
    jae     .fill_loop2

.fill_last:
    test    rdx, rdx
    jz      .fill_fence
    mov     dword [rdi], esi

.fill_fence:
    sfence
.fill_done:
    ret

section .note.GNU-stack noalloc noexec nowrite progbits
