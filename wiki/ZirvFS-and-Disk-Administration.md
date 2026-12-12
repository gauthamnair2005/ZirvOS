# ZirvFS v2.0, Native exFAT, RAM tmpfs & Unified Multi-Mount VFS Manual

**ZirvFS v2.0** (`crates/zirvos-kernel/src/zirvfs/`) is ZirvOS's pure-Rust, zero-dependency, **truly on-disk persistent** Copy-on-Write (CoW) filesystem with built-in version control, **RFC 8439 ChaCha20-Poly1305 AEAD volume encryption**, sealed read-only ISO root verification, per-file WORM immutability, self-healing redundancy, SSD/HDD tuning, and a unified Linux/Windows-style VFS mount table supporting **RAM `tmpfs`** and native **Microsoft exFAT** drives.

---

## 1. Unified Multi-Mount VFS Architecture (`zirvfs/mod.rs`)

ZirvOS boots with a clean, immutable OS root paired with volatile RAM workspaces and persistent user data drives:

| Mountpoint | Filesystem | Backing Media | Mode &amp; Security | Purpose |
| :--- | :--- | :--- | :--- | :--- |
| **`/`** | `zirvfs-ro` | `\boot\rootfs.zirvfs` (OS ISO) | `ro,sealed,verified` | Sealed Read-Only OS Root (`/bin/*.elf`, `/etc/*`, `/usr/share/*`), SHA-256 Merkle verified at boot |
| **`/tmp`** | `tmpfs` | Kernel RAM (16 MiB quota) | `rw` (zero disk wear) | Volatile temporary files and scratch buffers |
| **`/run`** | `tmpfs` | Kernel RAM (4 MiB quota) | `rw` (zero disk wear) | Boot &amp; runtime system state (`/run/boot.info`) |
| **`/mnt/<drive>`** | `zirvfs` or `exfat` | AHCI SATA / GPT partition / `ramblk0` | `rw` (`aead` optional) | Persistent user storage auto-discovered at boot or mounted on demand |

---

## 2. ZirvFS v2.0 On-Disk Persistence & 4-Way Uberblock Ring (`superblock.rs`, `persist.rs`)

ZirvFS v2.0 persists **all directories, files, per-file ACL/WORM flags, immutable version chains, CoW extents, branches, and commits** to disk inside SHA-256-verified **`ZIRVMET1`** CoW metadata checkpoints anchored by the 4-way mirrored 256-byte v2 Uberblock ring (`0`, `1`, `N-2`, `N-1`). Volumes can be formatted on either whole raw disks (`sata0`) or individual UEFI GPT partitions (`sata0:p1`).

```text
Block 0          : Uberblock v2 Slot 0 (Outer Zone, CRC32C v1+v2, ZIRVMET1 pointer & KDF salt/tag)
Block 1          : Uberblock v2 Slot 1 (Outer Zone, CRC32C)
Block 2 .. K-1   : Outer Platter Zone  (Hot Data Extents + CoW ZIRVMET1 Metadata Checkpoints)
Block K .. M-1   : Mid Platter Zone    (Mirror2 Ditto Replicas)
Block M .. N-3   : Inner Platter Zone  (3+1 XOR Parity Stripes & Cold Archive)
Block N-2        : Uberblock v2 Slot 2 (Inner Zone, Mirror A, CRC32C)
Block N-1        : Uberblock v2 Slot 3 (Inner Zone, Mirror B, CRC32C)
```

### Pure-Rust ChaCha20-Poly1305 AEAD Encryption & WORM Immutability (`crypto.rs`, `volume.rs`)
- **Key Derivation:** Passphrases passed to `mkfs.zirvfs ... --encrypt <pass>` derive a 256-bit volume key via **RFC 8018 PBKDF2-HMAC-SHA256** (`2048` iterations) with a 128-bit random salt sampled from the kernel `RDRAND`/`RDSEED`/`RDTSC` SHA-256 DRBG pool.
- **2-Layer Protection:** Every 4 KiB block is sealed with **RFC 8439 ChaCha20-Poly1305 AEAD** using unique `(txg, block_id)` nonces and path/extent AAD **before** CRC32C + Mirror2 / 3+1 XOR Parity — allowing physical bit-rot healing without weakening cryptographic authentication.
- **Zeroize-on-Lock:** Running `fs lock` flushes dirty blocks and volatile-zeroizes the master key in RAM; locked volumes reject reads/writes with `Status::Locked` until `fs unlock <pass>` verifies the Uberblock's `key_check_tag`.
- **Per-File WORM Protection:** `fs protect <path> immutable` sets `FILE_FLAG_IMMUTABLE`, rejecting overwrites, rollbacks, and deletions (`Status::ReadOnly`).

---

## 3. Native Pure-Rust Microsoft exFAT Driver & Formatter (`exfat.rs`)

