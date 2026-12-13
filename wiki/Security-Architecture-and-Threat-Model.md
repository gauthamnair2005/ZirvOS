# ZirvOS Security Architecture, Threat Model & Hardening Manual

> **Coordinated Vulnerability Disclosure:** Never open public GitHub issues for security vulnerabilities. Follow [SECURITY.md](Security-Policy) and submit private advisories at [GitHub Private Vulnerability Reporting](https://github.com/gauthamnair2005/ZirvOS/security/advisories/new).

This specification documents the complete trust boundaries, CPU/syscall isolation invariants (`SMEP`, `SMAP`, `UMIP`, `NXE`), capability security model, **ZirvFS v2.0** ChaCha20-Poly1305 AEAD encryption, Sealed Read-Only RootFS Merkle verification, WORM immutability, Boot-ESP safeguards, **ZirvNet v1.0** parser defenses, Ring-0 security audit ring, and hardening roadmap for **ZirvOS (`v1.5 Beta`)**.

---

## 1. Trust Domains & Architectural Isolation

ZirvOS divides system execution into four explicit trust domains with strictly enforced hardware and ABI transitions:

| Trust Domain | Components | Privilege Level | Primary Enforcement Boundary |
| :--- | :--- | :--- | :--- |
| **Boot & Firmware TCB** | UEFI Firmware + `BOOTX64.EFI` | Ring-0 pre-exit | Configures `1 GiB`/`2 MiB` 64 TiB HHDM page tables, hands immutable `BootInfo` (`BOOT_INFO_MAGIC`) to `ZIRVIUM.ELF` |
| **Ring-0 Kernel TCB** | `ZIRVIUM.ELF` (MM, SMP, CSpace, Syscalls, ZirvFS, ZirvNet, Drivers) | x86_64 CPL=0 | Higher-half address space (`>= 0xFFFF_8000_0000_0000`), `CR4.SMEP`, `EFER.NXE`, `MSR_FMASK`, TSS `IST1`/`IST2` |
| **Ring-3 Unprivileged Tasks** | `INIT.ELF`, `ZIRVUI.ELF`, `ZIRVSHELL.ELF`, user processes | x86_64 CPL=3 | Lower-half user VMAR (`<= 0x0000_7FFF_FFFF_0000`), zero ambient authority, 32-bit generational `Handle` capabilities |
| **Untrusted External I/O** | Network frames (NIC RX), external SATA disks, user inputs | External / DMA | Zero-panic bounds-checked parsers, AHCI write-lock, Boot-ESP guard, CRC32C/SHA-256 verification |

---

## 2. Hardware Privilege & Syscall Hardening

### CPU Protection Mechanisms (`crates/zirvos-kernel/src/arch/` &amp; `security.rs`)
- **W^X &amp; No-Execute (`EFER.NXE`):** All linker scripts cleanly partition `.text` (`R|X`), `.rodata` (`R`), and `.data`/`.bss` (`R|W`). Kernel heap pages, user stacks, and default VMOs are mapped non-executable.
- **Supervisor Mode Execution &amp; Access Prevention (`CR4.SMEP`, `CR4.SMAP`, `CR4.UMIP`):** Enabled on every BSP and SMP AP whenever CPUID advertises them. Ring-0 usercopy helpers (`copy_from_user_vec`, `copy_from_user_str`, `copy_to_user`, `read_user_struct`, `write_user_struct`, `write_user_array`) bracket user-page copies inside strict `STAC`/`CLAC` windows and materialize owned kernel copies to eliminate TOCTOU double-fetch races.
- **Kernel Entropy Pool (`security.rs`):** Samples `RDSEED`/`RDRAND` (when supported) mixed with `RDTSC` into a backtracking-resistant SHA-256 CTR-DRBG for ZirvFS PBKDF2 salts and `sec random`.
- **Dedicated Interrupt Stack Tables (`GDT`/`TSS`):** `IST1` handles Double Faults (`#DF`) and `IST2` handles Non-Maskable Interrupts (`#NMI`); every thread receives a 64 KiB Ring-0 syscall stack.
- **Atomic `SYSCALL` Entry (`crates/zirvos-kernel/src/syscall/mod.rs`):**
  - `MSR_FMASK = 0x0004_0700` atomically clears `IF`, `TF`, `DF`, and `AC` (SMAP user-access override!) on CPU entry before switching to the per-CPU kernel stack via `SWAPGS` (`gs:[0]`).
  - `SYSRET` restores canonical user RIP/RSP with CPL=3 segments safely.

### User Pointer & Buffer Validation (`validate_user_range`)
Every single one of ZirvOS's **42 syscalls** (including all 30 sub-operations under `Syscall::FsOp = 97`) validates Ring-3 memory pointers before any read or write:
1. Rejects null pointers (`ptr == 0`) for non-zero lengths.
2. Uses `ptr.checked_add(len)` to reject 64-bit integer wrap-around attacks crossing into the canonical higher half.
3. Enforces `end <= USER_ADDR_MAX` (`0x0000_7FFF_FFFF_0000`), blocking confused-deputy kernel memory reads or writes.
4. Copies fixed-size `#[repr(C)]` request structs into kernel stack storage before validation to eliminate Time-of-Check-to-Time-of-Use (TOCTOU) double-fetch races.

---

## 3. Capability Isolation vs. Ambient Authority

ZirvOS rejects POSIX ambient authority (global root filesystem paths, forgeable sequential integer FDs, ambient `setuid` binaries):

| Mechanism | Implementation (`crates/zirvos-abi` &amp; `zirvos-kernel/src/cap`) | Security Property |
| :--- | :--- | :--- |
| **Generational Handles** | 32-bit `Handle` = `(generation: u16 << 16) \| index: u16` | Closing a slot bumps `generation`; stale/replayed/ABA handles fail with `Status::InvalidHandle` (`-3`). |
| **Strict Rights Attenuation** | 11-bit `Rights` mask checked on every handle dereference | `Syscall::HandleDuplicate` can only retain or strip rights—never amplify. Missing bits return `Status::RightsViolation` (`-4`). |
| **Non-Executable Default VMOs** | `Rights::DEFAULT_VMO` excludes `Rights::EXECUTE` | Shared framebuffers and IPC memory mappings enforce W^X by default. |
| **Bounded IPC &amp; Pipes** | `CHANNEL_MAX_MSG_BYTES = 16 KiB`, `MAX_HANDLES = 16`, `PIPE_DEFAULT_CAPACITY = 16 KiB` | Prevents Ring-3 tasks from exhausting Ring-0 kernel heap via unbounded queued messages. |

---

## 4. ZirvFS v2.0 Storage Integrity & Destructive-Op Defenses

Because **ZirvFS v2.0** manages raw block devices, partition tables, formatting, and versioned user data directly in Ring-0 (`crates/zirvos-kernel/src/zirvfs/`), it enforces multi-layered safety and integrity controls:

### End-to-End Integrity & Self-Healing
- **Per-Block Castagnoli CRC32C (`checksum.rs`):** Every 4 KiB Copy-on-Write block is checksummed on write and verified on every read and background scrub.
- **4-Way Atomic Uberblock Ring (`superblock.rs`):** Two outer-zone (`LBA 0`, `LBA 1`) and two inner-zone (`LBA N-2`, `LBA N-1`) Uberblock slots commit transactions atomically per `txg` with CRC32C verification. A sudden power loss rolls cleanly back to the highest valid committed `txg`.
- **FIPS 180-4 SHA-256 Merkle Anchoring:** Every immutable file version (`FileVersion`) and whole-filesystem VCS commit computes a pure-Rust SHA-256 digest anchored into the superblock's `root_merkle`.
- **Transparent Bit-Rot Recovery:** Under `Mirror2` (cross-zone 2× ditto blocks) or `Parity` (3+1 XOR stripes), corrupted reads are reconstructed on the fly, verified against CRC32C, and re-written via CoW to a fresh healthy block.

### Physical Drive Protection & Boot-ESP Guard
- **Default AHCI Read-Only Lock (`drivers/ahci.rs`):** Physical SATA disks default to `writable = false` unless a valid `ZIRVFS1\0` superblock is present or an authorized kernel format/partition syscall explicitly unlocks the target drive after passing safety checks.
- **Live Boot-ESP Guard (`zirvfs/tools.rs` — `detect_boot_esp()` / `guard_boot_esp()`):**
  - Inspects LBA 0 and GPT headers for UEFI Boot ESP signatures (OEM `"QEMU"`, volume label `"ZIRVOS"`, EFI System Partition GUID `C12A7328-F81F-11D2-BA4B-00A0C93EC93B`).
  - Refuses destructive operations (`mkfs.zirvfs`, `mkfs.fat32`, `format`, `part init`, `part add`, `wipefs`) with `Status::AccessDenied` unless the operator explicitly passes `--force` (`flags & 0x01`).
- **Path &amp; Partition Validation:**
  - `ZirvFsVolume::normalize_path()` rejects `..` traversal components, backslashes, NUL bytes, empty paths, and lengths exceeding `MAX_FS_PATH`.
  - GPT parser validates `EFI PART` signature, header size, IEEE 802.3 CRC32 (`0xEDB88320`), entry count bounds, and non-overlapping LBA ranges against physical disk capacity.

> **At-Rest Encryption (Active in v1.5 Beta):** CRC32C and SHA-256 verify integrity and tamper-evidence on every block, while volumes formatted with `mkfs.zirvfs ... --encrypt <pass>` activate pure-Rust RFC 8439 **ChaCha20-Poly1305 AEAD** with PBKDF2-HMAC-SHA256 key derivation.

---

## 5. ZirvNet v1.0 Network Attack Surface Defenses

Because **ZirvNet v1.0** (`crates/zirvos-kernel/src/zirvnet/`) parses untrusted L2–L4 frames inside Ring-0, every protocol parser adheres to strict zero-panic defensive rules:

- **Zero-Panic Slice Bounds Checking:** Ethernet II, ARP, IPv4 (`IHL >= 5`, `total_len <= frame.len()`), ICMPv4, UDP, DHCPv4 options TLV loops, DNS labels, and TCP (`data_offset >= 5`) exclusively use checked Rust slicing (`get()` / `split_at_checked`-style guards). Truncated or malformed frames are silently dropped.
- **Checksum Verification:** Validates RFC 1071 IPv4 header checksums and RFC 768/793 pseudo-header checksums before processing payloads.
- **DNS Compression Pointer Loop Guard (`dns.rs`):** Caps compression-pointer jumps and backward-only pointer bounds to eliminate infinite-loop CPU DoS from malicious RFC 1035 packets.
- **Fixed-Capacity Aging Tables:** The ARP neighbor table (32 slots, `Reachable → Stale` aging), DNS TTL cache (32 slots, TTL-bounded), and CIDR routing table use bounded static tables so packet floods cannot exhaust kernel heap memory.
- **Subnet-Scoped ARP &amp; CIDR LPM Routing:** Only resolves on-link peers via ARP; off-subnet packets strictly traverse the longest-prefix-match gateway route.

> **Transport Encryption Notice (`v1.5 Beta`):** Pure-Rust **TLS 1.3** (`X25519` + `HKDF-SHA256` + `ChaCha20-Poly1305`) powers ZirvWeb HTTPS and GitHub API checks; full X.509 CA trust-chain pinning is queued for post-Beta hardening, while plain `http`, DNS, DHCP, and ARP remain unencrypted.

---

## 6. Supply-Chain Integrity, CI Gates & Web Security

1. **Zero External Dependencies (`0` Crates):** `Cargo.lock` contains only the 9 local workspace crates (`0` crates.io dependencies, `0` C/C++ libraries). `.github/workflows/security.yml` fails CI automatically if any external `source = "..."` entry ever appears.
2. **Continuous GitHub CodeQL (`security-extended`):** Scans `rust`, `javascript-typescript`, and `actions` on every push, PR, and weekly schedule, publishing SARIF alerts to the GitHub Security tab.
3. **SHA-256 End-to-End Provenance:**
   - Git repository uses SHA-256 object hashing (`object-format=sha256`).
   - Every automated release publishes `SHA256SUMS.txt` and `build-manifest.json`.
   - Weekly Dependabot alerts monitor GitHub Actions versions (`.github/dependabot.yml`).
4. **Minimalist Website Security (`site/`):**
   - **Zero external JS/CDN scripts** and **zero inline `<svg>` elements** (eliminating third-party script supply chain & SVG script-injection vectors).
   - Dynamic API data (GitHub Releases, manifest telemetry, ZirvShell output) renders via DOM `textContent` and validates release download URLs against `https://github.com/` before creating anchor links.

---

## 7. Threat Model Matrix & `unsafe` Audit Policy

### Threat Matrix Summary

| Threat Vector | Primary Mitigation in ZirvOS | Residual Risk / Roadmap |
| :--- | :--- | :--- |
| Ring-3 → Ring-0 arbitrary kernel R/W via syscall pointers | `CR4.SMAP` (`STAC`/`CLAC`) + `validate_user_range()` + TOCTOU-free kernel-owned copy | Add hardware CET / shadow stacks on supported CPUs |
| Code execution on data/stack/VMO pages | `EFER.NXE` W^X + `CR4.SMEP` + `CR4.UMIP` + `DEFAULT_VMO` without `EXECUTE` | Add KASLR + Ring-3 PIE ASLR |
| Stale handle / ABA privilege confusion | 32-bit generational `Handle` + strict `Rights` attenuation + Ring-0 Audit Ring | Complete Ring-3 driver isolation (`Rights::HARDWARE`) |
| Tampered OS root binaries / persistence corruption | Sealed RO ISO `rootfs.zirvfs` SHA-256 Merkle verify + 4-way Uberblocks + `ZIRVMET1` SHA-256 + CRC32C/Mirror2/Parity | Add UEFI Secure Boot signing (`BOOTX64.EFI`) |
| Offline disk theft / unauthorized data reads | RFC 8439 ChaCha20-Poly1305 AEAD + PBKDF2-HMAC-SHA256 + volatile key zeroize + WORM `IMMUTABLE` ACLs | Add Argon2id KDF &amp; TPM2 key sealing |
| Accidental host/boot disk destruction | Default AHCI read-only lock + `guard_boot_esp()` requiring `--force` + audit alert | Add hardware-backed TPM/Secure Boot measurement |
| Malformed network frame crash / DoS | Zero-panic checked slicing + DNS loop guard + fixed aging tables | Add SYN cookies, rate limiting, and TLS 1.3 |
| Third-party crate supply-chain compromise | `0` external crates enforced by CI gate + CodeQL | Add SLSA provenance attestations &amp; UEFI signing |

### `unsafe` Code Audit Policy
- **Permitted `unsafe` zones:** CPU MSRs/control registers (`arch/`), page table & physical frame pointers (`mm/`), PCIe MMIO/DMA rings (`drivers/`), inline SSE2 SIMD (`zirv-3d/src/simd.rs`), VMO pixel blits (`zirv-flux/src/surface.rs`), SMAP usercopy guards (`syscall/mod.rs`), and Ring-3 `syscall` stubs (`zirv-shell/src/sys.rs`).
- **Prohibited `unsafe` zones:** Network packet parsers (`zirvnet/`), ZirvFS metadata/CoW/VCS/crypto/exFAT logic (`zirvfs/`), capability checks (`cap/`), ZirvUI app logic, and ZirvShell command parsing.
- **Review Rule:** Every `unsafe` block must document its aliasing, lifetime, and hardware precondition in a `// SAFETY:` comment.

---

## 8. Security Roadmap

| Milestone | Target Subsystem | Status |
| :--- | :--- | :---: |
| `CR4.SMAP` (Supervisor Mode Access Prevention) + `STAC`/`CLAC` usercopy guards &amp; `CR4.UMIP` | `zirvos-kernel/src/arch` &amp; `syscall` | **Implemented (`v1.5 Beta`)** |
| Pure-Rust RFC 8439 **ChaCha20-Poly1305 AEAD** + PBKDF2-HMAC-SHA256 &amp; WORM ACLs for ZirvFS v2.0 | `zirvos-kernel/src/zirvfs` | **Implemented (`v1.5 Beta`)** |
| Sealed Read-Only ISO `rootfs.zirvfs` SHA-256 Merkle verification &amp; Ring-0 Audit Ring (`sec`) | `zirvos-boot`, `security.rs`, `zirvfs` | **Implemented (`v1.5 Beta`)** |
| Kernel ASLR (KASLR) &amp; Ring-3 PIE ASLR seeded from `RDRAND`/TSC entropy | `zirvos-boot` &amp; `sched/elf_loader` | Planned |
| Pure-Rust TLS 1.3 (`X25519` + `ChaCha20-Poly1305` + `SHA-256`) &amp; DoH/DoT | `zirvos-kernel/src/zirvnet` | Planned |
| Migrate AHCI, NIC, and HDA drivers to Ring-3 tasks via `Rights::HARDWARE` | `drivers/` &amp; `cap/` | Planned |
| UEFI Secure Boot signing (`BOOTX64.EFI`) &amp; SLSA Level 2 release provenance | `.github/workflows/ci-release.yml` | Planned |
