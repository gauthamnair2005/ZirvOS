//! Zirvium Memory Management Subsystem (`mm`).
//!
//! Zero hardcoded RAM limits:
//! - Physical frame allocator tracks all usable RAM up to the 64 TiB 4-level x86_64 HHDM window.
//! - Kernel heap starts lean (16 MiB) for fast boot and expands dynamically on demand
//!   across the 63 TiB `KERNEL_HEAP_BASE` virtual arena as needed.

pub mod frame;
pub mod heap;
pub mod paging;
pub mod vmar;

use core::sync::atomic::{AtomicU64, Ordering};
use zirvos_abi::{align_up, BootInfo, HHDM_BASE, KERNEL_HEAP_BASE, PAGE_SIZE};

static HHDM_OFFSET: AtomicU64 = AtomicU64::new(HHDM_BASE);
static KERNEL_PML4_PHYS: AtomicU64 = AtomicU64::new(0);
static HEAP_MAPPED_END: AtomicU64 = AtomicU64::new(KERNEL_HEAP_BASE);
static MMIO_UC_NEXT: AtomicU64 = AtomicU64::new(MMIO_UC_BASE);

/// Lean initial kernel heap (16 MiB); grows automatically on demand without any hardcoded cap.
const INITIAL_HEAP_BYTES: usize = 16 * 1024 * 1024;
/// Minimum growth increment when expanding the kernel heap dynamically (4 MiB).
const HEAP_GROW_CHUNK: usize = 4 * 1024 * 1024;

#[inline]
pub fn hhdm_offset() -> u64 {
    HHDM_OFFSET.load(Ordering::Relaxed)
}

#[inline]
pub fn phys_to_virt(phys: u64) -> u64 {
    hhdm_offset() + phys
}

#[inline]
pub fn kernel_pml4_phys() -> u64 {
    KERNEL_PML4_PHYS.load(Ordering::Relaxed)
}

/// Dedicated Uncacheable (UC: `PCD | PWT`) kernel virtual arena for hardware MMIO registers (`PML4[506]`).
/// Guarantees hardware registers (LAPIC, IOAPIC, xHCI, Intel LPSS I2C, AHCI, HDA) are NEVER
/// accessed through Write-Back (WB) cached HHDM RAM huge pages on >4 GiB real-hardware systems.
pub const MMIO_UC_BASE: u64 = 0xFFFF_FD00_0000_0000;
const MMIO_UC_LIMIT: u64 = 0xFFFF_FD80_0000_0000; // 512 GiB dedicated UC MMIO slot

/// Dedicated Write-Combining (PAT PA4) kernel virtual alias for GPU linear VRAM (`PML4[508]`).
pub const VRAM_WC_BASE: u64 = 0xFFFF_FE00_0000_0000;

/// Map a physical MMIO register window `[phys, phys + size)` into the dedicated Uncacheable
/// (`PTE_NO_CACHE | PTE_WRITE_THROUGH | PTE_NO_EXECUTE`) kernel virtual arena `MMIO_UC_BASE`.
pub fn map_mmio_uc(phys: u64, size: u64) -> Option<u64> {
    if phys == 0 || size == 0 {
        return None;
    }
    let clamped = size.min(64 * 1024 * 1024);
    let base_phys = zirvos_abi::align_down(phys, PAGE_SIZE);
    let page_off = phys - base_phys;
    let total_bytes = zirvos_abi::align_up(page_off + clamped, PAGE_SIZE);

    let vbase = MMIO_UC_NEXT.fetch_add(total_bytes, Ordering::SeqCst);
    if vbase.saturating_add(total_bytes) > MMIO_UC_LIMIT {
        return None;
    }

    let mut kspace = paging::AddressSpace::from_raw(kernel_pml4_phys());
    let flags = paging::PageFlags(
        paging::PTE_PRESENT
            | paging::PTE_WRITABLE
            | paging::PTE_NO_CACHE
            | paging::PTE_WRITE_THROUGH
            | paging::PTE_NO_EXECUTE,
    );
    let mut off = 0u64;
    while off < total_bytes {
        if kspace.map_4k(vbase + off, base_phys + off, flags).is_err() {
            return None;
        }
        off += PAGE_SIZE;
    }
    Some(vbase + page_off)
}

