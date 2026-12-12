# ZirvOS User Guide

Welcome to the complete user manual for **ZirvOS** — a 100% pure-Rust, non-POSIX, capability-based x86_64 operating system powered by the **Zirvium Kernel**, **ZirvFlux Compositor**, **Zirv3D v2.0** graphics stack, **ZirvNet v1.0** TCP/IP stack, **ZirvShell**, and the **ZirvUI** desktop environment.

---

## 1. System Requirements & Supported Environments

ZirvOS boots on 64-bit UEFI (`x86_64`) systems and is tested primarily on QEMU Q35 virtual machines as well as bare-metal UEFI x86_64 hardware.

| Requirement | Minimum | Recommended |
| :--- | :--- | :--- |
| **CPU** | 64-bit x86_64 with SSE2, `SYSCALL`, `NX` | Multi-core x86_64 with `PDPE1GB` (1 GiB pages) &amp; `SMEP` |
| **Firmware** | UEFI x86_64 (OVMF `edk2-x86_64-code.fd`) | UEFI GOP 32bpp (`1920×1080` or `2560×1440`) |
| **RAM** | 512 MiB | 4 GiB – 8 GiB (architecturally supports up to **64 TiB**) |
| **Graphics / VRAM** | UEFI GOP (`>= 16 MiB` opaque mode) | Native **Intel 10th-Gen+ iGPU** (UHD 610 / Gen9.5–Xe), Bochs VBE (`128 MiB` VRAM), or **VirtIO-GPU 1.0** (`>= 32 MiB` enables Crystal Glass transparency) |
| **Network** | Optional | Intel E1000 / E1000e, VirtIO-Net, or Realtek RTL8139 |
| **Audio** | Optional | Intel HDA (`intel-hda` + `hda-duplex`) |
| **Input** | PS/2 Keyboard &amp; Mouse | USB 3.x xHCI Keyboard/Mouse/Hub, Intel LPSS I2C-HID Touchpad, or VirtIO Absolute Tablet (`virtio-tablet-pci`) |
| **Storage** | Live RAM Volume (zero disk needed) | AHCI 1.x SATA disk or UEFI FAT32 ESP volume |

---

## 2. Installing & Booting ZirvOS

### Option A: Boot a Prebuilt Official Release (No Rust Required)

