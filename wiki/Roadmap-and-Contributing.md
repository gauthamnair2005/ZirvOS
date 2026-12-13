# Roadmap and Contributing

## Core Engineering Invariants

Every pull request must preserve ZirvOS's foundational guarantees:
1. **Zero External Crates:** `Cargo.lock` must remain at `0` third-party dependencies (`crates.io` sources are blocked by `.github/workflows/security.yml`).
2. **Zero C Code:** 100% pure Rust (`#![no_std]`) across bootloader, kernel, drivers, shell, compositor, and desktop.
3. **Zero Compiler Warnings:** All 5 release targets (`zirvos-boot`, `zirvos-kernel`, `zirvos-init`, `zirv-shell`, `zirv-ui`) must build cleanly with `0` warnings.
4. **`unsafe` Discipline:** Document every `unsafe` block with a `// SAFETY:` comment; keep protocol parsers (`zirvnet/`) and ZirvFS metadata logic strictly safe Rust.
5. **QEMU Verification:** Verify changes live in QEMU before submitting PRs.

---

## Completed in `v1.5 Beta`
- **Always-On Anti-Aliasing & GPU/iGPU/dGPU Acceleration:** Adaptive **8×8 (64-sample) MSAA** boot logo and **analytic polar-SDF** dual-orbital loading indicator across Ring-0 early boot and Ring-3 ZirvFlux, exact Euclidean SDF circles/rings, always-on Zirv3D **FXAA-Lite** edge anti-aliasing, baseline x86_64 **SSE2 128-bit SIMD** surface fill/blend kernels (zero AVX2 required), 64-byte PAT-WC non-temporal streaming blits, Intel UHD 610 Comet Lake eDP VBlank/Forcewake/PWM + posting fence, and multi-GPU/dGPU enumeration.
- **Mica & Acrylic Modern Metro UI + Revamped Lock Screen:** Smooth AA rounded Mica windows and Acrylic shell surfaces (with separate Crystal Glass theme), **Pine Forest** default wallpaper, revamped Lock & Login screen with giant bilinear-AA hero clock, top Wi-Fi/ACPI battery strip, 68px AA circular avatar medallion, AA password dots + Show/Hide toggle, interactive sound & brightness sliders, scrollable Wi-Fi/Bluetooth lists, redesigned Games Hub, native `100%–140%` UI scaling, and animated screensavers + hardware screen blanking.
- **Full ACPI Platform Power & Battery Support:** ACPI FADT/ECDT/DSDT/SSDT AML parser, laptop/desktop chassis detection, bounded-timeout laptop EC battery polling, Taskbar & Lock Screen battery percentage with pulsing **red low-battery warning light** (`<= 15%`), real ACPI FADT S5 hardware shutdown, and **Settings → Power & Saver**.
- **Zero-Lag Toast Notification Rendering:** Decoupled hardware-fast pointer compositing from notification toast lifetimes and eliminated distant bounding-box dirty-rect unions so cursor motion and frame rates stay silky smooth in both **Modern Metro** and **Crystal Glass** while toasts are visible.

## Completed in `v1.2 Beta`
- **Real Hardware Wi-Fi (`RTL8723DE`):** Complete PCIe MAC power-on (`card_enable_flow_8723d`), PCIe ASPM L0s/L1 disable, 512-byte PCIe EFUSE MAC/antenna decode (`0xD0`), TXDMA/Auto-LLT queues, official MAC/BB/AGC/RF register tables, RF SIPI 3-wire 2.4 GHz channel tuning & LCK calibration, exact 8-byte RXBD / 16-byte TXBD DMA rings, LTECOEX/PTA shared antenna arbiter with automatic S1/S0 single-antenna probing, and compressed built-in firmware.
- **Real Hardware Bluetooth (`RTL8723DE` & USB HCI):** Authentic `rtl8723d_fw.bin` + `rtl8723d_config.bin` (`ZPK1` + `/lib/firmware/rtl_bt/`) with exact `btrtl` patch fragment upload, generous final-fragment MCU reboot timeout, xHCI endpoint stall recovery & DMA cache flushes, sequential Classic BR/EDR + BLE Active Scan discovery, friendly remote device names, and A2DP audio sharing.
- **Bare-Metal Stability & Input:** Zero-deadlock Android USB tether/MTP hot-plugging, clean PS/2 ELAN touchpad reset/streaming recovery, clean SATA/NVMe vs LiveCD root detection, and consumer-friendly zero-jargon Settings UI.

