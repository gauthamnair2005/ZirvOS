//! **ZirvShell** Engine Library (`#![no_std]`).
//!
//! Provides the non-POSIX command parser, native Zirvium `Pipe` (`|`) pipeline executor,
//! and Ring-3 syscall wrappers shared by **ZirvUI's Terminal App** and the standalone
//! fallback `zirv-shell` binary.

#![no_std]

pub mod sys;

use core::fmt::{self, Write};
use zirvos_abi::status::Status;
use zirvos_abi::{
    DeviceRecord, DiskRecord, DisplayMode, DriverRecord, Handle, PowerAction, Rights,
    StoreEntryInfo, TaskRecord, VmoMapFlags,
};

pub const MAX_LINE: usize = 256;
pub const MAX_HISTORY: usize = 16;
const MAX_PIPE_BUF: usize = 16 * 1024;
const MAX_STAGES: usize = 8;
const MAX_ARGS: usize = 16;

static mut PIPE_IN_BUF: [u8; MAX_PIPE_BUF] = [0; MAX_PIPE_BUF];
static mut PIPE_OUT_BUF: [u8; MAX_PIPE_BUF] = [0; MAX_PIPE_BUF];
static mut STORE_TMP_BUF: [u8; 4096] = [0; 4096];

pub struct History {
    entries: [[u8; MAX_LINE]; MAX_HISTORY],
    lens: [usize; MAX_HISTORY],
    count: usize,
}

impl History {
    pub const fn new() -> Self {
        Self {
            entries: [[0; MAX_LINE]; MAX_HISTORY],
            lens: [0; MAX_HISTORY],
            count: 0,
        }
    }

    pub fn push(&mut self, line: &str) {
        let bytes = line.as_bytes();
        if bytes.is_empty() {
            return;
        }
        if self.count > 0 {
            let last_idx = (self.count - 1) % MAX_HISTORY;
            if self.lens[last_idx] == bytes.len()
                && &self.entries[last_idx][..bytes.len()] == bytes
            {
                return;
            }
        }
        let idx = self.count % MAX_HISTORY;
        let n = bytes.len().min(MAX_LINE);
        self.entries[idx][..n].copy_from_slice(&bytes[..n]);
        self.lens[idx] = n;
        self.count += 1;
    }

    pub fn len(&self) -> usize {
        self.count.min(MAX_HISTORY)
    }

    pub fn get(&self, logical_idx: usize) -> &str {
        let total = self.len();
        if logical_idx >= total {
            return "";
        }
        let start = if self.count > MAX_HISTORY {
            self.count - MAX_HISTORY
        } else {
            0
        };
        let slot = (start + logical_idx) % MAX_HISTORY;
        core::str::from_utf8(&self.entries[slot][..self.lens[slot]]).unwrap_or("")
    }
}

pub struct BufWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> BufWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0 }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl Write for BufWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let avail = self.buf.len().saturating_sub(self.len);
        let n = bytes.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        Ok(())
    }
}

pub fn cstr_trim(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..end]).unwrap_or("").trim()
}

fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    for i in 0..=(h.len() - n.len()) {
        let mut ok = true;
        for j in 0..n.len() {
            if h[i + j].to_ascii_lowercase() != n[j].to_ascii_lowercase() {
                ok = false;
                break;
            }
        }
        if ok {
            return true;
        }
    }
    false
}

fn parse_usize(s: &str, default: usize) -> usize {
    let mut val = 0usize;
    let mut any = false;
    for b in s.bytes() {
        if b.is_ascii_digit() {
            val = val.saturating_mul(10).saturating_add((b - b'0') as usize);
            any = true;
        } else {
            return default;
        }
    }
    if any { val } else { default }
}

fn split_args<'a>(stage: &'a str, out: &mut [&'a str; MAX_ARGS]) -> usize {
    let bytes = stage.as_bytes();
    let mut count = 0usize;
    let mut i = 0usize;
    while i < bytes.len() && count < MAX_ARGS {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'"' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            out[count] = &stage[start..i];
            count += 1;
            if i < bytes.len() && bytes[i] == b'"' {
                i += 1;
            }
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            out[count] = &stage[start..i];
            count += 1;
        }
    }
    count
}

fn split_pipeline<'a>(line: &'a str, out: &mut [&'a str; MAX_STAGES]) -> usize {
    let bytes = line.as_bytes();
    let mut count = 0usize;
    let mut start = 0usize;
    let mut in_quotes = false;

    for (i, &b) in bytes.iter().enumerate() {
        if b == b'"' {
            in_quotes = !in_quotes;
        } else if b == b'|' && !in_quotes && count + 1 < MAX_STAGES {
            out[count] = line[start..i].trim();
            count += 1;
            start = i + 1;
        }
    }
    if start <= line.len() && count < MAX_STAGES {
        let tail = line[start..].trim();
        if !tail.is_empty() {
            out[count] = tail;
            count += 1;
        }
    }
    count
}

/// Outcome returned by `execute_pipeline` so hosts (ZirvUI Terminal vs standalone) can handle `clear`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecOutcome {
    Normal,
    ClearScreen,
}

/// Execute a full non-POSIX pipeline over real Zirvium kernel `Pipe` handles, streaming final output to `emit`.
pub fn execute_pipeline<F: FnMut(&str)>(
    line: &str,
    history: &History,
    mut emit: F,
) -> ExecOutcome {
    let mut stages = [""; MAX_STAGES];
    let stage_count = split_pipeline(line, &mut stages);
    if stage_count == 0 {
        return ExecOutcome::Normal;
    }

    let mut incoming_pipe: Option<Handle> = None;
    let mut outcome = ExecOutcome::Normal;

    for idx in 0..stage_count {
        let is_last = idx + 1 == stage_count;

        let in_len = if let Some(rx_h) = incoming_pipe.take() {
            let in_buf = unsafe { &mut *core::ptr::addr_of_mut!(PIPE_IN_BUF) };
            let mut total = 0usize;
            loop {
                if total >= in_buf.len() {
                    break;
                }
                match sys::pipe_read(rx_h, &mut in_buf[total..]) {
                    Ok(0) => break,
                    Ok(n) => total += n,
                    Err(Status::PeerClosed) | Err(Status::WouldBlock) => break,
                    Err(_) => break,
                }
            }
            let _ = sys::handle_close(rx_h);
            total
        } else {
            0
        };

        let input_str = unsafe {
            let in_buf = &*core::ptr::addr_of!(PIPE_IN_BUF);
            core::str::from_utf8(&in_buf[..in_len]).unwrap_or("")
        };

        let out_buf = unsafe { &mut *core::ptr::addr_of_mut!(PIPE_OUT_BUF) };
        let mut writer = BufWriter::new(out_buf);
        if execute_stage(stages[idx], input_str, history, &mut writer) == ExecOutcome::ClearScreen {
            outcome = ExecOutcome::ClearScreen;
        }
        let produced = writer.as_bytes();

        if is_last {
            if let Ok(text) = core::str::from_utf8(produced) {
                emit(text);
            }
        } else {
            match sys::pipe_create(MAX_PIPE_BUF) {
                Ok((rx_h, tx_h)) => {
                    let mut written = 0usize;
                    while written < produced.len() {
                        match sys::pipe_write(tx_h, &produced[written..]) {
                            Ok(0) => break,
                            Ok(n) => written += n,
                            Err(_) => break,
                        }
                    }
                    let _ = sys::handle_close(tx_h);
                    incoming_pipe = Some(rx_h);
                }
                Err(_) => {
                    emit("[shell] pipe_create failed\n");
                    return ExecOutcome::Normal;
                }
            }
        }
    }
    outcome
}

