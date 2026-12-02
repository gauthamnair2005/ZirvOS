//! **ZirvNet — RFC 1035 Full DNS Resolver, CNAME/Multi-A/PTR Decoder & TTL Cache**.
//!
//! Features:
//! - 32-entry in-kernel DNS cache with real TTL expiration (`monotonic_ns`).
//! - Built-in `localhost` (`127.0.0.1`) resolution.
//! - Multi-record `A` extraction (up to 4 IPs), `CNAME` decoding, and `PTR` reverse lookups
//!   (`d.c.b.a.in-addr.arpa`) with RFC 1035 label compression pointer decompression.
//! - Multi-server fallback chain: Primary DHCP DNS -> Secondary DHCP DNS -> `1.1.1.1` -> `8.8.8.8`.

use alloc::string::String;
use alloc::vec::Vec;
use crate::zirvnet::eth::copy_fixed;
use zirvos_abi::{DnsCacheRecord, DnsResult};

pub const DNS_TYPE_A: u16 = 1;
pub const DNS_TYPE_CNAME: u16 = 5;
pub const DNS_TYPE_PTR: u16 = 12;
pub const DNS_CLASS_IN: u16 = 1;

const DNS_CACHE_CAP: usize = 32;

#[derive(Clone, Copy)]
struct DnsCacheSlot {
    host: [u8; 64],
    host_len: u8,
    ips: [[u8; 4]; 4],
    ip_count: u8,
    cname: [u8; 64],
    server_ip: [u8; 4],
    expires_ns: u64,
    valid: bool,
}

impl DnsCacheSlot {
    const EMPTY: Self = Self {
        host: [0; 64],
        host_len: 0,
        ips: [[0; 4]; 4],
        ip_count: 0,
        cname: [0; 64],
        server_ip: [0; 4],
        expires_ns: 0,
        valid: false,
    };
}

pub struct DnsCache {
    slots: [DnsCacheSlot; DNS_CACHE_CAP],
    next_evict: usize,
}

impl DnsCache {
    pub const fn new() -> Self {
        Self {
            slots: [DnsCacheSlot::EMPTY; DNS_CACHE_CAP],
            next_evict: 0,
        }
    }

    pub fn lookup(&mut self, host_lower: &str, now_ns: u64) -> Option<DnsResult> {
        let hb = host_lower.as_bytes();
        if hb.is_empty() || hb.len() > 64 {
            return None;
        }
        for s in &mut self.slots {
            if !s.valid {
                continue;
            }
            if now_ns >= s.expires_ns {
                s.valid = false;
                continue;
            }
            if s.host_len as usize == hb.len() && &s.host[..hb.len()] == hb {
                let rem_secs = ((s.expires_ns - now_ns) / 1_000_000_000) as u32;
                return Some(DnsResult {
                    ips: s.ips,
                    ip_count: s.ip_count,
                    from_cache: 1,
                    rcode: 0,
                    _pad: 0,
                    ttl_secs: rem_secs.max(1),
                    rtt_us: 1,
                    server_ip: s.server_ip,
                    cname: s.cname,
                });
            }
        }
        None
    }

    pub fn insert(&mut self, host_lower: &str, res: &DnsResult, now_ns: u64) {
        let hb = host_lower.as_bytes();
        if hb.is_empty() || hb.len() > 64 || res.ip_count == 0 {
            return;
        }
        let ttl = res.ttl_secs.clamp(15, 3600) as u64;
        let expires_ns = now_ns.saturating_add(ttl * 1_000_000_000);
        let mut hbuf = [0u8; 64];
        hbuf[..hb.len()].copy_from_slice(hb);

        let entry = DnsCacheSlot {
            host: hbuf,
            host_len: hb.len() as u8,
            ips: res.ips,
            ip_count: res.ip_count,
            cname: res.cname,
            server_ip: res.server_ip,
            expires_ns,
            valid: true,
        };

        for s in &mut self.slots {
            if s.valid && s.host_len as usize == hb.len() && &s.host[..hb.len()] == hb {
                *s = entry;
                return;
            }
        }
        for s in &mut self.slots {
            if !s.valid || now_ns >= s.expires_ns {
                *s = entry;
                return;
            }
        }
        let idx = self.next_evict % DNS_CACHE_CAP;
        self.next_evict = self.next_evict.wrapping_add(1);
        self.slots[idx] = entry;
    }

