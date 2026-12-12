//! Native ZirvOS Package (`.zapp`) & System Update (`.zupd`) Formats (`#![no_std]`)
//!
//! Shared binary wire layouts and parsers for:
//! - `.zapp` (`ZAPP1`): Signed Ring-3 ZirvSDK application bundles with explicit capability permissions.
//! - `.zupd` (`ZUPD1`): Signed OTA system update bundles supporting both installed ZirvFS v2.0
//!   atomic snapshot upgrades and LiveCD volatile RAM overlay hot-updates.

/// Magic header for ZirvOS Application Packages (`.zapp`).
pub const ZAPP_MAGIC: [u8; 8] = *b"ZAPP1\0\0\0";

/// Magic header for ZirvOS System Update Bundles (`.zupd`).
pub const ZUPD_MAGIC: [u8; 8] = *b"ZUPD1\0\0\0";

/// Capability permission flags declared by `.zapp` packages and enforced by the kernel/launcher.
pub struct ZappPerms;

impl ZappPerms {
    pub const STORAGE_HOME: u32 = 1 << 0;
    pub const STORAGE_ALL: u32 = 1 << 1;
    pub const NET_HTTP: u32 = 1 << 2;
    pub const NET_HTTPS: u32 = 1 << 3;
    pub const AUDIO: u32 = 1 << 4;
    pub const GPU_3D: u32 = 1 << 5;
    pub const CLIPBOARD: u32 = 1 << 6;
    pub const ADMIN_PROMPT: u32 = 1 << 7;
    pub const BLUETOOTH: u32 = 1 << 8;
}

/// Fixed 160-byte `.zapp` binary header (little-endian).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ZappHeader {
    pub magic: [u8; 8],
    pub format_ver: u16,
    pub flags: u16,
    pub perms: u32,
    pub app_id: [u8; 24],
    pub version: [u8; 16],
    pub author: [u8; 24],
    pub manifest_offset: u32,
    pub manifest_len: u32,
    pub payload_offset: u32,
    pub payload_len: u32,
    pub payload_sha256: [u8; 32],
    pub ed25519_sig: [u8; 64],
}

impl Default for ZappHeader {
    fn default() -> Self {
        Self {
            magic: ZAPP_MAGIC,
            format_ver: 1,
            flags: 0,
            perms: 0,
            app_id: [0; 24],
            version: [0; 16],
            author: [0; 24],
            manifest_offset: 0,
            manifest_len: 0,
            payload_offset: 0,
            payload_len: 0,
            payload_sha256: [0; 32],
            ed25519_sig: [0; 64],
        }
    }
}

impl ZappHeader {
    pub const SIZE: usize = core::mem::size_of::<Self>();

    /// Validate header magic, version, and slice bounds inside `raw`.
    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < Self::SIZE {
            return None;
        }
        let hdr = unsafe { core::ptr::read_unaligned(raw.as_ptr() as *const Self) };
        if hdr.magic != ZAPP_MAGIC || hdr.format_ver == 0 {
            return None;
        }
        let m_end = (hdr.manifest_offset as usize).checked_add(hdr.manifest_len as usize)?;
        let p_end = (hdr.payload_offset as usize).checked_add(hdr.payload_len as usize)?;
        if m_end > raw.len() || p_end > raw.len() {
            return None;
        }
        Some(hdr)
    }

    /// Serialize header to fixed byte array.
    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        unsafe {
            core::ptr::copy_nonoverlapping(
                (self as *const Self) as *const u8,
                out.as_mut_ptr(),
                Self::SIZE,
            );
        }
        out
    }
}

/// Update channel classification inside `.zupd`.
pub const ZUPD_CHAN_STABLE: u8 = 0;
pub const ZUPD_CHAN_BETA: u8 = 1;
pub const ZUPD_CHAN_NIGHTLY: u8 = 2;

/// Component flags packed inside a `.zupd` update bundle.
pub const ZUPD_HAS_BOOTLOADER: u32 = 1 << 0;
pub const ZUPD_HAS_KERNEL: u32 = 1 << 1;
pub const ZUPD_HAS_ROOTFS: u32 = 1 << 2;
pub const ZUPD_HAS_ZIRVUI: u32 = 1 << 3;
pub const ZUPD_HAS_ZIRVSHELL: u32 = 1 << 4;
pub const ZUPD_LIVE_RAM_COMPAT: u32 = 1 << 5;

/// Fixed 176-byte `.zupd` OTA system update header (little-endian).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ZupdHeader {
    pub magic: [u8; 8],
    pub format_ver: u16,
    pub channel: u8,
    pub requires_reboot: u8,
    pub component_flags: u32,
    pub target_version: [u8; 16],
    pub min_from_version: [u8; 16],
    pub build_commit: [u8; 16],
    pub payload_offset: u32,
    pub payload_len: u32,
    pub merkle_root: [u8; 32],
    pub payload_sha256: [u8; 32],
    pub ed25519_sig: [u8; 64],
}

impl Default for ZupdHeader {
    fn default() -> Self {
        Self {
            magic: ZUPD_MAGIC,
            format_ver: 1,
            channel: ZUPD_CHAN_STABLE,
            requires_reboot: 0,
            component_flags: 0,
            target_version: [0; 16],
            min_from_version: [0; 16],
            build_commit: [0; 16],
            payload_offset: 0,
            payload_len: 0,
            merkle_root: [0; 32],
            payload_sha256: [0; 32],
            ed25519_sig: [0; 64],
        }
    }
}

impl ZupdHeader {
    pub const SIZE: usize = core::mem::size_of::<Self>();

    /// Validate `.zupd` magic, format version, and payload bounds.
    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < Self::SIZE {
            return None;
        }
        let hdr = unsafe { core::ptr::read_unaligned(raw.as_ptr() as *const Self) };
        if hdr.magic != ZUPD_MAGIC || hdr.format_ver == 0 {
            return None;
        }
        let p_end = (hdr.payload_offset as usize).checked_add(hdr.payload_len as usize)?;
        if p_end > raw.len() {
            return None;
        }
        Some(hdr)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        unsafe {
            core::ptr::copy_nonoverlapping(
                (self as *const Self) as *const u8,
                out.as_mut_ptr(),
                Self::SIZE,
            );
        }
        out
    }
}
