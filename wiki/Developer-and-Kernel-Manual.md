# ZirvOS Developer & Kernel Engineering Manual

This manual documents the internal architecture, memory layout, capability ABI, syscall interface, driver traits, ZirvNet TCP/IP internals, ZirvFlux/Zirv3D v2.0 graphics pipelines, and CI/release workflows of **ZirvOS**.

---

## 1. Engineering Philosophy & Workspace Structure

ZirvOS is engineered from bare metal up under four strict invariants:

- **Pure Rust + Native x86_64 NASM Assembly Core (`#![no_std]`, Rust Edition 2021):** Zero C code and **zero external crates** in `Cargo.lock` (verified automatically by CI), paired with 5 focused hand-written x86_64 NASM ELF64 modules (`crates/zirvos-kernel/asm/*.asm`, assembled with `-Werror` via `build.rs`) for SMAP-safe ISR traps, `SYSCALL`/`o64 sysret` + `fxsave64`/`fxrstor64` context switches, SMP AP trampoline, fenced MMIO/DMA/PCI/TSC I/O, and `movnti` VRAM blitting.
- **Non-POSIX Capability Architecture:** Processes hold unforgeable generational `Handle` capabilities with explicit `Rights` bitmasks rather than ambient filesystem paths or integer file descriptors.
- **Zero-Copy VMO Data Paths:** Graphics framebuffers, 3D command buffers, and large shared buffers move between Ring-3 and Ring-0 via `Vmo` (`Virtual Memory Object`) mappings.
- **Deterministic Small Footprint:** All 5 compiled release binaries (`BOOTX64.EFI` + 4 ELF executables, including embedded fonts, vector icons, Zirv3D v2.0, ZirvNet v1.0, ZirvFS v2.0, 12 apps, and 8 games) total **~2.1 MiB**.

### Workspace Crate Layout

| Crate | Artifact | Target Triple | Linker Script | Responsibility |
| :--- | :--- | :--- | :--- | :--- |
| `crates/zirvos-abi` | `rlib` | shared | — | Shared `#![no_std]` ABI: `BootInfo`, `Handle`, `Rights`, `Status`, `Syscall`, IPC/GPU/Net/Audio/Store structs |
| `crates/zirvos-boot` | `BOOTX64.EFI` | `x86_64-unknown-uefi` | PE/COFF UEFI | UEFI firmware bridge, GOP framebuffer, 64 TiB 1G/2M paging, ELF staging |
| `crates/zirvos-kernel` | `ZIRVIUM.ELF` | `x86_64-unknown-none` | `crates/zirvos-kernel/linker.ld` | Higher-half Ring-0 hybrid kernel (`-C code-model=kernel`), MM, SMP, CSpace, ZirvNet, Drivers |
| `crates/zirvos-init` | `INIT.ELF` | `x86_64-unknown-none` | `crates/zirvos-init/linker.ld` | Ring-3 capability, channel, VMO, and pipe bootstrap verifier |
| `crates/zirv-shell` | `ZIRVSHELL.ELF` + `rlib` | `x86_64-unknown-none` | `crates/zirv-shell/linker.ld` | Non-POSIX command parser, kernel `Pipe` executor, Ring-3 syscall wrappers (`zirv_shell::sys`) |
| `crates/zirv-flux` | `rlib` | `x86_64-unknown-none` | — | Ring-3 Crystal Glass compositor, `/etc/ui/theme.conf` style tokens, 9 procedural &amp; HD scenic wallpapers, dynamic cursors |
| `crates/zirv-sdk` | `rlib` | `x86_64-unknown-none` | — | Centralized declarative `#![no_std]` UI SDK (`Ui::hit_test` + `Ui::render`, semantic tones, shared OS widgets) |
| `crates/zirv-3d` | `rlib` | `x86_64-unknown-none` | — | Zirv3D v2.0 SSE2 SIMD rasterizer, Cook-Torrance PBR, 16×16 Hi-Z, mipmap atlas, HDR Bloom &amp; Auto-DRS |
| `crates/zirv-ui` | `ZIRVUI.ELF` | `x86_64-unknown-none` | `crates/zirv-ui/linker.ld` | Default Ring-3 Desktop Environment, live-resizing Window Manager, 12 Everyday Apps &amp; 8-Title Game Library |

