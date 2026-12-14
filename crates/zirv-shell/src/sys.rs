//! Raw x86_64 Ring-3 Zirvium `SYSCALL` wrappers for ZirvShell.

#![allow(dead_code)]

use core::arch::asm;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{
    ChannelMessageInfo, DeviceRecord, DiskRecord, DisplayMode, DriverRecord, GpuInfo, Handle,
    KeyEvent, MouseState, PowerAction, Rights, RtcTime, StoreEntryInfo, StoreOp, Syscall, SysInfo,
    TaskRecord, VmoMapFlags,
};

#[inline(always)]
fn raw_syscall6(
    num: Syscall,
    a0: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
) -> (Status, u64) {
    let status_raw: i64;
    let ret_val: u64;
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") (num as u64) => status_raw,
            in("rdi") a0,
            in("rsi") a1,
            inlateout("rdx") a2 => ret_val,
            in("r10") a3,
            in("r8") a4,
            in("r9") a5,
            out("rcx") _,
            out("r11") _,
            options(nostack)
        );
    }
    (Status::from_i64(status_raw), ret_val)
}

#[inline]
fn to_result(pair: (Status, u64)) -> KResult<u64> {
    if pair.0.is_ok() {
        Ok(pair.1)
    } else {
        Err(pair.0)
    }
}

pub fn write_str(s: &str) {
    let bytes = s.as_bytes();
    let mut off = 0;
    while off < bytes.len() {
        let chunk = (bytes.len() - off).min(2048);
        let _ = raw_syscall6(
            Syscall::DebugWrite,
            unsafe { bytes.as_ptr().add(off) as u64 },
            chunk as u64,
            0,
            0,
            0,
            0,
        );
        off += chunk;
    }
}

pub fn clock_monotonic() -> u64 {
    raw_syscall6(Syscall::ClockMonotonic, 0, 0, 0, 0, 0, 0).1
}

pub fn thread_sleep(ns: u64) {
    let _ = raw_syscall6(Syscall::ThreadSleep, ns, 0, 0, 0, 0, 0);
}

pub fn thread_exit(code: i64) -> ! {
    let _ = raw_syscall6(Syscall::ThreadExit, code as u64, 0, 0, 0, 0, 0);
    loop {}
}

pub fn console_read_key(blocking: bool) -> KResult<KeyEvent> {
    let mut ev = KeyEvent::default();
    to_result(raw_syscall6(
        Syscall::ConsoleReadKey,
        &mut ev as *mut KeyEvent as u64,
        if blocking { 1 } else { 0 },
        0,
        0,
        0,
        0,
    ))?;
    Ok(ev)
}

pub fn console_clear() {
    let _ = raw_syscall6(Syscall::ConsoleClear, 0, 0, 0, 0, 0, 0);
}

pub fn input_read_mouse() -> KResult<MouseState> {
    let mut st = MouseState::default();
    to_result(raw_syscall6(
        Syscall::InputReadMouse,
        &mut st as *mut MouseState as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(st)
}

pub fn fb_takeover(enable: bool) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FbTakeover,
        if enable { 1 } else { 0 },
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fb_present(
    vmo: Handle,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    src_stride_px: u32,
) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FbPresent,
        vmo.raw() as u64,
        x as u64,
        y as u64,
        w as u64,
        h as u64,
        src_stride_px as u64,
    ))?;
    Ok(())
}

pub fn handle_close(h: Handle) -> KResult<()> {
    to_result(raw_syscall6(Syscall::HandleClose, h.raw() as u64, 0, 0, 0, 0, 0))?;
    Ok(())
}

