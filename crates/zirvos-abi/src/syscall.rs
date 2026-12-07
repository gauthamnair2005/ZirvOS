//! Non-POSIX Zirvium Syscall ABI, object types, async signals, pipes, and introspection records.
//!
//! Calling convention on x86_64 (`syscall` instruction):
//! - `rax`: Syscall number
//! - `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9`: Arguments 0..5
//! - Return:
//!   - `rax`: `Status` (`0` = `Ok`, negative = error)
//!   - `rdx`: Optional secondary return value

use core::ops::{BitAnd, BitOr};

/// Kernel object classification.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectType {
    None = 0,
    Task = 1,
    Thread = 2,
    Channel = 3,
    Vmo = 4,
    Port = 5,
    Timer = 6,
    Pipe = 7,
    Irq = 8,
    Mmio = 9,
}

/// Non-POSIX Zirvium syscall numbers.
#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syscall {
    /// Write UTF-8 bytes to the console (serial + GOP framebuffer).
    DebugWrite = 0,
    /// Query monotonic kernel clock in nanoseconds since boot.
    ClockMonotonic = 1,
    /// Voluntarily yield the remainder of the current thread's timeslice.
    ThreadYield = 2,
    /// Sleep the calling thread for at least `duration_ns` nanoseconds.
    ThreadSleep = 3,
    /// Terminate the calling thread with an exit code.
    ThreadExit = 4,
    /// Query info about the current task/thread into a `TaskInfo` struct.
    TaskInfo = 5,

    // Capability handle management
    HandleClose = 10,
    HandleDuplicate = 11,

    // Channel (message + capability passing IPC)
    ChannelCreate = 20,
    ChannelSend = 21,
    ChannelRecv = 22,

    // Virtual Memory Object (VMO)
    VmoCreate = 30,
    VmoRead = 31,
    VmoWrite = 32,
    VmoMap = 33,

    // Asynchronous Event Port
    PortCreate = 40,
    PortBind = 41,
    PortWait = 42,

    // Kernel Timer
    TimerCreate = 50,
    TimerSet = 51,

    // First-class capability-secured Pipe (structured stream for ZirvShell pipelines)
    /// Create a connected `(read_handle, write_handle)` Pipe pair.
    /// args: `(out_pair_ptr: *mut [u32; 2], capacity_bytes)`
    PipeCreate = 60,
    /// Write bytes into the write endpoint of a Pipe.
    /// args: `(pipe_write_handle, src_ptr, len)` -> `rdx = bytes_written`
    PipeWrite = 61,
    /// Read bytes from the read endpoint of a Pipe (returns `WouldBlock` or `PeerClosed`).
    /// args: `(pipe_read_handle, dst_ptr, cap)` -> `rdx = bytes_read`
    PipeRead = 62,

    // Console / Input / Hardware Introspection (Non-POSIX structured APIs)
    /// Read the next `KeyEvent` from PS/2 keyboard or serial console.
    /// args: `(out_event_ptr, blocking: u64)` -> `Status::Ok` or `Status::WouldBlock`
    ConsoleReadKey = 70,
    /// Clear both GOP framebuffer console and serial screen.
    ConsoleClear = 71,
    /// Read current PS/2 mouse state (`MouseState`) and clear accumulated deltas.
    /// args: `(out_mouse_ptr)`
    InputReadMouse = 72,
    /// Hand over or release the hardware GOP framebuffer from kernel text console to ZirvUI.
    /// args: `(enable: u64)` (1 = ZirvUI owns display, 0 = restore kernel fbcon)
    FbTakeover = 73,
    /// Present (blit) a Ring-3 VMO ARGB32 surface onto the hardware GOP framebuffer.
    /// args: `(vmo_handle, x, y, width, height, src_stride_px)`
    FbPresent = 74,
    /// Query `SysInfo` snapshot of Zirvium kernel & hardware metrics.
    /// args: `(out_sysinfo_ptr)`
    SysInfo = 80,
    /// Query current UTC wall-clock time from CMOS RTC (`RtcTime`).
    /// args: `(out_rtc_ptr)`
    RtcRead = 81,
    /// List registered generic/hybrid drivers into an array of `DriverRecord`.
    /// args: `(out_ptr, max_count)` -> `rdx = count_written`
    ListDrivers = 82,
    /// List discovered hardware devices (PCI/PCIe + platform) into an array of `DeviceRecord`.
    /// args: `(out_ptr, max_count)` -> `rdx = count_written`
    ListDevices = 83,
    /// List active Zirvium Tasks/Threads into an array of `TaskRecord`.
    /// args: `(out_ptr, max_count)` -> `rdx = count_written`
    ListTasks = 84,
    /// List discovered storage devices (AHCI/SATA, VirtIO-Blk, Live RAM volume) into `DiskRecord`s.
    /// args: `(out_ptr, max_count)` -> `rdx = count_written`
    ListDisks = 85,
    /// Read a single 512-byte sector from disk index `disk_idx` at `lba` into `out_buf`.
    /// args: `(disk_idx, lba, out_buf_ptr, buf_len)` -> `rdx = bytes_read`
    DiskReadSector = 86,
    /// Query GPU / Display adapter & framebuffer details into `GpuInfo`.
    /// args: `(out_gpu_ptr)`
    GpuInfo = 87,
    /// List supported hardware display modes into an array of `DisplayMode`.
    /// args: `(out_ptr, max_count)` -> `rdx = count_written`
    DisplayListModes = 88,
    /// Switch hardware display mode / refresh rate / VSync / brightness at runtime.
    /// args: `(width, height, refresh_hz, vsync_flag, brightness_pct)`
    DisplaySetMode = 89,
    /// Perform an operation on the Zirvium non-POSIX typed Object Store (`StoreOp`).
    /// args: `(op, name_ptr, name_len, data_ptr, data_len, extra)` -> `rdx = bytes_or_count`
    StoreOp = 90,
    /// Query active network adapter & IPv4 connectivity state (`NetInfo`).
    /// args: `(out_netinfo_ptr)`
    NetInfo = 91,
    /// Perform a network action (`NetOp`: DhcpRenew, Ping, DnsResolve).
    /// args: `(op, arg1, arg2, arg3, arg4)` -> `rdx = result (rtt_ms or packed ipv4)`
    NetOp = 92,
    /// Query active audio hardware & mixer state (`AudioInfo`).
    /// args: `(out_audioinfo_ptr)`
    AudioInfo = 93,
    /// Perform an audio control operation (`AudioOp`: SetVolume, SetMute, PlayTone, PlayChime).
    /// args: `(op, arg1, arg2)`
    AudioOp = 94,
    /// Hardware power control (`PowerAction`: Reboot or Shutdown).
    /// args: `(action)`
    PowerControl = 95,
    /// Zirv3D Hardware GPU Acceleration Operations (`GpuOp`: QueryCaps, Submit3D, WaitFence, Blit2D).
    /// args: `(op, arg1, arg2, arg3, arg4)` -> `rdx = fence_or_bytes`
    GpuOp = 96,
    /// **ZirvFS v2.0** CoW, Version Control, Redundancy, Encryption, exFAT/tmpfs VFS Operations (`FsOp`).
    /// args: `(op, arg1, arg2, arg3, arg4)` -> `rdx = result`
    FsOp = 97,
    /// **Zirvium Security & Audit Subsystem** (`SecurityOp`: Status, AuditLog, VerifyRoot, GetEntropy).
    /// args: `(op, arg1, arg2, arg3, arg4)` -> `rdx = result`
    SecurityOp = 98,
}

