//! System-Wide **Clipboard Manager** for ZirvUI (`#![no_std]`, zero heap allocations).
//!
//! Stores up to 8 recent text entries (up to 1024 bytes each) shared across all apps
//! (`Notes`, `Terminal`, `Calculator`, `Unit Converter`, `Files`), with:
//! - Standard shortcuts: `Ctrl+C` (Copy), `Ctrl+X` (Cut), `Ctrl+V` (Paste), `Ctrl+A` (Select All)
//! - Floating Crystal Glass Clipboard History Popup toggled via `Alt+V` or `Ctrl+Shift+V`
//! - Full mouse AND keyboard (`Tab` / `Up` / `Down` / `Enter` / `Delete` / `Esc`) navigation.

use core::fmt::Write;
use zirv_flux::{DirtyRect, FluxCompositor, IconId};
use zirv_shell::BufWriter;

pub const CLIP_SLOTS: usize = 8;
pub const CLIP_MAX_BYTES: usize = 1024;
pub const CLIP_W: i32 = 368;
pub const CLIP_H: i32 = 352;
const CLIP_ROW_H: i32 = 34;

pub struct ClipboardManager {
    entries: [[u8; CLIP_MAX_BYTES]; CLIP_SLOTS],
    lens: [usize; CLIP_SLOTS],
    pub count: usize,
    pub open: bool,
    pub selected: usize,
    pub hovered: Option<usize>, // 0..CLIP_SLOTS = row, usize::MAX = Clear All button
}

impl ClipboardManager {
    pub const fn new() -> Self {
        Self {
            entries: [[0; CLIP_MAX_BYTES]; CLIP_SLOTS],
            lens: [0; CLIP_SLOTS],
            count: 0,
            open: false,
            selected: 0,
            hovered: None,
        }
    }

    pub fn copy(&mut self, text: &str) -> bool {
        let bytes = text.as_bytes();
        if bytes.is_empty() {
            return false;
        }
        let n = bytes.len().min(CLIP_MAX_BYTES);

        // Deduplicate: if identical entry already exists, promote it to slot 0
        for i in 0..self.count {
            if self.lens[i] == n && &self.entries[i][..n] == &bytes[..n] {
                self.promote(i);
                return true;
            }
        }

        // Shift older entries down by 1 slot
        let last = self.count.min(CLIP_SLOTS - 1);
        let mut idx = last;
        while idx > 0 {
            let prev_len = self.lens[idx - 1];
            let (left, right) = self.entries.split_at_mut(idx);
            right[0][..prev_len].copy_from_slice(&left[idx - 1][..prev_len]);
            self.lens[idx] = prev_len;
            idx -= 1;
        }
        self.entries[0][..n].copy_from_slice(&bytes[..n]);
        self.lens[0] = n;
        if self.count < CLIP_SLOTS {
            self.count += 1;
        }
        self.selected = 0;
        true
    }

    pub fn current(&self) -> &str {
        if self.count == 0 {
            ""
        } else {
            core::str::from_utf8(&self.entries[0][..self.lens[0]]).unwrap_or("")
        }
    }

    pub fn entry(&self, idx: usize) -> &str {
        if idx >= self.count {
            ""
        } else {
            core::str::from_utf8(&self.entries[idx][..self.lens[idx]]).unwrap_or("")
        }
    }

    pub fn promote(&mut self, idx: usize) {
        if idx == 0 || idx >= self.count {
            return;
        }
        let mut tmp = [0u8; CLIP_MAX_BYTES];
        let len = self.lens[idx];
        tmp[..len].copy_from_slice(&self.entries[idx][..len]);
        let mut i = idx;
        while i > 0 {
            let pl = self.lens[i - 1];
            let (left, right) = self.entries.split_at_mut(i);
            right[0][..pl].copy_from_slice(&left[i - 1][..pl]);
            self.lens[i] = pl;
            i -= 1;
        }
        self.entries[0][..len].copy_from_slice(&tmp[..len]);
        self.lens[0] = len;
        self.selected = 0;
    }

