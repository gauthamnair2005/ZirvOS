# ZirvSDK — Centralized Declarative App SDK for ZirvOS

`zirv-sdk` is the official `#![no_std]`, zero-dependency Rust SDK for building ZirvOS applications.

## Why Centralized UI?

In ZirvOS, **app developers design only app content and intent**. The operating system governs:

- Window frames, Crystal Glass blur & light reflections, drop shadows, and animations (`ZirvFlux`)
- Light Mode, Dark Mode, 6 Accent Colors, and semantic status tones (`Positive`, `Caution`, `Danger`, `Info`)
- Control heights, card padding, spacing rhythm, and glass strength via **`/etc/ui/theme.conf`** (and live overrides in `/tmp/ui-theme.conf`)
- Unified layout and automatic pointer hit-testing from a single `view(&self, ui: &mut Ui)` definition

Whenever ZirvOS upgrades its visual language or updates `/etc/ui/theme.conf`, **every app built with `zirv-sdk` automatically inherits the new look and feel with zero app code changes**.

## Minimal App Example

```rust
use zirv_sdk::{AppCategory, AppEffect, AppManifest, ButtonKind, IconId, Tone, Ui, WidgetId, ZirvApp};

const BTN_SAVE: WidgetId = WidgetId(1);

pub struct MyApp {
    saved: bool,
}

impl ZirvApp for MyApp {
    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "com.example.myapp",
            title: "My App",
            subtitle: "Clean everyday utility",
            category: AppCategory::Work,
            icon: IconId::Notes,
            default_width: 440,
            default_height: 320,
        }
    }

    fn on_action(&mut self, id: WidgetId) -> AppEffect {
        if id == BTN_SAVE {
            self.saved = true;
            return AppEffect::Toast("Saved!", Tone::Positive);
        }
        AppEffect::None
    }

    fn view(&self, ui: &mut Ui) {
        ui.page_header("My App", "Everything here adapts automatically to ZirvOS themes.");
        ui.status_banner(
            if self.saved { "All changes saved" } else { "Ready" },
            "No raw colors or pixel chrome required.",
            if self.saved { Tone::Positive } else { Tone::Accent },
        );
        ui.button(BTN_SAVE, "Save Now", ButtonKind::Primary, false);
    }
}
```

## Theme Governance File (`/etc/ui/theme.conf`)

ZirvOS ships `/etc/ui/theme.conf` in the sealed system image and checks `/tmp/ui-theme.conf` for live session overrides:

```ini
ui.theme = light
ui.accent = navy
ui.glass.strength = 205
ui.spacing.sm = 6
ui.spacing.md = 10
ui.spacing.lg = 14
ui.card.pad = 12
ui.control.button_h = 32
ui.control.tab_h = 30
ui.control.row_h = 28
ui.anim.popup_ms = 185
ui.anim.window_ms = 175
```
