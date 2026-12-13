# ZirvUI and Graphics Stack

ZirvOS `v1.5 Beta` features a zero-dependency, pure-Rust Ring-3 graphical stack built on **ZirvFlux** (always-on anti-aliased Mica/Acrylic &amp; Crystal Glass compositor + scenic wallpaper engine), **ZirvSDK** (centralized content-only declarative UI framework), **Zirv3D v2.0** (SSE2 SIMD PBR + always-on FXAA-Lite engine), and **ZirvUI** (default workstation desktop).

---

## 1. Adaptive 8×8 MSAA Boot Splash &amp; Analytic Polar-SDF Loader

Both the early kernel splash (`crates/zirvos-kernel/src/drivers/splash.rs`) and Ring-3 handoff splash (`crates/zirv-flux/src/splash.rs`) share identical pure-integer math on a `#000000` canvas with **64-byte PAT-WC GPU streaming blits**:
- Centered `124×124` purely geometric **ZirvOS Tri-Facet Crystal Core** emblem rendered with **Adaptive 8×8 (64-sample) MSAA**, optical facet depth shading, and smoothstep radial glow.
- Continuous per-pixel **Analytic Polar-SDF Dual-Orbital Progress Circle** (`0.01°` precision): smooth anti-aliased precision track, continuous tapered luminous comet arc with sub-pixel glowing head, counter-rotating inner arc, analytic SDF breathing diamond core, and bilinear anti-aliased boot status caption.

---

## 2. ZirvFlux Crystal Glass Compositor &amp; 9 Wallpapers (`crates/zirv-flux`)

- **File-Governed Design Language (`/etc/ui/theme.conf`):** Spacing, control heights, animation durations, Crystal Glass diffusion strength, default wallpaper, and semantic status colors are governed centrally and hot-reloadable via `Alt + R` (supporting live `/tmp/ui-theme.conf` overrides). See [[ZirvSDK and UI Architecture]].
- **Rounded Crystal Glass (`ZirvGlass`) Refraction:** Pre-computes a 2-pass blurred 1/4-resolution `frosted` backdrop VMO for O(1) per-pixel pure-transparent frosted glass on titlebars, outer window frames, taskbar, Start menu, and popups (with minor diagonal white shine tints, smooth anti-aliased rounded corners, dynamic feathered white title glows, and a circular **Crystal Start Orb**), paired with calmer less-transparent frosted app content surfaces, connected 3-button **Minimize | Maximize/Restore | Close** caption pills, and 60 FPS integer cubic ease-out animations.
- **9 Procedural Wallpapers (Light &amp; Dark Adaptive):**
  - **4 Native-HD Scenic Natural Landscapes (`scenic.rs`):** **Pine Forest**, **River Valley**, **Lush Meadow**, and **Alpine Lake** (with true pixel-mirrored mountain/sky reflections).
  - **5 Atmospheric &amp; Crystal Themes:** **Crystal Prism**, **Aurora Veil**, **Sunset Horizon**, **Amethyst Silk**, and **Obsidian Wave**.
- **Live 8-Way Window Resizing &amp; Maximize / Restore:** Grab any window edge, corner, or the bottom-right resize grip to resize live with dynamic hardware-style resize cursors (`↔`, `↕`, `⤡`, `⤢`); toggle edge-to-edge maximize/restore via the titlebar pill, titlebar double-click, drag-to-unmaximize, or `Alt + X`.
- **Universal Keyboard `Tab` Navigation &amp; Clipboard Manager (`crates/zirv-ui/src/clipboard.rs`):** Press **`Windows`/`Super`** to toggle the Start Menu, **`Tab` / `Shift + Tab` + `Enter`** to drive any Desktop icon, Start Menu tile, or **ZirvSDK** widget with luminous 2px focus rings, **`Ctrl+C` / `Ctrl+X` / `Ctrl+V` / `Ctrl+A`** across Notes, Terminal, Calculator, and Converter, and **`Alt + V`** (or `Ctrl+Shift+V`) to open the floating 8-slot Crystal Glass **Clipboard Manager** popup.
- **Native Bare-Metal Intel 10th-Gen+ iGPU Acceleration (`intel_gpu.rs`):** Reads PCI `GGC (0x50)` stolen VRAM + UMA floor on Intel Gen9.5 / Gen11 / Gen12 / Xe GPUs (including Comet Lake-U UHD 610 GT1) to unlock full Crystal Glass transparency on real laptops alongside PAT-WC `movnti` blitting, `PIPE_FRMCOUNT` hardware VBlank sync, and eDP PWM backlight control.

---

## 3. ZirvUI Workstation Applications (`crates/zirv-ui` + `crates/zirv-sdk`)

| App | Shortcut | Capabilities |
| :--- | :---: | :--- |
| **ZirvWeb Browser** | Start Menu | Native HTML5/CSS/ZirvJS web browser with TLS 1.3 and tabs |
| **ZirvOffice Suite** | Start Menu | Built-in **Write**, **Sheets**, and **Slides** productivity suite |
| **App Store** | Start Menu | Animated GitHub-backed `.zapp` package catalog &amp; one-click installs |
| **System Updates** | Start Menu | Stable / Beta / Nightly `.zupd` GitHub OTA &amp; LiveCD RAM updates |
| **Install OS** | Start Menu | Guided LiveCD installer to format &amp; install ZirvOS onto SATA/NVMe disks |
| **Files** | `Alt + F` | Clean 2-tab personal file manager (*My Files* &amp; *Saved Copies*) with live preview, save copy &amp; one-click restore |
| **Security** | `Alt + S` | Everyday safety status dashboard (*System Protection*, *Safe Storage*, *Safe Startup*) + **Run Safety Check** |
| **Settings** | `Alt + E` | *Personalize* (Modern Metro &amp; Crystal Glass, Light/Dark, 100%–140% UI scaling, 9 wallpapers, accents, fonts, cursors), *Display* (brightness slider, always-on AA), *Sound* (volume slider), *Power &amp; Saver* (ACPI battery &amp; screensavers), *Wi-Fi*, *Bluetooth*, *Network*, *Devices*, *Users &amp; System*, *About* |
| **Task Manager** | `Alt + M` | Unified ZirvSDK *Apps* (close open apps cleanly), *Performance* (live CPU/RAM/Network sparklines), and *Devices* |
| **Paint Studio** | `Alt + P` | Interactive drawing canvas with brush sizes, palette swatches &amp; clear action |
| **Calendar** | `Alt + C` | Interactive RTC-synced month calendar with today highlight &amp; month navigation |
| **Unit Converter** | `Alt + U` | Instant Temperature, Length, Weight, and Data size conversions |
| **Notes / Calculator / Clock** | — | Persistent saved notes, desktop calculator, live wall clock &amp; stopwatch |
| **Terminal** | `Alt + T` | Full embedded **ZirvShell** with native kernel pipes and command history |
| **Games Hub** | `Alt + G` | Redesigned 8-title console hub: *Neon Velocity 3D*, *Theft Run 3D*, *Neon Snake*, *Brick Breaker*, *Prism Blocks*, *Crystal 2048*, *Cyber Pong*, *Mine Sweeper* |

---

## 4. Zirv3D v2.0 Engine (`crates/zirv-3d`)

Pure-Rust `#![no_std]` graphics pipeline with inline-ASM **SSE2** span rasterizer &amp; vector math, Cook-Torrance **PBR** (8 dynamic point lights), `16×16` **Hi-Z** early occlusion, mipmapped procedural texture atlas, HDR Bloom + ACES tone mapping, **Auto-DRS**, and **PAT-WC** / **VirtIO-GPU 1.0** presentation.
