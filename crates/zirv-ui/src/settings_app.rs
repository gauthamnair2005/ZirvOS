//! **Settings** — Centralized, Novice-Friendly System Settings built 100% on **ZirvSDK**.
//!
//! Covers Personalize, Display, Sound, Network, Devices, and About using a single declarative
//! `view()` definition for both hit-testing and rendering. All terminology is calm and everyday.

use crate::apps::NetUiApp;
use core::fmt::Write;
use zirv_sdk::{
    ButtonKind, IconId, Rect, ThemeMode, Tone, Ui, UiStyleSpec, WidgetId, ACCENT_PRESETS,
    WALLPAPER_PRESETS,
};
use zirv_shell::{cstr_trim, BufWriter};
use zirvos_abi::{AudioInfo, DeviceRecord, DiskRecord, DisplayMode, GpuInfo, NetInfo, SysInfo};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Personalize = 0,
    Display = 1,
    Sound = 2,
    Network = 3,
    Devices = 4,
    About = 5,
}

pub const SETTINGS_NAV: [(IconId, &str); 6] = [
    (IconId::Launcher, "Personalize"),
    (IconId::Display, "Display"),
    (IconId::SysMon, "Sound"),
    (IconId::Network, "Network"),
    (IconId::Hardware, "Devices"),
    (IconId::Clock, "About"),
];

pub const SOUND_PRESETS: [u8; 4] = [25, 50, 75, 100];
pub const HZ_OPTS: [u32; 4] = [60, 75, 120, 144];
pub const BRIGHT_OPTS: [u32; 4] = [40, 60, 80, 100];

// Stable WidgetId ranges for Settings
pub const ID_NAV_BASE: usize = 0;       // 0..=5
pub const ID_DARK_MODE: usize = 10;
pub const ID_LIGHT_MODE: usize = 11;
pub const ID_ACCENT_BASE: usize = 20;   // 20..=25
pub const ID_GLASS_TOGGLE: usize = 30;
pub const ID_RELOAD_THEME: usize = 31;
pub const ID_MODE_BASE: usize = 40;     // 40..=47
pub const ID_HZ_BASE: usize = 50;       // 50..=53
pub const ID_BRIGHT_BASE: usize = 60;   // 60..=63
pub const ID_VSYNC_TOGGLE: usize = 70;
pub const ID_SOUND_BASE: usize = 80;    // 80..=87
pub const ID_NET_BASE: usize = 90;      // 90..=91
pub const ID_WALLPAPER_BASE: usize = 100; // 100..=108

/// Read-only snapshot passed into `view_settings` so Settings stays purely declarative.
pub struct SettingsViewData<'a> {
    pub tab: SettingsTab,
    pub theme_mode: ThemeMode,
    pub accent_idx: usize,
    pub wallpaper_idx: usize,
    pub style: UiStyleSpec,
    pub sys: &'a SysInfo,
    pub gpu: &'a GpuInfo,
    pub audio: &'a AudioInfo,
    pub net: &'a NetInfo,
    pub net_ui: &'a NetUiApp,
    pub modes: &'a [DisplayMode],
    pub mode_count: usize,
    pub disks: &'a [DiskRecord],
    pub disk_count: usize,
    pub devices: &'a [DeviceRecord],
    pub device_count: usize,
}

pub fn hit_test_settings(
    data: &SettingsViewData,
    rect: Rect,
    px: i32,
    py: i32,
) -> Option<WidgetId> {
    Ui::hit_test(&data.style, rect, px, py, |ui| view_settings(data, ui))
}

pub fn view_settings(data: &SettingsViewData, ui: &mut Ui) {
    let h = ui.remaining_height().max(320);
    ui.split_fixed_left(
        162,
        h,
        |left| {
            left.card_fill(|c| {
                c.sidebar_nav(&SETTINGS_NAV, data.tab as usize, ID_NAV_BASE);
            });
        },
        |right| match data.tab {
            SettingsTab::Personalize => view_personalize(data, right),
            SettingsTab::Display => view_display(data, right),
            SettingsTab::Sound => view_sound(data, right),
            SettingsTab::Network => {
                right.page_header("Internet & Network", "Check your connection or reconnect anytime.");
                data.net_ui.view(data.net, right, ID_NET_BASE);
            }
            SettingsTab::Devices => view_devices(data, right),
            SettingsTab::About => view_about(data, right),
        },
    );
}

