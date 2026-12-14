//! ZirvOS / Zirvium Shared ABI (`#![no_std]`)
//!
//! Defines the non-POSIX capability model, structured status codes,
//! 4-level x86_64 64 TiB virtual memory layout, syscall numbers,
//! IPC/Pipe/Mouse/Framebuffer descriptors, and UEFI `BootInfo`.

#![no_std]

pub mod boot;
pub mod elf;
pub mod fs;
pub mod pkg;
pub mod rights;
pub mod status;
pub mod syscall;

pub use boot::{
    BootInfo, FramebufferInfo, ImageSliceInfo, MemoryKind, MemoryRegion, PixelFormat,
    BOOT_FLAG_ISO_ROOTFS, BOOT_FLAG_LEGACY_ESP, BOOT_FLAG_MERKLE_PROVIDED,
};
pub use fs::{
    DiskBenchResult, DiskProbeInfo, FormatRequest, FormatZirvFsExRequest, FsBranchRecord,
    FsCommitRecord, FsEntryRecord, FsInfo, FsIoStats, FsMediaProfile, FsOp, FsRedundancy,
    FsScrubResult, FsVersionRecord, FsWearStats, MountRecord, PartAddRequest, PartitionRecord,
    FILE_FLAG_ENCRYPTED, FILE_FLAG_IMMUTABLE, FILE_FLAG_READONLY, FILE_FLAG_SYSTEM_SEALED,
    FS_VOL_ENCRYPTED, FS_VOL_LOCKED, FS_VOL_PERSISTENT, FS_VOL_READONLY, FS_VOL_SEALED,
    FS_VOL_VERIFIED,
};
pub use pkg::{
    ZappHeader, ZappPerms, ZupdHeader, ZAPP_MAGIC, ZUPD_CHAN_BETA, ZUPD_CHAN_NIGHTLY,
    ZUPD_CHAN_STABLE, ZUPD_HAS_BOOTLOADER, ZUPD_HAS_KERNEL, ZUPD_HAS_ROOTFS, ZUPD_HAS_ZIRVSHELL,
    ZUPD_HAS_ZIRVUI, ZUPD_LIVE_RAM_COMPAT, ZUPD_MAGIC,
};
pub use rights::{Handle, Rights};
pub use status::Status;
pub use syscall::{
    ArpEntryRecord, AuditRecord, AudioInfo, AudioOp, BtDeviceRecord, BtInfo, ChannelMessageInfo,
    CpuCaps, CpuFeatFlags, DeviceRecord, DiskRecord, DisplayMode, DnsCacheRecord, DnsResult,
    DriverRecord, GpuAccelFlags, GpuCaps, GpuInfo, GpuOp, HttpGetRequest, KeyCode, KeyEvent,
    MouseState, NetInfo, NetOp, ObjectType, PingResult, PortPacket, PowerAction, PowerInfo,
    RouteRecord, RtcTime, SecurityOp, SecurityStatus, SessionInfo, Signals, SntpResult,
    StaticNetConfig,
    StoreEntryInfo, StoreOp, Syscall, SysInfo, TaskInfo, TaskRecord, TcpProbeResult,
    UserCreateRequest, UserOp, UserRecord, UserRole, VmoMapFlags, WifiApRecord,
    WifiConnectRequest, WifiInfo, BT_DEV_A2DP_ACTIVE, BT_DEV_AUDIO_SHARED, BT_DEV_AUDIO_SINK,
    BT_DEV_BLE, BT_DEV_CONNECTED, BT_DEV_PAIRED,
};

/// Single source of truth for the ZirvOS release version across all OS crates.
/// Update these constants (plus `Cargo.toml` and `site/version.js`) to bump versions globally.
pub const ZIRVOS_VERSION_SHORT: &str = "v1.5";
pub const ZIRVOS_VERSION_STAGE: &str = "Beta";
pub const ZIRVOS_VERSION_FULL: &str = "v1.5 Beta";
pub const ZIRVOS_VERSION_TAG: &str = "v1.5-beta";
pub const ZIRVOS_KERNEL_VERSION: &str = "1.5.0-beta";
/// Monotonic Git-backed OTA build sequence for in-place OS updates under the same tag.
pub const ZIRVOS_BUILD_SEQ: u32 = 1;

/// Standard 4 KiB page size on x86_64.
pub const PAGE_SIZE: u64 = 4096;

/// Higher-Half Direct Map (HHDM) base virtual address (`PML4[256..384]` = 64 TiB window).
pub const HHDM_BASE: u64 = 0xFFFF_8000_0000_0000;

/// Architectural 4-level x86_64 direct-map physical RAM ceiling: **64 TiB** (matches Linux 4-level / Win11 class).
pub const HHDM_MAX_SIZE: u64 = 64 * 1024 * 1024 * 1024 * 1024;

/// Dynamic kernel heap base virtual address (`PML4[384..510]` = 63 TiB virtual arena, grows on demand).
pub const KERNEL_HEAP_BASE: u64 = 0xFFFF_C000_0000_0000;

/// Zirvium kernel ELF higher-half virtual base address (-2 GiB).
pub const KERNEL_IMAGE_BASE: u64 = 0xFFFF_FFFF_8000_0000;

/// Kernel initial boot stack virtual top address.
pub const KERNEL_BOOT_STACK_TOP: u64 = 0xFFFF_FFFF_9002_0000;

/// Kernel initial boot stack size (64 KiB).
pub const KERNEL_BOOT_STACK_SIZE: u64 = 64 * 1024;

/// Default user-space address ceiling (canonical lower half, leaving a guard gap).
pub const USER_ADDR_MAX: u64 = 0x0000_7FFF_FFFF_0000;

/// Default user-space stack top for newly created tasks.
pub const USER_STACK_TOP: u64 = 0x0000_7000_0000_0000;

/// Default user-space stack size (256 KiB for ZirvUI desktop compositor & terminal apps).
pub const USER_STACK_SIZE: u64 = 256 * 1024;

/// Align `val` upwards to `align` (must be a power of two).
#[inline]
pub const fn align_up(val: u64, align: u64) -> u64 {
    (val + align - 1) & !(align - 1)
}

/// Align `val` downwards to `align` (must be a power of two).
#[inline]
pub const fn align_down(val: u64, align: u64) -> u64 {
    val & !(align - 1)
}
