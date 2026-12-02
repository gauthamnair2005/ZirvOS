//! Physical 4 KiB Frame Allocator (Bitmap Allocator).
//!
//! Bit = 1 means allocated/reserved; Bit = 0 means free usable RAM.
//! The bitmap itself is carved out of the first sufficiently large usable RAM region
//! and accessed via the Higher-Half Direct Map (`HHDM`).

use crate::mm::phys_to_virt;
use crate::sync::IrqSpinLock;
use zirvos_abi::{align_down, align_up, BootInfo, MemoryKind, MemoryRegion, PAGE_SIZE};

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub struct FrameStats {
    pub total_usable_frames: usize,
    pub free_frames: usize,
    pub used_frames: usize,
    pub max_phys_addr: u64,
}

struct BitmapFrameAllocator {
    bitmap: &'static mut [u64],
    total_frames: usize,
    total_usable: usize,
    free_frames: usize,
    next_hint: usize,
    max_phys: u64,
}

impl BitmapFrameAllocator {
    const fn empty() -> Self {
        Self {
            bitmap: &mut [],
            total_frames: 0,
            total_usable: 0,
            free_frames: 0,
            next_hint: 0,
            max_phys: 0,
        }
    }

    #[inline]
    fn is_used(&self, frame: usize) -> bool {
        let word = frame / 64;
        let bit = frame % 64;
        (self.bitmap[word] & (1u64 << bit)) != 0
    }

    #[inline]
    fn set_used(&mut self, frame: usize) {
        let word = frame / 64;
        let bit = frame % 64;
        self.bitmap[word] |= 1u64 << bit;
    }

    #[inline]
    fn set_free(&mut self, frame: usize) {
        let word = frame / 64;
        let bit = frame % 64;
        self.bitmap[word] &= !(1u64 << bit);
    }

    fn alloc_frame(&mut self) -> Option<u64> {
        if self.free_frames == 0 {
            return None;
        }
        let words = self.bitmap.len();
        let start_word = self.next_hint / 64;
        for step in 0..words {
            let w = (start_word + step) % words;
            let val = self.bitmap[w];
            if val != u64::MAX {
                let bit = (!val).trailing_zeros() as usize;
                let frame = w * 64 + bit;
                if frame < self.total_frames {
                    self.bitmap[w] |= 1u64 << bit;
                    self.free_frames -= 1;
                    self.next_hint = frame + 1;
                    return Some((frame as u64) * PAGE_SIZE);
                }
            }
        }
        None
    }

    fn alloc_frame_below(&mut self, max_phys: u64) -> Option<u64> {
        if self.free_frames == 0 {
            return None;
        }
        let limit_frames = ((max_phys / PAGE_SIZE) as usize).min(self.total_frames);
        let limit_words = (limit_frames + 63) / 64;
        for w in 4..limit_words {
            let val = self.bitmap[w];
            if val != u64::MAX {
                let bit = (!val).trailing_zeros() as usize;
                let frame = w * 64 + bit;
                if frame < limit_frames {
                    self.bitmap[w] |= 1u64 << bit;
                    self.free_frames -= 1;
                    return Some((frame as u64) * PAGE_SIZE);
                }
            }
        }
        None
    }

    fn alloc_contiguous(&mut self, count: usize) -> Option<u64> {
        if count == 0 {
            return None;
        }
        if count == 1 {
            return self.alloc_frame();
        }
        if self.free_frames < count {
            return None;
        }
        let mut run_start = 0usize;
        let mut run_len = 0usize;
        for frame in 1..self.total_frames {
            if !self.is_used(frame) {
                if run_len == 0 {
                    run_start = frame;
                }
                run_len += 1;
                if run_len == count {
                    for f in run_start..(run_start + count) {
                        self.set_used(f);
                    }
                    self.free_frames -= count;
                    return Some((run_start as u64) * PAGE_SIZE);
                }
            } else {
                run_len = 0;
            }
        }
        None
    }

    fn free_frame(&mut self, phys: u64) {
        let frame = (phys / PAGE_SIZE) as usize;
        if frame == 0 || frame >= self.total_frames {
            return;
        }
        if self.is_used(frame) {
            self.set_free(frame);
            self.free_frames += 1;
            if frame < self.next_hint {
                self.next_hint = frame;
            }
        }
    }

    fn stats(&self) -> FrameStats {
        FrameStats {
            total_usable_frames: self.total_usable,
            free_frames: self.free_frames,
            used_frames: self.total_usable.saturating_sub(self.free_frames),
            max_phys_addr: self.max_phys,
        }
    }
}

static ALLOCATOR: IrqSpinLock<BitmapFrameAllocator> =
    IrqSpinLock::new(BitmapFrameAllocator::empty());

