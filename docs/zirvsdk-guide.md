# ZirvSDK & Centralized Dual-Theme UI Engine (Modern Metro + Crystal Glass)

**ZirvOS `v1.5 Beta`** features a centralized, file-governed graphical design engine (**ZirvFlux**) paired with **ZirvSDK** (`crates/zirv-sdk`), a pure-Rust `#![no_std]` declarative content-only UI framework with **0 external crates**.

Applications supply **only content, data, and logic** — containing zero raw pixel drawing, zero theme conditionals, and zero `zirv_flux` compositor imports. **ZirvOS centrally draws and decorates every window, shell surface, and app widget**, automatically adapting all apps live between:
- **Modern Metro (Default — Mica & Acrylic):** Smooth anti-aliased rounded corners (`r = 8..12px`), frosted Mica windows and translucent Acrylic shell surfaces (taskbar, Start Menu, audio flyout, toasts, dialogs), smooth interactive click+drag sliders (sound & brightness), scrollable Wi-Fi/Bluetooth lists with proportional scrollbars, and native resolution-preserving UI scaling (`100%`, `115%`, `125%`, `140%`).
- **Crystal Glass (Separate Theme):** Translucent O(1) frosted glass titlebars, outer bezels, taskbar, Start Menu, smooth rounded corners, circular 3D Start Orb, capsule option chips, sculpted buttons, and luminance-adaptive title glow.

When ZirvOS introduces a new visual style or updates `/etc/ui/theme.conf`, every application adapts automatically without changing a single line of app code.

---

## 1. Centralized File-Governed UI Engine (`/etc/ui/theme.conf`)

At boot, `zirv-ui` loads the active `UiStyleSpec` (`crates/zirv-flux/src/theme.rs`) from the sealed read-only root filesystem file `/etc/ui/theme.conf` and applies any live runtime overrides placed in RAM at `/tmp/ui-theme.conf`.

Press **`Alt + R`** (or click **Settings → Personalize → Reload Theme**) to hot-reload design tokens immediately across all open windows, or switch **Modern Metro ↔ Crystal Glass** live with one click in **Settings → Personalize**.

### Supported Configuration Keys

| Key | Default | Description |
| :--- | :---: | :--- |
| `ui.style` | `metro` | Active visual design theme (`metro` for Modern Metro Mica/Acrylic, `glass` for Crystal Glass) |
| `ui.scale` | `100` | Resolution-preserving native UI scaling percentage (`100`, `115`, `125`, `140`) |
| `ui.theme` | `light` | Default appearance mode (`light` or `dark`) |
| `ui.accent` | `navy` | Default accent preset (`navy`, `slate`, `forest`, `teal`, `amber`, `burgundy`, or `0..5`) |
| `ui.wallpaper` | `forest` | Default wallpaper preset (`forest` / Pine Forest, `crystal`, `river`, `meadow`, `alpine`, `aurora`, `sunset`, `amethyst`, `obsidian`, or `0..8`) |
| `ui.glass.strength` | `205` | Crystal Glass frosted backdrop diffusion intensity (`100..245`) |
| `ui.spacing.sm` | `6` | Tight component gap in pixels (`4..14`) |
| `ui.spacing.md` | `10` | Standard vertical and horizontal layout spacing (`6..20`) |
| `ui.spacing.lg` | `14` | Section rhythm spacing (`10..26`) |
| `ui.card.pad` | `12` | Inner padding inside Crystal Glass cards (`8..22`) |
| `ui.control.button_h` | `32` | Standard button and chip height (`26..42`) |
| `ui.control.tab_h` | `30` | Top navigation tab strip height (`24..38`) |
| `ui.control.row_h` | `28` | Selectable list row height (`24..38`) |
| `ui.anim.popup_ms` | `185` | Cubic ease-out duration for Start menu and flyout transitions (`60..400`) |
| `ui.anim.window_ms` | `175` | Cubic ease-out duration for window open/minimize/close animations (`60..400`) |
| `ui.color.positive.light` / `.dark` | `#059669` / `#34D399` | Semantic positive / healthy status tone |
| `ui.color.caution.light` / `.dark` | `#B45309` / `#F59E0B` | Semantic warning / caution tone |
| `ui.color.danger.light` / `.dark` | `#DC2626` / `#F87171` | Semantic destructive / critical action tone |
| `ui.color.info.light` / `.dark` | `#0284C7` / `#38BDF8` | Semantic informational highlight tone |

