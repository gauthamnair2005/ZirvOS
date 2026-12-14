//! ZirvOS Pure-Rust UEFI Bootloader (`x86_64-unknown-uefi`).
//!
//! Loads the **Zirvium** hybrid kernel (`\EFI\ZIRVOS\ZIRVIUM.ELF`), bootstrap service
//! (`\EFI\ZIRVOS\INIT.ELF`), and interactive **ZirvShell** (`\EFI\ZIRVOS\ZIRVSHELL.ELF`).

#![no_std]
#![no_main]

mod paging;
mod uefi;

use core::arch::asm;
use core::ffi::c_void;
use core::panic::PanicInfo;
use paging::{BootMapper, PTE_NO_EXECUTE, PTE_WRITABLE};
use uefi::*;
use zirvos_abi::boot::{
    BOOT_FLAG_ISO_ROOTFS, BOOT_FLAG_LEGACY_ESP, BOOT_FLAG_MERKLE_PROVIDED, BOOT_INFO_MAGIC,
    BOOT_INFO_VERSION,
};
use zirvos_abi::elf::{Elf64, PF_W, PF_X, PT_LOAD};
use zirvos_abi::{
    align_down, align_up, BootInfo, FramebufferInfo, ImageSliceInfo, MemoryKind, MemoryRegion,
    PixelFormat, HHDM_BASE, HHDM_MAX_SIZE, KERNEL_BOOT_STACK_SIZE, KERNEL_BOOT_STACK_TOP,
    PAGE_SIZE,
};

/// Check CPUID leaf 0x8000_0001 EDX bit 26 (`PDPE1GB`) for 1 GiB huge-page support.
fn cpu_supports_1g_pages() -> bool {
    let edx: u32;
    unsafe {
        asm!(
            "push rbx",
            "mov eax, 0x80000001",
            "cpuid",
            "pop rbx",
            out("edx") edx,
            out("eax") _,
            out("ecx") _,
            options(nomem, preserves_flags)
        );
    }
    (edx & (1 << 26)) != 0
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        unsafe { asm!("cli; hlt", options(nomem, nostack)) };
    }
}

fn ascii_to_utf16(s: &str, out: &mut [u16]) {
    let mut i = 0;
    for b in s.bytes() {
        if i + 1 >= out.len() {
            break;
        }
        out[i] = b as u16;
        i += 1;
    }
    out[i] = 0;
}

fn alloc_pages(bs: &BootServices, pages: usize) -> Result<u64, &'static str> {
    let mut phys: u64 = 0;
    let status = (bs.allocate_pages)(
        AllocateType::AllocateAnyPages,
        MemoryType::LoaderData,
        pages,
        &mut phys,
    );
    if status != EFI_SUCCESS {
        return Err("UEFI AllocatePages failed");
    }
    unsafe {
        core::ptr::write_bytes(phys as *mut u8, 0, pages * (PAGE_SIZE as usize));
    }
    Ok(phys)
}

fn read_esp_file(
    bs: &BootServices,
    root: *mut FileProtocol,
    path_ascii: &str,
) -> Result<(u64, usize), &'static str> {
    let mut path_u16 = [0u16; 128];
    ascii_to_utf16(path_ascii, &mut path_u16);

    let mut file: *mut FileProtocol = core::ptr::null_mut();
    let status = unsafe {
        ((*root).open)(root, &mut file, path_u16.as_ptr(), EFI_FILE_MODE_READ, 0)
    };
    if status != EFI_SUCCESS || file.is_null() {
        return Err("failed to open file on ESP");
    }

    let mut info_buf = [0u8; 256];
    let mut info_size = info_buf.len();
    let status = unsafe {
        ((*file).get_info)(file, &FILE_INFO_GUID, &mut info_size, info_buf.as_mut_ptr())
    };
    if status != EFI_SUCCESS {
        unsafe { ((*file).close)(file) };
        return Err("failed to get EFI_FILE_INFO");
    }
    let info_hdr = unsafe { &*(info_buf.as_ptr() as *const FileInfoHeader) };
    let file_size = info_hdr.file_size as usize;
    if file_size == 0 {
        unsafe { ((*file).close)(file) };
        return Err("file is empty");
    }

    let pages = (align_up(file_size as u64, PAGE_SIZE) / PAGE_SIZE) as usize;
    let phys = alloc_pages(bs, pages)?;

    let mut remaining = file_size;
    let mut offset = 0usize;
    while remaining > 0 {
        let mut chunk = remaining;
        let st = unsafe { ((*file).read)(file, &mut chunk, (phys as *mut u8).add(offset)) };
        if st != EFI_SUCCESS || chunk == 0 {
            unsafe { ((*file).close)(file) };
            return Err("file read error");
        }
        offset += chunk;
        remaining -= chunk;
    }

    unsafe { ((*file).close)(file) };
    Ok((phys, file_size))
}

