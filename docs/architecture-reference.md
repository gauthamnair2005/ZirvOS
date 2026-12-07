# Zirvium Kernel, Boot Protocol & Syscall ABI Reference

This standalone architecture manual documents the **x86_64 UEFI boot handoff**, **64 TiB 4-level virtual memory map**, **SMP scheduler**, **generational capability model**, **complete `SYSCALL` ABI (`crates/zirvos-abi`)**, and **ZirvFlux / Zirv3D v2.0** graphics architecture.

---

## 1. Workspace Crate Topology (`0` External Crates)

| Crate | Artifact | Privilege | Responsibilities |
| :--- | :---: | :---: | :--- |
| `crates/zirvos-abi` | `lib` | Shared | `#[repr(C)]` BootInfo, `Handle`, `Rights`, `Status`, `Syscall`, `FsOp`, `NetOp`, `GpuOp`, `SecurityOp` |
| `crates/zirvos-boot` | `BOOTX64.EFI` | UEFI Ring-0 | PE32+ bootloader, `1 GiB`/`2 MiB` 64 TiB HHDM setup, GOP &amp; ACPI discovery, `\boot\zirvium.elf` + `\boot\rootfs.zirvfs` + SHA-256 Merkle seal loader |
| `crates/zirvos-kernel` | `ZIRVIUM.ELF` | Ring-0 | Frame allocator, 61 TiB heap, UC MMIO arena, SMP, xAPIC-UC/x2APIC, 250 Hz LAPIC, SMAP/SMEP/UMIP, ZirvFS v2.0 + exFAT + tmpfs, ZirvNet v1.0, USB xHCI + Intel I2C-HID + PCIe drivers |
| `crates/zirvos-init` | `INIT.ELF` | Ring-3 | Boot-time self-test verifying channels, rights attenuation, VMOs, and pipes (loaded from `/bin/init.elf`) |
| `crates/zirv-shell` | `ZIRVSHELL.ELF` + `lib` | Ring-3 | Non-POSIX structured command interpreter &amp; Ring-3 `sys` syscall wrappers (loaded from `/bin/zirvshell.elf`) |
| `crates/zirv-flux` | `lib` | Ring-3 | VMO-backed Crystal Glass compositor, `/etc/ui/theme.conf` style engine, 9 procedural &amp; HD scenic wallpapers, dynamic cursors, pure-black boot splash |
| `crates/zirv-sdk` | `lib` | Ring-3 | Centralized declarative `#![no_std]` application SDK (`Ui::hit_test` + `Ui::render` single-source layout &amp; semantic intents) |
| `crates/zirv-3d` | `lib` | Ring-3 | Inline-ASM SSE2 PBR rasterizer, 16×16 Hi-Z, mipmapped texture atlas, HDR Bloom, Auto-DRS |
| `crates/zirv-ui` | `ZIRVUI.ELF` | Ring-3 | Default desktop environment, live-resizing window manager, 12 built-in apps &amp; 8 games (loaded from `/bin/zirvui.elf`) |

---

## 2. Canonical 64-Bit Virtual Memory Map (`x86_64`)

```text
0xFFFF_FFFF_FFFF_FFFF ┐
                      │  ZIRVIUM.ELF Higher-Half Kernel (-2 GiB, .text RX / .rodata R / .data RW)
0xFFFF_FFFF_8000_0000 ┘
0xFFFF_FE00_0000_0000 ── Dedicated PAT Write-Combining (WC) GPU Linear VRAM Alias (PML4[508])
0xFFFF_FD00_0000_0000 ── Dedicated Uncacheable (UC: PCD|PWT|NX) Hardware MMIO Arena (PML4[506])
0xFFFF_C000_0000_0000 ── 61 TiB On-Demand Dynamic Kernel Heap Arena (PML4[384..506])
0xFFFF_8000_0000_0000 ── 64 TiB Higher-Half Direct Map (HHDM, 1 GiB PDPE1GB / 2 MiB huge pages)
      ...                Non-Canonical Hole
0x0000_7FFF_FFFF_0000 ── USER_ADDR_MAX (Strict Ring-3 syscall validation ceiling)
0x0000_0000_0040_0000 ── Ring-3 ELF User VMA (/bin/init.elf, /bin/zirvui.elf, /bin/zirvshell.elf)
0x0000_0000_0000_0000 ── Unmapped Null Guard Page
```

