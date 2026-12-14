<div align="center">

<a href="https://gauthamnair2005.github.io/ZirvOS/">
  <img src="docs/assets/hero-banner.svg" alt="ZirvOS — Pure-Rust Non-POSIX Capability Operating System" width="100%"/>
</a>

<br/>

[![Version](https://img.shields.io/badge/ZirvOS-v1.5-1d4ed8?style=flat-square)](https://github.com/gauthamnair2005/ZirvOS/releases/latest) [![Beta](https://img.shields.io/badge/-BETA-ea580c?style=flat-square)](https://github.com/gauthamnair2005/ZirvOS/releases)
[![Build & Auto-Release](https://github.com/gauthamnair2005/ZirvOS/actions/workflows/ci-release.yml/badge.svg)](https://github.com/gauthamnair2005/ZirvOS/actions/workflows/ci-release.yml)
[![Security & CodeQL](https://github.com/gauthamnair2005/ZirvOS/actions/workflows/security.yml/badge.svg)](https://github.com/gauthamnair2005/ZirvOS/security)
[![Website & Docs](https://img.shields.io/badge/Website-GitHub%20Pages-1e3a8a?style=flat-square&logo=githubpages&logoColor=white)](https://gauthamnair2005.github.io/ZirvOS/)
[![Latest Release](https://img.shields.io/github/v/release/gauthamnair2005/ZirvOS?style=flat-square&logo=github&color=1d4ed8)](https://github.com/gauthamnair2005/ZirvOS/releases/latest)
[![Pure Rust](https://img.shields.io/badge/Rust-100%25%20Pure%20%7C%200%20Ext%20Crates-334155?style=flat-square&logo=rust&logoColor=white)](#live-build-telemetry)
[![Target](https://img.shields.io/badge/Arch-x86__64%20UEFI-0f294a?style=flat-square&logo=intel&logoColor=white)](#architecture--data-flow)
[![Downloads](https://img.shields.io/github/downloads/gauthamnair2005/ZirvOS/total?style=flat-square&color=047857)](https://github.com/gauthamnair2005/ZirvOS/releases)

# ZirvOS v1.5 <sup><kbd>BETA</kbd></sup>

**A modern, non-POSIX, capability-based hybrid x86_64 operating system written from scratch in pure Rust &amp; x86_64 NASM assembly**  
*Zero external crates · Zero C code · Native x86_64 ASM Core (AVX2 optional) · Crystal Glass desktop · Wi-Fi (RTL8723DE) &amp; Bluetooth · ZirvWeb + ZirvOffice · Animated App Store · Installer, Login &amp; Multi-user · ZirvFS v2.0 + NVMe + ext4/exFAT/FAT32 · TLS 1.3*

[Official Website](https://gauthamnair2005.github.io/ZirvOS/) · [Web Docs](https://gauthamnair2005.github.io/ZirvOS/docs.html) · [GitHub Wiki](https://github.com/gauthamnair2005/ZirvOS/wiki) · [ZirvSDK Guide](docs/zirvsdk-guide.md) · [Security Policy](SECURITY.md) · [Architecture](#architecture--data-flow) · [Telemetry](#live-build-telemetry) · [Quick Start](#quick-start) · [Releases](#automated-releases--changelog)

</div>

---

## ZirvOS `v1.5 Beta` Screenshots

| Desktop &amp; Start Menu (`Modern Metro`) | Revamped Lock &amp; Login Screen |
| :---: | :---: |
| <img src="site/screenshots/desktop.png" alt="ZirvOS v1.5 Beta Desktop & Start Menu" width="100%"/> | <img src="site/screenshots/lock-screen.png" alt="ZirvOS v1.5 Beta Lock & Login Screen" width="100%"/> |

| Personalize &amp; Native `125%` UI Scaling | Separate `Crystal Glass` Theme |
| :---: | :---: |
| <img src="site/screenshots/settings-personalize.png" alt="ZirvOS v1.5 Beta Personalize & UI Scaling" width="100%"/> | <img src="site/screenshots/crystal-glass.png" alt="ZirvOS v1.5 Beta Crystal Glass Theme" width="100%"/> |

<details>
<summary><b>View All 20+ Screenshots of ZirvOS v1.5 Beta (Boot Splash, Settings, Apps, Screensaver &amp; 3D Games)</b></summary>

| 8×8 MSAA Boot Splash &amp; Orbital Loader | Display, Brightness &amp; Always-On AA |
| :---: | :---: |
| <img src="site/screenshots/bootsplash.png" alt="ZirvOS v1.5 Beta Boot Splash" width="100%"/> | <img src="site/screenshots/settings-display.png" alt="ZirvOS v1.5 Beta Display Settings" width="100%"/> |

| Power, ACPI Battery &amp; Screensaver Settings | Animated Aurora Screensaver |
| :---: | :---: |
| <img src="site/screenshots/settings-power.png" alt="ZirvOS v1.5 Beta Power & Saver" width="100%"/> | <img src="site/screenshots/screensaver.png" alt="ZirvOS v1.5 Beta Aurora Screensaver" width="100%"/> |

| Sound &amp; Audio Routing | Wi-Fi &amp; Bluetooth Settings |
| :---: | :---: |
| <img src="site/screenshots/settings-sound.png" alt="ZirvOS v1.5 Beta Sound Settings" width="100%"/> | <img src="site/screenshots/settings-wifi.png" alt="ZirvOS v1.5 Beta Wi-Fi Settings" width="100%"/> |

| App Store (`v1.5 Beta`) | System Updates (`.zupd` OTA) |
| :---: | :---: |
| <img src="site/screenshots/app-store.png" alt="ZirvOS v1.5 Beta App Store" width="100%"/> | <img src="site/screenshots/system-updates.png" alt="ZirvOS v1.5 Beta System Updates" width="100%"/> |

| ZirvOffice Suite | ZirvWeb Browser |
| :---: | :---: |
| <img src="site/screenshots/zirv-office.png" alt="ZirvOS v1.5 Beta ZirvOffice" width="100%"/> | <img src="site/screenshots/zirv-web.png" alt="ZirvOS v1.5 Beta ZirvWeb Browser" width="100%"/> |

| Files &amp; Saved Copies | Task Manager |
| :---: | :---: |
| <img src="docs/screenshots/desktop-zirvfs-health.png" alt="ZirvOS v1.5 Beta Files" width="100%"/> | <img src="docs/screenshots/desktop-taskmgr-audio.png" alt="ZirvOS v1.5 Beta Task Manager" width="100%"/> |

| Games Hub (8 Titles) | Neon Velocity 3D (`Zirv3D v2.0`) |
| :---: | :---: |
| <img src="site/screenshots/games-hub.png" alt="ZirvOS v1.5 Beta Games Hub" width="100%"/> | <img src="docs/screenshots/desktop-zirv3d-velocity.png" alt="ZirvOS v1.5 Beta Neon Velocity 3D" width="100%"/> |

| Theft Run 3D (`Zirv3D v2.0`) | About ZirvOS `v1.5 Beta` |
| :---: | :---: |
| <img src="docs/screenshots/desktop-zirv3d-theft.png" alt="ZirvOS v1.5 Beta Theft Run 3D" width="100%"/> | <img src="site/screenshots/settings-about.png" alt="ZirvOS v1.5 Beta About" width="100%"/> |

</details>

---

## Architecture & Data Flow

<p align="center">
  <img src="docs/assets/architecture-flow.svg" alt="ZirvOS Architecture and Data Flow" width="100%"/>
</p>

<details>
<summary><b>Inspect Boot Sequence &amp; Workspace Crate Map (Mermaid Graph)</b></summary>

```mermaid
flowchart LR
    UEFI["UEFI Firmware<br/>(OVMF / Bare-Metal)"] --> BOOT["BOOTX64.EFI<br/>crates/zirvos-boot"]
    BOOT -->|"64 TiB HHDM + GOP + ACPI"| KERN["ZIRVIUM.ELF (Ring-0)<br/>crates/zirvos-kernel"]
    KERN -->|"Shared ABI"| ABI["zirvos-abi<br/>Syscalls &amp; BootInfo"]
    KERN -->|"Capability Verifier"| INIT["INIT.ELF<br/>crates/zirvos-init"]
    KERN -->|"Zero-Copy VMO + IPC"| UI["ZIRVUI.ELF (Default)<br/>crates/zirv-ui"]
    KERN -->|"Fallback Shell"| SH["ZIRVSHELL.ELF<br/>crates/zirv-shell"]
    UI --> SDK["zirv-sdk<br/>Centralized App SDK"]
    SDK --> FLUX["zirv-flux<br/>Crystal Glass Compositor"]
    UI --> FLUX
    UI --> Z3D["zirv-3d<br/>Zirv3D v2.0 PBR Engine"]
    UI --> SH
```

| Crate | Binary / Lib | Purpose |
| :--- | :---: | :--- |
| [`crates/zirvos-abi`](crates/zirvos-abi) | `lib` | Non-POSIX capability handles, syscalls, IPC &amp; UEFI boot protocol structs |
| [`crates/zirvos-boot`](crates/zirvos-boot) | `BOOTX64.EFI` | Pure-Rust UEFI bootloader (`1 GiB`/`2 MiB` 64 TiB direct-map paging, sealed rootfs &amp; ELF loader) |
| [`crates/zirvos-kernel`](crates/zirvos-kernel) | `ZIRVIUM.ELF` | SMP hybrid kernel, SMAP/SMEP/UMIP, ZirvFS v2.0 AEAD + exFAT + tmpfs, ZirvNet v1.0, USB xHCI + Intel I2C-HID + PCIe drivers |
| [`crates/zirvos-init`](crates/zirvos-init) | `INIT.ELF` | Ring-3 capability, IPC channel, and pipe bootstrap verifier |
| [`crates/zirv-shell`](crates/zirv-shell) | `ZIRVSHELL.ELF` + `lib` | Non-POSIX structured command &amp; native kernel `Pipe` terminal engine |
| [`crates/zirv-flux`](crates/zirv-flux) | `lib` | Ring-3 Crystal Glass compositor, `/etc/ui/theme.conf` style engine, 9 procedural &amp; HD scenic wallpapers, dynamic cursors |
| [`crates/zirv-sdk`](crates/zirv-sdk) | `lib` | Centralized declarative `#![no_std]` app SDK (`Ui::hit_test` / `Ui::render` single-source layout &amp; semantic intents) |
| [`crates/zirv-3d`](crates/zirv-3d) | `lib` | Zirv3D v2.0 SSE2 PBR, 16×16 Hi-Z, procedural mipmap atlas, HDR Bloom &amp; Auto-DRS |
| [`crates/zirv-ui`](crates/zirv-ui) | `ZIRVUI.ELF` | Default desktop environment, live-resizing window manager, 17 built-in everyday apps &amp; 8-title game library |

</details>

---

## Live Build Telemetry

> Automatically synchronized with every release build &amp; code push via GitHub Actions.

<!-- ZIRVOS:LIVE_TELEMETRY_START -->
<p align="center"><img src="docs/assets/telemetry-strip.svg" alt="ZirvOS Live Build Telemetry" width="100%"/></p>

| Binary | Target | Subsystem | Release Size |
| :--- | :--- | :--- | ---: |
| `BOOTX64.EFI` | `x86_64-unknown-uefi` | Pure-Rust UEFI Bootloader (64 TiB 1G/2M Paging) | **11.5 KiB** |
| `ZIRVIUM.ELF` | `x86_64-unknown-none` | Zirvium Hybrid Kernel · ZirvNet v1.0 · Drivers | **1263.7 KiB** |
| `INIT.ELF` | `x86_64-unknown-none` | Ring-3 Capability & IPC Bootstrap Verifier | **29.4 KiB** |
| `ZIRVSHELL.ELF` | `x86_64-unknown-none` | Standalone Non-POSIX Structured Pipe Shell | **314.3 KiB** |
| `ZIRVUI.ELF` | `x86_64-unknown-none` | ZirvUI Desktop · ZirvFlux · Zirv3D v2.0 · Games | **1546.4 KiB** |
| **Total OS** | **5 Binaries (`v1.5-beta`)** | **`146` `.rs` files · `92,181` LOC · `0` external crates** | **3.09 MiB** |

> ⚡ **Latest Automated Build:** [`v1.5-beta`](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.5-beta) · Commit `bc36476` · Synced `2026-12-14` · [Download UEFI Disk Image & ESP Zip](https://github.com/gauthamnair2005/ZirvOS/releases/latest)
<!-- ZIRVOS:LIVE_TELEMETRY_END -->

---

## Explore Subsystems

Select any subsystem below to inspect its technical specifications.

<details open>
<summary><b>ZirvFlux Mica/Acrylic &amp; Crystal Glass, ZirvSDK &amp; ZirvUI Workstation (`v1.5 Beta`)</b> — Centralized UI Engine, Live Resize, Scenic Landscapes &amp; 17 Apps</summary>

- **Centralized File-Governed UI (`/etc/ui/theme.conf` + `crates/zirv-sdk`):** Every core app and third-party **ZirvSDK** app declares only content and semantic intent (`Tone`, `ButtonKind`) using single-source `Ui::hit_test` + `Ui::render`. ZirvOS centrally governs spacing, button sizes, glass strength, animations, and theme colors — press `Alt+R` to hot-reload live overrides from `/tmp/ui-theme.conf`.
- **Crystal Glass (`ZirvGlass`) Compositor &amp; Live Windowing:** Smooth anti-aliased rounded corners, pure transparent frosted glass on titlebars, outer window frames, taskbar, Start menu, and popups with minor white shine streaks and dynamic feathered white title glows, paired with calmer semi-frosted app content surfaces, a circular **Crystal Start Orb** on the taskbar (toggled via the **Windows / Super** key or `Esc`), 60 FPS integer cubic ease-out animations, **live 8-way edge &amp; corner window resizing** with dynamic resize cursors, and a connected 3-button **Minimize | Maximize/Restore | Close** titlebar pill (plus double-click titlebar, drag-to-unmaximize, and `Alt+X`).
- **Universal Keyboard `Tab` Navigation &amp; System-Wide Clipboard Manager:** Full keyboard-only desktop operation with luminous 2px focus rings (`Tab` / `Shift+Tab` / `Enter` across Desktop icons, Start Menu, and every **ZirvSDK** app); system-wide `Ctrl+C`, `Ctrl+X`, `Ctrl+V`, and `Ctrl+A` across **Notes**, **Terminal**, **Calculator**, and **Unit Converter**, plus a floating 8-slot Crystal Glass **Clipboard Manager** popup (`Alt+V` or `Ctrl+Shift+V`).
- **Pure-Black Boot Splash &amp; Dual-Orbital Buffer Progress Circle:** Seamless pitch-black `#000000` early-kernel and Ring-3 handoff featuring the sculpted geometric **ZirvOS Tri-Facet Crystal Core** emblem and signature dual-orbital buffer circle.
- **9 Curated Procedural Wallpapers (Light &amp; Dark Adaptive):** Includes 4 crisp **native-HD scenic natural landscapes** (**Pine Forest**, **River Valley**, **Lush Meadow**, **Alpine Lake** with true mirrored reflections) alongside **Crystal Prism**, **Aurora Veil**, **Sunset Horizon**, **Amethyst Silk**, and **Obsidian Wave** — switchable live via **Settings → Personalize** or `Alt+W`.
- **17 Everyday Apps &amp; 8-Title Game Library:** **ZirvWeb**, **ZirvOffice**, **App Store**, **Updates**, **Install OS**, **Files**, **Security**, **Settings**, **Task Manager**, **Notes**, **Calculator**, **Clock &amp; Stopwatch**, **Calendar**, **Unit Converter**, **Paint Studio**, **Terminal**, and **Games** (*Neon Velocity 3D*, *Theft Run 3D*, *Neon Snake*, *Brick Breaker*, *Prism Blocks*, *Crystal 2048*, *Cyber Pong*, *Mine Sweeper*).

</details>

<details>
<summary><b>Zirvium Kernel v1.5 Beta</b> — 64 TiB Memory, Native x86_64 NASM Core, Intel 10th-Gen+ iGPU, SMP &amp; Bare-Metal Input</summary>

- **Uncapped 64 TiB Memory Architecture:** 4-level x86_64 Higher-Half Direct Map (`HHDM_BASE = 0xFFFF_8000_0000_0000`) with `1 GiB` (`PDPE1GB`) / `2 MiB` huge pages, dedicated Uncacheable (`UC`) MMIO arena (`PML4[506]`), dedicated PAT Write-Combining GPU VRAM alias (`PML4[508]`), and dynamic kernel heap across `61 TiB`.
- **5 Native x86_64 NASM Assembly Core Modules (`crates/zirvos-kernel/asm/`):** Hand-written ELF64 assembly (`-Werror`, linked via `build.rs`) for SMAP-safe IDT/ISR trap stubs (`isr_trap.asm`), hardened `SYSCALL`/`o64 sysret` + `fxsave64`/`fxrstor64` context switching (`syscall_context.asm`), real-to-long-mode SMP AP wakeup (`ap_trampoline.asm`), fenced MMIO/DMA/`clflush`/atomic-PCI/TSC primitives (`hw_io.asm`), and a non-temporal `movnti` + `sfence` Write-Combining VRAM blitter (`fb_blit.asm`).
- **Native Intel 10th-Gen+ iGPU Driver (`intel_gpu.rs`):** Detects Intel Gen9.5 / Gen11 / Gen12 / Xe integrated GPUs (including **Comet Lake-U UHD 610 GT1**), reads PCI `GGC (0x50)` stolen VRAM + UMA floor to enable full **Crystal Glass** transparency on bare metal, configures PAT-WC VRAM, adds `PIPE_FRMCOUNT` hardware VBlank sync, and drives eDP PWM panel backlight.
- **Bare-Metal Input &amp; Platform Drivers:** Calibrated TSC microsecond/millisecond deadlines, **USB 3.x xHCI + HID** (1-level USB Hubs, live hot-plugging, shared `hid_parse.rs` report descriptor parser, `USBLEGSUP` BIOS handoff), **Intel LPSS DesignWare I2C-HID** touchpads (Mouse Emulation + PTP Selective Reporting + dual polling), hardened **PS/2 8042** keyboard/mouse (independent L/R modifiers, clean `0xAA` Left Shift release, lock repeat guards, full Numpad/ISO keys, `0xFF` touchpad reset recovery), **Intel HDA Audio**, **AHCI 1.x SATA DMA**, **VirtIO-GPU 1.0** + Bochs VBE + UEFI GOP, COM1 auto-probe UART, CMOS RTC, and `/run/boot.log` (`dmesg`).

</details>

<details>
<summary><b>ZirvFS v2.0 Filesystem</b> — Sealed Read-Only ISO Root, RAM tmpfs, exFAT, ChaCha20-Poly1305 AEAD &amp; CoW/VCS</summary>

- **Linux/Windows-Style Boot Layout (`zirvos.iso`):** Boots a SHA-256 Merkle-verified Read-Only **ZirvFS v2.0** root image at `/`, zero-wear volatile RAM `tmpfs` at `/tmp` &amp; `/run`, and persistent **ZirvFS v2.0** or **Microsoft exFAT** data drives under `/mnt/*`.
- **Persistent CoW, Built-in VCS &amp; Self-Healing:** 4-way atomic Uberblock ring, `ZIRVMET1` metadata persistence, Castagnoli **CRC32C** + **SHA-256**, O(1) commits/branches/rollbacks, `Mirror2` &amp; 3+1 XOR `Parity` self-healing, per-file WORM immutability, SSD wear leveling + TRIM, and HDD C-LOOK seek sorting.
- **RFC 8439 ChaCha20-Poly1305 AEAD Encryption:** Pure-Rust PBKDF2-HMAC-SHA256 volume encryption (`mkfs.zirvfs ... --encrypt`), plus `mkfs.exfat`, `mkfs.fat32`, UEFI GPT partitioning, and Boot-ESP guard.

</details>

<details>
<summary><b>ZirvNet v1.0 Network Stack</b> — Real Internet TCP/IP, DHCPv4, DNS, ICMP &amp; HTTP</summary>

- **Unified `NetDriver` Abstraction:** Plug-and-play kernel NIC support across **Intel E1000 / E1000e**, **VirtIO-Net**, and **Realtek RTL8139**.
- **Full Modular Protocol Stack (`crates/zirvos-kernel/src/zirvnet/`):**
  - **L2/L3:** Ethernet II framing, RFC 1071/768/793 checksums, 32-entry aging subnet-scoped **RFC 826 ARP** + Gratuitous ARP, IPv4 + **CIDR Longest-Prefix-Match Routing Table** + `lo0` loopback (`127.0.0.1`).
  - **Diagnostics &amp; Control:** **RFC 792 ICMP** Echo with microsecond RTT &amp; TTL tracking + Traceroute error decoding (`ping`, `traceroute`).
  - **Auto-Config &amp; Naming:** Full **RFC 2131 DHCPv4** state machine (`DISCOVER → OFFER → REQUEST → ACK → RELEASE`) and **RFC 1035 DNS** resolver with 32-entry TTL cache, CNAME/multi-A/PTR reverse lookups, and fallback servers (`1.1.1.1`).
  - **Transport &amp; Web:** Real **RFC 793 TCP** 3-way handshake, data streaming &amp; teardown (`tcpping`, live `http` GET verified against real servers like Cloudflare / `example.com`).

</details>

<details>
<summary><b>Zirv3D v2.0 Graphics Stack</b> — SSE2 PBR, VirtIO-GPU, Hi-Z &amp; HDR Bloom</summary>

- **Hardware Acceleration &amp; Low-Resource iGPU Tuning:** Inline-ASM **SSE2** span rasterizer &amp; vector math, **PAT-WC** burst VRAM blits, **VirtIO-GPU 1.0 PCI** driver (`-Gpu virtio` / `virtio-gl`), and automatic **iGPU UMA** detection.
- **AAA Rendering Pipeline (`#![no_std]`):** Cook-Torrance **PBR** lighting with up to **8 dynamic point lights**, L2-resident mipmapped procedural texture atlas, pure-integer perspective-correct textured rasterizer, and **16×16 Hierarchical Z (Hi-Z)** early occlusion culling.
- **Post-Processing &amp; Adaptive Performance:** Compact in-place **HDR Bloom**, **ACES filmic tone mapping**, **ZirvUpscale** reconstruction, and **Auto-DRS** dynamic resolution scaling with live FPS/triangle telemetry.

</details>

---

## ZirvShell Live Preview

<p align="center">
  <img src="docs/assets/zirvshell-demo.svg" alt="Animated ZirvShell Live Session" width="94%"/>
</p>

<details>
<summary><b>View ZirvShell Command Reference</b></summary>

| Category | Commands |
| :--- | :--- |
| **System &amp; Hardware** | `sys`, `dmesg`, `dev`, `gpu`, `mouse`, `disk`, `cap`, `pipe` |
| **ZirvNet Networking** | `net info`, `net dhcp`, `net release`, `arp`, `route`, `ping <host>`, `dns <host>`, `tcpping <host> <port>`, `http <host>` |
| **ZirvFS &amp; Disk Admin** | `mkfs.zirvfs`, `mkfs.fat32`, `format`, `part init\|list\|add`, `lsblk`, `blkid`, `df`, `mount`, `umount`, `fsck`, `wipefs`, `disk bench`, `fs info\|ls\|cat\|write\|commit\|branch\|checkout\|rollback\|scrub\|corrupt\|wear\|io\|mode\|redundancy` |
| **Object Store** | `store ls`, `store read <key>`, `store write <key> <val>` |

</details>

---

## Quick Start

<details open>
<summary><b>Windows (PowerShell + QEMU)</b></summary>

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
<summary><b>Linux / macOS (Bash + QEMU)</b></summary>

```bash
# Install Rust targets + NASM (stable toolchain, zero external crates)
rustup target add x86_64-unknown-uefi x86_64-unknown-none
# On Debian/Ubuntu: sudo apt install nasm dosfstools mtools zip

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
<summary><b>Boot Prebuilt Release (No Rust Toolchain Needed)</b></summary>

1. Download `zirvos-<version>-uefi.img.gz` (or `zirvos-<version>-esp.zip`) from the [**Latest GitHub Release**](https://github.com/gauthamnair2005/ZirvOS/releases/latest).
2. Verify integrity against `SHA256SUMS.txt`.
3. Decompress `zirvos-<version>-uefi.img.gz` and launch with QEMU + OVMF (or flash to a UEFI USB drive).

</details>

---

## Documentation, Website, Wiki & Security

| Resource | Web Portal | Markdown Source |
| :--- | :--- | :--- |
| **Official ZirvOS Website** | [**gauthamnair2005.github.io/ZirvOS**](https://gauthamnair2005.github.io/ZirvOS/) | [`site/`](site/) |
| **GitHub Wiki (14 Pages)** | [**ZirvOS Wiki**](https://github.com/gauthamnair2005/ZirvOS/wiki) | [`wiki/`](wiki/) |
| **Getting Started &amp; Troubleshooting** | [Web Getting Started](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=getting-started) | [`docs/getting-started.md`](docs/getting-started.md) |
| **User Guide** | [Web User Guide](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=user-guide) | [`docs/user-guide.md`](docs/user-guide.md) |
| **ZirvSDK &amp; Centralized UI Architecture** | [Web ZirvSDK Guide](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=zirvsdk-guide) | [`docs/zirvsdk-guide.md`](docs/zirvsdk-guide.md) |
| **ZirvFS v2.0 &amp; Disk Admin Manual** | [Web ZirvFS Manual](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=zirvfs-guide) | [`docs/zirvfs-guide.md`](docs/zirvfs-guide.md) |
| **ZirvNet v1.0 Networking Manual** | [Web ZirvNet Manual](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=zirvnet-guide) | [`docs/zirvnet-guide.md`](docs/zirvnet-guide.md) |
| **ZirvShell Command Reference** | [Web ZirvShell Reference](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=zirvshell-reference) | [`docs/zirvshell-reference.md`](docs/zirvshell-reference.md) |
| **Architecture &amp; Syscall ABI Reference** | [Web Architecture Reference](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=architecture-reference) | [`docs/architecture-reference.md`](docs/architecture-reference.md) |
| **Developer &amp; Kernel Engineering Manual** | [Web Developer Manual](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=developer-guide) | [`docs/developer-guide.md`](docs/developer-guide.md) |
| **Security Architecture &amp; Threat Model** | [Web Security Center](https://gauthamnair2005.github.io/ZirvOS/security.html) | [`docs/security-architecture.md`](docs/security-architecture.md) |
| **Security Policy &amp; Private Advisories** | [GitHub Security Tab](https://github.com/gauthamnair2005/ZirvOS/security) | [`SECURITY.md`](SECURITY.md) |
| **Contributing &amp; Code of Conduct** | [Contributor Guide](CONTRIBUTING.md) | [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md) |

---

## Automated Releases & Changelog

Every code push to `main` automatically runs [`.github/workflows/ci-release.yml`](.github/workflows/ci-release.yml):
1. **Cross-compiles** all 5 UEFI/ELF targets cleanly on `ubuntu-latest` (`--release`).
2. **Packages** a bootable 64 MiB FAT32 UEFI disk image (`.img.gz`), ready-to-run ESP archive (`.zip`), standalone binaries (`.tar.gz`), `build-manifest.json`, and `SHA256SUMS.txt`.
3. **Auto-versions &amp; publishes** a new SemVer GitHub Release (`patch` by default, `minor` on `feat:` / `[minor]`, `major` on `BREAKING CHANGE` / `[major]`; include `[skip release]` in commit messages to build without publishing).
4. **Auto-maintains this README** by regenerating `docs/assets/telemetry-strip.svg`, updating exact binary sizes &amp; codebase LOC, and appending the new release below.

<!-- ZIRVOS:RECENT_RELEASES_START -->
| Release | Date | Commit | Summary | Download |
| :--- | :--- | :---: | :--- | :---: |
| [`v1.5-beta`](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.5-beta) | `2026-12-13` | `7fd3040` | feat(ui,kernel): Mica/Acrylic UI overhaul, sliders, scrollbars, Games Hub, ACPI battery, UHD 610 HW GPU, screensaver & native UI scaling | [Assets](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.5-beta) |
| [`v1.4-beta`](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.4-beta) | `2026-12-13` | `48e1d2f` | feat(ui,sdk): Modern Metro default UI + separate Crystal Glass theme + pure content-only app engine | [Assets](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.4-beta) |
| [`v1.3-beta`](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.3-beta) | `2026-12-13` | `a53ce09` | feat(wireless,ui): fix RTL8723DE Wi-Fi WPA2-CCMP & BT SSP connect + Crystal Glass 2.0 UI revamp | [Assets](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.3-beta) |
| [`v1.2-beta`](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.2-beta) | `2026-12-13` | `8a7b0eb` | feat(v1.2): realtek RTL8723DE Wi-Fi/BT hardware bring-up, ELAN PS/2 fix, Android USB hotplug & v1.2 unification | [Assets](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.2-beta) |
| [`v1.1-beta`](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.1-beta) | `2026-12-12` | `fe41fb1` | feat(web,ver): global one-file version config, full-width asymmetric website UI & v1.0 Beta standardization | [Assets](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.1-beta) |
| [`v1.0-beta`](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.0-beta) | `2026-12-12` | `58225f6` | feat: ZirvOS v1.0 Beta - RTL8723DE Wi-Fi, USB Bluetooth, animated App Store, novice website, single-file site versioning | [Assets](https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.0-beta) |
<!-- ZIRVOS:RECENT_RELEASES_END -->

<details>
<summary><b>Manual / Local Release Controls</b></summary>

- **GitHub UI:** Go to **Actions → ZirvOS Build, Release &amp; README Sync → Run workflow** to trigger a manual `patch` / `minor` / `major` or prerelease build.
- **Local Windows helper:** Run `.\scripts\release.ps1 -Push -Bump minor -Message "feat: ..."` to verify locally, refresh README telemetry, commit, and push to trigger an automated release.
- **Weekly README Hygiene:** [`.github/workflows/readme-sync.yml`](.github/workflows/readme-sync.yml) keeps badges, codebase stats, and release tables synchronized automatically.

</details>
