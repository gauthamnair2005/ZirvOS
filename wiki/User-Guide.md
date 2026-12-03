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
| **Graphics / VRAM** | UEFI GOP (`>= 16 MiB` opaque mode) | Bochs VBE (`128 MiB` VRAM) or **VirtIO-GPU 1.0** (`>= 32 MiB` enables frosted-glass transparency) |
| **Network** | Optional | Intel E1000 / E1000e, VirtIO-Net, or Realtek RTL8139 |
| **Audio** | Optional | Intel HDA (`intel-hda` + `hda-duplex`) |
| **Input** | PS/2 Keyboard &amp; Mouse | VirtIO 1.0 Absolute Tablet (`virtio-tablet-pci`) for seamless cursor tracking |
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
   gunzip zirvos-v0.3.0-uefi.img.gz
   ```

   ```powershell
   # Windows PowerShell integrity check
   Get-FileHash -Algorithm SHA256 .\zirvos-v0.3.0-uefi.img.gz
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
     -drive format=raw,file=zirvos-v0.3.0-uefi.img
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
3. **Graphical Bootsplash:** Displays the ZirvOS loading progress screen directly on the double-buffered framebuffer.
4. **Ring-3 Handoff (`INIT.ELF` → `ZIRVUI.ELF`):** Verifies Ring-3 capability handles, channels, and pipes, then launches the **ZirvUI** frosted-glass desktop environment. If `ZIRVUI.ELF` is absent from the ESP, ZirvOS automatically falls back to standalone `ZIRVSHELL.ELF`.

---

## 4. Mastering the ZirvUI Desktop Environment

### Desktop Icon Grid
- **Launch Apps:** Double-click any desktop icon (*Notes*, *Settings*, *Files*, *Terminal*, *Calculator*, *Games*, *Clock*, *Task Manager*).
- **Drag &amp; Arrange:** Click and drag icons anywhere on the desktop; they snap cleanly onto the desktop layout grid.
- **Desktop Context Menu:** Right-click empty desktop space to refresh icons, open **Settings**, launch **Terminal**, or toggle **Dark / Light Mode**.

### Frosted-Glass Start Menu
Click the **ZirvOS** button at the bottom-left of the taskbar:
- **Category Filters:** Filter apps by *All apps*, *Work*, *System*, or *Media*.
- **Quick Settings Shortcuts:** Jump directly to *Personalize*, *Sound*, or *Display*.
- **Power Actions:** Trigger clean ACPI **Restart** or **Shut down** from the bottom bar.

### Interactive Taskbar & System Tray
- **Window Switching &amp; Minimize:** Click a running app button on the taskbar to focus it, or click the active window's taskbar button (or `-` titlebar button) to minimize and restore it smoothly.
- **Pin, Unpin &amp; Reorder:** Right-click any taskbar item to **Pin** / **Unpin** or close it; drag taskbar buttons left or right to reorder them.
- **Audio Flyout:** Click the speaker icon in the system tray to open the quick Intel HDA volume slider (`-10`, `+10`, `Mute`, `Test`, or jump to *Sound settings*).
- **Network Indicator &amp; Clock:** Displays live ZirvNet online status and UTC date/time sourced directly from the CMOS RTC.

### Window Management
- **Move Windows:** Drag any window's frosted title bar.
- **Focus &amp; Layering:** Clicking any window brings it smoothly to the front of the compositor Z-order.
- **Transparency &amp; Themes:** Switch between **Dark Mode**, **Light Mode**, and **6 Accent Colors** live in *Settings → Personalize*. ZirvFlux automatically verifies GPU VRAM (`>= 32 MiB`) and double-buffering support before enabling frosted-glass transparency.

---

## 5. Built-in Applications Guide

### 🎮 Games Suite (Powered by Zirv3D v2.0 &amp; ZirvFlux)
Launch **Games** from the desktop or Start menu to open the console-style Game Hub:

1. **Neon Velocity 3D** — High-speed futuristic synth-highway 3D racer running on Zirv3D v2.0:
   - `A` / `D` or `←` / `→`: Steer lanes
   - `Space`: Activate Nitro Boost
   - `C`: Toggle Camera (*Chase* / *Hood*)
   - `Q`: Cycle **Zirv3D v2.0 Quality Preset** (*Ultra Native 100% + PBR*, *High*, *Balanced Auto-DRS*, *Performance*)
   - `B`: Toggle selective **HDR Bloom** + **ACES** post-processing
   - Live telemetry pill shows backend (`[SSE2+WC]` or `[VirGL]`), real-time **FPS**, triangle count, and active DRS scale %.
