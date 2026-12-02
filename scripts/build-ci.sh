#!/usr/bin/env bash
# ZirvOS Cross-Platform Release Build & Packaging Script (Linux / GitHub Actions)
set -euo pipefail

TAG="${1:-dev}"
PROFILE="${2:-release}"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

if [[ "$PROFILE" == "release" ]]; then
  CARGO_PROFILE_FLAG="--release"
  PROFILE_DIR="release"
else
  CARGO_PROFILE_FLAG=""
  PROFILE_DIR="debug"
fi

echo "==> [1/5] Building zirvos-boot (x86_64-unknown-uefi)..."
RUSTFLAGS="" cargo build -p zirvos-boot --target x86_64-unknown-uefi ${CARGO_PROFILE_FLAG}

echo "==> [2/5] Building Zirvium kernel (x86_64-unknown-none, higher-half)..."
RUSTFLAGS="-C code-model=kernel -C relocation-model=static -C link-arg=-T${REPO_ROOT}/crates/zirvos-kernel/linker.ld" \
  cargo build -p zirvos-kernel --target x86_64-unknown-none ${CARGO_PROFILE_FLAG}

echo "==> [3/5] Building zirvos-init (x86_64-unknown-none, Ring-3 verifier)..."
RUSTFLAGS="-C relocation-model=static -C link-arg=-T${REPO_ROOT}/crates/zirvos-init/linker.ld" \
  cargo build -p zirvos-init --target x86_64-unknown-none ${CARGO_PROFILE_FLAG}

echo "==> [4/5] Building ZirvShell (x86_64-unknown-none)..."
RUSTFLAGS="-C relocation-model=static -C link-arg=-T${REPO_ROOT}/crates/zirv-shell/linker.ld" \
  cargo build -p zirv-shell --target x86_64-unknown-none ${CARGO_PROFILE_FLAG}

echo "==> [5/5] Building ZirvUI Desktop (x86_64-unknown-none)..."
RUSTFLAGS="-C relocation-model=static -C link-arg=-T${REPO_ROOT}/crates/zirv-ui/linker.ld" \
  cargo build -p zirv-ui --target x86_64-unknown-none ${CARGO_PROFILE_FLAG}

# Stage UEFI EFI System Partition (ESP)
ESP_DIR="${REPO_ROOT}/build/esp"
DIST_DIR="${REPO_ROOT}/build/dist"
rm -rf "${ESP_DIR}" "${DIST_DIR}"
mkdir -p "${ESP_DIR}/EFI/BOOT" "${ESP_DIR}/EFI/ZIRVOS" "${DIST_DIR}"

cp "target/x86_64-unknown-uefi/${PROFILE_DIR}/zirvos-boot.efi" "${ESP_DIR}/EFI/BOOT/BOOTX64.EFI"
cp "target/x86_64-unknown-none/${PROFILE_DIR}/zirvium"         "${ESP_DIR}/EFI/ZIRVOS/ZIRVIUM.ELF"
cp "target/x86_64-unknown-none/${PROFILE_DIR}/zirvos-init"     "${ESP_DIR}/EFI/ZIRVOS/INIT.ELF"
cp "target/x86_64-unknown-none/${PROFILE_DIR}/zirv-shell"      "${ESP_DIR}/EFI/ZIRVOS/ZIRVSHELL.ELF"
cp "target/x86_64-unknown-none/${PROFILE_DIR}/zirv-ui"         "${ESP_DIR}/EFI/ZIRVOS/ZIRVUI.ELF"

echo "==> Packaging release artifacts for ${TAG}..."

# 1. Ready-to-boot UEFI ESP directory archive (.zip)
ESP_ZIP="${DIST_DIR}/zirvos-${TAG}-esp.zip"
(cd "${ESP_DIR}" && zip -9 -r "${ESP_ZIP}" EFI)

# 2. Standalone ELF/EFI binaries tarball (.tar.gz)
BIN_TAR="${DIST_DIR}/zirvos-${TAG}-binaries.tar.gz"
tar -czf "${BIN_TAR}" \
  -C "${ESP_DIR}/EFI/BOOT" BOOTX64.EFI \
  -C "${ESP_DIR}/EFI/ZIRVOS" ZIRVIUM.ELF INIT.ELF ZIRVSHELL.ELF ZIRVUI.ELF

