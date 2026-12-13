//! Crystal Glass **Login & Lock Screen** for ZirvOS (`#![no_std]`, zero heap allocations).
//!
//! Full-screen blurred scenic backdrop with centered translucent glass sign-in card:
//! - Lists all registered Ring-0 users (`sys::user_list`) with role badges (Admin / User / Guest)
//! - Masked password entry with keyboard & mouse support + Caps Lock indicator
//! - One-click Live Guest sign-in and Restart / Shut down controls
//! - Triggered anytime via `Super+L`, Start Menu -> Lock, or Settings -> Users.

use core::fmt::Write;
use zirv_flux::{font_ui_15, font_ui_28, DirtyRect, FluxCompositor, IconId};
use zirv_shell::{cstr_trim, sys, BufWriter};
use zirvos_abi::{KeyCode, KeyEvent, PowerAction, RtcTime, UserRecord, UserRole};

const MAX_USERS_UI: usize = 8;
const MAX_PASS: usize = 32;

const CARD_W: i32 = 436;
const CARD_H: i32 = 384;

pub enum LoginEvent {
    None,
    Redraw,
    Unlocked(&'static str),
    Power(PowerAction),
}

pub struct LoginOverlay {
    pub locked: bool,
    users: [UserRecord; MAX_USERS_UI],
    user_count: usize,
    selected: usize,
    password: [u8; MAX_PASS],
    pass_len: usize,
    caps_lock: bool,
    error_msg: &'static str,
    hover_item: Option<usize>, // 0..8 = user pills, 100 = Sign In, 101 = Guest, 102 = Reboot, 103 = Shutdown
}

impl LoginOverlay {
    pub const fn new() -> Self {
        Self {
            locked: false,
            users: [UserRecord {
                uid: 0,
                role: UserRole::Standard as u8,
                has_password: 0,
                _pad: [0; 2],
                avatar_color: 0x2563EB,
                username: [0; 24],
                display_name: [0; 32],
                home_path: [0; 40],
            }; MAX_USERS_UI],
            user_count: 0,
            selected: 0,
            password: [0; MAX_PASS],
            pass_len: 0,
            caps_lock: false,
            error_msg: "",
            hover_item: None,
        }
    }

    pub fn lock(&mut self) {
        self.locked = true;
        self.pass_len = 0;
        self.error_msg = "";
        self.refresh_users();
        let _ = sys::user_lock_or_logout(false);
    }

    pub fn refresh_users(&mut self) {
        self.user_count = sys::user_list(&mut self.users).unwrap_or(0);
        if self.selected >= self.user_count {
            self.selected = 0;
        }
        if let Ok(sess) = sys::user_session() {
            for i in 0..self.user_count {
                if self.users[i].uid == sess.uid {
                    self.selected = i;
                    break;
                }
            }
        }
    }

    fn selected_username(&self) -> &str {
        if self.selected < self.user_count {
            cstr_trim(&self.users[self.selected].username)
        } else {
            "zirv"
        }
    }

    fn selected_role(&self) -> u8 {
        if self.selected < self.user_count {
            self.users[self.selected].role
        } else {
            UserRole::Admin as u8
        }
    }

