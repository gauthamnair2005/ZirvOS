#!/usr/bin/env python3
"""
ZirvOS GitHub Pages Static Site & Searchable Documentation Builder.
Zero external dependencies (Python 3 standard library only).

Reads canonical Markdown documentation (docs/user-guide.md, docs/developer-guide.md,
docs/security-architecture.md, SECURITY.md) and compiles them into searchable HTML +
TOC inside _site/data/docs.json alongside site/, docs/screenshots/, docs/assets/,
and docs/build-manifest.json.
"""

from __future__ import annotations

import html
import json
import re
import shutil
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
SITE_SRC = REPO_ROOT / "site"
OUT_DIR = REPO_ROOT / "_site"

DOC_SPECS = [
    ("getting-started", "Getting Started & Troubleshooting", REPO_ROOT / "docs" / "getting-started.md"),
    ("user-guide", "User Guide", REPO_ROOT / "docs" / "user-guide.md"),
    ("zirvsdk-guide", "ZirvSDK & Crystal Glass UI Architecture", REPO_ROOT / "docs" / "zirvsdk-guide.md"),
    ("zirvfs-guide", "ZirvFS v2.0 & Disk Admin Manual", REPO_ROOT / "docs" / "zirvfs-guide.md"),
    ("zirvnet-guide", "ZirvNet v1.0 Networking Manual", REPO_ROOT / "docs" / "zirvnet-guide.md"),
    ("zirvshell-reference", "ZirvShell Command Reference", REPO_ROOT / "docs" / "zirvshell-reference.md"),
    ("architecture-reference", "Architecture & Syscall ABI Reference", REPO_ROOT / "docs" / "architecture-reference.md"),
    ("developer-guide", "Developer & Kernel Manual", REPO_ROOT / "docs" / "developer-guide.md"),
    ("security-architecture", "Security Architecture & Threat Model", REPO_ROOT / "docs" / "security-architecture.md"),
    ("security-policy", "Security Policy (SECURITY.md)", REPO_ROOT / "SECURITY.md"),
]


def slugify(text: str) -> str:
    clean = re.sub(r"<[^>]+>", "", text)
    clean = re.sub(r"[^\w\s-]", "", clean, flags=re.UNICODE).strip().lower()
    return re.sub(r"[-\s]+", "-", clean) or "section"


def render_inline(text: str) -> str:
    # Protect inline code spans first
    code_slots: list[str] = []

    def stash_code(m: re.Match[str]) -> str:
        idx = len(code_slots)
        code_slots.append(f"<code>{html.escape(m.group(1))}</code>")
        return f"\x00CODE{idx}\x00"

    text = re.sub(r"`([^`]+)`", stash_code, text)
    # Normalize pre-escaped &amp; so we don't double escape
    text = text.replace("&amp;", "&")
    text = html.escape(text)

    # Links [label](url)
    def repl_link(m: re.Match[str]) -> str:
        label, url = m.group(1), m.group(2)
        if url.startswith("http://") or url.startswith("https://"):
            return f'<a href="{url}" target="_blank" rel="noopener">{label}</a>'
        base, frag = (url.split("#", 1) + [""])[:2]
        frag_sfx = f"#{frag}" if frag else ""
        for slug, fname in (
            ("getting-started", "getting-started.md"),
            ("user-guide", "user-guide.md"),
            ("zirvsdk-guide", "zirvsdk-guide.md"),
            ("zirvfs-guide", "zirvfs-guide.md"),
            ("zirvnet-guide", "zirvnet-guide.md"),
            ("zirvshell-reference", "zirvshell-reference.md"),
            ("architecture-reference", "architecture-reference.md"),
            ("developer-guide", "developer-guide.md"),
            ("security-architecture", "security-architecture.md"),
            ("security-policy", "SECURITY.md"),
        ):
            if base.endswith(fname):
                return f'<a href="docs.html?doc={slug}{frag_sfx}">{label}</a>'
        return f'<a href="{url}">{label}</a>'

    text = re.sub(r"\[([^\]]+)\]\(([^)]+)\)", repl_link, text)
    text = re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", text)
    text = re.sub(r"\*([^*]+)\*", r"<em>\1</em>", text)

    # GitHub emoji shortcodes used in SECURITY.md
    text = text.replace(":white_check_mark:", "✅").replace(":x:", "❌")

    for idx, snippet in enumerate(code_slots):
        text = text.replace(f"\x00CODE{idx}\x00", snippet)
    return text