---

## 2. Build System, Linker Models & Asset Pipeline

### Compilation Flags per Target
Each binary uses explicit `RUSTFLAGS` to guarantee deterministic static placement without relying on a dynamic linker:

| Target | `RUSTFLAGS` | Base VMA (`ENTRY(_start)`) |
| :--- | :--- | :--- |
| `zirvos-boot` | *(empty)* | UEFI PE32+ relocatable |
| `zirvos-kernel` | `-C code-model=kernel -C relocation-model=static -C link-arg=-Tcrates/zirvos-kernel/linker.ld` | `0xFFFF_FFFF_8000_0000` (-2 GiB) |
| `zirvos-init` | `-C relocation-model=static -C link-arg=-Tcrates/zirvos-init/linker.ld` | `0x0000_0000_0040_0000` |
| `zirv-shell` | `-C relocation-model=static -C link-arg=-Tcrates/zirv-shell/linker.ld` | `0x0000_0000_0040_0000` |
| `zirv-ui` | `-C relocation-model=static -C link-arg=-Tcrates/zirv-ui/linker.ld` | `0x0000_0000_0040_0000` |

Every Ring-3 and kernel linker script defines three clean `PT_LOAD` program headers with strict W^X permissions:
- `text`: `FLAGS(5)` (`R | X`), placing `*(.text.boot)` first so `_start` is pinned at the entry page.
- `rodata`: `FLAGS(4)` (`R`).
- `data` + `bss`: `FLAGS(6)` (`R | W`).

### Pre-Rasterized Fonts & Vector Icon Pipeline
UI fonts (`assets/fonts/ui-regular.ttf`, `mono-regular.ttf`) and 15 vector SVG icons (`assets/icons/*.svg`) are pre-rasterized into compact binary atlases under `assets/generated/`:
- `font_ui_15.bin`, `font_ui_28.bin`, `font_mono_14.bin`
- `icons_12.bin`, `icons_18.bin`, `icons_28.bin`

These binaries are embedded directly via forward-slash `include_bytes!("../../../assets/generated/...")` so Linux/macOS CI builds require zero desktop GUI tools. To regenerate atlases after editing fonts or SVGs on Windows, run `.\scripts\build-assets.ps1`.

### Cross-Platform Build Commands
- **Windows:** `.\scripts\build.ps1 -Release [-RunQemu] [-Gpu std|virtio|virtio-gl] [-Accel auto|whpx|tcg] [-SyncReadme]`
- **Linux / CI:** `./scripts/build-ci.sh <tag> release` — compiles all 5 targets, builds `zirvos-<tag>-esp.zip`, `zirvos-<tag>-binaries.tar.gz`, a bootable 64 MiB FAT32 `zirvos-<tag>-uefi.img.gz` (using `mkfs.vfat` + `mtools`), `build-manifest.json`, and `SHA256SUMS.txt`.

---

## 3. UEFI Boot Protocol & 64-Bit Virtual Memory Map

### Canonical x86_64 Address Space Layout (`crates/zirvos-abi/src/lib.rs`)

```text
0xFFFF_FFFF_9002_0000  ── KERNEL_BOOT_STACK_TOP (64 KiB initial BSP stack)
0xFFFF_FFFF_8000_0000  ── KERNEL_IMAGE_BASE     (-2 GiB ZIRVIUM.ELF text/rodata/data/bss)
0xFFFF_C000_0000_0000  ── KERNEL_HEAP_BASE      (PML4[384..510], 63 TiB dynamic kernel heap arena)
0xFFFF_8000_0000_0000  ── HHDM_BASE             (PML4[256..384], 64 TiB Higher-Half Direct Map)
───────────────────────   Non-canonical hole    ───────────────────────────────────────────────────
0x0000_7FFF_FFFF_0000  ── USER_ADDR_MAX         (Strict syscall user-pointer validation ceiling)
0x0000_7000_0000_0000  ── USER_STACK_TOP        (Default 256 KiB Ring-3 task stack)
0x0000_0000_0040_0000  ── USER_VMA              (Ring-3 ELF image load address)
```