impl Syscall {
    pub const fn from_u64(n: u64) -> Option<Self> {
        match n {
            0 => Some(Syscall::DebugWrite),
            1 => Some(Syscall::ClockMonotonic),
            2 => Some(Syscall::ThreadYield),
            3 => Some(Syscall::ThreadSleep),
            4 => Some(Syscall::ThreadExit),
            5 => Some(Syscall::TaskInfo),
            10 => Some(Syscall::HandleClose),
            11 => Some(Syscall::HandleDuplicate),
            20 => Some(Syscall::ChannelCreate),
            21 => Some(Syscall::ChannelSend),
            22 => Some(Syscall::ChannelRecv),
            30 => Some(Syscall::VmoCreate),
            31 => Some(Syscall::VmoRead),
            32 => Some(Syscall::VmoWrite),
            33 => Some(Syscall::VmoMap),
            40 => Some(Syscall::PortCreate),
            41 => Some(Syscall::PortBind),
            42 => Some(Syscall::PortWait),
            50 => Some(Syscall::TimerCreate),
            51 => Some(Syscall::TimerSet),
            60 => Some(Syscall::PipeCreate),
            61 => Some(Syscall::PipeWrite),
            62 => Some(Syscall::PipeRead),
            70 => Some(Syscall::ConsoleReadKey),
            71 => Some(Syscall::ConsoleClear),
            72 => Some(Syscall::InputReadMouse),
            73 => Some(Syscall::FbTakeover),
            74 => Some(Syscall::FbPresent),
            80 => Some(Syscall::SysInfo),
            81 => Some(Syscall::RtcRead),
            82 => Some(Syscall::ListDrivers),
            83 => Some(Syscall::ListDevices),
            84 => Some(Syscall::ListTasks),
            85 => Some(Syscall::ListDisks),
            86 => Some(Syscall::DiskReadSector),
            87 => Some(Syscall::GpuInfo),
            88 => Some(Syscall::DisplayListModes),
            89 => Some(Syscall::DisplaySetMode),
            90 => Some(Syscall::StoreOp),
            91 => Some(Syscall::NetInfo),
            92 => Some(Syscall::NetOp),
            93 => Some(Syscall::AudioInfo),
            94 => Some(Syscall::AudioOp),
            95 => Some(Syscall::PowerControl),
            96 => Some(Syscall::GpuOp),
            97 => Some(Syscall::FsOp),
            98 => Some(Syscall::SecurityOp),
            _ => None,
        }
    }
}

