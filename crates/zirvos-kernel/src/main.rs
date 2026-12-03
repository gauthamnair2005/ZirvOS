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
mod selftest;
mod store;
mod sync;
mod syscall;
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

impl Write for KernelLogWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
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
    if boot_info.ui_image.phys_base != 0 && boot_info.ui_image.size > 0 {
        drivers::splash::init("Starting up...");
    }

    kprintln!("==================================================================");
    kprintln!("  ZirvOS  |  Zirvium Kernel v0.3.0 (Non-POSIX Hybrid x86_64)");
    kprintln!("==================================================================");

    // 4. CPU features, brand string, MAXPHYADDR, GDT + TSS, PerCPU GS-base, IDT
    let features = arch::init_cpu_features();
    unsafe {
        CPU_VENDOR = features.vendor;
        CPU_BRAND = features.brand;
        PHYS_ADDR_BITS = features.phys_addr_bits;
    }
    let arch_max_tib = ((1u64 << features.phys_addr_bits.min(52)).min(zirvos_abi::HHDM_MAX_SIZE))
        / (1024 * 1024 * 1024 * 1024);
    kprintln!(
        "[cpu]  {} ({}) {}-bit phys ({} TiB arch limit, 1G-pg={}) SMEP={} SYSCALL={}",
        cpu_brand_str(),
        cpu_vendor_str(),
        features.phys_addr_bits,
        arch_max_tib.max(1),
        features.has_1g_pages,
        features.has_smep,
        features.has_syscall
    );

    arch::gdt::init(KERNEL_BOOT_STACK_TOP);
    arch::percpu::init_bsp(KERNEL_BOOT_STACK_TOP);
    arch::idt::init();
    kprintln!("[arch] GDT/TSS (IST1=DF, IST2=NMI), PerCPU GS-base, 256-entry IDT ready");

    // 5. Memory statistics (supports full 4 GiB+ physical RAM)
    let total_mib = (frame_stats.total_usable_frames * 4096) / (1024 * 1024);
    let free_mib = (frame_stats.free_frames * 4096) / (1024 * 1024);
    let heap_stats = mm::heap::stats();
    kprintln!(
        "[mm]   RAM: {} MiB ({} MiB free, max phys {:#x}) | Heap: {} MiB @ {:#x}",
        total_mib,
        free_mib,
        frame_stats.max_phys_addr,
        heap_stats.total_bytes / (1024 * 1024),
        zirvos_abi::KERNEL_HEAP_BASE
    );

    // 6. Fast SYSCALL/SYSRET MSRs, Scheduler & Non-POSIX Object Store
    drivers::splash::update(24, 2, "Starting up...", None);
    syscall::init();
    sched::init(KERNEL_BOOT_STACK_TOP);
    store::init();

    // 7. Bring up Generic Driver Set (PCI Bus first so GPU & AHCI Storage can bind to discovered PCI devices!)
    drivers::splash::update(40, 4, "Getting things ready...", None);
    drivers::register(DriverInfo {
        name: "uart16550",
        category: "serial",
        domain: DriverDomain::InKernel,
        active: true,
    });
    let pci_count = drivers::pci::init();
    let gpu_info = drivers::gpu::init(&boot_info.framebuffer, fb_double_buffered);
    drivers::keyboard::init();
    let seamless_mouse = drivers::mouse::init(boot_info.framebuffer.width, boot_info.framebuffer.height);
    drivers::rtc::init();
    let (disk_count, live_only) = drivers::storage::init();
    let fs_info = zirvfs::init();
    let net_info = zirvnet::init();
    let audio_info = drivers::audio::init();
    drivers::power::init();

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
            "[zirvfs] ZirvFS v1.0 mounted on {} ({}x4KiB CoW, {}, {}, branch={}, commit=#{}, txg={})",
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
        "[inp]  Pointer: {}",
        if seamless_mouse {
            "VirtIO-Tablet (Seamless Ungrabbed Absolute + Scroll)"
        } else {
            "PS/2 IntelliMouse (IRQ12 Relative)"
        }
    );

    // 8. ACPI/APIC + IOAPIC IRQ1/IRQ4 routing + 250 Hz timer + SMP Multi-Core Bring-Up
    drivers::splash::update(58, 6, "Getting things ready...", None);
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
        "[apic] LAPIC={:#x} id={} IOAPIC={:#x} timer={}-{}Hz (IRQ1 kbd + IRQ4 uart routed)",
        apic_info.lapic_phys,
        apic_info.lapic_id,
        apic_info.ioapic_phys.unwrap_or(0),
        if apic_info.using_lapic_timer { "LAPIC" } else { "PIT" },
        arch::apic::TICK_HZ
    );

    // 9. Run built-in Zirvium kernel self-test suite
    drivers::splash::update(72, 8, "Almost there...", None);
    selftest::run_all();
    drivers::splash::update(84, 10, "Almost there...", None);

    // 10. Spawn Ring-3 bootstrap verifier (`INIT.ELF`)
    if boot_info.init_image.phys_base != 0 && boot_info.init_image.size > 0 {
        let init_bytes = unsafe {
            core::slice::from_raw_parts(
                mm::phys_to_virt(boot_info.init_image.phys_base) as *const u8,
                boot_info.init_image.size as usize,
            )
        };
        let (kernel_ep, init_ep) = ChannelEndpoint::create_pair();
        let _ = kernel_ep.send(b"Zirvium-Bootstrap-v2".to_vec(), alloc::vec![]);
        match sched::spawn_user_task(
            "zirvos.init",
            init_bytes,
            Some((KObject::Channel(init_ep), Rights::DEFAULT_CHANNEL)),
        ) {
            Ok((task_id, tid)) => {
                kprintln!("[init] Spawned Ring-3 'zirvos.init' (task={}, thread={})", task_id, tid);
                let _ = sched::with_current_task(|ktask| {
                    ktask
                        .handles
                        .insert(KObject::Channel(kernel_ep), Rights::DEFAULT_CHANNEL)
                });
            }
            Err(e) => kprintln!("[init] ERROR spawning zirvos.init: {:?}", e),
        }
    }

    // 11. Launch default Desktop Environment: ZirvUI (`ZIRVUI.ELF`, hosting ZirvShell as a terminal app).
    //     Only falls back to standalone ZirvShell if ZIRVUI.ELF is absent.
    if boot_info.ui_image.phys_base != 0 && boot_info.ui_image.size > 0 {
        let ui_bytes = unsafe {
            core::slice::from_raw_parts(
                mm::phys_to_virt(boot_info.ui_image.phys_base) as *const u8,
                boot_info.ui_image.size as usize,
            )
        };
        match sched::spawn_user_task("zirvos.ui", ui_bytes, None) {
            Ok((task_id, tid)) => {
                kprintln!(
                    "[ui]   Spawned Ring-3 ZirvUI Desktop Environment (task={}, thread={})",
                    task_id,
                    tid
                );
            }
            Err(e) => kprintln!("[ui]   ERROR spawning ZirvUI: {:?}", e),
        }
    } else if boot_info.shell_image.phys_base != 0 && boot_info.shell_image.size > 0 {
        let shell_bytes = unsafe {
            core::slice::from_raw_parts(
                mm::phys_to_virt(boot_info.shell_image.phys_base) as *const u8,
                boot_info.shell_image.size as usize,
            )
        };
        match sched::spawn_user_task("zirvos.shell", shell_bytes, None) {
            Ok((task_id, tid)) => {
                kprintln!(
                    "[shell] Spawned fallback Ring-3 ZirvShell (task={}, thread={})",
                    task_id,
                    tid
                );
            }
            Err(e) => kprintln!("[shell] ERROR spawning ZirvShell: {:?}", e),
        }
    }

    kprintln!("[boot] Zirvium enabling interrupts & handing control to scheduler...");
    arch::enable_interrupts();

    loop {
        sched::yield_now();
        arch::hlt();
    }
}
