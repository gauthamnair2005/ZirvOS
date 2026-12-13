//! Floating Crystal Glass **Run Dialog** (`Super+R` or `Alt+F2`) for ZirvOS (`#![no_std]`).
//!
//! Launches apps by name (`files`, `office`, `browser`, `store`, `updates`, `installer`,
//! `settings`, `terminal`, `notes`, `calc`, `games`, `paint`, `security`, `calendar`),
//! opens URLs (`https://...`, `http://...`, `zirv://...`) directly in ZirvWeb, evaluates
//! instant arithmetic (`12 * 8 + 4`), or executes any ZirvShell command in Terminal.

use core::fmt::Write;
use zirv_flux::{font_ui_15, DirtyRect, FluxCompositor, IconId};
use zirv_shell::BufWriter;
use zirvos_abi::{KeyCode, KeyEvent};

pub const RUN_W: i32 = 528;
pub const RUN_H: i32 = 228;
const MAX_RUN_IN: usize = 96;

const QUICK_CHIPS: [(&str, usize); 6] = [
    ("Browser", 12),
    ("Office", 13),
    ("Store", 14),
    ("Updates", 15),
    ("Install", 16),
    ("Terminal", 0),
];

pub enum RunAction {
    None,
    Redraw,
    Close,
    LaunchApp(usize),
    OpenUrl([u8; MAX_RUN_IN], usize),
    RunShell([u8; MAX_RUN_IN], usize),
}

pub struct RunDialog {
    pub open: bool,
    input: [u8; MAX_RUN_IN],
    len: usize,
    hover: Option<usize>, // 0..6 = chips, 100 = Run, 101 = Cancel
}

impl RunDialog {
    pub const fn new() -> Self {
        Self {
            open: false,
            input: [0; MAX_RUN_IN],
            len: 0,
            hover: None,
        }
    }

    pub fn open_fresh(&mut self) {
        self.open = true;
        self.len = 0;
        self.hover = None;
    }

    pub fn rect(&self, sw: i32, sh: i32, taskbar_h: i32) -> DirtyRect {
        let x = ((sw - RUN_W) / 2).max(16);
        let y = ((sh - taskbar_h - RUN_H) / 2 - 36).max(28);
        DirtyRect::new(x, y, RUN_W, RUN_H)
    }

    pub fn input_str(&self) -> &str {
        core::str::from_utf8(&self.input[..self.len]).unwrap_or("")
    }