fn execute_stage(
    stage: &str,
    input: &str,
    history: &History,
    out: &mut BufWriter<'_>,
) -> ExecOutcome {
    let mut args = [""; MAX_ARGS];
    let argc = split_args(stage, &mut args);
    if argc == 0 {
        return ExecOutcome::Normal;
    }

    match args[0] {
        "help" | "?" => {
            let _ = writeln!(out, "ZirvShell v0.3 — Non-POSIX Terminal App (Native Zirvium Pipes)");
            let _ = writeln!(out, "System & Hardware:");
            let _ = writeln!(out, "  sys info                 Zirvium kernel, CPU, RAM (64 TiB arch), heap");
            let _ = writeln!(out, "  sys clock                CMOS RTC UTC wall-clock + monotonic ns");
            let _ = writeln!(out, "  sys tasks                List active Zirvium Tasks & handles");
            let _ = writeln!(out, "  sys drivers              List Generic & Hybrid kernel drivers");
            let _ = writeln!(out, "  sys reboot | shutdown    Hardware reboot or ACPI poweroff");
            let _ = writeln!(out, "  dev list                 List discovered PCI/PCIe hardware devices");
            let _ = writeln!(out, "  gpu info|modes|set       Display info, modes, res/Hz/brightness/transparent");
            let _ = writeln!(out, "ZirvNet TCP/IP Networking:");
            let _ = writeln!(out, "  net info|dhcp|release|set Interface, DHCP lease, static IP & protocol stats");
            let _ = writeln!(out, "  ping <ip|host> [count]   Real ICMP Echo ping (IPv4 TTL & microsecond RTT)");
            let _ = writeln!(out, "  dns <host|ptr|cache|flush> RFC 1035 DNS A/CNAME/PTR resolver & TTL cache");
            let _ = writeln!(out, "  arp [resolve <ip>|flush] RFC 826 ARP Neighbor Table & live Who-Has probe");
            let _ = writeln!(out, "  route                    CIDR IPv4 Longest-Prefix-Match Routing Table");
            let _ = writeln!(out, "  traceroute <ip|host>     Live incrementing-TTL ICMP route trace");
            let _ = writeln!(out, "  tcpping <ip|host> [port] Real RFC 793 TCP SYN/SYN-ACK port probe");
            let _ = writeln!(out, "  http <host> [path]       Real HTTP/1.1 GET over ZirvNet TCP socket");
            let _ = writeln!(out, "  audio [vol|mute|test]    Audio hardware status, volume, mute & test chime");
            let _ = writeln!(out, "  mouse info               Pointer driver status (VirtIO-Tablet / PS/2)");
            let _ = writeln!(out, "  disk list                List AHCI SATA / Live-Media RAM volumes");
            let _ = writeln!(out, "  disk read <idx> <lba>    Hex/ASCII dump of a 512B disk sector");
            let _ = writeln!(out, "Non-POSIX Object Store (store://):");
            let _ = writeln!(out, "  store list | read <k> | write <k> <v> | delete <k>");
            let _ = writeln!(out, "Capabilities, Pipes & Utilities:");
            let _ = writeln!(out, "  cap demo | pipe test <txt> | echo <txt> | history | clear");
            let _ = writeln!(out, "Pipeline Stages ('|' via Zirvium Pipe handles):");
            let _ = writeln!(out, "  filter <pat> | reject <pat> | count | head [n] | tail [n] | upper | lower | tee <k>");
        }
        "sys" => cmd_sys(&args[1..argc], out),
        "dev" => cmd_dev(&args[1..argc], out),
        "gpu" => cmd_gpu(&args[1..argc], out),
        "net" => cmd_net(&args[1..argc], out),
        "ping" => cmd_ping(&args[1..argc], out),
        "dns" | "nslookup" => cmd_dns(&args[1..argc], out),
        "arp" => cmd_arp(&args[1..argc], out),
        "route" => cmd_route(out),
        "traceroute" | "tracert" => cmd_traceroute(&args[1..argc], out),
        "tcpping" => cmd_tcpping(&args[1..argc], out),
        "http" | "curl" => cmd_http(&args[1..argc], out),
        "audio" => cmd_audio(&args[1..argc], out),
        "mouse" => cmd_mouse(out),
        "disk" => cmd_disk(&args[1..argc], out),
        "store" => cmd_store(&args[1..argc], stage, out),
        "cap" => cmd_cap(&args[1..argc], out),
        "pipe" => cmd_pipe(&args[1..argc], out),
        "echo" => {
            for (i, a) in args[1..argc].iter().enumerate() {
                if i > 0 {
                    let _ = write!(out, " ");
                }
                let _ = write!(out, "{}", a);
            }
            let _ = writeln!(out);
        }
        "clear" => return ExecOutcome::ClearScreen,
        "history" => {
            for i in 0..history.len() {
                let _ = writeln!(out, "  {:>2}  {}", i + 1, history.get(i));
            }
        }
        "filter" => {
            let pat = if argc > 1 { args[1] } else { "" };
            for line in input.lines() {
                if contains_ignore_ascii_case(line, pat) {
                    let _ = writeln!(out, "{}", line);
                }
            }
        }
        "reject" => {
            let pat = if argc > 1 { args[1] } else { "" };
            for line in input.lines() {
                if !contains_ignore_ascii_case(line, pat) {
                    let _ = writeln!(out, "{}", line);
                }
            }
        }
        "count" => {
            let lines = input.lines().count();
            let words = input.split_whitespace().count();
            let bytes = input.len();
            let _ = writeln!(out, "lines={}  words={}  bytes={}", lines, words, bytes);
        }
        "head" => {
            let n = if argc > 1 { parse_usize(args[1], 5) } else { 5 };
            for line in input.lines().take(n) {
                let _ = writeln!(out, "{}", line);
            }
        }
        "tail" => {
            let n = if argc > 1 { parse_usize(args[1], 5) } else { 5 };
            let total = input.lines().count();
            let skip = total.saturating_sub(n);
            for line in input.lines().skip(skip) {
                let _ = writeln!(out, "{}", line);
            }
        }
        "upper" => {
            for b in input.bytes() {
                let _ = write!(out, "{}", b.to_ascii_uppercase() as char);
            }
        }
        "lower" => {
            for b in input.bytes() {
                let _ = write!(out, "{}", b.to_ascii_lowercase() as char);
            }
        }
        "tee" => {
            if argc < 2 {
                let _ = writeln!(out, "usage: ... | tee <store_name>");
                return ExecOutcome::Normal;
            }
            let _ = sys::store_write(args[1], input.as_bytes());
            let _ = write!(out, "{}", input);
        }
        other => {
            let _ = writeln!(
                out,
                "zirvshell: unknown command '{}' (type 'help')",
                other
            );
        }
    }
    ExecOutcome::Normal
}

