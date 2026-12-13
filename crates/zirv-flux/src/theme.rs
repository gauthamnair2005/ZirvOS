//! Centralized **ZirvFlux** UI Design Language & File-Governed Theme Specification.
//!
//! All system and third-party apps built with `zirv-sdk` inherit spacing, control dimensions,
//! glass diffusion strength, animation pacing, and semantic status tones directly from
//! `UiStyleSpec`, which ZirvOS loads from `/etc/ui/theme.conf` (and optional `/tmp/ui-theme.conf`).
//! Upgrading ZirvOS's UI language automatically updates every application without app changes.

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark = 0,
    Light = 1,
}

/// System-wide OS Visual Design Language governed centrally by ZirvFlux + ZirvSDK.
/// Every `zirv-sdk` application adapts automatically without changing a single line of app code.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VisualStyle {
    /// Default: Clean, flat-layered architectural Modern Metro design (crisp geometric edges,
    /// high-contrast matte surfaces, bold accent blocks, flat Live Tiles, typographic tabs).
    ModernMetro = 0,
    /// Separate Theme: Translucent frosted Crystal Glass with rounded corners, specular
    /// highlights, soft elevation shadows, pill toggles, and dynamic title glow.
    CrystalGlass = 1,
}

impl VisualStyle {
    pub const ALL: [Self; 2] = [Self::ModernMetro, Self::CrystalGlass];

    pub const fn name(self) -> &'static str {
        match self {
            Self::ModernMetro => "Modern Metro",
            Self::CrystalGlass => "Crystal Glass",
        }
    }

    #[inline]
    pub const fn is_metro(self) -> bool {
        matches!(self, Self::ModernMetro)
    }

    #[inline]
    pub const fn is_glass(self) -> bool {
        matches!(self, Self::CrystalGlass)
    }
}

/// System-wide UI Font Selection (#22) governed by `UiStyleSpec` and Settings -> Personalize.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FontStyle {
    UiSans = 0,
    MonoCode = 1,
    SharpCompact = 2,
    LargeReadable = 3,
}

impl FontStyle {
    pub const ALL: [Self; 4] = [Self::UiSans, Self::MonoCode, Self::SharpCompact, Self::LargeReadable];

    pub fn from_index(i: usize) -> Self {
        Self::ALL[i % Self::ALL.len()]
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::UiSans => "Inter Sans",
            Self::MonoCode => "JetBrains Mono",
            Self::SharpCompact => "Crisp Compact",
            Self::LargeReadable => "Large Readable",
        }
    }
}

/// Anti-aliased Hardware-Style Cursor Theme (#23) governed by `UiStyleSpec` and Settings -> Personalize.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CursorTheme {
    CrystalLight = 0,
    ObsidianDark = 1,
    SapphireGlass = 2,
    HighContrastLarge = 3,
}

impl CursorTheme {
    pub const ALL: [Self; 4] = [
        Self::CrystalLight,
        Self::ObsidianDark,
        Self::SapphireGlass,
        Self::HighContrastLarge,
    ];

    pub fn from_index(i: usize) -> Self {
        Self::ALL[i % Self::ALL.len()]
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::CrystalLight => "Crystal Light",
            Self::ObsidianDark => "Obsidian Dark",
            Self::SapphireGlass => "Sapphire Glass",
            Self::HighContrastLarge => "High-Contrast XL",
        }
    }
}

#[derive(Clone, Copy)]
pub struct AccentPreset {
    pub name: &'static str,
    pub dark_accent: u32,
    pub light_accent: u32,
}

pub const ACCENT_PRESETS: [AccentPreset; 6] = [
    AccentPreset {
        name: "Navy",
        dark_accent: 0x3B82F6,
        light_accent: 0x1D4ED8,
    },
    AccentPreset {
        name: "Slate",
        dark_accent: 0x94A3B8,
        light_accent: 0x334155,
    },
    AccentPreset {
        name: "Forest",
        dark_accent: 0x10B981,
        light_accent: 0x047857,
    },
    AccentPreset {
        name: "Teal",
        dark_accent: 0x14B8A6,
        light_accent: 0x0F766E,
    },
    AccentPreset {
        name: "Amber",
        dark_accent: 0xD97706,
        light_accent: 0xB45309,
    },
    AccentPreset {
        name: "Burgundy",
        dark_accent: 0xE11D48,
        light_accent: 0x9F1239,
    },
];

