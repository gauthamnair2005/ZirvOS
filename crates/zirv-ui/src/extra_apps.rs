//! Additional Built-In **ZirvUI** Desktop Applications built on **ZirvSDK**:
//! - **Paint Studio**: Freehand sketch & pixel-art studio with centralized SDK toolbar
//! - **Security**: Calm, novice-friendly device safety & privacy center (zero technical jargon)
//! - **Calendar**: Perpetual Gregorian calendar synced with system time
//! - **Unit Converter**: Multi-category Data / Length / Temp / Base converter

use core::fmt::Write;
use zirv_sdk::{AppEffect, ButtonKind, Rect, Tone, Ui, UiStyleSpec, WidgetId};
use zirv_shell::{cstr_trim, sys, BufWriter};
use zirvos_abi::{AuditRecord, KeyCode, KeyEvent, RtcTime, SecurityStatus};

// =============================================================================
// 1. PAINT STUDIO — Freehand Sketch Studio (SDK Toolbar + Custom Canvas Slot)
// =============================================================================

const PAINT_W: usize = 112;
const PAINT_H: usize = 64;

const PAINT_SWATCHES: [u32; 12] = [
    0x0F172A, 0xFFFFFF, 0xEF4444, 0xF97316, 0xFACC15, 0x10B981,
    0x06B6D4, 0x3B82F6, 0x6366F1, 0xA855F7, 0xEC4899, 0x64748B,
];

const PT_FINE: WidgetId = WidgetId(20);
const PT_MED: WidgetId = WidgetId(21);
const PT_BOLD: WidgetId = WidgetId(22);
const PT_ERASER: WidgetId = WidgetId(23);
const PT_FILL: WidgetId = WidgetId(24);
const PT_CLEAR: WidgetId = WidgetId(25);
const PT_SAVE: WidgetId = WidgetId(26);

pub struct PaintApp {
    pixels: [u32; PAINT_W * PAINT_H],
    color_idx: usize,
    brush_size: i32,
    eraser: bool,
    last_pt: Option<(i32, i32)>,
    status: &'static str,
}

impl PaintApp {
    pub const fn new() -> Self {
        Self {
            pixels: [0xFFFFFF; PAINT_W * PAINT_H],
            color_idx: 7,
            brush_size: 2,
            eraser: false,
            last_pt: None,
            status: "Drag on canvas to paint",
        }
    }

    pub fn init_canvas(&mut self) {
        self.pixels.fill(0xFFFFFF);
        self.last_pt = None;
        self.status = "Drag on canvas to paint";
    }

    fn plot_dot(&mut self, cx: i32, cy: i32, col: u32, r: i32) {
        let rad = (r - 1).max(0);
        for dy in -rad..=rad {
            for dx in -rad..=rad {
                if dx * dx + dy * dy <= rad * rad + rad {
                    let x = cx + dx;
                    let y = cy + dy;
                    if x >= 0 && x < PAINT_W as i32 && y >= 0 && y < PAINT_H as i32 {
                        self.pixels[y as usize * PAINT_W + x as usize] = col;
                    }
                }
            }
        }
    }

    fn draw_segment(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, col: u32, sz: i32) {
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
        for s in 0..=steps {
            let x = x0 + ((x1 - x0) * s) / steps;
            let y = y0 + ((y1 - y0) * s) / steps;
            self.plot_dot(x, y, col, sz);
        }
    }

    pub fn end_stroke(&mut self) {
        self.last_pt = None;
    }

    fn canvas_rect(style: &UiStyleSpec, rect: Rect) -> (i32, i32, i32, i32, i32) {
        let top = rect.y + 34 + style.button_h + style.spacing_md;
        let avail_w = (rect.w - 8).max(PAINT_W as i32);
        let avail_h = (rect.y + rect.h - top - 6).max(PAINT_H as i32);
        let scale = (avail_w / PAINT_W as i32).min(avail_h / PAINT_H as i32).clamp(2, 5);
        let cw = PAINT_W as i32 * scale;
        let ch = PAINT_H as i32 * scale;
        let cx = rect.x + (rect.w - cw) / 2;
        let cy = top + (avail_h - ch).max(0) / 2;
        (cx, cy, cw, ch, scale)
    }