fn cmd_sys(args: &[&str], out: &mut BufWriter<'_>) {
    if args.is_empty() {
        let _ = writeln!(out, "usage: sys <info|clock|tasks|drivers|reboot|shutdown>");
        return;
    }
    match args[0] {
        "info" => match sys::sys_info() {
            Ok(info) => {
                let total_mib = info.total_ram_bytes / (1024 * 1024);
                let free_mib = info.free_ram_bytes / (1024 * 1024);
                let used_mib = total_mib.saturating_sub(free_mib);
                let arch_tib = info.arch_max_ram_bytes / (1024 * 1024 * 1024 * 1024);
                let uptime_ms = info.uptime_ns / 1_000_000;
                let _ = writeln!(out, "OS         : {} (ZirvUI Desktop + Non-POSIX Core)", cstr_trim(&info.os_name));
                let _ = writeln!(
                    out,
                    "Kernel     : {} {} (Hybrid x86_64, pure Rust)",
                    cstr_trim(&info.kernel_name),
                    cstr_trim(&info.kernel_version)
                );
                let _ = writeln!(
                    out,
                    "CPU        : {} ({}) | {}/{} core(s) online",
                    cstr_trim(&info.cpu_brand),
                    cstr_trim(&info.cpu_vendor),
                    info.cpus_online,
                    info.cpus_detected
                );
                let _ = writeln!(
                    out,
                    "Memory     : {} MiB used / {} MiB total ({} MiB free, max phys {:#x})",
                    used_mib, total_mib, free_mib, info.max_phys_addr
                );
                let _ = writeln!(
                    out,
                    "RAM Limit  : {} TiB architectural ({}-bit phys / 64 TiB 4-level HHDM, uncapped)",
                    arch_tib.max(1),
                    info.phys_addr_bits
                );
                let _ = writeln!(
                    out,
                    "KernelHeap : {} KiB used / {} MiB mapped (dynamic on-demand growth)",
                    info.heap_used_bytes / 1024,
                    info.heap_total_bytes / (1024 * 1024)
                );
                let _ = writeln!(out, "Display    : {}x{}x32bpp GOP Framebuffer", info.fb_width, info.fb_height);
                let _ = writeln!(
                    out,
                    "Runtime    : {} ms uptime @ {} Hz | tasks={} threads={}",
                    uptime_ms, info.tick_hz, info.active_tasks, info.active_threads
                );
                let _ = writeln!(
                    out,
                    "Hardware   : {} drivers | {} PCI devs | {} disk(s) [{}]",
                    info.driver_count,
                    info.device_count,
                    info.disk_count,
                    if info.live_media_mode != 0 { "Live Media RAM" } else { "HW Storage + Live RAM" }
                );
            }
            Err(e) => {
                let _ = writeln!(out, "sys info error: {:?}", e);
            }
        },
        "clock" => {
            let ns = sys::clock_monotonic();
            if let Ok(t) = sys::rtc_read() {
                let _ = writeln!(
                    out,
                    "RTC UTC    : {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
                    t.year, t.month, t.day, t.hour, t.minute, t.second
                );
            }
            let _ = writeln!(out, "Monotonic  : {} ms ({} ns)", ns / 1_000_000, ns);
        }
        "tasks" => {
            let mut buf = [TaskRecord::default(); 32];
            if let Ok(n) = sys::list_tasks(&mut buf) {
                let _ = writeln!(out, "ID   NAME                 THREADS  HANDLES  STATE");
                let _ = writeln!(out, "---  -------------------  -------  -------  --------");
                for r in &buf[..n] {
                    let _ = writeln!(
                        out,
                        "{:<3}  {:<19}  {:<7}  {:<7}  {}",
                        r.task_id,
                        cstr_trim(&r.name),
                        r.thread_count,
                        r.handle_count,
                        cstr_trim(&r.state)
                    );
                }
            }
        }
        "drivers" => {
            let mut buf = [DriverRecord::default(); 32];
            if let Ok(n) = sys::list_drivers(&mut buf) {
                let _ = writeln!(out, "DRIVER              CATEGORY     DOMAIN     STATUS");
                let _ = writeln!(out, "------------------  -----------  ---------  ------");
                for d in &buf[..n] {
                    let _ = writeln!(
                        out,
                        "{:<18}  {:<11}  {:<9}  {}",
                        cstr_trim(&d.name),
                        cstr_trim(&d.category),
                        cstr_trim(&d.domain),
                        if d.active != 0 { "Active" } else { "Idle" }
                    );
                }
            }
        }
        "reboot" => sys::power_control(PowerAction::Reboot),
        "shutdown" | "poweroff" => sys::power_control(PowerAction::Shutdown),
        other => {
            let _ = writeln!(out, "sys: unknown subcommand '{}'", other);
        }
    }
}

fn cmd_dev(args: &[&str], out: &mut BufWriter<'_>) {
    if args.is_empty() || args[0] != "list" {
        let _ = writeln!(out, "usage: dev list");
        return;
    }
    let mut buf = [DeviceRecord::default(); 48];
    if let Ok(n) = sys::list_devices(&mut buf) {
        let _ = writeln!(out, "BDF      VID:DID   VENDOR      CLASS                DRIVER         IRQ  BAR0");
        let _ = writeln!(out, "-------  --------  ----------  -------------------  -------------  ---  ---------");
        for d in &buf[..n] {
            let _ = writeln!(
                out,
                "{:02x}:{:02x}.{:<1x}  {:04x}:{:04x} {:<10}  {:<19}  {:<13}  {:>3}  {:#x}",
                d.bus,
                d.slot,
                d.func,
                d.vendor_id,
                d.device_id,
                cstr_trim(&d.vendor_name),
                cstr_trim(&d.class_name),
                cstr_trim(&d.driver_name),
                d.irq,
                d.bar0
            );
        }
    }
}