pub fn handle_duplicate(h: Handle, mask: Rights) -> KResult<Handle> {
    let raw = to_result(raw_syscall6(
        Syscall::HandleDuplicate,
        h.raw() as u64,
        mask.bits() as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(Handle::from_raw(raw as u32))
}

pub fn pipe_create(capacity: usize) -> KResult<(Handle, Handle)> {
    let mut pair = [0u32; 2];
    to_result(raw_syscall6(
        Syscall::PipeCreate,
        pair.as_mut_ptr() as u64,
        capacity as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok((Handle::from_raw(pair[0]), Handle::from_raw(pair[1])))
}

pub fn pipe_write(h: Handle, data: &[u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::PipeWrite,
        h.raw() as u64,
        data.as_ptr() as u64,
        data.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn pipe_read(h: Handle, dst: &mut [u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::PipeRead,
        h.raw() as u64,
        dst.as_mut_ptr() as u64,
        dst.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn channel_create() -> KResult<(Handle, Handle)> {
    let mut pair = [0u32; 2];
    to_result(raw_syscall6(
        Syscall::ChannelCreate,
        pair.as_mut_ptr() as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok((Handle::from_raw(pair[0]), Handle::from_raw(pair[1])))
}

pub fn channel_send(ch: Handle, bytes: &[u8], handles: &[Handle]) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::ChannelSend,
        ch.raw() as u64,
        bytes.as_ptr() as u64,
        bytes.len() as u64,
        handles.as_ptr() as u64,
        handles.len() as u64,
        0,
    ))?;
    Ok(())
}

pub fn channel_recv(
    ch: Handle,
    bytes: &mut [u8],
    handles: &mut [Handle],
) -> KResult<ChannelMessageInfo> {
    let mut info = ChannelMessageInfo::default();
    to_result(raw_syscall6(
        Syscall::ChannelRecv,
        ch.raw() as u64,
        bytes.as_mut_ptr() as u64,
        bytes.len() as u64,
        handles.as_mut_ptr() as u64,
        handles.len() as u64,
        &mut info as *mut ChannelMessageInfo as u64,
    ))?;
    Ok(info)
}

pub fn vmo_create(size: u64) -> KResult<Handle> {
    let raw = to_result(raw_syscall6(Syscall::VmoCreate, size, 0, 0, 0, 0, 0))?;
    Ok(Handle::from_raw(raw as u32))
}

pub fn vmo_write(h: Handle, offset: u64, data: &[u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::VmoWrite,
        h.raw() as u64,
        offset,
        data.as_ptr() as u64,
        data.len() as u64,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn vmo_map(h: Handle, offset: u64, len: u64, flags: VmoMapFlags) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::VmoMap,
        h.raw() as u64,
        offset,
        len,
        flags.0,
        0,
        0,
    ))
}

pub fn sys_info() -> KResult<SysInfo> {
    let mut info = SysInfo::default();
    to_result(raw_syscall6(
        Syscall::SysInfo,
        &mut info as *mut SysInfo as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(info)
}

pub fn rtc_read() -> KResult<RtcTime> {
    let mut t = RtcTime::default();
    to_result(raw_syscall6(
        Syscall::RtcRead,
        &mut t as *mut RtcTime as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(t)
}

pub fn list_drivers(buf: &mut [DriverRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::ListDrivers,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn list_devices(buf: &mut [DeviceRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::ListDevices,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn list_tasks(buf: &mut [TaskRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::ListTasks,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn list_disks(buf: &mut [DiskRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::ListDisks,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn disk_read_sector(disk_idx: u64, lba: u64, buf: &mut [u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::DiskReadSector,
        disk_idx,
        lba,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn gpu_info() -> KResult<GpuInfo> {
    let mut info = GpuInfo::default();
    to_result(raw_syscall6(
        Syscall::GpuInfo,
        &mut info as *mut GpuInfo as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(info)
}

pub fn display_list_modes(buf: &mut [DisplayMode]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::DisplayListModes,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn display_set_mode(
    width: u32,
    height: u32,
    refresh_hz: u32,
    vsync_flag: u32,
    brightness_pct: u32,
) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::DisplaySetMode,
        width as u64,
        height as u64,
        refresh_hz as u64,
        vsync_flag as u64,
        brightness_pct as u64,
        0,
    ))?;
    Ok(())
}

pub fn store_list(buf: &mut [StoreEntryInfo]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::StoreOp,
        StoreOp::List as u64,
        0,
        0,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
    ))?;
    Ok(n as usize)
}

pub fn store_read(name: &str, buf: &mut [u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::StoreOp,
        StoreOp::Read as u64,
        name.as_ptr() as u64,
        name.len() as u64,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
    ))?;
    Ok(n as usize)
}

pub fn store_write(name: &str, data: &[u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::StoreOp,
        StoreOp::Write as u64,
        name.as_ptr() as u64,
        name.len() as u64,
        data.as_ptr() as u64,
        data.len() as u64,
        0,
    ))?;
    Ok(n as usize)
}

pub fn store_delete(name: &str) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::StoreOp,
        StoreOp::Delete as u64,
        name.as_ptr() as u64,
        name.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn net_info() -> KResult<zirvos_abi::NetInfo> {
    let mut info = zirvos_abi::NetInfo::default();
    to_result(raw_syscall6(
        Syscall::NetInfo,
        &mut info as *mut zirvos_abi::NetInfo as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(info)
}

pub fn net_dhcp_renew() -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::DhcpRenew as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn net_ping(ip: [u8; 4], timeout_ms: u32) -> KResult<u32> {
    let rtt = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::Ping as u64,
        u32::from_be_bytes(ip) as u64,
        timeout_ms as u64,
        0,
        0,
        0,
    ))?;
    Ok(rtt as u32)
}

pub fn net_dns_resolve(host: &str) -> KResult<[u8; 4]> {
    let packed = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::DnsResolve as u64,
        host.as_ptr() as u64,
        host.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok((packed as u32).to_be_bytes())
}

pub fn net_ping_ex(ip: [u8; 4], timeout_ms: u32, ttl: u8) -> KResult<zirvos_abi::PingResult> {
    let mut res = zirvos_abi::PingResult::default();
    let packed_t = (timeout_ms.min(0xFFFF) as u64) | ((ttl as u64) << 16);
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::PingEx as u64,
        u32::from_be_bytes(ip) as u64,
        packed_t,
        &mut res as *mut zirvos_abi::PingResult as u64,
        0,
        0,
    ))?;
    Ok(res)
}

pub fn net_dns_resolve_ex(host: &str) -> KResult<zirvos_abi::DnsResult> {
    let mut res = zirvos_abi::DnsResult::default();
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::DnsResolveEx as u64,
        host.as_ptr() as u64,
        host.len() as u64,
        &mut res as *mut zirvos_abi::DnsResult as u64,
        0,
        0,
    ))?;
    Ok(res)
}

pub fn net_dns_reverse(ip: [u8; 4], out: &mut [u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::DnsReverse as u64,
        u32::from_be_bytes(ip) as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn net_arp_list(buf: &mut [zirvos_abi::ArpEntryRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::ArpList as u64,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn net_arp_resolve(ip: [u8; 4]) -> KResult<[u8; 6]> {
    let mut mac = [0u8; 6];
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::ArpResolve as u64,
        u32::from_be_bytes(ip) as u64,
        mac.as_mut_ptr() as u64,
        0,
        0,
        0,
    ))?;
    Ok(mac)
}

pub fn net_arp_flush() -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::ArpFlush as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn net_route_list(buf: &mut [zirvos_abi::RouteRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::RouteList as u64,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn net_dns_cache_list(buf: &mut [zirvos_abi::DnsCacheRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::DnsCacheList as u64,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn net_dns_cache_flush() -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::DnsCacheFlush as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn net_dhcp_release() -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::DhcpRelease as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn net_set_static(cfg: &zirvos_abi::StaticNetConfig) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::SetStatic as u64,
        cfg as *const zirvos_abi::StaticNetConfig as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn net_tcp_probe(ip: [u8; 4], port: u16, timeout_ms: u32) -> KResult<zirvos_abi::TcpProbeResult> {
    let mut res = zirvos_abi::TcpProbeResult::default();
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::TcpProbe as u64,
        u32::from_be_bytes(ip) as u64,
        port as u64,
        timeout_ms as u64,
        &mut res as *mut zirvos_abi::TcpProbeResult as u64,
        0,
    ))?;
    Ok(res)
}

pub fn net_http_get(
    ip: [u8; 4],
    port: u16,
    host: &str,
    path: &str,
    timeout_ms: u16,
    out: &mut [u8],
) -> KResult<usize> {
    let req = zirvos_abi::HttpGetRequest {
        ip,
        port,
        timeout_ms,
        host_ptr: host.as_ptr() as u64,
        host_len: host.len() as u64,
        path_ptr: path.as_ptr() as u64,
        path_len: path.len() as u64,
        out_ptr: out.as_mut_ptr() as u64,
        out_cap: out.len() as u64,
    };
    let n = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::HttpGet as u64,
        &req as *const zirvos_abi::HttpGetRequest as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn audio_info() -> KResult<zirvos_abi::AudioInfo> {
    let mut info = zirvos_abi::AudioInfo::default();
    to_result(raw_syscall6(
        Syscall::AudioInfo,
        &mut info as *mut zirvos_abi::AudioInfo as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(info)
}

pub fn audio_set_volume(pct: u8) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::AudioOp,
        zirvos_abi::AudioOp::SetVolume as u64,
        pct as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn audio_set_mute(muted: bool) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::AudioOp,
        zirvos_abi::AudioOp::SetMute as u64,
        if muted { 1 } else { 0 },
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn audio_play_tone(freq_hz: u32, duration_ms: u32) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::AudioOp,
        zirvos_abi::AudioOp::PlayTone as u64,
        freq_hz as u64,
        duration_ms as u64,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn audio_play_chime() -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::AudioOp,
        zirvos_abi::AudioOp::PlayChime as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn power_control(action: PowerAction) -> ! {
    let _ = raw_syscall6(Syscall::PowerControl, action as u64, 0, 0, 0, 0, 0);
    loop {}
}

/// Query ACPI power profile, laptop/desktop chassis identification, and live battery telemetry.
pub fn power_info() -> KResult<zirvos_abi::PowerInfo> {
    let mut info = zirvos_abi::PowerInfo::default();
    to_result(raw_syscall6(
        Syscall::PowerInfo,
        &mut info as *mut zirvos_abi::PowerInfo as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(info)
}

/// Control hardware screen blank / backlight sleep (`blank = true` turns off backlight / DPMS).
pub fn display_set_blank(blank: bool) -> KResult<()> {
    let flag = if blank { 2u32 << 16 } else { 1u32 << 16 };
    display_set_mode(0, 0, 0, flag, 0)
}

/// Query detailed Zirv3D v2.0 hardware GPU accelerator capabilities.
pub fn gpu_caps() -> KResult<zirvos_abi::GpuCaps> {
    let mut caps = zirvos_abi::GpuCaps::default();
    to_result(raw_syscall6(
        Syscall::GpuOp,
        zirvos_abi::GpuOp::QueryCaps as u64,
        &mut caps as *mut zirvos_abi::GpuCaps as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(caps)
}

/// Submit a VMO-backed hardware 3D command buffer (VirGL 3D / hardware GPU queue).
pub fn gpu_submit_3d(vmo: Handle, offset: u64, len: u64) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::GpuOp,
        zirvos_abi::GpuOp::Submit3D as u64,
        vmo.raw() as u64,
        offset,
        len,
        0,
        0,
    ))
}

/// Wait for a submitted GPU fence to complete.
pub fn gpu_wait_fence(fence_id: u64) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::GpuOp,
        zirvos_abi::GpuOp::WaitFence as u64,
        fence_id,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

/// Trigger an accelerated dirty-rect 2D DMA scanout flush.
pub fn gpu_blit_2d(x: u32, y: u32, w: u32, h: u32) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::GpuOp,
        zirvos_abi::GpuOp::Blit2D as u64,
        x as u64,
        y as u64,
        w as u64,
        h as u64,
        0,
    ))?;
    Ok(())
}

// =============================================================================
// ZirvFS v1.0 Ring-3 Syscall Wrappers
// =============================================================================

pub fn fs_info() -> KResult<zirvos_abi::FsInfo> {
    let mut info = zirvos_abi::FsInfo::default();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Info as u64,
        &mut info as *mut zirvos_abi::FsInfo as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(info)
}

pub fn fs_list(prefix: &str, out: &mut [zirvos_abi::FsEntryRecord]) -> KResult<usize> {
    let pb = prefix.as_bytes();
    let n = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::List as u64,
        if pb.is_empty() { 0 } else { pb.as_ptr() as u64 },
        pb.len() as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
    ))?;
    Ok(n as usize)
}

pub fn fs_read(path: &str, out: &mut [u8]) -> KResult<usize> {
    let pb = path.as_bytes();
    let n = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Read as u64,
        pb.as_ptr() as u64,
        pb.len() as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
    ))?;
    Ok(n as usize)
}

pub fn fs_write(path: &str, data: &[u8]) -> KResult<u32> {
    let pb = path.as_bytes();
    let ver = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Write as u64,
        pb.as_ptr() as u64,
        pb.len() as u64,
        if data.is_empty() { 0 } else { data.as_ptr() as u64 },
        data.len() as u64,
        0,
    ))?;
    Ok(ver as u32)
}

pub fn fs_delete(path: &str) -> KResult<()> {
    let pb = path.as_bytes();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Delete as u64,
        pb.as_ptr() as u64,
        pb.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_mkdir(path: &str) -> KResult<()> {
    let pb = path.as_bytes();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Mkdir as u64,
        pb.as_ptr() as u64,
        pb.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_commit(message: &str) -> KResult<u32> {
    let mb = message.as_bytes();
    let cid = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Commit as u64,
        if mb.is_empty() { 0 } else { mb.as_ptr() as u64 },
        mb.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(cid as u32)
}

pub fn fs_log(out: &mut [zirvos_abi::FsCommitRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Log as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn fs_branch_create(name: &str) -> KResult<()> {
    let nb = name.as_bytes();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::BranchCreate as u64,
        nb.as_ptr() as u64,
        nb.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_branch_list(out: &mut [zirvos_abi::FsBranchRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::BranchList as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn fs_checkout(target: &str) -> KResult<()> {
    let tb = target.as_bytes();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Checkout as u64,
        tb.as_ptr() as u64,
        tb.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_file_versions(path: &str, out: &mut [zirvos_abi::FsVersionRecord]) -> KResult<usize> {
    let pb = path.as_bytes();
    let n = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::FileVersions as u64,
        pb.as_ptr() as u64,
        pb.len() as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
    ))?;
    Ok(n as usize)
}

pub fn fs_rollback_file(path: &str, version: u32) -> KResult<u32> {
    let pb = path.as_bytes();
    let new_ver = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::RollbackFile as u64,
        pb.as_ptr() as u64,
        pb.len() as u64,
        version as u64,
        0,
        0,
    ))?;
    Ok(new_ver as u32)
}

pub fn fs_scrub() -> KResult<zirvos_abi::FsScrubResult> {
    let mut res = zirvos_abi::FsScrubResult::default();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Scrub as u64,
        &mut res as *mut zirvos_abi::FsScrubResult as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(res)
}

pub fn fs_inject_corrupt(path: &str) -> KResult<u64> {
    let pb = path.as_bytes();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::InjectCorrupt as u64,
        pb.as_ptr() as u64,
        pb.len() as u64,
        0,
        0,
        0,
    ))
}

pub fn fs_wear_stats() -> KResult<zirvos_abi::FsWearStats> {
    let mut st = zirvos_abi::FsWearStats::default();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::WearStats as u64,
        &mut st as *mut zirvos_abi::FsWearStats as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(st)
}

pub fn fs_io_stats() -> KResult<zirvos_abi::FsIoStats> {
    let mut st = zirvos_abi::FsIoStats::default();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::IoStats as u64,
        &mut st as *mut zirvos_abi::FsIoStats as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(st)
}

pub fn fs_set_profile(profile: zirvos_abi::FsMediaProfile) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::SetProfile as u64,
        profile as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_set_redundancy(redundancy: zirvos_abi::FsRedundancy) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::SetRedundancy as u64,
        redundancy as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_sync() -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Sync as u64,
        0,
        0,
        0,
        0,
        0,
    ))
}

pub fn fs_probe_disk(disk_idx: usize) -> KResult<zirvos_abi::DiskProbeInfo> {
    let mut info = zirvos_abi::DiskProbeInfo::default();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::ProbeDisk as u64,
        disk_idx as u64,
        &mut info as *mut zirvos_abi::DiskProbeInfo as u64,
        0,
        0,
        0,
    ))?;
    Ok(info)
}

pub fn fs_format_zirvfs(req: &zirvos_abi::FormatRequest) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::FormatZirvFs as u64,
        req as *const zirvos_abi::FormatRequest as u64,
        0,
        0,
        0,
        0,
    ))
}

pub fn fs_format_fat32(req: &zirvos_abi::FormatRequest) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::FormatFat32 as u64,
        req as *const zirvos_abi::FormatRequest as u64,
        0,
        0,
        0,
        0,
    ))
}

pub fn fs_wipe_disk(disk_idx: usize, force: bool) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::WipeDisk as u64,
        disk_idx as u64,
        if force { 1 } else { 0 },
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_mount_disk(disk_idx: usize) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::MountDisk as u64,
        disk_idx as u64,
        0,
        0,
        0,
        0,
    ))
}

