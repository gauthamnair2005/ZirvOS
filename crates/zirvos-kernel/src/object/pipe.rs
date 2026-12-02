//! Capability-Secured Streaming `Pipe` Object for Zirvium & ZirvShell Pipelines.
//!
//! Provides a directional, bounded ring buffer with separate Read and Write endpoints,
//! capability rights (`Rights::READ` / `Rights::WRITE`), `PEER_CLOSED` EOF detection,
//! and asynchronous `Port` observer integration.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use crate::object::port::Port;
use crate::object::{alloc_object_id, ObserverList};
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::syscall::PIPE_DEFAULT_CAPACITY;
use zirvos_abi::{ObjectType, Signals};

const MAX_PIPE_CAPACITY: usize = 256 * 1024;

struct PipeBuffer {
    ring: VecDeque<u8>,
    capacity: usize,
    readers: usize,
    writers: usize,
    observers: ObserverList,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PipeSide {
    Read,
    Write,
}

/// One directional endpoint of a Zirvium `Pipe`.
pub struct PipeEndpoint {
    id: u64,
    side: PipeSide,
    buf: Arc<IrqSpinLock<PipeBuffer>>,
}

impl PipeEndpoint {
    /// Create a connected `(read_endpoint, write_endpoint)` pair.
    pub fn create_pair(requested_capacity: usize) -> (Arc<Self>, Arc<Self>) {
        let cap = if requested_capacity == 0 {
            PIPE_DEFAULT_CAPACITY
        } else {
            requested_capacity.clamp(256, MAX_PIPE_CAPACITY)
        };
        let shared = Arc::new(IrqSpinLock::new(PipeBuffer {
            ring: VecDeque::with_capacity(cap.min(4096)),
            capacity: cap,
            readers: 1,
            writers: 1,
            observers: ObserverList::new(),
        }));
        let reader = Arc::new(Self {
            id: alloc_object_id(),
            side: PipeSide::Read,
            buf: shared.clone(),
        });
        let writer = Arc::new(Self {
            id: alloc_object_id(),
            side: PipeSide::Write,
            buf: shared,
        });
        (reader, writer)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn id(&self) -> u64 {
        self.id
    }

    fn compute_signals(side: PipeSide, st: &PipeBuffer) -> Signals {
        let mut s = Signals::NONE;
        match side {
            PipeSide::Read => {
                if !st.ring.is_empty() {
                    s = s | Signals::READABLE;
                }
                if st.writers == 0 {
                    s = s | Signals::PEER_CLOSED;
                }
            }
            PipeSide::Write => {
                if st.readers == 0 {
                    s = s | Signals::PEER_CLOSED;
                } else if st.ring.len() < st.capacity {
                    s = s | Signals::WRITABLE;
                }
            }
        }
        s
    }

    /// Write bytes into the pipe (requires `PipeSide::Write`).
    pub fn write(&self, data: &[u8]) -> KResult<usize> {
        if self.side != PipeSide::Write {
            return Err(Status::RightsViolation);
        }
        let mut st = self.buf.lock();
        if st.readers == 0 {
            return Err(Status::PeerClosed);
        }
        if data.is_empty() {
            return Ok(0);
        }
        let avail = st.capacity.saturating_sub(st.ring.len());
        if avail == 0 {
            return Err(Status::WouldBlock);
        }
        let to_write = data.len().min(avail);
        for &b in &data[..to_write] {
            st.ring.push_back(b);
        }
        let sigs = Self::compute_signals(PipeSide::Read, &st);
        st.observers.notify(self.id, ObjectType::Pipe, sigs);
        Ok(to_write)
    }

    /// Read bytes from the pipe (requires `PipeSide::Read`).
    pub fn read(&self, out: &mut [u8]) -> KResult<usize> {
        if self.side != PipeSide::Read {
            return Err(Status::RightsViolation);
        }
        let mut st = self.buf.lock();
        if st.ring.is_empty() {
            return if st.writers == 0 {
                Err(Status::PeerClosed)
            } else {
                Err(Status::WouldBlock)
            };
        }
        let to_read = out.len().min(st.ring.len());
        for slot in &mut out[..to_read] {
            *slot = st.ring.pop_front().unwrap();
        }
        let sigs = Self::compute_signals(PipeSide::Write, &st);
        st.observers.notify(self.id, ObjectType::Pipe, sigs);
        Ok(to_read)
    }

    /// Bind an async `Port` observer to this pipe endpoint.
    pub fn bind_port(&self, port: &Arc<Port>, key: u64, mask: Signals) {
        let mut st = self.buf.lock();
        let sigs = Self::compute_signals(self.side, &st);
        st.observers
            .bind_or_fire(port, key, mask, self.id, ObjectType::Pipe, sigs);
    }
}

impl Drop for PipeEndpoint {
    fn drop(&mut self) {
        let mut st = self.buf.lock();
        match self.side {
            PipeSide::Read => {
                st.readers = st.readers.saturating_sub(1);
                let sigs = Self::compute_signals(PipeSide::Write, &st);
                st.observers.notify(self.id, ObjectType::Pipe, sigs);
            }
            PipeSide::Write => {
                st.writers = st.writers.saturating_sub(1);
                let sigs = Self::compute_signals(PipeSide::Read, &st);
                st.observers.notify(self.id, ObjectType::Pipe, sigs);
            }
        }
    }
}
