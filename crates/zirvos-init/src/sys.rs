//! Raw x86_64 Ring-3 `SYSCALL` wrappers for ZirvOS userland.

#![allow(dead_code)]

use core::arch::asm;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{
    ChannelMessageInfo, Handle, PortPacket, Rights, Signals, Syscall, TaskInfo, VmoMapFlags,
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

pub fn debug_write(s: &str) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::DebugWrite,
        s.as_ptr() as u64,
        s.len() as u64,
        0,
        0,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn clock_monotonic() -> u64 {
    raw_syscall6(Syscall::ClockMonotonic, 0, 0, 0, 0, 0, 0).1
}

pub fn thread_yield() {
    let _ = raw_syscall6(Syscall::ThreadYield, 0, 0, 0, 0, 0, 0);
}

pub fn thread_sleep(ns: u64) {
    let _ = raw_syscall6(Syscall::ThreadSleep, ns, 0, 0, 0, 0, 0);
}

pub fn thread_exit(code: i64) -> ! {
    let _ = raw_syscall6(Syscall::ThreadExit, code as u64, 0, 0, 0, 0, 0);
    loop {
        thread_yield();
    }
}

pub fn task_info() -> KResult<TaskInfo> {
    let mut info = TaskInfo::default();
    to_result(raw_syscall6(
        Syscall::TaskInfo,
        &mut info as *mut TaskInfo as u64,
        0,
        0,
        0,
        0,
        0,
    ))?;
    Ok(info)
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

pub fn vmo_create(size_bytes: u64) -> KResult<Handle> {
    let raw = to_result(raw_syscall6(Syscall::VmoCreate, size_bytes, 0, 0, 0, 0, 0))?;
    Ok(Handle::from_raw(raw as u32))
}

pub fn vmo_write(vmo: Handle, offset: u64, src: &[u8]) -> KResult<usize> {
    let n = to_result(raw_syscall6(
        Syscall::VmoWrite,
        vmo.raw() as u64,
        offset,
        src.as_ptr() as u64,
        src.len() as u64,
        0,
        0,
    ))?;
    Ok(n as usize)
}

pub fn vmo_map(vmo: Handle, offset: u64, len: u64, flags: VmoMapFlags) -> KResult<u64> {
    to_result(raw_syscall6(
        Syscall::VmoMap,
        vmo.raw() as u64,
        offset,
        len,
        flags.0,
        0,
        0,
    ))
}

pub fn port_create() -> KResult<Handle> {
    let raw = to_result(raw_syscall6(Syscall::PortCreate, 0, 0, 0, 0, 0, 0))?;
    Ok(Handle::from_raw(raw as u32))
}

pub fn port_bind(port: Handle, obj: Handle, key: u64, mask: Signals) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::PortBind,
        port.raw() as u64,
        obj.raw() as u64,
        key,
        mask.0 as u64,
        0,
        0,
    ))?;
    Ok(())
}

pub fn port_wait(port: Handle, timeout_ns: u64) -> KResult<PortPacket> {
    let mut pkt = PortPacket::default();
    to_result(raw_syscall6(
        Syscall::PortWait,
        port.raw() as u64,
        &mut pkt as *mut PortPacket as u64,
        timeout_ns,
        0,
        0,
        0,
    ))?;
    Ok(pkt)
}

pub fn timer_create() -> KResult<Handle> {
    let raw = to_result(raw_syscall6(Syscall::TimerCreate, 0, 0, 0, 0, 0, 0))?;
    Ok(Handle::from_raw(raw as u32))
}

pub fn timer_set(timer: Handle, delay_ns: u64) -> KResult<()> {
    to_result(raw_syscall6(
        Syscall::TimerSet,
        timer.raw() as u64,
        delay_ns,
        0,
        0,
        0,
        0,
    ))?;
    Ok(())
}
