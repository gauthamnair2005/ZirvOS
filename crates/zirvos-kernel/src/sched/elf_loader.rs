//! User-space ELF64 loader for ZirvOS tasks.
//!
//! Maps `PT_LOAD` segments into a task's isolated lower-half `AddressSpace` and `Vmar`
//! with strict W^X enforcement, plus allocates a 64 KiB Ring-3 user stack.

use crate::mm::frame;
use crate::mm::paging::{AddressSpace, PageFlags};
use crate::mm::phys_to_virt;
use crate::mm::vmar::Vmar;
use zirvos_abi::elf::{Elf64, PF_W, PF_X, PT_LOAD};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{align_down, align_up, PAGE_SIZE, USER_ADDR_MAX, USER_STACK_SIZE, USER_STACK_TOP};

pub struct LoadedUserImage {
    pub entry_rip: u64,
    pub user_rsp: u64,
}

/// Load a validated ELF64 binary into `space` + `vmar` and map a fresh Ring-3 user stack.
pub fn load_user_elf(
    elf_bytes: &[u8],
    space: &mut AddressSpace,
    vmar: &mut Vmar,
) -> KResult<LoadedUserImage> {
    let elf = Elf64::parse(elf_bytes).map_err(|_| Status::InvalidArg)?;
    let entry = elf.entry_point();
    if entry == 0 || entry >= USER_ADDR_MAX {
        return Err(Status::BadAddress);
    }

    for i in 0..elf.program_header_count() {
        let ph = match elf.program_header(i) {
            Some(p) if p.p_type == PT_LOAD && p.p_memsz > 0 => p,
            _ => continue,
        };

        let seg_start = align_down(ph.p_vaddr, PAGE_SIZE);
        let seg_end = align_up(ph.p_vaddr.saturating_add(ph.p_memsz), PAGE_SIZE);
        if seg_end > USER_ADDR_MAX || seg_end <= seg_start {
            return Err(Status::BadAddress);
        }

        let writable = (ph.p_flags & PF_W) != 0;
        let executable = (ph.p_flags & PF_X) != 0;
        let flags = PageFlags::user(writable, executable)?;
        let seg_len = seg_end - seg_start;
        let pages = (seg_len / PAGE_SIZE) as usize;

        vmar.reserve_fixed(seg_start, seg_len, None, "elf_segment")?;

        let src_data = elf.segment_data(&ph).ok_or(Status::InvalidArg)?;
        let file_start = ph.p_vaddr;
        let file_end = ph.p_vaddr + (src_data.len() as u64);

        for p in 0..pages {
            let page_vaddr = seg_start + (p as u64) * PAGE_SIZE;
            let phys = frame::alloc_zeroed_frame().ok_or(Status::OutOfMemory)?;

            // Copy overlapping portion of segment file data into this zeroed physical frame.
            let copy_start = page_vaddr.max(file_start);
            let copy_end = (page_vaddr + PAGE_SIZE).min(file_end);
            if copy_end > copy_start {
                let src_off = (copy_start - file_start) as usize;
                let dst_off = (copy_start - page_vaddr) as usize;
                let count = (copy_end - copy_start) as usize;
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        src_data.as_ptr().add(src_off),
                        (phys_to_virt(phys) as *mut u8).add(dst_off),
                        count,
                    );
                }
            }

            space.map_4k(page_vaddr, phys, flags)?;
        }
    }

    // Allocate & map Ring-3 user stack (64 KiB, RW + NX)
    let stack_base = USER_STACK_TOP - USER_STACK_SIZE;
    vmar.reserve_fixed(stack_base, USER_STACK_SIZE, None, "user_stack")?;
    let stack_pages = (USER_STACK_SIZE / PAGE_SIZE) as usize;
    for p in 0..stack_pages {
        let phys = frame::alloc_zeroed_frame().ok_or(Status::OutOfMemory)?;
        let vaddr = stack_base + (p as u64) * PAGE_SIZE;
        space.map_4k(vaddr, phys, PageFlags::USER_RW)?;
    }

    // 16-byte aligned user RSP (with 16-byte headroom below USER_STACK_TOP)
    Ok(LoadedUserImage {
        entry_rip: entry,
        user_rsp: USER_STACK_TOP - 16,
    })
}
