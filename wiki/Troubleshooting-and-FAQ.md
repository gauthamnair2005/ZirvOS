# Troubleshooting and FAQ

## Common Issues & Fixes

### QEMU stops at the UEFI `Shell>` prompt
- Verify you are passing an x86_64 OVMF firmware (`OVMF_CODE.fd` / `edk2-x86_64-code.fd`) and that `EFI/BOOT/BOOTX64.EFI` exists inside the ESP partition.

### Mouse cursor does not align with the QEMU window
- Add `-device virtio-tablet-pci` to your QEMU launch command so ZirvOS enables seamless absolute pointer coordinates.

### `net info` shows link down or no IPv4 address
- Ensure a supported NIC is attached (`-netdev user,id=net0 -device e1000e,netdev=net0`, `virtio-net-pci`, or `rtl8139`).
- Run `net dhcp` in ZirvShell to renew the DHCPv4 lease.

### `format sata0 ...` or `part init sata0` returns `AccessDenied`
- `sata0` is the live UEFI Boot ESP protected by ZirvFS's `guard_boot_esp()`.
- Attach a secondary virtual/physical SATA drive (`sata1`) for formatting experiments, or explicitly pass `--force` if you intend to wipe the boot medium.

### How do I switch between Light Mode and Dark Mode quickly?
- Press **`Alt + L`** anywhere on the ZirvUI desktop, or open **Settings → Personalize**.

### How do I capture kernel boot and panic logs?
- Pass `-serial stdio` (or `-serial file:boot.log`) to QEMU. Complete Ring-0 boot logs, SMP bring-up, PCIe enumeration, ZirvFS scrub details, and any fault diagnostics stream over COM1 (`0x3F8`).

### Why does ZirvOS have 0 external crates?
- Every driver, filesystem, TCP/IP protocol, 3D engine, and compositor is authored in-repo in pure Rust to eliminate third-party supply-chain risk and guarantee deterministic bare-metal `#![no_std]` builds.
