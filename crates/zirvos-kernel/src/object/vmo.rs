//! Virtual Memory Object (`Vmo`).
//!
//! A `Vmo` represents a page-backed memory object independent of any single process
//! address space. Tasks can read/write a `Vmo` directly via syscalls, map it into their
//! `Vmar`, or transfer a `Vmo` capability over a `Channel` for zero-copy shared memory!

use alloc::sync::Arc;
use alloc::vec::Vec;
use crate::mm::{frame, phys_to_virt};
use crate::object::alloc_object_id;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{align_up, PAGE_SIZE};

/// Sanity ceiling for a single VMO allocation (scales with installed RAM; capped only by HHDM).
const MAX_VMO_SIZE: u64 = 16 * 1024 * 1024 * 1024; // 16 GiB per VMO object

/// Reference-counted Virtual Memory Object.
/// Physical backing frames are immutable after creation, enabling lock-free high-FPS VRAM blits.
pub struct Vmo {
    id: u64,
    frames: Vec<u64>,
    size_bytes: u64,
}

impl Vmo {
    /// Allocate a new zero-initialized `Vmo` rounded up to 4 KiB pages.
    pub fn create(size_bytes: u64) -> KResult<Arc<Self>> {
        if size_bytes == 0 || size_bytes > MAX_VMO_SIZE {
            return Err(Status::InvalidArg);
        }
        let aligned = align_up(size_bytes, PAGE_SIZE);
        let page_count = (aligned / PAGE_SIZE) as usize;
        let mut frames = Vec::with_capacity(page_count);

        for _ in 0..page_count {
            match frame::alloc_zeroed_frame() {
                Some(phys) => frames.push(phys),
                None => {
                    for f in frames {
                        frame::free_frame(f);
                    }
                    return Err(Status::OutOfMemory);
                }
            }
        }

        Ok(Arc::new(Self {
            id: alloc_object_id(),
            frames,
            size_bytes: aligned,
        }))
    }

    #[allow(dead_code)]
    #[inline]
    pub fn id(&self) -> u64 {
        self.id
    }

    #[inline(always)]
    pub fn size(&self) -> u64 {
        self.size_bytes
    }

    /// Lock-free slice of backing physical frames (immutable for the lifetime of the `Vmo`).
    #[inline(always)]
    pub fn frames(&self) -> &[u64] {
        &self.frames
    }

    /// Return the physical frame backing `page_index` (lock-free O(1)).
    #[inline(always)]
    pub fn frame_at(&self, page_index: usize) -> Option<u64> {
        self.frames.get(page_index).copied()
    }

    /// Copy bytes out of the VMO starting at `offset` into `dst`.
    pub fn read(&self, offset: u64, dst: &mut [u8]) -> KResult<usize> {
        if offset > self.size_bytes {
            return Err(Status::OutOfRange);
        }
        let available = (self.size_bytes - offset) as usize;
        let to_read = dst.len().min(available);
        let mut copied = 0usize;

        while copied < to_read {
            let cur = (offset as usize) + copied;
            let page_idx = cur / (PAGE_SIZE as usize);
            let page_off = cur % (PAGE_SIZE as usize);
            let chunk = ((PAGE_SIZE as usize) - page_off).min(to_read - copied);
            let phys = self.frames[page_idx];
            unsafe {
                let src_ptr = (phys_to_virt(phys) as *const u8).add(page_off);
                core::ptr::copy_nonoverlapping(src_ptr, dst.as_mut_ptr().add(copied), chunk);
            }
            copied += chunk;
        }
        Ok(copied)
    }

    /// Copy bytes from `src` into the VMO starting at `offset`.
    pub fn write(&self, offset: u64, src: &[u8]) -> KResult<usize> {
        if offset > self.size_bytes {
            return Err(Status::OutOfRange);
        }
        let available = (self.size_bytes - offset) as usize;
        let to_write = src.len().min(available);
        let mut copied = 0usize;

        while copied < to_write {
            let cur = (offset as usize) + copied;
            let page_idx = cur / (PAGE_SIZE as usize);
            let page_off = cur % (PAGE_SIZE as usize);
            let chunk = ((PAGE_SIZE as usize) - page_off).min(to_write - copied);
            let phys = self.frames[page_idx];
            unsafe {
                let dst_ptr = (phys_to_virt(phys) as *mut u8).add(page_off);
                core::ptr::copy_nonoverlapping(src.as_ptr().add(copied), dst_ptr, chunk);
            }
            copied += chunk;
        }
        Ok(copied)
    }
}

impl Drop for Vmo {
    fn drop(&mut self) {
        for &phys in &self.frames {
            frame::free_frame(phys);
        }
    }
}
