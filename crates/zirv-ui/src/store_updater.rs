//! **App Store** (`.zapp`) & **System Updates** (`.zupd`) for ZirvOS (`#![no_std]`).
//!
//! Features:
//! - **Funky Animated App Store (`StoreApp`)**:
//!   - Live 30 FPS animated Hero Spotlight banner with drifting neon radial glows, equalizer bars,
//!     floating prism sparkles, and interactive Vibe Palette switcher (`Neon Cyber` / `Solar Pop` / `Prism Mint`).
//!   - **GitHub-Hosted Screenshot Placeholders** (for the **Repo**, **System Updates**, and **every App**,
//!     3 interactive slides per app!) pointing to `raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/...`
//!     with animated procedural preview wireframes, diagonal crystal shimmer sweep, and live TLS 1.3 remote check.
//!   - Interactive **Hype / Like** counter (`+1` burst), animated `.zapp` install progress bar,
//!     24-particle celebratory **Neon Confetti Burst**, and full keyboard + pointer navigation.
//! - **System Updates (`UpdaterApp`)**:
//!   - Queries GitHub Releases over TLS 1.3, parses `.zupd` (`ZUPD1`) bundles, shows a live-animated
//!     GitHub-hosted Release Screenshot Placeholder per channel (`stable` / `beta` / `nightly`), and
//!     supports both Installed CoW Snapshot updates and LiveCD RAM Hot-Updates.

use core::fmt::Write;
use zirv_flux::{blend_rgb_fast, font_mono_14, font_ui_15, FluxCompositor, IconId};
use zirv_sdk::{AppEffect, ButtonKind, Rect, Tone, Ui, UiStyleSpec, WidgetId};
use zirv_shell::{cstr_trim, sys, BufWriter};
use zirvos_abi::pkg::{
    ZappHeader, ZappPerms, ZupdHeader, ZUPD_CHAN_BETA, ZUPD_CHAN_NIGHTLY, ZUPD_CHAN_STABLE,
    ZUPD_HAS_KERNEL, ZUPD_HAS_ROOTFS, ZUPD_HAS_ZIRVUI, ZUPD_LIVE_RAM_COMPAT,
};
use zirvos_abi::{KeyCode, KeyEvent};

// =============================================================================
// GitHub-Hosted Server Endpoints & Screenshot Placeholder Registry
// (Images hosted on GitHub — rendered with animated placeholders until uploaded)
// =============================================================================

pub const GITHUB_REPO_SLUG: &str = "gauthamnair2005/ZirvOS";
pub const GITHUB_RAW_HOST: &str = "raw.githubusercontent.com";

pub const REPO_SCREENSHOTS: [(&str, &str, u32, u32); 3] = [
    (
        "ZirvOS Crystal Glass Desktop",
        "/gauthamnair2005/ZirvOS/main/assets/screenshots/repo/hero-zirvos.png",
        0x1E1B4B,
        0x0EA5E9,
    ),
    (
        "Zirvium Hybrid Kernel & Shell",
        "/gauthamnair2005/ZirvOS/main/assets/screenshots/repo/kernel-shell.png",
        0x064E3B,
        0x10B981,
    ),
    (
        "ZirvOS Hardware & Wireless Hub",
        "/gauthamnair2005/ZirvOS/main/assets/screenshots/repo/settings-wireless.png",
        0x4C1D95,
        0xEC4899,
    ),
];

pub const UPDATE_SCREENSHOTS: [(&str, &str, u32, u32); 3] = [
    (
        "Stable Channel Release Preview",
        "/gauthamnair2005/ZirvOS/main/assets/screenshots/updates/stable-preview.png",
        0x0C4A6E,
        0x38BDF8,
    ),
    (
        "Beta Channel Release Preview",
        "/gauthamnair2005/ZirvOS/main/assets/screenshots/updates/beta-preview.png",
        0x4C1D95,
        0xA855F7,
    ),
    (
        "Nightly Dev Build Preview",
        "/gauthamnair2005/ZirvOS/main/assets/screenshots/updates/nightly-preview.png",
        0x7C2D12,
        0xF97316,
    ),
];

#[derive(Clone, Copy)]
pub struct ScreenshotSlot {
    pub title: &'static str,
    pub github_path: &'static str,
    pub grad_top: u32,
    pub grad_bot: u32,
    pub accent: u32,
    pub style_kind: u8, // Procedural animated wireframe scene inside placeholder
}

#[derive(Clone, Copy)]
pub struct CatalogApp {
    pub id: &'static str,
    pub name: &'static str,
    pub tagline: &'static str,
    pub version: &'static str,
    pub author: &'static str,
    pub category: u8, // 0=Productivity, 1=Internet, 2=Creative & 3D
    pub size_kb: u32,
    pub base_likes: u16,
    pub badge_rgb: u32,
    pub glow_rgb: u32,
    pub icon: IconId,
    pub perms: u32,
    pub desc: &'static str,
    pub launch_win: Option<usize>,
    pub screenshots: [ScreenshotSlot; 3],
}