    pub fn remove(&mut self, idx: usize) {
        if idx >= self.count {
            return;
        }
        for i in (idx + 1)..self.count {
            let l = self.lens[i];
            let (left, right) = self.entries.split_at_mut(i);
            left[i - 1][..l].copy_from_slice(&right[0][..l]);
            self.lens[i - 1] = l;
        }
        self.count -= 1;
        self.lens[self.count] = 0;
        if self.selected >= self.count && self.count > 0 {
            self.selected = self.count - 1;
        } else if self.count == 0 {
            self.selected = 0;
        }
    }

    pub fn clear(&mut self) {
        self.count = 0;
        self.lens = [0; CLIP_SLOTS];
        self.selected = 0;
    }

    pub fn step_selection(&mut self, delta: i32) {
        if self.count == 0 {
            self.selected = 0;
            return;
        }
        let cur = self.selected as i32;
        self.selected = (cur + delta).rem_euclid(self.count as i32) as usize;
    }

    pub fn rect(&self, sw: i32, sh: i32, taskbar_h: i32) -> DirtyRect {
        let x = (sw - CLIP_W - 14).max(12);
        let y = (sh - taskbar_h - CLIP_H - 12).max(16);
        DirtyRect::new(x, y, CLIP_W, CLIP_H)
    }

    /// Hit-test popup items. Returns `Some(0..count)` for a history row, `Some(usize::MAX)` for Clear All.
    pub fn hit_test(&self, px: i32, py: i32, sw: i32, sh: i32, taskbar_h: i32) -> Option<usize> {
        if !self.open {
            return None;
        }
        let r = self.rect(sw, sh, taskbar_h);
        if px < r.x0 || px >= r.x1 || py < r.y0 || py >= r.y1 {
            return None;
        }
        // Clear All button in footer
        let cx = r.x1 - 98;
        let cy = r.y1 - 36;
        if px >= cx && px < cx + 86 && py >= cy && py < cy + 26 {
            return Some(usize::MAX);
        }
        // History rows
        let row_y0 = r.y0 + 44;
        for i in 0..self.count {
            let ry = row_y0 + (i as i32) * CLIP_ROW_H;
            if px >= r.x0 + 10 && px < r.x1 - 10 && py >= ry && py < ry + CLIP_ROW_H - 4 {
                return Some(i);
            }
        }
        None
    }

