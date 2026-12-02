# Contributing to ZirvOS

Thank you for your interest in contributing to **ZirvOS**! Every component—from the UEFI bootloader and Zirvium hybrid kernel to ZirvFlux, Zirv3D v2.0, ZirvNet v1.0, and ZirvUI—is crafted from scratch in **100% pure Rust** with **zero external crate dependencies**.

---

## Core Engineering Principles

1. **Zero External Crates (`#no_std`):** Do not add third-party crates from crates.io to workspace `Cargo.toml` files. Our CI Security &amp; Supply-Chain audit enforces `0` external dependencies in `Cargo.lock`.
2. **Non-POSIX Capability Design:** New kernel services should expose structured, capability-gated syscalls (`crates/zirvos-abi`) rather than legacy POSIX string-path / `errno` interfaces.
3. **Minimal, Audited `unsafe`:** Restrict `unsafe` to hardware MMIO/DMA, inline assembly (`arch/`, `simd.rs`), linker-boundary FFI, and low-level memory primitives—always accompanied by a `// SAFETY:` invariant explanation.
4. **Cross-Platform Build Cleanliness:** Keep `include_bytes!` paths forward-slash (`/`) so builds succeed identically on Windows PowerShell (`scripts/build.ps1`) and Linux CI (`scripts/build-ci.sh`).

---

## Repository Note: SHA-256 Git Object Format

This repository uses Git's native **SHA-256** object format (`object-format=sha256`), requiring **Git 2.42+**:

```bash
git clone https://github.com/gauthamnair2005/ZirvOS.git
cd ZirvOS
```

---

## Local Development Workflow

1. Install stable Rust and the bare-metal targets:
   ```bash
   rustup target add x86_64-unknown-uefi x86_64-unknown-none
   ```
2. Build and test in QEMU:
   - **Windows:** `.\scripts\build.ps1 -Release -RunQemu -Ram 4G -Smp 4`
   - **Linux/macOS:** `./scripts/build-ci.sh dev release`
3. Verify zero compiler warnings and clean boot telemetry on COM1 serial output.
4. Read the full [Developer &amp; Kernel Manual](docs/developer-guide.md) before modifying kernel memory maps, syscall numbers, or lock ordering.

---

## Commit Conventions & Automated Releases

Pushes to `main` automatically trigger `.github/workflows/ci-release.yml`:

| Commit Prefix / Tag | Effect on Next Automated Release |
| :--- | :--- |
| `fix:`, `perf:`, `refactor:`, `chore:` | Bumps **patch** (`v0.3.0` → `v0.3.1`) |
| `feat:` or `[minor]` | Bumps **minor** (`v0.3.0` → `v0.4.0`) |
| `feat!:` / `BREAKING CHANGE` / `[major]` | Bumps **major** (or minor pre-1.0) |
| `[skip release]` | Builds &amp; verifies in CI without publishing a new GitHub Release |

---

## Security Issues

Never submit security vulnerabilities via public Issues or Pull Requests. Follow [SECURITY.md](SECURITY.md) to report vulnerabilities privately via GitHub Security Advisories.