def render_markdown(md_text: str, doc_id: str, doc_title: str) -> tuple[str, list[dict[str, Any]], list[dict[str, str]]]:
    lines = md_text.replace("\r\n", "\n").split("\n")
    out: list[str] = []
    toc: list[dict[str, Any]] = []
    search_entries: list[dict[str, str]] = []

    current_anchor = ""
    current_heading = doc_title
    current_buf: list[str] = []

    def flush_search_section() -> None:
        nonlocal current_buf
        snippet = re.sub(r"\s+", " ", " ".join(current_buf)).strip()
        if snippet:
            search_entries.append({
                "doc": doc_id,
                "docTitle": doc_title,
                "anchor": current_anchor,
                "title": current_heading,
                "snippet": snippet[:220],
            })
        current_buf = []

    i = 0
    n = len(lines)
    while i < n:
        line = lines[i]
        stripped = line.strip()

        if not stripped:
            i += 1
            continue

        # Fenced code block
        if stripped.startswith("```"):
            lang = stripped[3:].strip()
            code_lines: list[str] = []
            i += 1
            while i < n and not lines[i].strip().startswith("```"):
                code_lines.append(lines[i])
                i += 1
            i += 1  # consume closing fence
            cls = f' class="language-{html.escape(lang)}"' if lang else ""
            out.append(f"<pre><code{cls}>{html.escape(chr(10).join(code_lines))}</code></pre>")
            continue

        # Horizontal rule
        if re.match(r"^-{3,}$|^\*{3,}$", stripped):
            out.append("<hr/>")
            i += 1
            continue

        # Heading
        hm = re.match(r"^(#{1,4})\s+(.*)$", stripped)
        if hm:
            flush_search_section()
            level = len(hm.group(1))
            raw_title = hm.group(2).strip()
            plain_title = re.sub(r"`|\*|\[|\]|\([^)]+\)", "", raw_title).replace("&amp;", "&")
            anchor = slugify(plain_title)
            current_anchor = anchor
            current_heading = plain_title
            if level in (2, 3):
                toc.append({"level": level, "id": anchor, "text": plain_title})
            out.append(f'<h{level} id="{anchor}">{render_inline(raw_title)}</h{level}>')
            i += 1
            continue

        # Blockquote
        if stripped.startswith(">"):
            bq: list[str] = []
            while i < n and lines[i].strip().startswith(">"):
                bq.append(lines[i].strip().lstrip(">").strip())
                i += 1
            current_buf.extend(bq)
            out.append(f"<blockquote><p>{'<br/>'.join(render_inline(x) for x in bq if x)}</p></blockquote>")
            continue

        # Pipe Table
        if "|" in stripped and i + 1 < n and re.match(r"^\|?[\s:|-]+\|?$", lines[i + 1].strip()) and "-" in lines[i + 1]:
            def split_row(r: str) -> list[str]:
                r = r.strip().strip("|")
                return [c.strip() for c in re.split(r"(?<!\\)\|", r)]

            headers = split_row(lines[i])
            i += 2  # skip header + separator
            rows: list[list[str]] = []
            while i < n and lines[i].strip().startswith("|"):
                rows.append(split_row(lines[i]))
                i += 1
            def unesc(s: str) -> str:
                return s.replace("\\|", "|")

            th_html = "".join(f"<th>{render_inline(unesc(h))}</th>" for h in headers)
            body_html = "".join(
                "<tr>" + "".join(f"<td>{render_inline(unesc(c))}</td>" for c in r) + "</tr>"
                for r in rows
            )
            current_buf.extend(headers)
            for r in rows[:8]:
                current_buf.extend(r)
            out.append(f"<table><thead><tr>{th_html}</tr></thead><tbody>{body_html}</tbody></table>")
            continue

        # Unordered or ordered list
        if re.match(r"^([-*]|\d+\.)\s+", stripped):
            is_ol = bool(re.match(r"^\d+\.\s+", stripped))
            tag = "ol" if is_ol else "ul"
            items: list[str] = []
            while i < n:
                cur = lines[i].strip()
                m_item = re.match(r"^(\d+\.|[-*])\s+(.*)$", cur)
                if m_item:
                    items.append(m_item.group(2))
                    i += 1
                elif cur and not cur.startswith("```") and (lines[i].startswith("  ") or lines[i].startswith("\t")) and items:
                    items[-1] += " " + cur
                    i += 1
                else:
                    break
            current_buf.extend(items)
            li_html = "".join(f"<li>{render_inline(it)}</li>" for it in items)
            out.append(f"<{tag}>{li_html}</{tag}>")
            continue

        # Paragraph
        para: list[str] = []
        while i < n:
            cur = lines[i].strip()
            if (
                not cur
                or cur.startswith(("#", "```", ">", "---"))
                or re.match(r"^([-*]|\d+\.)\s+", cur)
                or ("|" in cur and i + 1 < n and re.match(r"^\|?[\s:|-]+\|?$", lines[i + 1].strip()))
            ):
                break
            para.append(cur)
            i += 1
        joined = " ".join(para)
        current_buf.append(joined)
        out.append(f"<p>{render_inline(joined)}</p>")

    flush_search_section()
    return "\n".join(out), toc, search_entries