    fn resolve_and_close(&mut self) -> RunAction {
        let mut copy = [0u8; MAX_RUN_IN];
        let n = self.len;
        copy[..n].copy_from_slice(&self.input[..n]);
        self.open = false;
        self.len = 0;
        let cmd = core::str::from_utf8(&copy[..n]).unwrap_or("").trim();
        if cmd.is_empty() {
            return RunAction::Close;
        }
        // Check URLs
        if cmd.starts_with("http://") || cmd.starts_with("https://") || cmd.starts_with("zirv://") {
            return RunAction::OpenUrl(copy, n);
        }
        // Match known app aliases (case-insensitive)
        let mut lower = [0u8; 32];
        let ln = cmd.len().min(32);
        for i in 0..ln {
            lower[i] = cmd.as_bytes()[i].to_ascii_lowercase();
        }
        let lc = core::str::from_utf8(&lower[..ln]).unwrap_or("");
        let app_match = match lc {
            "term" | "terminal" | "shell" | "zirvshell" | "cmd" => Some(0),
            "task" | "taskmgr" | "activity" | "monitor" => Some(1),
            "files" | "explorer" | "fm" => Some(2),
            "settings" | "config" | "control" => Some(3),
            "notes" | "notepad" => Some(4),
            "calc" | "calculator" => Some(5),
            "clock" | "time" | "timer" => Some(6),
            "games" | "game" | "play" => Some(7),
            "paint" | "draw" => Some(8),
            "security" | "sec" => Some(9),
            "calendar" | "cal" => Some(10),
            "converter" | "units" => Some(11),
            "browser" | "web" | "zirvweb" | "internet" => Some(12),
            "office" | "zirvoffice" | "write" | "sheets" | "slides" => Some(13),
            "store" | "apps" | "appstore" | "market" => Some(14),
            "update" | "updates" | "updater" | "ota" => Some(15),
            "install" | "installer" | "setup" => Some(16),
            _ => None,
        };
        if let Some(w) = app_match {
            return RunAction::LaunchApp(w);
        }
        // Fallback: execute inside Terminal
        RunAction::RunShell(copy, n)
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> RunAction {
        if !self.open {
            return RunAction::None;
        }
        match ev.code {
            KeyCode::Escape => {
                self.open = false;
                self.len = 0;
                RunAction::Close
            }
            KeyCode::Enter => self.resolve_and_close(),
            KeyCode::Backspace => {
                if self.len > 0 {
                    self.len -= 1;
                    RunAction::Redraw
                } else {
                    RunAction::None
                }
            }
            KeyCode::Char => {
                if self.len < MAX_RUN_IN && (0x20..=0x7E).contains(&ev.ascii) {
                    self.input[self.len] = ev.ascii;
                    self.len += 1;
                    RunAction::Redraw
                } else {
                    RunAction::None
                }
            }
            _ => RunAction::None,
        }
    }

    fn hit_test(&self, px: i32, py: i32, sw: i32, sh: i32, taskbar_h: i32) -> Option<usize> {
        let r = self.rect(sw, sh, taskbar_h);
        if px < r.x0 || px >= r.x1 || py < r.y0 || py >= r.y1 {
            return None;
        }
        // Quick chips
        let cy = r.y0 + 120;
        let cw = (RUN_W - 40 - 5 * 6) / 6;
        for i in 0..QUICK_CHIPS.len() {
            let cx = r.x0 + 20 + (i as i32) * (cw + 6);
            if px >= cx && px < cx + cw && py >= cy && py < cy + 28 {
                return Some(i);
            }
        }
        // Footer buttons
        let by = r.y1 - 48;
        if px >= r.x1 - 224 && px < r.x1 - 122 && py >= by && py < by + 34 {
            return Some(100);
        }
        if px >= r.x1 - 114 && px < r.x1 - 20 && py >= by && py < by + 34 {
            return Some(101);
        }
        None
    }

    pub fn handle_mouse(
        &mut self,
        px: i32,
        py: i32,
        left_down: bool,
        sw: i32,
        sh: i32,
        taskbar_h: i32,
    ) -> RunAction {
        if !self.open {
            return RunAction::None;
        }
        let r = self.rect(sw, sh, taskbar_h);
        let hit = self.hit_test(px, py, sw, sh, taskbar_h);
        let changed = hit != self.hover;
        self.hover = hit;
        if left_down {
            if px < r.x0 || px >= r.x1 || py < r.y0 || py >= r.y1 {
                self.open = false;
                return RunAction::Close;
            }
            match hit {
                Some(i) if i < QUICK_CHIPS.len() => {
                    self.open = false;
                    return RunAction::LaunchApp(QUICK_CHIPS[i].1);
                }
                Some(100) => return self.resolve_and_close(),
                Some(101) => {
                    self.open = false;
                    return RunAction::Close;
                }
                _ => {}
            }
        }
        if changed {
            RunAction::Redraw
        } else {
            RunAction::None
        }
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
        comp.fill_rounded_rect_r(r.x0 - 6, r.y0 + 6, r.width() + 12, r.height() + 10, 15, 0x000000, 82);
        let border = if pal.is_light { 0x334155 } else { pal.divider };
        if comp.is_metro() {
            comp.fill_rect_alpha(r.x0 - 4, r.y0 + 4, r.width() + 8, r.height() + 6, 0x040812, 72);
            comp.fill_rect_alpha(r.x0, r.y0, r.width(), r.height(), pal.menu_tint, 255);
            comp.fill_rect_alpha(r.x0, r.y0, r.width(), 3, pal.accent, 255);
            comp.stroke_rect_alpha(r.x0, r.y0, r.width(), r.height(), pal.accent, 230);
        } else {
            comp.draw_glass_panel_opacity(r.x0, r.y0, r.width(), r.height(), pal.menu_tint, 0, true, border, 255);
            comp.fill_rounded_rect_r(
                r.x0 + 2,
                r.y0 + 2,
                r.width() - 4,
                r.height() - 4,
                9,
                if pal.is_light { 0xF8FAFC } else { 0x0F172A },
                if pal.is_light { 210 } else { 218 },
            );
        }

        // Header
        comp.draw_icon_18(IconId::Terminal, r.x0 + 18, r.y0 + 14, pal.accent);
        comp.draw_ui(r.x0 + 44, r.y0 + 14, "Run  (Super+R / Alt+F2)", pal.text_primary);
        comp.draw_ui(
            r.x0 + 20,
            r.y0 + 40,
            "Type an app name, https:// URL, math, or ZirvShell command:",
            pal.text_muted,
        );

        // Input field
        let fx = r.x0 + 20;
        let fy = r.y0 + 66;
        let fw = RUN_W - 40;
        comp.draw_input_box(fx, fy, fw, 36, pal.accent, true, false);
        let txt = self.input_str();
        if txt.is_empty() {
            comp.draw_ui(fx + 12, fy + 9, "e.g. browser, office, https://example.com, caps", pal.text_muted);
        } else {
            let mut sb = [0u8; MAX_RUN_IN + 2];
            let mut sw_b = BufWriter::new(&mut sb);
            let _ = write!(sw_b, "{}_", txt);
            comp.draw_ui_clipped(
                fx + 12,
                fy + 9,
                fx + fw - 12,
                core::str::from_utf8(sw_b.as_bytes()).unwrap_or(txt),
                pal.text_primary,
            );
        }

        // Live math evaluation preview if applicable
        if let Some(val) = eval_simple_math(txt) {
            let mut mb = [0u8; 48];
            let mut mw = BufWriter::new(&mut mb);
            let _ = write!(mw, "= {}", val);
            let ms = core::str::from_utf8(mw.as_bytes()).unwrap_or("");
            let mw_px = font_ui_15().measure_str(ms);
            comp.draw_ui(fx + fw - mw_px - 12, fy + 9, ms, pal.positive);
        }

        // Quick Launch Chips
        let cy = r.y0 + 120;
        let cw = (RUN_W - 40 - 5 * 6) / 6;
        for (i, &(lbl, _)) in QUICK_CHIPS.iter().enumerate() {
            let cx = r.x0 + 20 + (i as i32) * (cw + 6);
            let hov = self.hover == Some(i);
            comp.draw_glass_button(cx, cy, cw, 28, pal.btn_base, pal.accent, false, hov);
            let lw = font_ui_15().measure_str(lbl).min(cw - 6);
            comp.draw_ui_clipped(cx + (cw - lw) / 2, cy + 5, cx + cw - 3, lbl, pal.text_primary);
        }

        // Footer buttons
        let by = r.y1 - 48;
        comp.draw_ui(r.x0 + 20, by + 8, "Enter to run  |  Esc to close", pal.text_muted);

        comp.draw_glass_button(r.x1 - 224, by, 102, 34, pal.btn_base, pal.accent, true, self.hover == Some(100));
        let rl = "Run";
        let rlw = font_ui_15().measure_str(rl);
        comp.draw_ui(r.x1 - 224 + (102 - rlw) / 2, by + 8, rl, 0xFFFFFF);

        comp.draw_glass_button(r.x1 - 114, by, 94, 34, pal.btn_base, pal.accent, false, self.hover == Some(101));
        let cl = "Cancel";
        let clw = font_ui_15().measure_str(cl);
        comp.draw_ui(r.x1 - 114 + (94 - clw) / 2, by + 8, cl, pal.text_primary);
    }
}

/// Evaluate simple integer arithmetic (`a + b`, `a - b`, `a * b`, `a / b`), shared with Start Menu search!
pub fn eval_simple_math(raw: &str) -> Option<i64> {
    let s = raw.trim().strip_prefix('=').unwrap_or(raw.trim()).trim();
    if s.len() < 3 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut op_pos = None;
    let mut op_ch = b'+';
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && matches!(b, b'+' | b'-' | b'*' | b'/') {
            op_pos = Some(i);
            op_ch = b;
            break;
        }
    }
    let pos = op_pos?;
    let a = parse_i64(s[..pos].trim())?;
    let b = parse_i64(s[pos + 1..].trim())?;
    match op_ch {
        b'+' => a.checked_add(b),
        b'-' => a.checked_sub(b),
        b'*' => a.checked_mul(b),
        b'/' if b != 0 => a.checked_div(b),
        _ => None,
    }
}

fn parse_i64(s: &str) -> Option<i64> {
    if s.is_empty() {
        return None;
    }
    let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
        (true, r)
    } else {
        (false, s)
    };
    if rest.is_empty() {
        return None;
    }
    let mut acc = 0i64;
    for &b in rest.as_bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add((b - b'0') as i64)?;
    }
    Some(if neg { -acc } else { acc })
}