fn view_personalize(data: &SettingsViewData, ui: &mut Ui) {
    ui.page_header(
        "Personalize",
        "Choose your wallpaper, theme mode, accent color, and glass effects.",
    );

    let is_dark = data.theme_mode == ThemeMode::Dark;
    ui.button_row_h(
        32,
        &[
            (WidgetId(ID_DARK_MODE), "Dark Mode", ButtonKind::Secondary, is_dark),
            (WidgetId(ID_LIGHT_MODE), "Light Mode", ButtonKind::Secondary, !is_dark),
        ],
    );

    ui.section_title("Wallpaper", Tone::Secondary);
    ui.wallpaper_grid(ID_WALLPAPER_BASE, data.wallpaper_idx, 3);

    ui.section_title("Accent Color", Tone::Secondary);
    ui.accent_swatch_grid(ID_ACCENT_BASE, data.accent_idx, 3);

    ui.section_title("Visual Effects", Tone::Secondary);
    let hw_ok = data.gpu.transparency_supported != 0;
    let glass_on = hw_ok && data.gpu.transparency_enabled != 0;
    let glass_lbl = if !hw_ok {
        "Crystal Glass: Unavailable"
    } else if glass_on {
        "Crystal Glass: On"
    } else {
        "Crystal Glass: Off"
    };
    ui.button_row(&[
        (WidgetId(ID_GLASS_TOGGLE), glass_lbl, ButtonKind::Secondary, glass_on),
        (WidgetId(ID_RELOAD_THEME), "Reload Theme File", ButtonKind::Subtle, false),
    ]);

    ui.card_tone(58, Tone::Accent, |c| {
        let mut buf = [0u8; 96];
        let mut bw = BufWriter::new(&mut buf);
        let wp_name = WALLPAPER_PRESETS[data.wallpaper_idx % WALLPAPER_PRESETS.len()].name;
        let _ = write!(
            bw,
            "{}  |  {}  |  {} Accent",
            if is_dark { "Dark Mode" } else { "Light Mode" },
            wp_name,
            ACCENT_PRESETS[data.accent_idx % ACCENT_PRESETS.len()].name
        );
        c.text(core::str::from_utf8(bw.as_bytes()).unwrap_or(""), Tone::Neutral);
        let src = if data.style.loaded_from_file {
            "Governed by /etc/ui/theme.conf  |  Alt+L Theme  |  Alt+W Wallpaper"
        } else {
            "Shortcuts: Alt+L Light/Dark  |  Alt+W Next Wallpaper"
        };
        c.text(src, Tone::Muted);
    });
}

