//! 4-Level x86_64 Page Table & `AddressSpace` Manager.
//!
//! Each user `Task` owns an isolated lower-half (`PML4[0..256]`) while sharing
//! the kernel higher-half (`PML4[256..512]`) so interrupts, traps, and syscalls
//! execute without a full page-table teardown on kernel entry.

#![allow(dead_code)]

use crate::arch::{invlpg, write_cr3};
use crate::mm::{frame, kernel_pml4_phys, phys_to_virt};
use zirvos_abi::status::{KResult, Status};

pub const PTE_PRESENT: u64 = 1 << 0;
pub const PTE_WRITABLE: u64 = 1 << 1;
pub const PTE_USER: u64 = 1 << 2;
pub const PTE_WRITE_THROUGH: u64 = 1 << 3;
pub const PTE_NO_CACHE: u64 = 1 << 4;
pub const PTE_PAT: u64 = 1 << 7; // For 4 KiB PTEs: selects IA32_PAT entry PA4 (Write-Combining)
pub const PTE_HUGE: u64 = 1 << 7;
pub const PTE_NO_EXECUTE: u64 = 1 << 63;

const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// Safe, strongly-typed page mapping permission presets (enforcing W^X).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageFlags(pub u64);

impl PageFlags {
    pub const KERNEL_DATA: PageFlags = PageFlags(PTE_PRESENT | PTE_WRITABLE | PTE_NO_EXECUTE);
    pub const KERNEL_RO: PageFlags = PageFlags(PTE_PRESENT | PTE_NO_EXECUTE);
    pub const KERNEL_CODE: PageFlags = PageFlags(PTE_PRESENT);
    pub const USER_RO: PageFlags = PageFlags(PTE_PRESENT | PTE_USER | PTE_NO_EXECUTE);
    pub const USER_RW: PageFlags = PageFlags(PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NO_EXECUTE);
    pub const USER_RX: PageFlags = PageFlags(PTE_PRESENT | PTE_USER);

    /// Construct user page flags from read/write/execute booleans while enforcing W^X.
    pub fn user(writable: bool, executable: bool) -> KResult<Self> {
        if writable && executable {
            // Strict W^X security policy: reject simultaneously writable + executable pages.
            return Err(Status::RightsViolation);
        }
        let mut bits = PTE_PRESENT | PTE_USER;
        if writable {
            bits |= PTE_WRITABLE;
        }
        if !executable {
            bits |= PTE_NO_EXECUTE;
        }
        Ok(PageFlags(bits))
    }
}

#[repr(C, align(4096))]
struct PageTable {
    entries: [u64; 512],
}

/// Hardware 4-level x86_64 address space (root PML4 physical address).
pub struct AddressSpace {
    pml4_phys: u64,
    owns_lower_half: bool,
}

impl AddressSpace {
    /// Wrap an existing PML4 physical address (such as the kernel's root PML4).
    pub const fn from_raw(pml4_phys: u64) -> Self {
        Self {
            pml4_phys,
            owns_lower_half: false,
        }
    }

    /// Create a brand-new user-space `AddressSpace` with an empty lower half
    /// and cloned kernel upper half (`PML4[256..512]`).
    pub fn new_user() -> KResult<Self> {
        let pml4_phys = frame::alloc_zeroed_frame().ok_or(Status::OutOfMemory)?;
        let kernel_pml4 = kernel_pml4_phys();
        unsafe {
            let dst = &mut *(phys_to_virt(pml4_phys) as *mut PageTable);
            let src = &*(phys_to_virt(kernel_pml4) as *const PageTable);
            for i in 256..512 {
                dst.entries[i] = src.entries[i];
            }
        }
        Ok(Self {
            pml4_phys,
            owns_lower_half: true,
        })
    }

    #[inline]
    pub fn pml4_phys(&self) -> u64 {
        self.pml4_phys
    }

