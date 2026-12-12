# Getting Started with ZirvOS

This guide walks through downloading prebuilt UEFI images, building all 5 pure-Rust binaries from source, booting ZirvOS in QEMU (with optional secondary AHCI SATA disks and VirtIO-GPU acceleration), flashing bare-metal UEFI USB drives, and troubleshooting common setups.

---

## 1. System Requirements

### Running Prebuilt Releases (No Rust Needed)
- **Emulator:** QEMU (`qemu-system-x86_64` v7.0+) with **OVMF** (`edk2-x86_64-code.fd` / `OVMF_CODE.fd`), **or** an x86_64 UEFI PC (with Secure Boot disabled).
- **Recommended VM Resources:** `2 GiB – 4 GiB` RAM, `2 – 4` vCPUs, `64 – 128 MiB` VRAM.

### Building from Source
- **Rust Toolchain:** Stable `rustc` + `cargo` (2021 edition). Zero external crates are downloaded (`Cargo.lock` has `0` external dependencies).
- **Bare-Metal &amp; UEFI Targets:**
  ```bash
  rustup target add x86_64-unknown-uefi x86_64-unknown-none
  ```
- **NASM Assembler (`2.15+`):** Required by `crates/zirvos-kernel/build.rs` to assemble the 5 native x86_64 ELF64 kernel assembly modules (`isr_trap.asm`, `syscall_context.asm`, `ap_trampoline.asm`, `hw_io.asm`, `fb_blit.asm`). Place `nasm` on `PATH` (or `D:\nasm\nasm.exe` on Windows; `sudo apt install nasm` on Debian/Ubuntu).
- **Linux / macOS Packaging Tools (for disk image creation):** `nasm`, `dosfstools`, `mtools`, `zip`, `gzip`.

---

## 2. Option A: Boot the Prebuilt UEFI OS ISO (Linux/Windows Style)

ZirvOS ships a real **El Torito UEFI Bootable ISO (`zirvos-<version>.iso`)** with a slim `EFI/BOOT/BOOTX64.EFI` loader, `\boot\zirvium.elf`, and a SHA-256 Merkle-sealed Read-Only **ZirvFS v2.0** root image (`\boot\rootfs.zirvfs`) mounted at `/`, paired with RAM `tmpfs` at `/tmp` &amp; `/run` and auto-mounted persistent `ZirvFS`/`exFAT` data drives under `/mnt/*`.

1. Download `zirvos-<version>.iso` (or `zirvos-<version>-uefi.img.gz`) and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/gauthamnair2005/ZirvOS/releases/latest).
2. Verify the SHA-256 checksum:
   ```bash
   sha256sum -c SHA256SUMS.txt
   ```
3. Launch the bootable OS ISO directly in QEMU:
   ```bash
   qemu-system-x86_64 -machine q35 -cpu qemu64,+smep,+smap,+rdrand,+pdpe1gb -smp 4 -m 4G \
     -vga std -global VGA.vgamem_mb=128 \
     -netdev user,id=net0 -device e1000e,netdev=net0 \
     -device intel-hda -device hda-duplex -device virtio-tablet-pci \
     -serial stdio \
     -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE.fd \
     -cdrom zirvos-v1.0-beta.iso
   ```

---

## 3. Option B: Build & Run from Source

### Windows (PowerShell)
```powershell
# Clone repository (SHA-256 Git supported in Git 2.38+)
git clone https://github.com/gauthamnair2005/ZirvOS.git
cd ZirvOS

# Build all 5 release targets, pack boot\rootfs.zirvfs, and create build\dist\zirvos.iso
.\scripts\build.ps1 -Release

# Build & boot build\dist\zirvos.iso interactively in QEMU (auto-detects WHPX or TCG)
.\scripts\build.ps1 -Release -RunQemu -Ram 4G -Smp 4 -VramMb 128

# Optional: VirtIO-GPU 1.0 display driver or legacy ESP directory boot (-BootEsp)
.\scripts\build.ps1 -Release -RunQemu -Gpu virtio -Ram 4G -Smp 4
```

### Linux / macOS (Bash)
```bash
git clone https://github.com/gauthamnair2005/ZirvOS.git
cd ZirvOS

rustup target add x86_64-unknown-uefi x86_64-unknown-none
./scripts/build-ci.sh dev release
# Bootable UEFI OS ISO ready at: build/dist/zirvos.iso
```

---

## 4. Attaching Persistent ZirvFS v2.0 (Encrypted) & Microsoft exFAT SATA Disks