    pub fn render(&self, comp: &mut FluxCompositor, clip: DirtyRect, sw: i32, sh: i32, taskbar_h: i32) {
        if !self.open {
            return;
        }
        let r = self.rect(sw, sh, taskbar_h);
        if !clip.intersects(r.x0 - 10, r.y0 - 8, r.width() + 20, r.height() + 20) {
            return;
        }
        let pal = comp.palette();
        let sa = if pal.is_light { 38 } else { 84 };
        comp.fill_rounded_rect_r(r.x0 - 5, r.y0 + 4, r.width() + 10, r.height() + 8, 13, 0x040812, sa);
        let border = if pal.is_light { 0x334155 } else { pal.divider };
        comp.draw_glass_panel_opacity(r.x0, r.y0, r.width(), r.height(), pal.menu_tint, 0, true, border, 255);
        if comp.is_transparent() {
            comp.fill_rounded_rect_r(
                r.x0 + 2,
                r.y0 + 2,
                r.width() - 4,
                r.height() - 4,
                8,
                0x050A14,
                if pal.is_light { 16 } else { 44 },
            );
        }

        // Header
        comp.draw_icon_18(IconId::Notes, r.x0 + 14, r.y0 + 11, pal.accent);
        comp.draw_ui(r.x0 + 38, r.y0 + 11, "Clipboard Manager", pal.text_primary);
        let mut hbuf = [0u8; 24];
        let mut hw = BufWriter::new(&mut hbuf);
        let _ = write!(hw, "{}/{}  |  Alt+V", self.count, CLIP_SLOTS);
        comp.draw_ui_clipped(
            r.x1 - 116,
            r.y0 + 11,
            r.x1 - 10,
            core::str::from_utf8(hw.as_bytes()).unwrap_or(""),
            pal.text_muted,
        );
        comp.fill_rect_alpha(r.x0 + 10, r.y0 + 36, r.width() - 20, 1, 0xFFFFFF, 75);

        let row_y0 = r.y0 + 44;
        if self.count == 0 {
            comp.draw_ui(r.x0 + 20, row_y0 + 24, "Clipboard is empty.", pal.text_primary);
            comp.draw_ui(
                r.x0 + 20,
                row_y0 + 48,
                "Press Ctrl+C or Ctrl+X in Notes, Terminal,",
                pal.text_muted,
            );
            comp.draw_ui(
                r.x0 + 20,
                row_y0 + 68,
                "Calculator, or Converter to save clips here.",
                pal.text_muted,
            );
        } else {
            for i in 0..self.count {
                let ry = row_y0 + (i as i32) * CLIP_ROW_H;
                let rx = r.x0 + 10;
                let rw = r.width() - 20;
                let rh = CLIP_ROW_H - 4;
                let is_sel = i == self.selected;
                let is_hov = self.hovered == Some(i) || is_sel;

                if is_hov || i == 0 {
                    if comp.is_metro() {
                        comp.fill_rounded_rect_r(
                            rx,
                            ry,
                            rw,
                            rh,
                            7,
                            if is_hov { pal.accent } else { pal.card_bg },
                            if is_hov { 38 } else { 195 },
                        );
                        if is_sel {
                            comp.fill_rounded_rect_r(rx + 2, ry + 5, 3, (rh - 10).max(8), 2, pal.accent, 255);
                            comp.stroke_rounded_rect_r(rx, ry, rw, rh, 7, pal.accent, 235);
                        } else {
                            comp.stroke_rounded_rect_r(rx, ry, rw, rh, 7, pal.divider, 185);
                        }
                    } else {
                        comp.fill_rounded_rect_r(
                            rx,
                            ry,
                            rw,
                            rh,
                            7,
                            if is_hov { pal.accent } else { 0x050A14 },
                            if is_hov { 42 } else { 20 },
                        );
                        comp.stroke_rounded_rect_r(
                            rx,
                            ry,
                            rw,
                            rh,
                            7,
                            if is_sel { pal.accent } else { 0xFFFFFF },
                            if is_sel { 235 } else { 90 },
                        );
                    }
                }

                // Single-line sanitized preview
                let mut preview = [0u8; 40];
                let mut pn = 0usize;
                for &b in self.entry(i).as_bytes() {
                    if pn >= 34 {
                        preview[pn] = b'.';
                        preview[pn + 1] = b'.';
                        pn += 2;
                        break;
                    }
                    preview[pn] = if b == b'\n' || b == b'\r' || b == b'\t' {
                        b' '
                    } else if (0x20..=0x7E).contains(&b) {
                        b
                    } else {
                        b'?'
                    };
                    pn += 1;
                }
                let pstr = core::str::from_utf8(&preview[..pn]).unwrap_or("");
                comp.draw_ui_clipped(rx + 10, ry + 7, rx + rw - 52, pstr, pal.text_primary);

                let mut lbuf = [0u8; 12];
                let mut lw = BufWriter::new(&mut lbuf);
                let _ = write!(lw, "{}B", self.lens[i]);
                comp.draw_ui_clipped(
                    rx + rw - 44,
                    ry + 7,
                    rx + rw - 6,
                    core::str::from_utf8(lw.as_bytes()).unwrap_or(""),
                    pal.text_muted,
                );
            }
        }

        // Footer
        comp.fill_rect_alpha(r.x0 + 10, r.y1 - 44, r.width() - 20, 1, 0xFFFFFF, 75);
        comp.draw_ui_clipped(
            r.x0 + 14,
            r.y1 - 32,
            r.x1 - 106,
            "Enter: Paste  |  Del: Remove",
            pal.text_muted,
        );
        let clear_hov = self.hovered == Some(usize::MAX);
        comp.draw_clear_glass_button(r.x1 - 98, r.y1 - 36, 86, 26, pal.btn_base, 0xB91C1C, false, clear_hov);
        comp.draw_ui(r.x1 - 86, r.y1 - 31, "Clear All", pal.text_primary);
    }
}
