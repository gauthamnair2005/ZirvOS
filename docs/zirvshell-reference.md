# ZirvShell Command, Pipeline & Administration Reference

**ZirvShell** (`crates/zirv-shell/`) is ZirvOS's non-POSIX, structured Ring-3 command interpreter powering both the embedded **ZirvUI Terminal** app and the standalone `ZIRVSHELL.ELF` fallback console. Every command natively integrates with Zirvium kernel **Pipes (`|`)** for composable stream filtering and diagnostics.

---

## 1. Native Kernel Pipe Stages (`|`)

ZirvShell routes stdout of stage `N` through a real Ring-0 kernel `Pipe` object (`Syscall::PipeCreate`, 16 KiB ring buffer) into stage `N+1`:

| Filter / Stage | Syntax | Behavior |
| :--- | :--- | :--- |
| **`filter`** | `<cmd> \| filter <substring>` | Keeps lines containing `<substring>` (case-insensitive) |
| **`reject`** | `<cmd> \| reject <substring>` | Excludes lines containing `<substring>` |
| **`count`** | `<cmd> \| count` | Reports `lines`, `words`, and `bytes` of piped output |
| **`head`** | `<cmd> \| head [n]` | Outputs the first `n` lines (default `5`) |
| **`tail`** | `<cmd> \| tail [n]` | Outputs the last `n` lines (default `5`) |
| **`upper`** / **`lower`** | `<cmd> \| upper` | Converts stream text to uppercase or lowercase |
| **`echo`** | `echo <text>` | Emits literal text into a pipeline |

### Pipeline Examples
```text
zirv> dev list | filter virtio
zirv> lsblk | filter zirvfs | count
zirv> net info | upper
zirv> fs log | head 5
```

---

## 2. System, Hardware & Capability Commands

| Command | Description |
| :--- | :--- |
| `help` | Prints full categorized ZirvShell command summary |
| `sys` / `sys info` | Kernel version, CPU brand, SMP online cores, 64 TiB HHDM physical bits, RAM &amp; heap telemetry |
| `dev` / `dev list` | Enumerates PCI/PCIe bus devices (BDF, Vendor:Device, class, bound driver) |
| `gpu` / `gpu info` | Active display adapter, resolution, VRAM, PAT-WC status, VirtIO-GPU &amp; Zirv3D acceleration flags |
| `audio` | Intel HDA controller status, sample rate, volume %, mute state |
| `mouse` | Pointer driver status (VirtIO Seamless Tablet vs PS/2) and live coordinates |
| `cap` / `cap demo` | Live Ring-3 capability test: creates `Channel` pair, attenuates rights via `HandleDuplicate`, verifies `RightsViolation` |
| `pipe` | Verifies kernel `Pipe` creation, write, read, and handle teardown |
| `clear` | Clears terminal output buffer |

---

## 3. Disk, Partitioning & Volume Format Commands

All disk commands accept either numeric indices (`0`, `1`, `2`) or names (`ramblk0`, `sata0`, `sata1`, `/dev/sata1`).

| Command | Usage &amp; Options |
| :--- | :--- |
| **`lsblk`** | `lsblk` — Lists block devices, sizes, media type, RO/RW state, detected FS, mountpoint, labels, and GPT/MBR partitions |
| **`blkid`** | `blkid [disk]` — Probes on-disk superblocks (ZirvFS 4-slot Uberblock count &amp; TXG, UEFI-ESP, FAT32/FAT16, GPT, MBR, Raw) |
| **`df`** | `df` — Displays mounted `zirvfs://` capacity, usage, CoW shared blocks, redundancy, and wear health |
| **`mkfs.zirvfs`** | `mkfs.zirvfs <disk> [label] [none\|mirror\|parity] [auto\|ssd\|hdd] [--no-mount] [--force]` |
| **`mkfs.fat32`** / **`mkfs.vfat`** | `mkfs.fat32 <disk> [label] [--force]` — Formats volume with FAT32 VBR, FSInfo, Backup VBR, dual FATs, and root label |
| **`format`** / **`mkfs`** | `format <disk> <zirvfs\|fat32> ...` — Unified formatter dispatching to `mkfs.zirvfs` or `mkfs.fat32` |
| **`part`** / **`fdisk`** / **`gdisk`** | `part init <disk> [--force]` · `part list <disk>` · `part add <disk> <zirvfs\|efi\|fat32\|linux> <MiB\|all> [name]` |
| **`mount`** | `mount <disk> [mirror\|parity\|none] [auto\|ssd\|hdd]` — Live-mounts a ZirvFS volume at `zirvfs://` |
| **`umount`** / **`unmount`** | `umount` — Flushes and unmounts the active ZirvFS volume |
| **`fsck`** / **`fsck.zirvfs`** | `fsck` — Validates the 4-way Uberblock ring and performs a full CRC32C/SHA-256 self-healing scrub |
| **`wipefs`** | `wipefs <disk> [--full] [--force]` — Clears filesystem/partition signatures (or full disk zero-wipe with `--full`) |
| **`disk`** | `disk` (list) · `disk probe <disk>` · `disk bench <disk>` (4 KiB seq read MiB/s &amp; IOPS) · `disk wipe <disk>` |

