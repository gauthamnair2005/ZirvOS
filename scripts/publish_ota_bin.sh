#!/usr/bin/env bash
# ZirvOS Full-Binary OTA Branch Publisher (Linux / GitHub Actions)
#
# Publishes compiled UEFI/Kernel/RootFS binaries (`BOOTX64.EFI`, `zirvium.elf`,
# `rootfs.zirvfs`, `rootfs.sha256`, `zirvos-update.zupd`) into a clean single-commit
# orphan branch `ota-bin` so `main` stays lightweight and installed ZirvOS machines
# download full OS upgrades directly over TLS 1.3 without redirects or reinstall.
#
# Usage:
#   ./scripts/publish_ota_bin.sh <version-tag> [channels-csv]
# Example:
#   ./scripts/publish_ota_bin.sh v1.5-beta beta,nightly
#   ./scripts/publish_ota_bin.sh v1.5-beta stable,beta,nightly
set -euo pipefail

VERSION="${1:-v1.5-beta}"
CHANNELS_CSV="${2:-beta,nightly}"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ESP_DIR="${REPO_ROOT}/build/esp"
DIST_DIR="${REPO_ROOT}/build/dist"

for req in \
  "${ESP_DIR}/EFI/BOOT/BOOTX64.EFI" \
  "${ESP_DIR}/boot/zirvium.elf" \
  "${ESP_DIR}/boot/rootfs.zirvfs" \
  "${ESP_DIR}/boot/rootfs.sha256"; do
  if [[ ! -f "$req" ]]; then
    echo "[ERROR] Missing required binary for ota-bin: $req" >&2
    exit 1
  fi
done

OBJ_FMT="$(git -C "$REPO_ROOT" rev-parse --show-object-format 2>/dev/null || echo sha1)"
REMOTE_URL="$(git -C "$REPO_ROOT" remote get-url origin)"
GIT_SHA="$(git -C "$REPO_ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)"

STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/zirvos-ota-bin.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT

# Preserve existing channels from origin/ota-bin if the branch already exists
SEED_ALL=false
if git clone --depth 1 --branch ota-bin --single-branch "$REMOTE_URL" "$STAGE_DIR/tree" >/dev/null 2>&1; then
  rm -rf "$STAGE_DIR/tree/.git"
else
  mkdir -p "$STAGE_DIR/tree"
  SEED_ALL=true
fi

if [[ "$SEED_ALL" == "true" ]]; then
  CHANNELS_CSV="stable,beta,nightly"
fi

IFS=',' read -r -a CHANS <<< "$CHANNELS_CSV"
for ch in "${CHANS[@]}"; do
  ch="$(echo "$ch" | tr -d ' ')"
  [[ -z "$ch" ]] && continue
  mkdir -p "$STAGE_DIR/tree/${ch}"
  cp -f "${ESP_DIR}/EFI/BOOT/BOOTX64.EFI" "$STAGE_DIR/tree/${ch}/BOOTX64.EFI"
  cp -f "${ESP_DIR}/boot/zirvium.elf"     "$STAGE_DIR/tree/${ch}/zirvium.elf"
  cp -f "${ESP_DIR}/boot/rootfs.zirvfs"   "$STAGE_DIR/tree/${ch}/rootfs.zirvfs"
  cp -f "${ESP_DIR}/boot/rootfs.sha256"   "$STAGE_DIR/tree/${ch}/rootfs.sha256"
  if [[ -f "${DIST_DIR}/zirvos-update.zupd" ]]; then
    cp -f "${DIST_DIR}/zirvos-update.zupd" "$STAGE_DIR/tree/${ch}/zirvos-update.zupd"
  fi
done

# Ensure every standard channel directory exists so all channels are valid
for req_ch in stable beta nightly; do
  if [[ ! -f "$STAGE_DIR/tree/${req_ch}/BOOTX64.EFI" ]]; then
    mkdir -p "$STAGE_DIR/tree/${req_ch}"
    cp -f "${ESP_DIR}/EFI/BOOT/BOOTX64.EFI" "$STAGE_DIR/tree/${req_ch}/BOOTX64.EFI"
    cp -f "${ESP_DIR}/boot/zirvium.elf"     "$STAGE_DIR/tree/${req_ch}/zirvium.elf"
    cp -f "${ESP_DIR}/boot/rootfs.zirvfs"   "$STAGE_DIR/tree/${req_ch}/rootfs.zirvfs"
    cp -f "${ESP_DIR}/boot/rootfs.sha256"   "$STAGE_DIR/tree/${req_ch}/rootfs.sha256"
    if [[ -f "${DIST_DIR}/zirvos-update.zupd" ]]; then
      cp -f "${DIST_DIR}/zirvos-update.zupd" "$STAGE_DIR/tree/${req_ch}/zirvos-update.zupd"
    fi
  fi
done

cat > "$STAGE_DIR/tree/README.txt" <<EOF
ZirvOS Full-Binary OTA Delivery Branch (ota-bin)
================================================
Single-commit orphan branch serving SHA-256 verified UEFI boot & OS binaries over TLS 1.3:
  https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/ota-bin/<channel>/

- Version : ${VERSION}
- Commit  : ${GIT_SHA}
- Updated : ${CHANNELS_CSV}
- Files   : BOOTX64.EFI, zirvium.elf, rootfs.zirvfs, rootfs.sha256, zirvos-update.zupd

Authoritative SHA-256 digests & byte lengths are published in:
  https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/updates/channels.json

Full bootable ISO for new users:
  https://github.com/gauthamnair2005/ZirvOS/releases/tag/${VERSION}
EOF

git -C "$STAGE_DIR/tree" init --object-format="$OBJ_FMT" -b ota-bin >/dev/null
git -C "$STAGE_DIR/tree" remote add origin "$REMOTE_URL"
git -C "$STAGE_DIR/tree" config user.name "github-actions[bot]"
git -C "$STAGE_DIR/tree" config user.email "41898282+github-actions[bot]@users.noreply.github.com"
git -C "$STAGE_DIR/tree" add -A
git -C "$STAGE_DIR/tree" commit -m "ota-bin: ZirvOS ${VERSION} (${GIT_SHA}) [${CHANNELS_CSV}]" >/dev/null

echo "==> Force-pushing single-commit orphan 'ota-bin' branch (${VERSION} @ ${GIT_SHA})..."
git -C "$STAGE_DIR/tree" push --force origin ota-bin
echo "[OK] Published full OTA binaries to branch 'ota-bin' (${CHANNELS_CSV})."
