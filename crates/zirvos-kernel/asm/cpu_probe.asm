; =============================================================================
; ZirvOS / Zirvium Native x86_64 Runtime Hardware Capability Prober & SIMD Core
; =============================================================================
; Strict Non-Mandatory AVX2 Invariant:
; - Baseline Rust code compiles ONLY for SSE2 (100% safe on Pentium Gold 6405U).
; - Higher-tier routines (SSE4.2 CRC32C, ERMS memcpy, AVX2 XOR) are isolated
;   here and ONLY called via runtime function dispatch after verifying CPUID
;   AND OS CR4.OSXSAVE + XGETBV(0) XCR0 state.
; =============================================================================

BITS 64
DEFAULT REL
SECTION .text

; -----------------------------------------------------------------------------
; void zirv_asm_cpuid(u32 leaf, u32 subleaf, u32 *out_eax_ebx_ecx_edx)
;   rdi = leaf, rsi = subleaf, rdx = out ptr (4 x u32)
; -----------------------------------------------------------------------------
global zirv_asm_cpuid
zirv_asm_cpuid:
    push rbx
    mov r8, rdx
    mov eax, edi
    mov ecx, esi
    cpuid
    mov [r8 + 0], eax
    mov [r8 + 4], ebx
    mov [r8 + 8], ecx
    mov [r8 + 12], edx
    pop rbx
    ret

; -----------------------------------------------------------------------------
; u64 zirv_asm_xgetbv0(void)
;   ONLY invoke after verifying CR4.OSXSAVE (bit 18) is set!
; -----------------------------------------------------------------------------
global zirv_asm_xgetbv0
zirv_asm_xgetbv0:
    xor ecx, ecx
    xgetbv
    shl rdx, 32
    or rax, rdx
    ret

; -----------------------------------------------------------------------------
; u64 zirv_asm_read_cr4(void) / void zirv_asm_write_cr4(u64 val)
; -----------------------------------------------------------------------------
global zirv_asm_read_cr4
zirv_asm_read_cr4:
    mov rax, cr4
    ret

global zirv_asm_write_cr4
zirv_asm_write_cr4:
    mov cr4, rdi
    ret

; -----------------------------------------------------------------------------
; u32 zirv_asm_crc32c_sse42(u32 init_crc, const u8 *data, usize len)
;   Hardware Castagnoli CRC32C (SSE4.2) — runs at full speed on Pentium 6405U!
;   ONLY invoke when CpuFeatFlags::CRC32_HW is verified.
;   rdi = init_crc (pre-inverted or running crc), rsi = data, rdx = len
; -----------------------------------------------------------------------------
global zirv_asm_crc32c_sse42
zirv_asm_crc32c_sse42:
    mov eax, edi
    not eax
    mov rcx, rdx
    shr rcx, 3
    jz .tail_bytes
.loop8:
    crc32 rax, qword [rsi]
    add rsi, 8
    dec rcx
    jnz .loop8
.tail_bytes:
    and rdx, 7
    jz .done
.loop1:
    crc32 eax, byte [rsi]
    inc rsi
    dec rdx
    jnz .loop1
.done:
    not eax
    ret

; -----------------------------------------------------------------------------
; void zirv_asm_memcpy_erms(u8 *dst, const u8 *src, usize len)
;   Enhanced REP MOVSB — ONLY invoke when CpuFeatFlags::ERMS is verified.
; -----------------------------------------------------------------------------
global zirv_asm_memcpy_erms
zirv_asm_memcpy_erms:
    mov rcx, rdx
    cld
    rep movsb
    ret

; -----------------------------------------------------------------------------
; void zirv_asm_xor_blocks_sse2(u8 *dst, const u8 *a, const u8 *b, usize len)
;   Baseline SSE2 128-bit XOR for ZirvFS RAID-Z Parity (always safe on x86_64).
;   rdi = dst, rsi = a, rdx = b, rcx = len (multiple of 16 preferred)
; -----------------------------------------------------------------------------
global zirv_asm_xor_blocks_sse2
zirv_asm_xor_blocks_sse2:
    mov r8, rcx
    shr r8, 4
    jz .sse_tail
.sse_loop:
    movdqu xmm0, [rsi]
    movdqu xmm1, [rdx]
    pxor xmm0, xmm1
    movdqu [rdi], xmm0
    add rsi, 16
    add rdx, 16
    add rdi, 16
    dec r8
    jnz .sse_loop
.sse_tail:
    and rcx, 15
    jz .sse_done
.sse_b:
    mov al, [rsi]
    xor al, [rdx]
    mov [rdi], al
    inc rsi
    inc rdx
    inc rdi
    dec rcx
    jnz .sse_b
.sse_done:
    ret

; -----------------------------------------------------------------------------
; void zirv_asm_xor_blocks_avx2(u8 *dst, const u8 *a, const u8 *b, usize len)
;   256-bit AVX2 XOR — STRICTLY isolated; ONLY called when CpuCaps confirms
;   BOTH CPUID.AVX2 AND OS XCR0[2:1] == 0b11 (NEVER called on Pentium 6405U!).
; -----------------------------------------------------------------------------
global zirv_asm_xor_blocks_avx2
zirv_asm_xor_blocks_avx2:
    mov r8, rcx
    shr r8, 5
    jz .avx_tail
.avx_loop:
    vmovdqu ymm0, [rsi]
    vpxor ymm0, ymm0, [rdx]
    vmovdqu [rdi], ymm0
    add rsi, 32
    add rdx, 32
    add rdi, 32
    dec r8
    jnz .avx_loop
    vzeroupper
.avx_tail:
    and rcx, 31
    jz .avx_done
.avx_b:
    mov al, [rsi]
    xor al, [rdx]
    mov [rdi], al
    inc rsi
    inc rdx
    inc rdi
    dec rcx
    jnz .avx_b
.avx_done:
    ret
