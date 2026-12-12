#!/usr/bin/env python3
"""
ZirvOS Automated Release & Interactive README Maintainer
Pure Python 3 standard library (zero external dependencies).

Subcommands:
  next-version   Compute next SemVer tag from Cargo.toml + git tags + commits
  release-notes  Generate formatted GitHub Release notes + binary table + checksums
  sync-readme    Update docs/build-manifest.json, docs/assets/telemetry-strip.svg,
                 and dynamic live-telemetry / release sections in README.md
"""

from __future__ import annotations

import argparse
import datetime as dt
import html
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
REPO_SLUG = os.environ.get("GITHUB_REPOSITORY", "gauthamnair2005/ZirvOS")

SEMVER_RE = re.compile(r"^v?(\d+)\.(\d+)(?:\.(\d+))?(?:-([A-Za-z0-9.]+))?$")


def run_git(*args: str, check: bool = False) -> str:
    res = subprocess.run(
        ["git", *args],
        cwd=REPO_ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    if check and res.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)} failed: {res.stderr.strip()}")
    return res.stdout.strip()


def read_cargo_version() -> tuple[int, int, int, str]:
    cargo_toml = (REPO_ROOT / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'(?m)^\s*version\s*=\s*"(\d+)\.(\d+)\.(\d+)(?:-([A-Za-z0-9.]+))?"', cargo_toml)
    if not m:
        return (1, 0, 0, "beta")
    return (int(m.group(1)), int(m.group(2)), int(m.group(3)), m.group(4) or "")


def format_tag(ver: tuple[int, int, int, str]) -> str:
    maj, minor, patch, pre = ver
    if pre:
        if patch == 0 and pre.lower() == "beta":
            return f"v{maj}.{minor}-beta"
        return f"v{maj}.{minor}.{patch}-{pre}"
    return f"v{maj}.{minor}.{patch}"


def ver_sort_key(ver: tuple[int, int, int, str]) -> tuple[int, int, int, int, str]:
    # Pre-releases sort slightly below final release of the same major.minor.patch
    return (ver[0], ver[1], ver[2], 0 if ver[3] else 1, ver[3])


def list_semver_tags() -> list[tuple[tuple[int, int, int, str], str]]:
    raw = run_git("tag", "--list", "v*")
    tags: list[tuple[tuple[int, int, int, str], str]] = []
    for line in raw.splitlines():
        line = line.strip()
        m = SEMVER_RE.match(line)
        if m:
            ver = (int(m.group(1)), int(m.group(2)), int(m.group(3) or 0), m.group(4) or "")
            tags.append((ver, line))
    tags.sort(key=lambda item: ver_sort_key(item[0]), reverse=True)
    return tags


def commits_since(prev_tag: str | None) -> list[dict[str, str]]:
    rev_range = f"{prev_tag}..HEAD" if prev_tag else "HEAD"
    fmt = "%h%x1f%s%x1f%ad%x1f%an"
    raw = run_git("log", rev_range, f"--pretty=format:{fmt}", "--date=short", "-n", "50")
    out: list[dict[str, str]] = []
    for line in raw.splitlines():
        if not line.strip():
            continue
        parts = line.split("\x1f")
        if len(parts) == 4:
            out.append({
                "sha": parts[0],
                "subject": parts[1],
                "date": parts[2],
                "author": parts[3],
            })
    return out


