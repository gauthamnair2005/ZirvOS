//! Centralized OS-Governed Declarative UI Builder (`Ui`).
//!
//! Apps call high-level semantic methods (`page_header`, `tabs`, `status_banner`, `card`,
//! `button_row`, `list_row`, `status_pills`, `progress`, `chip_grid`, `split_h`, `canvas`).
//! The exact same `view(ui)` closure drives BOTH hit-testing (`Ui::hit_test`) and Crystal Glass
//! rendering (`Ui::render`) using `UiStyleSpec` tokens loaded from `/etc/ui/theme.conf`.

use zirv_flux::{
    blend_rgb_fast, font_mono_14, font_ui_15, font_ui_28, DirtyRect, FluxCompositor, IconId,
    ThemePalette, UiStyleSpec, ACCENT_PRESETS, WALLPAPER_PRESETS,
};

/// Opaque interactive widget identifier returned on hover and click.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WidgetId(pub usize);

/// Logical screen rectangle allocated by the ZirvOS layout engine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    #[inline]
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub const fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Semantic visual intent resolved centrally by the OS `ThemePalette` & `UiStyleSpec`.
/// App developers NEVER specify raw RGB hex colors.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Secondary,
    Muted,
    Accent,
    Positive,
    Caution,
    Danger,
    Info,
}

/// Semantic button hierarchy governed centrally by ZirvOS.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Subtle,
    Positive,
    Danger,
}

/// Semantic rich document block kinds rendered by the OS UI engine (`Ui::document_view`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DocBlockKind {
    Heading1,
    Heading2,
    Paragraph,
    Bullet,
    Code,
    JsConsole,
    Link,
    Rule,
}

/// Pure content-only document block descriptor (no pixel drawing in apps).
#[derive(Clone, Copy)]
pub struct DocBlock<'a> {
    pub kind: DocBlockKind,
    pub text: &'a str,
    pub fg_rgb: Option<u32>,
    pub bg_rgb: Option<u32>,
}

/// Lightweight celebratory particle descriptor passed by content apps into `Ui::preview_stage`.
#[derive(Clone, Copy)]
pub struct MediaConfetti {
    pub x_fp: i32,
    pub y_fp: i32,
    pub life: u8,
    pub color: u32,
    pub size: i32,
}

enum UiBackend<'a> {
    Render {
        comp: &'a mut FluxCompositor,
        hovered: Option<WidgetId>,
    },
    HitTest {
        px: i32,
        py: i32,
        hit: Option<WidgetId>,
    },
    CollectFocus {
        ids: [WidgetId; 64],
        count: usize,
    },
    FindRect {
        target: WidgetId,
        found: Option<Rect>,
    },
}

/// Declarative UI surface passed to every app's `view(&self, ui: &mut Ui)` method.
pub struct Ui<'a> {
    backend: UiBackend<'a>,
    focused: Option<WidgetId>,
    style: UiStyleSpec,
    x: i32,
    y: i32,
    w: i32,
    bottom: i32,
}

impl<'a> Ui<'a> {
    /// Render a declarative `view` closure using the active OS compositor, palette, and style tokens.
    pub fn render(
        comp: &'a mut FluxCompositor,
        bounds: Rect,
        hovered: Option<WidgetId>,
        build: impl FnOnce(&mut Ui),
    ) {
        Self::render_with_focus(comp, bounds, hovered, None, build);
    }

    /// Render a declarative `view` closure with an optional keyboard-focused `WidgetId` highlight ring.
    pub fn render_with_focus(
        comp: &'a mut FluxCompositor,
        bounds: Rect,
        hovered: Option<WidgetId>,
        focused: Option<WidgetId>,
        build: impl FnOnce(&mut Ui),
    ) {
        let style = *comp.style();
        let effective_hover = hovered.or(focused);
        let mut ui = Ui {
            backend: UiBackend::Render {
                comp,
                hovered: effective_hover,
            },
            focused,
            style,
            x: bounds.x,
            y: bounds.y,
            w: bounds.w.max(0),
            bottom: bounds.y + bounds.h.max(0),
        };
        build(&mut ui);
    }

    /// Run the exact same declarative `view` closure in zero-draw Hit-Test mode to locate
    /// which `WidgetId` (if any) sits under screen coordinate `(px, py)`.
    pub fn hit_test(
        style: &UiStyleSpec,
        bounds: Rect,
        px: i32,
        py: i32,
        build: impl FnOnce(&mut Ui),
    ) -> Option<WidgetId> {
        let mut ui = Ui {
            backend: UiBackend::HitTest { px, py, hit: None },
            focused: None,
            style: *style,
            x: bounds.x,
            y: bounds.y,
            w: bounds.w.max(0),
            bottom: bounds.y + bounds.h.max(0),
        };
        build(&mut ui);
        match ui.backend {
            UiBackend::HitTest { hit, .. } => hit,
            _ => None,
        }
    }

    /// Collect all interactive `WidgetId`s emitted by `view` in exact visual tab order.
    pub fn collect_focusables(
        style: &UiStyleSpec,
        bounds: Rect,
        build: impl FnOnce(&mut Ui),
    ) -> ([WidgetId; 64], usize) {
        let mut ui = Ui {
            backend: UiBackend::CollectFocus {
                ids: [WidgetId(0); 64],
                count: 0,
            },
            focused: None,
            style: *style,
            x: bounds.x,
            y: bounds.y,
            w: bounds.w.max(0),
            bottom: bounds.y + bounds.h.max(0),
        };
        build(&mut ui);
        match ui.backend {
            UiBackend::CollectFocus { ids, count } => (ids, count),
            _ => ([WidgetId(0); 64], 0),
        }
    }

    /// Locate the exact screen `Rect` of a specific `WidgetId` using the same declarative layout
    /// closure (used by interactive sliders & scrollbar tracks on click/drag with zero hardcoded coords).
    pub fn find_rect(
        style: &UiStyleSpec,
        bounds: Rect,
        target: WidgetId,
        build: impl FnOnce(&mut Ui),
    ) -> Option<Rect> {
        let mut ui = Ui {
            backend: UiBackend::FindRect { target, found: None },
            focused: None,
            style: *style,
            x: bounds.x,
            y: bounds.y,
            w: bounds.w.max(0),
            bottom: bounds.y + bounds.h.max(0),
        };
        build(&mut ui);
        match ui.backend {
            UiBackend::FindRect { found, .. } => found,
            _ => None,
        }
    }

    /// Convert a screen X coordinate inside a `Ui::slider` track `Rect` into `0..=100%`.
    #[inline]
    pub fn slider_pct_from_x(track: Rect, px: i32) -> u32 {
        let pad_x = 8i32;
        let usable = (track.w - pad_x * 2).max(1);
        let rel = (px - (track.x + pad_x)).clamp(0, usable);
        (((rel as u64) * 100 + (usable as u64) / 2) / (usable as u64)).min(100) as u32
    }

    #[inline]
    fn measure_scaled(&self, text: &str) -> i32 {
        let base = font_ui_15().measure_str(text);
        (base * (self.style.ui_scale_pct.clamp(100, 140) as i32) + 50) / 100
    }

    #[inline]
    pub fn style(&self) -> UiStyleSpec {
        self.style
    }

    #[inline]
    pub fn width(&self) -> i32 {
        self.w
    }

    #[inline]
    pub fn remaining_height(&self) -> i32 {
        (self.bottom - self.y).max(0)
    }

    #[inline]
    pub fn cursor_rect(&self, h: i32) -> Rect {
        Rect::new(self.x, self.y, self.w, h.max(0))
    }

    fn register_hit(&mut self, id: WidgetId, rect: Rect) {
        match self.backend {
            UiBackend::HitTest { px, py, ref mut hit } => {
                if rect.contains(px, py) {
                    *hit = Some(id);
                }
            }
            UiBackend::CollectFocus { ref mut ids, ref mut count } => {
                if *count < ids.len() && (*count == 0 || ids[*count - 1] != id) {
                    ids[*count] = id;
                    *count += 1;
                }
            }
            UiBackend::FindRect { target, ref mut found } => {
                if id == target {
                    *found = Some(rect);
                }
            }
            UiBackend::Render { ref mut comp, .. } => {
                if self.focused == Some(id) {
                    let pal = comp.palette();
                    comp.stroke_rounded_rect_r(
                        rect.x - 2,
                        rect.y - 2,
                        rect.w + 4,
                        rect.h + 4,
                        8,
                        pal.accent,
                        245,
                    );
                    if !comp.is_metro() {
                        comp.stroke_rounded_rect_r(
                            rect.x - 1,
                            rect.y - 1,
                            rect.w + 2,
                            rect.h + 2,
                            7,
                            0xFFFFFF,
                            175,
                        );
                    }
                }
            }
        }
    }

    #[inline]
    fn resolve_tone(pal: &ThemePalette, tone: Tone) -> u32 {
        match tone {
            Tone::Neutral => pal.text_primary,
            Tone::Secondary => pal.text_secondary,
            Tone::Muted => pal.text_muted,
            Tone::Accent => pal.accent,
            Tone::Positive => pal.positive,
            Tone::Caution => pal.caution,
            Tone::Danger => pal.danger,
            Tone::Info => pal.info,
        }
    }

    #[inline]
    fn resolve_button_accent(pal: &ThemePalette, kind: ButtonKind) -> u32 {
        match kind {
            ButtonKind::Primary | ButtonKind::Secondary | ButtonKind::Subtle => pal.accent,
            ButtonKind::Positive => pal.positive,
            ButtonKind::Danger => pal.danger,
        }
    }

    // -------------------------------------------------------------------------
    // Spacing & Dividers
    // -------------------------------------------------------------------------

    pub fn spacer(&mut self, px: i32) {
        self.y += px;
    }

    pub fn space_sm(&mut self) {
        self.y += self.style.eff_spacing_sm();
    }

    pub fn space_md(&mut self) {
        self.y += self.style.eff_spacing_md();
    }

