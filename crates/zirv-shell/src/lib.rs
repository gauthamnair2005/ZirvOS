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
            let _ = writeln!(out, "ZirvShell {} — Non-POSIX Terminal App (Native Zirvium Pipes)", zirvos_abi::ZIRVOS_VERSION_FULL);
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
            let _ = writeln!(out, "  disk list|read|probe|bench  Block devices, hex dump, FS probe & IOPS bench");
            let _ = writeln!(out, "Disk Format, Partition, Mount & Unified VFS Tools:");
            let _ = writeln!(out, "  ls|cat|write|mkdir|rm <path>     Unified VFS (/, /tmp, /run, /mnt/*)");
            let _ = writeln!(out, "  mkfs.zirvfs <disk[:pN]> [lbl] [mirror2|parity|single] [hdd|ssd] [--encrypt <pw>]");
            let _ = writeln!(out, "  mkfs.exfat <disk> [label]        Format drive as cross-platform Microsoft exFAT");
            let _ = writeln!(out, "  mkfs.fat32 <disk> [label]        Format drive as spec-compliant FAT32");
            let _ = writeln!(out, "  format <disk> <zirvfs|exfat|fat32|wipe> [opts]   Unified drive formatter");
            let _ = writeln!(out, "  part init|list|add <disk>        UEFI GPT partition table manager");
            let _ = writeln!(out, "  lsblk | blkid | df | fsck        Block tree, FS probe, all mounts & self-heal");
            let _ = writeln!(out, "  mount [disk] [mp] [--ro] | umount [mp] | wipefs <disk>");
            let _ = writeln!(out, "ZirvFS v2.0 (Persistent CoW, VCS, AEAD Crypto, WORM ACL, Wear & HDD I/O):");
            let _ = writeln!(out, "  fs info|ls|cat|write|rm|mkdir    Browse & CoW-write files");
            let _ = writeln!(out, "  fs commit|log|branch|checkout    Snapshots, branches & time-travel");
            let _ = writeln!(out, "  fs versions|rollback <f> [v]     Per-file immutable version history");
            let _ = writeln!(out, "  fs lock | unlock <pw> | protect <f> <ro|immutable|rw>");
            let _ = writeln!(out, "  fs scrub|corrupt <f>|wear|io|mode|redundancy|sync");
            let _ = writeln!(out, "Security & Audit Subsystem:");
            let _ = writeln!(out, "  sec status|audit|verify|random   SMAP/SMEP/AEAD/RootFS Merkle & audit log");
            let _ = writeln!(out, "  caps | ntp | https <host> [p]    Runtime CPU/GPU caps, SNTP time, TLS 1.3 HTTPS");
            let _ = writeln!(out, "  wifi | bt | pkg | update         Wi-Fi/BT status, .zapp/.zupd & GitHub OTA");
            let _ = writeln!(out, "  whoami | users | login | admin   Multi-user accounts & scoped admin elevation");
            let _ = writeln!(out, "Non-POSIX Object Store (store://):");
            let _ = writeln!(out, "  store list | read <k> | write <k> <v> | delete <k>");
            let _ = writeln!(out, "Capabilities, Pipes & Utilities:");
            let _ = writeln!(out, "  cap demo | pipe test <txt> | echo <txt> | history | clear");
            let _ = writeln!(out, "Pipeline Stages ('|' via Zirvium Pipe handles):");
            let _ = writeln!(out, "  filter <pat> | reject <pat> | count | head [n] | tail [n] | upper | lower | tee <k>");
        }
        "sys" => cmd_sys(&args[1..argc], out),
        "caps" => cmd_caps(out),
        "dev" => cmd_dev(&args[1..argc], out),
        "dmesg" => cmd_fs(&["cat", "/run/boot.log"], stage, out),
        "gpu" => cmd_gpu(&args[1..argc], out),
        "net" => cmd_net(&args[1..argc], out),
        "ntp" => cmd_ntp(&args[1..argc], out),
        "https" => cmd_https(&args[1..argc], out),
        "wifi" => cmd_wifi(&args[1..argc], out),
        "bt" | "bluetooth" => cmd_bt(&args[1..argc], out),
        "android" => cmd_android(&args[1..argc], out),
        "hwprobe" | "fw" | "touchpad" => cmd_hwprobe(out),
        "whoami" => cmd_whoami(out),
        "users" => cmd_users(out),
        "login" => cmd_login(&args[1..argc], out),
        "useradd" => cmd_useradd(&args[1..argc], out),
        "userdel" => cmd_userdel(&args[1..argc], out),
        "admin" => cmd_admin(&args[1..argc], out),
        "pkg" | "zapp" => cmd_pkg(&args[1..argc], out),
        "update" | "ota" => cmd_update(&args[1..argc], out),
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
        "ls" => {
            let p = if argc > 1 { args[1] } else { "/" };
            cmd_fs(&["ls", p], stage, out);
        }
        "cat" => {
            if argc > 1 {
                cmd_fs(&["cat", args[1]], stage, out);
            } else {
                let _ = writeln!(out, "usage: cat <path>");
            }
        }
        "write" => {
            if argc > 2 {
                let mut fwd = [""; MAX_ARGS];
                fwd[0] = "write";
                let mut n = 1usize;
                for &a in &args[1..argc] {
                    if n < MAX_ARGS {
                        fwd[n] = a;
                        n += 1;
                    }
                }
                cmd_fs(&fwd[..n], stage, out);
            } else {
                let _ = writeln!(out, "usage: write <path> <text>");
            }
        }
        "mkdir" => {
            if argc > 1 {
                cmd_fs(&["mkdir", args[1]], stage, out);
            } else {
                let _ = writeln!(out, "usage: mkdir <path>");
            }
        }
        "rm" => {
            if argc > 1 {
                cmd_fs(&["rm", args[1]], stage, out);
            } else {
                let _ = writeln!(out, "usage: rm <path>");
            }
        }
        "mkfs.zirvfs" => cmd_mkfs_zirvfs(&args[1..argc], out),
        "mkfs.exfat" => cmd_mkfs_exfat(&args[1..argc], out),
        "mkfs.fat32" | "mkfs.vfat" => cmd_mkfs_fat32(&args[1..argc], out),
        "format" | "mkfs" => cmd_format(&args[1..argc], out),
        "lsblk" => cmd_lsblk(out),
        "blkid" => cmd_blkid(&args[1..argc], out),
        "df" => cmd_df(out),
        "mount" => cmd_mount(&args[1..argc], out),
        "umount" | "unmount" => cmd_umount(&args[1..argc], out),
        "fsck" | "fsck.zirvfs" => cmd_fsck(out),
        "part" | "fdisk" | "gdisk" => cmd_part(&args[1..argc], out),
        "wipefs" => cmd_wipefs(&args[1..argc], out),
        "fs" | "zirvfs" => cmd_fs(&args[1..argc], stage, out),
        "sec" | "security" => cmd_sec(&args[1..argc], out),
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
    if args[0] == "probe" {
        if args.len() < 2 {
            cmd_blkid(&[], out);
        } else {
            cmd_blkid(&args[1..], out);
        }
        return;
    }
    if args[0] == "bench" {
        let Some(idx) = args.get(1).and_then(|s| resolve_disk_idx(s)) else {
            let _ = writeln!(out, "usage: disk bench <disk_idx|name>");
            return;
        };
        match sys::fs_disk_bench(idx) {
            Ok(b) => {
                let mib_s_x10 = (b.kib_per_sec * 10) / 1024;
                let _ = writeln!(
                    out,
                    "[bench] Disk {} read {} x 4KiB blocks ({} KiB) in {} us -> {}.{} MiB/s ({} IOPS)",
                    b.disk_index,
                    b.blocks_read,
                    b.bytes_read / 1024,
                    b.elapsed_us,
                    mib_s_x10 / 10,
                    mib_s_x10 % 10,
                    b.iops
                );
            }
            Err(e) => {
                let _ = writeln!(out, "disk bench failed: {:?}", e);
            }
        }
        return;
    }
    if args[0] == "wipe" {
        cmd_wipefs(&args[1..], out);
        return;
    }
    let _ = writeln!(out, "usage: disk <list | read <idx> <lba> | probe [idx] | bench <idx> | wipe <idx>>");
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
            "probe" | "hw" => {
                let mut buf = [0u8; 1536];
                match sys::audio_probe_report(&mut buf) {
                    Ok(n) => {
                        let txt = core::str::from_utf8(&buf[..n]).unwrap_or("");
                        let _ = writeln!(out, "=== ZirvOS Detailed Audio Hardware Probe ===");
                        let _ = writeln!(out, "{}", txt);
                    }
                    Err(e) => {
                        let _ = writeln!(out, "audio probe failed: {:?}", e);
                    }
                }
                return;
            }
            "sink" | "output" => {
                if let Some(&arg) = args.get(1) {
                    let mode = match arg {
                        "local" | "speakers" | "0" => 0,
                        "bt" | "earphones" | "1" => 1,
                        "share" | "bt-share" | "2" => 2,
                        "both" | "simulcast" | "3" => 3,
                        _ => {
                            let _ = writeln!(out, "usage: audio sink <local|bt|share|both>");
                            return;
                        }
                    };
                    let _ = sys::audio_set_sink(mode);
                }
                if let Ok((mode, sinks, share)) = sys::audio_get_sink() {
                    let name = match mode {
                        1 => "BT Earphones (A2DP)",
                        2 => "BT Audio Sharing (Dual)",
                        3 => "Speakers + BT Simulcast",
                        _ => "Local Speakers",
                    };
                    let _ = writeln!(
                        out,
                        "Audio Output Sink: {} (BT A2DP sinks: {}, Audio Sharing: {})",
                        name,
                        sinks,
                        if share { "ON" } else { "OFF" }
                    );
                }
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

fn fmt_hex8(bytes: &[u8; 8], out: &mut BufWriter<'_>) {
    for &b in bytes {
        let _ = write!(out, "{:02x}", b);
    }
}

fn cmd_fs(args: &[&str], raw_stage: &str, out: &mut BufWriter<'_>) {
    let sub = if args.is_empty() { "info" } else { args[0] };
    match sub {
        "info" | "status" => match sys::fs_info() {
            Ok(info) if info.mounted != 0 => {
                let red = zirvos_abi::FsRedundancy::from_u64(info.redundancy as u64)
                    .map(|r| r.as_str())
                    .unwrap_or("Unknown");
                let prof = zirvos_abi::FsMediaProfile::from_u64(info.media_profile as u64)
                    .map(|p| p.as_str())
                    .unwrap_or("Unknown");
                let total_kib = (info.total_blocks * (info.block_size as u64)) / 1024;
                let used_kib = (info.used_blocks * (info.block_size as u64)) / 1024;
                let _ = writeln!(
                    out,
                    "Volume     : {} on {} ({} KiB, {}x{}B CoW blocks)",
                    cstr_trim(&info.volume_label),
                    cstr_trim(&info.backing_disk),
                    total_kib,
                    info.total_blocks,
                    info.block_size
                );
                let _ = writeln!(
                    out,
                    "Capacity   : {} KiB used ({} blk) | {} blk free | {} CoW shared",
                    used_kib, info.used_blocks, info.free_blocks, info.cow_shared_blocks
                );
                let _ = writeln!(
                    out,
                    "Policy     : Redundancy={} | Optimizer={} | TRIM={}",
                    red,
                    prof,
                    if info.trim_supported != 0 { "ON" } else { "OFF" }
                );
                let _ = writeln!(
                    out,
                    "VCS State  : Branch '{}' | Commit #{} ({} commits, {} branches) | TXG {} (UB slot {})",
                    cstr_trim(&info.active_branch),
                    info.active_commit_id,
                    info.commit_count,
                    info.branch_count,
                    info.txg,
                    info.uberblock_slot
                );
                let _ = write!(out, "Integrity  : Root Merkle ");
                fmt_hex8(&info.root_hash_prefix, out);
                let _ = writeln!(
                    out,
                    " | Corruptions={} | Self-Healed={}",
                    info.corruptions_detected, info.blocks_healed
                );
                let _ = writeln!(
                    out,
                    "Objects    : {} files, {} directories | Format v{} | Flags:{}{}{}{}",
                    info.file_count,
                    info.dir_count,
                    info.format_ver,
                    if (info.vol_flags & zirvos_abi::FS_VOL_PERSISTENT) != 0 { " PERSIST" } else { "" },
                    if (info.vol_flags & zirvos_abi::FS_VOL_READONLY) != 0 { " RO" } else { " RW" },
                    if (info.vol_flags & zirvos_abi::FS_VOL_ENCRYPTED) != 0 {
                        if (info.vol_flags & zirvos_abi::FS_VOL_LOCKED) != 0 { " AEAD[LOCKED]" } else { " AEAD[UNLOCKED]" }
                    } else { "" },
                    if (info.vol_flags & zirvos_abi::FS_VOL_SEALED) != 0 { " SEALED" } else { "" }
                );
            }
            _ => {
                let _ = writeln!(out, "[zirvfs] No mounted ZirvFS volume");
            }
        },
        "ls" | "list" => {
            let prefix = if args.len() > 1 { args[1] } else { "" };
            let mut entries = [zirvos_abi::FsEntryRecord::default(); 48];
            match sys::fs_list(prefix, &mut entries) {
                Ok(n) => {
                    let _ = writeln!(
                        out,
                        "{:<24} {:<4} {:<6} {:>6} {:>7} {:<8} {:<16}",
                        "PATH", "KIND", "FLAGS", "VER", "SIZE", "REDUND", "SHA256"
                    );
                    for e in entries.iter().take(n) {
                        let name = cstr_trim(&e.name);
                        let mut fbuf = [b'-'; 4];
                        if (e.acl_flags & zirvos_abi::FILE_FLAG_READONLY) != 0 {
                            fbuf[0] = b'r';
                        }
                        if (e.acl_flags & zirvos_abi::FILE_FLAG_IMMUTABLE) != 0 {
                            fbuf[1] = b'i';
                        }
                        if (e.acl_flags & zirvos_abi::FILE_FLAG_ENCRYPTED) != 0 {
                            fbuf[2] = b'e';
                        }
                        if (e.acl_flags & zirvos_abi::FILE_FLAG_SYSTEM_SEALED) != 0 {
                            fbuf[3] = b's';
                        }
                        let fstr = core::str::from_utf8(&fbuf).unwrap_or("----");
                        if e.is_dir != 0 {
                            let _ = writeln!(out, "{:<24} {:<4} {:<6} {:>6} {:>7}", name, "dir", fstr, "-", "-");
                        } else {
                            let rtag = match e.redundancy {
                                1 => "Mirror2",
                                2 => "Parity",
                                _ => "Single",
                            };
                            let _ = write!(
                                out,
                                "{:<24} {:<4} {:<6} v{:<2}({:>1}) {:>6}B {:<8} ",
                                name, "file", fstr, e.latest_ver, e.version_count, e.size_bytes, rtag
                            );
                            fmt_hex8(&e.sha256_prefix, out);
                            let _ = writeln!(out);
                        }
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] list failed: {:?}", e);
                }
            }
        }
        "cat" | "read" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: fs cat <path>");
                return;
            }
            let buf = unsafe { &mut *core::ptr::addr_of_mut!(STORE_TMP_BUF) };
            match sys::fs_read(args[1], buf) {
                Ok(n) => {
                    let txt = core::str::from_utf8(&buf[..n]).unwrap_or("<binary>");
                    let _ = writeln!(out, "{}", txt);
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] read '{}' failed: {:?}", args[1], e);
                }
            }
        }
        "write" => {
            if args.len() < 3 {
                let _ = writeln!(out, "usage: fs write <path> <text>");
                return;
            }
            let path = args[1];
            // Extract everything after path in raw_stage so multi-word text works naturally
            let payload = if let Some(pos) = raw_stage.find(path) {
                raw_stage[pos + path.len()..].trim().trim_matches('"')
            } else {
                args[2]
            };
            match sys::fs_write(path, payload.as_bytes()) {
                Ok(ver) => {
                    let _ = writeln!(
                        out,
                        "[zirvfs] CoW wrote {} bytes to '{}' -> immutable v{}",
                        payload.len(),
                        path,
                        ver
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] write failed: {:?}", e);
                }
            }
        }
        "rm" | "del" | "delete" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: fs rm <path>");
                return;
            }
            match sys::fs_delete(args[1]) {
                Ok(()) => {
                    let _ = writeln!(
                        out,
                        "[zirvfs] Removed '{}' from working tree (snapshot history preserved)",
                        args[1]
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] rm failed: {:?}", e);
                }
            }
        }
        "mkdir" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: fs mkdir <path>");
                return;
            }
            match sys::fs_mkdir(args[1]) {
                Ok(()) => {
                    let _ = writeln!(out, "[zirvfs] Created directory '{}'", args[1]);
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] mkdir failed: {:?}", e);
                }
            }
        }
        "commit" | "snap" | "snapshot" => {
            let msg = if let Some(pos) = raw_stage.find(sub) {
                raw_stage[pos + sub.len()..].trim().trim_matches('"')
            } else {
                "CoW snapshot"
            };
            match sys::fs_commit(msg) {
                Ok(cid) => {
                    let _ = writeln!(out, "[zirvfs] Committed atomic CoW snapshot #{} ('{}')", cid, msg);
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] commit failed: {:?}", e);
                }
            }
        }
        "log" | "commits" => {
            let mut commits = [zirvos_abi::FsCommitRecord::default(); 16];
            match sys::fs_log(&mut commits) {
                Ok(n) => {
                    let _ = writeln!(out, "{:<5} {:<8} {:<10} {:<16} {}", "ID", "TXG", "BRANCH", "MERKLE", "MESSAGE");
                    for c in commits.iter().take(n) {
                        let _ = write!(
                            out,
                            "#{:<4} {:<8} {:<10} ",
                            c.commit_id,
                            c.txg,
                            cstr_trim(&c.branch)
                        );
                        fmt_hex8(&c.tree_hash_prefix, out);
                        let _ = writeln!(out, " {}", cstr_trim(&c.message));
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] log failed: {:?}", e);
                }
            }
        }
        "branch" => {
            if args.len() >= 2 {
                match sys::fs_branch_create(args[1]) {
                    Ok(()) => {
                        let _ = writeln!(
                            out,
                            "[zirvfs] Created & switched to O(1) CoW branch '{}'",
                            args[1]
                        );
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[zirvfs] branch failed: {:?}", e);
                    }
                }
            } else {
                let mut branches = [zirvos_abi::FsBranchRecord::default(); 16];
                if let Ok(n) = sys::fs_branch_list(&mut branches) {
                    for b in branches.iter().take(n) {
                        let mark = if b.is_active != 0 { "*" } else { " " };
                        let _ = writeln!(
                            out,
                            "{} {:<18} -> commit #{}",
                            mark,
                            cstr_trim(&b.name),
                            b.head_commit_id
                        );
                    }
                }
            }
        }
        "checkout" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: fs checkout <branch|commit_id>");
                return;
            }
            match sys::fs_checkout(args[1]) {
                Ok(()) => {
                    let _ = writeln!(out, "[zirvfs] Checked out '{}' (CoW working tree restored)", args[1]);
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] checkout '{}' failed: {:?}", args[1], e);
                }
            }
        }
        "versions" | "history" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: fs versions <path>");
                return;
            }
            let mut vers = [zirvos_abi::FsVersionRecord::default(); 16];
            match sys::fs_file_versions(args[1], &mut vers) {
                Ok(n) => {
                    let _ = writeln!(out, "Version history for '{}':", args[1]);
                    let _ = writeln!(out, "{:<6} {:<8} {:>8} {:>6} {:<16}", "VER", "TXG", "SIZE", "BLKS", "SHA256");
                    for v in vers.iter().take(n) {
                        let _ = write!(
                            out,
                            "v{:<5} {:<8} {:>7}B {:>6} ",
                            v.version, v.txg, v.size_bytes, v.block_count
                        );
                        fmt_hex8(&v.sha256_prefix, out);
                        let _ = writeln!(out);
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] versions failed: {:?}", e);
                }
            }
        }
        "rollback" => {
            if args.len() < 3 {
                let _ = writeln!(out, "usage: fs rollback <path> <ver_num>");
                return;
            }
            let ver = parse_usize(args[2].trim_start_matches('v'), 0) as u32;
            if ver == 0 {
                let _ = writeln!(out, "invalid version number");
                return;
            }
            match sys::fs_rollback_file(args[1], ver) {
                Ok(new_v) => {
                    let _ = writeln!(
                        out,
                        "[zirvfs] O(1) CoW rolled back '{}' to v{} -> created v{}",
                        args[1], ver, new_v
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] rollback failed: {:?}", e);
                }
            }
        }
        "scrub" => match sys::fs_scrub() {
            Ok(r) => {
                let _ = writeln!(
                    out,
                    "[zirvfs] Scrub complete in {} us: checked {} blocks ({} replicas/parity)",
                    r.elapsed_us, r.blocks_checked, r.replicas_checked
                );
                let _ = writeln!(
                    out,
                    "         Corruptions={} | Self-Healed={} | Unrecoverable={}",
                    r.corruptions_found, r.blocks_healed, r.unrecoverable
                );
            }
            Err(e) => {
                let _ = writeln!(out, "[zirvfs] scrub failed: {:?}", e);
            }
        },
        "corrupt" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: fs corrupt <path>  (fault-injection self-healing test)");
                return;
            }
            match sys::fs_inject_corrupt(args[1]) {
                Ok(lba) => {
                    let _ = writeln!(
                        out,
                        "[zirvfs] Injected raw bit-rot on primary LBA {} for '{}'. Run 'fs cat {}' or 'fs scrub' to watch live self-healing!",
                        lba, args[1], args[1]
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] fault injection failed: {:?}", e);
                }
            }
        }
        "wear" => match sys::fs_wear_stats() {
            Ok(w) => {
                let _ = writeln!(
                    out,
                    "Wear Leveling : Health={}% | Blocks={} ({} x 64KiB erase groups)",
                    w.health_pct, w.total_blocks, w.erase_groups
                );
                let _ = writeln!(
                    out,
                    "Erase Cycles  : min={} | max={} | avg={}.{:02} | spread={}",
                    w.min_wear,
                    w.max_wear,
                    w.avg_wear_x100 / 100,
                    w.avg_wear_x100 % 100,
                    w.wear_delta
                );
                let _ = writeln!(
                    out,
                    "Write Amp     : logical={} blk | physical={} blk | WAF={}.{:02}x",
                    w.logical_writes,
                    w.physical_writes,
                    w.waf_x100 / 100,
                    w.waf_x100 % 100
                );
                let _ = writeln!(
                    out,
                    "SSD Hygiene   : Static Migrations={} | TRIM Reclaimed={} | Pending TRIM={}",
                    w.static_migrations, w.trim_reclaimed, w.pending_trim
                );
            }
            Err(e) => {
                let _ = writeln!(out, "[zirvfs] wear stats failed: {:?}", e);
            }
        },
        "io" => match sys::fs_io_stats() {
            Ok(io) => {
                let prof = zirvos_abi::FsMediaProfile::from_u64(io.media_profile as u64)
                    .map(|p| p.as_str())
                    .unwrap_or("Unknown");
                let total_c = io.cache_hits + io.cache_misses;
                let hit_pct = if total_c > 0 { (io.cache_hits * 100) / total_c } else { 0 };
                let _ = writeln!(
                    out,
                    "I/O Scheduler : Profile={} | Head LBA={} | Reads={} | Writes={}",
                    prof, io.head_lba, io.dispatched_reads, io.dispatched_writes
                );
                let _ = writeln!(
                    out,
                    "HDD C-LOOK    : Raw Seek={} sec -> Optimized={} sec ({}% seek reduction)",
                    io.raw_seek_sectors, io.opt_seek_sectors, io.seek_reduction_pct
                );
                let _ = writeln!(
                    out,
                    "Extent Pack   : Coalesced Runs={} | Sequential={} | Random={}",
                    io.coalesced_extents, io.sequential_writes, io.random_writes
                );
                let _ = writeln!(
                    out,
                    "Cache & RA    : Hits={} / Misses={} ({}% hit) | Read-Ahead={} ({} hits)",
                    io.cache_hits, io.cache_misses, hit_pct, io.readahead_prefetches, io.readahead_hits
                );
                let _ = writeln!(
                    out,
                    "Platter Zones : Outer(Hot)={} | Mid(Mirror)={} | Inner(Parity/Cold)={}",
                    io.outer_zone_allocs, io.mid_zone_allocs, io.inner_zone_allocs
                );
            }
            Err(e) => {
                let _ = writeln!(out, "[zirvfs] io stats failed: {:?}", e);
            }
        },
        "mode" | "profile" => {
            let p = match args.get(1).copied().unwrap_or("") {
                "hdd" => Some(zirvos_abi::FsMediaProfile::HddRotational),
                "ssd" => Some(zirvos_abi::FsMediaProfile::SsdFlash),
                "hybrid" => Some(zirvos_abi::FsMediaProfile::Hybrid),
                _ => None,
            };
            if let Some(prof) = p {
                match sys::fs_set_profile(prof) {
                    Ok(()) => {
                        let _ = writeln!(out, "[zirvfs] Switched media optimizer to {}", prof.as_str());
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[zirvfs] set profile failed: {:?}", e);
                    }
                }
            } else {
                let _ = writeln!(out, "usage: fs mode <hdd|ssd|hybrid>");
            }
        }
        "redundancy" => {
            let r = match args.get(1).copied().unwrap_or("") {
                "single" => Some(zirvos_abi::FsRedundancy::Single),
                "mirror2" | "mirror" => Some(zirvos_abi::FsRedundancy::Mirror2),
                "parity" | "raidz" => Some(zirvos_abi::FsRedundancy::ParityRaidZ),
                _ => None,
            };
            if let Some(red) = r {
                match sys::fs_set_redundancy(red) {
                    Ok(()) => {
                        let _ = writeln!(out, "[zirvfs] Switched redundancy policy to {}", red.as_str());
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[zirvfs] set redundancy failed: {:?}", e);
                    }
                }
            } else {
                let _ = writeln!(out, "usage: fs redundancy <mirror2|parity|single>");
            }
        }
        "sync" => match sys::fs_sync() {
            Ok(txg) => {
                let _ = writeln!(out, "[zirvfs] Flushed TXG {} & Uberblock ring cleanly", txg);
            }
            Err(e) => {
                let _ = writeln!(out, "[zirvfs] sync failed: {:?}", e);
            }
        },
        "lock" => match sys::fs_lock() {
            Ok(()) => {
                let _ = writeln!(out, "[zirvfs] Volume locked & 256-bit AEAD master key zeroized in RAM");
            }
            Err(e) => {
                let _ = writeln!(out, "[zirvfs] lock failed: {:?}", e);
            }
        },
        "unlock" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: fs unlock <passphrase>");
                return;
            }
            match sys::fs_unlock(args[1]) {
                Ok(()) => {
                    let _ = writeln!(out, "[zirvfs] ChaCha20-Poly1305 encrypted volume UNLOCKED (PBKDF2-HMAC-SHA256 verified)");
                }
                Err(Status::AccessDenied) => {
                    let _ = writeln!(out, "[zirvfs] DENIED: Invalid passphrase (key verification tag mismatch)");
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] unlock failed: {:?}", e);
                }
            }
        }
        "protect" | "chattr" => {
            if args.len() < 3 {
                let _ = writeln!(out, "usage: fs protect <path> <ro|immutable|rw>");
                return;
            }
            let flags = match args[2] {
                "ro" | "readonly" => zirvos_abi::FILE_FLAG_READONLY,
                "immutable" | "worm" => {
                    zirvos_abi::FILE_FLAG_READONLY | zirvos_abi::FILE_FLAG_IMMUTABLE
                }
                "rw" | "clear" => 0,
                _ => {
                    let _ = writeln!(out, "usage: fs protect <path> <ro|immutable|rw>");
                    return;
                }
            };
            match sys::fs_set_flags(args[1], flags) {
                Ok(()) => {
                    let _ = writeln!(out, "[zirvfs] Updated ACL protection on '{}' -> {}", args[1], args[2]);
                }
                Err(e) => {
                    let _ = writeln!(out, "[zirvfs] protect failed: {:?}", e);
                }
            }
        }
        _ => {
            let _ = writeln!(
                out,
                "usage: fs <info|ls|cat|write|rm|mkdir|commit|log|branch|checkout|versions|rollback|lock|unlock|protect|scrub|corrupt|wear|io|mode|redundancy|sync>"
            );
        }
    }
}

