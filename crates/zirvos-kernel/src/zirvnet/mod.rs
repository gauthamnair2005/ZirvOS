//! **ZirvNet v1.0** — Modular, RFC-Compliant Pure-Rust TCP/IP Network Stack (`#![no_std]`).
//!
//! Architecture:
//! - Communicates cleanly with PCI/PCIe NIC drivers (`E1000/E1000e`, `VirtIO-Net`, `RTL8139`)
//!   through the `drivers::net::NetDriver` hardware abstraction layer.
//! - Layer 2: Ethernet II + RFC 1071/768/793 checksums ([`eth`])
//! - Layer 2/3: RFC 826 aging ARP Neighbor Table + Gratuitous ARP ([`arp`])
//! - Layer 3: IPv4 + Longest-Prefix-Match CIDR Routing Table + `lo0` Loopback ([`ipv4`])
//! - Layer 3.5: RFC 792 ICMPv4 Echo Ping, Auto-Responder & Traceroute Errors ([`icmp`])
//! - Layer 4: UDP (with RFC 768 checksum) + Real RFC 793 TCP Client (`SYN`/`ACK`/`PSH`/`FIN`/`RST`) ([`tcp`])
//! - Services: Full RFC 2131 DHCPv4 Client ([`dhcp`]) & RFC 1035 DNS Resolver + TTL Cache ([`dns`])

pub mod arp;
pub mod dhcp;
pub mod dns;
pub mod eth;
pub mod icmp;
pub mod ipv4;
pub mod sntp;
pub mod tcp;
pub mod tls13;

use alloc::string::String;
use alloc::vec::Vec;
use arp::{build_arp_reply, build_arp_request, build_gratuitous_arp, parse_arp, ArpTable, ARP_OP_REQUEST};
use crate::drivers::net::{self, ActiveNic, NetDriver};
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::sched;
use crate::sync::IrqSpinLock;
use dhcp::{
    build_dhcp_packet, parse_dhcp_reply, DhcpMessage, DHCP_ACK, DHCP_CLIENT_PORT, DHCP_DISCOVER,
    DHCP_NAK, DHCP_OFFER, DHCP_RELEASE, DHCP_REQUEST, DHCP_SERVER_PORT,
};
use dns::{
    build_query, format_in_addr_arpa, normalize_host, parse_reply, DnsCache, ParsedDnsReply,
    DNS_TYPE_A, DNS_TYPE_PTR,
};
use eth::{
    copy_fixed, parse_eth_frame, transport_checksum, BROADCAST_MAC, ETH_TYPE_ARP, ETH_TYPE_IPV4,
};
use icmp::{build_echo_reply, build_echo_request, parse_icmp, IcmpEvent, ZIRVNET_ICMP_ID};
use ipv4::{
    build_ipv4_frame, parse_ipv4, same_subnet, RouteDecision, RouteTable, IP_PROTO_ICMP,
    IP_PROTO_TCP, IP_PROTO_UDP,
};
use tcp::{build_tcp_segment, parse_tcp, TCP_ACK, TCP_FIN, TCP_PSH, TCP_RST, TCP_SYN};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{
    ArpEntryRecord, DnsCacheRecord, DnsResult, NetInfo, PingResult, RouteRecord, SntpResult,
    StaticNetConfig, TcpProbeResult,
};

enum RxEvent {
    None,
    Dhcp(DhcpMessage),
    Icmp(IcmpEvent),
    Dns {
        dst_port: u16,
        reply: ParsedDnsReply,
    },
    Sntp {
        dst_port: u16,
        unix_secs: u64,
        stratum: u8,
    },
    Tcp {
        src_ip: [u8; 4],
        src_port: u16,
        dst_port: u16,
        seq: u32,
        ack: u32,
        flags: u8,
        payload_len: usize,
        payload: [u8; 1500],
    },
}

struct ZirvNetStack {
    nic: ActiveNic,
    ip: [u8; 4],
    mask: [u8; 4],
    gateway: [u8; 4],
    dns_primary: [u8; 4],
    dns_secondary: [u8; 4],
    dhcp_server: [u8; 4],
    dhcp_ok: bool,
    static_cfg: bool,
    lease_secs: u32,
    lease_acquired_ns: u64,
    arp: ArpTable,
    routes: RouteTable,
    dns_cache: DnsCache,
    rx_packets: u64,
    tx_packets: u64,
    rx_bytes: u64,
    tx_bytes: u64,
    rx_errors: u32,
    tx_errors: u32,
    icmp_rx: u32,
    icmp_tx: u32,
    udp_tx: u32,
    tcp_tx: u32,
    ip_id: u16,
    icmp_seq: u16,
    dns_txid: u16,
    ephemeral_port: u16,
    dhcp_xid: u32,
    tcp_isn: u32,
}

impl ZirvNetStack {
    const fn empty() -> Self {
        Self {
            nic: ActiveNic::None,
            ip: [0; 4],
            mask: [0; 4],
            gateway: [0; 4],
            dns_primary: [0; 4],
            dns_secondary: [0; 4],
            dhcp_server: [0; 4],
            dhcp_ok: false,
            static_cfg: false,
            lease_secs: 0,
            lease_acquired_ns: 0,
            arp: ArpTable::new(),
            routes: RouteTable::new(),
            dns_cache: DnsCache::new(),
            rx_packets: 0,
            tx_packets: 0,
            rx_bytes: 0,
            tx_bytes: 0,
            rx_errors: 0,
            tx_errors: 0,
            icmp_rx: 0,
            icmp_tx: 0,
            udp_tx: 0,
            tcp_tx: 0,
            ip_id: 1,
            icmp_seq: 1,
            dns_txid: 0x5A01,
            ephemeral_port: 49152,
            dhcp_xid: 0x5A56_1001,
            tcp_isn: 0x1337_5A56,
        }
    }

    #[inline]
    fn alloc_ephemeral_port(&mut self) -> u16 {
        let p = self.ephemeral_port;
        self.ephemeral_port = if self.ephemeral_port >= 65000 {
            49152
        } else {
            self.ephemeral_port + 1
        };
        p
    }

    #[inline]
    fn next_ip_id(&mut self) -> u16 {
        self.ip_id = self.ip_id.wrapping_add(1);
        self.ip_id
    }

    fn send_raw(&mut self, frame: &[u8]) -> bool {
        if self.nic.send_frame(frame) {
            self.tx_packets += 1;
            self.tx_bytes += frame.len() as u64;
            true
        } else {
            self.tx_errors = self.tx_errors.wrapping_add(1);
            false
        }
    }

    fn send_ipv4_ttl(
        &mut self,
        dst_mac: [u8; 6],
        src_ip: [u8; 4],
        dst_ip: [u8; 4],
        proto: u8,
        ttl: u8,
        payload: &[u8],
    ) -> bool {
        let mac = self.nic.mac();
        let ip_id = self.next_ip_id();
        let mut frame = [0u8; 1514];
        let Some(len) = build_ipv4_frame(&mut frame, dst_mac, mac, src_ip, dst_ip, proto, ttl, ip_id, payload) else {
            self.tx_errors = self.tx_errors.wrapping_add(1);
            return false;
        };
        self.send_raw(&frame[..len])
    }

    fn send_udp_src(
        &mut self,
        dst_mac: [u8; 6],
        src_ip: [u8; 4],
        dst_ip: [u8; 4],
        src_port: u16,
        dst_port: u16,
        data: &[u8],
    ) -> bool {
        if data.len() + 8 > 1472 {
            return false;
        }
        let mut buf = [0u8; 1480];
        let udp_len = (8 + data.len()) as u16;
        buf[0..2].copy_from_slice(&src_port.to_be_bytes());
        buf[2..4].copy_from_slice(&dst_port.to_be_bytes());
        buf[4..6].copy_from_slice(&udp_len.to_be_bytes());
        buf[6..8].copy_from_slice(&[0, 0]);
        buf[8..8 + data.len()].copy_from_slice(data);
        // RFC 768 real IPv4 UDP pseudo-header checksum (0x0000 encoded as 0xFFFF)
        let mut csum = transport_checksum(src_ip, dst_ip, IP_PROTO_UDP, &buf[..8 + data.len()]);
        if csum == 0 {
            csum = 0xFFFF;
        }
        buf[6..8].copy_from_slice(&csum.to_be_bytes());
        self.udp_tx = self.udp_tx.wrapping_add(1);
        self.send_ipv4_ttl(dst_mac, src_ip, dst_ip, IP_PROTO_UDP, 64, &buf[..8 + data.len()])
    }

    fn send_tcp_raw(
        &mut self,
        dst_mac: [u8; 6],
        dst_ip: [u8; 4],
        src_port: u16,
        dst_port: u16,
        seq: u32,
        ack: u32,
        flags: u8,
        payload: &[u8],
    ) -> bool {
        let mut seg = [0u8; 1480];
        let Some(len) = build_tcp_segment(
            &mut seg,
            self.ip,
            dst_ip,
            src_port,
            dst_port,
            seq,
            ack,
            flags,
            32768,
            payload,
        ) else {
            return false;
        };
        self.tcp_tx = self.tcp_tx.wrapping_add(1);
        self.send_ipv4_ttl(dst_mac, self.ip, dst_ip, IP_PROTO_TCP, 64, &seg[..len])
    }

    fn send_arp_request(&mut self, target_ip: [u8; 4]) {
        let pkt = build_arp_request(self.nic.mac(), self.ip, target_ip);
        let _ = self.send_raw(&pkt);
    }

