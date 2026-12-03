# ZirvFS v1.0 — Copy-on-Write Filesystem, Version Control & Disk Administration Manual

**ZirvFS v1.0** (`crates/zirvos-kernel/src/zirvfs/`) is ZirvOS's pure-Rust, zero-dependency, Copy-on-Write (CoW) filesystem engineered from scratch with built-in version control, self-healing redundancy, SSD/Flash wear leveling, HDD seek optimization, and native disk formatting/partitioning utilities.

---

## 1. On-Disk Layout & Atomic 4-Way Uberblock Ring

ZirvFS operates on **4,096-byte (4 KiB) logical blocks** mapped over any kernel `BlockDevice` (16 MiB live `ramblk0` or physical AHCI SATA disks `sata0..sataN`).

```text
Block 0          : Uberblock Slot 0 (Outer Zone, Primary A, CRC32C)
Block 1          : Uberblock Slot 1 (Outer Zone, Primary B, CRC32C)
Block 2 .. K-1   : Outer Platter Zone  (Hot Data Extents, High Sequential MB/s)
Block K .. M-1   : Mid Platter Zone    (Mirror2 Ditto Replicas & Metadata)
Block M .. N-3   : Inner Platter Zone  (3+1 XOR Parity Stripes & Cold Archive)
Block N-2        : Uberblock Slot 2 (Inner Zone, Mirror A, CRC32C)
Block N-1        : Uberblock Slot 3 (Inner Zone, Mirror B, CRC32C)
```

### Atomic Commit Protocol (`superblock.rs`)
- Magic header: `ZIRVFS1\0` (`8` bytes).
- Every transaction increments the monotonic **Transaction Group (`txg`)** counter.
- Data blocks are **never overwritten in place** (strict Copy-on-Write). New data and replica/parity blocks are written to fresh allocated blocks, checksummed with Castagnoli **CRC32C** (`0x82F63B78`), and only then is the next rotating Uberblock slot (`txg % 4`) committed with the new `root_merkle` **SHA-256** digest.
- On mount or `fsck`, ZirvFS scans all 4 Uberblock slots, discards any slot with an invalid magic or CRC32C, and activates the highest valid `txg`.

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
| `blkid [disk]` | — | Probes on-disk signatures (`ZirvFS v1.0` + Uberblock count/TXG, `UEFI-ESP`, `FAT32`, `FAT16`, `GPT`, `MBR`, `Raw`) |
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
