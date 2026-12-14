#!/usr/bin/env python3
"""
ZirvOS Git-Backed OTA Update & App Store Registry Manager (`scripts/ota_server.py`).
Pure Python 3 standard library — zero external dependencies.

Maintains the Git-versioned server registry under `updates/` so installed ZirvOS machines
and LiveCD sessions can check, diff, download, verify, and apply OS updates (`.zupd`) and
App Store updates (`.zapp`) directly over TLS 1.3 from:
  - https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/updates/...
  - https://gauthamnair2005.github.io/ZirvOS/updates/...

Commands:
  sync         Generate/refresh channels.json, catalog.json, delta-overlay.zupd & .zapp packages
  publish-os   Bump OS build_seq (or version) for a channel and repack its delta .zupd bundle
  publish-app  Bump an app's version & rev, repack its .zapp binary, and update catalog.json
  verify       Cryptographically verify every JSON manifest, .zupd, and .zapp in updates/
"""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import struct
import subprocess
import sys
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
UPDATES_DIR = REPO_ROOT / "updates"
APPS_DIR = UPDATES_DIR / "apps"
PKG_DIR = APPS_DIR / "packages"
RELEASES_DIR = UPDATES_DIR / "releases"

GITHUB_REPO = "gauthamnair2005/ZirvOS"
RAW_PREFIX = f"/{GITHUB_REPO}/main/updates"
OTA_BIN_PREFIX = f"/{GITHUB_REPO}/ota-bin"
RELEASE_DL_BASE = f"https://github.com/{GITHUB_REPO}/releases/download"

# Exact binary struct sizes matching `crates/zirvos-abi/src/pkg.rs`
ZAPP_HEADER_SIZE = 192
ZUPD_HEADER_SIZE = 200

ZUPD_CHAN_MAP = {"stable": 0, "beta": 1, "nightly": 2}

# ZappPerms bitmask constants matching `crates/zirvos-abi/src/pkg.rs`
PERM_STORAGE_HOME = 1 << 0
PERM_NET_HTTP = 1 << 2
PERM_NET_HTTPS = 1 << 3
PERM_AUDIO = 1 << 4
PERM_GPU_3D = 1 << 5
PERM_CLIPBOARD = 1 << 6

DEFAULT_APPS: list[dict[str, Any]] = [
    {
        "id": "zirv-office",
        "name": "ZirvOffice Suite",
        "version": "1.5.0",
        "rev": 1,
        "author": "ZirvOS Team",
        "category": "productivity",
        "perms": PERM_STORAGE_HOME | PERM_CLIPBOARD,
        "desc": "Docs, formula spreadsheets, and Modern Metro slide decks.",
        "notes": "Unified v1.5 Beta engine release with ZirvFS persistent saves.",
    },
    {
        "id": "zirv-web",
        "name": "ZirvWeb Browser",
        "version": "1.5.0",
        "rev": 1,
        "author": "ZirvOS Team",
        "category": "internet",
        "perms": PERM_NET_HTTP | PERM_NET_HTTPS | PERM_CLIPBOARD,
        "desc": "Native HTML5/CSS layout engine and ZirvJS runtime over TLS 1.3.",
        "notes": "TLS 1.3 ChaCha20-Poly1305 browser engine synced to v1.5 Beta.",
    },
    {
        "id": "zirv-codepad",
        "name": "CodePad SDK",
        "version": "1.5.0",
        "rev": 1,
        "author": "ZirvOS Developers",
        "category": "productivity",
        "perms": PERM_STORAGE_HOME | PERM_CLIPBOARD,
        "desc": "Developer scratchpad, .zapp manifest inspector & ZirvSDK sandbox.",
        "notes": "Includes ZAPP1 v1 validator and live ZirvSDK preview templates.",
    },
    {
        "id": "zirv-netdiag",
        "name": "NetPulse Radar",
        "version": "1.5.0",
        "rev": 1,
        "author": "ZirvOS Network",
        "category": "internet",
        "perms": PERM_NET_HTTP | PERM_NET_HTTPS,
        "desc": "Wi-Fi signal meter, Bluetooth device radar, clock sync & speed monitor.",
        "notes": "Supports 32-entry Wi-Fi/Bluetooth radar scanning & SNTP drift check.",
    },
    {
        "id": "zirv-3d-studio",
        "name": "Zirv3D Studio",
        "version": "1.5.0",
        "rev": 1,
        "author": "Zirv3D Graphics",
        "category": "creative",
        "perms": PERM_STORAGE_HOME | PERM_GPU_3D,
        "desc": "Hardware PBR scene viewer, lighting studio & VirGL/iGPU shader tester.",
        "notes": "Anti-aliased Zirv3D pipeline tuned for UHD 610 GT1 & VirtIO-GPU.",
    },
    {
        "id": "zirv-synthwave",
        "name": "SynthWave Deck",
        "version": "1.5.0",
        "rev": 1,
        "author": "ZirvAudio Lab",
        "category": "creative",
        "perms": PERM_GPU_3D | PERM_AUDIO,
        "desc": "Real-time beat sequencer, HDA synth studio & Bluetooth audio caster.",
        "notes": "Low-latency HDA + Bluetooth A2DP audio casting preset pack.",
    },
]


