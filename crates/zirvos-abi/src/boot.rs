//! UEFI Bootloader -> Zirvium Kernel handoff protocol (`BootInfo`).

/// Magic signature `"ZIRVBOOT"` (`0x544F_4F42_5652_495A`).
pub const BOOT_INFO_MAGIC: u64 = 0x544F_4F42_5652_495A;

/// Current boot protocol revision (v5: Sealed Read-Only ZirvFS RootFS + Live Boot Installer Payload).
pub const BOOT_INFO_VERSION: u32 = 5;

/// Boot flag: `\boot\rootfs.zirvfs` read-only ZirvFS root image was loaded.
pub const BOOT_FLAG_ISO_ROOTFS: u32 = 1 << 0;
/// Boot flag: `\boot\rootfs.sha256` expected SHA-256 Merkle root was supplied for boot verification.
pub const BOOT_FLAG_MERKLE_PROVIDED: u32 = 1 << 1;
/// Boot flag: Fallback legacy `\EFI\ZIRVOS\*.ELF` layout was used.
pub const BOOT_FLAG_LEGACY_ESP: u32 = 1 << 2;

/// Physical memory region classification normalized from UEFI memory map.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryKind {
    Usable = 0,
    Reserved = 1,
    AcpiReclaimable = 2,
    AcpiNvs = 3,
    KernelAndBoot = 4,
    Framebuffer = 5,
}

/// Normalized physical memory descriptor passed to Zirvium.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MemoryRegion {
    pub base: u64,
    pub length: u64,
    pub kind: MemoryKind,
    pub _pad: u32,
}

/// Framebuffer pixel layout.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Bgrx8888 = 0,
    Rgbx8888 = 1,
    Unknown = 2,
}

/// Linear framebuffer info acquired from UEFI GOP.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FramebufferInfo {
    pub phys_base: u64,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: PixelFormat,
}

/// Physical location of an ELF image loaded by the bootloader (`INIT.ELF`, `ZIRVSHELL.ELF`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ImageSliceInfo {
    pub phys_base: u64,
    pub size: u64,
}

/// Top-level boot information structure passed in `rdi` to Zirvium `_start`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct BootInfo {
    pub magic: u64,
    pub version: u32,
    pub boot_flags: u32,
    pub hhdm_offset: u64,
    pub pml4_phys: u64,
    pub rsdp_phys: u64,
    pub max_phys_addr: u64,
    pub memory_map_phys: u64,
    pub memory_map_len: u64,
    pub framebuffer: FramebufferInfo,
    /// Ring-3 bootstrap verification service (`INIT.ELF`, fallback if not in `rootfs.zirvfs`).
    pub init_image: ImageSliceInfo,
    /// Ring-3 fallback standalone terminal (`ZIRVSHELL.ELF`, fallback if not in `rootfs.zirvfs`).
    pub shell_image: ImageSliceInfo,
    /// Ring-3 default desktop environment & compositor (`ZIRVUI.ELF`, fallback if not in `rootfs.zirvfs`).
    pub ui_image: ImageSliceInfo,
    /// Sealed Read-Only ZirvFS v2.0 root filesystem image (`\boot\rootfs.zirvfs`).
    pub rootfs_image: ImageSliceInfo,
    /// Expected SHA-256 Merkle root of `rootfs.zirvfs` loaded from `\boot\rootfs.sha256` (when `BOOT_FLAG_MERKLE_PROVIDED`).
    pub rootfs_expected_merkle: [u8; 32],
    /// Raw UEFI bootloader image (`\EFI\BOOT\BOOTX64.EFI`) retained in LoaderData RAM for LiveCD-to-Disk installation.
    pub boot_efi_image: ImageSliceInfo,
    /// Raw Zirvium kernel ELF (`\boot\zirvium.elf`) retained in LoaderData RAM for LiveCD-to-Disk installation.
    pub kernel_image: ImageSliceInfo,
}