fn cmd_gpu(args: &[&str], out: &mut BufWriter<'_>) {
    let sub = if args.is_empty() { "info" } else { args[0] };
    match sub {
        "info" => {
            if let Ok(g) = sys::gpu_info() {
                let _ = writeln!(out, "GPU Adapter : {}", cstr_trim(&g.adapter_name));
                let _ = writeln!(
                    out,
                    "PCI ID      : {:04x}:{:04x}  Driver: {}",
                    g.vendor_id,
                    g.device_id,
                    cstr_trim(&g.driver_name)
                );
                let _ = writeln!(
                    out,
                    "Active Mode : {}x{}x{}bpp @ {} Hz (stride {}, {} modes available)",
                    g.width, g.height, g.bpp, g.refresh_hz, g.stride, g.mode_count
                );
                let _ = writeln!(
                    out,
                    "Controls    : Modeset={} | VSync={} | Brightness={}% | Backbuffer={}",
                    if g.modeset_supported != 0 { "Live" } else { "Fixed-GOP" },
                    if g.vsync_enabled != 0 { "On" } else { "Off" },
                    g.brightness_pct,
                    if g.double_buffered != 0 { "Enabled" } else { "Direct" }
                );
                let _ = writeln!(
                    out,
                    "Theme       : Transparent={} ({})",
                    if g.transparency_enabled != 0 { "On" } else { "Off" },
                    if g.transparency_supported != 0 {
                        "HW Supported - ZirvFlux Ready"
                    } else {
                        "HW Unsupported - Opaque Fallback"
                    }
                );
                let _ = writeln!(
                    out,
                    "VRAM        : {:#x} ({} MiB)",
                    g.vram_phys,
                    g.vram_size / (1024 * 1024)
                );
            }
        }
        "modes" => {
            let mut buf = [DisplayMode::default(); 16];
            if let Ok(n) = sys::display_list_modes(&mut buf) {
                let _ = writeln!(out, "IDX  RESOLUTION    DEPTH   DEFAULT HZ");
                let _ = writeln!(out, "---  ------------  ------  ----------");
                for (i, m) in buf[..n].iter().enumerate() {
                    let _ = writeln!(
                        out,
                        "{:<3}  {:>4} x {:<4}   {}bpp   {} Hz",
                        i, m.width, m.height, m.bpp, m.refresh_hz
                    );
                }
            }
        }
        "set" => {
            if args.len() < 3 {
                let _ = writeln!(out, "usage: gpu set <width> <height> [refresh_hz]");
                return;
            }
            let w = parse_usize(args[1], 0) as u32;
            let h = parse_usize(args[2], 0) as u32;
            let hz = if args.len() > 3 { parse_usize(args[3], 60) as u32 } else { 0 };
            match sys::display_set_mode(w, h, hz, 0, 0) {
                Ok(()) => {
                    if let Ok(g) = sys::gpu_info() {
                        let _ = writeln!(
                            out,
                            "[gpu] Switched live to {}x{}x{}bpp @ {} Hz",
                            g.width, g.height, g.bpp, g.refresh_hz
                        );
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "gpu set error: {:?}", e);
                }
            }
        }
        "brightness" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: gpu brightness <20..100>");
                return;
            }
            let pct = parse_usize(args[1], 100) as u32;
            match sys::display_set_mode(0, 0, 0, 0, pct) {
                Ok(()) => {
                    let _ = writeln!(out, "[gpu] Brightness set to {}%", pct.clamp(20, 100));
                }
                Err(e) => {
                    let _ = writeln!(out, "gpu brightness error: {:?}", e);
                }
            }
        }
        "vsync" => {
            let flag = match args.get(1).copied() {
                Some("on") | Some("1") => 2,
                Some("off") | Some("0") => 1,
                _ => {
                    let _ = writeln!(out, "usage: gpu vsync <on|off>");
                    return;
                }
            };
            match sys::display_set_mode(0, 0, 0, flag, 0) {
                Ok(()) => {
                    let _ = writeln!(out, "[gpu] VSync {}", if flag == 2 { "enabled" } else { "disabled" });
                }
                Err(e) => {
                    let _ = writeln!(out, "gpu vsync error: {:?}", e);
                }
            }
        }
        "transparent" => {
            let flag = match args.get(1).copied() {
                Some("on") | Some("1") => 2u32 << 8,
                Some("off") | Some("0") => 1u32 << 8,
                _ => {
                    let _ = writeln!(out, "usage: gpu transparent <on|off>");
                    return;
                }
            };
            match sys::display_set_mode(0, 0, 0, flag, 0) {
                Ok(()) => {
                    if let Ok(g) = sys::gpu_info() {
                        let _ = writeln!(
                            out,
                            "[gpu] Transparent Theme: {} (HW supported={})",
                            if g.transparency_enabled != 0 { "Enabled" } else { "Disabled" },
                            g.transparency_supported != 0
                        );
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "gpu transparent error: {:?}", e);
                }
            }
        }
        _ => {
            let _ = writeln!(out, "usage: gpu <info | modes | set <w> <h> [hz] | brightness <20..100> | vsync <on|off> | transparent <on|off>>");
        }
    }
}

fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut idx = 0usize;
    for part in s.split('.') {
        if idx >= 4 || part.is_empty() {
            return None;
        }
        let v = parse_usize(part, 999);
        if v > 255 {
            return None;
        }
        out[idx] = v as u8;
        idx += 1;
    }
    if idx == 4 { Some(out) } else { None }
}

fn resolve_host_or_ip(arg: &str, out: &mut BufWriter<'_>) -> Option<[u8; 4]> {
    if let Some(ip) = parse_ipv4(arg) {
        return Some(ip);
    }
    match sys::net_dns_resolve_ex(arg) {
        Ok(res) if res.ip_count > 0 => {
            let ip = res.ips[0];
            let src = if res.from_cache != 0 { "cache" } else { "dns" };
            let _ = writeln!(
                out,
                "Resolved {} -> {}.{}.{}.{} ({}, ttl={}s, {}.{:02} ms)",
                arg,
                ip[0],
                ip[1],
                ip[2],
                ip[3],
                src,
                res.ttl_secs,
                res.rtt_us / 1000,
                (res.rtt_us % 1000) / 10,
            );
            Some(ip)
        }
        Ok(_) => {
            let _ = writeln!(out, "Could not resolve '{}': no A records", arg);
            None
        }
        Err(e) => {
            let _ = writeln!(out, "Could not resolve '{}': {:?}", arg, e);
            None
        }
    }
}

fn cmd_ping(args: &[&str], out: &mut BufWriter<'_>) {
    let target_ip = if let Some(&arg) = args.first() {
        let Some(ip) = resolve_host_or_ip(arg, out) else {
            return;
        };
        ip
    } else if let Ok(n) = sys::net_info() {
        if n.gateway != [0; 4] { n.gateway } else { [10, 0, 2, 2] }
    } else {
        [10, 0, 2, 2]
    };

    let count = args
        .get(1)
        .map(|s| parse_usize(s, 4).clamp(1, 10))
        .unwrap_or(4);

    let _ = writeln!(
        out,
        "ZirvNet PING {}.{}.{}.{} (40 bytes ICMP Echo):",
        target_ip[0], target_ip[1], target_ip[2], target_ip[3]
    );

    let mut received = 0usize;
    let mut sum_us = 0u64;
    let mut min_us = u32::MAX;
    let mut max_us = 0u32;

    for idx in 1..=count {
        match sys::net_ping_ex(target_ip, 1500, 64) {
            Ok(r) if r.ok != 0 => {
                received += 1;
                sum_us += r.rtt_us as u64;
                if r.rtt_us < min_us { min_us = r.rtt_us; }
                if r.rtt_us > max_us { max_us = r.rtt_us; }
                let _ = writeln!(
                    out,
                    "  {} bytes from {}.{}.{}.{}: icmp_seq={} ttl={} time={}.{:02} ms",
                    r.bytes,
                    r.reply_ip[0],
                    r.reply_ip[1],
                    r.reply_ip[2],
                    r.reply_ip[3],
                    idx,
                    r.ttl,
                    r.rtt_us / 1000,
                    (r.rtt_us % 1000) / 10,
                );
            }
            Ok(r) if r.icmp_type == 3 => {
                let _ = writeln!(
                    out,
                    "  From {}.{}.{}.{}: Destination Unreachable (code={})",
                    r.reply_ip[0], r.reply_ip[1], r.reply_ip[2], r.reply_ip[3], r.icmp_code
                );
            }
            Ok(r) if r.icmp_type == 11 => {
                let _ = writeln!(
                    out,
                    "  From {}.{}.{}.{}: Time to Live Exceeded (code={})",
                    r.reply_ip[0], r.reply_ip[1], r.reply_ip[2], r.reply_ip[3], r.icmp_code
                );
            }
            Ok(_) => {
                let _ = writeln!(out, "  Request icmp_seq={} timed out", idx);
            }
            Err(e) => {
                let _ = writeln!(out, "  Ping error (icmp_seq={}): {:?}", idx, e);
                break;
            }
        }
    }

    let lost = count.saturating_sub(received);
    let loss_pct = (lost * 100) / count.max(1);
    let _ = writeln!(
        out,
        "--- {}.{}.{}.{} statistics: {} tx, {} rx, {}% loss ---",
        target_ip[0], target_ip[1], target_ip[2], target_ip[3], count, received, loss_pct
    );
    if received > 0 {
        let avg_us = (sum_us / (received as u64)) as u32;
        let _ = writeln!(
            out,
            "rtt min/avg/max = {}.{:02}/{}.{:02}/{}.{:02} ms",
            min_us / 1000, (min_us % 1000) / 10,
            avg_us / 1000, (avg_us % 1000) / 10,
            max_us / 1000, (max_us % 1000) / 10,
        );
    }
}