### Boot Handoff (`BootInfo`)
`zirvos-boot` constructs a validated `BootInfo` structure stamped with `BOOT_INFO_MAGIC`, containing:
- Physical memory map (`MemoryRegion` descriptors with `MemoryKind`),
- UEFI GOP `FramebufferInfo` (physical base, dimensions, stride, `PixelFormat`),
- ACPI RSDP physical address (for MADT SMP discovery and FADT power control),
- Physical slices (`ImageSliceInfo`) for `INIT.ELF`, `ZIRVUI.ELF`, and `ZIRVSHELL.ELF`.

During paging setup, `zirvos-boot` maps physical RAM into `HHDM_BASE` using `1 GiB` (`PDPE1GB`) huge pages whenever CPUID advertises support (falling back to `2 MiB` pages), supporting up to **64 TiB** of architectural physical memory (`HHDM_MAX_SIZE`).

---

## 4. CPU Bring-Up, Interrupts, SMP & Locking Discipline

### Architectural Initialization (`crates/zirvos-kernel/src/arch/`)
1. **CPU Features (`arch/mod.rs`):** Reads vendor/brand string, `MAXPHYADDR`, enables `FXSR`/`SSE2`, `EFER.NXE`, `CR4.SMEP`, and programs `MSR_IA32_PAT` with Write-Combining (`WC`) memory type for VRAM mappings.
2. **GDT, TSS &amp; PerCPU (`arch/gdt.rs`, `arch/percpu.rs`):** Installs Ring-0/Ring-3 code &amp; data segments, TSS with dedicated **`IST1` (Double Fault)** and **`IST2` (NMI)** stacks, and `MSR_GS_BASE` / `MSR_KERNEL_GS_BASE` for `SWAPGS` syscall stack switching.
3. **IDT &amp; APIC (`arch/idt.rs`, `arch/apic.rs`):** Registers 256-entry interrupt descriptor table, calibrates LAPIC timer at **250 Hz** (`4 ms` tick resolution), and brings up SMP Application Processors via pure-Rust `16→32→64-bit` **`INIT-SIPI-SIPI`** trampoline (`arch/smp.rs`).

### Locking Discipline (`crates/zirvos-kernel/src/sync/mod.rs`)
Kernel global subsystems are synchronized with `IrqSpinLock<T>` (disables local IRQs while holding the spinlock to prevent single-CPU IRQ deadlocks).

> **Critical Rule — Never Hold `IrqSpinLockGuard` Across Re-Entrant Calls:**  
> Rust extends temporary lock guards inside `if let` expressions until the end of the entire `if let` block! Always bind lock return values to a local `let` before matching:
>
> ```rust
> // CORRECT: lock guard drops immediately at semicolon
> let ev = ZIRVNET.lock().poll_rx_once(now_ns);
> if let RxEvent::Dhcp(msg) = ev {
>     apply_dhcp_lease(msg); // safe to re-acquire ZIRVNET.lock()
> }
>
> // DEADLOCK BUG (DO NOT DO THIS):
> // if let RxEvent::Dhcp(msg) = ZIRVNET.lock().poll_rx_once(now_ns) {
> //     apply_dhcp_lease(msg); // self-deadlock!
> // }
> ```

---

## 5. Non-POSIX Capability Model & Syscall ABI Reference

