//! Everyday Consumer Applications for **ZirvUI** built on **ZirvSDK**:
//! - **Notes**: Simple multi-line notepad with Save / Load to Files
//! - **Calculator**: Clean 4x5 keypad calculator (mouse + keyboard)
//! - **Network Panel**: Novice-friendly Internet panel embedded inside Settings -> Network
//! - **Clock**: Live digital clock, date, and Stopwatch

use core::fmt::Write;
use zirv_flux::font_ui_15;
use zirv_sdk::{AppEffect, ButtonKind, IconId, Rect, Tone, Ui, UiStyleSpec, WidgetId};
use zirv_shell::{sys, BufWriter};
use zirvos_abi::{KeyCode, KeyEvent, NetInfo, RtcTime};

// =============================================================================
// 1. Notes App (Multi-Line Notepad built on ZirvSDK)
// =============================================================================

const NOTES_CAP: usize = 1024;
const NOTES_NEW: WidgetId = WidgetId(0);
const NOTES_SAVE: WidgetId = WidgetId(1);
const NOTES_LOAD: WidgetId = WidgetId(2);

pub struct NotesApp {
    buf: [u8; NOTES_CAP],
    len: usize,
    sel_all: bool,
    status: &'static str,
}

impl NotesApp {
    pub const fn new() -> Self {
        Self {
            buf: [0; NOTES_CAP],
            len: 0,
            sel_all: false,
            status: "Ready",
        }
    }

    pub fn init_welcome(&mut self) {
        let welcome = b"Welcome to ZirvOS!\n\nClick anywhere in this note and start typing.\nUse Ctrl+C / Ctrl+X / Ctrl+V / Ctrl+A and Alt+V for Clipboard.\n\nOpen Settings to switch between Dark Mode,\nLight Mode, Accent Colors, Display & Sound.";
        let n = welcome.len().min(NOTES_CAP);
        self.buf[..n].copy_from_slice(&welcome[..n]);
        self.len = n;
        self.sel_all = false;
        self.status = "Ready";
    }

    pub fn select_all(&mut self) -> bool {
        if self.len > 0 {
            self.sel_all = true;
            self.status = "All text selected";
            true
        } else {
            false
        }
    }

