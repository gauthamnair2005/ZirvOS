# Getting Started

This page covers running prebuilt **ZirvOS** UEFI images, building all 5 pure-Rust binaries from source, attaching virtual SATA drives for ZirvFS formatting, and flashing bare-metal UEFI USB drives.

---

## 1. Run a Prebuilt GitHub Release (Fastest)

1. Download `zirvos-<version>-uefi.img.gz` and `SHA256SUMS.txt` from [Latest Releases](https://github.com/gauthamnair2005/ZirvOS/releases/latest).
2. Verify checksums:
   ```bash
   sha256sum -c SHA256SUMS.txt
   ```
3. Decompress and boot with QEMU + OVMF:
   ```bash
   gunzip zirvos-v0.5.0-uefi.img.gz
   qemu-system-x86_64 -machine q35 -cpu qemu64,+smep,+pdpe1gb -smp 4 -m 4G \
     -vga std -global VGA.vgamem_mb=128 \
     -netdev user,id=net0 -device e1000e,netdev=net0 \
     -device intel-hda -device hda-duplex -device virtio-tablet-pci \
     -serial stdio \
     -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE.fd \
     -drive format=raw,file=zirvos-v0.5.0-uefi.img
   ```

---

## 2. Build & Boot from Source

ZirvOS has **zero external Rust crates** — no crates.io network fetch is required.

### Windows (PowerShell)
```powershell
git clone https://github.com/gauthamnair2005/ZirvOS.git
cd ZirvOS
rustup target add x86_64-unknown-uefi x86_64-unknown-none

# Build all 5 release targets
.\scripts\build.ps1 -Release

# Build and boot in QEMU
.\scripts\build.ps1 -Release -RunQemu -Ram 4G -Smp 4 -VramMb 128

# Optional: VirtIO-GPU 1.0 hardware display driver
.\scripts\build.ps1 -Release -RunQemu -Gpu virtio -Ram 4G -Smp 4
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

## 3. Attach a Secondary AHCI SATA Drive for ZirvFS

To test `part`, `mkfs.zirvfs`, `mkfs.fat32`, `mount`, `fsck`, and `disk bench` on a physical/virtual SATA drive (`sata1`):

```bash
dd if=/dev/zero of=sata_test.img bs=1M count=64
# Append to QEMU:
#   -drive id=zirvsata,if=none,format=raw,file=sata_test.img \
#   -device ide-hd,drive=zirvsata,bus=ide.1
```

---

## 4. Bare-Metal UEFI USB Installation

Disable **UEFI Secure Boot** in firmware settings, then either write `zirvos-<version>-uefi.img` directly with `dd` or extract `zirvos-<version>-esp.zip` onto any FAT32 USB drive so `EFI/BOOT/BOOTX64.EFI` and `EFI/ZIRVOS/*.ELF` sit at the partition root.

See also: [[Architecture Overview]] · [[ZirvFS Filesystem and Disk Tools]] · [[Troubleshooting and FAQ]]