### Capability Handles & Rights (`crates/zirvos-abi/src/rights.rs`)
Every kernel object reference held by a Ring-3 task is a 32-bit `Handle`:
- **Bits `0..16`:** Slot index (`0..65535`) in the task's `HandleTable` (`CSpace`).
- **Bits `16..32`:** Non-zero generation tag (prevents use-after-close and ABA handle reuse).

Every syscall operating on a handle checks **both** `ObjectType` (`Task`, `Thread`, `Channel`, `Vmo`, `Port`, `Timer`, `Pipe`, `Irq`, `Mmio`) and the exact 11-bit `Rights` mask:

| Bit | Right | Meaning |
| :-: | :--- | :--- |
| `0` | `DUPLICATE` | Clone handle with equal or strictly attenuated rights |
| `1` | `TRANSFER` | Send handle to another task over a `Channel` |
| `2` | `READ` | Read bytes/messages from object |
| `3` | `WRITE` | Write bytes/messages into object |
| `4` | `MAP` | Map a `Vmo` into the task's `Vmar` |
| `5` | `EXECUTE` | Map a `Vmo` executable (excluded from `DEFAULT_VMO`!) |
| `6` | `WAIT` | Wait on or bind async `Signals` to a `Port` |
| `7` | `SIGNAL` | Assert/clear `USER_0`/`USER_1` signals |
| `8` | `MANAGE` | Lifecycle control (resize, arm timer, bind IRQ, terminate) |
| `9` | `INSPECT` | Query metadata and statistics |
| `10` | `HARDWARE` | Access MMIO / I/O ports (reserved for user-space drivers) |

### x86_64 `SYSCALL` Calling Convention (`crates/zirvos-kernel/src/syscall/mod.rs`)
- **Entry:** `syscall` instruction jumps to `zirvos_syscall_entry` (`MSR_LSTAR`), executes `swapgs`, switches to `gs:[0]` kernel stack, and clears `IF | TF | DF | AC` via `MSR_FMASK = 0x0004_0700`.
- **Arguments:** `rax` = Syscall number; `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9` = args `0..5`.
- **Return:** `rax` = `Status` (`0` = `Ok`, `-1..-17` = structured error); `rdx` = optional secondary `u64` result (bytes read/written, handle, fence ID, packed IPv4, etc.).
- **Buffer Safety:** Every pointer from Ring-3 is validated with `validate_user_range(ptr, len)` ensuring `ptr != 0`, no integer overflow, and `ptr + len <= USER_ADDR_MAX`.

### Complete Syscall Table (`crates/zirvos-abi/src/syscall.rs`)

