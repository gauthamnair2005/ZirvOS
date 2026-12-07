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
| `dmesg` | Prints Ring-0 boot &amp; hardware probe diagnostics captured in `/run/boot.log` (pipeable: `dmesg \| filter i2c`, `dmesg \| filter ps2`, `dmesg \| filter gpu`) |
| `dev` / `dev list` | Enumerates PCI/PCIe bus devices (BDF, Vendor:Device, class, bound driver) |
| `gpu` / `gpu info` | Active display adapter, resolution, VRAM, PAT-WC status, VirtIO-GPU &amp; Zirv3D acceleration flags |
| `audio` | Intel HDA controller status, sample rate, volume %, mute state |
| `mouse` | Pointer driver status (VirtIO Seamless Tablet vs PS/2) and live coordinates |
| `cap` / `cap demo` | Live Ring-3 capability test: creates `Channel` pair, attenuates rights via `HandleDuplicate`, verifies `RightsViolation` |
| `pipe` | Verifies kernel `Pipe` creation, write, read, and handle teardown |
| `clear` | Clears terminal output buffer |

---

## 3. Unified VFS, Disk, Partitioning & Volume Format Commands

All disk commands accept either numeric indices (`0`, `1`, `2`), names (`ramblk0`, `sata0`, `sata1`), or GPT partition specifiers (`sata0:p1`). Top-level VFS commands (`ls`, `cat`, `write`, `mkdir`, `rm`) route transparently across `/` (Sealed Read-Only ZirvFS), `/tmp` &amp; `/run` (RAM `tmpfs`), and `/mnt/*` (Persistent ZirvFS v2.0 or Microsoft exFAT).

| Command | Usage &amp; Options |
| :--- | :--- |
| **`ls` / `cat` / `write` / `mkdir` / `rm`** | `ls [/path]` · `cat <path>` · `write <path> <text>` · `mkdir <path>` · `rm <path>` across `/`, `/tmp`, `/run`, `/mnt/*` |
| **`lsblk`** | `lsblk` — Lists block devices, sizes, media type, RO/RW state, detected FS (`ZirvFS v2.0`, `ZirvFS2[ENC]`, `exFAT`, `FAT32`, `GPT`), mountpoint, labels, and partitions |
| **`blkid`** | `blkid [disk]` — Probes on-disk superblocks (ZirvFS v2 4-slot Uberblock count &amp; TXG, exFAT VBR, UEFI-ESP, FAT32/FAT16, GPT, MBR, Raw) |
| **`df`** | `df` — Displays ALL mounted filesystems (`/`, `/tmp`, `/run`, `/mnt/*`) with capacity, used/avail KiB, and security flags (`ro,sealed,verified`, `aead(open/locked)`) |
| **`mkfs.zirvfs`** | `mkfs.zirvfs <disk[:pN]> [label] [mirror2\|parity\|single] [hdd\|ssd\|hybrid] [--encrypt <pass>] [--ro] [--mount /mnt/name] [--nomount] [--force]` |
| **`mkfs.exfat`** | `mkfs.exfat <disk> [label] [--nomount] [--force]` — Formats volume as spec-compliant Microsoft **exFAT** (Main+Backup VBR, Boot Checksum, Allocation Bitmap, Up-Case Table) |
| **`mkfs.fat32`** / **`mkfs.vfat`** | `mkfs.fat32 <disk> [label] [--force]` — Formats volume with FAT32 VBR, FSInfo, Backup VBR, dual FATs, and root label |
| **`format`** / **`mkfs`** | `format <disk> <zirvfs\|exfat\|fat32\|wipe> ...` — Unified formatter |
| **`part`** / **`fdisk`** / **`gdisk`** | `part init <disk> [--force]` · `part list <disk>` · `part add <disk> <zirvfs\|efi\|fat32\|linux> <MiB\|all> [name]` |
| **`mount`** | `mount` (list all mounts) · `mount <disk> [/mnt/name] [--ro]` — Auto-detects &amp; mounts ZirvFS v2.0 or Microsoft exFAT |
| **`umount`** / **`unmount`** | `umount [/mnt/name]` — Flushes pending writes/Uberblocks and safely unmounts |
| **`fsck`** / **`fsck.zirvfs`** | `fsck` — Validates the 4-way Uberblock ring and performs a full CRC32C/SHA-256 self-healing scrub |
| **`wipefs`** | `wipefs <disk> [--force]` — Clears filesystem/partition signatures and Uberblocks |
| **`disk`** | `disk` (list) · `disk probe <disk>` · `disk bench <disk>` (4 KiB seq read MiB/s &amp; IOPS) |

---

## 4. ZirvFS v2.0 VCS, Encryption, WORM ACL & Security (`sec`) Commands

| Command | Description |
| :--- | :--- |
| `fs info` / `fs ls` / `fs cat` / `fs write` / `fs rm` / `fs mkdir` | Inspect volume flags (`PERSIST`, `AEAD`, `RO`), browse with ACL flags (`ries`), and CoW-write files |
| `fs lock` / `fs unlock <pass>` | Volatile-zeroize 256-bit AEAD master key and lock volume, or unlock via PBKDF2-HMAC-SHA256 verification |
| `fs protect <path> <ro\|immutable\|rw>` | Set per-file `READ_ONLY` or permanent `IMMUTABLE` (WORM) protection |
| `fs versions <path>` / `fs rollback <path> <ver>` | Inspect per-file immutable version history or perform O(1) CoW rollback |
| `fs commit <msg>` / `fs log` / `fs branch` / `fs checkout` | Persistent CoW snapshots (`ZIRVMET1`), branches &amp; time-travel |
| `fs scrub` / `fs corrupt <path>` / `fs wear` / `fs io` / `fs sync` | Bit-rot healing scrub, fault-injection, SSD wear &amp; HDD C-LOOK telemetry |
| `sec status` | Displays CPU HW controls (`SMEP`, `SMAP`, `NXE`, `UMIP`, `RDRAND`, `RDSEED`), AEAD crypto status, Sealed `/` RootFS Merkle hash, Boot-ESP guard &amp; violation counts |
| `sec audit` | Prints structured Ring-0 security audit log (`BOOT`, `CPU-HW`, `CRYPTO`, `STORAGE`, `VFS`, `CAP`) |
| `sec verify` | Live re-verification of RFC 8439 ChaCha20-Poly1305 AEAD vectors and Sealed `/` RootFS SHA-256 Merkle root |
| `sec random [bytes]` | Outputs cryptographically mixed bytes from the kernel `RDRAND`/`RDSEED`/`RDTSC` SHA-256 DRBG entropy pool |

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