/// Asynchronous object state signals.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signals(pub u32);

impl Signals {
    pub const NONE: Signals = Signals(0);
    pub const READABLE: Signals = Signals(1 << 0);
    pub const WRITABLE: Signals = Signals(1 << 1);
    pub const PEER_CLOSED: Signals = Signals(1 << 2);
    pub const TIMER_SIGNALED: Signals = Signals(1 << 3);
    pub const TERMINATED: Signals = Signals(1 << 4);
    pub const USER_0: Signals = Signals(1 << 24);
    pub const USER_1: Signals = Signals(1 << 25);

    #[inline]
    pub const fn intersects(self, other: Signals) -> bool {
        (self.0 & other.0) != 0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for Signals {
    type Output = Self;
    #[inline]
    fn bitor(self, rhs: Self) -> Self {
        Signals(self.0 | rhs.0)
    }
}

impl BitAnd for Signals {
    type Output = Self;
    #[inline]
    fn bitand(self, rhs: Self) -> Self {
        Signals(self.0 & rhs.0)
    }
}

/// Mapping permission flags for `sys_vmo_map`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmoMapFlags(pub u64);

impl VmoMapFlags {
    pub const READ: VmoMapFlags = VmoMapFlags(1 << 0);
    pub const WRITE: VmoMapFlags = VmoMapFlags(1 << 1);
    pub const EXECUTE: VmoMapFlags = VmoMapFlags(1 << 2);

    #[inline]
    pub const fn contains(self, other: VmoMapFlags) -> bool {
        (self.0 & other.0) == other.0
    }
}

/// Output metadata written by `sys_channel_recv`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ChannelMessageInfo {
    pub actual_bytes: u32,
    pub actual_handles: u32,
}

/// Event packet delivered by a `Port`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct PortPacket {
    pub key: u64,
    pub object_id: u64,
    pub observed_signals: u32,
    pub object_type: u32,
    pub timestamp_ns: u64,
}

/// Metadata returned by `sys_task_info`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct TaskInfo {
    pub task_id: u64,
    pub thread_id: u64,
    pub handle_count: u32,
    pub active_threads: u32,
    pub uptime_ns: u64,
}

/// Special key codes delivered by `ConsoleReadKey`.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyCode {
    #[default]
    Char = 0,
    Enter = 1,
    Backspace = 2,
    Tab = 3,
    Escape = 4,
    Up = 5,
    Down = 6,
    Left = 7,
    Right = 8,
    Delete = 9,
    Home = 10,
    End = 11,
    Super = 12,
}

/// Structured keyboard / console input event.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyEvent {
    pub code: KeyCode,
    /// Modifier bitmask: bit 0 = Shift, bit 1 = Ctrl, bit 2 = Alt.
    pub modifiers: u8,
    /// ASCII byte when `code == KeyCode::Char` (otherwise 0).
    pub ascii: u8,
}

impl KeyEvent {
    pub const MOD_SHIFT: u8 = 1 << 0;
    pub const MOD_CTRL: u8 = 1 << 1;
    pub const MOD_ALT: u8 = 1 << 2;
}

/// Unified Mouse / Seamless Tablet pointer snapshot returned by `Syscall::InputReadMouse`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct MouseState {
    pub x: i32,
    pub y: i32,
    pub dx: i32,
    pub dy: i32,
    /// Scroll wheel delta since last read (positive = scroll up, negative = scroll down).
    pub scroll: i32,
    /// Bit 0 = Left, Bit 1 = Right, Bit 2 = Middle.
    pub buttons: u8,
    pub moved: u8,
    /// 1 if seamless absolute pointer (VirtIO-Tablet, never traps host mouse), 0 if relative PS/2.
    pub is_absolute: u8,
    /// 1 if hardware scroll wheel is active.
    pub has_wheel: u8,
}

/// System-wide kernel & hardware snapshot returned by `Syscall::SysInfo`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SysInfo {
    pub os_name: [u8; 16],
    pub kernel_name: [u8; 16],
    pub kernel_version: [u8; 16],
    pub cpu_vendor: [u8; 16],
    pub cpu_brand: [u8; 48],
    pub cpus_detected: u32,
    pub cpus_online: u32,
    pub phys_addr_bits: u32,
    pub _pad_arch: u32,
    pub arch_max_ram_bytes: u64,
    pub total_ram_bytes: u64,
    pub free_ram_bytes: u64,
    pub max_phys_addr: u64,
    pub heap_used_bytes: u64,
    pub heap_total_bytes: u64,
    pub uptime_ns: u64,
    pub tick_hz: u64,
    pub fb_width: u32,
    pub fb_height: u32,
    pub driver_count: u32,
    pub device_count: u32,
    pub disk_count: u32,
    pub live_media_mode: u32,
    pub active_tasks: u32,
    pub active_threads: u32,
}