### UEFI Boot Protocol (`crates/zirvos-boot` → `zirvos-kernel`)
1. `BOOTX64.EFI` locates the UEFI GOP framebuffer (`width`, `height`, `stride`, pixel format) and ACPI RSDP pointer.
2. Reads `\boot\zirvium.elf`, `\boot\rootfs.zirvfs` (Read-Only ZirvFS v2.0 root image containing `/bin/*.elf`, `/etc/*`, `/usr/share/*`), and `\boot\rootfs.sha256` (Merkle seal) from the boot ISO/ESP into physical frames (with automatic fallback to legacy `EFI\ZIRVOS\*.ELF`).
3. Builds 4-level page tables mapping all physical RAM at `HHDM_BASE` (`0xFFFF_8000_0000_0000`) using `1 GiB` huge pages where `CPUID.80000001H:EDX.Page1GB` is set (falling back to `2 MiB`).
4. Calls `ExitBootServices()`, loads the new CR3, enables `EFER.NXE`, and jumps to higher-half `_start(boot_info_ptr)` passing a validated `BootInfo` (`BOOT_INFO_MAGIC`).

---

## 3. Native x86_64 NASM Core, SMP, Intel 10th-Gen+ iGPU & Bare-Metal Drivers

- **5 Hand-Written x86_64 NASM Assembly Core Modules (`crates/zirvos-kernel/asm/` + `build.rs`):** Assembled cleanly with `-f elf64 -Werror` and linked directly into `ZIRVIUM.ELF`:
  - `isr_trap.asm` — 256-vector IDT/ISR stubs with SMAP `RFLAGS.AC` clear (`cld; clac; lfence`), safe `swapgs`, and aligned Ring-0 trap frames.
  - `syscall_context.asm` — Hardened `SYSCALL`/`o64 sysret` fast path with canonical RIP guard, cooperative/preemptive context switching, `fxsave64`/`fxrstor64` FPU/SSE state persistence, and Ring-3 XMM scrubbing.
  - `ap_trampoline.asm` — Native 16-bit real → 32-bit protected → 64-bit long-mode SMP Application Processor bring-up trampoline paired with calibrated 10 ms / 200 µs Intel MP delays (`smp.rs`).
  - `hw_io.asm` — Fenced MMIO (`mmio_read/write`), cache-line DMA barriers (`clflush`), IRQ-atomic PCI `0xCF8`/`0xCFC` config I/O, serialized `lfence; rdtsc`, and port I/O primitives wired across `pci.rs`, `xhci.rs`, `i2c_hid.rs`, and `ahci.rs`.
  - `fb_blit.asm` — Non-temporal 64-byte `movnti` + `sfence` Write-Combining VRAM blitter accelerating `console.rs` and Ring-3 presentation.
