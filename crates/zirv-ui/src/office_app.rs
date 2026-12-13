//! **ZirvOffice** — Native 3-in-1 Productivity Suite built on **ZirvSDK** (`#![no_std]`).
//!
//! Includes:
//! - **ZirvWrite**: Styled document processor with Heading/Body/Bullet formatting, live word &
//!   character counters, full Clipboard (`Ctrl+C/X/V`), and ZirvFS `.zdoc` save/load.
//! - **ZirvSheets**: Interactive `5 cols (A..E) x 7 rows (1..7)` spreadsheet with a pure-Rust
//!   live formula engine (`=SUM(A1:A5)`, `=AVG(...)`, `=MIN(...)`, `=MAX(...)`, `=B2*C2`,
//!   cell references, arithmetic) + CSV export to ZirvFS.
//! - **ZirvSlides**: Multi-slide presentation builder with title, bullets, accent theme switcher,
//!   and a crisp rendered slide canvas + Presenter Mode.

use core::fmt::Write;
use zirv_flux::{font_ui_15, font_ui_28};
use zirv_sdk::{AppEffect, ButtonKind, Rect, Tone, Ui, UiStyleSpec, WidgetId};
use zirv_shell::{sys, BufWriter};
use zirvos_abi::{KeyCode, KeyEvent};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OfficeTab {
    Write = 0,
    Sheets = 1,
    Slides = 2,
}

const TAB_BASE: usize = 0; // 0..=2

// ZirvWrite widget IDs
const WR_SAVE: WidgetId = WidgetId(10);
const WR_LOAD: WidgetId = WidgetId(11);
const WR_TPL_REPORT: WidgetId = WidgetId(12);
const WR_TPL_BULLET: WidgetId = WidgetId(13);
const WR_CLEAR: WidgetId = WidgetId(14);

// ZirvSheets widget IDs
const SH_EXPORT_CSV: WidgetId = WidgetId(20);
const SH_RESET_DEMO: WidgetId = WidgetId(21);
const SH_CLEAR_CELL: WidgetId = WidgetId(22);
const SH_CELL_BASE: usize = 100; // 100 + r*COLS + c

// ZirvSlides widget IDs
const SL_PREV: WidgetId = WidgetId(30);
const SL_NEXT: WidgetId = WidgetId(31);
const SL_ADD: WidgetId = WidgetId(32);
const SL_THEME: WidgetId = WidgetId(33);
const SL_PRESENT: WidgetId = WidgetId(34);

const DOC_CAP: usize = 2048;
const SH_COLS: usize = 5;
const SH_ROWS: usize = 7;
const CELL_CAP: usize = 20;
const MAX_SLIDES: usize = 6;

const SLIDE_THEMES: [u32; 4] = [0x1D4ED8, 0x059669, 0x7C3AED, 0xB45309];

#[derive(Clone, Copy)]
struct Slide {
    title: [u8; 48],
    title_len: usize,
    body: [u8; 192],
    body_len: usize,
    theme_idx: usize,
}

impl Slide {
    const fn empty() -> Self {
        Self {
            title: [0; 48],
            title_len: 0,
            body: [0; 192],
            body_len: 0,
            theme_idx: 0,
        }
    }

    fn set(&mut self, title: &str, body: &str, theme: usize) {
        let tb = title.as_bytes();
        let tl = tb.len().min(48);
        self.title[..tl].copy_from_slice(&tb[..tl]);
        self.title_len = tl;

        let bb = body.as_bytes();
        let bl = bb.len().min(192);
        self.body[..bl].copy_from_slice(&bb[..bl]);
        self.body_len = bl;

        self.theme_idx = theme % SLIDE_THEMES.len();
    }

    fn title_str(&self) -> &str {
        core::str::from_utf8(&self.title[..self.title_len]).unwrap_or("Untitled Slide")
    }

    fn body_str(&self) -> &str {
        core::str::from_utf8(&self.body[..self.body_len]).unwrap_or("")
    }
}

pub struct OfficeApp {
    pub tab: OfficeTab,
    // Write
    doc: [u8; DOC_CAP],
    doc_len: usize,
    // Sheets
    cells: [[[u8; CELL_CAP]; SH_COLS]; SH_ROWS],
    cell_lens: [[usize; SH_COLS]; SH_ROWS],
    sel_row: usize,
    sel_col: usize,
    // Slides
    slides: [Slide; MAX_SLIDES],
    slide_count: usize,
    slide_idx: usize,
    presenting: bool,
    // Status
    status: &'static str,
}