### Live Override Example (ZirvShell)

```text
zirv> write /tmp/ui-theme.conf "ui.glass.strength = 235\nui.control.button_h = 36\nui.spacing.md = 12\n"
```

Then press **`Alt + R`** in ZirvUI to watch every window and SDK widget adapt immediately.

---

## 2. Crystal Glass (`ZirvGlass`) Compositor & Window Manager

Built in `crates/zirv-flux` (`lib.rs`, `scenic.rs`, `splash.rs`, `theme.rs`) and orchestrated by `crates/zirv-ui`:

- **O(1) Rounded Crystal Glass Refraction & Calibrated App Surfaces:** Pre-renders the active wallpaper, downsamples 4×4 into a 1/4-resolution `frosted` VMO, and applies a 2-pass separable box blur (`radius = 3`, then `2`). Floating windows, Start Menu, audio flyout, context menus, and toasts render with smooth anti-aliased rounded corners, pure transparent frosted glass with minor diagonal white shine tints, 1px concentric bright crystal bevels, and a luminance-adaptive feathered white glow tightly wrapping title fonts — while the recessed rounded app content space uses a calmer, less-transparent frosted finish for clean everyday readability.
- **Circular Crystal Start Orb & Pure-Black Boot Splash:** Both early kernel boot (`crates/zirvos-kernel/src/drivers/splash.rs`) and Ring-3 startup (`crates/zirv-flux/src/splash.rs`) render an identical `#000000` canvas featuring only the centered `112×112` purely geometric **ZirvOS Tri-Facet Crystal Core** emblem (also centered inside the round 3D **Crystal Start Orb** on the taskbar) and a signature 72-step dual-orbital buffer progress circle.
- **Live 8-Way Edge & Corner Window Resizing:** Grab any of the 4 window borders, 4 corners, or the bottom-right crystal resize grip to resize windows live at 60 FPS with dynamic hardware-style resize cursors (`CursorShape::ResizeEW`, `ResizeNS`, `ResizeNWSE`, `ResizeNESW`) and per-app minimum safe bounds.
- **Titlebar Maximize / Restore Toggle:** Connected 3-button Crystal Glass caption pill (**Minimize**, **Maximize / Restore**, **Close**), plus **double-click titlebar**, **drag-to-unmaximize**, taskbar right-click menu entry, and **`Alt + X`** keyboard toggle.
- **60 FPS Pure-Integer Animations:** Cubic ease-out (`1 - (1 - t)^3`) transitions for Start menu, audio flyout, right-click context menus, window open/minimize/close, and floating notification toasts.

---

## 3. Nine Curated Procedural Wallpapers (Including 4 Native-HD Scenic Landscapes)

Every wallpaper is generated 100% procedurally in pure `#![no_std]` Rust (zero external bitmaps) with harmonious Light Mode daylight and Dark Mode night/twilight palettes:

| # | ID | Name | Style |
| :-: | :--- | :--- | :--- |
| `0` | `crystal` | **Crystal Prism** | Luminous glacier-azure / midnight sapphire diagonal prism ribbons |
| `1` | `forest` | **Pine Forest** | Native-HD sunlit misty mountains (or starry moonlit night), multi-layer evergreen conifers & golden sunbeams |
| `2` | `river` | **River Valley** | Native-HD rolling green valley slopes flanking a winding perspective crystal river with shimmering glints & riverside pines |
| `3` | `meadow` | **Lush Meadow** | Native-HD summer sky, fluffy cumulus clouds, five sunlit emerald/lime countryside hills & meadow wildflowers |
| `4` | `alpine` | **Alpine Lake** | Native-HD macro-faceted snow-capped alpine peaks, timberline pines & true pixel-mirrored calm lake reflection |
| `5` | `aurora` | **Aurora Veil** | Shimmering emerald, cyan & violet northern-lights curtains |
| `6` | `sunset` | **Sunset Horizon** | Glowing warm solar horizon over silky sub-pixel anti-aliased twilight ridges |
| `7` | `amethyst` | **Amethyst Silk** | Crossing satin lavender & velvet indigo flowing ribbons |
| `8` | `obsidian` | **Obsidian Wave** | Minimalist architectural monochrome titanium-silver light folds |

Press **`Alt + W`** anytime (or right-click desktop → **Next wallpaper**, or use the 3×3 visual preview gallery in **Settings → Personalize**) to switch wallpapers live. Choices persist across sessions via `ZirvStore`.