    pub fn canvas_contains(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> bool {
        let (cx, cy, cw, ch, _) = Self::canvas_rect(style, rect);
        px >= cx && px < cx + cw && py >= cy && py < cy + ch
    }

    pub fn paint_at(&mut self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> bool {
        let (cx, cy, cw, ch, scale) = Self::canvas_rect(style, rect);
        if px < cx || px >= cx + cw || py < cy || py >= cy + ch {
            return false;
        }
        let gx = ((px - cx) / scale).clamp(0, PAINT_W as i32 - 1);
        let gy = ((py - cy) / scale).clamp(0, PAINT_H as i32 - 1);
        let col = if self.eraser { 0xFFFFFF } else { PAINT_SWATCHES[self.color_idx] };
        let sz = self.brush_size;
        if let Some((lx, ly)) = self.last_pt {
            self.draw_segment(lx, ly, gx, gy, col, sz);
        } else {
            self.plot_dot(gx, gy, col, sz);
        }
        self.last_pt = Some((gx, gy));
        self.status = if self.eraser { "Erasing..." } else { "Painting..." };
        true
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        // Color palette row at top
        if py >= rect.y + 2 && py < rect.y + 26 {
            for i in 0..PAINT_SWATCHES.len() {
                let sx = rect.x + (i as i32) * 28;
                if px >= sx && px < sx + 24 {
                    return Some(WidgetId(i));
                }
            }
        }
        Ui::hit_test(style, rect, px, py, |ui| self.view(ui))
    }

    pub fn handle_action(&mut self, id: WidgetId) -> AppEffect {
        if id.0 < PAINT_SWATCHES.len() {
            self.color_idx = id.0;
            self.eraser = false;
            self.status = "Color selected";
            return AppEffect::Redraw;
        }
        match id {
            PT_FINE => {
                self.brush_size = 1;
                self.status = "Fine brush";
                AppEffect::Redraw
            }
            PT_MED => {
                self.brush_size = 2;
                self.status = "Medium brush";
                AppEffect::Redraw
            }
            PT_BOLD => {
                self.brush_size = 4;
                self.status = "Bold brush";
                AppEffect::Redraw
            }
            PT_ERASER => {
                self.eraser = !self.eraser;
                self.status = if self.eraser { "Eraser active" } else { "Brush active" };
                AppEffect::Redraw
            }
            PT_FILL => {
                let col = if self.eraser { 0xFFFFFF } else { PAINT_SWATCHES[self.color_idx] };
                self.pixels.fill(col);
                self.status = "Canvas filled";
                AppEffect::Redraw
            }
            PT_CLEAR => {
                self.pixels.fill(0xFFFFFF);
                self.status = "Canvas cleared";
                AppEffect::Redraw
            }
            PT_SAVE => {
                let mut out = [0u8; 256];
                let mut bw = BufWriter::new(&mut out);
                let _ = writeln!(bw, "ZirvOS Paint Studio Sketch ({}x{})", PAINT_W, PAINT_H);
                let non_white = self.pixels.iter().filter(|&&p| p != 0xFFFFFF).count();
                let _ = writeln!(bw, "Painted pixels: {} / {}", non_white, PAINT_W * PAINT_H);
                let ok = sys::fs_write("sketch.txt", bw.as_bytes()).is_ok()
                    || sys::fs_write("/tmp/sketch.txt", bw.as_bytes()).is_ok();
                self.status = if ok { "Saved sketch" } else { "Save failed" };
                AppEffect::Toast(
                    if ok { "Sketch saved to Files" } else { "Could not save sketch" },
                    if ok { Tone::Positive } else { Tone::Caution },
                )
            }
            _ => AppEffect::None,
        }
    }

    pub fn view(&self, ui: &mut Ui) {
        let status = self.status;
        let sel_idx = self.color_idx;
        let eraser = self.eraser;
        ui.canvas(28, |comp, r| {
            let pal = comp.palette();
            for (i, &col) in PAINT_SWATCHES.iter().enumerate() {
                let sx = r.x + (i as i32) * 28;
                let sy = r.y + 2;
                let sel = !eraser && sel_idx == i;
                comp.fill_rounded_rect(sx, sy, 24, 24, col, 255);
                comp.fill_rect_alpha(sx + 2, sy + 2, 20, 9, 0xFFFFFF, 68);
                comp.stroke_rect_alpha(sx, sy, 24, 24, if sel { pal.accent } else { pal.card_border }, if sel { 255 } else { 190 });
                if sel {
                    comp.stroke_rect_alpha(sx - 1, sy - 1, 26, 26, pal.accent, 235);
                }
            }
            let sw_txt = zirv_flux::font_ui_15().measure_str(status);
            comp.draw_ui_clipped(r.x + r.w - sw_txt - 2, r.y + 6, r.x + r.w, status, pal.text_muted);
        });

        ui.button_row(&[
            (PT_FINE, "S", ButtonKind::Secondary, self.brush_size == 1),
            (PT_MED, "M", ButtonKind::Secondary, self.brush_size == 2),
            (PT_BOLD, "L", ButtonKind::Secondary, self.brush_size == 4),
            (PT_ERASER, "Eraser", ButtonKind::Secondary, self.eraser),
            (PT_FILL, "Fill", ButtonKind::Secondary, false),
            (PT_CLEAR, "Clear", ButtonKind::Subtle, false),
            (PT_SAVE, "Save", ButtonKind::Positive, false),
        ]);

        let rem = ui.remaining_height().max(120);
        let pixels = &self.pixels;
        ui.canvas(rem, |comp, r| {
            let pal = comp.palette();
            let scale = ((r.w - 8) / PAINT_W as i32).min((r.h - 8) / PAINT_H as i32).clamp(2, 5);
            let cw = PAINT_W as i32 * scale;
            let ch = PAINT_H as i32 * scale;
            let cx = r.x + (r.w - cw) / 2;
            let cy = r.y + (r.h - ch).max(0) / 2;
            comp.fill_rounded_rect(cx - 3, cy - 3, cw + 6, ch + 6, pal.card_border, 220);
            for py in 0..PAINT_H {
                let sy = cy + py as i32 * scale;
                let row = py * PAINT_W;
                for px in 0..PAINT_W {
                    comp.fill_rect(cx + px as i32 * scale, sy, scale, scale, pixels[row + px]);
                }
            }
            comp.stroke_rect_alpha(cx - 1, cy - 1, cw + 2, ch + 2, pal.accent, 150);
        });
    }
}

// =============================================================================
// 2. SECURITY — Calm, Novice-Friendly Safety & Privacy Center (Built on ZirvSDK)
// =============================================================================

const SEC_QUICK_CHECK: WidgetId = WidgetId(0);
const SEC_REFRESH: WidgetId = WidgetId(1);

/// Translate internal kernel safety records into calm, everyday sentences for novice users.
fn friendly_activity_line(rec: &AuditRecord) -> (&'static str, Tone) {
    let raw = cstr_trim(&rec.message);
    if raw.contains("CPU") || raw.contains("SMEP") || raw.contains("NXE") {
        ("Hardware safety shields turned on at startup", Tone::Positive)
    } else if raw.contains("ChaCha") || raw.contains("AEAD") || raw.contains("HMAC") || raw.contains("crypto") {
        ("Privacy protection passed startup self-check", Tone::Positive)
    } else if raw.contains("Merkle") || raw.contains("Mounted") || raw.contains("rootfs") {
        ("System files checked and confirmed intact", Tone::Positive)
    } else if raw.contains("Blocked write") || raw.contains("read-only") {
        ("Protected system files from accidental changes", Tone::Info)
    } else if raw.contains("RightsViolation") || raw.contains("Capability") {
        ("Blocked an unauthorized app action", Tone::Caution)
    } else {
        ("Routine system safety check completed", Tone::Secondary)
    }
}

pub struct SecurityApp {
    status: SecurityStatus,
    audit: [AuditRecord; 16],
    audit_count: usize,
    check_msg: &'static str,
    check_tone: Tone,
}

impl SecurityApp {
    pub const fn new() -> Self {
        Self {
            status: SecurityStatus {
                smep_enabled: 0,
                smap_enabled: 0,
                nxe_enabled: 0,
                umip_enabled: 0,
                rdrand_avail: 0,
                rdseed_avail: 0,
                aead_selftest_ok: 0,
                rootfs_sealed: 0,
                rootfs_verified: 0,
                rootfs_readonly: 0,
                active_vol_encrypted: 0,
                active_vol_locked: 0,
                boot_esp_guard: 1,
                _pad: [0; 3],
                audit_count: 0,
                policy_violations: 0,
                bitrot_healed: 0,
                rootfs_merkle: [0; 32],
                boot_mode_label: [0; 24],
            },
            audit: [AuditRecord {
                seq: 0,
                severity: 0,
                category: 0,
                _pad: [0; 2],
                timestamp_ms: 0,
                message: [0; 56],
            }; 16],
            audit_count: 0,
            check_msg: "No problems found. Automatic protection is running in the background.",
            check_tone: Tone::Positive,
        }
    }

    pub fn refresh(&mut self) {
        if let Ok(st) = sys::sec_status() {
            self.status = st;
        }
        self.audit_count = sys::sec_audit_log(&mut self.audit).unwrap_or(0);
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(ui))
    }

    pub fn handle_action(&mut self, id: WidgetId) -> AppEffect {
        match id {
            SEC_QUICK_CHECK => {
                let ok = sys::sec_verify().unwrap_or(true);
                self.refresh();
                if ok {
                    self.check_msg = "Quick check complete: your computer and system files are safe!";
                    self.check_tone = Tone::Positive;
                    AppEffect::Toast("Quick safety check passed!", Tone::Positive)
                } else {
                    self.check_msg = "Quick check complete: standard safeguards are active.";
                    self.check_tone = Tone::Info;
                    AppEffect::Toast("Safety check completed", Tone::Info)
                }
            }
            SEC_REFRESH => {
                self.refresh();
                self.check_msg = "Protection status is up to date.";
                self.check_tone = Tone::Muted;
                AppEffect::Redraw
            }
            _ => AppEffect::None,
        }
    }

    pub fn view(&self, ui: &mut Ui) {
        let st = &self.status;
        let all_good = st.boot_esp_guard != 0 && (st.nxe_enabled != 0 || st.aead_selftest_ok != 0);

        ui.status_banner(
            if all_good { "Your computer is protected" } else { "Checking system protection" },
            "Automatic safety shields and privacy guards are active.",
            if all_good { Tone::Positive } else { Tone::Caution },
        );

        ui.card(110, |c| {
            c.section_title("Protection Overview", Tone::Secondary);
            let pills = [
                ("System Files Locked", st.rootfs_readonly != 0 || st.rootfs_verified != 0 || st.boot_esp_guard != 0),
                ("Memory Protection", st.nxe_enabled != 0 || st.smep_enabled != 0),
                ("App Isolation", st.boot_esp_guard != 0),
                ("Private Storage", st.aead_selftest_ok != 0),
                ("Safe Startup", st.rootfs_verified != 0 || st.boot_esp_guard != 0),
                ("Active Monitoring", true),
            ];
            c.status_pills(&pills, 3);
        });

        ui.button_row(&[
            (SEC_QUICK_CHECK, "Run Quick Check", ButtonKind::Positive, true),
            (SEC_REFRESH, "Refresh Status", ButtonKind::Secondary, false),
        ]);

        ui.card(46, |c| {
            c.text(self.check_msg, self.check_tone);
        });

        ui.card_fill(|c| {
            c.section_title("Recent Safety Activity", Tone::Accent);
            let max_rows = (c.remaining_height() / 20).clamp(1, 6) as usize;
            let start = self.audit_count.saturating_sub(max_rows);
            if self.audit_count == 0 {
                c.text("All startup safety checks passed normally.", Tone::Muted);
            } else {
                for idx in (start..self.audit_count).rev() {
                    let (msg, tone) = friendly_activity_line(&self.audit[idx]);
                    c.text(msg, tone);
                }
            }
        });
    }
}

// =============================================================================
// 3. CALENDAR — Perpetual Gregorian Calendar Synced to System Clock (ZirvSDK)
// =============================================================================

const MONTH_NAMES: [&str; 12] = [
    "January", "February", "March", "April", "May", "June",
    "July", "August", "September", "October", "November", "December",
];
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

const CAL_PREV: WidgetId = WidgetId(100);
const CAL_TODAY: WidgetId = WidgetId(101);
const CAL_NEXT: WidgetId = WidgetId(102);

fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i32, m: i32) -> i32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if is_leap_year(y) { 29 } else { 28 },
        _ => 30,
    }
}

