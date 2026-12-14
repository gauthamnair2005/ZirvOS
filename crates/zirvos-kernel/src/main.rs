//! **Zirvium** — Non-POSIX Capability-Based Hybrid x86_64 Kernel for **ZirvOS**.

#![no_std]
#![no_main]

extern crate alloc;

mod arch;
mod cap;
mod drivers;
mod mm;
mod object;
mod sched;
mod security;
mod selftest;
mod store;
mod sync;
mod syscall;
mod users;
mod zirvfs;
mod zirvnet;

use core::fmt::{self, Write};
use core::panic::PanicInfo;
use drivers::{DriverDomain, DriverInfo};
use object::channel::ChannelEndpoint;
use object::KObject;
use zirvos_abi::boot::BOOT_INFO_MAGIC;
use zirvos_abi::{BootInfo, Rights, KERNEL_BOOT_STACK_TOP};

static mut CPU_VENDOR: [u8; 12] = *b"UnknownCPU  ";
static mut CPU_BRAND: [u8; 48] = [0; 48];
static mut PHYS_ADDR_BITS: u32 = 46;

pub fn cpu_vendor_str() -> &'static str {
    unsafe {
        core::str::from_utf8(&*core::ptr::addr_of!(CPU_VENDOR)).unwrap_or("Unknown")
    }
}

pub fn cpu_brand_str() -> &'static str {
    unsafe {
        let bytes = &*core::ptr::addr_of!(CPU_BRAND);
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        let s = core::str::from_utf8(&bytes[..end]).unwrap_or("").trim();
        if s.is_empty() { cpu_vendor_str() } else { s }
    }
}

pub fn phys_addr_bits() -> u32 {
    unsafe { *core::ptr::addr_of!(PHYS_ADDR_BITS) }
}

struct KernelLogWriter;

const DMESG_CAP: usize = 12 * 1024;
static DMESG_BUF: sync::IrqSpinLock<([u8; DMESG_CAP], usize)> =
    sync::IrqSpinLock::new(([0u8; DMESG_CAP], 0));

fn append_dmesg(s: &str) {
    if let Some(mut guard) = DMESG_BUF.try_lock() {
        let (ref mut buf, ref mut len) = *guard;
        for &b in s.as_bytes() {
            if *len < DMESG_CAP {
                buf[*len] = b;
                *len += 1;
            }
        }
    }
}

pub fn flush_dmesg_to_run() {
    let mut snap = [0u8; DMESG_CAP];
    let len = {
        let guard = DMESG_BUF.lock();
        let n = guard.1.min(DMESG_CAP);
        snap[..n].copy_from_slice(&guard.0[..n]);
        n
    };
    let _ = zirvfs::write_file("/run/boot.log", &snap[..len]);
}

impl Write for KernelLogWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        append_dmesg(s);
        drivers::serial::write_str(s);
        drivers::console::write_str(s);
        Ok(())
    }
}

pub fn _kprint(args: fmt::Arguments<'_>) {
    let _ = KernelLogWriter.write_fmt(args);
}