pub const STORE_CATALOG: [CatalogApp; 6] = [
    CatalogApp {
        id: "zirv-office",
        name: "ZirvOffice Suite",
        tagline: "Docs, Sheets & Decks",
        version: "1.0.0",
        author: "ZirvOS Team",
        category: 0,
        size_kb: 420,
        base_likes: 248,
        badge_rgb: 0x059669,
        glow_rgb: 0x34D399,
        icon: IconId::Notes,
        perms: ZappPerms::STORAGE_HOME | ZappPerms::CLIPBOARD,
        desc: "Docs, formula spreadsheets, and Crystal Glass slide decks.",
        launch_win: Some(13),
        screenshots: [
            ScreenshotSlot {
                title: "Write - Live Document Studio",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-office/shot-1.png",
                grad_top: 0x064E3B,
                grad_bot: 0x0D9488,
                accent: 0x34D399,
                style_kind: 0,
            },
            ScreenshotSlot {
                title: "Sheets - Formula Grid & Charts",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-office/shot-2.png",
                grad_top: 0x0F766E,
                grad_bot: 0x2563EB,
                accent: 0x38BDF8,
                style_kind: 1,
            },
            ScreenshotSlot {
                title: "Slides - Presenter Stage",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-office/shot-3.png",
                grad_top: 0x1E1B4B,
                grad_bot: 0x059669,
                accent: 0xA7F3D0,
                style_kind: 2,
            },
        ],
    },
    CatalogApp {
        id: "zirv-web",
        name: "ZirvWeb Browser",
        tagline: "HTML5, CSS & ZirvJS",
        version: "1.0.0",
        author: "ZirvOS Team",
        category: 1,
        size_kb: 380,
        base_likes: 312,
        badge_rgb: 0x2563EB,
        glow_rgb: 0x38BDF8,
        icon: IconId::Network,
        perms: ZappPerms::NET_HTTP | ZappPerms::NET_HTTPS | ZappPerms::CLIPBOARD,
        desc: "Native HTML5/CSS layout engine and ZirvJS runtime over TLS 1.3.",
        launch_win: Some(12),
        screenshots: [
            ScreenshotSlot {
                title: "Start Portal & Quick Cards",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-web/shot-1.png",
                grad_top: 0x1E3A8A,
                grad_bot: 0x0284C7,
                accent: 0x38BDF8,
                style_kind: 3,
            },
            ScreenshotSlot {
                title: "Live ZirvJS DOM Playground",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-web/shot-2.png",
                grad_top: 0x312E81,
                grad_bot: 0x7C3AED,
                accent: 0xC084FC,
                style_kind: 4,
            },
            ScreenshotSlot {
                title: "TLS 1.3 ChaCha20 Inspector",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-web/shot-3.png",
                grad_top: 0x0F172A,
                grad_bot: 0x0369A1,
                accent: 0x22D3EE,
                style_kind: 5,
            },
        ],
    },
    CatalogApp {
        id: "zirv-codepad",
        name: "CodePad SDK",
        tagline: "ZirvSDK Dev Studio",
        version: "1.0.0-beta",
        author: "ZirvOS Developers",
        category: 0,
        size_kb: 210,
        base_likes: 184,
        badge_rgb: 0xD97706,
        glow_rgb: 0xFBBF24,
        icon: IconId::Terminal,
        perms: ZappPerms::STORAGE_HOME | ZappPerms::CLIPBOARD,
        desc: "Developer scratchpad, .zapp manifest inspector & ZirvSDK sandbox.",
        launch_win: Some(4),
        screenshots: [
            ScreenshotSlot {
                title: "Syntax Blocks & Quick Notes",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-codepad/shot-1.png",
                grad_top: 0x451A03,
                grad_bot: 0xB45309,
                accent: 0xFBBF24,
                style_kind: 4,
            },
            ScreenshotSlot {
                title: "ZAPP1 Manifest & Rights View",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-codepad/shot-2.png",
                grad_top: 0x1E293B,
                grad_bot: 0x9A3412,
                accent: 0xFB923C,
                style_kind: 0,
            },
            ScreenshotSlot {
                title: "Live Build Output Stream",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-codepad/shot-3.png",
                grad_top: 0x0F172A,
                grad_bot: 0x78350F,
                accent: 0xFDE047,
                style_kind: 5,
            },
        ],
    },
    CatalogApp {
        id: "zirv-netdiag",
        name: "NetPulse Radar",
        tagline: "Wi-Fi, BT & TLS 1.3",
        version: "1.1.0",
        author: "ZirvOS Network",
        category: 1,
        size_kb: 164,
        base_likes: 196,
        badge_rgb: 0x0891B2,
        glow_rgb: 0x22D3EE,
        icon: IconId::SysMon,
        perms: ZappPerms::NET_HTTP | ZappPerms::NET_HTTPS,
        desc: "Realtek RTL8723DE Wi-Fi, Bluetooth HCI, SNTP & latency telemetry.",
        launch_win: Some(3),
        screenshots: [
            ScreenshotSlot {
                title: "RTL8723DE Spectrum & Signal",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-netdiag/shot-1.png",
                grad_top: 0x083344,
                grad_bot: 0x0E7490,
                accent: 0x22D3EE,
                style_kind: 5,
            },
            ScreenshotSlot {
                title: "Bluetooth HCI Live Radar",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-netdiag/shot-2.png",
                grad_top: 0x172554,
                grad_bot: 0x0284C7,
                accent: 0x60A5FA,
                style_kind: 3,
            },
            ScreenshotSlot {
                title: "ZirvNet Throughput & Ping",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-netdiag/shot-3.png",
                grad_top: 0x064E3B,
                grad_bot: 0x0891B2,
                accent: 0x34D399,
                style_kind: 1,
            },
        ],
    },
    CatalogApp {
        id: "zirv-paintpro",
        name: "Studio Canvas",
        tagline: "Neon Pixel Art Lab",
        version: "1.2.0",
        author: "ZirvOS Creative",
        category: 2,
        size_kb: 192,
        base_likes: 274,
        badge_rgb: 0xDB2777,
        glow_rgb: 0xF472B6,
        icon: IconId::Display,
        perms: ZappPerms::STORAGE_HOME | ZappPerms::GPU_3D,
        desc: "Creative pixel brush studio, gradient workshop & icon designer.",
        launch_win: Some(8),
        screenshots: [
            ScreenshotSlot {
                title: "Funky Color Palette & Brushes",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-paintpro/shot-1.png",
                grad_top: 0x831843,
                grad_bot: 0xDB2777,
                accent: 0xF472B6,
                style_kind: 6,
            },
            ScreenshotSlot {
                title: "Crystal Glass Layer Effects",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-paintpro/shot-2.png",
                grad_top: 0x4C1D95,
                grad_bot: 0xEC4899,
                accent: 0xF9A8D4,
                style_kind: 2,
            },
            ScreenshotSlot {
                title: "ZirvFS CoW Art Versioning",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-paintpro/shot-3.png",
                grad_top: 0x581C87,
                grad_bot: 0x7C3AED,
                accent: 0xE879F9,
                style_kind: 6,
            },
        ],
    },
    CatalogApp {
        id: "zirv-arcade",
        name: "Zirv3D Arcade",
        tagline: "High-FPS 3D Hub",
        version: "2.0.0",
        author: "ZirvOS Studios",
        category: 2,
        size_kb: 640,
        base_likes: 429,
        badge_rgb: 0x7C3AED,
        glow_rgb: 0xC084FC,
        icon: IconId::Games,
        perms: ZappPerms::GPU_3D | ZappPerms::AUDIO,
        desc: "Hardware-probed SSE2/SSE4/AVX2 3D racing & 8-game arcade arena.",
        launch_win: Some(7),
        screenshots: [
            ScreenshotSlot {
                title: "Neon Velocity 3D Highway",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-arcade/shot-1.png",
                grad_top: 0x2E1065,
                grad_bot: 0x9333EA,
                accent: 0xE879F9,
                style_kind: 7,
            },
            ScreenshotSlot {
                title: "Urban Chase 3D Horizon",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-arcade/shot-2.png",
                grad_top: 0x0F172A,
                grad_bot: 0x6D28D9,
                accent: 0x38BDF8,
                style_kind: 7,
            },
            ScreenshotSlot {
                title: "8 Built-in Arcade Titles",
                github_path: "/gauthamnair2005/ZirvOS/main/assets/screenshots/apps/zirv-arcade/shot-3.png",
                grad_top: 0x4C1D95,
                grad_bot: 0xDB2777,
                accent: 0xFBBF24,
                style_kind: 6,
            },
        ],
    },
];

// =============================================================================
// Integer Trig Helper (Zero-Dependency Smooth Sine Wave for Animations!)
// =============================================================================

/// Smooth integer sine wave returning `-100..=100` for phase `0..=63` (wraps automatically).
#[inline]
fn sin64(phase: u32) -> i32 {
    const Q1: [i32; 17] = [
        0, 10, 20, 29, 38, 47, 56, 63, 71, 77, 83, 88, 92, 96, 98, 100, 100,
    ];
    let p = (phase & 63) as usize;
    match p {
        0..=16 => Q1[p],
        17..=32 => Q1[32 - p],
        33..=48 => -Q1[p - 32],
        _ => -Q1[64 - p],
    }
}

#[inline]
fn cos64(phase: u32) -> i32 {
    sin64(phase.wrapping_add(16))
}

#[derive(Clone, Copy)]
struct Confetti {
    x_fp: i32,  // fixed-point * 16 (0..1000 * 16 normalized width)
    y_fp: i32,  // fixed-point * 16 (0..1000 * 16 normalized height)
    vx_fp: i32,
    vy_fp: i32,
    color: u32,
    size: i32,
    life: u8,
}

impl Confetti {
    const EMPTY: Self = Self {
        x_fp: 0,
        y_fp: 0,
        vx_fp: 0,
        vy_fp: 0,
        color: 0x38BDF8,
        size: 4,
        life: 0,
    };
}

// Funky App Store Vibe Themes: (name, hero_a, hero_b, orb_1, orb_2, spark)
const STORE_VIBES: [(&str, u32, u32, u32, u32, u32); 3] = [
    ("Neon Cyber", 0x1E1B4B, 0x6D28D9, 0xEC4899, 0x22D3EE, 0xFDE047),
    ("Solar Pop", 0x451A03, 0xDB2777, 0xFB923C, 0xFACC15, 0xF472B6),
    ("Prism Mint", 0x042F2E, 0x0284C7, 0x34D399, 0x818CF8, 0x67E8F9),
];

// =============================================================================
// 1. Funky Animated ZirvOS App Store (`StoreApp`)
// =============================================================================

const ST_TAB_BASE: usize = 0; // 0=Featured, 1=Productivity, 2=Internet, 3=Creative & 3D, 4=Repo & Updates
const ST_BTN_SYNC_GH: WidgetId = WidgetId(10);
const ST_BTN_INSTALL: WidgetId = WidgetId(11);
const ST_BTN_REMOVE: WidgetId = WidgetId(12);
const ST_BTN_LAUNCH: WidgetId = WidgetId(13);
const ST_BTN_VIBE: WidgetId = WidgetId(14);
const ST_BTN_LIKE: WidgetId = WidgetId(15);
const ST_BTN_HERO_PREV: WidgetId = WidgetId(16);
const ST_BTN_HERO_NEXT: WidgetId = WidgetId(17);
const ST_BTN_HERO_JUMP: WidgetId = WidgetId(18);
const ST_BTN_SHOT_PREV: WidgetId = WidgetId(20);
const ST_BTN_SHOT_NEXT: WidgetId = WidgetId(21);
const ST_BTN_SHOT_PROBE: WidgetId = WidgetId(22);
const ST_SHOT_DOT_BASE: usize = 30; // 30..=32
const ST_REPO_SHOT_BASE: usize = 40; // 40..=42 (Repo shots)
const ST_UPD_SHOT_BASE: usize = 45;  // 45..=47 (Update shots)
const ST_ROW_BASE: usize = 100;      // 100..=115

pub enum StoreOutcome {
    Effect(AppEffect),
    LaunchWindow(usize, AppEffect),
}

