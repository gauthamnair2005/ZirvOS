//! **ZirvNet — RFC 792 ICMPv4 Engine (Echo Ping, Auto-Responder & Traceroute Error Decoder)**.

use crate::zirvnet::eth::internet_checksum;
use crate::zirvnet::ipv4::IP_PROTO_ICMP;

pub const ICMP_ECHO_REPLY: u8 = 0;
pub const ICMP_DEST_UNREACHABLE: u8 = 3;
pub const ICMP_ECHO_REQUEST: u8 = 8;
pub const ICMP_TIME_EXCEEDED: u8 = 11;

pub const ZIRVNET_ICMP_ID: u16 = 0x5A56; // "ZV"

#[derive(Clone, Copy, Debug)]
pub enum IcmpEvent {
    EchoReply {
        src_ip: [u8; 4],
        ttl: u8,
        id: u16,
        seq: u16,
        bytes: u16,
    },
    Error {
        src_ip: [u8; 4],
        ttl: u8,
        icmp_type: u8,
        icmp_code: u8,
        orig_id: u16,
        orig_seq: u16,
    },
    EchoRequest,
    Other,
}

/// Build a 40-byte RFC 792 ICMPv4 Echo Request packet with timestamp + ZirvNet signature.
pub fn build_echo_request(id: u16, seq: u16, timestamp_ns: u64) -> [u8; 40] {
    let mut pkt = [0u8; 40];
    pkt[0] = ICMP_ECHO_REQUEST;
    pkt[1] = 0;
    pkt[4..6].copy_from_slice(&id.to_be_bytes());
    pkt[6..8].copy_from_slice(&seq.to_be_bytes());
    pkt[8..16].copy_from_slice(&timestamp_ns.to_be_bytes());
    pkt[16..28].copy_from_slice(b"ZirvNet-ICMP");
    for (i, slot) in pkt[28..40].iter_mut().enumerate() {
        *slot = (0x30 + i) as u8;
    }
    let csum = internet_checksum(&pkt);
    pkt[2..4].copy_from_slice(&csum.to_be_bytes());
    pkt
}

/// Build an ICMP Echo Reply from an incoming Echo Request payload.
pub fn build_echo_reply(req: &[u8], out: &mut [u8]) -> usize {
    let n = req.len().min(out.len());
    out[..n].copy_from_slice(&req[..n]);
    out[0] = ICMP_ECHO_REPLY;
    out[2] = 0;
    out[3] = 0;
    let csum = internet_checksum(&out[..n]);
    out[2..4].copy_from_slice(&csum.to_be_bytes());
    n
}

/// Parse an incoming ICMPv4 packet, including RFC 792 quoted inner headers for `Time Exceeded`
/// and `Destination Unreachable` (required for real `traceroute` and error reporting).
pub fn parse_icmp(src_ip: [u8; 4], ip_ttl: u8, l4: &[u8]) -> IcmpEvent {
    if l4.len() < 8 {
        return IcmpEvent::Other;
    }
    let icmp_type = l4[0];
    let icmp_code = l4[1];

    match icmp_type {
        ICMP_ECHO_REPLY => {
            let id = u16::from_be_bytes([l4[4], l4[5]]);
            let seq = u16::from_be_bytes([l4[6], l4[7]]);
            IcmpEvent::EchoReply {
                src_ip,
                ttl: ip_ttl,
                id,
                seq,
                bytes: l4.len() as u16,
            }
        }
        ICMP_ECHO_REQUEST => IcmpEvent::EchoRequest,
        ICMP_DEST_UNREACHABLE | ICMP_TIME_EXCEEDED => {
            // Payload starts at l4[8]: embedded original IPv4 header + first 8 bytes of original L4
            if l4.len() >= 8 + 20 + 8 {
                let inner = &l4[8..];
                let inner_ihl = ((inner[0] & 0x0F) as usize) * 4;
                if inner_ihl >= 20 && inner.len() >= inner_ihl + 8 && inner[9] == IP_PROTO_ICMP {
                    let inner_icmp = &inner[inner_ihl..];
                    if inner_icmp[0] == ICMP_ECHO_REQUEST {
                        let orig_id = u16::from_be_bytes([inner_icmp[4], inner_icmp[5]]);
                        let orig_seq = u16::from_be_bytes([inner_icmp[6], inner_icmp[7]]);
                        return IcmpEvent::Error {
                            src_ip,
                            ttl: ip_ttl,
                            icmp_type,
                            icmp_code,
                            orig_id,
                            orig_seq,
                        };
                    }
                }
            }
            IcmpEvent::Other
        }
        _ => IcmpEvent::Other,
    }
}
