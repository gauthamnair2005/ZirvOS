//! **ZirvNet Layer 3 — IPv4 Packet Codec & CIDR Longest-Prefix-Match Routing Table**.

use alloc::vec::Vec;
use crate::zirvnet::eth::{copy_fixed, internet_checksum, write_eth_header, ETH_HDR_LEN, ETH_TYPE_IPV4};
use zirvos_abi::RouteRecord;

pub const IP_PROTO_ICMP: u8 = 1;
pub const IP_PROTO_TCP: u8 = 6;
pub const IP_PROTO_UDP: u8 = 17;

pub const ROUTE_FLAG_UP: u16 = 1 << 0;
pub const ROUTE_FLAG_GATEWAY: u16 = 1 << 1;
pub const ROUTE_FLAG_LOOPBACK: u16 = 1 << 2;

#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct Ipv4Header {
    pub ihl: usize,
    pub total_len: usize,
    pub ttl: u8,
    pub proto: u8,
    pub src_ip: [u8; 4],
    pub dst_ip: [u8; 4],
}

/// Parse & verify an IPv4 packet payload (after Ethernet header).
pub fn parse_ipv4(pkt: &[u8]) -> Option<(Ipv4Header, &[u8])> {
    if pkt.len() < 20 {
        return None;
    }
    if (pkt[0] >> 4) != 4 {
        return None;
    }
    let ihl = ((pkt[0] & 0x0F) as usize) * 4;
    if ihl < 20 || ihl > pkt.len() {
        return None;
    }
    // Verify IPv4 header checksum (RFC 791)
    if internet_checksum(&pkt[..ihl]) != 0 {
        return None;
    }
    let total_len = u16::from_be_bytes([pkt[2], pkt[3]]) as usize;
    let end = total_len.min(pkt.len());
    if end < ihl {
        return None;
    }
    let mut src_ip = [0u8; 4];
    let mut dst_ip = [0u8; 4];
    src_ip.copy_from_slice(&pkt[12..16]);
    dst_ip.copy_from_slice(&pkt[16..20]);
    Some((
        Ipv4Header {
            ihl,
            total_len: end,
            ttl: pkt[8],
            proto: pkt[9],
            src_ip,
            dst_ip,
        },
        &pkt[ihl..end],
    ))
}

/// Build an Ethernet II + IPv4 frame into `out` and return total frame length.
#[allow(clippy::too_many_arguments)]
pub fn build_ipv4_frame(
    out: &mut [u8],
    dst_mac: [u8; 6],
    src_mac: [u8; 6],
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    proto: u8,
    ttl: u8,
    ip_id: u16,
    payload: &[u8],
) -> Option<usize> {
    let total_frame = ETH_HDR_LEN + 20 + payload.len();
    if total_frame > out.len() || total_frame > 1514 {
        return None;
    }
    write_eth_header(out, dst_mac, src_mac, ETH_TYPE_IPV4);

    let ip_len = (20 + payload.len()) as u16;
    let ip = &mut out[ETH_HDR_LEN..ETH_HDR_LEN + 20];
    ip[0] = 0x45; // IPv4, IHL=5
    ip[1] = 0x00; // DSCP/ECN
    ip[2..4].copy_from_slice(&ip_len.to_be_bytes());
    ip[4..6].copy_from_slice(&ip_id.to_be_bytes());
    ip[6..8].copy_from_slice(&0x4000u16.to_be_bytes()); // Don't Fragment
    ip[8] = if ttl == 0 { 64 } else { ttl };
    ip[9] = proto;
    ip[10..12].copy_from_slice(&[0, 0]);
    ip[12..16].copy_from_slice(&src_ip);
    ip[16..20].copy_from_slice(&dst_ip);
    let csum = internet_checksum(ip);
    ip[10..12].copy_from_slice(&csum.to_be_bytes());

    out[ETH_HDR_LEN + 20..total_frame].copy_from_slice(payload);
    Some(total_frame)
}

/// Test whether `ip` belongs to the same IPv4 subnet as `(local_ip, mask)`.
#[inline]
pub fn same_subnet(a: [u8; 4], b: [u8; 4], mask: [u8; 4]) -> bool {
    let a32 = u32::from_be_bytes(a);
    let b32 = u32::from_be_bytes(b);
    let m32 = u32::from_be_bytes(mask);
    m32 != 0 && (a32 & m32) == (b32 & m32)
}

/// Test whether `ip` is a loopback address (`127.0.0.0/8`).
#[inline]
pub fn is_loopback(ip: [u8; 4]) -> bool {
    ip[0] == 127
}

#[derive(Clone, Copy)]
pub struct RouteEntry {
    pub dest: [u8; 4],
    pub mask: [u8; 4],
    pub gateway: [u8; 4],
    pub metric: u16,
    pub flags: u16,
    pub iface: &'static str,
    pub valid: bool,
}

impl RouteEntry {
    const EMPTY: Self = Self {
        dest: [0; 4],
        mask: [0; 4],
        gateway: [0; 4],
        metric: 0,
        flags: 0,
        iface: "",
        valid: false,
    };
}

