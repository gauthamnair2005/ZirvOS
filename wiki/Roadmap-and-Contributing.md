# Roadmap and Contributing

## Core Engineering Invariants

Every pull request must preserve ZirvOS's foundational guarantees:
1. **Zero External Crates:** `Cargo.lock` must remain at `0` third-party dependencies (`crates.io` sources are blocked by `.github/workflows/security.yml`).
2. **Zero C Code:** 100% pure Rust (`#![no_std]`) across bootloader, kernel, drivers, shell, compositor, and desktop.
3. **Zero Compiler Warnings:** All 5 release targets (`zirvos-boot`, `zirvos-kernel`, `zirvos-init`, `zirv-shell`, `zirv-ui`) must build cleanly with `0` warnings.
4. **`unsafe` Discipline:** Document every `unsafe` block with a `// SAFETY:` comment; keep protocol parsers (`zirvnet/`) and ZirvFS metadata logic strictly safe Rust.
5. **QEMU Verification:** Verify changes live in QEMU before submitting PRs.

---

## Upcoming Roadmap (`v0.6+`)

- **Security Hardening:** `CR4.SMAP` + `STAC`/`CLAC` usercopy guards, KASLR &amp; Ring-3 PIE ASLR, UEFI Secure Boot signing, and SLSA release provenance.
- **ZirvFS v2:** Pure-Rust authenticated at-rest volume encryption (`XChaCha20-Poly1305`), multi-disk RAID pools, and direct GPT partition-offset mounting.
- **ZirvNet v2:** Pure-Rust TLS 1.3 (`X25519` + `ChaCha20-Poly1305` + `SHA-256`), HTTPS client, DNS-over-HTTPS/TLS, and IPv6 support.
- **Driver Isolation:** Migrate non-critical drivers (NIC, Audio, Storage) into Ring-3 capability domains using `Rights::HARDWARE`.

See [CONTRIBUTING.md](https://github.com/gauthamnair2005/ZirvOS/blob/main/CONTRIBUTING.md) and [CODE_OF_CONDUCT.md](https://github.com/gauthamnair2005/ZirvOS/blob/main/CODE_OF_CONDUCT.md) for contribution guidelines.