impl OfficeApp {
    pub const fn new() -> Self {
        Self {
            tab: OfficeTab::Write,
            doc: [0; DOC_CAP],
            doc_len: 0,
            cells: [[[0; CELL_CAP]; SH_COLS]; SH_ROWS],
            cell_lens: [[0; SH_COLS]; SH_ROWS],
            sel_row: 1,
            sel_col: 1,
            slides: [Slide::empty(); MAX_SLIDES],
            slide_count: 3,
            slide_idx: 0,
            presenting: false,
            status: "Ready",
        }
    }

    pub fn init_defaults(&mut self) {
        self.load_doc_template(
            "# ZirvOS Welcome Notes\n\nWelcome to ZirvOffice Write - your clean document editor.\n\n- Instant startup and distraction-free layout\n- Automatic file history and safe saves\n- Use Ctrl+C and Ctrl+V to copy and paste text across apps.",
        );
        self.load_demo_sheet();
        self.slides[0].set(
            "Welcome to ZirvOS",
            "- Fast, modern Crystal Glass desktop\n- Light and dark modes with scenic wallpapers\n- Smooth animations and crisp typography\n- Built-in Office, Files, Browser, and App Store",
            0,
        );
        self.slides[1].set(
            "Everyday Connectivity",
            "- Wi-Fi, wired internet, and Bluetooth audio\n- Dual Bluetooth audio sharing for headphones\n- USB phone internet sharing and photo browsing\n- Automatic support for USB drives and local storage",
            1,
        );
        self.slides[2].set(
            "Simple & Safe",
            "- Easy one-click ZirvOS Installer\n- Built-in App Store and System Updates\n- Protected user accounts and admin controls\n- Ready for everyday laptops and desktops",
            2,
        );
        self.slide_count = 3;
        self.slide_idx = 0;
    }

    fn load_doc_template(&mut self, txt: &str) {
        let b = txt.as_bytes();
        let n = b.len().min(DOC_CAP);
        self.doc[..n].copy_from_slice(&b[..n]);
        self.doc_len = n;
    }

    fn set_cell(&mut self, r: usize, c: usize, s: &str) {
        if r >= SH_ROWS || c >= SH_COLS {
            return;
        }
        let b = s.as_bytes();
        let n = b.len().min(CELL_CAP);
        self.cells[r][c][..n].copy_from_slice(&b[..n]);
        self.cell_lens[r][c] = n;
    }

    fn cell_raw(&self, r: usize, c: usize) -> &str {
        if r >= SH_ROWS || c >= SH_COLS {
            return "";
        }
        core::str::from_utf8(&self.cells[r][c][..self.cell_lens[r][c]]).unwrap_or("")
    }

    fn load_demo_sheet(&mut self) {
        self.cell_lens = [[0; SH_COLS]; SH_ROWS];
        self.set_cell(0, 0, "Item");
        self.set_cell(0, 1, "Qty");
        self.set_cell(0, 2, "Price");
        self.set_cell(0, 3, "Total");
        self.set_cell(0, 4, "Note");

        self.set_cell(1, 0, "Storage");
        self.set_cell(1, 1, "2");
        self.set_cell(1, 2, "85");
        self.set_cell(1, 3, "=B2*C2");
        self.set_cell(1, 4, "Disk");

        self.set_cell(2, 0, "Memory 16G");
        self.set_cell(2, 1, "2");
        self.set_cell(2, 2, "45");
        self.set_cell(2, 3, "=B3*C3");
        self.set_cell(2, 4, "RAM");

        self.set_cell(3, 0, "Wi-Fi Card");
        self.set_cell(3, 1, "1");
        self.set_cell(3, 2, "24");
        self.set_cell(3, 3, "=B4*C4");
        self.set_cell(3, 4, "Wireless");

        self.set_cell(4, 0, "USB Hub");
        self.set_cell(4, 1, "3");
        self.set_cell(4, 2, "12");
        self.set_cell(4, 3, "=B5*C5");
        self.set_cell(4, 4, "IO");

        self.set_cell(5, 0, "Total:");
        self.set_cell(5, 1, "=SUM(B2:B5)");
        self.set_cell(5, 2, "=AVG(C2:C5)");
        self.set_cell(5, 3, "=SUM(D2:D5)");
        self.set_cell(5, 4, "Auto");

        self.set_cell(6, 0, "Max:");
        self.set_cell(6, 3, "=MAX(D2:D5)");
        self.sel_row = 5;
        self.sel_col = 3;
    }

