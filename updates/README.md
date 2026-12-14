# ZirvOS Git-Backed OTA Update & App Store Registry (`updates/`)

This directory acts as the **live, Git-backed server registry** for ZirvOS System Updates (`.zupd`) and App Store packages (`.zapp`). Every commit merged to `main` is immediately served over TLS 1.3 via GitHub Raw CDN (`raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/updates/...`) and mirrored on GitHub Pages (`gauthamnair2005.github.io/ZirvOS/updates/...`) — enabling installed ZirvOS machines to update OS overlays and applications **in-place without reinstalling or flashing a new ISO**.

## Registry Layout

| Path | Format | Purpose |
|---|---|---|
| `updates/channels.json` | JSON (< 2 KiB) | Authoritative OS channel index (`stable`, `beta`, `nightly`) tracking `version`, monotonic `build_seq`, Git `commit`, `rootfs_merkle`, and `.zupd` SHA-256 |
| `updates/releases/<tag>/manifest.json` | JSON | Per-release verification manifest & full release URLs |
| `updates/releases/<tag>/delta-overlay.zupd` | Binary `ZUPD1` (200B hdr) | Compact signed delta overlay bundle downloadable in a single TLS 1.3 GET |
| `updates/apps/catalog.json` | JSON (< 3 KiB) | Authoritative App Store catalog tracking every app's `version`, monotonic `rev`, `size_bytes`, and `.zapp` SHA-256 |
| `updates/apps/packages/<id>.zapp` | Binary `ZAPP1` (192B hdr) | Signed Ring-3 ZirvSDK application package bundles |

## How Version Management Works (Installed OS ↔ GitHub Server)

- **Installed ZirvOS** stores its local OS revision in `/mnt/zirvos/etc/os-version.conf` (`version`, `channel`, `build_seq`, `commit`) and installed app revisions in `/mnt/zirvos/etc/apps.db` (`id|version|rev`).
- Clicking **Check GitHub** in **Updates** (or running `update check` in Terminal) fetches `updates/channels.json` over TLS 1.3 and compares `server.build_seq` and `server.version` against the local installed state.
- Clicking **Apply Installed Update** (or running `update apply`) downloads `delta-overlay.zupd`, verifies the `ZUPD1` header, creates an automatic **ZirvFS v2.0 Pre-OTA Snapshot** for instant rollback, installs the overlay to `/mnt/zirvos/ota/`, and updates `/mnt/zirvos/etc/os-version.conf` — **no reinstall or new ISO required**.
- Clicking **Sync GitHub** in **App Store** (or running `pkg check` / `pkg update <id>`) diffs `/mnt/zirvos/etc/apps.db` against `updates/apps/catalog.json` and downloads updated `.zapp` bundles directly into `/mnt/zirvos/apps/`.

## Developer Commands (Push an Update in 1 Command)

```bash
# 1. Push a new OS update revision under v1.5-beta (bumps build_seq automatically)
python3 scripts/ota_server.py publish-os --channel beta --version v1.5-beta --notes "Fix Wi-Fi roam & UI polish"

# 2. Push an App Store app update (bumps rev & repacks .zapp)
python3 scripts/ota_server.py publish-app --id zirv-office --version 1.5.1 --notes "Faster spreadsheet recalc"

# 3. Verify all manifests, ZUPD1/ZAPP1 headers, and SHA-256 digests
python3 scripts/ota_server.py verify
```

You can also trigger **Actions → ZirvOS Git OTA Registry Publisher** directly in the GitHub web UI to publish an OS or app update without leaving your browser!
