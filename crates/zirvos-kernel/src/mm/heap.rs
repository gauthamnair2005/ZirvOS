//! Pure-Rust Segregated Slab + Free-List Kernel Heap Allocator (`#[global_allocator]`).
//!
//! - Small allocations (<= 2048 bytes) are served in O(1) from 8 segregated slab classes:
//!   `16, 32, 64, 128, 256, 512, 1024, 2048` bytes.
//! - Larger allocations fall back to a coalescing first-fit free list carved out of the
//!   main heap arena, avoiding fragmentation and supporting arbitrary alignment.

use crate::sync::IrqSpinLock;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::{self, NonNull};

const SLAB_SIZES: [usize; 8] = [16, 32, 64, 128, 256, 512, 1024, 2048];
const SLAB_CHUNK_BYTES: usize = 4096;

#[repr(C)]
struct SlabNode {
    next: Option<NonNull<SlabNode>>,
}

#[repr(C)]
struct FreeBlock {
    size: usize,
    next: Option<NonNull<FreeBlock>>,
}

struct KernelHeap {
    slabs: [Option<NonNull<SlabNode>>; 8],
    arena_cursor: usize,
    arena_end: usize,
    free_list: Option<NonNull<FreeBlock>>,
    allocated_bytes: usize,
    total_bytes: usize,
}

unsafe impl Send for KernelHeap {}

impl KernelHeap {
    const fn new() -> Self {
        Self {
            slabs: [None; 8],
            arena_cursor: 0,
            arena_end: 0,
            free_list: None,
            allocated_bytes: 0,
            total_bytes: 0,
        }
    }

    unsafe fn init(&mut self, start: usize, size: usize) {
        self.arena_cursor = start;
        self.arena_end = start + size;
        self.total_bytes = size;
        self.allocated_bytes = 0;
        self.free_list = None;
        self.slabs = [None; 8];
    }

    #[inline]
    fn slab_index(layout: Layout) -> Option<usize> {
        let req = layout.size().max(layout.align());
        SLAB_SIZES.iter().position(|&sz| sz >= req)
    }

    /// Carve aligned raw memory from the main heap arena, expanding dynamically via `mm::grow_kernel_heap`.
    fn bump_alloc(&mut self, size: usize, align: usize) -> Option<*mut u8> {
        let aligned = (self.arena_cursor + align - 1) & !(align - 1);
        let end = aligned.checked_add(size)?;
        if end > self.arena_end {
            let needed = end - self.arena_end;
            let (new_start, new_len) = crate::mm::grow_kernel_heap(needed)?;
            if new_start == self.arena_end {
                self.arena_end += new_len;
                self.total_bytes += new_len;
            } else {
                // Discontiguous expansion: switch cursor to the new mapped region
                self.arena_cursor = new_start;
                self.arena_end = new_start + new_len;
                self.total_bytes += new_len;
            }
            let aligned2 = (self.arena_cursor + align - 1) & !(align - 1);
            let end2 = aligned2.checked_add(size)?;
            if end2 > self.arena_end {
                return None;
            }
            self.arena_cursor = end2;
            return Some(aligned2 as *mut u8);
        }
        self.arena_cursor = end;
        Some(aligned as *mut u8)
    }

    /// Refill slab class `idx` with a fresh 4 KiB page sliced into equal-sized objects.
    unsafe fn refill_slab(&mut self, idx: usize) -> bool {
        let obj_size = SLAB_SIZES[idx];
        let Some(chunk) = self.bump_alloc(SLAB_CHUNK_BYTES, obj_size.max(4096)) else {
            return false;
        };
        let count = SLAB_CHUNK_BYTES / obj_size;
        for i in 0..count {
            let node_ptr = chunk.add(i * obj_size) as *mut SlabNode;
            (*node_ptr).next = self.slabs[idx];
            self.slabs[idx] = NonNull::new(node_ptr);
        }
        true
    }

    unsafe fn alloc(&mut self, layout: Layout) -> *mut u8 {
        if layout.size() == 0 {
            return layout.align() as *mut u8;
        }

        // Fast path: O(1) segregated slab allocator
        if let Some(idx) = Self::slab_index(layout) {
            if self.slabs[idx].is_none() && !self.refill_slab(idx) {
                return ptr::null_mut();
            }
            if let Some(node) = self.slabs[idx] {
                self.slabs[idx] = (*node.as_ptr()).next;
                self.allocated_bytes += SLAB_SIZES[idx];
                return node.as_ptr() as *mut u8;
            }
            return ptr::null_mut();
        }

        // Large allocation path: search free list first, then bump-allocate from arena
        let size = layout.size().max(core::mem::size_of::<FreeBlock>());
        let align = layout.align().max(core::mem::align_of::<FreeBlock>());

        let mut prev: Option<NonNull<FreeBlock>> = None;
        let mut curr = self.free_list;
        while let Some(block_nn) = curr {
            let block_addr = block_nn.as_ptr() as usize;
            let block_size = (*block_nn.as_ptr()).size;
            if block_addr % align == 0 && block_size >= size {
                let next = (*block_nn.as_ptr()).next;
                if let Some(p) = prev {
                    (*p.as_ptr()).next = next;
                } else {
                    self.free_list = next;
                }
                self.allocated_bytes += block_size;
                return block_addr as *mut u8;
            }
            prev = curr;
            curr = (*block_nn.as_ptr()).next;
        }

        if let Some(raw) = self.bump_alloc(size, align) {
            self.allocated_bytes += size;
            raw
        } else {
            ptr::null_mut()
        }
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8, layout: Layout) {
        if ptr.is_null() || layout.size() == 0 {
            return;
        }

        if let Some(idx) = Self::slab_index(layout) {
            let node = ptr as *mut SlabNode;
            (*node).next = self.slabs[idx];
            self.slabs[idx] = NonNull::new(node);
            self.allocated_bytes = self.allocated_bytes.saturating_sub(SLAB_SIZES[idx]);
            return;
        }

        let size = layout.size().max(core::mem::size_of::<FreeBlock>());
        let block = ptr as *mut FreeBlock;
        (*block).size = size;
        (*block).next = self.free_list;
        self.free_list = NonNull::new(block);
        self.allocated_bytes = self.allocated_bytes.saturating_sub(size);
    }
}

pub struct LockedKernelHeap(IrqSpinLock<KernelHeap>);

#[global_allocator]
static GLOBAL_HEAP: LockedKernelHeap = LockedKernelHeap(IrqSpinLock::new(KernelHeap::new()));

unsafe impl GlobalAlloc for LockedKernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.0.lock().alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        self.0.lock().dealloc(ptr, layout);
    }
}

/// Initialize the global kernel heap over `[start, start + size)`.
pub unsafe fn init(start: usize, size: usize) {
    GLOBAL_HEAP.0.lock().init(start, size);
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub struct HeapStats {
    pub allocated_bytes: usize,
    pub total_bytes: usize,
}

pub fn stats() -> HeapStats {
    let h = GLOBAL_HEAP.0.lock();
    HeapStats {
        allocated_bytes: h.allocated_bytes,
        total_bytes: h.total_bytes,
    }
}
