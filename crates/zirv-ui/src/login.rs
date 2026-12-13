//! Flagship Anti-Aliased **Lock Screen & Login Screen** for ZirvOS (`#![no_std]`, zero heap).
//!
//! Full-screen live scenic wallpaper backdrop with cinematic atmospheric scrim, top frosted
//! Acrylic status strip (ZirvOS v1.5 BETA branding + live Wi-Fi/Network + ACPI Battery/AC
//! indicator with pulsing red low-battery warning light), giant bilinear-AA hero clock & calendar
//! date, centered smooth-rounded Acrylic/Crystal Glass sign-in card with 68px AA circular user
//! avatar medallion, account switcher pills, anti-aliased circular password dots + Show/Hide
//! toggle, Caps Lock warning chip, and bottom-right circular Sleep/Restart/Shut down dock.

use core::fmt::Write;
use zirv_flux::{blend_rgb_fast, font_ui_15, font_ui_28, DirtyRect, FluxCompositor, IconId};
use zirv_shell::{cstr_trim, sys, BufWriter};
use zirvos_abi::{KeyCode, KeyEvent, NetInfo, PowerAction, PowerInfo, RtcTime, UserRecord, UserRole, WifiInfo};

const MAX_USERS_UI: usize = 8;
const MAX_PASS: usize = 32;

const CARD_W: i32 = 468;
const CARD_H: i32 = 416;

pub enum LoginEvent {
    None,
    Redraw,
    Unlocked(&'static str),
    BlankScreen,
    Power(PowerAction),
}

pub struct LoginOverlay {
    pub locked: bool,
    users: [UserRecord; MAX_USERS_UI],
    user_count: usize,
    selected: usize,
    password: [u8; MAX_PASS],
    pass_len: usize,
    show_password: bool,
    caps_lock: bool,
    error_msg: &'static str,
    // 0..8 = user switcher pills, 90 = Show/Hide password, 100 = Sign In, 101 = Live Guest,
    // 102 = Screen Blank/Sleep, 103 = Restart, 104 = Shut down
    hover_item: Option<usize>,
}

/// Exact Gregorian weekday (0 = Sunday .. 6 = Saturday) using Sakamoto's algorithm.
fn day_of_week(year: u16, month: u8, day: u8) -> usize {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let m = (month as i32).clamp(1, 12);
    let y = year as i32 - if m < 3 { 1 } else { 0 };
    let d = (day as i32).clamp(1, 31);
    ((y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d).rem_euclid(7)) as usize
}

fn weekday_name(dow: usize) -> &'static str {
    match dow % 7 {
        0 => "Sunday",
        1 => "Monday",
        2 => "Tuesday",
        3 => "Wednesday",
        4 => "Thursday",
        5 => "Friday",
        _ => "Saturday",
    }
}

