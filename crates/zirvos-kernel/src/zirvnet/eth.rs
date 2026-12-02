//! **ZirvNet Layer 2 — Ethernet II Framing & RFC 1071/768/793 Checksum Engine**.

pub const ETH_HDR_LEN: usize = 14;
pub const ETH_TYPE_IPV4: u16 = 0x0800;
pub const ETH_TYPE_ARP: u16 = 0x0806;
pub const BROADCAST_MAC: [u8; 6] = [0xFF; 6];

/// RFC 1071 one's-complement Internet Checksum (used by IPv4 header & ICMPv4).
#[inline]
pub fn internet_checksum(data: &[u8]) -> u16 {
    let mut sum = 0u32;
    let mut i = 0;
    while i + 1 < data.len() {
        sum += u16::from_be_bytes([data[i], data[i + 1]]) as u32;
        i += 2;
    }
    if i < data.len() {
        sum += (data[i] as u32) << 8;
    }
    fold_checksum(sum)
}

/// RFC 768 / RFC 793 transport-layer (UDP / TCP) checksum over IPv4 pseudo-header + segment.
#[inline]
pub fn transport_checksum(src_ip: [u8; 4], dst_ip: [u8; 4], proto: u8, segment: &[u8]) -> u16 {
    let mut sum = 0u32;
    sum += u16::from_be_bytes([src_ip[0], src_ip[1]]) as u32;
    sum += u16::from_be_bytes([src_ip[2], src_ip[3]]) as u32;
    sum += u16::from_be_bytes([dst_ip[0], dst_ip[1]]) as u32;
    sum += u16::from_be_bytes([dst_ip[2], dst_ip[3]]) as u32;
    sum += proto as u32;
    sum += segment.len() as u32;

    let mut i = 0;
    while i + 1 < segment.len() {
        sum += u16::from_be_bytes([segment[i], segment[i + 1]]) as u32;
        i += 2;
    }
    if i < segment.len() {
        sum += (segment[i] as u32) << 8;
    }
    fold_checksum(sum)
}

#[inline]
fn fold_checksum(mut sum: u32) -> u16 {
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// Write a 14-byte Ethernet II header into `dst[..14]`.
#[inline]
pub fn write_eth_header(dst: &mut [u8], dst_mac: [u8; 6], src_mac: [u8; 6], eth_type: u16) {
    dst[0..6].copy_from_slice(&dst_mac);
    dst[6..12].copy_from_slice(&src_mac);
    dst[12..14].copy_from_slice(&eth_type.to_be_bytes());
}

/// Parse an Ethernet II header into `(dst_mac, src_mac, eth_type, payload)`.
#[inline]
pub fn parse_eth_frame(frame: &[u8]) -> Option<([u8; 6], [u8; 6], u16, &[u8])> {
    if frame.len() < ETH_HDR_LEN {
        return None;
    }
    let mut dmac = [0u8; 6];
    let mut smac = [0u8; 6];
    dmac.copy_from_slice(&frame[0..6]);
    smac.copy_from_slice(&frame[6..12]);
    let eth_type = u16::from_be_bytes([frame[12], frame[13]]);
    Some((dmac, smac, eth_type, &frame[ETH_HDR_LEN..]))
}

#[inline]
pub fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let b = s.as_bytes();
    let n = b.len().min(N);
    out[..n].copy_from_slice(&b[..n]);
    out
}