fn view_display(data: &SettingsViewData, ui: &mut Ui) {
    let g = data.gpu;
    let mut sub = [0u8; 72];
    let mut sw = BufWriter::new(&mut sub);
    let _ = write!(
        sw,
        "Current: {} x {}  |  {} Hz  |  Brightness {}%",
        g.width, g.height, g.refresh_hz, g.brightness_pct
    );
    ui.page_header("Display & Brightness", core::str::from_utf8(sw.as_bytes()).unwrap_or(""));

    ui.section_title("Screen Size", Tone::Secondary);
    let mut m_bufs = [[0u8; 16]; 6];
    let mut m_lens = [0usize; 6];
    let cnt = data.mode_count.min(6);
    for i in 0..cnt {
        let m = data.modes[i];
        let mut bw = BufWriter::new(&mut m_bufs[i]);
        let _ = write!(bw, "{} x {}", m.width, m.height);
        m_lens[i] = bw.as_bytes().len();
    }
    let mut chips: [(WidgetId, &str, bool); 6] = [(WidgetId(0), "", false); 6];
    for i in 0..cnt {
        let m = data.modes[i];
        let s = core::str::from_utf8(&m_bufs[i][..m_lens[i]]).unwrap_or("");
        chips[i] = (WidgetId(ID_MODE_BASE + i), s, m.width == g.width && m.height == g.height);
    }
    if cnt > 0 {
        ui.chip_grid(&chips[..cnt], 3, Tone::Accent);
    }
    ui.space_sm();

    ui.section_title("Motion Smoothness", Tone::Secondary);
    let hz_chips = [
        (WidgetId(ID_HZ_BASE), "60 Hz", g.refresh_hz == 60),
        (WidgetId(ID_HZ_BASE + 1), "75 Hz", g.refresh_hz == 75),
        (WidgetId(ID_HZ_BASE + 2), "120 Hz", g.refresh_hz == 120),
        (WidgetId(ID_HZ_BASE + 3), "144 Hz", g.refresh_hz == 144),
    ];
    ui.chip_grid(&hz_chips, 4, Tone::Accent);
    ui.space_sm();

    ui.section_title("Screen Brightness", Tone::Secondary);
    let br_chips = [
        (WidgetId(ID_BRIGHT_BASE), "40%", g.brightness_pct == 40),
        (WidgetId(ID_BRIGHT_BASE + 1), "60%", g.brightness_pct == 60),
        (WidgetId(ID_BRIGHT_BASE + 2), "80%", g.brightness_pct == 80),
        (WidgetId(ID_BRIGHT_BASE + 3), "100%", g.brightness_pct == 100),
    ];
    ui.chip_grid(&br_chips, 4, Tone::Positive);
    ui.space_sm();

    let vs_on = g.vsync_enabled != 0;
    ui.toggle_button(
        WidgetId(ID_VSYNC_TOGGLE),
        if vs_on { "Smooth Sync: On" } else { "Smooth Sync: Off" },
        vs_on,
        210,
    );

    ui.card(58, |c| {
        let mut ab = [0u8; 72];
        let mut aw = BufWriter::new(&mut ab);
        let _ = write!(aw, "Graphics: {}  |  Ready", cstr_trim(&g.adapter_name));
        c.text(core::str::from_utf8(aw.as_bytes()).unwrap_or("Graphics Ready"), Tone::Neutral);
        c.text("Display settings apply immediately across all open apps.", Tone::Muted);
    });
}

fn view_sound(data: &SettingsViewData, ui: &mut Ui) {
    let a = data.audio;
    let present = a.present != 0;
    let muted = a.muted != 0;

    ui.page_header("Sound", "Speaker output and master volume controls.");

    let dev_name = if present { cstr_trim(&a.device_name) } else { "No speakers detected" };
    ui.status_banner(
        dev_name,
        if !present {
            "Connect speakers or headphones to hear system audio."
        } else if muted {
            "Audio is currently muted."
        } else {
            "Audio output is ready."
        },
        if present && !muted { Tone::Positive } else { Tone::Muted },
    );

    let mut vb = [0u8; 16];
    let mut vw = BufWriter::new(&mut vb);
    if muted {
        let _ = write!(vw, "Muted");
    } else {
        let _ = write!(vw, "{}%", a.volume_pct);
    }
    ui.progress(
        "Master Volume",
        core::str::from_utf8(vw.as_bytes()).unwrap_or(""),
        (a.volume_pct as u32).max(1),
        if muted { Tone::Muted } else { Tone::Accent },
    );

    ui.button_row(&[
        (WidgetId(ID_SOUND_BASE), "Volume -", ButtonKind::Secondary, false),
        (WidgetId(ID_SOUND_BASE + 1), "Volume +", ButtonKind::Secondary, false),
        (WidgetId(ID_SOUND_BASE + 2), if muted { "Unmute" } else { "Mute" }, ButtonKind::Secondary, muted),
        (WidgetId(ID_SOUND_BASE + 3), "Test Sound", ButtonKind::Primary, false),
    ]);

    ui.section_title("Quick Levels", Tone::Secondary);
    let q_chips = [
        (WidgetId(ID_SOUND_BASE + 4), "25%", !muted && a.volume_pct == 25),
        (WidgetId(ID_SOUND_BASE + 5), "50%", !muted && a.volume_pct == 50),
        (WidgetId(ID_SOUND_BASE + 6), "75%", !muted && a.volume_pct == 75),
        (WidgetId(ID_SOUND_BASE + 7), "100%", !muted && a.volume_pct == 100),
    ];
    ui.chip_grid(&q_chips, 4, Tone::Accent);
}

