//! Bidirectional Message & Capability-Passing `Channel` IPC.
//!
//! Unlike POSIX pipes or byte streams, ZirvOS `Channel`s preserve strict message
//! boundaries AND atomically transfer capability handles (`CapEntry`) alongside
//! payload bytes, enabling zero-ambient-authority service delegation.

use alloc::collections::VecDeque;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use crate::cap::CapEntry;
use crate::object::port::Port;
use crate::object::{alloc_object_id, ObserverList};
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::syscall::{CHANNEL_MAX_MSG_BYTES, CHANNEL_MAX_MSG_HANDLES};
use zirvos_abi::{ObjectType, Signals};

/// Maximum queued messages per endpoint before backpressure (`Status::WouldBlock`).
const MAX_QUEUED_MESSAGES: usize = 64;

/// A single discrete message inside a `Channel` queue.
pub struct ChannelMessage {
    pub bytes: Vec<u8>,
    pub handles: Vec<CapEntry>,
}

struct EndpointState {
    peer: Weak<ChannelEndpoint>,
    peer_closed: bool,
    queue: VecDeque<ChannelMessage>,
    observers: ObserverList,
}

/// One endpoint of a connected bidirectional `Channel` pair.
pub struct ChannelEndpoint {
    id: u64,
    state: IrqSpinLock<EndpointState>,
}

impl ChannelEndpoint {
    /// Create a connected pair of bidirectional `ChannelEndpoint` objects.
    pub fn create_pair() -> (Arc<Self>, Arc<Self>) {
        let a = Arc::new(Self {
            id: alloc_object_id(),
            state: IrqSpinLock::new(EndpointState {
                peer: Weak::new(),
                peer_closed: false,
                queue: VecDeque::new(),
                observers: ObserverList::new(),
            }),
        });
        let b = Arc::new(Self {
            id: alloc_object_id(),
            state: IrqSpinLock::new(EndpointState {
                peer: Arc::downgrade(&a),
                peer_closed: false,
                queue: VecDeque::new(),
                observers: ObserverList::new(),
            }),
        });
        a.state.lock().peer = Arc::downgrade(&b);
        (a, b)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Compute current observable signals on this endpoint.
    fn compute_signals(st: &EndpointState) -> Signals {
        let mut sig = Signals::NONE;
        if !st.queue.is_empty() {
            sig = sig | Signals::READABLE;
        }
        if st.peer_closed {
            sig = sig | Signals::PEER_CLOSED;
        } else {
            sig = sig | Signals::WRITABLE;
        }
        sig
    }

    /// Send a message containing bytes and transferred capabilities to the remote peer.
    pub fn send(&self, bytes: Vec<u8>, handles: Vec<CapEntry>) -> KResult<()> {
        if bytes.len() > CHANNEL_MAX_MSG_BYTES || handles.len() > CHANNEL_MAX_MSG_HANDLES {
            return Err(Status::InvalidArg);
        }

        let peer = {
            let st = self.state.lock();
            st.peer.upgrade()
        };

        let Some(peer) = peer else {
            return Err(Status::PeerClosed);
        };

        let mut peer_st = peer.state.lock();
        if peer_st.queue.len() >= MAX_QUEUED_MESSAGES {
            return Err(Status::WouldBlock);
        }
        peer_st.queue.push_back(ChannelMessage { bytes, handles });
        let sigs = Self::compute_signals(&peer_st);
        peer_st
            .observers
            .notify(peer.id, ObjectType::Channel, sigs);
        Ok(())
    }

    /// Receive the next queued message (non-blocking).
    ///
    /// Returns `Status::WouldBlock` if empty while peer is alive,
    /// or `Status::PeerClosed` if empty and remote peer has been dropped.
    pub fn recv(&self, max_bytes: usize, max_handles: usize) -> KResult<ChannelMessage> {
        let mut st = self.state.lock();
        let Some(front) = st.queue.front() else {
            return if st.peer_closed {
                Err(Status::PeerClosed)
            } else {
                Err(Status::WouldBlock)
            };
        };
        if front.bytes.len() > max_bytes || front.handles.len() > max_handles {
            return Err(Status::BufferTooSmall);
        }
        Ok(st.queue.pop_front().unwrap())
    }

    /// Bind a `Port` observer to this endpoint's signals (`READABLE`, `PEER_CLOSED`, etc.).
    pub fn bind_port(&self, port: &Arc<Port>, key: u64, mask: Signals) {
        let mut st = self.state.lock();
        let sigs = Self::compute_signals(&st);
        st.observers
            .bind_or_fire(port, key, mask, self.id, ObjectType::Channel, sigs);
    }
}

impl Drop for ChannelEndpoint {
    fn drop(&mut self) {
        // Notify peer that our endpoint has closed so async waiters & readers wake up cleanly.
        let peer = self.state.lock().peer.upgrade();
        if let Some(peer) = peer {
            let mut peer_st = peer.state.lock();
            peer_st.peer_closed = true;
            let sigs = Self::compute_signals(&peer_st);
            peer_st
                .observers
                .notify(peer.id, ObjectType::Channel, sigs);
        }
    }
}