impl Default for SysInfo {
    fn default() -> Self {
        Self {
            os_name: [0; 16],
            kernel_name: [0; 16],
            kernel_version: [0; 16],
            cpu_vendor: [0; 16],
            cpu_brand: [0; 48],
            cpus_detected: 1,
            cpus_online: 1,
            phys_addr_bits: 46,
            _pad_arch: 0,
            arch_max_ram_bytes: 0,
            total_ram_bytes: 0,
            free_ram_bytes: 0,
            max_phys_addr: 0,
            heap_used_bytes: 0,
            heap_total_bytes: 0,
            uptime_ns: 0,
            tick_hz: 0,
            fb_width: 0,
            fb_height: 0,
            driver_count: 0,
            device_count: 0,
            disk_count: 0,
            live_media_mode: 1,
            active_tasks: 0,
            active_threads: 0,
        }
    }
}

/// Hardware display mode entry returned by `Syscall::DisplayListModes`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub bpp: u32,
    pub refresh_hz: u32,
}

/// GPU / Display adapter & double-buffered framebuffer descriptor.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GpuInfo {
    pub adapter_name: [u8; 32],
    pub driver_name: [u8; 16],
    pub vendor_id: u16,
    pub device_id: u16,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub bpp: u32,
    pub refresh_hz: u32,
    pub mode_count: u32,
    pub vram_phys: u64,
    pub vram_size: u64,
    pub double_buffered: u8,
    pub modeset_supported: u8,
    pub vsync_enabled: u8,
    pub brightness_pct: u8,
    /// 1 if hardware supports Transparent Theme (32bpp + >= 16 MiB VRAM + double-buffered).
    pub transparency_supported: u8,
    /// 1 if Transparent Theme is currently active.
    pub transparency_enabled: u8,
    /// GPU hardware class: 0=GOP, 1=Bochs/QEMU, 2=VirtIO-2D, 3=VirtIO-VirGL-3D, 4=Intel iGPU, 5=AMD iGPU, 6=NVIDIA/dGPU.
    pub gpu_class: u8,
    /// 1 if VRAM framebuffer uses hardware PAT Write-Combining (WC) burst writes.
    pub pat_wc_enabled: u8,
    /// Hardware & Zirv3D acceleration capability bitmask (`GpuAccelFlags`).
    pub accel_flags: u32,
    /// Detected SIMD/SMP compute lanes or GPU capset units.
    pub compute_units: u32,
    /// Unified/Shared memory budget (MiB) safe for iGPU UMA texture/render-target pools.
    pub shared_mem_mb: u32,
    /// Zirv3D Graphics Stack API version (`0x0002_0000` = v2.0).
    pub api_version: u32,
}

impl Default for GpuInfo {
    fn default() -> Self {
        Self {
            adapter_name: [0; 32],
            driver_name: [0; 16],
            vendor_id: 0,
            device_id: 0,
            width: 0,
            height: 0,
            stride: 0,
            bpp: 32,
            refresh_hz: 60,
            mode_count: 1,
            vram_phys: 0,
            vram_size: 0,
            double_buffered: 0,
            modeset_supported: 0,
            vsync_enabled: 0,
            brightness_pct: 100,
            transparency_supported: 0,
            transparency_enabled: 0,
            gpu_class: 0,
            pat_wc_enabled: 0,
            accel_flags: 0,
            compute_units: 1,
            shared_mem_mb: 0,
            api_version: 0x0002_0000,
        }
    }
}

/// Hardware acceleration capability bitflags reported in `GpuInfo.accel_flags` and `GpuCaps.accel_flags`.
pub struct GpuAccelFlags;

impl GpuAccelFlags {
    pub const SSE2_SIMD: u32 = 1 << 0;
    pub const PAT_WC: u32 = 1 << 1;
    pub const VIRTIO_2D_DMA: u32 = 1 << 2;
    pub const VIRGL_3D_HW: u32 = 1 << 3;
    pub const IGPU_UMA: u32 = 1 << 4;
    pub const HI_Z_OCCLUSION: u32 = 1 << 5;
    pub const AUTO_DRS_UPSCALE: u32 = 1 << 6;
    pub const PBR_BLOOM_HDR: u32 = 1 << 7;
    pub const HW_MODESET: u32 = 1 << 8;
}

/// GPU hardware command & capability sub-operations for `Syscall::GpuOp`.
#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuOp {
    /// Query detailed Zirv3D hardware accelerator capabilities into `GpuCaps`.
    /// args: `(GpuOp::QueryCaps, out_caps_ptr)`
    QueryCaps = 0,
    /// Submit a VMO-backed hardware 3D command buffer (`VirGL` / kernel GPU command stream).
    /// args: `(GpuOp::Submit3D, vmo_handle, byte_offset, byte_len)` -> `rdx = fence_id`
    Submit3D = 1,
    /// Wait for a submitted GPU fence id to complete.
    /// args: `(GpuOp::WaitFence, fence_id)`
    WaitFence = 2,
    /// Trigger an accelerated dirty-rect 2D DMA scanout flush.
    /// args: `(GpuOp::Blit2D, x, y, w, h)`
    Blit2D = 3,
}

