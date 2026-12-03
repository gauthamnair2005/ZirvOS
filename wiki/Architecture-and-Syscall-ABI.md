# Zirvium Kernel, Boot Protocol & Syscall ABI Reference

This standalone architecture manual documents the **x86_64 UEFI boot handoff**, **64 TiB 4-level virtual memory map**, **SMP scheduler**, **generational capability model**, **complete `SYSCALL` ABI (`crates/zirvos-abi`)**, and **ZirvFlux / Zirv3D v2.0** graphics architecture.

---

## 1. Workspace Crate Topology (`0` External Crates)

| Crate | Artifact | Privilege | Responsibilities |
| :--- | :---: | :---: | :--- |
| `crates/zirvos-abi` | `lib` | Shared | `#[repr(C)]` BootInfo, `Handle`, `Rights`, `Status`, `Syscall`, `FsOp`, `NetOp`, `GpuOp` |
| `crates/zirvos-boot` | `BOOTX64.EFI` | UEFI Ring-0 | PE32+ bootloader, `1 GiB`/`2 MiB` 64 TiB HHDM setup, GOP &amp; ACPI discovery, ELF loading |
| `crates/zirvos-kernel` | `ZIRVIUM.ELF` | Ring-0 | Frame allocator, 63 TiB heap, SMP, 250 Hz LAPIC, CSpace, ZirvFS v1.0, ZirvNet v1.0, PCIe drivers |
| `crates/zirvos-init` | `INIT.ELF` | Ring-3 | Boot-time self-test verifying channels, rights attenuation, VMOs, and pipes |
| `crates/zirv-shell` | `ZIRVSHELL.ELF` + `lib` | Ring-3 | Non-POSIX structured command interpreter &amp; Ring-3 `sys` syscall wrappers |
| `crates/zirv-flux` | `lib` | Ring-3 | VMO-backed ARGB32 compositor, Executive Light/Dark theme engine, dirty-rect blitter |
| `crates/zirv-3d` | `lib` | Ring-3 | Inline-ASM SSE2 PBR rasterizer, 16×16 Hi-Z, mipmapped texture atlas, HDR Bloom, Auto-DRS |
| `crates/zirv-ui` | `ZIRVUI.ELF` | Ring-3 | Default workstation desktop, window manager, Files (ZirvFS), Task Manager, Settings, Apps |

---

## 2. Canonical 64-Bit Virtual Memory Map (`x86_64`)

```text
0xFFFF_FFFF_FFFF_FFFF ┐
                      │  ZIRVIUM.ELF Higher-Half Kernel (-2 GiB, .text RX / .rodata R / .data RW)
0xFFFF_FFFF_8000_0000 ┘
0xFFFF_C000_0000_0000 ── 63 TiB On-Demand Dynamic Kernel Heap Arena
0xFFFF_8000_0000_0000 ── 64 TiB Higher-Half Direct Map (HHDM, 1 GiB PDPE1GB / 2 MiB huge pages)
      ...                Non-Canonical Hole
0x0000_7FFF_FFFF_0000 ── USER_ADDR_MAX (Strict Ring-3 syscall validation ceiling)
0x0000_0000_0040_0000 ── Ring-3 ELF User VMA (INIT.ELF / ZIRVUI.ELF / ZIRVSHELL.ELF)
0x0000_0000_0000_0000 ── Unmapped Null Guard Page
```

### UEFI Boot Protocol (`crates/zirvos-boot` → `zirvos-kernel`)
1. `BOOTX64.EFI` locates UEFI GOP framebuffer (`width`, `height`, `stride`, pixel format) and ACPI RSDP pointer.
2. Reads `EFI\ZIRVOS\ZIRVIUM.ELF`, `INIT.ELF`, `ZIRVUI.ELF`, and `ZIRVSHELL.ELF` from the ESP into physical frames.
3. Builds 4-level page tables mapping all physical RAM at `HHDM_BASE` (`0xFFFF_8000_0000_0000`) using `1 GiB` huge pages where `CPUID.80000001H:EDX.Page1GB` is set (falling back to `2 MiB`).
4. Calls `ExitBootServices()`, loads the new CR3, enables `EFER.NXE`, and jumps to higher-half `_start(boot_info_ptr)` passing a validated `BootInfo` (`BOOT_INFO_MAGIC`).

---

## 3. Multi-Core SMP & 250 Hz Preemptive Scheduler

- **ACPI MADT Discovery:** Parses Local APIC entries and I/O APIC descriptors in `crates/zirvos-kernel/src/arch/smp.rs`.
- **Pure-Rust AP Trampoline:** Copies a compact 16-bit real-mode → 32-bit protected-mode → 64-bit long-mode trampoline below 1 MiB and wakes every Application Processor via `INIT-SIPI-SIPI`.
- **Per-CPU State (`percpu.rs`):** Each core receives its own `GDT`, `TSS` (`IST1` = `#DF`, `IST2` = `#NMI`), kernel syscall stack, and `GS_BASE` pointer for `SWAPGS`.
- **LAPIC Preemption:** Calibrates the Local APIC timer against PIT/TSC and fires ticks at **250 Hz (`4 ms` quantum)** across online cores.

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
| `97` | `FsOp` | ZirvFS | All 30 ZirvFS CoW, VCS, scrub, wear, I/O, GPT, FAT32 &amp; format ops (`0..=29`) |

---

## 6. ZirvFlux Compositor & Zirv3D v2.0 Graphics Stack

- **ZirvFlux (`crates/zirv-flux`):** Allocates VMO-backed `wallpaper`, `1/4-res frosted`, `scene`, and `present` surfaces. Clips every redraw to tight `DirtyRect` bounds and uses a `16×18` cursor patch restore path so pointer motion blits ~1 KiB instead of an 8 MiB full screen. Supports **Executive Light (default)** and **Executive Dark** modes with 6 corporate accents (`Navy`, `Slate`, `Forest`, `Teal`, `Amber`, `Burgundy`).
- **Zirv3D v2.0 (`crates/zirv-3d`):** `#![no_std]` software/hybrid 3D engine featuring inline-ASM SSE2 vector/span operations, Cook-Torrance PBR + 8 dynamic lights, `16×16` Hierarchical Z early occlusion, L2-resident mipmapped procedural textures, in-place HDR Bloom + ACES tone mapping, Auto-DRS, and PAT Write-Combining burst VRAM presentation.
