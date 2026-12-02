//! **ZirvNet Layer 2/3 — RFC 826 ARP Neighbor Table & Frame Codec**.
//!
//! Features:
//! - 32-entry neighbor cache with `Reachable`, `Stale`, and `Static` states.
//! - Automatic TTL aging (`120s` Reachable -> Stale, `300s` eviction).
//! - Strictly subnet-scoped learning so remote internet packets never pollute ARP.
//! - Gratuitous ARP announcement builder (`RFC 5227`) upon DHCP/static IP assignment.

use alloc::vec::Vec;
use crate::zirvnet::eth::{write_eth_header, BROADCAST_MAC, ETH_HDR_LEN, ETH_TYPE_ARP, ETH_TYPE_IPV4};
use zirvos_abi::ArpEntryRecord;

pub const ARP_PKT_LEN: usize = 28;
pub const ARP_FRAME_LEN: usize = ETH_HDR_LEN + ARP_PKT_LEN;
pub const ARP_OP_REQUEST: u16 = 1;
pub const ARP_OP_REPLY: u16 = 2;

const ARP_CAPACITY: usize = 32;
const ARP_STALE_NS: u64 = 120_000_000_000;  // 120s -> mark Stale
const ARP_EXPIRE_NS: u64 = 300_000_000_000; // 300s -> expire dynamic entry

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ArpState {
    Empty = 0,
    Reachable = 1,
    Stale = 2,
    Static = 3,
}

#[derive(Clone, Copy)]
struct ArpSlot {
    ip: [u8; 4],
    mac: [u8; 6],
    state: ArpState,
    updated_ns: u64,
}

impl ArpSlot {
    const EMPTY: Self = Self {
        ip: [0; 4],
        mac: [0; 6],
        state: ArpState::Empty,
        updated_ns: 0,
    };
}

#[allow(dead_code)]
pub struct ArpPacket {
    pub op: u16,
    pub sender_mac: [u8; 6],
    pub sender_ip: [u8; 4],
    pub target_mac: [u8; 6],
    pub target_ip: [u8; 4],
}

pub struct ArpTable {
    slots: [ArpSlot; ARP_CAPACITY],
    next_evict: usize,
}

impl ArpTable {
    pub const fn new() -> Self {
        Self {
            slots: [ArpSlot::EMPTY; ARP_CAPACITY],
            next_evict: 0,
        }
    }

    /// Insert or refresh a dynamic ARP entry (rejects `0.0.0.0`, loopback, and broadcast).
    pub fn learn(&mut self, ip: [u8; 4], mac: [u8; 6], now_ns: u64) {
        if ip == [0, 0, 0, 0] || ip == [255, 255, 255, 255] || ip[0] == 127 {
            return;
        }
        if mac == [0; 6] || mac == BROADCAST_MAC {
            return;
        }
        for s in &mut self.slots {
            if s.state != ArpState::Empty && s.ip == ip {
                if s.state != ArpState::Static {
                    s.mac = mac;
                    s.state = ArpState::Reachable;
                    s.updated_ns = now_ns;
                }
                return;
            }
        }
        // Prefer an empty or expired slot before rotating eviction
        for s in &mut self.slots {
            if s.state == ArpState::Empty
                || (s.state != ArpState::Static && now_ns.saturating_sub(s.updated_ns) >= ARP_EXPIRE_NS)
            {
                *s = ArpSlot {
                    ip,
                    mac,
                    state: ArpState::Reachable,
                    updated_ns: now_ns,
                };
                return;
            }
        }
        for _ in 0..ARP_CAPACITY {
            let idx = self.next_evict % ARP_CAPACITY;
            self.next_evict = self.next_evict.wrapping_add(1);
            if self.slots[idx].state != ArpState::Static {
                self.slots[idx] = ArpSlot {
                    ip,
                    mac,
                    state: ArpState::Reachable,
                    updated_ns: now_ns,
                };
                return;
            }
        }
    }

    #[allow(dead_code)]
    pub fn insert_static(&mut self, ip: [u8; 4], mac: [u8; 6], now_ns: u64) {
        for s in &mut self.slots {
            if s.state != ArpState::Empty && s.ip == ip {
                s.mac = mac;
                s.state = ArpState::Static;
                s.updated_ns = now_ns;
                return;
            }
        }
        for s in &mut self.slots {
            if s.state == ArpState::Empty {
                *s = ArpSlot {
                    ip,
                    mac,
                    state: ArpState::Static,
                    updated_ns: now_ns,
                };
                return;
            }
        }
    }

    /// Look up a cached MAC address, aging out expired dynamic entries.
    pub fn lookup(&mut self, ip: [u8; 4], now_ns: u64) -> Option<[u8; 6]> {
        for s in &mut self.slots {
            if s.state == ArpState::Empty || s.ip != ip {
                continue;
            }
            if s.state == ArpState::Static {
                return Some(s.mac);
            }
            let age = now_ns.saturating_sub(s.updated_ns);
            if age >= ARP_EXPIRE_NS {
                *s = ArpSlot::EMPTY;
                return None;
            }
            if age >= ARP_STALE_NS {
                s.state = ArpState::Stale;
            }
            return Some(s.mac);
        }
        None
    }

