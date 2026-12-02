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
        name: "Cobalt",
        dark_accent: 0x3B71CA,
        light_accent: 0x1D4ED8,
    },
    AccentPreset {
        name: "Charcoal",
        dark_accent: 0x8B95A5,
        light_accent: 0x374151,
    },
    AccentPreset {
        name: "Forest",
        dark_accent: 0x2E8B6E,
        light_accent: 0x0F6B54,
    },
    AccentPreset {
        name: "Burgundy",
        dark_accent: 0xB85D6E,
        light_accent: 0x9F1239,
    },
    AccentPreset {
        name: "Bronze",
        dark_accent: 0xC28446,
        light_accent: 0x9A5B13,
    },
    AccentPreset {
        name: "Teal",
        dark_accent: 0x2D8A9E,
        light_accent: 0x0E6B7E,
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
                text_primary: 0xF3F4F6,
                text_secondary: 0xC5CBD3,
                text_muted: 0x8A929E,
                text_on_accent: 0xFFFFFF,
                well_bg: 0x111317,
                well_border: 0x23272F,
                card_bg: 0x181B21,
                card_border: 0x2A2F38,
                sidebar_bg: 0x14161B,
                btn_base: 0x20242C,
                btn_border: 0x333945,
                tile_base: 0x1B1E25,
                taskbar_tint: 0x0C0E12,
                menu_tint: 0x14171D,
                frame_focused: 0x171A21,
                frame_unfocused: 0x13161B,
                divider: 0x2C313B,
            },
            ThemeMode::Light => Self {
                is_light: true,
                accent: preset.light_accent,
                text_primary: 0x111317,
                text_secondary: 0x374151,
                text_muted: 0x6B7280,
                text_on_accent: 0xFFFFFF,
                well_bg: 0xF5F6F8,
                well_border: 0xD4D8E0,
                card_bg: 0xFFFFFF,
                card_border: 0xDCDEE4,
                sidebar_bg: 0xECEEF2,
                btn_base: 0xE6E9EF,
                btn_border: 0xC5CAD4,
                tile_base: 0xF9FAFB,
                taskbar_tint: 0xECEFF4,
                menu_tint: 0xF7F8FA,
                frame_focused: 0xE8EBF0,
                frame_unfocused: 0xEDEEF2,
                divider: 0xD0D4DC,
            },
        }
    }
}
