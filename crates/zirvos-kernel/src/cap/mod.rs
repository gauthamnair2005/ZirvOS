//! Generational Capability Table (`HandleTable` / CSpace).
//!
//! Every `Task` owns an isolated `HandleTable`. There is no global file descriptor table
//! or ambient filesystem authority; every kernel operation requires presenting a valid
//! `Handle` whose generation matches the slot and whose `Rights` contain the required bits.

use alloc::vec::Vec;
use crate::object::KObject;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{Handle, Rights};

/// Maximum capability slots per task.
pub const MAX_HANDLES_PER_TASK: usize = 4096;

/// A capability entry pairing a reference-counted kernel object with its attenuated rights.
#[derive(Clone)]
pub struct CapEntry {
    pub object: KObject,
    pub rights: Rights,
}

struct HandleSlot {
    generation: u16,
    entry: Option<CapEntry>,
}

/// Per-task generational capability table.
pub struct HandleTable {
    slots: Vec<HandleSlot>,
    free_indices: Vec<u16>,
    active_count: usize,
}

impl HandleTable {
    pub fn new() -> Self {
        Self {
            slots: Vec::with_capacity(32),
            free_indices: Vec::new(),
            active_count: 0,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.active_count
    }

    /// Insert a new capability and return its generational `Handle`.
    pub fn insert(&mut self, object: KObject, rights: Rights) -> KResult<Handle> {
        let entry = CapEntry { object, rights };
        if let Some(idx) = self.free_indices.pop() {
            let slot = &mut self.slots[idx as usize];
            // Advance generation (skipping 0 so valid handles always have generation != 0).
            slot.generation = slot.generation.wrapping_add(1);
            if slot.generation == 0 {
                slot.generation = 1;
            }
            slot.entry = Some(entry);
            self.active_count += 1;
            Ok(Handle::new(idx, slot.generation))
        } else {
            if self.slots.len() >= MAX_HANDLES_PER_TASK {
                return Err(Status::OutOfRange);
            }
            let idx = self.slots.len() as u16;
            let gen = 1u16;
            self.slots.push(HandleSlot {
                generation: gen,
                entry: Some(entry),
            });
            self.active_count += 1;
            Ok(Handle::new(idx, gen))
        }
    }

    /// Insert a transferred `CapEntry` directly.
    pub fn insert_entry(&mut self, entry: CapEntry) -> KResult<Handle> {
        self.insert(entry.object, entry.rights)
    }

    /// Resolve a `Handle` and verify it holds all `required` capability rights.
    pub fn get_with_rights(&self, handle: Handle, required: Rights) -> KResult<&CapEntry> {
        if !handle.is_valid() {
            return Err(Status::InvalidHandle);
        }
        let slot = self.slots.get(handle.index()).ok_or(Status::InvalidHandle)?;
        if slot.generation != handle.generation() {
            return Err(Status::InvalidHandle);
        }
        let entry = slot.entry.as_ref().ok_or(Status::InvalidHandle)?;
        if !entry.rights.contains(required) {
            return Err(Status::RightsViolation);
        }
        Ok(entry)
    }

    /// Duplicate an existing handle with attenuated rights (`new_rights = old & mask`).
    ///
    /// Never allows rights amplification; requires `Rights::DUPLICATE`.
    pub fn duplicate(&mut self, handle: Handle, rights_mask: Rights) -> KResult<Handle> {
        let entry = self.get_with_rights(handle, Rights::DUPLICATE)?.clone();
        let attenuated = entry.rights.attenuate(rights_mask);
        self.insert(entry.object, attenuated)
    }

    /// Atomically remove and return a `CapEntry` (used for handle transfer over a `Channel`).
    pub fn take_with_rights(&mut self, handle: Handle, required: Rights) -> KResult<CapEntry> {
        if !handle.is_valid() {
            return Err(Status::InvalidHandle);
        }
        let idx = handle.index();
        let slot = self.slots.get_mut(idx).ok_or(Status::InvalidHandle)?;
        if slot.generation != handle.generation() {
            return Err(Status::InvalidHandle);
        }
        match slot.entry.as_ref() {
            Some(e) if !e.rights.contains(required) => return Err(Status::RightsViolation),
            None => return Err(Status::InvalidHandle),
            _ => {}
        }
        let entry = slot.entry.take().ok_or(Status::InvalidHandle)?;
        self.free_indices.push(idx as u16);
        self.active_count -= 1;
        Ok(entry)
    }

    /// Close a handle, dropping its reference to the underlying kernel object.
    pub fn close(&mut self, handle: Handle) -> KResult<()> {
        let _ = self.take_with_rights(handle, Rights::NONE)?;
        Ok(())
    }
}