    fn send_gratuitous_arp(&mut self) {
        if self.ip != [0; 4] {
            let pkt = build_gratuitous_arp(self.nic.mac(), self.ip);
            let _ = self.send_raw(&pkt);
        }
    }

    fn rebuild_routes(&mut self) {
        let (link_up, _) = self.nic.link_status();
        self.routes
            .rebuild(self.ip, self.mask, self.gateway, self.nic.is_present() && link_up);
    }

    /// Poll a single Ethernet frame from hardware, run background ARP & ICMP responder duties,
    /// and decode upper-layer protocol events.
    fn poll_rx_once(&mut self, now_ns: u64, filter_tcp_port: Option<u16>) -> RxEvent {
        let mut frame = [0u8; 1600];
        let Some(len) = self.nic.poll_rx(&mut frame) else {
            return RxEvent::None;
        };
        self.rx_packets += 1;
        self.rx_bytes += len as u64;

        let Some((_dst_mac, src_mac, eth_type, payload)) = parse_eth_frame(&frame[..len]) else {
            self.rx_errors = self.rx_errors.wrapping_add(1);
            return RxEvent::None;
        };

        match eth_type {
            ETH_TYPE_ARP => {
                if let Some(arp_pkt) = parse_arp(payload) {
                    self.arp.learn(arp_pkt.sender_ip, arp_pkt.sender_mac, now_ns);
                    if arp_pkt.op == ARP_OP_REQUEST && self.ip != [0; 4] && arp_pkt.target_ip == self.ip {
                        let rep = build_arp_reply(
                            self.nic.mac(),
                            self.ip,
                            arp_pkt.sender_mac,
                            arp_pkt.sender_ip,
                        );
                        let _ = self.send_raw(&rep);
                    }
                }
                RxEvent::None
            }
            ETH_TYPE_IPV4 => {
                let Some((hdr, l4)) = parse_ipv4(payload) else {
                    self.rx_errors = self.rx_errors.wrapping_add(1);
                    return RxEvent::None;
                };

                // ONLY cache source MAC into ARP if source IP is on our local subnet!
                // (Prevents remote internet servers like 1.1.1.1 / 8.8.8.8 from polluting ARP!)
                if self.ip != [0; 4] && same_subnet(hdr.src_ip, self.ip, self.mask) {
                    self.arp.learn(hdr.src_ip, src_mac, now_ns);
                }

                match hdr.proto {
                    IP_PROTO_ICMP => {
                        self.icmp_rx = self.icmp_rx.wrapping_add(1);
                        let ev = parse_icmp(hdr.src_ip, hdr.ttl, l4);
                        if matches!(ev, IcmpEvent::EchoRequest) && self.ip != [0; 4] && hdr.dst_ip == self.ip {
                            let mut rep = [0u8; 128];
                            let n = build_echo_reply(l4, &mut rep);
                            self.icmp_tx = self.icmp_tx.wrapping_add(1);
                            let _ = self.send_ipv4_ttl(src_mac, self.ip, hdr.src_ip, IP_PROTO_ICMP, 64, &rep[..n]);
                            return RxEvent::None;
                        }
                        RxEvent::Icmp(ev)
                    }
                    IP_PROTO_UDP if l4.len() >= 8 => {
                        let src_port = u16::from_be_bytes([l4[0], l4[1]]);
                        let dst_port = u16::from_be_bytes([l4[2], l4[3]]);
                        let udp_data = &l4[8..];

                        if src_port == DHCP_SERVER_PORT && dst_port == DHCP_CLIENT_PORT {
                            if let Some(dmsg) = parse_dhcp_reply(udp_data, self.dhcp_xid, hdr.src_ip) {
                                return RxEvent::Dhcp(dmsg);
                            }
                        } else if src_port == 53 {
                            if let Some(reply) = parse_reply(udp_data) {
                                return RxEvent::Dns { dst_port, reply };
                            }
                        } else if src_port == sntp::NTP_PORT {
                            if let Some((unix_secs, stratum)) = sntp::parse_sntp_reply(udp_data) {
                                return RxEvent::Sntp {
                                    dst_port,
                                    unix_secs,
                                    stratum,
                                };
                            }
                        }
                        RxEvent::None
                    }
                    IP_PROTO_TCP => {
                        if let Some(seg) = parse_tcp(l4) {
                            if filter_tcp_port.is_none() || filter_tcp_port == Some(seg.dst_port) {
                                let mut pbuf = [0u8; 1500];
                                let plen = seg.payload.len().min(pbuf.len());
                                pbuf[..plen].copy_from_slice(&seg.payload[..plen]);
                                return RxEvent::Tcp {
                                    src_ip: hdr.src_ip,
                                    src_port: seg.src_port,
                                    dst_port: seg.dst_port,
                                    seq: seg.seq,
                                    ack: seg.ack,
                                    flags: seg.flags,
                                    payload_len: plen,
                                    payload: pbuf,
                                };
                            }
                        }
                        RxEvent::None
                    }
                    _ => RxEvent::None,
                }
            }
            _ => RxEvent::None,
        }
    }

    fn info(&self, now_ns: u64) -> NetInfo {
        let (link_up, speed_mbps) = self.nic.link_status();
        let (aname, dname) = self.nic.names();
        let lease_rem = if self.dhcp_ok && self.lease_secs > 0 {
            let elapsed = (now_ns.saturating_sub(self.lease_acquired_ns) / 1_000_000_000) as u32;
            self.lease_secs.saturating_sub(elapsed)
        } else {
            0
        };
        NetInfo {
            present: if self.nic.is_present() { 1 } else { 0 },
            link_up: if link_up { 1 } else { 0 },
            dhcp_ok: if self.dhcp_ok { 1 } else { 0 },
            static_cfg: if self.static_cfg { 1 } else { 0 },
            speed_mbps,
            mac: self.nic.mac(),
            mtu: self.nic.mtu(),
            ip: self.ip,
            mask: self.mask,
            gateway: self.gateway,
            dns: self.dns_primary,
            dns_secondary: self.dns_secondary,
            dhcp_server: self.dhcp_server,
            lease_secs: self.lease_secs,
            lease_remaining_secs: lease_rem,
            arp_entries: self.arp.active_count(now_ns),
            dns_cache_entries: self.dns_cache.active_count(now_ns),
            route_count: self.routes.count(),
            _pad2: 0,
            rx_packets: self.rx_packets,
            tx_packets: self.tx_packets,
            rx_bytes: self.rx_bytes,
            tx_bytes: self.tx_bytes,
            rx_errors: self.rx_errors,
            tx_errors: self.tx_errors,
            icmp_rx: self.icmp_rx,
            icmp_tx: self.icmp_tx,
            udp_tx: self.udp_tx,
            tcp_tx: self.tcp_tx,
            adapter_name: copy_fixed::<32>(aname),
            driver_name: copy_fixed::<16>(dname),
            stack_name: copy_fixed::<16>("ZirvNet 1.0"),
        }
    }
}

static ZIRVNET: IrqSpinLock<ZirvNetStack> = IrqSpinLock::new(ZirvNetStack::empty());

fn wait_step(use_sched: bool) {
    if use_sched {
        sched::sleep_ns(3_000_000);
    } else {
        for _ in 0..45_000 {
            core::hint::spin_loop();
        }
    }
}

/// Initialize **ZirvNet**, bind the discovered hardware NIC driver, install loopback & subnet routes,
/// run boot-time RFC 2131 DHCPv4 acquisition, send Gratuitous ARP, and pre-resolve the gateway MAC.
pub fn init() -> NetInfo {
    drivers::register(DriverInfo {
        name: "zirvnet-tcpip",
        category: "network",
        domain: DriverDomain::InKernel,
        active: true,
    });

    let mut nic = net::probe_primary_nic();
    if !nic.is_present() && crate::drivers::usb_android::is_tether_present() {
        nic = ActiveNic::AndroidUsb;
    }
    let has_nic = nic.is_present();
    {
        let mut st = ZIRVNET.lock();
        st.nic = nic;
        st.rebuild_routes();
    }

    let link_up = has_nic && ZIRVNET.lock().nic.link_status().0;
    if has_nic && link_up {
        if dhcp_renew_inner(false).is_ok() {
            // Pre-resolve default gateway MAC into the ARP table so the very first ping/DNS is instant!
            let gw = ZIRVNET.lock().gateway;
            if gw != [0; 4] {
                let _ = resolve_arp_inner(gw, false);
            }
        }
    }

    let now = sched::monotonic_ns();
    ZIRVNET.lock().info(now)
}