def build_site() -> None:
    if OUT_DIR.exists():
        shutil.rmtree(OUT_DIR)
    OUT_DIR.mkdir(parents=True)

    # Copy static site sources
    for item in SITE_SRC.iterdir():
        dst = OUT_DIR / item.name
        if item.is_dir():
            shutil.copytree(item, dst)
        else:
            shutil.copy2(item, dst)

    # Copy visual assets (no screenshots)
    assets_dir = REPO_ROOT / "docs" / "assets"
    if assets_dir.exists():
        shutil.copytree(assets_dir, OUT_DIR / "assets", dirs_exist_ok=True)

    # Mirror Git-backed OTA Update & App Store Registry (`updates/`) to GitHub Pages
    updates_src = REPO_ROOT / "updates"
    if updates_src.exists():
        shutil.copytree(updates_src, OUT_DIR / "updates", dirs_exist_ok=True)

    # Compile docs bundle + search index
    data_dir = OUT_DIR / "data"
    data_dir.mkdir(parents=True, exist_ok=True)

    docs_map: dict[str, Any] = {}
    search_index: list[dict[str, str]] = []
    for doc_id, title, path in DOC_SPECS:
        if not path.exists():
            continue
        md_text = path.read_text(encoding="utf-8")
        # Tokenize OS release version references so site/version.js governs docs globally
        md_text = re.sub(r"zirvos-v1\.\d+(?:\.\d+)?(?:-beta)?\.iso", "{{ISO}}", md_text)
        md_text = re.sub(r"zirvos-v1\.\d+(?:\.\d+)?(?:-beta)?-uefi\.img", "{{IMG}}", md_text)
        md_text = re.sub(r"v1\.\d+ Beta", "{{FULL}}", md_text)
        md_text = re.sub(r"v1\.\d+-beta", "{{TAG}}", md_text)
        rendered_html, toc, entries = render_markdown(md_text, doc_id, title)
        docs_map[doc_id] = {
            "id": doc_id,
            "title": title,
            "html": rendered_html,
            "toc": toc,
        }
        search_index.extend(entries)

    bundle_json = json.dumps({"docs": docs_map, "search": search_index}, ensure_ascii=False)
    (data_dir / "docs.json").write_text(bundle_json, encoding="utf-8")
    (data_dir / "docs-bundle.js").write_text(f"window.ZIRVOS_DOCS = {bundle_json};\n", encoding="utf-8")

    # Also sync compiled bundle directly into site/data/ for direct site/ hosting & offline viewing
    site_data_dir = SITE_SRC / "data"
    site_data_dir.mkdir(parents=True, exist_ok=True)
    (site_data_dir / "docs.json").write_text(bundle_json, encoding="utf-8")
    (site_data_dir / "docs-bundle.js").write_text(f"window.ZIRVOS_DOCS = {bundle_json};\n", encoding="utf-8")

    # Copy build-manifest.json for live telemetry fallback
    manifest_src = REPO_ROOT / "docs" / "build-manifest.json"
    if manifest_src.exists():
        shutil.copy2(manifest_src, data_dir / "manifest.json")
        shutil.copy2(manifest_src, site_data_dir / "manifest.json")

    # Prevent GitHub Pages Jekyll processing
    (OUT_DIR / ".nojekyll").write_text("", encoding="utf-8")

    print(f"Built ZirvOS GitHub Pages site at {OUT_DIR} ({len(docs_map)} docs, {len(search_index)} indexed sections)")


if __name__ == "__main__":
    build_site()
