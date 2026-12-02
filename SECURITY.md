# Security Policy & Notices

ZirvOS (**Zirvium Kernel**, **ZirvFlux**, **Zirv3D**, **ZirvNet**, **ZirvShell**, and **ZirvUI**) is an experimental, non-POSIX, capability-based x86_64 operating system written in 100% pure Rust. We take kernel isolation, memory safety, capability enforcement, and supply-chain integrity seriously and welcome responsible security research.

---

## Supported Versions

Security fixes are issued on the `main` branch and published automatically as versioned GitHub Releases with verifiable SHA-256 checksums.

| Version | Status | Security Updates |
| :--- | :---: | :--- |
| **`v0.3.x`** (latest on `main`) | :white_check_mark: Active | Full security patches, CodeQL scanning &amp; automated release builds |
| **`< v0.3.0`** | :x: Unsupported | Upgrade to the [latest release](https://github.com/gauthamnair2005/ZirvOS/releases/latest) |

---

## Reporting a Vulnerability (Private Disclosure)

**Please do NOT open a public GitHub Issue, Pull Request, or Discussion for suspected security vulnerabilities.**

Use GitHub's native **Private Vulnerability Reporting** channel so maintainers can investigate, patch, and publish a coordinated advisory safely:

1. **Preferred Channel (GitHub Security Advisory):**  
   Open a private report directly at:  
   **https://github.com/gauthamnair2005/ZirvOS/security/advisories/new**
2. **What to Include in Your Report:**
   - Affected subsystem / crate (e.g., `zirvos-kernel/src/syscall`, `zirvnet/tcp`, `zirvos-boot`, `zirv-ui`).
   - Exact commit SHA or release tag (e.g., `v0.3.0`).
   - Reproduction steps, QEMU flags (`-Gpu`, `-Accel`, `-Ram`, `-Smp`), or minimal Ring-3 / packet proof-of-concept.
   - Impact assessment (e.g., Ring-3 → Ring-0 privilege escalation, kernel panic / DoS via malformed network frame, capability bypass, out-of-bounds DMA/MMIO write).
   - Suggested remediation or patch, if available.

### Response & Disclosure SLAs

| Milestone | Target Timeline |
| :--- | :--- |
| Initial acknowledgement of private report | Within **72 hours** |
| Triage, reproduction &amp; severity classification (CVSS v3.1) | Within **7 days** |
| Patch development &amp; verification in QEMU | **14–30 days** (critical Ring-0/network issues prioritized) |
| Coordinated public disclosure &amp; GitHub Security Advisory | After fix release, or **90 days** maximum |

---

## Safe Harbor

We support good-faith security research conducted against your own local builds or QEMU/VM instances of ZirvOS:

- Testing local builds, fuzzing ZirvNet parsers (`eth`, `arp`, `ipv4`, `icmp`, `dhcp`, `dns`, `tcp`), auditing `unsafe` kernel/driver blocks, and probing Ring-3 syscall validation in your own environments is explicitly welcomed.
- Do not conduct testing against third-party networks or infrastructure you do not own.
- Researchers who follow this coordinated disclosure policy will be credited in the published GitHub Security Advisory and release notes (unless anonymity is requested).

---

## Architectural Security Guarantees & Scope

ZirvOS enforces defense-in-depth at both the hardware and capability ABI layers (see the full [Security Architecture &amp; Threat Model](docs/security-architecture.md) for deep technical details):

### In-Scope Security Boundaries
- **Ring-0 / Ring-3 Hardware Isolation:** `SYSCALL`/`SYSRET` privilege transitions (`MSR_FMASK = 0x0004_0700` masking `IF`/`TF`/`DF`/`AC`), `SWAPGS` per-CPU kernel stacks, dedicated TSS `IST1` (Double Fault) and `IST2` (NMI) stacks, `CR4.SMEP`, and `EFER.NXE`.
- **User Pointer Validation:** Every Ring-3 buffer passed via syscall is bounds-checked via `validate_user_range()` against `USER_ADDR_MAX` (`0x0000_7FFF_FFFF_0000`) to prevent kernel-half arbitrary read/write.
- **Unforgeable Generational Capabilities:** 32-bit `Handle` values encode `(generation: u16, index: u16)` to reject stale/closed/ABA handles, paired with 11-bit `Rights` attenuation (`DEFAULT_VMO` excludes `EXECUTE` by default).
- **Network Frame Parsing (`ZirvNet v1.0`):** Bounds-checked Ethernet II, ARP, IPv4, ICMPv4, UDP, DHCPv4, DNS (including compression-pointer loop guards), and TCP parsers; fixed-size aging ARP/DNS/Route tables preventing unbounded heap exhaustion.
- **Zero-Dependency Supply Chain:** `0` external Rust crates (`Cargo.lock` verified automatically in CI), `0` C files, SHA-256 Git repository object format, and automated `SHA256SUMS.txt` artifacts on every release.

### Explicit Experimental Notice / Current Limitations
ZirvOS is under active engineering development and is **not yet recommended for storing sensitive production data or untrusted multi-tenant workloads**. Known current limitations tracked on our [Security Roadmap](docs/security-architecture.md#security-roadmap):
- **Plaintext Networking Only:** `ZirvNet v1.0` currently implements IPv4, ARP, ICMP, DHCPv4, DNS, TCP, and HTTP/1.1 without TLS 1.3 or DNS-over-HTTPS/TLS encryption.
- **No KASLR / User ASLR / SMAP Yet:** Kernel image (`0xFFFF_FFFF_8000_0000`) and default user VMA (`0x0000_0000_0040_0000`) currently use deterministic static load addresses; `CR4.SMAP` enforcement is planned.
- **No UEFI Secure Boot Signing Yet:** Prebuilt release images (`BOOTX64.EFI`) are unsigned; verify downloaded artifacts using `SHA256SUMS.txt`.
- **In-Kernel Drivers:** Core PCIe/NIC/GPU/AHCI/HDA drivers currently execute in Ring-0 (`DriverDomain::InKernel`); migrating non-critical drivers to Ring-3 capability domains (`Rights::HARDWARE`) is planned.

---

## Verifying Official Releases

Every automated release published on [GitHub Releases](https://github.com/gauthamnair2005/ZirvOS/releases) includes a `SHA256SUMS.txt` file generated directly inside GitHub Actions:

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
        Write-Host ("{0,-34} {1}" -f $file, $(if ($actual -eq $expected) { "OK" } else { "MISMATCH!" }))
    }
}
```
