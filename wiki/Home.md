<p align="center">
  <img src="https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/docs/assets/hero-banner.svg" alt="ZirvOS v1.2 Beta" width="100%"/>
</p>

# ZirvOS Wiki

Welcome to the official **ZirvOS** documentation wiki — synchronized directly from the canonical manuals in `/docs` and `SECURITY.md`.

**ZirvOS `v1.2 Beta`** is a non-POSIX, capability-based hybrid x86_64 operating system written from scratch in **pure Rust &amp; native x86_64 NASM assembly** (`0` external crates · `0` C code) featuring the rounded **Crystal Glass (`ZirvGlass`)** UI engine, circular **Crystal Start Orb** (`Windows`/`Super` key), universal keyboard **`Tab` UI navigation**, system-wide **Clipboard Manager** (`Ctrl+C`/`X`/`V`/`A` + `Alt+V` popup), centralized `/etc/ui/theme.conf` &amp; **ZirvSDK** declarative app framework, live 8-way window resizing &amp; maximize/restore toggling, 9 procedural &amp; native-HD scenic wallpapers, native **Intel 10th-Gen+ iGPU** driver (`UHD 610`–`Xe`), pure-black boot splash with the geometric **ZirvOS Tri-Facet Crystal Core** emblem and dual-orbital buffer circle, 12 everyday apps &amp; 8 games, Merkle-sealed Read-Only **ZirvFS v2.0** ISO root + RAM `tmpfs` + `exFAT` + ChaCha20-Poly1305 AEAD, full **Realtek RTL8723DE** Wi-Fi + Bluetooth HCI with compressed firmware store, Android USB tethering/MTP, and bare-metal USB xHCI Hub/hot-plug + Intel LPSS I2C-HID + ELAN PS/2 input drivers.

---

## Complete Documentation Directory

### Start Here
| Page | Description |
| :--- | :--- |
| [[Getting Started]] | Prebuilt UEFI ISO releases, building from source, QEMU, SATA disks, USB flashing &amp; FAQ |
| [[User Guide]] | Complete end-to-end ZirvUI Crystal Glass desktop, live resizing, 9 wallpapers, 12 apps, 8 games &amp; ZirvShell manual |
| [[Troubleshooting and FAQ]] | Quick solutions for QEMU, OVMF, networking, mouse alignment &amp; Boot-ESP guard |

### UI, SDK & Core Subsystems
| Page | Description |
| :--- | :--- |
| [[ZirvSDK and UI Architecture]] | Centralized `/etc/ui/theme.conf` governance, Crystal Glass compositor, 9 wallpapers, live 8-way resize &amp; `crates/zirv-sdk` Developer Guide |
| [[ZirvUI and Graphics Stack]] | Pure-black boot splash, 12 built-in apps, 8-title Game Library, ZirvFlux compositor &amp; Zirv3D v2.0 PBR |
| [[ZirvFS and Disk Administration]] | ZirvFS v2.0 persistent `ZIRVMET1`, ChaCha20-Poly1305 AEAD, WORM ACLs, Sealed RO RootFS, RAM `tmpfs`, Microsoft `exFAT` &amp; GPT/format tools |
| [[ZirvNet Networking Manual]] | Modular RFC-compliant IPv4 stack (`E1000e`, `VirtIO-Net`, `RTL8139`, ARP, CIDR, DHCPv4, DNS, TCP/HTTP) |
| [[ZirvShell Command Reference]] | Complete A–Z command cheatsheet, native kernel `Pipe` (`\|`) stages &amp; admin recipes |

### Kernel &amp; Engineering
| Page | Description |
| :--- | :--- |
| [[Architecture and Syscall ABI]] | 9 workspace crates, canonical 64-bit VM + UC MMIO arena, UEFI ISO boot, xAPIC-UC/x2APIC, SMP, USB xHCI / Intel I2C-HID &amp; full Syscall ABI |
| [[Developer and Kernel Manual]] | Deep kernel internals, page tables, `IrqSpinLock` discipline, driver authoring &amp; build system |
| [[Roadmap and Contributing]] | Zero-crate invariant, `unsafe` audit rules, PR checklist &amp; post-Beta milestones |

### Security &amp; Governance
| Page | Description |
| :--- | :--- |
| [[Security Architecture and Threat Model]] | Trust domains, `SMEP`/`SMAP`/`UMIP`/`NXE`/`SWAPGS`, ChaCha20-Poly1305 AEAD, Sealed RootFS Merkle verify, Audit Ring &amp; threat matrix |
| [[Security Policy]] | Supported versions (`v1.2 Beta`/`v1.0-beta`), private vulnerability reporting, CVSS SLAs, Safe Harbor &amp; `SHA256SUMS.txt` |

---

## External Links
- **Official Website:** https://gauthamnair2005.github.io/ZirvOS/
- **Searchable Web Docs:** https://gauthamnair2005.github.io/ZirvOS/docs.html
- **Web Security Center:** https://gauthamnair2005.github.io/ZirvOS/security.html
- **Latest Releases:** https://github.com/gauthamnair2005/ZirvOS/releases/latest
- **Private Vulnerability Reporting:** https://github.com/gauthamnair2005/ZirvOS/security/advisories/new
