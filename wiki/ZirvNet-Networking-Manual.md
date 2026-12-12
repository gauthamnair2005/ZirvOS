# ZirvNet v1.0 — Pure-Rust Modular TCP/IP Networking Manual

**ZirvNet v1.0** (`crates/zirvos-kernel/src/zirvnet/`) is ZirvOS's zero-dependency, RFC-compliant IPv4 networking stack capable of live Internet DHCP, DNS resolution, ICMP diagnostics, and TCP HTTP/1.1 connections directly from Ring-0 drivers and Ring-3 ZirvShell/ZirvUI apps.

---

## 1. Hardware-Agnostic `NetDriver` Layer

All NIC drivers live under `crates/zirvos-kernel/src/drivers/net/` and register behind a single trait interface:

| Driver | Hardware / QEMU Device | Mechanism |
| :--- | :--- | :--- |
| **`e1000-net`** (`e1000.rs`) | Intel 82540EM / 82574L (`-device e1000e`) | MMIO descriptor rings (RX/TX DMA) |
| **`virtio-net`** (`virtio_net.rs`) | VirtIO 1.0 PCI NIC (`-device virtio-net-pci`) | Split virtqueues + `virtio_net_hdr` |
| **`rtl8139-net`** (`rtl8139.rs`) | Realtek RTL8139 (`-device rtl8139`) | PCI I/O ring buffer + 4 TX descriptors |

---

## 2. Protocol Stack Modules (`crates/zirvos-kernel/src/zirvnet/`)

```text
Ring-3 (ZirvShell / Settings > Network)
   │  Syscall::NetInfo / NetPing / NetDns / NetTcpPing / NetHttpGet / NetDhcp
   ▼
┌─────────────────────────────────────────────────────────────┐
│  L4 Transport : tcp.rs (RFC 793)  ·  UDP (RFC 768)          │
│  L4 Services  : dhcp.rs (RFC 2131) · dns.rs (RFC 1035)      │
│  L3 Network   : ipv4.rs (CIDR LPM + lo0) · icmp.rs (RFC 792)│
│  L2 Data Link : eth.rs (Ethernet II) · arp.rs (RFC 826)     │
└─────────────────────────────────────────────────────────────┘
   │  NetDriver::send_frame() / poll_rx_frame()
   ▼
PCIe NIC Hardware (E1000e / VirtIO-Net / RTL8139)
```

### Key Protocol Implementations
- **Ethernet II (`eth.rs`):** Handles `0x0800` (IPv4) and `0x0806` (ARP) demultiplexing, broadcast (`ff:ff:ff:ff:ff:ff`), and hardware MAC binding.
- **ARP Neighbor Table (`arp.rs`):** 32-entry aging table (`Incomplete → Reachable → Stale`), automatic Gratuitous ARP on lease acquisition, and strict subnet-scoped resolution (off-link IPs always resolve the gateway MAC).
- **IPv4 &amp; CIDR Routing (`ipv4.rs`):** RFC 1071 header checksums, Longest-Prefix-Match (LPM) routing table with `lo0` loopback (`127.0.0.0/8`), on-link subnet route, and default gateway (`0.0.0.0/0`).
- **ICMPv4 (`icmp.rs`):** Echo Request/Reply with microsecond RTT and TTL tracking (`ping`), plus Time Exceeded / Destination Unreachable decoding (`traceroute`).
- **DHCPv4 Client (`dhcp.rs`):** Full 4-way handshake (`DISCOVER → OFFER → REQUEST → ACK`) plus explicit `RELEASE`, automatically installing IPv4, subnet mask, default gateway, primary DNS, and lease timer.
- **DNS Resolver (`dns.rs`):** RFC 1035 UDP :53 client with 32-entry TTL cache, CNAME chain following, multi-A record handling, PTR reverse lookup (`in-addr.arpa`), compression-pointer loop guards, and automatic `1.1.1.1` fallback.
- **TCP &amp; HTTP/1.1 (`tcp.rs`):** RFC 793 3-way handshake (`SYN → SYN-ACK → ACK`), sequence/ack tracking, payload streaming, clean `FIN`/`RST` teardown, `tcpping` latency probe, and live `http` GET verified against public Internet servers (e.g., Cloudflare / `example.com`).

---

## 3. ZirvShell Networking Commands

```text
zirv> net info               # Active NIC, MAC, IPv4/Mask, Gateway, DNS, DHCP lease
zirv> net dhcp               # Request or renew DHCPv4 lease
zirv> net release            # Send DHCPRELEASE and clear IPv4 config
zirv> arp                    # Inspect 32-entry ARP neighbor cache
zirv> route                  # Inspect CIDR Longest-Prefix-Match routing table
zirv> ping 1.1.1.1           # ICMPv4 echo probe with microsecond RTT
zirv> dns example.com        # RFC 1035 DNS A lookup (populates TTL cache)
zirv> tcpping example.com 80 # Measure TCP 3-way SYN-ACK latency
zirv> http example.com /     # Live HTTP/1.1 GET over real TCP :80
```

---

## 4. Security, Wireless & Future Roadmap
- **Wireless & TLS 1.3 (`v1.0 Beta`):** Realtek **RTL8723DE** PCIe Wi-Fi (802.11n + BT-Coexistence + WPA2-PSK CCMP), **USB Bluetooth HCI 4.2/5.x** (BR/EDR + BLE), pure-Rust **TLS 1.3** (`X25519` + `HKDF-SHA256` + `ChaCha20-Poly1305`) HTTPS client, and **SNTP** network time sync are integrated in `v1.0 Beta`.
- All parsers strictly bounds-check slice lengths and checksums before reading packet fields, dropping malformed frames without panicking.
- Fixed-capacity ARP and DNS tables prevent unbounded kernel heap allocation under LAN floods.
- **Notice:** Full X.509 CA trust-chain pinning, IPv6, and DNS-over-HTTPS/TLS are queued for post-Beta milestones.
