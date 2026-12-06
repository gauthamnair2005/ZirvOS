/* ZirvOS Minimalist Website Runtime — Pure Vanilla JS (Zero Dependencies, Zero SVG) */
(() => {
  const REPO = "gauthamnair2005/ZirvOS";
  const FALLBACK_MANIFEST = {
    version: "v0.7.0",
    commit: "main",
    total_bytes: 2150000,
    binaries: {
      "ZIRVUI.ELF": 1190280,
      "ZIRVIUM.ELF": 698720,
      "ZIRVSHELL.ELF": 233840,
      "INIT.ELF": 30128,
      "BOOTX64.EFI": 11776,
    },
    codebase: { crate_count: 9, rs_files: 112, loc: 53000, external_crates: 0 },
  };

  /* ---------------- Theme Toggle ---------------- */
  const root = document.documentElement;
  root.setAttribute("data-theme", localStorage.getItem("zirvos-theme-v3") || "light");

  const themeBtn = document.getElementById("theme-toggle");
  const syncThemeBtn = () => {
    if (themeBtn) themeBtn.textContent = root.getAttribute("data-theme") === "dark" ? "Light" : "Dark";
  };
  syncThemeBtn();
  themeBtn?.addEventListener("click", () => {
    const next = root.getAttribute("data-theme") === "dark" ? "light" : "dark";
    root.setAttribute("data-theme", next);
    localStorage.setItem("zirvos-theme-v3", next);
    syncThemeBtn();
  });

  /* ---------------- Copy Buttons ---------------- */
  document.querySelectorAll("[data-copy-target]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const target = document.getElementById(btn.dataset.copyTarget);
      if (!target) return;
      navigator.clipboard?.writeText(target.textContent || "");
      const prev = btn.textContent;
      btn.textContent = "Copied";
      setTimeout(() => (btn.textContent = prev), 1400);
    });
  });

  const page = document.body.dataset.page;
  if (page === "home") {
    initArchitecture();
    initShell();
    initQemuBuilder();
    loadTelemetryAndReleases();
  } else if (page === "docs") {
    initDocs();
  }

  /* ==================== ARCHITECTURE INSPECTOR ==================== */
  function initArchitecture() {
    const info = {
      zirvui: {
        title: "ZirvUI Workstation",
        badges: ["crates/zirv-ui", "Ring-3", "12 Apps · 8 Games"],
        body: "Crystal Glass desktop environment with live 8-way window resizing, titlebar maximize/restore, 9 procedural & scenic nature wallpapers, 12 everyday apps, and an 8-title Game Library.",
        link: "docs.html?doc=user-guide",
      },
      zirvsdk: {
        title: "ZirvSDK Centralized UI Framework",
        badges: ["crates/zirv-sdk", "#![no_std]", "/etc/ui/theme.conf"],
        body: "Declarative single-source Ui::hit_test + Ui::render application SDK. Developers describe content and semantic intent while ZirvOS centrally governs layout tokens, glass effects, and hot-reloadable themes.",
        link: "docs.html?doc=zirvsdk-guide",
      },
      zirvflux: {
        title: "ZirvFlux Crystal Glass Compositor",
        badges: ["crates/zirv-flux", "9 Wallpapers", "60 FPS Eased"],
        body: "Ring-3 VMO-backed ARGB32 compositor with 2-pass blurred frosted glass, 4 native-HD scenic landscape renderers (Pine Forest, River Valley, Lush Meadow, Alpine Lake), dynamic resize cursors, and pure-black boot splash.",
        link: "docs.html?doc=zirvsdk-guide",
      },
      zirv3d: {
        title: "Zirv3D v2.0 Engine",
        badges: ["crates/zirv-3d", "#![no_std]", "SSE2 + PAT-WC"],
        body: "Inline-ASM SSE2 math and 4-pixel SIMD Z-buffered rasterizer, Cook-Torrance PBR, 16×16 Hi-Z occlusion pyramid, mipmapped procedural atlas, Auto-DRS, HDR Bloom, and ACES tone mapping.",
        link: "docs.html?doc=developer-guide",
      },
      zirvshell: {
        title: "ZirvShell & Ring-3 Init",
        badges: ["crates/zirv-shell", "crates/zirvos-init", "257.8 KiB"],
        body: "Non-POSIX structured command & native kernel Pipe shell — includes mkfs.zirvfs, mkfs.fat32, GPT part/fdisk, lsblk, blkid, df, mount, fsck, and network diagnostics.",
        link: "docs.html?doc=zirvshell-reference",
      },
      kernel: {
        title: "Zirvium Kernel — Memory & SMP",
        badges: ["crates/zirvos-kernel", "Ring-0", "655.1 KiB"],
        body: "64 TiB 4-level x86_64 Higher-Half Direct Map (1 GiB / 2 MiB huge pages), 63 TiB kernel heap arena, ACPI MADT + pure-Rust INIT-SIPI-SIPI SMP, 250 Hz LAPIC scheduler, and TSS IST1/IST2 stacks.",
        link: "docs.html?doc=architecture-reference",
      },
      caps: {
        title: "CSpace Capabilities & Syscalls",
        badges: ["crates/zirvos-abi", "46 Syscalls", "11 Rights"],
        body: "Unforgeable 32-bit generational Handle capabilities across Task, Thread, Channel, Vmo, Port, Timer, Pipe, Irq, and Mmio objects with rights attenuation and USER_ADDR_MAX validation.",
        link: "docs.html?doc=architecture-reference",
      },
      zirvfs: {
        title: "ZirvFS v1.0 Filesystem",
        badges: ["zirvos-kernel/src/zirvfs", "CRC32C + SHA-256", "CoW + VCS"],
        body: "Copy-on-Write filesystem with 4-way mirrored atomic Uberblocks, per-file immutable versions, O(1) commits/branches/rollbacks, Mirror2 & 3+1 XOR self-healing, SSD wear leveling + TRIM, HDD C-LOOK seek sorting, and GPT/FAT32/ZirvFS formatters.",
        link: "docs.html?doc=zirvfs-guide",
      },
      zirvnet: {
        title: "ZirvNet v1.0 TCP/IP Stack",
        badges: ["zirvos-kernel/src/zirvnet", "RFC 791/792/793/1035/2131"],
        body: "Hardware-agnostic NetDriver stack implementing Ethernet II, ARP, IPv4 + CIDR LPM routing + lo0 loopback, ICMP ping/traceroute, DHCPv4, cached DNS, and live TCP + HTTP/1.1 GET.",
        link: "docs.html?doc=zirvnet-guide",
      },
      drivers: {
        title: "Hybrid PCIe & Platform Drivers",
        badges: ["VirtIO-GPU", "E1000e · VirtIO-Net", "HDA · AHCI"],
        body: "PCI/PCIe enumerator, VirtIO-GPU 1.0 + Bochs VBE + UEFI GOP with PAT-WC VRAM, Intel HDA 48 kHz DMA audio, AHCI 1.x SATA + RAM volumes, VirtIO Tablet, PS/2, UART, RTC, and ACPI Power.",
        link: "docs.html?doc=developer-guide",
      },
      boot: {
        title: "Pure-Rust UEFI Bootloader",
        badges: ["crates/zirvos-boot", "x86_64-unknown-uefi", "10.5 KiB"],
        body: "Zero-dependency PE32+ UEFI loader configuring 1 GiB/2 MiB 64 TiB HHDM page tables, discovering GOP & ACPI RSDP, loading all ELFs from ESP, exiting Boot Services, and jumping to higher-half _start.",
        link: "docs.html?doc=architecture-reference",
      },
    };

    const tEl = document.getElementById("insp-title");
    const bEl = document.getElementById("insp-badges");
    const pEl = document.getElementById("insp-body");
    const lEl = document.getElementById("insp-link");
    if (!tEl || !bEl || !pEl || !lEl) return;

    document.querySelectorAll("[data-mod]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const d = info[btn.dataset.mod];
        if (!d) return;
        document.querySelectorAll("[data-mod]").forEach((b) => b.classList.toggle("active", b === btn));
        tEl.textContent = d.title;
        bEl.textContent = "";
        d.badges.forEach((txt) => {
          const s = document.createElement("span");
          s.className = "tag";
          s.textContent = txt;
          s.style.marginRight = "6px";
          bEl.appendChild(s);
        });
        pEl.textContent = d.body;
        lEl.href = d.link;
      });
    });
  }

  /* ==================== ZIRVSHELL SIMULATOR ==================== */
  function initShell() {
    const out = document.getElementById("term-output");
    const form = document.getElementById("term-form");
    const input = document.getElementById("term-input");
    if (!out || !form || !input) return;

    const responses = {
      help: [
        "ZirvShell v0.6 — Non-POSIX Structured Pipe Shell",
        "Disk & FS : lsblk | blkid | df | fsck | fs info | fs wear | fs io",
        "Network   : net info | ping <host> | dns <host> | http <host>",
        "System    : sys info | dev list | clear",
        "Pipes     : <cmd> | filter <pat> | reject <pat> | count | head [n]",
      ].join("\n"),
      lsblk: [
        "IDX NAME         SIZE MEDIA       RO  FSTYPE         MOUNTPOINT   LABEL",
        "0   ramblk0     16MiB RAM-Disk    rw  ZirvFS v1.0    -            ZirvFS-Root",
        "1   sata0      504MiB HDD-7200rpm ro  UEFI-ESP       [BOOT-ESP]   ZIRVOS-BOOT",
        "2   sata1       32MiB HDD-7200rpm rw  ZirvFS v1.0    zirvfs://    satavault",
      ].join("\n"),
      blkid: [
        '/dev/ramblk0 (idx=0): TYPE="ZirvFS v1.0" UBERBLOCKS=4/4 TXG=7',
        '/dev/sata0   (idx=1): TYPE="UEFI-ESP" LABEL="ZIRVOS-BOOT" [PROTECTED-BOOT-ESP]',
        '/dev/sata1   (idx=2): TYPE="ZirvFS v1.0" LABEL="satavault" UBERBLOCKS=4/4 TXG=18',
      ].join("\n"),
      df: "sata1  zirvfs  32768Ki total  48Ki used  32720Ki avail  0%  zirvfs://",
      fsck: "[fsck.zirvfs] sata1 ('satavault') · 4/4 Uberblocks · CLEAN (Corruptions=1, Self-Healed=1, Unrecoverable=0)",
      "fs info": [
        "Volume : satavault on sata1 (32768 KiB, 4 KiB CoW blocks)",
        "Policy : Parity (3+1 XOR) | HDD-Optimized (C-LOOK) | TRIM=ON",
        "VCS    : Branch 'main' | Commit #2 | TXG 18 | Merkle b81b721bc8f02aa2",
      ].join("\n"),
      "fs wear": "Health=100% | 512 x 64KiB erase groups | min=0 max=1 spread=1 | WAF=2.40x | TRIM Reclaimed=3",
      "fs io": "Profile=HDD-Optimized | C-LOOK Seek Saved=32% | Cache Hit=97% | Read-Ahead=adaptive",
      "sys info": "ZirvOS 0.4 | Zirvium x86_64 (64 TiB HHDM · 4 SMP cores · 250 Hz · 0 ext crates · 1.82 MiB)",
      "net info": "ZirvNet 1.0 | e1000-net UP 1000 Mbps | IPv4 10.0.2.15/24 [DHCP] | GW 10.0.2.2 | DNS 1.1.1.1",
      "dev list": [
        "00:00.0  8086:29C0  Bridge:Host        pci-bus",
        "00:01.0  1234:1111  Display:VGA        bochs-vbe-drm",
        "00:02.0  8086:10D3  Network:Ethernet   e1000-net",
        "00:03.0  8086:2668  Audio:HDA          hda-audio",
        "00:04.0  1AF4:1052  Input:VirtIO       virtio-tablet",
        "00:1F.2  8086:2922  Storage:AHCI-SATA  ahci-sata",
      ].join("\n"),
    };

    const runStage = (cmd, pipeIn) => {
      const trimmed = cmd.trim();
      const parts = trimmed.split(/\s+/);
      const head = (parts[0] || "").toLowerCase();
      if (head === "clear") return "__CLEAR__";
      if (head === "filter") {
        const pat = (parts[1] || "").toLowerCase();
        return pipeIn.split("\n").filter((l) => l.toLowerCase().includes(pat)).join("\n");
      }
      if (head === "reject") {
        const pat = (parts[1] || "").toLowerCase();
        return pipeIn.split("\n").filter((l) => !l.toLowerCase().includes(pat)).join("\n");
      }
      if (head === "count") {
        const lines = pipeIn ? pipeIn.split("\n").filter(Boolean).length : 0;
        return `lines=${lines}  bytes=${pipeIn.length}`;
      }
      if (head === "head") return pipeIn.split("\n").slice(0, parseInt(parts[1] || "5", 10)).join("\n");
      if (head === "ping") return `PING ${parts[1] || "1.1.1.1"}: 64 bytes ttl=64 time=1.42 ms (0% loss)`;
      if (head === "dns") return `DNS A ${parts[1] || "example.com"} -> 172.66.147.243 (cached)`;
      if (head === "http") return `GET ${parts[2] || "/"} http://${parts[1] || "example.com"} -> HTTP/1.1 200 OK (4.00 ms)`;
      return responses[trimmed.toLowerCase()] || `Unknown command '${trimmed}'. Type 'help'.`;
    };

    const append = (prefix, text, cls) => {
      const div = document.createElement("div");
      if (prefix) {
        const p = document.createElement("span");
        p.className = "t-prompt";
        p.textContent = prefix;
        div.appendChild(p);
      }
      const m = document.createElement("span");
      m.className = cls || "t-dim";
      m.textContent = text;
      div.appendChild(m);
      out.appendChild(div);
      out.scrollTop = out.scrollHeight;
    };

    const exec = (raw) => {
      const line = raw.trim();
      if (!line) return;
      append("zirv> ", line, "t-cmd");
      let acc = "";
      for (const st of line.split("|").map((s) => s.trim()).filter(Boolean)) {
        acc = runStage(st, acc);
        if (acc === "__CLEAR__") {
          out.textContent = "";
          return;
        }
      }
      append("", acc + "\n", "t-dim");
    };

    exec("lsblk");
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      exec(input.value);
      input.value = "";
    });
    document.querySelectorAll("[data-cmd]").forEach((btn) => {
      btn.addEventListener("click", () => exec(btn.dataset.cmd));
    });
  }

  /* ==================== QEMU COMMAND ==================== */
  function initQemuBuilder() {
    const outEl = document.getElementById("qemu-cmd-out");
    const copyBtn = document.getElementById("copy-qemu-btn");
    if (!outEl) return;

    const cmds = {
      "win-ps1": ".\\scripts\\build.ps1 -Release -RunQemu -Ram 4G -Smp 4 -VramMb 128",
      "linux-kvm": [
        "qemu-system-x86_64 -machine q35 -enable-kvm -cpu host -smp 4 -m 4G \\",
        "  -vga std -global VGA.vgamem_mb=128 -netdev user,id=net0 -device e1000e,netdev=net0 \\",
        "  -device intel-hda -device hda-duplex -device virtio-tablet-pci \\",
        "  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE.fd \\",
        "  -drive format=raw,file=zirvos-uefi.img",
      ].join("\n"),
      "linux-tcg": [
        "qemu-system-x86_64 -machine q35 -accel tcg,thread=multi -cpu qemu64,+smep,+pdpe1gb -smp 4 -m 4G \\",
        "  -vga std -global VGA.vgamem_mb=128 -netdev user,id=net0 -device e1000e,netdev=net0 \\",
        "  -device intel-hda -device hda-duplex -device virtio-tablet-pci \\",
        "  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE.fd \\",
        "  -drive format=raw,file=zirvos-uefi.img",
      ].join("\n"),
    };

    outEl.textContent = cmds["win-ps1"];
    document.querySelectorAll("[data-host]").forEach((btn) => {
      btn.addEventListener("click", () => {
        document.querySelectorAll("[data-host]").forEach((b) => b.classList.toggle("active", b === btn));
        outEl.textContent = cmds[btn.dataset.host] || cmds["win-ps1"];
      });
    });
    copyBtn?.addEventListener("click", () => {
      navigator.clipboard?.writeText(outEl.textContent || "");
      copyBtn.textContent = "Copied";
      setTimeout(() => (copyBtn.textContent = "Copy"), 1400);
    });
  }

  /* ==================== LIVE TELEMETRY & RELEASES ==================== */
  async function loadTelemetryAndReleases() {
    let manifest = FALLBACK_MANIFEST;
    try {
      const r = await fetch("data/manifest.json");
      if (r.ok) manifest = await r.json();
    } catch {}
    renderManifest(manifest);

    try {
      const res = await fetch(`https://api.github.com/repos/${REPO}/releases?per_page=3`, {
        headers: { Accept: "application/vnd.github+json" },
      });
      if (!res.ok) return;
      const releases = await res.json();
      if (!Array.isArray(releases) || !releases.length) return;

      const latest = releases[0];
      const pill = document.getElementById("hero-release-pill");
      if (pill) pill.textContent = `${latest.tag_name} · x86_64 UEFI · 0 external crates`;

      const safeHttps = (u) => (typeof u === "string" && u.startsWith("https://github.com/")) ? u : `https://github.com/${REPO}/releases`;
      const imgAsset = (latest.assets || []).find((a) => a.name.endsWith("-uefi.img.gz")) || (latest.assets || [])[0];
      const dlBtn = document.getElementById("hero-download-btn");
      if (dlBtn && imgAsset) {
        dlBtn.href = safeHttps(imgAsset.browser_download_url);
        dlBtn.textContent = `Download ${latest.tag_name} (${(imgAsset.size / 1024).toFixed(0)} KB)`;
      }

      const listEl = document.getElementById("releases-list");
      if (listEl) {
        listEl.textContent = "";
        releases.forEach((rel, idx) => {
          const row = document.createElement("div");
          row.className = "rel-row";
          const left = document.createElement("div");
          const a = document.createElement("a");
          a.href = safeHttps(rel.html_url);
          a.target = "_blank";
          a.rel = "noopener";
          a.style.fontWeight = "600";
          a.textContent = String(rel.tag_name || "");
          left.appendChild(a);
          if (idx === 0) {
            const tag = document.createElement("span");
            tag.className = "tag";
            tag.style.marginLeft = "6px";
            tag.textContent = "Latest";
            left.appendChild(tag);
          }
          const dt = document.createElement("div");
          dt.style.fontSize = "0.75rem";
          dt.style.color = "var(--dim)";
          dt.textContent = (rel.published_at || "").slice(0, 10);
          left.appendChild(dt);

          const assets = document.createElement("div");
          assets.className = "rel-assets";
          (rel.assets || []).slice(0, 3).forEach((as) => {
            const p = document.createElement("a");
            p.className = "pill-link";
            p.href = safeHttps(as.browser_download_url);
            p.textContent = as.name.replace(`zirvos-${rel.tag_name}-`, "");
            assets.appendChild(p);
          });

          row.appendChild(left);
          row.appendChild(assets);
          listEl.appendChild(row);
        });
      }
    } catch {}
  }

  function renderManifest(m) {
    const total = m.total_bytes || FALLBACK_MANIFEST.total_bytes;
    const mib = (total / 1048576).toFixed(2);
    const setText = (id, v) => { const el = document.getElementById(id); if (el) el.textContent = v; };
    setText("stat-footprint", `${mib} MiB`);
    setText("fp-total-badge", `${mib} MiB · ${m.version || "v0.6.0"}`);
    if (m.codebase) {
      setText("stat-loc", Number(m.codebase.loc).toLocaleString());
      setText("stat-files", `Pure Rust LOC · ${m.codebase.rs_files} files`);
    }

    const bins = m.binaries || FALLBACK_MANIFEST.binaries;
    const items = [
      { name: "ZIRVUI.ELF", bytes: bins["ZIRVUI.ELF"] || 0, color: "#1d4ed8" },
      { name: "ZIRVIUM.ELF", bytes: bins["ZIRVIUM.ELF"] || 0, color: "#334155" },
      { name: "ZIRVSHELL.ELF", bytes: bins["ZIRVSHELL.ELF"] || 0, color: "#047857" },
      { name: "INIT.ELF", bytes: bins["INIT.ELF"] || 0, color: "#0f766e" },
      { name: "BOOTX64.EFI", bytes: bins["BOOTX64.EFI"] || 0, color: "#b45309" },
    ];
    const bar = document.getElementById("footprint-bar");
    const leg = document.getElementById("footprint-legend");
    if (bar && leg) {
      bar.textContent = "";
      leg.textContent = "";
      items.forEach((it) => {
        const seg = document.createElement("div");
        seg.className = "fp-seg";
        seg.style.width = `${Math.max(1.2, (it.bytes / total) * 100).toFixed(2)}%`;
        seg.style.background = it.color;
        bar.appendChild(seg);

        const sp = document.createElement("span");
        const sw = document.createElement("i");
        sw.className = "fp-sw";
        sw.style.background = it.color;
        sp.appendChild(sw);
        sp.appendChild(document.createTextNode(`${it.name} ${(it.bytes / 1024).toFixed(1)} KiB`));
        leg.appendChild(sp);
      });
    }
  }

  /* ==================== DOCUMENTATION PORTAL ==================== */
  async function initDocs() {
    const contentEl = document.getElementById("doc-content");
    const tocEl = document.getElementById("doc-toc");
    const pagerEl = document.getElementById("doc-pager");
    const searchEl = document.getElementById("doc-search");
    const resultsEl = document.getElementById("doc-search-results");
    if (!contentEl || !tocEl) return;

    const DOC_ORDER = [
      "getting-started",
      "user-guide",
      "zirvfs-guide",
      "zirvnet-guide",
      "zirvshell-reference",
      "architecture-reference",
      "developer-guide",
      "security-architecture",
      "security-policy",
    ];

    let bundle = window.ZIRVOS_DOCS || null;
    if (!bundle) {
      try {
        const res = await fetch("data/docs.json");
        if (res.ok) bundle = await res.json();
      } catch {}
    }
    if (!bundle || !bundle.docs) return;

    const selectDoc = (docId, anchor = "") => {
      const doc = bundle.docs[docId] || bundle.docs["getting-started"] || bundle.docs["user-guide"];
      if (!doc) return;
      document.querySelectorAll("[data-doc-id]").forEach((b) => b.classList.toggle("active", b.dataset.docId === doc.id));
      contentEl.innerHTML = doc.html;

      contentEl.querySelectorAll("pre").forEach((pre) => {
        const btn = document.createElement("button");
        btn.className = "copy-btn";
        btn.type = "button";
        btn.textContent = "Copy";
        btn.addEventListener("click", () => {
          navigator.clipboard?.writeText(pre.querySelector("code")?.textContent || pre.textContent);
          btn.textContent = "Copied";
          setTimeout(() => (btn.textContent = "Copy"), 1300);
        });
        pre.appendChild(btn);
      });

      tocEl.textContent = "";
      (doc.toc || []).forEach((h) => {
        const li = document.createElement("li");
        li.className = `toc-h${h.level}`;
        const a = document.createElement("a");
        a.href = `#${h.id}`;
        a.textContent = h.text;
        li.appendChild(a);
        tocEl.appendChild(li);
      });

      if (pagerEl) {
        pagerEl.textContent = "";
        const avail = DOC_ORDER.filter((id) => bundle.docs[id]);
        const idx = avail.indexOf(doc.id);
        const mkBtn = (label, targetId, alignRight) => {
          const b = document.createElement("button");
          b.type = "button";
          b.className = "pager-btn";
          if (alignRight) b.style.marginLeft = "auto";
          const sm = document.createElement("small");
          sm.textContent = label;
          b.appendChild(sm);
          b.appendChild(document.createTextNode(bundle.docs[targetId].title));
          b.addEventListener("click", () => selectDoc(targetId));
          return b;
        };
        if (idx > 0) pagerEl.appendChild(mkBtn("← Previous", avail[idx - 1], false));
        if (idx >= 0 && idx + 1 < avail.length) pagerEl.appendChild(mkBtn("Next →", avail[idx + 1], true));
      }

      try {
        const url = new URL(window.location.href);
        url.searchParams.set("doc", doc.id);
        url.hash = anchor ? `#${anchor}` : "";
        window.history.replaceState({}, "", url);
      } catch {}

      if (anchor) document.getElementById(anchor)?.scrollIntoView({ behavior: "smooth" });
      else window.scrollTo({ top: 0, behavior: "smooth" });
    };

    document.querySelectorAll("[data-doc-id]").forEach((btn) => {
      btn.addEventListener("click", () => selectDoc(btn.dataset.docId));
    });
    document.addEventListener("keydown", (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        searchEl?.focus();
      }
    });
    searchEl?.addEventListener("input", () => {
      const q = searchEl.value.trim().toLowerCase();
      if (q.length < 2) {
        resultsEl.hidden = true;
        resultsEl.textContent = "";
        return;
      }
      const hits = (bundle.search || [])
        .filter((i) => i.title.toLowerCase().includes(q) || i.snippet.toLowerCase().includes(q))
        .slice(0, 8);
      resultsEl.hidden = false;
      resultsEl.textContent = "";
      if (!hits.length) {
        resultsEl.textContent = `No matches for "${q}"`;
        return;
      }
      hits.forEach((h) => {
        const a = document.createElement("a");
        a.className = "search-hit";
        a.href = "#";
        const strong = document.createElement("strong");
        strong.textContent = h.title;
        const small = document.createElement("small");
        small.textContent = `${h.docTitle} — ${h.snippet.slice(0, 84)}...`;
        a.appendChild(strong);
        a.appendChild(small);
        a.addEventListener("click", (e) => {
          e.preventDefault();
          resultsEl.hidden = true;
          selectDoc(h.doc, h.anchor);
        });
        resultsEl.appendChild(a);
      });
    });

    const params = new URLSearchParams(window.location.search);
    selectDoc(params.get("doc") || "getting-started", window.location.hash.replace(/^#/, ""));
  }
})();
