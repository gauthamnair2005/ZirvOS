/* ZirvOS Website Interactive Runtime (Zero external dependencies, zero inline SVG) */
(function () {
  "use strict";

  const REPO = "gauthamnair2005/ZirvOS";
  const page = document.body.dataset.page || "home";
  const V = window.ZIRVOS_VERSION || { fill: (s) => s, apply: () => {}, tag: "", iso: "" };

  initTheme();
  initCopy();

  if (page === "home") {
    initGallery();
    initLightbox();
  }
  if (page === "architecture") {
    initArchitecture();
    initShell();
    initQemuBuilder();
    loadTelemetryAndReleases();
  }
  if (page === "docs") {
    initDocs();
  }

  /* ==================== THEME ==================== */
  function initTheme() {
    const root = document.documentElement;
    const btn = document.getElementById("theme-toggle");
    const saved = localStorage.getItem("zirvos-theme");
    const initial =
      saved === "dark" || saved === "light"
        ? saved
        : window.matchMedia?.("(prefers-color-scheme: dark)").matches
          ? "dark"
          : "light";

    const apply = (mode) => {
      root.setAttribute("data-theme", mode);
      if (btn) btn.textContent = mode === "dark" ? "Light" : "Dark";
    };
    apply(initial);

    btn?.addEventListener("click", () => {
      const next = root.getAttribute("data-theme") === "dark" ? "light" : "dark";
      localStorage.setItem("zirvos-theme", next);
      apply(next);
    });
  }

  /* ==================== COPY BUTTONS ==================== */
  function initCopy() {
    document.querySelectorAll("[data-copy-target]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const el = document.getElementById(btn.dataset.copyTarget);
        if (!el) return;
        navigator.clipboard?.writeText(el.textContent.trim()).then(() => {
          const orig = btn.textContent;
          btn.textContent = "Copied";
          setTimeout(() => (btn.textContent = orig), 1400);
        });
      });
    });
  }

  /* ==================== NOVICE HOMEPAGE SCREENSHOT GALLERY ==================== */
  function initGallery() {
    const SHOTS = [
      {
        src: "screenshots/desktop.png",
        title: "Modern Metro Mica & Acrylic Desktop",
        desc: "Smooth rounded Mica & Acrylic surfaces over the default Pine Forest landscape, instant search across 17 built-in apps, light & dark modes, and 9 scenic wallpapers.",
      },
      {
        src: "screenshots/lock-screen.png",
        title: "Revamped Lock & Login Screen",
        desc: "Live Pine Forest backdrop with smooth hero clock, live Wi-Fi & battery status strip, circular user avatars, password reveal toggle, and quick Sleep, Restart, and Shut down controls.",
      },
      {
        src: "screenshots/bootsplash.png",
        title: "Smooth Anti-Aliased Boot Splash",
        desc: "Clean pure-black startup screen with ZirvOS's geometric crystal emblem and smooth orbital loading animation from power-on to desktop.",
      },
      {
        src: "screenshots/settings-personalize.png",
        title: "Personalize & Native UI Scaling",
        desc: "Scale text and controls smoothly from 100% to 140% without changing your display resolution, pick scenic wallpapers, accents, fonts, and cursor styles live.",
      },
      {
        src: "screenshots/settings-display.png",
        title: "Display, Brightness & Always-On Smoothness",
        desc: "Pick screen resolutions and refresh rates, slide screen brightness smoothly, blank the screen in one click, and enjoy always-on smooth graphics.",
      },
      {
        src: "screenshots/settings-sound.png",
        title: "Sound & Audio Output",
        desc: "Smooth master volume slider, quick mute and chime test, and simple switching between built-in speakers, wireless earphones, and dual audio sharing.",
      },
      {
        src: "screenshots/settings-power.png",
        title: "Power, Battery & Screen Saver",
        desc: "Automatic laptop & desktop detection, live battery percentage with pulsing red low-battery warning light, screen blanking timers, and built-in animated screensavers.",
      },
      {
        src: "screenshots/screensaver.png",
        title: "Animated Aurora Screensaver",
        desc: "Flowing northern-lights ribbons and a clean live clock protect your screen while idle — choose Aurora, Starfield, Clock, or Matrix.",
      },
      {
        src: "screenshots/settings-wifi.png",
        title: "Simple Wi-Fi Settings",
        desc: "Turn Wi-Fi on or off, scan nearby networks in a scrollable list, show or hide passwords, and connect cleanly in seconds.",
      },
      {
        src: "screenshots/settings-bluetooth.png",
        title: "Bluetooth & Wireless Audio",
        desc: "Discover nearby wireless headphones, speakers, mice, and keyboards by friendly device name and stream or share audio effortlessly.",
      },
      {
        src: "screenshots/app-store.png",
        title: "ZirvOS App Store",
        desc: "Explore featured releases with colorful vibes, live previews, and one-click installs across Office, Internet, Creative, and Gaming categories.",
      },
      {
        src: "screenshots/system-updates.png",
        title: "System Updates ({{FULL}})",
        desc: "Stay up to date across Stable, Beta, and Nightly channels with verified downloads that work on both installed computers and Live USB sessions.",
      },
      {
        src: "screenshots/zirv-office.png",
        title: "ZirvOffice Suite",
        desc: "Draft documents in ZirvWrite, crunch numbers in ZirvSheets, and build decks in ZirvSlides — ready immediately with zero extra downloads.",
      },
      {
        src: "screenshots/zirv-web.png",
        title: "ZirvWeb Browser",
        desc: "Browse websites securely right out of the box with quick bookmarks, clean tabs, and crisp page rendering.",
      },
      {
        src: "screenshots/games-hub.png",
        title: "ZirvOS Games Hub",
        desc: "Browse 8 built-in 3D Action, Arcade, and Puzzle games with category filters, live best scores, quick-launch hotkeys, and smooth anti-aliased visuals.",
      },
      {
        src: "screenshots/crystal-glass.png",
        title: "Crystal Glass Theme",
        desc: "Switch between Modern Metro and the separate translucent Crystal Glass theme with a single click — every built-in app adapts automatically.",
      },
      {
        src: "screenshots/settings-about.png",
        title: "About ZirvOS {{FULL}}",
        desc: "See your computer summary, display scaling, connected drives, network status, and ZirvOS {{FULL}} version at a glance.",
      },
    ];

    const mainImg = document.getElementById("gallery-main-img");
    const titleEl = document.getElementById("gallery-title");
    const descEl = document.getElementById("gallery-desc");
    const prevBtn = document.getElementById("gallery-prev");
    const nextBtn = document.getElementById("gallery-next");
    const zoomBtn = document.getElementById("gallery-zoom-btn");
    const thumbs = Array.from(document.querySelectorAll("#gallery-thumbs .gallery-thumb"));
    if (!mainImg || !thumbs.length) return;

    let current = 0;
    const select = (idx) => {
      current = (idx + SHOTS.length) % SHOTS.length;
      const s = SHOTS[current];
      mainImg.src = s.src;
      mainImg.alt = s.title;
      if (titleEl) titleEl.textContent = V.fill(s.title);
      if (descEl) descEl.textContent = V.fill(s.desc);
      thumbs.forEach((btn, i) => {
        const active = i === current;
        btn.classList.toggle("active", active);
        btn.setAttribute("aria-selected", active ? "true" : "false");
      });
    };

    thumbs.forEach((btn) => {
      btn.addEventListener("click", () => select(Number(btn.dataset.shot || 0)));
    });
    prevBtn?.addEventListener("click", () => select(current - 1));
    nextBtn?.addEventListener("click", () => select(current + 1));

    const openCurrent = () => {
      const s = SHOTS[current];
      openLightbox(s.src, V.fill(`${s.title} — ${s.desc}`));
    };
    mainImg.addEventListener("click", openCurrent);
    zoomBtn?.addEventListener("click", openCurrent);
  }

  function openLightbox(src, caption) {
    const box = document.getElementById("lightbox");
    const img = document.getElementById("lightbox-img");
    const cap = document.getElementById("lightbox-cap");
    if (!box || !img) return;
    img.src = src;
    img.alt = caption || "";
    if (cap) cap.textContent = caption || "";
    box.hidden = false;
  }

  function initLightbox() {
    const box = document.getElementById("lightbox");
    const closeBtn = document.getElementById("lightbox-close");
    if (!box) return;

    document.querySelectorAll("[data-lightbox-src]").forEach((el) => {
      el.addEventListener("click", () => {
        openLightbox(el.dataset.lightboxSrc, el.dataset.lightboxCap || el.alt || "");
      });
    });

    const close = () => {
      box.hidden = true;
    };
    closeBtn?.addEventListener("click", close);
    box.addEventListener("click", (e) => {
      if (e.target === box) close();
    });
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !box.hidden) close();
    });
  }

  /* ==================== ARCHITECTURE INSPECTOR ==================== */
  function initArchitecture() {
    const DETAILS = {
      zirvui: {
        title: "ZirvUI Desktop",
        crate: "crates/zirv-ui",
        ring: "Ring 3",
        desc: "Default Crystal Glass desktop with circular Start Orb, instant Start Menu search, Run Dialog (Alt+F2), Lock/Login screen, ZirvWeb browser, ZirvOffice suite, animated App Store (.zapp), OTA Updater (.zupd), LiveCD Installer, Wi-Fi & Bluetooth Settings, 9 wallpapers, and 8 games.",
        doc: "docs.html?doc=user-guide",
      },
      zirvflux: {
        title: "ZirvFlux & ZirvSDK",
        crate: "crates/zirv-flux + zirv-sdk",
        ring: "Ring 3",
        desc: "Centralized Crystal Glass compositor (/etc/ui/theme.conf hot-reload), 2-pass blurred translucent VMO backdrop, dirty-rectangle blitting, anti-aliased fonts, cursor themes, 60 FPS animations, and declarative single-source ZirvSDK layout/hit-testing.",
        doc: "docs.html?doc=zirvsdk-guide",
      },
      zirv3d: {
        title: "Zirv3D v2.0 PBR Engine",
        crate: "crates/zirv-3d",
        ring: "Ring 3",
        desc: "Freestanding #![no_std] 3D PBR pipeline with Cook-Torrance shading, 16x16 Hi-Z occlusion, mipmapped procedural textures, HDR Bloom + ACES tone mapping, runtime SSE2/SSE4.2/optional-AVX2 dispatch, Auto-DRS, and PAT-WC / VirtIO-GPU presentation.",
        doc: "docs.html?doc=user-guide#6-games-library-zirv3d-v20",
      },
      zirvweb: {
        title: "ZirvWeb & ZirvOffice",
        crate: "crates/zirv-ui",
        ring: "Ring 3",
        desc: "Zero-heap HTML5/CSS/ZirvJS browser running directly over Ring-0 TLS 1.3 (X25519 + ChaCha20-Poly1305) alongside the native ZirvOffice Suite (ZirvWrite, ZirvSheets with live formula evaluation, and ZirvSlides).",
        doc: "docs.html?doc=user-guide",
      },
      zirvshell: {
        title: "ZirvShell",
        crate: "crates/zirv-shell",
        ring: "Ring 3",
        desc: "Non-POSIX command shell connecting commands over native kernel Pipe handles (|), covering storage, ZirvFS snapshots, Wi-Fi/BT, TLS/SNTP, multi-user admin elevation, CPU capability inspection, and security audits.",
        doc: "docs.html?doc=zirvshell-reference",
      },
      init: {
        title: "zirvos-init Verifier",
        crate: "crates/zirvos-init",
        ring: "Ring 3",
        desc: "First Ring-3 capability task spawned by Zirvium; verifies VMO memory mappings, generational handle rights attenuation, Channel IPC, and async Port/Timer delivery before launching ZirvUI.",
        doc: "docs.html?doc=architecture-reference",
      },
      caps: {
        title: "Zirvium Kernel, Capabilities & Multi-User",
        crate: "crates/zirvos-kernel",
        ring: "Ring 0",
        desc: "Generational 32-bit capability handles (index + generation) defending against ABA replay, 11-bit rights attenuation, PBKDF2-HMAC-SHA256 multi-user auth, scoped 'admin' elevation, 250 Hz SMP scheduler, and Ring-0 Security Audit Ring.",
        doc: "docs.html?doc=security-architecture",
      },
      mm: {
        title: "64 TiB Memory & 6 NASM x86_64 Modules",
        crate: "crates/zirvos-kernel/src/arch",
        ring: "Ring 0",
        desc: "64 TiB HHDM via 1 GiB/2 MiB pages, UC MMIO arena, segregated slab + buddy allocator, and 6 native NASM ELF64 modules including cpu_caps.asm (runtime SSE2/SSE4.2/ERMS/optional-AVX2 prober safe on Pentium Gold 6405U).",
        doc: "docs.html?doc=developer-guide",
      },
      zirvfs: {
        title: "ZirvFS v2.0 & Multi-Filesystem VFS",
        crate: "crates/zirvos-kernel/src/zirvfs",
        ring: "Ring 0",
        desc: "Copy-on-Write versioned ZirvFS v2.0 with CRC32C + SHA-256 Merkle sealing, ChaCha20-Poly1305 AEAD, Mirror2 & 3+1 XOR parity, WORM ACLs, RAM tmpfs, plus native FAT32, exFAT, ext4, NTFS (RO), and Btrfs (RO) drivers.",
        doc: "docs.html?doc=zirvfs-guide",
      },
      zirvnet: {
        title: "ZirvNet TCP/IP, TLS 1.3 & SNTP",
        crate: "crates/zirvos-kernel/src/zirvnet",
        ring: "Ring 0",
        desc: "Modular RFC-compliant IPv4 stack (Ethernet II, ARP, CIDR LPM, ICMP, UDP, DHCPv4, DNS, TCP), pure-Rust TLS 1.3 (X25519 + HKDF-SHA256 + ChaCha20-Poly1305) HTTPS client, and UDP SNTP network time sync.",
        doc: "docs.html?doc=zirvnet-guide",
      },
      wireless: {
        title: "Realtek RTL8723DE Wi-Fi & USB Bluetooth HCI",
        crate: "crates/zirvos-kernel/src/drivers/{wifi,bt_hci}.rs",
        ring: "Ring 0",
        desc: "Full PCIe Realtek RTL8723DE (10EC:D723) 802.11n Wi-Fi driver (EFUSE MAC, 8051 MCU, PTA BT-coex, DMA rings, WPA2-PSK 4-way handshake + CCMP) paired with USB xHCI Bluetooth HCI 4.2/5.x (BR/EDR Inquiry, BLE Scan, SSP Just-Works, ACL/L2CAP).",
        doc: "docs.html?doc=zirvnet-guide",
      },
      drivers: {
        title: "Hardware & Bare-Metal Laptop Drivers",
        crate: "crates/zirvos-kernel/src/drivers",
        ring: "Ring 0",
        desc: "NVMe 1.4 PCIe, AHCI SATA, Intel 10th-Gen+ iGPU (UHD 610–Xe), VirtIO-GPU 1.0, Bochs VBE, Intel E1000e, RTL8168/RTL8139, xHCI USB 3.x + Hubs, Intel LPSS I2C-HID & generic Touchpad, OEM F-key matrix, and Intel HDA / AC97.",
        doc: "docs.html?doc=architecture-reference",
      },
      boot: {
        title: "BOOTX64.EFI UEFI Loader",
        crate: "crates/zirvos-boot",
        ring: "UEFI",
        desc: "Pure-Rust UEFI boot manager for El Torito ISO and FAT32 ESP: verifies sealed rootfs.zirvfs against rootfs.sha256, negotiates 32bpp GOP display, builds 64 TiB 1G/2M page tables, and hands BootInfo to Zirvium.",
        doc: "docs.html?doc=getting-started",
      },
    };

    const nodes = document.querySelectorAll("[data-arch]");
    const tEl = document.getElementById("arch-title");
    const cEl = document.getElementById("arch-crate");
    const rEl = document.getElementById("arch-ring");
    const dEl = document.getElementById("arch-desc");
    const lEl = document.getElementById("arch-doc-link");

    const select = (key) => {
      const info = DETAILS[key];
      if (!info) return;
      nodes.forEach((n) => n.classList.toggle("active", n.dataset.arch === key));
      if (tEl) tEl.textContent = info.title;
      if (cEl) cEl.textContent = info.crate;
      if (rEl) rEl.textContent = info.ring;
      if (dEl) dEl.textContent = info.desc;
      if (lEl) lEl.setAttribute("href", info.doc);
    };

    nodes.forEach((n) => n.addEventListener("click", () => select(n.dataset.arch)));
  }

  /* ==================== INTERACTIVE ZIRVSHELL ==================== */
  function initShell() {
    const out = document.getElementById("shell-output");
    const form = document.getElementById("shell-form");
    const input = document.getElementById("shell-input");
    if (!out || !form || !input) return;

    const appendLine = (text, cls) => {
      const div = document.createElement("div");
      if (cls) div.className = cls;
      div.textContent = V.fill(text);
      out.appendChild(div);
      out.scrollTop = out.scrollHeight;
    };

    const run = (raw) => {
      const cmd = raw.trim();
      if (!cmd) return;

      const row = document.createElement("div");
      const p = document.createElement("span");
      p.className = "t-prompt";
      p.textContent = "zirv> ";
      const c = document.createElement("span");
      c.className = "t-cmd";
      c.textContent = cmd;
      row.append(p, c);
      out.appendChild(row);

      if (cmd === "clear") {
        out.textContent = "";
        return;
      }

      const [base] = cmd.split("|").map((s) => s.trim());
      let lines = [];

      if (base === "help" || base === "?") {
        lines = [
          "ZirvShell {{FULL}} — Non-POSIX Capability Shell (Native Kernel Pipes)",
          "  sys info | caps | sec status | lsblk | mount",
          "  wifi status | wifi scan | bt status | bt scan | net info",
          "  fs info | fs scrub | mkfs.zirvfs | mkfs.exfat | mkfs.fat32",
          "  whoami | admin <cmd> | clear",
        ];
      } else if (base === "sys info") {
        lines = [
          "OS:      ZirvOS {{FULL}} (Zirvium Kernel {{KERNEL}} x86_64)",
          "Memory:  4096 MiB RAM (64 TiB HHDM · 1 GiB/2 MiB paging)",
          "CPU:     4/4 cores online · AVX2 non-mandatory (runtime CpuCaps)",
          "Desktop: Crystal Glass (ZirvFlux + ZirvSDK v2) · 1920x1080 @ 60Hz",
        ];
      } else if (base === "caps") {
        lines = [
          "[caps] Runtime NASM Hardware Capability Prober:",
          "  Tier:   Tier-1 SSE4.2 + HW-CRC32C (Pentium Gold 6405U / Nehalem+ safe)",
          "  SIMD:   SSE2=true SSE4.1=true SSE4.2=true CRC32C-HW=true AVX2=optional",
          "  Blit:   PAT-WC + movnti streaming enabled | GPU: Crystal Glass Ready",
        ];
      } else if (base === "wifi status" || base === "wifi scan") {
        lines = [
          "Wi-Fi Driver: Realtek RTL8723DE PCIe (10EC:D723) 802.11n + BT-Coex",
          "Capabilities: EFUSE MAC, 8051 MCU, DMA RXQ/MGQ/BEQ, WPA2-PSK CCMP",
          "State:        Ready (Use Settings -> Wi-Fi or 'wifi connect <ssid> <pass>')",
        ];
      } else if (base === "bt status" || base === "bt scan") {
        lines = [
          "Bluetooth:    USB xHCI Bluetooth HCI 4.2/5.x + Realtek BT FW Loader",
          "Profiles:     BR/EDR Inquiry + EIR, BLE Scan, SSP Just-Works, ACL/L2CAP",
          "State:        Powered ON | Use Settings -> Bluetooth or 'bt scan'",
        ];
      } else if (base === "fs info") {
        lines = [
          "Volume:  ZirvOS-RootFS (ZirvFS v2.0 CoW, Merkle-Sealed RO) + /mnt/live",
          "Drivers: ZirvFS v2.0 (ChaCha20-Poly1305 AEAD), FAT32, exFAT, ext4, NTFS RO, Btrfs RO",
          "Health:  0 corrupted blocks · 4-way mirrored Uberblocks · 100% verified",
        ];
      } else if (base === "net info") {
        lines = [
          "NIC:     Intel 82574L Gigabit Ethernet (e1000e) · 1000 Mbps · LINK UP",
          "IPv4:    10.0.2.15/24 · Gateway 10.0.2.2 · DNS 10.0.2.3 (DHCPv4)",
          "TLS 1.3: Pure-Rust X25519 + HKDF-SHA256 + ChaCha20-Poly1305 Ready",
        ];
      } else if (base === "lsblk") {
        lines = [
          "NAME     BUS   SIZE       FS         MOUNT",
          "nvme0n1  NVMe  128 MiB    zirvfs     /mnt/zirvos (CoW + AEAD)",
          "sata0    AHCI  64 MiB     exfat      /mnt/sata0",
          "ramblk0  RAM   16 MiB     zirvfs     /mnt/live (Mirror2)",
        ];
      } else if (base === "sec status") {
        lines = [
          "CPU Guards:  SMEP=ON  SMAP=ON  UMIP=ON  NXE=ON  SWAPGS=ON",
          "Auth & Priv: Multi-User PBKDF2-HMAC-SHA256 | Scoped 'admin' Elevation",
          "Storage/Net: Sealed RO RootFS Merkle OK | ZirvFS AEAD | TLS 1.3 Active",
        ];
      } else if (base === "whoami") {
        lines = ["uid=1000 user=zirv role=Admin (elevated=false, use 'admin <cmd>')"];
      } else {
        lines = [`Simulated shell: '${base}' not recognized. Try 'help', 'sys info', 'caps', 'wifi status', or 'bt status'.`];
      }

      if (cmd.includes("| count")) lines = [`count: ${lines.length} line(s)`];
      lines.forEach((l) => appendLine(l, l.startsWith("Health:") || l.startsWith("TLS") ? "t-ok" : "t-dim"));
      appendLine("", "");
    };

    appendLine("ZirvOS {{FULL}} · ZirvShell Interactive Preview (type 'help' or click a command above)", "t-dim");
    appendLine("", "");
    run("sys info");

    form.addEventListener("submit", (e) => {
      e.preventDefault();
      run(input.value);
      input.value = "";
    });
    document.querySelectorAll("#shell-presets [data-cmd]").forEach((btn) => {
      btn.addEventListener("click", () => {
        run(btn.dataset.cmd);
        input.focus();
      });
    });
  }

  /* ==================== QEMU COMMAND BUILDER ==================== */
  function initQemuBuilder() {
    const cmdEl = document.getElementById("qemu-cmd");
    if (!cmdEl) return;
    let os = "linux";
    let gpu = "std";

    const render = () => {
      const ovmf =
        os === "windows"
          ? "D:\\qemu\\share\\edk2-x86_64-code.fd"
          : os === "macos"
            ? "/opt/homebrew/share/qemu/edk2-x86_64-code.fd"
            : "/usr/share/OVMF/OVMF_CODE.fd";
      const accel =
        os === "linux"
          ? "-enable-kvm -cpu host"
          : os === "windows"
            ? "-accel tcg,thread=multi -cpu Nehalem"
            : "-cpu Nehalem";
      const gpuArg =
        gpu === "virtio"
          ? "-vga none -device virtio-vga"
          : "-vga std -global VGA.vgamem_mb=128";
      const extraDisk =
        gpu === "disk"
          ? "\n  -drive file=zirvos_nvme.img,format=raw,if=none,id=nvme0 -device nvme,serial=ZIRV01,drive=nvme0 \\\n  -device ahci,id=ahci0 -drive file=data.img,format=raw,if=none,id=d0 -device ide-hd,drive=d0,bus=ahci0.0 \\"
          : "";

      cmdEl.textContent =
        `qemu-system-x86_64 -machine q35 ${accel} -smp 4 -m 4G \\\n` +
        `  ${gpuArg} \\\n` +
        `  -netdev user,id=net0 -device e1000e,netdev=net0 \\\n` +
        `  -device intel-hda -device hda-duplex -device qemu-xhci -device virtio-tablet-pci \\` +
        extraDisk +
        `\n  -drive if=pflash,format=raw,readonly=on,file=${ovmf} \\\n` +
        `  -cdrom ${V.iso}`;
    };

    document.querySelectorAll("#qemu-os .seg-btn").forEach((b) => {
      b.addEventListener("click", () => {
        os = b.dataset.os;
        document.querySelectorAll("#qemu-os .seg-btn").forEach((x) => x.classList.toggle("active", x === b));
        render();
      });
    });
    document.querySelectorAll("#qemu-gpu .seg-btn").forEach((b) => {
      b.addEventListener("click", () => {
        gpu = b.dataset.gpu;
        document.querySelectorAll("#qemu-gpu .seg-btn").forEach((x) => x.classList.toggle("active", x === b));
        render();
      });
    });
    render();
  }

  /* ==================== LIVE TELEMETRY & GITHUB RELEASES ==================== */
  async function loadTelemetryAndReleases() {
    try {
      const res = await fetch("data/manifest.json", { cache: "no-store" });
      if (res.ok) renderManifest(await res.json());
    } catch {}

    const listEl = document.getElementById("releases-list");
    try {
      const r = await fetch(`https://api.github.com/repos/${REPO}/releases?per_page=5`);
      if (!r.ok) throw new Error();
      const releases = await r.json();
      if (!Array.isArray(releases) || !releases.length) throw new Error();

      const latest = releases[0];
      const pill = document.getElementById("hero-release-pill");
      if (pill && V.tag) {
        pill.textContent = `${V.tag} · x86_64 UEFI · Pure Rust & NASM · 0 external crates`;
      }

      const iso = (latest.assets || []).find((a) => a.name.endsWith(".iso")) || (latest.assets || []).find((a) => a.name.endsWith(".img.gz"));
      const dlBtn = document.getElementById("hero-download-btn");
      if (dlBtn && iso && /^https:\/\/github\.com\//.test(iso.browser_download_url)) {
        dlBtn.href = iso.browser_download_url;
        dlBtn.textContent = `Download ${V.full || latest.tag_name} ISO`;
      }

      if (listEl) {
        listEl.textContent = "";
        releases.slice(0, 4).forEach((rel) => {
          const row = document.createElement("div");
          row.className = "rel-row";

          const left = document.createElement("div");
          const link = document.createElement("a");
          link.href = /^https:\/\/github\.com\//.test(rel.html_url || "") ? rel.html_url : `https://github.com/${REPO}/releases`;
          link.target = "_blank";
          link.rel = "noopener";
          const st = document.createElement("strong");
          st.textContent = rel.tag_name;
          link.appendChild(st);
          const dt = document.createElement("span");
          dt.style.cssText = "color:var(--dim);font-size:0.78rem;margin-left:8px;";
          dt.textContent = (rel.published_at || "").slice(0, 10);
          left.append(link, dt);

          const assets = document.createElement("div");
          assets.className = "rel-assets";
          (rel.assets || [])
            .filter((a) => /\.(iso|img\.gz|zip|zupd)$|SHA256SUMS\.txt$/.test(a.name))
            .slice(0, 4)
            .forEach((a) => {
              if (!/^https:\/\/github\.com\//.test(a.browser_download_url || "")) return;
              const pillLink = document.createElement("a");
              pillLink.className = "pill-link";
              pillLink.href = a.browser_download_url;
              pillLink.textContent = a.name.endsWith(".iso")
                ? ".iso"
                : a.name.endsWith(".img.gz")
                  ? "uefi.img.gz"
                  : a.name.endsWith(".zupd")
                    ? ".zupd"
                    : a.name.endsWith(".zip")
                      ? "esp.zip"
                      : "SHA256";
              assets.appendChild(pillLink);
            });

          row.append(left, assets);
          listEl.appendChild(row);
        });
      }
    } catch {
      if (listEl) {
        listEl.textContent = "";
        const a = document.createElement("a");
        a.href = `https://github.com/${REPO}/releases`;
        a.textContent = "View all releases on GitHub →";
        listEl.appendChild(a);
      }
    }
  }

  function renderManifest(m) {
    const bins = m.binaries || {};
    const total = m.total_bytes || Object.values(bins).reduce((a, b) => a + b, 0);
    const set = (id, val) => {
      const el = document.getElementById(id);
      if (el) el.textContent = val;
    };

    if (total > 0) set("m-footprint", `${(total / (1024 * 1024)).toFixed(2)} MiB`);
    if (m.codebase) {
      set("m-crates", String(m.codebase.external_crates ?? 0));
      set("m-loc", Number(m.codebase.loc || 0).toLocaleString());
      set("m-files", `Pure-Rust LOC (${m.codebase.rs_files || 0} files)`);
    }

    const items = [
      { name: "ZIRVUI.ELF", bytes: bins["ZIRVUI.ELF"] || 0, color: "#1d4ed8" },
      { name: "ZIRVIUM.ELF", bytes: bins["ZIRVIUM.ELF"] || 0, color: "#334155" },
      { name: "ZIRVSHELL.ELF", bytes: bins["ZIRVSHELL.ELF"] || 0, color: "#047857" },
      { name: "INIT.ELF", bytes: bins["INIT.ELF"] || 0, color: "#0f766e" },
      { name: "BOOTX64.EFI", bytes: bins["BOOTX64.EFI"] || 0, color: "#ea580c" },
    ];
    const bar = document.getElementById("footprint-bar");
    const leg = document.getElementById("footprint-legend");
    if (bar && leg && total > 0) {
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
      "zirvsdk-guide",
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
      V.apply?.(contentEl);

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