To attach real AHCI SATA drives alongside the bootable OS ISO (`zirvos.iso`):

```bash
# 1. Create two blank 64 MiB raw disk images
dd if=/dev/zero of=zirvfs_vault.img bs=1M count=64
dd if=/dev/zero of=exfat_share.img bs=1M count=64

# 2. Append AHCI SATA drives to your qemu-system-x86_64 -cdrom zirvos.iso command:
  -device ahci,id=ahci0 \
  -drive id=disk0,if=none,format=raw,file=zirvfs_vault.img -device ide-hd,drive=disk0,bus=ahci0.0 \
  -drive id=disk1,if=none,format=raw,file=exfat_share.img  -device ide-hd,drive=disk1,bus=ahci0.1
```

Once booted into **ZirvUI**, open **Terminal** and run:
```text
zirv> mount                                             # Inspect / (RO), /tmp, /run, /mnt/*
zirv> cat /etc/os-release                               # Read from sealed RO ZirvFS root
zirv> write /tmp/scratch.txt Hello RAM tmpfs            # Zero-wear volatile RAM storage
zirv> mkfs.zirvfs sata0 corpdata parity hdd --encrypt mysecret
zirv> write /mnt/sata0/secret.txt Encrypted_Data
zirv> fs commit "First encrypted snapshot"
zirv> fs protect secret.txt immutable                   # WORM protection
zirv> mkfs.exfat sata1 EXFATDRV                         # Cross-platform Microsoft exFAT
zirv> write /mnt/sata1/readme.txt Shared_with_Windows_and_Linux
zirv> sec status                                        # Inspect SMAP, SMEP, AEAD & RootFS Merkle
```
On the next cold reboot, ZirvOS automatically discovers and mounts `/mnt/sata0` (locked until `fs unlock mysecret`) and `/mnt/sata1` (`exfat`)!

---

## 5. Flashing a Bootable UEFI USB Drive (Bare Metal)

> **Warning:** Double-check your target device path before writing raw sectors to physical storage. Disable **UEFI Secure Boot** in firmware settings until signed EFI builds ship.

```bash
# Linux (replace /dev/sdX with your USB drive)
gunzip -c zirvos-v1.0-beta-uefi.img.gz | sudo dd of=/dev/sdX bs=4M status=progress conv=fsync
```

Alternatively, flash `zirvos-v1.0-beta.iso` (El Torito UEFI ISO) with Rufus/Ventoy/BalenaEtcher, or format any USB flash drive as **FAT32** and extract `zirvos-v1.0-beta-esp.zip` directly to the root of the drive so `EFI/BOOT/BOOTX64.EFI`, `boot/zirvium.elf`, `boot/rootfs.zirvfs`, and `boot/rootfs.sha256` exist at the top level.

### Bare-Metal Hardware Driver Coverage (`v1.0 Beta`)
- **Native x86_64 NASM Assembly Core (`crates/zirvos-kernel/asm/`):** Hand-written ELF64 assembly for SMAP-safe ISR traps (`isr_trap.asm`), hardened `SYSCALL`/`o64 sysret` + `fxsave64`/`fxrstor64` context switches (`syscall_context.asm`), 16→32→64-bit SMP AP wakeup (`ap_trampoline.asm`), fenced MMIO/DMA/`clflush`/PCI/TSC primitives (`hw_io.asm`), and non-temporal `movnti` VRAM blitting (`fb_blit.asm`).
- **Native Intel 10th-Gen+ iGPU Driver (`intel_gpu.rs`):** Detects Intel Gen9.5 / Gen11 / Gen12 / Xe integrated GPUs (including Comet Lake-U UHD 610 GT1), reads PCI `GGC (0x50)` stolen VRAM + UMA floor to unlock full **Crystal Glass** transparency on bare-metal laptops, enables PAT-WC VRAM, adds `PIPE_FRMCOUNT` hardware VBlank sync, and controls eDP PWM backlight.
- **Interrupts & MMIO (>4 GiB RAM):** Dedicated Uncacheable (`UC`) MMIO arena (`MMIO_UC_BASE`) for LAPIC, IOAPIC, xHCI, Intel LPSS I2C, AHCI, and Intel HDA; transparent **xAPIC-UC + x2APIC MSR** support; calibrated TSC microsecond/millisecond deadlines; MADT `gsi_base == 0` & Type-2 ISO routing.
- **Keyboards, Trackpads & USB Input:** Hardened **PS/2 8042** (Port 1 clock + `0xF4` scan enable + hardware `0xED` Caps/Num/Scroll Lock LEDs, independent Left/Right modifiers, clean `0xAA` Left Shift release, lock repeat guards, full Numpad + ISO keys, `0xFF` touchpad reset recovery, hybrid polling), **USB 3.x xHCI + HID** (`USBLEGSUP` BIOS handoff, Intel `CSZ=1` 64-byte contexts, Scratchpads, 1-level USB Hubs, live hot-plugging, shared `hid_parse.rs` report descriptor parser), **Intel Serial IO DesignWare I2C-HID** touchpads (Mouse Emulation + PTP Selective Reporting + dual polling), and **VirtIO-Tablet**.
- **COM1 Serial Auto-Probe & On-Screen `dmesg`:** Hardware 16550 scratch-register detection prevents phantom `0xFF` reads on laptops without COM1; all kernel boot messages are captured into `/run/boot.log` and inspectable live via `dmesg` in Terminal.

