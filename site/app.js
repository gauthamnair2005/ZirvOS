/* ZirvOS Website Interactive Runtime — Pure Vanilla JS (Zero External Dependencies) */
(() => {
  const REPO = "gauthamnair2005/ZirvOS";
  const FALLBACK_MANIFEST = {
    version: "v0.3.0",
    commit: "3c6cedf",
    total_bytes: 1589976,
    binaries: {
      "ZIRVUI.ELF": 851480,
      "ZIRVIUM.ELF": 534880,
      "ZIRVSHELL.ELF": 162736,
      "INIT.ELF": 30128,
      "BOOTX64.EFI": 10752,
    },
    codebase: { crate_count: 8, rs_files: 89, loc: 35761, external_crates: 0 },
  };

  /* ---------------- Theme & Accent Persistence (mirrors ZirvUI) ---------------- */
  const root = document.documentElement;
  const savedTheme = localStorage.getItem("zirvos-theme") || "dark";
  const savedAccent = localStorage.getItem("zirvos-accent") || "cyan";
  root.setAttribute("data-theme", savedTheme);
  root.setAttribute("data-accent", savedAccent);

  const themeBtn = document.getElementById("theme-toggle");
  const syncThemeBtn = () => {
    if (!themeBtn) return;
    const isDark = root.getAttribute("data-theme") === "dark";
    themeBtn.textContent = isDark ? "☀ Light" : "🌙 Dark";
  };
  syncThemeBtn();
  if (themeBtn) {
    themeBtn.addEventListener("click", () => {
      const next = root.getAttribute("data-theme") === "dark" ? "light" : "dark";
      root.setAttribute("data-theme", next);
      localStorage.setItem("zirvos-theme", next);
      syncThemeBtn();
    });
  }

  document.querySelectorAll("[data-accent-pick]").forEach((btn) => {
    if (btn.dataset.accentPick === savedAccent) btn.classList.add("active");
    else btn.classList.remove("active");
    btn.addEventListener("click", () => {
      const accent = btn.dataset.accentPick;
      root.setAttribute("data-accent", accent);
      localStorage.setItem("zirvos-accent", accent);
      document.querySelectorAll("[data-accent-pick]").forEach((b) => b.classList.toggle("active", b === btn));
    });
  });

  /* ---------------- Generic Copy Buttons ---------------- */
  document.querySelectorAll("[data-copy-target]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const target = document.getElementById(btn.dataset.copyTarget);
      if (!target) return;
      navigator.clipboard?.writeText(target.textContent || "");
      const prev = btn.textContent;
      btn.textContent = "Copied!";
      setTimeout(() => (btn.textContent = prev), 1400);
    });
  });

  const page = document.body.dataset.page;
  if (page === "home") initHome();
  if (page === "docs") initDocs();

  /* ==================== HOME PAGE INTERACTIVITY ==================== */
  function initHome() {
    initHeroCanvas();
    initShowcase();
    initArchitectureExplorer();
    initZirvShellSim();
    initQemuBuilder();
    loadLiveTelemetryAndReleases();
  }

  function initHeroCanvas() {
    const canvas = document.getElementById("hero-grid");
    if (!canvas || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const ctx = canvas.getContext("2d");
    let w = 0, h = 0, offset = 0;

    const resize = () => {
      w = canvas.width = canvas.offsetWidth * Math.min(window.devicePixelRatio || 1, 2);
      h = canvas.height = canvas.offsetHeight * Math.min(window.devicePixelRatio || 1, 2);
    };
    resize();
    window.addEventListener("resize", resize);

    const draw = () => {
      ctx.clearRect(0, 0, w, h);
      const accent = getComputedStyle(root).getPropertyValue("--accent").trim() || "#38bdf8";
      const horizon = h * 0.56;
      const cx = w * 0.5;

      ctx.strokeStyle = accent;
      ctx.lineWidth = 1;

      // Perspective vertical rays
      for (let i = -10; i <= 10; i++) {
        ctx.globalAlpha = 0.16;
        ctx.beginPath();
        ctx.moveTo(cx + i * (w * 0.02), horizon);
        ctx.lineTo(cx + i * (w * 0.14), h);
        ctx.stroke();
      }
      // Animated horizontal scan rows
      offset = (offset + 0.008) % 1;
      for (let r = 0; r < 12; r++) {
        const t = ((r + offset) / 12);
        const y = horizon + Math.pow(t, 2.15) * (h - horizon);
        ctx.globalAlpha = 0.06 + t * 0.28;
        ctx.beginPath();
        ctx.moveTo(0, y);
        ctx.lineTo(w, y);
        ctx.stroke();
      }
      requestAnimationFrame(draw);
    };
    requestAnimationFrame(draw);
  }

  function initShowcase() {
    const slides = {
      tour: {
        img: "screenshots/zirvos-tour.gif",
        title: "ZirvOS Live Booted Tour (6 Views · QEMU 1920×1080)",
        desc: "<strong>Automated Visual Tour:</strong> Cycling across Zirv3D v2.0 PBR games, ZirvNet live HTTP 200 OK, Task Manager + Intel HDA audio, Start Menu, and Light Mode.",
      },
      zirvfs: {
        img: "screenshots/desktop-zirvfs-health.png",
        title: "ZirvFS v1.0 — CoW, Version Control, Self-Healing Scrub, Wear Leveling & HDD C-LOOK",
        desc: "<strong>Next-Gen Pure-Rust Filesystem:</strong> Live 4 KiB CoW storage with Mirror2 / 3+1 XOR Parity self-healing, built-in commits/branches/rollbacks, SSD wear-leveling chart, and HDD C-LOOK elevator telemetry.",
      },
      velocity: {
        img: "screenshots/desktop-zirv3d-velocity.png",
        title: "Zirv3D v2.0 — Neon Velocity 3D (Ultra Native 100% + PBR)",
        desc: "<strong>SSE2 + PAT-WC + Cook-Torrance PBR:</strong> Real-time 3D synth highway racer with procedural mipmap textures, 16×16 Hi-Z occlusion, selective HDR Bloom, and live FPS/triangle telemetry.",
      },
      zirvnet: {
        img: "screenshots/desktop-zirvnet-live.png",
        title: "ZirvNet v1.0 — Real Internet HTTP/1.1 200 OK, DNS & TCP :80",
        desc: "<strong>Legit RFC-Compliant TCP/IP:</strong> Verified live Cloudflare HTTP/1.1 200 OK, DHCPv4 lease management, cached RFC 1035 DNS resolution, and 4.00 ms TCP :80 SYN-ACK verification.",
      },
      theft: {
        img: "screenshots/desktop-zirv3d-theft.png",
        title: "Zirv3D v2.0 — Theft Run 3D Open-City Chase",
        desc: "<strong>Open-City 3D Sandbox:</strong> Illuminated procedural skyscrapers, vehicle jacking, dynamic minimap, wanted-star HUD, and Auto-DRS dynamic resolution scaling.",
      },
      taskmgr: {
        img: "screenshots/desktop-taskmgr-audio.png",
        title: "Task Manager Live Graphs & Intel ICH6 HDA Audio Mixer",
        desc: "<strong>Live System Telemetry:</strong> Real-time CPU %, Memory usage, Ethernet RX/TX graphs alongside the Intel High Definition Audio 48 kHz stereo mixer.",
      },
      start: {
        img: "screenshots/desktop-start-menu.png",
        title: "ZirvFlux — Frosted-Glass Start Menu & Window Compositor",
        desc: "<strong>Ring-3 VMO Compositing:</strong> O(1) pre-blurred 1/4-res frosted glass panels, category filtering, Settings shortcuts, and ACPI Restart / Shut down controls.",
      },
      light: {
        img: "screenshots/desktop-light-mode.png",
        title: "ZirvUI — Crisp Light Theme, Kernel Drivers & Audio Flyout",
        desc: "<strong>Light Mode & Hardware Inspector:</strong> Live active kernel driver list, PCIe bus enumeration, and quick-access system tray Intel HDA audio flyout.",
      },
    };

    const imgEl = document.getElementById("showcase-img");
    const titleEl = document.getElementById("showcase-title");
    const descEl = document.getElementById("showcase-desc");
    const lightbox = document.getElementById("lightbox");
    const lbImg = document.getElementById("lightbox-img");

    document.querySelectorAll("[data-slide]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const s = slides[btn.dataset.slide];
        if (!s) return;
        document.querySelectorAll("[data-slide]").forEach((b) => b.classList.toggle("active", b === btn));
        imgEl.style.opacity = "0.25";
        setTimeout(() => {
          imgEl.src = s.img;
          imgEl.alt = s.title;
          titleEl.textContent = s.title;
          descEl.innerHTML = s.desc;
          imgEl.style.opacity = "1";
        }, 120);
      });
    });

    document.getElementById("showcase-stage")?.addEventListener("click", () => {
      lbImg.src = imgEl.src;
      lightbox.classList.add("open");
    });
    lightbox?.addEventListener("click", () => lightbox.classList.remove("open"));
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape") lightbox?.classList.remove("open");
    });
  }

  function initArchitectureExplorer() {
    const info = {
      zirvui: {
        title: "ZirvUI Desktop Environment",
        badges: ["crates/zirv-ui", "Ring-3", "ZIRVUI.ELF · 831.5 KiB"],
        body: "Default Ring-3 desktop & window manager with draggable desktop icon grids, frosted Start menu, pinnable/reorderable taskbar, Dark & Light themes, 6 accent colors, Task Manager, unified Settings, Games Hub (4 games), Files, Notes, Calculator, Clock, and embedded Terminal.",
        link: "docs.html?doc=user-guide#4-mastering-the-zirvui-desktop-environment",
      },
      zirv3d: {
        title: "Zirv3D v2.0 AAA Graphics Stack",
        badges: ["crates/zirv-3d", "#![no_std]", "SSE2 + PAT-WC + VirGL"],
        body: "Inline-ASM SSE2 math & 4-pixel SIMD Z-buffered rasterizer, Cook-Torrance PBR + 8 dynamic point lights, 16×16 Hi-Z early occlusion pyramid, ~176 KiB L2 mipmapped procedural texture atlas, Auto-DRS + ZirvUpscale CAS, 1/4-res HDR Bloom, ACES tone mapping, and VMO GPU command buffers.",
        link: "docs.html?doc=developer-guide#8-zirvflux--zirv3d-v20-graphics-internals",
      },
      zirvflux: {
        title: "ZirvFlux Ring-3 Compositor",
        badges: ["crates/zirv-flux", "Zero-Copy VMO", "O(1) Frosted Glass"],
        body: "VMO-backed ARGB32 userspace compositor delivering hardware-gated frosted glass via pre-blurred 1/4-res backdrop sampling, 64-bit paired-pixel fast span blits, clipped dirty-rectangle presentation, and an instant 16×18 cursor patch restore path.",
        link: "docs.html?doc=developer-guide#8-zirvflux--zirv3d-v20-graphics-internals",
      },
      zirvshell: {
        title: "ZirvShell & Ring-3 Init Verifier",
        badges: ["crates/zirv-shell", "crates/zirvos-init", "188.3 KiB combined"],
        body: "Non-POSIX structured command & native kernel Pipe ('|') shell library powering both the ZirvUI Terminal app and fallback ZIRVSHELL.ELF, paired with INIT.ELF which verifies capabilities, IPC channels, VMOs, and pipes on boot.",
        link: "docs.html?doc=user-guide#6-zirvshell-command--pipeline-reference",
      },
      kernel: {
        title: "Zirvium Kernel — Memory & SMP Core",
        badges: ["crates/zirvos-kernel", "Ring-0 Higher-Half", "ZIRVIUM.ELF · 522.3 KiB"],
        body: "64 TiB 4-level x86_64 Higher-Half Direct Map (1 GiB PDPE1GB / 2 MiB huge pages), dynamic 63 TiB kernel heap arena, ACPI MADT + pure-Rust 16→32→64-bit INIT-SIPI-SIPI SMP bring-up, 250 Hz LAPIC preemptive scheduler, and TSS IST1/IST2 fault stacks.",
        link: "docs.html?doc=developer-guide#3-uefi-boot-protocol--64-bit-virtual-memory-map",
      },
      caps: {
        title: "CSpace Capabilities & 41-Syscall ABI",
        badges: ["crates/zirvos-abi", "SYSCALL/SYSRET", "11 Rights Bits"],
        body: "Unforgeable 32-bit generational Handle capabilities (generation:u16 | index:u16) across Task, Thread, Channel, Vmo, Port, Timer, Pipe, Irq, and Mmio objects. Enforces strict rights attenuation, validate_user_range() pointer checks, and non-POSIX store:// storage.",
        link: "docs.html?doc=developer-guide#5-non-posix-capability-model--syscall-abi-reference",
      },
      zirvfs: {
        title: "ZirvFS v1.0 — CoW, VCS, Redundancy, Wear & HDD I/O",
        badges: ["zirvos-kernel/src/zirvfs", "CRC32C + SHA-256", "Mirror2 / 3+1 XOR"],
        body: "Pure-Rust Copy-on-Write filesystem with 4-way mirrored atomic Uberblocks, built-in version control (per-file immutable versions, O(1) CoW commit/branch/checkout/rollback), self-healing Mirror2 & 3+1 XOR parity stripes, SSD dynamic+static wear leveling & TRIM, and HDD C-LOOK elevator seek sorting + read-ahead.",
        link: "docs.html?doc=developer-guide#8-zirvfs-v10-kernel-filesystem-internals",
      },
      zirvnet: {
        title: "ZirvNet v1.0 Modular TCP/IP Stack",
        badges: ["zirvos-kernel/src/zirvnet", "RFC 791/792/793/826/1035/2131"],
        body: "Hardware-agnostic NetDriver stack implementing Ethernet II, RFC 1071/768/793 checksums, 32-entry subnet-scoped ARP + Gratuitous ARP, IPv4 + CIDR LPM Routing + lo0 loopback, ICMP Echo/Traceroute, full DHCPv4, DNS + 32-entry TTL cache + PTR, and live TCP + HTTP/1.1 GET.",
        link: "docs.html?doc=developer-guide#7-zirvnet-v10-protocol-stack-internals",
      },
      drivers: {
        title: "Hybrid PCIe & Platform Driver Suite",
        badges: ["VirtIO-GPU 1.0", "E1000e · VirtIO-Net · RTL8139", "Intel HDA · AHCI"],
        body: "PCI/PCIe bus enumerator with real BAR size probing, VirtIO-GPU 1.0 + Bochs VBE Dispi + UEFI GOP with PAT-WC VRAM, Intel HDA 48 kHz DMA audio, AHCI 1.x SATA + Live RAM volume, VirtIO Seamless Tablet + PS/2, COM1 UART, CMOS RTC, and ACPI Power.",
        link: "docs.html?doc=developer-guide#6-kernel-driver-development-guide",
      },
      boot: {
        title: "Pure-Rust UEFI x86_64 Bootloader",
        badges: ["crates/zirvos-boot", "x86_64-unknown-uefi", "BOOTX64.EFI · 10.5 KiB"],
        body: "Zero-dependency PE32+ UEFI loader that configures 1 GiB/2 MiB 64 TiB HHDM page tables, discovers GOP framebuffer & ACPI RSDP, loads ZIRVIUM.ELF, INIT.ELF, ZIRVUI.ELF, and ZIRVSHELL.ELF from the ESP, exits Boot Services, and jumps to higher-half _start.",
        link: "docs.html?doc=developer-guide#3-uefi-boot-protocol--64-bit-virtual-memory-map",
      },
    };

    const tEl = document.getElementById("insp-title");
    const bEl = document.getElementById("insp-badges");
    const pEl = document.getElementById("insp-body");
    const lEl = document.getElementById("insp-link");

    document.querySelectorAll("[data-mod]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const d = info[btn.dataset.mod];
        if (!d) return;
        document.querySelectorAll("[data-mod]").forEach((b) => b.classList.toggle("active", b === btn));
        tEl.textContent = d.title;
        bEl.innerHTML = d.badges.map((x) => `<span class="badge">${x}</span>`).join("");
        pEl.textContent = d.body;
        lEl.href = d.link;
      });
    });
  }

  function initZirvShellSim() {
    const out = document.getElementById("term-output");
    const form = document.getElementById("term-form");
    const input = document.getElementById("term-input");
    if (!out || !form || !input) return;

    const responses = {
      help: [
        "ZirvShell v0.3 — Non-POSIX Terminal App (Native Zirvium Pipes)",
        "Commands: sys info | net info | ping <host> | dns <host|ptr> | arp | route",
        "          tcpping <host> [port] | http <host> [path] | gpu info | dev list",
        "          audio | store list | cap demo | clear",
        "Pipes:    <cmd> | filter <pat> | reject <pat> | count | head [n] | upper | lower",
      ].join("\n"),
      "fs info": [
        "Volume     : ZirvFS-Root on ramblk0 (16384 KiB, 4096x4096B CoW blocks)",
        "Capacity   : 104 KiB used (26 blk) | 4070 blk free | 12 CoW shared",
        "Policy     : Redundancy=Mirror2 (2x Ditto) | Optimizer=Hybrid-Auto | TRIM=ON",
        "VCS State  : Branch 'main' | Commit #2 (3 commits, 2 branches) | TXG 24",
        "Integrity  : Root Merkle b81b721bc8f02aa2 | Corruptions=4 | Self-Healed=4",
      ].join("\n"),
      "fs scrub": [
        "[zirvfs] Scrub complete in 1 us: checked 10 blocks (10 replicas/parity)",
        "         Corruptions=1 | Self-Healed=1 | Unrecoverable=0",
      ].join("\n"),
      "fs wear": [
        "Wear Leveling : Health=100% | Blocks=4096 (256 x 64KiB erase groups)",
        "Erase Cycles  : min=0 | max=1 | avg=0.00 | spread=1",
        "Write Amp     : logical=10 blk | physical=24 blk | WAF=2.40x",
        "SSD Hygiene   : Static Migrations=0 | TRIM Reclaimed=3 | Pending TRIM=0",
      ].join("\n"),
      "fs io": [
        "I/O Scheduler : Profile=HDD-Optimized | Head LBA=120 | Reads=37 | Writes=24",
        "HDD C-LOOK    : Raw Seek=642800 sec -> Optimized=588384 sec (8% seek reduction)",
        "Cache & RA    : Hits=620 / Misses=19 (94% hit) | Read-Ahead=adaptive",
        "Platter Zones : Outer(Hot)=14 | Mid(Mirror)=7 | Inner(Parity/Cold)=3",
      ].join("\n"),
      lsblk: [
        "IDX NAME         SIZE MEDIA       RO  FSTYPE         MOUNTPOINT   LABEL",
        "0   ramblk0     16MiB RAM-Disk    rw  ZirvFS v1.0    -            ZirvFS-Root",
        "1   sata0      504MiB HDD-7200rpm ro  UEFI-ESP       [BOOT-ESP]   ZIRVOS-BOOT",
        "2   sata1       32MiB HDD-7200rpm rw  ZirvFS v1.0    zirvfs://    satavault",
      ].join("\n"),
      blkid: [
        "/dev/ramblk0 (idx=0): TYPE=\"ZirvFS v1.0\" PT=\"ZFS-UB\" LABEL=\"ZirvFS-Root\" UBERBLOCKS=4/4 TXG=7",
        "/dev/sata0 (idx=1): TYPE=\"UEFI-ESP\" PT=\"MBR\" LABEL=\"ZIRVOS-BOOT\" [PROTECTED-BOOT-ESP]",
        "/dev/sata1 (idx=2): TYPE=\"ZirvFS v1.0\" PT=\"ZFS-UB\" LABEL=\"satavault\" UBERBLOCKS=4/4 TXG=18",
      ].join("\n"),
      df: [
        "FILESYSTEM       TYPE              SIZE      USED     AVAIL  USE% MOUNTED ON",
        "sata1            zirvfs         32768Ki      48Ki   32720Ki    0% zirvfs:// (CoW shared=8 blk)",
      ].join("\n"),
      fsck: [
        "[fsck.zirvfs] Checking sata1 ('satavault') | Uberblock ring: 4/4 valid | TXG 9",
        "[fsck.zirvfs] Verified 5 data blocks + 5 replica/parity blocks in 1 us",
        "[fsck.zirvfs] Result: CLEAN | Corruptions=1 | Self-Healed=1 | Unrecoverable=0",
      ].join("\n"),
      "sys info": [
        "OS / Kernel : ZirvOS  |  Zirvium v0.3.0 (Non-POSIX Capability Hybrid x86_64)",
        "CPU         : QEMU Virtual CPU x86_64 (4 SMP cores · 250 Hz LAPIC · SMEP · 1G-pg)",
        "Memory      : 4096 MiB RAM (4041 MiB free · 64 TiB HHDM arch limit)",
        "SupplyChain : 100% Pure Rust · 0 external crates · 1.52 MiB total footprint",
      ].join("\n"),
      "net info": [
        "Stack / NIC : ZirvNet 1.0  |  Intel 82574L Gigabit Ethernet (e1000-net)",
        "Link / MAC  : UP (1000 Mbps, MTU 1500)  52:54:00:12:34:56",
        "IPv4 / Mask : 10.0.2.15 / 255.255.255.0  [DHCP]",
        "Gateway/DNS : GW 10.0.2.2  DNS1 10.0.2.3  DNS2 1.1.1.1",
        "DHCP Lease  : Server 10.0.2.2  (86391s / 86400s remaining)",
        "Tables      : ARP=2  DNS-Cache=2  Routes=4",
      ].join("\n"),
      "gpu info": [
        "Adapter     : QEMU/Bochs Standard VGA / VirtIO-GPU 1.0 (1920x1080x32bpp @60Hz)",
        "VRAM / Bus  : 128 MiB dedicated · PAT-WC=true · ZirvFlux Transparency=ENABLED",
        "Zirv3D v2.0 : SSE2 SIMD | Cook-Torrance PBR (8 lights) | 16x16 Hi-Z | HDR Bloom + Auto-DRS",
      ].join("\n"),
      "dev list": [
        "00:00.0  8086:29C0  Bridge:Host        pci-bus",
        "00:01.0  1234:1111  Display:VGA        bochs-vbe-drm",
        "00:02.0  8086:10D3  Network:Ethernet   e1000-net",
        "00:03.0  8086:2668  Audio:HDA          hda-audio",
        "00:04.0  1AF4:1052  Input:VirtIO       virtio-tablet",
        "00:1F.2  8086:2922  Storage:AHCI-SATA  ahci-sata",
      ].join("\n"),
      arp: [
        "IPv4 Address     MAC Address        State      Age",
        "10.0.2.2         52:55:0a:00:02:02  REACHABLE  4s",
        "10.0.2.3         52:55:0a:00:02:03  REACHABLE  2s",
      ].join("\n"),
      route: [
        "Destination      Netmask          Gateway          Iface  Metric  Flags",
        "127.0.0.0        255.0.0.0        0.0.0.0          lo0    0       UL",
        "10.0.2.0         255.255.255.0    0.0.0.0          eth0   10      U",
        "0.0.0.0          0.0.0.0          10.0.2.2         eth0   100     UG",
      ].join("\n"),
      audio: "Audio: Intel ICH6 HD Audio [hda-audio] | 48000 Hz 16-bit 2ch | Volume: 75% (unmuted)",
      "store list": [
        "store://welcome.txt    [text]   312 B",
        "store://system.cfg     [config] 148 B",
        "store://notes.txt      [text]   204 B",
      ].join("\n"),
      "cap demo": [
        "[cap] Created Channel pair (h0=0x00010004, h1=0x00010005)",
        "[cap] Duplicated h0 with attenuated Rights::READ only -> h2=0x00010006",
        "[cap] Attempting ChannelSend on read-only h2 -> Status::RightsViolation (-4) [OK]",
        "[cap] Transferred capability handle cleanly across Ring-3 Channel IPC [OK]",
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
        const words = pipeIn ? pipeIn.trim().split(/\s+/).filter(Boolean).length : 0;
        return `lines=${lines}  words=${words}  bytes=${pipeIn.length}`;
      }
      if (head === "head") return pipeIn.split("\n").slice(0, parseInt(parts[1] || "5", 10)).join("\n");
      if (head === "upper") return pipeIn.toUpperCase();
      if (head === "lower") return pipeIn.toLowerCase();
      if (head === "echo") return parts.slice(1).join(" ");
      if (head === "ping") {
        const target = parts[1] || "1.1.1.1";
        return [
          `PING ${target} via eth0 (ZirvNet ICMPv4): 56 data bytes`,
          `64 bytes from ${target}: icmp_seq=1 ttl=64 time=1.42 ms`,
          `64 bytes from ${target}: icmp_seq=2 ttl=64 time=1.38 ms`,
          `--- 2 transmitted, 2 received, 0% packet loss ---`,
        ].join("\n");
      }
      if (head === "dns" || head === "nslookup") {
        if (parts[1] === "ptr") {
          return `PTR ${parts[2] || "1.1.1.1"} -> one.one.one.one  (via 10.0.2.3, 1.92 ms)`;
        }
        const host = parts[1] || "google.com";
        return `DNS A ${host} -> 142.250.193.142  (TTL 284s, server 10.0.2.3, 2.15 ms)`;
      }
      if (head === "tcpping") {
        const host = parts[1] || "example.com";
        const port = parts[2] || "80";
        return `TCP ${host}:${port} -> SYN-ACK received in 4.00 ms (RFC 793 handshake verified)`;
      }
      if (head === "http" || head === "curl") {
        const host = parts[1] || "example.com";
        const path = parts[2] || "/";
        return [
          `GET ${path} HTTP/1.1  Host: ${host}  (via ZirvNet TCP :80)`,
          `HTTP/1.1 200 OK`,
          `Server: cloudflare`,
          `Content-Type: text/html; charset=utf-8`,
          `Connection: close`,
          `<!doctype html><html><head><title>Example Domain</title></head>...`,
        ].join("\n");
      }
      if (responses[trimmed.toLowerCase()]) return responses[trimmed.toLowerCase()];
      if (responses[head]) return responses[head];
      return `[zirv-shell] Unknown command '${trimmed}'. Type 'help' to see available commands.`;
    };

    const appendLine = (prefixText, mainText, cls) => {
      const div = document.createElement("div");
      if (prefixText) {
        const pSpan = document.createElement("span");
        pSpan.className = "term-prompt";
        pSpan.textContent = prefixText;
        div.appendChild(pSpan);
      }
      const mSpan = document.createElement("span");
      mSpan.className = cls || "term-dim";
      mSpan.textContent = mainText;
      div.appendChild(mSpan);
      out.appendChild(div);
      out.scrollTop = out.scrollHeight;
    };

    const exec = (raw) => {
      const line = raw.trim();
      if (!line) return;
      appendLine("zirv> ", line, "term-line-cmd");
      const stages = line.split("|").map((s) => s.trim()).filter(Boolean);
      let acc = "";
      for (const st of stages) {
        acc = runStage(st, acc);
        if (acc === "__CLEAR__") {
          out.textContent = "";
          return;
        }
      }
      appendLine("", acc + "\n", "term-dim");
    };

    appendLine("", "ZirvOS v0.3.0 Interactive Terminal Preview — type 'help' or click a command chip above.\n", "term-ok");
    exec("net info");

    form.addEventListener("submit", (e) => {
      e.preventDefault();
      exec(input.value);
      input.value = "";
    });
    document.querySelectorAll("[data-cmd]").forEach((btn) => {
      btn.addEventListener("click", () => exec(btn.dataset.cmd));
    });
  }

  function initQemuBuilder() {
    const hostEl = document.getElementById("q-host");
    const gpuEl = document.getElementById("q-gpu");
    const ramEl = document.getElementById("q-ram");
    const smpEl = document.getElementById("q-smp");
    const outEl = document.getElementById("qemu-cmd-out");
    const copyBtn = document.getElementById("copy-qemu-btn");
    if (!hostEl || !outEl) return;

    const update = () => {
      const host = hostEl.value, gpu = gpuEl.value, ram = ramEl.value, smp = smpEl.value;
      let cmd = "";
      if (host === "win-ps1") {
        const gpuFlag = gpu === "std" ? "-VramMb 128" : `-Gpu ${gpu}`;
        cmd = `.\\scripts\\build.ps1 -Release -RunQemu -Ram ${ram} -Smp ${smp} ${gpuFlag}`;
      } else {
        const accel = host === "linux-kvm" ? "-enable-kvm -cpu host" : "-accel tcg,thread=multi,tb-size=512 -cpu qemu64,+smep,+pdpe1gb";
        const gpuArg = gpu === "virtio" ? "-vga none -device virtio-vga"
          : gpu === "virtio-gl" ? "-vga none -device virtio-vga-gl -display sdl,gl=on"
          : "-vga std -global VGA.vgamem_mb=128";
        cmd = [
          `qemu-system-x86_64 -machine q35 ${accel} -smp ${smp} -m ${ram} \\`,
          `  ${gpuArg} \\`,
          `  -netdev user,id=net0 -device e1000e,netdev=net0 \\`,
          `  -device intel-hda -device hda-duplex -device virtio-tablet-pci \\`,
          `  -serial stdio \\`,
          `  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE.fd \\`,
          `  -drive format=raw,file=zirvos-uefi.img`,
        ].join("\n");
      }
      outEl.textContent = cmd;
    };

    [hostEl, gpuEl, ramEl, smpEl].forEach((el) => el.addEventListener("change", update));
    update();
    copyBtn?.addEventListener("click", () => {
      navigator.clipboard?.writeText(outEl.textContent || "");
      copyBtn.textContent = "Copied!";
      setTimeout(() => (copyBtn.textContent = "Copy"), 1400);
    });
  }

  async function loadLiveTelemetryAndReleases() {
    let manifest = FALLBACK_MANIFEST;
    try {
      const r = await fetch("data/manifest.json");
      if (r.ok) manifest = await r.json();
    } catch {}

    renderManifest(manifest);

    try {
      const res = await fetch(`https://api.github.com/repos/${REPO}/releases?per_page=5`, {
        headers: { Accept: "application/vnd.github+json" },
      });
      if (!res.ok) return;
      const releases = await res.json();
      if (!Array.isArray(releases) || releases.length === 0) return;

      const latest = releases[0];
      const pill = document.getElementById("hero-release-pill");
      if (pill) pill.textContent = `Latest Release ${latest.tag_name} · x86_64 UEFI · 0 External Crates`;

      const safeHttps = (u) => (typeof u === "string" && u.startsWith("https://github.com/")) ? u : `https://github.com/${REPO}/releases`;
      const imgAsset = (latest.assets || []).find((a) => a.name.endsWith("-uefi.img.gz")) || (latest.assets || [])[0];
      const dlBtn = document.getElementById("hero-download-btn");
      if (dlBtn && imgAsset) {
        dlBtn.href = safeHttps(imgAsset.browser_download_url);
        dlBtn.textContent = `⬇ Download ${latest.tag_name} (${(imgAsset.size / 1024).toFixed(0)} KB)`;
      }

      const listEl = document.getElementById("releases-list");
      if (listEl) {
        listEl.textContent = "";
        releases.forEach((rel, idx) => {
          const item = document.createElement("div");
          item.className = "release-item";

          const meta = document.createElement("div");
          const strong = document.createElement("strong");
          const link = document.createElement("a");
          link.href = safeHttps(rel.html_url);
          link.target = "_blank";
          link.rel = "noopener";
          link.textContent = String(rel.tag_name || "");
          strong.appendChild(link);
          meta.appendChild(strong);

          if (idx === 0) {
            const latestBadge = document.createElement("span");
            latestBadge.className = "badge";
            latestBadge.style.marginLeft = "6px";
            latestBadge.textContent = "Latest";
            meta.appendChild(latestBadge);
          }

          const dateDiv = document.createElement("div");
          dateDiv.style.fontSize = "0.8rem";
          dateDiv.style.color = "var(--text-muted)";
          dateDiv.textContent = `Published ${(rel.published_at || "").slice(0, 10)}`;
          meta.appendChild(dateDiv);

          const assetsDiv = document.createElement("div");
          assetsDiv.className = "asset-links";
          (rel.assets || []).slice(0, 4).forEach((a) => {
            const pillEl = document.createElement("a");
            pillEl.className = "asset-pill";
            pillEl.href = safeHttps(a.browser_download_url);
            pillEl.textContent = `${a.name} (${(a.size / 1024).toFixed(0)} KB)`;
            assetsDiv.appendChild(pillEl);
          });

          item.appendChild(meta);
          item.appendChild(assetsDiv);
          listEl.appendChild(item);
        });
      }
    } catch {}
  }

  function renderManifest(m) {
    const total = m.total_bytes || 1589976;
    const mib = (total / 1048576).toFixed(2);
    const setText = (id, val) => { const el = document.getElementById(id); if (el) el.textContent = val; };
    setText("stat-footprint", `${mib} MiB`);
    setText("fp-total-badge", `${mib} MiB Total · ${m.version || "v0.3.0"}`);
    if (m.codebase) {
      setText("stat-loc", `${Number(m.codebase.loc).toLocaleString()} LOC`);
      setText("stat-files", `${m.codebase.rs_files} .rs files · ${m.codebase.crate_count} crates`);
    }

    const bins = m.binaries || FALLBACK_MANIFEST.binaries;
    const items = [
      { name: "ZIRVUI.ELF", bytes: bins["ZIRVUI.ELF"] || 0, color: "#6366f1" },
      { name: "ZIRVIUM.ELF", bytes: bins["ZIRVIUM.ELF"] || 0, color: "#38bdf8" },
      { name: "ZIRVSHELL.ELF", bytes: bins["ZIRVSHELL.ELF"] || 0, color: "#34d399" },
      { name: "INIT.ELF", bytes: bins["INIT.ELF"] || 0, color: "#fbbf24" },
      { name: "BOOTX64.EFI", bytes: bins["BOOTX64.EFI"] || 0, color: "#f472b6" },
    ];
    const bar = document.getElementById("footprint-bar");
    const leg = document.getElementById("footprint-legend");
    if (bar && leg) {
      bar.innerHTML = items.map((it) =>
        `<div class="fp-seg" style="width:${Math.max(1.2, (it.bytes / total) * 100).toFixed(2)}%;background:${it.color}" title="${it.name}: ${(it.bytes / 1024).toFixed(1)} KiB"></div>`
      ).join("");
      leg.innerHTML = items.map((it) =>
        `<span><i class="fp-swatch" style="background:${it.color}"></i>${it.name} (${(it.bytes / 1024).toFixed(1)} KiB)</span>`
      ).join("");
    }
  }

  /* ==================== DOCUMENTATION PORTAL ==================== */
  async function initDocs() {
    const contentEl = document.getElementById("doc-content");
    const tocEl = document.getElementById("doc-toc");
    const searchEl = document.getElementById("doc-search");
    const resultsEl = document.getElementById("doc-search-results");

    let bundle = null;
    try {
      const res = await fetch("data/docs.json");
      if (res.ok) bundle = await res.json();
    } catch {}
    if (!bundle || !bundle.docs) return;

    const selectDoc = (docId, anchor = "") => {
      const doc = bundle.docs[docId] || bundle.docs["user-guide"];
      if (!doc) return;
      document.querySelectorAll("[data-doc-id]").forEach((b) => b.classList.toggle("active", b.dataset.docId === doc.id));
      contentEl.innerHTML = doc.html;

      // Add copy buttons to every code block
      contentEl.querySelectorAll("pre").forEach((pre) => {
        const btn = document.createElement("button");
        btn.className = "copy-btn";
        btn.type = "button";
        btn.textContent = "Copy";
        btn.addEventListener("click", () => {
          const code = pre.querySelector("code")?.textContent || pre.textContent;
          navigator.clipboard?.writeText(code);
          btn.textContent = "Copied!";
          setTimeout(() => (btn.textContent = "Copy"), 1300);
        });
        pre.appendChild(btn);
      });

      // Render Table of Contents safely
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

      const url = new URL(window.location.href);
      url.searchParams.set("doc", doc.id);
      url.hash = anchor ? `#${anchor}` : "";
      window.history.replaceState({}, "", url);

      if (anchor) {
        const target = document.getElementById(anchor);
        if (target) target.scrollIntoView({ behavior: "smooth" });
      } else {
        window.scrollTo({ top: 0, behavior: "smooth" });
      }
    };

    document.querySelectorAll("[data-doc-id]").forEach((btn) => {
      btn.addEventListener("click", () => selectDoc(btn.dataset.docId));
    });

    // Keyboard shortcut Ctrl+K / Cmd+K for doc search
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
        .filter((item) => item.title.toLowerCase().includes(q) || item.snippet.toLowerCase().includes(q))
        .slice(0, 8);
      resultsEl.hidden = false;
      resultsEl.textContent = "";
      if (!hits.length) {
        const empty = document.createElement("div");
        empty.style.fontSize = "0.82rem";
        empty.style.color = "var(--text-muted)";
        empty.textContent = `No matches for "${q}"`;
        resultsEl.appendChild(empty);
        return;
      }
      hits.forEach((h) => {
        const a = document.createElement("a");
        a.className = "search-hit";
        a.href = "#";
        const strong = document.createElement("strong");
        strong.textContent = h.title;
        const small = document.createElement("small");
        small.textContent = `${h.docTitle} — ${h.snippet.slice(0, 92)}...`;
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
    const initialDoc = params.get("doc") || "user-guide";
    const initialHash = window.location.hash.replace(/^#/, "");
    selectDoc(initialDoc, initialHash);
  }
})();