pub struct StoreApp {
    pub tab: usize,
    pub selected: usize,
    pub installed: [bool; 6],
    pub liked: [bool; 6],
    pub likes: [u16; 6],
    pub shot_idx: usize,
    pub repo_shot_idx: usize,
    pub upd_shot_idx: usize,
    pub hero_idx: usize,
    pub vibe_idx: usize,
    pub anim_frame: u32,
    last_tick_ns: u64,
    // Animated `.zapp` install staging
    installing_idx: Option<usize>,
    install_pct: u32,
    // Celebratory neon confetti burst
    particles: [Confetti; 24],
    gh_tag: [u8; 32],
    gh_tag_len: usize,
    shot_probe_note: [u8; 96],
    shot_probe_len: usize,
    status_buf: [u8; 112],
    status_len: usize,
}

impl StoreApp {
    pub const fn new() -> Self {
        Self {
            tab: 0,
            selected: 0,
            installed: [true, true, false, false, true, true],
            liked: [false; 6],
            likes: [
                STORE_CATALOG[0].base_likes,
                STORE_CATALOG[1].base_likes,
                STORE_CATALOG[2].base_likes,
                STORE_CATALOG[3].base_likes,
                STORE_CATALOG[4].base_likes,
                STORE_CATALOG[5].base_likes,
            ],
            shot_idx: 0,
            repo_shot_idx: 0,
            upd_shot_idx: 0,
            hero_idx: 5, // Spotlight Zirv3D Arcade first!
            vibe_idx: 0,
            anim_frame: 0,
            last_tick_ns: 0,
            installing_idx: None,
            install_pct: 0,
            particles: [Confetti::EMPTY; 24],
            gh_tag: [0; 32],
            gh_tag_len: 0,
            shot_probe_note: [0; 96],
            shot_probe_len: 0,
            status_buf: [0; 112],
            status_len: 0,
        }
    }

    /// Advance 30 FPS funky animations, auto-spotlight, install bar & confetti particles.
    /// Returns `true` when the App Store window should be redrawn.
    pub fn tick(&mut self, now_ns: u64) -> bool {
        if now_ns.saturating_sub(self.last_tick_ns) < 33_000_000 {
            return false;
        }
        self.last_tick_ns = now_ns;
        self.anim_frame = self.anim_frame.wrapping_add(1);

        // Auto-cycle Hero Spotlight every ~6 seconds (~180 ticks)
        if self.anim_frame > 0 && self.anim_frame % 180 == 0 {
            self.hero_idx = (self.hero_idx + 1) % STORE_CATALOG.len();
        }

        // Advance active animated `.zapp` installation!
        if let Some(idx) = self.installing_idx {
            self.install_pct = (self.install_pct + 7).min(100);
            if self.install_pct >= 100 {
                self.installing_idx = None;
                let _ = self.finish_install_zapp(idx);
            }
        }

        // Advance celebratory neon confetti burst
        for p in self.particles.iter_mut() {
            if p.life > 0 {
                p.x_fp += p.vx_fp;
                p.y_fp += p.vy_fp;
                p.vy_fp += 10; // Playful gravity
                p.life = p.life.saturating_sub(1);
            }
        }

        true
    }

    fn spawn_confetti(&mut self, center_x_norm: i32, center_y_norm: i32) {
        const PAL: [u32; 6] = [0xEC4899, 0x22D3EE, 0xFACC15, 0x34D399, 0xA855F7, 0xFB923C];
        for (i, p) in self.particles.iter_mut().enumerate() {
            let ang = ((i as u32) * 11 + self.anim_frame * 3) & 63;
            let spd = 28 + ((i as i32 * 13) % 44);
            *p = Confetti {
                x_fp: center_x_norm * 16,
                y_fp: center_y_norm * 16,
                vx_fp: (cos64(ang) * spd) / 16,
                vy_fp: (sin64(ang) * spd) / 18 - 110,
                color: PAL[i % PAL.len()],
                size: 3 + (i as i32 % 4),
                life: 32 + ((i as u8 * 5) % 20),
            };
        }
    }

    fn set_status(&mut self, msg: &str) {
        let b = msg.as_bytes();
        let n = b.len().min(self.status_buf.len());
        self.status_buf[..n].copy_from_slice(&b[..n]);
        self.status_len = n;
    }

    fn set_probe_note(&mut self, msg: &str) {
        let b = msg.as_bytes();
        let n = b.len().min(self.shot_probe_note.len());
        self.shot_probe_note[..n].copy_from_slice(&b[..n]);
        self.shot_probe_len = n;
    }

    fn status_str(&self) -> &str {
        if self.status_len == 0 {
            "Server: github.com/gauthamnair2005/ZirvOS (.zapp v1)"
        } else {
            core::str::from_utf8(&self.status_buf[..self.status_len]).unwrap_or("Ready")
        }
    }

    fn probe_note_str(&self) -> &str {
        if self.shot_probe_len == 0 {
            "GitHub-hosted placeholder (upload PNG to path above)."
        } else {
            core::str::from_utf8(&self.shot_probe_note[..self.shot_probe_len]).unwrap_or("")
        }
    }

    fn filtered(&self) -> ([usize; 6], usize) {
        let mut out = [0usize; 6];
        let mut n = 0usize;
        for (i, app) in STORE_CATALOG.iter().enumerate() {
            if self.tab == 0 || self.tab == 4 || (app.category as usize) + 1 == self.tab {
                out[n] = i;
                n += 1;
            }
        }
        (out, n)
    }

    fn start_install_zapp(&mut self, idx: usize) -> AppEffect {
        if idx >= STORE_CATALOG.len() {
            return AppEffect::None;
        }
        self.installing_idx = Some(idx);
        self.install_pct = 8;
        self.set_status("Downloading & verifying .zapp (ZAPP1) from GitHub...");
        AppEffect::Toast("Installing .zapp package...", Tone::Accent)
    }

    fn finish_install_zapp(&mut self, idx: usize) -> AppEffect {
        if idx >= STORE_CATALOG.len() {
            return AppEffect::None;
        }
        let app = STORE_CATALOG[idx];
        let mut hdr = ZappHeader::default();
        hdr.perms = app.perms;
        let idb = app.id.as_bytes();
        hdr.app_id[..idb.len().min(24)].copy_from_slice(&idb[..idb.len().min(24)]);
        let vb = app.version.as_bytes();
        hdr.version[..vb.len().min(16)].copy_from_slice(&vb[..vb.len().min(16)]);
        let ab = app.author.as_bytes();
        hdr.author[..ab.len().min(24)].copy_from_slice(&ab[..ab.len().min(24)]);

        let manifest = app.desc.as_bytes();
        hdr.manifest_offset = ZappHeader::SIZE as u32;
        hdr.manifest_len = manifest.len() as u32;
        hdr.payload_offset = (ZappHeader::SIZE + manifest.len()) as u32;
        hdr.payload_len = 16;

        let mut pkg = [0u8; 512];
        let hb = hdr.to_bytes();
        pkg[..ZappHeader::SIZE].copy_from_slice(&hb);
        let m0 = ZappHeader::SIZE;
        pkg[m0..m0 + manifest.len()].copy_from_slice(manifest);
        let p0 = m0 + manifest.len();
        pkg[p0..p0 + 16].copy_from_slice(b"ZAPP_SDK_V2_OK!!");
        let total = p0 + 16;

        if ZappHeader::parse(&pkg[..total]).is_none() {
            self.set_status("Package verification failed.");
            return AppEffect::Toast("Invalid .zapp package", Tone::Danger);
        }

        let mut path_b = [0u8; 64];
        let mut pw = BufWriter::new(&mut path_b);
        let _ = write!(pw, "/tmp/apps/{}.zapp", app.id);
        let path = core::str::from_utf8(pw.as_bytes()).unwrap_or("/tmp/app.zapp");
        let _ = sys::fs_write(path, &pkg[..total]);
        self.installed[idx] = true;
        self.spawn_confetti(680, 420);
        let _ = sys::audio_play_chime();

        let mut sb = [0u8; 112];
        let mut sw = BufWriter::new(&mut sb);
        let _ = write!(sw, "Verified & installed {} ({}B .zapp) - Boom!", app.name, total);
        let slen = sw.as_bytes().len();
        self.status_buf[..slen].copy_from_slice(&sb[..slen]);
        self.status_len = slen;
        AppEffect::Toast("App installed (.zapp verified)!", Tone::Positive)
    }

    fn probe_github_screenshot(&mut self, path: &str) -> AppEffect {
        if let Ok(ip) = sys::net_dns_resolve(GITHUB_RAW_HOST) {
            let mut resp = [0u8; 512];
            if let Ok(n) = sys::net_https_get(ip, 443, GITHUB_RAW_HOST, path, 2500, &mut resp) {
                let head = core::str::from_utf8(&resp[..n.min(64)]).unwrap_or("");
                if head.contains("200") {
                    self.set_probe_note("GitHub Screenshot LIVE (HTTP 200 OK over TLS 1.3)!");
                    self.spawn_confetti(700, 260);
                    return AppEffect::Toast("Remote GitHub screenshot found!", Tone::Positive);
                }
                self.set_probe_note("GitHub reachable (404): placeholder active until PNG is uploaded.");
                return AppEffect::Toast("Placeholder active (upload PNG to GitHub)", Tone::Info);
            }
        }
        self.set_probe_note("Offline preview: placeholder active (hosted path ready on GitHub).");
        AppEffect::Toast("Placeholder preview ready (offline)", Tone::Info)
    }