/// Curated desktop wallpaper preset with harmonious Light & Dark preview palettes.
#[derive(Clone, Copy)]
pub struct WallpaperPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub is_scenic: bool,
    pub light_top: u32,
    pub light_mid: u32,
    pub light_bot: u32,
    pub dark_top: u32,
    pub dark_mid: u32,
    pub dark_bot: u32,
}

pub const WALLPAPER_PRESETS: [WallpaperPreset; 9] = [
    WallpaperPreset {
        id: "crystal",
        name: "Crystal Prism",
        is_scenic: false,
        light_top: 0xDCEAF9,
        light_mid: 0xBBD8F6,
        light_bot: 0x9EC5EE,
        dark_top: 0x091124,
        dark_mid: 0x13264A,
        dark_bot: 0x1B3666,
    },
    WallpaperPreset {
        id: "forest",
        name: "Pine Forest",
        is_scenic: true,
        light_top: 0x93C5FD,
        light_mid: 0x679AA8,
        light_bot: 0x16533D,
        dark_top: 0x071226,
        dark_mid: 0x113638,
        dark_bot: 0x061C17,
    },
    WallpaperPreset {
        id: "river",
        name: "River Valley",
        is_scenic: true,
        light_top: 0x60A5FA,
        light_mid: 0x4ADE80,
        light_bot: 0x0284C7,
        dark_top: 0x081830,
        dark_mid: 0x0F3D34,
        dark_bot: 0x0A3357,
    },
    WallpaperPreset {
        id: "meadow",
        name: "Lush Meadow",
        is_scenic: true,
        light_top: 0x7DD3FC,
        light_mid: 0x86EFAC,
        light_bot: 0x15803D,
        dark_top: 0x071C21,
        dark_mid: 0x0F4C3A,
        dark_bot: 0x062419,
    },
    WallpaperPreset {
        id: "alpine",
        name: "Alpine Lake",
        is_scenic: true,
        light_top: 0x60A5FA,
        light_mid: 0xFDE68A,
        light_bot: 0x1E4E6E,
        dark_top: 0x0D112C,
        dark_mid: 0x7E2D52,
        dark_bot: 0x0B1E36,
    },
    WallpaperPreset {
        id: "aurora",
        name: "Aurora Veil",
        is_scenic: false,
        light_top: 0xCCFBF1,
        light_mid: 0xBAE6FD,
        light_bot: 0xDDD6FE,
        dark_top: 0x061420,
        dark_mid: 0x0C3848,
        dark_bot: 0x1D1B4B,
    },
    WallpaperPreset {
        id: "sunset",
        name: "Sunset Horizon",
        is_scenic: false,
        light_top: 0xFDE2D2,
        light_mid: 0xFBC7B2,
        light_bot: 0xE6B8D4,
        dark_top: 0x1A0F2E,
        dark_mid: 0x6B2748,
        dark_bot: 0xC25A38,
    },
    WallpaperPreset {
        id: "amethyst",
        name: "Amethyst Silk",
        is_scenic: false,
        light_top: 0xEDE9FE,
        light_mid: 0xDDD6FE,
        light_bot: 0xF5D0FE,
        dark_top: 0x140E29,
        dark_mid: 0x331D5E,
        dark_bot: 0x581C87,
    },
    WallpaperPreset {
        id: "obsidian",
        name: "Obsidian Wave",
        is_scenic: false,
        light_top: 0xEEF2F6,
        light_mid: 0xD8E0EA,
        light_bot: 0xBFCAD8,
        dark_top: 0x0D1117,
        dark_mid: 0x1B2330,
        dark_bot: 0x2B3648,
    },
];