fn cmd_dns(args: &[&str], out: &mut BufWriter<'_>) {
    let sub = args.first().copied().unwrap_or("example.com");
    match sub {
        "cache" => {
            let mut recs = [zirvos_abi::DnsCacheRecord::default(); 32];
            match sys::net_dns_cache_list(&mut recs) {
                Ok(n) if n == 0 => {
                    let _ = writeln!(out, "ZirvNet DNS cache is empty.");
                }
                Ok(n) => {
                    let _ = writeln!(out, "ZirvNet DNS Cache ({} entries):", n);
                    for r in &recs[..n] {
                        let _ = writeln!(
                            out,
                            "  {:<32} -> {:>3}.{}.{}.{}  (TTL {}s)",
                            cstr_trim(&r.host),
                            r.ip[0], r.ip[1], r.ip[2], r.ip[3],
                            r.ttl_remaining
                        );
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "dns cache error: {:?}", e);
                }
            }
        }
        "flush" => {
            let _ = sys::net_dns_cache_flush();
            let _ = writeln!(out, "[zirvnet] DNS cache flushed.");
        }
        "ptr" => {
            let Some(ip_str) = args.get(1) else {
                let _ = writeln!(out, "usage: dns ptr <ipv4>");
                return;
            };
            let Some(ip) = parse_ipv4(ip_str) else {
                let _ = writeln!(out, "Invalid IPv4 address: {}", ip_str);
                return;
            };
            let mut buf = [0u8; 128];
            match sys::net_dns_reverse(ip, &mut buf) {
                Ok(n) => {
                    let name = core::str::from_utf8(&buf[..n]).unwrap_or("?");
                    let _ = writeln!(
                        out,
                        "PTR {}.{}.{}.{} -> {}",
                        ip[0], ip[1], ip[2], ip[3], name
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "PTR lookup failed: {:?}", e);
                }
            }
        }
        host => match sys::net_dns_resolve_ex(host) {
            Ok(res) => {
                let _ = writeln!(
                    out,
                    "ZirvNet DNS Lookup: {} (server {}.{}.{}.{}, {}, {}.{:02} ms)",
                    host,
                    res.server_ip[0], res.server_ip[1], res.server_ip[2], res.server_ip[3],
                    if res.from_cache != 0 { "CACHE HIT" } else { "LIVE" },
                    res.rtt_us / 1000,
                    (res.rtt_us % 1000) / 10,
                );
                let cname = cstr_trim(&res.cname);
                if !cname.is_empty() {
                    let _ = writeln!(out, "  CNAME : {}", cname);
                }
                for i in 0..(res.ip_count as usize).min(4) {
                    let ip = res.ips[i];
                    let _ = writeln!(
                        out,
                        "  A     : {}.{}.{}.{}  (TTL {}s)",
                        ip[0], ip[1], ip[2], ip[3], res.ttl_secs
                    );
                }
            }
            Err(e) => {
                let _ = writeln!(out, "DNS lookup '{}' failed: {:?}", host, e);
            }
        },
    }
}

fn cmd_arp(args: &[&str], out: &mut BufWriter<'_>) {
    match args.first().copied() {
        Some("flush") => {
            let _ = sys::net_arp_flush();
            let _ = writeln!(out, "[zirvnet] ARP neighbor cache flushed.");
        }
        Some("resolve") => {
            let Some(ip_str) = args.get(1) else {
                let _ = writeln!(out, "usage: arp resolve <ipv4>");
                return;
            };
            let Some(ip) = parse_ipv4(ip_str) else {
                let _ = writeln!(out, "Invalid IPv4 address: {}", ip_str);
                return;
            };
            match sys::net_arp_resolve(ip) {
                Ok(mac) => {
                    let _ = writeln!(
                        out,
                        "ARP {}.{}.{}.{} is at {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        ip[0], ip[1], ip[2], ip[3],
                        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "ARP resolve failed: {:?}", e);
                }
            }
        }
        _ => {
            let mut recs = [zirvos_abi::ArpEntryRecord::default(); 32];
            match sys::net_arp_list(&mut recs) {
                Ok(n) if n == 0 => {
                    let _ = writeln!(out, "ZirvNet ARP table is empty.");
                }
                Ok(n) => {
                    let _ = writeln!(out, "ZirvNet ARP Neighbor Table ({} entries):", n);
                    let _ = writeln!(out, "  IPv4 Address     MAC Address        State       Age");
                    for r in &recs[..n] {
                        let st = match r.state {
                            1 => "REACHABLE",
                            2 => "STALE",
                            3 => "STATIC",
                            _ => "UNKNOWN",
                        };
                        let mut ipb = [0u8; 20];
                        let mut iw = BufWriter::new(&mut ipb);
                        let _ = write!(iw, "{}.{}.{}.{}", r.ip[0], r.ip[1], r.ip[2], r.ip[3]);
                        let ips = core::str::from_utf8(iw.as_bytes()).unwrap_or("?");
                        let _ = writeln!(
                            out,
                            "  {:<15}  {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}  {:<10}  {}s",
                            ips,
                            r.mac[0], r.mac[1], r.mac[2], r.mac[3], r.mac[4], r.mac[5],
                            st,
                            r.age_secs
                        );
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "arp list error: {:?}", e);
                }
            }
        }
    }
}

fn cmd_route(out: &mut BufWriter<'_>) {
    let mut recs = [zirvos_abi::RouteRecord::default(); 16];
    match sys::net_route_list(&mut recs) {
        Ok(n) => {
            let _ = writeln!(out, "ZirvNet IPv4 Routing Table ({} routes):", n);
            let _ = writeln!(out, "  Destination      Netmask          Gateway          Flags  Metric  Iface");
            for r in &recs[..n] {
                let mut db = [0u8; 20];
                let mut dw = BufWriter::new(&mut db);
                let _ = write!(dw, "{}.{}.{}.{}", r.dest[0], r.dest[1], r.dest[2], r.dest[3]);
                let mut mb = [0u8; 20];
                let mut mw = BufWriter::new(&mut mb);
                let _ = write!(mw, "{}.{}.{}.{}", r.mask[0], r.mask[1], r.mask[2], r.mask[3]);
                let mut gb = [0u8; 20];
                let mut gw = BufWriter::new(&mut gb);
                if r.gateway == [0; 4] {
                    let _ = write!(gw, "On-link");
                } else {
                    let _ = write!(gw, "{}.{}.{}.{}", r.gateway[0], r.gateway[1], r.gateway[2], r.gateway[3]);
                }
                let f_u = if (r.flags & 1) != 0 { "U" } else { "" };
                let f_g = if (r.flags & 2) != 0 { "G" } else { "" };
                let f_l = if (r.flags & 4) != 0 { "L" } else { "" };
                let _ = writeln!(
                    out,
                    "  {:<15}  {:<15}  {:<15}  {}{}{:<3}  {:>6}  {}",
                    core::str::from_utf8(dw.as_bytes()).unwrap_or("?"),
                    core::str::from_utf8(mw.as_bytes()).unwrap_or("?"),
                    core::str::from_utf8(gw.as_bytes()).unwrap_or("?"),
                    f_u, f_g, f_l,
                    r.metric,
                    cstr_trim(&r.iface),
                );
            }
        }
        Err(e) => {
            let _ = writeln!(out, "route error: {:?}", e);
        }
    }
}