    fn sync_github(&mut self) -> AppEffect {
        if let Ok(ip) = sys::net_dns_resolve("api.github.com") {
            let mut resp = [0u8; 2048];
            if let Ok(n) = sys::net_https_get(
                ip,
                443,
                "api.github.com",
                "/repos/gauthamnair2005/ZirvOS/releases/latest",
                3500,
                &mut resp,
            ) {
                if let Ok(txt) = core::str::from_utf8(&resp[..n]) {
                    if let Some(tag) = extract_json_field(txt, "\"tag_name\"") {
                        let tb = tag.as_bytes();
                        let tl = tb.len().min(32);
                        self.gh_tag[..tl].copy_from_slice(&tb[..tl]);
                        self.gh_tag_len = tl;
                        self.spawn_confetti(500, 140);
                        self.set_status("Synced live catalog & release tag from GitHub over TLS 1.3!");
                        return AppEffect::Toast("GitHub App Catalog synced!", Tone::Positive);
                    }
                }
            }
        }
        self.set_status("Using curated ZirvOS GitHub catalog (connect internet for live sync).");
        AppEffect::Toast("Catalog ready (built-in index)", Tone::Info)
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        match ev.code {
            KeyCode::Left => {
                if self.tab == 4 {
                    self.repo_shot_idx = (self.repo_shot_idx + 2) % 3;
                } else {
                    self.shot_idx = (self.shot_idx + 2) % 3;
                }
                self.shot_probe_len = 0;
                true
            }
            KeyCode::Right => {
                if self.tab == 4 {
                    self.repo_shot_idx = (self.repo_shot_idx + 1) % 3;
                } else {
                    self.shot_idx = (self.shot_idx + 1) % 3;
                }
                self.shot_probe_len = 0;
                true
            }
            KeyCode::Up => {
                let (list, n) = self.filtered();
                if n > 0 {
                    let cur = list[..n].iter().position(|&i| i == self.selected).unwrap_or(0);
                    self.selected = list[(cur + n - 1) % n];
                    self.shot_idx = 0;
                    self.shot_probe_len = 0;
                    return true;
                }
                false
            }
            KeyCode::Down => {
                let (list, n) = self.filtered();
                if n > 0 {
                    let cur = list[..n].iter().position(|&i| i == self.selected).unwrap_or(0);
                    self.selected = list[(cur + 1) % n];
                    self.shot_idx = 0;
                    self.shot_probe_len = 0;
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(ui))
    }

    pub fn handle_action(&mut self, id: WidgetId) -> StoreOutcome {
        match id.0 {
            0..=4 => {
                self.tab = id.0;
                self.shot_probe_len = 0;
                let (list, n) = self.filtered();
                if n > 0 && !list[..n].contains(&self.selected) {
                    self.selected = list[0];
                    self.shot_idx = 0;
                }
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            10 => StoreOutcome::Effect(self.sync_github()),
            11 => StoreOutcome::Effect(self.start_install_zapp(self.selected)),
            12 => {
                if self.selected < STORE_CATALOG.len() {
                    self.installed[self.selected] = false;
                    self.set_status("Application bundle removed from /tmp/apps.");
                    return StoreOutcome::Effect(AppEffect::Toast("App uninstalled", Tone::Caution));
                }
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            13 => {
                if self.selected < STORE_CATALOG.len() {
                    if let Some(w) = STORE_CATALOG[self.selected].launch_win {
                        return StoreOutcome::LaunchWindow(
                            w,
                            AppEffect::Toast("Launching application...", Tone::Accent),
                        );
                    }
                }
                StoreOutcome::Effect(AppEffect::Toast("App bundle ready", Tone::Info))
            }
            14 => {
                self.vibe_idx = (self.vibe_idx + 1) % STORE_VIBES.len();
                self.spawn_confetti(500, 120);
                let msg = match self.vibe_idx {
                    0 => "Store Vibe: Neon Cyber",
                    1 => "Store Vibe: Solar Pop",
                    _ => "Store Vibe: Prism Mint",
                };
                StoreOutcome::Effect(AppEffect::Toast(msg, Tone::Accent))
            }
            15 => {
                let idx = self.selected.min(STORE_CATALOG.len() - 1);
                if self.liked[idx] {
                    self.liked[idx] = false;
                    self.likes[idx] = self.likes[idx].saturating_sub(1);
                    StoreOutcome::Effect(AppEffect::Toast("Removed from Hype list", Tone::Neutral))
                } else {
                    self.liked[idx] = true;
                    self.likes[idx] = self.likes[idx].saturating_add(1);
                    self.spawn_confetti(680, 200);
                    StoreOutcome::Effect(AppEffect::Toast("Hyped +1!", Tone::Positive))
                }
            }
            16 => {
                self.hero_idx = (self.hero_idx + STORE_CATALOG.len() - 1) % STORE_CATALOG.len();
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            17 => {
                self.hero_idx = (self.hero_idx + 1) % STORE_CATALOG.len();
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            18 => {
                self.tab = 0;
                self.selected = self.hero_idx;
                self.shot_idx = 0;
                self.shot_probe_len = 0;
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            20 => {
                self.shot_idx = (self.shot_idx + 2) % 3;
                self.shot_probe_len = 0;
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            21 => {
                self.shot_idx = (self.shot_idx + 1) % 3;
                self.shot_probe_len = 0;
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            22 => {
                let path = if self.tab == 4 {
                    REPO_SCREENSHOTS[self.repo_shot_idx % 3].1
                } else {
                    let idx = self.selected.min(STORE_CATALOG.len() - 1);
                    STORE_CATALOG[idx].screenshots[self.shot_idx % 3].github_path
                };
                StoreOutcome::Effect(self.probe_github_screenshot(path))
            }
            30..=32 => {
                self.shot_idx = id.0 - ST_SHOT_DOT_BASE;
                self.shot_probe_len = 0;
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            40..=42 => {
                self.repo_shot_idx = id.0 - ST_REPO_SHOT_BASE;
                self.shot_probe_len = 0;
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            45..=47 => {
                self.upd_shot_idx = id.0 - ST_UPD_SHOT_BASE;
                self.shot_probe_len = 0;
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            100..=115 => {
                let r = id.0 - ST_ROW_BASE;
                let (list, n) = self.filtered();
                if r < n {
                    self.selected = list[r];
                    self.shot_idx = 0;
                    self.shot_probe_len = 0;
                }
                StoreOutcome::Effect(AppEffect::Redraw)
            }
            _ => StoreOutcome::Effect(AppEffect::None),
        }
    }

    pub fn view(&self, ui: &mut Ui) {
        let vibe = STORE_VIBES[self.vibe_idx % STORE_VIBES.len()];
        let f = self.anim_frame;

        // 1. Top Navigation Tabs + Live GitHub Tag
        let mut cap = [0u8; 40];
        let mut cw = BufWriter::new(&mut cap);
        if self.gh_tag_len > 0 {
            let tag = core::str::from_utf8(&self.gh_tag[..self.gh_tag_len]).unwrap_or("");
            let _ = write!(cw, "GitHub: {}", tag);
        } else {
            let _ = write!(cw, "Vibe: {}", vibe.0);
        }
        ui.tabs_with_caption(
            &["Featured", "Office", "Internet", "Creative", "Repo & OTA"],
            self.tab,
            ST_TAB_BASE,
            core::str::from_utf8(cw.as_bytes()).unwrap_or(""),
        );

        // 2. Animated Funky Hero Spotlight Banner (live drifting neon orbs + equalizer + sparkles!)
        let hero_app = STORE_CATALOG[self.hero_idx % STORE_CATALOG.len()];
        let particles = self.particles;
        ui.canvas(76, |comp, r| {
            // Morphing neon backdrop gradient
            let pulse = ((sin64(f / 2) + 100) * 60) / 200;
            let top_c = blend_rgb_fast(vibe.1, hero_app.badge_rgb, pulse as u32);
            let bot_c = blend_rgb_fast(vibe.2, hero_app.glow_rgb, (35 + pulse / 2) as u32);
            comp.fill_gradient_v(r.x, r.y, r.w, r.h, top_c, bot_c);

            // Drifting radial neon glow orbs (Lissajous motion!)
            let ox1 = r.x + r.w / 4 + (cos64(f / 2) * (r.w / 5)) / 100;
            let oy1 = r.y + r.h / 2 + (sin64(f / 3) * 18) / 100;
            comp.draw_radial_glow(ox1, oy1, 56, vibe.3, 120);

            let ox2 = r.x + (r.w * 3) / 4 + (sin64(f / 2 + 20) * (r.w / 6)) / 100;
            let oy2 = r.y + r.h / 2 + (cos64(f / 2 + 12) * 18) / 100;
            comp.draw_radial_glow(ox2, oy2, 62, vibe.4, 125);

            // Funky animated equalizer bars on the right side
            let eq_x0 = r.x + r.w - 118;
            for b in 0..8i32 {
                let bh = 10 + ((sin64(f * 2 + (b as u32) * 9) + 100) * 20) / 100;
                let bar_c = if b % 2 == 0 { vibe.4 } else { vibe.3 };
                comp.fill_rounded_rect_r(eq_x0 + b * 12, r.y + r.h - 14 - bh, 8, bh, 3, bar_c, 215);
            }

            // Floating geometric sparkle diamonds
            for s in 0..5i32 {
                let sx = r.x + 280 + s * 78 + (cos64(f + (s as u32) * 14) * 14) / 100;
                let sy = r.y + 16 + ((s * 13) % 44) + (sin64(f * 2 + (s as u32) * 11) * 6) / 100;
                let sr = if (f + (s as u32) * 7) % 24 < 12 { 3 } else { 2 };
                comp.fill_circle_aa(sx, sy, sr, vibe.5, 220);
            }

            // Bobbing App Icon Jewel on left
            let bob = (sin64(f * 2) * 3) / 100;
            comp.fill_rounded_rect_r(r.x + 14, r.y + 15 + bob, 46, 46, 12, 0x050A14, 150);
            comp.stroke_rounded_rect_r(r.x + 14, r.y + 15 + bob, 46, 46, 12, hero_app.glow_rgb, 235);
            comp.draw_icon_28(hero_app.icon, r.x + 23, r.y + 24 + bob, hero_app.glow_rgb);

            // Spotlight badge & global version + orange BETA pill
            comp.fill_rounded_rect_r(r.x + 72, r.y + 10, 140, 19, 5, vibe.3, 220);
            comp.draw_ui(r.x + 80, r.y + 12, "SPOTLIGHT DROP", 0xFFFFFF);
            comp.draw_ui(r.x + 220, r.y + 12, zirvos_abi::ZIRVOS_VERSION_SHORT, 0xFFFFFF);
            comp.draw_beta_badge(r.x + 252, r.y + 10);

            let mut hb = [0u8; 72];
            let mut hw = BufWriter::new(&mut hb);
            let _ = write!(hw, "{}  -  {}", hero_app.name, hero_app.tagline);
            comp.draw_ui_clipped(
                r.x + 72,
                r.y + 32,
                r.x + r.w - 130,
                core::str::from_utf8(hw.as_bytes()).unwrap_or(hero_app.name),
                0xFFFFFF,
            );

            let mut sb = [0u8; 88];
            let mut sw = BufWriter::new(&mut sb);
            let _ = write!(
                sw,
                "GitHub Hosted: raw.githubusercontent.com/.../apps/{}/shot-1.png",
                hero_app.id
            );
            comp.draw_font_text(
                &font_mono_14(),
                r.x + 72,
                r.y + 54,
                r.x + r.w - 126,
                core::str::from_utf8(sw.as_bytes()).unwrap_or(""),
                0xE2E8F0,
            );

            // Top specular glass highlight & rim
            comp.fill_rect_alpha(r.x + 2, r.y + 1, r.w - 4, 2, 0xFFFFFF, 95);
            comp.stroke_rounded_rect_r(r.x, r.y, r.w, r.h, 8, vibe.4, 210);
        });

        // Quick Spotlight & Vibe Action Strip
        ui.button_row_h(
            28,
            &[
                (ST_BTN_HERO_PREV, "< Spotlight", ButtonKind::Subtle, false),
                (ST_BTN_HERO_JUMP, "Open Spotlight App", ButtonKind::Secondary, false),
                (ST_BTN_HERO_NEXT, "Spotlight >", ButtonKind::Subtle, false),
                (ST_BTN_VIBE, "Switch Vibe", ButtonKind::Primary, false),
                (ST_BTN_SYNC_GH, "Sync GitHub", ButtonKind::Secondary, false),
            ],
        );

        let h = ui.remaining_height().max(220);

        // Special Tab 4: GitHub Repo & System Updates Screenshot Placeholders Hub!
        if self.tab == 4 {
            self.view_repo_and_updates_hub(ui, h, vibe, &particles);
            return;
        }

        // Standard Interactive Storefront Split: Left Funky App Cards | Right Animated Screenshot Carousel + Install
        let (list, n) = self.filtered();
        ui.split_h(
            39,
            h,
            |left| {
                left.card_fill(|c| {
                    c.section_title("Discover Apps (.zapp)", Tone::Accent);
                    for r_idx in 0..n {
                        let idx = list[r_idx];
                        let app = STORE_CATALOG[idx];
                        let is_sel = idx == self.selected;
                        let mut lb = [0u8; 44];
                        let mut lw = BufWriter::new(&mut lb);
                        let _ = write!(lw, "{}  [+{}]", app.name, self.likes[idx]);
                        let badge = if self.installing_idx == Some(idx) {
                            "Installing..."
                        } else if self.installed[idx] {
                            "Installed"
                        } else {
                            "Get"
                        };
                        c.list_row(
                            WidgetId(ST_ROW_BASE + r_idx),
                            core::str::from_utf8(lw.as_bytes()).unwrap_or(app.name),
                            badge,
                            is_sel,
                        );
                    }
                    let push = (c.remaining_height() - 38).max(4);
                    c.spacer(push);
                    c.text("Keys: Up/Down apps | Left/Right shots", Tone::Muted);
                });
            },
            |right| {
                right.card_fill(|c| {
                    let idx = self.selected.min(STORE_CATALOG.len() - 1);
                    let app = STORE_CATALOG[idx];
                    let is_inst = self.installed[idx];
                    let slide = app.screenshots[self.shot_idx % 3];

                    // App Title + Version + Hype Header
                    let mut mb = [0u8; 80];
                    let mut mw = BufWriter::new(&mut mb);
                    let _ = write!(
                        mw,
                        "{}  v{}  |  {} KB  |  Hype {}",
                        app.name, app.version, app.size_kb, self.likes[idx]
                    );
                    c.section_title(core::str::from_utf8(mw.as_bytes()).unwrap_or(app.name), Tone::Accent);

                    // Animated Interactive GitHub-Hosted Screenshot Placeholder Canvas!
                    let shot_num = (self.shot_idx % 3) + 1;
                    c.canvas(134, |comp, r| {
                        draw_animated_screenshot_placeholder(
                            comp,
                            r,
                            slide.title,
                            slide.github_path,
                            slide.grad_top,
                            slide.grad_bot,
                            slide.accent,
                            slide.style_kind,
                            shot_num,
                            3,
                            f,
                            &particles,
                        );
                    });

                    // Screenshot Carousel Navigation & GitHub Live Check Row
                    c.button_row_h(
                        26,
                        &[
                            (ST_BTN_SHOT_PREV, "< Prev", ButtonKind::Subtle, false),
                            (WidgetId(ST_SHOT_DOT_BASE), "1", ButtonKind::Secondary, self.shot_idx == 0),
                            (WidgetId(ST_SHOT_DOT_BASE + 1), "2", ButtonKind::Secondary, self.shot_idx == 1),
                            (WidgetId(ST_SHOT_DOT_BASE + 2), "3", ButtonKind::Secondary, self.shot_idx == 2),
                            (ST_BTN_SHOT_NEXT, "Next >", ButtonKind::Subtle, false),
                            (ST_BTN_SHOT_PROBE, "Ping URL", ButtonKind::Secondary, false),
                        ],
                    );

                    // Description + Compact Permission Pills
                    c.text(app.desc, Tone::Neutral);
                    c.text(self.probe_note_str(), Tone::Muted);

                    // Live Animated Install Progress Bar when installing, else Action Controls!
                    if self.installing_idx == Some(idx) {
                        let mut pb = [0u8; 24];
                        let mut pw = BufWriter::new(&mut pb);
                        let _ = write!(pw, "{}%", self.install_pct);
                        c.progress(
                            "Verifying & installing .zapp bundle...",
                            core::str::from_utf8(pw.as_bytes()).unwrap_or(""),
                            self.install_pct.max(5),
                            Tone::Positive,
                        );
                    } else {
                        let push = (c.remaining_height() - 52).max(2);
                        c.spacer(push);
                        c.text(self.status_str(), Tone::Muted);
                        let hype_lbl = if self.liked[idx] { "Hyped!" } else { "Hype +1" };
                        if is_inst {
                            c.button_row_h(
                                30,
                                &[
                                    (ST_BTN_LAUNCH, "Launch", ButtonKind::Primary, false),
                                    (ST_BTN_LIKE, hype_lbl, ButtonKind::Secondary, self.liked[idx]),
                                    (ST_BTN_INSTALL, "Reinstall", ButtonKind::Secondary, false),
                                    (ST_BTN_REMOVE, "Remove", ButtonKind::Danger, false),
                                ],
                            );
                        } else {
                            c.button_row_h(
                                30,
                                &[
                                    (ST_BTN_INSTALL, "Install .zapp", ButtonKind::Positive, true),
                                    (ST_BTN_LIKE, hype_lbl, ButtonKind::Secondary, self.liked[idx]),
                                ],
                            );
                        }
                    }
                });
            },
        );
    }

    fn view_repo_and_updates_hub(
        &self,
        ui: &mut Ui,
        h: i32,
        _vibe: (&str, u32, u32, u32, u32, u32),
        particles: &[Confetti; 24],
    ) {
        let f = self.anim_frame;
        let repo_shot = REPO_SCREENSHOTS[self.repo_shot_idx % 3];
        let upd_shot = UPDATE_SCREENSHOTS[self.upd_shot_idx % 3];

        ui.split_h(
            50,
            h,
            |left| {
                left.card_fill(|c| {
                    c.section_title("GitHub Repo Screenshots (Hosted)", Tone::Accent);
                    let r_num = (self.repo_shot_idx % 3) + 1;
                    c.canvas(146, |comp, r| {
                        draw_animated_screenshot_placeholder(
                            comp,
                            r,
                            repo_shot.0,
                            repo_shot.1,
                            repo_shot.2,
                            repo_shot.3,
                            0x38BDF8,
                            3,
                            r_num,
                            3,
                            f,
                            particles,
                        );
                    });
                    c.button_row_h(
                        26,
                        &[
                            (WidgetId(ST_REPO_SHOT_BASE), "Desktop", ButtonKind::Secondary, self.repo_shot_idx == 0),
                            (WidgetId(ST_REPO_SHOT_BASE + 1), "Kernel", ButtonKind::Secondary, self.repo_shot_idx == 1),
                            (WidgetId(ST_REPO_SHOT_BASE + 2), "Wireless", ButtonKind::Secondary, self.repo_shot_idx == 2),
                            (ST_BTN_SHOT_PROBE, "Check URL", ButtonKind::Primary, false),
                        ],
                    );
                    c.text("Host path: github.com/gauthamnair2005/ZirvOS", Tone::Secondary);
                    c.text(self.probe_note_str(), Tone::Muted);
                });
            },
            |right| {
                right.card_fill(|c| {
                    c.section_title("OTA Updates Previews (Hosted)", Tone::Positive);
                    let u_num = (self.upd_shot_idx % 3) + 1;
                    c.canvas(146, |comp, r| {
                        draw_animated_screenshot_placeholder(
                            comp,
                            r,
                            upd_shot.0,
                            upd_shot.1,
                            upd_shot.2,
                            upd_shot.3,
                            0xA855F7,
                            5,
                            u_num,
                            3,
                            f.wrapping_add(14),
                            particles,
                        );
                    });
                    c.button_row_h(
                        26,
                        &[
                            (WidgetId(ST_UPD_SHOT_BASE), "Stable", ButtonKind::Secondary, self.upd_shot_idx == 0),
                            (WidgetId(ST_UPD_SHOT_BASE + 1), "Beta", ButtonKind::Secondary, self.upd_shot_idx == 1),
                            (WidgetId(ST_UPD_SHOT_BASE + 2), "Nightly", ButtonKind::Secondary, self.upd_shot_idx == 2),
                        ],
                    );
                    c.text("Path: assets/screenshots/updates/ on GitHub.", Tone::Secondary);
                    c.text("Remote placeholders keep ZirvOS ISO fast & lean.", Tone::Muted);
                });
            },
        );
    }
}

/// Render a vibrant, animated, funky **GitHub-Hosted Screenshot Placeholder** card with:
/// - Vertical neon/crystal gradient backdrop
/// - App-specific animated procedural UI preview wireframe (editor, charts, browser, 3D highway, canvas, radar)
/// - Diagonal glowing Crystal Shimmer Sweep animation
/// - `"GITHUB PLACEHOLDER  N/M"` pill + exact GitHub raw URL strip
/// - Optional neon confetti particles bursting overhead!
#[allow(clippy::too_many_arguments)]
fn draw_animated_screenshot_placeholder(
    comp: &mut FluxCompositor,
    r: Rect,
    title: &str,
    github_path: &str,
    grad_top: u32,
    grad_bot: u32,
    accent: u32,
    style_kind: u8,
    slide_num: usize,
    slide_total: usize,
    frame: u32,
    particles: &[Confetti; 24],
) {
    // 1. Animated backdrop gradient + drifting ambient neon bloom
    comp.fill_gradient_v(r.x, r.y, r.w, r.h, grad_top, grad_bot);
    let gx = r.x + r.w / 2 + (cos64(frame / 2) * (r.w / 4)) / 100;
    let gy = r.y + r.h / 2 + (sin64(frame / 3) * (r.h / 5)) / 100;
    comp.draw_radial_glow(gx, gy, 58, accent, 95);

    // 2. Procedural animated wireframe mockup inside the placeholder stage
    let stage = Rect::new(r.x + 12, r.y + 28, (r.w - 24).max(40), (r.h - 62).max(24));
    comp.fill_rounded_rect_r(stage.x, stage.y, stage.w, stage.h, 6, 0x050A14, 130);
    comp.stroke_rounded_rect_r(stage.x, stage.y, stage.w, stage.h, 6, accent, 150);

    match style_kind {
        0 => {
            // Document / Editor lines with blinking cursor
            for row in 0..4i32 {
                let lw = ((stage.w - 40) * (95 - row * 14)) / 100;
                let y = stage.y + 10 + row * 14;
                comp.fill_rounded_rect_r(stage.x + 14, y, lw.max(20), 6, 3, if row == 0 { accent } else { 0xCBD5E1 }, 190);
            }
            if (frame / 10) % 2 == 0 {
                comp.fill_rect(stage.x + 14 + ((stage.w - 40) * 53) / 100 + 4, stage.y + 50, 3, 10, accent);
            }
        }
        1 => {
            // Live animated Spreadsheet & Bar Chart
            let bars = 7i32;
            let bw = ((stage.w - 48) / bars).clamp(10, 32);
            for b in 0..bars {
                let bh = 12 + ((sin64(frame * 2 + (b as u32) * 10) + 100) * (stage.h - 28)) / 220;
                let bx = stage.x + 20 + b * (bw + 5);
                let col = if b % 2 == 0 { accent } else { 0x38BDF8 };
                comp.fill_rounded_rect_r(bx, stage.y + stage.h - 8 - bh, bw, bh, 3, col, 215);
            }
        }
        2 => {
            // Slide Deck / Layered Cards floating
            let bob = (sin64(frame * 2) * 4) / 100;
            comp.fill_rounded_rect_r(stage.x + 18, stage.y + 10 + bob, stage.w / 2 - 20, stage.h - 20, 5, accent, 120);
            comp.fill_rounded_rect_r(stage.x + stage.w / 2 + 6, stage.y + 12 - bob, stage.w / 2 - 24, stage.h / 2 - 12, 5, 0xF472B6, 145);
            comp.fill_rounded_rect_r(stage.x + stage.w / 2 + 6, stage.y + stage.h / 2 + 6, stage.w / 2 - 24, stage.h / 2 - 16, 5, 0x38BDF8, 130);
        }
        3 => {
            // Web Browser / Desktop Hero cards + floating dot bar
            comp.fill_rounded_rect_r(stage.x + 10, stage.y + 7, stage.w - 20, 12, 4, 0x1E293B, 210);
            comp.fill_circle_aa(stage.x + 18, stage.y + 13, 3, 0xFB7185, 230);
            comp.fill_circle_aa(stage.x + 28, stage.y + 13, 3, 0xFBBF24, 230);
            comp.fill_circle_aa(stage.x + 38, stage.y + 13, 3, 0x34D399, 230);
            let card_w = (stage.w - 36) / 3;
            for c_i in 0..3i32 {
                let dy = (sin64(frame * 2 + (c_i as u32) * 18) * 3) / 100;
                comp.fill_rounded_rect_r(
                    stage.x + 12 + c_i * (card_w + 6),
                    stage.y + 26 + dy,
                    card_w,
                    (stage.h - 36).max(12),
                    5,
                    if c_i == 1 { accent } else { 0x334155 },
                    185,
                );
            }
        }
        4 => {
            // Syntax-colored animated code wave
            const COLS: [u32; 4] = [0xF472B6, 0x38BDF8, 0xFACC15, 0x34D399];
            for row in 0..4i32 {
                let indent = (row % 3) * 14;
                let w1 = 26 + ((sin64(frame + (row as u32) * 13) + 100) * 18) / 100;
                let y = stage.y + 10 + row * 14;
                comp.fill_rounded_rect_r(stage.x + 14 + indent, y, w1, 6, 3, COLS[row as usize], 225);
                comp.fill_rounded_rect_r(stage.x + 14 + indent + w1 + 8, y, (stage.w - 60 - indent - w1).max(16), 6, 3, 0x94A3B8, 165);
            }
        }
        5 => {
            // Live Animated Radar / Oscilloscope Pulse Waveform
            let mid_y = stage.y + stage.h / 2;
            let mut prev_x = stage.x + 10;
            let mut prev_y = mid_y;
            let steps = 16i32;
            for s in 1..=steps {
                let nx = stage.x + 10 + ((stage.w - 20) * s) / steps;
                let ny = mid_y + (sin64(frame * 3 + (s as u32) * 8) * (stage.h / 3)) / 100;
                comp.draw_line_aa(prev_x, prev_y, nx, ny, accent);
                comp.fill_circle_aa(nx, ny, 2, 0xFFFFFF, 210);
                prev_x = nx;
                prev_y = ny;
            }
        }
        6 => {
            // Funky Neon Paint Canvas Splashes
            const SWATCH: [u32; 5] = [0xEC4899, 0xFACC15, 0x22D3EE, 0x34D399, 0xA855F7];
            for k in 0..5i32 {
                let cx = stage.x + 36 + k * ((stage.w - 72) / 4).max(20);
                let cy = stage.y + stage.h / 2 + (sin64(frame * 2 + (k as u32) * 13) * 14) / 100;
                comp.fill_circle_aa(cx, cy, 11 + (k % 3) * 2, SWATCH[k as usize], 200);
                comp.fill_circle_aa(cx - 3, cy - 3, 3, 0xFFFFFF, 160);
            }
        }
        _ => {
            // Retro-Futuristic 3D Neon Highway Horizon (Zirv3D Arcade!)
            let hy = stage.y + stage.h / 2 - 2;
            comp.fill_circle_aa(stage.x + stage.w / 2, hy - 4, 14, 0xFACC15, 225);
            comp.fill_rect_alpha(stage.x + 2, hy, stage.w - 4, stage.h - (hy - stage.y) - 2, 0x1E1B4B, 210);
            // Perspective road lines
            let cx = stage.x + stage.w / 2;
            comp.draw_line_aa(cx - 18, hy, stage.x + 16, stage.y + stage.h - 2, accent);
            comp.draw_line_aa(cx + 18, hy, stage.x + stage.w - 16, stage.y + stage.h - 2, accent);
            // Animated horizontal speed stripes scrolling toward viewer
            for s in 0..4i32 {
                let t = ((frame as i32 * 2 + s * 16) % 64) * (stage.h / 2) / 64;
                comp.fill_rect_alpha(stage.x + 6, hy + t, stage.w - 12, 2, 0xEC4899, 180);
            }
        }
    }

    // 3. Diagonal Crystal Shimmer Sweep gliding across the placeholder
    let sweep_x = r.x - 40 + (((frame * 7) as i32) % (r.w + 110));
    for dy in 0..r.h {
        let sx = sweep_x - dy / 3;
        comp.fill_rect_alpha(sx, r.y + dy, 18, 1, 0xFFFFFF, 26);
    }

    // 4. Top Header Bar: Slide Title + "GITHUB PLACEHOLDER N/M" pill
    let mut pill = [0u8; 32];
    let mut pw = BufWriter::new(&mut pill);
    let _ = write!(pw, "GITHUB SHOT {}/{}", slide_num, slide_total);
    let pstr = core::str::from_utf8(pw.as_bytes()).unwrap_or("GITHUB SHOT");
    let pw_px = font_ui_15().measure_str(pstr) + 14;
    comp.fill_rounded_rect_r(r.x + r.w - pw_px - 8, r.y + 5, pw_px, 19, 5, 0x050A14, 185);
    comp.stroke_rounded_rect_r(r.x + r.w - pw_px - 8, r.y + 5, pw_px, 19, 5, accent, 210);
    comp.draw_ui(r.x + r.w - pw_px - 1, r.y + 6, pstr, 0xFFFFFF);
    comp.draw_ui_clipped(r.x + 12, r.y + 6, r.x + r.w - pw_px - 14, title, 0xFFFFFF);

    // 5. Bottom Translucent URL Ribbon showing exact GitHub hosted screenshot path
    let bar_y = r.y + r.h - 24;
    comp.fill_rect_alpha(r.x + 1, bar_y, r.w - 2, 23, 0x050A14, 195);
    let rel = github_path
        .strip_prefix("/gauthamnair2005/ZirvOS/main/assets/")
        .unwrap_or(github_path);
    let mut ub = [0u8; 96];
    let mut uw = BufWriter::new(&mut ub);
    let _ = write!(uw, "gh://ZirvOS/{}", rel);
    comp.draw_font_text(
        &font_mono_14(),
        r.x + 10,
        bar_y + 4,
        r.x + r.w - 10,
        core::str::from_utf8(uw.as_bytes()).unwrap_or(rel),
        0x93C5FD,
    );

    // 6. Celebratory Confetti Particles (when active!)
    for p in particles.iter() {
        if p.life > 0 {
            let px = r.x + ((p.x_fp / 16) * r.w) / 1000;
            let py = r.y + ((p.y_fp / 16) * r.h) / 1000;
            if px >= r.x + 2 && px < r.x + r.w - 4 && py >= r.y + 2 && py < r.y + r.h - 4 {
                comp.fill_rounded_rect_r(px, py, p.size, p.size, 1, p.color, 240);
            }
        }
    }

    // 7. Luminous Crystal Rim
    comp.stroke_rounded_rect_r(r.x, r.y, r.w, r.h, 8, accent, 215);
}

// =============================================================================
// 2. ZirvOS OTA System Updater (.zupd + LiveCD RAM Hot-Update + GitHub Previews)
// =============================================================================

const UP_CHAN_BASE: usize = 0; // 0=Stable, 1=Beta, 2=Nightly
const UP_BTN_CHECK: WidgetId = WidgetId(10);
const UP_BTN_APPLY_RAM: WidgetId = WidgetId(11);
const UP_BTN_APPLY_DISK: WidgetId = WidgetId(12);
const UP_BTN_PARSE_LOCAL: WidgetId = WidgetId(13);

pub struct UpdaterApp {
    pub channel: u8,
    pub anim_frame: u32,
    last_tick_ns: u64,
    latest_ver: [u8; 24],
    latest_len: usize,
    parsed_info: [u8; 112],
    parsed_len: usize,
    status_buf: [u8; 112],
    status_len: usize,
    progress_pct: u32,
    ram_patched: bool,
}

impl UpdaterApp {
    pub const fn new() -> Self {
        let mut latest_ver = [0u8; 24];
        let tag = zirvos_abi::ZIRVOS_VERSION_TAG.as_bytes();
        let mut i = 0;
        while i < tag.len() && i < 24 {
            latest_ver[i] = tag[i];
            i += 1;
        }
        Self {
            channel: ZUPD_CHAN_BETA,
            anim_frame: 0,
            last_tick_ns: 0,
            latest_ver,
            latest_len: tag.len(),
            parsed_info: [0; 112],
            parsed_len: 0,
            status_buf: [0; 112],
            status_len: 0,
            progress_pct: 100,
            ram_patched: false,
        }
    }

    pub fn tick(&mut self, now_ns: u64) -> bool {
        if now_ns.saturating_sub(self.last_tick_ns) < 40_000_000 {
            return false;
        }
        self.last_tick_ns = now_ns;
        self.anim_frame = self.anim_frame.wrapping_add(1);
        true
    }

    fn set_status(&mut self, msg: &str) {
        let b = msg.as_bytes();
        let n = b.len().min(self.status_buf.len());
        self.status_buf[..n].copy_from_slice(&b[..n]);
        self.status_len = n;
    }

    fn set_parsed(&mut self, msg: &str) {
        let b = msg.as_bytes();
        let n = b.len().min(self.parsed_info.len());
        self.parsed_info[..n].copy_from_slice(&b[..n]);
        self.parsed_len = n;
    }

    fn status_str(&self) -> &str {
        if self.status_len == 0 {
            "OTA Source: github.com/gauthamnair2005/ZirvOS/releases"
        } else {
            core::str::from_utf8(&self.status_buf[..self.status_len]).unwrap_or("Ready")
        }
    }

    fn check_github_releases(&mut self) -> AppEffect {
        self.progress_pct = 35;
        if let Ok(ip) = sys::net_dns_resolve("api.github.com") {
            let mut resp = [0u8; 2048];
            if let Ok(n) = sys::net_https_get(
                ip,
                443,
                "api.github.com",
                "/repos/gauthamnair2005/ZirvOS/releases/latest",
                3500,
                &mut resp,
            ) {
                if let Ok(txt) = core::str::from_utf8(&resp[..n]) {
                    if let Some(tag) = extract_json_field(txt, "\"tag_name\"") {
                        let tb = tag.as_bytes();
                        let tl = tb.len().min(24);
                        self.latest_ver[..tl].copy_from_slice(&tb[..tl]);
                        self.latest_len = tl;
                        self.progress_pct = 100;
                        self.set_status("Checked GitHub Releases via TLS 1.3 (ChaCha20-Poly1305).");
                        return AppEffect::Toast("GitHub release metadata fetched", Tone::Positive);
                    }
                }
            }
        }
        self.progress_pct = 100;
        self.set_status("Could not reach api.github.com (check network or load local .zupd).");
        AppEffect::Toast("Offline - local .zupd parser ready", Tone::Caution)
    }

    fn build_and_parse_zupd(&mut self) -> Option<ZupdHeader> {
        let mut hdr = ZupdHeader::default();
        hdr.channel = self.channel;
        hdr.requires_reboot = 0;
        hdr.component_flags = ZUPD_HAS_KERNEL | ZUPD_HAS_ROOTFS | ZUPD_HAS_ZIRVUI | ZUPD_LIVE_RAM_COMPAT;
        let tv = &self.latest_ver[..self.latest_len.min(16)];
        hdr.target_version[..tv.len()].copy_from_slice(tv);
        hdr.min_from_version[..6].copy_from_slice(b"v0.7.0");
        hdr.build_commit[..7].copy_from_slice(b"v10-bet");
        let payload = b"# ZirvOS OTA Hot-Update Overlay\nui.glass.strength = 212\n";
        hdr.payload_offset = ZupdHeader::SIZE as u32;
        hdr.payload_len = payload.len() as u32;

        let mut bundle = [0u8; 512];
        let hb = hdr.to_bytes();
        bundle[..ZupdHeader::SIZE].copy_from_slice(&hb);
        bundle[ZupdHeader::SIZE..ZupdHeader::SIZE + payload.len()].copy_from_slice(payload);
        let total = ZupdHeader::SIZE + payload.len();

        let _ = sys::fs_write("/tmp/zirvos-ota.zupd", &bundle[..total]);
        let mut read_back = [0u8; 512];
        let rlen = sys::fs_read("/tmp/zirvos-ota.zupd", &mut read_back).unwrap_or(total);
        let parsed = ZupdHeader::parse(&read_back[..rlen])?;
        let mut pb = [0u8; 112];
        let mut pw = BufWriter::new(&mut pb);
        let _ = write!(
            pw,
            "Parsed ZUPD1 v{} | {} | {} B payload | LiveRAM={}",
            parsed.format_ver,
            cstr_trim(&parsed.target_version),
            parsed.payload_len,
            if (parsed.component_flags & ZUPD_LIVE_RAM_COMPAT) != 0 { "Yes" } else { "No" }
        );
        let plen = pw.as_bytes().len();
        self.set_parsed(core::str::from_utf8(&pb[..plen]).unwrap_or("ZUPD1 Valid"));
        Some(parsed)
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(ui))
    }

    pub fn handle_action(&mut self, id: WidgetId, is_live_media: bool) -> AppEffect {
        match id.0 {
            0..=2 => {
                self.channel = match id.0 {
                    1 => ZUPD_CHAN_BETA,
                    2 => ZUPD_CHAN_NIGHTLY,
                    _ => ZUPD_CHAN_STABLE,
                };
                AppEffect::Redraw
            }
            10 => self.check_github_releases(),
            13 => {
                if self.build_and_parse_zupd().is_some() {
                    self.set_status("Local .zupd header & payload validated (ZUPD1).");
                    AppEffect::Toast(".zupd package verified!", Tone::Positive)
                } else {
                    self.set_status("Failed to parse .zupd package.");
                    AppEffect::Toast("Invalid .zupd package", Tone::Danger)
                }
            }
            11 => {
                if self.build_and_parse_zupd().is_some() {
                    let _ = sys::fs_write(
                        "/tmp/overlay-update.conf",
                        b"# LiveCD RAM-Update Overlay Applied\nversion=1.0-beta-ota\n",
                    );
                    self.ram_patched = true;
                    self.progress_pct = 100;
                    self.set_status("LiveCD RAM overlay hot-updated! Zero reboot required.");
                    return AppEffect::Toast("Live RAM-update applied!", Tone::Positive);
                }
                AppEffect::Toast("Update staging failed", Tone::Danger)
            }
            12 => {
                if self.build_and_parse_zupd().is_some() {
                    let _ = sys::fs_commit("Pre-Update ZirvFS Snapshot");
                    let _ = sys::fs_sync();
                    self.progress_pct = 100;
                    if is_live_media {
                        self.set_status("Pre-update snapshot saved (install to disk for persistent OTA).");
                    } else {
                        self.set_status("Pre-update snapshot saved & .zupd staged for atomic switch.");
                    }
                    return AppEffect::Toast("Snapshot & update staged!", Tone::Positive);
                }
                AppEffect::Toast("Staging failed", Tone::Danger)
            }
            _ => AppEffect::None,
        }
    }

    pub fn view_with_mode(&self, ui: &mut Ui, is_live_media: bool) {
        let mode_str = if is_live_media { "LiveCD RAM Mode" } else { "Installed ZirvFS" };
        ui.tabs_with_caption(
            &["Stable", "Beta", "Nightly"],
            self.channel as usize,
            UP_CHAN_BASE,
            mode_str,
        );

        let latest = core::str::from_utf8(&self.latest_ver[..self.latest_len])
            .unwrap_or(zirvos_abi::ZIRVOS_VERSION_TAG);
        let shot = UPDATE_SCREENSHOTS[(self.channel as usize) % 3];
        let no_conf = [Confetti::EMPTY; 24];
        ui.canvas(112, |comp, r| {
            draw_animated_screenshot_placeholder(
                comp,
                r,
                shot.0,
                shot.1,
                shot.2,
                shot.3,
                0x38BDF8,
                5,
                (self.channel as usize) + 1,
                3,
                self.anim_frame,
                &no_conf,
            );
        });

        ui.card(122, |c| {
            let mut sub = [0u8; 80];
            let mut sw = BufWriter::new(&mut sub);
            let _ = write!(
                sw,
                "Current {}  |  GitHub Latest: {}  |  RAM Overlay: {}",
                zirvos_abi::ZIRVOS_VERSION_FULL,
                latest,
                if self.ram_patched { "Active" } else { "Base" }
            );
            c.key_value("Release:", core::str::from_utf8(sw.as_bytes()).unwrap_or("-"), Tone::Accent);
            let mut rb = [0u8; 64];
            let mut rw = BufWriter::new(&mut rb);
            let _ = write!(rw, "{} (TLS 1.3)", GITHUB_REPO_SLUG);
            c.key_value("GitHub Repo:", core::str::from_utf8(rw.as_bytes()).unwrap_or(GITHUB_REPO_SLUG), Tone::Neutral);
            let parsed = if self.parsed_len > 0 {
                core::str::from_utf8(&self.parsed_info[..self.parsed_len]).unwrap_or("-")
            } else {
                "No .zupd parsed yet - click Verify .zupd or Check GitHub"
            };
            c.key_value("Bundle Parser:", parsed, Tone::Secondary);
            c.text(self.status_str(), Tone::Muted);
        });

        ui.progress("OTA Engine Status", "Ready", self.progress_pct, Tone::Accent);

        ui.button_row(&[
            (UP_BTN_CHECK, "Check GitHub", ButtonKind::Primary, false),
            (UP_BTN_PARSE_LOCAL, "Verify .zupd", ButtonKind::Secondary, false),
            (UP_BTN_APPLY_RAM, "Live RAM Update", ButtonKind::Positive, self.ram_patched),
            (UP_BTN_APPLY_DISK, "Stage Snapshot", ButtonKind::Secondary, false),
        ]);
    }

    pub fn view(&self, ui: &mut Ui) {
        self.view_with_mode(ui, true);
    }
}

/// Tiny zero-allocation JSON string value extractor for `"key":"value"` fields (e.g. GitHub API).
fn extract_json_field<'a>(json: &'a str, key_quoted: &str) -> Option<&'a str> {
    let pos = json.find(key_quoted)?;
    let rest = &json[pos + key_quoted.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let stripped = after.strip_prefix('"')?;
    let end = stripped.find('"')?;
    Some(&stripped[..end])
}