/// Centralized OS UI Design Tokens loaded from `/etc/ui/theme.conf` (and optional overrides).
/// Governs layout rhythm, control heights, animation durations, glass frost intensity, and
/// semantic status colors across the entire OS and every `zirv-sdk` application.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct UiStyleSpec {
    pub visual_style: VisualStyle,
    pub default_mode: ThemeMode,
    pub default_accent: usize,
    pub default_wallpaper: usize,
    pub default_font: FontStyle,
    pub default_cursor: CursorTheme,
    /// Native-resolution UI scaling percentage (`100`, `115`, `125`, `140`).
    pub ui_scale_pct: u16,
    pub spacing_sm: i32,
    pub spacing_md: i32,
    pub spacing_lg: i32,
    pub card_pad: i32,
    pub button_h: i32,
    pub tab_h: i32,
    pub row_h: i32,
    pub progress_h: i32,
    pub glass_strength: u32,
    pub anim_popup_ms: u64,
    pub anim_window_ms: u64,
    pub positive_light: u32,
    pub positive_dark: u32,
    pub caution_light: u32,
    pub caution_dark: u32,
    pub danger_light: u32,
    pub danger_dark: u32,
    pub info_light: u32,
    pub info_dark: u32,
    pub loaded_from_file: bool,
}

impl UiStyleSpec {
    pub const fn default_metro() -> Self {
        Self {
            visual_style: VisualStyle::ModernMetro,
            default_mode: ThemeMode::Light,
            default_accent: 0,
            default_wallpaper: 0,
            default_font: FontStyle::UiSans,
            default_cursor: CursorTheme::CrystalLight,
            ui_scale_pct: 100,
            spacing_sm: 6,
            spacing_md: 10,
            spacing_lg: 14,
            card_pad: 12,
            button_h: 32,
            tab_h: 30,
            row_h: 28,
            progress_h: 10,
            glass_strength: 205,
            anim_popup_ms: 175,
            anim_window_ms: 165,
            positive_light: 0x059669,
            positive_dark: 0x34D399,
            caution_light: 0xB45309,
            caution_dark: 0xF59E0B,
            danger_light: 0xDC2626,
            danger_dark: 0xF87171,
            info_light: 0x0284C7,
            info_dark: 0x38BDF8,
            loaded_from_file: false,
        }
    }

    pub const fn default_crystal() -> Self {
        let mut s = Self::default_metro();
        s.visual_style = VisualStyle::CrystalGlass;
        s.anim_popup_ms = 180;
        s.anim_window_ms = 170;
        s
    }

    /// Scale a logical pixel metric by the active native-resolution `ui_scale_pct` (`100..=140%`).
    #[inline]
    pub const fn scaled(&self, px: i32) -> i32 {
        let s = if self.ui_scale_pct < 90 { 100 } else { self.ui_scale_pct as i32 };
        (px * s + 50) / 100
    }

    #[inline]
    pub const fn eff_button_h(&self) -> i32 {
        self.scaled(self.button_h)
    }

    #[inline]
    pub const fn eff_tab_h(&self) -> i32 {
        self.scaled(self.tab_h)
    }

    #[inline]
    pub const fn eff_row_h(&self) -> i32 {
        self.scaled(self.row_h)
    }

    #[inline]
    pub const fn eff_card_pad(&self) -> i32 {
        self.scaled(self.card_pad)
    }

    #[inline]
    pub const fn eff_spacing_sm(&self) -> i32 {
        self.scaled(self.spacing_sm)
    }

    #[inline]
    pub const fn eff_spacing_md(&self) -> i32 {
        self.scaled(self.spacing_md)
    }