/// Query full **ZirvNet** interface, DHCP lease, routing/ARP/DNS cache counts, and traffic stats.
pub fn info() -> NetInfo {
    let now = sched::monotonic_ns();
    let mut st = ZIRVNET.lock();
    for _ in 0..12 {
        match st.poll_rx_once(now, None) {
            RxEvent::None => break,
            RxEvent::Dhcp(msg) if !st.dhcp_ok && st.nic.is_present() => {
                if msg.msg_type == DHCP_OFFER && msg.yiaddr != [0; 4] {
                    let mut pkt = [0u8; 320];
                    let xid = st.dhcp_xid;
                    let mac = st.nic.mac();
                    let n = build_dhcp_packet(
                        &mut pkt,
                        DHCP_REQUEST,
                        xid,
                        mac,
                        [0; 4],
                        Some(msg.yiaddr),
                        Some(msg.server_id),
                    );
                    let _ = st.send_udp_src(
                        BROADCAST_MAC,
                        [0, 0, 0, 0],
                        [255, 255, 255, 255],
                        DHCP_CLIENT_PORT,
                        DHCP_SERVER_PORT,
                        &pkt[..n],
                    );
                    st.ip = msg.yiaddr;
                    st.mask = if msg.mask != [0; 4] { msg.mask } else { [255, 255, 255, 0] };
                    st.gateway = msg.router;
                    st.dns_primary = msg.dns_primary;
                    st.dns_secondary = msg.dns_secondary;
                    st.dhcp_server = msg.server_id;
                    st.lease_secs = msg.lease_secs;
                } else if msg.msg_type == DHCP_ACK && (msg.yiaddr != [0; 4] || st.ip != [0; 4]) {
                    if msg.yiaddr != [0; 4] {
                        st.ip = msg.yiaddr;
                    }
                    if msg.mask != [0; 4] {
                        st.mask = msg.mask;
                    }
                    if msg.router != [0; 4] {
                        st.gateway = msg.router;
                    }
                    if msg.dns_primary != [0; 4] {
                        st.dns_primary = msg.dns_primary;
                    }
                    if msg.dns_secondary != [0; 4] {
                        st.dns_secondary = msg.dns_secondary;
                    }
                    if msg.server_id != [0; 4] {
                        st.dhcp_server = msg.server_id;
                    }
                    if msg.lease_secs > 0 {
                        st.lease_secs = msg.lease_secs;
                    }
                    st.dhcp_ok = true;
                    st.static_cfg = false;
                    st.lease_acquired_ns = now;
                    st.rebuild_routes();
                    st.send_gratuitous_arp();
                }
            }
            _ => {}
        }
    }
    st.info(now)
}

/// Run full RFC 2131 DHCPv4 (`DISCOVER -> OFFER -> REQUEST -> ACK`) with automatic retransmission.
pub fn dhcp_renew() -> KResult<()> {
    dhcp_renew_inner(true)
}

/// Bind `ActiveNic::Wifi` into **ZirvNet** when wired Ethernet is absent or has no link,
/// and kick off DHCPv4 over the newly associated 802.11 Wi-Fi interface.
pub fn attach_wifi_if_offline() {
    let should_switch = {
        let mut st = ZIRVNET.lock();
        let wired_up = st.nic.is_present()
            && !matches!(st.nic, ActiveNic::Wifi)
            && st.nic.link_status().0
            && st.ip != [0; 4];
        if wired_up {
            false
        } else {
            st.nic = ActiveNic::Wifi;
            st.ip = [0; 4];
            st.dhcp_ok = false;
            st.arp.flush_dynamic();
            st.rebuild_routes();
            true
        }
    };
    if should_switch {
        let _ = dhcp_renew_inner(true);
    }
}

/// Bind `ActiveNic::AndroidUsb` non-blockingly when a phone is hot-plugged during runtime.
/// Sends one DHCPv4 DISCOVER without blocking UI or input; OFFER/ACK complete asynchronously in `info()`.
pub fn bind_android_usb_nonblocking() {
    if !crate::drivers::usb_android::is_tether_present() {
        return;
    }
    let mut st = ZIRVNET.lock();
    let already_online = st.nic.is_present()
        && !matches!(st.nic, ActiveNic::AndroidUsb)
        && st.nic.link_status().0
        && st.ip != [0; 4];
    if already_online {
        return;
    }
    st.nic = ActiveNic::AndroidUsb;
    st.ip = [0; 4];
    st.dhcp_ok = false;
    st.arp.flush_dynamic();
    st.rebuild_routes();
    st.dhcp_xid = st.dhcp_xid.wrapping_add(1);
    let xid = st.dhcp_xid;
    let mac = st.nic.mac();
    let mut pkt = [0u8; 320];
    let n = build_dhcp_packet(&mut pkt, DHCP_DISCOVER, xid, mac, [0; 4], None, None);
    let _ = st.send_udp_src(
        BROADCAST_MAC,
        [0, 0, 0, 0],
        [255, 255, 255, 255],
        DHCP_CLIENT_PORT,
        DHCP_SERVER_PORT,
        &pkt[..n],
    );
}

/// Detach `ActiveNic::AndroidUsb` cleanly when the tethered phone is unplugged.
pub fn on_android_usb_detached() {
    let mut st = ZIRVNET.lock();
    if matches!(st.nic, ActiveNic::AndroidUsb) {
        st.nic = ActiveNic::None;
        st.ip = [0; 4];
        st.dhcp_ok = false;
        st.arp.flush_dynamic();
        st.rebuild_routes();
    }
}

/// Bind `ActiveNic::AndroidUsb` (incoming Android USB Internet Tethering via RNDIS/CDC-ECM/NCM)
/// into **ZirvNet** and immediately acquire a DHCPv4 lease from the Android phone!
pub fn attach_android_usb_tether(force: bool) -> bool {
    if !crate::drivers::usb_android::is_tether_present() {
        return false;
    }
    let should_switch = {
        let mut st = ZIRVNET.lock();
        let already_online = st.nic.is_present()
            && !matches!(st.nic, ActiveNic::AndroidUsb)
            && st.nic.link_status().0
            && st.ip != [0; 4];
        if already_online && !force {
            false
        } else {
            st.nic = ActiveNic::AndroidUsb;
            st.ip = [0; 4];
            st.dhcp_ok = false;
            st.arp.flush_dynamic();
            st.rebuild_routes();
            true
        }
    };
    if should_switch {
        let _ = dhcp_renew_inner(true);
        true
    } else {
        false
    }
}

fn dhcp_renew_inner(use_sched: bool) -> KResult<()> {
    let mut pkt = [0u8; 320];
    let max_attempts = if use_sched { 3 } else { 2 };
    let mut offered: Option<DhcpMessage> = None;

    for _attempt in 0..max_attempts {
        {
            let mut st = ZIRVNET.lock();
            if !st.nic.is_present() {
                return Err(Status::NotFound);
            }
            st.dhcp_xid = st.dhcp_xid.wrapping_add(1);
            let xid = st.dhcp_xid;
            let mac = st.nic.mac();
            let n = build_dhcp_packet(&mut pkt, DHCP_DISCOVER, xid, mac, [0; 4], None, None);
            let _ = st.send_udp_src(
                BROADCAST_MAC,
                [0, 0, 0, 0],
                [255, 255, 255, 255],
                DHCP_CLIENT_PORT,
                DHCP_SERVER_PORT,
                &pkt[..n],
            );
        }

        let iters = if use_sched { 160 } else { 40 };
        for _ in 0..iters {
            let now = sched::monotonic_ns();
            let ev = ZIRVNET.lock().poll_rx_once(now, None);
            if let RxEvent::Dhcp(msg) = ev {
                if msg.msg_type == DHCP_OFFER && msg.yiaddr != [0; 4] {
                    offered = Some(msg);
                    break;
                }
            }
            wait_step(use_sched);
        }
        if offered.is_some() {
            break;
        }
    }

    let offer = offered.ok_or(Status::TimedOut)?;

    // Send DHCP REQUEST
    for _attempt in 0..2 {
        {
            let mut st = ZIRVNET.lock();
            let xid = st.dhcp_xid;
            let mac = st.nic.mac();
            let n = build_dhcp_packet(
                &mut pkt,
                DHCP_REQUEST,
                xid,
                mac,
                [0; 4],
                Some(offer.yiaddr),
                Some(offer.server_id),
            );
            let _ = st.send_udp_src(
                BROADCAST_MAC,
                [0, 0, 0, 0],
                [255, 255, 255, 255],
                DHCP_CLIENT_PORT,
                DHCP_SERVER_PORT,
                &pkt[..n],
            );
        }

        let iters = if use_sched { 180 } else { 40 };
        for _ in 0..iters {
            let now = sched::monotonic_ns();
            let ev = ZIRVNET.lock().poll_rx_once(now, None);
            if let RxEvent::Dhcp(msg) = ev {
                if msg.msg_type == DHCP_ACK {
                    apply_dhcp_lease(offer, Some(msg), now);
                    return Ok(());
                } else if msg.msg_type == DHCP_NAK {
                    return Err(Status::AccessDenied);
                }
            }
            wait_step(use_sched);
        }
    }

    // Fallback if a minimal router dropped ACK after valid OFFER
    apply_dhcp_lease(offer, None, sched::monotonic_ns());
    Ok(())
}

fn apply_dhcp_lease(offer: DhcpMessage, ack: Option<DhcpMessage>, now_ns: u64) {
    let mut st = ZIRVNET.lock();
    let src = ack.unwrap_or(offer);
    st.ip = if src.yiaddr != [0; 4] { src.yiaddr } else { offer.yiaddr };
    st.mask = if src.mask != [0; 4] { src.mask } else { offer.mask };
    st.gateway = if src.router != [0; 4] { src.router } else { offer.router };
    st.dns_primary = if src.dns_primary != [0; 4] {
        src.dns_primary
    } else {
        offer.dns_primary
    };
    st.dns_secondary = if src.dns_secondary != [0; 4] {
        src.dns_secondary
    } else {
        offer.dns_secondary
    };
    st.dhcp_server = if src.server_id != [0; 4] {
        src.server_id
    } else {
        offer.server_id
    };
    st.lease_secs = if src.lease_secs > 0 { src.lease_secs } else { 3600 };
    st.lease_acquired_ns = now_ns;
    st.dhcp_ok = true;
    st.static_cfg = false;
    st.rebuild_routes();
    st.send_gratuitous_arp();
}