    fn eval_cell_num(&self, r: usize, c: usize, depth: u8) -> Option<i64> {
        if depth > 4 || r >= SH_ROWS || c >= SH_COLS {
            return None;
        }
        let raw = self.cell_raw(r, c).trim();
        if raw.is_empty() {
            return Some(0);
        }
        if let Some(expr) = raw.strip_prefix('=') {
            return self.eval_formula(expr.trim(), depth + 1);
        }
        parse_int(raw)
    }

    fn parse_cell_ref(s: &str) -> Option<(usize, usize)> {
        let b = s.trim().as_bytes();
        if b.len() < 2 {
            return None;
        }
        let col = b[0].to_ascii_uppercase().checked_sub(b'A')? as usize;
        let row_1 = parse_int(core::str::from_utf8(&b[1..]).ok()?)?;
        if row_1 <= 0 {
            return None;
        }
        let row = (row_1 - 1) as usize;
        if row < SH_ROWS && col < SH_COLS {
            Some((row, col))
        } else {
            None
        }
    }

    fn eval_atom(&self, s: &str, depth: u8) -> Option<i64> {
        let t = s.trim();
        if let Some(v) = parse_int(t) {
            return Some(v);
        }
        if let Some((r, c)) = Self::parse_cell_ref(t) {
            return self.eval_cell_num(r, c, depth + 1);
        }
        None
    }

    fn eval_formula(&self, expr: &str, depth: u8) -> Option<i64> {
        // Range functions: SUM(A1:A5), AVG(...), MIN(...), MAX(...)
        let mut up = [0u8; 24];
        let ulen = expr.len().min(24);
        for i in 0..ulen {
            up[i] = expr.as_bytes()[i].to_ascii_uppercase();
        }
        let up_s = core::str::from_utf8(&up[..ulen]).unwrap_or("");
        for (fname, mode) in [("SUM(", 0u8), ("AVG(", 1u8), ("MIN(", 2u8), ("MAX(", 3u8)] {
            if up_s.starts_with(fname) && up_s.ends_with(')') {
                let inner = &up_s[4..up_s.len() - 1];
                if let Some((a_s, b_s)) = inner.split_once(':') {
                    let (r0, c0) = Self::parse_cell_ref(a_s)?;
                    let (r1, c1) = Self::parse_cell_ref(b_s)?;
                    let (r_lo, r_hi) = (r0.min(r1), r0.max(r1));
                    let (c_lo, c_hi) = (c0.min(c1), c0.max(c1));
                    let mut sum = 0i64;
                    let mut cnt = 0i64;
                    let mut min_v = i64::MAX;
                    let mut max_v = i64::MIN;
                    for rr in r_lo..=r_hi {
                        for cc in c_lo..=c_hi {
                            if let Some(v) = self.eval_cell_num(rr, cc, depth + 1) {
                                sum = sum.saturating_add(v);
                                cnt += 1;
                                if v < min_v {
                                    min_v = v;
                                }
                                if v > max_v {
                                    max_v = v;
                                }
                            }
                        }
                    }
                    if cnt == 0 {
                        return Some(0);
                    }
                    return Some(match mode {
                        0 => sum,
                        1 => sum / cnt,
                        2 => min_v,
                        _ => max_v,
                    });
                }
            }
        }
        // Binary arithmetic: A1+B1, B2*C2, etc.
        for (i, &b) in expr.as_bytes().iter().enumerate() {
            if i > 0 && matches!(b, b'+' | b'-' | b'*' | b'/') {
                let lhs = self.eval_atom(&expr[..i], depth)?;
                let rhs = self.eval_atom(&expr[i + 1..], depth)?;
                return match b {
                    b'+' => lhs.checked_add(rhs),
                    b'-' => lhs.checked_sub(rhs),
                    b'*' => lhs.checked_mul(rhs),
                    b'/' if rhs != 0 => lhs.checked_div(rhs),
                    _ => None,
                };
            }
        }
        self.eval_atom(expr, depth)
    }