    /// Parse declarative `key = value` lines from `/etc/ui/theme.conf` or `/tmp/ui-theme.conf`.
    /// Unknown keys are safely ignored so future OS theme profiles stay forward-compatible.
    pub fn apply_config(&mut self, text: &str) -> bool {
        let mut applied = false;
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((k_raw, v_raw)) = line.split_once('=') else {
                continue;
            };
            let key = k_raw.trim();
            let val = v_raw.trim();
            match key {
                "ui.style" => {
                    if val.eq_ignore_ascii_case("metro") || val.eq_ignore_ascii_case("modern") {
                        self.visual_style = VisualStyle::ModernMetro;
                        applied = true;
                    } else if val.eq_ignore_ascii_case("glass") || val.eq_ignore_ascii_case("crystal") {
                        self.visual_style = VisualStyle::CrystalGlass;
                        applied = true;
                    }
                }
                "ui.scale" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.ui_scale_pct = (n as u16).clamp(100, 140);
                        applied = true;
                    }
                }
                "ui.theme" => {
                    if val.eq_ignore_ascii_case("dark") {
                        self.default_mode = ThemeMode::Dark;
                        applied = true;
                    } else if val.eq_ignore_ascii_case("light") {
                        self.default_mode = ThemeMode::Light;
                        applied = true;
                    }
                }
                "ui.accent" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.default_accent = (n as usize) % ACCENT_PRESETS.len();
                        applied = true;
                    } else {
                        for (i, p) in ACCENT_PRESETS.iter().enumerate() {
                            if val.eq_ignore_ascii_case(p.name) {
                                self.default_accent = i;
                                applied = true;
                                break;
                            }
                        }
                    }
                }
                "ui.wallpaper" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.default_wallpaper = (n as usize) % WALLPAPER_PRESETS.len();
                        applied = true;
                    } else {
                        for (i, p) in WALLPAPER_PRESETS.iter().enumerate() {
                            if val.eq_ignore_ascii_case(p.id) || val.eq_ignore_ascii_case(p.name) {
                                self.default_wallpaper = i;
                                applied = true;
                                break;
                            }
                        }
                    }
                }
                "ui.font" => {
                    if val.eq_ignore_ascii_case("mono") || val.eq_ignore_ascii_case("jetbrains") {
                        self.default_font = FontStyle::MonoCode;
                        applied = true;
                    } else if val.eq_ignore_ascii_case("compact") || val.eq_ignore_ascii_case("sharp") {
                        self.default_font = FontStyle::SharpCompact;
                        applied = true;
                    } else if val.eq_ignore_ascii_case("large") {
                        self.default_font = FontStyle::LargeReadable;
                        applied = true;
                    } else if val.eq_ignore_ascii_case("sans") || val.eq_ignore_ascii_case("inter") {
                        self.default_font = FontStyle::UiSans;
                        applied = true;
                    }
                }
                "ui.cursor" => {
                    if val.eq_ignore_ascii_case("dark") || val.eq_ignore_ascii_case("obsidian") {
                        self.default_cursor = CursorTheme::ObsidianDark;
                        applied = true;
                    } else if val.eq_ignore_ascii_case("sapphire") || val.eq_ignore_ascii_case("glass") {
                        self.default_cursor = CursorTheme::SapphireGlass;
                        applied = true;
                    } else if val.eq_ignore_ascii_case("large") || val.eq_ignore_ascii_case("xl") {
                        self.default_cursor = CursorTheme::HighContrastLarge;
                        applied = true;
                    } else if val.eq_ignore_ascii_case("crystal") || val.eq_ignore_ascii_case("light") {
                        self.default_cursor = CursorTheme::CrystalLight;
                        applied = true;
                    }
                }
                "ui.spacing.sm" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.spacing_sm = (n as i32).clamp(4, 14);
                        applied = true;
                    }
                }
                "ui.spacing.md" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.spacing_md = (n as i32).clamp(6, 20);
                        applied = true;
                    }
                }
                "ui.spacing.lg" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.spacing_lg = (n as i32).clamp(10, 26);
                        applied = true;
                    }
                }
                "ui.card.pad" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.card_pad = (n as i32).clamp(8, 22);
                        applied = true;
                    }
                }
                "ui.control.button_h" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.button_h = (n as i32).clamp(26, 42);
                        applied = true;
                    }
                }
                "ui.control.tab_h" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.tab_h = (n as i32).clamp(24, 38);
                        applied = true;
                    }
                }
                "ui.control.row_h" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.row_h = (n as i32).clamp(24, 38);
                        applied = true;
                    }
                }
                "ui.glass.strength" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.glass_strength = n.clamp(100, 245);
                        applied = true;
                    }
                }
                "ui.anim.popup_ms" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.anim_popup_ms = (n as u64).clamp(60, 400);
                        applied = true;
                    }
                }
                "ui.anim.window_ms" => {
                    if let Some(n) = parse_u32_dec(val) {
                        self.anim_window_ms = (n as u64).clamp(60, 400);
                        applied = true;
                    }
                }
                "ui.color.positive.light" => {
                    if let Some(c) = parse_hex_rgb(val) {
                        self.positive_light = c;
                        applied = true;
                    }
                }
                "ui.color.positive.dark" => {
                    if let Some(c) = parse_hex_rgb(val) {
                        self.positive_dark = c;
                        applied = true;
                    }
                }
                "ui.color.caution.light" => {
                    if let Some(c) = parse_hex_rgb(val) {
                        self.caution_light = c;
                        applied = true;
                    }
                }
                "ui.color.caution.dark" => {
                    if let Some(c) = parse_hex_rgb(val) {
                        self.caution_dark = c;
                        applied = true;
                    }
                }
                "ui.color.danger.light" => {
                    if let Some(c) = parse_hex_rgb(val) {
                        self.danger_light = c;
                        applied = true;
                    }
                }
                "ui.color.danger.dark" => {
                    if let Some(c) = parse_hex_rgb(val) {
                        self.danger_dark = c;
                        applied = true;
                    }
                }
                "ui.color.info.light" => {
                    if let Some(c) = parse_hex_rgb(val) {
                        self.info_light = c;
                        applied = true;
                    }
                }
                "ui.color.info.dark" => {
                    if let Some(c) = parse_hex_rgb(val) {
                        self.info_dark = c;
                        applied = true;
                    }
                }
                _ => {}
            }
        }
        if applied {
            self.loaded_from_file = true;
        }
        applied
    }
}

