# ZirvOS (Zirvium Kernel + ZirvFlux + ZirvUI Desktop)

A modern, **non-POSIX, capability-based hybrid x86_64 operating system** written from scratch in **100% pure Rust** (zero external crate dependencies, zero C code).

## Architecture Overview

- **Zirvium Kernel v0.3** (`crates/zirvos-kernel` -> `ZIRVIUM.ELF`):
  - **Uncapped Architectural RAM Support**: 64 TiB 4-level x86_64 Higher-Half Direct Map (`HHDM_BASE` = `0xFFFF_8000_0000_0000`) with 1 GiB (`PDPE1GB`) / 2 MiB huge-page mapping, CPUID `MAXPHYADDR` detection, and an on-demand dynamically growing kernel heap across a 63 TiB virtual arena (`KERNEL_HEAP_BASE` = `0xFFFF_C000_0000_0000`).
  - **Multi-Core SMP & 250 Hz Preemptive Scheduler**: ACPI MADT CPU discovery + pure-Rust 16->32->64-bit `INIT-SIPI-SIPI` Application Processor bring-up with 4 ms LAPIC tick resolution for low-latency input and fluid rendering.
  - **Capability & Object Core**: Generational `HandleTable` (CSpace), `Channel`, `Pipe`, `Vmo` (zero-copy shared memory & Ring-3 graphics surfaces), `Port`, `Timer`, and non-POSIX `store://` Object Store.
  - **Generic & Hybrid Driver Set**: PCI/PCIe bus enumerator with real BAR size probing, **Intel E1000/E1000e**, **VirtIO-Net**, and **Realtek RTL8139** Ethernet NIC drivers + pure-Rust **Ethernet/ARP/IPv4/UDP/DHCPv4/ICMP/DNS** network stack, AHCI 1.x SATA DMA + Live-Media RAM Volume, Bochs VBE Dispi + UEFI GOP runtime modeset/refresh/brightness/VSync display driver (64 MiB dedicated VRAM, partial dirty-rect VRAM blitting), VirtIO 1.0 Seamless Absolute Tablet + PS/2 IntelliMouse, PS/2 Keyboard, COM1 UART, CMOS RTC, Graphical Bootsplash, and ACPI Power Control.
- **ZirvFlux Userspace Graphics Driver** (`crates/zirv-flux`):
  - Ring-3 VMO-backed compositor library delivering the **Transparent Theme**: low-resource pre-blurred 1/4-resolution frosted glass backdrop (`O(1)` per-pixel sampling), 64-bit paired-pixel fast span fills & blits, smooth vertical gradients, anti-aliased lines, radial light blooms, glossy specular highlights, soft drop shadows, luminous hover effects, and animated loading/welcome/power screens.
  - **Hardware Capability Gating**: Automatically detects dedicated VRAM (>= 32 MiB; 128 MiB default in QEMU) and 32bpp double-buffering via `GpuInfo.transparency_supported`, seamlessly falling back to crisp opaque rendering when hardware is unsupported.
  - **High-FPS Dirty-Rectangle & Direct-Viewport Engine**: Clipped partial-region compositing, zero-chrome direct game viewport fast path, and an instant `16x18` cursor patch restore path backed by lock-free 64-bit kernel VRAM burst blitting.
- **Zirv3D 3D Graphics API** (`crates/zirv-3d`):
  - Pure-Rust `#![no_std]` Z-buffered 3D rendering pipeline built on ZirvOS VMOs and **ZirvFlux**: `Vec3`/`Mat4` 3D math, 16-bit VMO Z-buffer, guard-band near-plane frustum clipping, pure-integer **Gouraud per-vertex shading & per-vertex fog**, **procedural illuminated skyscraper window shaders**, **depth-tested 3D radial light bloom billboards**, dynamic `2x`/`1x` resolution scaling, and rich 3D prefabs.
- **ZirvUI Desktop Environment** (`crates/zirv-ui` -> `ZIRVUI.ELF`, Default Boot Target):
  - Modern Ring-3 Desktop Environment & Window Manager powered by **ZirvFlux** & **Zirv3D**, anti-aliased **Inter** & **JetBrains Mono** typography, **Dark/Light Mode** + **6 Accent Colors**, and 15 generic vector icons (`assets/icons/*.svg`), featuring a frosted glass Start menu and interactive system tray.
  - Includes built-in apps: **Games** (**Neon Velocity 3D**, **Theft Run 3D**, **Neon Snake**, **Brick Breaker**), **Notes**, **Calculator**, **Clock & Stopwatch**, **Files**, unified **Settings** (*Personalize*, *Display*, *Network*, *Devices*, *About*), **Activity Monitor**, and **Terminal** (**ZirvShell** with `ping`).
- **ZirvShell** (`crates/zirv-shell` -> library + fallback `ZIRVSHELL.ELF`):
  - Non-POSIX structured command & native Zirvium `Pipe` (`|`) terminal app engine (`sys`, `dev`, `gpu`, `mouse`, `disk`, `store`, `cap`, `pipe`).

## Building & Running

```powershell
# Build all targets (UEFI bootloader, Zirvium kernel, init verifier, ZirvShell, ZirvFlux + ZirvUI)
.\scripts\build.ps1 -Release

# Boot interactively into ZirvUI Desktop with ZirvFlux + Zirv3D (8 GB RAM, 128 MiB VRAM, 8 CPUs, auto WHPX / multi-TCG)
.\scripts\build.ps1 -Release -RunQemu -Ram 8G -Smp 8 -VramMb 128
```