fn cmd_traceroute(args: &[&str], out: &mut BufWriter<'_>) {
    let Some(&target) = args.first() else {
        let _ = writeln!(out, "usage: traceroute <ip|host> [max_hops]");
        return;
    };
    let Some(ip) = resolve_host_or_ip(target, out) else {
        return;
    };
    let max_hops = args
        .get(1)
        .map(|s| parse_usize(s, 12).clamp(1, 24))
        .unwrap_or(12) as u8;

    let _ = writeln!(
        out,
        "ZirvNet traceroute to {} ({}.{}.{}.{}), {} hops max:",
        target, ip[0], ip[1], ip[2], ip[3], max_hops
    );

    for ttl in 1..=max_hops {
        match sys::net_ping_ex(ip, 1200, ttl) {
            Ok(r) if r.ok != 0 => {
                let _ = writeln!(
                    out,
                    "  {:>2}  {}.{}.{}.{}  {}.{:02} ms  [REACHED]",
                    ttl,
                    r.reply_ip[0], r.reply_ip[1], r.reply_ip[2], r.reply_ip[3],
                    r.rtt_us / 1000,
                    (r.rtt_us % 1000) / 10,
                );
                break;
            }
            Ok(r) if r.icmp_type == 11 => {
                let _ = writeln!(
                    out,
                    "  {:>2}  {}.{}.{}.{}  {}.{:02} ms",
                    ttl,
                    r.reply_ip[0], r.reply_ip[1], r.reply_ip[2], r.reply_ip[3],
                    r.rtt_us / 1000,
                    (r.rtt_us % 1000) / 10,
                );
            }
            Ok(r) if r.icmp_type == 3 => {
                let _ = writeln!(
                    out,
                    "  {:>2}  {}.{}.{}.{}  !Unreachable (code={})",
                    ttl,
                    r.reply_ip[0], r.reply_ip[1], r.reply_ip[2], r.reply_ip[3],
                    r.icmp_code
                );
                break;
            }
            Ok(_) => {
                let _ = writeln!(out, "  {:>2}  *  (request timed out)", ttl);
            }
            Err(e) => {
                let _ = writeln!(out, "  {:>2}  error: {:?}", ttl, e);
                break;
            }
        }
    }
}

fn cmd_tcpping(args: &[&str], out: &mut BufWriter<'_>) {
    let Some(&target) = args.first() else {
        let _ = writeln!(out, "usage: tcpping <ip|host> [port]");
        return;
    };
    let Some(ip) = resolve_host_or_ip(target, out) else {
        return;
    };
    let port = args
        .get(1)
        .map(|s| parse_usize(s, 80).clamp(1, 65535) as u16)
        .unwrap_or(80);

    let _ = writeln!(
        out,
        "ZirvNet TCP SYN probe -> {}.{}.{}.{}:{}",
        ip[0], ip[1], ip[2], ip[3], port
    );
    match sys::net_tcp_probe(ip, port, 2500) {
        Ok(r) if r.connected != 0 => {
            let _ = writeln!(
                out,
                "  TCP OPEN  {}.{}.{}.{}:{}  SYN-ACK in {}.{:02} ms",
                r.ip[0], r.ip[1], r.ip[2], r.ip[3],
                r.port,
                r.rtt_us / 1000,
                (r.rtt_us % 1000) / 10,
            );
        }
        Ok(r) if r.rst != 0 => {
            let _ = writeln!(
                out,
                "  TCP CLOSED (RST)  {}.{}.{}.{}:{}  host alive ({}.{:02} ms)",
                r.ip[0], r.ip[1], r.ip[2], r.ip[3],
                r.port,
                r.rtt_us / 1000,
                (r.rtt_us % 1000) / 10,
            );
        }
        Ok(_) => {
            let _ = writeln!(out, "  TCP TIMEOUT (filtered or unreachable)");
        }
        Err(e) => {
            let _ = writeln!(out, "  tcpping error: {:?}", e);
        }
    }
}

fn cmd_http(args: &[&str], out: &mut BufWriter<'_>) {
    let host = args.first().copied().unwrap_or("example.com");
    let path = args.get(1).copied().unwrap_or("/");
    let port = args
        .get(2)
        .map(|s| parse_usize(s, 80).clamp(1, 65535) as u16)
        .unwrap_or(80);

    let Some(ip) = resolve_host_or_ip(host, out) else {
        return;
    };
    let mut resp = [0u8; 2048];
    match sys::net_http_get(ip, port, host, path, 4000, &mut resp) {
        Ok(n) => {
            let _ = writeln!(
                out,
                "HTTP GET http://{}:{}{} ({} bytes received):",
                host, port, path, n
            );
            let txt = core::str::from_utf8(&resp[..n]).unwrap_or("<binary>");
            for (i, line) in txt.lines().take(12).enumerate() {
                let _ = i;
                let clean = line.trim_end_matches('\r');
                let _ = writeln!(out, "  {}", clean);
            }
        }
        Err(e) => {
            let _ = writeln!(out, "http get failed: {:?}", e);
        }
    }
}

