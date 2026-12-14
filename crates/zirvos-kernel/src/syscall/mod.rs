//! Fast x86_64 `SYSCALL`/`SYSRET` ABI and Non-POSIX Zirvium Capability Dispatcher.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use crate::arch::apic::TICK_HZ;
use crate::arch::gdt::KERNEL_CS;
use crate::arch::{rdmsr, smap_clac, smap_stac, wrmsr, MSR_EFER, MSR_FMASK, MSR_LSTAR, MSR_STAR};
use crate::drivers;
use crate::mm;
use crate::object::channel::ChannelEndpoint;
use crate::object::pipe::PipeEndpoint;
use crate::object::port::Port;
use crate::object::timer::Timer;
use crate::object::vmo::Vmo;
use crate::object::KObject;
use crate::sched;
use crate::security;
use crate::store;
use crate::zirvfs;
use crate::zirvnet;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::syscall::{CHANNEL_MAX_MSG_BYTES, CHANNEL_MAX_MSG_HANDLES};
use zirvos_abi::{
    ChannelMessageInfo, DeviceRecord, DiskRecord, DisplayMode, DriverRecord, Handle, PortPacket,
    PowerAction, Rights, Signals, StoreEntryInfo, StoreOp, Syscall, SysInfo, TaskInfo, TaskRecord,
    VmoMapFlags, PAGE_SIZE, USER_ADDR_MAX,
};

#[repr(C)]
pub struct SyscallFrame {
    pub rax: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub r10: u64,
    pub r8: u64,
    pub r9: u64,
    pub rbx: u64,
    pub rbp: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rcx: u64,
    pub r11: u64,
    pub user_rsp: u64,
}

// `zirvos_syscall_entry` is assembled from `asm/syscall_context.asm` via NASM.
extern "C" {
    fn zirvos_syscall_entry();
}

pub fn init() {
    unsafe {
        let mut efer = rdmsr(MSR_EFER);
        efer |= 1 << 0;
        wrmsr(MSR_EFER, efer);

        let star: u64 = ((0x10u64) << 48) | ((KERNEL_CS as u64) << 32);
        wrmsr(MSR_STAR, star);
        wrmsr(MSR_LSTAR, zirvos_syscall_entry as *const () as usize as u64);
        wrmsr(MSR_FMASK, 0x0004_0700);
    }
}

fn validate_user_range(ptr: u64, len: usize) -> KResult<()> {
    if len == 0 {
        return Ok(());
    }
    if ptr == 0 {
        return Err(Status::BadAddress);
    }
    let end = ptr.checked_add(len as u64).ok_or(Status::BadAddress)?;
    if end > USER_ADDR_MAX {
        return Err(Status::BadAddress);
    }
    Ok(())
}

/// SMAP-safe copy from Ring-3 user memory into a kernel-owned `Vec<u8>` (prevents TOCTOU & SMAP #PF).
unsafe fn copy_from_user_vec(ptr: u64, len: usize) -> KResult<Vec<u8>> {
    validate_user_range(ptr, len)?;
    if len == 0 {
        return Ok(Vec::new());
    }
    let mut out = vec![0u8; len];
    smap_stac();
    core::ptr::copy_nonoverlapping(ptr as *const u8, out.as_mut_ptr(), len);
    smap_clac();
    Ok(out)
}

/// SMAP-safe copy of a UTF-8 string from Ring-3 user memory into a kernel-owned `String`.
unsafe fn copy_from_user_str(ptr: u64, len: usize) -> KResult<String> {
    let bytes = copy_from_user_vec(ptr, len)?;
    String::from_utf8(bytes).map_err(|_| Status::InvalidArg)
}

/// SMAP-safe copy from a kernel buffer into Ring-3 user memory.
unsafe fn copy_to_user(ptr: u64, src: &[u8]) -> KResult<()> {
    validate_user_range(ptr, src.len())?;
    if src.is_empty() {
        return Ok(());
    }
    smap_stac();
    core::ptr::copy_nonoverlapping(src.as_ptr(), ptr as *mut u8, src.len());
    smap_clac();
    Ok(())
}

unsafe fn write_user_struct<T: Copy>(ptr: u64, value: T) -> KResult<()> {
    validate_user_range(ptr, core::mem::size_of::<T>())?;
    smap_stac();
    core::ptr::write_unaligned(ptr as *mut T, value);
    smap_clac();
    Ok(())
}

unsafe fn read_user_struct<T: Copy>(ptr: u64) -> KResult<T> {
    validate_user_range(ptr, core::mem::size_of::<T>())?;
    smap_stac();
    let val = core::ptr::read_unaligned(ptr as *const T);
    smap_clac();
    Ok(val)
}

unsafe fn write_user_array<T: Copy>(ptr: u64, items: &[T]) -> KResult<usize> {
    let total_bytes = items.len() * core::mem::size_of::<T>();
    validate_user_range(ptr, total_bytes)?;
    let dst = ptr as *mut T;
    smap_stac();
    for (i, item) in items.iter().enumerate() {
        core::ptr::write_unaligned(dst.add(i), *item);
    }
    smap_clac();
    Ok(items.len())
}

fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let bytes = s.as_bytes();
    let len = bytes.len().min(N);
    out[..len].copy_from_slice(&bytes[..len]);
    out
}

#[no_mangle]
extern "C" fn zirvos_syscall_dispatch(frame: &mut SyscallFrame) {
    let result = dispatch(
        frame.rax,
        frame.rdi,
        frame.rsi,
        frame.rdx,
        frame.r10,
        frame.r8,
        frame.r9,
    );

    match result {
        Ok(val) => {
            frame.rax = Status::Ok.as_i64() as u64;
            frame.rdx = val;
        }
        Err(status) => {
            if matches!(status, Status::RightsViolation) {
                security::audit(
                    security::SEV_WARN,
                    security::CAT_CAP,
                    "Capability RightsViolation denied by kernel handle table",
                );
            }
            frame.rax = status.as_i64() as u64;
            frame.rdx = 0;
        }
    }
}