/// Next-hop resolution result from ZirvNet's CIDR Routing Table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteDecision {
    /// Route to local loopback (`127.0.0.0/8` or local interface IP).
    Loopback,
    /// Directly connected host on `eth0` (ARP for `dst_ip`).
    Direct([u8; 4]),
    /// Off-subnet host routed via gateway (ARP for `gateway_ip`).
    ViaGateway([u8; 4]),
    /// No route to host.
    Unreachable,
}

const MAX_ROUTES: usize = 16;

pub struct RouteTable {
    entries: [RouteEntry; MAX_ROUTES],
}

impl RouteTable {
    pub const fn new() -> Self {
        Self {
            entries: [RouteEntry::EMPTY; MAX_ROUTES],
        }
    }

    /// Rebuild routes whenever interface IP / netmask / gateway changes.
    pub fn rebuild(&mut self, ip: [u8; 4], mask: [u8; 4], gateway: [u8; 4], link_up: bool) {
        self.entries = [RouteEntry::EMPTY; MAX_ROUTES];
        let mut idx = 0;

        // 1. Always install loopback 127.0.0.0/8 -> lo0
        self.entries[idx] = RouteEntry {
            dest: [127, 0, 0, 0],
            mask: [255, 0, 0, 0],
            gateway: [0, 0, 0, 0],
            metric: 0,
            flags: ROUTE_FLAG_UP | ROUTE_FLAG_LOOPBACK,
            iface: "lo0",
            valid: true,
        };
        idx += 1;

        if !link_up || ip == [0; 4] {
            return;
        }

        // 2. Host route for our own local IP -> lo0
        self.entries[idx] = RouteEntry {
            dest: ip,
            mask: [255, 255, 255, 255],
            gateway: [0, 0, 0, 0],
            metric: 0,
            flags: ROUTE_FLAG_UP | ROUTE_FLAG_LOOPBACK,
            iface: "lo0",
            valid: true,
        };
        idx += 1;

        // 3. Connected LAN subnet route -> eth0
        if mask != [0; 4] {
            let net = [ip[0] & mask[0], ip[1] & mask[1], ip[2] & mask[2], ip[3] & mask[3]];
            self.entries[idx] = RouteEntry {
                dest: net,
                mask,
                gateway: [0, 0, 0, 0],
                metric: 10,
                flags: ROUTE_FLAG_UP,
                iface: "eth0",
                valid: true,
            };
            idx += 1;
        }

        // 4. Default gateway route 0.0.0.0/0 -> via gateway
        if gateway != [0; 4] {
            self.entries[idx] = RouteEntry {
                dest: [0, 0, 0, 0],
                mask: [0, 0, 0, 0],
                gateway,
                metric: 100,
                flags: ROUTE_FLAG_UP | ROUTE_FLAG_GATEWAY,
                iface: "eth0",
                valid: true,
            };
        }
    }

    /// Longest-prefix-match (LPM) CIDR lookup for `dst_ip`.
    pub fn lookup(&self, dst_ip: [u8; 4]) -> RouteDecision {
        if is_loopback(dst_ip) {
            return RouteDecision::Loopback;
        }
        if dst_ip == [255, 255, 255, 255] {
            return RouteDecision::Direct(dst_ip);
        }
        let dst = u32::from_be_bytes(dst_ip);
        let mut best: Option<(u32, u16, RouteEntry)> = None;

        for e in &self.entries {
            if !e.valid || (e.flags & ROUTE_FLAG_UP) == 0 {
                continue;
            }
            let m = u32::from_be_bytes(e.mask);
            let d = u32::from_be_bytes(e.dest);
            if (dst & m) == (d & m) {
                let prefix_len = m.count_ones();
                let replace = match best {
                    None => true,
                    Some((bp, bm, _)) => prefix_len > bp || (prefix_len == bp && e.metric < bm),
                };
                if replace {
                    best = Some((prefix_len, e.metric, *e));
                }
            }
        }

        match best {
            Some((_, _, e)) => {
                if (e.flags & ROUTE_FLAG_LOOPBACK) != 0 {
                    RouteDecision::Loopback
                } else if (e.flags & ROUTE_FLAG_GATEWAY) != 0 && e.gateway != [0; 4] {
                    RouteDecision::ViaGateway(e.gateway)
                } else {
                    RouteDecision::Direct(dst_ip)
                }
            }
            None => RouteDecision::Unreachable,
        }
    }

    pub fn count(&self) -> u16 {
        self.entries.iter().filter(|e| e.valid).count() as u16
    }

    pub fn snapshot(&self, max: usize) -> Vec<RouteRecord> {
        let mut out = Vec::new();
        for e in &self.entries {
            if out.len() >= max {
                break;
            }
            if !e.valid {
                continue;
            }
            out.push(RouteRecord {
                dest: e.dest,
                mask: e.mask,
                gateway: e.gateway,
                metric: e.metric,
                flags: e.flags,
                iface: copy_fixed::<8>(e.iface),
            });
        }
        out
    }
}