- **ACPI MADT & Calibrated TSC Timing (`apic.rs`, `arch/mod.rs`):** Parses Local APIC (Type 0), Local x2APIC (Type 9), primary IOAPIC (`gsi_base == 0`, Type 1), 64-bit LAPIC overrides (Type 5), and ISA ISOs (Type 2). Maps LAPIC/IOAPIC strictly Uncacheable via `mm::map_mmio_uc()`, transparently supports **xAPIC-UC** and **x2APIC MSR (`0x800..0x83F`)**, calibrates the CPU TSC via PIT Ch.2 for lock-free microsecond/millisecond `Timeout` deadlines, and runs a **250 Hz (`4 ms`)** LAPIC timer with `CR4.SMEP`, `CR4.SMAP` (`STAC`/`CLAC`), and `CR4.UMIP`.
- **Native Intel 10th-Gen+ iGPU Driver (`intel_gpu.rs`, `gpu.rs`):** Identifies Intel Gen9.5 / Gen11 / Gen12 / Xe integrated GPUs (including Comet Lake-U **UHD 610 GT1** `8086:9B21`), reads PCI `GGC (0x50)` stolen VRAM (+ 256 MiB UMA floor) instead of 16 MiB `BAR0` `GTTMMADR` so **Crystal Glass** transparency runs natively on real laptops, maps PAT-WC VRAM, provides `PIPE_FRMCOUNT` hardware VBlank sync, and controls eDP PWM backlight (`0xC8250..0xC8258`).
- **Unified Bare-Metal Input Stack (`hid_parse.rs`, `keyboard.rs`, `mouse.rs`, `xhci.rs`, `i2c_hid.rs`):**
  - **PS/2 8042 (`keyboard.rs`, `mouse.rs`):** Port 1 clock enable, `0xF4` scanning, hardware `0xED` Caps/Num/Scroll Lock LEDs, independent Left/Right modifier tracking, clean `0xAA` Left Shift release, lock repeat guards, full Numpad + ISO `0x56` keys, `0xFF` touchpad reset recovery, calibrated millisecond timeouts, pre-`sti` drain, and hybrid polling.
  - **USB 3.x xHCI + HID (`xhci.rs`, `hid_parse.rs`):** PCI `0x0C:0x03:0x30`, `USBLEGSUP` BIOS handoff, 32/64-byte contexts (`CSZ`), Scratchpads, EP0 STALL recovery, 1-level USB Hub enumeration, live hot-plugging, shared `#![no_std]` HID Report Descriptor parser, and USB `SET_REPORT` LED sync.
  - **Intel LPSS DesignWare I2C-HID (`i2c_hid.rs`):** PCI `8086` `0x0C:0x80`, PCI D0 wake, LPSS reset release, Linux-compatible `IC_CON` (`0x65`/`0x63`), default Mouse Emulation preservation with PTP (`0x03`) + Selective Reporting (`0x55`/`0x57`/`0x58`) fallback, dual plain + `wInputRegister` polling, and full `[i2c]` diagnostics logged to `/run/boot.log` (`dmesg`).
  - **16550 UART Auto-Probe & `/run/boot.log` (`serial.rs`, `main.rs`):** Scratch-register (`COM1 + 7`) hardware probe cleanly disables COM1 polling on laptops without a physical serial port, while mirroring every `kprintln!` into `/run/boot.log` for on-screen `dmesg` inspection.

---

## 4. Capability System (`Handle`, `ObjectType`, `Rights`)

Every Ring-3 task owns an isolated `HandleTable` (CSpace). Kernel objects belong to one of 9 concrete types:
`Task (1)`, `Thread (2)`, `Channel (3)`, `Vmo (4)`, `Port (5)`, `Timer (6)`, `Pipe (7)`, `Irq (8)`, `Mmio (9)`.

- **32-Bit Generational Handle:** `(generation: u16 << 16) | (slot_index: u16)`. Closing a handle increments the slot's generation so dangling or replayed handles fail immediately with `Status::InvalidHandle (-3)`.
- **11 Rights Bits:** `DUPLICATE`, `TRANSFER`, `READ`, `WRITE`, `EXECUTE`, `MAP`, `SIGNAL`, `WAIT`, `MANAGE`, `INSPECT`, `HARDWARE`.
- **Monotonic Attenuation:** `HandleDuplicate` computes `new_rights = existing_rights & requested_rights` — rights can only stay equal or decrease.

---

## 5. Complete `SYSCALL` Calling Convention & Dispatch Table

### x86_64 Register ABI
- **Entry:** `rax` = Syscall number; `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9` = Arguments `0..5`.
- **Return:** `rax` = `Status` (`0 = Ok`, negative = error); `rdx` = optional secondary result (bytes transferred, count, handle, or timestamp).