## Completed in `v1.0 Beta`
- **Hardware & Storage:** non-mandatory AVX2 NASM CPU prober (safe on Pentium Gold 6405U), NVMe 1.4, ext4/FAT32/exFAT drivers + NTFS/Btrfs read-only, Intel iGPU transparency, generic touchpad + OEM F-keys.
- **Wireless:** full Realtek RTL8723DE Wi-Fi (WPA2-PSK) + USB Bluetooth HCI (BR/EDR + BLE) with Settings Wi-Fi/Bluetooth GUIs.
- **System:** LiveCD Installer, Login/Lock screen, multi-user + scoped `admin`, Run dialog, Start Menu search, `.zapp` App Store (animated), `.zupd` OTA updater, TLS 1.3 + SNTP time sync, ZirvWeb (HTML/CSS/ZirvJS) and ZirvOffice.

## Completed in `v0.7.0`
- **Centralized Crystal Glass UI &amp; ZirvSDK (`crates/zirv-sdk`):** File-governed `/etc/ui/theme.conf` design system (live `/tmp/ui-theme.conf` hot-reload via `Alt+R`), single-source declarative `Ui::hit_test` + `Ui::render` framework, 60 FPS integer cubic ease-out popup/window/toast animations, and 2-pass blurred Crystal Glass refraction.
- **Live Window Management:** 8-way edge &amp; corner live resizing with dynamic hardware-style resize cursors (`↔`, `↕`, `⤡`, `⤢`), connected 3-button **Minimize | Maximize/Restore | Close** titlebar pill, double-click titlebar maximize, drag-to-unmaximize, and `Alt+X`.
- **9 Curated Wallpapers, Circular Start Orb &amp; Pure-Black Boot Splash:** Added 4 native-HD procedural scenic landscapes (**Pine Forest**, **River Valley**, **Lush Meadow**, **Alpine Lake** with true mirrored reflections) alongside 5 atmospheric themes, smooth anti-aliased rounded Crystal Glass chrome with dynamic feathered white title glows and calibrated app content surfaces, a circular **Crystal Start Orb**, and a unified `#000000` early-kernel &amp; Ring-3 boot splash with the purely geometric **Tri-Facet Crystal Core** emblem and dual-orbital buffer progress circle.
- **12 Everyday Apps &amp; 8 Games:** Added **Paint Studio**, **Security**, **Calendar**, **Unit Converter**, **Prism Blocks**, **Crystal 2048**, **Cyber Pong**, and **Mine Sweeper**, and migrated **Files**, **Security**, **Settings**, **Task Manager**, **Notes**, **Calculator**, **Clock**, **Calendar**, **Converter**, and **Paint Studio** onto **ZirvSDK**.

## Completed in `v0.6.0`
- **Ring-0 Security Hardening:** `CR4.SMAP` + `STAC`/`CLAC` TOCTOU-free usercopy, `CR4.UMIP`, `RDRAND`/`RDSEED`/`RDTSC` SHA-256 CTR-DRBG entropy pool, Ring-0 Audit Ring (`sec status|audit|verify|random`), and Merkle-sealed Read-Only RootFS verification.
- **ZirvFS v2.0 & Multi-Mount VFS:** True on-disk `ZIRVMET1` metadata persistence, RFC 8439 ChaCha20-Poly1305 AEAD encryption + PBKDF2-HMAC-SHA256 KDF, WORM `IMMUTABLE` ACLs, native Microsoft `exFAT` driver & formatter, volatile RAM `tmpfs` (`/tmp`, `/run`), and bootable El Torito UEFI OS ISO (`zirvos.iso`).
- **Bare-Metal Laptop Hardware Bring-Up:** Dedicated UC MMIO arena (`MMIO_UC_BASE`), transparent `xAPIC-UC` / `x2APIC` MSR + MADT Type-2 ISO routing, hardened PS/2 8042 with hardware Caps Lock LED + hybrid polling, pure-Rust USB 3.x xHCI + HID Boot keyboard/mouse, Intel LPSS DesignWare I2C-HID Precision Touchpad, and 16550 UART presence auto-probe.

## Upcoming Roadmap (post-Beta)

- **Memory & Boot Hardening:** KASLR &amp; Ring-3 PIE ASLR, UEFI Secure Boot signing, and SLSA release provenance.
- **ZirvFS v3 & Storage:** Multi-disk RAID pools, NVMe 1.4 PCIe driver, and USB Mass Storage (BOT/UAS).
- **ZirvNet v2:** Pure-Rust TLS 1.3 (`X25519` + `ChaCha20-Poly1305` + `SHA-256`), HTTPS client, DNS-over-HTTPS/TLS, and IPv6 support.
- **Driver Isolation:** Migrate non-critical drivers (NIC, Audio, Storage) into Ring-3 capability domains using `Rights::HARDWARE`.

See [CONTRIBUTING.md](https://github.com/gauthamnair2005/ZirvOS/blob/main/CONTRIBUTING.md) and [CODE_OF_CONDUCT.md](https://github.com/gauthamnair2005/ZirvOS/blob/main/CODE_OF_CONDUCT.md) for contribution guidelines.