fn cmd_net(args: &[&str], out: &mut BufWriter<'_>) {
    let sub = if args.is_empty() { "info" } else { args[0] };
    match sub {
        "info" => match sys::net_info() {
            Ok(n) => {
                if n.present == 0 {
                    let _ = writeln!(out, "ZirvNet     : No network adapter detected");
                    return;
                }
                let _ = writeln!(
                    out,
                    "Stack / NIC : {}  |  {} ({})",
                    cstr_trim(&n.stack_name),
                    cstr_trim(&n.adapter_name),
                    cstr_trim(&n.driver_name)
                );
                let _ = writeln!(
                    out,
                    "Link / MAC  : {} ({} Mbps, MTU {})  {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                    if n.link_up != 0 { "UP" } else { "DOWN" },
                    n.speed_mbps,
                    n.mtu,
                    n.mac[0], n.mac[1], n.mac[2], n.mac[3], n.mac[4], n.mac[5]
                );
                let mode = if n.dhcp_ok != 0 {
                    "DHCP"
                } else if n.static_cfg != 0 {
                    "STATIC"
                } else {
                    "UNASSIGNED"
                };
                let _ = writeln!(
                    out,
                    "IPv4 / Mask : {}.{}.{}.{}  /  {}.{}.{}.{}  [{}]",
                    n.ip[0], n.ip[1], n.ip[2], n.ip[3],
                    n.mask[0], n.mask[1], n.mask[2], n.mask[3],
                    mode
                );
                let _ = writeln!(
                    out,
                    "Gateway/DNS : GW {}.{}.{}.{}  DNS1 {}.{}.{}.{}  DNS2 {}.{}.{}.{}",
                    n.gateway[0], n.gateway[1], n.gateway[2], n.gateway[3],
                    n.dns[0], n.dns[1], n.dns[2], n.dns[3],
                    n.dns_secondary[0], n.dns_secondary[1], n.dns_secondary[2], n.dns_secondary[3]
                );
                if n.dhcp_ok != 0 {
                    let _ = writeln!(
                        out,
                        "DHCP Lease  : Server {}.{}.{}.{}  ({}s / {}s remaining)",
                        n.dhcp_server[0], n.dhcp_server[1], n.dhcp_server[2], n.dhcp_server[3],
                        n.lease_remaining_secs,
                        n.lease_secs
                    );
                }
                let _ = writeln!(
                    out,
                    "Tables      : ARP={}  DNS-Cache={}  Routes={}",
                    n.arp_entries, n.dns_cache_entries, n.route_count
                );
                let _ = writeln!(
                    out,
                    "Traffic     : RX {} pkts ({} B, {} err) | TX {} pkts ({} B, {} err)",
                    n.rx_packets, n.rx_bytes, n.rx_errors,
                    n.tx_packets, n.tx_bytes, n.tx_errors
                );
                let _ = writeln!(
                    out,
                    "Protocols   : ICMP {}/{} (rx/tx)  UDP {} tx  TCP {} tx",
                    n.icmp_rx, n.icmp_tx, n.udp_tx, n.tcp_tx
                );
            }
            Err(e) => {
                let _ = writeln!(out, "net info error: {:?}", e);
            }
        },
        "dhcp" => match sys::net_dhcp_renew() {
            Ok(()) => {
                if let Ok(n) = sys::net_info() {
                    let _ = writeln!(
                        out,
                        "[zirvnet] DHCP bound: {}.{}.{}.{} mask {}.{}.{}.{} gw {}.{}.{}.{} dns {}.{}.{}.{} (lease {}s)",
                        n.ip[0], n.ip[1], n.ip[2], n.ip[3],
                        n.mask[0], n.mask[1], n.mask[2], n.mask[3],
                        n.gateway[0], n.gateway[1], n.gateway[2], n.gateway[3],
                        n.dns[0], n.dns[1], n.dns[2], n.dns[3],
                        n.lease_secs
                    );
                }
            }
            Err(e) => {
                let _ = writeln!(out, "[zirvnet] DHCP failed: {:?}", e);
            }
        },
        "release" => match sys::net_dhcp_release() {
            Ok(()) => {
                let _ = writeln!(out, "[zirvnet] DHCP lease released (interface unbound).");
            }
            Err(e) => {
                let _ = writeln!(out, "[zirvnet] DHCP release error: {:?}", e);
            }
        },
        "set" => {
            if args.len() < 4 {
                let _ = writeln!(out, "usage: net set <ip> <mask> <gw> [dns]");
                return;
            }
            let (Some(ip), Some(mask), Some(gw)) = (
                parse_ipv4(args[1]),
                parse_ipv4(args[2]),
                parse_ipv4(args[3]),
            ) else {
                let _ = writeln!(out, "Invalid IPv4 argument(s).");
                return;
            };
            let dns = args.get(4).and_then(|s| parse_ipv4(s)).unwrap_or([1, 1, 1, 1]);
            let cfg = zirvos_abi::StaticNetConfig {
                ip,
                mask,
                gateway: gw,
                dns,
                dns_secondary: [8, 8, 8, 8],
            };
            match sys::net_set_static(&cfg) {
                Ok(()) => {
                    let _ = writeln!(
                        out,
                        "[zirvnet] Static IPv4 configured: {}.{}.{}.{} / {}.{}.{}.{} gw {}.{}.{}.{}",
                        ip[0], ip[1], ip[2], ip[3],
                        mask[0], mask[1], mask[2], mask[3],
                        gw[0], gw[1], gw[2], gw[3]
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvnet] Static config failed: {:?}", e);
                }
            }
        }
        "ping" => cmd_ping(&args[1..], out),
        "dns" => cmd_dns(&args[1..], out),
        "arp" => cmd_arp(&args[1..], out),
        "route" => cmd_route(out),
        "trace" | "traceroute" => cmd_traceroute(&args[1..], out),
        "tcp" | "tcpping" => cmd_tcpping(&args[1..], out),
        "http" => cmd_http(&args[1..], out),
        _ => {
            let _ = writeln!(
                out,
                "usage: net <info|dhcp|release|set|ping|dns|arp|route|trace|tcp|http>"
            );
        }
    }
}

fn cmd_mouse(out: &mut BufWriter<'_>) {
    if let Ok(m) = sys::input_read_mouse() {
        let _ = writeln!(
            out,
            "Pointer Mode : {}",
            if m.is_absolute != 0 {
                "VirtIO-Tablet (Seamless Ungrabbed Absolute)"
            } else {
                "PS/2 Mouse (Relative)"
            }
        );
        let _ = writeln!(
            out,
            "Coordinates  : ({}, {})  Buttons={:#x}  ScrollWheel={}",
            m.x,
            m.y,
            m.buttons,
            if m.has_wheel != 0 { "Active" } else { "None" }
        );
    }
}

fn cmd_disk(args: &[&str], out: &mut BufWriter<'_>) {
    if args.is_empty() || args[0] == "list" {
        let mut buf = [DiskRecord::default(); 16];
        if let Ok(n) = sys::list_disks(&mut buf) {
            let _ = writeln!(out, "IDX  NAME     DRIVER       MODE      CAPACITY   SECTORS    MODEL");
            let _ = writeln!(out, "---  -------  -----------  --------  ---------  ---------  --------------------------");
            for d in &buf[..n] {
                let mib = d.capacity_bytes / (1024 * 1024);
                let mode = if d.is_live_media != 0 {
                    "Live-RAM"
                } else if d.read_only != 0 {
                    "HW-RO"
                } else {
                    "HW-RW"
                };
                let _ = writeln!(
                    out,
                    "{:<3}  {:<7}  {:<11}  {:<8}  {:>5} MiB  {:>9}  {}",
                    d.index,
                    cstr_trim(&d.name),
                    cstr_trim(&d.driver),
                    mode,
                    mib,
                    d.sector_count,
                    cstr_trim(&d.model)
                );
            }
        }
        return;
    }
    if args[0] == "read" {
        let idx = if args.len() > 1 { parse_usize(args[1], 0) as u64 } else { 0 };
        let lba = if args.len() > 2 { parse_usize(args[2], 0) as u64 } else { 0 };
        let mut sec = [0u8; 512];
        match sys::disk_read_sector(idx, lba, &mut sec) {
            Ok(n) => {
                let _ = writeln!(out, "Disk {} LBA {} (first 128 of {}B):", idx, lba, n);
                for row in 0..8 {
                    let off = row * 16;
                    let _ = write!(out, "{:04x}: ", off);
                    for i in 0..16 {
                        let _ = write!(out, "{:02x} ", sec[off + i]);
                    }
                    let _ = write!(out, "|");
                    for i in 0..16 {
                        let b = sec[off + i];
                        let ch = if (0x20..=0x7E).contains(&b) { b as char } else { '.' };
                        let _ = write!(out, "{}", ch);
                    }
                    let _ = writeln!(out, "|");
                }
            }
            Err(e) => {
                let _ = writeln!(out, "disk read error: {:?}", e);
            }
        }
        return;
    }
    let _ = writeln!(out, "usage: disk <list | read <idx> <lba>>");
}

