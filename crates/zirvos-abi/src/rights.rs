//! Capability Handles and fine-grained Rights bitflags.
//!
//! Handles are generational, unforgeable per-task capability references.
//! Every kernel object operation validates both the object type and the
//! exact `Rights` bitmask carried by the handle.

use core::ops::{BitAnd, BitOr, Not};

/// Generational capability handle.
///
/// Layout (32 bits):
/// - Bits `0..16`: slot index in the task's `HandleTable` (0..65535)
/// - Bits `16..32`: non-zero generation counter (detects use-after-close / ABA)
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Handle(pub u32);

impl Handle {
    /// Sentinel invalid handle.
    pub const INVALID: Handle = Handle(0);

    #[inline]
    pub const fn new(index: u16, generation: u16) -> Self {
        Handle(((generation as u32) << 16) | (index as u32))
    }

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.generation() != 0
    }

    #[inline]
    pub const fn index(self) -> usize {
        (self.0 & 0xFFFF) as usize
    }

    #[inline]
    pub const fn generation(self) -> u16 {
        (self.0 >> 16) as u16
    }

    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }

    #[inline]
    pub const fn from_raw(raw: u32) -> Self {
        Handle(raw)
    }
}

/// Fine-grained capability rights bitmask.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rights(pub u32);

impl Rights {
    pub const NONE: Rights = Rights(0);
    /// Duplicate this handle (with equal or attenuated rights).
    pub const DUPLICATE: Rights = Rights(1 << 0);
    /// Transfer this handle over a Channel to another task.
    pub const TRANSFER: Rights = Rights(1 << 1);
    /// Read data/messages from the object.
    pub const READ: Rights = Rights(1 << 2);
    /// Write data/messages to the object.
    pub const WRITE: Rights = Rights(1 << 3);
    /// Map memory (VMO) into an address space or map into a VMAR.
    pub const MAP: Rights = Rights(1 << 4);
    /// Execute code from a mapped VMO.
    pub const EXECUTE: Rights = Rights(1 << 5);
    /// Wait on or bind signals on this object to a Port.
    pub const WAIT: Rights = Rights(1 << 6);
    /// Assert/clear user-controlled signals on this object.
    pub const SIGNAL: Rights = Rights(1 << 7);
    /// Manage lifecycle (resize VMO, kill task, arm timer, bind IRQ).
    pub const MANAGE: Rights = Rights(1 << 8);
    /// Inspect object metadata / statistics.
    pub const INSPECT: Rights = Rights(1 << 9);
    /// Access hardware MMIO or I/O ports (for user-space drivers).
    pub const HARDWARE: Rights = Rights(1 << 10);

    /// Default rights for a newly created Channel endpoint.
    pub const DEFAULT_CHANNEL: Rights = Rights(
        Self::TRANSFER.0
            | Self::READ.0
            | Self::WRITE.0
            | Self::WAIT.0
            | Self::SIGNAL.0
            | Self::INSPECT.0,
    );

    /// Default rights for a newly created VMO.
    pub const DEFAULT_VMO: Rights = Rights(
        Self::DUPLICATE.0
            | Self::TRANSFER.0
            | Self::READ.0
            | Self::WRITE.0
            | Self::MAP.0
            | Self::MANAGE.0
            | Self::INSPECT.0,
    );

    /// Default rights for a newly created Port.
    pub const DEFAULT_PORT: Rights = Rights(
        Self::DUPLICATE.0
            | Self::TRANSFER.0
            | Self::READ.0
            | Self::WRITE.0
            | Self::WAIT.0
            | Self::INSPECT.0,
    );

    /// Default rights for a newly created Timer.
    pub const DEFAULT_TIMER: Rights = Rights(
        Self::DUPLICATE.0
            | Self::TRANSFER.0
            | Self::WAIT.0
            | Self::MANAGE.0
            | Self::INSPECT.0,
    );

    /// Default rights for a newly created Task handle.
    pub const DEFAULT_TASK: Rights = Rights(
        Self::DUPLICATE.0
            | Self::TRANSFER.0
            | Self::MANAGE.0
            | Self::INSPECT.0
            | Self::WAIT.0,
    );

    #[inline]
    pub const fn bits(self) -> u32 {
        self.0
    }

    #[inline]
    pub const fn from_bits(bits: u32) -> Self {
        Rights(bits)
    }

    #[inline]
    pub const fn contains(self, required: Rights) -> bool {
        (self.0 & required.0) == required.0
    }

    /// Attenuate rights: can only remove bits, never amplify.
    #[inline]
    pub const fn attenuate(self, mask: Rights) -> Rights {
        Rights(self.0 & mask.0)
    }
}

impl BitOr for Rights {
    type Output = Self;
    #[inline]
    fn bitor(self, rhs: Self) -> Self {
        Rights(self.0 | rhs.0)
    }
}

impl BitAnd for Rights {
    type Output = Self;
    #[inline]
    fn bitand(self, rhs: Self) -> Self {
        Rights(self.0 & rhs.0)
    }
}

impl Not for Rights {
    type Output = Self;
    #[inline]
    fn not(self) -> Self {
        Rights(!self.0)
    }
}