fn view_devices(data: &SettingsViewData, ui: &mut Ui) {
    ui.page_header("Connected Devices", "Storage drives, keyboard, mouse, and built-in hardware.");

    ui.card(130, |c| {
        c.section_title("Drives & Storage", Tone::Caution);
        for i in 0..data.disk_count.min(4) {
            let d = &data.disks[i];
            let mut buf = [0u8; 80];
            let mut bw = BufWriter::new(&mut buf);
            let _ = write!(
                bw,
                "Drive {}  -  {}  ({} MB)",
                d.index + 1,
                cstr_trim(&d.model),
                d.capacity_bytes / (1024 * 1024)
            );
            c.text(core::str::from_utf8(bw.as_bytes()).unwrap_or(""), Tone::Neutral);
        }
        if data.disk_count == 0 {
            c.text("Running from live system image.", Tone::Muted);
        }
    });

    ui.card_fill(|c| {
        c.section_title("Input & Hardware", Tone::Accent);
        c.text("Keyboard & Mouse  -  Ready", Tone::Positive);
        for i in 0..data.device_count.min(6) {
            let d = &data.devices[i];
            let mut buf = [0u8; 80];
            let mut bw = BufWriter::new(&mut buf);
            let _ = write!(bw, "{}  ({})", cstr_trim(&d.class_name), cstr_trim(&d.vendor_name));
            c.text(core::str::from_utf8(bw.as_bytes()).unwrap_or(""), Tone::Secondary);
        }
    });
}

fn view_about(data: &SettingsViewData, ui: &mut Ui) {
    let total_mb = (data.sys.total_ram_bytes / (1024 * 1024)).max(1);
    let total_gb_t = (total_mb * 10) / 1024;
    let connected = data.net.present != 0 && data.net.link_up != 0 && data.net.ip != [0; 4];

    ui.page_header("About This Computer", "Simple overview of your ZirvOS system.");

    ui.card_fill(|c| {
        c.canvas(54, |comp, r| {
            let pal = comp.palette();
            comp.draw_zirvos_mark(r.x, r.y + 2, 46, pal.accent, false);
            comp.draw_ui(r.x + 60, r.y + 8, "ZirvOS Workstation", pal.accent);
            comp.draw_ui_clipped(
                r.x + 60,
                r.y + 28,
                r.x + r.w,
                "Clean, fast, and secure pure-Rust desktop operating system.",
                pal.text_muted,
            );
        });
        c.divider();

        c.key_value("System:", "ZirvOS 0.7", Tone::Neutral);

        let mut b1 = [0u8; 40];
        let mut w1 = BufWriter::new(&mut b1);
        let _ = write!(w1, "{} processor cores", data.sys.cpus_online);
        c.key_value("Processor:", core::str::from_utf8(w1.as_bytes()).unwrap_or("-"), Tone::Neutral);

        let mut b2 = [0u8; 40];
        let mut w2 = BufWriter::new(&mut b2);
        let _ = write!(w2, "{}.{} GB", total_gb_t / 10, total_gb_t % 10);
        c.key_value("Memory:", core::str::from_utf8(w2.as_bytes()).unwrap_or("-"), Tone::Neutral);

        let mut b3 = [0u8; 40];
        let mut w3 = BufWriter::new(&mut b3);
        let _ = write!(w3, "{} x {} ({} Hz)", data.gpu.width, data.gpu.height, data.gpu.refresh_hz);
        c.key_value("Display:", core::str::from_utf8(w3.as_bytes()).unwrap_or("-"), Tone::Neutral);

        let mut b4 = [0u8; 40];
        let mut w4 = BufWriter::new(&mut b4);
        let _ = write!(w4, "{} drive(s) connected", data.sys.disk_count);
        c.key_value("Storage:", core::str::from_utf8(w4.as_bytes()).unwrap_or("-"), Tone::Neutral);

        c.key_value(
            "Internet:",
            if connected { "Connected" } else { "Not Connected" },
            if connected { Tone::Positive } else { Tone::Muted },
        );

        c.key_value(
            "UI Language:",
            if data.style.loaded_from_file {
                "Crystal Glass (Theme File Active)"
            } else {
                "Crystal Glass (Centralized)"
            },
            Tone::Accent,
        );
    });
}