fn find_rsdp(st: &SystemTable) -> u64 {
    if st.configuration_table.is_null() || st.number_of_table_entries == 0 {
        return 0;
    }
    let tables = unsafe {
        core::slice::from_raw_parts(st.configuration_table, st.number_of_table_entries)
    };
    let mut acpi1 = 0u64;
    for entry in tables {
        if entry.vendor_guid == ACPI_20_TABLE_GUID {
            return entry.vendor_table as u64;
        }
        if entry.vendor_guid == ACPI_10_TABLE_GUID {
            acpi1 = entry.vendor_table as u64;
        }
    }
    acpi1
}

/// Probe UEFI GOP modes and select the best 32-bit linear framebuffer resolution (up to 1920x1080).
fn query_framebuffer(bs: &BootServices) -> FramebufferInfo {
    let mut gop_ptr: *mut c_void = core::ptr::null_mut();
    let status = (bs.locate_protocol)(
        &GRAPHICS_OUTPUT_PROTOCOL_GUID,
        core::ptr::null_mut(),
        &mut gop_ptr,
    );
    if status != EFI_SUCCESS || gop_ptr.is_null() {
        return FramebufferInfo {
            phys_base: 0,
            size: 0,
            width: 0,
            height: 0,
            stride: 0,
            format: PixelFormat::Unknown,
        };
    }

    unsafe {
        let gop = gop_ptr as *mut GraphicsOutputProtocol;
        let max_mode = (*(*gop).mode).max_mode;
        let mut best_mode: Option<u32> = None;
        let mut best_pixels: u64 = 0;

        for m in 0..max_mode {
            let mut info_size = 0usize;
            let mut info_ptr: *mut GraphicsOutputModeInformation = core::ptr::null_mut();
            if ((*gop).query_mode)(gop, m, &mut info_size, &mut info_ptr) == EFI_SUCCESS
                && !info_ptr.is_null()
            {
                let info = &*info_ptr;
                // Prefer standard 32bpp RGBX (0) or BGRX (1) linear modes up to 1920x1080
                if (info.pixel_format == 0 || info.pixel_format == 1)
                    && info.horizontal_resolution <= 1920
                    && info.vertical_resolution <= 1080
                {
                    let pixels =
                        (info.horizontal_resolution as u64) * (info.vertical_resolution as u64);
                    if pixels > best_pixels {
                        best_pixels = pixels;
                        best_mode = Some(m);
                    }
                }
            }
        }

        if let Some(m) = best_mode {
            if m != (*(*gop).mode).mode {
                let _ = ((*gop).set_mode)(gop, m);
            }
        }

        let mode = &*(*gop).mode;
        let info = &*mode.info;
        let format = match info.pixel_format {
            0 => PixelFormat::Rgbx8888,
            1 => PixelFormat::Bgrx8888,
            _ => PixelFormat::Unknown,
        };
        FramebufferInfo {
            phys_base: mode.frame_buffer_base,
            size: mode.frame_buffer_size as u64,
            width: info.horizontal_resolution,
            height: info.vertical_resolution,
            stride: info.pixels_per_scan_line,
            format,
        }
    }
}