def git_short_sha() -> str:
    try:
        out = subprocess.check_output(
            ["git", "rev-parse", "--short", "HEAD"],
            cwd=REPO_ROOT,
            stderr=subprocess.DEVNULL,
            text=True,
        ).strip()
        return out or "v15beta"
    except Exception:
        return "v15beta"


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def read_rootfs_merkle() -> str:
    sha_path = REPO_ROOT / "build" / "esp" / "boot" / "rootfs.sha256"
    if sha_path.exists():
        txt = sha_path.read_text(encoding="ascii").strip()
        if len(txt) == 64:
            return txt.lower()
    channels_path = UPDATES_DIR / "channels.json"
    if channels_path.exists():
        try:
            cur = json.loads(channels_path.read_text(encoding="utf-8"))
            m = cur.get("channels", {}).get("beta", {}).get("rootfs_merkle", "")
            if len(m) == 64:
                return m.lower()
        except Exception:
            pass
    return "0" * 64


def read_esp_binaries_meta() -> dict[str, Any] | None:
    p_boot = REPO_ROOT / "build" / "esp" / "EFI" / "BOOT" / "BOOTX64.EFI"
    p_kern = REPO_ROOT / "build" / "esp" / "boot" / "zirvium.elf"
    p_rf = REPO_ROOT / "build" / "esp" / "boot" / "rootfs.zirvfs"
    if p_boot.exists() and p_kern.exists() and p_rf.exists():
        b_boot = p_boot.read_bytes()
        b_kern = p_kern.read_bytes()
        b_rf = p_rf.read_bytes()
        return {
            "boot_efi_bytes": len(b_boot),
            "boot_efi_sha256": hashlib.sha256(b_boot).hexdigest(),
            "kernel_bytes": len(b_kern),
            "kernel_sha256": hashlib.sha256(b_kern).hexdigest(),
            "rootfs_bytes": len(b_rf),
            "rootfs_sha256": hashlib.sha256(b_rf).hexdigest(),
        }
    return None


def fixed_bytes(text: str, size: int) -> bytes:
    raw = text.encode("utf-8")[:size]
    return raw + b"\x00" * (size - len(raw))


def pack_zapp(app: dict[str, Any], git_sha: str) -> tuple[bytes, str]:
    """Pack a spec-compliant 192-byte ZAPP1 binary matching `crates/zirvos-abi/src/pkg.rs`."""
    manifest_text = (
        f"id={app['id']}\n"
        f"name={app['name']}\n"
        f"version={app['version']}\n"
        f"rev={app['rev']}\n"
        f"author={app['author']}\n"
        f"category={app['category']}\n"
        f"commit={git_sha}\n"
        f"desc={app['desc']}\n"
        f"notes={app.get('notes', '')}\n"
    ).encode("utf-8")
    payload = (
        f"ZAPP_SDK_V2_PKG:{app['id']}:{app['version']}:r{app['rev']}:{git_sha}\n"
    ).encode("utf-8")
    payload_sha = hashlib.sha256(payload).digest()

    manifest_off = ZAPP_HEADER_SIZE
    payload_off = ZAPP_HEADER_SIZE + len(manifest_text)

    hdr = bytearray(ZAPP_HEADER_SIZE)
    hdr[0:8] = b"ZAPP1\x00\x00\x00"
    struct.pack_into("<HHI", hdr, 8, 1, 0, int(app["perms"]))
    hdr[16:40] = fixed_bytes(app["id"], 24)
    hdr[40:56] = fixed_bytes(app["version"], 16)
    hdr[56:80] = fixed_bytes(app["author"], 24)
    struct.pack_into(
        "<IIII",
        hdr,
        80,
        manifest_off,
        len(manifest_text),
        payload_off,
        len(payload),
    )
    hdr[96:128] = payload_sha
    # Deterministic provenance digest in signature slot (until Ed25519 signing key is configured)
    hdr[128:160] = hashlib.sha256(bytes(hdr[0:128]) + manifest_text).digest()
    hdr[160:192] = hashlib.sha256(payload_sha + git_sha.encode("ascii")).digest()

    blob = bytes(hdr) + manifest_text + payload
    return blob, hashlib.sha256(blob).hexdigest()


