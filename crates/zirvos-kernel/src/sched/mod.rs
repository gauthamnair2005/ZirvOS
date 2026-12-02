//! Preemptive Priority-Based Scheduler, `Task` (Process) & `Thread` Management.
//!
//! ZirvOS does NOT use POSIX `fork()` or `exec()`. Tasks are explicitly constructed
//! with an isolated `AddressSpace`, `Vmar`, and `HandleTable`, then populated with
//! capability handles and threads.

pub mod elf_loader;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use crate::arch::apic::NS_PER_TICK;
use crate::arch::context::{
    enter_userspace, fpu_restore, fpu_save, zirvos_switch_context, zirvos_thread_trampoline,
    FpuState, InitialContextFrame,
};
use crate::arch::percpu;
use crate::cap::HandleTable;
use crate::mm::kernel_pml4_phys;
use crate::mm::paging::AddressSpace;
use crate::mm::vmar::Vmar;
use crate::sync::IrqSpinLock;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{Handle, TaskInfo};

const KERNEL_STACK_SIZE: usize = 16 * 1024;
const DEFAULT_TIMESLICE_TICKS: u32 = 5; // 50 ms at 100 Hz

static MONOTONIC_NS: AtomicU64 = AtomicU64::new(0);
static SCHED_READY: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
#[allow(dead_code)]
pub enum Priority {
    Idle = 0,
    Normal = 1,
    High = 2,
    Realtime = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadState {
    Ready,
    Running,
    Sleeping(u64), // wake deadline in monotonic ns
    Exited(i64),
}

/// Process / Protection Domain owning an `AddressSpace`, `Vmar`, and `HandleTable`.
#[allow(dead_code)]
pub struct Task {
    pub id: u64,
    pub name: String,
    pub address_space: AddressSpace,
    pub vmar: Vmar,
    pub handles: HandleTable,
}

/// Schedulable unit of execution with its own Ring-0 kernel stack.
pub struct Thread {
    pub id: u64,
    pub task_id: u64,
    #[allow(dead_code)]
    pub name: String,
    pub priority: Priority,
    pub state: ThreadState,
    pub timeslice: u32,
    pub kernel_rsp: u64,
    pub kernel_stack_top: u64,
    pub fpu: Box<FpuState>,
    _kernel_stack: Vec<u8>,
}

struct UserStartParams {
    entry_rip: u64,
    user_rsp: u64,
    bootstrap_handle: u64,
}

struct Scheduler {
    next_task_id: u64,
    next_thread_id: u64,
    current_thread_id: u64,
    tasks: BTreeMap<u64, Box<Task>>,
    threads: BTreeMap<u64, Box<Thread>>,
    ready_queues: [VecDeque<u64>; 4],
}

impl Scheduler {
    const fn new() -> Self {
        Self {
            next_task_id: 1,
            next_thread_id: 1,
            current_thread_id: 0,
            tasks: BTreeMap::new(),
            threads: BTreeMap::new(),
            ready_queues: [
                VecDeque::new(),
                VecDeque::new(),
                VecDeque::new(),
                VecDeque::new(),
            ],
        }
    }

    fn enqueue(&mut self, tid: u64, prio: Priority) {
        self.ready_queues[prio as usize].push_back(tid);
    }

