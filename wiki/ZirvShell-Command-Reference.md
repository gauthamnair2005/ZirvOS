# ZirvShell Command Reference

**ZirvShell** (`crates/zirv-shell/`) is a non-POSIX structured command interpreter supporting native kernel `Pipe` (`|`) pipelines in both the ZirvUI Terminal and standalone `ZIRVSHELL.ELF`.

---

## Native Kernel Pipe Stages (`|`)

| Stage | Example | Action |
| :--- | :--- | :--- |
| `filter <pat>` | `dev list \| filter virtio` | Keep matching lines (case-insensitive) |
| `reject <pat>` | `lsblk \| reject esp` | Exclude matching lines |
| `count` | `dev list \| count` | Print line, word, and byte counts |
| `head [n]` / `tail [n]` | `fs log \| head 5` | Show first or last `n` lines |
| `upper` / `lower` | `net info \| upper` | Transform casing |

---

## Command Categories

- **System &amp; Hardware:** `help`, `sys`, `dev`, `gpu`, `audio`, `mouse`, `cap`, `pipe`, `clear`
- **Disk, Partition &amp; Format:** `lsblk`, `blkid`, `df`, `mkfs.zirvfs`, `mkfs.fat32`, `format`, `part init|list|add` (`fdisk`, `gdisk`), `mount`, `umount`, `fsck`, `wipefs`, `disk probe|bench|wipe`
- **ZirvFS Namespace &amp; VCS:** `fs info`, `fs ls`, `fs cat`, `fs write`, `fs rm`, `fs mkdir`, `fs history`, `fs rollback`, `fs commit`, `fs log`, `fs branches`, `fs branch`, `fs checkout`, `fs scrub`, `fs corrupt`, `fs wear`, `fs io`, `fs mode`, `fs redundancy`
- **ZirvNet Networking:** `net info`, `net dhcp`, `net release`, `arp`, `route`, `ping`, `traceroute`, `dns`, `tcpping`, `http`
- **Object Store:** `store ls`, `store read`, `store write`

Full A–Z reference: [ZirvShell Command Reference](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=zirvshell-reference).
