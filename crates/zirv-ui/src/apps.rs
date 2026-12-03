//! Everyday Consumer Applications for **ZirvUI** powered by **ZirvFlux** (Light & Dark Theme Aware):
//! - **Notes**: Interactive multi-line notepad with Save/Load to ZirvOS Files
//! - **Calculator**: Glossy glass 4x5 keypad calculator (mouse + keyboard)
//! - **Clock**: Live digital clock, date, and interactive Stopwatch
//! - **Network Panel**: Used inside **Settings -> Network**

use core::fmt::Write;
use zirv_flux::{font_ui_15, font_ui_28, FluxCompositor, IconId};
use zirv_shell::{sys, BufWriter};
use zirvos_abi::{KeyCode, KeyEvent, NetInfo, RtcTime};

// =============================================================================
// 1. Notes App (Multi-Line Notepad with Save / Load)
// =============================================================================

const NOTES_CAP: usize = 1024;

pub struct NotesApp {
    buf: [u8; NOTES_CAP],
    len: usize,
    status: &'static str,
}

impl NotesApp {
    pub const fn new() -> Self {
        Self {
            buf: [0; NOTES_CAP],
            len: 0,
            status: "Ready",
        }
    }

    pub fn init_welcome(&mut self) {
        let welcome = b"Welcome to ZirvOS!\n\nClick anywhere in this note and start typing.\nUse Save to keep your notes in Files.\n\nOpen Settings to switch between Dark Mode,\nLight Mode, Accent Colors, Display & Network.";
        let n = welcome.len().min(NOTES_CAP);
        self.buf[..n].copy_from_slice(&welcome[..n]);
        self.len = n;
        self.status = "Ready";
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        match ev.code {
            KeyCode::Enter => {
                if self.len < NOTES_CAP {
                    self.buf[self.len] = b'\n';
                    self.len += 1;
                    self.status = "Unsaved changes";
                    return true;
                }
            }
            KeyCode::Backspace => {
                if self.len > 0 {
                    self.len -= 1;
                    self.status = "Unsaved changes";
                    return true;
                }
            }
            KeyCode::Char => {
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

    pub fn click_button(&mut self, btn: usize) -> bool {
        match btn {
            0 => {
                self.len = 0;
                self.status = "New note";
                true
            }
            1 => {
                if sys::fs_write("notes.txt", &self.buf[..self.len]).is_ok() {
                    let _ = sys::store_write("notes.txt", &self.buf[..self.len]);
                    self.status = "Saved to ZirvFS";
                } else if sys::store_write("notes.txt", &self.buf[..self.len]).is_ok() {
                    self.status = "Saved to Files";
                } else {
                    self.status = "Could not save";
                }
                true
            }
            2 => {
                if let Ok(n) = sys::fs_read("notes.txt", &mut self.buf) {
                    self.len = n.min(NOTES_CAP);
                    self.status = "Loaded from ZirvFS";
                } else if let Ok(n) = sys::store_read("notes.txt", &mut self.buf) {
                    self.len = n.min(NOTES_CAP);
                    self.status = "Loaded from Files";
                } else {
                    self.status = "No saved note yet";
                }
                true
            }
            _ => false,
        }
    }

    pub fn render(
        &self,
        comp: &mut FluxCompositor,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        focused: bool,
        hovered_btn: Option<usize>,
    ) {
        let pal = comp.palette();
        let labels = ["New", "Save", "Load"];
        for (i, label) in labels.iter().enumerate() {
            let bx = x + (i as i32) * 86;
            let hov = hovered_btn == Some(i);
            let accent = match i {
                1 => 0x10B981,
                2 => pal.accent,
                _ => 0xF59E0B,
            };
            comp.draw_glass_button(bx, y, 78, 28, pal.btn_base, accent, false, hov);
            let tw = font_ui_15().measure_str(label);
            comp.draw_ui(bx + (78 - tw) / 2, y + 5, label, pal.text_primary);
        }

        let sw = font_ui_15().measure_str(self.status);
        comp.draw_ui(x + w - sw - 4, y + 6, self.status, pal.text_muted);

        let ay = y + 38;
        let ah = (h - 38).max(60);
        comp.draw_glass_card(x, ay, w, ah, pal.card_bg, pal.card_border);

        let f = font_ui_15();
        let line_h = 22i32;
        let max_x = x + w - 14;
        let max_y = ay + ah - 18;
        let mut cx = x + 12;
        let mut cy = ay + 10;

        let text = core::str::from_utf8(&self.buf[..self.len]).unwrap_or("");
        for b in text.bytes() {
            if b == b'\n' {
                cx = x + 12;
                cy += line_h;
                if cy > max_y {
                    break;
                }
                continue;
            }
            let adv = f.advance(b);
            if cx + adv > max_x {
                cx = x + 12;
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
}

// =============================================================================
// 2. Calculator App (Interactive 4x5 Glossy Glass Keypad)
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

    pub fn render(
        &self,
        comp: &mut FluxCompositor,
        x: i32,
        y: i32,
        w: i32,
        hovered_key: Option<usize>,
    ) {
        let pal = comp.palette();
        comp.draw_glass_card(x, y, w, 74, pal.card_bg, pal.card_border);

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
            if let Ok(hs) = core::str::from_utf8(hw.as_bytes()) {
                let tw = font_ui_15().measure_str(hs);
                comp.draw_ui(x + w - tw - 14, y + 8, hs, pal.text_muted);
            }
        }

        let mut rbuf = [0u8; 32];
        let mut rw = BufWriter::new(&mut rbuf);
        if self.error {
            let _ = write!(rw, "Error");
        } else {
            let _ = write!(rw, "{}", self.cur);
        }
        let disp = core::str::from_utf8(rw.as_bytes()).unwrap_or("0");
        let f28 = font_ui_28();
        let dw = f28.measure_str(disp);
        comp.draw_heading(x + w - dw - 14, y + 32, disp, pal.text_primary);

        let gap = 8;
        let btn_w = (w - gap * 3) / 4;
        let btn_h = 52;
        for idx in 0..20usize {
            let col = (idx % 4) as i32;
            let row = (idx / 4) as i32;
            let bx = x + col * (btn_w + gap);
            let by = y + 88 + row * (btn_h + gap);
            let hovered = hovered_key == Some(idx);

            let (base, accent, active, txt) = if idx == 19 {
                (pal.accent, pal.accent, true, 0xFFFFFF)
            } else if idx == 0 {
                (
                    if pal.is_light { 0xFEE2E2 } else { 0x451A2B },
                    0xEF4444,
                    false,
                    if pal.is_light { 0x991B1B } else { 0xF8FAFC },
                )
            } else if col == 3 || row == 0 {
                (
                    if pal.is_light { 0xDBEAFE } else { 0x1B2B4B },
                    pal.accent,
                    false,
                    pal.text_primary,
                )
            } else {
                (pal.btn_base, pal.accent, false, pal.text_primary)
            };

            comp.draw_glass_button(bx, by, btn_w, btn_h, base, accent, active, hovered);
            let label = CALC_KEYS[idx];
            let lw = font_ui_15().measure_str(label);
            comp.draw_ui(bx + (btn_w - lw) / 2, by + 17, label, txt);
        }
    }
}

// =============================================================================
// 3. ZirvNet Network Panel (Embedded inside Settings -> Network)
// =============================================================================

pub struct NetUiApp {
    pub test_msg: [u8; 96],
    pub test_len: usize,
    pub test_sub: [u8; 96],
    pub test_sub_len: usize,
    pub test_ok: bool,
}

impl NetUiApp {
    pub const fn new() -> Self {
        Self {
            test_msg: [0; 96],
            test_len: 0,
            test_sub: [0; 96],
            test_sub_len: 0,
            test_ok: true,
        }
    }

    fn set_msg(&mut self, msg: &str, sub: &str, ok: bool) {
        let b = msg.as_bytes();
        let n = b.len().min(self.test_msg.len());
        self.test_msg[..n].copy_from_slice(&b[..n]);
        self.test_len = n;
        let sb = sub.as_bytes();
        let sn = sb.len().min(self.test_sub.len());
        self.test_sub[..sn].copy_from_slice(&sb[..sn]);
        self.test_sub_len = sn;
        self.test_ok = ok;
    }

    pub fn click_action(&mut self, btn: usize, net: &mut NetInfo) -> bool {
        match btn {
            0 => {
                // DHCPv4 Renew
                match sys::net_dhcp_renew() {
                    Ok(()) => {
                        if let Ok(n) = sys::net_info() {
                            *net = n;
                        }
                        let mut b = [0u8; 96];
                        let mut w = BufWriter::new(&mut b);
                        let _ = write!(
                            w,
                            "DHCP bound: {}.{}.{}.{} (Lease {}s, Server {}.{}.{}.{})",
                            net.ip[0], net.ip[1], net.ip[2], net.ip[3],
                            net.lease_secs,
                            net.dhcp_server[0], net.dhcp_server[1], net.dhcp_server[2], net.dhcp_server[3]
                        );
                        self.set_msg(
                            "ZirvNet DHCPv4 lease refreshed!",
                            core::str::from_utf8(w.as_bytes()).unwrap_or(""),
                            true,
                        );
                    }
                    Err(_) => {
                        self.set_msg(
                            "DHCPv4 renewal failed.",
                            "Verify virtual or physical Ethernet link is attached.",
                            false,
                        );
                    }
                }
                true
            }
            1 => {
                // Ping Gateway + ARP status
                let target = if net.gateway != [0; 4] {
                    net.gateway
                } else {
                    [10, 0, 2, 2]
                };
                match sys::net_ping_ex(target, 1500, 64) {
                    Ok(r) if r.ok != 0 => {
                        let mut l1 = [0u8; 96];
                        let mut w1 = BufWriter::new(&mut l1);
                        let _ = write!(
                            w1,
                            "ICMP Reply from {}.{}.{}.{}  |  RTT {}.{:02} ms  |  TTL {}",
                            r.reply_ip[0], r.reply_ip[1], r.reply_ip[2], r.reply_ip[3],
                            r.rtt_us / 1000, (r.rtt_us % 1000) / 10, r.ttl
                        );
                        let mut l2 = [0u8; 96];
                        let mut w2 = BufWriter::new(&mut l2);
                        if let Ok(mac) = sys::net_arp_resolve(target) {
                            let _ = write!(
                                w2,
                                "Gateway ARP MAC: {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                                mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
                            );
                        }
                        self.set_msg(
                            core::str::from_utf8(w1.as_bytes()).unwrap_or("Gateway reachable"),
                            core::str::from_utf8(w2.as_bytes()).unwrap_or(""),
                            true,
                        );
                    }
                    _ => {
                        self.set_msg(
                            "Gateway ICMP probe timed out.",
                            "Check router or click DHCP Renew.",
                            false,
                        );
                    }
                }
                if let Ok(n) = sys::net_info() {
                    *net = n;
                }
                true
            }
            2 => {
                // Real Internet Ping to 1.1.1.1 (Cloudflare) with TCP/80 verification fallback
                let target = [1, 1, 1, 1];
                match sys::net_ping_ex(target, 1800, 64) {
                    Ok(r) if r.ok != 0 => {
                        let mut l1 = [0u8; 96];
                        let mut w1 = BufWriter::new(&mut l1);
                        let _ = write!(
                            w1,
                            "Internet OK! 1.1.1.1 replied in {}.{:02} ms (TTL {})",
                            r.rtt_us / 1000, (r.rtt_us % 1000) / 10, r.ttl
                        );
                        self.set_msg(
                            core::str::from_utf8(w1.as_bytes()).unwrap_or("1.1.1.1 reachable"),
                            "Direct RFC 792 ICMP Echo verified over ZirvNet.",
                            true,
                        );
                    }
                    _ => {
                        // Some NAT firewalls filter ICMP; test live TCP 80 handshake to 1.1.1.1
                        match sys::net_tcp_probe(target, 80, 1800) {
                            Ok(tr) if tr.connected != 0 => {
                                let mut l1 = [0u8; 96];
                                let mut w1 = BufWriter::new(&mut l1);
                                let _ = write!(
                                    w1,
                                    "Internet OK! 1.1.1.1:80 TCP SYN-ACK in {}.{:02} ms",
                                    tr.rtt_us / 1000, (tr.rtt_us % 1000) / 10
                                );
                                self.set_msg(
                                    core::str::from_utf8(w1.as_bytes()).unwrap_or("TCP OK"),
                                    "ICMP filtered by NAT; RFC 793 TCP verified online.",
                                    true,
                                );
                            }
                            _ => {
                                self.set_msg(
                                    "1.1.1.1 unreachable (offline or sandboxed network).",
                                    "Local gateway & loopback remain active.",
                                    false,
                                );
                            }
                        }
                    }
                }
                if let Ok(n) = sys::net_info() {
                    *net = n;
                }
                true
            }
            3 => {
                // Full RFC 1035 DNS Resolution + Real TCP Handshake check (example.com)
                match sys::net_dns_resolve_ex("example.com") {
                    Ok(res) if res.ip_count > 0 => {
                        let ip = res.ips[0];
                        let mut l1 = [0u8; 96];
                        let mut w1 = BufWriter::new(&mut l1);
                        let _ = write!(
                            w1,
                            "DNS example.com -> {}.{}.{}.{} ({}, {}.{:02} ms, TTL {}s)",
                            ip[0], ip[1], ip[2], ip[3],
                            if res.from_cache != 0 { "cache" } else { "live" },
                            res.rtt_us / 1000, (res.rtt_us % 1000) / 10,
                            res.ttl_secs
                        );
                        let mut l2 = [0u8; 96];
                        let mut w2 = BufWriter::new(&mut l2);
                        match sys::net_tcp_probe(ip, 80, 1800) {
                            Ok(tr) if tr.connected != 0 => {
                                let _ = write!(
                                    w2,
                                    "TCP :80 SYN-ACK verified in {}.{:02} ms (via DNS {}.{}.{}.{})",
                                    tr.rtt_us / 1000, (tr.rtt_us % 1000) / 10,
                                    res.server_ip[0], res.server_ip[1], res.server_ip[2], res.server_ip[3]
                                );
                            }
                            _ => {
                                let _ = write!(
                                    w2,
                                    "Resolved via {}.{}.{}.{} ({} A record(s))",
                                    res.server_ip[0], res.server_ip[1], res.server_ip[2], res.server_ip[3],
                                    res.ip_count
                                );
                            }
                        }
                        self.set_msg(
                            core::str::from_utf8(w1.as_bytes()).unwrap_or("DNS OK"),
                            core::str::from_utf8(w2.as_bytes()).unwrap_or(""),
                            true,
                        );
                    }
                    _ => {
                        self.set_msg(
                            "DNS lookup failed (no upstream internet DNS).",
                            "Try 'ping 10.0.2.2' or 'arp' in Terminal.",
                            false,
                        );
                    }
                }
                if let Ok(n) = sys::net_info() {
                    *net = n;
                }
                true
            }
            _ => false,
        }
    }

    pub fn render(
        &self,
        comp: &mut FluxCompositor,
        net: &NetInfo,
        x: i32,
        y: i32,
        w: i32,
        hovered_btn: Option<usize>,
    ) {
        let pal = comp.palette();
        let connected = net.present != 0 && net.link_up != 0 && net.ip != [0; 4];
        let cable_only = net.present != 0 && net.link_up != 0 && !connected;

        let banner_border = if connected {
            0x10B981
        } else if cable_only {
            0xF59E0B
        } else {
            pal.card_border
        };
        comp.draw_glass_card(x, y, w, 66, pal.card_bg, banner_border);
        comp.draw_icon_28(
            IconId::Network,
            x + 14,
            y + 18,
            if connected { 0x10B981 } else { pal.text_muted },
        );

        let status_title = if connected {
            "ZirvNet Online  -  Connected"
        } else if cable_only {
            "ZirvNet  -  Link Up (Waiting for DHCP)"
        } else if net.present != 0 {
            "ZirvNet  -  Link Down"
        } else {
            "No Network Adapter Found"
        };
        comp.draw_ui(x + 52, y + 12, status_title, pal.text_primary);

        let mut buf = [0u8; 96];
        let mut bw = BufWriter::new(&mut buf);
        if net.present != 0 {
            let _ = write!(
                bw,
                "eth0 [{}]  |  {} Mbps  |  MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                zirv_shell::cstr_trim(&net.driver_name),
                net.speed_mbps.max(100),
                net.mac[0], net.mac[1], net.mac[2], net.mac[3], net.mac[4], net.mac[5]
            );
        } else {
            let _ = write!(bw, "Attach an E1000e, VirtIO-Net, or RTL8139 adapter");
        }
        comp.draw_ui_clipped(
            x + 52,
            y + 36,
            x + w - 10,
            core::str::from_utf8(bw.as_bytes()).unwrap_or(""),
            pal.text_muted,
        );

        // ZirvNet Interface, DHCP Lease, Routing & Protocol Details Card
        comp.draw_glass_card(x, y + 76, w, 188, pal.card_bg, pal.card_border);
        comp.draw_ui(x + 14, y + 84, "ZirvNet Stack & Interface Details", pal.accent);

        let mut draw_row = |ry: i32, label: &str, val: &str| {
            comp.draw_ui(x + 14, ry, label, pal.text_muted);
            comp.draw_ui_clipped(x + 132, ry, x + w - 10, val, pal.text_primary);
        };

        let mut b1 = [0u8; 64];
        let mut w1 = BufWriter::new(&mut b1);
        if net.ip != [0; 4] {
            let mode = if net.dhcp_ok != 0 { "DHCP" } else { "Static" };
            let _ = write!(
                w1,
                "{}.{}.{}.{}  /  {}.{}.{}.{}  ({})",
                net.ip[0], net.ip[1], net.ip[2], net.ip[3],
                net.mask[0], net.mask[1], net.mask[2], net.mask[3],
                mode
            );
        } else {
            let _ = write!(w1, "Unassigned");
        }
        draw_row(y + 110, "IPv4 / Mask:", core::str::from_utf8(w1.as_bytes()).unwrap_or("-"));

        let mut b2 = [0u8; 64];
        let mut w2 = BufWriter::new(&mut b2);
        if net.gateway != [0; 4] {
            let _ = write!(
                w2,
                "{}.{}.{}.{}   |   Lease: {}s rem",
                net.gateway[0], net.gateway[1], net.gateway[2], net.gateway[3],
                net.lease_remaining_secs
            );
        } else {
            let _ = write!(w2, "-");
        }
        draw_row(y + 134, "Gateway:", core::str::from_utf8(w2.as_bytes()).unwrap_or("-"));

        let mut b3 = [0u8; 64];
        let mut w3 = BufWriter::new(&mut b3);
        if net.dns != [0; 4] {
            let _ = write!(
                w3,
                "{}.{}.{}.{}  (alt {}.{}.{}.{})",
                net.dns[0], net.dns[1], net.dns[2], net.dns[3],
                net.dns_secondary[0], net.dns_secondary[1], net.dns_secondary[2], net.dns_secondary[3]
            );
        } else {
            let _ = write!(w3, "-");
        }
        draw_row(y + 158, "DNS Servers:", core::str::from_utf8(w3.as_bytes()).unwrap_or("-"));

        let mut b4 = [0u8; 64];
        let mut w4 = BufWriter::new(&mut b4);
        let _ = write!(
            w4,
            "ARP: {}   |   DNS Cache: {}   |   Routes: {}",
            net.arp_entries, net.dns_cache_entries, net.route_count
        );
        draw_row(y + 182, "Tables:", core::str::from_utf8(w4.as_bytes()).unwrap_or("-"));

        let mut b5 = [0u8; 64];
        let mut w5 = BufWriter::new(&mut b5);
        let _ = write!(
            w5,
            "RX {} KB ({} pkts)  |  TX {} KB ({} pkts)",
            (net.rx_bytes + 512) / 1024, net.rx_packets,
            (net.tx_bytes + 512) / 1024, net.tx_packets
        );
        draw_row(y + 206, "Traffic:", core::str::from_utf8(w5.as_bytes()).unwrap_or("-"));

        let mut b6 = [0u8; 64];
        let mut w6 = BufWriter::new(&mut b6);
        let _ = write!(
            w6,
            "ICMP {}/{}   |   UDP {} tx   |   TCP {} tx",
            net.icmp_rx, net.icmp_tx, net.udp_tx, net.tcp_tx
        );
        draw_row(y + 230, "Protocols:", core::str::from_utf8(w6.as_bytes()).unwrap_or("-"));

        // 4 Interactive ZirvNet Diagnostic Actions
        let actions = [
            ("DHCP Renew", pal.accent),
            ("Ping GW", 0x10B981),
            ("Ping 1.1.1.1", 0x0EA5E9),
            ("DNS + TCP", 0x8B5CF6),
        ];
        let gap = 8;
        let btn_w = (w - gap * 3) / 4;
        let by = y + 276;
        for (i, (label, accent)) in actions.iter().enumerate() {
            let bx = x + (i as i32) * (btn_w + gap);
            comp.draw_glass_button(bx, by, btn_w, 34, pal.btn_base, *accent, false, hovered_btn == Some(i));
            let tw = font_ui_15().measure_str(label);
            comp.draw_ui(bx + (btn_w - tw) / 2, by + 8, label, pal.text_primary);
        }

        // Live Diagnostic Output Card (2 lines)
        comp.draw_glass_card(x, y + 320, w, 56, pal.card_bg, pal.card_border);
        let msg = if self.test_len > 0 {
            core::str::from_utf8(&self.test_msg[..self.test_len]).unwrap_or("")
        } else {
            "Use buttons above or Terminal (ping, dns, arp, route, traceroute, http)."
        };
        let col = if self.test_len == 0 {
            pal.text_muted
        } else if self.test_ok {
            0x10B981
        } else {
            0xD97706
        };
        comp.draw_ui_clipped(x + 12, y + 328, x + w - 10, msg, col);
        if self.test_sub_len > 0 {
            let sub = core::str::from_utf8(&self.test_sub[..self.test_sub_len]).unwrap_or("");
            comp.draw_ui_clipped(x + 12, y + 350, x + w - 10, sub, pal.text_secondary);
        }
    }
}

// =============================================================================
// 4. Clock & Stopwatch App
// =============================================================================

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

    pub fn click_action(&mut self, btn: usize) -> bool {
        match btn {
            0 => {
                if self.running {
                    self.accum_ns = self.elapsed_ns();
                    self.running = false;
                } else {
                    self.start_ns = sys::clock_monotonic();
                    self.running = true;
                }
                true
            }
            1 => {
                self.running = false;
                self.accum_ns = 0;
                true
            }
            _ => false,
        }
    }

    pub fn render(
        &self,
        comp: &mut FluxCompositor,
        rtc: &RtcTime,
        x: i32,
        y: i32,
        w: i32,
        hovered_btn: Option<usize>,
    ) {
        let pal = comp.palette();
        comp.draw_glass_card(x, y, w, 120, pal.card_bg, pal.accent);
        comp.draw_ui(x + 16, y + 12, "Current Time", pal.accent);

        let mut tbuf = [0u8; 24];
        let mut tw = BufWriter::new(&mut tbuf);
        let _ = write!(tw, "{:02}:{:02}:{:02}", rtc.hour, rtc.minute, rtc.second);
        let ts = core::str::from_utf8(tw.as_bytes()).unwrap_or("00:00:00");
        let f28 = font_ui_28();
        let w28 = f28.measure_str(ts);
        comp.draw_heading(x + (w - w28) / 2, y + 40, ts, pal.text_primary);

        let mut dbuf = [0u8; 32];
        let mut dw = BufWriter::new(&mut dbuf);
        let _ = write!(dw, "{:04}-{:02}-{:02}", rtc.year, rtc.month, rtc.day);
        let ds = core::str::from_utf8(dw.as_bytes()).unwrap_or("");
        let w15 = font_ui_15().measure_str(ds);
        comp.draw_ui(x + (w - w15) / 2, y + 86, ds, pal.text_muted);

        comp.draw_glass_card(x, y + 136, w, 152, pal.card_bg, pal.card_border);
        comp.draw_ui(x + 16, y + 148, "Stopwatch", pal.accent);

        let ms_tot = self.elapsed_ns() / 1_000_000;
        let mins = (ms_tot / 60_000) % 100;
        let secs = (ms_tot / 1_000) % 60;
        let tenths = (ms_tot / 100) % 10;

        let mut sbuf = [0u8; 24];
        let mut sw = BufWriter::new(&mut sbuf);
        let _ = write!(sw, "{:02}:{:02}.{}", mins, secs, tenths);
        let ss = core::str::from_utf8(sw.as_bytes()).unwrap_or("00:00.0");
        let sw28 = f28.measure_str(ss);
        comp.draw_heading(x + (w - sw28) / 2, y + 178, ss, pal.text_primary);

        let bw = (w - 44) / 2;
        let by = y + 236;
        let lbl0 = if self.running { "Pause" } else { "Start" };
        comp.draw_glass_button(
            x + 16,
            by,
            bw,
            34,
            pal.btn_base,
            if self.running { 0xF59E0B } else { 0x10B981 },
            self.running,
            hovered_btn == Some(0),
        );
        let l0w = font_ui_15().measure_str(lbl0);
        comp.draw_ui(
            x + 16 + (bw - l0w) / 2,
            by + 8,
            lbl0,
            if self.running { 0xFFFFFF } else { pal.text_primary },
        );

        comp.draw_glass_button(
            x + 28 + bw,
            by,
            bw,
            34,
            pal.btn_base,
            pal.btn_border,
            false,
            hovered_btn == Some(1),
        );
        let l1w = font_ui_15().measure_str("Reset");
        comp.draw_ui(x + 28 + bw + (bw - l1w) / 2, by + 8, "Reset", pal.text_primary);
    }
}