#[macro_export]
macro_rules! kprint {
    ($($arg:tt)*) => ($crate::_kprint(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! kprintln {
    () => ($crate::kprint!("\n"));
    ($($arg:tt)*) => ($crate::kprint!("{}\n", format_args!($($arg)*)));
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    arch::disable_interrupts();
    drivers::console::set_ui_takeover(false);
    drivers::console::set_splash_mode(false);
    kprintln!("\n!!!!!!!!!!!!!!!! ZIRVIUM KERNEL PANIC !!!!!!!!!!!!!!!!");
    kprintln!("{}", info);
    kprintln!("!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!");
    loop {
        arch::hlt();
    }
}

/// Higher-half Zirvium kernel entry point jumped to by `zirvos-boot` (SysV x86_64 ABI).
#[no_mangle]
#[link_section = ".text.boot"]
pub extern "sysv64" fn _start(boot_info: &'static BootInfo) -> ! {
    arch::disable_interrupts();

    // 1. Early serial bring-up
    drivers::serial::init();
    assert_eq!(
        boot_info.magic, BOOT_INFO_MAGIC,
        "Invalid BootInfo magic signature"
    );

    // 2. Initialize memory management (HHDM covering >4 GiB RAM, frame allocator, RAM-scaled heap)
    let frame_stats = mm::init(boot_info);

    // 3. Bring up double-buffered GOP graphical framebuffer & immediately show ZirvOS Bootsplash
    let fb_double_buffered = drivers::console::init(&boot_info.framebuffer);
    let has_gui_boot = (boot_info.rootfs_image.phys_base != 0 && boot_info.rootfs_image.size > 0)
        || (boot_info.ui_image.phys_base != 0 && boot_info.ui_image.size > 0);
    if has_gui_boot {
        drivers::splash::init("Starting ZirvOS...");
    }

    kprintln!("==================================================================");
    kprintln!(
        "  ZirvOS {}  |  Zirvium Kernel {} (Hybrid ISO/ZirvFS-v2 x86_64)",
        zirvos_abi::ZIRVOS_VERSION_FULL,
        zirvos_abi::ZIRVOS_VERSION_TAG
    );
    kprintln!("==================================================================");

    // 4. CPU features, GDT/TSS/IDT (installed BEFORE caps probe so any early fault prints on screen!), SMAP
    let features = arch::init_cpu_features();
    arch::gdt::init(KERNEL_BOOT_STACK_TOP);
    arch::percpu::init_bsp(KERNEL_BOOT_STACK_TOP);
    arch::idt::init();
    drivers::splash::update(15, 1, "Checking system...", None);
    let cpu_caps = arch::caps::init();
    unsafe {
        CPU_VENDOR = features.vendor;
        CPU_BRAND = features.brand;
        PHYS_ADDR_BITS = features.phys_addr_bits;
    }
    let arch_max_tib = ((1u64 << features.phys_addr_bits.min(52)).min(zirvos_abi::HHDM_MAX_SIZE))
        / (1024 * 1024 * 1024 * 1024);
    let tier_str = core::str::from_utf8(&cpu_caps.cpu_tier_name)
        .unwrap_or("SSE2")
        .trim_end_matches('\0');
    kprintln!(
        "[  OK  ] CPU {} ({}) {}-bit phys ({} TiB max) SMEP={} SMAP={} UMIP={} RDRAND={}",
        cpu_brand_str(),
        cpu_vendor_str(),
        features.phys_addr_bits,
        arch_max_tib.max(1),
        features.has_smep,
        features.has_smap,
        features.has_umip,
        features.has_rdrand
    );
    kprintln!(
        "[caps] {} | AVX2={} CRC32C-HW={} ERMS={} XSAVE={} L1D={}K L2={}K L3={}K",
        tier_str,
        (cpu_caps.features & zirvos_abi::CpuFeatFlags::AVX2) != 0,
        cpu_caps.crc32_hw_active != 0,
        cpu_caps.erms_active != 0,
        cpu_caps.xsave_active != 0,
        cpu_caps.l1d_kb,
        cpu_caps.l2_kb,
        cpu_caps.l3_kb
    );

    drivers::splash::update(18, 2, "Preparing security...", None);
    let aead_ok = security::init(&features);
    let tls_x25519_ok = zirvnet::tls13::selftest_x25519();
    users::init();
    kprintln!(
        "[  OK  ] Security: GDT/TSS/IDT + SMAP={} + AEAD(ChaCha20)={} + TLS1.3(X25519)={}",
        arch::smap_enabled(),
        aead_ok,
        tls_x25519_ok
    );

    // 5. Memory statistics (supports full 4 GiB+ physical RAM)
    let total_mib = (frame_stats.total_usable_frames * 4096) / (1024 * 1024);
    let free_mib = (frame_stats.free_frames * 4096) / (1024 * 1024);
    let heap_stats = mm::heap::stats();
    kprintln!(
        "[  OK  ] Memory: {} MiB RAM ({} MiB free, max phys {:#x}) | Heap {} MiB",
        total_mib,
        free_mib,
        frame_stats.max_phys_addr,
        heap_stats.total_bytes / (1024 * 1024)
    );

    // 6. Fast SYSCALL/SYSRET MSRs, Scheduler, Object Store & Early Sealed RO RootFS + RAM tmpfs
    drivers::splash::update(24, 3, "Preparing system files...", None);
    syscall::init();
    sched::init(KERNEL_BOOT_STACK_TOP);
    store::init();

    let (root_mounted, root_verified) = zirvfs::init_early_rootfs(boot_info);
    if root_mounted {
        kprintln!(
            "[  OK  ] Mounted / (ZirvFS v2.0 Read-Only, SHA-256 Merkle Verified={})",
            root_verified
        );
    } else {
        kprintln!("[ WARN ] Booted in Legacy ESP mode (no sealed \\boot\\rootfs.zirvfs)");
    }
    kprintln!("[  OK  ] Mounted /tmp (16 MiB RAM tmpfs) & /run (4 MiB RAM tmpfs)");

    // 7. Bring up Generic Driver Set (PCI Bus first so GPU & AHCI Storage can bind!)
    drivers::splash::update(32, 4, "Setting up hardware...", None);
    let tsc_mhz = arch::calibrate_tsc();
    kprintln!("[  OK  ] Timing: TSC calibrated at {} MHz", tsc_mhz);
    drivers::register(DriverInfo {
        name: "uart16550",
        category: "serial",
        domain: DriverDomain::InKernel,
        active: drivers::serial::is_present(),
    });
    let pci_count = drivers::pci::init();
    drivers::splash::update(36, 5, "Loading system resources...", None);
    drivers::zpk::init();
    let (zpk_raw, zpk_comp, _zpk_cnt) = drivers::zpk::compression_stats();
    let zpk_pct = if zpk_raw > 0 {
        ((zpk_raw - zpk_comp) * 100) / zpk_raw
    } else {
        0
    };
    kprintln!(
        "[zpk1] Compressed Driver/Firmware Store ready: {} KiB -> {} KiB ({}% saved, RTL8723DE WiFi+BT FW + HW DB)",
        zpk_raw / 1024,
        zpk_comp / 1024,
        zpk_pct
    );
    drivers::splash::update(40, 6, "Setting up display...", None);
    let gpu_info = drivers::gpu::init(&boot_info.framebuffer, fb_double_buffered);
    drivers::splash::update(44, 7, "Setting up keyboard and mouse...", None);
    drivers::touchpad_hal::init();
    drivers::keyboard::init();
    let seamless_mouse = drivers::mouse::init(boot_info.framebuffer.width, boot_info.framebuffer.height);
    drivers::splash::update(48, 8, "Checking storage...", None);
    let (disk_count_pre, _live_only_pre) = drivers::storage::init();
    drivers::splash::update(52, 9, "Checking USB devices...", None);
    let (xhci_ctrls, usb_kbds, usb_mice) = drivers::xhci::init();
    drivers::bt_hci::init_driver_record();
    drivers::splash::update(56, 10, "Setting up touchpad...", None);
    let (i2c_ctrls, i2c_tps) = drivers::i2c_hid::init_with_acpi(boot_info.rsdp_phys);
    drivers::rtc::init();
    drivers::splash::update(60, 11, "Connecting drives...", None);
    let disk_count = drivers::storage::disk_count().max(disk_count_pre);
    let live_only = drivers::storage::is_live_media_only();
    let fs_info = zirvfs::mount_storage_drives();
    let loaded_users = users::load_persisted();
    if zirvfs::is_installed_system() {
        kprintln!("[mode] Booted Installed ZirvOS System (/mnt/zirvos persistent ZirvFS v2.0, {} account(s))", loaded_users);
    } else {
        kprintln!("[mode] Booted ZirvOS LiveCD Session (run Install OS to install to disk)");
    }
    drivers::splash::update(64, 12, "Setting up Bluetooth...", None);
    drivers::bt_hci::initialize_controller();
    drivers::splash::update(68, 13, "Setting up Wi-Fi...", None);
    let wifi_present = drivers::wifi::init();
    drivers::splash::update(72, 14, "Setting up network...", None);
    let net_info = zirvnet::init();
    let bt_present = drivers::bt_hci::is_present();
    let nvme_cnt = arch::caps::snapshot().nvme_count;
    arch::caps::set_hw_flags(nvme_cnt, wifi_present, bt_present);
    drivers::splash::update(76, 15, "Setting up sound...", None);
    let audio_info = drivers::audio::init();
    drivers::power::init_with_acpi(boot_info.rsdp_phys);
    kprintln!("[tpad] Generic Touchpad HAL: {}", drivers::touchpad_hal::summary_line());
    if drivers::usb_storage::drive_count() > 0 {
        kprintln!("[usb]  {} USB Pendrive(s) attached", drivers::usb_storage::drive_count());
    }
    if drivers::usb_android::is_tether_present() || drivers::usb_android::is_mtp_present() {
        kprintln!("[usb]  Android Phone: {}", drivers::usb_android::summary_line());
    }

    let mounts = zirvfs::list_mounts(16);
    for m in &mounts {
        let mp = core::str::from_utf8(&m.mountpoint).unwrap_or("?").trim_end_matches('\0');
        let fst = core::str::from_utf8(&m.fs_type).unwrap_or("?").trim_end_matches('\0');
        let dev = core::str::from_utf8(&m.device).unwrap_or("?").trim_end_matches('\0');
        let mode = if (m.flags & zirvos_abi::FS_VOL_READONLY) != 0 { "ro" } else { "rw" };
        kprintln!(
            "[  OK  ] VFS Mount {:<12} type={:<9} dev={:<10} ({}, {} KiB)",
            mp,
            fst,
            dev,
            mode,
            m.total_bytes / 1024
        );
    }
    if fs_info.mounted != 0 {
        let dname = core::str::from_utf8(&fs_info.backing_disk)
            .unwrap_or("ramblk0")
            .trim_end_matches('\0');
        let br = core::str::from_utf8(&fs_info.active_branch)
            .unwrap_or("main")
            .trim_end_matches('\0');
        let red = zirvos_abi::FsRedundancy::from_u64(fs_info.redundancy as u64)
            .map(|r| r.as_str())
            .unwrap_or("Mirror2");
        let prof = zirvos_abi::FsMediaProfile::from_u64(fs_info.media_profile as u64)
            .map(|p| p.as_str())
            .unwrap_or("Hybrid");
        kprintln!(
            "[zirvfs] Active ZirvFS v{} on {} ({}x4KiB CoW, {}, {}, branch={}, commit=#{}, txg={})",
            fs_info.format_ver,
            dname,
            fs_info.total_blocks,
            red,
            prof,
            br,
            fs_info.active_commit_id,
            fs_info.txg
        );
    }

    if gpu_info.vram_phys != 0 || gpu_info.gpu_class >= 2 {
        let adapter = core::str::from_utf8(&gpu_info.adapter_name)
            .unwrap_or("GOP")
            .trim_end_matches('\0');
        let drv = core::str::from_utf8(&gpu_info.driver_name)
            .unwrap_or("gop")
            .trim_end_matches('\0');
        kprintln!(
            "[gpu]  {} [{}] ({}x{}x32bpp @{}Hz, VRAM={} MiB, PAT-WC={}, SSE2={}, VirGL={}, UMA={})",
            adapter,
            drv,
            gpu_info.width,
            gpu_info.height,
            gpu_info.refresh_hz,
            gpu_info.vram_size / (1024 * 1024),
            gpu_info.pat_wc_enabled != 0,
            (gpu_info.accel_flags & zirvos_abi::GpuAccelFlags::SSE2_SIMD) != 0,
            (gpu_info.accel_flags & zirvos_abi::GpuAccelFlags::VIRGL_3D_HW) != 0,
            (gpu_info.accel_flags & zirvos_abi::GpuAccelFlags::IGPU_UMA) != 0
        );
    }
    if net_info.present != 0 {
        let aname = core::str::from_utf8(&net_info.adapter_name)
            .unwrap_or("NIC")
            .trim_end_matches('\0');
        let drv = core::str::from_utf8(&net_info.driver_name)
            .unwrap_or("net")
            .trim_end_matches('\0');
        kprintln!(
            "[zirvnet] eth0: {} [{}] (MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, {} Mbps, link={})",
            aname,
            drv,
            net_info.mac[0],
            net_info.mac[1],
            net_info.mac[2],
            net_info.mac[3],
            net_info.mac[4],
            net_info.mac[5],
            net_info.speed_mbps,
            net_info.link_up != 0,
        );
        kprintln!(
            "[zirvnet] IPv4 {}.{}.{}.{} mask {}.{}.{}.{} gw {}.{}.{}.{} dns {}.{}.{}.{} (DHCP={}, lease={}s, arp={}, routes={})",
            net_info.ip[0],
            net_info.ip[1],
            net_info.ip[2],
            net_info.ip[3],
            net_info.mask[0],
            net_info.mask[1],
            net_info.mask[2],
            net_info.mask[3],
            net_info.gateway[0],
            net_info.gateway[1],
            net_info.gateway[2],
            net_info.gateway[3],
            net_info.dns[0],
            net_info.dns[1],
            net_info.dns[2],
            net_info.dns[3],
            net_info.dhcp_ok != 0,
            net_info.lease_secs,
            net_info.arp_entries,
            net_info.route_count,
        );
    }
    if audio_info.present != 0 {
        let aname = core::str::from_utf8(&audio_info.device_name)
            .unwrap_or("Audio")
            .trim_end_matches('\0');
        let adrv = core::str::from_utf8(&audio_info.driver_name)
            .unwrap_or("audio")
            .trim_end_matches('\0');
        kprintln!(
            "[aud]  {} [{}] ({} Hz, {}ch {}-bit, vol {}%)",
            aname,
            adrv,
            audio_info.sample_rate,
            audio_info.channels,
            audio_info.bits_per_sample,
            audio_info.volume_pct
        );
    }
    kprintln!(
        "[inp]  PS/2={} | USB-xHCI={} (kbd={}, mouse={}) | I2C-HID={} (tp={}) | Pointer={}",
        drivers::keyboard::ps2_present(),
        xhci_ctrls,
        usb_kbds,
        usb_mice,
        i2c_ctrls,
        i2c_tps,
        if seamless_mouse {
            "VirtIO-Tablet"
        } else if i2c_tps > 0 {
            "Intel-I2C-Touchpad"
        } else if usb_mice > 0 {
            "USB-xHCI-HID"
        } else {
            "PS/2-Hybrid"
        }
    );

    // 8. ACPI/APIC + IOAPIC IRQ1/IRQ4 routing + 250 Hz timer + SMP Multi-Core Bring-Up
    drivers::splash::update(82, 16, "Starting processor cores...", None);
    let apic_info = arch::apic::init(boot_info.rsdp_phys, boot_info.hhdm_offset, features.has_apic);
    drivers::register(DriverInfo {
        name: "apic-timer",
        category: "clock",
        domain: DriverDomain::InKernel,
        active: true,
    });

    let (cpus_det, cpus_on) =
        arch::smp::init(apic_info.lapic_id, &apic_info.cpu_lapic_ids, &features);

    let now = drivers::rtc::read_utc();
    kprintln!(
        "[smp]  Multi-core bring-up complete: {}/{} CPU core(s) online (BSP LAPIC={})",
        cpus_on,
        cpus_det,
        apic_info.lapic_id
    );
    kprintln!(
        "[drv]  Generic Drivers={} | PCI={} | Storage={} ({}) | RTC {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        drivers::driver_count(),
        pci_count,
        disk_count,
        if live_only { "Live Media RAM" } else { "HW Disk + Live RAM" },
        now.year,
        now.month,
        now.day,
        now.hour,
        now.minute,
        now.second
    );
    kprintln!(
        "[apic] LAPIC={:#x} id={} mode={} IOAPIC={:#x} timer={}-{}Hz (IRQ1/4/12 routed)",
        apic_info.lapic_phys,
        apic_info.lapic_id,
        if apic_info.using_x2apic { "x2APIC" } else { "xAPIC-UC" },
        apic_info.ioapic_phys.unwrap_or(0),
        if apic_info.using_lapic_timer { "LAPIC" } else { "PIT" },
        arch::apic::TICK_HZ
    );

    // 9. Run built-in Zirvium kernel & cryptographic self-test suite
    drivers::splash::update(88, 17, "Almost ready...", None);
    selftest::run_all();
    drivers::splash::update(94, 18, "Welcome to ZirvOS...", None);

    // 10. Spawn Ring-3 bootstrap verifier (`/bin/init.elf` from RO ZirvFS `/` or legacy ESP fallback)
    let init_elf_owned = zirvfs::read_rootfs_kernel("/bin/init.elf").ok();
    let init_slice: Option<&[u8]> = if let Some(ref v) = init_elf_owned {
        Some(v.as_slice())
    } else if boot_info.init_image.phys_base != 0 && boot_info.init_image.size > 0 {
        Some(unsafe {
            core::slice::from_raw_parts(
                mm::phys_to_virt(boot_info.init_image.phys_base) as *const u8,
                boot_info.init_image.size as usize,
            )
        })
    } else {
        None
    };

    if let Some(init_bytes) = init_slice {
        let (kernel_ep, init_ep) = ChannelEndpoint::create_pair();
        let _ = kernel_ep.send(b"Zirvium-Bootstrap-v2".to_vec(), alloc::vec![]);
        match sched::spawn_user_task(
            "zirvos.init",
            init_bytes,
            Some((KObject::Channel(init_ep), Rights::DEFAULT_CHANNEL)),
        ) {
            Ok((task_id, tid)) => {
                kprintln!(
                    "[  OK  ] Spawned /bin/init.elf -> 'zirvos.init' (task={}, thread={})",
                    task_id,
                    tid
                );
                let _ = sched::with_current_task(|ktask| {
                    ktask
                        .handles
                        .insert(KObject::Channel(kernel_ep), Rights::DEFAULT_CHANNEL)
                });
            }
            Err(e) => kprintln!("[init] ERROR spawning zirvos.init: {:?}", e),
        }
    }
    drop(init_elf_owned);

    // 11. Launch default Desktop Environment: `/bin/zirvui.elf` from Sealed RO ZirvFS `/`
    //     (falls back to `/bin/zirvshell.elf` or legacy ESP slices if absent).
    let ui_elf_owned = zirvfs::read_rootfs_kernel("/bin/zirvui.elf").ok();
    let ui_slice: Option<&[u8]> = if let Some(ref v) = ui_elf_owned {
        Some(v.as_slice())
    } else if boot_info.ui_image.phys_base != 0 && boot_info.ui_image.size > 0 {
        Some(unsafe {
            core::slice::from_raw_parts(
                mm::phys_to_virt(boot_info.ui_image.phys_base) as *const u8,
                boot_info.ui_image.size as usize,
            )
        })
    } else {
        None
    };

    if let Some(ui_bytes) = ui_slice {
        match sched::spawn_user_task("zirvos.ui", ui_bytes, None) {
            Ok((task_id, tid)) => {
                kprintln!(
                    "[  OK  ] Spawned /bin/zirvui.elf -> ZirvUI Desktop (task={}, thread={})",
                    task_id,
                    tid
                );
            }
            Err(e) => kprintln!("[ui]   ERROR spawning ZirvUI: {:?}", e),
        }
        drop(ui_elf_owned);
    } else {
        drop(ui_elf_owned);
        let shell_elf_owned = zirvfs::read_rootfs_kernel("/bin/zirvshell.elf").ok();
        let shell_slice: Option<&[u8]> = if let Some(ref v) = shell_elf_owned {
            Some(v.as_slice())
        } else if boot_info.shell_image.phys_base != 0 && boot_info.shell_image.size > 0 {
            Some(unsafe {
                core::slice::from_raw_parts(
                    mm::phys_to_virt(boot_info.shell_image.phys_base) as *const u8,
                    boot_info.shell_image.size as usize,
                )
            })
        } else {
            None
        };
        if let Some(shell_bytes) = shell_slice {
            match sched::spawn_user_task("zirvos.shell", shell_bytes, None) {
                Ok((task_id, tid)) => {
                    kprintln!(
                        "[  OK  ] Spawned /bin/zirvshell.elf -> ZirvShell (task={}, thread={})",
                        task_id,
                        tid
                    );
                }
                Err(e) => kprintln!("[shell] ERROR spawning ZirvShell: {:?}", e),
            }
        }
        drop(shell_elf_owned);
    }

    kprintln!("[boot] Zirvium enabling interrupts & handing control to scheduler...");
    flush_dmesg_to_run();
    // Final drain of any boot-time 8042 bytes so edge-triggered IRQ1/IRQ12 are never wedged!
    drivers::keyboard::drain_ps2();
    arch::enable_interrupts();

    loop {
        sched::yield_now();
        arch::hlt();
    }
}