    fn attempt_login(&mut self) -> LoginEvent {
        let mut uname_copy = [0u8; 24];
        let ulen = {
            let u = self.selected_username().as_bytes();
            let n = u.len().min(24);
            uname_copy[..n].copy_from_slice(&u[..n]);
            n
        };
        let uname = core::str::from_utf8(&uname_copy[..ulen]).unwrap_or("zirv");
        let pass = core::str::from_utf8(&self.password[..self.pass_len]).unwrap_or("");
        match sys::user_login(uname, pass) {
            Ok(_) => {
                self.locked = false;
                self.pass_len = 0;
                self.error_msg = "";
                LoginEvent::Unlocked("Signed in to ZirvOS")
            }
            Err(_) => {
                self.pass_len = 0;
                self.error_msg = "Incorrect password. Default: 'zirv' (admin) or 'user'.";
                LoginEvent::Redraw
            }
        }
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> LoginEvent {
        if !self.locked {
            return LoginEvent::None;
        }
        if ev.code == KeyCode::Char && ev.ascii.is_ascii_alphabetic() {
            let shift = (ev.modifiers & KeyEvent::MOD_SHIFT) != 0;
            self.caps_lock = ev.ascii.is_ascii_uppercase() != shift;
        }
        match ev.code {
            KeyCode::Enter => self.attempt_login(),
            KeyCode::Backspace => {
                if self.pass_len > 0 {
                    self.pass_len -= 1;
                    self.error_msg = "";
                    LoginEvent::Redraw
                } else {
                    LoginEvent::None
                }
            }
            KeyCode::Tab | KeyCode::Right | KeyCode::Down => {
                if self.user_count > 1 {
                    self.selected = (self.selected + 1) % self.user_count;
                    self.pass_len = 0;
                    self.error_msg = "";
                    LoginEvent::Redraw
                } else {
                    LoginEvent::None
                }
            }
            KeyCode::Left | KeyCode::Up => {
                if self.user_count > 1 {
                    self.selected = (self.selected + self.user_count - 1) % self.user_count;
                    self.pass_len = 0;
                    self.error_msg = "";
                    LoginEvent::Redraw
                } else {
                    LoginEvent::None
                }
            }
            KeyCode::Escape => {
                self.pass_len = 0;
                self.error_msg = "";
                LoginEvent::Redraw
            }
            KeyCode::Char => {
                if self.pass_len < MAX_PASS && (0x20..=0x7E).contains(&ev.ascii) {
                    self.password[self.pass_len] = ev.ascii;
                    self.pass_len += 1;
                    self.error_msg = "";
                    LoginEvent::Redraw
                } else {
                    LoginEvent::None
                }
            }
            _ => LoginEvent::None,
        }
    }

    fn card_rect(sw: i32, sh: i32) -> DirtyRect {
        let cx = ((sw - CARD_W) / 2).max(16);
        let cy = ((sh - CARD_H) / 2 + 18).max(88);
        DirtyRect::new(cx, cy, CARD_W, CARD_H)
    }

    fn hit_test(&self, px: i32, py: i32, sw: i32, sh: i32) -> Option<usize> {
        let cr = Self::card_rect(sw, sh);
        // User pills (up to 4 visible horizontally)
        let vis = self.user_count.min(4);
        if vis > 0 {
            let gap = 8;
            let pw = (CARD_W - 40 - gap * (vis as i32 - 1)) / vis as i32;
            let py0 = cr.y0 + 114;
            for i in 0..vis {
                let bx = cr.x0 + 20 + (i as i32) * (pw + gap);
                if px >= bx && px < bx + pw && py >= py0 && py < py0 + 54 {
                    return Some(i);
                }
            }
        }
        // Sign In button
        let btn_y = cr.y0 + 258;
        if px >= cr.x0 + 20 && px < cr.x0 + 220 && py >= btn_y && py < btn_y + 38 {
            return Some(100);
        }
        // Guest button
        if px >= cr.x0 + 230 && px < cr.x1 - 20 && py >= btn_y && py < btn_y + 38 {
            return Some(101);
        }
        // Power buttons (bottom right of screen)
        let by = sh - 54;
        if px >= sw - 266 && px < sw - 144 && py >= by && py < by + 36 {
            return Some(102);
        }
        if px >= sw - 134 && px < sw - 16 && py >= by && py < by + 36 {
            return Some(103);
        }
        None
    }

    pub fn handle_mouse(&mut self, px: i32, py: i32, left_down: bool, sw: i32, sh: i32) -> LoginEvent {
        if !self.locked {
            return LoginEvent::None;
        }
        let hit = self.hit_test(px, py, sw, sh);
        let hover_changed = hit != self.hover_item;
        self.hover_item = hit;
        if left_down {
            match hit {
                Some(i) if i < self.user_count => {
                    self.selected = i;
                    self.pass_len = 0;
                    self.error_msg = "";
                    return LoginEvent::Redraw;
                }
                Some(100) => return self.attempt_login(),
                Some(101) => {
                    if sys::user_login("guest", "").is_ok() {
                        self.locked = false;
                        self.pass_len = 0;
                        self.error_msg = "";
                        return LoginEvent::Unlocked("Signed in as Live Guest");
                    }
                    self.error_msg = "Guest account is disabled.";
                    return LoginEvent::Redraw;
                }
                Some(102) => return LoginEvent::Power(PowerAction::Reboot),
                Some(103) => return LoginEvent::Power(PowerAction::Shutdown),
                _ => {}
            }
        }
        if hover_changed {
            LoginEvent::Redraw
        } else {
            LoginEvent::None
        }
    }

    pub fn render(&self, comp: &mut FluxCompositor, rtc: &RtcTime) {
        let sw = comp.width;
        let sh = comp.height;
        let pal = comp.palette();

        // Full-screen frosted Crystal Glass veil over live scenic wallpaper
        comp.draw_glass_panel_rounded(0, 0, sw, sh, 0, 0x091124, 0, false, 0x000000, 255);
        comp.fill_rect_alpha(0, 0, sw, sh, 0x050A14, if pal.is_light { 72 } else { 138 });

        // Top large clock + date display
        let mut tbuf = [0u8; 24];
        let mut tw = BufWriter::new(&mut tbuf);
        let _ = write!(tw, "{:02}:{:02}:{:02}", rtc.hour, rtc.minute, rtc.second);
        let ts = core::str::from_utf8(tw.as_bytes()).unwrap_or("00:00:00");
        let t_px = font_ui_28().measure_str(ts);
        comp.draw_heading((sw - t_px) / 2, 26, ts, 0xF8FAFC);

        let mut dbuf = [0u8; 40];
        let mut dw = BufWriter::new(&mut dbuf);
        let _ = write!(
            dw,
            "ZirvOS {}  |  {:04}-{:02}-{:02}",
            zirvos_abi::ZIRVOS_VERSION_FULL,
            rtc.year,
            rtc.month,
            rtc.day
        );
        let ds = core::str::from_utf8(dw.as_bytes()).unwrap_or("ZirvOS");
        let d_px = font_ui_15().measure_str(ds);
        comp.draw_ui((sw - d_px) / 2, 62, ds, 0xCBD5E1);

        // Centered Sign-In Card (adapts cleanly between Modern Metro and Crystal Glass)
        let cr = Self::card_rect(sw, sh);
        if comp.is_metro() {
            comp.fill_rect_alpha(cr.x0 - 4, cr.y0 + 4, CARD_W + 8, CARD_H + 6, 0x000000, 92);
            comp.fill_rect_alpha(cr.x0, cr.y0, CARD_W, CARD_H, pal.menu_tint, 255);
            comp.fill_rect_alpha(cr.x0, cr.y0, CARD_W, 3, pal.accent, 255);
            comp.stroke_rect_alpha(cr.x0, cr.y0, CARD_W, CARD_H, pal.card_border, 255);
        } else {
            comp.fill_rounded_rect_r(cr.x0 - 8, cr.y0 + 8, CARD_W + 16, CARD_H + 14, 18, 0x000000, 96);
            comp.draw_glass_panel_opacity(cr.x0, cr.y0, CARD_W, CARD_H, pal.menu_tint, 0, true, 0x94A3B8, 255);
            comp.fill_rounded_rect_r(
                cr.x0 + 2,
                cr.y0 + 2,
                CARD_W - 4,
                CARD_H - 4,
                10,
                if pal.is_light { 0xF8FAFC } else { 0x0F172A },
                if pal.is_light { 196 } else { 205 },
            );
        }

        // Centered Tri-Facet Crystal Core emblem + title + orange BETA badge
        comp.draw_zirvos_mark(cr.x0 + CARD_W / 2 - 22, cr.y0 + 20, 44, pal.accent, false);
        let mut wbuf = [0u8; 40];
        let mut wwr = BufWriter::new(&mut wbuf);
        let _ = write!(wwr, "Sign in to ZirvOS {}", zirvos_abi::ZIRVOS_VERSION_SHORT);
        let welcome = core::str::from_utf8(wwr.as_bytes()).unwrap_or("Sign in to ZirvOS");
        let ww = font_ui_15().measure_str(welcome);
        let badge_w = font_ui_15().measure_str("BETA") + 12;
        let total_w = ww + 7 + badge_w;
        let wx = cr.x0 + (CARD_W - total_w) / 2;
        comp.draw_ui(wx, cr.y0 + 76, welcome, pal.text_primary);
        comp.draw_beta_badge(wx + ww + 7, cr.y0 + 74);

        let sub = "Choose an account and enter your password";
        let sw_t = font_ui_15().measure_str(sub);
        comp.draw_ui(cr.x0 + (CARD_W - sw_t) / 2, cr.y0 + 95, sub, pal.text_muted);

        // User Account Selector Pills
        let vis = self.user_count.min(4);
        if vis > 0 {
            let gap = 8;
            let pw = (CARD_W - 40 - gap * (vis as i32 - 1)) / vis as i32;
            let py0 = cr.y0 + 118;
            for i in 0..vis {
                let bx = cr.x0 + 20 + (i as i32) * (pw + gap);
                let active = i == self.selected;
                let hov = self.hover_item == Some(i);
                comp.draw_glass_button(bx, py0, pw, 52, pal.btn_base, pal.accent, active, hov);
                let uname = cstr_trim(&self.users[i].username);
                let role_lbl = match self.users[i].role {
                    2 => "Admin",
                    0 => "Guest",
                    _ => "User",
                };
                let uw = font_ui_15().measure_str(uname).min(pw - 8);
                comp.draw_ui_clipped(
                    bx + (pw - uw) / 2,
                    py0 + 8,
                    bx + pw - 4,
                    uname,
                    if active { 0xFFFFFF } else { pal.text_primary },
                );
                let rw = font_ui_15().measure_str(role_lbl).min(pw - 8);
                comp.draw_ui_clipped(
                    bx + (pw - rw) / 2,
                    py0 + 28,
                    bx + pw - 4,
                    role_lbl,
                    if active { 0xE2E8F0 } else { pal.text_muted },
                );
            }
        }

        // Password field
        let fx = cr.x0 + 20;
        let fy = cr.y0 + 190;
        let fw = CARD_W - 40;
        let mut lbl_b = [0u8; 48];
        let mut lw = BufWriter::new(&mut lbl_b);
        let is_guest = self.selected_role() == UserRole::Guest as u8;
        if is_guest {
            let _ = write!(lw, "No password required for {}", self.selected_username());
        } else {
            let _ = write!(lw, "Password for {}", self.selected_username());
        }
        comp.draw_ui(fx, fy - 2, core::str::from_utf8(lw.as_bytes()).unwrap_or("Password"), pal.text_secondary);

        comp.draw_input_box(fx, fy + 18, fw, 36, pal.accent, true, false);
        if self.pass_len == 0 {
            comp.draw_ui(
                fx + 12,
                fy + 27,
                if is_guest { "Press Enter to sign in" } else { "Type password and press Enter..." },
                pal.text_muted,
            );
        } else {
            let stars = [b'*'; MAX_PASS];
            let show = core::str::from_utf8(&stars[..self.pass_len]).unwrap_or("");
            comp.draw_ui(fx + 12, fy + 28, show, pal.text_primary);
        }

        // Sign In + Guest Buttons
        let btn_y = cr.y0 + 258;
        comp.draw_glass_button(cr.x0 + 20, btn_y, 200, 38, pal.btn_base, pal.accent, true, self.hover_item == Some(100));
        let sl = "Sign In";
        let slw = font_ui_15().measure_str(sl);
        comp.draw_ui(cr.x0 + 20 + (200 - slw) / 2, btn_y + 10, sl, 0xFFFFFF);

        comp.draw_glass_button(cr.x0 + 230, btn_y, CARD_W - 250, 38, pal.btn_base, pal.accent, false, self.hover_item == Some(101));
        let gl = "Live Guest";
        let glw = font_ui_15().measure_str(gl);
        comp.draw_ui(cr.x0 + 230 + (CARD_W - 250 - glw) / 2, btn_y + 10, gl, pal.text_primary);

        // Error or Caps Lock hint
        if !self.error_msg.is_empty() {
            comp.draw_ui_clipped(cr.x0 + 20, cr.y0 + 312, cr.x1 - 20, self.error_msg, pal.danger);
        } else if self.caps_lock {
            comp.draw_ui(cr.x0 + 20, cr.y0 + 312, "Caps Lock is ON", pal.caution);
        } else {
            comp.draw_ui_clipped(
                cr.x0 + 20,
                cr.y0 + 312,
                cr.x1 - 20,
                "Tab: switch account  |  Default: zirv / zirv",
                pal.text_muted,
            );
        }

        // Security badge footer inside card
        comp.fill_rect_alpha(cr.x0 + 18, cr.y1 - 40, CARD_W - 36, 1, pal.divider, 160);
        comp.draw_ui(
            cr.x0 + 20,
            cr.y1 - 28,
            "PBKDF2-HMAC-SHA256  |  Scoped 'admin' Elevation",
            pal.text_muted,
        );

        // Bottom-right Power Controls
        let by = sh - 54;
        comp.draw_clear_glass_button(sw - 266, by, 122, 36, pal.btn_base, pal.accent, false, self.hover_item == Some(102));
        comp.draw_icon_18(IconId::Reboot, sw - 254, by + 9, 0xF8FAFC);
        comp.draw_ui(sw - 228, by + 9, "Restart", 0xF8FAFC);

        comp.draw_clear_glass_button(sw - 134, by, 118, 36, pal.btn_base, 0xDC2626, self.hover_item == Some(103), self.hover_item == Some(103));
        comp.draw_icon_18(IconId::Power, sw - 122, by + 9, 0xF8FAFC);
        comp.draw_ui(sw - 96, by + 9, "Shut down", 0xF8FAFC);
    }
}