pub fn fs_unmount() -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::Unmount as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_part_init_gpt(disk_idx: usize, force: bool) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::PartInitGpt as u64,
        disk_idx as u64,
        if force { 1 } else { 0 },
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_part_list(disk_idx: usize, out: &mut [zirvos_abi::PartitionRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::PartList as u64,
        disk_idx as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn fs_part_add(req: &zirvos_abi::PartAddRequest) -> KResult<u32> {
    let idx = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::PartAdd as u64,
        req as *const zirvos_abi::PartAddRequest as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(idx as u32)
}

pub fn fs_disk_bench(disk_idx: usize) -> KResult<zirvos_abi::DiskBenchResult> {
    let mut res = zirvos_abi::DiskBenchResult::default();
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::DiskBench as u64,
        disk_idx as u64,
        &mut res as *mut zirvos_abi::DiskBenchResult as u64,
        0,
        0,
        0,
    ))?;
    Ok(res)
}

pub fn fs_format_exfat(req: &zirvos_abi::FormatRequest) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::FormatExfat as u64,
        req as *const zirvos_abi::FormatRequest as u64,
        0,
        0,
        0,
        0,
    ))
}

pub fn fs_format_zirvfs_ex(req: &zirvos_abi::FormatZirvFsExRequest) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::FormatZirvFsEx as u64,
        req as *const zirvos_abi::FormatZirvFsExRequest as u64,
        0,
        0,
        0,
        0,
    ))
}

