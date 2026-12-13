<p align="center">
  <img src="https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/docs/assets/hero-banner.svg" alt="ZirvOS v1.5 Beta" width="100%"/>
</p>

# ZirvOS Wiki

Welcome to the official **ZirvOS** documentation wiki — synchronized directly from the canonical manuals in `/docs` and `SECURITY.md`.

**ZirvOS `v1.5 Beta`** is a non-POSIX, capability-based hybrid x86_64 operating system written from scratch in **pure Rust &amp; native x86_64 NASM assembly** (`0` external crates · `0` C code) featuring a centralized **Modern Metro (Mica &amp; Acrylic)** and **Crystal Glass** UI engine, **always-on GPU/iGPU/dGPU + SIMD anti-aliasing** (adaptive 8×8 MSAA boot logo, analytic polar-SDF loading ring, 3D FXAA-Lite), a revamped **Lock &amp; Login Screen**, **Pine Forest** default scenic wallpaper (9 curated wallpapers), native `100%–140%` UI scaling, interactive sound &amp; brightness sliders, scrollable Wi-Fi/Bluetooth settings, full **ACPI laptop/desktop battery &amp; low-battery alert** support, animated screensavers &amp; hardware PWM screen blanking, zero-lag notification toasts, redesigned **Games Hub** (8 built-in games), 17 everyday apps, native **Intel UHD 610+ iGPU / multi-GPU** acceleration, Merkle-sealed Read-Only **ZirvFS v2.0** ISO root + RAM `tmpfs` + `exFAT` + ChaCha20-Poly1305 AEAD, and **Realtek RTL8723DE** Wi-Fi + Bluetooth HCI.

| Desktop &amp; Start Menu (`v1.5 Beta`) | Revamped Lock &amp; Login Screen |
| :---: | :---: |
| ![Desktop](https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/site/screenshots/desktop.png) | ![Lock Screen](https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/site/screenshots/lock-screen.png) |

| Personalize &amp; UI Scaling | Separate Crystal Glass Theme |
| :---: | :---: |
| ![Personalize](https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/site/screenshots/settings-personalize.png) | ![Crystal Glass](https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/site/screenshots/crystal-glass.png) |

---

## Complete Documentation Directory

### Start Here
| Page | Description |
| :--- | :--- |
| [[Getting Started]] | Prebuilt UEFI ISO releases, building from source, QEMU, SATA disks, USB flashing &amp; FAQ |
| [[User Guide]] | Complete end-to-end ZirvUI Modern Metro &amp; Crystal Glass desktop, live resizing, 9 wallpapers, 17 apps, 8 games &amp; ZirvShell manual |
| [[Troubleshooting and FAQ]] | Quick solutions for QEMU, OVMF, networking, mouse alignment &amp; Boot-ESP guard |

### UI, SDK & Core Subsystems
| Page | Description |
| :--- | :--- |
| [[ZirvSDK and UI Architecture]] | Centralized `/etc/ui/theme.conf` governance, Crystal Glass compositor, 9 wallpapers, live 8-way resize &amp; `crates/zirv-sdk` Developer Guide |
| [[ZirvUI and Graphics Stack]] | Anti-aliased 8x8 MSAA boot splash, 17 built-in apps, 8-title Games Hub, ZirvFlux compositor &amp; Zirv3D v2.0 PBR |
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
| [[Security Policy]] | Supported versions (`v1.5 Beta`/`v1.4-beta`), private vulnerability reporting, CVSS SLAs, Safe Harbor &amp; `SHA256SUMS.txt` |

---

## External Links
- **Official Website:** https://gauthamnair2005.github.io/ZirvOS/
- **Searchable Web Docs:** https://gauthamnair2005.github.io/ZirvOS/docs.html
- **Web Security Center:** https://gauthamnair2005.github.io/ZirvOS/security.html
- **Latest Releases:** https://github.com/gauthamnair2005/ZirvOS/releases/latest
- **Private Vulnerability Reporting:** https://github.com/gauthamnair2005/ZirvOS/security/advisories/new
