# Security Policy & Notices

**ZirvOS** (**Zirvium Kernel**, **ZirvFS v2.0**, **ZirvNet v1.0**, **ZirvFlux**, **ZirvSDK**, **Zirv3D v2.0**, **ZirvShell**, and **ZirvUI Workstation**) is an experimental, non-POSIX, capability-based x86_64 operating system written from scratch in 100% pure Rust with **0 external crates**. We treat Ring-0/Ring-3 isolation, hardware memory protection (`SMEP`/`SMAP`/`NXE`/`UMIP`), capability enforcement, authenticated storage encryption, sealed read-only boot verification, network parser safety, and supply-chain verifiability as first-class engineering requirements.

---

## Supported Versions

Security fixes land on `main` and are published automatically via GitHub Actions as signed-checksum SemVer releases (`SHA256SUMS.txt` + `build-manifest.json` + bootable `zirvos-<tag>.iso`).

| Version | Status | Security Support |
| :--- | :---: | :--- |
| **`v1.2 Beta`** (current `main`) | :white_check_mark: Active | Full security patches, `CR4.SMAP`, RFC 8439 ChaCha20-Poly1305 AEAD, Sealed RO RootFS Merkle verify, centralized UI governance, CodeQL (`security-extended`), zero-crate audit |
| **`v0.7.x` – `v1.0-beta`** | :white_check_mark: Maintenance | Critical Ring-0, ZirvFS v2.0, and ZirvNet fixes backported via upgrade to latest `main` |
| **`<= v0.6.x`** | :x: End of Life | Upgrade to the [latest release](https://github.com/gauthamnair2005/ZirvOS/releases/latest) |

---

## Reporting a Vulnerability (Coordinated Private Disclosure)

**Please do NOT open a public GitHub Issue, Pull Request, or Discussion for suspected security vulnerabilities.**

Use GitHub's native **Private Vulnerability Reporting** portal so maintainers can reproduce, patch, and publish a coordinated advisory safely:

1. **Private Reporting Portal (Preferred):**  
   **https://github.com/gauthamnair2005/ZirvOS/security/advisories/new**
2. **Recommended Details to Include:**
   - Affected subsystem or crate (e.g., `zirvos-kernel/src/syscall`, `zirvfs/tools`, `zirvnet/tcp`, `drivers/ahci`, `zirvos-boot`, `site/`).
   - Exact commit SHA or release tag (e.g., `v1.2-beta` / `v1.0-beta`).
   - Minimal reproduction steps, QEMU launch parameters (`-Gpu`, `-Ram`, `-Smp`, attached disk flags), ZirvShell pipeline, or malformed packet/superblock PoC.
   - Security impact classification (e.g., Ring-3 → Ring-0 privilege escalation, capability rights bypass, Boot-ESP guard bypass, kernel panic/DoS via malformed frame or disk image, out-of-bounds DMA/MMIO write).
   - Optional patch or mitigation suggestions.

### Response & Remediation SLAs (CVSS v3.1)

| Severity (CVSS v3.1) | Initial Ack | Triage &amp; Rating | Target Patch Window | Coordinated Disclosure |
| :--- | :--- | :--- | :--- | :--- |
| **Critical (`9.0 – 10.0`)** — Ring-0 escape, remote kernel RCE/memory corruption | ≤ 48 hours | ≤ 3 days | **7 – 14 days** | Upon fix release (max 90 days) |
| **High (`7.0 – 8.9`)** — Capability bypass, Boot-ESP guard bypass, remote kernel DoS | ≤ 72 hours | ≤ 5 days | **14 – 21 days** | Upon fix release (max 90 days) |
| **Medium (`4.0 – 6.9`)** — Local Ring-3 crash, ZirvFS metadata integrity bug, info leak | ≤ 72 hours | ≤ 7 days | **21 – 30 days** | Upon fix release (max 90 days) |
| **Low (`0.1 – 3.9`)** — Hardening gap, minor parser edge case, docs/site defect | ≤ 72 hours | ≤ 14 days | Next scheduled minor release | Upon fix release |

---

## Safe Harbor

We explicitly authorize and welcome good-faith security research against your own local builds and isolated QEMU/VM instances of ZirvOS:

- Fuzzing `ZirvNet` protocol parsers (`eth`, `arp`, `ipv4`, `icmp`, `dhcp`, `dns`, `tcp`), probing `Syscall::FsOp` (`0..=29`) and `validate_user_range()`, crafting corrupt ZirvFS Uberblocks / GPT tables / FAT32 BPBs, and auditing `unsafe` kernel/driver boundaries in your own environments is encouraged.
- Do not test against third-party networks, external hosts, or shared infrastructure you do not own.
- Researchers following coordinated disclosure will be credited in the published GitHub Security Advisory and release notes (unless anonymity is preferred).

---

## In-Scope Security Boundaries

See the full [Security Architecture &amp; Threat Model](Security-Architecture-and-Threat-Model) for deep technical verification details:

1. **Ring-0 / Ring-3 Hardware Isolation:** `SYSCALL`/`SYSRET` privilege entry masks `IF/TF/DF/AC` (`MSR_FMASK = 0x0004_0700`), swaps to 64 KiB per-thread kernel stacks via `SWAPGS`, enforces `CR4.SMEP`, **`CR4.SMAP`** (with strict `STAC`/`CLAC` TOCTOU-free usercopy helpers), **`CR4.UMIP`**, and `EFER.NXE`, isolates Double Fault (`#DF`) and `#NMI` on dedicated TSS `IST1`/`IST2` stacks, and validates all Ring-3 pointers with `validate_user_range()` against `USER_ADDR_MAX` (`0x0000_7FFF_FFFF_0000`).
2. **Unforgeable Generational Capabilities & Audit Ring:** 32-bit `Handle` values pack `(generation: u16, index: u16)` to eliminate ABA and stale-handle replay, enforcing 11-bit `Rights` attenuation (`DEFAULT_VMO` omits `EXECUTE` by default). All rights violations, Boot-ESP blocks, read-only root denials, and crypto unlocks are recorded in the Ring-0 **Security Audit Ring** (`Syscall::SecurityOp = 98`, `sec status|audit|verify|random`).
3. **ZirvFS v2.0 Authenticated Encryption, Persistence & Sealed RootFS:**
   - **Sealed Read-Only ISO RootFS (`/`):** `\boot\rootfs.zirvfs` is verified at boot against its 4-way CRC32C Uberblocks, `ZIRVMET1` SHA-256 checkpoint, and `\boot\rootfs.sha256` Merkle root (`dm-verity`-style) before mounting strictly read-only at `/`.
   - **Pure-Rust RFC 8439 ChaCha20-Poly1305 AEAD Encryption at Rest:** Volumes formatted with `mkfs.zirvfs ... --encrypt <pass>` derive 256-bit master keys via **PBKDF2-HMAC-SHA256** (random 16-byte salt from the kernel `RDRAND`/`RDSEED`/`RDTSC` SHA-256 DRBG entropy pool), encrypt every 4 KiB block with unique `(txg, block_id)` nonces + path-bound AAD, and volatile-zeroize master keys on `fs lock`.
   - **Per-File WORM Immutability (`fs protect`):** Files marked `IMMUTABLE` reject overwrite, truncation, rollback, and deletion.
   - **AHCI Write-Lock & Boot-ESP Guard:** Physical SATA drives boot read-only unless explicitly unlocked by kernel format/partition tools; `guard_boot_esp()` blocks destructive operations (`mkfs.*`, `format`, `part init|add`, `wipefs`) on the live UEFI Boot ESP unless `--force` is explicitly provided.
   - **Path & Syscall Sanitization:** `normalize_path()` rejects `..` traversal, backslashes, empty paths, and oversized paths; `Syscall::FsOp` caps transfer sizes and copies all userspace strings/structs into kernel-owned buffers via SMAP-guarded `copy_from_user_*`.
4. **ZirvNet v1.0 Defensive Parsing:** Zero-panic slice bounds checks across Ethernet II, ARP, IPv4, ICMPv4, UDP, DHCPv4, DNS (with compression-pointer loop guards), and TCP; fixed-capacity aging ARP (32) and DNS TTL (32) tables prevent heap-exhaustion DoS.
5. **Zero-Crate Supply Chain & Minimalist Web Security:**
   - `0` external Rust crates in `Cargo.lock` (enforced on every CI run), `0` C files, SHA-256 Git repository format, weekly Dependabot checks, and GitHub CodeQL (`security-extended`) for `rust`, `javascript-typescript`, and `actions`.
   - The official website (`site/`) is built in pure HTML/CSS/JS with **0 external scripts**, **0 inline SVGs**, safe DOM `textContent` construction for external API payloads, and strict HTTPS origin checks on release asset links.

---

## Explicit Experimental Notices & Current Limitations

ZirvOS is under active systems engineering and is **not yet suitable for confidential production workloads or untrusted multi-tenant environments**. Known limitations tracked on our [Security Roadmap](Security-Architecture-and-Threat-Model#8-security-roadmap):

- **Partial Transport Encryption:** ZirvWeb HTTPS and GitHub API checks use pure-Rust TLS 1.3 (X25519 + ChaCha20-Poly1305), but X.509 trust-chain pinning is still pending and plain `http`, DNS, DHCP and ARP remain unencrypted. Do not transmit secrets over untrusted networks.
- **Deterministic Load Addresses (ASLR Pending):** `CR4.SMEP`, `CR4.SMAP`, `CR4.UMIP`, and `EFER.NXE` are enforced, while kernel (`0xFFFF_FFFF_8000_0000`) and Ring-3 ELF (`0x0000_0000_0040_0000`) load addresses remain deterministic until KASLR and Ring-3 PIE ASLR land.
- **Unsigned UEFI Bootloader:** Prebuilt `BOOTX64.EFI` and `zirvos.iso` images are not yet UEFI Secure Boot signed; disable Secure Boot on bare metal and always verify release downloads via `SHA256SUMS.txt`.
- **In-Kernel Drivers:** Core PCIe/AHCI/NIC/GPU/HDA drivers currently run in Ring-0; migrating non-critical drivers into isolated Ring-3 capability domains (`Rights::HARDWARE`) is planned.

---

## Verifying Official Release Artifacts

Every automated GitHub Release publishes `SHA256SUMS.txt` and `build-manifest.json` generated directly in GitHub Actions:

```bash
# Linux / macOS
sha256sum -c SHA256SUMS.txt
```

```powershell
# Windows PowerShell
Get-Content SHA256SUMS.txt | ForEach-Object {
    $expected, $file = $_ -split '\s+', 2
    if (Test-Path $file) {
        $actual = (Get-FileHash -Algorithm SHA256 $file).Hash.ToLowerInvariant()
        Write-Host ("{0,-36} {1}" -f $file, $(if ($actual -eq $expected) { "OK" } else { "MISMATCH!" }))
    }
}
```
