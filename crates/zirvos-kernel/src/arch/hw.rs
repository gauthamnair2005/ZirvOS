//! Safe FFI bindings to Zirvium's x86_64 NASM hardware & display assembly routines
//! (`asm/hw_io.asm` and `asm/fb_blit.asm`).

#![allow(dead_code)]

extern "C" {
    // Fenced non-speculative MMIO accessors (`asm/hw_io.asm`)
    fn hw_mmio_read8(addr: u64) -> u8;
    fn hw_mmio_read16(addr: u64) -> u16;
    fn hw_mmio_read32(addr: u64) -> u32;
    fn hw_mmio_read64(addr: u64) -> u64;
    fn hw_mmio_write8(addr: u64, val: u8);
    fn hw_mmio_write16(addr: u64, val: u16);
    fn hw_mmio_write32(addr: u64, val: u32);
    fn hw_mmio_write64_split(addr: u64, val: u64);

    // DMA memory ordering & cache coherency (`asm/hw_io.asm`)
    fn hw_dma_mb();
    fn hw_dma_rmb();
    fn hw_dma_wmb();
    fn hw_clflush_range(addr: *const u8, len: usize);

    // IRQ-atomic PCI Configuration Space Mechanism #1 (`asm/hw_io.asm`)
    fn hw_pci_cfg_read32(cfg_addr: u32) -> u32;
    fn hw_pci_cfg_write32(cfg_addr: u32, val: u32);

    // Serialized hardware timestamp (`lfence; rdtsc`)
    fn hw_rdtsc_serialized() -> u64;

    // Port I/O & string port I/O (`asm/hw_io.asm`)
    fn hw_inb(port: u16) -> u8;
    fn hw_outb(port: u16, val: u8);
    fn hw_inw(port: u16) -> u16;
    fn hw_outw(port: u16, val: u16);
    fn hw_inl(port: u16) -> u32;
    fn hw_outl(port: u16, val: u32);
    fn hw_io_wait();
    fn hw_insw(port: u16, dst: *mut u16, count: usize);
    fn hw_outsw(port: u16, src: *const u16, count: usize);

    // Non-temporal Write-Combining VRAM blitters (`asm/fb_blit.asm`)
    fn hw_fb_copy_wc(dst: *mut u8, src: *const u8, bytes: usize);
    fn hw_fb_fill32_wc(dst: *mut u32, pixel: u32, pixel_count: usize);
}

#[inline(always)]
pub unsafe fn mmio_read8(addr: u64) -> u8 {
    hw_mmio_read8(addr)
}

#[inline(always)]
pub unsafe fn mmio_read16(addr: u64) -> u16 {
    hw_mmio_read16(addr)
}

#[inline(always)]
pub unsafe fn mmio_read32(addr: u64) -> u32 {
    hw_mmio_read32(addr)
}

#[inline(always)]
pub unsafe fn mmio_read64(addr: u64) -> u64 {
    hw_mmio_read64(addr)
}

#[inline(always)]
pub unsafe fn mmio_write8(addr: u64, val: u8) {
    hw_mmio_write8(addr, val);
}

#[inline(always)]
pub unsafe fn mmio_write16(addr: u64, val: u16) {
    hw_mmio_write16(addr, val);
}

#[inline(always)]
pub unsafe fn mmio_write32(addr: u64, val: u32) {
    hw_mmio_write32(addr, val);
}

#[inline(always)]
pub unsafe fn mmio_write64_split(addr: u64, val: u64) {
    hw_mmio_write64_split(addr, val);
}

#[inline(always)]
pub fn dma_mb() {
    unsafe { hw_dma_mb() };
}

#[inline(always)]
pub fn dma_rmb() {
    unsafe { hw_dma_rmb() };
}

#[inline(always)]
pub fn dma_wmb() {
    unsafe { hw_dma_wmb() };
}

#[inline(always)]
pub unsafe fn clflush_range(addr: *const u8, len: usize) {
    hw_clflush_range(addr, len);
}

#[inline(always)]
pub fn pci_cfg_read32(cfg_addr: u32) -> u32 {
    unsafe { hw_pci_cfg_read32(cfg_addr) }
}

#[inline(always)]
pub fn pci_cfg_write32(cfg_addr: u32, val: u32) {
    unsafe { hw_pci_cfg_write32(cfg_addr, val) }
}

#[inline(always)]
pub fn rdtsc_serialized() -> u64 {
    unsafe { hw_rdtsc_serialized() }
}

#[inline(always)]
pub unsafe fn insw(port: u16, dst: *mut u16, count: usize) {
    hw_insw(port, dst, count);
}

#[inline(always)]
pub unsafe fn outsw(port: u16, src: *const u16, count: usize) {
    hw_outsw(port, src, count);
}

#[inline(always)]
pub unsafe fn fb_copy_wc(dst: *mut u8, src: *const u8, bytes: usize) {
    hw_fb_copy_wc(dst, src, bytes);
}

#[inline(always)]
pub unsafe fn fb_fill32_wc(dst: *mut u32, pixel: u32, pixel_count: usize) {
    hw_fb_fill32_wc(dst, pixel, pixel_count);
}