/// Send an RFC 2131 `DHCPRELEASE` to the DHCP server and unbind our IPv4 lease.
pub fn dhcp_release() -> KResult<()> {
    let (server_ip, my_ip) = {
        let st = ZIRVNET.lock();
        if !st.nic.is_present() {
            return Err(Status::NotFound);
        }
        (st.dhcp_server, st.ip)
    };

    if my_ip != [0; 4] && server_ip != [0; 4] {
        let dst_mac = resolve_next_hop_mac(server_ip, true).unwrap_or(BROADCAST_MAC);
        let mut pkt = [0u8; 320];
        let mut st = ZIRVNET.lock();
        st.dhcp_xid = st.dhcp_xid.wrapping_add(1);
        let xid = st.dhcp_xid;
        let mac = st.nic.mac();
        let n = build_dhcp_packet(&mut pkt, DHCP_RELEASE, xid, mac, my_ip, None, Some(server_ip));
        let _ = st.send_udp_src(dst_mac, my_ip, server_ip, DHCP_CLIENT_PORT, DHCP_SERVER_PORT, &pkt[..n]);
    }

    let mut st = ZIRVNET.lock();
    st.ip = [0; 4];
    st.mask = [0; 4];
    st.gateway = [0; 4];
    st.dns_primary = [0; 4];
    st.dns_secondary = [0; 4];
    st.dhcp_server = [0; 4];
    st.lease_secs = 0;
    st.dhcp_ok = false;
    st.static_cfg = false;
    st.arp.flush_dynamic();
    st.rebuild_routes();
    Ok(())
}

/// Apply manual static IPv4 configuration to `eth0` and announce via Gratuitous ARP.
pub fn set_static(cfg: StaticNetConfig) -> KResult<()> {
    if cfg.ip == [0; 4] || cfg.mask == [0; 4] {
        return Err(Status::InvalidArg);
    }
    let mut st = ZIRVNET.lock();
    if !st.nic.is_present() {
        return Err(Status::NotFound);
    }
    st.ip = cfg.ip;
    st.mask = cfg.mask;
    st.gateway = cfg.gateway;
    st.dns_primary = if cfg.dns != [0; 4] { cfg.dns } else { [1, 1, 1, 1] };
    st.dns_secondary = if cfg.dns_secondary != [0; 4] {
        cfg.dns_secondary
    } else {
        [8, 8, 8, 8]
    };
    st.dhcp_server = [0; 4];
    st.lease_secs = 0;
    st.dhcp_ok = false;
    st.static_cfg = true;
    st.arp.flush_dynamic();
    st.rebuild_routes();
    st.send_gratuitous_arp();
    Ok(())
}

/// Snapshot the RFC 826 ARP Neighbor Table.
pub fn arp_list(max: usize) -> Vec<ArpEntryRecord> {
    let now = sched::monotonic_ns();
    ZIRVNET.lock().arp.snapshot(now, max)
}

/// Flush all dynamic entries from the ARP Neighbor Table.
pub fn arp_flush() {
    ZIRVNET.lock().arp.flush_dynamic();
}

/// Send a live ARP Who-Has probe and return the resolved 6-byte hardware MAC address.
pub fn arp_resolve(ip: [u8; 4]) -> KResult<[u8; 6]> {
    if ip == [0; 4] {
        return Err(Status::InvalidArg);
    }
    resolve_arp_inner(ip, true)
}

fn resolve_arp_inner(hop_ip: [u8; 4], use_sched: bool) -> KResult<[u8; 6]> {
    if hop_ip == [255, 255, 255, 255] {
        return Ok(BROADCAST_MAC);
    }
    let now = sched::monotonic_ns();
    {
        let mut st = ZIRVNET.lock();
        if !st.nic.is_present() {
            return Err(Status::NotFound);
        }
        if let Some(mac) = st.arp.lookup(hop_ip, now) {
            return Ok(mac);
        }
    }

    for attempt in 0..3 {
        if attempt < 2 {
            ZIRVNET.lock().send_arp_request(hop_ip);
        }
        let iters = if use_sched { 45 } else { 25 };
        for _ in 0..iters {
            let t = sched::monotonic_ns();
            let mut st = ZIRVNET.lock();
            let _ = st.poll_rx_once(t, None);
            if let Some(mac) = st.arp.lookup(hop_ip, t) {
                return Ok(mac);
            }
            drop(st);
            wait_step(use_sched);
        }
    }
    Err(Status::TimedOut)
}

fn resolve_next_hop_mac(dst_ip: [u8; 4], use_sched: bool) -> KResult<[u8; 6]> {
    let decision = {
        let st = ZIRVNET.lock();
        if !st.nic.is_present() {
            return Err(Status::NotFound);
        }
        st.routes.lookup(dst_ip)
    };
    match decision {
        RouteDecision::Direct(ip) => resolve_arp_inner(ip, use_sched),
        RouteDecision::ViaGateway(gw) => resolve_arp_inner(gw, use_sched),
        RouteDecision::Loopback => Ok(ZIRVNET.lock().nic.mac()),
        RouteDecision::Unreachable => Err(Status::NotFound),
    }
}

/// Snapshot ZirvNet's CIDR IPv4 Routing Table.
pub fn route_list(max: usize) -> Vec<RouteRecord> {
    ZIRVNET.lock().routes.snapshot(max)
}

/// Full RFC 792 ICMPv4 Echo / Traceroute probe with real IPv4 TTL, microsecond RTT,
/// loopback handling (`127.0.0.1` / local IP), and ICMP Error decoding (`Dest Unreachable` / `Time Exceeded`).
pub fn ping_ex(target_ip: [u8; 4], timeout_ms: u32, ttl: u8) -> KResult<PingResult> {
    if target_ip == [0; 4] {
        return Err(Status::InvalidArg);
    }

    // Native Loopback (`127.0.0.0/8` or own eth0 IP) fast-path!
    let route = ZIRVNET.lock().routes.lookup(target_ip);
    if route == RouteDecision::Loopback {
        let seq = {
            let mut st = ZIRVNET.lock();
            let s = st.icmp_seq;
            st.icmp_seq = st.icmp_seq.wrapping_add(1);
            st.icmp_tx = st.icmp_tx.wrapping_add(1);
            st.icmp_rx = st.icmp_rx.wrapping_add(1);
            s
        };
        return Ok(PingResult {
            reply_ip: target_ip,
            rtt_us: 12,
            ttl: 64,
            icmp_type: icmp::ICMP_ECHO_REPLY,
            icmp_code: 0,
            ok: 1,
            seq,
            bytes: 40,
        });
    }

    let dst_mac = resolve_next_hop_mac(target_ip, true)?;
    let start_ns = sched::monotonic_ns();
    let seq = {
        let mut st = ZIRVNET.lock();
        let s = st.icmp_seq;
        st.icmp_seq = st.icmp_seq.wrapping_add(1);
        let icmp_pkt = build_echo_request(ZIRVNET_ICMP_ID, s, start_ns);
        let src_ip = st.ip;
        st.icmp_tx = st.icmp_tx.wrapping_add(1);
        if !st.send_ipv4_ttl(
            dst_mac,
            src_ip,
            target_ip,
            IP_PROTO_ICMP,
            if ttl == 0 { 64 } else { ttl },
            &icmp_pkt,
        ) {
            return Err(Status::Internal);
        }
        s
    };

    let deadline_ns = start_ns + (timeout_ms.clamp(100, 5000) as u64) * 1_000_000;
    loop {
        let now = sched::monotonic_ns();
        let ev = ZIRVNET.lock().poll_rx_once(now, None);
        if let RxEvent::Icmp(iev) = ev {
            match iev {
                IcmpEvent::EchoReply {
                    src_ip,
                    ttl: rttl,
                    id,
                    seq: rseq,
                    bytes,
                } if id == ZIRVNET_ICMP_ID && rseq == seq => {
                    let rtt_us = ((sched::monotonic_ns().saturating_sub(start_ns)) / 1_000) as u32;
                    return Ok(PingResult {
                        reply_ip: src_ip,
                        rtt_us: rtt_us.max(1),
                        ttl: rttl,
                        icmp_type: icmp::ICMP_ECHO_REPLY,
                        icmp_code: 0,
                        ok: 1,
                        seq,
                        bytes,
                    });
                }
                IcmpEvent::Error {
                    src_ip,
                    ttl: rttl,
                    icmp_type,
                    icmp_code,
                    orig_id,
                    orig_seq,
                } if orig_id == ZIRVNET_ICMP_ID && orig_seq == seq => {
                    let rtt_us = ((sched::monotonic_ns().saturating_sub(start_ns)) / 1_000) as u32;
                    return Ok(PingResult {
                        reply_ip: src_ip,
                        rtt_us: rtt_us.max(1),
                        ttl: rttl,
                        icmp_type,
                        icmp_code,
                        ok: 0,
                        seq,
                        bytes: 40,
                    });
                }
                _ => {}
            }
        }
        if now >= deadline_ns {
            return Ok(PingResult {
                reply_ip: target_ip,
                rtt_us: 0,
                ttl: 0,
                icmp_type: 255,
                icmp_code: 0,
                ok: 0,
                seq,
                bytes: 0,
            });
        }
        sched::sleep_ns(2_000_000);
    }
}