fn month_name(month: u8) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        _ => "December",
    }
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
            show_password: false,
            caps_lock: false,
            error_msg: "",
            hover_item: None,
        }
    }

    pub fn lock(&mut self) {
        self.locked = true;
        self.pass_len = 0;
        self.show_password = false;
        self.error_msg = "";
        self.hover_item = None;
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

    fn selected_display_name(&self) -> &str {
        if self.selected < self.user_count {
            let dn = cstr_trim(&self.users[self.selected].display_name);
            if !dn.is_empty() {
                return dn;
            }
            cstr_trim(&self.users[self.selected].username)
        } else {
            "Zirv Administrator"
        }
    }

    fn selected_avatar_color(&self, fallback: u32) -> u32 {
        if self.selected < self.user_count && self.users[self.selected].avatar_color != 0 {
            self.users[self.selected].avatar_color
        } else {
            fallback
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
                self.show_password = false;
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
        let cy = ((sh - CARD_H) / 2 + 48).clamp(138, (sh - CARD_H - 72).max(116));
        DirtyRect::new(cx, cy, CARD_W, CARD_H)
    }

    fn hit_test(&self, px: i32, py: i32, sw: i32, sh: i32) -> Option<usize> {
        let cr = Self::card_rect(sw, sh);

        // User switcher pills
        let vis = self.user_count.min(4);
        if vis > 0 {
            let gap = 8;
            let pw = (CARD_W - 48 - gap * (vis as i32 - 1)) / vis as i32;
            let py0 = cr.y0 + 160;
            for i in 0..vis {
                let bx = cr.x0 + 24 + (i as i32) * (pw + gap);
                if px >= bx && px < bx + pw && py >= py0 && py < py0 + 40 {
                    return Some(i);
                }
            }
        }

        // Show / Hide password toggle inside password field
        let fx = cr.x0 + 24;
        let fy = cr.y0 + 228;
        let fw = CARD_W - 48;
        if px >= fx + fw - 66 && px < fx + fw - 6 && py >= fy + 6 && py < fy + 36 {
            return Some(90);
        }

        // Sign In + Live Guest buttons
        let btn_y = cr.y0 + 290;
        let half_w = (CARD_W - 58) / 2;
        if px >= cr.x0 + 24 && px < cr.x0 + 24 + half_w && py >= btn_y && py < btn_y + 40 {
            return Some(100);
        }
        if px >= cr.x0 + 34 + half_w && px < cr.x1 - 24 && py >= btn_y && py < btn_y + 40 {
            return Some(101);
        }

        // Bottom-right circular power & sleep action dock (3 x 42px AA circles)
        let dock_y = sh - 66;
        let x_blank = sw - 186;
        let x_reboot = sw - 128;
        let x_power = sw - 70;
        if py >= dock_y && py < dock_y + 44 {
            if px >= x_blank && px < x_blank + 44 {
                return Some(102);
            }
            if px >= x_reboot && px < x_reboot + 44 {
                return Some(103);
            }
            if px >= x_power && px < x_power + 44 {
                return Some(104);
            }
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
                Some(90) => {
                    self.show_password = !self.show_password;
                    return LoginEvent::Redraw;
                }
                Some(100) => return self.attempt_login(),
                Some(101) => {
                    if sys::user_login("guest", "").is_ok() {
                        self.locked = false;
                        self.pass_len = 0;
                        self.show_password = false;
                        self.error_msg = "";
                        return LoginEvent::Unlocked("Signed in as Live Guest");
                    }
                    self.error_msg = "Guest account is disabled.";
                    return LoginEvent::Redraw;
                }
                Some(102) => return LoginEvent::BlankScreen,
                Some(103) => return LoginEvent::Power(PowerAction::Reboot),
                Some(104) => return LoginEvent::Power(PowerAction::Shutdown),
                _ => {}
            }
        }
        if hover_changed {
            LoginEvent::Redraw
        } else {
            LoginEvent::None
        }
    }

    /// Draw a silky per-scanline vertical atmospheric vignette + subtle frosted veil so the scenic
    /// Pine Forest wallpaper stays vibrant while guaranteeing photographic contrast for hero text.
    fn draw_backdrop_scrim(comp: &mut FluxCompositor, sw: i32, sh: i32, is_light: bool) {
        let base_a = if is_light { 44u32 } else { 104u32 };
        comp.fill_rect_alpha(0, 0, sw, sh, 0x050B16, base_a);
        // Per-scanline smooth cubic-eased top vignette (zero banding!) for crisp white hero clock
        let top_h = 220.min(sh / 3).max(1);
        for y in 0..top_h {
            let t = (((top_h - y) as u32) * 255) / (top_h as u32);
            let a = (((t * t) >> 8) * 148) >> 8;
            if a > 0 {
                comp.fill_rect_alpha(0, y, sw, 1, 0x030712, a);
            }
        }
        // Per-scanline smooth bottom grounding vignette for circular action dock
        let bot_h = 136.min(sh / 5).max(1);
        for i in 0..bot_h {
            let t = (((i + 1) as u32) * 255) / (bot_h as u32);
            let a = (((t * t) >> 8) * 116) >> 8;
            if a > 0 {
                comp.fill_rect_alpha(0, sh - bot_h + i, sw, 1, 0x030712, a);
            }
        }
    }

    pub fn render(
        &self,
        comp: &mut FluxCompositor,
        rtc: &RtcTime,
        power: &PowerInfo,
        wifi: &WifiInfo,
        net: &NetInfo,
    ) {
        let sw = comp.width;
        let sh = comp.height;
        let pal = comp.palette();

        // 1. Live scenic wallpaper + atmospheric scrim
        Self::draw_backdrop_scrim(comp, sw, sh, pal.is_light);

        // 2. Top-Left Frosted Brand Pill (ZirvOS v1.5 + orange BETA badge)
        let brand_w = 196;
        comp.fill_rounded_rect_r(20, 18, brand_w, 36, 12, 0x0B1324, 152);
        comp.stroke_rounded_rect_r(20, 18, brand_w, 36, 12, 0xFFFFFF, 54);
        comp.draw_zirvos_mark(28, 24, 24, pal.accent, false);
        let mut bbuf = [0u8; 24];
        let mut bwr = BufWriter::new(&mut bbuf);
        let _ = write!(bwr, "ZirvOS {}", zirvos_abi::ZIRVOS_VERSION_SHORT);
        let btxt = core::str::from_utf8(bwr.as_bytes()).unwrap_or("ZirvOS");
        let btw = font_ui_15().measure_str(btxt);
        comp.draw_ui_fixed(59, 28, 200, btxt, 0xF8FAFC);
        comp.draw_beta_badge(59 + btw + 8, 26);

        // 3. Top-Right Frosted Hardware Status Strip (Network/Wi-Fi + ACPI Battery/AC)
        let is_laptop = power.form_factor == 2 || power.battery_present != 0;
        let pulse_on = (rtc.second & 1) == 0;
        let wifi_on = wifi.present != 0 && wifi.associated != 0;
        let eth_on = net.present != 0 && net.link_up != 0 && net.ip != [0; 4];
        let net_lbl = if wifi_on {
            "Wi-Fi"
        } else if eth_on {
            "Ethernet"
        } else {
            "Offline"
        };
        let mut pwr_b = [0u8; 20];
        let mut pwr_w = BufWriter::new(&mut pwr_b);
        if is_laptop {
            if power.charging != 0 {
                let _ = write!(pwr_w, "{}% Chg", power.percent);
            } else {
                let _ = write!(pwr_w, "{}%", power.percent);
            }
        } else {
            let _ = write!(pwr_w, "AC Mains");
        }
        let pwr_lbl = core::str::from_utf8(pwr_w.as_bytes()).unwrap_or("AC");
        let strip_w = 228;
        let sx0 = sw - strip_w - 20;
        comp.fill_rounded_rect_r(sx0, 18, strip_w, 36, 12, 0x0B1324, 152);
        comp.stroke_rounded_rect_r(sx0, 18, strip_w, 36, 12, 0xFFFFFF, 54);
        // Network dot + label
        let net_dot = if wifi_on || eth_on { 0x34D399 } else { 0x94A3B8 };
        comp.fill_circle_aa(sx0 + 18, 36, 4, net_dot, 255);
        comp.draw_ui_fixed(sx0 + 28, 28, sx0 + 108, net_lbl, 0xF1F5F9);
        // Vertical hairline divider
        comp.fill_rect_alpha(sx0 + 112, 26, 1, 20, 0xFFFFFF, 48);
        // ACPI Battery / AC glyph + percentage + red warning light if <= 15%
        let bat_col = if power.critical_low != 0 {
            if pulse_on { 0xFF3B30 } else { 0xB91C1C }
        } else if power.charging != 0 {
            0x34D399
        } else {
            0xF8FAFC
        };
        if is_laptop {
            comp.stroke_rounded_rect_r(sx0 + 124, 30, 20, 12, 3, bat_col, 240);
            comp.fill_rounded_rect_r(sx0 + 144, 33, 2, 6, 1, bat_col, 240);
            let fw = ((16 * power.percent.min(100) as i32 + 50) / 100).max(2);
            comp.fill_rounded_rect_r(sx0 + 126, 32, fw.min(16), 8, 2, bat_col, 245);
            if power.critical_low != 0 && pulse_on {
                comp.fill_circle_aa(sx0 + 142, 28, 5, 0xEF4444, 115);
                comp.fill_circle_aa(sx0 + 142, 28, 2, 0xFF2E2E, 255);
            }
            comp.draw_ui_fixed(sx0 + 152, 28, sx0 + strip_w - 8, pwr_lbl, bat_col);
        } else {
            comp.fill_circle_aa(sx0 + 130, 36, 4, 0x38BDF8, 240);
            comp.draw_ui_fixed(sx0 + 140, 28, sx0 + strip_w - 8, pwr_lbl, 0xF1F5F9);
        }

        // 4. Giant Smooth Anti-Aliased Hero Clock + Human-Readable Calendar Date
        let mut hm_b = [0u8; 16];
        let mut hm_w = BufWriter::new(&mut hm_b);
        let _ = write!(hm_w, "{:02}:{:02}", rtc.hour, rtc.minute);
        let hm = core::str::from_utf8(hm_w.as_bytes()).unwrap_or("00:00");
        let hm_scale = 185u16; // ~52px smooth 4-tap bilinear AA hero clock
        let hm_w_px = comp.measure_heading_scaled(hm, hm_scale);

        let mut sec_b = [0u8; 8];
        let mut sec_w = BufWriter::new(&mut sec_b);
        let _ = write!(sec_w, ":{:02}", rtc.second);
        let sec_s = core::str::from_utf8(sec_w.as_bytes()).unwrap_or(":00");
        let sec_w_px = font_ui_15().measure_str(sec_s);

        let clk_total_w = hm_w_px + 6 + sec_w_px;
        let clk_x = (sw - clk_total_w) / 2;
        let clk_y = 54;
        // Soft shadow + pure crisp white hero clock
        comp.draw_heading_scaled(clk_x + 2, clk_y + 3, hm, 0x020617, hm_scale);
        comp.draw_heading_scaled(clk_x, clk_y, hm, 0xFFFFFF, hm_scale);
        comp.draw_ui_fixed(clk_x + hm_w_px + 6, clk_y + 20, sw - 20, sec_s, 0xCBD5E1);

        let dow = day_of_week(rtc.year, rtc.month, rtc.day);
        let mut date_b = [0u8; 48];
        let mut date_w = BufWriter::new(&mut date_b);
        let _ = write!(
            date_w,
            "{}, {} {}, {:04}",
            weekday_name(dow),
            month_name(rtc.month),
            rtc.day,
            rtc.year
        );
        let date_s = core::str::from_utf8(date_w.as_bytes()).unwrap_or("");
        let date_px = font_ui_15().measure_str(date_s);
        comp.draw_ui_fixed((sw - date_px) / 2 + 1, clk_y + 52, sw - 20, date_s, 0x020617);
        comp.draw_ui_fixed((sw - date_px) / 2, clk_y + 51, sw - 20, date_s, 0xE2E8F0);

        // 5. Centered Flagship Acrylic / Crystal Glass Sign-In Card (`r = 16px`)
        let cr = Self::card_rect(sw, sh);
        if comp.is_metro() {
            // Layered soft elevation shadow
            comp.fill_rounded_rect_r(cr.x0 - 12, cr.y0 + 12, CARD_W + 24, CARD_H + 20, 22, 0x020617, 68);
            comp.fill_rounded_rect_r(cr.x0 - 5, cr.y0 + 5, CARD_W + 10, CARD_H + 10, 18, 0x020617, 102);
            comp.draw_acrylic_panel(cr.x0, cr.y0, CARD_W, CARD_H, 16, pal.menu_tint, pal.card_border, 255);
            // Delicate top accent gleam
            comp.fill_rounded_rect_r(cr.x0 + 28, cr.y0 + 1, CARD_W - 56, 3, 2, pal.accent, 235);
        } else {
            comp.fill_rounded_rect_r(cr.x0 - 12, cr.y0 + 12, CARD_W + 24, CARD_H + 20, 22, 0x020617, 74);
            comp.fill_rounded_rect_r(cr.x0 - 5, cr.y0 + 5, CARD_W + 10, CARD_H + 10, 18, 0x020617, 108);
            comp.draw_glass_panel_rounded(cr.x0, cr.y0, CARD_W, CARD_H, 16, pal.menu_tint, 0, true, 0xCBD5E1, 255);
            comp.fill_rounded_rect_r(
                cr.x0 + 2,
                cr.y0 + 2,
                CARD_W - 4,
                CARD_H - 4,
                14,
                if pal.is_light { 0xF8FAFC } else { 0x0F172A },
                if pal.is_light { 196 } else { 205 },
            );
        }

        // 6. Centered 68px AA Circular User Avatar Medallion
        let av_cx = cr.x0 + CARD_W / 2;
        let av_cy = cr.y0 + 58;
        let av_col = self.selected_avatar_color(pal.accent);
        comp.draw_radial_glow(av_cx, av_cy, 46, av_col, 62);
        comp.fill_circle_aa(av_cx, av_cy + 2, 35, 0x020617, 70);
        comp.fill_circle_aa(av_cx, av_cy, 34, 0xFFFFFF, if pal.is_light { 245 } else { 190 });
        comp.fill_circle_aa(av_cx, av_cy, 31, av_col, 255);
        // Subtle glossy upper crescent highlight inside avatar
        comp.fill_circle_aa(av_cx, av_cy - 10, 22, blend_rgb_fast(av_col, 0xFFFFFF, 72), 85);
        comp.draw_ring_aa(av_cx, av_cy, 30, 32, 0xFFFFFF, 115);

        // Centered bold user initial inside medallion
        let dname = self.selected_display_name();
        let initial_byte = dname
            .bytes()
            .find(|b| b.is_ascii_alphanumeric())
            .unwrap_or(b'Z')
            .to_ascii_uppercase();
        let init_arr = [initial_byte];
        let init_str = core::str::from_utf8(&init_arr).unwrap_or("Z");
        let iw = font_ui_28().measure_str(init_str);
        comp.draw_heading(av_cx - iw / 2, av_cy - 14, init_str, 0xFFFFFF);

        // User display name + role pill badge
        let dnw = font_ui_15().measure_str(dname);
        comp.draw_ui_fixed(av_cx - dnw / 2, cr.y0 + 102, cr.x1 - 20, dname, pal.text_primary);

        let role_str = match self.selected_role() {
            2 => "Administrator",
            0 => "Live Guest",
            _ => "Standard User",
        };
        let role_col = match self.selected_role() {
            2 => pal.accent,
            0 => 0x059669,
            _ => 0x0284C7,
        };
        let mut sub_b = [0u8; 48];
        let mut sub_w = BufWriter::new(&mut sub_b);
        let _ = write!(sub_w, "@{}  |  {}", self.selected_username(), role_str);
        let sub_s = core::str::from_utf8(sub_w.as_bytes()).unwrap_or(role_str);
        let sub_w_px = font_ui_15().measure_str(sub_s);
        let pill_w = sub_w_px + 20;
        let pill_x = av_cx - pill_w / 2;
        comp.fill_rounded_rect_r(pill_x, cr.y0 + 124, pill_w, 24, 12, role_col, if pal.is_light { 24 } else { 48 });
        comp.stroke_rounded_rect_r(pill_x, cr.y0 + 124, pill_w, 24, 12, role_col, 120);
        comp.draw_ui_fixed(pill_x + 10, cr.y0 + 128, pill_x + pill_w - 6, sub_s, role_col);

        // 7. Smooth AA Account Switcher Row (with mini circular color avatar dots)
        let vis = self.user_count.min(4);
        if vis > 0 {
            let gap = 8;
            let pw = (CARD_W - 48 - gap * (vis as i32 - 1)) / vis as i32;
            let py0 = cr.y0 + 160;
            for i in 0..vis {
                let bx = cr.x0 + 24 + (i as i32) * (pw + gap);
                let active = i == self.selected;
                let hov = self.hover_item == Some(i);
                let ucol = if self.users[i].avatar_color != 0 {
                    self.users[i].avatar_color
                } else {
                    pal.accent
                };
                if active {
                    comp.fill_rounded_rect_r(bx, py0, pw, 40, 10, pal.accent, if pal.is_light { 235 } else { 225 });
                    comp.stroke_rounded_rect_r(bx, py0, pw, 40, 10, blend_rgb_fast(pal.accent, 0xFFFFFF, 85), 220);
                } else {
                    let bg = if pal.is_light { 0xFFFFFF } else { 0x1E293B };
                    comp.fill_rounded_rect_r(bx, py0, pw, 40, 10, bg, if hov { 230 } else { 175 });
                    comp.stroke_rounded_rect_r(
                        bx,
                        py0,
                        pw,
                        40,
                        10,
                        if hov { pal.accent } else { pal.card_border },
                        if hov { 225 } else { 155 },
                    );
                }
                // Mini circular AA avatar dot inside switcher chip
                comp.fill_circle_aa(bx + 16, py0 + 20, 7, if active { 0xFFFFFF } else { ucol }, 240);
                let uname = cstr_trim(&self.users[i].username);
                comp.draw_ui_fixed(
                    bx + 29,
                    py0 + 12,
                    bx + pw - 8,
                    uname,
                    if active { 0xFFFFFF } else { pal.text_primary },
                );
            }
        }

        // 8. Modern Acrylic Password Field with Smooth AA Circular Dots + Show/Hide Pill
        let fx = cr.x0 + 24;
        let fy = cr.y0 + 228;
        let fw = CARD_W - 48;
        let is_guest = self.selected_role() == UserRole::Guest as u8;
        let mut lbl_b = [0u8; 48];
        let mut lw = BufWriter::new(&mut lbl_b);
        if is_guest {
            let _ = write!(lw, "No password needed for {}", self.selected_username());
        } else {
            let _ = write!(lw, "Password");
        }
        comp.draw_ui_fixed(fx + 2, fy - 19, fx + fw - 80, core::str::from_utf8(lw.as_bytes()).unwrap_or("Password"), pal.text_secondary);

        if self.caps_lock {
            let cw = 82;
            comp.fill_rounded_rect_r(fx + fw - cw, fy - 22, cw, 18, 9, 0xF59E0B, 42);
            comp.stroke_rounded_rect_r(fx + fw - cw, fy - 22, cw, 18, 9, 0xF59E0B, 170);
            comp.draw_ui_fixed(fx + fw - cw + 9, fy - 20, fx + fw - 4, "CAPS ON", 0xD97706);
        }

        // Recessed smooth AA rounded input container (`r = 10px`, `42px` tall)
        let inp_bg = if pal.is_light { 0xFFFFFF } else { 0x0F172A };
        comp.fill_rounded_rect_r(fx, fy, fw, 42, 10, inp_bg, if pal.is_light { 238 } else { 222 });
        comp.stroke_rounded_rect_r(fx, fy, fw, 42, 10, pal.accent, 235);
        comp.fill_rounded_rect_r(fx + 10, fy + 40, fw - 20, 2, 1, pal.accent, 210);

        let show_btn_x = fx + fw - 64;
        if self.pass_len == 0 {
            comp.draw_ui_fixed(
                fx + 14,
                fy + 13,
                show_btn_x - 8,
                if is_guest { "Press Enter to sign in" } else { "Enter your password..." },
                pal.text_muted,
            );
        } else if self.show_password {
            let plain = core::str::from_utf8(&self.password[..self.pass_len]).unwrap_or("");
            comp.draw_ui_fixed(fx + 14, fy + 13, show_btn_x - 10, plain, pal.text_primary);
        } else {
            // Crisp anti-aliased circular password dots (zero jagged `*` stars!)
            let dot_max = ((show_btn_x - (fx + 18)) / 13).max(1) as usize;
            let count = self.pass_len.min(dot_max);
            for i in 0..count {
                let dcx = fx + 18 + (i as i32) * 13;
                comp.fill_circle_aa(dcx, fy + 21, 4, pal.text_primary, 245);
            }
        }
        // Subtle blinking caret when active
        if pulse_on && !is_guest {
            let caret_x = if self.pass_len == 0 {
                fx + 13
            } else if self.show_password {
                let plain = core::str::from_utf8(&self.password[..self.pass_len]).unwrap_or("");
                (fx + 15 + font_ui_15().measure_str(plain)).min(show_btn_x - 8)
            } else {
                let dot_max = ((show_btn_x - (fx + 18)) / 13).max(1) as usize;
                let count = self.pass_len.min(dot_max);
                (fx + 18 + (count as i32) * 13).min(show_btn_x - 8)
            };
            comp.fill_rounded_rect_r(caret_x, fy + 11, 2, 20, 1, pal.accent, 235);
        }

        // Integrated Show / Hide toggle pill inside input field
        let sh_hov = self.hover_item == Some(90);
        let sh_bg = if sh_hov { pal.accent } else if pal.is_light { 0xE2E8F0 } else { 0x1E293B };
        comp.fill_rounded_rect_r(show_btn_x, fy + 7, 56, 28, 8, sh_bg, if sh_hov { 235 } else { 185 });
        let sh_lbl = if self.show_password { "Hide" } else { "Show" };
        let sh_w = font_ui_15().measure_str(sh_lbl);
        comp.draw_ui_fixed(
            show_btn_x + (56 - sh_w) / 2,
            fy + 13,
            show_btn_x + 54,
            sh_lbl,
            if sh_hov { 0xFFFFFF } else { pal.text_secondary },
        );

        // 9. Balanced Primary Sign In + Live Guest AA Rounded Buttons (`r = 10px`, `40px` tall)
        let btn_y = cr.y0 + 290;
        let half_w = (CARD_W - 58) / 2;
        let sign_hov = self.hover_item == Some(100);
        let sign_col = if sign_hov { blend_rgb_fast(pal.accent, 0xFFFFFF, 26) } else { pal.accent };
        comp.fill_rounded_rect_r(cr.x0 + 24, btn_y + 2, half_w, 40, 10, 0x020617, 52);
        comp.fill_rounded_rect_r(cr.x0 + 24, btn_y, half_w, 40, 10, sign_col, 250);
        comp.fill_rect_alpha(cr.x0 + 34, btn_y + 1, half_w - 20, 1, 0xFFFFFF, 115);
        let sl = "Sign In";
        let slw = font_ui_15().measure_str(sl);
        comp.draw_ui_fixed(cr.x0 + 24 + (half_w - slw) / 2, btn_y + 12, cr.x0 + 24 + half_w - 6, sl, 0xFFFFFF);

        let guest_x = cr.x0 + 34 + half_w;
        let guest_hov = self.hover_item == Some(101);
        let guest_bg = if pal.is_light { 0xFFFFFF } else { 0x1E293B };
        comp.fill_rounded_rect_r(guest_x, btn_y, half_w, 40, 10, guest_bg, if guest_hov { 242 } else { 190 });
        comp.stroke_rounded_rect_r(
            guest_x,
            btn_y,
            half_w,
            40,
            10,
            if guest_hov { pal.accent } else { pal.card_border },
            210,
        );
        let gl = "Live Guest";
        let glw = font_ui_15().measure_str(gl);
        comp.draw_ui_fixed(guest_x + (half_w - glw) / 2, btn_y + 12, guest_x + half_w - 6, gl, pal.text_primary);

        // 10. Inline Error Banner OR Helpful Account Hint Footer
        let msg_y = cr.y0 + 348;
        if !self.error_msg.is_empty() {
            comp.fill_rounded_rect_r(cr.x0 + 24, msg_y, CARD_W - 48, 36, 10, 0xDC2626, 36);
            comp.stroke_rounded_rect_r(cr.x0 + 24, msg_y, CARD_W - 48, 36, 10, 0xEF4444, 175);
            let ew = font_ui_15().measure_str(self.error_msg).min(CARD_W - 64);
            comp.draw_ui_fixed(
                cr.x0 + (CARD_W - ew) / 2,
                msg_y + 10,
                cr.x1 - 30,
                self.error_msg,
                if pal.is_light { 0xB91C1C } else { 0xFCA5A5 },
            );
        } else {
            let hint = "Tab / Arrows: switch user   |   Enter: sign in";
            let hw = font_ui_15().measure_str(hint);
            comp.draw_ui_fixed(cr.x0 + (CARD_W - hw) / 2, msg_y + 12, cr.x1 - 24, hint, pal.text_muted);
        }

        // 11. Bottom-Right Circular Frosted Action Dock (Blank Screen | Restart | Shut down)
        let dock_y = sh - 66;
        let dock_items = [
            (102usize, sw - 186, IconId::Display, "Sleep Screen", pal.accent),
            (103usize, sw - 128, IconId::Reboot, "Restart", 0xD97706),
            (104usize, sw - 70, IconId::Power, "Shut down", 0xDC2626),
        ];
        for (id, bx, icon, tooltip, acc) in dock_items {
            let hov = self.hover_item == Some(id);
            let cx = bx + 22;
            let cy = dock_y + 22;
            comp.fill_circle_aa(cx, cy + 2, 22, 0x020617, 92);
            comp.fill_circle_aa(cx, cy, 21, if hov { acc } else { 0x0F172A }, if hov { 245 } else { 172 });
            comp.draw_ring_aa(cx, cy, 20, 22, if hov { 0xFFFFFF } else { 0x94A3B8 }, if hov { 180 } else { 95 });
            comp.draw_icon_18(icon, cx - 9, cy - 9, 0xFFFFFF);
            if hov {
                let tw = font_ui_15().measure_str(tooltip) + 18;
                let tx = (cx - tw / 2).clamp(16, sw - tw - 16);
                comp.fill_rounded_rect_r(tx, dock_y - 32, tw, 24, 8, 0x091124, 220);
                comp.stroke_rounded_rect_r(tx, dock_y - 32, tw, 24, 8, 0xFFFFFF, 72);
                comp.draw_ui_fixed(tx + 9, dock_y - 28, tx + tw - 6, tooltip, 0xF8FAFC);
            }
        }
    }
}
