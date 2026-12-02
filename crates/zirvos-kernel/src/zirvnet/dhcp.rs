//! **ZirvNet — RFC 2131 DHCPv4 Client Codec (`DISCOVER`, `OFFER`, `REQUEST`, `ACK`, `RELEASE`)**.

pub const DHCP_CLIENT_PORT: u16 = 68;
pub const DHCP_SERVER_PORT: u16 = 67;
pub const DHCP_MAGIC: [u8; 4] = [0x63, 0x82, 0x53, 0x63];

pub const DHCP_DISCOVER: u8 = 1;
pub const DHCP_OFFER: u8 = 2;
pub const DHCP_REQUEST: u8 = 3;
pub const DHCP_ACK: u8 = 5;
pub const DHCP_NAK: u8 = 6;
pub const DHCP_RELEASE: u8 = 7;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct DhcpMessage {
    pub msg_type: u8,
    pub xid: u32,
    pub yiaddr: [u8; 4],
    pub server_id: [u8; 4],
    pub mask: [u8; 4],
    pub router: [u8; 4],
    pub dns_primary: [u8; 4],
    pub dns_secondary: [u8; 4],
    pub lease_secs: u32,
    pub t1_secs: u32,
    pub t2_secs: u32,
}

/// Build an RFC 2131 DHCPv4 UDP payload (`DISCOVER`, `REQUEST`, or `RELEASE`).
pub fn build_dhcp_packet(
    out: &mut [u8],
    msg_type: u8,
    xid: u32,
    mac: [u8; 6],
    ciaddr: [u8; 4],
    req_ip: Option<[u8; 4]>,
    server_id: Option<[u8; 4]>,
) -> usize {
    let cap = out.len().min(320);
    out[..cap].fill(0);

    out[0] = 1; // BOOTREQUEST
    out[1] = 1; // Ethernet
    out[2] = 6; // HLEN
    out[4..8].copy_from_slice(&xid.to_be_bytes());
    if msg_type != DHCP_RELEASE {
        out[10..12].copy_from_slice(&0x8000u16.to_be_bytes()); // Broadcast flag
    }
    out[12..16].copy_from_slice(&ciaddr);
    out[28..34].copy_from_slice(&mac);
    out[236..240].copy_from_slice(&DHCP_MAGIC);

    let mut p = 240usize;
    // Option 53: DHCP Message Type
    out[p] = 53;
    out[p + 1] = 1;
    out[p + 2] = msg_type;
    p += 3;

    // Option 61: Client Identifier (type=1 Ethernet + MAC)
    out[p] = 61;
    out[p + 1] = 7;
    out[p + 2] = 1;
    out[p + 3..p + 9].copy_from_slice(&mac);
    p += 9;

    if let Some(ip) = req_ip {
        // Option 50: Requested IP Address
        out[p] = 50;
        out[p + 1] = 4;
        out[p + 2..p + 6].copy_from_slice(&ip);
        p += 6;
    }
    if let Some(sid) = server_id {
        // Option 54: Server Identifier
        out[p] = 54;
        out[p + 1] = 4;
        out[p + 2..p + 6].copy_from_slice(&sid);
        p += 6;
    }

    if msg_type != DHCP_RELEASE {
        // Option 12: Hostname ("zirvos")
        let host = b"zirvos";
        out[p] = 12;
        out[p + 1] = host.len() as u8;
        out[p + 2..p + 2 + host.len()].copy_from_slice(host);
        p += 2 + host.len();

        // Option 55: Parameter Request List (Mask, Router, DNS, Domain, Lease, T1, T2)
        let params = [1u8, 3, 6, 15, 51, 58, 59];
        out[p] = 55;
        out[p + 1] = params.len() as u8;
        out[p + 2..p + 2 + params.len()].copy_from_slice(&params);
        p += 2 + params.len();
    }

    out[p] = 255; // END
    p += 1;
    p.max(300) // Minimum BOOTP packet size (300 bytes) for strict routers
}

/// Parse an incoming RFC 2131 DHCPv4 reply payload.
pub fn parse_dhcp_reply(payload: &[u8], expected_xid: u32, src_ip: [u8; 4]) -> Option<DhcpMessage> {
    if payload.len() < 244 {
        return None;
    }
    if payload[0] != 2 {
        return None; // BOOTREPLY only
    }
    let xid = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    if xid != expected_xid || payload[236..240] != DHCP_MAGIC {
        return None;
    }

    let mut yiaddr = [0u8; 4];
    yiaddr.copy_from_slice(&payload[16..20]);

    let mut msg = DhcpMessage {
        msg_type: 0,
        xid,
        yiaddr,
        server_id: src_ip,
        mask: [255, 255, 255, 0],
        router: src_ip,
        dns_primary: [0; 4],
        dns_secondary: [0; 4],
        lease_secs: 3600,
        t1_secs: 1800,
        t2_secs: 3150,
    };

    let mut o = 240usize;
    while o < payload.len() {
        let code = payload[o];
        if code == 255 {
            break;
        }
        if code == 0 {
            o += 1;
            continue;
        }
        if o + 1 >= payload.len() {
            break;
        }
        let olen = payload[o + 1] as usize;
        if o + 2 + olen > payload.len() {
            break;
        }
        let od = &payload[o + 2..o + 2 + olen];
        match code {
            53 if olen >= 1 => msg.msg_type = od[0],
            1 if olen >= 4 => msg.mask.copy_from_slice(&od[0..4]),
            3 if olen >= 4 => msg.router.copy_from_slice(&od[0..4]),
            6 if olen >= 4 => {
                msg.dns_primary.copy_from_slice(&od[0..4]);
                if olen >= 8 {
                    msg.dns_secondary.copy_from_slice(&od[4..8]);
                }
            }
            51 if olen >= 4 => msg.lease_secs = u32::from_be_bytes([od[0], od[1], od[2], od[3]]),
            54 if olen >= 4 => msg.server_id.copy_from_slice(&od[0..4]),
            58 if olen >= 4 => msg.t1_secs = u32::from_be_bytes([od[0], od[1], od[2], od[3]]),
            59 if olen >= 4 => msg.t2_secs = u32::from_be_bytes([od[0], od[1], od[2], od[3]]),
            _ => {}
        }
        o += 2 + olen;
    }

    if msg.dns_primary == [0; 4] {
        msg.dns_primary = [1, 1, 1, 1];
    }
    if msg.dns_secondary == [0; 4] {
        msg.dns_secondary = if msg.dns_primary == [1, 1, 1, 1] {
            [8, 8, 8, 8]
        } else {
            [1, 1, 1, 1]
        };
    }

    if msg.msg_type == 0 {
        None
    } else {
        Some(msg)
    }
}