# 3. Bootable 64 MiB FAT32 UEFI disk image (.img.gz) if dosfstools + mtools are installed
if command -v mkfs.vfat >/dev/null 2>&1 && command -v mcopy >/dev/null 2>&1; then
  IMG_RAW="${DIST_DIR}/zirvos-${TAG}-uefi.img"
  dd if=/dev/zero of="${IMG_RAW}" bs=1M count=64 status=none
  mkfs.vfat -F 32 -n ZIRVOS "${IMG_RAW}" >/dev/null
  mmd -i "${IMG_RAW}" ::/EFI ::/EFI/BOOT ::/EFI/ZIRVOS
  mcopy -i "${IMG_RAW}" "${ESP_DIR}/EFI/BOOT/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
  mcopy -i "${IMG_RAW}" "${ESP_DIR}/EFI/ZIRVOS/ZIRVIUM.ELF" ::/EFI/ZIRVOS/ZIRVIUM.ELF
  mcopy -i "${IMG_RAW}" "${ESP_DIR}/EFI/ZIRVOS/INIT.ELF" ::/EFI/ZIRVOS/INIT.ELF
  mcopy -i "${IMG_RAW}" "${ESP_DIR}/EFI/ZIRVOS/ZIRVSHELL.ELF" ::/EFI/ZIRVOS/ZIRVSHELL.ELF
  mcopy -i "${IMG_RAW}" "${ESP_DIR}/EFI/ZIRVOS/ZIRVUI.ELF" ::/EFI/ZIRVOS/ZIRVUI.ELF
  gzip -9 "${IMG_RAW}"
  echo "    Created bootable FAT32 image: ${IMG_RAW}.gz"
else
  echo "    (Skipping .img.gz — install dosfstools and mtools to create raw FAT32 image)"
fi

# 4. Generate build-manifest.json
RUSTC_VER="$(rustc --version)"
GIT_SHA="$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
BUILD_UTC="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"

size_of() {
  stat -c%s "$1" 2>/dev/null || wc -c < "$1" | tr -d ' '
}

SZ_BOOT="$(size_of "${ESP_DIR}/EFI/BOOT/BOOTX64.EFI")"
SZ_KERNEL="$(size_of "${ESP_DIR}/EFI/ZIRVOS/ZIRVIUM.ELF")"
SZ_INIT="$(size_of "${ESP_DIR}/EFI/ZIRVOS/INIT.ELF")"
SZ_SHELL="$(size_of "${ESP_DIR}/EFI/ZIRVOS/ZIRVSHELL.ELF")"
SZ_UI="$(size_of "${ESP_DIR}/EFI/ZIRVOS/ZIRVUI.ELF")"
SZ_TOTAL=$((SZ_BOOT + SZ_KERNEL + SZ_INIT + SZ_SHELL + SZ_UI))

cat > "${DIST_DIR}/build-manifest.json" <<EOF
{
  "version": "${TAG}",
  "commit": "${GIT_SHA}",
  "profile": "${PROFILE_DIR}",
  "rustc": "${RUSTC_VER}",
  "built_at_utc": "${BUILD_UTC}",
  "binaries": {
    "BOOTX64.EFI": ${SZ_BOOT},
    "ZIRVIUM.ELF": ${SZ_KERNEL},
    "INIT.ELF": ${SZ_INIT},
    "ZIRVSHELL.ELF": ${SZ_SHELL},
    "ZIRVUI.ELF": ${SZ_UI}
  },
  "total_bytes": ${SZ_TOTAL}
}
EOF

# 5. Generate SHA256SUMS.txt
(
  cd "${DIST_DIR}"
  sha256sum zirvos-* build-manifest.json > SHA256SUMS.txt
)

echo ""
echo "==> ZirvOS ${TAG} build complete! Total OS footprint: ${SZ_TOTAL} bytes"
ls -lh "${DIST_DIR}"