def cmd_next_version(args: argparse.Namespace) -> None:
    cargo_ver = read_cargo_version()
    tags = list_semver_tags()
    latest_ver, latest_tag = tags[0] if tags else (None, None)

    head_msg = run_git("log", "-1", "--pretty=%B")
    head_subject = head_msg.splitlines()[0] if head_msg else ""

    skip_release = False
    if not args.force:
        lower = head_msg.lower()
        if "[skip release]" in lower or "[no release]" in lower:
            skip_release = True
        elif head_subject.startswith(("chore(readme):", "chore(release):", "docs(readme):")):
            skip_release = True

    if args.bump == "none":
        skip_release = True

    if latest_tag is None:
        next_ver = cargo_ver
        bump_reason = "initial-release"
    elif skip_release:
        next_ver = latest_ver
        bump_reason = "skipped"
    else:
        commits = commits_since(latest_tag)
        if not commits and not args.force:
            skip_release = True
            next_ver = latest_ver
            bump_reason = "no-new-commits"
        elif ver_sort_key(cargo_ver) > ver_sort_key(latest_ver) and args.bump == "auto":
            next_ver = cargo_ver
            bump_reason = "cargo-toml-bump"
        else:
            maj, minor, patch, pre = latest_ver
            if args.bump == "major":
                next_ver = (maj + 1, 0, 0, "")
                bump_reason = "manual-major"
            elif args.bump == "minor":
                next_ver = (maj, minor + 1, 0, "")
                bump_reason = "manual-minor"
            elif args.bump == "patch":
                next_ver = (maj, minor, patch + 1, pre)
                bump_reason = "manual-patch"
            else:
                # Auto SemVer bump from commit messages since last tag
                subjects = "\n".join(c["subject"] for c in commits)
                all_bodies = run_git("log", f"{latest_tag}..HEAD", "--pretty=%B")
                if re.search(r"(\[major\]|BREAKING CHANGE|^[a-z]+(\([^)]+\))?!:)", all_bodies, re.M):
                    next_ver = (maj + 1, 0, 0, "") if maj >= 1 else (maj, minor + 1, 0, "")
                    bump_reason = "breaking-change"
                elif re.search(r"(\[minor\]|^feat(\([^)]+\))?:)", subjects, re.M | re.I):
                    next_ver = (maj, minor + 1, 0, pre)
                    bump_reason = "feature-commit"
                else:
                    next_ver = (maj, minor, patch + 1, pre)
                    bump_reason = "code-change-patch"

    next_tag = format_tag(next_ver)
    ver_str = f"{next_ver[0]}.{next_ver[1]}.{next_ver[2]}" + (f"-{next_ver[3]}" if next_ver[3] else "")
    result = {
        "should_release": not skip_release,
        "previous_tag": latest_tag or "",
        "next_tag": next_tag,
        "version": ver_str,
        "is_prerelease": bool(next_ver[3]),
        "reason": bump_reason,
    }

    if args.github_output:
        with open(args.github_output, "a", encoding="utf-8") as fh:
            for k, v in result.items():
                val = "true" if v is True else ("false" if v is False else str(v))
                fh.write(f"{k}={val}\n")

    print(json.dumps(result, indent=2))


def collect_codebase_metrics() -> dict[str, Any]:
    crates_dir = REPO_ROOT / "crates"
    crates = sorted(p.name for p in crates_dir.iterdir() if p.is_dir() and (p / "Cargo.toml").exists())

    rs_files = sorted(crates_dir.rglob("*.rs"))
    total_loc = 0
    for f in rs_files:
        with f.open("r", encoding="utf-8", errors="ignore") as fh:
            total_loc += sum(1 for _ in fh)

    # Count external dependencies from Cargo.lock (packages without source are workspace crates)
    ext_deps = 0
    cargo_lock = REPO_ROOT / "Cargo.lock"
    if cargo_lock.exists():
        text = cargo_lock.read_text(encoding="utf-8", errors="ignore")
        ext_deps = len(re.findall(r'(?m)^source\s*=\s*"', text))

    icons_dir = REPO_ROOT / "assets" / "icons"
    icon_count = len(list(icons_dir.glob("*.svg"))) if icons_dir.exists() else 0

    return {
        "crates": crates,
        "crate_count": len(crates),
        "rs_files": len(rs_files),
        "loc": total_loc,
        "external_crates": ext_deps,
        "icon_count": icon_count,
    }


def fmt_kib(n_bytes: int) -> str:
    return f"{n_bytes / 1024:.1f} KiB"


def fmt_mib(n_bytes: int) -> str:
    return f"{n_bytes / (1024 * 1024):.2f} MiB"