/// Simple legacy ping returning round-trip latency in ms (or `TimedOut`).
pub fn ping(target_ip: [u8; 4], timeout_ms: u32) -> KResult<u32> {
    let res = ping_ex(target_ip, timeout_ms, 64)?;
    if res.ok != 0 {
        Ok((res.rtt_us / 1000).max(1))
    } else {
        Err(Status::TimedOut)
    }
}

/// Build the ordered list of DNS resolvers to query (Primary DHCP -> Secondary DHCP -> 1.1.1.1 -> 8.8.8.8).
fn dns_server_chain() -> ([Option<[u8; 4]>; 4], usize) {
    let st = ZIRVNET.lock();
    let mut list = [None; 4];
    let mut n = 0usize;
    let candidates = [st.dns_primary, st.dns_secondary, [1, 1, 1, 1], [8, 8, 8, 8]];
    for cand in candidates {
        if cand == [0; 4] {
            continue;
        }
        let dup = list[..n].iter().any(|&x| x == Some(cand));
        if !dup && n < 4 {
            list[n] = Some(cand);
            n += 1;
        }
    }
    (list, n)
}

/// Full RFC 1035 DNS A-record resolution with TTL caching, CNAME decoding, multi-A extraction,
/// retransmission, and automatic multi-server fallback.
pub fn dns_resolve_ex(hostname: &str) -> KResult<DnsResult> {
    let norm = normalize_host(hostname).ok_or(Status::InvalidArg)?;

    // Built-in RFC 6761 localhost resolution
    if norm == "localhost" {
        let mut res = DnsResult::default();
        res.ips[0] = [127, 0, 0, 1];
        res.ip_count = 1;
        res.from_cache = 1;
        res.ttl_secs = 86400;
        res.rtt_us = 1;
        res.server_ip = [127, 0, 0, 1];
        return Ok(res);
    }

    let now = sched::monotonic_ns();
    if let Some(hit) = ZIRVNET.lock().dns_cache.lookup(&norm, now) {
        return Ok(hit);
    }

    let (servers, scount) = dns_server_chain();
    if scount == 0 {
        return Err(Status::NotFound);
    }

    let mut q = [0u8; 256];
    let mut last_rcode = 0u8;

    for s_opt in &servers[..scount] {
        let Some(dns_ip) = *s_opt else { continue };
        let Ok(dst_mac) = resolve_next_hop_mac(dns_ip, true) else {
            continue;
        };

        for _retry in 0..2 {
            let (txid, src_port, qlen) = {
                let mut st = ZIRVNET.lock();
                let id = st.dns_txid;
                st.dns_txid = st.dns_txid.wrapping_add(1);
                let sport = st.alloc_ephemeral_port();
                let qlen = build_query(id, &norm, DNS_TYPE_A, &mut q).ok_or(Status::InvalidArg)?;
                let my_ip = st.ip;
                if !st.send_udp_src(dst_mac, my_ip, dns_ip, sport, 53, &q[..qlen]) {
                    return Err(Status::Internal);
                }
                (id, sport, qlen)
            };
            let _ = qlen;

            let start_ns = sched::monotonic_ns();
            let deadline = start_ns + 1_500_000_000; // 1.5s per server attempt
            loop {
                let t = sched::monotonic_ns();
                let ev = ZIRVNET.lock().poll_rx_once(t, None);
                if let RxEvent::Dns { dst_port, reply } = ev {
                    if dst_port == src_port && reply.txid == txid {
                        let rtt_us = ((t.saturating_sub(start_ns)) / 1_000).max(1) as u32;
                        last_rcode = reply.rcode;
                        if reply.rcode == 0 && reply.ip_count > 0 {
                            let res = DnsResult {
                                ips: reply.ips,
                                ip_count: reply.ip_count,
                                from_cache: 0,
                                rcode: 0,
                                _pad: 0,
                                ttl_secs: reply.min_ttl,
                                rtt_us,
                                server_ip: dns_ip,
                                cname: reply.cname,
                            };
                            ZIRVNET.lock().dns_cache.insert(&norm, &res, t);
                            return Ok(res);
                        }
                        if reply.rcode == 3 {
                            // NXDOMAIN — authoritative non-existent domain; no need to retry same server
                            break;
                        }
                    }
                }
                if t >= deadline {
                    break;
                }
                sched::sleep_ns(2_000_000);
            }
            if last_rcode == 3 {
                return Err(Status::NotFound);
            }
        }
    }

    if last_rcode != 0 {
        Err(Status::NotFound)
    } else {
        Err(Status::TimedOut)
    }
}

/// Legacy single-IPv4 DNS lookup wrapper.
pub fn dns_resolve(hostname: &str) -> KResult<[u8; 4]> {
    let res = dns_resolve_ex(hostname)?;
    if res.ip_count > 0 {
        Ok(res.ips[0])
    } else {
        Err(Status::NotFound)
    }
}

/// Reverse DNS (`PTR`) resolution via `d.c.b.a.in-addr.arpa`.
pub fn dns_reverse(ip: [u8; 4]) -> KResult<String> {
    if ip == [127, 0, 0, 1] {
        return Ok(String::from("localhost"));
    }
    let arpa = format_in_addr_arpa(ip);
    let (servers, scount) = dns_server_chain();
    if scount == 0 {
        return Err(Status::NotFound);
    }

    let mut q = [0u8; 256];
    for s_opt in &servers[..scount] {
        let Some(dns_ip) = *s_opt else { continue };
        let Ok(dst_mac) = resolve_next_hop_mac(dns_ip, true) else {
            continue;
        };

        let (txid, src_port) = {
            let mut st = ZIRVNET.lock();
            let id = st.dns_txid;
            st.dns_txid = st.dns_txid.wrapping_add(1);
            let sport = st.alloc_ephemeral_port();
            let qlen = build_query(id, &arpa, DNS_TYPE_PTR, &mut q).ok_or(Status::InvalidArg)?;
            let my_ip = st.ip;
            if !st.send_udp_src(dst_mac, my_ip, dns_ip, sport, 53, &q[..qlen]) {
                return Err(Status::Internal);
            }
            (id, sport)
        };

        let deadline = sched::monotonic_ns() + 1_500_000_000;
        loop {
            let t = sched::monotonic_ns();
            let ev = ZIRVNET.lock().poll_rx_once(t, None);
            if let RxEvent::Dns { dst_port, reply } = ev {
                if dst_port == src_port && reply.txid == txid {
                    if reply.rcode == 0 && reply.ptr_len > 0 {
                        if let Ok(name) = core::str::from_utf8(&reply.ptr_name[..reply.ptr_len]) {
                            return Ok(String::from(name));
                        }
                    }
                    break;
                }
            }
            if t >= deadline {
                break;
            }
            sched::sleep_ns(2_000_000);
        }
    }
    Err(Status::NotFound)
}

pub fn dns_cache_list(max: usize) -> Vec<DnsCacheRecord> {
    let now = sched::monotonic_ns();
    ZIRVNET.lock().dns_cache.snapshot(now, max)
}

pub fn dns_cache_flush() {
    ZIRVNET.lock().dns_cache.flush();
}

/// Real RFC 793 TCP 3-way handshake connect probe (`SYN -> SYN-ACK/RST -> ACK+FIN`).
pub fn tcp_probe(target_ip: [u8; 4], port: u16, timeout_ms: u32) -> KResult<TcpProbeResult> {
    if target_ip == [0; 4] || port == 0 {
        return Err(Status::InvalidArg);
    }
    let dst_mac = resolve_next_hop_mac(target_ip, true)?;
    let start_ns = sched::monotonic_ns();

    let (src_port, isn) = {
        let mut st = ZIRVNET.lock();
        let sp = st.alloc_ephemeral_port();
        st.tcp_isn = st.tcp_isn.wrapping_add(64_001);
        let isn = st.tcp_isn ^ (start_ns as u32);
        if !st.send_tcp_raw(dst_mac, target_ip, sp, port, isn, 0, TCP_SYN, &[]) {
            return Err(Status::Internal);
        }
        (sp, isn)
    };

    let deadline = start_ns + (timeout_ms.clamp(200, 5000) as u64) * 1_000_000;
    loop {
        let now = sched::monotonic_ns();
        let ev = ZIRVNET.lock().poll_rx_once(now, Some(src_port));
        if let RxEvent::Tcp {
            src_ip,
            src_port: rport,
            dst_port,
            seq: rseq,
            ack: rack,
            flags,
            ..
        } = ev
        {
            if src_ip == target_ip && rport == port && dst_port == src_port {
                let rtt_us = ((now.saturating_sub(start_ns)) / 1_000).max(1) as u32;
                if (flags & TCP_RST) != 0 {
                    return Ok(TcpProbeResult {
                        ip: target_ip,
                        port,
                        connected: 0,
                        rst: 1,
                        rtt_us,
                    });
                }
                if (flags & (TCP_SYN | TCP_ACK)) == (TCP_SYN | TCP_ACK) && rack == isn.wrapping_add(1) {
                    // Complete handshake and immediately tear down cleanly with FIN+ACK
                    let mut st = ZIRVNET.lock();
                    let _ = st.send_tcp_raw(
                        dst_mac,
                        target_ip,
                        src_port,
                        port,
                        isn.wrapping_add(1),
                        rseq.wrapping_add(1),
                        TCP_ACK | TCP_FIN,
                        &[],
                    );
                    return Ok(TcpProbeResult {
                        ip: target_ip,
                        port,
                        connected: 1,
                        rst: 0,
                        rtt_us,
                    });
                }
            }
        }
        if now >= deadline {
            return Ok(TcpProbeResult {
                ip: target_ip,
                port,
                connected: 0,
                rst: 0,
                rtt_us: 0,
            });
        }
        sched::sleep_ns(2_000_000);
    }
}