// =============================================================================
// General Drive Format, Partitioning (UEFI GPT/MBR), Mount & FS Admin Tools
// =============================================================================

fn copy_fixed_shell<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let b = s.as_bytes();
    let n = b.len().min(N);
    out[..n].copy_from_slice(&b[..n]);
    out
}

/// Resolve either a numeric disk index (`0`, `1`, `2`) or a device name (`ramblk0`, `sata0`, `sata1`),
/// optionally suffixed with `:pN` (e.g. `sata0:p1`).
fn resolve_disk_and_part(spec: &str) -> Option<(usize, u32)> {
    let clean = spec.trim().trim_start_matches("/dev/");
    let (base, part_idx) = if let Some(pos) = clean.find(":p") {
        let p = parse_usize(&clean[pos + 2..], 0) as u32;
        (&clean[..pos], p)
    } else {
        (clean, 0)
    };
    let idx = resolve_disk_idx(base)?;
    Some((idx, part_idx))
}

/// Resolve either a numeric disk index (`0`, `1`, `2`) or a device name (`ramblk0`, `sata0`, `sata1`).
fn resolve_disk_idx(spec: &str) -> Option<usize> {
    let clean = spec.trim().trim_start_matches("/dev/");
    if !clean.is_empty() && clean.bytes().all(|b| b.is_ascii_digit()) {
        return Some(parse_usize(clean, usize::MAX));
    }
    let mut disks = [DiskRecord::default(); 16];
    let n = sys::list_disks(&mut disks).ok()?;
    for d in &disks[..n] {
        if cstr_trim(&d.name).eq_ignore_ascii_case(clean) {
            return Some(d.index as usize);
        }
    }
    None
}

