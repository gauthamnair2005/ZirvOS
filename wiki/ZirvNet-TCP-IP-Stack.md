# ZirvNet TCP IP Stack

**ZirvNet v1.0** (`crates/zirvos-kernel/src/zirvnet/`) is ZirvOS's modular, zero-dependency, RFC-compliant IPv4 TCP/IP stack capable of live Internet DHCP, DNS, ICMP diagnostics, and TCP HTTP/1.1 requests.

---

## Supported NIC Drivers (`crates/zirvos-kernel/src/drivers/net/`)

| Driver | Hardware / QEMU Flag | Bus Mode |
| :--- | :--- | :--- |
| **`e1000-net`** | Intel 82540EM / 82574L (`-device e1000e`) | MMIO DMA RX/TX rings |
| **`virtio-net`** | VirtIO 1.0 PCI NIC (`-device virtio-net-pci`) | Split virtqueues |
| **`rtl8139-net`** | Realtek RTL8139 (`-device rtl8139`) | PCI I/O ring buffer |

---

## Implemented Protocols

- **Ethernet II (`eth.rs`):** IPv4 (`0x0800`) and ARP (`0x0806`) framing.
- **ARP (`arp.rs`):** 32-entry aging neighbor table (`Incomplete → Reachable → Stale`), Gratuitous ARP, and subnet-scoped resolution.
- **IPv4 &amp; Routing (`ipv4.rs`):** RFC 1071 checksums, CIDR Longest-Prefix-Match routing table, `lo0` loopback (`127.0.0.0/8`), on-link subnet, and default gateway.
- **ICMPv4 (`icmp.rs`):** Echo Request/Reply with microsecond RTT (`ping`) and hop-by-hop `traceroute`.
- **DHCPv4 (`dhcp.rs`):** Full `DISCOVER → OFFER → REQUEST → ACK → RELEASE` state machine.
- **DNS (`dns.rs`):** RFC 1035 resolver with 32-entry TTL cache, CNAME/multi-A/PTR lookups, compression-pointer loop guards, and `1.1.1.1` fallback.
- **TCP &amp; HTTP/1.1 (`tcp.rs`):** RFC 793 3-way handshake, data streaming, `tcpping`, and live `http` GET.

---

## Quick Verification in ZirvShell

```text
zirv> net info
zirv> arp
zirv> route
zirv> ping 1.1.1.1
zirv> dns example.com
zirv> tcpping example.com 80
zirv> http example.com /
```

Full manual: [ZirvNet v1.0 Networking Manual](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=zirvnet-guide).
