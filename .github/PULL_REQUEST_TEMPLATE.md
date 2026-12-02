## Summary

<!-- Describe what this PR changes and why -->

## Affected Subsystems

- [ ] `zirvos-abi` / `zirvos-boot`
- [ ] `zirvos-kernel` (Core / Memory / SMP / Syscalls / Drivers)
- [ ] `ZirvNet v1.0`
- [ ] `ZirvFlux` / `Zirv3D v2.0`
- [ ] `ZirvUI` / `ZirvShell`
- [ ] Documentation / Website / CI &amp; Security

## Verification & Security Checklist

- [ ] Zero external crates added (`Cargo.lock` remains 100% pure workspace)
- [ ] Any new `unsafe` blocks are strictly bounded and documented with `// SAFETY:` comments
- [ ] New Ring-3 syscalls validate user pointers via `validate_user_range()` and enforce `Rights`
- [ ] Tested boot cleanly in QEMU (`.\scripts\build.ps1 -Release -RunQemu` or `./scripts/build-ci.sh`)
- [ ] Updated relevant docs (`docs/user-guide.md`, `docs/developer-guide.md`, or `docs/security-architecture.md`)