def pack_zupd_overlay(
    version: str,
    channel: str,
    build_seq: int,
    git_sha: str,
    rootfs_merkle_hex: str,
    notes: str,
) -> tuple[bytes, str]:
    """Pack a spec-compliant 200-byte ZUPD1 delta overlay bundle matching `crates/zirvos-abi/src/pkg.rs`."""
    payload = (
        f"# ZirvOS Git-Backed OTA Overlay Bundle\n"
        f"version={version}\n"
        f"channel={channel}\n"
        f"build_seq={build_seq}\n"
        f"commit={git_sha}\n"
        f"rootfs_merkle={rootfs_merkle_hex}\n"
        f"published_utc={utc_now()}\n"
        f"notes={notes}\n"
    ).encode("utf-8")
    payload_sha = hashlib.sha256(payload).digest()
    try:
        merkle_bytes = bytes.fromhex(rootfs_merkle_hex)
        if len(merkle_bytes) != 32:
            merkle_bytes = payload_sha
    except ValueError:
        merkle_bytes = payload_sha

    chan_id = ZUPD_CHAN_MAP.get(channel, 1)
    # Component flags: KERNEL | ROOTFS | ZIRVUI | ZIRVSHELL | LIVE_RAM_COMPAT
    comp_flags = (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 5)

    hdr = bytearray(ZUPD_HEADER_SIZE)
    hdr[0:8] = b"ZUPD1\x00\x00\x00"
    struct.pack_into("<HBBI", hdr, 8, 1, chan_id, 0, comp_flags)
    hdr[16:32] = fixed_bytes(version, 16)
    hdr[32:48] = fixed_bytes("v1.0-beta", 16)
    hdr[48:64] = fixed_bytes(f"b{build_seq}-{git_sha}", 16)
    struct.pack_into("<II", hdr, 64, ZUPD_HEADER_SIZE, len(payload))
    hdr[72:104] = merkle_bytes
    hdr[104:136] = payload_sha
    hdr[136:168] = hashlib.sha256(bytes(hdr[0:136])).digest()
    hdr[168:200] = hashlib.sha256(payload_sha + f"{version}:{build_seq}".encode("ascii")).digest()

    blob = bytes(hdr) + payload
    return blob, hashlib.sha256(blob).hexdigest()


def load_existing_catalog() -> list[dict[str, Any]]:
    cat_path = APPS_DIR / "catalog.json"
    if not cat_path.exists():
        return [dict(a) for a in DEFAULT_APPS]
    try:
        data = json.loads(cat_path.read_text(encoding="utf-8"))
        existing = {a["id"]: a for a in data.get("apps", [])}
        merged = []
        for base in DEFAULT_APPS:
            cur = dict(base)
            if base["id"] in existing:
                old = existing[base["id"]]
                cur["version"] = old.get("version", base["version"])
                cur["rev"] = int(old.get("rev", base["rev"]))
                cur["notes"] = old.get("notes", base["notes"])
            merged.append(cur)
        # Preserve any custom third-party apps added to catalog.json
        base_ids = {a["id"] for a in DEFAULT_APPS}
        for app_id, old in existing.items():
            if app_id not in base_ids:
                merged.append(old)
        return merged
    except Exception:
        return [dict(a) for a in DEFAULT_APPS]