def cmd_release_notes(args: argparse.Namespace) -> None:
    manifest = json.loads(Path(args.manifest).read_text(encoding="utf-8"))
    metrics = collect_codebase_metrics()
    tag = args.tag
    prev_tag = args.prev_tag or None
    commits = [
        c for c in commits_since(prev_tag)
        if not c["subject"].startswith(("chore(readme):", "chore(release):"))
    ]

    feats, fixes, perf, other = [], [], [], []
    for c in commits:
        s = c["subject"]
        item = f"- {s} (`{c['sha']}`)"
        sl = s.lower()
        if sl.startswith(("feat", "add ", "upgrade")):
            feats.append(item)
        elif sl.startswith(("fix", "bug")):
            fixes.append(item)
        elif sl.startswith(("perf", "opt")):
            perf.append(item)
        else:
            other.append(item)

    bins: dict[str, int] = manifest.get("binaries", {})
    total_bytes = int(manifest.get("total_bytes", sum(bins.values())))

    lines: list[str] = [
        f"## 🚀 ZirvOS `{tag}`",
        "",
        f"> **100% Pure Rust** (`{metrics['rs_files']}` source files · `{metrics['loc']:,}` LOC · `{metrics['external_crates']}` external crates) — Total OS binary footprint: **{fmt_mib(total_bytes)}** (`{total_bytes:,}` bytes)",
        "",
        "### 📦 Included Release Artifacts",
        "",
        "| Artifact | Description |",
        "| :--- | :--- |",
        f"| `zirvos-{tag}.iso` | Bootable El Torito UEFI OS ISO (`EFI/BOOT/BOOTX64.EFI` + `\\boot\\zirvium.elf` + Merkle-sealed Read-Only `\\boot\\rootfs.zirvfs`) |",
        f"| `zirvos-{tag}-esp.zip` | Ready-to-boot UEFI EFI System Partition (`EFI/BOOT/BOOTX64.EFI` + `boot/zirvium.elf` + `boot/rootfs.zirvfs`) |",
        f"| `zirvos-{tag}-uefi.img.gz` | Bootable 64 MiB FAT32 UEFI USB disk image (decompress & flash to USB or boot in QEMU) |",
        f"| `zirvos-{tag}-binaries.tar.gz` | Standalone compiled bootloader, kernel, sealed RootFS image, and Merkle seal |",
        "| `SHA256SUMS.txt` | SHA-256 verification checksums for all artifacts |",
        "| `build-manifest.json` | Machine-readable build metadata & binary size manifest |",
        "",
        "### 📊 Binary Footprint",
        "",
        "| Component | Target | Role | Size |",
        "| :--- | :--- | :--- | ---: |",
        f"| `BOOTX64.EFI` | `x86_64-unknown-uefi` | Pure-Rust UEFI Bootloader (ISO/ZirvFS-RO + 64 TiB 1G/2M paging) | **{fmt_kib(bins.get('BOOTX64.EFI', 0))}** |",
        f"| `ZIRVIUM.ELF` | `x86_64-unknown-none` | Zirvium Hybrid Kernel + ZirvFS v2.0 + exFAT + ZirvNet + xHCI/I2C-HID | **{fmt_kib(bins.get('ZIRVIUM.ELF', 0))}** |",
        f"| `INIT.ELF` | `x86_64-unknown-none` | Ring-3 Capability Bootstrap Verifier (in `/bin/init.elf`) | **{fmt_kib(bins.get('INIT.ELF', 0))}** |",
        f"| `ZIRVSHELL.ELF` | `x86_64-unknown-none` | Standalone Non-POSIX Structured Pipe Shell (in `/bin/zirvshell.elf`) | **{fmt_kib(bins.get('ZIRVSHELL.ELF', 0))}** |",
        f"| `ZIRVUI.ELF` | `x86_64-unknown-none` | ZirvUI Desktop + ZirvFlux + Zirv3D v2.0 + Games (in `/bin/zirvui.elf`) | **{fmt_kib(bins.get('ZIRVUI.ELF', 0))}** |",
        f"| **Total** | **5 UEFI / ELF Binaries** | **Complete Bootable OS** | **{fmt_mib(total_bytes)}** |",
        "",
        "### 📝 What's Changed",
        "",
    ]

    if feats:
        lines.extend(["#### ✨ Features & Upgrades", *feats, ""])
    if perf:
        lines.extend(["#### ⚡ Performance", *perf, ""])
    if fixes:
        lines.extend(["#### 🐛 Fixes", *fixes, ""])
    if other:
        lines.extend(["#### 🔧 Commits & Maintenance", *other, ""])
    if not (feats or perf or fixes or other):
        lines.extend(["- Automated release build from `main`.", ""])

    if prev_tag:
        lines.extend([
            f"**Full Changelog:** https://github.com/{REPO_SLUG}/compare/{prev_tag}...{tag}",
            "",
        ])

    lines.extend([
        "### ⚡ Quick Boot in QEMU",
        "",
        "```bash",
        "qemu-system-x86_64 -machine q35 -cpu qemu64,+smep,+smap,+umip,+rdrand,+pdpe1gb -smp 4 -m 4G \\",
        "  -vga std -global VGA.vgamem_mb=128 -netdev user,id=net0 -device e1000e,netdev=net0 \\",
        "  -device intel-hda -device hda-duplex -device qemu-xhci -device usb-kbd -device usb-mouse \\",
        "  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE.fd \\",
        f"  -cdrom zirvos-{tag}.iso",
        "```",
        "",
        f"**Toolchain:** `{manifest.get('rustc', 'stable')}` · **Commit:** `{manifest.get('commit', 'HEAD')}` · **Built:** `{manifest.get('built_at_utc', '')}`",
    ])

    checksum_path = Path(args.checksums) if args.checksums else None
    if checksum_path and checksum_path.exists():
        lines.extend([
            "",
            "<details>",
            "<summary>🔐 SHA-256 Checksums</summary>",
            "",
            "```text",
            checksum_path.read_text(encoding="utf-8").strip(),
            "```",
            "</details>",
        ])

    Path(args.output).write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"Wrote release notes to {args.output}")