| # | Syscall | Arguments (`a0..a5`) | Secondary Return (`rdx`) |
| :-: | :--- | :--- | :--- |
| `0` | `DebugWrite` | `(ptr, len)` | bytes written |
| `1` | `ClockMonotonic` | `()` | monotonic nanoseconds |
| `2` | `ThreadYield` | `()` | `0` |
| `3` | `ThreadSleep` | `(duration_ns)` | `0` |
| `4` | `ThreadExit` | `(exit_code)` | *(does not return)* |
| `5` | `TaskInfo` | `(out_taskinfo_ptr)` | `0` |
| `10` | `HandleClose` | `(handle)` | `0` |
| `11` | `HandleDuplicate` | `(handle, new_rights)` | new `Handle` |
| `20` | `ChannelCreate` | `(out_pair_ptr)` | `0` |
| `21` | `ChannelSend` | `(ch, data_ptr, data_len, handles_ptr, handle_count)` | `0` |
| `22` | `ChannelRecv` | `(ch, data_ptr, data_cap, handles_ptr, handle_cap, out_info_ptr)` | `0` |
| `30` | `VmoCreate` | `(size_bytes)` | new VMO `Handle` |
| `31` | `VmoRead` | `(vmo, offset, dst_ptr, len)` | bytes read |
| `32` | `VmoWrite` | `(vmo, offset, src_ptr, len)` | bytes written |
| `33` | `VmoMap` | `(vmo, vaddr_hint, offset, len, VmoMapFlags)` | mapped virtual address |
| `40` | `PortCreate` | `()` | new Port `Handle` |
| `41` | `PortBind` | `(port, target_handle, Signals, key)` | `0` |
| `42` | `PortWait` | `(port, out_packet_ptr, timeout_ns)` | `0` |
| `50` | `TimerCreate` | `()` | new Timer `Handle` |
| `51` | `TimerSet` | `(timer, deadline_ns)` | `0` |
| `60` | `PipeCreate` | `(out_pair_ptr, capacity_bytes)` | `0` |
| `61` | `PipeWrite` | `(pipe_tx, src_ptr, len)` | bytes written |
| `62` | `PipeRead` | `(pipe_rx, dst_ptr, cap)` | bytes read |
| `70` | `ConsoleReadKey` | `(out_key_ptr, blocking)` | `0` |
| `71` | `ConsoleClear` | `()` | `0` |
| `72` | `InputReadMouse` | `(out_mouse_ptr)` | `0` |
| `73` | `FbTakeover` | `(enable: 0\|1)` | `0` |
| `74` | `FbPresent` | `(vmo, x, y, width, height, src_stride_px)` | `0` |
| `80` | `SysInfo` | `(out_sysinfo_ptr)` | `0` |
| `81` | `RtcRead` | `(out_rtc_ptr)` | `0` |
| `82` | `ListDrivers` | `(out_ptr, max_count)` | count written |
| `83` | `ListDevices` | `(out_ptr, max_count)` | count written |
| `84` | `ListTasks` | `(out_ptr, max_count)` | count written |
| `85` | `ListDisks` | `(out_ptr, max_count)` | count written |
| `86` | `DiskReadSector` | `(disk_idx, lba, out_buf_ptr, buf_len)` | bytes read |
| `87` | `GpuInfo` | `(out_gpu_ptr)` | `0` |
| `88` | `DisplayListModes` | `(out_ptr, max_count)` | count written |
| `89` | `DisplaySetMode` | `(w, h, refresh_hz, vsync, brightness_pct)` | `0` |
| `90` | `StoreOp` | `(StoreOp, name_ptr, name_len, data_ptr, data_len, extra)` | bytes or count |
| `91` | `NetInfo` | `(out_netinfo_ptr)` | `0` |
| `92` | `NetOp` | `(NetOp 0..15, a1, a2, a3, a4)` | op-specific (`rtt_ms`, IPv4, count, bytes) |
| `93` | `AudioInfo` | `(out_audioinfo_ptr)` | `0` |
| `94` | `AudioOp` | `(AudioOp 0..3, a1, a2)` | `0` |
| `95` | `PowerControl` | `(PowerAction: 1=Reboot, 2=Shutdown)` | *(does not return)* |
| `96` | `GpuOp` | `(GpuOp: 0=QueryCaps, 1=Submit3D, 2=WaitFence, 3=Blit2D, ...)` | fence ID or bytes |
| `97` | `FsOp` | `(FsOp 0..19: Info, List, Read, Write, Commit, Branch, Checkout, Rollback, Scrub, WearStats, IoStats, ...)` | op-specific (bytes, version, commit ID, healed count) |

### Structured `Status` Codes (`crates/zirvos-abi/src/status.rs`)
`Ok (0)`, `Internal (-1)`, `InvalidArg (-2)`, `InvalidHandle (-3)`, `RightsViolation (-4)`, `WrongType (-5)`, `AccessDenied (-6)`, `OutOfMemory (-7)`, `NotFound (-8)`, `AlreadyExists (-9)`, `WouldBlock (-10)`, `PeerClosed (-11)`, `BufferTooSmall (-12)`, `BadState (-13)`, `TimedOut (-14)`, `NotSupported (-15)`, `BadAddress (-16)`, `OutOfRange (-17)`.

---

## 6. Kernel Driver Development Guide

All drivers live in `crates/zirvos-kernel/src/drivers/` and register metadata via `drivers::register(DriverInfo { name, category, domain, active })` so Task Manager and `sys drivers` reflect live state immediately.

