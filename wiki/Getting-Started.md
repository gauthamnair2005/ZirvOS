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
- **Linux / macOS Packaging Tools (for disk image creation):** `dosfstools`, `mtools`, `zip`, `gzip`.

---

## 2. Option A: Boot a Prebuilt GitHub Release

1. Download `zirvos-<version>-uefi.img.gz` and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/gauthamnair2005/ZirvOS/releases/latest).
2. Verify the SHA-256 checksum:
   ```bash
   sha256sum -c SHA256SUMS.txt
   ```
3. Decompress the 64 MiB FAT32 UEFI disk image:
   ```bash
   gunzip zirvos-v0.5.0-uefi.img.gz
   ```
4. Launch in QEMU:
   ```bash
   qemu-system-x86_64 -machine q35 -cpu qemu64,+smep,+pdpe1gb -smp 4 -m 4G \
     -vga std -global VGA.vgamem_mb=128 \
     -netdev user,id=net0 -device e1000e,netdev=net0 \
     -device intel-hda -device hda-duplex -device virtio-tablet-pci \
     -serial stdio \
     -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE.fd \
     -drive format=raw,file=zirvos-v0.5.0-uefi.img
   ```

---

## 3. Option B: Build & Run from Source

### Windows (PowerShell)
```powershell
# Clone repository (SHA-256 Git supported in Git 2.38+)
git clone https://github.com/gauthamnair2005/ZirvOS.git
cd ZirvOS

# Build all 5 release targets and stage build\esp\
.\scripts\build.ps1 -Release

# Build & launch interactively in QEMU (auto-detects WHPX or multi-threaded TCG)
.\scripts\build.ps1 -Release -RunQemu -Ram 4G -Smp 4 -VramMb 128

# Optional: VirtIO-GPU 1.0 display driver
.\scripts\build.ps1 -Release -RunQemu -Gpu virtio -Ram 4G -Smp 4

# Optional: Sync README telemetry & build-manifest.json locally
.\scripts\build.ps1 -Release -SyncReadme
```

### Linux / macOS (Bash)
```bash
git clone https://github.com/gauthamnair2005/ZirvOS.git
cd ZirvOS

rustup target add x86_64-unknown-uefi x86_64-unknown-none
./scripts/build-ci.sh dev release
gunzip -c build/dist/zirvos-dev-uefi.img.gz > build/zirvos.img
```

---

## 4. Attaching a Real Virtual AHCI SATA Disk for ZirvFS Formatting

To experiment with `part`, `mkfs.zirvfs`, `mkfs.fat32`, `mount`, `fsck`, and `disk bench` on a real AHCI SATA drive (`sata1`) without touching the protected Boot ESP (`sata0`):

```bash
# 1. Create a blank 64 MiB raw disk image
dd if=/dev/zero of=data_disk.img bs=1M count=64

# 2. Append these flags to your qemu-system-x86_64 command:
  -drive id=zirvsata,if=none,format=raw,file=data_disk.img \
  -device ide-hd,drive=zirvsata,bus=ide.1
```

Once booted into **ZirvUI** (or **ZirvShell**), open **Terminal** and run:
```text
zirv> lsblk
zirv> part init sata1
zirv> part add sata1 zirvfs 32 corpdata
zirv> mkfs.zirvfs sata1 satavault parity hdd
zirv> fs write memo.txt Hello from AHCI SATA ZirvFS
zirv> fs corrupt memo.txt
zirv> fsck
zirv> fs cat memo.txt
```

---

## 5. Flashing a Bootable UEFI USB Drive (Bare Metal)

> **Warning:** Double-check your target device path before writing raw sectors to physical storage. Disable **UEFI Secure Boot** in firmware settings until signed EFI builds ship.

```bash
# Linux (replace /dev/sdX with your USB drive)
gunzip -c zirvos-v0.5.0-uefi.img.gz | sudo dd of=/dev/sdX bs=4M status=progress conv=fsync
```

Alternatively, format any USB flash drive as **FAT32** and extract `zirvos-<version>-esp.zip` directly to the root of the drive so `EFI/BOOT/BOOTX64.EFI` and `EFI/ZIRVOS/*.ELF` exist at the top level.

---

## 6. Keyboard Shortcuts & Serial Debugging

| Shortcut / Channel | Action |
| :--- | :--- |
| `Alt + L` | Instantly toggle **Executive Light Mode** and **Executive Dark Mode** |
| Right-click Desktop / Taskbar | Open context menu (Sort icons, Toggle theme, Pin/Unpin, Settings) |
| Drag Taskbar Tab | Reorder open or pinned applications on the taskbar |
| `-serial stdio` (COM1 `0x3F8`) | Streams complete Ring-0 kernel boot, SMP, PCIe, AHCI, ZirvFS, and ZirvNet diagnostics |

---

## 7. Troubleshooting FAQ

| Symptom | Cause &amp; Fix |
| :--- | :--- |
| QEMU hangs at UEFI shell (`Shell>`) | Ensure OVMF code image matches x86_64 and `EFI/BOOT/BOOTX64.EFI` exists inside the ESP drive. |
| Mouse cursor drifts or hits edge | Pass `-device virtio-tablet-pci` so ZirvOS uses seamless absolute coordinates instead of relative PS/2 deltas. |
| No network in ZirvShell (`net info`) | Attach `-netdev user,id=net0 -device e1000e,netdev=net0` (or `virtio-net-pci` / `rtl8139`) and run `net dhcp`. |
| `format sata0 ...` returns Access Denied | `sata0` is the live UEFI Boot ESP protected by `guard_boot_esp()`. Attach a secondary disk (`sata1`) or explicitly pass `--force`. |
| Slow emulation on software TCG | Add `-accel tcg,thread=multi,tb-size=512` (Linux/macOS) or `-accel whpx,kernel-irqchip=off` (Windows) / `-enable-kvm` (Linux). |
