//! **ZirvSDK** — Centralized Declarative Application SDK for **ZirvOS** (`#![no_std]`, zero external crates).
//!
//! # Design Philosophy
//! Application developers describe **what** their app contains (headers, cards, buttons, tabs,
//! lists, status banners, toggles, progress meters) using semantic intent (`Tone`, `ButtonKind`).
//! **ZirvOS** centrally governs **how** every element looks, scales, animates, and adapts to
//! Light/Dark mode, Accent Colors, Crystal Glass depth, and `/etc/ui/theme.conf`.
//!
//! When ZirvOS upgrades its visual design language or updates `/etc/ui/theme.conf`, every
//! `zirv-sdk` application automatically inherits the upgrade without changing a single line of code.

#![no_std]

pub mod app;
pub mod examples;
pub mod ui;

pub use app::{AppCategory, AppEffect, AppManifest, ZirvApp};
pub use ui::{ButtonKind, DocBlock, DocBlockKind, MediaConfetti, Rect, Tone, Ui, WidgetId};
pub use zirv_flux::{
    CursorTheme, FontStyle, IconId, ThemeMode, ThemePalette, UiStyleSpec, VisualStyle,
    WallpaperPreset, ACCENT_PRESETS, WALLPAPER_PRESETS,
};

use zirv_shell::sys;

/// Default read-only system UI governance file shipped in the OS image.
pub const SYSTEM_THEME_FILE: &str = "/etc/ui/theme.conf";

/// Optional live RAM override file for testing or customizing UI design tokens without rebuilding.
pub const OVERRIDE_THEME_FILE: &str = "/tmp/ui-theme.conf";

/// Load the active OS UI Design Language (`UiStyleSpec`) from `/etc/ui/theme.conf`
/// and apply any optional live overrides from `/tmp/ui-theme.conf`.
pub fn load_system_style() -> UiStyleSpec {
    let mut spec = UiStyleSpec::default_metro();
    let mut buf = [0u8; 2048];
    if let Ok(n) = sys::fs_read(SYSTEM_THEME_FILE, &mut buf) {
        if let Ok(text) = core::str::from_utf8(&buf[..n]) {
            let _ = spec.apply_config(text);
        }
    }
    if let Ok(n) = sys::fs_read(OVERRIDE_THEME_FILE, &mut buf) {
        if let Ok(text) = core::str::from_utf8(&buf[..n]) {
            let _ = spec.apply_config(text);
        }
    }
    spec
}
