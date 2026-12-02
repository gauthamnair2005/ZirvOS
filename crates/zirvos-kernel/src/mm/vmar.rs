//! Virtual Memory Address Region (`Vmar`).
//!
//! Tracks all non-overlapping virtual mappings inside a task's user address space,
//! allocates virtual ranges for `sys_vmo_map`, and preserves `Arc<Vmo>` ownership
//! for mapped objects so backing frames stay alive as long as they remain mapped.

use alloc::sync::Arc;
use alloc::vec::Vec;
use crate::object::vmo::Vmo;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{align_up, PAGE_SIZE, USER_ADDR_MAX};

/// Base virtual address for dynamically allocated VMO mappings (64 MiB).
const DYNAMIC_MAP_BASE: u64 = 0x0000_0000_4000_0000;

#[allow(dead_code)]
#[derive(Clone)]
pub struct VmarMapping {
    pub base: u64,
    pub len: u64,
    pub vmo: Option<Arc<Vmo>>,
    pub label: &'static str,
}

/// Tracks mapped virtual ranges for a single `Task`.
pub struct Vmar {
    mappings: Vec<VmarMapping>,
    next_dynamic: u64,
}

impl Vmar {
    pub fn new() -> Self {
        Self {
            mappings: Vec::new(),
            next_dynamic: DYNAMIC_MAP_BASE,
        }
    }

    fn overlaps(&self, base: u64, len: u64) -> bool {
        let end = match base.checked_add(len) {
            Some(e) => e,
            None => return true,
        };
        for m in &self.mappings {
            let m_end = m.base + m.len;
            if base < m_end && m.base < end {
                return true;
            }
        }
        false
    }

    /// Reserve an explicit fixed virtual address range (used by ELF loader and user stack).
    pub fn reserve_fixed(
        &mut self,
        base: u64,
        len: u64,
        vmo: Option<Arc<Vmo>>,
        label: &'static str,
    ) -> KResult<()> {
        let aligned_len = align_up(len, PAGE_SIZE);
        if aligned_len == 0 || base + aligned_len > USER_ADDR_MAX {
            return Err(Status::InvalidArg);
        }
        if self.overlaps(base, aligned_len) {
            return Err(Status::AlreadyExists);
        }
        self.mappings.push(VmarMapping {
            base,
            len: aligned_len,
            vmo,
            label,
        });
        Ok(())
    }

    /// Allocate a free page-aligned virtual address range of `len` bytes for a VMO mapping.
    pub fn allocate_range(
        &mut self,
        len: u64,
        vmo: Option<Arc<Vmo>>,
        label: &'static str,
    ) -> KResult<u64> {
        let aligned_len = align_up(len, PAGE_SIZE);
        if aligned_len == 0 {
            return Err(Status::InvalidArg);
        }
        let mut candidate = align_up(self.next_dynamic, PAGE_SIZE);
        while candidate.saturating_add(aligned_len) <= USER_ADDR_MAX {
            if !self.overlaps(candidate, aligned_len) {
                self.mappings.push(VmarMapping {
                    base: candidate,
                    len: aligned_len,
                    vmo,
                    label,
                });
                // Leave a 1-page guard gap after each dynamic mapping.
                self.next_dynamic = candidate + aligned_len + PAGE_SIZE;
                return Ok(candidate);
            }
            candidate += PAGE_SIZE;
        }
        Err(Status::OutOfMemory)
    }

    #[allow(dead_code)]
    pub fn mapping_count(&self) -> usize {
        self.mappings.len()
    }
}