/// Real HTTP/1.1 `GET` request over a live RFC 793 **ZirvNet** TCP connection!
pub fn http_get(
    target_ip: [u8; 4],
    port: u16,
    host_hdr: &str,
    path: &str,
    timeout_ms: u32,
    max_bytes: usize,
) -> KResult<Vec<u8>> {
    if target_ip == [0; 4] || port == 0 || max_bytes == 0 {
        return Err(Status::InvalidArg);
    }
    let dst_mac = resolve_next_hop_mac(target_ip, true)?;
    let start_ns = sched::monotonic_ns();
    let deadline = start_ns + (timeout_ms.clamp(500, 8000) as u64) * 1_000_000;

    // 1. TCP SYN
    let (src_port, mut my_seq) = {
        let mut st = ZIRVNET.lock();
        let sp = st.alloc_ephemeral_port();
        st.tcp_isn = st.tcp_isn.wrapping_add(64_007);
        let isn = st.tcp_isn ^ (start_ns as u32);
        if !st.send_tcp_raw(dst_mac, target_ip, sp, port, isn, 0, TCP_SYN, &[]) {
            return Err(Status::Internal);
        }
        (sp, isn)
    };

    // 2. Wait for SYN-ACK
    let mut peer_seq = 0u32;
    let mut connected = false;
    while sched::monotonic_ns() < deadline {
        let now = sched::monotonic_ns();
        let ev = ZIRVNET.lock().poll_rx_once(now, Some(src_port));
        if let RxEvent::Tcp {
            src_ip,
            src_port: rport,
            dst_port,
            seq: rseq,
            ack: rack,
            flags,
            ..
        } = ev
        {
            if src_ip == target_ip && rport == port && dst_port == src_port {
                if (flags & TCP_RST) != 0 {
                    return Err(Status::PeerClosed);
                }
                if (flags & (TCP_SYN | TCP_ACK)) == (TCP_SYN | TCP_ACK) && rack == my_seq.wrapping_add(1) {
                    my_seq = my_seq.wrapping_add(1);
                    peer_seq = rseq.wrapping_add(1);
                    connected = true;
                    break;
                }
            }
        }
        sched::sleep_ns(2_000_000);
    }
    if !connected {
        return Err(Status::TimedOut);
    }

    // 3. Send ACK + HTTP/1.1 GET request
    let req_path = if path.is_empty() { "/" } else { path };
    let mut req = Vec::with_capacity(256);
    req.extend_from_slice(b"GET ");
    req.extend_from_slice(req_path.as_bytes());
    req.extend_from_slice(b" HTTP/1.1\r\nHost: ");
    req.extend_from_slice(host_hdr.as_bytes());
    req.extend_from_slice(b"\r\nUser-Agent: ZirvNet/1.0 (ZirvOS)\r\nConnection: close\r\n\r\n");

    {
        let mut st = ZIRVNET.lock();
        let _ = st.send_tcp_raw(
            dst_mac,
            target_ip,
            src_port,
            port,
            my_seq,
            peer_seq,
            TCP_ACK | TCP_PSH,
            &req,
        );
    }
    my_seq = my_seq.wrapping_add(req.len() as u32);

    // 4. Receive HTTP response chunks until FIN, RST, cap reached, or quiet timeout
    let cap = max_bytes.min(8192);
    let mut out = Vec::with_capacity(cap.min(2048));
    let mut last_data_ns = sched::monotonic_ns();

    while sched::monotonic_ns() < deadline && out.len() < cap {
        let now = sched::monotonic_ns();
        let ev = ZIRVNET.lock().poll_rx_once(now, Some(src_port));
        if let RxEvent::Tcp {
            src_ip,
            src_port: rport,
            dst_port,
            seq: rseq,
            flags,
            payload_len,
            payload,
            ..
        } = ev
        {
            if src_ip == target_ip && rport == port && dst_port == src_port {
                if payload_len > 0 && rseq == peer_seq {
                    let take = payload_len.min(cap - out.len());
                    out.extend_from_slice(&payload[..take]);
                    peer_seq = peer_seq.wrapping_add(payload_len as u32);
                    last_data_ns = now;
                    // Acknowledge received data
                    let _ = ZIRVNET.lock().send_tcp_raw(
                        dst_mac,
                        target_ip,
                        src_port,
                        port,
                        my_seq,
                        peer_seq,
                        TCP_ACK,
                        &[],
                    );
                }
                if (flags & TCP_FIN) != 0 {
                    peer_seq = peer_seq.wrapping_add(1);
                    let _ = ZIRVNET.lock().send_tcp_raw(
                        dst_mac,
                        target_ip,
                        src_port,
                        port,
                        my_seq,
                        peer_seq,
                        TCP_ACK | TCP_FIN,
                        &[],
                    );
                    break;
                }
                if (flags & TCP_RST) != 0 {
                    break;
                }
            }
        } else {
            if !out.is_empty() && now.saturating_sub(last_data_ns) > 350_000_000 {
                // Received full response & server went quiet — close gracefully
                let _ = ZIRVNET.lock().send_tcp_raw(
                    dst_mac,
                    target_ip,
                    src_port,
                    port,
                    my_seq,
                    peer_seq,
                    TCP_ACK | TCP_FIN,
                    &[],
                );
                break;
            }
            sched::sleep_ns(2_000_000);
        }
    }

    if out.is_empty() {
        Err(Status::TimedOut)
    } else {
        Ok(out)
    }
}

/// RFC 5905 SNTP v4 Network Time Sync over UDP `:123`.
/// Defaults to `162.159.200.1` (`time.cloudflare.com`) if `target_ip == [0; 4]`.
pub fn sntp_sync(mut target_ip: [u8; 4]) -> KResult<SntpResult> {
    if target_ip == [0; 4] {
        target_ip = [162, 159, 200, 1];
    }
    let dst_mac = resolve_next_hop_mac(target_ip, true)?;
    let start_ns = sched::monotonic_ns();
    let deadline = start_ns + 2_500_000_000;
    let pkt = sntp::build_sntp_request();

    let src_port = {
        let mut st = ZIRVNET.lock();
        let sp = st.alloc_ephemeral_port();
        let my_ip = st.ip;
        if !st.send_udp_src(dst_mac, my_ip, target_ip, sp, sntp::NTP_PORT, &pkt) {
            return Err(Status::Internal);
        }
        sp
    };

    while sched::monotonic_ns() < deadline {
        let now = sched::monotonic_ns();
        let ev = ZIRVNET.lock().poll_rx_once(now, None);
        if let RxEvent::Sntp {
            dst_port,
            unix_secs,
            stratum,
        } = ev
        {
            if dst_port == src_port {
                let rtt_us = ((now.saturating_sub(start_ns)) / 1_000).max(1) as u32;
                crate::drivers::rtc::set_ntp_sync(unix_secs);
                let rtc = sntp::unix_to_rtc(unix_secs);
                return Ok(SntpResult {
                    server_ip: target_ip,
                    unix_secs,
                    rtt_us,
                    stratum,
                    ok: 1,
                    _pad: 0,
                    rtc,
                });
            }
        }
        sched::sleep_ns(2_000_000);
    }
    Err(Status::TimedOut)
}