fn dispatch(
    num: u64,
    a0: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
) -> KResult<u64> {
    let syscall = Syscall::from_u64(num).ok_or(Status::NotSupported)?;

    match syscall {
        Syscall::DebugWrite => {
            let len = (a1 as usize).min(4096);
            let bytes = unsafe { copy_from_user_vec(a0, len)? };
            if let Ok(s) = core::str::from_utf8(&bytes) {
                crate::kprint!("{}", s);
            } else {
                for &b in &bytes {
                    drivers::serial::write_byte(b);
                }
            }
            Ok(len as u64)
        }

        Syscall::ClockMonotonic => Ok(sched::monotonic_ns()),

        Syscall::ThreadYield => {
            sched::yield_now();
            Ok(0)
        }

        Syscall::ThreadSleep => {
            sched::sleep_ns(a0);
            Ok(0)
        }

        Syscall::ThreadExit => {
            sched::exit_current_thread(a0 as i64);
        }

        Syscall::TaskInfo => {
            let info: TaskInfo = sched::current_task_info()?;
            unsafe { write_user_struct(a0, info)? };
            Ok(0)
        }

        Syscall::HandleClose => {
            let h = Handle::from_raw(a0 as u32);
            sched::with_current_task(|task| task.handles.close(h))??;
            Ok(0)
        }

        Syscall::HandleDuplicate => {
            let h = Handle::from_raw(a0 as u32);
            let mask = Rights::from_bits(a1 as u32);
            let new_h = sched::with_current_task(|task| task.handles.duplicate(h, mask))??;
            Ok(new_h.raw() as u64)
        }

        Syscall::ChannelCreate => {
            let (ep_a, ep_b) = ChannelEndpoint::create_pair();
            let pair = sched::with_current_task(|task| -> KResult<[u32; 2]> {
                let ha = task
                    .handles
                    .insert(KObject::Channel(ep_a), Rights::DEFAULT_CHANNEL)?;
                let hb = match task
                    .handles
                    .insert(KObject::Channel(ep_b), Rights::DEFAULT_CHANNEL)
                {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = task.handles.close(ha);
                        return Err(e);
                    }
                };
                Ok([ha.raw(), hb.raw()])
            })??;
            unsafe { write_user_struct(a0, pair)? };
            Ok(0)
        }

        Syscall::ChannelSend => {
            let ch_handle = Handle::from_raw(a0 as u32);
            let bytes_len = a2 as usize;
            let handles_len = a4 as usize;
            if bytes_len > CHANNEL_MAX_MSG_BYTES || handles_len > CHANNEL_MAX_MSG_HANDLES {
                return Err(Status::InvalidArg);
            }

            let bytes = unsafe { copy_from_user_vec(a1, bytes_len)? };
            let raw_handles: Vec<Handle> = if handles_len > 0 {
                let raw_bytes = unsafe { copy_from_user_vec(a3, handles_len * 4)? };
                let mut v = Vec::with_capacity(handles_len);
                for chunk in raw_bytes.chunks_exact(4) {
                    let h = Handle::from_raw(u32::from_le_bytes([
                        chunk[0], chunk[1], chunk[2], chunk[3],
                    ]));
                    if h == ch_handle {
                        return Err(Status::InvalidArg);
                    }
                    v.push(h);
                }
                v
            } else {
                Vec::new()
            };

            let (channel, transferred) = sched::with_current_task(|task| -> KResult<_> {
                let ch = task
                    .handles
                    .get_with_rights(ch_handle, Rights::WRITE)?
                    .object
                    .as_channel()?
                    .clone();
                for &h in &raw_handles {
                    task.handles.get_with_rights(h, Rights::TRANSFER)?;
                }
                let mut caps = Vec::with_capacity(raw_handles.len());
                for h in raw_handles {
                    caps.push(task.handles.take_with_rights(h, Rights::TRANSFER)?);
                }
                Ok((ch, caps))
            })??;

            channel.send(bytes, transferred)?;
            Ok(0)
        }

        Syscall::ChannelRecv => {
            let ch_handle = Handle::from_raw(a0 as u32);
            let bytes_cap = a2 as usize;
            let handles_cap = a4 as usize;

            let channel = sched::with_current_task(|task| -> KResult<_> {
                Ok(task
                    .handles
                    .get_with_rights(ch_handle, Rights::READ)?
                    .object
                    .as_channel()?
                    .clone())
            })??;

            let msg = channel.recv(bytes_cap, handles_cap)?;
            unsafe { copy_to_user(a1, &msg.bytes)? };

            let received_handles = if !msg.handles.is_empty() {
                sched::with_current_task(|task| -> KResult<Vec<u32>> {
                    let mut out = Vec::with_capacity(msg.handles.len());
                    for entry in msg.handles {
                        out.push(task.handles.insert_entry(entry)?.raw());
                    }
                    Ok(out)
                })??
            } else {
                Vec::new()
            };

            if !received_handles.is_empty() {
                let mut hbytes = Vec::with_capacity(received_handles.len() * 4);
                for raw_h in &received_handles {
                    hbytes.extend_from_slice(&raw_h.to_le_bytes());
                }
                unsafe { copy_to_user(a3, &hbytes)? };
            }

            if a5 != 0 {
                let info = ChannelMessageInfo {
                    actual_bytes: msg.bytes.len() as u32,
                    actual_handles: received_handles.len() as u32,
                };
                unsafe { write_user_struct(a5, info)? };
            }
            Ok(msg.bytes.len() as u64)
        }

        Syscall::VmoCreate => {
            let vmo = Vmo::create(a0)?;
            let h = sched::with_current_task(|task| {
                task.handles.insert(KObject::Vmo(vmo), Rights::DEFAULT_VMO)
            })??;
            Ok(h.raw() as u64)
        }

        Syscall::VmoRead => {
            let vmo_h = Handle::from_raw(a0 as u32);
            let offset = a1;
            let len = (a3 as usize).min(1024 * 1024);
            let vmo = sched::with_current_task(|task| -> KResult<_> {
                Ok(task
                    .handles
                    .get_with_rights(vmo_h, Rights::READ)?
                    .object
                    .as_vmo()?
                    .clone())
            })??;
            let mut kbuf = vec![0u8; len];
            let n = vmo.read(offset, &mut kbuf)?;
            unsafe { copy_to_user(a2, &kbuf[..n])? };
            Ok(n as u64)
        }

        Syscall::VmoWrite => {
            let vmo_h = Handle::from_raw(a0 as u32);
            let offset = a1;
            let len = (a3 as usize).min(1024 * 1024);
            let src = unsafe { copy_from_user_vec(a2, len)? };
            let vmo = sched::with_current_task(|task| -> KResult<_> {
                Ok(task
                    .handles
                    .get_with_rights(vmo_h, Rights::WRITE)?
                    .object
                    .as_vmo()?
                    .clone())
            })??;
            let n = vmo.write(offset, &src)?;
            Ok(n as u64)
        }

        Syscall::VmoMap => {
            let vmo_h = Handle::from_raw(a0 as u32);
            let vmo_offset = a1;
            let len = a2;
            let map_flags = VmoMapFlags(a3);

            let mut required = Rights::MAP;
            let writable = map_flags.contains(VmoMapFlags::WRITE);
            let executable = map_flags.contains(VmoMapFlags::EXECUTE);
            if map_flags.contains(VmoMapFlags::READ) {
                required = required | Rights::READ;
            }
            if writable {
                required = required | Rights::WRITE;
            }
            if executable {
                required = required | Rights::EXECUTE;
            }

            let vmo = sched::with_current_task(|task| -> KResult<_> {
                Ok(task
                    .handles
                    .get_with_rights(vmo_h, required)?
                    .object
                    .as_vmo()?
                    .clone())
            })??;

            sched::map_vmo_in_current_task(vmo, vmo_offset, len, writable, executable)
        }

        Syscall::PortCreate => {
            let port = Port::create();
            let h = sched::with_current_task(|task| {
                task.handles
                    .insert(KObject::Port(port), Rights::DEFAULT_PORT)
            })??;
            Ok(h.raw() as u64)
        }

        Syscall::PortBind => {
            let port_h = Handle::from_raw(a0 as u32);
            let obj_h = Handle::from_raw(a1 as u32);
            let key = a2;
            let mask = Signals(a3 as u32);

            let (port, obj) = sched::with_current_task(|task| -> KResult<_> {
                let p = task
                    .handles
                    .get_with_rights(port_h, Rights::WRITE)?
                    .object
                    .as_port()?
                    .clone();
                let o = task
                    .handles
                    .get_with_rights(obj_h, Rights::WAIT)?
                    .object
                    .clone();
                Ok((p, o))
            })??;

            obj.bind_port(&port, key, mask)?;
            Ok(0)
        }

        Syscall::PortWait => {
            let port_h = Handle::from_raw(a0 as u32);
            let out_ptr = a1;
            let timeout_ns = a2;

            let port = sched::with_current_task(|task| -> KResult<_> {
                Ok(task
                    .handles
                    .get_with_rights(port_h, Rights::READ)?
                    .object
                    .as_port()?
                    .clone())
            })??;

            let pkt: PortPacket = port.wait(timeout_ns)?;
            unsafe { write_user_struct(out_ptr, pkt)? };
            Ok(0)
        }

        Syscall::TimerCreate => {
            let timer = Timer::create();
            let h = sched::with_current_task(|task| {
                task.handles
                    .insert(KObject::Timer(timer), Rights::DEFAULT_TIMER)
            })??;
            Ok(h.raw() as u64)
        }

        Syscall::TimerSet => {
            let timer_h = Handle::from_raw(a0 as u32);
            let delay_ns = a1;
            let timer = sched::with_current_task(|task| -> KResult<_> {
                Ok(task
                    .handles
                    .get_with_rights(timer_h, Rights::MANAGE)?
                    .object
                    .as_timer()?
                    .clone())
            })??;
            timer.set_after(delay_ns);
            Ok(0)
        }

        // --- First-class Zirvium Pipe syscalls ---
        Syscall::PipeCreate => {
            let (reader, writer) = PipeEndpoint::create_pair(a1 as usize);
            let pair = sched::with_current_task(|task| -> KResult<[u32; 2]> {
                let hr = task.handles.insert(
                    KObject::Pipe(reader),
                    Rights::READ | Rights::WAIT | Rights::TRANSFER | Rights::DUPLICATE,
                )?;
                let hw = match task.handles.insert(
                    KObject::Pipe(writer),
                    Rights::WRITE | Rights::WAIT | Rights::TRANSFER | Rights::DUPLICATE,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = task.handles.close(hr);
                        return Err(e);
                    }
                };
                Ok([hr.raw(), hw.raw()])
            })??;
            unsafe { write_user_struct(a0, pair)? };
            Ok(0)
        }

        Syscall::PipeWrite => {
            let h = Handle::from_raw(a0 as u32);
            let len = (a2 as usize).min(64 * 1024);
            let src = unsafe { copy_from_user_vec(a1, len)? };
            let pipe = sched::with_current_task(|task| -> KResult<_> {
                Ok(task
                    .handles
                    .get_with_rights(h, Rights::WRITE)?
                    .object
                    .as_pipe()?
                    .clone())
            })??;
            let n = pipe.write(&src)?;
            Ok(n as u64)
        }

        Syscall::PipeRead => {
            let h = Handle::from_raw(a0 as u32);
            let cap = (a2 as usize).min(64 * 1024);
            let pipe = sched::with_current_task(|task| -> KResult<_> {
                Ok(task
                    .handles
                    .get_with_rights(h, Rights::READ)?
                    .object
                    .as_pipe()?
                    .clone())
            })??;
            let mut kbuf = vec![0u8; cap];
            let n = pipe.read(&mut kbuf)?;
            unsafe { copy_to_user(a1, &kbuf[..n])? };
            Ok(n as u64)
        }

        // --- Console / Input / Hardware Introspection ---
        Syscall::ConsoleReadKey => {
            let blocking = a1 != 0;
            let Some(ev) = drivers::keyboard::read_key(blocking) else {
                return Err(Status::WouldBlock);
            };
            unsafe { write_user_struct(a0, ev)? };
            Ok(0)
        }

        Syscall::ConsoleClear => {
            drivers::console::clear();
            drivers::serial::write_str("\x1b[2J\x1b[H");
            Ok(0)
        }

        Syscall::InputReadMouse => {
            let st = drivers::mouse::read_state();
            unsafe { write_user_struct(a0, st)? };
            Ok(0)
        }

        Syscall::FbTakeover => {
            drivers::console::set_ui_takeover(a0 != 0);
            Ok(0)
        }

        Syscall::FbPresent => {
            let vmo_h = Handle::from_raw(a0 as u32);
            let vmo = sched::with_current_task(|task| -> KResult<_> {
                Ok(task
                    .handles
                    .get_with_rights(vmo_h, Rights::READ)?
                    .object
                    .as_vmo()?
                    .clone())
            })??;
            drivers::console::present_vmo(&vmo, a1 as u32, a2 as u32, a3 as u32, a4 as u32, a5 as u32)?;
            Ok(0)
        }

        Syscall::SysInfo => {
            let fstats = mm::frame::stats();
            let hstats = mm::heap::stats();
            let (fb_w, fb_h) = drivers::console::resolution();
            let (tasks, threads) = sched::counts();
            let pbits = crate::phys_addr_bits();
            let hw_limit = if pbits >= 52 {
                zirvos_abi::HHDM_MAX_SIZE
            } else {
                (1u64 << pbits).min(zirvos_abi::HHDM_MAX_SIZE)
            };
            let info = SysInfo {
                os_name: copy_fixed::<16>("ZirvOS"),
                kernel_name: copy_fixed::<16>("Zirvium"),
                kernel_version: copy_fixed::<16>(zirvos_abi::ZIRVOS_KERNEL_VERSION),
                cpu_vendor: copy_fixed::<16>(crate::cpu_vendor_str()),
                cpu_brand: copy_fixed::<48>(crate::cpu_brand_str()),
                cpus_detected: crate::arch::smp::cpus_detected(),
                cpus_online: crate::arch::smp::cpus_online(),
                phys_addr_bits: pbits,
                _pad_arch: 0,
                arch_max_ram_bytes: hw_limit,
                total_ram_bytes: (fstats.total_usable_frames as u64) * PAGE_SIZE,
                free_ram_bytes: (fstats.free_frames as u64) * PAGE_SIZE,
                max_phys_addr: fstats.max_phys_addr,
                heap_used_bytes: hstats.allocated_bytes as u64,
                heap_total_bytes: hstats.total_bytes as u64,
                uptime_ns: sched::monotonic_ns(),
                tick_hz: TICK_HZ,
                fb_width: fb_w,
                fb_height: fb_h,
                driver_count: drivers::driver_count() as u32,
                device_count: drivers::device_count() as u32,
                disk_count: drivers::storage::disk_count() as u32,
                live_media_mode: if zirvfs::is_installed_system() { 0 } else { 1 },
                active_tasks: tasks,
                active_threads: threads,
            };
            unsafe { write_user_struct(a0, info)? };
            Ok(0)
        }

        Syscall::RtcRead => {
            let now = drivers::rtc::read_utc();
            unsafe { write_user_struct(a0, now)? };
            Ok(0)
        }

        Syscall::ListDrivers => {
            let max = (a1 as usize).min(64);
            let recs: Vec<DriverRecord> = drivers::list_driver_records(max);
            let n = unsafe { write_user_array(a0, &recs)? };
            Ok(n as u64)
        }

        Syscall::ListDevices => {
            let max = (a1 as usize).min(64);
            let recs: Vec<DeviceRecord> = drivers::list_device_records(max);
            let n = unsafe { write_user_array(a0, &recs)? };
            Ok(n as u64)
        }

        Syscall::ListTasks => {
            let max = (a1 as usize).min(64);
            let recs: Vec<TaskRecord> = sched::list_task_records(max);
            let n = unsafe { write_user_array(a0, &recs)? };
            Ok(n as u64)
        }

        Syscall::ListDisks => {
            let max = (a1 as usize).min(32);
            let recs: Vec<DiskRecord> = drivers::storage::list_disk_records(max);
            let n = unsafe { write_user_array(a0, &recs)? };
            Ok(n as u64)
        }

        Syscall::DiskReadSector => {
            let disk_idx = a0 as usize;
            let lba = a1;
            let cap = (a3 as usize).min(drivers::storage::SECTOR_SIZE);
            let mut sector = [0u8; drivers::storage::SECTOR_SIZE];
            drivers::storage::read_sector(disk_idx, lba, &mut sector)?;
            unsafe { copy_to_user(a2, &sector[..cap])? };
            Ok(cap as u64)
        }

        Syscall::GpuInfo => {
            let info = drivers::gpu::info();
            unsafe { write_user_struct(a0, info)? };
            Ok(0)
        }

        Syscall::DisplayListModes => {
            let max = (a1 as usize).min(32);
            let modes: Vec<DisplayMode> = drivers::gpu::list_modes(max);
            let n = unsafe { write_user_array(a0, &modes)? };
            Ok(n as u64)
        }

        Syscall::DisplaySetMode => {
            let _ = drivers::gpu::set_mode(a0 as u32, a1 as u32, a2 as u32, a3 as u32, a4 as u32)?;
            Ok(0)
        }

        Syscall::StoreOp => {
            let op = StoreOp::from_u64(a0).ok_or(Status::InvalidArg)?;
            match op {
                StoreOp::List => {
                    let max = (a4 as usize).min(64);
                    let entries: Vec<StoreEntryInfo> = store::list(max);
                    let n = unsafe { write_user_array(a3, &entries)? };
                    Ok(n as u64)
                }
                StoreOp::Read => {
                    let name = unsafe { copy_from_user_str(a1, (a2 as usize).min(64))? };
                    let data = store::read(&name)?;
                    let cap = (a4 as usize).min(64 * 1024);
                    let n = data.len().min(cap);
                    unsafe { copy_to_user(a3, &data[..n])? };
                    Ok(n as u64)
                }
                StoreOp::Write => {
                    let name = unsafe { copy_from_user_str(a1, (a2 as usize).min(64))? };
                    let data = unsafe { copy_from_user_vec(a3, (a4 as usize).min(64 * 1024))? };
                    let n = store::write(&name, &data)?;
                    Ok(n as u64)
                }
                StoreOp::Delete => {
                    let name = unsafe { copy_from_user_str(a1, (a2 as usize).min(64))? };
                    store::delete(&name)?;
                    Ok(0)
                }
            }
        }

        Syscall::NetInfo => {
            let info = zirvnet::info();
            unsafe { write_user_struct(a0, info)? };
            Ok(0)
        }

        Syscall::NetOp => {
            let op = zirvos_abi::NetOp::from_u64(a0).ok_or(Status::InvalidArg)?;
            match op {
                zirvos_abi::NetOp::DhcpRenew => {
                    zirvnet::dhcp_renew()?;
                    Ok(0)
                }
                zirvos_abi::NetOp::Ping => {
                    let ip = (a1 as u32).to_be_bytes();
                    let timeout_ms = if a2 == 0 { 1500 } else { a2 as u32 };
                    let rtt = zirvnet::ping(ip, timeout_ms)?;
                    Ok(rtt as u64)
                }
                zirvos_abi::NetOp::DnsResolve => {
                    let host = unsafe { copy_from_user_str(a1, (a2 as usize).min(128))? };
                    let ip = zirvnet::dns_resolve(&host)?;
                    Ok(u32::from_be_bytes(ip) as u64)
                }
                zirvos_abi::NetOp::PingEx => {
                    let ip = (a1 as u32).to_be_bytes();
                    let timeout_ms = ((a2 & 0xFFFF) as u32).max(100);
                    let ttl = ((a2 >> 16) & 0xFF) as u8;
                    let res = zirvnet::ping_ex(ip, timeout_ms, ttl)?;
                    unsafe { write_user_struct(a3, res)? };
                    Ok(res.ok as u64)
                }
                zirvos_abi::NetOp::DnsResolveEx => {
                    let host = unsafe { copy_from_user_str(a1, (a2 as usize).min(128))? };
                    let res = zirvnet::dns_resolve_ex(&host)?;
                    unsafe { write_user_struct(a3, res)? };
                    Ok(res.ip_count as u64)
                }
                zirvos_abi::NetOp::DnsReverse => {
                    let ip = (a1 as u32).to_be_bytes();
                    let name = zirvnet::dns_reverse(ip)?;
                    let cap = (a3 as usize).min(128);
                    let n = name.len().min(cap);
                    unsafe { copy_to_user(a2, &name.as_bytes()[..n])? };
                    Ok(n as u64)
                }
                zirvos_abi::NetOp::ArpList => {
                    let max = (a2 as usize).min(32);
                    let recs = zirvnet::arp_list(max);
                    let n = unsafe { write_user_array(a1, &recs)? };
                    Ok(n as u64)
                }
                zirvos_abi::NetOp::ArpResolve => {
                    let ip = (a1 as u32).to_be_bytes();
                    let mac = zirvnet::arp_resolve(ip)?;
                    unsafe { copy_to_user(a2, &mac)? };
                    Ok(0)
                }
                zirvos_abi::NetOp::ArpFlush => {
                    zirvnet::arp_flush();
                    Ok(0)
                }
                zirvos_abi::NetOp::RouteList => {
                    let max = (a2 as usize).min(16);
                    let recs = zirvnet::route_list(max);
                    let n = unsafe { write_user_array(a1, &recs)? };
                    Ok(n as u64)
                }
                zirvos_abi::NetOp::DnsCacheList => {
                    let max = (a2 as usize).min(32);
                    let recs = zirvnet::dns_cache_list(max);
                    let n = unsafe { write_user_array(a1, &recs)? };
                    Ok(n as u64)
                }
                zirvos_abi::NetOp::DnsCacheFlush => {
                    zirvnet::dns_cache_flush();
                    Ok(0)
                }
                zirvos_abi::NetOp::DhcpRelease => {
                    zirvnet::dhcp_release()?;
                    Ok(0)
                }
                zirvos_abi::NetOp::SetStatic => {
                    let cfg: zirvos_abi::StaticNetConfig = unsafe { read_user_struct(a1)? };
                    zirvnet::set_static(cfg)?;
                    Ok(0)
                }
                zirvos_abi::NetOp::TcpProbe => {
                    let ip = (a1 as u32).to_be_bytes();
                    let port = a2 as u16;
                    let timeout_ms = if a3 == 0 { 2000 } else { a3 as u32 };
                    let res = zirvnet::tcp_probe(ip, port, timeout_ms)?;
                    unsafe { write_user_struct(a4, res)? };
                    Ok(res.connected as u64)
                }
                zirvos_abi::NetOp::HttpGet => {
                    let req: zirvos_abi::HttpGetRequest = unsafe { read_user_struct(a1)? };
                    let host = unsafe { copy_from_user_str(req.host_ptr, (req.host_len as usize).min(128))? };
                    let path = unsafe { copy_from_user_str(req.path_ptr, (req.path_len as usize).min(256))? };
                    let cap = (req.out_cap as usize).min(8192);
                    let data = zirvnet::http_get(
                        req.ip,
                        req.port,
                        &host,
                        &path,
                        req.timeout_ms as u32,
                        cap,
                    )?;
                    let n = data.len().min(cap);
                    unsafe { copy_to_user(req.out_ptr, &data[..n])? };
                    Ok(n as u64)
                }
                zirvos_abi::NetOp::SntpSync => {
                    let ip = (a1 as u32).to_be_bytes();
                    let res = zirvnet::sntp_sync(ip)?;
                    unsafe { write_user_struct(a2, res)? };
                    Ok(res.unix_secs)
                }
                zirvos_abi::NetOp::HttpsGet => {
                    let req: zirvos_abi::HttpGetRequest = unsafe { read_user_struct(a1)? };
                    let host = unsafe { copy_from_user_str(req.host_ptr, (req.host_len as usize).min(128))? };
                    let path = unsafe { copy_from_user_str(req.path_ptr, (req.path_len as usize).min(256))? };
                    let cap = (req.out_cap as usize).min(16384);
                    let data = zirvnet::https_get(
                        req.ip,
                        req.port,
                        &host,
                        &path,
                        req.timeout_ms as u32,
                        cap,
                    )?;
                    let n = data.len().min(cap);
                    unsafe { copy_to_user(req.out_ptr, &data[..n])? };
                    Ok(n as u64)
                }
                zirvos_abi::NetOp::WifiStatus => {
                    let st = drivers::wifi::status();
                    unsafe { write_user_struct(a1, st)? };
                    Ok(st.present as u64)
                }
                zirvos_abi::NetOp::WifiScan => {
                    let max = (a2 as usize).min(32);
                    let aps = drivers::wifi::scan(max);
                    let n = unsafe { write_user_array(a1, &aps)? };
                    Ok(n as u64)
                }
                zirvos_abi::NetOp::WifiConnect => {
                    let mut req: zirvos_abi::WifiConnectRequest = unsafe { read_user_struct(a1)? };
                    let res = drivers::wifi::connect(&req);
                    zirvfs::crypto::zeroize(&mut req.passphrase);
                    res?;
                    Ok(0)
                }
                zirvos_abi::NetOp::BtStatus => {
                    let st = drivers::bt_hci::status();
                    unsafe { write_user_struct(a1, st)? };
                    Ok(st.present as u64)
                }
                zirvos_abi::NetOp::BtScan => {
                    let max = (a2 as usize).min(32);
                    let devs = drivers::bt_hci::scan(max);
                    let n = unsafe { write_user_array(a1, &devs)? };
                    Ok(n as u64)
                }
                zirvos_abi::NetOp::WifiPower => {
                    drivers::wifi::set_power(a1 != 0)?;
                    Ok(0)
                }
                zirvos_abi::NetOp::WifiDisconnect => {
                    drivers::wifi::disconnect()?;
                    Ok(0)
                }
                zirvos_abi::NetOp::BtPower => {
                    drivers::bt_hci::set_power(a1 != 0)?;
                    Ok(0)
                }
                zirvos_abi::NetOp::BtConnect => {
                    let bd: [u8; 6] = unsafe { read_user_struct(a1)? };
                    drivers::bt_hci::connect(bd)?;
                    Ok(0)
                }
                zirvos_abi::NetOp::BtDisconnect => {
                    let bd: [u8; 6] = unsafe { read_user_struct(a1)? };
                    drivers::bt_hci::disconnect(bd)?;
                    Ok(0)
                }
                zirvos_abi::NetOp::BtAudioConnect => {
                    let bd: [u8; 6] = unsafe { read_user_struct(a1)? };
                    drivers::bt_hci::connect_audio(bd)?;
                    Ok(0)
                }
                zirvos_abi::NetOp::BtAudioShare => {
                    if a1 == 0 {
                        drivers::bt_audio::set_audio_sharing(false);
                    } else if a1 == 1 {
                        drivers::bt_audio::set_audio_sharing(true);
                        let _ = drivers::audio::set_sink_mode(drivers::audio::AUDIO_SINK_BT_SHARE);
                    }
                    let on = if drivers::bt_audio::audio_sharing_enabled() { 1u64 } else { 0u64 };
                    let sinks = (drivers::bt_audio::active_sinks() as u64) & 0xFF;
                    Ok(on | (sinks << 8))
                }
                zirvos_abi::NetOp::AndroidStatus => {
                    let report = drivers::usb_android::status_report();
                    let cap = (a2 as usize).min(1024);
                    let n = report.len().min(cap);
                    unsafe { copy_to_user(a1, &report.as_bytes()[..n])? };
                    Ok(n as u64)
                }
                zirvos_abi::NetOp::AndroidTetherEnable => {
                    if zirvnet::attach_android_usb_tether(true) {
                        Ok(1)
                    } else {
                        Err(Status::NotFound)
                    }
                }
                zirvos_abi::NetOp::HwDriverReport => {
                    let (zpk_r, zpk_c, _zpk_cnt) = drivers::zpk::compression_stats();
                    let saved_pct = if zpk_r > 0 { ((zpk_r - zpk_c) * 100) / zpk_r } else { 0 };
                    let tp = drivers::touchpad_hal::summary_line();
                    let usb_list = drivers::usb_storage::summary_lines();
                    let usb_str = if usb_list.is_empty() {
                        alloc::string::String::from("None attached (USB BOT/SCSI ready)")
                    } else {
                        usb_list.join("; ")
                    };
                    let and_str = drivers::usb_android::summary_line();
                    let bt_share = if drivers::bt_audio::audio_sharing_enabled() { "ON" } else { "OFF" };
                    let report = alloc::format!(
                        "Compressed Driver/FW (ZPK1): {} KiB -> {} KiB ({}% saved, RTL8723DE WiFi+BT+HWDB)\nTouchpad HAL: {}\nUSB Pendrives: {}\nAndroid USB: {}\nBT Audio Sink: {} ({} active, Audio Sharing: {})",
                        zpk_r / 1024,
                        zpk_c / 1024,
                        saved_pct,
                        tp,
                        usb_str,
                        and_str,
                        drivers::audio::sink_mode_name(drivers::audio::sink_mode()),
                        drivers::bt_audio::active_sinks(),
                        bt_share
                    );
                    let cap = (a2 as usize).min(1536);
                    let n = report.len().min(cap);
                    unsafe { copy_to_user(a1, &report.as_bytes()[..n])? };
                    Ok(n as u64)
                }
            }
        }

        Syscall::AudioInfo => {
            let info = drivers::audio::info();
            unsafe { write_user_struct(a0, info)? };
            Ok(0)
        }

        Syscall::AudioOp => {
            let op = zirvos_abi::AudioOp::from_u64(a0).ok_or(Status::InvalidArg)?;
            match op {
                zirvos_abi::AudioOp::SetVolume => {
                    drivers::audio::set_volume((a1 as u8).min(100));
                    Ok(0)
                }
                zirvos_abi::AudioOp::SetMute => {
                    drivers::audio::set_mute(a1 != 0);
                    Ok(0)
                }
                zirvos_abi::AudioOp::PlayTone => {
                    let freq = if a1 == 0 { 440 } else { a1 as u32 };
                    let ms = if a2 == 0 { 100 } else { a2 as u32 };
                    drivers::audio::play_tone(freq, ms);
                    Ok(0)
                }
                zirvos_abi::AudioOp::PlayChime => {
                    drivers::audio::play_chime();
                    Ok(0)
                }
                zirvos_abi::AudioOp::SetSink => {
                    let mode = drivers::audio::set_sink_mode(a1 as u8);
                    Ok(mode as u64)
                }
                zirvos_abi::AudioOp::GetSink => {
                    let mode = drivers::audio::sink_mode() as u64;
                    let sinks = (drivers::bt_audio::active_sinks() as u64) & 0xFF;
                    let share = if drivers::bt_audio::audio_sharing_enabled() { 1u64 } else { 0u64 };
                    Ok(mode | (sinks << 8) | (share << 16))
                }
                zirvos_abi::AudioOp::GetProbe => {
                    let report = drivers::audio::probe_report();
                    let cap = (a2 as usize).min(1536);
                    let n = report.len().min(cap);
                    unsafe { copy_to_user(a1, &report.as_bytes()[..n])? };
                    Ok(n as u64)
                }
            }
        }

        Syscall::PowerControl => {
            let action = PowerAction::from_u64(a0).ok_or(Status::InvalidArg)?;
            match action {
                PowerAction::Reboot => drivers::power::reboot(),
                PowerAction::Shutdown => drivers::power::shutdown(),
            }
        }

        Syscall::PowerInfo => {
            let info = drivers::power::query_power_info();
            unsafe { write_user_struct(a0, info)? };
            Ok(0)
        }

        Syscall::GpuOp => {
            let op = zirvos_abi::GpuOp::from_u64(a0).ok_or(Status::InvalidArg)?;
            match op {
                zirvos_abi::GpuOp::QueryCaps => {
                    let caps = drivers::gpu::query_caps();
                    unsafe { write_user_struct(a1, caps)? };
                    Ok(0)
                }
                zirvos_abi::GpuOp::Submit3D => {
                    let vmo_h = Handle::from_raw(a1 as u32);
                    let offset = a2;
                    let len = (a3 as usize).min(16 * 1024);
                    if len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let vmo = sched::with_current_task(|task| -> KResult<_> {
                        Ok(task
                            .handles
                            .get_with_rights(vmo_h, Rights::READ)?
                            .object
                            .as_vmo()?
                            .clone())
                    })??;
                    let mut buf = alloc::vec![0u8; len];
                    vmo.read(offset, &mut buf)?;
                    let fence = drivers::gpu::submit_3d(&buf)?;
                    Ok(fence)
                }
                zirvos_abi::GpuOp::WaitFence => Ok(0),
                zirvos_abi::GpuOp::Blit2D => {
                    drivers::gpu::blit_2d(a1 as u32, a2 as u32, a3 as u32, a4 as u32)?;
                    Ok(0)
                }
            }
        }

        Syscall::FsOp => {
            let op = zirvos_abi::FsOp::from_u64(a0).ok_or(Status::InvalidArg)?;
            match op {
                zirvos_abi::FsOp::Info => {
                    let info = zirvfs::info();
                    unsafe { write_user_struct(a1, info)? };
                    Ok(0)
                }
                zirvos_abi::FsOp::List => {
                    let p_len = (a2 as usize).min(96);
                    let prefix = if p_len > 0 {
                        unsafe { copy_from_user_str(a1, p_len)? }
                    } else {
                        String::new()
                    };
                    let max = (a4 as usize).min(64);
                    let entries = zirvfs::list(&prefix, max)?;
                    let n = unsafe { write_user_array(a3, &entries)? };
                    Ok(n as u64)
                }
                zirvos_abi::FsOp::Read => {
                    let p_len = (a2 as usize).min(96);
                    if p_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let path = unsafe { copy_from_user_str(a1, p_len)? };
                    let data = zirvfs::read_file(&path)?;
                    let cap = (a4 as usize).min(256 * 1024);
                    let n = data.len().min(cap);
                    unsafe { copy_to_user(a3, &data[..n])? };
                    Ok(n as u64)
                }
                zirvos_abi::FsOp::Write => {
                    let p_len = (a2 as usize).min(96);
                    if p_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let path = unsafe { copy_from_user_str(a1, p_len)? };
                    let d_len = (a4 as usize).min(256 * 1024);
                    let data = unsafe { copy_from_user_vec(a3, d_len)? };
                    let ver = zirvfs::write_file(&path, &data)?;
                    Ok(ver as u64)
                }
                zirvos_abi::FsOp::Delete => {
                    let p_len = (a2 as usize).min(96);
                    if p_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let path = unsafe { copy_from_user_str(a1, p_len)? };
                    zirvfs::delete_file(&path)?;
                    Ok(0)
                }
                zirvos_abi::FsOp::Mkdir => {
                    let p_len = (a2 as usize).min(96);
                    if p_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let path = unsafe { copy_from_user_str(a1, p_len)? };
                    zirvfs::mkdir(&path)?;
                    Ok(0)
                }
                zirvos_abi::FsOp::Commit => {
                    let m_len = (a2 as usize).min(128);
                    let msg = if m_len > 0 {
                        unsafe { copy_from_user_str(a1, m_len)? }
                    } else {
                        String::new()
                    };
                    let cid = zirvfs::commit(&msg)?;
                    Ok(cid as u64)
                }
                zirvos_abi::FsOp::Log => {
                    let max = (a2 as usize).min(32);
                    let commits = zirvfs::log(max)?;
                    let n = unsafe { write_user_array(a1, &commits)? };
                    Ok(n as u64)
                }
                zirvos_abi::FsOp::BranchCreate => {
                    let n_len = (a2 as usize).min(32);
                    if n_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let name = unsafe { copy_from_user_str(a1, n_len)? };
                    zirvfs::create_branch(&name)?;
                    Ok(0)
                }
                zirvos_abi::FsOp::BranchList => {
                    let max = (a2 as usize).min(16);
                    let branches = zirvfs::list_branches(max)?;
                    let n = unsafe { write_user_array(a1, &branches)? };
                    Ok(n as u64)
                }
                zirvos_abi::FsOp::Checkout => {
                    let t_len = (a2 as usize).min(32);
                    if t_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let target = unsafe { copy_from_user_str(a1, t_len)? };
                    zirvfs::checkout(&target)?;
                    Ok(0)
                }
                zirvos_abi::FsOp::FileVersions => {
                    let p_len = (a2 as usize).min(96);
                    if p_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let path = unsafe { copy_from_user_str(a1, p_len)? };
                    let max = (a4 as usize).min(32);
                    let vers = zirvfs::file_versions(&path, max)?;
                    let n = unsafe { write_user_array(a3, &vers)? };
                    Ok(n as u64)
                }
                zirvos_abi::FsOp::RollbackFile => {
                    let p_len = (a2 as usize).min(96);
                    if p_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let path = unsafe { copy_from_user_str(a1, p_len)? };
                    let new_ver = zirvfs::rollback_file(&path, a3 as u32)?;
                    Ok(new_ver as u64)
                }
                zirvos_abi::FsOp::Scrub => {
                    let res = zirvfs::scrub()?;
                    unsafe { write_user_struct(a1, res)? };
                    Ok(res.blocks_healed as u64)
                }
                zirvos_abi::FsOp::InjectCorrupt => {
                    let p_len = (a2 as usize).min(96);
                    if p_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let path = unsafe { copy_from_user_str(a1, p_len)? };
                    let lba = zirvfs::inject_corrupt(&path)?;
                    Ok(lba)
                }
                zirvos_abi::FsOp::WearStats => {
                    let st = zirvfs::wear_stats()?;
                    unsafe { write_user_struct(a1, st)? };
                    Ok(0)
                }
                zirvos_abi::FsOp::IoStats => {
                    let st = zirvfs::io_stats()?;
                    unsafe { write_user_struct(a1, st)? };
                    Ok(0)
                }
                zirvos_abi::FsOp::SetProfile => {
                    let prof = zirvos_abi::FsMediaProfile::from_u64(a1).ok_or(Status::InvalidArg)?;
                    zirvfs::set_media_profile(prof)?;
                    Ok(0)
                }
                zirvos_abi::FsOp::SetRedundancy => {
                    let red = zirvos_abi::FsRedundancy::from_u64(a1).ok_or(Status::InvalidArg)?;
                    zirvfs::set_redundancy(red)?;
                    Ok(0)
                }
                zirvos_abi::FsOp::Sync => {
                    let txg = zirvfs::sync()?;
                    Ok(txg)
                }
                zirvos_abi::FsOp::ProbeDisk => {
                    let info = zirvfs::tools::probe_disk(a1 as usize)?;
                    unsafe { write_user_struct(a2, info)? };
                    Ok(0)
                }
                zirvos_abi::FsOp::FormatZirvFs => {
                    let req = unsafe { read_user_struct::<zirvos_abi::FormatRequest>(a1)? };
                    let txg = zirvfs::tools::format_zirvfs(&req)?;
                    Ok(txg)
                }
                zirvos_abi::FsOp::FormatFat32 => {
                    let req = unsafe { read_user_struct::<zirvos_abi::FormatRequest>(a1)? };
                    let clusters = zirvfs::tools::format_fat32(&req)?;
                    Ok(clusters)
                }
                zirvos_abi::FsOp::WipeDisk => {
                    zirvfs::tools::wipe_disk(a1 as usize, a2 != 0)?;
                    Ok(0)
                }
                zirvos_abi::FsOp::MountDisk => {
                    let txg = zirvfs::mount_disk(a1 as usize)?;
                    Ok(txg)
                }
                zirvos_abi::FsOp::Unmount => {
                    zirvfs::unmount()?;
                    Ok(0)
                }
                zirvos_abi::FsOp::PartInitGpt => {
                    zirvfs::tools::part_init_gpt(a1 as usize, a2 != 0)?;
                    Ok(0)
                }
                zirvos_abi::FsOp::PartList => {
                    let max = (a3 as usize).min(32);
                    let parts = zirvfs::tools::list_partitions(a1 as usize, max)?;
                    let n = unsafe { write_user_array(a2, &parts)? };
                    Ok(n as u64)
                }
                zirvos_abi::FsOp::PartAdd => {
                    let req = unsafe { read_user_struct::<zirvos_abi::PartAddRequest>(a1)? };
                    let pidx = zirvfs::tools::part_add(&req)?;
                    Ok(pidx as u64)
                }
                zirvos_abi::FsOp::DiskBench => {
                    let res = zirvfs::tools::disk_bench(a1 as usize)?;
                    unsafe { write_user_struct(a2, res)? };
                    Ok(0)
                }
                zirvos_abi::FsOp::FormatExfat => {
                    let req = unsafe { read_user_struct::<zirvos_abi::FormatRequest>(a1)? };
                    let clusters = zirvfs::tools::format_exfat(&req)?;
                    Ok(clusters)
                }
                zirvos_abi::FsOp::MountList => {
                    let max = (a2 as usize).min(24);
                    let mounts = zirvfs::list_mounts(max);
                    let n = unsafe { write_user_array(a1, &mounts)? };
                    Ok(n as u64)
                }
                zirvos_abi::FsOp::MountAt => {
                    let mp_len = (a3 as usize).min(48);
                    let mp = if mp_len > 0 {
                        unsafe { copy_from_user_str(a2, mp_len)? }
                    } else {
                        String::new()
                    };
                    let ro = (a4 & 1) != 0;
                    let kind = zirvfs::mount_at(a1 as usize, &mp, ro)?;
                    Ok(kind)
                }
                zirvos_abi::FsOp::UnmountPath => {
                    let mp_len = (a2 as usize).min(48);
                    if mp_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let mp = unsafe { copy_from_user_str(a1, mp_len)? };
                    zirvfs::unmount_path(&mp)?;
                    Ok(0)
                }
                zirvos_abi::FsOp::UnlockVolume => {
                    let plen = (a2 as usize).min(64);
                    if plen == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let mut pass = unsafe { copy_from_user_vec(a1, plen)? };
                    let res = zirvfs::unlock_volume(&pass);
                    zirvfs::crypto::zeroize(&mut pass);
                    res?;
                    Ok(0)
                }
                zirvos_abi::FsOp::LockVolume => {
                    zirvfs::lock_volume()?;
                    Ok(0)
                }
                zirvos_abi::FsOp::SetFileFlags => {
                    let p_len = (a2 as usize).min(96);
                    if p_len == 0 {
                        return Err(Status::InvalidArg);
                    }
                    let path = unsafe { copy_from_user_str(a1, p_len)? };
                    zirvfs::set_file_flags(&path, a3 as u8)?;
                    Ok(0)
                }
                zirvos_abi::FsOp::FormatZirvFsEx => {
                    let mut req =
                        unsafe { read_user_struct::<zirvos_abi::FormatZirvFsExRequest>(a1)? };
                    let res = zirvfs::tools::format_zirvfs_ex(&req);
                    zirvfs::crypto::zeroize(&mut req.passphrase);
                    let txg = res?;
                    Ok(txg)
                }
                zirvos_abi::FsOp::InstallEsp => {
                    let written = zirvfs::tools::install_uefi_esp(
                        a1 as usize,
                        a2 as u32,
                        (a3 & 0x01) != 0,
                    )?;
                    Ok(written)
                }
                zirvos_abi::FsOp::ApplyOtaEsp => {
                    let c_len = (a2 as usize).min(16);
                    let chan = if c_len > 0 {
                        unsafe { copy_from_user_str(a1, c_len)? }
                    } else {
                        alloc::string::String::from("beta")
                    };
                    let bytes = zirvfs::tools::apply_full_ota_esp(&chan)?;
                    Ok(bytes)
                }
            }
        }

        Syscall::SecurityOp => {
            let op = zirvos_abi::SecurityOp::from_u64(a0).ok_or(Status::InvalidArg)?;
            match op {
                zirvos_abi::SecurityOp::Status => {
                    let st = security::status();
                    unsafe { write_user_struct(a1, st)? };
                    Ok(0)
                }
                zirvos_abi::SecurityOp::AuditLog => {
                    let max = (a2 as usize).min(64);
                    let recs = security::audit_log(max);
                    let n = unsafe { write_user_array(a1, &recs)? };
                    Ok(n as u64)
                }
                zirvos_abi::SecurityOp::VerifyRoot => {
                    let ok = security::verify_now();
                    Ok(if ok { 1 } else { 0 })
                }
                zirvos_abi::SecurityOp::GetEntropy => {
                    let len = (a2 as usize).min(256);
                    let mut buf = vec![0u8; len];
                    security::random_bytes(&mut buf);
                    unsafe { copy_to_user(a1, &buf)? };
                    zirvfs::crypto::zeroize(&mut buf);
                    Ok(len as u64)
                }
            }
        }

        Syscall::HardwareCaps => {
            let caps = crate::arch::caps::snapshot();
            unsafe { write_user_struct(a0, caps)? };
            Ok(caps.features)
        }

        Syscall::UserOp => {
            let op = zirvos_abi::UserOp::from_u64(a0).ok_or(Status::InvalidArg)?;
            match op {
                zirvos_abi::UserOp::SessionInfo => {
                    let info = crate::users::session_info();
                    unsafe { write_user_struct(a1, info)? };
                    Ok(info.uid as u64)
                }
                zirvos_abi::UserOp::ListUsers => {
                    let max = (a2 as usize).min(16);
                    let list = crate::users::list_users(max);
                    let n = unsafe { write_user_array(a1, &list)? };
                    Ok(n as u64)
                }
                zirvos_abi::UserOp::Login => {
                    let user = unsafe { copy_from_user_str(a1, (a2 as usize).min(32))? };
                    let pass = if a4 > 0 {
                        unsafe { copy_from_user_str(a3, (a4 as usize).min(64))? }
                    } else {
                        String::new()
                    };
                    let uid = crate::users::login(&user, &pass)?;
                    Ok(uid as u64)
                }
                zirvos_abi::UserOp::LockOrLogout => {
                    crate::users::lock_or_logout(a1 != 0);
                    Ok(0)
                }
                zirvos_abi::UserOp::ElevateAdmin => {
                    let pass = if a2 > 0 {
                        unsafe { copy_from_user_str(a1, (a2 as usize).min(64))? }
                    } else {
                        String::new()
                    };
                    let ttl = if a3 == 0 { 300 } else { a3 };
                    let granted = crate::users::elevate_admin(&pass, ttl)?;
                    Ok(granted)
                }
                zirvos_abi::UserOp::DropAdmin => {
                    crate::users::drop_admin();
                    Ok(0)
                }
                zirvos_abi::UserOp::CreateUser => {
                    let mut req: zirvos_abi::UserCreateRequest = unsafe { read_user_struct(a1)? };
                    let res = crate::users::create_user(&req);
                    zirvfs::crypto::zeroize(&mut req.password);
                    let uid = res?;
                    Ok(uid as u64)
                }
                zirvos_abi::UserOp::DeleteUser => {
                    let user = unsafe { copy_from_user_str(a1, (a2 as usize).min(32))? };
                    crate::users::delete_user(&user)?;
                    Ok(0)
                }
                zirvos_abi::UserOp::SetPointerSpeed => {
                    drivers::mouse::set_pointer_speed_pct(a1 as u16);
                    Ok(drivers::mouse::pointer_speed_pct() as u64)
                }
            }
        }
    }
}
