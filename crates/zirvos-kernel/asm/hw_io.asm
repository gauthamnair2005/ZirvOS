; =============================================================================
; Zirvium Bare-Metal Hardware Driver Low-Level I/O & DMA Primitives (NASM ELF64)
; =============================================================================
; - Fenced non-speculative MMIO read/write (xHCI, DesignWare I2C, AHCI, APIC)
; - DMA memory barriers (mfence / lfence / sfence) & CLFLUSH cache-line flush
; - IRQ-atomic PCI Configuration Space Mechanism #1 (0xCF8 / 0xCFC)
; - Serialized hardware timestamp (LFENCE; RDTSC)
; - Port I/O & string port I/O (inb/outb/inw/outw/inl/outl/insw/outsw)
; =============================================================================

bits 64
default rel

section .text align=16

; -----------------------------------------------------------------------------
; Fenced MMIO Read Primitives (rdi = virtual MMIO address)
; -----------------------------------------------------------------------------
global hw_mmio_read8
align 16
hw_mmio_read8:
    movzx   eax, byte [rdi]
    lfence
    ret

global hw_mmio_read16
align 16
hw_mmio_read16:
    movzx   eax, word [rdi]
    lfence
    ret

global hw_mmio_read32
align 16
hw_mmio_read32:
    mov     eax, dword [rdi]
    lfence
    ret

global hw_mmio_read64
align 16
hw_mmio_read64:
    mov     rax, qword [rdi]
    lfence
    ret

; -----------------------------------------------------------------------------
; Fenced MMIO Write Primitives (rdi = virtual MMIO address, rsi = value)
; -----------------------------------------------------------------------------
global hw_mmio_write8
align 16
hw_mmio_write8:
    sfence
    mov     byte [rdi], sil
    ret

global hw_mmio_write16
align 16
hw_mmio_write16:
    sfence
    mov     word [rdi], si
    ret

global hw_mmio_write32
align 16
hw_mmio_write32:
    sfence
    mov     dword [rdi], esi
    ret

; Ordered 2x32-bit MMIO write (low dword then high dword) required by xHCI 64-bit regs
global hw_mmio_write64_split
align 16
hw_mmio_write64_split:
    sfence
    mov     dword [rdi], esi
    mov     rax, rsi
    shr     rax, 32
    mov     dword [rdi + 4], eax
    ret

; -----------------------------------------------------------------------------
; DMA Ordering & Cache Coherency Maintenance
; -----------------------------------------------------------------------------
global hw_dma_mb
align 16
hw_dma_mb:
    mfence
    ret

global hw_dma_rmb
align 16
hw_dma_rmb:
    lfence
    ret

global hw_dma_wmb
align 16
hw_dma_wmb:
    sfence
    ret

; void hw_clflush_range(const u8 *addr [rdi], usize len [rsi])
; Flushes every 64-byte cache line covering [addr, addr + len) to RAM for DMA.
global hw_clflush_range
align 16
hw_clflush_range:
    test    rsi, rsi
    jz      .done
    lea     rcx, [rdi + rsi]
    and     rdi, ~63            ; Align down to 64-byte cache line
    mfence
.flush_loop:
    clflush [rdi]
    add     rdi, 64
    cmp     rdi, rcx
    jb      .flush_loop
    mfence
.done:
    ret

; -----------------------------------------------------------------------------
; IRQ-Atomic PCI Configuration Mechanism #1 (0xCF8 / 0xCFC)
; Prevents any concurrent IRQ from clobbering 0xCF8 between address & data cycles.
; -----------------------------------------------------------------------------
; u32 hw_pci_cfg_read32(u32 cfg_addr [edi])
global hw_pci_cfg_read32
align 16
hw_pci_cfg_read32:
    pushfq
    cli
    mov     dx, 0x0CF8
    mov     eax, edi
    out     dx, eax
    mov     dx, 0x0CFC
    in      eax, dx
    popfq
    ret

; void hw_pci_cfg_write32(u32 cfg_addr [edi], u32 val [esi])
global hw_pci_cfg_write32
align 16
hw_pci_cfg_write32:
    pushfq
    cli
    mov     dx, 0x0CF8
    mov     eax, edi
    out     dx, eax
    mov     dx, 0x0CFC
    mov     eax, esi
    out     dx, eax
    popfq
    ret

; -----------------------------------------------------------------------------
; Serialized Hardware Timestamp Counter (Intel SDM Vol. 2B LFENCE; RDTSC)
; -----------------------------------------------------------------------------
global hw_rdtsc_serialized
align 16
hw_rdtsc_serialized:
    lfence
    rdtsc
    shl     rdx, 32
    or      rax, rdx
    ret

; -----------------------------------------------------------------------------
; Hardware Port I/O & Bulk String Port I/O
; -----------------------------------------------------------------------------
global hw_inb
align 16
hw_inb:
    mov     dx, di
    xor     eax, eax
    in      al, dx
    ret

global hw_outb
align 16
hw_outb:
    mov     dx, di
    mov     al, sil
    out     dx, al
    ret

global hw_inw
align 16
hw_inw:
    mov     dx, di
    xor     eax, eax
    in      ax, dx
    ret

global hw_outw
align 16
hw_outw:
    mov     dx, di
    mov     ax, si
    out     dx, ax
    ret

global hw_inl
align 16
hw_inl:
    mov     dx, di
    in      eax, dx
    ret

global hw_outl
align 16
hw_outl:
    mov     dx, di
    mov     eax, esi
    out     dx, eax
    ret

global hw_io_wait
align 16
hw_io_wait:
    xor     eax, eax
    out     0x80, al
    ret

; void hw_insw(u16 port [di], u16 *dst [rsi], usize count [rdx])
global hw_insw
align 16
hw_insw:
    cld
    mov     r8, rdi             ; save port
    mov     rdi, rsi            ; dst -> rdi
    mov     rcx, rdx            ; count -> rcx
    mov     dx, r8w             ; port -> dx
    rep     insw
    ret

; void hw_outsw(u16 port [di], const u16 *src [rsi], usize count [rdx])
global hw_outsw
align 16
hw_outsw:
    cld
    mov     rcx, rdx            ; count -> rcx
    mov     dx, di              ; port -> dx
    rep     outsw
    ret

section .note.GNU-stack noalloc noexec nowrite progbits
