<div align="center">

<a href="#-live-visual-tour">
  <img src="docs/assets/hero-banner.svg" alt="ZirvOS — Pure-Rust Non-POSIX Capability Operating System" width="100%"/>
</a>

<br/>

[![Build & Auto-Release](https://github.com/gauthamnair2005/ZirvOS/actions/workflows/ci-release.yml/badge.svg)](https://github.com/gauthamnair2005/ZirvOS/actions/workflows/ci-release.yml)
[![Security & CodeQL](https://github.com/gauthamnair2005/ZirvOS/actions/workflows/security.yml/badge.svg)](https://github.com/gauthamnair2005/ZirvOS/security)
[![Website & Docs](https://img.shields.io/badge/Website-GitHub%20Pages-0ea5e9?style=flat-square&logo=githubpages&logoColor=white)](https://gauthamnair2005.github.io/ZirvOS/)
[![Latest Release](https://img.shields.io/github/v/release/gauthamnair2005/ZirvOS?style=flat-square&logo=github&color=0ea5e9)](https://github.com/gauthamnair2005/ZirvOS/releases/latest)
[![Pure Rust](https://img.shields.io/badge/Rust-100%25%20Pure%20%7C%200%20Ext%20Crates-f97316?style=flat-square&logo=rust&logoColor=white)](#-live-build-telemetry)
[![Target](https://img.shields.io/badge/Arch-x86__64%20UEFI-6366f1?style=flat-square&logo=intel&logoColor=white)](#%EF%B8%8F-architecture--data-flow)
[![Downloads](https://img.shields.io/github/downloads/gauthamnair2005/ZirvOS/total?style=flat-square&color=10b981)](https://github.com/gauthamnair2005/ZirvOS/releases)

**A modern, non-POSIX, capability-based hybrid x86_64 operating system written from scratch in 100% pure Rust**  
*Zero external crates · Zero C code · Real TCP/IP Internet · SSE2 PBR 3D Engine · Frosted-Glass Ring-3 Desktop*

[🌐 Official Website](https://gauthamnair2005.github.io/ZirvOS/) · [📘 User Guide](docs/user-guide.md) · [⚙️ Developer Manual](docs/developer-guide.md) · [🛡️ Security Policy](SECURITY.md) · [🎬 Visual Tour](#-live-visual-tour) · [📊 Telemetry](#-live-build-telemetry) · [⚡ Quick Start](#-quick-start) · [📦 Releases](#-automated-releases--changelog)

</div>

---

## 🎬 Live Visual Tour

> Booted live in QEMU (`1920×1080`) running **Zirvium Kernel**, **ZirvFlux Compositor**, **Zirv3D v2.0**, **ZirvNet v1.0**, and **ZirvUI**.

<p align="center">
  <img src="docs/screenshots/zirvos-tour.gif" alt="ZirvOS Live Booted Desktop & 3D Tour" width="94%"/>
</p>

<details>
<summary>🖼️ <b>Open Interactive High-Resolution Screenshot Gallery (6 Views · Dark &amp; Light Mode)</b></summary>
<br/>

| Zirv3D v2.0 — Neon Velocity 3D (Ultra PBR + Bloom) | ZirvNet v1.0 — Live HTTP 200 OK, DNS &amp; TCP :80 |
| :---: | :---: |
| <img src="docs/screenshots/desktop-zirv3d-velocity.png" alt="Neon Velocity 3D Ultra PBR" width="100%"/> | <img src="docs/screenshots/desktop-zirvnet-live.png" alt="ZirvNet Live Networking" width="100%"/> |

| Zirv3D v2.0 — Theft Run 3D Open-City Chase | Task Manager Live Graphs &amp; Intel HDA Audio |
| :---: | :---: |
| <img src="docs/screenshots/desktop-zirv3d-theft.png" alt="Theft Run 3D" width="100%"/> | <img src="docs/screenshots/desktop-taskmgr-audio.png" alt="Task Manager and Audio" width="100%"/> |

| ZirvFlux — Frosted-Glass Start Menu | ZirvUI — Crisp Light Mode, Driver Inspector &amp; Audio Flyout |
| :---: | :---: |
| <img src="docs/screenshots/desktop-start-menu.png" alt="Start Menu" width="100%"/> | <img src="docs/screenshots/desktop-light-mode.png" alt="Light Mode" width="100%"/> |

</details>

---

## 🏗️ Architecture & Data Flow

<p align="center">
  <img src="docs/assets/architecture-flow.svg" alt="ZirvOS Animated Architecture and Data Flow" width="100%"/>
</p>

<details>
<summary>🧭 <b>Inspect Boot Sequence &amp; Workspace Crate Map (Interactive Mermaid Graph)</b></summary>

```mermaid
flowchart LR
    UEFI["UEFI Firmware<br/>(OVMF / Bare-Metal)"] --> BOOT["BOOTX64.EFI<br/>crates/zirvos-boot"]
    BOOT -->|"64 TiB HHDM + GOP + ACPI"| KERN["ZIRVIUM.ELF (Ring-0)<br/>crates/zirvos-kernel"]
    KERN -->|"Shared ABI"| ABI["zirvos-abi<br/>Syscalls &amp; BootInfo"]
    KERN -->|"Capability Verifier"| INIT["INIT.ELF<br/>crates/zirvos-init"]
    KERN -->|"Zero-Copy VMO + IPC"| UI["ZIRVUI.ELF (Default)<br/>crates/zirv-ui"]
    KERN -->|"Fallback Shell"| SH["ZIRVSHELL.ELF<br/>crates/zirv-shell"]
    UI --> FLUX["zirv-flux<br/>Frosted Compositor"]
    UI --> Z3D["zirv-3d<br/>Zirv3D v2.0 PBR Engine"]
    UI --> SH
```

| Crate | Binary / Lib | Purpose |
| :--- | :---: | :--- |
| [`crates/zirvos-abi`](crates/zirvos-abi) | `lib` | Non-POSIX capability handles, syscalls, IPC &amp; UEFI boot protocol structs |
| [`crates/zirvos-boot`](crates/zirvos-boot) | `BOOTX64.EFI` | Pure-Rust UEFI bootloader (`1 GiB`/`2 MiB` 64 TiB direct-map paging, ELF loader) |
| [`crates/zirvos-kernel`](crates/zirvos-kernel) | `ZIRVIUM.ELF` | SMP hybrid kernel, memory/VMO core, ZirvNet v1.0, PCIe/VirtIO/HDA/AHCI drivers |
| [`crates/zirvos-init`](crates/zirvos-init) | `INIT.ELF` | Ring-3 capability, IPC channel, and pipe bootstrap verifier |
| [`crates/zirv-shell`](crates/zirv-shell) | `ZIRVSHELL.ELF` + `lib` | Non-POSIX structured command &amp; native kernel `Pipe` terminal engine |
| [`crates/zirv-flux`](crates/zirv-flux) | `lib` | Ring-3 VMO-backed frosted-glass compositor &amp; dirty-rectangle blitter |
| [`crates/zirv-3d`](crates/zirv-3d) | `lib` | Zirv3D v2.0 SSE2 PBR, 16×16 Hi-Z, procedural mipmap atlas, HDR Bloom &amp; Auto-DRS |
| [`crates/zirv-ui`](crates/zirv-ui) | `ZIRVUI.ELF` | Default desktop environment, window manager, 8 built-in apps &amp; 4 games |

</details>

---

## 📊 Live Build Telemetry

> Automatically synchronized with every release build &amp; code push via GitHub Actions.

<!-- ZIRVOS:LIVE_TELEMETRY_START -->
<p align="center"><img src="docs/assets/telemetry-strip.svg" alt="ZirvOS Live Build Telemetry" width="100%"/></p>

| Binary | Target | Subsystem | Release Size |
| :--- | :--- | :--- | ---: |
| `BOOTX64.EFI` | `x86_64-unknown-uefi` | Pure-Rust UEFI Bootloader (64 TiB 1G/2M Paging) | **10.5 KiB** |
| `ZIRVIUM.ELF` | `x86_64-unknown-none` | Zirvium Hybrid Kernel · ZirvNet v1.0 · Drivers | **655.0 KiB** |
| `INIT.ELF` | `x86_64-unknown-none` | Ring-3 Capability & IPC Bootstrap Verifier | **29.4 KiB** |
| `ZIRVSHELL.ELF` | `x86_64-unknown-none` | Standalone Non-POSIX Structured Pipe Shell | **228.3 KiB** |
| `ZIRVUI.ELF` | `x86_64-unknown-none` | ZirvUI Desktop · ZirvFlux · Zirv3D v2.0 · Games | **941.4 KiB** |
| **Total OS** | **5 Binaries (`v0.4.0`)** | **`98` `.rs` files · `42,409` LOC · `0` external crates** | **1.82 MiB** |

> ⚡ **Latest Automated Build:** [`v0.4.0`](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v0.4.0) · Commit `f3ff27f` · Synced `2026-12-03` · [Download UEFI Disk Image & ESP Zip](https://github.com/gauthamnair2005/ZirvOS/releases/latest)
<!-- ZIRVOS:LIVE_TELEMETRY_END -->

---

## 🧩 Explore Subsystems

Click any subsystem below to inspect its technical specifications.

<details open>
<summary>🧠 <b>Zirvium Kernel v0.3</b> — 64 TiB Memory, SMP, Capabilities &amp; Hybrid Drivers</summary>

- **Uncapped 64 TiB Memory Architecture:** 4-level x86_64 Higher-Half Direct Map (`HHDM_BASE = 0xFFFF_8000_0000_0000`) with `1 GiB` (`PDPE1GB`) / `2 MiB` huge pages, CPUID `MAXPHYADDR` probing, and an on-demand dynamically growing kernel heap across a `63 TiB` virtual arena (`0xFFFF_C000_0000_0000`).
- **Multi-Core SMP &amp; 250 Hz Preemptive Scheduler:** ACPI MADT discovery + pure-Rust `16→32→64-bit` `INIT-SIPI-SIPI` Application Processor bring-up with `4 ms` LAPIC tick resolution.
- **Capability &amp; Object Core:** Generational `HandleTable` (CSpace), `Channel`, `Pipe`, zero-copy shared `Vmo` graphics surfaces, `Port`, `Timer`, and non-POSIX `store://` Object Store.
- **Native Hardware Drivers:** PCI/PCIe enumerator with BAR size probing, **Intel HDA Audio** (`hda-duplex`), **AHCI 1.x SATA DMA** + Live RAM Volume, **VirtIO-GPU 1.0** + **Bochs VBE Dispi** + **UEFI GOP** with **PAT Write-Combining VRAM**, **VirtIO 1.0 Seamless Absolute Tablet** + PS/2 IntelliMouse, PS/2 Keyboard, COM1 UART, CMOS RTC, Graphical Bootsplash, and ACPI Shutdown/Reboot.

</details>

<details>
<summary>🎮 <b>Zirv3D v2.0 Graphics Stack</b> — SSE2 PBR, VirtIO-GPU, Hi-Z &amp; HDR Bloom</summary>

- **Hardware Acceleration &amp; Low-Resource iGPU Tuning:** Inline-ASM **SSE2** span rasterizer &amp; vector math, **PAT-WC** burst VRAM blits, **VirtIO-GPU 1.0 PCI** driver (`-Gpu virtio` / `virtio-gl`), and automatic **iGPU UMA** detection.
- **AAA Rendering Pipeline (`#![no_std]`):** Cook-Torrance **PBR** lighting with up to **8 dynamic point lights**, L2-resident mipmapped procedural texture atlas, pure-integer perspective-correct textured rasterizer, and **16×16 Hierarchical Z (Hi-Z)** early occlusion culling.
- **Post-Processing &amp; Adaptive Performance:** Compact in-place **HDR Bloom**, **ACES filmic tone mapping**, **ZirvUpscale** reconstruction, and **Auto-DRS** dynamic resolution scaling with live FPS/triangle telemetry.

</details>

<details>
<summary>🌐 <b>ZirvNet v1.0 Network Stack</b> — Real Internet TCP/IP, DHCPv4, DNS, ICMP &amp; HTTP</summary>

- **Unified `NetDriver` Abstraction:** Plug-and-play kernel NIC support across **Intel E1000 / E1000e**, **VirtIO-Net**, and **Realtek RTL8139**.
- **Full Modular Protocol Stack (`crates/zirvos-kernel/src/zirvnet/`):**
  - **L2/L3:** Ethernet II framing, RFC 1071/768/793 checksums, 32-entry aging subnet-scoped **RFC 826 ARP** + Gratuitous ARP, IPv4 + **CIDR Longest-Prefix-Match Routing Table** + `lo0` loopback (`127.0.0.1`).
  - **Diagnostics &amp; Control:** **RFC 792 ICMP** Echo with microsecond RTT &amp; TTL tracking + Traceroute error decoding (`ping`, `traceroute`).
  - **Auto-Config &amp; Naming:** Full **RFC 2131 DHCPv4** state machine (`DISCOVER → OFFER → REQUEST → ACK → RELEASE`) and **RFC 1035 DNS** resolver with 32-entry TTL cache, CNAME/multi-A/PTR reverse lookups, and fallback servers (`1.1.1.1`).
  - **Transport &amp; Web:** Real **RFC 793 TCP** 3-way handshake, data streaming &amp; teardown (`tcpping`, live `http` GET verified against real servers like Cloudflare / `example.com`).

</details>

<details>
<summary>💾 <b>ZirvFS v1.0 Filesystem</b> — CoW, Built-in Version Control, Self-Healing Redundancy, SSD Wear Leveling &amp; HDD C-LOOK I/O</summary>

- **Copy-on-Write (CoW) &amp; Atomic 4-Way Uberblock Ring (`crates/zirvos-kernel/src/zirvfs/`):** 4 KiB block storage with 4 redundant outer+inner Uberblock slots committed atomically per `txg`, Castagnoli **CRC32C** block verification, and pure-Rust **FIPS 180-4 SHA-256** Merkle digests.
- **Built-in Native Version Control:** Every write creates an immutable version (`v1, v2, ...`); supports O(1) refcounted whole-FS `commit`, `branch`, `checkout`, and non-destructive `rollback` via ZirvShell (`fs ...`) or the **Files - ZirvFS** desktop app.
- **Self-Healing Redundancy:** Selectable **`Mirror2`** (2× cross-zone ditto blocks), **`Parity`** (3+1 XOR stripe reconstruction), or `Single`; detects silent bit-rot on every read/scrub and heals transparently via CoW (`fs corrupt` + `fs scrub`).
- **SSD/Flash Wear Leveling &amp; HDD-Optimized I/O:** Dynamic `min_wear` allocation + Static cold-data migration + batched **TRIM/Discard** + Write Amplification telemetry; **HDD C-LOOK circular elevator** seek sorting, sequential extent coalescing, 3-zone platter placement (Outer Hot / Mid Replica / Inner Parity), and 64-slot block cache + adaptive read-ahead; hardware ATA IDENTIFY Word 217/169 RPM &amp; TRIM detection.

</details>

<details>
<summary>💎 <b>ZirvFlux Compositor &amp; ZirvUI Desktop</b> — Frosted Glass, Apps &amp; 3D Games</summary>

- **ZirvFlux Engine:** Pre-blurred `1/4`-resolution frosted glass (`O(1)` sampling), 64-bit paired-pixel span blits, clipped dirty-rectangle compositing, direct game viewport fast path, and automatic hardware capability gating (`GpuInfo.transparency_supported`).
- **ZirvUI Experience:** Anti-aliased **Inter** &amp; **JetBrains Mono** fonts, **Dark &amp; Light Mode**, **6 Accent Colors**, draggable desktop icon grid, pinnable/reorderable taskbar, right-click context menus, Start menu, and interactive Intel HDA audio flyout.
- **Built-in Apps &amp; Games:** **Games Suite** (*Neon Velocity 3D*, *Theft Run 3D*, *Neon Snake*, *Brick Breaker*), **Task Manager** (*Processes*, *Performance Graphs*, *Hardware Devices*), **Settings** (*Personalize*, *Display*, *Sound*, *Network*, *Devices*, *About*), **Terminal (ZirvShell)**, **Files**, **Notes**, **Calculator**, and **Clock &amp; Stopwatch**.

</details>

---

## 💻 ZirvShell Live Preview

<p align="center">
  <img src="docs/assets/zirvshell-demo.svg" alt="Animated ZirvShell Live Session" width="94%"/>
</p>

<details>
<summary>⌨️ <b>View ZirvShell Command Reference</b></summary>

| Category | Commands |
| :--- | :--- |
| **System &amp; Hardware** | `sys`, `dev`, `gpu`, `mouse`, `disk`, `cap`, `pipe` |
| **ZirvNet Networking** | `net info`, `net dhcp`, `net release`, `arp`, `route`, `ping <host>`, `dns <host>`, `tcpping <host> <port>`, `http <host>` |
| **ZirvFS &amp; Disk Admin** | `mkfs.zirvfs`, `mkfs.fat32`, `format`, `part init\|list\|add`, `lsblk`, `blkid`, `df`, `mount`, `umount`, `fsck`, `wipefs`, `disk bench`, `fs info\|ls\|cat\|write\|commit\|branch\|checkout\|rollback\|scrub\|corrupt\|wear\|io\|mode\|redundancy` |
| **Object Store** | `store ls`, `store read <key>`, `store write <key> <val>` |

</details>

---

## ⚡ Quick Start

<details open>
<summary>🪟 <b>Windows (PowerShell + QEMU)</b></summary>

```powershell
# 1. Build all 5 release targets (Bootloader, Zirvium, Init, ZirvShell, ZirvUI)
.\scripts\build.ps1 -Release

# 2. Boot interactively in QEMU (auto-detects WHPX or multi-threaded TCG)
.\scripts\build.ps1 -Release -RunQemu -Ram 4G -Smp 4 -VramMb 128

# Optional: Boot with VirtIO-GPU 1.0 hardware display driver
.\scripts\build.ps1 -Release -RunQemu -Gpu virtio -Ram 4G -Smp 4

# Optional: Build and refresh README telemetry strip locally
.\scripts\build.ps1 -Release -SyncReadme
```

</details>

<details>
<summary>🐧 <b>Linux / macOS (Bash + QEMU)</b></summary>

```bash
# Install Rust targets (stable toolchain, zero external crates)
rustup target add x86_64-unknown-uefi x86_64-unknown-none

# Build & package bootable FAT32 UEFI image + ESP zip into build/dist/
./scripts/build-ci.sh dev release

# Boot the generated FAT32 image in QEMU (with OVMF UEFI firmware)
gunzip -c build/dist/zirvos-dev-uefi.img.gz > build/zirvos.img
qemu-system-x86_64 -machine q35 -cpu qemu64,+smep,+pdpe1gb -smp 4 -m 4G \
  -vga std -global VGA.vgamem_mb=128 \
  -netdev user,id=net0 -device e1000e,netdev=net0 \
  -device intel-hda -device hda-duplex -device virtio-tablet-pci \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE.fd \
  -drive format=raw,file=build/zirvos.img
```

</details>

<details>
<summary>📦 <b>Boot Prebuilt Release (No Rust Toolchain Needed)</b></summary>

1. Download `zirvos-<version>-uefi.img.gz` (or `zirvos-<version>-esp.zip`) from the [**Latest GitHub Release**](https://github.com/gauthamnair2005/ZirvOS/releases/latest).
2. Verify integrity against `SHA256SUMS.txt`.
3. Decompress `zirvos-<version>-uefi.img.gz` and launch with QEMU + OVMF (or flash to a UEFI USB drive).

</details>

---

## 📚 Documentation, Website & Security

| Resource | Web Portal | Markdown Source |
| :--- | :--- | :--- |
| **Official ZirvOS Website** | [**gauthamnair2005.github.io/ZirvOS**](https://gauthamnair2005.github.io/ZirvOS/) | [`site/`](site/) |
| **Ultra-Extensive User Guide** | [Interactive User Guide](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=user-guide) | [`docs/user-guide.md`](docs/user-guide.md) |
| **Developer &amp; Kernel Engineering Manual** | [Interactive Developer Manual](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=developer-guide) | [`docs/developer-guide.md`](docs/developer-guide.md) |
| **Security Architecture &amp; Threat Model** | [Interactive Security Center](https://gauthamnair2005.github.io/ZirvOS/security.html) | [`docs/security-architecture.md`](docs/security-architecture.md) |
| **Security Policy &amp; Private Advisories** | [GitHub Security Tab](https://github.com/gauthamnair2005/ZirvOS/security) | [`SECURITY.md`](SECURITY.md) |
| **Contributing &amp; Code of Conduct** | [Contributor Guide](CONTRIBUTING.md) | [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md) |

---

## 🤖 Automated Releases & Changelog

Every code push to `main` automatically runs [`.github/workflows/ci-release.yml`](.github/workflows/ci-release.yml):
1. **Cross-compiles** all 5 UEFI/ELF targets cleanly on `ubuntu-latest` (`--release`).
2. **Packages** a bootable 64 MiB FAT32 UEFI disk image (`.img.gz`), ready-to-run ESP archive (`.zip`), standalone binaries (`.tar.gz`), `build-manifest.json`, and `SHA256SUMS.txt`.
3. **Auto-versions &amp; publishes** a new SemVer GitHub Release (`patch` by default, `minor` on `feat:` / `[minor]`, `major` on `BREAKING CHANGE` / `[major]`; include `[skip release]` in commit messages to build without publishing).
4. **Auto-maintains this README** by regenerating `docs/assets/telemetry-strip.svg`, updating exact binary sizes &amp; codebase LOC, and appending the new release below.

<!-- ZIRVOS:RECENT_RELEASES_START -->
| Release | Date | Commit | Summary | Download |
| :--- | :--- | :---: | :--- | :---: |
| [`v0.4.0`](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v0.4.0) | `2026-12-03` | `f3ff27f` | feat(zirvfs): add ZirvFS v1.0 CoW VCS filesystem and ZirvShell disk format tools | [Assets](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v0.4.0) |
| [`v0.3.0`](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v0.3.0) | `2026-12-02` | `b3c7ff8` | feat(ci): add automated release pipeline and interactive animated README | [Assets](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v0.3.0) |
<!-- ZIRVOS:RECENT_RELEASES_END -->

<details>
<summary>🛠️ <b>Manual / Local Release Controls</b></summary>

- **GitHub UI:** Go to **Actions → ZirvOS Build, Release &amp; README Sync → Run workflow** to trigger a manual `patch` / `minor` / `major` or prerelease build.
- **Local Windows helper:** Run `.\scripts\release.ps1 -Push -Bump minor -Message "feat: ..."` to verify locally, refresh README telemetry, commit, and push to trigger an automated release.
- **Weekly README Hygiene:** [`.github/workflows/readme-sync.yml`](.github/workflows/readme-sync.yml) keeps badges, codebase stats, and release tables synchronized automatically.

</details>