---

## 6. Keyboard Shortcuts, Tab Navigation, Clipboard & Serial Debugging

| Shortcut / Channel | Action |
| :--- | :--- |
| `Windows` / `Super` | Toggle the circular **Crystal Start Orb** Start Menu from anywhere |
| `Tab` / `Shift + Tab` + `Enter` | Universal keyboard-only UI focus navigation across Desktop icons, Start Menu, and every **ZirvSDK** app (works even without a mouse or touchpad!) |
| `Ctrl + C` / `Ctrl + X` / `Ctrl + V` / `Ctrl + A` | System-wide **Copy**, **Cut**, **Paste**, and **Select All** across Notes, Terminal, Calculator, and Unit Converter |
| `Alt + V` / `Ctrl + Shift + V` | Toggle the floating 8-slot Crystal Glass **Clipboard Manager** popup (`Up`/`Down`/`Tab` + `Enter` to paste, `Del` to remove, `Esc` to close) |
| `Alt + T` | Open / focus **ZirvOS Terminal** directly from the desktop |
| `Alt + L` / `Alt + W` / `Alt + X` | Toggle **Light / Dark Mode**, cycle 9 wallpapers, or **Maximize / Restore** the active window |
| `Alt + G` | Open / focus **Games** suite |
| `Esc` | Close Clipboard Manager / popups or toggle the **Start Menu** |
| Taskbar Clock (`HH:MM:SS`) | Live 1-second hardware RTC + scheduler heartbeat indicator |
| `dmesg` (in Terminal) | View `/run/boot.log` kernel hardware diagnostics (`dmesg \| filter i2c`, `dmesg \| filter ps2`, `dmesg \| filter gpu`) |
| `-serial stdio` (COM1 `0x3F8`) | Streams complete Ring-0 kernel boot, SMP, PCIe, AHCI, ZirvFS, and ZirvNet diagnostics (auto-skipped on laptops without COM1) |

---

## 7. Troubleshooting FAQ

| Symptom | Cause &amp; Fix |
| :--- | :--- |
| QEMU hangs at UEFI shell (`Shell>`) | Ensure OVMF code image matches x86_64 and `EFI/BOOT/BOOTX64.EFI` exists inside the ISO/ESP drive. |
| Mouse cursor drifts or hits edge in QEMU | Pass `-device virtio-tablet-pci` (or `-device qemu-xhci -device usb-kbd -device usb-mouse`) for seamless pointer input. |
| Bare-metal laptop touchpad unresponsive | Use **`Tab` / `Shift+Tab` + `Enter`** or **`Alt + T`** (or plug in a USB mouse via `xhci-usb-hid`) and run `dmesg \| filter i2c`, `dmesg \| filter ps2`, and `dev list` to inspect the exact touchpad bus/PCI IDs. |
| No network in ZirvShell (`net info`) | Attach `-netdev user,id=net0 -device e1000e,netdev=net0` (or `virtio-net-pci` / `rtl8139`) and run `net dhcp`. |
| `format sata0 ...` returns Access Denied | `sata0` is the live UEFI Boot ESP protected by `guard_boot_esp()`. Attach a secondary disk (`sata1`) or explicitly pass `--force`. |
| Slow emulation on software TCG | Add `-accel tcg,thread=multi,tb-size=512` (Linux/macOS) or `-accel whpx,kernel-irqchip=off` (Windows) / `-enable-kvm` (Linux). |