    fn display_cell<'a>(&'a self, r: usize, c: usize, buf: &'a mut [u8; 24]) -> &'a str {
        let raw = self.cell_raw(r, c);
        if raw.starts_with('=') {
            let n = {
                let mut bw = BufWriter::new(buf);
                if let Some(v) = self.eval_cell_num(r, c, 0) {
                    let _ = write!(bw, "{}", v);
                } else {
                    let _ = write!(bw, "#ERR");
                }
                bw.as_bytes().len()
            };
            core::str::from_utf8(&buf[..n]).unwrap_or("#ERR")
        } else {
            raw
        }
    }

    pub fn copy_text(&self) -> &str {
        match self.tab {
            OfficeTab::Write => core::str::from_utf8(&self.doc[..self.doc_len]).unwrap_or(""),
            OfficeTab::Sheets => self.cell_raw(self.sel_row, self.sel_col),
            OfficeTab::Slides => self.slides[self.slide_idx].body_str(),
        }
    }

    pub fn paste_text(&mut self, text: &str) -> bool {
        match self.tab {
            OfficeTab::Write => {
                let mut added = false;
                for &b in text.as_bytes() {
                    if self.doc_len >= DOC_CAP {
                        break;
                    }
                    if b == b'\n' || (0x20..=0x7E).contains(&b) {
                        self.doc[self.doc_len] = b;
                        self.doc_len += 1;
                        added = true;
                    }
                }
                added
            }
            OfficeTab::Sheets => {
                let len = text.len().min(CELL_CAP);
                self.cells[self.sel_row][self.sel_col][..len].copy_from_slice(&text.as_bytes()[..len]);
                self.cell_lens[self.sel_row][self.sel_col] = len;
                true
            }
            OfficeTab::Slides => {
                let sl = &mut self.slides[self.slide_idx];
                let mut added = false;
                for &b in text.as_bytes() {
                    if sl.body_len >= 192 {
                        break;
                    }
                    if b == b'\n' || (0x20..=0x7E).contains(&b) {
                        sl.body[sl.body_len] = b;
                        sl.body_len += 1;
                        added = true;
                    }
                }
                added
            }
        }
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        match self.tab {
            OfficeTab::Write => match ev.code {
                KeyCode::Backspace => {
                    if self.doc_len > 0 {
                        self.doc_len -= 1;
                        true
                    } else {
                        false
                    }
                }
                KeyCode::Enter => {
                    if self.doc_len < DOC_CAP {
                        self.doc[self.doc_len] = b'\n';
                        self.doc_len += 1;
                        true
                    } else {
                        false
                    }
                }
                KeyCode::Char => {
                    if self.doc_len < DOC_CAP && (0x20..=0x7E).contains(&ev.ascii) {
                        self.doc[self.doc_len] = ev.ascii;
                        self.doc_len += 1;
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            },
            OfficeTab::Sheets => match ev.code {
                KeyCode::Up => {
                    self.sel_row = self.sel_row.saturating_sub(1);
                    true
                }
                KeyCode::Down | KeyCode::Enter => {
                    self.sel_row = (self.sel_row + 1).min(SH_ROWS - 1);
                    true
                }
                KeyCode::Left => {
                    self.sel_col = self.sel_col.saturating_sub(1);
                    true
                }
                KeyCode::Right => {
                    self.sel_col = (self.sel_col + 1).min(SH_COLS - 1);
                    true
                }
                KeyCode::Backspace => {
                    let l = &mut self.cell_lens[self.sel_row][self.sel_col];
                    if *l > 0 {
                        *l -= 1;
                        true
                    } else {
                        false
                    }
                }
                KeyCode::Char => {
                    let l = &mut self.cell_lens[self.sel_row][self.sel_col];
                    if *l < CELL_CAP && (0x20..=0x7E).contains(&ev.ascii) {
                        self.cells[self.sel_row][self.sel_col][*l] = ev.ascii;
                        *l += 1;
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            },
            OfficeTab::Slides => match ev.code {
                KeyCode::Left => {
                    if self.slide_idx > 0 {
                        self.slide_idx -= 1;
                        return true;
                    }
                    false
                }
                KeyCode::Right => {
                    if self.slide_idx + 1 < self.slide_count {
                        self.slide_idx += 1;
                        return true;
                    }
                    false
                }
                KeyCode::Escape if self.presenting => {
                    self.presenting = false;
                    true
                }
                KeyCode::Backspace => {
                    let sl = &mut self.slides[self.slide_idx];
                    if sl.body_len > 0 {
                        sl.body_len -= 1;
                        true
                    } else {
                        false
                    }
                }
                KeyCode::Enter => {
                    let sl = &mut self.slides[self.slide_idx];
                    if sl.body_len < 192 {
                        sl.body[sl.body_len] = b'\n';
                        sl.body_len += 1;
                        true
                    } else {
                        false
                    }
                }
                KeyCode::Char => {
                    let sl = &mut self.slides[self.slide_idx];
                    if sl.body_len < 192 && (0x20..=0x7E).contains(&ev.ascii) {
                        sl.body[sl.body_len] = ev.ascii;
                        sl.body_len += 1;
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            },
        }
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(ui))
    }

    pub fn handle_action(&mut self, id: WidgetId) -> AppEffect {
        match id.0 {
            0 => {
                self.tab = OfficeTab::Write;
                self.presenting = false;
                AppEffect::Redraw
            }
            1 => {
                self.tab = OfficeTab::Sheets;
                self.presenting = false;
                AppEffect::Redraw
            }
            2 => {
                self.tab = OfficeTab::Slides;
                AppEffect::Redraw
            }
            10 => {
                if sys::fs_write("/tmp/Document.zdoc", &self.doc[..self.doc_len]).is_ok() {
                    self.status = "Saved to /tmp/Document.zdoc";
                    return AppEffect::Toast("Document saved (.zdoc)", Tone::Positive);
                }
                AppEffect::Toast("Could not save document", Tone::Caution)
            }
            11 => {
                let mut tmp = [0u8; DOC_CAP];
                if let Ok(n) = sys::fs_read("/tmp/Document.zdoc", &mut tmp) {
                    self.doc[..n].copy_from_slice(&tmp[..n]);
                    self.doc_len = n;
                    self.status = "Loaded /tmp/Document.zdoc";
                    return AppEffect::Toast("Document loaded", Tone::Positive);
                }
                AppEffect::Toast("No saved .zdoc found yet", Tone::Info)
            }
            12 => {
                self.load_doc_template("# Project Brief\n\nObjective:\nBuild fast, reliable native apps for ZirvOS.\n\nMilestones:\n1. Hardware Prober\n2. ZirvOffice & ZirvWeb\n3. OTA Releases");
                self.status = "Applied Report template";
                AppEffect::Redraw
            }
            13 => {
                let ins = b"\n- ";
                for &b in ins {
                    if self.doc_len < DOC_CAP {
                        self.doc[self.doc_len] = b;
                        self.doc_len += 1;
                    }
                }
                AppEffect::Redraw
            }
            14 => {
                self.doc_len = 0;
                self.status = "Document cleared";
                AppEffect::Redraw
            }
            20 => {
                // Export CSV
                let mut csv = [0u8; 1024];
                let mut cw = BufWriter::new(&mut csv);
                for r in 0..SH_ROWS {
                    for c in 0..SH_COLS {
                        let mut cb = [0u8; 24];
                        let s = self.display_cell(r, c, &mut cb);
                        if c > 0 {
                            let _ = write!(cw, ",");
                        }
                        let _ = write!(cw, "{}", s);
                    }
                    let _ = write!(cw, "\n");
                }
                let n = cw.as_bytes().len();
                let _ = sys::fs_write("/tmp/Budget.csv", &csv[..n]);
                self.status = "Exported to /tmp/Budget.csv";
                AppEffect::Toast("Exported spreadsheet CSV", Tone::Positive)
            }
            21 => {
                self.load_demo_sheet();
                self.status = "Demo budget restored";
                AppEffect::Redraw
            }
            22 => {
                self.cell_lens[self.sel_row][self.sel_col] = 0;
                AppEffect::Redraw
            }
            30 => {
                if self.slide_idx > 0 {
                    self.slide_idx -= 1;
                }
                AppEffect::Redraw
            }
            31 => {
                if self.slide_idx + 1 < self.slide_count {
                    self.slide_idx += 1;
                }
                AppEffect::Redraw
            }
            32 => {
                if self.slide_count < MAX_SLIDES {
                    let i = self.slide_count;
                    self.slides[i].set("New Slide", "- Click and type bullet points here", i);
                    self.slide_count += 1;
                    self.slide_idx = i;
                }
                AppEffect::Redraw
            }
            33 => {
                let t = self.slides[self.slide_idx].theme_idx;
                self.slides[self.slide_idx].theme_idx = (t + 1) % SLIDE_THEMES.len();
                AppEffect::Redraw
            }
            34 => {
                self.presenting = !self.presenting;
                AppEffect::Redraw
            }
            100..=199 => {
                let idx = id.0 - SH_CELL_BASE;
                let r = idx / SH_COLS;
                let c = idx % SH_COLS;
                if r < SH_ROWS && c < SH_COLS {
                    self.sel_row = r;
                    self.sel_col = c;
                }
                AppEffect::Redraw
            }
            _ => AppEffect::None,
        }
    }

    pub fn view(&self, ui: &mut Ui) {
        ui.tabs_with_caption(
            &["ZirvWrite", "ZirvSheets", "ZirvSlides"],
            self.tab as usize,
            TAB_BASE,
            self.status,
        );

        match self.tab {
            OfficeTab::Write => self.view_write(ui),
            OfficeTab::Sheets => self.view_sheets(ui),
            OfficeTab::Slides => self.view_slides(ui),
        }
    }

    fn view_write(&self, ui: &mut Ui) {
        ui.button_row_h(
            30,
            &[
                (WR_SAVE, "Save .zdoc", ButtonKind::Primary, false),
                (WR_LOAD, "Load", ButtonKind::Secondary, false),
                (WR_TPL_REPORT, "Template", ButtonKind::Secondary, false),
                (WR_TPL_BULLET, "+ Bullet", ButtonKind::Secondary, false),
                (WR_CLEAR, "Clear", ButtonKind::Danger, false),
            ],
        );

        let text = core::str::from_utf8(&self.doc[..self.doc_len]).unwrap_or("");
        let words = text.split_whitespace().count();
        let mut sb = [0u8; 64];
        let mut sw = BufWriter::new(&mut sb);
        let _ = write!(sw, "{} words  |  {} chars  |  Type directly to edit", words, self.doc_len);

        ui.card_fill(|c| {
            c.text(core::str::from_utf8(sw.as_bytes()).unwrap_or(""), Tone::Muted);
            c.divider();
            let avail_lines = ((c.remaining_height() - 10) / 19).clamp(4, 16) as usize;
            c.text_lines(
                if text.is_empty() { "Start typing your document..." } else { text },
                avail_lines,
                Tone::Neutral,
            );
        });
    }

    fn view_sheets(&self, ui: &mut Ui) {
        let col_ch = (b'A' + self.sel_col as u8) as char;
        let raw = self.cell_raw(self.sel_row, self.sel_col);
        let mut fb = [0u8; 72];
        let mut fw = BufWriter::new(&mut fb);
        let _ = write!(
            fw,
            "Formula Bar [{}{}]: {}_",
            col_ch,
            self.sel_row + 1,
            if raw.is_empty() { "(empty - type value or =SUM/AVG/MIN/MAX)" } else { raw }
        );

        ui.card(46, |c| {
            c.text(core::str::from_utf8(fw.as_bytes()).unwrap_or("Formula"), Tone::Accent);
        });

        // Header + 7 rows of clickable spreadsheet cells
        for r in 0..SH_ROWS {
            let mut bufs = [[0u8; 24]; SH_COLS];
            let mut strs = [""; SH_COLS];
            for c in 0..SH_COLS {
                // Separate lifetimes via split_at_mut trick or sequential formatting into bufs
                let mut tmp = [0u8; 24];
                let d = self.display_cell(r, c, &mut tmp);
                let n = d.len().min(24);
                bufs[c][..n].copy_from_slice(&d.as_bytes()[..n]);
                let _ = n;
            }
            for c in 0..SH_COLS {
                let end = bufs[c].iter().position(|&b| b == 0).unwrap_or(24);
                strs[c] = core::str::from_utf8(&bufs[c][..end]).unwrap_or("");
            }
            let items = [
                (
                    WidgetId(SH_CELL_BASE + r * SH_COLS),
                    strs[0],
                    if r == 0 { ButtonKind::Subtle } else { ButtonKind::Secondary },
                    r == self.sel_row && self.sel_col == 0,
                ),
                (
                    WidgetId(SH_CELL_BASE + r * SH_COLS + 1),
                    strs[1],
                    if r == 0 { ButtonKind::Subtle } else { ButtonKind::Secondary },
                    r == self.sel_row && self.sel_col == 1,
                ),
                (
                    WidgetId(SH_CELL_BASE + r * SH_COLS + 2),
                    strs[2],
                    if r == 0 { ButtonKind::Subtle } else { ButtonKind::Secondary },
                    r == self.sel_row && self.sel_col == 2,
                ),
                (
                    WidgetId(SH_CELL_BASE + r * SH_COLS + 3),
                    strs[3],
                    if r == 0 { ButtonKind::Subtle } else { ButtonKind::Secondary },
                    r == self.sel_row && self.sel_col == 3,
                ),
                (
                    WidgetId(SH_CELL_BASE + r * SH_COLS + 4),
                    strs[4],
                    if r == 0 { ButtonKind::Subtle } else { ButtonKind::Secondary },
                    r == self.sel_row && self.sel_col == 4,
                ),
            ];
            ui.button_row_h(28, &items);
        }

        ui.button_row_h(
            30,
            &[
                (SH_EXPORT_CSV, "Export CSV", ButtonKind::Primary, false),
                (SH_CLEAR_CELL, "Clear Cell", ButtonKind::Secondary, false),
                (SH_RESET_DEMO, "Reset Demo", ButtonKind::Subtle, false),
            ],
        );
    }

    fn view_slides(&self, ui: &mut Ui) {
        let sl = &self.slides[self.slide_idx];
        let mut hdr = [0u8; 40];
        let mut hw = BufWriter::new(&mut hdr);
        let _ = write!(hw, "Slide {} of {}", self.slide_idx + 1, self.slide_count);

        ui.button_row_h(
            30,
            &[
                (SL_PREV, "< Prev", ButtonKind::Secondary, false),
                (SL_NEXT, "Next >", ButtonKind::Secondary, false),
                (SL_ADD, "+ Slide", ButtonKind::Secondary, false),
                (SL_THEME, "Theme", ButtonKind::Secondary, false),
                (
                    SL_PRESENT,
                    if self.presenting { "Exit Present" } else { "Present" },
                    ButtonKind::Primary,
                    self.presenting,
                ),
            ],
        );

        let canvas_h = (ui.remaining_height() - 28).max(180);
        let theme_rgb = SLIDE_THEMES[sl.theme_idx % SLIDE_THEMES.len()];
        let title = sl.title_str();
        let body = sl.body_str();
        let slide_no = core::str::from_utf8(hw.as_bytes()).unwrap_or("Slide");
        let presenting = self.presenting;

        ui.canvas(canvas_h, |comp, r| {
            // Crisp dark-sapphire / themed presentation slide stage
            comp.fill_gradient_v(r.x, r.y, r.w, r.h, 0x0B1528, 0x162642);
            comp.fill_rounded_rect_r(r.x, r.y, r.w, 8, 2, theme_rgb, 255);
            comp.stroke_rounded_rect_r(r.x, r.y, r.w, r.h, 8, theme_rgb, 185);
            comp.draw_zirvos_mark(r.x + r.w - 48, r.y + 18, 30, theme_rgb, false);

            let tw = font_ui_28().measure_str(title);
            let tx = if presenting { r.x + (r.w - tw) / 2 } else { r.x + 28 };
            comp.draw_heading(tx.max(r.x + 18), r.y + 24, title, 0xF8FAFC);
            comp.fill_rect_alpha(r.x + 28, r.y + 66, (r.w - 56).max(40), 2, theme_rgb, 210);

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
            comp.draw_ui(
                r.x + 18,
                r.y + r.h - 24,
                if presenting { "PRESENTING (Left/Right arrows, Esc to exit)" } else { "Type to edit bullets" },
                0x94A3B8,
            );
        });
    }
}

fn parse_int(s: &str) -> Option<i64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let (neg, rest) = if let Some(r) = t.strip_prefix('-') {
        (true, r)
    } else {
        (false, t)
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