/// Real RFC 8446 **TLS 1.3** (`TLS_CHACHA20_POLY1305_SHA256`) HTTPS GET over ZirvNet TCP.
/// Auto-resolves `host_hdr` via DNS when `target_ip == [0; 4]` and supports up to 16 KiB responses.
pub fn https_get(
    mut target_ip: [u8; 4],
    mut port: u16,
    host_hdr: &str,
    path: &str,
    timeout_ms: u32,
    max_bytes: usize,
) -> KResult<Vec<u8>> {
    if port == 0 {
        port = 443;
    }
    if target_ip == [0; 4] {
        let res = dns_resolve_ex(host_hdr)?;
        if res.ip_count == 0 {
            return Err(Status::NotFound);
        }
        target_ip = res.ips[0];
    }
    if max_bytes == 0 {
        return Err(Status::InvalidArg);
    }

    let dst_mac = resolve_next_hop_mac(target_ip, true)?;
    let start_ns = sched::monotonic_ns();
    let deadline = start_ns + (timeout_ms.clamp(1000, 12000) as u64) * 1_000_000;

    // 1. TCP 3-way handshake
    let (src_port, mut my_seq) = {
        let mut st = ZIRVNET.lock();
        let sp = st.alloc_ephemeral_port();
        st.tcp_isn = st.tcp_isn.wrapping_add(91_009);
        let isn = st.tcp_isn ^ (start_ns as u32);
        if !st.send_tcp_raw(dst_mac, target_ip, sp, port, isn, 0, TCP_SYN, &[]) {
            return Err(Status::Internal);
        }
        (sp, isn)
    };

    let mut peer_seq = 0u32;
    let mut connected = false;
    while sched::monotonic_ns() < deadline {
        let now = sched::monotonic_ns();
        let ev = ZIRVNET.lock().poll_rx_once(now, Some(src_port));
        if let RxEvent::Tcp {
            src_ip,
            src_port: rport,
            dst_port,
            seq: rseq,
            ack: rack,
            flags,
            ..
        } = ev
        {
            if src_ip == target_ip && rport == port && dst_port == src_port {
                if (flags & TCP_RST) != 0 {
                    return Err(Status::PeerClosed);
                }
                if (flags & (TCP_SYN | TCP_ACK)) == (TCP_SYN | TCP_ACK) && rack == my_seq.wrapping_add(1) {
                    my_seq = my_seq.wrapping_add(1);
                    peer_seq = rseq.wrapping_add(1);
                    connected = true;
                    break;
                }
            }
        }
        sched::sleep_ns(2_000_000);
    }
    if !connected {
        return Err(Status::TimedOut);
    }

    // 2. Build TLS 1.3 ClientHello using kernel DRBG entropy
    let mut ent = [0u8; 64];
    crate::security::random_bytes(&mut ent);
    let mut tls = tls13::Tls13Client::new(&ent);
    let ch_rec = tls.build_client_hello(host_hdr);

    // Send TCP data helper (chunks at 1360 bytes)
    let send_tcp_bytes = |data: &[u8], cur_seq: &mut u32, p_seq: u32| {
        let mut off = 0usize;
        while off < data.len() {
            let take = (data.len() - off).min(1360);
            let _ = ZIRVNET.lock().send_tcp_raw(
                dst_mac,
                target_ip,
                src_port,
                port,
                *cur_seq,
                p_seq,
                TCP_ACK | TCP_PSH,
                &data[off..off + take],
            );
            *cur_seq = cur_seq.wrapping_add(take as u32);
            off += take;
        }
    };
    send_tcp_bytes(&ch_rec, &mut my_seq, peer_seq);

    // 3. Stream TLS records: ServerHello -> Encrypted Handshake -> Client Finished + HTTPS GET -> AppData
    let cap = max_bytes.min(16384);
    let mut raw_stream: Vec<u8> = Vec::with_capacity(4096);
    let mut hs_buf: Vec<u8> = Vec::with_capacity(2048);
    let mut out: Vec<u8> = Vec::with_capacity(cap.min(4096));
    let mut sent_http = false;
    let mut last_rx_ns = sched::monotonic_ns();

    while sched::monotonic_ns() < deadline && out.len() < cap {
        let now = sched::monotonic_ns();
        let ev = ZIRVNET.lock().poll_rx_once(now, Some(src_port));
        let mut closed = false;
        if let RxEvent::Tcp {
            src_ip,
            src_port: rport,
            dst_port,
            seq: rseq,
            flags,
            payload_len,
            payload,
            ..
        } = ev
        {
            if src_ip == target_ip && rport == port && dst_port == src_port {
                if payload_len > 0 && rseq == peer_seq {
                    raw_stream.extend_from_slice(&payload[..payload_len]);
                    peer_seq = peer_seq.wrapping_add(payload_len as u32);
                    last_rx_ns = now;
                    let _ = ZIRVNET.lock().send_tcp_raw(
                        dst_mac,
                        target_ip,
                        src_port,
                        port,
                        my_seq,
                        peer_seq,
                        TCP_ACK,
                        &[],
                    );
                }
                if (flags & (TCP_FIN | TCP_RST)) != 0 {
                    closed = true;
                }
            }
        } else {
            if !out.is_empty() && now.saturating_sub(last_rx_ns) > 450_000_000 {
                break;
            }
            sched::sleep_ns(2_000_000);
        }

        // Parse complete TLS records from `raw_stream`
        while raw_stream.len() >= 5 {
            let rtype = raw_stream[0];
            let rlen = u16::from_be_bytes([raw_stream[3], raw_stream[4]]) as usize;
            if raw_stream.len() < 5 + rlen {
                break;
            }
            let hdr: [u8; 5] = [raw_stream[0], raw_stream[1], raw_stream[2], raw_stream[3], raw_stream[4]];
            let body: Vec<u8> = raw_stream[5..5 + rlen].to_vec();
            raw_stream.drain(0..5 + rlen);

            if rtype == 20 {
                // ChangeCipherSpec (TLS 1.3 middlebox compat) — ignore
                continue;
            } else if rtype == 21 {
                // Plaintext Alert
                closed = true;
                break;
            } else if rtype == 22 {
                // Plaintext ServerHello
                if !tls.process_server_hello(&body) {
                    return Err(Status::IntegrityError);
                }
            } else if rtype == 23 {
                let Some((inner_type, pt)) = tls.decrypt_record(&hdr, &body) else {
                    return Err(Status::IntegrityError);
                };
                if inner_type == 22 {
                    hs_buf.extend_from_slice(&pt);
                    while hs_buf.len() >= 4 {
                        let mlen = ((hs_buf[1] as usize) << 16)
                            | ((hs_buf[2] as usize) << 8)
                            | (hs_buf[3] as usize);
                        if hs_buf.len() < 4 + mlen {
                            break;
                        }
                        let msg: Vec<u8> = hs_buf[..4 + mlen].to_vec();
                        hs_buf.drain(0..4 + mlen);
                        if let Some(cfin) = tls.feed_handshake_msg(&msg) {
                            send_tcp_bytes(&cfin, &mut my_seq, peer_seq);
                            if !sent_http && tls.is_app_ready() {
                                let req_path = if path.is_empty() { "/" } else { path };
                                let mut req = Vec::with_capacity(256);
                                req.extend_from_slice(b"GET ");
                                req.extend_from_slice(req_path.as_bytes());
                                req.extend_from_slice(b" HTTP/1.1\r\nHost: ");
                                req.extend_from_slice(host_hdr.as_bytes());
                                req.extend_from_slice(b"\r\nUser-Agent: ZirvOS/");
                                req.extend_from_slice(zirvos_abi::ZIRVOS_VERSION_TAG.as_bytes());
                                req.extend_from_slice(b"\r\nAccept: */*\r\nConnection: close\r\n\r\n");
                                let enc_req = tls.encrypt_record(23, &req);
                                send_tcp_bytes(&enc_req, &mut my_seq, peer_seq);
                                sent_http = true;
                            }
                        }
                    }
                } else if inner_type == 23 {
                    let take = pt.len().min(cap - out.len());
                    out.extend_from_slice(&pt[..take]);
                } else if inner_type == 21 {
                    // Encrypted close_notify alert
                    closed = true;
                    break;
                }
            }
        }

        if closed {
            break;
        }
    }

    let _ = ZIRVNET.lock().send_tcp_raw(
        dst_mac,
        target_ip,
        src_port,
        port,
        my_seq,
        peer_seq,
        TCP_ACK | TCP_FIN,
        &[],
    );

    if out.is_empty() {
        Err(Status::TimedOut)
    } else {
        Ok(out)
    }
}

fn parse_content_length(hdr_bytes: &[u8]) -> Option<usize> {
    let text = core::str::from_utf8(hdr_bytes).ok()?;
    for line in text.split("\r\n") {
        if line.len() > 15 && line[..15].eq_ignore_ascii_case("content-length:") {
            let v = line[15..].trim();
            let mut n = 0usize;
            let mut any = false;
            for b in v.bytes() {
                if b.is_ascii_digit() {
                    n = n.saturating_mul(10).saturating_add((b - b'0') as usize);
                    any = true;
                } else {
                    break;
                }
            }
            if any {
                return Some(n);
            }
        }
    }
    None
}

