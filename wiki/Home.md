# ZirvOS Wiki

Welcome to the official **ZirvOS** documentation wiki — synchronized directly from the canonical manuals in `/docs` and `SECURITY.md`.

**ZirvOS** is a non-POSIX, capability-based hybrid x86_64 operating system written from scratch in **100% pure Rust** (`0` external crates · `0` C code · `1.82 MiB` complete OS footprint).

---

## Complete Documentation Directory

### Start Here
| Page | Description |
| :--- | :--- |
| [[Getting Started]] | Prebuilt UEFI releases, building from source, QEMU, SATA disks, USB flashing &amp; FAQ |
| [[User Guide]] | Complete end-to-end ZirvOS desktop, ZirvFS, ZirvNet, Zirv3D &amp; ZirvShell manual |
| [[Troubleshooting and FAQ]] | Quick solutions for QEMU, OVMF, networking, mouse alignment &amp; Boot-ESP guard |

### Core Subsystems
| Page | Description |
| :--- | :--- |
| [[ZirvFS and Disk Administration]] | CoW 4-way Uberblocks, native VCS, Mirror2/3+1 XOR self-healing, SSD wear leveling, HDD C-LOOK &amp; format/GPT tools |
| [[ZirvNet Networking Manual]] | Modular RFC-compliant IPv4 stack (`E1000e`, `VirtIO-Net`, `RTL8139`, ARP, CIDR, DHCPv4, DNS, TCP/HTTP) |
| [[ZirvShell Command Reference]] | Complete A–Z command cheatsheet, native kernel `Pipe` (`\|`) stages &amp; admin recipes |
| [[ZirvUI and Graphics Stack]] | Executive Light/Dark themes, revamped brand mark, ZirvFlux dirty-rect compositor &amp; Zirv3D v2.0 PBR |

### Kernel &amp; Engineering
| Page | Description |
| :--- | :--- |
| [[Architecture and Syscall ABI]] | Workspace crates, canonical 64-bit virtual memory map, UEFI handoff, SMP, capabilities &amp; all 46 syscalls |
| [[Developer and Kernel Manual]] | Deep kernel internals, page tables, `IrqSpinLock` discipline, driver authoring &amp; build system |
| [[Roadmap and Contributing]] | Zero-crate invariant, `unsafe` audit rules, PR checklist &amp; `v0.6+` milestones |

### Security &amp; Governance
| Page | Description |
| :--- | :--- |
| [[Security Architecture and Threat Model]] | Trust domains, `SMEP`/`NXE`/`SWAPGS`, ZirvFS integrity, Boot-ESP guard, threat matrix &amp; hardening roadmap |
| [[Security Policy]] | Supported versions (`v0.5.x`/`v0.4.x`), private vulnerability reporting, CVSS SLAs, Safe Harbor &amp; `SHA256SUMS.txt` |

---

## External Links
- **Official Website:** https://gauthamnair2005.github.io/ZirvOS/
- **Searchable Web Docs:** https://gauthamnair2005.github.io/ZirvOS/docs.html
- **Web Security Center:** https://gauthamnair2005.github.io/ZirvOS/security.html
- **Latest Releases:** https://github.com/gauthamnair2005/ZirvOS/releases/latest
- **Private Vulnerability Reporting:** https://github.com/gauthamnair2005/ZirvOS/security/advisories/new