### PCI/PCIe Enumeration (`drivers/pci.rs`)
`drivers::pci::init()` scans buses, performs real BAR size probing (writing `0xFFFF_FFFF` and masking address bits cleanly before restoring the original BAR), enables PCI Bus Mastering + Memory Space for DMA devices, and exposes helpers to locate devices by `(vendor_id, device_id)` or `(class, subclass)`.

### Adding a Network Driver (`drivers/net/mod.rs`)
ZirvNet talks exclusively through the `NetDriver` hardware abstraction trait (`e1000.rs`, `virtio_net.rs`, `rtl8139.rs`):

```rust
pub trait NetDriver {
    fn adapter_name(&self) -> &'static str;
    fn driver_name(&self) -> &'static str;
    fn mac_address(&self) -> [u8; 6];
    fn link_up(&self) -> bool;
    fn speed_mbps(&self) -> u32;
    fn send_frame(&mut self, frame: &[u8]) -> bool;
    fn poll_rx_frame(&mut self, out: &mut [u8]) -> Option<usize>;
}
```

To add a new NIC (e.g., Intel `igc` or Realtek `r8169`):
1. Implement `NetDriver` in `crates/zirvos-kernel/src/drivers/net/<driver>.rs`.
2. Add a variant to `ActiveNic` in `drivers/net/mod.rs` and probe it inside `drivers::net::probe_nic()`.
3. ZirvNet automatically handles Ethernet II, ARP, IPv4, DHCPv4, DNS, ICMP, and TCP with zero stack changes!

### Display, Audio & Storage Drivers
- **Display (`drivers/gpu.rs`, `drivers/virtio_gpu.rs`):** Probes VirtIO-GPU 1.0 PCI (`0x1AF4:0x1050` / `0x1040`+16), Bochs VBE Dispi (`0x1234:0x1111`), and UEFI GOP fallback; configures PAT-WC on VRAM pages and advertises `GpuAccelFlags` (`SSE2_SIMD`, `PAT_WC`, `VIRTIO_2D_DMA`, `VIRGL_3D_HW`, `IGPU_UMA`, `HI_Z_OCCLUSION`, `AUTO_DRS_UPSCALE`, `PBR_BLOOM_HDR`, `HW_MODESET`).
- **Audio (`drivers/audio.rs`):** Drives Intel HDA controllers via CORB/RIRB verb commands and Buffer Descriptor List (BDL) DMA ring buffers at `48 kHz / 16-bit / 2ch`, cleanly halting streams upon completion.
- **Storage (`drivers/ahci.rs`, `drivers/storage.rs`):** AHCI 1.x HBA port detection &amp; FIS DMA sector reads, plus automatic fallback to an in-memory Live-Media RAM Volume.

---

## 7. ZirvNet v1.0 Protocol Stack Internals

Located in `crates/zirvos-kernel/src/zirvnet/`:

| Module | RFC / Scope | Key Structures &amp; Limits |
| :--- | :--- | :--- |
| `eth.rs` | Ethernet II · RFC 1071/768/793 | Frame encode/decode, IPv4 &amp; pseudo-header UDP/TCP checksums |
| `arp.rs` | RFC 826 ARP + Gratuitous ARP | 32-entry aging `ArpTable` (`Reachable`, `Stale`, `Static`), subnet-scoped resolution |
| `ipv4.rs` | RFC 791 IPv4 + CIDR LPM | `RouteTable` with Longest-Prefix-Match lookup, `lo0` (`127.0.0.0/8`) loopback |
| `icmp.rs` | RFC 792 ICMPv4 | Echo Request/Reply auto-responder, microsecond RTT, Time Exceeded (11) &amp; Unreachable (3) for traceroute |
| `dhcp.rs` | RFC 2131 DHCPv4 | Full `DISCOVER → OFFER → REQUEST → ACK → RELEASE`, lease countdown &amp; option parsing |
| `dns.rs` | RFC 1035 DNS | 32-entry TTL `DnsCache`, CNAME + up to 4 A records, `PTR` (`in-addr.arpa`), fallback DNS (`1.1.1.1`) |
| `tcp.rs` | RFC 793 TCP | Ephemeral port pool (`49152..65000`), `SYN`/`SYN-ACK`/`ACK`/`PSH`/`FIN`/`RST`, `TcpProbe` &amp; `HttpGet` |
| `mod.rs` | Syscall Bridge (`NetOp 0..15`) | Coordinates `ActiveNic`, `ZIRVNET` lock, TX/RX polling, and statistics |