fn parse_u32_dec(s: &str) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    let mut acc = 0u32;
    for b in s.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add((b - b'0') as u32)?;
    }
    Some(acc)
}

fn parse_hex_rgb(s: &str) -> Option<u32> {
    let hex = s.strip_prefix('#').or_else(|| s.strip_prefix("0x")).or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    if hex.len() != 6 {
        return None;
    }
    let mut acc = 0u32;
    for b in hex.bytes() {
        let d = match b {
            b'0'..=b'9' => (b - b'0') as u32,
            b'a'..=b'f' => (b - b'a' + 10) as u32,
            b'A'..=b'F' => (b - b'A' + 10) as u32,
            _ => return None,
        };
        acc = (acc << 4) | d;
    }
    Some(acc)
}

/// Complete refined color palette derived from `(ThemeMode, accent_idx, UiStyleSpec)` so every
/// window, card, button, taskbar, Start menu, and `zirv-sdk` app stays crisp, calm, and legible.
#[derive(Clone, Copy)]
pub struct ThemePalette {
    pub is_light: bool,
    pub accent: u32,
    pub positive: u32,
    pub caution: u32,
    pub danger: u32,
    pub info: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub text_on_accent: u32,
    pub well_bg: u32,
    pub well_border: u32,
    pub card_bg: u32,
    pub card_border: u32,
    pub sidebar_bg: u32,
    pub btn_base: u32,
    pub btn_border: u32,
    pub tile_base: u32,
    pub taskbar_tint: u32,
    pub menu_tint: u32,
    pub frame_focused: u32,
    pub frame_unfocused: u32,
    pub divider: u32,
}

impl ThemePalette {
    pub fn build(mode: ThemeMode, accent_idx: usize) -> Self {
        Self::build_with_style(mode, accent_idx, &UiStyleSpec::default_metro())
    }