    pub fn copy_text(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    pub fn cut_text(&mut self, out: &mut [u8]) -> usize {
        if self.len == 0 {
            return 0;
        }
        let n = self.len.min(out.len());
        out[..n].copy_from_slice(&self.buf[..n]);
        self.len = 0;
        self.sel_all = false;
        self.status = "Cut to clipboard";
        n
    }

    pub fn paste_text(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        if self.sel_all {
            self.len = 0;
            self.sel_all = false;
        }
        let mut added = false;
        for &b in text.as_bytes() {
            if self.len >= NOTES_CAP {
                break;
            }
            if b == b'\n' || (0x20..=0x7E).contains(&b) {
                self.buf[self.len] = b;
                self.len += 1;
                added = true;
            }
        }
        if added {
            self.status = "Pasted from clipboard";
        }
        added
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        match ev.code {
            KeyCode::Enter => {
                if self.sel_all {
                    self.len = 0;
                    self.sel_all = false;
                }
                if self.len < NOTES_CAP {
                    self.buf[self.len] = b'\n';
                    self.len += 1;
                    self.status = "Unsaved changes";
                    return true;
                }
            }
            KeyCode::Backspace => {
                if self.sel_all {
                    self.len = 0;
                    self.sel_all = false;
                    self.status = "Unsaved changes";
                    return true;
                }
                if self.len > 0 {
                    self.len -= 1;
                    self.status = "Unsaved changes";
                    return true;
                }
            }
            KeyCode::Char => {
                if (ev.modifiers & KeyEvent::MOD_CTRL) != 0 {
                    return false;
                }
                if self.sel_all {
                    self.len = 0;
                    self.sel_all = false;
                }
                if self.len < NOTES_CAP && (0x20..=0x7E).contains(&ev.ascii) {
                    self.buf[self.len] = ev.ascii;
                    self.len += 1;
                    self.status = "Unsaved changes";
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(ui, false))
    }

    pub fn handle_action(&mut self, id: WidgetId) -> AppEffect {
        match id {
            NOTES_NEW => {
                self.len = 0;
                self.status = "New note";
                AppEffect::Redraw
            }
            NOTES_SAVE => {
                if sys::fs_write("notes.txt", &self.buf[..self.len]).is_ok() {
                    let _ = sys::store_write("notes.txt", &self.buf[..self.len]);
                    self.status = "Saved to Files";
                    return AppEffect::Toast("Note saved to Files", Tone::Positive);
                } else if sys::store_write("notes.txt", &self.buf[..self.len]).is_ok() {
                    self.status = "Saved";
                    return AppEffect::Toast("Note saved", Tone::Positive);
                }
                self.status = "Could not save";
                AppEffect::Redraw
            }
            NOTES_LOAD => {
                if let Ok(n) = sys::fs_read("notes.txt", &mut self.buf) {
                    self.len = n.min(NOTES_CAP);
                    self.status = "Loaded from Files";
                } else if let Ok(n) = sys::store_read("notes.txt", &mut self.buf) {
                    self.len = n.min(NOTES_CAP);
                    self.status = "Loaded";
                } else {
                    self.status = "No saved note yet";
                }
                AppEffect::Redraw
            }
            _ => AppEffect::None,
        }
    }

    pub fn view(&self, ui: &mut Ui, focused: bool) {
        ui.button_row(&[
            (NOTES_NEW, "New", ButtonKind::Secondary, false),
            (NOTES_SAVE, "Save", ButtonKind::Positive, false),
            (NOTES_LOAD, "Load", ButtonKind::Secondary, false),
        ]);
        ui.text_right(self.status, Tone::Muted);
        ui.card_fill(|c| {
            let h = c.remaining_height().max(48);
            let text = core::str::from_utf8(&self.buf[..self.len]).unwrap_or("");
            c.canvas(h, |comp, r| {
                let pal = comp.palette();
                let f = font_ui_15();
                let line_h = 22i32;
                let max_x = r.x + r.w - 4;
                let max_y = r.y + r.h - 18;
                let mut cx = r.x;
                let mut cy = r.y;

                if self.sel_all && self.len > 0 {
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
            });
        });
    }
}

// =============================================================================
// 2. Calculator App (Interactive 4x5 Keypad built on ZirvSDK)
// =============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum CalcOp {
    None,
    Add,
    Sub,
    Mul,
    Div,
}

pub const CALC_KEYS: [&str; 20] = [
    "C", "+/-", "%", "/",
    "7", "8", "9", "x",
    "4", "5", "6", "-",
    "1", "2", "3", "+",
    "0", "00", "BS", "=",
];

pub struct CalcApp {
    acc: i64,
    cur: i64,
    op: CalcOp,
    entering: bool,
    error: bool,
}

impl CalcApp {
    pub const fn new() -> Self {
        Self {
            acc: 0,
            cur: 0,
            op: CalcOp::None,
            entering: false,
            error: false,
        }
    }

    fn apply_pending(&mut self) {
        if self.error {
            return;
        }
        match self.op {
            CalcOp::None => self.acc = self.cur,
            CalcOp::Add => self.acc = self.acc.saturating_add(self.cur),
            CalcOp::Sub => self.acc = self.acc.saturating_sub(self.cur),
            CalcOp::Mul => self.acc = self.acc.saturating_mul(self.cur),
            CalcOp::Div => {
                if self.cur == 0 {
                    self.error = true;
                } else {
                    self.acc /= self.cur;
                }
            }
        }
        self.cur = self.acc;
    }

    pub fn press_key(&mut self, idx: usize) -> bool {
        if idx >= CALC_KEYS.len() {
            return false;
        }
        match idx {
            0 => {
                self.acc = 0;
                self.cur = 0;
                self.op = CalcOp::None;
                self.entering = false;
                self.error = false;
            }
            1 => {
                self.cur = self.cur.saturating_neg();
                if !self.entering {
                    self.acc = self.cur;
                }
            }
            2 => self.cur /= 100,
            3 => self.set_op(CalcOp::Div),
            7 => self.set_op(CalcOp::Mul),
            11 => self.set_op(CalcOp::Sub),
            15 => self.set_op(CalcOp::Add),
            18 => {
                if self.entering {
                    self.cur /= 10;
                }
            }
            19 => {
                self.apply_pending();
                self.op = CalcOp::None;
                self.entering = false;
            }
            17 => {
                self.push_digit(0);
                self.push_digit(0);
            }
            _ => {
                if let Some(d) = CALC_KEYS[idx].bytes().next() {
                    if d.is_ascii_digit() {
                        self.push_digit((d - b'0') as i64);
                    }
                }
            }
        }
        true
    }

    fn push_digit(&mut self, d: i64) {
        if self.error {
            self.error = false;
            self.acc = 0;
            self.op = CalcOp::None;
            self.cur = 0;
        }
        if !self.entering {
            self.cur = d;
            self.entering = true;
        } else if self.cur.abs() < 100_000_000_000 {
            let sign = if self.cur < 0 { -1 } else { 1 };
            self.cur = self.cur.saturating_mul(10).saturating_add(d * sign);
        }
    }

    fn set_op(&mut self, next: CalcOp) {
        if self.entering {
            self.apply_pending();
            self.entering = false;
        } else {
            self.acc = self.cur;
        }
        self.op = next;
    }

    pub fn copy_value(&self, out: &mut [u8]) -> usize {
        let mut bw = BufWriter::new(out);
        let _ = write!(bw, "{}", self.cur);
        bw.as_bytes().len()
    }

    pub fn cut_value(&mut self, out: &mut [u8]) -> usize {
        let n = self.copy_value(out);
        self.press_key(0); // Clear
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
                if val < 100_000_000_000 {
                    val = val.saturating_mul(10).saturating_add((b - b'0') as i64);
                }
                any = true;
            } else {
                break;
            }
        }
        if any {
            self.error = false;
            self.cur = if neg { -val } else { val };
            self.entering = true;
        }
        any
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        match ev.code {
            KeyCode::Enter => self.press_key(19),
            KeyCode::Backspace => self.press_key(18),
            KeyCode::Char => match ev.ascii {
                b'0' => self.press_key(16),
                b'1' => self.press_key(12),
                b'2' => self.press_key(13),
                b'3' => self.press_key(14),
                b'4' => self.press_key(8),
                b'5' => self.press_key(9),
                b'6' => self.press_key(10),
                b'7' => self.press_key(4),
                b'8' => self.press_key(5),
                b'9' => self.press_key(6),
                b'+' => self.press_key(15),
                b'-' => self.press_key(11),
                b'*' | b'x' | b'X' => self.press_key(7),
                b'/' => self.press_key(3),
                b'=' => self.press_key(19),
                b'c' | b'C' => self.press_key(0),
                _ => false,
            },
            _ => false,
        }
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(ui))
    }