pub fn fs_mount_list(out: &mut [zirvos_abi::MountRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::MountList as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn fs_mount_at(disk_idx: usize, mountpoint: &str, read_only: bool) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::MountAt as u64,
        disk_idx as u64,
        mountpoint.as_ptr() as u64,
        mountpoint.len() as u64,
        if read_only { 1 } else { 0 },
        0,
    ))
}

pub fn fs_unmount_path(mountpoint: &str) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::UnmountPath as u64,
        mountpoint.as_ptr() as u64,
        mountpoint.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_unlock(passphrase: &str) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::UnlockVolume as u64,
        passphrase.as_ptr() as u64,
        passphrase.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_lock() -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::LockVolume as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_set_flags(path: &str, flags: u8) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::SetFileFlags as u64,
        path.as_ptr() as u64,
        path.len() as u64,
        flags as u64,
        0,
        0,
    ))?;
    Ok(())
}

pub fn fs_install_esp(disk_idx: usize, part_idx: u32, force: bool) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::InstallEsp as u64,
        disk_idx as u64,
        part_idx as u64,
        if force { 1 } else { 0 },
        0,
        0,
    ))
}

pub fn fs_apply_ota_esp(channel: &str) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::FsOp,
        zirvos_abi::FsOp::ApplyOtaEsp as u64,
        channel.as_ptr() as u64,
        channel.len() as u64,
        0,
        0,
        0,
    ))
}