def render_telemetry_svg(manifest: dict[str, Any], metrics: dict[str, Any]) -> str:
    raw_ver = str(manifest.get("version", "v1.0-beta"))
    is_beta = "beta" in raw_ver.lower()
    base_ver = html.escape(re.sub(r"[- ]?beta.*$", "", raw_ver, flags=re.I) or "v1.0")
    ver_svg = (
        f'<text x="16" y="52" class="val" fill="#1D4ED8">{base_ver}</text>'
        f'<rect x="86" y="32" width="54" height="22" rx="6" fill="#EA580C"/>'
        f'<text x="113" y="47" text-anchor="middle" font-family="Inter,Segoe UI,sans-serif" font-size="11.5" font-weight="800" letter-spacing="0.8" fill="#FFFFFF">BETA</text>'
        if is_beta
        else f'<text x="16" y="52" class="val" fill="#1D4ED8">{html.escape(raw_ver)}</text>'
    )
    built_date = str(manifest.get("built_at_utc", dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")))[:10]
    bins: dict[str, int] = manifest.get("binaries", {})
    b_ui = int(bins.get("ZIRVUI.ELF", 851480))
    b_kern = int(bins.get("ZIRVIUM.ELF", 534880))
    b_shell = int(bins.get("ZIRVSHELL.ELF", 162736))
    b_init = int(bins.get("INIT.ELF", 30128))
    b_boot = int(bins.get("BOOTX64.EFI", 10752))
    total = max(1, b_ui + b_kern + b_shell + b_init + b_boot)

    bar_w = 1040.0
    w_ui = max(12.0, bar_w * b_ui / total)
    w_kern = max(12.0, bar_w * b_kern / total)
    w_shell = max(12.0, bar_w * b_shell / total)
    w_init = max(10.0, bar_w * b_init / total)
    w_boot = max(8.0, bar_w - (w_ui + w_kern + w_shell + w_init))

    x_ui = 40.0
    x_kern = x_ui + w_ui
    x_shell = x_kern + w_kern
    x_init = x_shell + w_shell
    x_boot = x_init + w_init

    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1120 215" width="100%" role="img" aria-label="ZirvOS Live Build Telemetry">
  <defs>
    <linearGradient id="tBg" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#FFFFFF"/>
      <stop offset="100%" stop-color="#F8FAFC"/>
    </linearGradient>
    <linearGradient id="pulseLine" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#0F294A"/>
      <stop offset="55%" stop-color="#1D4ED8"/>
      <stop offset="100%" stop-color="#3B82F6"/>
    </linearGradient>
    <clipPath id="barClip">
      <rect x="40" y="136" width="1040" height="14" rx="7"/>
    </clipPath>
  </defs>
  <style>
    .lbl {{ font-family: "JetBrains Mono", ui-monospace, Consolas, monospace; font-size: 10.5px; font-weight: 700; letter-spacing: 1.2px; fill: #64748B; }}
    .val {{ font-family: "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; font-size: 25px; font-weight: 800; fill: #0F172A; }}
    .sub {{ font-family: "JetBrains Mono", ui-monospace, Consolas, monospace; font-size: 11px; fill: #64748B; }}
    .leg {{ font-family: "JetBrains Mono", ui-monospace, Consolas, monospace; font-size: 11px; fill: #334155; font-weight: 600; }}
    .live-dot {{ animation: livePulse 2.4s ease-in-out infinite; }}
    @keyframes livePulse {{
      0%, 100% {{ opacity: 1; }}
      50% {{ opacity: 0.4; }}
    }}
  </style>

  <rect x="2" y="2" width="1116" height="211" rx="14" fill="url(#tBg)" stroke="#CBD5E1" stroke-width="1.5"/>
  <rect x="2" y="2" width="1116" height="4" rx="2" fill="url(#pulseLine)"/>

  <!-- Header row -->
  <circle class="live-dot" cx="46" cy="28" r="4" fill="#047857"/>
  <text x="58" y="32" class="lbl">AUTOMATED BUILD TELEMETRY  ·  SYNCED {html.escape(built_date)} UTC</text>

  <!-- 4 Executive Metric Cards -->
  <g transform="translate(40, 48)">
    <rect width="246" height="68" rx="9" fill="#F8FAFC" stroke="#E2E8F0"/>
    <text x="16" y="22" class="lbl">LATEST RELEASE</text>
    {ver_svg}
  </g>
  <g transform="translate(304, 48)">
    <rect width="246" height="68" rx="9" fill="#F8FAFC" stroke="#E2E8F0"/>
    <text x="16" y="22" class="lbl">COMPLETE OS FOOTPRINT</text>
    <text x="16" y="52" class="val">{fmt_mib(total)}</text>
  </g>
  <g transform="translate(568, 48)">
    <rect width="246" height="68" rx="9" fill="#F8FAFC" stroke="#E2E8F0"/>
    <text x="16" y="22" class="lbl">PURE RUST CODEBASE</text>
    <text x="16" y="52" class="val">{metrics['loc']:,} <tspan font-size="13" fill="#64748B">LOC</tspan></text>
  </g>
  <g transform="translate(832, 48)">
    <rect width="248" height="68" rx="9" fill="#F8FAFC" stroke="#E2E8F0"/>
    <text x="16" y="22" class="lbl">SUPPLY CHAIN</text>
    <text x="16" y="52" class="val" fill="#047857">{metrics['external_crates']} <tspan font-size="13" fill="#64748B">ext crates · {metrics['crate_count']} ws</tspan></text>
  </g>

  <!-- Proportional Binary Footprint Bar -->
  <g clip-path="url(#barClip)">
    <rect x="{x_ui:.1f}" y="136" width="{w_ui:.1f}" height="14" fill="#1D4ED8"/>
    <rect x="{x_kern:.1f}" y="136" width="{w_kern:.1f}" height="14" fill="#334155"/>
    <rect x="{x_shell:.1f}" y="136" width="{w_shell:.1f}" height="14" fill="#047857"/>
    <rect x="{x_init:.1f}" y="136" width="{w_init:.1f}" height="14" fill="#0F766E"/>
    <rect x="{x_boot:.1f}" y="136" width="{w_boot:.1f}" height="14" fill="#B45309"/>
  </g>

  <!-- Legend -->
  <g transform="translate(40, 174)">
    <rect x="0" y="-9" width="10" height="10" rx="2" fill="#1D4ED8"/>
    <text x="16" y="0" class="leg">ZIRVUI.ELF {fmt_kib(b_ui)}</text>

    <rect x="216" y="-9" width="10" height="10" rx="2" fill="#334155"/>
    <text x="232" y="0" class="leg">ZIRVIUM.ELF {fmt_kib(b_kern)}</text>

    <rect x="444" y="-9" width="10" height="10" rx="2" fill="#047857"/>
    <text x="460" y="0" class="leg">ZIRVSHELL.ELF {fmt_kib(b_shell)}</text>

    <rect x="688" y="-9" width="10" height="10" rx="2" fill="#0F766E"/>
    <text x="704" y="0" class="leg">INIT.ELF {fmt_kib(b_init)}</text>

    <rect x="866" y="-9" width="10" height="10" rx="2" fill="#B45309"/>
    <text x="882" y="0" class="leg">BOOTX64.EFI {fmt_kib(b_boot)}</text>
  </g>

  <text x="40" y="198" class="sub">Auto-updated on every code push and release build via GitHub Actions · {metrics['rs_files']} Rust files · {metrics['icon_count']} vector icons</text>
</svg>
"""


def replace_marker_block(text: str, marker: str, replacement: str) -> str:
    start = f"<!-- ZIRVOS:{marker}_START -->"
    end = f"<!-- ZIRVOS:{marker}_END -->"
    pattern = re.compile(re.escape(start) + r".*?" + re.escape(end), re.DOTALL)
    new_block = f"{start}\n{replacement}\n{end}"
    if not pattern.search(text):
        raise RuntimeError(f"Marker {start} .. {end} not found in README.md")
    return pattern.sub(lambda _: new_block, text, count=1)


def cmd_sync_readme(args: argparse.Namespace) -> None:
    metrics = collect_codebase_metrics()
    docs_manifest = REPO_ROOT / "docs" / "build-manifest.json"
    docs_manifest.parent.mkdir(parents=True, exist_ok=True)

    if args.manifest and Path(args.manifest).exists():
        manifest = json.loads(Path(args.manifest).read_text(encoding="utf-8"))
        if args.tag:
            manifest["version"] = args.tag
    elif docs_manifest.exists():
        manifest = json.loads(docs_manifest.read_text(encoding="utf-8"))
        if args.tag:
            manifest["version"] = args.tag
    else:
        ver = read_cargo_version()
        manifest = {
            "version": args.tag or format_tag(ver),
            "commit": run_git("rev-parse", "--short", "HEAD") or "main",
            "profile": "release",
            "rustc": "rustc stable",
            "built_at_utc": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "binaries": {
                "BOOTX64.EFI": 10752,
                "ZIRVIUM.ELF": 534880,
                "INIT.ELF": 30128,
                "ZIRVSHELL.ELF": 162736,
                "ZIRVUI.ELF": 851480,
            },
            "total_bytes": 1589976,
        }

    manifest["codebase"] = metrics
    docs_manifest.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")

    # Regenerate animated telemetry strip SVG
    svg_path = REPO_ROOT / "docs" / "assets" / "telemetry-strip.svg"
    svg_path.parent.mkdir(parents=True, exist_ok=True)
    svg_path.write_text(render_telemetry_svg(manifest, metrics), encoding="utf-8")

    # Build live telemetry markdown block
    bins: dict[str, int] = manifest.get("binaries", {})
    total_bytes = int(manifest.get("total_bytes", sum(bins.values())))
    ver_tag = manifest.get("version", "v1.0-beta")
    built_at = str(manifest.get("built_at_utc", ""))[:10]
    commit_sha = manifest.get("commit", "main")

    telemetry_md = "\n".join([
        f'<p align="center"><img src="docs/assets/telemetry-strip.svg" alt="ZirvOS Live Build Telemetry" width="100%"/></p>',
        "",
        "| Binary | Target | Subsystem | Release Size |",
        "| :--- | :--- | :--- | ---: |",
        f"| `BOOTX64.EFI` | `x86_64-unknown-uefi` | Pure-Rust UEFI Bootloader (64 TiB 1G/2M Paging) | **{fmt_kib(bins.get('BOOTX64.EFI', 0))}** |",
        f"| `ZIRVIUM.ELF` | `x86_64-unknown-none` | Zirvium Hybrid Kernel · ZirvNet v1.0 · Drivers | **{fmt_kib(bins.get('ZIRVIUM.ELF', 0))}** |",
        f"| `INIT.ELF` | `x86_64-unknown-none` | Ring-3 Capability & IPC Bootstrap Verifier | **{fmt_kib(bins.get('INIT.ELF', 0))}** |",
        f"| `ZIRVSHELL.ELF` | `x86_64-unknown-none` | Standalone Non-POSIX Structured Pipe Shell | **{fmt_kib(bins.get('ZIRVSHELL.ELF', 0))}** |",
        f"| `ZIRVUI.ELF` | `x86_64-unknown-none` | ZirvUI Desktop · ZirvFlux · Zirv3D v2.0 · Games | **{fmt_kib(bins.get('ZIRVUI.ELF', 0))}** |",
        f"| **Total OS** | **5 Binaries (`{ver_tag}`)** | **`{metrics['rs_files']}` `.rs` files · `{metrics['loc']:,}` LOC · `{metrics['external_crates']}` external crates** | **{fmt_mib(total_bytes)}** |",
        "",
        f"> ⚡ **Latest Automated Build:** [`{ver_tag}`](https://github.com/{REPO_SLUG}/releases/tag/{ver_tag}) · Commit `{commit_sha}` · Synced `{built_at}` · [Download UEFI Disk Image & ESP Zip](https://github.com/{REPO_SLUG}/releases/latest)",
    ])

    # Build recent releases table from git tags (or latest release + recent commits)
    tags = list_semver_tags()[:6]
    rel_rows = [
        "| Release | Date | Commit | Summary | Download |",
        "| :--- | :--- | :---: | :--- | :---: |",
    ]
    if tags:
        for _, tname in tags:
            meta = run_git("log", "-1", "--pretty=%h%x1f%ad%x1f%s", "--date=short", tname)
            parts = meta.split("\x1f") if meta else []
            if len(parts) == 3:
                sha, rdate, subj = parts
            else:
                sha, rdate, subj = commit_sha, built_at, "Automated release build"
            subj_clean = subj.replace("|", "\\|")
            rel_rows.append(
                f"| [`{tname}`](https://github.com/{REPO_SLUG}/releases/tag/{tname}) | `{rdate}` | `{sha}` | {subj_clean} | [Assets](https://github.com/{REPO_SLUG}/releases/tag/{tname}) |"
            )
    else:
        rel_rows.append(
            f"| [`{ver_tag}`](https://github.com/{REPO_SLUG}/releases/latest) | `{built_at}` | `{commit_sha}` | Automated CI release pipeline enabled | [Releases](https://github.com/{REPO_SLUG}/releases) |"
        )
    releases_md = "\n".join(rel_rows)

    readme_path = REPO_ROOT / "README.md"
    if readme_path.exists():
        content = readme_path.read_text(encoding="utf-8")
        content = replace_marker_block(content, "LIVE_TELEMETRY", telemetry_md)
        content = replace_marker_block(content, "RECENT_RELEASES", releases_md)
        readme_path.write_text(content, encoding="utf-8")
        print(f"Synced README.md, telemetry-strip.svg, and docs/build-manifest.json for {ver_tag}")
    else:
        print("README.md not found; wrote docs/build-manifest.json and telemetry-strip.svg only")


def main() -> None:
    parser = argparse.ArgumentParser(description="ZirvOS Release & README automation helper")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_ver = sub.add_parser("next-version")
    p_ver.add_argument("--bump", choices=["auto", "patch", "minor", "major", "none"], default="auto")
    p_ver.add_argument("--force", action="store_true")
    p_ver.add_argument("--github-output", default="")
    p_ver.set_defaults(func=cmd_next_version)

    p_notes = sub.add_parser("release-notes")
    p_notes.add_argument("--tag", required=True)
    p_notes.add_argument("--prev-tag", default="")
    p_notes.add_argument("--manifest", required=True)
    p_notes.add_argument("--checksums", default="")
    p_notes.add_argument("--output", required=True)
    p_notes.set_defaults(func=cmd_release_notes)

    p_sync = sub.add_parser("sync-readme")
    p_sync.add_argument("--manifest", default="")
    p_sync.add_argument("--tag", default="")
    p_sync.set_defaults(func=cmd_sync_readme)

    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