| Number | Syscall | Category | Summary |
| :---: | :--- | :--- | :--- |
| `0` | `DebugWrite` | Core | Write UTF-8 bytes to serial/console |
| `1` | `ClockMonotonic` | Core | Monotonic kernel nanoseconds since boot |
| `2..=5` | `ThreadYield`, `ThreadSleep`, `ThreadExit`, `TaskInfo` | Core | Thread scheduling &amp; task introspection |
| `10..=11` | `HandleClose`, `HandleDuplicate` | CSpace | Close handle or duplicate with attenuated `Rights` |
| `20..=22` | `ChannelCreate`, `ChannelSend`, `ChannelRecv` | IPC | Message + capability handle passing (`<= 16 KiB`) |
| `30..=33` | `VmoCreate`, `VmoRead`, `VmoWrite`, `VmoMap` | Memory | Zero-copy shared virtual memory objects (`DEFAULT_VMO` non-exec) |
| `40..=42` | `PortCreate`, `PortBind`, `PortWait` | Async | Asynchronous kernel event ports |
| `50..=51` | `TimerCreate`, `TimerSet` | Timing | High-resolution kernel timers |
| `60..=62` | `PipeCreate`, `PipeWrite`, `PipeRead` | Streams | Capability-secured 16 KiB stream pipes for ZirvShell |
| `70..=74` | `ConsoleReadKey`, `ConsoleClear`, `InputReadMouse`, `FbTakeover`, `FbPresent` | UI / Input | Keyboard, VirtIO/PS2 mouse, and zero-copy VMO framebuffer blits |
| `80..=86` | `SysInfo`, `RtcRead`, `ListDrivers`, `ListDevices`, `ListTasks`, `ListDisks`, `DiskReadSector` | Hardware | Structured non-POSIX kernel &amp; PCIe/AHCI telemetry |
| `87..=89` | `GpuInfo`, `DisplayListModes`, `DisplaySetMode` | Display | Resolution, refresh rate, VSync, brightness, and transparency caps |
| `90` | `StoreOp` | Storage | Legacy typed `store://` key-value object store |
| `91..=92` | `NetInfo`, `NetOp` | ZirvNet | NIC state, DHCP, ICMP ping, DNS resolve, TCP ping, HTTP/1.1 GET |
| `93..=94` | `AudioInfo`, `AudioOp` | Audio | Intel HDA 48 kHz stereo mixer volume, mute, tone &amp; chime |
| `95` | `PowerControl` | Power | Clean ACPI Shutdown &amp; Reboot |
| `96` | `GpuOp` | Zirv3D | VirtIO-GPU / 3D command submission, fences &amp; 2D DMA blits |
| `97` | `FsOp` | ZirvFS / VFS | All 38 ZirvFS v2.0 CoW, VCS, AEAD encryption, WORM ACL, scrub, exFAT, GPT, FAT32 &amp; multi-mount VFS ops (`0..=37`) |
| `98` | `SecurityOp` | Security | Ring-0 security telemetry (`SMAP`/`SMEP`/`UMIP`/AEAD/RootFS Merkle), Audit Ring log, live RootFS re-verify &amp; DRBG CSPRNG (`0..=3`) |

---

## 6. ZirvFlux Compositor & Zirv3D v2.0 Graphics Stack

- **ZirvFlux (`crates/zirv-flux`):** Allocates VMO-backed `wallpaper`, `1/4-res frosted`, `scene`, and `present` surfaces. Clips every redraw to tight `DirtyRect` bounds and uses a `16×18` cursor patch restore path so pointer motion blits ~1 KiB instead of an 8 MiB full screen. Supports **Executive Light (default)** and **Executive Dark** modes with 6 corporate accents (`Navy`, `Slate`, `Forest`, `Teal`, `Amber`, `Burgundy`).
- **Zirv3D v2.0 (`crates/zirv-3d`):** `#![no_std]` software/hybrid 3D engine featuring inline-ASM SSE2 vector/span operations, Cook-Torrance PBR + 8 dynamic lights, `16×16` Hierarchical Z early occlusion, L2-resident mipmapped procedural textures, in-place HDR Bloom + ACES tone mapping, Auto-DRS, and PAT Write-Combining burst VRAM presentation.