---

## 8. ZirvFS v1.0 Kernel Filesystem Internals

Located in `crates/zirvos-kernel/src/zirvfs/` and exposed via `Syscall::FsOp` (`crates/zirvos-abi/src/fs.rs`):

| Module | Role | Key Mechanisms |
| :--- | :--- | :--- |
| `checksum.rs` | Integrity &amp; Content Addressing | Castagnoli CRC32C (`0x82F63B78`) per 4 KiB block + FIPS 180-4 SHA-256 digests &amp; Merkle trees |
| `superblock.rs` | Atomic Crash Consistency | 4-way mirrored outer (`0, 1`) + inner (`N-2, N-1`) Uberblock ring rotating per `txg` |
| `cow.rs` | Copy-on-Write &amp; Platter Zones | 3-zone refcounted allocator (Outer Hot / Mid Replica / Inner Parity &amp; Cold), O(1) snapshots, batched TRIM |
| `wear.rs` | SSD &amp; Flash Wear Leveling | 64 KiB erase-group counters, Dynamic `min_wear` allocation, Static cold-block migration, WAF &amp; health % |
| `io_sched.rs` | HDD-Optimized I/O Scheduler | C-LOOK circular elevator LBA sorting, sequential extent coalescing, 64-slot block cache + adaptive read-ahead |
| `mod.rs` | Redundancy, VCS &amp; Syscalls | `Mirror2` cross-zone ditto blocks, `ParityRaidZ` 3+1 XOR stripe reconstruction, self-healing scrub, commits/branches/rollbacks, live mount/unmount |
| `tools.rs` | Drive Format, GPT &amp; Probe Tools | Boot-ESP guard, `mkfs.zirvfs`, spec-compliant `mkfs.fat32`, UEFI Protective MBR + Primary/Backup GPT (`crc32_ieee`), `blkid`/`lsblk` probing &amp; raw block bench (`FsOp 20..29`) |

### Storage Driver Integration (`drivers/storage.rs` &amp; `drivers/ahci.rs`)
- `AhciDisk` reads **ATA IDENTIFY Word 217** (Nominal Media Rotation Rate: `1` = SSD, `0x0401..=0xFFFE` = HDD RPM) and **Word 169 bit 0** (TRIM support) to auto-select `FsMediaProfile::HddRotational` or `FsMediaProfile::SsdFlash`.
- `WRITE DMA EXT (0x35)` and `FLUSH CACHE EXT (0xEA)` are enabled only on hardware disks carrying a valid `ZIRVFS1\0` signature, keeping foreign disks read-safe by default; when no ZirvFS SATA drive is attached, ZirvFS mounts automatically on `ramblk0` (`Hybrid` profile).

---

## 9. ZirvFlux & Zirv3D v2.0 Graphics Internals

### ZirvFlux Ring-3 Compositor (`crates/zirv-flux`)
- Allocates Ring-3 ARGB32 framebuffers backed by a kernel `Vmo` mapped into user space (`Syscall::VmoCreate` + `VmoMap`).
- Pre-blurs the desktop wallpaper at `1/4` resolution into a backdrop buffer so frosted-glass panels sample blurred pixels in **`O(1)`** time per pixel.
- Uses 64-bit paired-pixel horizontal span writes and tracks dirty bounding rectangles (`FbPresent` / `GpuOp::Blit2D`) so idle frames and cursor moves touch minimal VRAM bandwidth.