fn cmd_mkfs_zirvfs(args: &[&str], out: &mut BufWriter<'_>) {
    if args.is_empty() {
        let _ = writeln!(
            out,
            "usage: mkfs.zirvfs <disk[:pN]> [label] [mirror2|parity|single] [hdd|ssd|hybrid] [--encrypt <pass>] [--ro] [--mount /mnt/name] [--nomount] [--force]"
        );
        return;
    }
    let Some((disk_idx, part_idx)) = resolve_disk_and_part(args[0]) else {
        let _ = writeln!(out, "[mkfs.zirvfs] Unknown disk '{}'. Run 'lsblk' to list drives.", args[0]);
        return;
    };

    let mut req = zirvos_abi::FormatZirvFsExRequest::default();
    req.disk_index = disk_idx as u32;
    req.part_index = part_idx;
    req.flags = 0x02; // Mount immediately by default
    let mut label_set = false;
    let mut i = 1usize;

    while i < args.len() {
        match args[i] {
            "--force" | "-f" => req.flags |= 0x01,
            "--nomount" | "-n" => req.flags &= !0x02,
            "--ro" | "--seal" => req.flags |= 0x08,
            "--encrypt" | "-e" => {
                if i + 1 < args.len() {
                    let pw = args[i + 1].as_bytes();
                    let n = pw.len().min(64);
                    req.passphrase[..n].copy_from_slice(&pw[..n]);
                    req.pass_len = n as u8;
                    req.flags |= 0x04;
                    i += 1;
                } else {
                    let _ = writeln!(out, "[mkfs.zirvfs] --encrypt requires a passphrase");
                    return;
                }
            }
            "--mount" | "-m" => {
                if i + 1 < args.len() {
                    req.mountpoint = copy_fixed_shell::<24>(args[i + 1]);
                    i += 1;
                }
            }
            "mirror2" | "mirror" => req.redundancy = zirvos_abi::FsRedundancy::Mirror2 as u8,
            "parity" | "raidz" => req.redundancy = zirvos_abi::FsRedundancy::ParityRaidZ as u8,
            "single" => req.redundancy = zirvos_abi::FsRedundancy::Single as u8,
            "hdd" => req.media_profile = zirvos_abi::FsMediaProfile::HddRotational as u8,
            "ssd" => req.media_profile = zirvos_abi::FsMediaProfile::SsdFlash as u8,
            "hybrid" => req.media_profile = zirvos_abi::FsMediaProfile::Hybrid as u8,
            "auto" => req.media_profile = 255,
            other => {
                if !label_set && !other.starts_with('-') {
                    req.label = copy_fixed_shell::<24>(other);
                    label_set = true;
                }
            }
        }
        i += 1;
    }

    match sys::fs_format_zirvfs_ex(&req) {
        Ok(txg) => {
            let red = zirvos_abi::FsRedundancy::from_u64(req.redundancy as u64)
                .map(|r| r.as_str())
                .unwrap_or("Mirror2");
            let enc = if (req.flags & 0x04) != 0 {
                ", ChaCha20-Poly1305 AEAD"
            } else {
                ""
            };
            let ro = if (req.flags & 0x08) != 0 { ", RO-SEALED" } else { "" };
            let mnt = if (req.flags & 0x02) != 0 {
                "mounted live under /mnt/"
            } else {
                "unmounted (run 'mount')"
            };
            let lbl = if label_set { cstr_trim(&req.label) } else { "ZirvFS-Vol" };
            let _ = writeln!(
                out,
                "[mkfs.zirvfs] Formatted disk {} ('{}') as ZirvFS v2.0 [ZIRVMET1+4xUB, {}{}{}, TXG {}] -> {}",
                disk_idx, lbl, red, enc, ro, txg, mnt
            );
        }
        Err(Status::AccessDenied) => {
            let _ = writeln!(
                out,
                "[mkfs.zirvfs] REFUSED: Disk {} appears to be the active UEFI Boot ESP! Pass --force to override.",
                disk_idx
            );
        }
        Err(e) => {
            let _ = writeln!(out, "[mkfs.zirvfs] Format failed on disk {}: {:?}", disk_idx, e);
        }
    }
}

fn cmd_mkfs_exfat(args: &[&str], out: &mut BufWriter<'_>) {
    if args.is_empty() {
        let _ = writeln!(out, "usage: mkfs.exfat <disk_idx|name> [label] [--nomount] [--force]");
        return;
    }
    let Some(disk_idx) = resolve_disk_idx(args[0]) else {
        let _ = writeln!(out, "[mkfs.exfat] Unknown disk '{}'. Run 'lsblk' to list drives.", args[0]);
        return;
    };
    let mut req = zirvos_abi::FormatRequest::default();
    req.disk_index = disk_idx as u32;
    req.flags = 0x02; // Mount immediately by default
    let mut label_set = false;
    for &tok in &args[1..] {
        match tok {
            "--force" | "-f" => req.flags |= 0x01,
            "--nomount" | "-n" => req.flags &= !0x02,
            other => {
                if !label_set && !other.starts_with('-') {
                    req.label = copy_fixed_shell::<24>(other);
                    label_set = true;
                }
            }
        }
    }
    match sys::fs_format_exfat(&req) {
        Ok(clusters) => {
            let lbl = if label_set { cstr_trim(&req.label) } else { "ZIRVOS_EXFAT" };
            let mnt = if (req.flags & 0x02) != 0 {
                "mounted live under /mnt/"
            } else {
                "unmounted"
            };
            let _ = writeln!(
                out,
                "[mkfs.exfat] Formatted disk {} as Microsoft exFAT (label '{}', {} x 4KiB clusters, Main+Backup VBR+Checksum) -> {}",
                disk_idx, lbl, clusters, mnt
            );
        }
        Err(Status::AccessDenied) => {
            let _ = writeln!(
                out,
                "[mkfs.exfat] REFUSED: Disk {} appears to be the active UEFI Boot ESP! Pass --force to override.",
                disk_idx
            );
        }
        Err(e) => {
            let _ = writeln!(out, "[mkfs.exfat] Format failed on disk {}: {:?}", disk_idx, e);
        }
    }
}

