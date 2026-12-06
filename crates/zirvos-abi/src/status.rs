//! Structured error & status codes for ZirvOS.
//!
//! ZirvOS does NOT use POSIX `errno` or negative-integer C conventions.
//! Every syscall returns a packed `(Status, value)` pair (in `rax` and `rdx`
//! respectively, or `Status` encoded directly in `rax` as an explicit signed/unsigned code).

/// Canonical status code returned by kernel operations and syscalls.
#[repr(i64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Operation completed successfully.
    Ok = 0,
    /// Unspecified internal kernel error.
    Internal = -1,
    /// Caller supplied an invalid argument, null pointer, or unaligned address.
    InvalidArg = -2,
    /// Handle is invalid, closed, or has a stale generation tag.
    InvalidHandle = -3,
    /// Handle does not possess the required capability rights.
    RightsViolation = -4,
    /// Handle refers to a kernel object of a different type than expected.
    WrongType = -5,
    /// Operation denied by security/capability policy.
    AccessDenied = -6,
    /// Kernel or target task is out of physical or virtual memory.
    OutOfMemory = -7,
    /// Resource or service was not found.
    NotFound = -8,
    /// Resource already exists or address range overlaps an existing mapping.
    AlreadyExists = -9,
    /// Non-blocking operation cannot complete immediately (e.g., empty channel).
    WouldBlock = -10,
    /// Remote endpoint of a Channel was closed.
    PeerClosed = -11,
    /// Provided buffer is too small for the requested data or handles.
    BufferTooSmall = -12,
    /// Object is in a state that forbids the requested operation.
    BadState = -13,
    /// Deadline elapsed before the requested signal/event arrived.
    TimedOut = -14,
    /// Requested operation or syscall is not supported.
    NotSupported = -15,
    /// User-space pointer is outside the valid lower-half address space or unmapped.
    BadAddress = -16,
    /// Resource quota or table capacity exceeded.
    OutOfRange = -17,
    /// Target filesystem, volume, or file is read-only or immutable (WORM).
    ReadOnly = -18,
    /// Encrypted volume is locked and requires passphrase unlock before access.
    Locked = -19,
    /// Cryptographic integrity (AEAD tag, CRC32C, or SHA-256 Merkle root) check failed.
    IntegrityError = -20,
}

impl Status {
    #[inline]
    pub const fn is_ok(self) -> bool {
        matches!(self, Status::Ok)
    }

    #[inline]
    pub const fn as_i64(self) -> i64 {
        self as i64
    }

    #[inline]
    pub const fn from_i64(code: i64) -> Self {
        match code {
            0 => Status::Ok,
            -1 => Status::Internal,
            -2 => Status::InvalidArg,
            -3 => Status::InvalidHandle,
            -4 => Status::RightsViolation,
            -5 => Status::WrongType,
            -6 => Status::AccessDenied,
            -7 => Status::OutOfMemory,
            -8 => Status::NotFound,
            -9 => Status::AlreadyExists,
            -10 => Status::WouldBlock,
            -11 => Status::PeerClosed,
            -12 => Status::BufferTooSmall,
            -13 => Status::BadState,
            -14 => Status::TimedOut,
            -15 => Status::NotSupported,
            -16 => Status::BadAddress,
            -17 => Status::OutOfRange,
            -18 => Status::ReadOnly,
            -19 => Status::Locked,
            -20 => Status::IntegrityError,
            _ => Status::Internal,
        }
    }
}

pub type KResult<T> = Result<T, Status>;