    pub fn flush(&mut self) {
        self.slots = [DnsCacheSlot::EMPTY; DNS_CACHE_CAP];
    }

    pub fn active_count(&self, now_ns: u64) -> u16 {
        self.slots
            .iter()
            .filter(|s| s.valid && now_ns < s.expires_ns)
            .count() as u16
    }

    pub fn snapshot(&self, now_ns: u64, max: usize) -> Vec<DnsCacheRecord> {
        let mut out = Vec::new();
        for s in &self.slots {
            if out.len() >= max {
                break;
            }
            if !s.valid || now_ns >= s.expires_ns || s.ip_count == 0 {
                continue;
            }
            out.push(DnsCacheRecord {
                host: s.host,
                ip: s.ips[0],
                ttl_remaining: ((s.expires_ns - now_ns) / 1_000_000_000) as u32,
            });
        }
        out
    }
}

/// Normalize a hostname to lowercase ASCII without trailing dot.
pub fn normalize_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }
    let mut s = String::with_capacity(trimmed.len());
    for b in trimmed.bytes() {
        if !(b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_') {
            return None;
        }
        s.push(b.to_ascii_lowercase() as char);
    }
    Some(s)
}

/// Build an RFC 1035 DNS query packet (for `DNS_TYPE_A` or `DNS_TYPE_PTR`).
pub fn build_query(txid: u16, qname: &str, qtype: u16, out: &mut [u8]) -> Option<usize> {
    if out.len() < 32 {
        return None;
    }
    out[..12].fill(0);
    out[0..2].copy_from_slice(&txid.to_be_bytes());
    out[2..4].copy_from_slice(&0x0100u16.to_be_bytes()); // Standard query, RD=1
    out[4..6].copy_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1

    let mut p = 12usize;
    for label in qname.split('.') {
        let lb = label.as_bytes();
        if lb.is_empty() || lb.len() > 63 || p + 1 + lb.len() + 6 > out.len() {
            return None;
        }
        out[p] = lb.len() as u8;
        p += 1;
        out[p..p + lb.len()].copy_from_slice(lb);
        p += lb.len();
    }
    out[p] = 0;
    p += 1;
    out[p..p + 2].copy_from_slice(&qtype.to_be_bytes());
    out[p + 2..p + 4].copy_from_slice(&DNS_CLASS_IN.to_be_bytes());
    p += 4;
    Some(p)
}

/// Format an IPv4 address as a reverse DNS PTR name (`d.c.b.a.in-addr.arpa`).
pub fn format_in_addr_arpa(ip: [u8; 4]) -> String {
    use core::fmt::Write;
    let mut s = String::with_capacity(32);
    let _ = write!(s, "{}.{}.{}.{}.in-addr.arpa", ip[3], ip[2], ip[1], ip[0]);
    s
}

/// Parsed DNS reply payload (supports A + CNAME and PTR records).
pub struct ParsedDnsReply {
    pub txid: u16,
    pub rcode: u8,
    pub ips: [[u8; 4]; 4],
    pub ip_count: u8,
    pub min_ttl: u32,
    pub cname: [u8; 64],
    pub ptr_name: [u8; 96],
    pub ptr_len: usize,
}

