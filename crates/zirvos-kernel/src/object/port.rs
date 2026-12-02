//! Asynchronous Event Multiplexer (`Port`).
//!
//! Replaces POSIX `select`/`poll`/`epoll` with a unified, capability-secured
//! completion packet queue shared across Channels, Timers, IRQs, and Tasks.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use crate::object::alloc_object_id;
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::PortPacket;

const MAX_PORT_PACKETS: usize = 256;

struct PortInner {
    packets: VecDeque<PortPacket>,
}

/// Asynchronous event completion queue.
pub struct Port {
    id: u64,
    inner: IrqSpinLock<PortInner>,
}

impl Port {
    pub fn create() -> Arc<Self> {
        Arc::new(Self {
            id: alloc_object_id(),
            inner: IrqSpinLock::new(PortInner {
                packets: VecDeque::new(),
            }),
        })
    }

    #[allow(dead_code)]
    #[inline]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Enqueue a completion packet from an observed kernel object.
    pub fn push_packet(&self, packet: PortPacket) {
        let mut inner = self.inner.lock();
        if inner.packets.len() < MAX_PORT_PACKETS {
            inner.packets.push_back(packet);
        }
    }

    /// Pop the next ready packet immediately, or return `Status::WouldBlock`.
    pub fn try_pop(&self) -> KResult<PortPacket> {
        self.inner
            .lock()
            .packets
            .pop_front()
            .ok_or(Status::WouldBlock)
    }

    /// Wait until a packet arrives or `timeout_ns` elapses (0 = non-blocking poll).
    pub fn wait(&self, timeout_ns: u64) -> KResult<PortPacket> {
        if let Ok(pkt) = self.try_pop() {
            return Ok(pkt);
        }
        if timeout_ns == 0 {
            return Err(Status::WouldBlock);
        }

        let deadline = crate::sched::monotonic_ns().saturating_add(timeout_ns);
        loop {
            if let Ok(pkt) = self.try_pop() {
                return Ok(pkt);
            }
            if crate::sched::monotonic_ns() >= deadline {
                return Err(Status::TimedOut);
            }
            crate::sched::yield_now();
        }
    }
}
