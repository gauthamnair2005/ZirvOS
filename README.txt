ZirvOS Full-Binary OTA Delivery Branch (ota-bin)
================================================
Single-commit orphan branch serving SHA-256 verified UEFI boot & OS binaries directly over
TLS 1.3 via raw.githubusercontent.com/gauthamnair2005/ZirvOS/ota-bin/<channel>/

- Version : v1.5-beta
- Commit  : bc36476
- Channels: stable, beta, nightly
- Files   : BOOTX64.EFI, zirvium.elf, rootfs.zirvfs, rootfs.sha256, zirvos-update.zupd

All binary byte lengths and FIPS 180-4 SHA-256 checksums are pinned in:
  https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/updates/channels.json

New users should download the full bootable ISO from GitHub Releases:
  https://github.com/gauthamnair2005/ZirvOS/releases/tag/v1.5-beta