def load_existing_channels(version: str, git_sha: str, merkle: str) -> dict[str, Any]:
    ch_path = UPDATES_DIR / "channels.json"
    if ch_path.exists():
        try:
            return json.loads(ch_path.read_text(encoding="utf-8"))
        except Exception:
            pass
    default_entry = lambda ch, notes: {
        "version": version,
        "build_seq": 1,
        "commit": git_sha,
        "min_from": "v1.0-beta",
        "live_ram_ok": True,
        "requires_reboot": False,
        "rootfs_merkle": merkle,
        "zupd_path": f"{RAW_PREFIX}/releases/{version}/delta-overlay.zupd",
        "zupd_sha256": "",
        "zupd_bytes": 0,
        "full_zupd_url": f"{RELEASE_DL_BASE}/{version}/zirvos-update.zupd",
        "notes": notes,
    }
    return {
        "schema": 1,
        "repo": GITHUB_REPO,
        "updated_utc": utc_now(),
        "channels": {
            "stable": default_entry("stable", "ZirvOS v1.5 Beta unified release baseline."),
            "beta": default_entry(
                "beta",
                "ZirvOS v1.5 Beta: bootable UEFI ESP installer, persistent ZirvFS v2.0 & Git OTA.",
            ),
            "nightly": default_entry("nightly", "Latest main branch development overlay build."),
        },
    }


def write_registry(
    channels_doc: dict[str, Any],
    apps_list: list[dict[str, Any]],
    git_sha: str,
    merkle: str,
    esp_meta: dict[str, Any] | None = None,
    target_channels: set[str] | None = None,
) -> None:
    UPDATES_DIR.mkdir(parents=True, exist_ok=True)
    PKG_DIR.mkdir(parents=True, exist_ok=True)
    RELEASES_DIR.mkdir(parents=True, exist_ok=True)

    # 1. Pack & write all .zapp packages + compact updates/apps/catalog.json
    cat_entries = []
    for app in apps_list:
        blob, sha_hex = pack_zapp(app, git_sha)
        pkg_file = PKG_DIR / f"{app['id']}.zapp"
        pkg_file.write_bytes(blob)
        cat_entries.append(
            {
                "id": app["id"],
                "name": app["name"],
                "version": app["version"],
                "rev": int(app["rev"]),
                "author": app["author"],
                "category": app["category"],
                "perms": int(app["perms"]),
                "size_bytes": len(blob),
                "sha256": sha_hex,
                "zapp_path": f"{RAW_PREFIX}/apps/packages/{app['id']}.zapp",
                "desc": app["desc"],
                "notes": app.get("notes", ""),
            }
        )

    catalog_doc = {
        "schema": 1,
        "repo": GITHUB_REPO,
        "updated_utc": utc_now(),
        "commit": git_sha,
        "apps": cat_entries,
    }
    (APPS_DIR / "catalog.json").write_text(
        json.dumps(catalog_doc, indent=2) + "\n", encoding="utf-8"
    )

    # 2. Pack per-version delta-overlay.zupd & manifest.json and update channels.json
    channels_doc["schema"] = 1
    channels_doc["repo"] = GITHUB_REPO
    channels_doc["updated_utc"] = utc_now()

    written_versions: set[str] = set()
    for ch_name, ch in channels_doc["channels"].items():
        ver = ch["version"]
        seq = int(ch.get("build_seq", 1))
        ch["commit"] = ch.get("commit") or git_sha
        if esp_meta and (target_channels is None or ch_name in target_channels or int(ch.get("boot_efi_bytes", 0)) == 0):
            ch["boot_efi_bytes"] = esp_meta["boot_efi_bytes"]
            ch["boot_efi_sha256"] = esp_meta["boot_efi_sha256"]
            ch["kernel_bytes"] = esp_meta["kernel_bytes"]
            ch["kernel_sha256"] = esp_meta["kernel_sha256"]
            ch["rootfs_bytes"] = esp_meta["rootfs_bytes"]
            ch["rootfs_sha256"] = esp_meta["rootfs_sha256"]
            if len(merkle) == 64:
                ch["rootfs_merkle"] = merkle
        elif len(ch.get("rootfs_merkle", "")) != 64:
            ch["rootfs_merkle"] = merkle if len(merkle) == 64 else "0" * 64

        ch["bin_base_path"] = f"{OTA_BIN_PREFIX}/{ch_name}"
        ch["zupd_path"] = f"{RAW_PREFIX}/releases/{ver}/delta-overlay.zupd"
        ch["full_zupd_url"] = f"{RELEASE_DL_BASE}/{ver}/zirvos-update.zupd"
        ch["iso_url"] = f"{RELEASE_DL_BASE}/{ver}/zirvos-{ver}.iso"

        rel_dir = RELEASES_DIR / ver
        rel_dir.mkdir(parents=True, exist_ok=True)
        # Prefer beta channel metadata as canonical delta bundle when channels share a tag
        if ver not in written_versions or ch_name == "beta":
            blob, sha_hex = pack_zupd_overlay(
                ver, ch_name, seq, ch["commit"], ch["rootfs_merkle"], ch.get("notes", "")
            )
            (rel_dir / "delta-overlay.zupd").write_bytes(blob)
            rel_manifest = {
                "schema": 1,
                "version": ver,
                "channel": ch_name,
                "build_seq": seq,
                "commit": ch["commit"],
                "published_utc": utc_now(),
                "rootfs_merkle": ch["rootfs_merkle"],
                "ota_binaries": {
                    "bin_base_path": ch["bin_base_path"],
                    "boot_efi_bytes": int(ch.get("boot_efi_bytes", 0)),
                    "boot_efi_sha256": ch.get("boot_efi_sha256", ""),
                    "kernel_bytes": int(ch.get("kernel_bytes", 0)),
                    "kernel_sha256": ch.get("kernel_sha256", ""),
                    "rootfs_bytes": int(ch.get("rootfs_bytes", 0)),
                    "rootfs_sha256": ch.get("rootfs_sha256", ""),
                },
                "delta_zupd": {
                    "path": ch["zupd_path"],
                    "size_bytes": len(blob),
                    "sha256": sha_hex,
                },
                "full_zupd_url": ch["full_zupd_url"],
                "iso_url": ch["iso_url"],
                "notes": ch.get("notes", ""),
            }
            (rel_dir / "manifest.json").write_text(
                json.dumps(rel_manifest, indent=2) + "\n", encoding="utf-8"
            )
            written_versions.add(ver)

    # Sync exact delta-overlay.zupd size & sha256 into every channel pointing to that version
    for ch in channels_doc["channels"].values():
        ver = ch["version"]
        zpath = RELEASES_DIR / ver / "delta-overlay.zupd"
        raw = zpath.read_bytes()
        ch["zupd_bytes"] = len(raw)
        ch["zupd_sha256"] = hashlib.sha256(raw).hexdigest()

    (UPDATES_DIR / "channels.json").write_text(
        json.dumps(channels_doc, indent=2) + "\n", encoding="utf-8"
    )