ZirvOS includes a spec-compliant pure-Rust **Microsoft exFAT** formatter (`mkfs.exfat`) and read/write filesystem driver so drives can be exchanged seamlessly with Windows, Linux, and macOS:
- Writes Main Boot Region (LBA `0..11`) and Backup Boot Region (LBA `12..23`) with Microsoft's spec-exact rolling Boot Checksum (LBA `11` &amp; `23`), FAT, Allocation Bitmap (`0x81`), Up-Case Table (`0x82`), and UTF-16LE Volume Label (`0x83`).
- Supports full `ls`, `cat`, `write`, `mkdir`, and `rm` with exact `0x85`/`0xC0`/`0xC1` UTF-16LE directory entry sets, entry-set checksums, and cluster bitmap/FAT management.
- Automatically detected by `lsblk`, `blkid`, boot auto-discovery, and `mount <disk> [/mnt/name]`.

---

## 2. Built-in Native Version Control (`cow.rs`, `mod.rs`)

Unlike traditional filesystems that require external VCS layers or heavyweight block snapshots, version control is a native first-class primitive in ZirvFS:

- **Per-File Immutable Version Chains:** Every `fs write` appends an immutable `FileVersion` (`v1`, `v2`, `v3`, ...) storing block pointers, byte length, `txg`, and its pure-Rust FIPS 180-4 SHA-256 digest. Unchanged blocks are reference-counted (`refcount`) and shared at zero copy cost.
- **O(1) Whole-FS Commits &amp; Branches:**
  - `fs commit <message>` captures an instant refcounted `SnapshotEntry` preserving **full per-file version chains** and active branch state.
  - `fs branch <name>` creates a lightweight CoW branch pointing to the current commit.
  - `fs checkout <branch|commit_id>` switches the entire namespace atomically without duplicating data blocks.
  - `fs rollback <path> <version>` restores any file to a prior immutable version non-destructively (creating a new latest revision pointing to the historical blocks so no history is ever lost).

---

## 3. Self-Healing Redundancy Modes

| Mode | ABI Value | Storage Overhead | Fault Tolerance | Best Used For |
| :--- | :---: | :---: | :--- | :--- |
| **`Single`** | `0` | `1.00×` | Detects bit-rot (CRC32C), no auto-heal | Ephemeral scratch volumes |
| **`Mirror2`** (Default) | `1` | `2.00×` | Survives single-block corruption on every block; cross-zone placement | OS root, critical docs, SSD/RAM |
| **`Parity`** (`3+1 XOR`) | `2` | `1.33×` | Reconstructs any corrupted data block in a 3-data + 1-parity stripe via XOR | High-capacity SATA HDD vaults |

### Live Self-Healing Test Recipe
```text
zirv> fs write contract.txt Q4 Financial Summary v1
zirv> fs corrupt contract.txt        # Injects silent bit-rot into raw backing block
zirv> fsck                           # Detects CRC32C mismatch, heals via Mirror2/XOR CoW
zirv> fs cat contract.txt            # Returns 100% intact data!
```

---

## 4. SSD/Flash Wear Leveling & HDD-Optimized I/O

### Hardware Media Auto-Detection (`drivers/ahci.rs`)
During AHCI `IDENTIFY DEVICE`:
- **Word 217 (`Nominal Media Rotation Rate`):** `0x0001` detects **Solid-State Drive (SSD)**; `>= 0x0401` reports physical RPM (e.g., `7200 RPM` HDD).
- **Word 169 (`DATA SET MANAGEMENT`):** Bit 0 detects native hardware **TRIM / Discard** support.

### SSD / Flash Engine (`wear.rs`)
- **Erase-Group Accounting:** Tracks write/erase counts across 64 KiB erase groups (16 × 4 KiB blocks).
- **Dynamic Wear Leveling:** Allocator selects the lowest-wear free block (`min_wear`), keeping `wear_delta = max_wear - min_wear` minimal.
- **Static Cold-Data Migration:** When `wear_delta` crosses the static leveling threshold, cold long-lived blocks sitting on low-wear cells are transparently migrated via CoW to higher-wear cells so low-wear cells return to the active write pool.
- **Batched TRIM &amp; WAF Telemetry:** Freed CoW blocks enqueue for batched discard; `fs wear` reports `Health %`, `min/max/avg/spread`, `WAF` (Write Amplification Factor), static migrations, and TRIM reclaim counts.

### HDD-Optimized I/O Scheduler (`io_sched.rs`)
- **C-LOOK Circular Elevator:** Sorts pending LBA requests in ascending head-sweep order from current `head_lba`, wrapping only at the highest pending LBA to slash mechanical seek distance.
- **Sequential Extent Coalescing:** Merges contiguous dirty 4 KiB blocks into single multi-sector DMA bursts.
- **3-Zone Platter Placement:** Places hot data on fast outer cylinders, replicas in mid cylinders, and parity/archive on inner cylinders.
- **64-Slot Block Cache + Adaptive Read-Ahead:** Prefetches sequential extents automatically on streaming reads (`fs io` shows live seek-reduction % and cache hit ratio).

