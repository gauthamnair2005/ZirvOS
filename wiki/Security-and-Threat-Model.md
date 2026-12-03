# Security and Threat Model

> **Private Vulnerability Reporting:** Do not open public issues for security bugs. Submit private advisories via [GitHub Private Vulnerability Reporting](https://github.com/gauthamnair2005/ZirvOS/security/advisories/new).

---

## Supported Versions & SLAs

| Version / Severity | Status / Ack | Target Remediation |
| :--- | :--- | :--- |
| **`v0.5.x`** (current `main`) | Active | Full patches, CodeQL, zero-crate audit |
| **`v0.4.x`** | Maintenance | Upgrade to latest `main` release |
| Critical (`CVSS 9.0–10.0`) | ≤ 48 hours | 7 – 14 days |
| High (`CVSS 7.0–8.9`) | ≤ 72 hours | 14 – 21 days |
| Medium (`CVSS 4.0–6.9`) | ≤ 72 hours | 21 – 30 days |

---

## Core Security Defenses

1. **Ring-0 / Ring-3 Hardware Isolation:** `MSR_FMASK = 0x0004_0700` clears `IF/TF/DF/AC` on `SYSCALL`; `SWAPGS` switches to per-CPU stacks; `CR4.SMEP`, `EFER.NXE`, and TSS `IST1`/`IST2` are active; `validate_user_range()` bounds-checks every Ring-3 pointer against `USER_ADDR_MAX`.
2. **Generational Capabilities:** 32-bit `(generation: u16, index: u16)` handles defeat ABA replay; strict 11-bit `Rights` attenuation; `DEFAULT_VMO` omits `EXECUTE`.
3. **ZirvFS Integrity &amp; Boot-ESP Guard:** CRC32C per-block authentication, 4-way mirrored Uberblocks, FIPS 180-4 SHA-256 Merkle commits, default AHCI read-only lock, and `guard_boot_esp()` blocking destructive operations on the live Boot ESP unless `--force` is passed.
4. **ZirvNet Parser Hardening:** Zero-panic checked slicing, IPv4/UDP/TCP checksum validation, DNS pointer-loop guards, and fixed-capacity aging ARP (32) / DNS (32) tables.
5. **Zero-Crate Supply Chain:** `0` external crates in `Cargo.lock` (CI-enforced), SHA-256 Git repository, GitHub CodeQL (`rust`, `javascript-typescript`, `actions`), weekly Dependabot, pure HTML/CSS/JS zero-SVG site, and `SHA256SUMS.txt` per release.

---

## Experimental Notices

- **ZirvNet v1.0** is currently plaintext IPv4/TCP/HTTP/DNS (TLS 1.3 &amp; DoH/DoT planned).
- **ZirvFS v1.0** checksums verify integrity against corruption, not at-rest confidentiality (AEAD encryption planned for ZirvFS v2).
- **KASLR, Ring-3 ASLR, `CR4.SMAP`, and UEFI Secure Boot signing** are planned roadmap milestones.

Full details: [SECURITY.md](https://github.com/gauthamnair2005/ZirvOS/blob/main/SECURITY.md) · [Security Architecture Manual](https://gauthamnair2005.github.io/ZirvOS/docs.html?doc=security-architecture)