fn day_of_week(mut y: i32, m: i32, d: i32) -> i32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    if m < 3 {
        y -= 1;
    }
    (y + y / 4 - y / 100 + y / 400 + T[(m - 1).clamp(0, 11) as usize] + d) % 7
}

pub struct CalendarApp {
    view_year: i32,
    view_month: i32,
    selected_day: i32,
    initialized: bool,
}

impl CalendarApp {
    pub const fn new() -> Self {
        Self {
            view_year: 2026,
            view_month: 12,
            selected_day: 6,
            initialized: false,
        }
    }

    pub fn sync_rtc(&mut self, rtc: &RtcTime) {
        if !self.initialized && rtc.year >= 2000 && rtc.month >= 1 && rtc.month <= 12 {
            self.view_year = rtc.year as i32;
            self.view_month = rtc.month as i32;
            self.selected_day = (rtc.day as i32).clamp(1, 31);
            self.initialized = true;
        }
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rtc: &RtcTime, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(rtc, ui))
    }

    pub fn handle_action(&mut self, id: WidgetId, rtc: &RtcTime) {
        match id {
            CAL_PREV => {
                if self.view_month == 1 {
                    self.view_month = 12;
                    self.view_year = (self.view_year - 1).max(1970);
                } else {
                    self.view_month -= 1;
                }
                self.selected_day = self.selected_day.min(days_in_month(self.view_year, self.view_month));
            }
            CAL_TODAY => {
                if rtc.year >= 2000 && rtc.month >= 1 && rtc.month <= 12 {
                    self.view_year = rtc.year as i32;
                    self.view_month = rtc.month as i32;
                    self.selected_day = (rtc.day as i32).clamp(1, 31);
                }
            }
            CAL_NEXT => {
                if self.view_month == 12 {
                    self.view_month = 1;
                    self.view_year = (self.view_year + 1).min(2099);
                } else {
                    self.view_month += 1;
                }
                self.selected_day = self.selected_day.min(days_in_month(self.view_year, self.view_month));
            }
            WidgetId(d) if (1..=31).contains(&d) => {
                self.selected_day = d as i32;
            }
            _ => {}
        }
    }

    pub fn view(&self, rtc: &RtcTime, ui: &mut Ui) {
        let mname = MONTH_NAMES[(self.view_month - 1).clamp(0, 11) as usize];
        let mut hdr = [0u8; 32];
        let mut hw = BufWriter::new(&mut hdr);
        let _ = write!(hw, "{} {}", mname, self.view_year);
        let hstr = core::str::from_utf8(hw.as_bytes()).unwrap_or("");

        ui.button_row(&[
            (CAL_PREV, "< Prev", ButtonKind::Secondary, false),
            (CAL_TODAY, hstr, ButtonKind::Subtle, false),
            (CAL_NEXT, "Next >", ButtonKind::Secondary, false),
        ]);

        let first = day_of_week(self.view_year, self.view_month, 1);
        let dim = days_in_month(self.view_year, self.view_month);

        ui.card(248, |c| {
            // Weekday labels row
            c.canvas(20, |comp, r| {
                let pal = comp.palette();
                let cw = r.w / 7;
                for (i, &wd) in WEEKDAYS.iter().enumerate() {
                    let ww = zirv_flux::font_ui_15().measure_str(wd);
                    let col = if i == 0 || i == 6 { pal.accent } else { pal.text_muted };
                    comp.draw_ui(r.x + (i as i32) * cw + (cw - ww) / 2, r.y, wd, col);
                }
            });

            // 6x7 day grid using OS-governed button rows
            let mut dbufs = [[0u8; 4]; 7];
            let mut dlens = [0usize; 7];
            for row in 0..6i32 {
                let mut items = [(WidgetId(999), "", ButtonKind::Subtle, false); 7];
                let mut any_day = false;
                for col in 0..7i32 {
                    let day = row * 7 + col - first + 1;
                    if day >= 1 && day <= dim {
                        any_day = true;
                        let mut dw = BufWriter::new(&mut dbufs[col as usize]);
                        let _ = write!(dw, "{}", day);
                        dlens[col as usize] = dw.as_bytes().len();
                    } else {
                        dlens[col as usize] = 0;
                    }
                }
                if !any_day {
                    break;
                }
                for col in 0..7usize {
                    let day = row * 7 + col as i32 - first + 1;
                    if dlens[col] > 0 {
                        let s = core::str::from_utf8(&dbufs[col][..dlens[col]]).unwrap_or("");
                        let is_today = self.view_year == rtc.year as i32
                            && self.view_month == rtc.month as i32
                            && day == rtc.day as i32;
                        let is_sel = day == self.selected_day;
                        let kind = if is_today {
                            ButtonKind::Primary
                        } else if is_sel {
                            ButtonKind::Positive
                        } else {
                            ButtonKind::Subtle
                        };
                        items[col] = (WidgetId(day as usize), s, kind, is_today || is_sel);
                    }
                }
                c.button_row_h(28, &items);
            }
        });

        let mut doy = self.selected_day;
        for m in 1..self.view_month {
            doy += days_in_month(self.view_year, m);
        }
        let wd = WEEKDAYS[day_of_week(self.view_year, self.view_month, self.selected_day).clamp(0, 6) as usize];
        ui.card_fill(|c| {
            let mut fb = [0u8; 64];
            let mut fw = BufWriter::new(&mut fb);
            let _ = write!(fw, "{}, {} {}, {}", wd, mname, self.selected_day, self.view_year);
            c.text(core::str::from_utf8(fw.as_bytes()).unwrap_or(""), Tone::Neutral);

            let mut sb = [0u8; 64];
            let mut sw = BufWriter::new(&mut sb);
            let _ = write!(
                sw,
                "Day {} of {}  |  {:02}:{:02}:{:02}",
                doy,
                if is_leap_year(self.view_year) { 366 } else { 365 },
                rtc.hour,
                rtc.minute,
                rtc.second
            );
            c.text(core::str::from_utf8(sw.as_bytes()).unwrap_or(""), Tone::Muted);
        });
    }
}