/// Kernel-internal RFC 8446 **TLS 1.3** HTTPS GET supporting optional HTTP `Range: bytes=start-end`
/// and immediate `Content-Length` completion (up to 256 KiB per chunk) for reliable multi-MB OTA downloads.
pub fn https_get_range(
    mut target_ip: [u8; 4],
    mut port: u16,
    host_hdr: &str,
    path: &str,
    range: Option<(usize, usize)>,
    timeout_ms: u32,
    max_bytes: usize,
) -> KResult<Vec<u8>> {
    if port == 0 {
        port = 443;
    }
    if target_ip == [0; 4] {
        let res = dns_resolve_ex(host_hdr)?;
        if res.ip_count == 0 {
            return Err(Status::NotFound);
        }
        target_ip = res.ips[0];
    }
    if max_bytes == 0 {
        return Err(Status::InvalidArg);
    }

    let dst_mac = resolve_next_hop_mac(target_ip, true)?;
    let start_ns = sched::monotonic_ns();
    let deadline = start_ns + (timeout_ms.clamp(2000, 20000) as u64) * 1_000_000;

    let (src_port, mut my_seq) = {
        let mut st = ZIRVNET.lock();
        let sp = st.alloc_ephemeral_port();
        st.tcp_isn = st.tcp_isn.wrapping_add(131_071);
        let isn = st.tcp_isn ^ (start_ns as u32);
        if !st.send_tcp_raw(dst_mac, target_ip, sp, port, isn, 0, TCP_SYN, &[]) {
            return Err(Status::Internal);
        }
        (sp, isn)
    };

    let mut peer_seq = 0u32;
    let mut connected = false;
    while sched::monotonic_ns() < deadline {
        let now = sched::monotonic_ns();
        let ev = ZIRVNET.lock().poll_rx_once(now, Some(src_port));
        if let RxEvent::Tcp {
            src_ip,
            src_port: rport,
            dst_port,
            seq: rseq,
            ack: rack,
            flags,
            ..
        } = ev
        {
            if src_ip == target_ip && rport == port && dst_port == src_port {
                if (flags & TCP_RST) != 0 {
                    return Err(Status::PeerClosed);
                }
                if (flags & (TCP_SYN | TCP_ACK)) == (TCP_SYN | TCP_ACK) && rack == my_seq.wrapping_add(1) {
                    my_seq = my_seq.wrapping_add(1);
                    peer_seq = rseq.wrapping_add(1);
                    connected = true;
                    break;
                }
            }
        }
        sched::sleep_ns(1_000_000);
    }
    if !connected {
        return Err(Status::TimedOut);
    }

    let mut ent = [0u8; 64];
    crate::security::random_bytes(&mut ent);
    let mut tls = tls13::Tls13Client::new(&ent);
    let ch_rec = tls.build_client_hello(host_hdr);

    let send_tcp_bytes = |data: &[u8], cur_seq: &mut u32, p_seq: u32| {
        let mut off = 0usize;
        while off < data.len() {
            let take = (data.len() - off).min(1360);
            let _ = ZIRVNET.lock().send_tcp_raw(
                dst_mac,
                target_ip,
                src_port,
                port,
                *cur_seq,
                p_seq,
                TCP_ACK | TCP_PSH,
                &data[off..off + take],
            );
            *cur_seq = cur_seq.wrapping_add(take as u32);
            off += take;
        }
    };
    send_tcp_bytes(&ch_rec, &mut my_seq, peer_seq);

    let cap = max_bytes.min(262_144);
    let mut raw_stream: Vec<u8> = Vec::with_capacity(8192);
    let mut hs_buf: Vec<u8> = Vec::with_capacity(2048);
    let mut out: Vec<u8> = Vec::with_capacity(cap.min(69_632));
    let mut sent_http = false;
    let mut expected_total: Option<usize> = None;
    let mut last_rx_ns = sched::monotonic_ns();

    while sched::monotonic_ns() < deadline && out.len() < cap {
        let now = sched::monotonic_ns();
        let ev = ZIRVNET.lock().poll_rx_once(now, Some(src_port));
        let mut closed = false;
        if let RxEvent::Tcp {
            src_ip,
            src_port: rport,
            dst_port,
            seq: rseq,
            flags,
            payload_len,
            payload,
            ..
        } = ev
        {
            if src_ip == target_ip && rport == port && dst_port == src_port {
                if payload_len > 0 && rseq == peer_seq {
                    raw_stream.extend_from_slice(&payload[..payload_len]);
                    peer_seq = peer_seq.wrapping_add(payload_len as u32);
                    last_rx_ns = now;
                    let _ = ZIRVNET.lock().send_tcp_raw(
                        dst_mac,
                        target_ip,
                        src_port,
                        port,
                        my_seq,
                        peer_seq,
                        TCP_ACK,
                        &[],
                    );
                } else if payload_len > 0 && rseq != peer_seq {
                    // Duplicate ACK to prompt fast retransmit of missing in-order segment
                    let _ = ZIRVNET.lock().send_tcp_raw(
                        dst_mac,
                        target_ip,
                        src_port,
                        port,
                        my_seq,
                        peer_seq,
                        TCP_ACK,
                        &[],
                    );
                }
                if (flags & (TCP_FIN | TCP_RST)) != 0 {
                    closed = true;
                }
            }
        } else {
            if let Some(exp) = expected_total {
                if out.len() >= exp {
                    break;
                }
            }
            if !out.is_empty() && now.saturating_sub(last_rx_ns) > 900_000_000 {
                break;
            }
            sched::sleep_ns(500_000);
        }

        while raw_stream.len() >= 5 {
            let rtype = raw_stream[0];
            let rlen = u16::from_be_bytes([raw_stream[3], raw_stream[4]]) as usize;
            if raw_stream.len() < 5 + rlen {
                break;
            }
            let hdr: [u8; 5] = [raw_stream[0], raw_stream[1], raw_stream[2], raw_stream[3], raw_stream[4]];
            let body: Vec<u8> = raw_stream[5..5 + rlen].to_vec();
            raw_stream.drain(0..5 + rlen);

            if rtype == 20 {
                continue;
            } else if rtype == 21 {
                closed = true;
                break;
            } else if rtype == 22 {
                if !tls.process_server_hello(&body) {
                    return Err(Status::IntegrityError);
                }
            } else if rtype == 23 {
                let Some((inner_type, pt)) = tls.decrypt_record(&hdr, &body) else {
                    return Err(Status::IntegrityError);
                };
                if inner_type == 22 {
                    hs_buf.extend_from_slice(&pt);
                    while hs_buf.len() >= 4 {
                        let mlen = ((hs_buf[1] as usize) << 16)
                            | ((hs_buf[2] as usize) << 8)
                            | (hs_buf[3] as usize);
                        if hs_buf.len() < 4 + mlen {
                            break;
                        }
                        let msg: Vec<u8> = hs_buf[..4 + mlen].to_vec();
                        hs_buf.drain(0..4 + mlen);
                        if let Some(cfin) = tls.feed_handshake_msg(&msg) {
                            send_tcp_bytes(&cfin, &mut my_seq, peer_seq);
                            if !sent_http && tls.is_app_ready() {
                                let req_path = if path.is_empty() { "/" } else { path };
                                let mut req = Vec::with_capacity(320);
                                req.extend_from_slice(b"GET ");
                                req.extend_from_slice(req_path.as_bytes());
                                req.extend_from_slice(b" HTTP/1.1\r\nHost: ");
                                req.extend_from_slice(host_hdr.as_bytes());
                                req.extend_from_slice(b"\r\nUser-Agent: ZirvOS/");
                                req.extend_from_slice(zirvos_abi::ZIRVOS_VERSION_TAG.as_bytes());
                                if let Some((r0, r1)) = range {
                                    let rh = alloc::format!("\r\nRange: bytes={}-{}", r0, r1);
                                    req.extend_from_slice(rh.as_bytes());
                                }
                                req.extend_from_slice(b"\r\nAccept: */*\r\nConnection: close\r\n\r\n");
                                let enc_req = tls.encrypt_record(23, &req);
                                send_tcp_bytes(&enc_req, &mut my_seq, peer_seq);
                                sent_http = true;
                            }
                        }
                    }
                } else if inner_type == 23 {
                    let take = pt.len().min(cap - out.len());
                    out.extend_from_slice(&pt[..take]);
                    if expected_total.is_none() {
                        if let Some(sep) = out.windows(4).position(|w| w == b"\r\n\r\n") {
                            if let Some(cl) = parse_content_length(&out[..sep]) {
                                expected_total = Some(sep + 4 + cl);
                            }
                        }
                    }
                    if let Some(exp) = expected_total {
                        if out.len() >= exp {
                            closed = true;
                            break;
                        }
                    }
                } else if inner_type == 21 {
                    closed = true;
                    break;
                }
            }
        }

        if closed {
            break;
        }
    }

    let _ = ZIRVNET.lock().send_tcp_raw(
        dst_mac,
        target_ip,
        src_port,
        port,
        my_seq,
        peer_seq,
        TCP_ACK | TCP_FIN,
        &[],
    );

    if out.is_empty() {
        Err(Status::TimedOut)
    } else {
        Ok(out)
    }
}

/// Download a full binary asset over TLS 1.3 in resumable 64 KiB HTTP `Range` chunks,
/// verifying exact total size and FIPS 180-4 SHA-256 digest before returning.
pub fn https_download_verified(
    host_hdr: &str,
    path: &str,
    expected_size: usize,
    expected_sha256: Option<[u8; 32]>,
) -> KResult<Vec<u8>> {
    if expected_size == 0 || expected_size > 6 * 1024 * 1024 {
        return Err(Status::InvalidArg);
    }
    let res = dns_resolve_ex(host_hdr)?;
    if res.ip_count == 0 {
        return Err(Status::NotFound);
    }
    let ip = res.ips[0];

    let mut assembled = Vec::with_capacity(expected_size);
    const CHUNK: usize = 65_536;
    let mut offset = 0usize;

    while offset < expected_size {
        let end = (offset + CHUNK - 1).min(expected_size - 1);
        let want = end - offset + 1;
        let range = if expected_size <= CHUNK {
            None
        } else {
            Some((offset, end))
        };

        let mut chunk_ok = false;
        for _attempt in 0..4 {
            if let Ok(raw) = https_get_range(ip, 443, host_hdr, path, range, 12_000, want + 4096) {
                if let Some(eol) = raw.windows(2).position(|w| w == b"\r\n") {
                    let st = core::str::from_utf8(&raw[..eol]).unwrap_or("");
                    let status_ok = if range.is_some() {
                        st.contains(" 206 ")
                    } else {
                        st.contains(" 200 ")
                    };
                    if status_ok {
                        if let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let body = &raw[sep + 4..];
                            if body.len() >= want {
                                assembled.extend_from_slice(&body[..want]);
                                chunk_ok = true;
                                break;
                            }
                        }
                    }
                }
            }
            sched::sleep_ns(120_000_000);
        }
        if !chunk_ok {
            return Err(Status::TimedOut);
        }
        offset += want;
    }

    if assembled.len() != expected_size {
        return Err(Status::IntegrityError);
    }
    if let Some(exp) = expected_sha256 {
        let got = crate::zirvfs::checksum::sha256(&assembled);
        if got != exp {
            return Err(Status::IntegrityError);
        }
    }
    Ok(assembled)
}