Every code update publishes verified bootable images on [GitHub Releases](https://github.com/gauthamnair2005/ZirvOS/releases/latest).

1. **Download &amp; Verify Checksums**
   Download `zirvos-<version>-uefi.img.gz` (bootable 64 MiB FAT32 UEFI disk image) and `SHA256SUMS.txt`.

   ```bash
   # Linux / macOS integrity check
   sha256sum -c SHA256SUMS.txt
   gunzip zirvos-v1.0-beta-uefi.img.gz
   ```

   ```powershell
   # Windows PowerShell integrity check
   Get-FileHash -Algorithm SHA256 .\zirvos-v1.0-beta-uefi.img.gz
   ```

2. **Launch in QEMU (Linux / macOS)**

   ```bash
   # Standard High-VRAM Mode (1920x1080, 128 MiB VRAM, E1000e Internet, Intel HDA Audio)
   qemu-system-x86_64 \
     -machine q35 \
     -cpu qemu64,+smep,+pdpe1gb \
     -smp 4 -m 4G \
     -vga std -global VGA.vgamem_mb=128 \
     -netdev user,id=net0 -device e1000e,netdev=net0 \
     -device intel-hda -device hda-duplex \
     -device virtio-tablet-pci \
     -serial stdio \
     -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE.fd \
     -drive format=raw,file=zirvos-v1.0-beta-uefi.img
   ```

   > **KVM Acceleration on Linux:** Add `-enable-kvm -cpu host` for near-native 60–144 FPS performance in Zirv3D v2.0 games!

3. **Launch in QEMU (Windows)**
   Replace `/usr/share/OVMF/OVMF_CODE.fd` with `C:\Program Files\qemu\share\edk2-x86_64-code.fd` (or `D:\qemu\share\edk2-x86_64-code.fd`), and add `-accel whpx,kernel-irqchip=off` if Windows Hypervisor Platform is enabled (or `-accel tcg,thread=multi,tb-size=512` for software emulation).

### Option B: Build & Run from Source

1. **Prerequisites:**
   - Stable Rust toolchain (`rustc` + `cargo`) with bare-metal targets:
     ```bash
     rustup target add x86_64-unknown-uefi x86_64-unknown-none
     ```
   - **NASM (`2.15+`)** for assembling the 5 kernel x86_64 assembly modules (`D:\nasm\nasm.exe` or on `PATH`; `sudo apt install nasm` on Debian/Ubuntu).
   - QEMU (`qemu-system-x86_64`) + OVMF UEFI firmware.
   - Git `2.42+` (ZirvOS uses Git's native SHA-256 object format).

2. **Windows PowerShell Quick-Launch (`scripts/build.ps1`):**

   ```powershell
   # Build all 5 release targets (no QEMU)
   .\scripts\build.ps1 -Release

   # Standard VGA (128 MiB VRAM, auto-detects WHPX or multi-threaded TCG)
   .\scripts\build.ps1 -Release -RunQemu -Ram 4G -Smp 4 -VramMb 128

   # VirtIO-GPU 1.0 2D/3D hardware display backend
   .\scripts\build.ps1 -Release -RunQemu -Gpu virtio -Ram 4G -Smp 4

   # VirtIO-GPU with OpenGL VirGL host acceleration (requires SDL/GL QEMU build)
   .\scripts\build.ps1 -Release -RunQemu -Gpu virtio-gl -Ram 4G -Smp 4

   # Build and refresh local README telemetry & build-manifest.json
   .\scripts\build.ps1 -Release -SyncReadme
   ```

3. **Linux / macOS Build Script (`scripts/build-ci.sh`):**

   ```bash
   ./scripts/build-ci.sh dev release
   ls -lh build/dist/
   ```

### Option C: Bare-Metal UEFI USB Boot (Advanced)

> **Warning:** Double-check your target device path before writing raw disk images. Writing to the wrong block device will erase host data. Disable **UEFI Secure Boot** in firmware settings (pre-built ZirvOS images are currently unsigned).

1. Decompress `zirvos-<version>-uefi.img.gz` to `zirvos.img`.
2. Write `zirvos.img` to a spare USB flash drive (`dd if=zirvos.img of=/dev/sdX bs=4M status=progress conv=fsync` on Linux, or Rufus in DD mode on Windows), **or** format a FAT32 USB partition and extract `zirvos-<version>-esp.zip` directly so `/EFI/BOOT/BOOTX64.EFI` and `/EFI/ZIRVOS/*.ELF` exist at the root.
3. Boot from the USB entry in your UEFI Boot Menu.

---

## 3. Boot Sequence & First Launch

When ZirvOS powers on, it executes a 4-stage verified boot flow (mirrored on COM1 serial at `115200 8N1`):

1. **UEFI Bootloader (`BOOTX64.EFI`):** Queries UEFI GOP framebuffer &amp; memory map, sets up a 64 TiB Higher-Half Direct Map (`1 GiB`/`2 MiB` huge pages), loads `ZIRVIUM.ELF`, `INIT.ELF`, `ZIRVUI.ELF`, and `ZIRVSHELL.ELF`, and exits UEFI Boot Services.
2. **Zirvium Kernel Bring-up (`ZIRVIUM.ELF`):** Initializes physical/virtual memory, GDT/TSS/IDT, `SYSCALL`/`SYSRET`, 250 Hz LAPIC timer, SMP Application Processors (`INIT-SIPI-SIPI`), PCIe bus, GPU/VBE/VirtIO-GPU, Intel HDA Audio, AHCI storage, and **ZirvNet v1.0** (acquiring a DHCPv4 lease automatically on boot).
3. **Pure-Black Boot Splash:** Displays a clean pitch-black screen with only the centered geometric **ZirvOS Tri-Facet Crystal Core** emblem and the animated dual-orbital buffer progress circle, transitioning seamlessly into Ring-3 with zero flicker.
4. **Ring-3 Handoff (`INIT.ELF` → `ZIRVUI.ELF`):** Verifies Ring-3 capability handles, channels, and pipes, loads `/etc/ui/theme.conf`, and launches the **ZirvUI Crystal Glass** desktop environment. If `ZIRVUI.ELF` is absent, ZirvOS falls back to standalone `ZIRVSHELL.ELF`.

---

## 4. Mastering the ZirvUI Crystal Glass Desktop

### Desktop Icon Grid
- **Launch Apps:** Click any desktop icon (*Notes*, *Files*, *Calculator*, *Clock*, *Calendar*, *Converter*, *Task Manager*, *Settings*, *Terminal*, *Security*, *Paint Studio*, *Games*).
- **Drag &amp; Arrange:** Click and drag icons anywhere on the desktop; positions snap cleanly to the grid and save automatically.
- **Desktop Context Menu:** Right-click empty desktop space to refresh icons, sort A–Z, reset layout, show desktop, switch **Light / Dark Mode**, jump to **Next wallpaper**, or open **Personalize**.

### Crystal Glass Start Menu & System Tray
- **Circular Crystal Start Orb (bottom-left orb or `Esc`):** Opens the rounded transparent Start Menu — filter apps by *All apps*, *Work*, *System*, or *Create &amp; Play*; jump to *Personalize*, *Sound*, or *Display*; or trigger clean **Restart** / **Shut down** power transitions.
- **Interactive Taskbar:** Click running tabs to focus/minimize; right-click any tab to **Maximize / Restore**, **Minimize**, **Pin / Unpin**, or **Close**; drag taskbar tabs left or right to reorder them.
- **System Tray:** Quick **Audio Flyout** slider, live **Network** indicator, live **Clock &amp; Date** (with seconds heartbeat), and **Power** shortcut.

### Live Window Resizing & Maximize / Restore
- **Live 8-Way Resizing:** Grab any of the 4 window edges, 4 corners, or the subtle bottom-right crystal resize grip to resize any app live at 60 FPS — the pointer automatically switches to crisp directional resize cursors (`↔`, `↕`, `⤡`, `⤢`), and every **ZirvSDK** app reflows dynamically.
- **Maximize &amp; Restore Toggle:** Click the middle button of the connected 3-button Crystal Glass caption pill (**Minimize** | **Maximize / Restore** | **Close**), double-click any window's title bar, press **`Alt + X`**, or drag a maximized window's title bar downward to snap back to its saved windowed size.

### Nine Curated Wallpapers & Theme Customization
Open **Settings → Personalize** (or press `Alt + E`) to customize your desktop live:
- **Scenic Natural Landscapes (Native HD):** **Pine Forest**, **River Valley**, **Lush Meadow**, and **Alpine Lake** (with mirrored reflections) — each automatically adapts between bright daylight in Light Mode and starlit night/twilight in Dark Mode.
- **Atmospheric &amp; Crystal Themes:** **Crystal Prism**, **Aurora Veil**, **Sunset Horizon**, **Amethyst Silk**, and **Obsidian Wave**.
- **Themes &amp; Effects:** Switch **Light / Dark Mode** (`Alt + L`), pick from **6 Accent Colors**, cycle wallpapers (`Alt + W`), toggle **Crystal Glass**, or hot-reload `/etc/ui/theme.conf` (`Alt + R`).

### Universal Keyboard Navigation & System-Wide Clipboard Manager
- **Keyboard-First Desktop Navigation (`Tab` / `Shift + Tab`):** Every interactive element across the Desktop icon grid, Start Menu, and all **ZirvSDK** applications supports full keyboard focus cycling with a crisp 2px luminous Crystal Glass focus ring — press `Tab` / `Shift + Tab` (or Arrow keys on Desktop / Start Menu) to move focus and `Enter` or `Space` to activate, allowing 100% mouse-free operation on any machine.
- **System-Wide Clipboard (`Ctrl + C` / `Ctrl + X` / `Ctrl + V` / `Ctrl + A`):** Copy, Cut, Paste, and Select All work seamlessly across **Notes** (with visual accent highlight on Select All), **Terminal**, **Calculator**, and **Unit Converter**.
- **Floating Crystal Glass Clipboard Manager (`Alt + V` / `Ctrl + Shift + V`):** Stores up to **8 deduplicated history entries** (up to 1024 bytes each). Navigate history with `Up` / `Down` / `Tab` or pointer hover, press `Enter` (or click) to paste any saved clip into the active app, press `Delete` / `Backspace` to remove an entry, click **Clear All**, or press `Esc` to dismiss.

### Desktop Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Windows` / `Super` | Toggle the circular **Crystal Start Orb** Start Menu |
| `Tab` / `Shift + Tab` + `Enter` | Move luminous keyboard focus ring &amp; activate buttons/controls across Desktop, Start Menu, and all **ZirvSDK** apps |
| `Ctrl + C` / `Ctrl + X` / `Ctrl + V` / `Ctrl + A` | Copy, Cut, Paste, and Select All across Notes, Terminal, Calculator, and Converter |
| `Alt + V` / `Ctrl + Shift + V` | Toggle the floating 8-slot Crystal Glass **Clipboard Manager** popup |
| `Alt + L` | Toggle Light / Dark Mode |
| `Alt + W` | Cycle through all 9 wallpapers live |
| `Alt + X` | Toggle Maximize / Restore on the focused window |
| `Alt + R` | Hot-reload centralized theme tokens (`/etc/ui/theme.conf` &amp; `/tmp/ui-theme.conf`) |
| `Alt + E` / `Alt + F` / `Alt + S` | Open **Settings**, **Files**, or **Security** |
| `Alt + M` / `Alt + G` / `Alt + P` | Open **Task Manager**, **Games**, or **Paint Studio** |
| `Alt + C` / `Alt + U` / `Alt + T` | Open **Calendar**, **Unit Converter**, or **Terminal** |
| `Alt + Tab` / `Esc` | Cycle open windows / Close popups or toggle Start Menu |

---

## 5. Built-in Applications Guide (12 Everyday Apps + 8 Games)

### 🎮 Games Library (8 Built-in Titles)
Launch **Games** (`Alt + G`) to browse the 8-title library:
1. **Neon Velocity 3D** — High-speed synth-highway 3D racer (`A`/`D` steer, `Space` Nitro, `C` Camera, `Q` Quality, `B` Bloom).
2. **Theft Run 3D** — Open-city 3D driving &amp; pursuit sandbox (`WASD` drive, `E` enter/exit vehicle, `Space` Nitro).
3. **Neon Snake** — Glowing arcade snake (`WASD` / Arrows, `Space` pause, `R` restart).
4. **Brick Breaker** — Multi-tier reflex paddle game (Mouse or `A`/`D`).
5. **Prism Blocks** — Falling crystal block puzzle with landing ghost preview (`A`/`D` move, `W`/`↑` rotate, `Space` hard drop).
6. **Crystal 2048** — Luminous 4×4 sliding tile strategy puzzle (`WASD` / Arrows).
7. **Cyber Pong** — High-speed reflex rally duel vs. AI (Mouse Y or `W`/`S`).
8. **Mine Sweeper** — 12×9 logic puzzle with safe first click (Left-click dig, Right-click or `F` flag).

### Everyday System & Productivity Apps (Powered by ZirvSDK)
All everyday apps share the same calm Crystal Glass design language governed centrally by **ZirvSDK** ([ZirvSDK Guide](ZirvSDK-and-UI-Architecture)):
- **Files (`Alt + F`):** Clean 2-tab personal file browser (**My Files** and **Saved Copies**) — view documents, create new files, save copies, and restore previous versions in one click.
- **Security (`Alt + S`):** Simple, reassuring system protection dashboard showing System Protection, Safe Storage, and Safe Startup status with one-click **Run Safety Check**.
- **Settings (`Alt + E`):** 6 sections — **Personalize** (Light/Dark, 9-wallpaper visual gallery, 6 accents, Crystal Glass), **Display** (screen size, motion smoothness, brightness), **Sound**, **Network**, **Devices**, and **About**.
- **Task Manager (`Alt + M`):** **Apps** (view &amp; close running apps cleanly alongside background system services), **Performance** (live Processor, Memory, and Network sparkline charts + Computer Summary), and **Devices**.
- **Paint Studio (`Alt + P`):** Smooth interactive drawing canvas with brush sizes, color swatches, and Clear action.
- **Calendar (`Alt + C`):** Full interactive month calendar synced to the system clock with today highlight and month navigation.
- **Unit Converter (`Alt + U`):** Instant Temperature, Length, Weight, and Data size conversions.
- **Notes, Calculator, Clock &amp; Stopwatch, and Terminal (`Alt + T`):** Multi-line saved notepad, desktop calculator, live clock + stopwatch, and embedded **ZirvShell** terminal.

---

## 6. ZirvShell Command & Pipeline Reference

ZirvShell is a **non-POSIX** structured terminal engine. Pipelines (`|`) run over real Zirvium kernel `Pipe` capability handles (`Syscall::PipeCreate`, `PipeWrite`, `PipeRead`), supporting up to 8 chained stages and 16 KiB pipe buffers.

### System & Hardware Commands

| Command | Description |
| :--- | :--- |
| `help` / `?` | Display built-in command reference |
| `sys info` | Show Zirvium version, CPU model, physical/free RAM, 64 TiB arch ceiling, heap &amp; uptime |
| `sys clock` | Show CMOS RTC UTC wall-clock and monotonic nanoseconds since boot |
| `sys tasks` | List active Zirvium Tasks, thread counts, and capability handle counts |
| `sys drivers` | List registered In-Kernel &amp; Hybrid drivers and categories |
| `dmesg` | Print kernel Ring-0 boot &amp; hardware probe diagnostics from `/run/boot.log` (pipeable: `dmesg \| filter i2c`) |
| `sys reboot` / `sys shutdown` | Trigger hardware reboot or ACPI power-off |
| `dev list` | List enumerated PCI/PCIe devices (bus:slot.func, VID:DID, BAR0, bound driver) |
| `gpu info` | Inspect active GPU adapter, VRAM size, PAT-WC, SSE2, VirGL, UMA &amp; Zirv3D v2.0 capabilities |
| `gpu modes` | List supported hardware display modes |
| `gpu set <w> <h> [hz]` | Change display mode and refresh rate live from the terminal |
| `audio` / `audio vol <0-100>` / `audio mute` / `audio test` | Inspect Intel HDA mixer, set volume, toggle mute, or play test chime |
| `mouse info` | Inspect VirtIO-Tablet / PS/2 IntelliMouse pointer state |
| `disk list` | List AHCI SATA drives and Live-Media RAM volumes |
| `disk read <idx> <lba>` | Hex + ASCII dump of a 512-byte disk sector |

### ZirvNet v1.0 Networking Commands

| Command | Description |
| :--- | :--- |
| `net info` | Full interface status, link speed, MAC, IPv4/mask, gateway, DNS, DHCP lease &amp; RX/TX counters |
| `net dhcp` | Acquire or renew DHCPv4 lease (`DISCOVER → OFFER → REQUEST → ACK`) |
| `net release` | Send RFC 2131 `DHCPRELEASE` and unbind current lease |
| `net set <ip> <mask> <gw> [dns]` | Configure a static IPv4 interface and rebuild routing table |
| `ping <ip\|host> [count]` | Real RFC 792 ICMP Echo ping with TTL and microsecond RTT (auto-resolves hostnames via DNS) |
| `dns <host>` / `nslookup <host>` | RFC 1035 DNS A/CNAME lookup (displays TTL, server IP, cache hit, and RTT) |
| `dns ptr <ip>` | Reverse DNS `PTR` lookup via `in-addr.arpa` (e.g., `dns ptr 1.1.1.1` → `one.one.one.one`) |
| `dns cache` / `dns flush` | Inspect or flush the 32-entry DNS TTL cache |
| `arp` / `arp resolve <ip>` / `arp flush` | View RFC 826 ARP Neighbor Table, send live `Who-Has` probe, or flush dynamic entries |
| `route` | Display CIDR IPv4 Longest-Prefix-Match Routing Table (including `lo0` `127.0.0.0/8`) |
| `traceroute <ip\|host>` / `tracert` | Live incrementing-TTL ICMP route discovery |
| `tcpping <ip\|host> [port]` | Real RFC 793 TCP 3-way handshake (`SYN` → `SYN-ACK` / `RST`) with microsecond RTT |
| `http <host> [path]` / `curl` | Real HTTP/1.1 `GET` over ZirvNet TCP socket (e.g., `http example.com /`) |

### Disk Format, Partitioning & Volume Administration Tools

All disk commands accept either a numeric index (`0`, `1`, `2`) or a device name (`ramblk0`, `sata0`, `sata1`), and enforce an automatic **Boot-ESP Safety Guard** (refusing to overwrite the active UEFI boot drive unless `--force` is passed):

| Command | Description |
| :--- | :--- |
| `mkfs.zirvfs <disk> [label] [mirror2\|parity\|single] [hdd\|ssd\|hybrid] [--nomount] [--force]` | Format any block device as **ZirvFS v1.0** (writes 4-way mirrored Uberblock ring and live-mounts at `zirvfs://`) |
| `mkfs.fat32 <disk> [label] [--force]` | Format a drive as spec-compliant **FAT32** (VBR, Backup VBR, FSInfo, FAT1/FAT2 &amp; root volume label) |
| `format <disk> <zirvfs\|fat32\|wipe> [opts]` | Unified drive formatting command (`mkfs` alias supported) |
| `part init <disk> [--force]` | Initialize UEFI Protective MBR + Primary &amp; Backup GPT headers with IEEE CRC32 |
| `part add <disk> <zirvfs\|esp\|fat32\|linux> <size_mib\|all> [name]` | Append an aligned GPT partition entry (updates Primary &amp; Backup GPT CRCs) |
| `part list <disk>` | Display parsed GPT or MBR partitions (aliases: `fdisk`, `gdisk`) |
| `lsblk` | Tree view of all block devices, media/RPM/TRIM flags, detected FS, mountpoints &amp; partitions |
| `blkid [disk]` | Probe on-disk filesystem type, partition table, label, UUID/Merkle prefix &amp; valid Uberblock count |
| `df` | Display mounted ZirvFS volume size, used/free space, usage % &amp; CoW shared blocks |
| `mount <disk>` / `umount` | Live-mount an existing ZirvFS volume or safely flush &amp; unmount `zirvfs://` |
| `fsck` | Verify all 4 Uberblock slots + run full CRC32C &amp; replica/parity self-healing scrub (`fsck.zirvfs`) |
| `wipefs <disk> [--force]` | Securely wipe MBR, GPT &amp; ZirvFS superblock headers |
| `disk bench <disk>` / `disk probe [disk]` | Live sequential 4 KiB block-read throughput (`MiB/s`) &amp; IOPS benchmark or FS probe |

### ZirvFS v2.0 Storage, CoW, Version Control & Self-Healing Commands

| Command | Description |
| :--- | :--- |
| `fs info` | Show mounted volume, CoW capacity/shared blocks, TXG, active branch/commit, Merkle root, corruptions &amp; self-healed count |
| `fs ls [prefix]` | List ZirvFS files/dirs with latest version, version count, size, redundancy policy, and SHA-256 prefix |
| `fs cat <path>` / `fs write <path> <text>` / `fs rm <path>` / `fs mkdir <path>` | Read (with live CRC32C self-healing), CoW-write immutable `v+1`, remove from working tree, or create directory |
| `fs commit <msg>` / `fs log` | Create an O(1) refcounted atomic CoW snapshot commit or inspect commit history |
| `fs branch [name]` / `fs checkout <branch\|commit>` | List/create O(1) CoW branches or switch working tree to any branch or commit ID |
| `fs versions <path>` / `fs rollback <path> <ver>` | Inspect per-file version chain or O(1) CoW rollback to any historical version |
| `fs scrub` / `fs corrupt <path>` | Full cryptographic &amp; CRC32C self-healing scrub; inject raw disk bit-rot on a file's primary sector to test live recovery |
| `fs wear` / `fs io` | Inspect SSD dynamic/static wear-leveling, WAF &amp; TRIM stats, or HDD C-LOOK seek reduction, cache hit rate &amp; platter zones |
| `fs mode hdd\|ssd\|hybrid` / `fs redundancy mirror2\|parity\|single` / `fs sync` | Switch HDD/SSD media optimizer or redundancy policy live, or flush TXG &amp; Uberblock ring |

### Object Store (`store://`), Capabilities & Pipeline Stages

| Command / Stage | Description |
| :--- | :--- |
| `store list` | List all objects inside `store://` with type and byte size |
| `store read <key>` | Print contents of a stored object |
| `store write <key> <value>` | Create or overwrite an object in `store://` |
| `store delete <key>` | Delete an object from `store://` |
| `cap demo` | Run live Ring-3 capability handle duplication, rights attenuation, and channel IPC demo |
| `pipe test <text>` | Verify native kernel `Pipe` handle creation, write, read, and close |
| `filter <pattern>` / `reject <pattern>` | Case-insensitive line inclusion / exclusion pipeline filter |
| `count` | Count lines, words, and bytes arriving from the upstream pipe |
| `head [n]` / `tail [n]` | Keep first or last `n` lines (default 10) |
| `upper` / `lower` | Transform ASCII text case |
| `tee <key>` | Pass pipe stream through while saving a copy into `store://<key>` |

### Pipeline Examples

```text
# Find every Intel or VirtIO device on the PCIe bus and count matches
zirv> dev list | filter virtio | count

# Save current ZirvNet telemetry into the object store in uppercase
zirv> net info | upper | tee net_snapshot

# Inspect first 12 lines of an HTTP/1.1 response from Cloudflare/example.com
zirv> http example.com / | head 12
```

---

## 7. ZirvNet Real Internet Networking Guide

ZirvOS boots with a live internet-ready TCP/IP stack under QEMU user-mode networking (`-netdev user,id=net0 -device e1000e,netdev=net0` or `-device virtio-net-pci,netdev=net0`):

1. **Automatic Boot DHCP:** ZirvNet automatically negotiates a lease (`10.0.2.15/24`, gateway `10.0.2.2`, DNS `10.0.2.3`, fallback DNS `1.1.1.1`) and populates the CIDR routing table + ARP cache via Gratuitous ARP.
2. **Verify Real Connectivity:**
   ```text
   zirv> ping 1.1.1.1 3
   zirv> dns google.com
   zirv> dns ptr 1.1.1.1
   zirv> tcpping example.com 80
   zirv> http example.com /
   ```
3. **Switching NIC Drivers:** ZirvNet's `NetDriver` abstraction auto-binds **Intel E1000/E1000e**, **VirtIO-Net**, or **Realtek RTL8139** without any configuration changes.

---

## 8. Troubleshooting & FAQ

- **QEMU complains `OVMF UEFI firmware not found`:** Pass `-OvmfCode <path>` to `scripts/build.ps1`, or install `ovmf` (`sudo apt install ovmf` on Ubuntu/Debian; included with QEMU for Windows under `share\edk2-x86_64-code.fd`).
- **Low FPS in 3D Games on Windows:** Enable **Windows Hypervisor Platform** in *Turn Windows features on or off* so `build.ps1` automatically selects `-accel whpx,kernel-irqchip=off` instead of software TCG. In-game, press `Q` to select **Auto-DRS / Performance** or boot with `-Gpu virtio`.
- **Frosted Glass Transparency Disabled:** Ensure QEMU is launched with `-global VGA.vgamem_mb=128` (or `-Gpu virtio`). ZirvFlux intentionally disables blur transparency when dedicated VRAM is below `32 MiB`.
- **No Audio Output:** Verify QEMU includes `-device intel-hda -device hda-duplex`, open **Settings → Sound** (or the tray speaker icon), ensure Mute is off, and click **Test sound**.
- **ICMP Ping Fails Outside Local Subnet:** Some corporate firewalls or host OS configurations block unprivileged QEMU SLIRP ICMP sockets; try `dns google.com` and `tcpping example.com 80` / `http example.com /` (TCP/UDP through SLIRP always works without host raw-socket privileges).
- **Capturing Debug Logs:** All kernel, driver, and ZirvNet diagnostics print to COM1 (`-serial stdio`). Include the serial log when reporting issues.