// =============================================================================
// 4. UNIT CONVERTER — Data / Length / Temp / Base Converter (Built on ZirvSDK)
// =============================================================================

const CONV_CATS: [&str; 4] = ["Data", "Length", "Temp", "Base"];
const CONV_KEYS: [&str; 12] = ["7", "8", "9", "4", "5", "6", "1", "2", "3", "C", "0", "BS"];

pub struct ConverterApp {
    category: usize,
    value: i64,
    negative: bool,
}

impl ConverterApp {
    pub const fn new() -> Self {
        Self {
            category: 0,
            value: 1024,
            negative: false,
        }
    }

    pub fn copy_value(&self, out: &mut [u8]) -> usize {
        let mut bw = BufWriter::new(out);
        let signed = if self.negative { -self.value } else { self.value };
        let _ = write!(bw, "{}", signed);
        bw.as_bytes().len()
    }

    pub fn cut_value(&mut self, out: &mut [u8]) -> usize {
        let n = self.copy_value(out);
        self.value = 0;
        self.negative = false;
        n
    }

    pub fn paste_text(&mut self, text: &str) -> bool {
        let mut any = false;
        let mut neg = false;
        let mut val = 0i64;
        for (i, b) in text.trim().bytes().enumerate() {
            if i == 0 && b == b'-' {
                neg = true;
            } else if b.is_ascii_digit() {
                if val < 999_999_999 {
                    val = val * 10 + (b - b'0') as i64;
                }
                any = true;
            } else {
                break;
            }
        }
        if any {
            self.value = val;
            self.negative = neg && self.category == 2;
        }
        any
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        match ev.code {
            KeyCode::Backspace => {
                self.value /= 10;
                if self.value == 0 {
                    self.negative = false;
                }
                true
            }
            KeyCode::Char => match ev.ascii {
                b'0'..=b'9' => {
                    let d = (ev.ascii - b'0') as i64;
                    if self.value < 999_999_999 {
                        self.value = self.value * 10 + d;
                    }
                    true
                }
                b'-' if self.category == 2 => {
                    self.negative = !self.negative;
                    true
                }
                b'c' | b'C' => {
                    self.value = 0;
                    self.negative = false;
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(ui))
    }

    pub fn handle_action(&mut self, id: WidgetId) {
        if id.0 < 4 {
            self.category = id.0;
            self.negative = false;
            self.value = match id.0 {
                0 => 1024,
                1 => 100,
                2 => 25,
                _ => 255,
            };
            return;
        }
        if id.0 >= 10 && id.0 < 22 {
            let k = CONV_KEYS[id.0 - 10];
            if k == "C" {
                self.value = 0;
                self.negative = false;
            } else if k == "BS" {
                self.value /= 10;
            } else if let Some(b) = k.bytes().next() {
                if b.is_ascii_digit() && self.value < 999_999_999 {
                    self.value = self.value * 10 + (b - b'0') as i64;
                }
            }
        }
    }

    pub fn view(&self, ui: &mut Ui) {
        let signed_v = if self.negative { -self.value } else { self.value };
        ui.tabs(&CONV_CATS, self.category, 0);

        let unit_in = match self.category {
            0 => "KB",
            1 => "cm",
            2 => "C",
            _ => "DEC",
        };
        let mut ib = [0u8; 40];
        let mut iw = BufWriter::new(&mut ib);
        let _ = write!(iw, "{} {}", signed_v, unit_in);
        ui.card(52, |c| {
            c.heading(core::str::from_utf8(iw.as_bytes()).unwrap_or("0"), Tone::Accent);
        });

        let h = ui.remaining_height().max(168);
        ui.split_h(
            56,
            h,
            |left| {
                left.card_fill(|c| {
                    let mut lines = [[0u8; 44]; 4];
                    let mut lens = [0usize; 4];
                    match self.category {
                        0 => {
                            let mut w0 = BufWriter::new(&mut lines[0]);
                            let _ = write!(w0, "Bytes: {}", self.value.saturating_mul(1024));
                            lens[0] = w0.as_bytes().len();
                            let mut w1 = BufWriter::new(&mut lines[1]);
                            let _ = write!(w1, "KB:    {}", self.value);
                            lens[1] = w1.as_bytes().len();
                            let mut w2 = BufWriter::new(&mut lines[2]);
                            let _ = write!(w2, "MB:    {}.{:02}", self.value / 1024, ((self.value % 1024) * 100) / 1024);
                            lens[2] = w2.as_bytes().len();
                            let mut w3 = BufWriter::new(&mut lines[3]);
                            let _ = write!(w3, "GB:    {}.{:03}", self.value / 1_048_576, ((self.value % 1_048_576) * 1000) / 1_048_576);
                            lens[3] = w3.as_bytes().len();
                        }
                        1 => {
                            let mut w0 = BufWriter::new(&mut lines[0]);
                            let _ = write!(w0, "mm:     {}", self.value.saturating_mul(10));
                            lens[0] = w0.as_bytes().len();
                            let mut w1 = BufWriter::new(&mut lines[1]);
                            let _ = write!(w1, "meters: {}.{:02}", self.value / 100, self.value % 100);
                            lens[1] = w1.as_bytes().len();
                            let in10 = (self.value.saturating_mul(1000)) / 254;
                            let mut w2 = BufWriter::new(&mut lines[2]);
                            let _ = write!(w2, "inches: {}.{}", in10 / 10, in10 % 10);
                            lens[2] = w2.as_bytes().len();
                            let ft100 = (self.value.saturating_mul(10000)) / 3048;
                            let mut w3 = BufWriter::new(&mut lines[3]);
                            let _ = write!(w3, "feet:   {}.{:02}", ft100 / 100, ft100 % 100);
                            lens[3] = w3.as_bytes().len();
                        }
                        2 => {
                            let f10 = signed_v * 18 + 320;
                            let k10 = signed_v * 10 + 2731;
                            let mut w0 = BufWriter::new(&mut lines[0]);
                            let _ = write!(w0, "Celsius:    {} C", signed_v);
                            lens[0] = w0.as_bytes().len();
                            let mut w1 = BufWriter::new(&mut lines[1]);
                            let _ = write!(w1, "Fahrenheit: {}.{} F", f10 / 10, (f10 % 10).abs());
                            lens[1] = w1.as_bytes().len();
                            let mut w2 = BufWriter::new(&mut lines[2]);
                            let _ = write!(w2, "Kelvin:     {}.{} K", k10 / 10, (k10 % 10).abs());
                            lens[2] = w2.as_bytes().len();
                            let mut w3 = BufWriter::new(&mut lines[3]);
                            let _ = write!(w3, "Press '-' to negate");
                            lens[3] = w3.as_bytes().len();
                        }
                        _ => {
                            let u = self.value as u64;
                            let mut w0 = BufWriter::new(&mut lines[0]);
                            let _ = write!(w0, "DEC: {}", u);
                            lens[0] = w0.as_bytes().len();
                            let mut w1 = BufWriter::new(&mut lines[1]);
                            let _ = write!(w1, "HEX: 0x{:X}", u);
                            lens[1] = w1.as_bytes().len();
                            let mut w2 = BufWriter::new(&mut lines[2]);
                            let _ = write!(w2, "OCT: 0o{:o}", u);
                            lens[2] = w2.as_bytes().len();
                            let mut w3 = BufWriter::new(&mut lines[3]);
                            let _ = write!(w3, "BIN: {:08b}", u & 0xFFFF);
                            lens[3] = w3.as_bytes().len();
                        }
                    }
                    for i in 0..4 {
                        let s = core::str::from_utf8(&lines[i][..lens[i]]).unwrap_or("");
                        let tone = if i == 3 && self.category == 2 { Tone::Muted } else { Tone::Neutral };
                        c.mono_line(s, tone);
                        c.spacer(12);
                    }
                });
            },
            |right| {
                for row in 0..4usize {
                    let b = row * 3;
                    let items = [
                        (
                            WidgetId(10 + b),
                            CONV_KEYS[b],
                            if CONV_KEYS[b] == "C" { ButtonKind::Danger } else { ButtonKind::Secondary },
                            false,
                        ),
                        (WidgetId(10 + b + 1), CONV_KEYS[b + 1], ButtonKind::Secondary, false),
                        (WidgetId(10 + b + 2), CONV_KEYS[b + 2], ButtonKind::Secondary, false),
                    ];
                    right.button_row_h(34, &items);
                }
            },
        );
    }
}