    pub fn divider(&mut self) {
        let y = self.y + 3;
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            comp.fill_rect_alpha(self.x, y, self.w, 1, pal.divider, 170);
        }
        self.y += 9;
    }

    // -------------------------------------------------------------------------
    // Typography & Headers
    // -------------------------------------------------------------------------

    pub fn page_header(&mut self, title: &str, subtitle: &str) {
        let sub_off = self.style.scaled(21);
        let sep_y = self.y + if subtitle.is_empty() { self.style.scaled(23) } else { self.style.scaled(42) };
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            comp.draw_ui_clipped(self.x, self.y + 1, self.x + self.w, title, pal.text_primary);
            if !subtitle.is_empty() {
                comp.draw_ui_clipped(self.x, self.y + sub_off, self.x + self.w, subtitle, pal.text_muted);
            }
            comp.fill_rect_alpha(self.x, sep_y, self.w, 1, pal.divider, 145);
        }
        self.y += if subtitle.is_empty() { self.style.scaled(28) } else { self.style.scaled(48) };
    }

    pub fn section_title(&mut self, title: &str, tone: Tone) {
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            comp.draw_ui_clipped(self.x, self.y, self.x + self.w, title, col);
            let tw = comp.measure_ui(title);
            let line_x = self.x + tw + 10;
            if line_x + 24 < self.x + self.w {
                comp.fill_rect_alpha(line_x, self.y + 8, self.x + self.w - line_x, 1, pal.divider, 110);
            }
        }
        self.y += self.style.scaled(22);
    }

    pub fn heading(&mut self, text: &str, tone: Tone) {
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            comp.draw_heading(self.x, self.y, text, col);
        }
        self.y += 32;
    }

    pub fn heading_centered(&mut self, text: &str, tone: Tone) {
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            let tw = font_ui_28().measure_str(text);
            comp.draw_heading(self.x + (self.w - tw) / 2, self.y, text, col);
        }
        self.y += 34;
    }

    pub fn heading_right(&mut self, text: &str, tone: Tone) {
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            let tw = font_ui_28().measure_str(text);
            comp.draw_heading((self.x + self.w - tw).max(self.x), self.y, text, col);
        }
        self.y += 32;
    }

    pub fn text(&mut self, text: &str, tone: Tone) {
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            comp.draw_ui_clipped(self.x, self.y, self.x + self.w, text, col);
        }
        self.y += self.style.scaled(20);
    }

    pub fn text_centered(&mut self, text: &str, tone: Tone) {
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            let tw = comp.measure_ui(text);
            comp.draw_ui(self.x + (self.w - tw) / 2, self.y, text, col);
        }
        self.y += self.style.scaled(20);
    }

    pub fn text_right(&mut self, text: &str, tone: Tone) {
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            let tw = comp.measure_ui(text);
            comp.draw_ui((self.x + self.w - tw).max(self.x), self.y, text, col);
        }
        self.y += self.style.scaled(20);
    }

    pub fn mono_line(&mut self, text: &str, tone: Tone) {
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            comp.draw_font_text(&font_mono_14(), self.x, self.y, self.x + self.w, text, col);
        }
        self.y += 20;
    }

    pub fn text_lines(&mut self, text: &str, max_lines: usize, tone: Tone) {
        let mut drawn = 0usize;
        let lh = self.style.scaled(19);
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            for line in text.lines() {
                if drawn >= max_lines {
                    break;
                }
                comp.draw_ui_clipped(self.x, self.y + (drawn as i32) * lh, self.x + self.w, line, col);
                drawn += 1;
            }
        } else {
            for _ in text.lines() {
                if drawn >= max_lines {
                    break;
                }
                drawn += 1;
            }
        }
        self.y += (drawn.max(1) as i32) * lh;
    }

    pub fn key_value(&mut self, label: &str, value: &str, value_tone: Tone) {
        self.key_value_wide(self.style.scaled(136).min(self.w / 2), label, value, value_tone);
    }

    pub fn key_value_wide(&mut self, label_w: i32, label: &str, value: &str, value_tone: Tone) {
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, value_tone);
            comp.draw_ui_clipped(self.x, self.y, self.x + label_w - 6, label, pal.text_muted);
            comp.draw_ui_clipped(self.x + label_w, self.y, self.x + self.w, value, col);
        }
        self.y += self.style.scaled(24);
    }

    // -------------------------------------------------------------------------
    // Navigation Tabs & Sidebars (Flat, Borderless — Unmistakably Distinct from Buttons)
    // -------------------------------------------------------------------------

    pub fn tabs(&mut self, labels: &[&str], active_idx: usize, base_id: usize) {
        self.tabs_with_caption(labels, active_idx, base_id, "");
    }

    pub fn tabs_with_caption(
        &mut self,
        labels: &[&str],
        active_idx: usize,
        base_id: usize,
        right_caption: &str,
    ) {
        let th = (self.style.eff_tab_h() + 2).clamp(30, 44);
        let gap = 4;
        let mut cx = self.x;

        // Draw continuous full-width editorial bottom hairline rail under the tab strip
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            comp.fill_rect_alpha(self.x, self.y + th - 1, self.w, 1, pal.divider, 185);
        }

        for (i, &lbl) in labels.iter().enumerate() {
            let bw = (self.measure_scaled(lbl) + 28).clamp(80, 196);
            let rect = Rect::new(cx, self.y, bw, th);
            let id = WidgetId(base_id + i);
            self.register_hit(id, rect);
            if let UiBackend::Render { ref mut comp, hovered } = self.backend {
                let pal = comp.palette();
                let active = i == active_idx;
                let hov = hovered == Some(id);
                comp.draw_nav_tab(rect.x, rect.y, rect.w, rect.h, pal.accent, active, hov);
                let tw = comp.measure_ui(lbl);
                let fg = if active {
                    if pal.is_light { pal.accent } else { 0xFFFFFF }
                } else if hov {
                    pal.text_primary
                } else {
                    pal.text_secondary
                };
                comp.draw_ui_clipped(
                    rect.x + (rect.w - tw).max(6) / 2,
                    rect.y + (rect.h - 17) / 2,
                    rect.x + rect.w - 4,
                    lbl,
                    fg,
                );
            }
            cx += bw + gap;
        }
        if !right_caption.is_empty() {
            if let UiBackend::Render { ref mut comp, .. } = self.backend {
                let pal = comp.palette();
                let cw = comp.measure_ui(right_caption);
                let rx = (self.x + self.w - cw - 2).max(cx + 8);
                comp.draw_ui_clipped(rx, self.y + (th - 17) / 2, self.x + self.w, right_caption, pal.text_muted);
            }
        }
        self.y += th + self.style.eff_spacing_md();
    }

    pub fn sidebar_nav(&mut self, items: &[(IconId, &str)], active_idx: usize, base_id: usize) {
        let gap = 4;
        let max_item_h = if !items.is_empty() && self.remaining_height() > 140 {
            ((self.remaining_height() - 16) / items.len() as i32 - gap).clamp(28, 44)
        } else {
            44
        };
        let item_h = (self.style.eff_button_h() + 2).clamp(28, max_item_h);
        let total_h = (items.len() as i32) * (item_h + gap) + 10;
        let rail_h = if items.len() >= 7 {
            self.remaining_height().max(total_h)
        } else {
            total_h
        };

        // Smooth AA rounded Mica / Crystal Glass navigation rail
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let rad = if comp.is_metro() { 8 } else { 9 };
            let a = if comp.has_translucency() {
                if pal.is_light { 172 } else { 178 }
            } else {
                255
            };
            comp.fill_rounded_rect_r(self.x, self.y, self.w, rail_h, rad, pal.sidebar_bg, a);
            comp.stroke_rounded_rect_r(self.x, self.y, self.w, rail_h, rad, pal.divider, 175);
        }

        let inset = 6;
        let mut iy = self.y + inset;
        let iw = (self.w - inset * 2).max(40);
        for (i, &(icon, label)) in items.iter().enumerate() {
            let rect = Rect::new(self.x + inset, iy, iw, item_h);
            let id = WidgetId(base_id + i);
            self.register_hit(id, rect);
            if let UiBackend::Render { ref mut comp, hovered } = self.backend {
                let pal = comp.palette();
                let active = i == active_idx;
                let hov = hovered == Some(id);
                comp.draw_nav_rail_item(rect.x, rect.y, rect.w, rect.h, pal.accent, active, hov);
                let icon_col = if active {
                    pal.accent
                } else if hov {
                    pal.text_primary
                } else {
                    pal.text_muted
                };
                let text_col = if active {
                    if pal.is_light { pal.accent } else { 0xFFFFFF }
                } else if hov {
                    pal.text_primary
                } else {
                    pal.text_secondary
                };
                comp.draw_icon_18(icon, rect.x + 12, rect.y + (rect.h - 18) / 2, icon_col);
                comp.draw_ui_clipped(
                    rect.x + 36,
                    rect.y + (rect.h - 16) / 2,
                    rect.x + rect.w - 6,
                    label,
                    text_col,
                );
            }
            iy += item_h + gap;
        }
        self.y = iy + inset;
    }

    // -------------------------------------------------------------------------
    // Cards & Containers
    // -------------------------------------------------------------------------

    pub fn card(&mut self, height: i32, body: impl FnOnce(&mut Ui)) {
        self.card_inner(height, None, body);
    }

    pub fn card_tone(&mut self, height: i32, border_tone: Tone, body: impl FnOnce(&mut Ui)) {
        self.card_inner(height, Some(border_tone), body);
    }

    pub fn card_fill(&mut self, body: impl FnOnce(&mut Ui)) {
        let h = self.remaining_height().max(48);
        self.card_inner(h, None, body);
    }

    fn card_inner(&mut self, height: i32, border_tone: Option<Tone>, body: impl FnOnce(&mut Ui)) {
        let h = height.max(32);
        let pad = self.style.eff_card_pad();
        let rect = Rect::new(self.x, self.y, self.w, h);
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let border = match border_tone {
                Some(t) => Self::resolve_tone(&pal, t),
                None => pal.card_border,
            };
            comp.draw_glass_card(rect.x, rect.y, rect.w, rect.h, pal.card_bg, border);
        }
        let saved = (self.x, self.y, self.w, self.bottom);
        self.x = rect.x + pad;
        self.y = rect.y + pad;
        self.w = (rect.w - pad * 2).max(0);
        self.bottom = rect.y + rect.h - pad;
        body(self);
        self.x = saved.0;
        self.w = saved.2;
        self.bottom = saved.3;
        self.y = rect.y + rect.h + self.style.eff_spacing_md();
    }

    pub fn split_h(
        &mut self,
        left_pct: i32,
        height: i32,
        left: impl FnOnce(&mut Ui),
        right: impl FnOnce(&mut Ui),
    ) {
        let gap = self.style.eff_spacing_md();
        let lw = ((self.w - gap) * left_pct.clamp(15, 85)) / 100;
        self.split_fixed_left(lw, height, left, right);
    }

    pub fn split_fixed_left(
        &mut self,
        left_w: i32,
        height: i32,
        left: impl FnOnce(&mut Ui),
        right: impl FnOnce(&mut Ui),
    ) {
        let gap = self.style.eff_spacing_md();
        let lw = left_w.clamp(60, (self.w - gap - 60).max(60));
        let rw = (self.w - lw - gap).max(60);
        let h = height.max(40);
        let saved = (self.x, self.y, self.w, self.bottom);

        // Left column
        self.x = saved.0;
        self.y = saved.1;
        self.w = lw;
        self.bottom = saved.1 + h;
        left(self);

        // Right column
        self.x = saved.0 + lw + gap;
        self.y = saved.1;
        self.w = rw;
        self.bottom = saved.1 + h;
        right(self);

        self.x = saved.0;
        self.w = saved.2;
        self.bottom = saved.3;
        self.y = saved.1 + h + self.style.eff_spacing_md();
    }

    // -------------------------------------------------------------------------
    // Status Banners, Protection Pills, Progress Meters & Interactive Sliders
    // -------------------------------------------------------------------------

    pub fn status_banner(&mut self, title: &str, detail: &str, tone: Tone) {
        let h = self.style.scaled(64).clamp(62, 78);
        let rect = Rect::new(self.x, self.y, self.w, h);
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            if comp.is_metro() {
                comp.draw_glass_card(rect.x, rect.y, rect.w, rect.h, pal.card_bg, pal.card_border);
                comp.fill_rounded_rect_r(rect.x + 2, rect.y + 8, 4, rect.h - 16, 2, col, 255);
                comp.fill_rounded_rect_r(rect.x + 16, rect.y + (h - 34) / 2, 34, 34, 8, col, if pal.is_light { 26 } else { 52 });
                comp.fill_circle_aa(rect.x + 33, rect.y + h / 2, 6, col, 255);
                comp.fill_circle_aa(rect.x + 33, rect.y + h / 2, 2, 0xFFFFFF, 240);
                comp.draw_ui_clipped(rect.x + 62, rect.y + 13, rect.x + rect.w - 12, title, pal.text_primary);
                comp.draw_ui_clipped(rect.x + 62, rect.y + 36, rect.x + rect.w - 12, detail, pal.text_muted);
            } else {
                comp.draw_glass_card(rect.x, rect.y, rect.w, rect.h, pal.card_bg, col);
                comp.fill_rounded_rect_r(rect.x + 14, rect.y + (h - 34) / 2, 34, 34, 8, col, if pal.is_light { 34 } else { 60 });
                comp.stroke_rounded_rect_r(rect.x + 14, rect.y + (h - 34) / 2, 34, 34, 8, col, 185);
                comp.fill_circle_aa(rect.x + 31, rect.y + h / 2, 7, col, 255);
                comp.fill_circle_aa(rect.x + 31, rect.y + h / 2, 3, 0xFFFFFF, 235);
                comp.draw_ui_clipped(rect.x + 60, rect.y + 13, rect.x + rect.w - 12, title, pal.text_primary);
                comp.draw_ui_clipped(rect.x + 60, rect.y + 36, rect.x + rect.w - 12, detail, pal.text_muted);
            }
        }
        self.y += h + self.style.eff_spacing_md();
    }

    pub fn status_banner_icon(&mut self, icon: IconId, title: &str, detail: &str, tone: Tone) {
        let h = self.style.scaled(64).clamp(62, 78);
        let rect = Rect::new(self.x, self.y, self.w, h);
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            if comp.is_metro() {
                comp.draw_glass_card(rect.x, rect.y, rect.w, rect.h, pal.card_bg, pal.card_border);
                comp.fill_rounded_rect_r(rect.x + 2, rect.y + 8, 4, rect.h - 16, 2, col, 255);
                comp.fill_rounded_rect_r(rect.x + 14, rect.y + (h - 36) / 2, 36, 36, 8, col, if pal.is_light { 22 } else { 44 });
                comp.draw_icon_28(icon, rect.x + 18, rect.y + (h - 28) / 2, col);
                comp.draw_ui_clipped(rect.x + 60, rect.y + 13, rect.x + rect.w - 12, title, pal.text_primary);
                comp.draw_ui_clipped(rect.x + 60, rect.y + 36, rect.x + rect.w - 12, detail, pal.text_muted);
            } else {
                comp.draw_glass_card(rect.x, rect.y, rect.w, rect.h, pal.card_bg, col);
                comp.draw_icon_28(icon, rect.x + 14, rect.y + (h - 28) / 2, col);
                comp.draw_ui_clipped(rect.x + 54, rect.y + 13, rect.x + rect.w - 12, title, pal.text_primary);
                comp.draw_ui_clipped(rect.x + 54, rect.y + 36, rect.x + rect.w - 12, detail, pal.text_muted);
            }
        }
        self.y += h + self.style.eff_spacing_md();
    }

    pub fn status_pills(&mut self, items: &[(&str, bool)], cols: usize) {
        if items.is_empty() || cols == 0 {
            return;
        }
        let gap = self.style.eff_spacing_sm() + 2;
        let pill_w = (self.w - gap * (cols as i32 - 1)) / cols as i32;
        let pill_h = self.style.scaled(30).clamp(30, 38);
        let rows = (items.len() + cols - 1) / cols;
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let metro = comp.is_metro();
            for (i, &(label, ok)) in items.iter().enumerate() {
                let c = (i % cols) as i32;
                let r = (i / cols) as i32;
                let px = self.x + c * (pill_w + gap);
                let py = self.y + r * (pill_h + gap);
                let col = if ok { pal.positive } else { pal.caution };
                comp.fill_rounded_rect_r(px, py, pill_w, pill_h, 7, col, if pal.is_light { 24 } else { 46 });
                comp.stroke_rounded_rect_r(px, py, pill_w, pill_h, 7, col, if metro { 185 } else { 168 });
                comp.fill_circle_aa(px + 13, py + pill_h / 2, 4, col, 255);
                comp.draw_ui_clipped(px + 24, py + (pill_h - 16) / 2, px + pill_w - 6, label, pal.text_primary);
            }
        }
        self.y += (rows as i32) * (pill_h + gap);
    }

    pub fn progress(&mut self, label: &str, value_text: &str, pct: u32, tone: Tone) {
        if !label.is_empty() {
            self.section_title(label, Tone::Secondary);
        }
        let bh = self.style.progress_h;
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            let bar_w = if value_text.is_empty() { self.w } else { (self.w - 66).max(60) };
            comp.draw_progress_bar(self.x, self.y + 4, bar_w, bh, pct.clamp(1, 100), col);
            if !value_text.is_empty() {
                comp.draw_ui(self.x + self.w - 56, self.y - 1, value_text, pal.text_primary);
            }
        }
        self.y += bh + 14;
    }

    /// Interactive horizontal slider (`pct` in `0..=100`) with smooth AA circular thumb and
    /// click+drag support. Returns the slider track `Rect` for live dragging calculations.
    pub fn slider(
        &mut self,
        id: WidgetId,
        label: &str,
        value_text: &str,
        pct: u32,
        tone: Tone,
    ) -> Rect {
        if !label.is_empty() || !value_text.is_empty() {
            let hdr_h = self.style.scaled(22);
            if let UiBackend::Render { ref mut comp, .. } = self.backend {
                let pal = comp.palette();
                let col = Self::resolve_tone(&pal, tone);
                if !label.is_empty() {
                    comp.draw_ui_clipped(self.x, self.y, self.x + self.w - 64, label, pal.text_primary);
                }
                if !value_text.is_empty() {
                    let vw = comp.measure_ui(value_text);
                    comp.draw_ui((self.x + self.w - vw).max(self.x), self.y, value_text, col);
                }
            }
            self.y += hdr_h;
        }
        let track_h = 26;
        let rect = Rect::new(self.x, self.y, self.w, track_h);
        self.register_hit(id, rect);
        if let UiBackend::Render { ref mut comp, hovered } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            let hov = hovered == Some(id);
            comp.draw_slider(rect.x, rect.y, rect.w, rect.h, pct.min(100), col, hov);
        }
        self.y += track_h + self.style.eff_spacing_md();
        rect
    }

    /// Scrollable list container with automatic proportional vertical scrollbar + up/down step
    /// controls whenever `total_items > visible_rows`.
    #[allow(clippy::too_many_arguments)]
    pub fn scroll_list(
        &mut self,
        visible_rows: usize,
        total_items: usize,
        scroll_offset: usize,
        up_id: WidgetId,
        down_id: WidgetId,
        track_id: WidgetId,
        mut draw_row: impl FnMut(&mut Ui, usize),
    ) {
        let vis = visible_rows.max(1);
        let max_off = total_items.saturating_sub(vis);
        let start = scroll_offset.min(max_off);
        let end = (start + vis).min(total_items);
        let show_bar = total_items > vis;
        let bar_w = if show_bar { 18 } else { 0 };
        let gap = if show_bar { 6 } else { 0 };

        let saved = (self.x, self.y, self.w, self.bottom);
        let list_w = (self.w - bar_w - gap).max(60);
        self.w = list_w;
        for idx in start..end {
            draw_row(self, idx);
        }
        let end_y = self.y;
        let list_h = (end_y - saved.1).max(48);

        self.x = saved.0;
        self.w = saved.2;
        self.bottom = saved.3;

        if show_bar {
            let bx = saved.0 + list_w + gap;
            let by = saved.1;
            let btn_h = 16i32;
            let up_rect = Rect::new(bx, by, bar_w, btn_h);
            let dn_rect = Rect::new(bx, by + list_h - btn_h, bar_w, btn_h);
            let track_y = by + btn_h + 3;
            let track_h = (list_h - btn_h * 2 - 6).max(20);
            let track_rect = Rect::new(bx + 3, track_y, (bar_w - 6).max(8), track_h);

            self.register_hit(up_id, up_rect);
            self.register_hit(track_id, Rect::new(bx, track_y, bar_w, track_h));
            self.register_hit(down_id, dn_rect);

            if let UiBackend::Render { ref mut comp, hovered } = self.backend {
                let pal = comp.palette();
                let hov_up = hovered == Some(up_id);
                let hov_dn = hovered == Some(down_id);
                let hov_tr = hovered == Some(track_id);

                // Up arrow pill
                let up_col = if start == 0 {
                    pal.text_muted
                } else if hov_up {
                    pal.accent
                } else {
                    pal.text_secondary
                };
                comp.fill_rounded_rect_r(
                    up_rect.x,
                    up_rect.y,
                    up_rect.w,
                    up_rect.h,
                    5,
                    if hov_up { pal.accent } else { pal.card_bg },
                    if hov_up { 42 } else { 150 },
                );
                let ucx = up_rect.x + up_rect.w / 2;
                let ucy = up_rect.y + up_rect.h / 2;
                comp.draw_line_aa(ucx - 4, ucy + 2, ucx, ucy - 2, up_col);
                comp.draw_line_aa(ucx, ucy - 2, ucx + 4, ucy + 2, up_col);

                // Proportional vertical scrollbar thumb & track
                comp.draw_scrollbar(
                    track_rect.x,
                    track_rect.y,
                    track_rect.w,
                    track_rect.h,
                    start,
                    vis,
                    total_items,
                    pal.accent,
                    hov_tr,
                );

                // Down arrow pill
                let dn_col = if start >= max_off {
                    pal.text_muted
                } else if hov_dn {
                    pal.accent
                } else {
                    pal.text_secondary
                };
                comp.fill_rounded_rect_r(
                    dn_rect.x,
                    dn_rect.y,
                    dn_rect.w,
                    dn_rect.h,
                    5,
                    if hov_dn { pal.accent } else { pal.card_bg },
                    if hov_dn { 42 } else { 150 },
                );
                let dcx = dn_rect.x + dn_rect.w / 2;
                let dcy = dn_rect.y + dn_rect.h / 2;
                comp.draw_line_aa(dcx - 4, dcy - 2, dcx, dcy + 2, dn_col);
                comp.draw_line_aa(dcx, dcy + 2, dcx + 4, dcy - 2, dn_col);
            }
        }
        self.y = end_y;
    }

    // -------------------------------------------------------------------------
    // Buttons, Toggles, Choice Chips, Accent Swatches & List Rows
    // -------------------------------------------------------------------------

    pub fn button(&mut self, id: WidgetId, label: &str, kind: ButtonKind, active: bool) {
        self.button_row(&[(id, label, kind, active)]);
    }

    pub fn button_row(&mut self, items: &[(WidgetId, &str, ButtonKind, bool)]) {
        self.button_row_h(self.style.eff_button_h(), items);
    }

    pub fn button_row_h(&mut self, height: i32, items: &[(WidgetId, &str, ButtonKind, bool)]) {
        if items.is_empty() {
            return;
        }
        let gap = self.style.eff_spacing_sm() + 2;
        let bw = (self.w - gap * (items.len() as i32 - 1)) / items.len() as i32;
        for (i, &(id, label, kind, active)) in items.iter().enumerate() {
            let rect = Rect::new(self.x + (i as i32) * (bw + gap), self.y, bw, height);
            self.register_hit(id, rect);
            if let UiBackend::Render { ref mut comp, hovered } = self.backend {
                let pal = comp.palette();
                let hov = hovered == Some(id);
                let acc = Self::resolve_button_accent(&pal, kind);
                let btn_style: u8 = match kind {
                    ButtonKind::Primary | ButtonKind::Positive => 0,
                    ButtonKind::Danger => if active { 0 } else { 3 },
                    ButtonKind::Subtle => if active { 0 } else { 2 },
                    ButtonKind::Secondary => if active { 0 } else { 1 },
                };
                comp.draw_action_button(rect.x, rect.y, rect.w, rect.h, pal.btn_base, acc, btn_style, hov);
                let lw = comp.measure_ui(label);
                let fg = if btn_style == 0 || (btn_style == 3 && hov) {
                    0xFFFFFF
                } else if matches!(kind, ButtonKind::Danger) {
                    pal.danger
                } else if matches!(kind, ButtonKind::Subtle) && !hov {
                    pal.text_secondary
                } else {
                    pal.text_primary
                };
                comp.draw_ui_clipped(
                    rect.x + (rect.w - lw).max(6) / 2,
                    rect.y + (rect.h - 16) / 2,
                    rect.x + rect.w - 4,
                    label,
                    fg,
                );
            }
        }
        self.y += height + self.style.eff_spacing_md();
    }

    /// Render an executive toggle row with label on the left and a smooth rounded pill switch on the right.
    pub fn toggle_button(&mut self, id: WidgetId, label: &str, enabled: bool, width: i32) {
        let h = (self.style.eff_button_h() + 4).clamp(34, 46);
        let rw = width.min(self.w).max(160.min(self.w));
        let rect = Rect::new(self.x, self.y, rw, h);
        self.register_hit(id, rect);
        if let UiBackend::Render { ref mut comp, hovered } = self.backend {
            let pal = comp.palette();
            let hov = hovered == Some(id);
            let row_fill = if hov {
                if pal.is_light { 0xFFFFFF } else { 0x242C3D }
            } else if pal.is_light {
                0xFFFFFF
            } else {
                pal.card_bg
            };
            let a = if comp.has_translucency() {
                if hov { 228 } else { 184 }
            } else {
                255
            };
            comp.fill_rounded_rect_r(rect.x, rect.y, rect.w, rect.h, 8, row_fill, a);
            comp.stroke_rounded_rect_r(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                8,
                if hov { pal.accent } else { pal.card_border },
                if hov { 215 } else { 165 },
            );
            let sw_w = 42;
            let sw_h = 22;
            let sw_x = rect.x + rect.w - sw_w - 10;
            let sw_y = rect.y + (rect.h - sw_h) / 2;
            comp.draw_ui_clipped(
                rect.x + 12,
                rect.y + (rect.h - 16) / 2,
                sw_x - 8,
                label,
                pal.text_primary,
            );
            comp.draw_toggle_switch(sw_x, sw_y, sw_w, sw_h, pal.accent, enabled, hov);
        }
        self.y += h + self.style.eff_spacing_md();
    }

    /// Render a recessed executive text input box (`id`, `label`, `value`, `placeholder`, `focused`).
    pub fn input_field(
        &mut self,
        id: WidgetId,
        label: &str,
        value: &str,
        placeholder: &str,
        focused: bool,
    ) {
        let h = self.style.scaled(32).clamp(32, 42);
        let label_w = if label.is_empty() { 0 } else { self.style.scaled(126).min(self.w / 3) };
        let box_x = self.x + label_w;
        let box_w = (self.w - label_w).max(60);
        let rect = Rect::new(self.x, self.y, self.w, h);
        self.register_hit(id, rect);
        if let UiBackend::Render { ref mut comp, hovered } = self.backend {
            let pal = comp.palette();
            let hov = hovered == Some(id);
            if !label.is_empty() {
                comp.draw_ui_clipped(
                    self.x,
                    self.y + (h - 16) / 2,
                    box_x - 6,
                    label,
                    if focused { pal.accent } else { pal.text_secondary },
                );
            }
            comp.draw_input_box(box_x, self.y, box_w, h, pal.accent, focused, hov);
            let show_placeholder = value.is_empty() && !focused;
            let display = if show_placeholder { placeholder } else { value };
            let fg = if show_placeholder { pal.text_muted } else { pal.text_primary };
            comp.draw_ui_clipped(box_x + 10, self.y + (h - 16) / 2, box_x + box_w - 14, display, fg);
            if focused {
                let tw = comp.measure_ui(value).min((box_w - 22).max(0));
                comp.fill_rect_alpha(box_x + 10 + tw + 1, self.y + 7, 2, h - 14, pal.accent, 245);
            }
        }
        self.y += h + self.style.eff_spacing_sm() + 2;
    }

    pub fn chip_grid(&mut self, items: &[(WidgetId, &str, bool)], cols: usize, tone: Tone) {
        if items.is_empty() || cols == 0 {
            return;
        }
        let gap = self.style.eff_spacing_sm() + 2;
        let ch = (self.style.eff_button_h() - 2).clamp(26, 38);
        let cw = (self.w - gap * (cols as i32 - 1)) / cols as i32;
        let rows = (items.len() + cols - 1) / cols;
        for (i, &(id, label, active)) in items.iter().enumerate() {
            let c = (i % cols) as i32;
            let r = (i / cols) as i32;
            let rect = Rect::new(self.x + c * (cw + gap), self.y + r * (ch + gap), cw, ch);
            self.register_hit(id, rect);
            if let UiBackend::Render { ref mut comp, hovered } = self.backend {
                let pal = comp.palette();
                let acc = Self::resolve_tone(&pal, tone);
                let hov = hovered == Some(id);
                comp.draw_choice_chip(rect.x, rect.y, rect.w, rect.h, acc, active, hov);
                let lw = comp.measure_ui(label);
                let tx = if active {
                    (rect.x + 16 + (rect.w - 20 - lw) / 2).max(rect.x + 14)
                } else {
                    (rect.x + (rect.w - lw) / 2).max(rect.x + 6)
                };
                let fg = if active {
                    if pal.is_light { acc } else { 0xFFFFFF }
                } else if hov {
                    pal.text_primary
                } else {
                    pal.text_secondary
                };
                comp.draw_ui_clipped(tx, rect.y + (rect.h - 16) / 2, rect.x + rect.w - 6, label, fg);
            }
        }
        self.y += (rows as i32) * (ch + gap) + 2;
    }

    pub fn accent_swatch_grid(&mut self, base_id: usize, selected_idx: usize, cols: usize) {
        let cols = cols.max(1);
        let gap = self.style.eff_spacing_sm() + 2;
        let cw = (self.w - gap * (cols as i32 - 1)) / cols as i32;
        let ch = self.style.eff_button_h().clamp(28, 38);
        let rows = (ACCENT_PRESETS.len() + cols - 1) / cols;
        for (i, preset) in ACCENT_PRESETS.iter().enumerate() {
            let c = (i % cols) as i32;
            let r = (i / cols) as i32;
            let rect = Rect::new(self.x + c * (cw + gap), self.y + r * (ch + gap), cw, ch);
            let id = WidgetId(base_id + i);
            self.register_hit(id, rect);
            if let UiBackend::Render { ref mut comp, hovered } = self.backend {
                let pal = comp.palette();
                let col = if pal.is_light { preset.light_accent } else { preset.dark_accent };
                let active = i == selected_idx;
                let hov = hovered == Some(id);
                let rad = if comp.is_metro() { 7 } else { (rect.h / 2).clamp(8, 15) };
                if active {
                    comp.fill_rounded_rect_r(rect.x, rect.y, rect.w, rect.h, rad, col, if pal.is_light { 30 } else { 54 });
                    comp.stroke_rounded_rect_r(rect.x, rect.y, rect.w, rect.h, rad, col, 240);
                } else {
                    let fill = if hov {
                        if pal.is_light { 0xFFFFFF } else { 0x253247 }
                    } else if pal.is_light {
                        0xF8FAFC
                    } else {
                        0x1B2434
                    };
                    let a = if comp.has_translucency() {
                        if hov { 224 } else { 176 }
                    } else {
                        255
                    };
                    comp.fill_rounded_rect_r(rect.x, rect.y, rect.w, rect.h, rad, fill, a);
                    comp.stroke_rounded_rect_r(rect.x, rect.y, rect.w, rect.h, rad, if hov { col } else { pal.card_border }, 180);
                }
                comp.fill_circle_aa(rect.x + 16, rect.y + rect.h / 2, 7, col, 255);
                if active {
                    comp.fill_circle_aa(rect.x + 16, rect.y + rect.h / 2, 2, 0xFFFFFF, 255);
                }
                comp.draw_ui_clipped(
                    rect.x + 30,
                    rect.y + (rect.h - 16) / 2,
                    rect.x + rect.w - 6,
                    preset.name,
                    if active {
                        if pal.is_light { col } else { 0xFFFFFF }
                    } else {
                        pal.text_primary
                    },
                );
            }
        }
        self.y += (rows as i32) * (ch + gap);
    }

    /// Render a live visual thumbnail grid of ZirvOS curated wallpapers (`WALLPAPER_PRESETS`).
    /// Scenic nature cards include miniature landscape motifs (pines, winding river, green hills,
    /// snow-capped alpine peaks) alongside their Light/Dark gradient preview and active badge.
    pub fn wallpaper_grid(&mut self, base_id: usize, selected_idx: usize, cols: usize) {
        let cols = cols.max(1);
        let gap = self.style.spacing_sm + 2;
        let cw = (self.w - gap * (cols as i32 - 1)) / cols as i32;
        let ch = if WALLPAPER_PRESETS.len() > 6 { 44 } else { 54 };
        let rows = (WALLPAPER_PRESETS.len() + cols - 1) / cols;
        for (i, wp) in WALLPAPER_PRESETS.iter().enumerate() {
            let c = (i % cols) as i32;
            let r = (i / cols) as i32;
            let rect = Rect::new(self.x + c * (cw + gap), self.y + r * (ch + gap), cw, ch);
            let id = WidgetId(base_id + i);
            self.register_hit(id, rect);
            if let UiBackend::Render { ref mut comp, hovered } = self.backend {
                let pal = comp.palette();
                let active = i == selected_idx % WALLPAPER_PRESETS.len();
                let hov = hovered == Some(id);
                let (c_top, c_mid, c_bot) = if pal.is_light {
                    (wp.light_top, wp.light_mid, wp.light_bot)
                } else {
                    (wp.dark_top, wp.dark_mid, wp.dark_bot)
                };

                // Mini 3-stop smooth vertical wallpaper preview gradient
                let inner_x = rect.x + 2;
                let inner_y = rect.y + 2;
                let inner_w = (rect.w - 4).max(4);
                let inner_h = (rect.h - 4).max(4);
                let strip_h = 18;
                let art_h = (inner_h - strip_h + 1).max(12);
                for dy in 0..art_h {
                    let ty = ((dy * 510) / art_h.max(1)).clamp(0, 510);
                    let row_col = if ty < 255 {
                        blend_rgb_fast(c_top, c_mid, ty as u32)
                    } else {
                        blend_rgb_fast(c_mid, c_bot, (ty - 255) as u32)
                    };
                    comp.fill_rect(inner_x, inner_y + dy, inner_w, 1, row_col);
                }

                // Miniature scenic landscape silhouette motifs for scenic nature presets
                let art_bot = inner_y + art_h;
                match i {
                    1 => {
                        // Pine Forest thumbnail: mini sun + evergreen pine silhouettes
                        comp.fill_circle_aa(inner_x + (inner_w * 74) / 100, inner_y + 7, 5, if pal.is_light { 0xFEF08A } else { 0xBAE6FD }, 175);
                        let tree_col = if pal.is_light { 0x0F3D2E } else { 0x06201A };
                        for &(px_pct, th) in &[(14, 15), (26, 12), (42, 10), (62, 12), (82, 16)] {
                            let tx = inner_x + (inner_w * px_pct) / 100;
                            for s in 0..th {
                                let hw = (s * 4) / th.max(1);
                                comp.fill_rect(tx - hw, art_bot - th + s, hw * 2 + 1, 1, tree_col);
                            }
                        }
                    }
                    2 => {
                        // River Valley thumbnail: green banks + winding crystal-blue river
                        let hill_c = if pal.is_light { 0x22C55E } else { 0x0D4236 };
                        let riv_c = if pal.is_light { 0x38BDF8 } else { 0x0EA5E9 };
                        comp.fill_rect(inner_x, art_bot - 11, inner_w, 11, hill_c);
                        for dy in 0..11 {
                            let rx = inner_x + inner_w / 2 + ((dy - 5) * 3) / 2;
                            let rw = 3 + dy * 2;
                            comp.fill_rect((rx - rw / 2).max(inner_x), art_bot - 11 + dy, rw.min(inner_w), 1, riv_c);
                        }
                    }
                    3 => {
                        // Lush Meadow thumbnail: bright sun + rolling green layered hills
                        comp.fill_circle_aa(inner_x + (inner_w * 24) / 100, inner_y + 7, 5, if pal.is_light { 0xFEF08A } else { 0x34D399 }, 195);
                        comp.fill_rect(inner_x, art_bot - 10, inner_w, 5, if pal.is_light { 0x4ADE80 } else { 0x0F513C });
                        comp.fill_rect(inner_x, art_bot - 6, inner_w, 6, if pal.is_light { 0x16A34A } else { 0x072E22 });
                    }
                    4 => {
                        // Alpine Lake thumbnail: snow-capped triangular peaks + calm lake sheen
                        let pk_c = if pal.is_light { 0x475569 } else { 0x283254 };
                        let sn_c = if pal.is_light { 0xFFFFFF } else { 0xE2E8F0 };
                        let lake_y = art_bot - 7;
                        for &(px_pct, ph) in &[(28, 13), (58, 16), (82, 12)] {
                            let tx = inner_x + (inner_w * px_pct) / 100;
                            for s in 0..ph {
                                let hw = (s * 13) / ph.max(1);
                                let col = if s < ph / 3 { sn_c } else { pk_c };
                                comp.fill_rect((tx - hw).max(inner_x), lake_y - ph + s, (hw * 2 + 1).min(inner_w), 1, col);
                            }
                        }
                        comp.fill_rect(inner_x, lake_y, inner_w, 7, if pal.is_light { 0x1E4E6E } else { 0x0C223D });
                    }
                    _ => {
                        // Abstract glow orb
                        comp.fill_circle_aa(
                            rect.x + (rect.w * 72) / 100,
                            rect.y + 12,
                            9,
                            if pal.is_light { 0xFFFFFF } else { c_bot },
                            if pal.is_light { 95 } else { 75 },
                        );
                    }
                }
                comp.fill_rect_alpha(inner_x, inner_y, inner_w, art_h / 2, 0xFFFFFF, if pal.is_light { 28 } else { 14 });

                // Sleek translucent dark glass bottom caption strip (zero opaque white block)
                let strip_y = rect.y + rect.h - strip_h - 1;
                comp.fill_rect_alpha(
                    rect.x + 1,
                    strip_y,
                    rect.w - 2,
                    strip_h,
                    if active { pal.accent } else { 0x070D1A },
                    if active { 225 } else { 165 },
                );
                comp.draw_ui_fixed(
                    rect.x + 8,
                    strip_y + 1,
                    rect.x + rect.w - 8,
                    wp.name,
                    0xFFFFFF,
                );

                // Selection indicator dot in top-right corner when active
                if active {
                    comp.fill_circle_aa(rect.x + rect.w - 11, rect.y + 10, 5, pal.accent, 255);
                    comp.fill_circle_aa(rect.x + rect.w - 11, rect.y + 10, 2, 0xFFFFFF, 255);
                }

                // Smooth AA rounded outer rim
                let rim = if active { pal.accent } else if hov { pal.info } else { pal.card_border };
                comp.stroke_rounded_rect_r(rect.x, rect.y, rect.w, rect.h, 6, rim, if active || hov { 245 } else { 195 });
                if active {
                    comp.stroke_rounded_rect_r(rect.x + 1, rect.y + 1, rect.w - 2, rect.h - 2, 5, pal.accent, 225);
                }
            }
        }
        self.y += (rows as i32) * (ch + gap);
    }

    pub fn list_row(&mut self, id: WidgetId, primary: &str, right_badge: &str, selected: bool) {
        let rh = (self.style.eff_row_h() + 2).clamp(28, 42);
        let rect = Rect::new(self.x, self.y, self.w, rh - 2);
        self.register_hit(id, rect);
        if let UiBackend::Render { ref mut comp, hovered } = self.backend {
            let pal = comp.palette();
            let hov = hovered == Some(id);
            if selected {
                comp.fill_rounded_rect_r(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    6,
                    pal.accent,
                    if pal.is_light { 26 } else { 50 },
                );
                comp.fill_rounded_rect_r(rect.x + 2, rect.y + 5, 3, (rect.h - 10).max(8), 2, pal.accent, 255);
            } else if hov {
                comp.fill_rounded_rect_r(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    6,
                    if pal.is_light { 0x0F172A } else { 0xFFFFFF },
                    if pal.is_light { 14 } else { 20 },
                );
            } else {
                comp.fill_rect_alpha(rect.x + 8, rect.y + rect.h, (rect.w - 16).max(0), 1, pal.divider, 90);
            }
            let badge_w = if right_badge.is_empty() {
                0
            } else {
                comp.measure_ui(right_badge) + 22
            };
            let fg = if selected {
                if pal.is_light { pal.accent } else { 0xFFFFFF }
            } else {
                pal.text_primary
            };
            comp.draw_ui_clipped(
                rect.x + 12,
                rect.y + (rect.h - 16) / 2,
                rect.x + rect.w - badge_w - 6,
                primary,
                fg,
            );
            if !right_badge.is_empty() {
                let bw = comp.measure_ui(right_badge);
                let pill_w = bw + 14;
                let pill_h = 20;
                let px = rect.x + rect.w - pill_w - 6;
                let py = rect.y + (rect.h - pill_h) / 2;
                let is_connected_badge = right_badge.starts_with("Connected")
                    || right_badge.starts_with("Audio Active")
                    || right_badge.starts_with("Shared Audio")
                    || right_badge.starts_with("Online");
                let pill_col = if is_connected_badge {
                    pal.positive
                } else if selected {
                    pal.accent
                } else if pal.is_light {
                    0x64748B
                } else {
                    0x94A3B8
                };
                let pill_a = if is_connected_badge || selected {
                    if pal.is_light { 28 } else { 52 }
                } else if pal.is_light {
                    20
                } else {
                    34
                };
                comp.fill_rounded_rect_r(px, py, pill_w, pill_h, 10, pill_col, pill_a);
                let bfg = if is_connected_badge {
                    pal.positive
                } else if selected {
                    if pal.is_light { pal.accent } else { 0xFFFFFF }
                } else {
                    pal.text_muted
                };
                comp.draw_ui(px + 7, py + 2, right_badge, bfg);
            }
        }
        self.y += rh;
    }

    // -------------------------------------------------------------------------
    // Content-Only Semantic Engine Widgets (Apps supply ONLY data & logic!)
    // -------------------------------------------------------------------------

    /// Semantic ZirvOS brand identity header (emblem + version + BETA badge + subtitle).
    pub fn os_brand_header(&mut self, version_title: &str, subtitle: &str) {
        let r = Rect::new(self.x, self.y, self.w, 50);
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            comp.draw_zirvos_mark(r.x, r.y + 2, 44, pal.accent, false);
            let tw = font_ui_15().measure_str(version_title);
            comp.draw_ui(r.x + 56, r.y + 6, version_title, pal.accent);
            comp.draw_beta_badge(r.x + 56 + tw + 8, r.y + 4);
            comp.draw_ui_clipped(r.x + 56, r.y + 26, r.x + r.w, subtitle, pal.text_muted);
        }
        self.y += r.h + self.style.spacing_sm;
    }

    /// Multi-line text editor surface managed entirely by the OS UI engine.
    pub fn text_editor(&mut self, height: i32, text: &str, focused: bool, selected_all: bool) {
        let r = Rect::new(self.x, self.y, self.w, height.max(48));
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let f = font_ui_15();
            let line_h = 22i32;
            let max_x = r.x + r.w - 4;
            let max_y = r.y + r.h - 18;
            let mut cx = r.x;
            let mut cy = r.y;

            if selected_all && !text.is_empty() {
                comp.fill_rounded_rect_r(r.x - 2, r.y - 2, r.w + 4, r.h + 4, 6, pal.accent, 36);
            }
            for b in text.bytes() {
                if b == b'\n' {
                    cx = r.x;
                    cy += line_h;
                    if cy > max_y {
                        break;
                    }
                    continue;
                }
                let adv = f.advance(b);
                if cx + adv > max_x {
                    cx = r.x;
                    cy += line_h;
                    if cy > max_y {
                        break;
                    }
                }
                let ch = [b];
                if let Ok(s) = core::str::from_utf8(&ch) {
                    comp.draw_ui(cx, cy, s, pal.text_primary);
                }
                cx += adv;
            }
            if focused && cy <= max_y {
                comp.fill_rect(cx + 1, cy + 2, 2, 16, pal.accent);
            }
        }
        self.y += r.h + self.style.spacing_sm;
    }

    /// Real-time telemetry sparkline chart governed by the active OS visual style.
    pub fn sparkline(&mut self, height: i32, samples: &[u8], tone: Tone) {
        let r = Rect::new(self.x, self.y, self.w, height.max(36));
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let col = Self::resolve_tone(&pal, tone);
            comp.draw_sparkline_graph(r.x, r.y, r.w, r.h, samples, col);
        }
        self.y += r.h + self.style.spacing_sm;
    }

    /// Evenly spaced centered column header strip (e.g., Calendar weekdays or tables).
    pub fn column_headers(&mut self, labels: &[&str], accent_ends: bool) {
        if labels.is_empty() {
            return;
        }
        let r = Rect::new(self.x, self.y, self.w, 20);
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let cw = r.w / labels.len() as i32;
            let last = labels.len() - 1;
            for (i, &lbl) in labels.iter().enumerate() {
                let ww = font_ui_15().measure_str(lbl);
                let col = if accent_ends && (i == 0 || i == last) {
                    pal.accent
                } else {
                    pal.text_muted
                };
                comp.draw_ui(r.x + (i as i32) * cw + (cw - ww) / 2, r.y, lbl, col);
            }
        }
        self.y += r.h + self.style.spacing_sm;
    }

    /// Color palette swatch selector strip + right-aligned status text (adapts Metro vs Glass).
    pub fn color_swatch_bar(&mut self, colors: &[u32], selected: Option<usize>, status: &str) -> Rect {
        let r = Rect::new(self.x, self.y, self.w, 28);
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let metro = comp.is_metro();
            for (i, &col) in colors.iter().enumerate() {
                let sx = r.x + (i as i32) * 28;
                let sy = r.y + 2;
                let sel = selected == Some(i);
                if metro {
                    comp.fill_rounded_rect_r(sx, sy, 24, 24, 6, col, 255);
                } else {
                    comp.fill_rounded_rect(sx, sy, 24, 24, col, 255);
                    comp.fill_rect_alpha(sx + 2, sy + 2, 20, 9, 0xFFFFFF, 68);
                }
                comp.stroke_rounded_rect_r(sx, sy, 24, 24, 6, if sel { pal.accent } else { pal.card_border }, if sel { 255 } else { 190 });
                if sel {
                    comp.stroke_rounded_rect_r(sx - 1, sy - 1, 26, 26, 7, pal.accent, 235);
                }
            }
            if !status.is_empty() {
                let sw_txt = font_ui_15().measure_str(status);
                comp.draw_ui_clipped(r.x + r.w - sw_txt - 2, r.y + 6, r.x + r.w, status, pal.text_muted);
            }
        }
        self.y += r.h + self.style.spacing_sm;
        r
    }

    /// Pixel bitmap drawing stage centered inside OS-styled border chrome (for Paint apps).
    pub fn pixel_grid(&mut self, height: i32, grid_w: usize, grid_h: usize, pixels: &[u32]) -> Rect {
        let r = Rect::new(self.x, self.y, self.w, height.max(64));
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let scale = ((r.w - 8) / grid_w.max(1) as i32)
                .min((r.h - 8) / grid_h.max(1) as i32)
                .clamp(2, 5);
            let cw = grid_w as i32 * scale;
            let ch = grid_h as i32 * scale;
            let cx = r.x + (r.w - cw) / 2;
            let cy = r.y + (r.h - ch).max(0) / 2;
            if comp.is_metro() {
                comp.fill_rect_alpha(cx - 3, cy - 3, cw + 6, ch + 6, pal.card_border, 255);
            } else {
                comp.fill_rounded_rect(cx - 3, cy - 3, cw + 6, ch + 6, pal.card_border, 220);
            }
            for py in 0..grid_h {
                let sy = cy + py as i32 * scale;
                let row = py * grid_w;
                if row + grid_w > pixels.len() {
                    break;
                }
                for px in 0..grid_w {
                    comp.fill_rect(cx + px as i32 * scale, sy, scale, scale, pixels[row + px]);
                }
            }
            comp.stroke_rect_alpha(cx - 1, cy - 1, cw + 2, ch + 2, pal.accent, 180);
        }
        self.y += r.h + self.style.spacing_sm;
        r
    }

    /// Semantic presentation slide preview canvas (adapts cleanly to Modern Metro vs Crystal Glass).
    #[allow(clippy::too_many_arguments)]
    pub fn slide_stage(
        &mut self,
        height: i32,
        title: &str,
        body: &str,
        slide_no: &str,
        footer_hint: &str,
        theme_rgb: u32,
        presenting: bool,
    ) {
        let r = Rect::new(self.x, self.y, self.w, height.max(120));
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let metro = comp.is_metro();
            if metro {
                comp.fill_rounded_rect_r(r.x, r.y, r.w, r.h, 8, 0x111722, 248);
                comp.fill_rounded_rect_r(r.x + 2, r.y + 1, r.w - 4, 6, 3, theme_rgb, 255);
                comp.stroke_rounded_rect_r(r.x, r.y, r.w, r.h, 8, theme_rgb, 225);
            } else {
                comp.fill_gradient_v(r.x, r.y, r.w, r.h, 0x0B1528, 0x162642);
                comp.fill_rounded_rect_r(r.x, r.y, r.w, 8, 2, theme_rgb, 255);
                comp.stroke_rounded_rect_r(r.x, r.y, r.w, r.h, 8, theme_rgb, 185);
            }
            comp.draw_zirvos_mark(r.x + r.w - 48, r.y + 18, 30, theme_rgb, false);

            let tw = font_ui_28().measure_str(title);
            let tx = if presenting { r.x + (r.w - tw) / 2 } else { r.x + 28 };
            comp.draw_heading(tx.max(r.x + 18), r.y + 24, title, 0xF8FAFC);
            comp.fill_rect_alpha(r.x + 28, r.y + 66, (r.w - 56).max(40), 2, theme_rgb, 220);

            let mut cy = r.y + 84;
            for line in body.lines() {
                if cy + 22 > r.y + r.h - 26 {
                    break;
                }
                comp.draw_ui_clipped(r.x + 32, cy, r.x + r.w - 24, line, 0xE2E8F0);
                cy += 24;
            }
            let nw = font_ui_15().measure_str(slide_no);
            comp.draw_ui(r.x + r.w - nw - 16, r.y + r.h - 24, slide_no, 0x94A3B8);
            comp.draw_ui(r.x + 18, r.y + r.h - 24, footer_hint, 0x94A3B8);
        }
        self.y += r.h + self.style.spacing_sm;
    }

    /// Semantic rich document viewport (used by ZirvWeb Browser and help viewers).
    pub fn document_view(&mut self, height: i32, page_title: &str, blocks: &[DocBlock<'_>], scroll: usize) {
        let r = Rect::new(self.x, self.y, self.w, height.max(120));
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let pal = comp.palette();
            let page_bg = if pal.is_light { 0xFFFFFF } else { 0x0E1625 };
            let page_fg = if pal.is_light { 0x0F172A } else { 0xE2E8F0 };
            comp.fill_rounded_rect_r(r.x, r.y, r.w, r.h, 8, page_bg, 248);
            comp.stroke_rounded_rect_r(r.x, r.y, r.w, r.h, 8, pal.card_border, 195);
            comp.fill_rounded_rect_r(r.x + 2, r.y + 2, r.w - 4, 24, 6, pal.sidebar_bg, 238);
            comp.draw_ui_clipped(r.x + 12, r.y + 5, r.x + r.w - 12, page_title, pal.text_secondary);

            let mut cy = r.y + 36;
            for b in blocks.iter().skip(scroll) {
                if cy + 20 > r.y + r.h - 8 {
                    break;
                }
                match b.kind {
                    DocBlockKind::Heading1 => {
                        let col = b.fg_rgb.unwrap_or(pal.accent);
                        comp.draw_heading(r.x + 16, cy, b.text, col);
                        cy += 34;
                    }
                    DocBlockKind::Heading2 => {
                        let col = b.fg_rgb.unwrap_or(pal.accent);
                        comp.draw_ui_clipped(r.x + 16, cy, r.x + r.w - 16, b.text, col);
                        comp.fill_rect_alpha(r.x + 16, cy + 18, font_ui_15().measure_str(b.text).min(r.w - 32), 1, col, 130);
                        cy += 24;
                    }
                    DocBlockKind::Bullet => {
                        let col = b.fg_rgb.unwrap_or(page_fg);
                        comp.fill_circle_aa(r.x + 24, cy + 8, 3, pal.accent, 235);
                        comp.draw_ui_clipped(r.x + 34, cy, r.x + r.w - 16, b.text, col);
                        cy += 21;
                    }
                    DocBlockKind::Code | DocBlockKind::JsConsole => {
                        let bg = b.bg_rgb.unwrap_or(0x0B1528);
                        let fg = b.fg_rgb.unwrap_or(0x38BDF8);
                        comp.fill_rounded_rect_r(r.x + 14, cy - 2, r.w - 28, 22, 5, bg, 238);
                        comp.draw_mono(r.x + 22, cy + 2, r.x + r.w - 20, b.text, fg);
                        cy += 26;
                    }
                    DocBlockKind::Link => {
                        let col = b.fg_rgb.unwrap_or(0x2563EB);
                        comp.draw_ui_clipped(r.x + 16, cy, r.x + r.w - 16, b.text, col);
                        let lw = font_ui_15().measure_str(b.text).min(r.w - 32);
                        comp.fill_rect_alpha(r.x + 16, cy + 16, lw, 1, col, 200);
                        cy += 21;
                    }
                    DocBlockKind::Rule => {
                        comp.fill_rect_alpha(r.x + 16, cy + 6, r.w - 32, 1, pal.divider, 180);
                        cy += 14;
                    }
                    DocBlockKind::Paragraph => {
                        if let Some(bg) = b.bg_rgb {
                            comp.fill_rounded_rect_r(r.x + 14, cy - 2, r.w - 28, 22, 5, bg, 182);
                        }
                        let col = b.fg_rgb.unwrap_or(page_fg);
                        comp.draw_ui_clipped(r.x + 16, cy, r.x + r.w - 16, b.text, col);
                        cy += 21;
                    }
                }
            }
        }
        self.y += r.h + self.style.spacing_sm;
    }

    /// Semantic animated hero spotlight banner (renders as a crisp Modern Metro Live Tile or
    /// luminous rounded Crystal Glass showcase automatically).
    #[allow(clippy::too_many_arguments)]
    pub fn hero_spotlight(
        &mut self,
        height: i32,
        icon: IconId,
        badge: &str,
        version: &str,
        title: &str,
        subtitle_mono: &str,
        vibe: (u32, u32, u32, u32, u32),
        app_colors: (u32, u32),
        frame: u32,
    ) {
        let r = Rect::new(self.x, self.y, self.w, height.max(64));
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let prev_clip = comp.clip_rect();
            comp.set_clip(prev_clip.intersect(DirtyRect::new(r.x, r.y, r.w, r.h)));
            let metro = comp.is_metro();
            let pulse = ((sdk_sin64(frame / 2) + 100) * 60) / 200;
            let top_c = blend_rgb_fast(vibe.0, app_colors.0, pulse as u32);
            let bot_c = blend_rgb_fast(vibe.1, app_colors.1, (35 + pulse / 2) as u32);
            comp.fill_gradient_v(r.x, r.y, r.w, r.h, top_c, bot_c);

            let ox1 = r.x + r.w / 4 + (sdk_cos64(frame / 2) * (r.w / 5)) / 100;
            let oy1 = r.y + r.h / 2 + (sdk_sin64(frame / 3) * 18) / 100;
            comp.draw_radial_glow(ox1, oy1, 56, vibe.2, if metro { 75 } else { 120 });

            let ox2 = r.x + (r.w * 3) / 4 + (sdk_sin64(frame / 2 + 20) * (r.w / 6)) / 100;
            let oy2 = r.y + r.h / 2 + (sdk_cos64(frame / 2 + 12) * 18) / 100;
            comp.draw_radial_glow(ox2, oy2, 62, vibe.3, if metro { 80 } else { 125 });

            let eq_x0 = r.x + r.w - 118;
            for b in 0..8i32 {
                let bh = 10 + ((sdk_sin64(frame * 2 + (b as u32) * 9) + 100) * 20) / 100;
                let bar_c = if b % 2 == 0 { vibe.3 } else { vibe.2 };
                comp.fill_rounded_rect_r(eq_x0 + b * 12, r.y + r.h - 14 - bh, 8, bh, 3, bar_c, 220);
            }

            if !metro {
                for s in 0..5i32 {
                    let sx = r.x + 280 + s * 78 + (sdk_cos64(frame + (s as u32) * 14) * 14) / 100;
                    let sy = r.y + 16 + ((s * 13) % 44) + (sdk_sin64(frame * 2 + (s as u32) * 11) * 6) / 100;
                    let sr = if (frame + (s as u32) * 7) % 24 < 12 { 3 } else { 2 };
                    comp.fill_circle_aa(sx, sy, sr, vibe.4, 220);
                }
            }

            let bob = if metro { 0 } else { (sdk_sin64(frame * 2) * 3) / 100 };
            if metro {
                comp.fill_rounded_rect_r(r.x + 14, r.y + 15, 46, 46, 10, app_colors.0, 235);
                comp.draw_icon_28(icon, r.x + 23, r.y + 24, 0xFFFFFF);
                comp.fill_rounded_rect_r(r.x + 72, r.y + 10, 140, 19, 6, vibe.2, 230);
            } else {
                comp.fill_rounded_rect_r(r.x + 14, r.y + 15 + bob, 46, 46, 12, 0x050A14, 150);
                comp.stroke_rounded_rect_r(r.x + 14, r.y + 15 + bob, 46, 46, 12, app_colors.1, 235);
                comp.draw_icon_28(icon, r.x + 23, r.y + 24 + bob, app_colors.1);
                comp.fill_rounded_rect_r(r.x + 72, r.y + 10, 140, 19, 5, vibe.2, 220);
            }
            comp.draw_ui(r.x + 80, r.y + 12, badge, 0xFFFFFF);
            comp.draw_ui(r.x + 220, r.y + 12, version, 0xFFFFFF);
            comp.draw_beta_badge(r.x + 252, r.y + 10);
            comp.draw_ui_clipped(r.x + 72, r.y + 32, r.x + r.w - 130, title, 0xFFFFFF);
            comp.draw_font_text(&font_mono_14(), r.x + 72, r.y + 54, r.x + r.w - 126, subtitle_mono, 0xE2E8F0);

            comp.fill_rect_alpha(r.x + 8, r.y + 1, (r.w - 16).max(0), 1, 0xFFFFFF, if metro { 58 } else { 95 });
            comp.stroke_rounded_rect_r(r.x, r.y, r.w, r.h, 8, vibe.3, 215);
            comp.set_clip(prev_clip);
        }
        self.y += r.h + self.style.spacing_sm;
    }

    /// Semantic live app-preview stage (adapts geometry cleanly between Modern Metro and Crystal Glass).
    #[allow(clippy::too_many_arguments)]
    pub fn preview_stage(
        &mut self,
        height: i32,
        title: &str,
        badge_text: &str,
        url_label: &str,
        grad_top: u32,
        grad_bot: u32,
        accent: u32,
        style_kind: u8,
        frame: u32,
        particles: &[MediaConfetti],
    ) {
        let r = Rect::new(self.x, self.y, self.w, height.max(96));
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            let prev_clip = comp.clip_rect();
            comp.set_clip(prev_clip.intersect(DirtyRect::new(r.x, r.y, r.w, r.h)));
            let metro = comp.is_metro();
            comp.fill_gradient_v(r.x, r.y, r.w, r.h, grad_top, grad_bot);
            let gx = r.x + r.w / 2 + (sdk_cos64(frame / 2) * (r.w / 4)) / 100;
            let gy = r.y + r.h / 2 + (sdk_sin64(frame / 3) * (r.h / 5)) / 100;
            comp.draw_radial_glow(gx, gy, 58, accent, if metro { 65 } else { 95 });

            let stage = Rect::new(r.x + 12, r.y + 28, (r.w - 24).max(40), (r.h - 62).max(24));
            comp.fill_rounded_rect_r(stage.x, stage.y, stage.w, stage.h, 6, 0x050A14, 138);
            comp.stroke_rounded_rect_r(stage.x, stage.y, stage.w, stage.h, 6, accent, 160);

            match style_kind {
                0 => {
                    for row in 0..4i32 {
                        let lw = ((stage.w - 40) * (95 - row * 14)) / 100;
                        let y = stage.y + 10 + row * 14;
                        comp.fill_rect_alpha(stage.x + 14, y, lw.max(20), 6, if row == 0 { accent } else { 0xCBD5E1 }, 195);
                    }
                    if (frame / 10) % 2 == 0 {
                        comp.fill_rect(stage.x + 14 + ((stage.w - 40) * 53) / 100 + 4, stage.y + 50, 3, 10, accent);
                    }
                }
                1 => {
                    let bars = 7i32;
                    let bw = ((stage.w - 48) / bars).clamp(10, 32);
                    for b in 0..bars {
                        let bh = 12 + ((sdk_sin64(frame * 2 + (b as u32) * 10) + 100) * (stage.h - 28)) / 220;
                        let bx = stage.x + 20 + b * (bw + 5);
                        let col = if b % 2 == 0 { accent } else { 0x38BDF8 };
                        comp.fill_rect_alpha(bx, stage.y + stage.h - 8 - bh, bw, bh, col, 220);
                    }
                }
                2 => {
                    let bob = (sdk_sin64(frame * 2) * 4) / 100;
                    comp.fill_rect_alpha(stage.x + 18, stage.y + 10 + bob, stage.w / 2 - 20, stage.h - 20, accent, 135);
                    comp.fill_rect_alpha(stage.x + stage.w / 2 + 6, stage.y + 12 - bob, stage.w / 2 - 24, stage.h / 2 - 12, 0xF472B6, 155);
                    comp.fill_rect_alpha(stage.x + stage.w / 2 + 6, stage.y + stage.h / 2 + 6, stage.w / 2 - 24, stage.h / 2 - 16, 0x38BDF8, 140);
                }
                3 => {
                    comp.fill_rect_alpha(stage.x + 10, stage.y + 7, stage.w - 20, 12, 0x1E293B, 215);
                    comp.fill_circle_aa(stage.x + 18, stage.y + 13, 3, 0xFB7185, 230);
                    comp.fill_circle_aa(stage.x + 28, stage.y + 13, 3, 0xFBBF24, 230);
                    comp.fill_circle_aa(stage.x + 38, stage.y + 13, 3, 0x34D399, 230);
                    let card_w = (stage.w - 36) / 3;
                    for c_i in 0..3i32 {
                        let dy = (sdk_sin64(frame * 2 + (c_i as u32) * 18) * 3) / 100;
                        comp.fill_rect_alpha(
                            stage.x + 12 + c_i * (card_w + 6),
                            stage.y + 26 + dy,
                            card_w,
                            (stage.h - 36).max(12),
                            if c_i == 1 { accent } else { 0x334155 },
                            195,
                        );
                    }
                }
                4 => {
                    const COLS: [u32; 4] = [0xF472B6, 0x38BDF8, 0xFACC15, 0x34D399];
                    for row in 0..4i32 {
                        let indent = (row % 3) * 14;
                        let w1 = 26 + ((sdk_sin64(frame + (row as u32) * 13) + 100) * 18) / 100;
                        let y = stage.y + 10 + row * 14;
                        comp.fill_rect_alpha(stage.x + 14 + indent, y, w1, 6, COLS[row as usize], 225);
                        comp.fill_rect_alpha(stage.x + 14 + indent + w1 + 8, y, (stage.w - 60 - indent - w1).max(16), 6, 0x94A3B8, 165);
                    }
                }
                5 => {
                    let mid_y = stage.y + stage.h / 2;
                    let mut prev_x = stage.x + 10;
                    let mut prev_y = mid_y;
                    let steps = 16i32;
                    for s in 1..=steps {
                        let nx = stage.x + 10 + ((stage.w - 20) * s) / steps;
                        let ny = mid_y + (sdk_sin64(frame * 3 + (s as u32) * 8) * (stage.h / 3)) / 100;
                        comp.draw_line_aa(prev_x, prev_y, nx, ny, accent);
                        comp.fill_circle_aa(nx, ny, 2, 0xFFFFFF, 210);
                        prev_x = nx;
                        prev_y = ny;
                    }
                }
                6 => {
                    const SWATCH: [u32; 5] = [0xEC4899, 0xFACC15, 0x22D3EE, 0x34D399, 0xA855F7];
                    for k in 0..5i32 {
                        let cx = stage.x + 36 + k * ((stage.w - 72) / 4).max(20);
                        let cy = stage.y + stage.h / 2 + (sdk_sin64(frame * 2 + (k as u32) * 13) * 14) / 100;
                        comp.fill_circle_aa(cx, cy, 11 + (k % 3) * 2, SWATCH[k as usize], 200);
                        comp.fill_circle_aa(cx - 3, cy - 3, 3, 0xFFFFFF, 160);
                    }
                }
                _ => {
                    let hy = stage.y + stage.h / 2 - 2;
                    comp.fill_circle_aa(stage.x + stage.w / 2, hy - 4, 14, 0xFACC15, 225);
                    comp.fill_rect_alpha(stage.x + 2, hy, stage.w - 4, stage.h - (hy - stage.y) - 2, 0x1E1B4B, 210);
                    let cx = stage.x + stage.w / 2;
                    comp.draw_line_aa(cx - 18, hy, stage.x + 16, stage.y + stage.h - 2, accent);
                    comp.draw_line_aa(cx + 18, hy, stage.x + stage.w - 16, stage.y + stage.h - 2, accent);
                    for s in 0..4i32 {
                        let t = ((frame as i32 * 2 + s * 16) % 64) * (stage.h / 2) / 64;
                        comp.fill_rect_alpha(stage.x + 6, hy + t, stage.w - 12, 2, 0xEC4899, 180);
                    }
                }
            }

            if !metro {
                let sweep_x = r.x - 40 + (((frame * 7) as i32) % (r.w + 110));
                for dy in 0..r.h {
                    let sx = sweep_x - dy / 3;
                    comp.fill_rect_alpha(sx, r.y + dy, 18, 1, 0xFFFFFF, 26);
                }
            }

            let pw_px = font_ui_15().measure_str(badge_text) + 14;
            comp.fill_rounded_rect_r(r.x + r.w - pw_px - 8, r.y + 5, pw_px, 19, 6, 0x050A14, 190);
            comp.stroke_rounded_rect_r(r.x + r.w - pw_px - 8, r.y + 5, pw_px, 19, 6, accent, 215);
            comp.draw_ui(r.x + r.w - pw_px - 1, r.y + 6, badge_text, 0xFFFFFF);
            comp.draw_ui_clipped(r.x + 12, r.y + 6, r.x + r.w - pw_px - 14, title, 0xFFFFFF);

            let bar_y = r.y + r.h - 24;
            comp.fill_rect_alpha(r.x + 1, bar_y, r.w - 2, 23, 0x050A14, 195);
            comp.draw_font_text(&font_mono_14(), r.x + 10, bar_y + 4, r.x + r.w - 10, url_label, 0x93C5FD);

            for p in particles.iter() {
                if p.life > 0 {
                    let px = r.x + ((p.x_fp / 16) * r.w) / 1000;
                    let py = r.y + ((p.y_fp / 16) * r.h) / 1000;
                    if px >= r.x + 2 && px < r.x + r.w - 4 && py >= r.y + 2 && py < r.y + r.h - 4 {
                        comp.fill_rect_alpha(px, py, p.size, p.size, p.color, 240);
                    }
                }
            }

            comp.stroke_rounded_rect_r(r.x, r.y, r.w, r.h, 8, accent, 215);
            comp.set_clip(prev_clip);
        }
        self.y += r.h + self.style.spacing_sm;
    }

    /// Allocate a custom drawing region inside the OS-governed layout (reserved for real-time
    /// 2D/3D canvases while keeping surrounding UI 100% centralized).
    pub fn canvas(&mut self, height: i32, draw: impl FnOnce(&mut FluxCompositor, Rect)) -> Rect {
        let rect = Rect::new(self.x, self.y, self.w, height.max(16));
        if let UiBackend::Render { ref mut comp, .. } = self.backend {
            draw(comp, rect);
        }
        self.y += rect.h + self.style.spacing_sm;
        rect
    }
}

const SDK_SIN_LUT: [i32; 64] = [
    0, 10, 20, 29, 38, 47, 56, 63, 71, 77, 83, 88, 92, 96, 98, 100,
    100, 100, 98, 96, 92, 88, 83, 77, 71, 63, 56, 47, 38, 29, 20, 10,
    0, -10, -20, -29, -38, -47, -56, -63, -71, -77, -83, -88, -92, -96, -98, -100,
    -100, -100, -98, -96, -92, -88, -83, -77, -71, -63, -56, -47, -38, -29, -20, -10,
];

#[inline]
fn sdk_sin64(phase: u32) -> i32 {
    SDK_SIN_LUT[(phase as usize) & 63]
}

#[inline]
fn sdk_cos64(phase: u32) -> i32 {
    SDK_SIN_LUT[((phase as usize) + 16) & 63]
}