    pub fn view(&self, ui: &mut Ui) {
        ui.card(76, |c| {
            let op_str = match self.op {
                CalcOp::None => "",
                CalcOp::Add => "+",
                CalcOp::Sub => "-",
                CalcOp::Mul => "x",
                CalcOp::Div => "/",
            };
            if !op_str.is_empty() {
                let mut hbuf = [0u8; 32];
                let mut hw = BufWriter::new(&mut hbuf);
                let _ = write!(hw, "{} {}", self.acc, op_str);
                c.text_right(core::str::from_utf8(hw.as_bytes()).unwrap_or(""), Tone::Muted);
            } else {
                c.spacer(20);
            }
            let mut rbuf = [0u8; 32];
            let mut rw = BufWriter::new(&mut rbuf);
            if self.error {
                let _ = write!(rw, "Error");
            } else {
                let _ = write!(rw, "{}", self.cur);
            }
            c.heading_right(core::str::from_utf8(rw.as_bytes()).unwrap_or("0"), Tone::Neutral);
        });

        for row in 0..5usize {
            let b = row * 4;
            let row_items = [
                (
                    WidgetId(b),
                    CALC_KEYS[b],
                    if b == 0 { ButtonKind::Danger } else { ButtonKind::Secondary },
                    false,
                ),
                (WidgetId(b + 1), CALC_KEYS[b + 1], ButtonKind::Secondary, false),
                (WidgetId(b + 2), CALC_KEYS[b + 2], ButtonKind::Secondary, false),
                (
                    WidgetId(b + 3),
                    CALC_KEYS[b + 3],
                    if b + 3 == 19 { ButtonKind::Primary } else { ButtonKind::Secondary },
                    b + 3 == 19,
                ),
            ];
            ui.button_row_h(48, &row_items);
        }
    }
}