impl GpuOp {
    pub const fn from_u64(v: u64) -> Option<Self> {
        match v {
            0 => Some(Self::QueryCaps),
            1 => Some(Self::Submit3D),
            2 => Some(Self::WaitFence),
            3 => Some(Self::Blit2D),
            _ => None,
        }
    }
}

/// Detailed hardware graphics capabilities returned by `Syscall::GpuOp(GpuOp::QueryCaps)`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct GpuCaps {
    pub api_version: u32,
    pub accel_flags: u32,
    pub gpu_class: u8,
    pub virgl_supported: u8,
    pub uma_integrated: u8,
    pub pat_wc_active: u8,
    pub max_texture_dim: u32,
    pub max_point_lights: u32,
    pub vram_budget_mb: u32,
    pub smp_cores: u32,
    pub submitted_cmdbufs: u64,
    pub last_fence: u64,
    pub backend_name: [u8; 24],
}

/// Discovered storage block device descriptor (AHCI SATA, VirtIO-Blk, or Live RAM Volume).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DiskRecord {
    pub index: u32,
    pub sector_size: u32,
    pub sector_count: u64,
    pub capacity_bytes: u64,
    pub is_live_media: u8,
    pub read_only: u8,
    pub _pad: [u8; 2],
    pub name: [u8; 16],
    pub driver: [u8; 16],
    pub model: [u8; 40],
}

impl Default for DiskRecord {
    fn default() -> Self {
        Self {
            index: 0,
            sector_size: 512,
            sector_count: 0,
            capacity_bytes: 0,
            is_live_media: 0,
            read_only: 0,
            _pad: [0; 2],
            name: [0; 16],
            driver: [0; 16],
            model: [0; 40],
        }
    }
}

/// Real-Time Clock UTC snapshot returned by `Syscall::RtcRead`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct RtcTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub _pad: u8,
}

/// Driver descriptor returned by `Syscall::ListDrivers`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DriverRecord {
    pub name: [u8; 24],
    pub category: [u8; 16],
    pub domain: [u8; 12],
    pub active: u8,
    pub _pad: [u8; 3],
}

impl Default for DriverRecord {
    fn default() -> Self {
        Self {
            name: [0; 24],
            category: [0; 16],
            domain: [0; 12],
            active: 0,
            _pad: [0; 3],
        }
    }
}

/// Hardware device descriptor (PCI/PCIe & platform) returned by `Syscall::ListDevices`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DeviceRecord {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub irq: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_code: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub _pad: u8,
    pub bar0: u64,
    pub class_name: [u8; 24],
    pub vendor_name: [u8; 16],
    pub driver_name: [u8; 16],
}

impl Default for DeviceRecord {
    fn default() -> Self {
        Self {
            bus: 0,
            slot: 0,
            func: 0,
            irq: 0,
            vendor_id: 0,
            device_id: 0,
            class_code: 0,
            subclass: 0,
            prog_if: 0,
            _pad: 0,
            bar0: 0,
            class_name: [0; 24],
            vendor_name: [0; 16],
            driver_name: [0; 16],
        }
    }
}

/// Active task summary returned by `Syscall::ListTasks`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TaskRecord {
    pub task_id: u64,
    pub thread_count: u32,
    pub handle_count: u32,
    pub name: [u8; 24],
    pub state: [u8; 16],
}

impl Default for TaskRecord {
    fn default() -> Self {
        Self {
            task_id: 0,
            thread_count: 0,
            handle_count: 0,
            name: [0; 24],
            state: [0; 16],
        }
    }
}

/// Operations supported on the Zirvium non-POSIX typed Object Store.
#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreOp {
    /// List objects into a `StoreEntryInfo` array.
    List = 0,
    /// Read object data by name into buffer.
    Read = 1,
    /// Write/create object data by name.
    Write = 2,
    /// Delete object by name.
    Delete = 3,
}

impl StoreOp {
    pub const fn from_u64(v: u64) -> Option<Self> {
        match v {
            0 => Some(StoreOp::List),
            1 => Some(StoreOp::Read),
            2 => Some(StoreOp::Write),
            3 => Some(StoreOp::Delete),
            _ => None,
        }
    }
}

/// Metadata record for one entry in the Zirvium Object Store.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct StoreEntryInfo {
    pub name: [u8; 32],
    pub kind: [u8; 12],
    pub size_bytes: u32,
}

impl Default for StoreEntryInfo {
    fn default() -> Self {
        Self {
            name: [0; 32],
            kind: [0; 12],
            size_bytes: 0,
        }
    }
}

