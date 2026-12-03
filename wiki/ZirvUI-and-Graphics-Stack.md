# ZirvUI and Graphics Stack

ZirvOS features a zero-dependency Ring-3 graphical stack built on **ZirvFlux** (compositor &amp; theme engine), **Zirv3D v2.0** (SIMD PBR engine), and **ZirvUI** (default workstation desktop).

---

## 1. ZirvFlux Compositor & Executive Theme (`crates/zirv-flux`)

- **Revamped Brand Identity:** Unified **ZirvOS Architectural Monogram** rendered cleanly across early kernel bootsplash (`84px`), Welcome/Power screens, Taskbar Start button (`20px`), Start Menu header (`22px`), and Settings → About (`44px`).
- **Executive Light (Default) &amp; Dark Modes:** Switch instantaneously via `Alt + L` or **Settings → Personalize**. Includes 6 restrained corporate accents: **Navy**, **Slate**, **Forest**, **Teal**, **Amber**, and **Burgundy**.
- **Low-Resource High-FPS Compositing:** Pre-computes a 1/4-res blurred backdrop VMO once per theme/modeset, clips every frame to tight `DirtyRect` bounds, and restores a `16×18` cursor patch (~1 KiB blit) during pointer movement.

---

## 2. ZirvUI Workstation Applications (`crates/zirv-ui`)

| App | Capabilities |
| :--- | :--- |
| **Files - ZirvFS** | 3-tab Explorer, Version History/Branch Checkout/Rollback, and SSD Wear + HDD C-LOOK Health &amp; Scrub dashboard |
| **Task Manager** | Active Ring-3/Ring-0 tasks, real-time CPU/RAM/Network graphs, and PCIe hardware device list |
| **Settings** | Personalize (Light/Dark, 6 accents, glass toggle), Display (resolution/Hz/brightness/VSync), Sound (Intel HDA), Network, Devices, About |
| **Terminal** | Full embedded ZirvShell with native pipes and command history |
| **Notes / Calculator / Clock** | ZirvFS-backed versioned notes, desktop calculator, RTC world clock &amp; stopwatch |
| **Games Suite** | Zirv3D v2.0 interactive showcase titles (*Neon Velocity 3D*, *Theft Run 3D*, *Snake*, *Brick Breaker*) |

---

## 3. Zirv3D v2.0 Engine (`crates/zirv-3d`)

Pure-Rust `#![no_std]` graphics pipeline with inline-ASM **SSE2** span rasterizer &amp; vector math, Cook-Torrance **PBR** (8 dynamic point lights), `16×16` **Hi-Z** early occlusion, mipmapped procedural texture atlas, HDR Bloom + ACES tone mapping, **Auto-DRS**, and **PAT-WC** / **VirtIO-GPU 1.0** presentation.