    pub fn build_with_style(mode: ThemeMode, accent_idx: usize, style: &UiStyleSpec) -> Self {
        let preset = ACCENT_PRESETS[accent_idx % ACCENT_PRESETS.len()];
        if style.visual_style.is_metro() {
            return match mode {
                ThemeMode::Dark => Self {
                    is_light: false,
                    accent: preset.dark_accent,
                    positive: style.positive_dark,
                    caution: style.caution_dark,
                    danger: style.danger_dark,
                    info: style.info_dark,
                    text_primary: 0xF8FAFC,
                    text_secondary: 0xCBD5E1,
                    text_muted: 0x8B95A5,
                    text_on_accent: 0xFFFFFF,
                    well_bg: 0x111318,
                    well_border: 0x262B36,
                    card_bg: 0x181C24,
                    card_border: 0x2B313F,
                    sidebar_bg: 0x151820,
                    btn_base: 0x222733,
                    btn_border: 0x3A4152,
                    tile_base: 0x1B202A,
                    taskbar_tint: 0x0C0E13,
                    menu_tint: 0x14171F,
                    frame_focused: 0x151820,
                    frame_unfocused: 0x101218,
                    divider: 0x272C38,
                },
                ThemeMode::Light => Self {
                    is_light: true,
                    accent: preset.light_accent,
                    positive: style.positive_light,
                    caution: style.caution_light,
                    danger: style.danger_light,
                    info: style.info_light,
                    text_primary: 0x0F172A,
                    text_secondary: 0x334155,
                    text_muted: 0x64748B,
                    text_on_accent: 0xFFFFFF,
                    well_bg: 0xF4F5F7,
                    well_border: 0xD1D5DB,
                    card_bg: 0xFFFFFF,
                    card_border: 0xD8DDE6,
                    sidebar_bg: 0xECEEF2,
                    btn_base: 0xE6E9EF,
                    btn_border: 0x9CA3AF,
                    tile_base: 0xFFFFFF,
                    taskbar_tint: 0xF0F2F5,
                    menu_tint: 0xF8F9FB,
                    frame_focused: 0xFFFFFF,
                    frame_unfocused: 0xECEEF2,
                    divider: 0xD6DBE3,
                },
            };
        }
        match mode {
            ThemeMode::Dark => Self {
                is_light: false,
                accent: preset.dark_accent,
                positive: style.positive_dark,
                caution: style.caution_dark,
                danger: style.danger_dark,
                info: style.info_dark,
                text_primary: 0xF1F5F9,
                text_secondary: 0xCBD5E1,
                text_muted: 0x94A3B8,
                text_on_accent: 0xFFFFFF,
                well_bg: 0x11161F,
                well_border: 0x243044,
                card_bg: 0x171E29,
                card_border: 0x263142,
                sidebar_bg: 0x141A24,
                btn_base: 0x1F2937,
                btn_border: 0x334155,
                tile_base: 0x1B2331,
                taskbar_tint: 0x0F141D,
                menu_tint: 0x161D28,
                frame_focused: 0x1A2230,
                frame_unfocused: 0x141A24,
                divider: 0x293548,
            },
            ThemeMode::Light => Self {
                is_light: true,
                accent: preset.light_accent,
                positive: style.positive_light,
                caution: style.caution_light,
                danger: style.danger_light,
                info: style.info_light,
                text_primary: 0x0F172A,
                text_secondary: 0x334155,
                text_muted: 0x64748B,
                text_on_accent: 0xFFFFFF,
                well_bg: 0xF8FAFC,
                well_border: 0xE2E8F0,
                card_bg: 0xFFFFFF,
                card_border: 0xE2E8F0,
                sidebar_bg: 0xF1F5F9,
                btn_base: 0xEDF2F7,
                btn_border: 0xCBD5E1,
                tile_base: 0xFFFFFF,
                taskbar_tint: 0xF8FAFC,
                menu_tint: 0xFFFFFF,
                frame_focused: 0xFFFFFF,
                frame_unfocused: 0xF1F5F9,
                divider: 0xDDE3EC,
            },
        }
    }
}