/// Network operations supported by `Syscall::NetOp` (powered by **ZirvNet**).
#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetOp {
    /// Run DHCPv4 lease acquisition / renewal (`DISCOVER -> OFFER -> REQUEST -> ACK`).
    DhcpRenew = 0,
    /// Legacy simple ICMP Echo ping (`a1 = ip_be`, `a2 = timeout_ms`) -> `rdx = rtt_ms`.
    Ping = 1,
    /// Legacy simple DNS A-record resolve (`a1 = host_ptr`, `a2 = host_len`) -> `rdx = ipv4_be`.
    DnsResolve = 2,
    /// Full ICMP Echo / Traceroute probe (`a1 = ip_be`, `a2 = timeout_ms | (ttl << 16)`, `a3 = *mut PingResult`).
    PingEx = 3,
    /// Full RFC 1035 DNS A-record resolution (`a1 = host_ptr`, `a2 = host_len`, `a3 = *mut DnsResult`).
    DnsResolveEx = 4,
    /// Reverse DNS (`PTR` via `in-addr.arpa`) lookup (`a1 = ip_be`, `a2 = out_ptr`, `a3 = out_cap`) -> `rdx = len`.
    DnsReverse = 5,
    /// Snapshot the RFC 826 ARP Neighbor Table (`a1 = *mut ArpEntryRecord`, `a2 = max_entries`) -> `rdx = count`.
    ArpList = 6,
    /// Send a live ARP Who-Has request for IPv4 `a1` and write 6-byte MAC to `a2`.
    ArpResolve = 7,
    /// Flush dynamic entries from the ARP Neighbor Table.
    ArpFlush = 8,
    /// Snapshot the CIDR IPv4 Routing Table (`a1 = *mut RouteRecord`, `a2 = max_entries`) -> `rdx = count`.
    RouteList = 9,
    /// Snapshot cached DNS entries (`a1 = *mut DnsCacheRecord`, `a2 = max_entries`) -> `rdx = count`.
    DnsCacheList = 10,
    /// Flush all entries from the DNS TTL cache.
    DnsCacheFlush = 11,
    /// Send RFC 2131 `DHCPRELEASE` and unbind the current DHCPv4 lease.
    DhcpRelease = 12,
    /// Configure static IPv4 address / netmask / gateway / DNS (`a1 = *const StaticNetConfig`).
    SetStatic = 13,
    /// Real RFC 793 TCP 3-way handshake connect probe (`a1 = ip_be`, `a2 = port`, `a3 = timeout_ms`, `a4 = *mut TcpProbeResult`).
    TcpProbe = 14,
    /// Real HTTP/1.1 GET over a live ZirvNet TCP connection (`a1 = *const HttpGetRequest`) -> `rdx = bytes_read`.
    HttpGet = 15,
}

impl NetOp {
    pub const fn from_u64(v: u64) -> Option<Self> {
        match v {
            0 => Some(NetOp::DhcpRenew),
            1 => Some(NetOp::Ping),
            2 => Some(NetOp::DnsResolve),
            3 => Some(NetOp::PingEx),
            4 => Some(NetOp::DnsResolveEx),
            5 => Some(NetOp::DnsReverse),
            6 => Some(NetOp::ArpList),
            7 => Some(NetOp::ArpResolve),
            8 => Some(NetOp::ArpFlush),
            9 => Some(NetOp::RouteList),
            10 => Some(NetOp::DnsCacheList),
            11 => Some(NetOp::DnsCacheFlush),
            12 => Some(NetOp::DhcpRelease),
            13 => Some(NetOp::SetStatic),
            14 => Some(NetOp::TcpProbe),
            15 => Some(NetOp::HttpGet),
            _ => None,
        }
    }
}

/// Active **ZirvNet** network interface, IPv4/DHCPv4 lease & protocol statistics (`Syscall::NetInfo`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NetInfo {
    pub present: u8,
    pub link_up: u8,
    pub dhcp_ok: u8,
    pub static_cfg: u8,
    pub speed_mbps: u32,
    pub mac: [u8; 6],
    pub mtu: u16,
    pub ip: [u8; 4],
    pub mask: [u8; 4],
    pub gateway: [u8; 4],
    pub dns: [u8; 4],
    pub dns_secondary: [u8; 4],
    pub dhcp_server: [u8; 4],
    pub lease_secs: u32,
    pub lease_remaining_secs: u32,
    pub arp_entries: u16,
    pub dns_cache_entries: u16,
    pub route_count: u16,
    pub _pad2: u16,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_errors: u32,
    pub tx_errors: u32,
    pub icmp_rx: u32,
    pub icmp_tx: u32,
    pub udp_tx: u32,
    pub tcp_tx: u32,
    pub adapter_name: [u8; 32],
    pub driver_name: [u8; 16],
    pub stack_name: [u8; 16],
}