2. **Theft Run 3D** — Open-city 3D driving &amp; chase sandbox with dynamic minimap, wanted-level stars, and lit skyscraper shaders:
   - `W` / `S`: Accelerate / Brake &amp; Reverse
   - `A` / `D`: Steer
   - `E`: Enter / Jack / Exit nearby vehicle
   - `Space`: Nitro boost
   - `C` / `Q` / `B`: Camera, Quality Preset, Bloom toggle
3. **Neon Snake** — Crisp 2D arcade classic (`WASD` / Arrow keys).
4. **Brick Breaker** — High-FPS paddle-and-brick arcade game (`A`/`D` or mouse).

### ⚙️ Settings
- **Personalize:** Toggle **Dark / Light Mode**, pick from **6 Accent Colors**, and toggle ZirvFlux frosted-glass transparency.
- **Display:** Switch live hardware resolution (`800×600`, `1024×768`, `1280×720`, `1280×800`, `1440×900`, `1600×900`, `1920×1080`, `2560×1440`), refresh rate (`30`–`144 Hz`), software brightness (`40%`–`100%`), and **Smooth Sync (VSync)**, plus inspect the active **Zirv3D v2.0** GPU acceleration badges (`SSE2`, `PAT-WC`, `PBR + Hi-Z + ZirvUpscale Auto-DRS`, `VirtIO-GPU`).
- **Sound:** Inspect active Intel HDA controller (`48000 Hz`, `16-bit`, `2 ch`), adjust volume (`Volume -`, `Volume +`, quick presets `25%`, `50%`, `75%`, `100%`), toggle **Mute**, and play a clean bounded multi-note **Test sound** chime.
- **Network:** View real-time **ZirvNet v1.0** status (`eth0` driver, link speed, MAC, IPv4/mask, DHCP server &amp; lease timer, primary/fallback DNS, ARP/DNS/Route table sizes, packet/byte counters) and run 1-click diagnostics: **DHCP Renew**, **Ping GW**, **Ping 1.1.1.1**, and **DNS + TCP** (resolves `example.com` and verifies live TCP `:80` `SYN-ACK`).
- **Devices &amp; About:** Browse detected PCIe hardware, input/storage controllers, and Zirvium kernel build telemetry.

### 📈 Task Manager
- **Processes:** Lists every active Zirvium `Task` with ID, thread count, capability handle count, and state.
- **Performance:** Live scrolling sparkline graphs for **CPU %**, **Memory Usage**, and **Ethernet RX/TX packets**, plus uptime, display mode, audio status, and kernel thread/driver counts.
- **Devices:** Dual-column live inspector displaying all **Active Kernel Drivers** and enumerated **Hardware Bus Devices**.

### 📁 Files (`ZirvFS Explorer`), 📝 Notes, 🧮 Calculator, 🕒 Clock &amp; 💻 Terminal
- **Files - ZirvFS:** 3-tab desktop explorer powered directly by **ZirvFS v1.0**:
  - **Explorer:** Browse CoW objects with version badges, preview verified content, create new files, save new immutable revisions (`+ Save v+`), and take instant atomic snapshots.
  - **Versions:** Inspect whole-filesystem commits, create/switch branches (`main`, `dev`), click any commit to time-travel checkout, or click any file version to execute an O(1) CoW rollback.
  - **Health &amp; I/O:** Switch Media Optimizer (`HDD` / `SSD` / `Hybrid`) and Redundancy (`Mirror2` / `Parity` / `Single`) live, run **Scrub &amp; Heal**, trigger **Simulate Bit-Rot** to watch real self-healing, and monitor the 8-bucket SSD Wear-Leveling chart + HDD C-LOOK seek-reduction telemetry.
- **Notes:** Multi-line desktop notepad backed by versioned **ZirvFS** saves (`notes.txt` creates `v1, v2, v3...` automatically!).
- **Calculator:** Standard desktop calculator with keyboard &amp; button input.
- **Clock:** Live UTC wall clock with interactive Stopwatch.
- **Terminal:** Embedded **ZirvShell** window supporting full command history (`↑`/`↓`) and native kernel `Pipe` (`|`) pipelines.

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

### ZirvFS v1.0 Storage, CoW, Version Control & Self-Healing Commands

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