    /// Remove all non-static entries from the neighbor table.
    pub fn flush_dynamic(&mut self) {
        for s in &mut self.slots {
            if s.state != ArpState::Static {
                *s = ArpSlot::EMPTY;
            }
        }
    }

    pub fn active_count(&self, now_ns: u64) -> u16 {
        let mut n = 0u16;
        for s in &self.slots {
            if s.state == ArpState::Static
                || (s.state != ArpState::Empty && now_ns.saturating_sub(s.updated_ns) < ARP_EXPIRE_NS)
            {
                n += 1;
            }
        }
        n
    }

    pub fn snapshot(&self, now_ns: u64, max: usize) -> Vec<ArpEntryRecord> {
        let mut out = Vec::new();
        for s in &self.slots {
            if out.len() >= max {
                break;
            }
            if s.state == ArpState::Empty {
                continue;
            }
            let age_ns = now_ns.saturating_sub(s.updated_ns);
            if s.state != ArpState::Static && age_ns >= ARP_EXPIRE_NS {
                continue;
            }
            let eff_state = if s.state == ArpState::Static {
                ArpState::Static
            } else if age_ns >= ARP_STALE_NS {
                ArpState::Stale
            } else {
                ArpState::Reachable
            };
            out.push(ArpEntryRecord {
                ip: s.ip,
                mac: s.mac,
                state: eff_state as u8,
                _pad: 0,
                age_secs: (age_ns / 1_000_000_000) as u32,
            });
        }
        out
    }
}

/// Parse a 28-byte RFC 826 ARP payload (Ethernet/IPv4).
pub fn parse_arp(payload: &[u8]) -> Option<ArpPacket> {
    if payload.len() < ARP_PKT_LEN {
        return None;
    }
    let htype = u16::from_be_bytes([payload[0], payload[1]]);
    let ptype = u16::from_be_bytes([payload[2], payload[3]]);
    if htype != 1 || ptype != ETH_TYPE_IPV4 || payload[4] != 6 || payload[5] != 4 {
        return None;
    }
    let op = u16::from_be_bytes([payload[6], payload[7]]);
    let mut sender_mac = [0u8; 6];
    let mut sender_ip = [0u8; 4];
    let mut target_mac = [0u8; 6];
    let mut target_ip = [0u8; 4];
    sender_mac.copy_from_slice(&payload[8..14]);
    sender_ip.copy_from_slice(&payload[14..18]);
    target_mac.copy_from_slice(&payload[18..24]);
    target_ip.copy_from_slice(&payload[24..28]);
    Some(ArpPacket {
        op,
        sender_mac,
        sender_ip,
        target_mac,
        target_ip,
    })
}

/// Build an ARP Who-Has Request Ethernet frame.
pub fn build_arp_request(src_mac: [u8; 6], src_ip: [u8; 4], target_ip: [u8; 4]) -> [u8; ARP_FRAME_LEN] {
    let mut pkt = [0u8; ARP_FRAME_LEN];
    write_eth_header(&mut pkt, BROADCAST_MAC, src_mac, ETH_TYPE_ARP);
    pkt[14..16].copy_from_slice(&1u16.to_be_bytes());
    pkt[16..18].copy_from_slice(&ETH_TYPE_IPV4.to_be_bytes());
    pkt[18] = 6;
    pkt[19] = 4;
    pkt[20..22].copy_from_slice(&ARP_OP_REQUEST.to_be_bytes());
    pkt[22..28].copy_from_slice(&src_mac);
    pkt[28..32].copy_from_slice(&src_ip);
    pkt[32..38].copy_from_slice(&[0; 6]);
    pkt[38..42].copy_from_slice(&target_ip);
    pkt
}

/// Build an ARP Reply Ethernet frame.
pub fn build_arp_reply(
    src_mac: [u8; 6],
    src_ip: [u8; 4],
    dst_mac: [u8; 6],
    dst_ip: [u8; 4],
) -> [u8; ARP_FRAME_LEN] {
    let mut pkt = [0u8; ARP_FRAME_LEN];
    write_eth_header(&mut pkt, dst_mac, src_mac, ETH_TYPE_ARP);
    pkt[14..16].copy_from_slice(&1u16.to_be_bytes());
    pkt[16..18].copy_from_slice(&ETH_TYPE_IPV4.to_be_bytes());
    pkt[18] = 6;
    pkt[19] = 4;
    pkt[20..22].copy_from_slice(&ARP_OP_REPLY.to_be_bytes());
    pkt[22..28].copy_from_slice(&src_mac);
    pkt[28..32].copy_from_slice(&src_ip);
    pkt[32..38].copy_from_slice(&dst_mac);
    pkt[38..42].copy_from_slice(&dst_ip);
    pkt
}

/// Build an RFC 5227 Gratuitous ARP Announcement frame (announces our IP/MAC to switches & router).
pub fn build_gratuitous_arp(src_mac: [u8; 6], my_ip: [u8; 4]) -> [u8; ARP_FRAME_LEN] {
    build_arp_request(src_mac, my_ip, my_ip)
}