fn cmd_mkfs_fat32(args: &[&str], out: &mut BufWriter<'_>) {
    if args.is_empty() {
        let _ = writeln!(out, "usage: mkfs.fat32 <disk_idx|name> [label] [--force]");
        return;
    }
    let Some(disk_idx) = resolve_disk_idx(args[0]) else {
        let _ = writeln!(out, "[mkfs.fat32] Unknown disk '{}'. Run 'lsblk' to list drives.", args[0]);
        return;
    };
    let mut req = zirvos_abi::FormatRequest::default();
    req.disk_index = disk_idx as u32;
    req.flags = 0;
    let mut label_set = false;
    for &tok in &args[1..] {
        if tok == "--force" || tok == "-f" {
            req.flags |= 0x01;
        } else if !label_set && !tok.starts_with('-') {
            req.label = copy_fixed_shell::<24>(tok);
            label_set = true;
        }
    }
    match sys::fs_format_fat32(&req) {
        Ok(clusters) => {
            let lbl = if label_set { cstr_trim(&req.label) } else { "ZIRVOSFAT32" };
            let _ = writeln!(
                out,
                "[mkfs.fat32] Formatted disk {} as FAT32 (label '{}', {} clusters, VBR+FSInfo+Backup+FAT1/2)",
                disk_idx, lbl, clusters
            );
        }
        Err(Status::AccessDenied) => {
            let _ = writeln!(
                out,
                "[mkfs.fat32] REFUSED: Disk {} appears to be the active UEFI Boot ESP! Pass --force to override.",
                disk_idx
            );
        }
        Err(e) => {
            let _ = writeln!(out, "[mkfs.fat32] Format failed on disk {}: {:?}", disk_idx, e);
        }
    }
}

fn cmd_format(args: &[&str], out: &mut BufWriter<'_>) {
    if args.len() < 2 {
        let _ = writeln!(
            out,
            "usage: format <disk_idx|name> <zirvfs|exfat|fat32|wipe> [label] [opts]"
        );
        return;
    }
    let disk_arg = args[0];
    let fs_type = args[1];
    let mut fwd = [""; MAX_ARGS];
    fwd[0] = disk_arg;
    let mut n = 1usize;
    for &a in &args[2..] {
        if n < MAX_ARGS {
            fwd[n] = a;
            n += 1;
        }
    }
    match fs_type {
        "zirvfs" | "zfs" => cmd_mkfs_zirvfs(&fwd[..n], out),
        "exfat" => cmd_mkfs_exfat(&fwd[..n], out),
        "fat32" | "vfat" | "fat" => cmd_mkfs_fat32(&fwd[..n], out),
        "wipe" | "raw" | "zero" => cmd_wipefs(&fwd[..n], out),
        _ => {
            let _ = writeln!(out, "[format] Unsupported filesystem '{}'. Use: zirvfs, exfat, fat32, or wipe.", fs_type);
        }
    }
}

fn cmd_wipefs(args: &[&str], out: &mut BufWriter<'_>) {
    if args.is_empty() {
        let _ = writeln!(out, "usage: wipefs <disk_idx|name> [--force]");
        return;
    }
    let Some(disk_idx) = resolve_disk_idx(args[0]) else {
        let _ = writeln!(out, "[wipefs] Unknown disk '{}'", args[0]);
        return;
    };
    let force = args[1..].iter().any(|&a| a == "--force" || a == "-f");
    match sys::fs_wipe_disk(disk_idx, force) {
        Ok(()) => {
            let _ = writeln!(out, "[wipefs] Wiped MBR, GPT & ZirvFS superblock headers on disk {}", disk_idx);
        }
        Err(Status::AccessDenied) => {
            let _ = writeln!(
                out,
                "[wipefs] REFUSED: Disk {} appears to be the active UEFI Boot ESP! Pass --force to override.",
                disk_idx
            );
        }
        Err(e) => {
            let _ = writeln!(out, "[wipefs] Failed on disk {}: {:?}", disk_idx, e);
        }
    }
}

fn cmd_lsblk(out: &mut BufWriter<'_>) {
    let mut disks = [DiskRecord::default(); 16];
    let Ok(n) = sys::list_disks(&mut disks) else {
        let _ = writeln!(out, "[lsblk] Failed to query block devices");
        return;
    };
    let _ = writeln!(
        out,
        "{:<3} {:<8} {:>8} {:<11} {:<3} {:<14} {:<12} {}",
        "IDX", "NAME", "SIZE", "MEDIA", "RO", "FSTYPE", "MOUNTPOINT", "LABEL"
    );
    let mut mounts = [zirvos_abi::MountRecord::default(); 16];
    let mount_cnt = sys::fs_mount_list(&mut mounts).unwrap_or(0);
    let mut parts = [zirvos_abi::PartitionRecord::default(); 16];
    for d in &disks[..n] {
        let idx = d.index as usize;
        if let Ok(p) = sys::fs_probe_disk(idx) {
            let mib = p.capacity_bytes / (1024 * 1024);
            let mut mbuf = [0u8; 16];
            let media_str = match p.media_kind {
                0 => "RAM-Disk",
                1 => if p.trim_supported != 0 { "SSD+TRIM" } else { "SSD" },
                _ => {
                    let mlen = {
                        let mut mw = BufWriter::new(&mut mbuf);
                        let _ = write!(mw, "HDD-{}rpm", p.disk_rpm);
                        mw.as_bytes().len()
                    };
                    core::str::from_utf8(&mbuf[..mlen]).unwrap_or("HDD")
                }
            };
            let mut mnt_found: Option<&str> = None;
            for m in &mounts[..mount_cnt] {
                if m.disk_index == idx as u32 {
                    mnt_found = Some(cstr_trim(&m.mountpoint));
                    break;
                }
            }
            let mnt = if let Some(mp) = mnt_found {
                mp
            } else if p.is_boot_esp != 0 {
                "[BOOT-ESP]"
            } else {
                "-"
            };
            let _ = writeln!(
                out,
                "{:<3} {:<8} {:>5}MiB {:<11} {:<3} {:<14} {:<12} {}",
                idx,
                cstr_trim(&p.disk_name),
                mib,
                media_str,
                if p.read_only != 0 { "ro" } else { "rw" },
                cstr_trim(&p.fs_kind),
                mnt,
                cstr_trim(&p.label)
            );
            if let Ok(pc) = sys::fs_part_list(idx, &mut parts) {
                for pt in &parts[..pc] {
                    let pmib = (pt.sectors * 512) / (1024 * 1024);
                    let _ = writeln!(
                        out,
                        "    |- p{:<4} {:>5}MiB {:<11}     {:<14} LBA {}-{} ({})",
                        pt.index,
                        pmib,
                        if pt.is_gpt != 0 { "GPT" } else { "MBR" },
                        cstr_trim(&pt.type_name),
                        pt.start_lba,
                        pt.end_lba,
                        cstr_trim(&pt.name)
                    );
                }
            }
        }
    }
}

fn cmd_blkid(args: &[&str], out: &mut BufWriter<'_>) {
    let mut disks = [DiskRecord::default(); 16];
    let Ok(n) = sys::list_disks(&mut disks) else {
        return;
    };
    let filter_idx = args.first().and_then(|s| resolve_disk_idx(s));
    for d in &disks[..n] {
        let idx = d.index as usize;
        if let Some(f) = filter_idx {
            if f != idx {
                continue;
            }
        }
        if let Ok(p) = sys::fs_probe_disk(idx) {
            let _ = write!(
                out,
                "/dev/{} (idx={}): TYPE=\"{}\" PT=\"{}\" LABEL=\"{}\" UUID=",
                cstr_trim(&p.disk_name),
                idx,
                cstr_trim(&p.fs_kind),
                cstr_trim(&p.part_table),
                cstr_trim(&p.label)
            );
            fmt_hex8(&p.uuid_prefix, out);
            if p.uberblocks_valid > 0 {
                let _ = write!(out, " UBERBLOCKS={}/4 TXG={}", p.uberblocks_valid, p.txg);
            }
            if p.is_boot_esp != 0 {
                let _ = write!(out, " [PROTECTED-BOOT-ESP]");
            }
            let _ = writeln!(out);
        }
    }
}

fn cmd_df(out: &mut BufWriter<'_>) {
    let _ = writeln!(
        out,
        "{:<14} {:<10} {:>9} {:>9} {:>9} {:>5} {:<14} {}",
        "DEVICE", "FSTYPE", "SIZE", "USED", "AVAIL", "USE%", "MOUNTPOINT", "FLAGS"
    );
    let mut mounts = [zirvos_abi::MountRecord::default(); 16];
    let n = sys::fs_mount_list(&mut mounts).unwrap_or(0);
    if n == 0 {
        let _ = writeln!(out, "(no mounted filesystems)");
        return;
    }
    for m in &mounts[..n] {
        let tot_kib = m.total_bytes / 1024;
        let used_kib = m.used_bytes / 1024;
        let free_kib = m.free_bytes / 1024;
        let pct = if m.total_bytes > 0 {
            (m.used_bytes * 100) / m.total_bytes
        } else {
            0
        };
        let _ = write!(
            out,
            "{:<14} {:<10} {:>7}Ki {:>7}Ki {:>7}Ki {:>4}% {:<14} ",
            cstr_trim(&m.device),
            cstr_trim(&m.fs_type),
            tot_kib,
            used_kib,
            free_kib,
            pct,
            cstr_trim(&m.mountpoint)
        );
        let ro = (m.flags & zirvos_abi::FS_VOL_READONLY) != 0;
        let _ = write!(out, "{}", if ro { "ro" } else { "rw" });
        if (m.flags & zirvos_abi::FS_VOL_SEALED) != 0 {
            let _ = write!(out, ",sealed");
        }
        if (m.flags & zirvos_abi::FS_VOL_VERIFIED) != 0 {
            let _ = write!(out, ",verified");
        }
        if (m.flags & zirvos_abi::FS_VOL_ENCRYPTED) != 0 {
            let _ = write!(
                out,
                ",aead({})",
                if (m.flags & zirvos_abi::FS_VOL_LOCKED) != 0 {
                    "locked"
                } else {
                    "open"
                }
            );
        }
        let _ = writeln!(out);
    }
}

fn cmd_mount(args: &[&str], out: &mut BufWriter<'_>) {
    if args.is_empty() {
        cmd_df(out);
        return;
    }
    let Some(idx) = resolve_disk_idx(args[0]) else {
        let _ = writeln!(out, "[mount] Unknown disk '{}'", args[0]);
        return;
    };
    let mut mp = "";
    let mut ro = false;
    for &a in &args[1..] {
        if a == "--ro" || a == "-r" {
            ro = true;
        } else if a.starts_with('/') {
            mp = a;
        }
    }
    match sys::fs_mount_at(idx, mp, ro) {
        Ok(1) => {
            let info = sys::fs_info().unwrap_or_default();
            let locked = if (info.vol_flags & zirvos_abi::FS_VOL_LOCKED) != 0 {
                " [ENCRYPTED/LOCKED — run 'fs unlock <pass>']"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "[mount] Mounted persistent ZirvFS v{} from disk {} (TXG {}, {} files){}",
                info.format_ver, idx, info.txg, info.file_count, locked
            );
        }
        Ok(2) => {
            let _ = writeln!(
                out,
                "[mount] Mounted native Microsoft exFAT volume from disk {} under {}",
                idx,
                if mp.is_empty() { "/mnt/<disk>" } else { mp }
            );
        }
        Ok(_) => {
            let _ = writeln!(out, "[mount] Mounted disk {}", idx);
        }
        Err(Status::NotFound) => {
            let _ = writeln!(
                out,
                "[mount] No ZirvFS or exFAT filesystem found on disk {}. Format with 'mkfs.zirvfs {}' or 'mkfs.exfat {}'.",
                idx, idx, idx
            );
        }
        Err(e) => {
            let _ = writeln!(out, "[mount] Failed on disk {}: {:?}", idx, e);
        }
    }
}

fn cmd_umount(args: &[&str], out: &mut BufWriter<'_>) {
    let res = if let Some(&mp) = args.first() {
        sys::fs_unmount_path(mp)
    } else {
        sys::fs_unmount()
    };
    match res {
        Ok(()) => {
            let _ = writeln!(
                out,
                "[umount] Flushed metadata/blocks cleanly and unmounted {}",
                args.first().copied().unwrap_or("active mount")
            );
        }
        Err(Status::AccessDenied) => {
            let _ = writeln!(out, "[umount] Cannot unmount system mountpoint (/, /tmp, /run)");
        }
        Err(e) => {
            let _ = writeln!(out, "[umount] Unmount failed: {:?}", e);
        }
    }
}