/// Map a physical GPU framebuffer `[phys, phys + size)` at `VRAM_WC_BASE` with hardware
/// PAT Write-Combining (WC) attributes for burst PCIe/iGPU writes without altering HHDM RAM pages.
pub fn map_vram_wc(phys: u64, size: u64) -> Option<u64> {
    if phys == 0 || size == 0 || !crate::arch::has_pat_wc() {
        return None;
    }
    let clamped = size.min(64 * 1024 * 1024); // Cap WC alias at 64 MiB (covers 4K+ multi-buffered LFB)
    let base_phys = zirvos_abi::align_down(phys, PAGE_SIZE);
    let page_off = phys - base_phys;
    let total_bytes = zirvos_abi::align_up(page_off + clamped, PAGE_SIZE);
    let mut kspace = paging::AddressSpace::from_raw(kernel_pml4_phys());
    let flags = paging::PageFlags(
        paging::PTE_PRESENT | paging::PTE_WRITABLE | paging::PTE_PAT | paging::PTE_NO_EXECUTE,
    );
    let mut off = 0u64;
    while off < total_bytes {
        if kspace.map_4k(VRAM_WC_BASE + off, base_phys + off, flags).is_err() {
            return None;
        }
        off += PAGE_SIZE;
    }
    Some(VRAM_WC_BASE + page_off)
}

/// Ensure a physical MMIO region `[phys, phys + size)` is mapped in the HHDM window
/// (handles 64-bit PCI BARs placed above installed RAM by UEFI/QEMU).
pub fn ensure_mmio_mapped(phys: u64, size: u64) {
    if phys == 0 || size == 0 {
        return;
    }
    let start = zirvos_abi::align_down(phys, PAGE_SIZE);
    let end = zirvos_abi::align_up(phys.saturating_add(size), PAGE_SIZE);
    let mut kspace = paging::AddressSpace::from_raw(kernel_pml4_phys());
    let flags = paging::PageFlags(
        paging::PTE_PRESENT | paging::PTE_WRITABLE | paging::PTE_NO_CACHE | paging::PTE_NO_EXECUTE,
    );
    let mut p = start;
    while p < end {
        let v = phys_to_virt(p);
        if kspace.translate(v).is_none() {
            let _ = kspace.map_4k(v, p, flags);
        }
        p += PAGE_SIZE;
    }
}

/// Dynamically map additional physical frames at the top of the kernel heap virtual arena.
///
/// Called automatically by `mm::heap` whenever the heap arena needs more space.
/// Never acquires `GLOBAL_HEAP`, so there is zero lock inversion.
pub fn grow_kernel_heap(min_bytes: usize) -> Option<(usize, usize)> {
    let grow_bytes = align_up(min_bytes.max(HEAP_GROW_CHUNK) as u64, PAGE_SIZE) as usize;
    let pages = grow_bytes / (PAGE_SIZE as usize);
    let start_vaddr = HEAP_MAPPED_END.load(Ordering::Relaxed);
    let mut kspace = paging::AddressSpace::from_raw(kernel_pml4_phys());

    let mut mapped_pages = 0usize;
    for i in 0..pages {
        let Some(frame_phys) = frame::alloc_zeroed_frame() else {
            break;
        };
        let vaddr = start_vaddr + (i as u64) * PAGE_SIZE;
        if kspace
            .map_4k(vaddr, frame_phys, paging::PageFlags::KERNEL_DATA)
            .is_err()
        {
            frame::free_frame(frame_phys);
            break;
        }
        mapped_pages += 1;
    }

    if mapped_pages == 0 {
        return None;
    }

    let actual_bytes = mapped_pages * (PAGE_SIZE as usize);
    let new_end = start_vaddr + (actual_bytes as u64);
    HEAP_MAPPED_END.store(new_end, Ordering::Relaxed);
    Some((start_vaddr as usize, actual_bytes))
}

/// Initialize physical frame allocator, kernel paging, and dynamic on-demand kernel heap.
pub fn init(boot_info: &BootInfo) -> frame::FrameStats {
    HHDM_OFFSET.store(boot_info.hhdm_offset, Ordering::Relaxed);
    KERNEL_PML4_PHYS.store(boot_info.pml4_phys, Ordering::Relaxed);
    HEAP_MAPPED_END.store(KERNEL_HEAP_BASE, Ordering::Relaxed);
    MMIO_UC_NEXT.store(MMIO_UC_BASE, Ordering::Relaxed);

    // 1. Initialize physical frame allocator across ALL installed RAM (up to 64 TiB HHDM)
    let _ = frame::init(boot_info);

    // Pre-allocate top-level PML4 PDPTs for dedicated UC MMIO (`PML4[506]`) & WC VRAM (`PML4[508]`)
    // so every future Ring-3 AddressSpace shares these kernel slots automatically.
    let mut kspace = paging::AddressSpace::from_raw(boot_info.pml4_phys);
    let _ = kspace.ensure_pml4_slot(MMIO_UC_BASE);
    let _ = kspace.ensure_pml4_slot(VRAM_WC_BASE);

    // 2. Map initial 16 MiB kernel heap (expands automatically on demand with no artificial cap)
    let (heap_start, heap_len) =
        grow_kernel_heap(INITIAL_HEAP_BYTES).expect("OOM mapping initial kernel heap");

    // 3. Initialize the global segregated slab + dynamic arena kernel heap
    unsafe {
        heap::init(heap_start, heap_len);
    }

    frame::stats()
}