---

## 4. Building Apps with ZirvSDK (`crates/zirv-sdk`)

### Single-Source Declarative Layout (`Ui::hit_test` + `Ui::render`)

Every `zirv-sdk` application implements one `view(&self, ui: &mut Ui)` method. ZirvOS executes the exact same `view()` closure in two modes:
1. **`Ui::hit_test(style, rect, px, py, |ui| app.view(ui))`** — dry-run layout computation returning `Option<WidgetId>` without touching any pixels.
2. **`Ui::render(comp, rect, hovered, |ui| app.view(ui))`** — Crystal Glass rendering with live theme colors, hover highlights, and active states.

Because both paths run the identical layout code, pointer hit targets can never drift out of sync with rendered pixels — even during live window resizing or maximizing!

### Semantic Widget Catalog (`zirv_sdk::Ui`)

| Category | Methods |
| :--- | :--- |
| **Typography & Headers** | `page_header(title, subtitle)`, `section_title(label, tone)`, `heading(text, tone)`, `heading_right(text, tone)`, `text(text, tone)`, `text_centered(...)`, `text_right(...)`, `text_lines(...)`, `mono_line(...)`, `key_value(...)`, `key_value_wide(...)` |
| **Navigation** | `tabs(labels, active, base_id)`, `tabs_with_caption(...)`, `sidebar_nav(items, active, base_id)` |
| **Containers & Layout** | `card(h, body)`, `card_tone(h, tone, body)`, `card_fill(body)`, `split_h(left_pct, h, left, right)`, `split_fixed_left(left_w, h, left, right)`, `divider()`, `space_sm()`, `space_md()` |
| **Status & Telemetry** | `status_banner(title, detail, tone)`, `status_banner_icon(icon, title, detail, tone)`, `status_pills(items, cols)`, `progress(label, value_text, pct, tone)` |
| **Interactive Controls** | `button(id, label, kind, active)`, `button_row(items)`, `button_row_h(h, items)`, `toggle_button(...)`, `input_field(...)`, `chip_grid(items, cols, tone)`, `accent_swatch_grid(...)`, `wallpaper_grid(...)`, `list_row(id, primary, badge, selected)` |
| **Rich Content Surfaces** | `os_brand_header(...)`, `text_editor(...)`, `sparkline(...)`, `column_headers(...)`, `color_swatch_bar(...)`, `pixel_grid(...)`, `slide_stage(...)`, `document_view(...)`, `hero_spotlight(...)`, `preview_stage(...)` — all standard ZirvOS apps supply pure content & logic with zero raw pixel drawing! |

### Minimal Pure-Rust `#![no_std]` App Example

```rust
use zirv_sdk::{AppEffect, ButtonKind, Tone, Ui, WidgetId};

pub struct CounterApp {
    count: i32,
}

impl CounterApp {
    pub const fn new() -> Self {
        Self { count: 0 }
    }

    pub fn view(&self, ui: &mut Ui) {
        ui.page_header("Quick Counter", "Automatically adapts to ZirvOS themes and live resizing.");
        ui.status_banner("Ready", "Styled centrally by /etc/ui/theme.conf.", Tone::Positive);
        ui.button_row(&[
            (WidgetId(1), "Decrease", ButtonKind::Secondary, false),
            (WidgetId(2), "Reset", ButtonKind::Subtle, false),
            (WidgetId(3), "Increase", ButtonKind::Primary, false),
        ]);
    }

    pub fn handle_action(&mut self, id: WidgetId) -> AppEffect {
        match id.0 {
            1 => { self.count -= 1; AppEffect::Redraw }
            2 => { self.count = 0; AppEffect::Toast("Counter reset", Tone::Info) }
            3 => { self.count += 1; AppEffect::Redraw }
            _ => AppEffect::None,
        }
    }
}
```

### System Apps Powered by ZirvSDK

All core everyday desktop apps adhere strictly to the centralized ZirvSDK language and novice-friendly terminology:
**Files**, **Security**, **Settings**, **Task Manager**, **Notes**, **Calculator**, **Clock & Stopwatch**, **Calendar**, **Unit Converter**, and **Paint Studio** — alongside **Terminal (ZirvShell)** and the **8-Title Game Library**.

See [`crates/zirv-sdk/README.md`](../crates/zirv-sdk/README.md) and [`crates/zirv-sdk/src/examples.rs`](../crates/zirv-sdk/src/examples.rs) for full runnable reference code.