    /// Activate this address space on the current CPU (`mov cr3, pml4`).
    #[inline]
    pub unsafe fn activate(&self) {
        write_cr3(self.pml4_phys);
    }

    unsafe fn get_or_create_table(
        table: &mut PageTable,
        idx: usize,
        user_accessible: bool,
    ) -> KResult<&'static mut PageTable> {
        let entry = table.entries[idx];
        if (entry & PTE_PRESENT) != 0 {
            if (entry & PTE_HUGE) != 0 {
                return Err(Status::AlreadyExists);
            }
            if user_accessible && (entry & PTE_USER) == 0 {
                table.entries[idx] = entry | PTE_USER;
            }
            let next_phys = entry & ADDR_MASK;
            return Ok(&mut *(phys_to_virt(next_phys) as *mut PageTable));
        }

        let new_phys = frame::alloc_zeroed_frame().ok_or(Status::OutOfMemory)?;
        let mut flags = PTE_PRESENT | PTE_WRITABLE;
        if user_accessible {
            flags |= PTE_USER;
        }
        table.entries[idx] = new_phys | flags;
        Ok(&mut *(phys_to_virt(new_phys) as *mut PageTable))
    }

    /// Pre-allocate the top-level PDPT page for the PML4 slot covering `vaddr` so that
    /// future user address spaces inherit the shared kernel upper-half slot permanently.
    pub fn ensure_pml4_slot(&mut self, vaddr: u64) -> KResult<()> {
        let p4_idx = ((vaddr >> 39) & 0x1FF) as usize;
        unsafe {
            let p4 = &mut *(phys_to_virt(self.pml4_phys) as *mut PageTable);
            let _ = Self::get_or_create_table(p4, p4_idx, false)?;
        }
        Ok(())
    }

    /// Map a 4 KiB page `vaddr -> paddr` with `flags`.
    pub fn map_4k(&mut self, vaddr: u64, paddr: u64, flags: PageFlags) -> KResult<()> {
        let p4_idx = ((vaddr >> 39) & 0x1FF) as usize;
        let p3_idx = ((vaddr >> 30) & 0x1FF) as usize;
        let p2_idx = ((vaddr >> 21) & 0x1FF) as usize;
        let p1_idx = ((vaddr >> 12) & 0x1FF) as usize;
        let user = (flags.0 & PTE_USER) != 0;

        unsafe {
            let p4 = &mut *(phys_to_virt(self.pml4_phys) as *mut PageTable);
            let p3 = Self::get_or_create_table(p4, p4_idx, user)?;
            let p2 = Self::get_or_create_table(p3, p3_idx, user)?;
            let p1 = Self::get_or_create_table(p2, p2_idx, user)?;
            p1.entries[p1_idx] = (paddr & ADDR_MASK) | flags.0 | PTE_PRESENT;
            invlpg(vaddr);
        }
        Ok(())
    }

    /// Unmap a 4 KiB virtual page and return its previously mapped physical frame.
    #[allow(dead_code)]
    pub fn unmap_4k(&mut self, vaddr: u64) -> Option<u64> {
        let p4_idx = ((vaddr >> 39) & 0x1FF) as usize;
        let p3_idx = ((vaddr >> 30) & 0x1FF) as usize;
        let p2_idx = ((vaddr >> 21) & 0x1FF) as usize;
        let p1_idx = ((vaddr >> 12) & 0x1FF) as usize;

        unsafe {
            let p4 = &*(phys_to_virt(self.pml4_phys) as *const PageTable);
            let e4 = p4.entries[p4_idx];
            if (e4 & PTE_PRESENT) == 0 {
                return None;
            }
            let p3 = &*(phys_to_virt(e4 & ADDR_MASK) as *const PageTable);
            let e3 = p3.entries[p3_idx];
            if (e3 & PTE_PRESENT) == 0 || (e3 & PTE_HUGE) != 0 {
                return None;
            }
            let p2 = &*(phys_to_virt(e3 & ADDR_MASK) as *const PageTable);
            let e2 = p2.entries[p2_idx];
            if (e2 & PTE_PRESENT) == 0 || (e2 & PTE_HUGE) != 0 {
                return None;
            }
            let p1 = &mut *(phys_to_virt(e2 & ADDR_MASK) as *mut PageTable);
            let old = p1.entries[p1_idx];
            if (old & PTE_PRESENT) == 0 {
                return None;
            }
            p1.entries[p1_idx] = 0;
            invlpg(vaddr);
            Some(old & ADDR_MASK)
        }
    }

    /// Software page-table walk translating `vaddr -> paddr`.
    pub fn translate(&self, vaddr: u64) -> Option<u64> {
        let p4_idx = ((vaddr >> 39) & 0x1FF) as usize;
        let p3_idx = ((vaddr >> 30) & 0x1FF) as usize;
        let p2_idx = ((vaddr >> 21) & 0x1FF) as usize;
        let p1_idx = ((vaddr >> 12) & 0x1FF) as usize;

        unsafe {
            let p4 = &*(phys_to_virt(self.pml4_phys) as *const PageTable);
            let e4 = p4.entries[p4_idx];
            if (e4 & PTE_PRESENT) == 0 {
                return None;
            }
            let p3 = &*(phys_to_virt(e4 & ADDR_MASK) as *const PageTable);
            let e3 = p3.entries[p3_idx];
            if (e3 & PTE_PRESENT) == 0 {
                return None;
            }
            if (e3 & PTE_HUGE) != 0 {
                return Some((e3 & 0x000F_FFFF_C000_0000) | (vaddr & 0x3FFF_FFFF));
            }
            let p2 = &*(phys_to_virt(e3 & ADDR_MASK) as *const PageTable);
            let e2 = p2.entries[p2_idx];
            if (e2 & PTE_PRESENT) == 0 {
                return None;
            }
            if (e2 & PTE_HUGE) != 0 {
                return Some((e2 & 0x000F_FFFF_FFE0_0000) | (vaddr & 0x1F_FFFF));
            }
            let p1 = &*(phys_to_virt(e2 & ADDR_MASK) as *const PageTable);
            let e1 = p1.entries[p1_idx];
            if (e1 & PTE_PRESENT) == 0 {
                return None;
            }
            Some((e1 & ADDR_MASK) | (vaddr & 0xFFF))
        }
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        if !self.owns_lower_half || self.pml4_phys == 0 {
            return;
        }
        // Reclaim intermediate page tables in the isolated user lower half (entries 0..256).
        // Backing physical frames owned by VMOs are released by Vmo::drop.
        unsafe {
            let p4 = &*(phys_to_virt(self.pml4_phys) as *const PageTable);
            for i4 in 0..256 {
                let e4 = p4.entries[i4];
                if (e4 & PTE_PRESENT) == 0 {
                    continue;
                }
                let p3_phys = e4 & ADDR_MASK;
                let p3 = &*(phys_to_virt(p3_phys) as *const PageTable);
                for i3 in 0..512 {
                    let e3 = p3.entries[i3];
                    if (e3 & PTE_PRESENT) == 0 || (e3 & PTE_HUGE) != 0 {
                        continue;
                    }
                    let p2_phys = e3 & ADDR_MASK;
                    let p2 = &*(phys_to_virt(p2_phys) as *const PageTable);
                    for i2 in 0..512 {
                        let e2 = p2.entries[i2];
                        if (e2 & PTE_PRESENT) != 0 && (e2 & PTE_HUGE) == 0 {
                            frame::free_frame(e2 & ADDR_MASK);
                        }
                    }
                    frame::free_frame(p2_phys);
                }
                frame::free_frame(p3_phys);
            }
            frame::free_frame(self.pml4_phys);
        }
    }
}