impl Default for NetInfo {
    fn default() -> Self {
        Self {
            present: 0,
            link_up: 0,
            dhcp_ok: 0,
            static_cfg: 0,
            speed_mbps: 0,
            mac: [0; 6],
            mtu: 1500,
            ip: [0; 4],
            mask: [0; 4],
            gateway: [0; 4],
            dns: [0; 4],
            dns_secondary: [0; 4],
            dhcp_server: [0; 4],
            lease_secs: 0,
            lease_remaining_secs: 0,
            arp_entries: 0,
            dns_cache_entries: 0,
            route_count: 0,
            _pad2: 0,
            rx_packets: 0,
            tx_packets: 0,
            rx_bytes: 0,
            tx_bytes: 0,
            rx_errors: 0,
            tx_errors: 0,
            icmp_rx: 0,
            icmp_tx: 0,
            udp_tx: 0,
            tcp_tx: 0,
            adapter_name: [0; 32],
            driver_name: [0; 16],
            stack_name: [0; 16],
        }
    }
}

/// Detailed ICMP Echo / Traceroute reply returned by `NetOp::PingEx`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct PingResult {
    pub reply_ip: [u8; 4],
    pub rtt_us: u32,
    pub ttl: u8,
    /// `0` = Echo Reply, `3` = Dest Unreachable, `11` = Time Exceeded, `255` = Timed Out.
    pub icmp_type: u8,
    pub icmp_code: u8,
    /// `1` if Echo Reply matched target, `0` otherwise.
    pub ok: u8,
    pub seq: u16,
    pub bytes: u16,
}

/// Full RFC 1035 DNS lookup result returned by `NetOp::DnsResolveEx`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DnsResult {
    pub ips: [[u8; 4]; 4],
    pub ip_count: u8,
    pub from_cache: u8,
    pub rcode: u8,
    pub _pad: u8,
    pub ttl_secs: u32,
    pub rtt_us: u32,
    pub server_ip: [u8; 4],
    pub cname: [u8; 64],
}

impl Default for DnsResult {
    fn default() -> Self {
        Self {
            ips: [[0; 4]; 4],
            ip_count: 0,
            from_cache: 0,
            rcode: 0,
            _pad: 0,
            ttl_secs: 0,
            rtt_us: 0,
            server_ip: [0; 4],
            cname: [0; 64],
        }
    }
}

/// One entry in the RFC 826 ARP Neighbor Table (`NetOp::ArpList`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ArpEntryRecord {
    pub ip: [u8; 4],
    pub mac: [u8; 6],
    /// `1` = Reachable, `2` = Stale, `3` = Static.
    pub state: u8,
    pub _pad: u8,
    pub age_secs: u32,
}

/// One entry in ZirvNet's CIDR IPv4 Routing Table (`NetOp::RouteList`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct RouteRecord {
    pub dest: [u8; 4],
    pub mask: [u8; 4],
    pub gateway: [u8; 4],
    pub metric: u16,
    /// Bit 0 = UP, Bit 1 = GATEWAY, Bit 2 = LOOPBACK.
    pub flags: u16,
    pub iface: [u8; 8],
}

/// One entry in ZirvNet's DNS TTL cache (`NetOp::DnsCacheList`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DnsCacheRecord {
    pub host: [u8; 64],
    pub ip: [u8; 4],
    pub ttl_remaining: u32,
}

impl Default for DnsCacheRecord {
    fn default() -> Self {
        Self {
            host: [0; 64],
            ip: [0; 4],
            ttl_remaining: 0,
        }
    }
}

/// Static IPv4 interface configuration passed to `NetOp::SetStatic`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct StaticNetConfig {
    pub ip: [u8; 4],
    pub mask: [u8; 4],
    pub gateway: [u8; 4],
    pub dns: [u8; 4],
    pub dns_secondary: [u8; 4],
}

/// Real RFC 793 TCP connect probe result returned by `NetOp::TcpProbe`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct TcpProbeResult {
    pub ip: [u8; 4],
    pub port: u16,
    /// `1` if SYN-ACK received (port open), `0` otherwise.
    pub connected: u8,
    /// `1` if peer explicitly replied with TCP RST (port closed, host reachable).
    pub rst: u8,
    pub rtt_us: u32,
}

/// Parameter descriptor for `NetOp::HttpGet`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct HttpGetRequest {
    pub ip: [u8; 4],
    pub port: u16,
    pub timeout_ms: u16,
    pub host_ptr: u64,
    pub host_len: u64,
    pub path_ptr: u64,
    pub path_len: u64,
    pub out_ptr: u64,
    pub out_cap: u64,
}

/// Audio control operations supported by `Syscall::AudioOp`.
#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioOp {
    /// Set master output volume (`arg1`: 0..=100).
    SetVolume = 0,
    /// Set mute state (`arg1`: 0 = unmuted, 1 = muted).
    SetMute = 1,
    /// Play a synthesized tone (`arg1`: freq_hz, `arg2`: duration_ms).
    PlayTone = 2,
    /// Play a clean multi-note audio test chime.
    PlayChime = 3,
}

impl AudioOp {
    pub const fn from_u64(v: u64) -> Option<Self> {
        match v {
            0 => Some(AudioOp::SetVolume),
            1 => Some(AudioOp::SetMute),
            2 => Some(AudioOp::PlayTone),
            3 => Some(AudioOp::PlayChime),
            _ => None,
        }
    }
}