// =============================================================================
// 3. Novice-Friendly Network Panel (Embedded inside Settings -> Network)
// =============================================================================

pub struct NetUiApp {
    pub status_msg: &'static str,
    pub status_tone: Tone,
}

impl NetUiApp {
    pub const fn new() -> Self {
        Self {
            status_msg: "Click Test Connection to check internet access.",
            status_tone: Tone::Muted,
        }
    }

    pub fn click_action(&mut self, btn: usize, net: &mut NetInfo) -> Option<&'static str> {
        match btn {
            0 => {
                // Reconnect / Refresh network address
                match sys::net_dhcp_renew() {
                    Ok(()) => {
                        if let Ok(n) = sys::net_info() {
                            *net = n;
                        }
                        self.status_msg = "Reconnected to your network.";
                        self.status_tone = Tone::Positive;
                        Some("Network reconnected")
                    }
                    Err(_) => {
                        self.status_msg = "Could not connect. Check that your network cable is plugged in.";
                        self.status_tone = Tone::Caution;
                        None
                    }
                }
            }
            1 => {
                // Simple one-click Internet Connection Test
                let target = [1, 1, 1, 1];
                let ok_inet = sys::net_ping_ex(target, 1500, 64).map(|r| r.ok != 0).unwrap_or(false)
                    || sys::net_tcp_probe(target, 80, 1500).map(|t| t.connected != 0).unwrap_or(false);
                if let Ok(n) = sys::net_info() {
                    *net = n;
                }
                if ok_inet {
                    self.status_msg = "Your internet connection is working smoothly!";
                    self.status_tone = Tone::Positive;
                    return Some("Internet connection verified");
                }
                let gw = if net.gateway != [0; 4] { net.gateway } else { [10, 0, 2, 2] };
                if sys::net_ping_ex(gw, 1200, 64).map(|r| r.ok != 0).unwrap_or(false) {
                    self.status_msg = "Connected to local network (no external internet).";
                    self.status_tone = Tone::Info;
                } else {
                    self.status_msg = "Offline right now. Check your network and try Reconnect.";
                    self.status_tone = Tone::Caution;
                }
                None
            }
            _ => None,
        }
    }

    pub fn view(&self, net: &NetInfo, ui: &mut Ui, base_id: usize) {
        let connected = net.present != 0 && net.link_up != 0 && net.ip != [0; 4];
        let waiting = net.present != 0 && net.link_up != 0 && !connected;

        let (title, detail, tone) = if connected {
            ("Connected to the Internet", "Your wired network connection is active.", Tone::Positive)
        } else if waiting {
            ("Connecting to Network...", "Waiting for your router to assign an address.", Tone::Caution)
        } else if net.present != 0 {
            ("Network Cable Disconnected", "Plug in a network cable to go online.", Tone::Muted)
        } else {
            ("No Network Adapter Found", "Connect a network adapter to access the internet.", Tone::Muted)
        };
        ui.status_banner_icon(IconId::Network, title, detail, tone);

        ui.card(142, |c| {
            c.section_title("Connection Details", Tone::Accent);
            c.key_value(
                "Status:",
                if connected { "Connected" } else if waiting { "Connecting" } else { "Offline" },
                if connected { Tone::Positive } else { Tone::Muted },
            );

            let mut b1 = [0u8; 32];
            let mut w1 = BufWriter::new(&mut b1);
            if net.ip != [0; 4] {
                let _ = write!(w1, "{}.{}.{}.{}", net.ip[0], net.ip[1], net.ip[2], net.ip[3]);
            } else {
                let _ = write!(w1, "Not assigned");
            }
            c.key_value("Device Address:", core::str::from_utf8(w1.as_bytes()).unwrap_or("-"), Tone::Neutral);

            let mut b2 = [0u8; 32];
            let mut w2 = BufWriter::new(&mut b2);
            if net.gateway != [0; 4] {
                let _ = write!(w2, "{}.{}.{}.{}", net.gateway[0], net.gateway[1], net.gateway[2], net.gateway[3]);
            } else {
                let _ = write!(w2, "-");
            }
            c.key_value("Router:", core::str::from_utf8(w2.as_bytes()).unwrap_or("-"), Tone::Neutral);

            let mut b3 = [0u8; 48];
            let mut w3 = BufWriter::new(&mut b3);
            let _ = write!(
                w3,
                "Received {} KB  |  Sent {} KB",
                (net.rx_bytes + 512) / 1024,
                (net.tx_bytes + 512) / 1024
            );
            c.key_value("Data Used:", core::str::from_utf8(w3.as_bytes()).unwrap_or("-"), Tone::Secondary);
        });

        ui.button_row(&[
            (WidgetId(base_id), "Reconnect", ButtonKind::Secondary, false),
            (WidgetId(base_id + 1), "Test Connection", ButtonKind::Primary, false),
        ]);

        ui.card(52, |c| {
            c.text(self.status_msg, self.status_tone);
        });
    }
}