    fn pop_next_ready(&mut self) -> Option<u64> {
        for p in (0..4).rev() {
            while let Some(tid) = self.ready_queues[p].pop_front() {
                if let Some(t) = self.threads.get(&tid) {
                    if t.state == ThreadState::Ready {
                        return Some(tid);
                    }
                }
            }
        }
        None
    }
}

static SCHEDULER: IrqSpinLock<Scheduler> = IrqSpinLock::new(Scheduler::new());

/// Current monotonic kernel uptime in nanoseconds.
#[inline]
pub fn monotonic_ns() -> u64 {
    MONOTONIC_NS.load(Ordering::Relaxed)
}

/// Initialize the scheduler with Kernel Task 0 and the boot/idle thread (Thread 0).
pub fn init(boot_stack_top: u64) {
    let mut sched = SCHEDULER.lock();
    let kernel_task = Box::new(Task {
        id: 0,
        name: String::from("zirvium.kernel"),
        address_space: AddressSpace::from_raw(kernel_pml4_phys()),
        vmar: Vmar::new(),
        handles: HandleTable::new(),
    });
    sched.tasks.insert(0, kernel_task);

    let boot_thread = Box::new(Thread {
        id: 0,
        task_id: 0,
        name: String::from("kernel.idle"),
        priority: Priority::Idle,
        state: ThreadState::Running,
        timeslice: DEFAULT_TIMESLICE_TICKS,
        kernel_rsp: 0,
        kernel_stack_top: boot_stack_top,
        fpu: Box::new(FpuState::new_clean()),
        _kernel_stack: Vec::new(),
    });
    sched.threads.insert(0, boot_thread);
    sched.current_thread_id = 0;

    percpu::current().current_thread.store(0, Ordering::Relaxed);
    percpu::current().current_task.store(0, Ordering::Relaxed);
    SCHED_READY.store(true, Ordering::Release);
}

/// Spawn a new Ring-0 kernel thread inside Kernel Task 0.
#[allow(dead_code)]
pub fn spawn_kernel_thread(
    name: &str,
    entry: extern "C" fn(u64),
    arg: u64,
    priority: Priority,
) -> u64 {
    let mut sched = SCHEDULER.lock();
    let tid = sched.next_thread_id;
    sched.next_thread_id += 1;

    let mut stack = alloc::vec![0u8; KERNEL_STACK_SIZE];
    let stack_top = (stack.as_mut_ptr() as u64 + KERNEL_STACK_SIZE as u64) & !0xF;
    let frame_addr = stack_top - (core::mem::size_of::<InitialContextFrame>() as u64);

    unsafe {
        let frame = &mut *(frame_addr as *mut InitialContextFrame);
        *frame = InitialContextFrame {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: arg,
            rbx: entry as usize as u64,
            rbp: 0,
            rip: zirvos_thread_trampoline as *const () as usize as u64,
        };
    }

    let thread = Box::new(Thread {
        id: tid,
        task_id: 0,
        name: String::from(name),
        priority,
        state: ThreadState::Ready,
        timeslice: DEFAULT_TIMESLICE_TICKS,
        kernel_rsp: frame_addr,
        kernel_stack_top: stack_top,
        fpu: Box::new(FpuState::new_clean()),
        _kernel_stack: stack,
    });

    sched.threads.insert(tid, thread);
    sched.enqueue(tid, priority);
    tid
}

/// Ring-0 trampoline that drops into Ring 3 for a newly spawned user-mode thread.
extern "C" fn user_thread_entry_trampoline(params_ptr: u64) {
    let params = unsafe { Box::from_raw(params_ptr as *mut UserStartParams) };
    unsafe {
        enter_userspace(params.entry_rip, params.user_rsp, params.bootstrap_handle);
    }
}

/// Create a new isolated Ring-3 `Task` from an ELF64 image, grant it an optional
/// initial capability, and schedule its main thread.
pub fn spawn_user_task(
    name: &str,
    elf_bytes: &[u8],
    initial_cap: Option<(crate::object::KObject, zirvos_abi::Rights)>,
) -> KResult<(u64, u64)> {
    let mut address_space = AddressSpace::new_user()?;
    let mut vmar = Vmar::new();
    let loaded = elf_loader::load_user_elf(elf_bytes, &mut address_space, &mut vmar)?;

    let mut handles = HandleTable::new();
    let bootstrap_handle = if let Some((obj, rights)) = initial_cap {
        handles.insert(obj, rights)?.raw() as u64
    } else {
        Handle::INVALID.raw() as u64
    };

    let params = Box::new(UserStartParams {
        entry_rip: loaded.entry_rip,
        user_rsp: loaded.user_rsp,
        bootstrap_handle,
    });
    let params_raw = Box::into_raw(params) as u64;

    let mut sched = SCHEDULER.lock();
    let task_id = sched.next_task_id;
    sched.next_task_id += 1;

    let task = Box::new(Task {
        id: task_id,
        name: String::from(name),
        address_space,
        vmar,
        handles,
    });
    sched.tasks.insert(task_id, task);

    let tid = sched.next_thread_id;
    sched.next_thread_id += 1;

    let mut stack = alloc::vec![0u8; KERNEL_STACK_SIZE];
    let stack_top = (stack.as_mut_ptr() as u64 + KERNEL_STACK_SIZE as u64) & !0xF;
    let frame_addr = stack_top - (core::mem::size_of::<InitialContextFrame>() as u64);

    unsafe {
        let frame = &mut *(frame_addr as *mut InitialContextFrame);
        *frame = InitialContextFrame {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: params_raw,
            rbx: user_thread_entry_trampoline as *const () as usize as u64,
            rbp: 0,
            rip: zirvos_thread_trampoline as *const () as usize as u64,
        };
    }

    let thread = Box::new(Thread {
        id: tid,
        task_id,
        name: String::from(name),
        priority: Priority::Normal,
        state: ThreadState::Ready,
        timeslice: DEFAULT_TIMESLICE_TICKS,
        kernel_rsp: frame_addr,
        kernel_stack_top: stack_top,
        fpu: Box::new(FpuState::new_clean()),
        _kernel_stack: stack,
    });

    sched.threads.insert(tid, thread);
    sched.enqueue(tid, Priority::Normal);
    Ok((task_id, tid))
}

/// Core reschedule function: selects the highest-priority ready thread and performs context switch.
fn reschedule(requeue_current: bool) {
    if !SCHED_READY.load(Ordering::Acquire) {
        return;
    }
    let sched = SCHEDULER.lock();
    reschedule_locked(sched, requeue_current);
}

/// Perform context switch while ALREADY holding `SCHEDULER` lock (with local IRQs masked).
/// Eliminates any interrupt race window between marking a thread Sleeping/Exited and switching away.
fn reschedule_locked(mut sched: crate::sync::IrqSpinGuard<'_, Scheduler>, requeue_current: bool) {
    let curr_id = sched.current_thread_id;

    // Wake any sleeping threads whose deadlines have elapsed (zero heap allocations in IRQ path!).
    let now = monotonic_ns();
    let mut woken = [(0u64, Priority::Idle); 64];
    let mut woken_len = 0usize;
    for (&tid, thread) in sched.threads.iter_mut() {
        if let ThreadState::Sleeping(deadline) = thread.state {
            if now >= deadline {
                thread.state = ThreadState::Ready;
                if woken_len < woken.len() {
                    woken[woken_len] = (tid, thread.priority);
                    woken_len += 1;
                }
            }
        }
    }
    for &(tid, prio) in &woken[..woken_len] {
        sched.enqueue(tid, prio);
    }

    // Re-enqueue current thread if it is still runnable.
    if requeue_current {
        if let Some(curr) = sched.threads.get_mut(&curr_id) {
            if curr.state == ThreadState::Running {
                curr.state = ThreadState::Ready;
                curr.timeslice = DEFAULT_TIMESLICE_TICKS;
                let prio = curr.priority;
                sched.enqueue(curr_id, prio);
            }
        }
    }

    let Some(next_id) = sched.pop_next_ready() else {
        // Nothing else ready; keep running current if runnable, else fall back to Thread 0 (idle).
        if let Some(curr) = sched.threads.get_mut(&curr_id) {
            if curr.state == ThreadState::Ready || curr.state == ThreadState::Running {
                curr.state = ThreadState::Running;
                return;
            }
        }
        return;
    };

    if next_id == curr_id {
        if let Some(curr) = sched.threads.get_mut(&curr_id) {
            curr.state = ThreadState::Running;
        }
        return;
    }

    let old_task_id = sched.threads.get(&curr_id).map(|t| t.task_id).unwrap_or(0);
    let (new_task_id, new_rsp, new_kstack_top, new_fpu_ptr) = {
        let next = sched.threads.get_mut(&next_id).unwrap();
        next.state = ThreadState::Running;
        next.timeslice = DEFAULT_TIMESLICE_TICKS;
        let fp: *const FpuState = &*next.fpu;
        (next.task_id, next.kernel_rsp, next.kernel_stack_top, fp)
    };

    let (old_rsp_ptr, old_fpu_ptr): (*mut u64, *mut FpuState) = {
        let curr = sched.threads.get_mut(&curr_id).unwrap();
        let fp: *mut FpuState = &mut *curr.fpu;
        (&mut curr.kernel_rsp as *mut u64, fp)
    };

    let old_pml4 = sched
        .tasks
        .get(&old_task_id)
        .map(|t| t.address_space.pml4_phys())
        .unwrap_or_else(kernel_pml4_phys);
    let new_pml4 = sched
        .tasks
        .get(&new_task_id)
        .map(|t| t.address_space.pml4_phys())
        .unwrap_or_else(kernel_pml4_phys);

    sched.current_thread_id = next_id;
    percpu::current()
        .current_thread
        .store(next_id, Ordering::Relaxed);
    percpu::current()
        .current_task
        .store(new_task_id, Ordering::Relaxed);
    percpu::set_kernel_stack(new_kstack_top);

    if crate::arch::has_fxsr() {
        unsafe {
            fpu_save(old_fpu_ptr);
            fpu_restore(new_fpu_ptr);
        }
    }

    if new_pml4 != old_pml4 {
        unsafe { crate::arch::write_cr3(new_pml4) };
    }

    // Perform raw register/stack context switch while holding SCHEDULER lock.
    // On return (when this thread is switched back in), `sched` drops and unlocks cleanly.
    unsafe {
        zirvos_switch_context(old_rsp_ptr, new_rsp);
    }
}

/// Called by `zirvos_thread_trampoline` on the very first run of a newly created thread.
#[no_mangle]
extern "C" fn zirvos_sched_post_switch() {
    unsafe {
        SCHEDULER.force_unlock();
    }
    crate::arch::enable_interrupts();
}

/// Called if a kernel thread's entry function returns normally.
#[no_mangle]
extern "C" fn zirvos_sched_thread_return(code: i64) -> ! {
    exit_current_thread(code)
}

/// Periodic timer interrupt hook (250 Hz).
pub fn on_timer_tick() {
    let now = MONOTONIC_NS.fetch_add(NS_PER_TICK, Ordering::Relaxed) + NS_PER_TICK;
    percpu::current().ticks.fetch_add(1, Ordering::Relaxed);

    // Halt finished one-shot audio DMA streams cleanly (lock-free fast path when idle).
    crate::drivers::audio::on_timer_tick(now);

    if !SCHED_READY.load(Ordering::Acquire) {
        return;
    }

    // Expire armed kernel `Timer` objects and notify their bound `Port`s.
    crate::object::timer::tick_timers(now);

    // Check if current thread exhausted its timeslice or any sleeping thread is due to wake.
    let should_preempt = {
        let mut sched = SCHEDULER.lock();
        let curr_id = sched.current_thread_id;
        let has_higher_ready = sched.ready_queues[Priority::Realtime as usize].len()
            + sched.ready_queues[Priority::High as usize].len()
            + sched.ready_queues[Priority::Normal as usize].len()
            > 0;
        let has_due_sleeper = sched
            .threads
            .values()
            .any(|t| matches!(t.state, ThreadState::Sleeping(deadline) if now >= deadline));
        let curr = sched.threads.get_mut(&curr_id);
        match curr {
            Some(t) if t.priority == Priority::Idle && (has_higher_ready || has_due_sleeper) => true,
            Some(_) if has_due_sleeper => true,
            Some(t) => {
                if t.timeslice > 1 {
                    t.timeslice -= 1;
                    false
                } else {
                    true
                }
            }
            None => false,
        }
    };

    if should_preempt {
        reschedule(true);
    }
}

/// Voluntarily yield the CPU to another runnable thread.
pub fn yield_now() {
    reschedule(true);
}

/// Put the current thread to sleep for at least `duration_ns` nanoseconds.
/// Holds `SCHEDULER` lock across state transition + context switch so a timer IRQ can never
/// preempt between marking `Sleeping` and switching away.
pub fn sleep_ns(duration_ns: u64) {
    if duration_ns == 0 {
        yield_now();
        return;
    }
    if !SCHED_READY.load(Ordering::Acquire) {
        return;
    }
    let deadline = monotonic_ns().saturating_add(duration_ns);
    let mut sched = SCHEDULER.lock();
    let curr_id = sched.current_thread_id;
    if let Some(t) = sched.threads.get_mut(&curr_id) {
        t.state = ThreadState::Sleeping(deadline);
    }
    reschedule_locked(sched, false);
}

/// Terminate the currently executing thread permanently.
pub fn exit_current_thread(exit_code: i64) -> ! {
    if SCHED_READY.load(Ordering::Acquire) {
        let mut sched = SCHEDULER.lock();
        let curr_id = sched.current_thread_id;
        if let Some(t) = sched.threads.get_mut(&curr_id) {
            t.state = ThreadState::Exited(exit_code);
        }
        reschedule_locked(sched, false);
    }
    loop {
        crate::arch::enable_interrupts();
        crate::arch::hlt();
    }
}

/// Execute a closure with exclusive mutable access to the current `Task`.
pub fn with_current_task<R, F: FnOnce(&mut Task) -> R>(f: F) -> KResult<R> {
    let mut sched = SCHEDULER.lock();
    let curr_tid = sched.current_thread_id;
    let task_id = sched
        .threads
        .get(&curr_tid)
        .map(|t| t.task_id)
        .ok_or(Status::BadState)?;
    let task = sched.tasks.get_mut(&task_id).ok_or(Status::BadState)?;
    Ok(f(task))
}

/// Collect `TaskInfo` metadata for the calling thread/task.
pub fn current_task_info() -> KResult<TaskInfo> {
    let sched = SCHEDULER.lock();
    let curr_tid = sched.current_thread_id;
    let thread = sched.threads.get(&curr_tid).ok_or(Status::BadState)?;
    let task = sched.tasks.get(&thread.task_id).ok_or(Status::BadState)?;
    let active_threads = sched
        .threads
        .values()
        .filter(|t| !matches!(t.state, ThreadState::Exited(_)))
        .count() as u32;
    Ok(TaskInfo {
        task_id: task.id,
        thread_id: thread.id,
        handle_count: task.handles.len() as u32,
        active_threads,
        uptime_ns: monotonic_ns(),
    })
}

/// Snapshot `(active_tasks, active_threads)` for `SysInfo`.
pub fn counts() -> (u32, u32) {
    let sched = SCHEDULER.lock();
    let tasks = sched.tasks.len() as u32;
    let threads = sched
        .threads
        .values()
        .filter(|t| !matches!(t.state, ThreadState::Exited(_)))
        .count() as u32;
    (tasks, threads)
}

/// Snapshot all registered tasks into ABI `TaskRecord` entries.
pub fn list_task_records(max: usize) -> Vec<zirvos_abi::TaskRecord> {
    let sched = SCHEDULER.lock();
    let mut out = Vec::new();
    for task in sched.tasks.values().take(max) {
        let mut thread_count = 0u32;
        let mut state_str = "Idle";
        for t in sched.threads.values() {
            if t.task_id == task.id {
                thread_count += 1;
                state_str = match t.state {
                    ThreadState::Running => "Running",
                    ThreadState::Ready => "Ready",
                    ThreadState::Sleeping(_) => "Sleeping",
                    ThreadState::Exited(_) => "Exited",
                };
            }
        }
        let mut name_buf = [0u8; 24];
        let nb = task.name.as_bytes();
        let nlen = nb.len().min(24);
        name_buf[..nlen].copy_from_slice(&nb[..nlen]);

        let mut st_buf = [0u8; 16];
        let sb = state_str.as_bytes();
        let slen = sb.len().min(16);
        st_buf[..slen].copy_from_slice(&sb[..slen]);

        out.push(zirvos_abi::TaskRecord {
            task_id: task.id,
            thread_count,
            handle_count: task.handles.len() as u32,
            name: name_buf,
            state: st_buf,
        });
    }
    out
}

/// Map a `Vmo` into the current task's `AddressSpace` and `Vmar`.
pub fn map_vmo_in_current_task(
    vmo: Arc<crate::object::vmo::Vmo>,
    vmo_offset: u64,
    len: u64,
    writable: bool,
    executable: bool,
) -> KResult<u64> {
    use crate::mm::paging::PageFlags;
    use zirvos_abi::{align_up, PAGE_SIZE};

    if vmo_offset % PAGE_SIZE != 0 {
        return Err(Status::InvalidArg);
    }
    let vmo_size = vmo.size();
    let map_len = if len == 0 {
        vmo_size.saturating_sub(vmo_offset)
    } else {
        align_up(len, PAGE_SIZE)
    };
    if map_len == 0 || vmo_offset.saturating_add(map_len) > vmo_size {
        return Err(Status::OutOfRange);
    }
    let page_flags = PageFlags::user(writable, executable)?;
    let start_page = (vmo_offset / PAGE_SIZE) as usize;
    let page_count = (map_len / PAGE_SIZE) as usize;

    with_current_task(|task| {
        let base_vaddr = task
            .vmar
            .allocate_range(map_len, Some(vmo.clone()), "vmo_map")?;
        for i in 0..page_count {
            let phys = vmo.frame_at(start_page + i).ok_or(Status::OutOfRange)?;
            task.address_space
                .map_4k(base_vaddr + (i as u64) * PAGE_SIZE, phys, page_flags)?;
        }
        Ok(base_vaddr)
    })?
}
