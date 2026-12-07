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

### Bare-metal laptop keyboard, touchpad, Intel iGPU transparency & heartbeat check
- Watch the **bottom-right taskbar clock (`HH:MM:SS`)** — live ticking seconds confirm the 250 Hz LAPIC timer, RTC, and ZirvUI event loop are active.
- Press the **`Windows` / `Super`** key to toggle the Start Menu, **`Tab` / `Shift + Tab` + `Enter`** to navigate any icon, Start Menu tile, or ZirvSDK app without a mouse, **`Alt + T`** to open Terminal, **`Alt + V`** for the Clipboard Manager, or **`Caps Lock`** to verify PS/2 (`0xED`) / USB HID LEDs.
- **Intel 10th-Gen+ iGPU Transparency:** ZirvOS includes a native Intel iGPU driver (`intel_gpu.rs`) that reads PCI `GGC (0x50)` stolen VRAM (e.g., Comet Lake-U UHD 610 GT1) so Crystal Glass transparency works automatically on bare-metal laptops.
- **Touchpad / USB Mouse Diagnostics:** On 7th–14th Gen Intel laptops, ZirvOS probes Intel LPSS DesignWare I2C (`intel-i2c-hid`), PS/2 AUX (`ps2-mouse`, with `0xFF` touchpad reset recovery), and USB 3.x xHCI + Hubs (`xhci-usb-hid`). Open Terminal (`Alt + T`) and run `dmesg | filter i2c`, `dmesg | filter ps2`, and `dev list` to inspect live hardware probe output from `/run/boot.log`.
- Laptops without a physical COM1 serial port are automatically detected via the 16550 scratch register (`COM1 + 7`), preventing floating-port `0xFF` poll loops.

### How do I switch between Light Mode and Dark Mode quickly?
- Press **`Alt + L`** anywhere on the ZirvUI desktop, or open **Settings → Personalize**. Press **`Alt + T`** to launch Terminal.

### How do I capture kernel boot and panic logs?
- Pass `-serial stdio` (or `-serial file:boot.log`) to QEMU. Complete Ring-0 boot logs, SMP bring-up, PCIe enumeration, ZirvFS scrub details, and any fault diagnostics stream over COM1 (`0x3F8`).

### Why does ZirvOS have 0 external crates?
- Every driver, filesystem, TCP/IP protocol, 3D engine, and compositor is authored in-repo in pure Rust to eliminate third-party supply-chain risk and guarantee deterministic bare-metal `#![no_std]` builds.