/// Active audio controller & mixer state returned by `Syscall::AudioInfo`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AudioInfo {
    pub present: u8,
    pub muted: u8,
    pub volume_pct: u8,
    pub channels: u8,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub controller_kind: u16, // 0 = None, 1 = Intel HDA, 2 = Intel AC'97, 3 = PC Speaker
    pub streams_played: u32,
    pub device_name: [u8; 32],
    pub driver_name: [u8; 16],
}

impl Default for AudioInfo {
    fn default() -> Self {
        Self {
            present: 0,
            muted: 0,
            volume_pct: 75,
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            controller_kind: 0,
            streams_played: 0,
            device_name: [0; 32],
            driver_name: [0; 16],
        }
    }
}

/// Hardware power control actions.
#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Reboot = 1,
    Shutdown = 2,
}

impl PowerAction {
    pub const fn from_u64(v: u64) -> Option<Self> {
        match v {
            1 => Some(PowerAction::Reboot),
            2 => Some(PowerAction::Shutdown),
            _ => None,
        }
    }
}

/// Maximum single channel message payload size in bytes (16 KiB).
pub const CHANNEL_MAX_MSG_BYTES: usize = 16 * 1024;

/// Maximum capability handles transferred in a single channel message.
pub const CHANNEL_MAX_MSG_HANDLES: usize = 16;

/// Default Pipe buffer capacity in bytes (16 KiB).
pub const PIPE_DEFAULT_CAPACITY: usize = 16 * 1024;

/// Sub-operations dispatched by `Syscall::SecurityOp`.
#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecurityOp {
    /// Query hardware & filesystem security status into `*mut SecurityStatus` (`a1`).
    Status = 0,
    /// Read recent Ring-0 security audit log entries into `*mut AuditRecord` (`a1`, `a2 = max`) -> `rdx = count`.
    AuditLog = 1,
    /// Re-verify live AEAD crypto self-test and `/` Read-Only RootFS Merkle seal -> `rdx = 1 if ok else 0`.
    VerifyRoot = 2,
    /// Fill user buffer (`a1 = ptr`, `a2 = len <= 256`) with kernel DRBG entropy -> `rdx = bytes`.
    GetEntropy = 3,
}

impl SecurityOp {
    pub const fn from_u64(v: u64) -> Option<Self> {
        match v {
            0 => Some(Self::Status),
            1 => Some(Self::AuditLog),
            2 => Some(Self::VerifyRoot),
            3 => Some(Self::GetEntropy),
            _ => None,
        }
    }
}

/// Kernel hardware & filesystem security posture snapshot returned by `SecurityOp::Status`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SecurityStatus {
    pub smep_enabled: u8,
    pub smap_enabled: u8,
    pub nxe_enabled: u8,
    pub umip_enabled: u8,
    pub rdrand_avail: u8,
    pub rdseed_avail: u8,
    pub aead_selftest_ok: u8,
    pub rootfs_sealed: u8,
    pub rootfs_verified: u8,
    pub rootfs_readonly: u8,
    pub active_vol_encrypted: u8,
    pub active_vol_locked: u8,
    pub boot_esp_guard: u8,
    pub _pad: [u8; 3],
    pub audit_count: u32,
    pub policy_violations: u32,
    pub bitrot_healed: u32,
    pub rootfs_merkle: [u8; 32],
    pub boot_mode_label: [u8; 24],
}

impl Default for SecurityStatus {
    fn default() -> Self {
        Self {
            smep_enabled: 0,
            smap_enabled: 0,
            nxe_enabled: 0,
            umip_enabled: 0,
            rdrand_avail: 0,
            rdseed_avail: 0,
            aead_selftest_ok: 0,
            rootfs_sealed: 0,
            rootfs_verified: 0,
            rootfs_readonly: 0,
            active_vol_encrypted: 0,
            active_vol_locked: 0,
            boot_esp_guard: 1,
            _pad: [0; 3],
            audit_count: 0,
            policy_violations: 0,
            bitrot_healed: 0,
            rootfs_merkle: [0; 32],
            boot_mode_label: [0; 24],
        }
    }
}

/// Ring-0 security audit log entry returned by `SecurityOp::AuditLog`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AuditRecord {
    pub seq: u32,
    /// `0` = Info, `1` = Ok, `2` = Warn, `3` = Alert.
    pub severity: u8,
    /// `0` = Boot, `1` = CpuHw, `2` = Crypto, `3` = Storage, `4` = Vfs, `5` = Cap.
    pub category: u8,
    pub _pad: [u8; 2],
    pub timestamp_ms: u64,
    pub message: [u8; 56],
}

impl Default for AuditRecord {
    fn default() -> Self {
        Self {
            seq: 0,
            severity: 0,
            category: 0,
            _pad: [0; 2],
            timestamp_ms: 0,
            message: [0; 56],
        }
    }
}
