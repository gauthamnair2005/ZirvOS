//! High-Resolution Kernel `Timer` Object.
//!
//! Timers are first-class kernel objects that fire asynchronously into any bound `Port`
//! when their monotonic nanosecond deadline expires.

use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use crate::object::port::Port;
use crate::object::{alloc_object_id, ObserverList};
use crate::sync::IrqSpinLock;
use zirvos_abi::{ObjectType, Signals};

struct TimerInner {
    deadline_ns: Option<u64>,
    signaled: bool,
    observers: ObserverList,
}

/// First-class capability-gated kernel timer.
pub struct Timer {
    id: u64,
    inner: IrqSpinLock<TimerInner>,
}

static ACTIVE_TIMERS: IrqSpinLock<Vec<Weak<Timer>>> = IrqSpinLock::new(Vec::new());

impl Timer {
    pub fn create() -> Arc<Self> {
        let t = Arc::new(Self {
            id: alloc_object_id(),
            inner: IrqSpinLock::new(TimerInner {
                deadline_ns: None,
                signaled: false,
                observers: ObserverList::new(),
            }),
        });
        ACTIVE_TIMERS.lock().push(Arc::downgrade(&t));
        t
    }

    #[allow(dead_code)]
    #[inline]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Arm the timer to fire after `delay_ns` nanoseconds from now.
    pub fn set_after(&self, delay_ns: u64) {
        let now = crate::sched::monotonic_ns();
        let deadline = now.saturating_add(delay_ns);
        let mut inner = self.inner.lock();
        if delay_ns == 0 {
            inner.deadline_ns = None;
            inner.signaled = true;
            inner
                .observers
                .notify(self.id, ObjectType::Timer, Signals::TIMER_SIGNALED);
        } else {
            inner.deadline_ns = Some(deadline);
            inner.signaled = false;
        }
    }

    /// Bind a `Port` observer for `Signals::TIMER_SIGNALED`.
    pub fn bind_port(&self, port: &Arc<Port>, key: u64, mask: Signals) {
        let mut inner = self.inner.lock();
        let sigs = if inner.signaled {
            Signals::TIMER_SIGNALED
        } else {
            Signals::NONE
        };
        inner
            .observers
            .bind_or_fire(port, key, mask, self.id, ObjectType::Timer, sigs);
    }

    fn poll_expire(&self, now_ns: u64) {
        let mut inner = self.inner.lock();
        if let Some(deadline) = inner.deadline_ns {
            if now_ns >= deadline {
                inner.deadline_ns = None;
                inner.signaled = true;
                inner
                    .observers
                    .notify(self.id, ObjectType::Timer, Signals::TIMER_SIGNALED);
            }
        }
    }
}

/// Called from the periodic timer IRQ to expire armed kernel `Timer` objects.
pub fn tick_timers(now_ns: u64) {
    let mut list = ACTIVE_TIMERS.lock();
    list.retain(|weak| {
        if let Some(timer) = weak.upgrade() {
            timer.poll_expire(now_ns);
            true
        } else {
            false
        }
    });
}
