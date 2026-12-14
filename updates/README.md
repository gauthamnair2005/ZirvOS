# ZirvOS Dual-Delivery Update Pipeline (Full Binary OTA + Full Bootable ISO)

Every ZirvOS code, kernel, driver, or UI update is automatically supplied in **two synchronized ways**:

1. **Full Binary OTA Updates (Existing Installed ZirvOS Users — NO Reinstall, NO New ISO):**
   - Compiled OS binaries (`BOOTX64.EFI`, `zirvium.elf`, `rootfs.zirvfs`, `rootfs.sha256`, `zirvos-update.zupd`) are published to the clean, single-commit orphan GitHub branch **`ota-bin`** (`raw.githubusercontent.com/gauthamnair2005/ZirvOS/ota-bin/<channel>/...`), keeping `main`'s Git history lightweight with zero binary bloat.
   - `main`'s `updates/channels.json` pins each channel's monotonic `build_seq`, Git `commit`, exact binary byte lengths, and FIPS 180-4 SHA-256 digests.
   - Installed ZirvOS machines download all 3 OS binaries in resumable 64 KiB HTTP `Range` chunks over Ring-0 TLS 1.3, cryptographically verify every SHA-256 digest before writing a single sector, create an automatic **ZirvFS v2.0 `Pre-Full-OTA Backup` snapshot**, atomically flash GPT Partition 1 (`ZirvOS-ESP`) while keeping Partition 2 (`/mnt/zirvos` user data, accounts, settings, and `.zapp` apps) 100% preserved, update `/mnt/zirvos/etc/os-version.conf`, and reboot straight into the newly compiled OS!
2. **Full Bootable ISO (New Users):**
   - `zirvos-v1.5-beta.iso` (plus `.img.gz`, `.zip`, `zirvos-update.zupd`, and `SHA256SUMS.txt`) is built in lockstep and uploaded to GitHub Releases so first-time users always get an up-to-date bootable LiveCD + Installer image.

## Registry & Delivery Layout

| Location | Format | Purpose |
|---|---|---|
| `main:updates/channels.json` | JSON (< 4 KiB) | Authoritative OS channel index (`stable`, `beta`, `nightly`) pinning `version`, `build_seq`, `commit`, `rootfs_merkle`, `bin_base_path`, `boot_efi_*`, `kernel_*`, `rootfs_*`, `.zupd` SHA-256, and `iso_url` |
| `ota-bin:<channel>/BOOTX64.EFI` | UEFI PE32+ | Latest compiled ZirvOS UEFI bootloader |
| `ota-bin:<channel>/zirvium.elf` | ELF64 Kernel | Latest compiled Zirvium Ring-0 kernel + drivers |
| `ota-bin:<channel>/rootfs.zirvfs` | ZirvFS v2.0 RO | Latest Merkle-verified userspace (ZirvUI, ZirvShell, ZirvInit) |
| `main:updates/releases/<tag>/manifest.json` | JSON | Per-release verification manifest & full ISO URL |
| `main:updates/releases/<tag>/delta-overlay.zupd` | Binary `ZUPD1` | Compact live-RAM overlay bundle for LiveCD sessions & offline fallback |
| `main:updates/apps/catalog.json` | JSON (< 4 KiB) | Authoritative App Store catalog (`version`, `rev`, `size_bytes`, SHA-256) |
| `main:updates/apps/packages/<id>.zapp` | Binary `ZAPP1` | Signed Ring-3 ZirvSDK application packages |

## How Users Update Inside ZirvOS

- **GUI (`Updates` app):** Click **Check GitHub** → click **Apply Full OTA** → click **Restart Now**.
- **Terminal (`ZirvShell`):**
  - `update check` — Check installed `build_seq` against GitHub `updates/channels.json`.
  - `update apply` (or `update upgrade beta`) — Download & SHA-256-verify `BOOTX64.EFI` + `zirvium.elf` + `rootfs.zirvfs`, snapshot ZirvFS, flash UEFI ESP Partition 1, and preserve `/mnt/zirvos`.
  - `reboot` — Boot into the upgraded ZirvOS kernel & desktop!
- **Apps (`App Store` / `pkg`):** `pkg check` and `pkg install <app-id>` update individual `.zapp` apps without touching the OS.

## Developer Commands (Ship Future Updates — OTA + Full ISO Together)

### 1. Automatic via GitHub Actions (Recommended)
Simply push code changes to `main` — `.github/workflows/ci-release.yml` automatically:
1. Compiles all 5 targets + `build/esp/*` + full bootable `zirvos-<tag>.iso`.
2. Refreshes the full bootable ISO on GitHub Releases (for new users).
3. Publishes the compiled binaries to the single-commit orphan `ota-bin` branch (for installed users).
4. Bumps `build_seq` and commits updated SHA-256 digests into `updates/channels.json` on `main`.

### 2. Local One-Command Publish (Windows PowerShell, D: Drive Staging Only)
```powershell
# Build full ISO + ESP, update updates/channels.json SHA-256s, push ota-bin + main (+ refresh Release ISO):
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\publish-update.ps1 `
  -Channel beta -Version v1.5-beta -BumpSeq -Notes "Describe update here" -Push -UpdateGitHubRelease
```

### 3. App-Only or Metadata-Only Publish
```powershell
# PowerShell (Windows):
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\ota-server.ps1 -Command publish-app -AppId zirv-office -Version 1.5.1 -Notes "Faster formula engine"

# Python (Linux / GitHub Actions):
python3 scripts/ota_server.py publish-app --id zirv-office --version 1.5.1 --notes "Faster formula engine"
python3 scripts/ota_server.py verify
```