/// Parse an RFC 1035 DNS reply packet, handling label compression pointers cleanly.
pub fn parse_reply(pkt: &[u8]) -> Option<ParsedDnsReply> {
    if pkt.len() < 12 {
        return None;
    }
    let txid = u16::from_be_bytes([pkt[0], pkt[1]]);
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if (flags & 0x8000) == 0 {
        return None; // Not a response (QR=0)
    }
    let rcode = (flags & 0x000F) as u8;
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]);
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]);

    let mut off = 12usize;
    for _ in 0..qdcount {
        off = skip_dns_name(pkt, off)?;
        off = off.checked_add(4)?;
        if off > pkt.len() {
            return None;
        }
    }

    let mut ips = [[0u8; 4]; 4];
    let mut ip_count = 0u8;
    let mut min_ttl = u32::MAX;
    let mut cname = [0u8; 64];
    let mut ptr_name = [0u8; 96];
    let mut ptr_len = 0usize;

    for _ in 0..ancount {
        off = skip_dns_name(pkt, off)?;
        if off + 10 > pkt.len() {
            break;
        }
        let rtype = u16::from_be_bytes([pkt[off], pkt[off + 1]]);
        let rclass = u16::from_be_bytes([pkt[off + 2], pkt[off + 3]]);
        let ttl = u32::from_be_bytes([pkt[off + 4], pkt[off + 5], pkt[off + 6], pkt[off + 7]]);
        let rdlen = u16::from_be_bytes([pkt[off + 8], pkt[off + 9]]) as usize;
        off += 10;
        if off + rdlen > pkt.len() {
            break;
        }

        if rclass == DNS_CLASS_IN {
            if rtype == DNS_TYPE_A && rdlen == 4 {
                if (ip_count as usize) < 4 {
                    ips[ip_count as usize] = [pkt[off], pkt[off + 1], pkt[off + 2], pkt[off + 3]];
                    ip_count += 1;
                }
                if ttl < min_ttl {
                    min_ttl = ttl;
                }
            } else if rtype == DNS_TYPE_CNAME && cname[0] == 0 {
                if let Some(decoded) = decode_dns_name(pkt, off) {
                    cname = copy_fixed::<64>(&decoded);
                }
            } else if rtype == DNS_TYPE_PTR && ptr_len == 0 {
                if let Some(decoded) = decode_dns_name(pkt, off) {
                    let b = decoded.as_bytes();
                    let n = b.len().min(ptr_name.len());
                    ptr_name[..n].copy_from_slice(&b[..n]);
                    ptr_len = n;
                }
            }
        }
        off += rdlen;
    }

    if min_ttl == u32::MAX {
        min_ttl = 60;
    }
    Some(ParsedDnsReply {
        txid,
        rcode,
        ips,
        ip_count,
        min_ttl,
        cname,
        ptr_name,
        ptr_len,
    })
}

fn skip_dns_name(pkt: &[u8], mut off: usize) -> Option<usize> {
    let mut guard = 0;
    while off < pkt.len() && guard < 64 {
        guard += 1;
        let len = pkt[off];
        if len == 0 {
            return Some(off + 1);
        }
        if (len & 0xC0) == 0xC0 {
            return if off + 2 <= pkt.len() { Some(off + 2) } else { None };
        }
        off = off.checked_add(1 + len as usize)?;
    }
    None
}

/// Decode a compressed RFC 1035 domain name starting at `start_off`.
fn decode_dns_name(pkt: &[u8], start_off: usize) -> Option<String> {
    let mut out = String::new();
    let mut off = start_off;
    let mut jumps = 0;
    let mut guard = 0;

    while off < pkt.len() && guard < 64 {
        guard += 1;
        let len = pkt[off];
        if len == 0 {
            break;
        }
        if (len & 0xC0) == 0xC0 {
            if off + 2 > pkt.len() || jumps >= 8 {
                return None;
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (pkt[off + 1] as usize);
            if ptr >= pkt.len() {
                return None;
            }
            off = ptr;
            jumps += 1;
            continue;
        }
        let l = len as usize;
        if off + 1 + l > pkt.len() {
            return None;
        }
        if !out.is_empty() {
            out.push('.');
        }
        if let Ok(seg) = core::str::from_utf8(&pkt[off + 1..off + 1 + l]) {
            out.push_str(seg);
        } else {
            return None;
        }
        off += 1 + l;
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}