def verify_registry() -> int:
    errors: list[str] = []

    ch_path = UPDATES_DIR / "channels.json"
    cat_path = APPS_DIR / "catalog.json"
    for req in (ch_path, cat_path):
        if not req.exists():
            print(f"[FAIL] Missing required registry file: {req}")
            return 1

    ch_raw = ch_path.read_bytes()
    cat_raw = cat_path.read_bytes()
    if len(ch_raw) > 15360:
        errors.append(f"channels.json ({len(ch_raw)} B) exceeds 15 KiB single-TLS-GET budget")
    if len(cat_raw) > 15360:
        errors.append(f"catalog.json ({len(cat_raw)} B) exceeds 15 KiB single-TLS-GET budget")

    channels_doc = json.loads(ch_raw.decode("utf-8"))
    for ch_name, ch in channels_doc.get("channels", {}).items():
        ver = ch["version"]
        zfile = RELEASES_DIR / ver / "delta-overlay.zupd"
        if not zfile.exists():
            errors.append(f"channel '{ch_name}': missing {zfile}")
            continue
        blob = zfile.read_bytes()
        if len(blob) < ZUPD_HEADER_SIZE or blob[0:8] != b"ZUPD1\x00\x00\x00":
            errors.append(f"channel '{ch_name}': invalid ZUPD1 magic/header in {zfile}")
            continue
        p_off, p_len = struct.unpack_from("<II", blob, 64)
        if p_off + p_len > len(blob):
            errors.append(f"channel '{ch_name}': payload bounds overflow in {zfile}")
            continue
        exp_psha = blob[104:136]
        got_psha = hashlib.sha256(blob[p_off : p_off + p_len]).digest()
        if exp_psha != got_psha:
            errors.append(f"channel '{ch_name}': payload SHA-256 mismatch in {zfile}")
        file_sha = hashlib.sha256(blob).hexdigest()
        if ch.get("zupd_sha256") != file_sha:
            errors.append(f"channel '{ch_name}': channels.json zupd_sha256 mismatch")

    catalog_doc = json.loads(cat_raw.decode("utf-8"))
    for app in catalog_doc.get("apps", []):
        pfile = PKG_DIR / f"{app['id']}.zapp"
        if not pfile.exists():
            errors.append(f"app '{app['id']}': missing {pfile}")
            continue
        blob = pfile.read_bytes()
        if len(blob) < ZAPP_HEADER_SIZE or blob[0:8] != b"ZAPP1\x00\x00\x00":
            errors.append(f"app '{app['id']}': invalid ZAPP1 magic/header")
            continue
        m_off, m_len, p_off, p_len = struct.unpack_from("<IIII", blob, 80)
        if m_off + m_len > len(blob) or p_off + p_len > len(blob):
            errors.append(f"app '{app['id']}': manifest/payload bounds overflow")
            continue
        exp_psha = blob[96:128]
        got_psha = hashlib.sha256(blob[p_off : p_off + p_len]).digest()
        if exp_psha != got_psha:
            errors.append(f"app '{app['id']}': payload SHA-256 mismatch")
        if app.get("sha256") != hashlib.sha256(blob).hexdigest():
            errors.append(f"app '{app['id']}': catalog.json sha256 mismatch")

    if errors:
        for e in errors:
            print(f"[FAIL] {e}")
        return 1

    print(
        f"[OK] Verified ZirvOS Git OTA Registry: "
        f"{len(channels_doc['channels'])} channels ({len(ch_raw)} B), "
        f"{len(catalog_doc['apps'])} .zapp apps ({len(cat_raw)} B)"
    )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="ZirvOS Git-Backed OTA Registry Manager")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_sync = sub.add_parser("sync", help="Generate or refresh updates/ manifests & binary bundles")
    p_sync.add_argument("--version", default="v1.5-beta")
    p_sync.add_argument("--channels", default="stable,beta,nightly")
    p_sync.add_argument("--bump-seq", action="store_true")

    p_os = sub.add_parser("publish-os", help="Publish an OS update revision to a channel")
    p_os.add_argument("--channel", choices=["stable", "beta", "nightly"], default="beta")
    p_os.add_argument("--version", default="v1.5-beta")
    p_os.add_argument("--bump-seq", action="store_true", default=True)
    p_os.add_argument("--notes", default="")

    p_app = sub.add_parser("publish-app", help="Publish an app package update to catalog.json")
    p_app.add_argument("--id", required=True)
    p_app.add_argument("--version", required=True)
    p_app.add_argument("--notes", default="")
    p_app.add_argument("--bump-rev", action="store_true", default=True)

    sub.add_parser("verify", help="Verify all manifests, .zupd, and .zapp files")

    args = parser.parse_args()
    if args.cmd == "verify":
        return verify_registry()

    git_sha = git_short_sha()
    merkle = read_rootfs_merkle()
    esp_meta = read_esp_binaries_meta()
    apps_list = load_existing_catalog()

    if args.cmd == "sync":
        ch_doc = load_existing_channels(args.version, git_sha, merkle)
        ch_set = {c.strip() for c in args.channels.split(",") if c.strip()}
        for ch_name, ch in ch_doc["channels"].items():
            if ch_name in ch_set:
                ch["commit"] = git_sha
                if args.bump_seq:
                    ch["build_seq"] = int(ch.get("build_seq", 1)) + 1
        write_registry(ch_doc, apps_list, git_sha, merkle, esp_meta=esp_meta, target_channels=ch_set)
        return verify_registry()

    if args.cmd == "publish-os":
        ch_doc = load_existing_channels(args.version, git_sha, merkle)
        ch = ch_doc["channels"][args.channel]
        ch["version"] = args.version
        ch["commit"] = git_sha
        if args.bump_seq:
            ch["build_seq"] = int(ch.get("build_seq", 0)) + 1
        if args.notes:
            ch["notes"] = args.notes
        write_registry(
            ch_doc, apps_list, git_sha, merkle, esp_meta=esp_meta, target_channels={args.channel}
        )
        print(
            f"[OK] Published OS update: channel={args.channel} version={ch['version']} "
            f"build_seq={ch['build_seq']} commit={git_sha}"
        )
        return verify_registry()

    if args.cmd == "publish-app":
        ch_doc = load_existing_channels("v1.5-beta", git_sha, merkle)
        found = False
        for app in apps_list:
            if app["id"] == args.id:
                app["version"] = args.version
                if args.bump_rev:
                    app["rev"] = int(app.get("rev", 0)) + 1
                if args.notes:
                    app["notes"] = args.notes
                found = True
                print(
                    f"[OK] Published App update: {app['id']} v{app['version']} (rev {app['rev']})"
                )
                break
        if not found:
            print(f"[FAIL] Unknown app id '{args.id}'", file=sys.stderr)
            return 1
        write_registry(ch_doc, apps_list, git_sha, merkle, esp_meta=None)
        return verify_registry()

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
