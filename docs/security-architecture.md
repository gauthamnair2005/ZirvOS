# ZirvOS Security Architecture, Threat Model & Notices

> **Vulnerability Reporting:** Never open public issues for security vulnerabilities. Follow [SECURITY.md](../SECURITY.md) and submit private reports via [GitHub Private Security Advisories](https://github.com/gauthamnair2005/ZirvOS/security/advisories/new).

This document defines the security model, hardware/software isolation boundaries, network parser defenses, supply-chain guarantees, `unsafe` code audit policy, and security roadmap for **ZirvOS**.

---

## 1. Security Model & Trust Boundaries

ZirvOS separates execution into three primary trust domains:

| Trust Domain | Components | Privileges | Isolation Enforcement |
| :--- | :--- | :--- | :--- |
| **Firmware / Boot TCB** | UEFI Firmware + `BOOTX64.EFI` | Ring-0 physical memory &amp; page table setup | Runs before `ExitBootServices`, hands immutable `BootInfo` (`BOOT_INFO_MAGIC`) to `ZIRVIUM.ELF` |
| **Ring-0 Kernel TCB** | `ZIRVIUM.ELF` (MM, SMP, CSpace, Syscalls, ZirvNet, Drivers) | Full x86_64 supervisor privileges | Higher-half mapping (`>= 0xFFFF_8000_0000_0000`), `CR4.SMEP`, `EFER.NXE`, `IST1`/`IST2` fault stacks |
| **Ring-3 Unprivileged Tasks** | `INIT.ELF`, `ZIRVUI.ELF`, `ZIRVSHELL.ELF`, user apps | Lower-half user space (`<= 0x0000_7FFF_FFFF_0000`), zero ambient authority | Per-task page tables (`Vmar`), unforgeable generational `Handle` capabilities &amp; strict `Rights` bitmasks |

---

## 2. Hardware Privilege & Syscall Hardening

### CPU Protection Bits (`crates/zirvos-kernel/src/arch/`)
- **W^X &amp; No-Execute (`EFER.NXE`):** ELF sections are separated cleanly in every linker script (`text = R|X`, `rodata = R`, `data/bss = R|W`). Data pages and stack pages are mapped non-executable.
- **Supervisor Mode Execution Prevention (`CR4.SMEP`):** Enabled whenever CPUID advertises SMEP, preventing Ring-0 kernel code from accidentally executing Ring-3 user pages.
- **Dedicated Interrupt Stack Tables (`GDT`/`TSS`):** `IST1` handles Double Faults (`#DF`) and `IST2` handles Non-Maskable Interrupts (`#NMI`), protecting against kernel stack overflow triple-fault exploitation.
- **Hardened `SYSCALL` Entry (`crates/zirvos-kernel/src/syscall/mod.rs`):**
  - `MSR_FMASK = 0x0004_0700` atomically clears `IF` (interrupts), `TF` (single-step trap), `DF` (string direction), and `AC` (alignment check) on entry to `zirvos_syscall_entry` before switching stacks via `SWAPGS` (`gs:[0]`).
  - Every pointer/slice argument originating in Ring-3 is verified by `validate_user_range(ptr, len)`: rejects null addresses, arithmetic wrap-around (`checked_add`), and any address exceeding `USER_ADDR_MAX` (`0x0000_7FFF_FFFF_0000`), blocking confused-deputy kernel memory disclosure or overwrite.

---

## 3. Capability Isolation vs. Ambient Authority

ZirvOS eliminates classic POSIX confused-deputy attack classes (arbitrary path traversal, ambient `root` file descriptors, integer FD guessing):

1. **Generational 32-Bit Handles (`Handle`):** Each handle packs `(generation: u16, index: u16)`. Closing a handle increments the slot generation, ensuring stale or replayed handles fail immediately with `Status::InvalidHandle` (`-3`).
2. **Strict Rights Attenuation (`Rights`):** `Syscall::HandleDuplicate` only permits retaining or removing rights—never escalating them. Operations lacking required rights fail with `Status::RightsViolation` (`-4`).
3. **Non-Executable Default VMOs:** `Rights::DEFAULT_VMO` grants `DUPLICATE | TRANSFER | READ | WRITE | MAP | MANAGE | INSPECT` and intentionally omits `Rights::EXECUTE`, enforcing W^X discipline by default.
4. **Bounded IPC &amp; Pipe Quotas:** Channel payloads are capped at `CHANNEL_MAX_MSG_BYTES = 16 KiB` and `CHANNEL_MAX_MSG_HANDLES = 16`, and default pipes are capped at `PIPE_DEFAULT_CAPACITY = 16 KiB`, preventing trivial Ring-3 kernel heap exhaustion.

---

## 4. Network Attack Surface & ZirvNet v1.0 Defenses

Because **ZirvNet v1.0** parses untrusted network frames inside Ring-0, every protocol module in `crates/zirvos-kernel/src/zirvnet/` enforces defensive parsing invariants:

- **Zero-Panic Slice Bounds Checking:** Every Ethernet II, ARP, IPv4, ICMPv4, UDP, DHCPv4, DNS, and TCP parser validates minimum header length, `IHL` / data-offset bounds, and payload lengths using safe Rust slicing (`get()` / explicit length checks) before reading fields, silently dropping malformed or truncated packets.

### ZirvFS v1.0 Data Integrity & Storage Safety Guarantees
- **End-to-End Bit-Rot Detection &amp; Self-Healing:** Every 4 KiB CoW block is verified via Castagnoli CRC32C on read and scrub; `Mirror2` cross-zone replicas and `ParityRaidZ` 3+1 XOR stripes automatically reconstruct and CoW-heal corrupted blocks before returning data to Ring-3.
- **Cryptographic Merkle Trees:** File versions and whole-filesystem commit snapshots carry FIPS 180-4 SHA-256 digests (`root_merkle`) anchored inside the CRC32C-verified 4-way Uberblock ring.
- **Foreign Disk Write Protection:** `drivers/ahci.rs` refuses DMA writes (`Status::AccessDenied`) to any physical SATA disk that does not carry an explicit `ZIRVFS1\0` superblock signature on sector 0, preventing accidental overwrite of host/UEFI partitions.
- **Path Sanitization:** `ZirvFsVolume::normalize_path()` strictly rejects `..` traversal segments, backslashes, empty paths, and oversized paths before accessing any inode.
- **Checksum Verification:** Validates IPv4 header checksums and RFC 768/793 pseudo-header transport checksums.
- **DNS Pointer Compression Loop Protection (`dns.rs`):** Limits DNS label decompression jump depth and offsets to prevent infinite-loop DoS from maliciously crafted RFC 1035 compression pointers.
- **Fixed-Capacity Aging Tables:** The ARP Neighbor Table (32 entries, aging `Reachable → Stale`), DNS TTL cache (32 entries, TTL-bounded), and CIDR Routing Table use fixed-cap structures so network floods cannot exhaust kernel heap memory.
- **Subnet-Scoped ARP:** Restricts ARP resolution to on-link destinations and routes off-subnet traffic strictly through the configured gateway via CIDR Longest-Prefix-Match.

### Plaintext Networking Security Notice
> **Important:** `ZirvNet v1.0` currently provides unencrypted IPv4 transport (`ICMP`, `UDP`, `DHCPv4`, `DNS`, `TCP`, `HTTP/1.1`). **Do not transmit credentials, API keys, or confidential data over `http` or untrusted LANs** until TLS 1.3 and encrypted DNS (DoH/DoT) land on the roadmap.

---

## 5. Supply-Chain Integrity & CI Verification

ZirvOS maintains one of the smallest possible software supply-chain footprints for a full graphical OS:

1. **Zero External Dependencies:** `Cargo.lock` contains **only** the 8 in-repo workspace crates (`0` third-party crates from crates.io, `0` C/C++ libraries).
2. **Continuous Automated Security Checks (`.github/workflows/security.yml`):**
   - **GitHub CodeQL (`security-extended`):** Scans `rust`, `javascript-typescript`, and `actions` on every push, PR, and weekly Monday schedule, publishing SARIF findings directly to the **GitHub Security → Code scanning** tab.
   - **Zero-Dependency Gate:** CI automatically fails if any external `source = "..."` entry ever appears in `Cargo.lock`.
   - **`unsafe` Boundary Inventory:** Tracks `unsafe` occurrences per crate on every run for reviewer visibility.
   - **Dependabot (`.github/dependabot.yml`):** Monitors GitHub Actions workflow pins weekly for security updates.
3. **SHA-256 End-to-End Integrity:**
   - The Git repository itself uses Git's native **SHA-256** object format (`object-format=sha256`).
   - Every automated GitHub Release publishes `SHA256SUMS.txt` covering `zirvos-<tag>-uefi.img.gz`, `zirvos-<tag>-esp.zip`, `zirvos-<tag>-binaries.tar.gz`, and `build-manifest.json`.

---

## 6. `unsafe` Code Audit Policy

In bare-metal OS engineering, `unsafe` is necessary only at hardware and ABI boundaries. Contributors must adhere to these boundaries:

- **Allowed `unsafe` zones:** CPU control registers &amp; MSRs (`arch/`), page table &amp; frame allocator raw pointers (`mm/`), PCIe MMIO/DMA ring buffers (`drivers/`), inline SSE2 SIMD intrinsics (`zirv-3d/src/simd.rs`), and Ring-3 `syscall` inline assembly (`zirv-shell/src/sys.rs`).
- **Disallowed `unsafe` zones:** Protocol packet parsers (`zirvnet/{eth,arp,ipv4,icmp,dhcp,dns,tcp}.rs`), capability rights verification (`cap/`), ZirvUI layout/business logic, and command parsers (`zirv-shell`).
- **Review Rule:** Every new `unsafe` block must document its memory/aliasing/hardware invariant in a `// SAFETY:` comment.

---

## 7. Security Roadmap

Planned hardening milestones tracked across future `v0.4+` releases:

| Milestone | Target Area | Status |
| :--- | :--- | :---: |
| `CR4.SMAP` (Supervisor Mode Access Prevention) with `STAC`/`CLAC` usercopy guards | `zirvos-kernel/src/arch` &amp; `syscall` | Planned |
| Kernel ASLR (KASLR) &amp; Ring-3 PIE ASLR (seeded from `RDRAND` / RDTSC entropy) | `zirvos-boot` &amp; `sched/elf_loader` | Planned |
| Migrate NIC, Storage &amp; Audio drivers into isolated Ring-3 tasks using `Rights::HARDWARE` | `drivers/` &amp; `cap/` | Planned |
| Pure-Rust cryptographic primitives (`ChaCha20-Poly1305`, `X25519`, `SHA-256`) &amp; TLS 1.3 | `zirvnet/` | Planned |
| Signed UEFI Secure Boot (`BOOTX64.EFI`) &amp; SLSA build provenance attestations | `.github/workflows/ci-release.yml` | Planned |