/// Probe the UEFI memory map to discover the highest physical RAM/MMIO address before
/// constructing the Higher-Half Direct Map (supports up to the full 64 TiB 4-level x86_64 ceiling).
fn probe_max_phys(bs: &BootServices, scratch_phys: u64, scratch_cap: usize) -> u64 {
    let mut map_size = scratch_cap;
    let mut map_key = 0usize;
    let mut desc_size = 0usize;
    let mut desc_ver = 0u32;
    let st = (bs.get_memory_map)(
        &mut map_size,
        scratch_phys as *mut MemoryDescriptor,
        &mut map_key,
        &mut desc_size,
        &mut desc_ver,
    );
    let mut max_end: u64 = 4 * 1024 * 1024 * 1024;
    if st == EFI_SUCCESS && desc_size > 0 {
        let mut off = 0usize;
        while off + desc_size <= map_size {
            let desc = unsafe { &*((scratch_phys as usize + off) as *const MemoryDescriptor) };
            let end = desc
                .physical_start
                .saturating_add(desc.number_of_pages.saturating_mul(PAGE_SIZE));
            // Bound strictly by the 64 TiB 4-level architectural HHDM window (no artificial RAM cap!)
            if end > max_end && end <= HHDM_MAX_SIZE {
                max_end = end;
            }
            off += desc_size;
        }
    }
    align_up(max_end, 2 * 1024 * 1024).min(HHDM_MAX_SIZE)
}