---

## 5. General Disk, Partitioning & Volume Formatting Tools (`zirvfs/tools.rs`)

All tools accept either numeric disk indices (`0`, `1`, `2`) or device names (`ramblk0`, `sata0`, `sata1`, `/dev/sata1`).

| Command | Aliases | Description |
| :--- | :--- | :--- |
| `lsblk` | — | Lists all block devices, sizes, media profile, RO/RW state, detected FS, mountpoint, label, and GPT/MBR child partitions |
| `blkid [disk]` | — | Probes on-disk signatures (`ZirvFS v2.0` + Uberblock count/TXG, `UEFI-ESP`, `FAT32`, `exFAT`, `ext4`, `NTFS`, `Btrfs`, `GPT`, `MBR`, `Raw`) |
| `df` | — | Displays mounted `zirvfs://` capacity, used/avail KiB, CoW shared blocks, redundancy, and wear health |
| `mkfs.zirvfs <disk> [label] [none\|mirror\|parity] [auto\|ssd\|hdd] [--no-mount] [--force]` | `format <disk> zirvfs ...` | Writes 4 mirrored CRC32C Uberblocks, initializes ZirvFS with chosen policy, and optionally live-mounts at `zirvfs://` |
| `mkfs.fat32 <disk> [label] [--force]` | `mkfs.vfat`, `format <disk> fat32 ...` | Writes spec-compliant FAT32 VBR (LBA 0), FSInfo (LBA 1), Backup VBR (LBA 6), FAT1/FAT2 with EOCs, and Root Cluster 2 label |
| `part init <disk> [--force]` | `fdisk`, `gdisk` | Writes UEFI Protective MBR + Primary &amp; Backup GPT headers + 128-entry arrays with IEEE 802.3 CRC32 |
| `part add <disk> <zirvfs\|efi\|fat32\|linux> <MiB\|all> [name]` | `fdisk add` | Appends a 1 MiB-aligned GPT partition with mixed-endian GUID and UTF-16LE name |
| `part list <disk>` | `fdisk list` | Parses and prints GPT (or fallback MBR) partition tables with LBA spans and sizes |
| `mount <disk> [mirror\|parity\|none] [auto\|ssd\|hdd]` | — | Mounts an existing ZirvFS volume live at `zirvfs://` |
| `umount` | `unmount` | Flushes pending CoW writes and unmounts the active ZirvFS volume |
| `fsck` | `fsck.zirvfs` | Validates the 4-way Uberblock ring and runs full CRC32C/SHA-256 self-healing scrub |
| `wipefs <disk> [--full] [--force]` | `disk wipe` | Clears superblocks, GPT/MBR signatures, and Uberblocks (or full zero-fill with `--full`) |
| `disk probe <disk>` / `disk bench <disk>` | — | Detailed disk/superblock report and 4 KiB sequential read benchmark (`MiB/s` &amp; `IOPS`) |

### Boot-ESP Safety Guard
`detect_boot_esp()` identifies the live UEFI Boot ESP (`sata0`) via OEM string, FAT label, and EFI System Partition GUID. Any destructive operation against the live boot volume fails safely with `AccessDenied` unless `--force` is explicitly provided.

---

## 6. Kernel Syscall ABI (`Syscall::FsOp = 97`, `crates/zirvos-abi/src/fs.rs`)

| `FsOp` ID | Variant | Purpose |
| :---: | :--- | :--- |
| `0..=6` | `Info`, `List`, `Read`, `Write`, `Delete`, `Mkdir`, `Sync` | Core CoW namespace &amp; metadata ops |
| `7..=12` | `Commit`, `Log`, `Branches`, `CreateBranch`, `Checkout`, `FileHistory`, `Rollback` | Native VCS snapshots, branches &amp; file version rollback |
| `14..=19` | `Scrub`, `InjectCorrupt`, `WearStats`, `IoStats`, `SetProfile`, `SetRedundancy` | Integrity scrub, wear leveling &amp; I/O scheduler tuning |
| `20..=29` | `ProbeDisk`, `FormatZirvFs`, `FormatFat32`, `WipeDisk`, `MountDisk`, `Unmount`, `PartInitGpt`, `PartList`, `PartAdd`, `DiskBench` | General disk probe, formatting, UEFI GPT, mount &amp; benchmarking |
| `30..=37` | `FormatExfat`, `MountList`, `MountAt`, `UnmountPath`, `UnlockVolume`, `LockVolume`, `SetFileFlags`, `FormatZirvFsEx` | Microsoft exFAT format, multi-mount VFS, ChaCha20-Poly1305 AEAD lock/unlock, WORM ACL flags &amp; encrypted/GPT-partition ZirvFS v2.0 format |