### Zirv3D v2.0 AAA Pipeline (`crates/zirv-3d`)
Designed for maximum FPS on both iGPUs and software/virtual GPUs with minimal RAM:
- **SSE2 Inline-ASM Acceleration (`simd.rs`, `math.rs`):** Hardware `sqrtss`, `rsqrtss`, 4-wide `Mat4` transforms, and 4-pixel-wide SIMD Z-buffered span rasterization.
- **Visibility Culling (`pipeline.rs`, `scene.rs`):** 6-plane frustum culling, distance-based `LodLevel` selection, and a **16×16 Hierarchical Early-Z (`Hi-Z`)** tile pyramid that skips occluded triangles before shading.
- **Materials &amp; Textures (`pbr.rs`, `texture.rs`):** Cook-Torrance microfacet PBR (albedo, metallic, roughness, Fresnel sky reflection) with up to **8 dynamic `PointLight`s** + compact **~176 KiB L2-cache-resident mipmapped procedural texture atlas** (`TexId`) rasterized with 16-pixel perspective-correct subdivision.
- **Post-Processing &amp; Auto-DRS (`postfx.rs`):** Adaptive Dynamic Resolution Scaling (`Auto-DRS`), FSR-style edge-directed sharpening (`ZirvUpscale`), `1/4`-resolution selective **HDR Bloom**, and **ACES Filmic Tone Mapping**.
- **Retained Command Buffer (`cmd.rs`):** `GpuCmdBuffer` batches draw calls into a VMO for VirtIO-GPU/VirGL offload via `Syscall::GpuOp(GpuOp::Submit3D)`.

---

## 9. Writing a New ZirvUI Application

Apps in `crates/zirv-ui/src/` render directly onto a ZirvFlux `Surface` inside a managed `Window`:

1. Create a new module `crates/zirv-ui/src/my_app.rs` defining your app state struct, `handle_key(&mut self, ev: KeyEvent)`, `handle_click(&mut self, rx: i32, ry: i32)`, and `render(&self, surf: &mut Surface, rect: Rect, theme: &Theme)`.
2. Call Ring-3 kernel services cleanly through `zirv_shell::sys` (e.g., `sys::sys_info()`, `sys::net_info()`, `sys::store_read(...)`, `sys::audio_op(...)`).
3. Register the app's `Window`, desktop icon metadata (`DESKTOP_APPS`), Start menu category, and dispatch arm in `crates/zirv-ui/src/main.rs`.
4. Build and test live: `.\scripts\build.ps1 -Release -RunQemu -Ram 4G -Smp 4`.

---

## 10. Debugging, Testing & Automated Release Engineering

- **Kernel Self-Tests (`crates/zirvos-kernel/src/selftest.rs`):** Exercises frame allocation, paging, capability attenuation, channels, VMOs, and pipes on boot.
- **Serial Diagnostics:** Use `kprintln!()` in Ring-0 or `zirv_shell::sys::debug_write()` in Ring-3; QEMU routes COM1 straight to `-serial stdio`.
- **GDB Debugging:** Append `-s -S` to QEMU flags, then connect with `gdb -ex "target remote :1234" target/x86_64-unknown-none/debug/zirvium`.
- **Automated Releases &amp; Site Sync:**
  - `.github/workflows/ci-release.yml` cross-compiles all 5 targets on pushes to `main`, creates a SemVer GitHub Release with `.img.gz` / `-esp.zip` / `SHA256SUMS.txt`, and refreshes `README.md` + `docs/assets/telemetry-strip.svg`.
  - `.github/workflows/security.yml` runs GitHub CodeQL (`rust`, `javascript-typescript`, `actions`) and enforces `0` external crates in `Cargo.lock`.
  - `.github/workflows/pages.yml` builds the interactive ZirvOS website + compiled docs via `scripts/build_site.py` and deploys directly to GitHub Pages.
