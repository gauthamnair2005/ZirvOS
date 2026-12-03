//! Dynamic **ZirvFlux** Professional Theme Engine (Dark Mode, Light Mode & Refined Accents).

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark = 0,
    Light = 1,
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

/// Complete refined color palette derived from `(ThemeMode, accent_idx)` so every window,
/// card, button, taskbar, Start menu, and text surface stays crisp, calm, and legible.
#[derive(Clone, Copy)]
pub struct ThemePalette {
    pub is_light: bool,
    pub accent: u32,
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
        let preset = ACCENT_PRESETS[accent_idx % ACCENT_PRESETS.len()];
        match mode {
            ThemeMode::Dark => Self {
                is_light: false,
                accent: preset.dark_accent,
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