/// Initialize the physical frame allocator from `BootInfo`.
pub fn init(boot_info: &BootInfo) -> FrameStats {
    let regions = unsafe {
        core::slice::from_raw_parts(
            phys_to_virt(boot_info.memory_map_phys) as *const MemoryRegion,
            boot_info.memory_map_len as usize,
        )
    };

    // Determine highest usable physical RAM address.
    let mut highest_usable: u64 = 0;
    for r in regions {
        if r.kind == MemoryKind::Usable {
            let end = r.base.saturating_add(r.length);
            if end > highest_usable {
                highest_usable = end;
            }
        }
    }

    let total_frames = (align_up(highest_usable, PAGE_SIZE) / PAGE_SIZE) as usize;
    let bitmap_words = (total_frames + 63) / 64;
    let bitmap_bytes = align_up((bitmap_words * 8) as u64, PAGE_SIZE) as usize;

    // Locate a usable region above 1 MiB large enough to store the bitmap.
    let mut bitmap_phys: u64 = 0;
    for r in regions {
        if r.kind == MemoryKind::Usable {
            let start = align_up(r.base.max(0x10_0000), PAGE_SIZE);
            let end = align_down(r.base + r.length, PAGE_SIZE);
            if end > start && (end - start) as usize >= bitmap_bytes {
                bitmap_phys = start;
                break;
            }
        }
    }
    assert!(bitmap_phys != 0, "No usable RAM found for physical frame bitmap");

    let bitmap_slice = unsafe {
        core::slice::from_raw_parts_mut(phys_to_virt(bitmap_phys) as *mut u64, bitmap_words)
    };
    // Default everything to used (1).
    bitmap_slice.fill(u64::MAX);

    let mut alloc = ALLOCATOR.lock();
    alloc.bitmap = bitmap_slice;
    alloc.total_frames = total_frames;
    alloc.max_phys = highest_usable;
    alloc.total_usable = 0;
    alloc.free_frames = 0;
    alloc.next_hint = 256; // Skip low 1 MiB legacy area

    // Mark usable RAM regions above 1 MiB as free.
    for r in regions {
        if r.kind == MemoryKind::Usable {
            let start = align_up(r.base.max(0x10_0000), PAGE_SIZE);
            let end = align_down(r.base + r.length, PAGE_SIZE);
            let mut addr = start;
            while addr < end {
                let frame = (addr / PAGE_SIZE) as usize;
                if frame < total_frames && alloc.is_used(frame) {
                    alloc.set_free(frame);
                    alloc.total_usable += 1;
                    alloc.free_frames += 1;
                }
                addr += PAGE_SIZE;
            }
        }
    }

    // Reserve the frames occupied by the bitmap itself!
    let bitmap_frame_start = (bitmap_phys / PAGE_SIZE) as usize;
    let bitmap_frame_count = bitmap_bytes / (PAGE_SIZE as usize);
    for f in bitmap_frame_start..(bitmap_frame_start + bitmap_frame_count) {
        if f < total_frames && !alloc.is_used(f) {
            alloc.set_used(f);
            alloc.free_frames -= 1;
        }
    }

    // Reserve boot-loaded Ring-3 ELF images (`INIT.ELF`, `ZIRVSHELL.ELF`, `ZIRVUI.ELF`).
    for img in [boot_info.init_image, boot_info.shell_image, boot_info.ui_image] {
        if img.phys_base != 0 && img.size > 0 {
            let start = (align_down(img.phys_base, PAGE_SIZE) / PAGE_SIZE) as usize;
            let end = (align_up(img.phys_base + img.size, PAGE_SIZE) / PAGE_SIZE) as usize;
            for f in start..end {
                if f < total_frames && !alloc.is_used(f) {
                    alloc.set_used(f);
                    alloc.free_frames -= 1;
                }
            }
        }
    }

    alloc.stats()
}

/// Allocate a single 4 KiB physical frame.
pub fn alloc_frame() -> Option<u64> {
    ALLOCATOR.lock().alloc_frame()
}

/// Allocate a single 4 KiB physical frame and zero its contents via HHDM.
pub fn alloc_zeroed_frame() -> Option<u64> {
    let phys = alloc_frame()?;
    unsafe {
        core::ptr::write_bytes(phys_to_virt(phys) as *mut u8, 0, PAGE_SIZE as usize);
    }
    Some(phys)
}

/// Allocate a single zeroed 4 KiB physical frame guaranteed to reside below 4 GiB
/// (required for 32-bit DMA engines, AHCI legacy BARs, and SMP AP bootstrap PML4).
pub fn alloc_zeroed_frame_below_4g() -> Option<u64> {
    let phys = ALLOCATOR.lock().alloc_frame_below(0x1_0000_0000)?;
    unsafe {
        core::ptr::write_bytes(phys_to_virt(phys) as *mut u8, 0, PAGE_SIZE as usize);
    }
    Some(phys)
}

/// Allocate `count` physically contiguous 4 KiB frames (useful for DMA / hardware buffers).
#[allow(dead_code)]
pub fn alloc_contiguous(count: usize) -> Option<u64> {
    ALLOCATOR.lock().alloc_contiguous(count)
}

/// Return a physical 4 KiB frame back to the free pool.
pub fn free_frame(phys: u64) {
    ALLOCATOR.lock().free_frame(phys);
}

/// Snapshot current physical memory statistics.
#[allow(dead_code)]
pub fn stats() -> FrameStats {
    ALLOCATOR.lock().stats()
}