pub fn sec_status() -> KResult<zirvos_abi::SecurityStatus> {
    let mut st = zirvos_abi::SecurityStatus::default();
    to_result(raw_syscall6(
        Syscall::SecurityOp,
        zirvos_abi::SecurityOp::Status as u64,
        &mut st as *mut zirvos_abi::SecurityStatus as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(st)
}

pub fn sec_audit_log(out: &mut [zirvos_abi::AuditRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::SecurityOp,
        zirvos_abi::SecurityOp::AuditLog as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn sec_verify() -> KResult<bool> {
    let ok = to_result(raw_syscall6(
        Syscall::SecurityOp,
        zirvos_abi::SecurityOp::VerifyRoot as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(ok != 0)
}

pub fn sec_entropy(dst: &mut [u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::SecurityOp,
        zirvos_abi::SecurityOp::GetEntropy as u64,
        dst.as_mut_ptr() as u64,
        dst.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn hardware_caps() -> KResult<zirvos_abi::CpuCaps> {
    let mut caps = zirvos_abi::CpuCaps::default();
    to_result(raw_syscall6(
        Syscall::HardwareCaps,
        &mut caps as *mut zirvos_abi::CpuCaps as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(caps)
}

pub fn net_sntp_sync(server_ip: [u8; 4]) -> KResult<zirvos_abi::SntpResult> {
    let mut res = zirvos_abi::SntpResult::default();
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::SntpSync as u64,
        u32::from_be_bytes(server_ip) as u64,
        &mut res as *mut zirvos_abi::SntpResult as u64,
        0,
        0,
        0,
    ))?;
    Ok(res)
}

pub fn net_https_get(
    ip: [u8; 4],
    port: u16,
    host: &str,
    path: &str,
    timeout_ms: u16,
    out: &mut [u8],
) -> KResult<usize> {
    let req = zirvos_abi::HttpGetRequest {
        ip,
        port,
        timeout_ms,
        host_ptr: host.as_ptr() as u64,
        host_len: host.len() as u64,
        path_ptr: path.as_ptr() as u64,
        path_len: path.len() as u64,
        out_ptr: out.as_mut_ptr() as u64,
        out_cap: out.len() as u64,
    };
    let n = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::HttpsGet as u64,
        &req as *const zirvos_abi::HttpGetRequest as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn wifi_status() -> KResult<zirvos_abi::WifiInfo> {
    let mut info = zirvos_abi::WifiInfo::default();
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::WifiStatus as u64,
        &mut info as *mut zirvos_abi::WifiInfo as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(info)
}

pub fn wifi_scan(out: &mut [zirvos_abi::WifiApRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::WifiScan as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn wifi_connect(ssid: &str, pass: &str) -> KResult<()> {
    let mut req = zirvos_abi::WifiConnectRequest::default();
    let sn = ssid.len().min(req.ssid.len());
    req.ssid[..sn].copy_from_slice(&ssid.as_bytes()[..sn]);
    let pn = pass.len().min(req.passphrase.len());
    req.passphrase[..pn].copy_from_slice(&pass.as_bytes()[..pn]);
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::WifiConnect as u64,
        &req as *const zirvos_abi::WifiConnectRequest as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn wifi_set_power(on: bool) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::WifiPower as u64,
        if on { 1 } else { 0 },
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn wifi_disconnect() -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::WifiDisconnect as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn bt_status() -> KResult<zirvos_abi::BtInfo> {
    let mut info = zirvos_abi::BtInfo::default();
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::BtStatus as u64,
        &mut info as *mut zirvos_abi::BtInfo as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(info)
}

pub fn bt_scan(out: &mut [zirvos_abi::BtDeviceRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::BtScan as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn bt_set_power(on: bool) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::BtPower as u64,
        if on { 1 } else { 0 },
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn bt_connect(bd_addr: [u8; 6]) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::BtConnect as u64,
        bd_addr.as_ptr() as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn bt_disconnect(bd_addr: [u8; 6]) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::BtDisconnect as u64,
        bd_addr.as_ptr() as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn bt_connect_audio(bd_addr: [u8; 6]) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::BtAudioConnect as u64,
        bd_addr.as_ptr() as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

/// `action`: `0` = off, `1` = on, `2` = query. Returns `(sharing_enabled, active_sinks)`.
pub fn bt_audio_share(action: u64) -> KResult<(bool, u8)> {
    let raw = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::BtAudioShare as u64,
        action,
        0,
        0,
        0,
        0,
    ))?;
    Ok(((raw & 1) != 0, ((raw >> 8) & 0xFF) as u8))
}

pub fn audio_set_sink(mode: u8) -> KResult<u8> {
    let res = to_result(raw_syscall6(
        Syscall::AudioOp,
        zirvos_abi::AudioOp::SetSink as u64,
        mode as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(res as u8)
}

/// Returns `(sink_mode, bt_active_sinks, bt_sharing_enabled)`.
pub fn audio_get_sink() -> KResult<(u8, u8, bool)> {
    let raw = to_result(raw_syscall6(
        Syscall::AudioOp,
        zirvos_abi::AudioOp::GetSink as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok((
        (raw & 0xFF) as u8,
        ((raw >> 8) & 0xFF) as u8,
        ((raw >> 16) & 1) != 0,
    ))
}

pub fn audio_probe_report(buf: &mut [u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::AudioOp,
        zirvos_abi::AudioOp::GetProbe as u64,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn android_status(buf: &mut [u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::AndroidStatus as u64,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn android_tether_enable() -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::AndroidTetherEnable as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn hw_driver_report(buf: &mut [u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::NetOp,
        zirvos_abi::NetOp::HwDriverReport as u64,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn user_session() -> KResult<zirvos_abi::SessionInfo> {
    let mut info = zirvos_abi::SessionInfo::default();
    to_result(raw_syscall6(
        Syscall::UserOp,
        zirvos_abi::UserOp::SessionInfo as u64,
        &mut info as *mut zirvos_abi::SessionInfo as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(info)
}

pub fn user_list(out: &mut [zirvos_abi::UserRecord]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::UserOp,
        zirvos_abi::UserOp::ListUsers as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn user_login(username: &str, password: &str) -> KResult<u32> {
    let uid = to_result(raw_syscall6(
        Syscall::UserOp,
        zirvos_abi::UserOp::Login as u64,
        username.as_ptr() as u64,
        username.len() as u64,
        password.as_ptr() as u64,
        password.len() as u64,
        0,
    ))?;
    Ok(uid as u32)
}

pub fn user_lock_or_logout(logout: bool) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::UserOp,
        zirvos_abi::UserOp::LockOrLogout as u64,
        if logout { 1 } else { 0 },
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn user_elevate_admin(password: &str, ttl_secs: u64) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::UserOp,
        zirvos_abi::UserOp::ElevateAdmin as u64,
        password.as_ptr() as u64,
        password.len() as u64,
        ttl_secs,
        0,
        0,
    ))
}

pub fn user_drop_admin() -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::UserOp,
        zirvos_abi::UserOp::DropAdmin as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn user_create(req: &zirvos_abi::UserCreateRequest) -> KResult<u32> {
    let uid = to_result(raw_syscall6(
        Syscall::UserOp,
        zirvos_abi::UserOp::CreateUser as u64,
        req as *const zirvos_abi::UserCreateRequest as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(uid as u32)
}

pub fn user_delete(username: &str) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::UserOp,
        zirvos_abi::UserOp::DeleteUser as u64,
        username.as_ptr() as u64,
        username.len() as u64,
        0,
        0,
        0,
    ))?;
    Ok(())
}

pub fn set_pointer_speed(pct: u16) -> KResult<u16> {
    let res = to_result(raw_syscall6(
        Syscall::UserOp,
        zirvos_abi::UserOp::SetPointerSpeed as u64,
        pct as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(res as u16)
}