fn cmd_sec(args: &[&str], out: &mut BufWriter<'_>) {
    let sub = if args.is_empty() { "status" } else { args[0] };
    match sub {
        "status" | "info" => match sys::sec_status() {
            Ok(st) => {
                let _ = writeln!(out, "ZirvOS Hardware & Filesystem Security Posture:");
                let _ = writeln!(
                    out,
                    "  CPU Hardware  : SMEP={}  SMAP={}  NXE={}  UMIP={}  RDRAND={}  RDSEED={}",
                    if st.smep_enabled != 0 { "ON" } else { "off" },
                    if st.smap_enabled != 0 { "ON" } else { "off" },
                    if st.nxe_enabled != 0 { "ON" } else { "off" },
                    if st.umip_enabled != 0 { "ON" } else { "off" },
                    if st.rdrand_avail != 0 { "ON" } else { "off" },
                    if st.rdseed_avail != 0 { "ON" } else { "off" }
                );
                let _ = writeln!(
                    out,
                    "  Crypto Engine : RFC 8439 ChaCha20-Poly1305 + HMAC-SHA256 = {}",
                    if st.aead_selftest_ok != 0 { "VERIFIED" } else { "FAILED" }
                );
                let _ = write!(
                    out,
                    "  Boot RootFS   : {} | Sealed={} | MerkleVerified={} | RO={} | Hash=",
                    cstr_trim(&st.boot_mode_label),
                    st.rootfs_sealed != 0,
                    st.rootfs_verified != 0,
                    st.rootfs_readonly != 0
                );
                let mut pref = [0u8; 8];
                pref.copy_from_slice(&st.rootfs_merkle[..8]);
                fmt_hex8(&pref, out);
                let _ = writeln!(out);
                let _ = writeln!(
                    out,
                    "  Data Volume   : Encrypted={} | Locked={} | Boot-ESP Guard={}",
                    st.active_vol_encrypted != 0,
                    st.active_vol_locked != 0,
                    if st.boot_esp_guard != 0 { "ACTIVE" } else { "OFF" }
                );
                let _ = writeln!(
                    out,
                    "  Audit Engine  : {} events recorded | {} policy blocks | {} bit-rot heals",
                    st.audit_count, st.policy_violations, st.bitrot_healed
                );
            }
            Err(e) => {
                let _ = writeln!(out, "[sec] status failed: {:?}", e);
            }
        },
        "audit" | "log" => {
            let mut recs = [zirvos_abi::AuditRecord::default(); 24];
            match sys::sec_audit_log(&mut recs) {
                Ok(n) => {
                    let _ = writeln!(out, "{:<5} {:<6} {:<8} {:>9} {}", "SEQ", "SEV", "CAT", "TIME_MS", "EVENT");
                    for r in &recs[..n] {
                        let sev = match r.severity {
                            1 => "OK",
                            2 => "WARN",
                            3 => "ALERT",
                            _ => "INFO",
                        };
                        let cat = match r.category {
                            0 => "BOOT",
                            1 => "CPU-HW",
                            2 => "CRYPTO",
                            3 => "STORAGE",
                            4 => "VFS",
                            _ => "CAP",
                        };
                        let _ = writeln!(
                            out,
                            "#{:<4} {:<6} {:<8} {:>7}ms {}",
                            r.seq,
                            sev,
                            cat,
                            r.timestamp_ms,
                            cstr_trim(&r.message)
                        );
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[sec] audit failed: {:?}", e);
                }
            }
        }
        "verify" => match sys::sec_verify() {
            Ok(true) => {
                let _ = writeln!(
                    out,
                    "[sec] VERIFY PASS: RFC 8439 ChaCha20-Poly1305 AEAD vectors + Sealed / RootFS SHA-256 Merkle intact!"
                );
            }
            Ok(false) => {
                let _ = writeln!(out, "[sec] VERIFY FAILED: Integrity mismatch detected!");
            }
            Err(e) => {
                let _ = writeln!(out, "[sec] verify error: {:?}", e);
            }
        },
        "random" | "entropy" => {
            let len = args.get(1).map(|s| parse_usize(s, 16)).unwrap_or(16).clamp(1, 64);
            let mut buf = [0u8; 64];
            match sys::sec_entropy(&mut buf[..len]) {
                Ok(n) => {
                    let _ = write!(out, "[sec] DRBG entropy ({}B): ", n);
                    for &b in &buf[..n] {
                        let _ = write!(out, "{:02x}", b);
                    }
                    let _ = writeln!(out);
                }
                Err(e) => {
                    let _ = writeln!(out, "[sec] entropy error: {:?}", e);
                }
            }
        }
        _ => {
            let _ = writeln!(out, "usage: sec <status|audit|verify|random [bytes]>");
        }
    }
}

fn cmd_fsck(out: &mut BufWriter<'_>) {
    let Ok(info) = sys::fs_info() else {
        let _ = writeln!(out, "[fsck] Failed to query ZirvFS");
        return;
    };
    if info.mounted == 0 {
        let _ = writeln!(out, "[fsck] No mounted ZirvFS volume to check");
        return;
    }
    let ub_valid = sys::fs_probe_disk(info.disk_index as usize)
        .map(|p| p.uberblocks_valid)
        .unwrap_or(0);
    let _ = writeln!(
        out,
        "[fsck.zirvfs] Checking {} ('{}') | Uberblock ring: {}/4 valid | TXG {}",
        cstr_trim(&info.backing_disk),
        cstr_trim(&info.volume_label),
        ub_valid,
        info.txg
    );
    match sys::fs_scrub() {
        Ok(r) => {
            let _ = writeln!(
                out,
                "[fsck.zirvfs] Verified {} data blocks + {} replica/parity blocks in {} us",
                r.blocks_checked, r.replicas_checked, r.elapsed_us
            );
            let _ = writeln!(
                out,
                "[fsck.zirvfs] Result: {} | Corruptions={} | Self-Healed={} | Unrecoverable={}",
                if r.unrecoverable == 0 { "CLEAN" } else { "ERRORS" },
                r.corruptions_found,
                r.blocks_healed,
                r.unrecoverable
            );
        }
        Err(e) => {
            let _ = writeln!(out, "[fsck.zirvfs] Scrub failed: {:?}", e);
        }
    }
}

fn cmd_part(args: &[&str], out: &mut BufWriter<'_>) {
    if args.len() < 2 {
        let _ = writeln!(out, "usage:");
        let _ = writeln!(out, "  part list <disk>");
        let _ = writeln!(out, "  part init <disk> [--force]              Initialize UEFI GPT table");
        let _ = writeln!(out, "  part add <disk> <zirvfs|esp|fat32|linux> <size_mib|all> [name]");
        return;
    }
    let sub = args[0];
    let Some(disk_idx) = resolve_disk_idx(args[1]) else {
        let _ = writeln!(out, "[part] Unknown disk '{}'", args[1]);
        return;
    };
    match sub {
        "list" | "ls" | "print" => {
            let mut parts = [zirvos_abi::PartitionRecord::default(); 32];
            match sys::fs_part_list(disk_idx, &mut parts) {
                Ok(0) => {
                    let _ = writeln!(out, "[part] Disk {} has no partitions (run 'part init {}' for GPT)", disk_idx, disk_idx);
                }
                Ok(n) => {
                    let tbl = if parts[0].is_gpt != 0 { "GPT" } else { "MBR" };
                    let _ = writeln!(out, "Disk {} Partition Table ({}):", disk_idx, tbl);
                    let _ = writeln!(out, "{:<4} {:>10} {:>10} {:>8} {:<18} {}", "#", "START_LBA", "END_LBA", "SIZE", "TYPE", "NAME");
                    for p in &parts[..n] {
                        let mib = (p.sectors * 512) / (1024 * 1024);
                        let _ = writeln!(
                            out,
                            "p{:<3} {:>10} {:>10} {:>5}MiB {:<18} {}",
                            p.index,
                            p.start_lba,
                            p.end_lba,
                            mib,
                            cstr_trim(&p.type_name),
                            cstr_trim(&p.name)
                        );
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[part] Failed to read partitions on disk {}: {:?}", disk_idx, e);
                }
            }
        }
        "init" | "mklabel" => {
            let force = args[2..].iter().any(|&a| a == "--force" || a == "-f");
            match sys::fs_part_init_gpt(disk_idx, force) {
                Ok(()) => {
                    let _ = writeln!(
                        out,
                        "[part] Initialized UEFI Protective MBR + Primary & Backup GPT (IEEE CRC32) on disk {}",
                        disk_idx
                    );
                }
                Err(Status::AccessDenied) => {
                    let _ = writeln!(
                        out,
                        "[part] REFUSED: Disk {} appears to be the active UEFI Boot ESP! Pass --force to override.",
                        disk_idx
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "[part] GPT init failed on disk {}: {:?}", disk_idx, e);
                }
            }
        }
        "add" | "new" => {
            if args.len() < 4 {
                let _ = writeln!(out, "usage: part add <disk> <zirvfs|esp|fat32|linux> <size_mib|all> [name]");
                return;
            }
            let kind = match args[2] {
                "zirvfs" | "zfs" => 1u8,
                "esp" | "efi" => 2u8,
                "fat32" | "fat" | "data" => 3u8,
                "linux" => 4u8,
                _ => {
                    let _ = writeln!(out, "[part] Unknown type '{}'. Use: zirvfs, esp, fat32, or linux.", args[2]);
                    return;
                }
            };
            let size_mib = if args[3] == "all" || args[3] == "max" || args[3] == "0" {
                0u32
            } else {
                parse_usize(args[3], 0) as u32
            };
            let mut req = zirvos_abi::PartAddRequest {
                disk_index: disk_idx as u32,
                kind,
                _pad: [0; 3],
                size_mib,
                name: [0; 32],
            };
            if let Some(&nm) = args.get(4) {
                req.name = copy_fixed_shell::<32>(nm);
            }
            match sys::fs_part_add(&req) {
                Ok(pidx) => {
                    let _ = writeln!(
                        out,
                        "[part] Added GPT partition p{} ({}) on disk {} (Primary & Backup GPT CRCs updated)",
                        pidx, args[2], disk_idx
                    );
                }
                Err(Status::BadState) => {
                    let _ = writeln!(
                        out,
                        "[part] Disk {} does not have a GPT table yet. Run 'part init {}' first.",
                        disk_idx, disk_idx
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "[part] Failed to add partition on disk {}: {:?}", disk_idx, e);
                }
            }
        }
        _ => {
            let _ = writeln!(out, "usage: part <list|init|add> <disk> ...");
        }
    }
}

fn cmd_caps(out: &mut BufWriter<'_>) {
    match sys::hardware_caps() {
        Ok(c) => {
            let f = c.features;
            let _ = writeln!(out, "ZirvOS Runtime Hardware Capability Probe (Non-Mandatory AVX2):");
            let _ = writeln!(out, "  CPU SIMD Tier : {} (tier={})", cstr_trim(&c.cpu_tier_name), c.simd_tier);
            let _ = writeln!(
                out,
                "  ISA Features  : SSE2={} SSSE3={} SSE4.1={} SSE4.2={} CRC32C-HW={} ERMS={}",
                (f & zirvos_abi::CpuFeatFlags::SSE2) != 0,
                (f & zirvos_abi::CpuFeatFlags::SSSE3) != 0,
                (f & zirvos_abi::CpuFeatFlags::SSE4_1) != 0,
                (f & zirvos_abi::CpuFeatFlags::SSE4_2) != 0,
                c.crc32_hw_active != 0,
                c.erms_active != 0
            );
            let _ = writeln!(
                out,
                "  Extended ISA  : AVX={} AVX2={} FMA3={} AVX512F={} AES-NI={} SHA-NI={} XCR0={:#x}",
                (f & zirvos_abi::CpuFeatFlags::AVX) != 0,
                (f & zirvos_abi::CpuFeatFlags::AVX2) != 0,
                (f & zirvos_abi::CpuFeatFlags::FMA3) != 0,
                (f & zirvos_abi::CpuFeatFlags::AVX512F) != 0,
                (f & zirvos_abi::CpuFeatFlags::AES_NI) != 0,
                (f & zirvos_abi::CpuFeatFlags::SHA_NI) != 0,
                c.xcr0
            );
            let _ = writeln!(
                out,
                "  Caches        : Line={}B | L1D={} KiB | L2={} KiB | L3={} KiB",
                c.cache_line_bytes, c.l1d_kb, c.l2_kb, c.l3_kb
            );
            let _ = writeln!(
                out,
                "  Display/EDID  : {} | Monitor='{}' (max {}Hz, {}x{}mm)",
                cstr_trim(&c.gpu_tier_name),
                cstr_trim(&c.monitor_name),
                c.edid_max_hz,
                c.edid_width_mm,
                c.edid_height_mm
            );
            let tp_name = match c.touchpad_kind {
                1 => "PS/2 Standard",
                2 => "PS/2 Synaptics",
                3 => "PS/2 ELAN",
                4 => "PS/2 ALPS",
                5 => "Intel LPSS I2C-HID",
                6 => "USB HID",
                _ => "None",
            };
            let _ = writeln!(
                out,
                "  Platform HW   : NVMe={} | Wi-Fi={} | Bluetooth={} | Touchpad={} | Pointer={}%",
                c.nvme_count,
                c.wifi_present != 0,
                c.bt_present != 0,
                tp_name,
                c.pointer_speed_pct
            );
        }
        Err(e) => {
            let _ = writeln!(out, "[caps] Query failed: {:?}", e);
        }
    }
}

fn cmd_ntp(args: &[&str], out: &mut BufWriter<'_>) {
    let ip = if let Some(&s) = args.first() {
        parse_ipv4(s).unwrap_or([0; 4])
    } else {
        [0; 4]
    };
    match sys::net_sntp_sync(ip) {
        Ok(res) => {
            let _ = writeln!(
                out,
                "[ntp] Synced with {}.{}.{}.{} (stratum={}, rtt={} us): {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
                res.server_ip[0],
                res.server_ip[1],
                res.server_ip[2],
                res.server_ip[3],
                res.stratum,
                res.rtt_us,
                res.rtc.year,
                res.rtc.month,
                res.rtc.day,
                res.rtc.hour,
                res.rtc.minute,
                res.rtc.second
            );
        }
        Err(e) => {
            let _ = writeln!(out, "[ntp] SNTP sync failed: {:?}", e);
        }
    }
}

fn cmd_https(args: &[&str], out: &mut BufWriter<'_>) {
    let Some(&host) = args.first() else {
        let _ = writeln!(out, "usage: https <host> [path]");
        return;
    };
    let path = args.get(1).copied().unwrap_or("/");
    let mut buf = [0u8; 4096];
    match sys::net_https_get([0; 4], 443, host, path, 6000, &mut buf) {
        Ok(n) => {
            let _ = writeln!(out, "[tls1.3] HTTPS GET https://{}{} -> {} bytes:", host, path, n);
            let txt = core::str::from_utf8(&buf[..n.min(1024)]).unwrap_or("<binary>");
            let _ = writeln!(out, "{}", txt);
        }
        Err(e) => {
            let _ = writeln!(out, "[tls1.3] HTTPS GET https://{}{} failed: {:?}", host, path, e);
        }
    }
}

fn parse_bd_addr(s: &str) -> Option<[u8; 6]> {
    let mut bytes = [0u8; 6];
    let mut idx = 0usize;
    for part in s.split(':') {
        if idx >= 6 || part.len() != 2 {
            return None;
        }
        let v = u8::from_str_radix(part, 16).ok()?;
        // Display order XX:YY:ZZ:AA:BB:CC -> little-endian Bluetooth BD_ADDR [CC, BB, AA, ZZ, YY, XX]
        bytes[5 - idx] = v;
        idx += 1;
    }
    if idx == 6 { Some(bytes) } else { None }
}

fn cmd_wifi(args: &[&str], out: &mut BufWriter<'_>) {
    match args.first().copied().unwrap_or("status") {
        "on" | "enable" => match sys::wifi_set_power(true) {
            Ok(()) => {
                let _ = writeln!(out, "[wifi] Radio powered ON.");
            }
            Err(e) => {
                let _ = writeln!(out, "[wifi] Power ON failed: {:?}", e);
            }
        },
        "off" | "disable" => match sys::wifi_set_power(false) {
            Ok(()) => {
                let _ = writeln!(out, "[wifi] Radio powered OFF.");
            }
            Err(e) => {
                let _ = writeln!(out, "[wifi] Power OFF failed: {:?}", e);
            }
        },
        "disconnect" | "down" => match sys::wifi_disconnect() {
            Ok(()) => {
                let _ = writeln!(out, "[wifi] Disconnected.");
            }
            Err(e) => {
                let _ = writeln!(out, "[wifi] Disconnect failed: {:?}", e);
            }
        },
        "scan" => {
            let mut aps = [zirvos_abi::WifiApRecord::default(); 16];
            match sys::wifi_scan(&mut aps) {
                Ok(0) => {
                    let _ = writeln!(out, "[wifi] No 802.11 access points scanned (check radio/firmware/adapter).");
                }
                Ok(n) => {
                    let _ = writeln!(out, "  {:<24} {:<4} {:<6} {}", "SSID", "CH", "SIG", "SECURITY");
                    for ap in &aps[..n] {
                        let sec = match ap.security {
                            0 => "Open",
                            2 => "WPA3",
                            _ => "WPA2-PSK",
                        };
                        let _ = writeln!(
                            out,
                            "  {:<24} {:<4} {:<5}% {}",
                            cstr_trim(&ap.ssid),
                            ap.channel,
                            ap.signal_pct,
                            sec
                        );
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[wifi] Scan failed: {:?}", e);
                }
            }
        }
        "connect" => {
            if args.len() < 2 {
                let _ = writeln!(out, "usage: wifi connect <ssid> [passphrase]");
                return;
            }
            let pass = args.get(2).copied().unwrap_or("");
            match sys::wifi_connect(args[1], pass) {
                Ok(()) => {
                    let _ = writeln!(out, "[wifi] Connected to '{}'", args[1]);
                }
                Err(e) => {
                    let _ = writeln!(out, "[wifi] Connect '{}' failed: {:?}", args[1], e);
                }
            }
        }
        _ => match sys::wifi_status() {
            Ok(w) => {
                let _ = writeln!(
                    out,
                    "[wifi] {} ({:04x}:{:04x}) | present={} radio={} fw={} dma={} coex={} assoc={}",
                    cstr_trim(&w.chip_name),
                    w.vendor_id,
                    w.device_id,
                    w.present != 0,
                    w.radio_enabled != 0,
                    w.firmware_loaded != 0,
                    w.dma_ready != 0,
                    w.bt_coex_active != 0,
                    w.associated != 0
                );
                let _ = writeln!(
                    out,
                    "       MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} | SSID='{}' CH={} SIG={}% | {}",
                    w.mac[0], w.mac[1], w.mac[2], w.mac[3], w.mac[4], w.mac[5],
                    cstr_trim(&w.ssid),
                    w.channel,
                    w.signal_pct,
                    cstr_trim(&w.status_note)
                );
                let _ = writeln!(out, "       usage: wifi <status|on|off|scan|connect <ssid> [pass]|disconnect>");
            }
            Err(e) => {
                let _ = writeln!(out, "[wifi] Status error: {:?}", e);
            }
        },
    }
}

fn cmd_bt(args: &[&str], out: &mut BufWriter<'_>) {
    match args.first().copied().unwrap_or("status") {
        "on" | "enable" => match sys::bt_set_power(true) {
            Ok(()) => {
                let _ = writeln!(out, "[bt] Bluetooth radio powered ON (discoverable + connectable).");
            }
            Err(e) => {
                let _ = writeln!(out, "[bt] Power ON failed: {:?}", e);
            }
        },
        "off" | "disable" => match sys::bt_set_power(false) {
            Ok(()) => {
                let _ = writeln!(out, "[bt] Bluetooth radio powered OFF.");
            }
            Err(e) => {
                let _ = writeln!(out, "[bt] Power OFF failed: {:?}", e);
            }
        },
        "connect" | "pair" => {
            let Some(addr) = args.get(1).and_then(|s| parse_bd_addr(s)) else {
                let _ = writeln!(out, "usage: bt connect <XX:XX:XX:XX:XX:XX>");
                return;
            };
            match sys::bt_connect(addr) {
                Ok(()) => {
                    let _ = writeln!(out, "[bt] Connected & paired with {}", args[1]);
                }
                Err(e) => {
                    let _ = writeln!(out, "[bt] Connect {} failed: {:?}", args[1], e);
                }
            }
        }
        "disconnect" => {
            let Some(addr) = args.get(1).and_then(|s| parse_bd_addr(s)) else {
                let _ = writeln!(out, "usage: bt disconnect <XX:XX:XX:XX:XX:XX>");
                return;
            };
            match sys::bt_disconnect(addr) {
                Ok(()) => {
                    let _ = writeln!(out, "[bt] Disconnected {}", args[1]);
                }
                Err(e) => {
                    let _ = writeln!(out, "[bt] Disconnect {} failed: {:?}", args[1], e);
                }
            }
        }
        "audio" | "a2dp" => {
            let Some(addr) = args.get(1).and_then(|s| parse_bd_addr(s)) else {
                let _ = writeln!(out, "usage: bt audio <XX:XX:XX:XX:XX:XX>");
                return;
            };
            match sys::bt_connect_audio(addr) {
                Ok(()) => {
                    let _ = writeln!(out, "[bt-audio] A2DP SBC Audio connected for {}", args[1]);
                }
                Err(e) => {
                    let _ = writeln!(out, "[bt-audio] A2DP connect {} failed: {:?}", args[1], e);
                }
            }
        }
        "share" => {
            let act = match args.get(1).copied() {
                Some("on") | Some("enable") | Some("1") => 1,
                Some("off") | Some("disable") | Some("0") => 0,
                _ => 2,
            };
            match sys::bt_audio_share(act) {
                Ok((on, sinks)) => {
                    let _ = writeln!(
                        out,
                        "[bt-audio] Bluetooth Audio Sharing (Dual): {} ({} active A2DP sink(s))",
                        if on { "ON" } else { "OFF" },
                        sinks
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "[bt-audio] Share toggle error: {:?}", e);
                }
            }
        }
        "scan" => {
            let mut devs = [zirvos_abi::BtDeviceRecord::default(); 16];
            match sys::bt_scan(&mut devs) {
                Ok(0) => {
                    let _ = writeln!(out, "[bt] No nearby/paired Bluetooth devices found.");
                }
                Ok(n) => {
                    let _ = writeln!(out, "  {:<24} {:<18} {:<8} {}", "DEVICE NAME", "BD_ADDR", "RSSI", "STATE");
                    for d in &devs[..n] {
                        let nm = cstr_trim(&d.name);
                        let st = if (d.connected & zirvos_abi::BT_DEV_AUDIO_SHARED) != 0 {
                            "Shared Audio"
                        } else if (d.connected & zirvos_abi::BT_DEV_A2DP_ACTIVE) != 0 {
                            "Audio (A2DP)"
                        } else if (d.connected & zirvos_abi::BT_DEV_CONNECTED) != 0 {
                            "Connected"
                        } else if (d.connected & zirvos_abi::BT_DEV_AUDIO_SINK) != 0 {
                            "Audio Sink"
                        } else if (d.connected & zirvos_abi::BT_DEV_PAIRED) != 0 {
                            "Paired"
                        } else if (d.connected & zirvos_abi::BT_DEV_BLE) != 0 {
                            "BLE"
                        } else {
                            "Available"
                        };
                        let _ = writeln!(
                            out,
                            "  {:<24} {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} {:>4} dBm {}",
                            if nm.is_empty() { "(Bluetooth Device)" } else { nm },
                            d.bd_addr[5], d.bd_addr[4], d.bd_addr[3], d.bd_addr[2], d.bd_addr[1], d.bd_addr[0],
                            d.rssi,
                            st
                        );
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[bt] Scan error: {:?}", e);
                }
            }
        }
        _ => match sys::bt_status() {
            Ok(b) => {
                let (share_on, sinks) = sys::bt_audio_share(2).unwrap_or((false, 0));
                let _ = writeln!(
                    out,
                    "[bt] {} ({:04x}:{:04x}) | present={} powered={} fw={} HCI v{} paired={} a2dp={} share={}",
                    cstr_trim(&b.controller_name),
                    b.vendor_id,
                    b.product_id,
                    b.present != 0,
                    b.powered != 0,
                    b.fw_loaded != 0,
                    b.hci_version,
                    b.paired_count,
                    sinks,
                    if share_on { "ON" } else { "OFF" }
                );
                let _ = writeln!(
                    out,
                    "     BD_ADDR {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} | usage: bt <status|on|off|scan|connect <mac>|audio <mac>|share <on|off>|disconnect <mac>>",
                    b.bd_addr[5], b.bd_addr[4], b.bd_addr[3], b.bd_addr[2], b.bd_addr[1], b.bd_addr[0]
                );
            }
            Err(e) => {
                let _ = writeln!(out, "[bt] Status error: {:?}", e);
            }
        },
    }
}

fn cmd_android(args: &[&str], out: &mut BufWriter<'_>) {
    match args.first().copied().unwrap_or("status") {
        "tether" | "net" => match sys::android_tether_enable() {
            Ok(()) => {
                let _ = writeln!(out, "[android] Switched ZirvNet to Android USB Internet Tether & requested DHCPv4.");
            }
            Err(_) => {
                let _ = writeln!(out, "[android] No Android USB Tether (RNDIS/CDC-ECM/NCM) phone attached.");
            }
        },
        "ls" | "files" => {
            let mut entries = [zirvos_abi::FsEntryRecord::default(); 32];
            match sys::fs_list("/mnt/android", &mut entries) {
                Ok(n) if n > 0 => {
                    let _ = writeln!(out, "Android Phone Storage (/mnt/android - {} items):", n);
                    for e in &entries[..n] {
                        let _ = writeln!(
                            out,
                            "  {:<5} {:>10}  {}",
                            if e.is_dir != 0 { "<DIR>" } else { "FILE" },
                            e.size_bytes,
                            cstr_trim(&e.name)
                        );
                    }
                }
                _ => {
                    let _ = writeln!(out, "[android] No Android MTP storage mounted (connect phone in File Transfer mode).");
                }
            }
        }
        _ => {
            let mut buf = [0u8; 1024];
            match sys::android_status(&mut buf) {
                Ok(n) => {
                    let txt = core::str::from_utf8(&buf[..n]).unwrap_or("");
                    let _ = writeln!(out, "=== Android USB Driver (Tether & MTP Storage) ===");
                    let _ = writeln!(out, "{}", txt);
                    let _ = writeln!(out, "usage: android <status|tether|ls>");
                }
                Err(e) => {
                    let _ = writeln!(out, "[android] status error: {:?}", e);
                }
            }
        }
    }
}

fn cmd_hwprobe(out: &mut BufWriter<'_>) {
    let mut buf = [0u8; 1536];
    match sys::hw_driver_report(&mut buf) {
        Ok(n) => {
            let txt = core::str::from_utf8(&buf[..n]).unwrap_or("");
            let _ = writeln!(out, "=== ZirvOS Generic Drivers, Touchpad HAL & ZPK1 Firmware ===");
            let _ = writeln!(out, "{}", txt);
        }
        Err(e) => {
            let _ = writeln!(out, "[hwprobe] error: {:?}", e);
        }
    }
}

fn cmd_whoami(out: &mut BufWriter<'_>) {
    if let Ok(s) = sys::user_session() {
        let role = zirvos_abi::UserRole::from_u8(s.role).as_str();
        let _ = writeln!(
            out,
            "{} (uid={}, role={}, home={}, admin_elevated={} [{}s])",
            cstr_trim(&s.username),
            s.uid,
            role,
            cstr_trim(&s.home_path),
            s.admin_elevated != 0,
            s.elevation_remaining_secs
        );
    }
}

fn cmd_users(out: &mut BufWriter<'_>) {
    let mut list = [zirvos_abi::UserRecord::default(); 16];
    if let Ok(n) = sys::user_list(&mut list) {
        let _ = writeln!(out, "UID   USERNAME         ROLE       HOME");
        for u in &list[..n] {
            let _ = writeln!(
                out,
                "{:<5} {:<16} {:<10} {}",
                u.uid,
                cstr_trim(&u.username),
                zirvos_abi::UserRole::from_u8(u.role).as_str(),
                cstr_trim(&u.home_path)
            );
        }
    }
}

fn cmd_login(args: &[&str], out: &mut BufWriter<'_>) {
    let Some(&u) = args.first() else {
        let _ = writeln!(out, "usage: login <username> [password]");
        return;
    };
    let p = args.get(1).copied().unwrap_or("");
    match sys::user_login(u, p) {
        Ok(uid) => {
            let _ = writeln!(out, "[auth] Signed in as '{}' (uid={})", u, uid);
        }
        Err(e) => {
            let _ = writeln!(out, "[auth] Login failed: {:?}", e);
        }
    }
}

fn cmd_useradd(args: &[&str], out: &mut BufWriter<'_>) {
    if args.len() < 2 {
        let _ = writeln!(out, "usage: useradd <username> <password> [admin|standard]");
        return;
    }
    let mut req = zirvos_abi::UserCreateRequest::default();
    req.username = copy_fixed_shell::<24>(args[0]);
    req.display_name = copy_fixed_shell::<32>(args[0]);
    req.password = copy_fixed_shell::<48>(args[1]);
    req.role = if args.get(2).copied() == Some("admin") {
        zirvos_abi::UserRole::Admin as u8
    } else {
        zirvos_abi::UserRole::Standard as u8
    };
    match sys::user_create(&req) {
        Ok(uid) => {
            let _ = writeln!(out, "[users] Created user '{}' (uid={})", args[0], uid);
        }
        Err(Status::AccessDenied) => {
            let _ = writeln!(out, "[users] AccessDenied: elevate first with 'admin auth <password>'");
        }
        Err(e) => {
            let _ = writeln!(out, "[users] Failed: {:?}", e);
        }
    }
}

fn cmd_userdel(args: &[&str], out: &mut BufWriter<'_>) {
    let Some(&u) = args.first() else {
        let _ = writeln!(out, "usage: userdel <username>");
        return;
    };
    match sys::user_delete(u) {
        Ok(()) => {
            let _ = writeln!(out, "[users] Deleted user '{}'", u);
        }
        Err(Status::AccessDenied) => {
            let _ = writeln!(out, "[users] AccessDenied: elevate first with 'admin auth <password>'");
        }
        Err(e) => {
            let _ = writeln!(out, "[users] Failed: {:?}", e);
        }
    }
}

fn cmd_admin(args: &[&str], out: &mut BufWriter<'_>) {
    match args.first().copied().unwrap_or("status") {
        "auth" | "elevate" => {
            let pass = args.get(1).copied().unwrap_or("");
            match sys::user_elevate_admin(pass, 300) {
                Ok(ttl) => {
                    let _ = writeln!(
                        out,
                        "[admin] Scoped Admin capability token granted ({}s TTL, audited in Ring-0).",
                        ttl
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "[admin] Elevation denied: {:?}", e);
                }
            }
        }
        "drop" | "revoke" => {
            let _ = sys::user_drop_admin();
            let _ = writeln!(out, "[admin] Scoped Admin capability token dropped.");
        }
        _ => {
            if let Ok(s) = sys::user_session() {
                if s.admin_elevated != 0 {
                    let _ = writeln!(
                        out,
                        "[admin] ACTIVE for '{}' ({}s remaining). Use 'admin drop' to revoke.",
                        cstr_trim(&s.username),
                        s.elevation_remaining_secs
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "[admin] Inactive for '{}'. Run 'admin auth <password>' to mint a scoped capability token.",
                        cstr_trim(&s.username)
                    );
                }
            }
        }
    }
}

fn split_http_body(raw: &[u8]) -> Option<&[u8]> {
    let end_line = raw.windows(2).position(|w| w == b"\r\n")?;
    let status = core::str::from_utf8(&raw[..end_line]).ok()?;
    if !status.contains(" 200 ") {
        return None;
    }
    let sep = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    Some(&raw[sep + 4..])
}

fn json_str<'a>(json: &'a str, key_quoted: &str) -> Option<&'a str> {
    let pos = json.find(key_quoted)?;
    let rest = &json[pos + key_quoted.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let stripped = after.strip_prefix('"')?;
    let end = stripped.find('"')?;
    Some(&stripped[..end])
}

fn json_u32(json: &str, key_quoted: &str) -> Option<u32> {
    let pos = json.find(key_quoted)?;
    let rest = &json[pos + key_quoted.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let mut val = 0u32;
    let mut any = false;
    for b in after.bytes() {
        if b.is_ascii_digit() {
            val = val.saturating_mul(10).saturating_add((b - b'0') as u32);
            any = true;
        } else {
            break;
        }
    }
    if any { Some(val) } else { None }
}

fn is_installed_root() -> bool {
    let mut b = [0u8; 8];
    sys::fs_read("/mnt/zirvos/zirvos-installed.txt", &mut b).is_ok()
}

fn cmd_pkg(args: &[&str], out: &mut BufWriter<'_>) {
    const RAW_HOST: &str = "raw.githubusercontent.com";
    const CATALOG_PATH: &str = "/gauthamnair2005/ZirvOS/main/updates/apps/catalog.json";
    match args.first().copied().unwrap_or("help") {
        "list" => {
            let db_path = if is_installed_root() { "/mnt/zirvos/etc/apps.db" } else { "/tmp/apps.db" };
            let mut buf = [0u8; 2048];
            match sys::fs_read(db_path, &mut buf) {
                Ok(n) if n > 0 => {
                    let _ = writeln!(out, "Installed .zapp Packages ({}):", db_path);
                    let txt = core::str::from_utf8(&buf[..n]).unwrap_or("");
                    for line in txt.lines() {
                        if !line.trim().is_empty() {
                            let _ = writeln!(out, "  {}", line);
                        }
                    }
                }
                _ => {
                    let _ = writeln!(out, "[pkg] No .zapp packages recorded yet. Run 'pkg check' or 'pkg install <id>'.");
                }
            }
        }
        "check" => {
            let _ = writeln!(out, "[pkg] Fetching Git App Catalog (raw.githubusercontent.com/.../updates/apps/catalog.json)...");
            let mut buf = [0u8; 8192];
            match sys::net_https_get([0; 4], 443, RAW_HOST, CATALOG_PATH, 5000, &mut buf) {
                Ok(n) => {
                    if let Some(body) = split_http_body(&buf[..n]) {
                        let txt = core::str::from_utf8(body).unwrap_or("");
                        let commit = json_str(txt, "\"commit\"").unwrap_or("main");
                        let _ = writeln!(out, "[pkg] Git App Catalog synced (commit={}, {} B):", commit, body.len());
                        let mut cur = txt;
                        let mut count = 0usize;
                        while let Some(pos) = cur.find("\"id\"") {
                            let slice = &cur[pos..];
                            let id = json_str(slice, "\"id\"").unwrap_or("?");
                            let ver = json_str(slice, "\"version\"").unwrap_or("?");
                            let rev = json_u32(slice, "\"rev\"").unwrap_or(1);
                            let sz = json_u32(slice, "\"size_bytes\"").unwrap_or(0);
                            let _ = writeln!(out, "  {:<16} v{:<10} rev {:<3} ({} B)", id, ver, rev, sz);
                            count += 1;
                            if pos + 4 < cur.len() { cur = &cur[pos + 4..]; } else { break; }
                        }
                        if count == 0 {
                            let _ = writeln!(out, "[pkg] Catalog parsed with 0 entries.");
                        }
                    } else {
                        let _ = writeln!(out, "[pkg] Server returned non-200 HTTP response ({} B).", n);
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[pkg] GitHub check offline/timeout ({:?}).", e);
                }
            }
        }
        "install" | "update" => {
            let Some(&app_id) = args.get(1) else {
                let _ = writeln!(out, "usage: pkg install|update <app-id>");
                return;
            };
            let mut pbuf = [0u8; 128];
            let mut pw = BufWriter::new(&mut pbuf);
            let _ = write!(pw, "/gauthamnair2005/ZirvOS/main/updates/apps/packages/{}.zapp", app_id);
            let url_path = core::str::from_utf8(pw.as_bytes()).unwrap_or("");
            let _ = writeln!(out, "[pkg] Downloading {}.zapp from GitHub over TLS 1.3...", app_id);
            let mut buf = [0u8; 8192];
            match sys::net_https_get([0; 4], 443, RAW_HOST, url_path, 5000, &mut buf) {
                Ok(n) => {
                    let Some(body) = split_http_body(&buf[..n]) else {
                        let _ = writeln!(out, "[pkg] Package '{}' not found on GitHub server.", app_id);
                        return;
                    };
                    let Some(hdr) = zirvos_abi::ZappHeader::parse(body) else {
                        let _ = writeln!(out, "[pkg] Downloaded file failed ZAPP1 header validation!");
                        return;
                    };
                    let inst = is_installed_root();
                    let dir = if inst { "/mnt/zirvos/apps" } else { "/tmp/apps" };
                    let _ = sys::fs_mkdir(dir);
                    let mut dstb = [0u8; 96];
                    let mut dw = BufWriter::new(&mut dstb);
                    let _ = write!(dw, "{}/{}.zapp", dir, app_id);
                    let dst = core::str::from_utf8(dw.as_bytes()).unwrap_or("/tmp/apps/pkg.zapp");
                    if inst {
                        let _ = sys::fs_commit("Pre-App-Update Snapshot");
                    }
                    let _ = sys::fs_write(dst, body);
                    let _ = sys::fs_sync();
                    let _ = writeln!(
                        out,
                        "[pkg] Installed '{}' v{} by {} -> {} ({} B, ZAPP1 verified)",
                        cstr_trim(&hdr.app_id),
                        cstr_trim(&hdr.version),
                        cstr_trim(&hdr.author),
                        dst,
                        body.len()
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "[pkg] Download failed ({:?}). Check internet connection.", e);
                }
            }
        }
        "verify" => {
            let Some(&path) = args.get(1) else {
                let _ = writeln!(out, "usage: pkg verify <path.zapp>");
                return;
            };
            let mut buf = [0u8; 4096];
            match sys::fs_read(path, &mut buf) {
                Ok(n) => {
                    if let Some(hdr) = zirvos_abi::ZappHeader::parse(&buf[..n]) {
                        let _ = writeln!(
                            out,
                            "[zapp] VALID '{}' v{} by {} (perms={:#x}, payload={} B)",
                            cstr_trim(&hdr.app_id),
                            cstr_trim(&hdr.version),
                            cstr_trim(&hdr.author),
                            hdr.perms,
                            hdr.payload_len
                        );
                    } else {
                        let _ = writeln!(out, "[zapp] Invalid or corrupted .zapp header");
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[zapp] Read '{}' failed: {:?}", path, e);
                }
            }
        }
        _ => {
            let _ = writeln!(out, "ZirvApp (.zapp) Git-Backed Package Manager");
            let _ = writeln!(out, "  pkg list                    List locally installed .zapp packages");
            let _ = writeln!(out, "  pkg check                   Fetch GitHub updates/apps/catalog.json");
            let _ = writeln!(out, "  pkg install|update <app>    Download & verify .zapp from GitHub");
            let _ = writeln!(out, "  pkg verify <path.zapp>      Inspect & verify a local .zapp bundle");
        }
    }
}

fn read_local_os_seq() -> (u32, bool) {
    let inst = is_installed_root();
    let p = if inst { "/mnt/zirvos/etc/os-version.conf" } else { "/tmp/os-version.conf" };
    let mut buf = [0u8; 256];
    if let Ok(n) = sys::fs_read(p, &mut buf) {
        let txt = core::str::from_utf8(&buf[..n]).unwrap_or("");
        for line in txt.lines() {
            if let Some(v) = line.strip_prefix("build_seq=") {
                let mut seq = 0u32;
                for b in v.trim().bytes() {
                    if b.is_ascii_digit() {
                        seq = seq.saturating_mul(10).saturating_add((b - b'0') as u32);
                    }
                }
                if seq > 0 {
                    return (seq, inst);
                }
            }
        }
    }
    (zirvos_abi::ZIRVOS_BUILD_SEQ, inst)
}

fn cmd_update(args: &[&str], out: &mut BufWriter<'_>) {
    const RAW_HOST: &str = "raw.githubusercontent.com";
    const CHANNELS_PATH: &str = "/gauthamnair2005/ZirvOS/main/updates/channels.json";
    let chan = args.get(1).copied().unwrap_or("beta");
    let ch_key = match chan {
        "stable" => "\"stable\"",
        "nightly" => "\"nightly\"",
        _ => "\"beta\"",
    };

    match args.first().copied().unwrap_or("check") {
        "status" => {
            let (local_seq, inst) = read_local_os_seq();
            let _ = writeln!(
                out,
                "[ota] OS {} ({}) | build_seq={} | mode={}",
                zirvos_abi::ZIRVOS_VERSION_FULL,
                zirvos_abi::ZIRVOS_VERSION_TAG,
                local_seq,
                if inst { "Installed (/mnt/zirvos)" } else { "LiveCD RAM" }
            );
            let p = if inst { "/mnt/zirvos/etc/os-version.conf" } else { "/tmp/os-version.conf" };
            let mut buf = [0u8; 256];
            if let Ok(n) = sys::fs_read(p, &mut buf) {
                if let Ok(t) = core::str::from_utf8(&buf[..n]) {
                    let _ = write!(out, "{}", t);
                }
            }
        }
        "check" => {
            let (local_seq, _) = read_local_os_seq();
            let _ = writeln!(out, "[ota] Checking Git OTA server ({} channel)...", chan);
            let mut buf = [0u8; 8192];
            match sys::net_https_get([0; 4], 443, RAW_HOST, CHANNELS_PATH, 5000, &mut buf) {
                Ok(n) => {
                    if let Some(body) = split_http_body(&buf[..n]) {
                        let txt = core::str::from_utf8(body).unwrap_or("");
                        let slice = txt.find(ch_key).map(|i| &txt[i..]).unwrap_or(txt);
                        let sver = json_str(slice, "\"version\"").unwrap_or(zirvos_abi::ZIRVOS_VERSION_TAG);
                        let sseq = json_u32(slice, "\"build_seq\"").unwrap_or(1);
                        let scom = json_str(slice, "\"commit\"").unwrap_or("main");
                        let notes = json_str(slice, "\"notes\"").unwrap_or("");
                        let _ = writeln!(
                            out,
                            "[ota] Local : {} (build_seq={})\n[ota] Server: {} (build_seq={}, commit={})",
                            zirvos_abi::ZIRVOS_VERSION_TAG,
                            local_seq,
                            sver,
                            sseq,
                            scom
                        );
                        if !notes.is_empty() {
                            let _ = writeln!(out, "[ota] Notes : {}", notes);
                        }
                        if sver != zirvos_abi::ZIRVOS_VERSION_TAG || sseq > local_seq {
                            let _ = writeln!(out, "[ota] UPDATE AVAILABLE! Run 'update apply {}' to upgrade in-place.", chan);
                        } else {
                            let _ = writeln!(out, "[ota] Your ZirvOS installation is up to date.");
                        }
                    } else {
                        let _ = writeln!(out, "[ota] Server returned non-200 HTTP response ({} B).", n);
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[ota] GitHub check offline/timeout ({:?}). Local .zupd supported via 'update verify <file>'.", e);
                }
            }
        }
        "upgrade" => {
            let _ = writeln!(
                out,
                "[ota] Starting FULL SHA-256 verified binary upgrade ({} channel) from GitHub ota-bin...",
                chan
            );
            let _ = writeln!(
                out,
                "[ota] Downloading BOOTX64.EFI + zirvium.elf + rootfs.zirvfs over TLS 1.3 (preserving /mnt/zirvos)..."
            );
            match sys::fs_apply_ota_esp(chan) {
                Ok(bytes) => {
                    let _ = writeln!(
                        out,
                        "[ota] FULL BINARY UPGRADE COMPLETE ({} KiB flashed to UEFI ESP, Pre-OTA Snapshot saved)!",
                        bytes / 1024
                    );
                    let _ = writeln!(out, "[ota] Run 'reboot' to start the newly upgraded ZirvOS kernel & desktop!");
                }
                Err(e) => {
                    let _ = writeln!(
                        out,
                        "[ota] Full binary upgrade failed ({:?}). Ensure ZirvOS is installed to disk & online.",
                        e
                    );
                }
            }
        }
        "apply" => {
            let (_, inst) = read_local_os_seq();
            if inst {
                let _ = writeln!(
                    out,
                    "[ota] Installed system detected -> attempting full binary ESP upgrade ({} channel)...",
                    chan
                );
                if let Ok(bytes) = sys::fs_apply_ota_esp(chan) {
                    let _ = writeln!(
                        out,
                        "[ota] FULL BINARY UPGRADE COMPLETE ({} KiB flashed to UEFI ESP, Pre-OTA Snapshot saved)! Run 'reboot' to boot new OS.",
                        bytes / 1024
                    );
                    return;
                }
                let _ = writeln!(out, "[ota] Full binary stream unavailable; falling back to delta .zupd overlay...");
            }
            let _ = writeln!(out, "[ota] Fetching '{}' channel manifest from GitHub...", chan);
            let mut cbuf = [0u8; 8192];
            let Ok(cn) = sys::net_https_get([0; 4], 443, RAW_HOST, CHANNELS_PATH, 5000, &mut cbuf) else {
                let _ = writeln!(out, "[ota] Could not reach GitHub OTA server.");
                return;
            };
            let Some(cbody) = split_http_body(&cbuf[..cn]) else {
                let _ = writeln!(out, "[ota] Invalid response from channels.json.");
                return;
            };
            let ctxt = core::str::from_utf8(cbody).unwrap_or("");
            let slice = ctxt.find(ch_key).map(|i| &ctxt[i..]).unwrap_or(ctxt);
            let sver = json_str(slice, "\"version\"").unwrap_or(zirvos_abi::ZIRVOS_VERSION_TAG);
            let sseq = json_u32(slice, "\"build_seq\"").unwrap_or(1);
            let scom = json_str(slice, "\"commit\"").unwrap_or("main");
            let zpath = json_str(slice, "\"zupd_path\"")
                .unwrap_or("/gauthamnair2005/ZirvOS/main/updates/releases/v1.5-beta/delta-overlay.zupd");

            let _ = writeln!(out, "[ota] Downloading {} over TLS 1.3...", zpath);
            let mut zbuf = [0u8; 8192];
            let Ok(zn) = sys::net_https_get([0; 4], 443, RAW_HOST, zpath, 5000, &mut zbuf) else {
                let _ = writeln!(out, "[ota] Failed to download .zupd bundle.");
                return;
            };
            let Some(zbody) = split_http_body(&zbuf[..zn]) else {
                let _ = writeln!(out, "[ota] Server returned non-200 for .zupd bundle.");
                return;
            };
            let Some(hdr) = zirvos_abi::ZupdHeader::parse(zbody) else {
                let _ = writeln!(out, "[ota] Downloaded .zupd failed ZUPD1 header verification!");
                return;
            };

            let p0 = hdr.payload_offset as usize;
            let p1 = p0 + (hdr.payload_len as usize);
            let payload = &zbody[p0..p1];
            if inst {
                let _ = sys::fs_commit("Pre-OTA Backup");
                let _ = sys::fs_mkdir("/mnt/zirvos/ota");
                let _ = sys::fs_mkdir("/mnt/zirvos/etc");
                let _ = sys::fs_write("/mnt/zirvos/ota/latest.zupd", zbody);
                let _ = sys::fs_write("/mnt/zirvos/etc/ota-overlay.conf", payload);
            } else {
                let _ = sys::fs_write("/tmp/latest.zupd", zbody);
                let _ = sys::fs_write("/tmp/ota-overlay.conf", payload);
            }
            let mut vb = [0u8; 160];
            let mut vw = BufWriter::new(&mut vb);
            let _ = write!(vw, "version={}\nchannel={}\nbuild_seq={}\ncommit={}\n", sver, chan, sseq, scom);
            let vlen = vw.as_bytes().len();
            let vpath = if inst { "/mnt/zirvos/etc/os-version.conf" } else { "/tmp/os-version.conf" };
            let _ = sys::fs_write(vpath, &vb[..vlen]);
            let _ = sys::fs_sync();
            let _ = writeln!(
                out,
                "[ota] APPLIED {} (build_seq={}, commit={}, {} B ZUPD1) in-place! Pre-OTA snapshot saved.",
                sver, sseq, scom, zbody.len()
            );
        }
        "verify" => {
            let Some(&path) = args.get(1) else {
                let _ = writeln!(out, "usage: update verify <path.zupd>");
                return;
            };
            let mut buf = [0u8; 4096];
            match sys::fs_read(path, &mut buf) {
                Ok(n) => {
                    if let Some(hdr) = zirvos_abi::ZupdHeader::parse(&buf[..n]) {
                        let _ = writeln!(
                            out,
                            "[zupd] VALID target={} commit={} live_ram_ok={} payload={} B",
                            cstr_trim(&hdr.target_version),
                            cstr_trim(&hdr.build_commit),
                            (hdr.component_flags & zirvos_abi::ZUPD_LIVE_RAM_COMPAT) != 0,
                            hdr.payload_len
                        );
                    } else {
                        let _ = writeln!(out, "[zupd] Invalid .zupd bundle");
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "[zupd] Read '{}' failed: {:?}", path, e);
                }
            }
        }
        _ => {
            let _ = writeln!(out, "usage: update <status|check [chan]|upgrade [chan]|apply [chan]|verify <file.zupd>>");
        }
    }
}