---

## 4. ZirvFS Namespace, VCS, Integrity & Scheduler Commands

| Command | Description |
| :--- | :--- |
| `fs info` | Mounted volume summary, capacity, redundancy, optimizer, active branch/commit, TXG, Merkle root |
| `fs ls` | Lists files &amp; directories with version counts, byte sizes, redundancy, and SHA-256 prefixes |
| `fs write <path> <text...>` | Creates or updates file via CoW, appending a new immutable version (`v1, v2, ...`) |
| `fs cat <path>` | Reads file with transparent CRC32C verification and auto-healing |
| `fs rm <path>` / `fs mkdir <dir>` | Removes file (enqueuing SSD TRIM reclaim) or creates directory |
| `fs history <path>` | Prints complete immutable version chain (`version`, `size`, `txg`, `sha256`) for `<path>` |
| `fs rollback <path> <ver>` | Non-destructively restores `<path>` to historical version `<ver>` via CoW |
| `fs commit <msg...>` | Captures an O(1) refcounted whole-FS snapshot with SHA-256 Merkle root |
| `fs log` / `fs branches` | Lists commit history or active CoW branches |
| `fs branch <name>` / `fs checkout <target>` | Creates a branch or atomically switches the filesystem to `<branch\|commit_id>` |
| `fs scrub` / `fs corrupt <path>` | Runs full integrity scrub or injects simulated bit-rot to verify self-healing |
| `fs wear` / `fs io` | Displays SSD erase-group wear histogram/WAF/TRIM or HDD C-LOOK seek-savings/cache/zone telemetry |
| `fs mode <hdd\|ssd\|hybrid>` | Switches live media I/O optimizer profile |
| `fs redundancy <single\|mirror\|parity>` | Switches live redundancy policy for subsequent writes |

---

## 5. ZirvNet Networking & Object Store Commands

| Command | Description |
| :--- | :--- |
| `net info` / `net dhcp` / `net release` | Inspects NIC/IPv4/lease state, acquires DHCPv4 lease, or releases current lease |
| `arp` / `route` | Displays 32-entry ARP table or CIDR LPM routing table |
| `ping <host>` / `traceroute <host>` | ICMPv4 echo probe or hop-by-hop route trace |
| `dns <host\|ip>` | RFC 1035 forward A lookup or PTR reverse lookup (uses 32-entry TTL cache) |
| `tcpping <host> [port]` | Measures real RFC 793 TCP 3-way handshake latency |
| `http <host> [path]` | Performs a live HTTP/1.1 GET request over TCP :80 |
| `store ls` / `store read <k>` / `store write <k> <v>` | Interacts with the legacy Ring-0 `store://` key-value object store |

---

## 6. Real-World Administration Recipes

### Provisioning a New 32 MiB SATA Drive with GPT + ZirvFS
```text
zirv> lsblk
zirv> part init sata1
zirv> part add sata1 zirvfs 16 corpdata
zirv> part add sata1 fat32 all exchange
zirv> part list sata1
zirv> mkfs.zirvfs sata1 satavault parity hdd
zirv> df
zirv> disk bench sata1
```

### Safe Branching & Rollback Workflow
```text
zirv> fs write config.ini mode=production
zirv> fs commit baseline production config
zirv> fs branch staging
zirv> fs checkout staging
zirv> fs write config.ini mode=experimental
zirv> fs rollback config.ini 1
zirv> fs checkout main
```
