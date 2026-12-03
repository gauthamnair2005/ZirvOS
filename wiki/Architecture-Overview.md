# Architecture Overview

ZirvOS is a **non-POSIX, capability-based hybrid x86_64 operating system** built from 8 pure-Rust crates (`0` external crates).

---

## 1. Workspace Crates & Compiled Footprint

| Crate | Output | Role |
| :--- | :---: | :--- |
| `crates/zirvos-abi` | `lib` | Shared `#[repr(C)]` BootInfo, `Handle`, `Rights`, `Status`, `Syscall`, `FsOp`, `NetOp`, `GpuOp` |
| `crates/zirvos-boot` | `BOOTX64.EFI` | Pure-Rust UEFI bootloader (`1 GiB`/`2 MiB` 64 TiB HHDM, GOP, ACPI, ELF loader) |
| `crates/zirvos-kernel` | `ZIRVIUM.ELF` | Ring-0 hybrid kernel: MM, SMP, 250 Hz LAPIC, CSpace, ZirvFS v1.0, ZirvNet v1.0, PCIe drivers |
| `crates/zirvos-init` | `INIT.ELF` | Ring-3 boot-time verifier for capabilities, IPC channels, VMOs, and pipes |
| `crates/zirv-shell` | `ZIRVSHELL.ELF` + `lib` | Non-POSIX structured command &amp; native kernel `Pipe` shell engine |
| `crates/zirv-flux` | `lib` | Ring-3 VMO-backed compositor, dirty-rect blitter, Executive Light/Dark theme engine |
| `crates/zirv-3d` | `lib` | Zirv3D v2.0 SSE2 PBR rasterizer, 16×16 Hi-Z, procedural mipmap atlas, HDR Bloom &amp; Auto-DRS |
| `crates/zirv-ui` | `ZIRVUI.ELF` | Default Ring-3 workstation desktop, window manager, Files (ZirvFS), Task Manager, Settings &amp; Apps |

---

## 2. Canonical 64-Bit Virtual Memory Map

| Address Range | Region | Properties |
| :--- | :--- | :--- |
| `0xFFFF_FFFF_8000_0000 – 0xFFFF_FFFF_FFFF_FFFF` | `ZIRVIUM.ELF` Higher-Half Kernel | `.text` (`R\|X`), `.rodata` (`R`), `.data/.bss` (`R\|W`, NX) |
| `0xFFFF_C000_0000_0000 – ...` | 63 TiB Dynamic Kernel Heap | Demand-grown non-executable slab/frame arena |
| `0xFFFF_8000_0000_0000 – ...` | 64 TiB Higher-Half Direct Map (HHDM) | `1 GiB` (`PDPE1GB`) / `2 MiB` huge pages |
| `0x0000_7FFF_FFFF_0000` | `USER_ADDR_MAX` | Strict validation ceiling for Ring-3 syscall pointers |
| `0x0000_0000_0040_0000 – ...` | Ring-3 ELF User VMA | Per-task isolated VMAR + non-executable stacks/VMOs |

---

## 3. Capabilities & Syscall ABI

- **Generational Handles:** 32-bit `Handle` = `(generation: u16 << 16) | index: u16` prevents ABA/stale handle reuse across all 9 kernel object types (`Task`, `Thread`, `Channel`, `Vmo`, `Port`, `Timer`, `Pipe`, `Irq`, `Mmio`).
- **11 Rights Bits:** `DUPLICATE`, `TRANSFER`, `READ`, `WRITE`, `EXECUTE`, `MAP`, `SIGNAL`, `WAIT`, `MANAGE`, `INSPECT`, `HARDWARE`. Rights can only be attenuated, never escalated.
- **x86_64 `SYSCALL` Convention:** `rax` = syscall number (`0..=97`, 46 defined variants), `rdi/rsi/rdx/r10/r8/r9` = arguments, `rax` = `Status`, `rdx` = optional secondary result.

For the complete syscall table, see [Architecture &amp; Syscall ABI Reference](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=architecture-reference).
