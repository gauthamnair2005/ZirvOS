//! Core Kernel Object (`KObject`) Hierarchy & Async Signal Observers for Zirvium.

pub mod channel;
pub mod pipe;
pub mod port;
pub mod timer;
pub mod vmo;

use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use port::Port;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{ObjectType, PortPacket, Signals};

static NEXT_OBJECT_ID: AtomicU64 = AtomicU64::new(1);

#[inline]
pub fn alloc_object_id() -> u64 {
    NEXT_OBJECT_ID.fetch_add(1, Ordering::Relaxed)
}

pub struct SignalObserver {
    pub port: Weak<Port>,
    pub key: u64,
    pub mask: Signals,
}

pub struct ObserverList {
    observers: Vec<SignalObserver>,
}

impl ObserverList {
    pub fn new() -> Self {
        Self {
            observers: Vec::new(),
        }
    }

    pub fn bind_or_fire(
        &mut self,
        port: &Arc<Port>,
        key: u64,
        mask: Signals,
        object_id: u64,
        object_type: ObjectType,
        current_signals: Signals,
    ) {
        if current_signals.intersects(mask) {
            port.push_packet(PortPacket {
                key,
                object_id,
                observed_signals: (current_signals & mask).0,
                object_type: object_type as u32,
                timestamp_ns: crate::sched::monotonic_ns(),
            });
            return;
        }
        self.observers.push(SignalObserver {
            port: Arc::downgrade(port),
            key,
            mask,
        });
    }

    pub fn notify(&mut self, object_id: u64, object_type: ObjectType, signals: Signals) {
        if signals.is_empty() || self.observers.is_empty() {
            return;
        }
        let now = crate::sched::monotonic_ns();
        let mut remaining = Vec::new();
        for obs in self.observers.drain(..) {
            if let Some(port) = obs.port.upgrade() {
                if signals.intersects(obs.mask) {
                    port.push_packet(PortPacket {
                        key: obs.key,
                        object_id,
                        observed_signals: (signals & obs.mask).0,
                        object_type: object_type as u32,
                        timestamp_ns: now,
                    });
                } else {
                    remaining.push(obs);
                }
            }
        }
        self.observers = remaining;
    }
}

#[derive(Clone)]
pub enum KObject {
    Channel(Arc<channel::ChannelEndpoint>),
    Vmo(Arc<vmo::Vmo>),
    Port(Arc<port::Port>),
    Timer(Arc<timer::Timer>),
    Pipe(Arc<pipe::PipeEndpoint>),
}

#[allow(dead_code)]
impl KObject {
    pub fn object_type(&self) -> ObjectType {
        match self {
            KObject::Channel(_) => ObjectType::Channel,
            KObject::Vmo(_) => ObjectType::Vmo,
            KObject::Port(_) => ObjectType::Port,
            KObject::Timer(_) => ObjectType::Timer,
            KObject::Pipe(_) => ObjectType::Pipe,
        }
    }

    pub fn id(&self) -> u64 {
        match self {
            KObject::Channel(c) => c.id(),
            KObject::Vmo(v) => v.id(),
            KObject::Port(p) => p.id(),
            KObject::Timer(t) => t.id(),
            KObject::Pipe(p) => p.id(),
        }
    }

    pub fn as_channel(&self) -> KResult<&Arc<channel::ChannelEndpoint>> {
        match self {
            KObject::Channel(c) => Ok(c),
            _ => Err(Status::WrongType),
        }
    }

    pub fn as_vmo(&self) -> KResult<&Arc<vmo::Vmo>> {
        match self {
            KObject::Vmo(v) => Ok(v),
            _ => Err(Status::WrongType),
        }
    }

    pub fn as_port(&self) -> KResult<&Arc<port::Port>> {
        match self {
            KObject::Port(p) => Ok(p),
            _ => Err(Status::WrongType),
        }
    }

    pub fn as_timer(&self) -> KResult<&Arc<timer::Timer>> {
        match self {
            KObject::Timer(t) => Ok(t),
            _ => Err(Status::WrongType),
        }
    }

    pub fn as_pipe(&self) -> KResult<&Arc<pipe::PipeEndpoint>> {
        match self {
            KObject::Pipe(p) => Ok(p),
            _ => Err(Status::WrongType),
        }
    }

    pub fn bind_port(&self, port: &Arc<Port>, key: u64, mask: Signals) -> KResult<()> {
        match self {
            KObject::Channel(c) => {
                c.bind_port(port, key, mask);
                Ok(())
            }
            KObject::Timer(t) => {
                t.bind_port(port, key, mask);
                Ok(())
            }
            KObject::Pipe(p) => {
                p.bind_port(port, key, mask);
                Ok(())
            }
            _ => Err(Status::NotSupported),
        }
    }
}
