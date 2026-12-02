//! 4-level x86_64 page table builder supporting 1 GiB (`PDPE1GB`), 2 MiB, and 4 KiB pages.
//!
//! Scales cleanly with zero hardcoded RAM ceiling up to the 64 TiB 4-level x86_64
//! architectural HHDM limit (using 1 GiB huge pages when supported by CPUID).

use crate::uefi::{AllocateType, BootServices, MemoryType, EFI_SUCCESS};
use zirvos_abi::PAGE_SIZE;

pub const PTE_PRESENT: u64 = 1 << 0;
pub const PTE_WRITABLE: u64 = 1 << 1;
pub const PTE_HUGE: u64 = 1 << 7;
pub const PTE_NO_EXECUTE: u64 = 1 << 63;

const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
const TWO_MIB: u64 = 2 * 1024 * 1024;
const ONE_GIB: u64 = 1024 * 1024 * 1024;

#[repr(C, align(4096))]
pub struct PageTable {
    pub entries: [u64; 512],
}

pub struct BootMapper<'a> {
    bs: &'a BootServices,
    pml4_phys: u64,
}

impl<'a> BootMapper<'a> {
    pub fn new(bs: &'a BootServices) -> Result<Self, &'static str> {
        let pml4_phys = Self::alloc_zeroed_table(bs)?;
        Ok(Self { bs, pml4_phys })
    }

    pub fn pml4_phys(&self) -> u64 {
        self.pml4_phys
    }

    fn alloc_zeroed_table(bs: &BootServices) -> Result<u64, &'static str> {
        let mut phys: u64 = 0;
        let status = (bs.allocate_pages)(
            AllocateType::AllocateAnyPages,
            MemoryType::LoaderData,
            1,
            &mut phys,
        );
        if status != EFI_SUCCESS {
            return Err("failed to allocate page table frame");
        }
        unsafe {
            core::ptr::write_bytes(phys as *mut u8, 0, PAGE_SIZE as usize);
        }
        Ok(phys)
    }

    unsafe fn next_table(
        &self,
        table: &mut PageTable,
        idx: usize,
    ) -> Result<&'static mut PageTable, &'static str> {
        let entry = table.entries[idx];
        if (entry & PTE_PRESENT) != 0 && (entry & PTE_HUGE) == 0 {
            let next_phys = entry & ADDR_MASK;
            return Ok(&mut *(next_phys as *mut PageTable));
        }
        let next_phys = Self::alloc_zeroed_table(self.bs)?;
        table.entries[idx] = next_phys | PTE_PRESENT | PTE_WRITABLE;
        Ok(&mut *(next_phys as *mut PageTable))
    }

    /// Map a 4 KiB page `virt -> phys` with `flags`.
    pub fn map_4k(&self, virt: u64, phys: u64, flags: u64) -> Result<(), &'static str> {
        let p4_idx = ((virt >> 39) & 0x1FF) as usize;
        let p3_idx = ((virt >> 30) & 0x1FF) as usize;
        let p2_idx = ((virt >> 21) & 0x1FF) as usize;
        let p1_idx = ((virt >> 12) & 0x1FF) as usize;

        unsafe {
            let p4 = &mut *(self.pml4_phys as *mut PageTable);
            let p3 = self.next_table(p4, p4_idx)?;
            let p2 = self.next_table(p3, p3_idx)?;
            let p1 = self.next_table(p2, p2_idx)?;
            p1.entries[p1_idx] = (phys & ADDR_MASK) | flags | PTE_PRESENT;
        }
        Ok(())
    }

    /// Map a 2 MiB huge page `virt -> phys` with `flags`.
    pub fn map_2m(&self, virt: u64, phys: u64, flags: u64) -> Result<(), &'static str> {
        let p4_idx = ((virt >> 39) & 0x1FF) as usize;
        let p3_idx = ((virt >> 30) & 0x1FF) as usize;
        let p2_idx = ((virt >> 21) & 0x1FF) as usize;

        unsafe {
            let p4 = &mut *(self.pml4_phys as *mut PageTable);
            let p3 = self.next_table(p4, p4_idx)?;
            let p2 = self.next_table(p3, p3_idx)?;
            p2.entries[p2_idx] = (phys & 0x000F_FFFF_FFE0_0000) | flags | PTE_PRESENT | PTE_HUGE;
        }
        Ok(())
    }

    /// Map a 1 GiB huge page `virt -> phys` with `flags` (requires CPUID `PDPE1GB`).
    pub fn map_1g(&self, virt: u64, phys: u64, flags: u64) -> Result<(), &'static str> {
        let p4_idx = ((virt >> 39) & 0x1FF) as usize;
        let p3_idx = ((virt >> 30) & 0x1FF) as usize;

        unsafe {
            let p4 = &mut *(self.pml4_phys as *mut PageTable);
            let p3 = self.next_table(p4, p4_idx)?;
            p3.entries[p3_idx] = (phys & 0x000F_FFFF_C000_0000) | flags | PTE_PRESENT | PTE_HUGE;
        }
        Ok(())
    }

    /// Map an arbitrary physical span (up to 64 TiB) using 1 GiB huge pages when available
    /// and 2 MiB huge pages for sub-GiB remainders or CPUs without `PDPE1GB`.
    pub fn map_range_smart(
        &self,
        virt_start: u64,
        phys_start: u64,
        len: u64,
        flags: u64,
        use_1g_pages: bool,
    ) -> Result<(), &'static str> {
        let mut offset = 0u64;
        while offset < len {
            let v = virt_start + offset;
            let p = phys_start + offset;
            let rem = len - offset;
            if use_1g_pages && rem >= ONE_GIB && (v % ONE_GIB) == 0 && (p % ONE_GIB) == 0 {
                self.map_1g(v, p, flags)?;
                offset += ONE_GIB;
            } else {
                self.map_2m(v, p, flags)?;
                offset += TWO_MIB;
            }
        }
        Ok(())
    }
}
