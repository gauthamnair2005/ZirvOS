#!/usr/bin/env python3
"""
ZirvOS Offline Sealed ZirvFS v2.0 RootFS Packer + Bootable UEFI ISO 9660 Builder
Pure Python 3 standard library — zero third-party packages or external ISO tools required.
"""

import hashlib
import os
import struct
import sys
from pathlib import Path

BLOCK_SIZE = 4096
CRC32C_POLY = 0x82F63B78


def crc32c(data: bytes) -> int:
    crc = 0xFFFFFFFF
    for b in data:
        crc ^= b
        for _ in range(8):
            if crc & 1:
                crc = (crc >> 1) ^ CRC32C_POLY
            else:
                crc >>= 1
    return (~crc) & 0xFFFFFFFF


def sha256(data: bytes) -> bytes:
    return hashlib.sha256(data).digest()


def put_fixed(buf: bytearray, off: int, length: int, text: str) -> None:
    b = text.encode("ascii")[:length]
    buf[off : off + len(b)] = b


def build_zirvfs_root_image(dirs, files, out_path: Path) -> str:
    nodes = []
    for d in dirs:
        nodes.append({"path": d, "is_dir": True, "data": b"", "sha256": b"", "extents": []})

    data_blocks = []
    next_block = 2
    for path_str, data in files:
        digest = sha256(data)
        num_blocks = 1 if len(data) == 0 else (len(data) + BLOCK_SIZE - 1) // BLOCK_SIZE
        extents = []
        for b in range(num_blocks):
            blk = bytearray(BLOCK_SIZE)
            start = b * BLOCK_SIZE
            chunk = min(BLOCK_SIZE, len(data) - start) if start < len(data) else 0
            if chunk > 0:
                blk[:chunk] = data[start : start + chunk]
            csum = crc32c(blk)
            extents.append((next_block, chunk, csum))
            data_blocks.append(bytes(blk))
            next_block += 1
        nodes.append(
            {
                "path": path_str,
                "is_dir": False,
                "data": data,
                "sha256": digest,
                "extents": extents,
            }
        )

    # Serialize ZIRVMET1 v2 metadata checkpoint
    meta = bytearray()
    meta += b"ZIRVMET1"
    meta += struct.pack("<IIIII", 2, 2, len(nodes), 1, 0)
    for n in nodes:
        pb = n["path"].encode("utf-8")
        meta += struct.pack("<H", len(pb)) + pb
        meta += struct.pack("<BBI", 1 if n["is_dir"] else 0, 0x0B, 0)
        if n["is_dir"]:
            meta += struct.pack("<I", 0)
        else:
            meta += struct.pack("<IIQQIBB", 1, 1, 1, 0, len(n["data"]), 0, 0)
            meta += n["sha256"]
            meta += struct.pack("<I", len(n["extents"]))
            for dblk, clen, csum in n["extents"]:
                meta += struct.pack("<QQQQQHIBB", dblk, 0, 0, 0, 0, clen, csum, 0, 0)
                meta += b"\x00" * 16
                meta += struct.pack("<Q", 0)

    # 1 branch: main -> commit #1
    meta += struct.pack("<H", 4) + b"main" + struct.pack("<I", 1)
    meta_bytes = bytes(meta)
    meta_sha = sha256(meta_bytes)
    meta_start_block = next_block
    meta_block_count = max(1, (len(meta_bytes) + BLOCK_SIZE - 1) // BLOCK_SIZE)
    total_blocks = max(32, meta_start_block + meta_block_count + 2)

    # Compute root_merkle matching volume.rs::compute_root_merkle()
    mh = hashlib.sha256()
    mh.update(b"main")
    mh.update(struct.pack("<Q", 1))
    for n in nodes:
        mh.update(n["path"].encode("utf-8"))
        if n["is_dir"]:
            mh.update(b"\x01")
        else:
            mh.update(b"\x00")
            mh.update(n["sha256"])
    root_merkle = mh.digest()

    ub = bytearray(BLOCK_SIZE)
    ub[0:8] = b"ZIRVFS1\x00"
    struct.pack_into("<IIQQBB", ub, 8, 2, 1, 1, total_blocks, 0, 2)
    ub[36:68] = root_merkle
    put_fixed(ub, 68, 24, "main")
    put_fixed(ub, 92, 24, "ZirvOS-RootFS")
    struct.pack_into("<I", ub, 116, crc32c(ub[0:116]))
    struct.pack_into("<IIQQ", ub, 120, 0x09, meta_block_count, meta_start_block, len(meta_bytes))
    ub[176:208] = meta_sha
    struct.pack_into("<I", ub, 252, crc32c(ub[0:252]))

    image = bytearray(total_blocks * BLOCK_SIZE)
    for slot in (0, 1, total_blocks - 2, total_blocks - 1):
        image[slot * BLOCK_SIZE : (slot + 1) * BLOCK_SIZE] = ub
    for i, blk in enumerate(data_blocks):
        image[(2 + i) * BLOCK_SIZE : (3 + i) * BLOCK_SIZE] = blk
    off = meta_start_block * BLOCK_SIZE
    image[off : off + len(meta_bytes)] = meta_bytes

    out_path.write_bytes(image)
    return root_merkle.hex()


def lfn_checksum(short83: bytes) -> int:
    s = 0
    for b in short83:
        s = ((((s & 1) << 7) + (s >> 1) + b) & 0xFF)
    return s


def make_short_name(name: str):
    if "." in name:
        base, ext = name.rsplit(".", 1)
    else:
        base, ext = name, ""
    simple = len(base) <= 8 and len(ext) <= 3 and name == name.upper() and " " not in name
    s = bytearray(b" " * 11)
    if simple:
        b = base.encode("ascii")
        e = ext.encode("ascii")
        s[: len(b)] = b
        s[8 : 8 + len(e)] = e
    else:
        bu = base.upper().replace(".", "").replace(" ", "")
        eu = ext.upper().replace(".", "").replace(" ", "")
        bs = (bu[:6] + "~1").encode("ascii")[:8]
        es = eu[:3].encode("ascii")
        s[: len(bs)] = bs
        s[8 : 8 + len(es)] = es
    return bytes(s), (not simple)


def write_dir_entry(buf: bytearray, pos: int, name: str, attr: int, first_clus: int, size: int) -> int:
    short83, needs_lfn = make_short_name(name)
    if needs_lfn:
        csum = lfn_checksum(short83)
        num = (len(name) + 12) // 13
        char_offs = (1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30)
        for seq in range(num, 0, -1):
            off = pos
            pos += 32
            buf[off] = seq | (0x40 if seq == num else 0)
            buf[off + 11] = 0x0F
            buf[off + 13] = csum
            base_idx = (seq - 1) * 13
            for ci, co in enumerate(char_offs):
                ni = base_idx + ci
                if ni < len(name):
                    ch = ord(name[ni])
                elif ni == len(name):
                    ch = 0x0000
                else:
                    ch = 0xFFFF
                struct.pack_into("<H", buf, off + co, ch)
    buf[pos : pos + 11] = short83
    buf[pos + 11] = attr
    struct.pack_into("<H", buf, pos + 26, first_clus)
    struct.pack_into("<I", buf, pos + 28, size)
    return pos + 32


def build_fat16_esp(boot_efi: bytes, zirvium_elf: bytes, rootfs_img: bytes, rootfs_sha: bytes) -> bytes:
    BPS = 512
    SPC = 2
    CLUS = BPS * SPC
    TOTAL_SECS = 16384
    RSVD = 4
    NFATS = 2
    ROOT_ENTS = 512
    ROOT_SECS = (ROOT_ENTS * 32) // BPS
    FAT_SECS = 32
    DATA_START = RSVD + NFATS * FAT_SECS + ROOT_SECS

    img = bytearray(TOTAL_SECS * BPS)
    img[0:3] = b"\xEB\x3C\x90"
    put_fixed(img, 3, 8, "ZIRVOS  ")
    struct.pack_into("<HBHBHHBHHH", img, 11, BPS, SPC, RSVD, NFATS, ROOT_ENTS, TOTAL_SECS, 0xF8, FAT_SECS, 63, 255)
    img[36] = 0x80
    img[38] = 0x29
    struct.pack_into("<I", img, 39, 0x5A495256)
    put_fixed(img, 43, 11, "ZIRVOS_ESP ")
    put_fixed(img, 54, 8, "FAT16   ")
    img[510] = 0x55
    img[511] = 0xAA

    fat = [0] * (FAT_SECS * BPS // 2)
    fat[0] = 0xFFF8
    fat[1] = 0xFFFF
    next_clus = 2

    def alloc_chain(byte_len: int) -> int:
        nonlocal next_clus
        cnt = max(1, (byte_len + CLUS - 1) // CLUS)
        first = next_clus
        for i in range(cnt):
            cur = next_clus
            next_clus += 1
            fat[cur] = next_clus if (i + 1 < cnt) else 0xFFFF
        return first

    def write_chain(first: int, data: bytes) -> None:
        cur = first
        off = 0
        while 2 <= cur < 0xFFF8 and off < len(data):
            lba = DATA_START + (cur - 2) * SPC
            take = min(CLUS, len(data) - off)
            img[lba * BPS : lba * BPS + take] = data[off : off + take]
            off += take
            cur = fat[cur]

    c_efi = alloc_chain(CLUS)
    c_efiboot = alloc_chain(CLUS)
    c_boot = alloc_chain(CLUS)
    c_bootx64 = alloc_chain(len(boot_efi))
    write_chain(c_bootx64, boot_efi)
    c_kernel = alloc_chain(len(zirvium_elf))
    write_chain(c_kernel, zirvium_elf)
    c_rootfs = alloc_chain(len(rootfs_img))
    write_chain(c_rootfs, rootfs_img)
    c_sha = alloc_chain(len(rootfs_sha))
    write_chain(c_sha, rootfs_sha)

    rpos = (RSVD + NFATS * FAT_SECS) * BPS
    put_fixed(img, rpos, 11, "ZIRVOS_ESP ")
    img[rpos + 11] = 0x08
    rpos += 32
    rpos = write_dir_entry(img, rpos, "EFI", 0x10, c_efi, 0)
    rpos = write_dir_entry(img, rpos, "boot", 0x10, c_boot, 0)

    def make_subdir(self_c: int, parent_c: int, items):
        d = bytearray(CLUS)
        p = 0
        put_fixed(d, p, 11, ".          ")
        d[p + 11] = 0x10
        struct.pack_into("<H", d, p + 26, self_c)
        p += 32
        put_fixed(d, p, 11, "..         ")
        d[p + 11] = 0x10
        struct.pack_into("<H", d, p + 26, parent_c)
        p += 32
        for nm, attr, fc, sz in items:
            p = write_dir_entry(d, p, nm, attr, fc, sz)
        write_chain(self_c, bytes(d))

    make_subdir(c_efi, 0, [("BOOT", 0x10, c_efiboot, 0)])
    make_subdir(c_efiboot, c_efi, [("BOOTX64.EFI", 0x20, c_bootx64, len(boot_efi))])
    make_subdir(
        c_boot,
        0,
        [
            ("zirvium.elf", 0x20, c_kernel, len(zirvium_elf)),
            ("rootfs.zirvfs", 0x20, c_rootfs, len(rootfs_img)),
            ("rootfs.sha256", 0x20, c_sha, len(rootfs_sha)),
        ],
    )

    fat_bytes = struct.pack(f"<{len(fat)}H", *fat)
    img[RSVD * BPS : RSVD * BPS + len(fat_bytes)] = fat_bytes
    img[(RSVD + FAT_SECS) * BPS : (RSVD + FAT_SECS) * BPS + len(fat_bytes)] = fat_bytes
    return bytes(img)


def both16(v: int) -> bytes:
    return struct.pack("<H", v) + struct.pack(">H", v)


def both32(v: int) -> bytes:
    return struct.pack("<I", v) + struct.pack(">I", v)


def iso_dir_rec(name_id: bytes, lba: int, length: int, flags: int) -> bytes:
    rec_len = 33 + len(name_id)
    if rec_len & 1:
        rec_len += 1
    r = bytearray(rec_len)
    r[0] = rec_len
    r[2:10] = both32(lba)
    r[10:18] = both32(length)
    r[18:21] = bytes((126, 12, 5))
    r[25] = flags
    r[28:32] = both16(1)
    r[32] = len(name_id)
    r[33 : 33 + len(name_id)] = name_id
    return bytes(r)


def build_bootable_uefi_iso(esp_img: bytes, out_iso: Path) -> None:
    ISO_SEC = 2048
    esp_secs_2048 = (len(esp_img) + ISO_SEC - 1) // ISO_SEC
    esp_secs_512 = len(esp_img) // 512
    LBA_CAT, LBA_ROOT, LBA_PTL, LBA_PTM, LBA_ESP = 19, 20, 21, 22, 23
    total_secs = LBA_ESP + esp_secs_2048

    iso = bytearray(total_secs * ISO_SEC)

    recs = [
        iso_dir_rec(b"\x00", LBA_ROOT, ISO_SEC, 0x02),
        iso_dir_rec(b"\x01", LBA_ROOT, ISO_SEC, 0x02),
        iso_dir_rec(b"EFIBOOT.IMG;1", LBA_ESP, len(esp_img), 0x00),
    ]
    off = LBA_ROOT * ISO_SEC
    for r in recs:
        iso[off : off + len(r)] = r
        off += len(r)

    ptl = LBA_PTL * ISO_SEC
    iso[ptl] = 1
    struct.pack_into("<IH", iso, ptl + 2, LBA_ROOT, 1)
    ptm = LBA_PTM * ISO_SEC
    iso[ptm] = 1
    struct.pack_into(">IH", iso, ptm + 2, LBA_ROOT, 1)

    pvd = 16 * ISO_SEC
    iso[pvd] = 0x01
    iso[pvd + 1 : pvd + 6] = b"CD001"
    iso[pvd + 6] = 0x01
    iso[pvd + 8 : pvd + 40] = b"ZIRVOS".ljust(32)
    iso[pvd + 40 : pvd + 72] = b"ZIRVOS_LIVE_ISO".ljust(32)
    iso[pvd + 80 : pvd + 88] = both32(total_secs)
    iso[pvd + 120 : pvd + 124] = both16(1)
    iso[pvd + 124 : pvd + 128] = both16(1)
    iso[pvd + 128 : pvd + 132] = both16(ISO_SEC)
    iso[pvd + 132 : pvd + 140] = both32(10)
    struct.pack_into("<I", iso, pvd + 140, LBA_PTL)
    struct.pack_into(">I", iso, pvd + 148, LBA_PTM)
    r_pvd = iso_dir_rec(b"\x00", LBA_ROOT, ISO_SEC, 0x02)
    iso[pvd + 156 : pvd + 156 + len(r_pvd)] = r_pvd
    iso[pvd + 881] = 0x01

    brvd = 17 * ISO_SEC
    iso[brvd] = 0x00
    iso[brvd + 1 : brvd + 6] = b"CD001"
    iso[brvd + 6] = 0x01
    put_fixed(iso, brvd + 7, 32, "EL TORITO SPECIFICATION")
    struct.pack_into("<I", iso, brvd + 71, LBA_CAT)

    term = 18 * ISO_SEC
    iso[term] = 0xFF
    iso[term + 1 : term + 6] = b"CD001"
    iso[term + 6] = 0x01

    cat = LBA_CAT * ISO_SEC
    iso[cat + 0] = 0x01
    iso[cat + 1] = 0xEF
    put_fixed(iso, cat + 4, 24, "ZirvOS UEFI")
    iso[cat + 30] = 0x55
    iso[cat + 31] = 0xAA
    s16 = sum(struct.unpack_from("<H", iso, cat + i * 2)[0] for i in range(16) if i != 14)
    struct.pack_into("<H", iso, cat + 28, (0x10000 - (s16 & 0xFFFF)) & 0xFFFF)

    d = cat + 32
    iso[d + 0] = 0x88
    iso[d + 1] = 0x00
    iso[d + 4] = 0xEF
    struct.pack_into("<H", iso, d + 6, min(esp_secs_512, 0xFFFF))
    struct.pack_into("<I", iso, d + 8, LBA_ESP)

    iso[LBA_ESP * ISO_SEC : LBA_ESP * ISO_SEC + len(esp_img)] = esp_img
    out_iso.write_bytes(iso)


def main() -> None:
    profile = sys.argv[1] if len(sys.argv) > 1 else "release"
    tag = sys.argv[2] if len(sys.argv) > 2 else "v1.5-beta"
    repo = Path(__file__).resolve().parent.parent
    esp = repo / "build" / "esp"
    dist = repo / "build" / "dist"
    (esp / "EFI" / "BOOT").mkdir(parents=True, exist_ok=True)
    (esp / "boot").mkdir(parents=True, exist_ok=True)
    dist.mkdir(parents=True, exist_ok=True)

    boot_efi = (repo / "target" / "x86_64-unknown-uefi" / profile / "zirvos-boot.efi").read_bytes()
    zirvium = (repo / "target" / "x86_64-unknown-none" / profile / "zirvium").read_bytes()
    init_elf = (repo / "target" / "x86_64-unknown-none" / profile / "zirvos-init").read_bytes()
    shell_elf = (repo / "target" / "x86_64-unknown-none" / profile / "zirv-shell").read_bytes()
    ui_elf = (repo / "target" / "x86_64-unknown-none" / profile / "zirv-ui").read_bytes()

    os_release = (
        f'NAME="ZirvOS"\nVERSION="{tag}"\nID=zirvos\n'
        'KERNEL="Zirvium x86_64 Hybrid Microkernel"\n'
        'ROOTFS="ZirvFS v2.0 (Sealed Read-Only)"\n'
        'SECURITY="SMEP+SMAP+NXE+UMIP+ChaCha20-Poly1305+SHA256-Merkle"\n'
    ).encode("utf-8")
    fstab = (
        "# ZirvOS Static Filesystem Mount Table (/etc/fstab)\n"
        "iso-rootfs  /      zirvfs-ro  ro,sealed,merkle-verify\n"
        "ram         /tmp   tmpfs      rw,size=16M,no-wear\n"
        "ram         /run   tmpfs      rw,size=4M,no-wear\n"
    ).encode("utf-8")
    sec_conf = (
        "cpu.smep = enforce\ncpu.smap = enforce\ncpu.umip = enforce\ncpu.nxe = enforce\n"
        "rootfs.verify_merkle = true\nrootfs.readonly = true\n"
        "zirvfs.aead_cipher = chacha20-poly1305-rfc8439\nstorage.boot_esp_guard = active\n"
    ).encode("utf-8")
    readme = (
        f"ZirvOS ({tag}) — Sealed Read-Only ZirvFS v2.0 Root Image\n"
        "Mounts: / (ZirvFS-RO), /tmp & /run (RAM tmpfs), /mnt/* (ZirvFS v2.0 or exFAT)\n"
    ).encode("utf-8")

    ui_theme_conf = (
        "# ZirvOS Centralized UI Design Language Governance (/etc/ui/theme.conf)\n"
        "# Governed by ZirvFlux + ZirvSDK: upgrading this file updates every OS & SDK app automatically.\n"
        "# Supported visual styles: metro (Modern Metro default) | glass (Crystal Glass theme)\n"
        "ui.style = metro\n"
        "ui.scale = 100\n"
        "ui.theme = light\n"
        "ui.accent = navy\n"
        "ui.wallpaper = forest\n"
        "ui.font = sans\n"
        "ui.cursor = crystal\n"
        "ui.glass.strength = 205\n"
        "ui.spacing.sm = 6\n"
        "ui.spacing.md = 10\n"
        "ui.spacing.lg = 14\n"
        "ui.card.pad = 12\n"
        "ui.control.button_h = 32\n"
        "ui.control.tab_h = 30\n"
        "ui.control.row_h = 28\n"
        "ui.anim.popup_ms = 185\n"
        "ui.anim.window_ms = 175\n"
        "ui.color.positive.light = #059669\n"
        "ui.color.positive.dark  = #34D399\n"
        "ui.color.caution.light  = #B45309\n"
        "ui.color.caution.dark   = #F59E0B\n"
        "ui.color.danger.light   = #DC2626\n"
        "ui.color.danger.dark    = #F87171\n"
        "ui.color.info.light     = #0284C7\n"
        "ui.color.info.dark      = #38BDF8\n"
    ).encode("utf-8")

    rootfs_out = esp / "boot" / "rootfs.zirvfs"
    merkle_out = esp / "boot" / "rootfs.sha256"
    rootfs_files = [
        ("bin/init.elf", init_elf),
        ("bin/zirvui.elf", ui_elf),
        ("bin/zirvshell.elf", shell_elf),
        ("etc/os-release", os_release),
        ("etc/fstab", fstab),
        ("etc/security.conf", sec_conf),
        ("etc/ui/theme.conf", ui_theme_conf),
        ("usr/share/README.txt", readme),
    ]
    wifi_fw = repo / "assets" / "firmware" / "rtw8723d_fw.bin"
    if wifi_fw.exists():
        wbytes = wifi_fw.read_bytes()
        rootfs_files.append(("lib/firmware/rtw8723d_fw.bin", wbytes))
        rootfs_files.append(("lib/firmware/rtw88/rtw8723d_fw.bin", wbytes))
    bt_fw = repo / "assets" / "firmware" / "rtl8723d_fw.bin"
    if bt_fw.exists():
        rootfs_files.append(("lib/firmware/rtl_bt/rtl8723d_fw.bin", bt_fw.read_bytes()))
    bt_cfg = repo / "assets" / "firmware" / "rtl8723d_config.bin"
    if bt_cfg.exists():
        rootfs_files.append(("lib/firmware/rtl_bt/rtl8723d_config.bin", bt_cfg.read_bytes()))
    merkle_hex = build_zirvfs_root_image(
        ["bin", "etc", "etc/ui", "lib", "lib/firmware", "lib/firmware/rtw88", "lib/firmware/rtl_bt", "usr", "usr/share"],
        rootfs_files,
        rootfs_out,
    )
    merkle_out.write_text(merkle_hex, encoding="ascii")
    (esp / "EFI" / "BOOT" / "BOOTX64.EFI").write_bytes(boot_efi)
    (esp / "boot" / "zirvium.elf").write_bytes(zirvium)

    esp_img = build_fat16_esp(boot_efi, zirvium, rootfs_out.read_bytes(), merkle_hex.encode("ascii"))
    iso_out = dist / (f"zirvos-{tag}.iso" if tag != "dev" else "zirvos.iso")
    build_bootable_uefi_iso(esp_img, iso_out)
    print(f"==> Packed ZirvFS v2.0 RO RootFS ({rootfs_out.stat().st_size} B) Merkle={merkle_hex}")
    print(f"==> Built Bootable UEFI OS ISO: {iso_out} ({iso_out.stat().st_size} B)")


if __name__ == "__main__":
    main()
