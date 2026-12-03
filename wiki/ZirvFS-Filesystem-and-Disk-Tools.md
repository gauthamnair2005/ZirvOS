# ZirvFS Filesystem and Disk Tools

**ZirvFS v1.0** (`crates/zirvos-kernel/src/zirvfs/`) is ZirvOS's native pure-Rust Copy-on-Write filesystem featuring built-in version control, self-healing redundancy, SSD wear leveling, HDD C-LOOK seek optimization, and a complete ZirvShell disk administration suite.

---

## Core Capabilities

1. **Copy-on-Write &amp; 4-Way Atomic Uberblock Ring:** 4 KiB logical blocks with 4 CRC32C-verified `ZIRVFS1\0` Uberblock slots (2 outer + 2 inner) committed atomically per `txg` alongside a pure-Rust FIPS 180-4 **SHA-256** `root_merkle`.
2. **Built-in Native Version Control:** Every write creates an immutable per-file version (`v1, v2, ...`). Whole-FS `fs commit`, `fs branch`, `fs checkout`, and non-destructive `fs rollback` share blocks in O(1) via CoW reference counts.
3. **Self-Healing Redundancy:** Selectable **`Mirror2`** (2× cross-zone ditto blocks), **`Parity`** (3+1 XOR stripe reconstruction), or `Single`. Transparently detects CRC32C mismatches on read or `fsck`/`fs scrub` and heals via CoW.
4. **SSD Wear Leveling &amp; HDD C-LOOK I/O:**
   - Hardware ATA IDENTIFY Word 217 (SSD vs physical RPM) &amp; Word 169 (TRIM) detection.
   - Dynamic `min_wear` allocation, static cold-data migration, batched TRIM/Discard, and WAF telemetry.
   - HDD **C-LOOK circular elevator** seek sorting, sequential extent coalescing, 3-zone platter placement (Outer Hot / Mid Replica / Inner Parity), and 64-slot block cache with adaptive read-ahead.

---

## Disk Formatting, Partitioning & Volume Tools

Every disk command accepts numeric indices (`0`, `1`, `2`) or names (`ramblk0`, `sata0`, `sata1`, `/dev/sata1`):

| Command | Purpose |
| :--- | :--- |
| `lsblk` | List all block devices, sizes, media profile, RO/RW state, FS type, mountpoint, labels, and GPT/MBR partitions |
| `blkid [disk]` | Probe on-disk superblocks (ZirvFS 4-slot Uberblock ring &amp; TXG, UEFI-ESP, FAT32/FAT16, GPT, MBR, Raw) |
| `df` | Show mounted `zirvfs://` capacity, usage, CoW shared blocks, and wear health |
| `mkfs.zirvfs <disk> [label] [none\|mirror\|parity] [auto\|ssd\|hdd] [--no-mount] [--force]` | Format drive as ZirvFS v1.0 and live-mount at `zirvfs://` |
| `mkfs.fat32 <disk> [label] [--force]` | Format drive with spec-compliant FAT32 (VBR, FSInfo, Backup VBR, dual FATs, root label) |
| `format <disk> <zirvfs\|fat32> ...` | Unified volume formatter |
| `part init <disk>` / `part add <disk> <zirvfs\|efi\|fat32\|linux> <MiB\|all> [name]` / `part list <disk>` | Create and inspect UEFI Protective MBR + Primary/Backup GPT tables (IEEE CRC32 + mixed-endian GUIDs) |
| `mount <disk> [...]` / `umount` | Dynamically mount/unmount ZirvFS volumes |
| `fsck` | Verify Uberblock ring + run full CRC32C/SHA-256 self-healing scrub |
| `wipefs <disk> [--full] [--force]` | Wipe FS/GPT/MBR signatures (or zero full disk) |
| `disk probe <disk>` / `disk bench <disk>` | Detailed probe report &amp; 4 KiB sequential read benchmark (`MiB/s` &amp; `IOPS`) |

> **Boot-ESP Safety Guard:** Destructive operations against the live UEFI Boot ESP (`sata0`) are automatically blocked with `AccessDenied` unless `--force` is explicitly provided.

Full manual: [ZirvFS v1.0 &amp; Disk Admin Manual](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=zirvfs-guide).
