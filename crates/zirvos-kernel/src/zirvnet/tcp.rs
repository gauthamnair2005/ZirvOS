//! **ZirvNet Layer 4 — Real RFC 793 TCP Segment Codec (SYN / SYN-ACK / ACK / PSH / FIN / RST)**.

use crate::zirvnet::eth::transport_checksum;
use crate::zirvnet::ipv4::IP_PROTO_TCP;

pub const TCP_FIN: u8 = 1 << 0;
pub const TCP_SYN: u8 = 1 << 1;
pub const TCP_RST: u8 = 1 << 2;
pub const TCP_PSH: u8 = 1 << 3;
pub const TCP_ACK: u8 = 1 << 4;

#[allow(dead_code)]
pub struct TcpSegment<'a> {
    pub src_port: u16,
    pub dst_port: u16,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    pub payload: &'a [u8],
}

/// Parse an incoming TCP segment (with IPv4 pseudo-header length checks).
pub fn parse_tcp(l4: &[u8]) -> Option<TcpSegment<'_>> {
    if l4.len() < 20 {
        return None;
    }
    let data_off = ((l4[12] >> 4) as usize) * 4;
    if data_off < 20 || data_off > l4.len() {
        return None;
    }
    Some(TcpSegment {
        src_port: u16::from_be_bytes([l4[0], l4[1]]),
        dst_port: u16::from_be_bytes([l4[2], l4[3]]),
        seq: u32::from_be_bytes([l4[4], l4[5], l4[6], l4[7]]),
        ack: u32::from_be_bytes([l4[8], l4[9], l4[10], l4[11]]),
        flags: l4[13],
        window: u16::from_be_bytes([l4[14], l4[15]]),
        payload: &l4[data_off..],
    })
}

/// Build an RFC 793 TCP segment (including MSS=1460 option on SYN packets) with valid checksum.
#[allow(clippy::too_many_arguments)]
pub fn build_tcp_segment(
    out: &mut [u8],
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    window: u16,
    payload: &[u8],
) -> Option<usize> {
    let include_mss = (flags & TCP_SYN) != 0;
    let hdr_len = if include_mss { 24 } else { 20 };
    let total = hdr_len + payload.len();
    if total > out.len() || total > 1480 {
        return None;
    }

    out[..hdr_len].fill(0);
    out[0..2].copy_from_slice(&src_port.to_be_bytes());
    out[2..4].copy_from_slice(&dst_port.to_be_bytes());
    out[4..8].copy_from_slice(&seq.to_be_bytes());
    out[8..12].copy_from_slice(&ack.to_be_bytes());
    out[12] = ((hdr_len / 4) as u8) << 4;
    out[13] = flags;
    out[14..16].copy_from_slice(&window.to_be_bytes());

    if include_mss {
        // TCP Option Kind=2 (MSS), Len=4, Value=1460
        out[20] = 2;
        out[21] = 4;
        out[22..24].copy_from_slice(&1460u16.to_be_bytes());
    }

    if !payload.is_empty() {
        out[hdr_len..total].copy_from_slice(payload);
    }

    let csum = transport_checksum(src_ip, dst_ip, IP_PROTO_TCP, &out[..total]);
    out[16..18].copy_from_slice(&csum.to_be_bytes());
    Some(total)
}