fn classify_uefi_memory(ty: u32) -> MemoryKind {
    match ty {
        7 | 3 | 4 => MemoryKind::Usable,
        1 | 2 => MemoryKind::KernelAndBoot,
        9 => MemoryKind::AcpiReclaimable,
        10 => MemoryKind::AcpiNvs,
        _ => MemoryKind::Reserved,
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_merkle_file(phys: u64, size: usize) -> Option<[u8; 32]> {
    let raw = unsafe { core::slice::from_raw_parts(phys as *const u8, size) };
    if size == 32 {
        let mut out = [0u8; 32];
        out.copy_from_slice(raw);
        return Some(out);
    }
    if size >= 64 {
        let mut out = [0u8; 32];
        for i in 0..32 {
            let hi = hex_nibble(raw[i * 2])?;
            let lo = hex_nibble(raw[i * 2 + 1])?;
            out[i] = (hi << 4) | lo;
        }
        return Some(out);
    }
    None
}

#[no_mangle]
pub extern "efiapi" fn efi_main(image_handle: Handle, system_table: *mut SystemTable) -> Status {
    let st = unsafe { &*system_table };
    let bs = unsafe { &*st.boot_services };
    let con_out = st.con_out;

    (bs.set_watchdog_timer)(0, 0, 0, core::ptr::null());

    print_ascii(con_out, "ZirvOS ");
    print_ascii(con_out, zirvos_abi::ZIRVOS_VERSION_FULL);
    print_ascii(con_out, " UEFI Boot Manager (ISO/ZirvFS-RO)\n");
    print_ascii(con_out, "[boot] Locating boot volume...\n");

    let mut loaded_img_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(image_handle, &LOADED_IMAGE_PROTOCOL_GUID, &mut loaded_img_ptr)
        != EFI_SUCCESS
    {
        print_ascii(con_out, "[boot] ERROR: LoadedImageProtocol unavailable\n");
        halt_loop();
    }
    let loaded_img = unsafe { &*(loaded_img_ptr as *const LoadedImageProtocol) };

    let mut sfs_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(
        loaded_img.device_handle,
        &SIMPLE_FILE_SYSTEM_PROTOCOL_GUID,
        &mut sfs_ptr,
    ) != EFI_SUCCESS
    {
        print_ascii(con_out, "[boot] ERROR: SimpleFileSystemProtocol unavailable\n");
        halt_loop();
    }
    let sfs = sfs_ptr as *mut SimpleFileSystemProtocol;
    let mut root: *mut FileProtocol = core::ptr::null_mut();
    if unsafe { ((*sfs).open_volume)(sfs, &mut root) } != EFI_SUCCESS {
        print_ascii(con_out, "[boot] ERROR: Failed to open boot volume\n");
        halt_loop();
    }

    // 1. Load Zirvium kernel ELF (prefer Linux/Windows-style \boot\zirvium.elf, fallback to legacy ESP)
    let (kernel_file_phys, kernel_file_size) =
        match read_esp_file(bs, root, "\\boot\\zirvium.elf") {
            Ok(v) => {
                print_ascii(con_out, "[boot] Loaded \\boot\\zirvium.elf\n");
                v
            }
            Err(_) => match read_esp_file(bs, root, "\\EFI\\ZIRVOS\\ZIRVIUM.ELF") {
                Ok(v) => {
                    print_ascii(con_out, "[boot] Loaded legacy \\EFI\\ZIRVOS\\ZIRVIUM.ELF\n");
                    v
                }
                Err(e) => {
                    print_ascii(con_out, "[boot] ERROR loading Zirvium kernel: ");
                    print_ascii(con_out, e);
                    print_ascii(con_out, "\n");
                    halt_loop();
                }
            },
        };

    // 2. Load Sealed Read-Only ZirvFS v2.0 RootFS Image (\boot\rootfs.zirvfs) + Merkle seal
    let mut boot_flags: u32 = 0;
    let mut rootfs_expected_merkle = [0u8; 32];
    let rootfs_image = match read_esp_file(bs, root, "\\boot\\rootfs.zirvfs") {
        Ok((phys, size)) => {
            print_ascii(con_out, "[boot] Loaded \\boot\\rootfs.zirvfs (ZirvFS-RO Root Image)\n");
            boot_flags |= BOOT_FLAG_ISO_ROOTFS;
            if let Ok((mphys, msize)) = read_esp_file(bs, root, "\\boot\\rootfs.sha256") {
                if let Some(m) = parse_merkle_file(mphys, msize) {
                    rootfs_expected_merkle = m;
                    boot_flags |= BOOT_FLAG_MERKLE_PROVIDED;
                    print_ascii(con_out, "[boot] Loaded \\boot\\rootfs.sha256 Merkle seal\n");
                }
            }
            ImageSliceInfo {
                phys_base: phys,
                size: size as u64,
            }
        }
        Err(_) => ImageSliceInfo::default(),
    };

    // 3. Only load loose legacy Ring-3 ELFs if \boot\rootfs.zirvfs is absent
    let (init_image, ui_image, shell_image) = if rootfs_image.size == 0 {
        boot_flags |= BOOT_FLAG_LEGACY_ESP;
        let init_img = match read_esp_file(bs, root, "\\EFI\\ZIRVOS\\INIT.ELF") {
            Ok((phys, size)) => {
                print_ascii(con_out, "[boot] Loaded legacy \\EFI\\ZIRVOS\\INIT.ELF\n");
                ImageSliceInfo {
                    phys_base: phys,
                    size: size as u64,
                }
            }
            Err(_) => ImageSliceInfo::default(),
        };
        let ui_img = match read_esp_file(bs, root, "\\EFI\\ZIRVOS\\ZIRVUI.ELF") {
            Ok((phys, size)) => {
                print_ascii(con_out, "[boot] Loaded legacy \\EFI\\ZIRVOS\\ZIRVUI.ELF\n");
                ImageSliceInfo {
                    phys_base: phys,
                    size: size as u64,
                }
            }
            Err(_) => ImageSliceInfo::default(),
        };
        let shell_img = match read_esp_file(bs, root, "\\EFI\\ZIRVOS\\ZIRVSHELL.ELF") {
            Ok((phys, size)) => {
                print_ascii(con_out, "[boot] Loaded legacy \\EFI\\ZIRVOS\\ZIRVSHELL.ELF\n");
                ImageSliceInfo {
                    phys_base: phys,
                    size: size as u64,
                }
            }
            Err(_) => ImageSliceInfo::default(),
        };
        (init_img, ui_img, shell_img)
    } else {
        (
            ImageSliceInfo::default(),
            ImageSliceInfo::default(),
            ImageSliceInfo::default(),
        )
    };

    // 2B. Retain raw \EFI\BOOT\BOOTX64.EFI & \boot\zirvium.elf in LoaderData RAM so the
    //     ZirvOS Installer can write a standalone UEFI-bootable ESP onto internal disks/VHDs!
    let boot_efi_image = match read_esp_file(bs, root, "\\EFI\\BOOT\\BOOTX64.EFI") {
        Ok((phys, size)) => ImageSliceInfo {
            phys_base: phys,
            size: size as u64,
        },
        Err(_) => ImageSliceInfo::default(),
    };
    let kernel_image = ImageSliceInfo {
        phys_base: kernel_file_phys,
        size: kernel_file_size as u64,
    };

    unsafe { ((*root).close)(root) };

    // 4. Parse Zirvium ELF64
    let kernel_bytes =
        unsafe { core::slice::from_raw_parts(kernel_file_phys as *const u8, kernel_file_size) };
    let elf = match Elf64::parse(kernel_bytes) {
        Ok(e) => e,
        Err(_) => {
            print_ascii(con_out, "[boot] ERROR: Invalid ZIRVIUM.ELF header\n");
            halt_loop();
        }
    };
    let kernel_entry = elf.entry_point();

    let framebuffer = query_framebuffer(bs);
    let rsdp_phys = find_rsdp(st);

    print_ascii(con_out, "[boot] Building higher-half page tables...\n");
    let mapper = match BootMapper::new(bs) {
        Ok(m) => m,
        Err(e) => {
            print_ascii(con_out, "[boot] ERROR: ");
            print_ascii(con_out, e);
            print_ascii(con_out, "\n");
            halt_loop();
        }
    };

    for i in 0..elf.program_header_count() {
        let ph = match elf.program_header(i) {
            Some(p) if p.p_type == PT_LOAD && p.p_memsz > 0 => p,
            _ => continue,
        };

        let seg_vaddr_start = align_down(ph.p_vaddr, PAGE_SIZE);
        let seg_vaddr_end = align_up(ph.p_vaddr + ph.p_memsz, PAGE_SIZE);
        let page_count = ((seg_vaddr_end - seg_vaddr_start) / PAGE_SIZE) as usize;

        let seg_phys = alloc_pages(bs, page_count).unwrap_or_else(|_| halt_loop());

        if let Some(src) = elf.segment_data(&ph) {
            let page_offset = (ph.p_vaddr - seg_vaddr_start) as usize;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    src.as_ptr(),
                    (seg_phys as *mut u8).add(page_offset),
                    src.len(),
                );
            }
        }

        let mut flags = 0u64;
        if (ph.p_flags & PF_W) != 0 {
            flags |= PTE_WRITABLE;
        }
        if (ph.p_flags & PF_X) == 0 {
            flags |= PTE_NO_EXECUTE;
        }

        for p in 0..page_count {
            let off = (p as u64) * PAGE_SIZE;
            if mapper.map_4k(seg_vaddr_start + off, seg_phys + off, flags).is_err() {
                halt_loop();
            }
        }
    }

    let stack_pages = (KERNEL_BOOT_STACK_SIZE / PAGE_SIZE) as usize;
    let stack_phys = alloc_pages(bs, stack_pages).unwrap_or_else(|_| halt_loop());
    let stack_vaddr_base = KERNEL_BOOT_STACK_TOP - KERNEL_BOOT_STACK_SIZE;
    for p in 0..stack_pages {
        let off = (p as u64) * PAGE_SIZE;
        let _ = mapper.map_4k(
            stack_vaddr_base + off,
            stack_phys + off,
            PTE_WRITABLE | PTE_NO_EXECUTE,
        );
    }

    let boot_info_phys = alloc_pages(bs, 1).unwrap_or_else(|_| halt_loop());
    let mem_regions_phys = alloc_pages(bs, 8).unwrap_or_else(|_| halt_loop());
    let max_regions = (8 * PAGE_SIZE as usize) / core::mem::size_of::<MemoryRegion>();
    let uefi_mmap_phys = alloc_pages(bs, 16).unwrap_or_else(|_| halt_loop());
    let uefi_mmap_cap = 16 * (PAGE_SIZE as usize);

    // Probe full UEFI memory map so HHDM covers ALL installed RAM (4 GiB, 8 GiB, 16 GiB+!)
    let mut map_limit = probe_max_phys(bs, uefi_mmap_phys, uefi_mmap_cap);
    if framebuffer.phys_base != 0 {
        let fb_end = align_up(framebuffer.phys_base + framebuffer.size, 2 * 1024 * 1024);
        if fb_end > map_limit {
            map_limit = fb_end;
        }
    }
    if rootfs_image.phys_base != 0 {
        let rf_end = align_up(rootfs_image.phys_base + rootfs_image.size, 2 * 1024 * 1024);
        if rf_end > map_limit {
            map_limit = rf_end;
        }
    }
    if boot_efi_image.phys_base != 0 {
        let efi_end = align_up(boot_efi_image.phys_base + boot_efi_image.size, 2 * 1024 * 1024);
        if efi_end > map_limit {
            map_limit = efi_end;
        }
    }
    if kernel_image.phys_base != 0 {
        let k_end = align_up(kernel_image.phys_base + kernel_image.size, 2 * 1024 * 1024);
        if k_end > map_limit {
            map_limit = k_end;
        }
    }

    let use_1g = cpu_supports_1g_pages();

    // Identity-map the full physical range (OVMF may load BOOTX64.EFI above 4 GiB on >=4G systems!)
    if mapper
        .map_range_smart(0, 0, map_limit, PTE_WRITABLE, use_1g)
        .is_err()
    {
        halt_loop();
    }
    // Map the ENTIRE physical memory space (up to 64 TiB architectural limit!) into HHDM
    if mapper
        .map_range_smart(
            HHDM_BASE,
            0,
            map_limit,
            PTE_WRITABLE | PTE_NO_EXECUTE,
            use_1g,
        )
        .is_err()
    {
        halt_loop();
    }

    print_ascii(con_out, "[boot] Exiting UEFI Boot Services -> Jumping to Zirvium Kernel!\n");

    let mut map_size = uefi_mmap_cap;
    let mut map_key = 0usize;
    let mut desc_size = 0usize;
    let mut desc_ver = 0u32;

    for _ in 0..4 {
        map_size = uefi_mmap_cap;
        let st_map = (bs.get_memory_map)(
            &mut map_size,
            uefi_mmap_phys as *mut MemoryDescriptor,
            &mut map_key,
            &mut desc_size,
            &mut desc_ver,
        );
        if st_map != EFI_SUCCESS {
            halt_loop();
        }
        if (bs.exit_boot_services)(image_handle, map_key) == EFI_SUCCESS {
            break;
        }
    }

    let regions = unsafe {
        core::slice::from_raw_parts_mut(mem_regions_phys as *mut MemoryRegion, max_regions)
    };
    let mut region_count = 0usize;
    let mut max_phys_addr = map_limit;
    let mut offset = 0usize;
    while offset + desc_size <= map_size && region_count < max_regions && desc_size > 0 {
        let desc = unsafe { &*((uefi_mmap_phys as usize + offset) as *const MemoryDescriptor) };
        let len = desc.number_of_pages * PAGE_SIZE;
        let kind = classify_uefi_memory(desc.ty);
        if len > 0 {
            let end = desc.physical_start.saturating_add(len);
            if matches!(kind, MemoryKind::Usable | MemoryKind::KernelAndBoot) && end > max_phys_addr
            {
                max_phys_addr = end;
            }
            if region_count > 0 {
                let prev = &mut regions[region_count - 1];
                if prev.kind == kind && prev.base + prev.length == desc.physical_start {
                    prev.length += len;
                    offset += desc_size;
                    continue;
                }
            }
            regions[region_count] = MemoryRegion {
                base: desc.physical_start,
                length: len,
                kind,
                _pad: 0,
            };
            region_count += 1;
        }
        offset += desc_size;
    }

    let pml4_phys = mapper.pml4_phys();

    unsafe {
        let boot_info = &mut *(boot_info_phys as *mut BootInfo);
        *boot_info = BootInfo {
            magic: BOOT_INFO_MAGIC,
            version: BOOT_INFO_VERSION,
            boot_flags,
            hhdm_offset: HHDM_BASE,
            pml4_phys,
            rsdp_phys,
            max_phys_addr,
            memory_map_phys: mem_regions_phys,
            memory_map_len: region_count as u64,
            framebuffer,
            init_image,
            shell_image,
            ui_image,
            rootfs_image,
            rootfs_expected_merkle,
            boot_efi_image,
            kernel_image,
        };
    }

    let boot_info_virt = HHDM_BASE + boot_info_phys;

    unsafe {
        asm!(
            "cli",
            "mov ecx, 0xC0000080",
            "rdmsr",
            "or eax, (1 << 11)",
            "wrmsr",
            "mov cr3, r8",
            "mov rsp, r9",
            "xor rbp, rbp",
            "mov rdi, r10",
            "jmp r11",
            in("r8") pml4_phys,
            in("r9") KERNEL_BOOT_STACK_TOP,
            in("r10") boot_info_virt,
            in("r11") kernel_entry,
            options(noreturn)
        );
    }
}

fn halt_loop() -> ! {
    loop {
        unsafe { asm!("cli; hlt", options(nomem, nostack)) };
    }
}