// =============================================================================
// 4. Clock & Stopwatch App (Built on ZirvSDK)
// =============================================================================

const CLK_TOGGLE: WidgetId = WidgetId(0);
const CLK_RESET: WidgetId = WidgetId(1);

pub struct ClockApp {
    pub running: bool,
    start_ns: u64,
    accum_ns: u64,
}

impl ClockApp {
    pub const fn new() -> Self {
        Self {
            running: false,
            start_ns: 0,
            accum_ns: 0,
        }
    }

    pub fn elapsed_ns(&self) -> u64 {
        if self.running {
            self.accum_ns + sys::clock_monotonic().saturating_sub(self.start_ns)
        } else {
            self.accum_ns
        }
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rtc: &RtcTime, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(rtc, ui))
    }

    pub fn click_action(&mut self, id: WidgetId) -> bool {
        match id {
            CLK_TOGGLE => {
                if self.running {
                    self.accum_ns = self.elapsed_ns();
                    self.running = false;
                } else {
                    self.start_ns = sys::clock_monotonic();
                    self.running = true;
                }
                true
            }
            CLK_RESET => {
                self.running = false;
                self.accum_ns = 0;
                true
            }
            _ => false,
        }
    }

    pub fn view(&self, rtc: &RtcTime, ui: &mut Ui) {
        ui.card_tone(114, Tone::Accent, |c| {
            c.section_title("Current Time", Tone::Accent);
            let mut tbuf = [0u8; 24];
            let mut tw = BufWriter::new(&mut tbuf);
            let _ = write!(tw, "{:02}:{:02}:{:02}", rtc.hour, rtc.minute, rtc.second);
            c.heading_centered(core::str::from_utf8(tw.as_bytes()).unwrap_or("00:00:00"), Tone::Neutral);

            let mut dbuf = [0u8; 32];
            let mut dw = BufWriter::new(&mut dbuf);
            let _ = write!(dw, "{:04}-{:02}-{:02}", rtc.year, rtc.month, rtc.day);
            c.text_centered(core::str::from_utf8(dw.as_bytes()).unwrap_or(""), Tone::Muted);
        });

        ui.card_fill(|c| {
            c.section_title("Stopwatch", Tone::Accent);
            let ms_tot = self.elapsed_ns() / 1_000_000;
            let mins = (ms_tot / 60_000) % 100;
            let secs = (ms_tot / 1_000) % 60;
            let tenths = (ms_tot / 100) % 10;
            let mut sbuf = [0u8; 24];
            let mut sw = BufWriter::new(&mut sbuf);
            let _ = write!(sw, "{:02}:{:02}.{}", mins, secs, tenths);
            c.heading_centered(core::str::from_utf8(sw.as_bytes()).unwrap_or("00:00.0"), Tone::Neutral);
            c.space_sm();
            c.button_row(&[
                (
                    CLK_TOGGLE,
                    if self.running { "Pause" } else { "Start" },
                    if self.running { ButtonKind::Secondary } else { ButtonKind::Positive },
                    self.running,
                ),
                (CLK_RESET, "Reset", ButtonKind::Secondary, false),
            ]);
        });
    }
}