fn cmd_store(args: &[&str], raw_stage: &str, out: &mut BufWriter<'_>) {
    if args.is_empty() {
        let _ = writeln!(out, "usage: store <list|read|write|delete>");
        return;
    }
    match args[0] {
        "list" => {
            let mut buf = [StoreEntryInfo::default(); 32];
            if let Ok(n) = sys::store_list(&mut buf) {
                let _ = writeln!(out, "OBJECT                        KIND       BYTES");
                let _ = writeln!(out, "----------------------------  ---------  -----");
                for e in &buf[..n] {
                    let _ = writeln!(
                        out,
                        "{:<28}  {:<9}  {}",
                        cstr_trim(&e.name),
                        cstr_trim(&e.kind),
                        e.size_bytes
                    );
                }
            }
        }
        "read" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: store read <name>");
                return;
            }
            let tmp = unsafe { &mut *core::ptr::addr_of_mut!(STORE_TMP_BUF) };
            match sys::store_read(args[1], tmp) {
                Ok(n) => {
                    if let Ok(s) = core::str::from_utf8(&tmp[..n]) {
                        let _ = write!(out, "{}", s);
                        if !s.ends_with('\n') {
                            let _ = writeln!(out);
                        }
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "store read '{}': {:?}", args[1], e);
                }
            }
        }
        "write" => {
            if args.len() < 3 {
                let _ = writeln!(out, "usage: store write <name> <text...>");
                return;
            }
            let name = args[1];
            let payload = if let Some(pos) = raw_stage.find(name) {
                raw_stage[pos + name.len()..].trim_start()
            } else {
                args[2]
            };
            match sys::store_write(name, payload.as_bytes()) {
                Ok(n) => {
                    let _ = writeln!(out, "wrote {} bytes -> store://{}", n, name);
                }
                Err(e) => {
                    let _ = writeln!(out, "store write error: {:?}", e);
                }
            }
        }
        "delete" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: store delete <name>");
                return;
            }
            match sys::store_delete(args[1]) {
                Ok(()) => {
                    let _ = writeln!(out, "deleted store://{}", args[1]);
                }
                Err(e) => {
                    let _ = writeln!(out, "store delete error: {:?}", e);
                }
            }
        }
        other => {
            let _ = writeln!(out, "store: unknown subcommand '{}'", other);
        }
    }
}

fn cmd_audio(args: &[&str], out: &mut BufWriter<'_>) {
    if !args.is_empty() {
        match args[0] {
            "vol" | "volume" => {
                if args.len() < 2 {
                    let _ = writeln!(out, "usage: audio vol <0..100>");
                    return;
                }
                let v = parse_usize(args[1], 75).min(100) as u8;
                let _ = sys::audio_set_volume(v);
                let _ = writeln!(out, "Audio volume set to {}%", v);
                return;
            }
            "mute" => {
                let cur = sys::audio_info().map(|a| a.muted != 0).unwrap_or(false);
                let _ = sys::audio_set_mute(!cur);
                let _ = writeln!(out, "Audio {}", if !cur { "muted" } else { "unmuted" });
                return;
            }
            "test" | "chime" => {
                let _ = sys::audio_play_chime();
                let _ = writeln!(out, "Played audio test chime.");
                return;
            }
            "tone" => {
                let hz = if args.len() >= 2 { parse_usize(args[1], 523) as u32 } else { 523 };
                let ms = if args.len() >= 3 { parse_usize(args[2], 120) as u32 } else { 120 };
                let _ = sys::audio_play_tone(hz, ms);
                let _ = writeln!(out, "Played {} Hz tone ({} ms).", hz, ms);
                return;
            }
            _ => {}
        }
    }
    if let Ok(a) = sys::audio_info() {
        let _ = writeln!(out, "Audio Device : {}", cstr_trim(&a.device_name));
        let _ = writeln!(out, "Driver       : {}", cstr_trim(&a.driver_name));
        let _ = writeln!(
            out,
            "Format       : {} Hz, {} ch, {}-bit PCM",
            a.sample_rate, a.channels, a.bits_per_sample
        );
        let _ = writeln!(
            out,
            "Output       : {}% ({})  |  Streams played: {}",
            a.volume_pct,
            if a.muted != 0 { "Muted" } else { "Active" },
            a.streams_played
        );
    } else {
        let _ = writeln!(out, "Audio subsystem unavailable.");
    }
}

fn cmd_cap(args: &[&str], out: &mut BufWriter<'_>) {
    if args.is_empty() || args[0] != "demo" {
        let _ = writeln!(out, "usage: cap demo");
        return;
    }
    let Ok(vmo) = sys::vmo_create(4096) else {
        let _ = writeln!(out, "vmo_create failed");
        return;
    };
    let msg = b"Zirvium Capability VMO!";
    let _ = sys::vmo_write(vmo, 0, msg);
    if let Ok(addr) = sys::vmo_map(vmo, 0, 4096, VmoMapFlags(VmoMapFlags::READ.0)) {
        let mapped = unsafe { core::slice::from_raw_parts(addr as *const u8, msg.len()) };
        let _ = writeln!(
            out,
            "[cap] Mapped VMO @ {:#x} -> '{}'",
            addr,
            core::str::from_utf8(mapped).unwrap_or("?")
        );
    }
    if let Ok(ro) = sys::handle_duplicate(vmo, Rights::READ | Rights::TRANSFER) {
        if let Ok((tx, rx)) = sys::channel_create() {
            let _ = sys::channel_send(tx, b"cap-msg", &[ro]);
            let mut b = [0u8; 32];
            let mut hs = [Handle::INVALID; 2];
            if let Ok(info) = sys::channel_recv(rx, &mut b, &mut hs) {
                let _ = writeln!(
                    out,
                    "[cap] Channel transferred {} handle(s); write -> {:?}",
                    info.actual_handles,
                    sys::vmo_write(hs[0], 0, b"x")
                );
                let _ = sys::handle_close(hs[0]);
            }
            let _ = sys::handle_close(tx);
            let _ = sys::handle_close(rx);
        }
    }
    let _ = sys::handle_close(vmo);
}

fn cmd_pipe(args: &[&str], out: &mut BufWriter<'_>) {
    if args.is_empty() || args[0] != "test" {
        let _ = writeln!(out, "usage: pipe test <message>");
        return;
    }
    let payload = if args.len() > 1 { args[1] } else { "hello-zirvium-pipe" };
    if let Ok((rx, tx)) = sys::pipe_create(4096) {
        let w = sys::pipe_write(tx, payload.as_bytes()).unwrap_or(0);
        let _ = sys::handle_close(tx);
        let mut buf = [0u8; 128];
        let r = sys::pipe_read(rx, &mut buf).unwrap_or(0);
        let eof = sys::pipe_read(rx, &mut buf).err();
        let _ = sys::handle_close(rx);
        let _ = writeln!(
            out,
            "[pipe] wrote {}B -> read {}B ('{}') -> next={:?}",
            w,
            r,
            core::str::from_utf8(&buf[..r]).unwrap_or("?"),
            eof
        );
    }
}
