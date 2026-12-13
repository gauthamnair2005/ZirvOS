//! **ZirvOS Screensaver & Hardware Screen Blank Engine**
//!
//! Renders butter-smooth, zero-allocation fullscreen animated screensavers (`Cosmic Starfield`,
//! `Aurora Ribbons`, `Crystal Clock`, `Matrix Rain`) OR hardware-assisted screen blanking
//! (`sys::display_set_blank(true)`, cutting Intel eDP PWM backlight to `0%`). Any keyboard or
//! pointer activity wakes the display instantaneously.

use core::fmt::Write;
use zirv_flux::{blend_rgb_fast, font_ui_15, font_ui_28, FluxCompositor};
use zirv_shell::{sys, BufWriter};
use zirvos_abi::{PowerInfo, RtcTime};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ScreensaverMode {
    Off = 0,
    Starfield = 1,
    Aurora = 2,
    CrystalClock = 3,
    Matrix = 4,
}

impl ScreensaverMode {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Starfield,
            2 => Self::Aurora,
            3 => Self::CrystalClock,
            4 => Self::Matrix,
            _ => Self::Off,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Starfield => "Cosmic Starfield",
            Self::Aurora => "Aurora Ribbons",
            Self::CrystalClock => "Crystal Clock",
            Self::Matrix => "Matrix Rain",
        }
    }
}

#[derive(Clone, Copy)]
struct Star {
    x: i32, // -1024..1024
    y: i32, // -1024..1024
    z: i32, // 16..1024
    col: u32,
}

const STAR_COUNT: usize = 96;
const MATRIX_COLS: usize = 40;

pub struct ScreensaverEngine {
    pub mode: ScreensaverMode,
    /// Idle seconds before animated screensaver launches (`0` = disabled).
    pub saver_delay_sec: u32,
    /// Idle seconds before hardware screen blank engages (`0` = never).
    pub blank_delay_sec: u32,
    pub active: bool,
    pub blanked: bool,
    pub last_input_ns: u64,
    pub tick: u32,
    stars: [Star; STAR_COUNT],
    matrix_y: [i32; MATRIX_COLS],
    matrix_spd: [i32; MATRIX_COLS],
    rng: u32,
}

impl ScreensaverEngine {
    pub const fn empty() -> Self {
        Self {
            mode: ScreensaverMode::Aurora,
            saver_delay_sec: 180,
            blank_delay_sec: 300,
            active: false,
            blanked: false,
            last_input_ns: 0,
            tick: 0,
            stars: [Star { x: 0, y: 0, z: 512, col: 0xFFFFFF }; STAR_COUNT],
            matrix_y: [0; MATRIX_COLS],
            matrix_spd: [12; MATRIX_COLS],
            rng: 0x5A17_9E37,
        }
    }

    pub fn init(&mut self, now_ns: u64) {
        self.last_input_ns = now_ns;
        self.seed_particles();
    }

    fn next_rand(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn seed_particles(&mut self) {
        const STAR_COLS: [u32; 5] = [0xFFFFFF, 0xBAE6FD, 0xE0E7FF, 0xFDE68A, 0xA5F3FC];
        for i in 0..STAR_COUNT {
            let rx = (self.next_rand() % 2048) as i32 - 1024;
            let ry = (self.next_rand() % 2048) as i32 - 1024;
            let rz = 32 + (self.next_rand() % 990) as i32;
            let col = STAR_COLS[(self.next_rand() as usize) % STAR_COLS.len()];
            self.stars[i] = Star { x: rx, y: ry, z: rz, col };
        }
        for i in 0..MATRIX_COLS {
            self.matrix_y[i] = -((self.next_rand() % 400) as i32);
            self.matrix_spd[i] = 8 + (self.next_rand() % 11) as i32;
        }
    }

    /// Notify engine of any keyboard/mouse input; wakes immediately if screensaver or blanking is active.
    /// Returns `true` if the display just woke up (so caller can swallow the wake click/key cleanly).
    pub fn on_input(&mut self, now_ns: u64) -> bool {
        self.last_input_ns = now_ns;
        if self.active || self.blanked {
            if self.blanked {
                let _ = sys::display_set_blank(false);
            }
            self.active = false;
            self.blanked = false;
            return true;
        }
        false
    }

    /// Launch animated screensaver preview immediately (defaults to Aurora if set to Off).
    pub fn start_preview(&mut self, now_ns: u64) {
        if self.mode == ScreensaverMode::Off {
            self.mode = ScreensaverMode::Aurora;
        }
        self.blanked = false;
        self.active = true;
        self.tick = 0;
        self.last_input_ns = now_ns;
    }

    /// Engage screen blanking immediately (cuts Intel hardware eDP PWM to 0% / pure black).
    pub fn blank_now(&mut self, now_ns: u64) {
        self.active = false;
        self.blanked = true;
        self.last_input_ns = now_ns;
        let _ = sys::display_set_blank(true);
    }

    /// Advance idle timer & animations. Returns `true` if the screen needs a redraw.
    pub fn update(&mut self, now_ns: u64) -> bool {
        let idle_sec = (now_ns.saturating_sub(self.last_input_ns) / 1_000_000_000) as u32;

        if !self.blanked && self.blank_delay_sec > 0 && idle_sec >= self.blank_delay_sec {
            self.active = false;
            self.blanked = true;
            let _ = sys::display_set_blank(true);
            return true;
        }
        if !self.blanked
            && !self.active
            && self.mode != ScreensaverMode::Off
            && self.saver_delay_sec > 0
            && idle_sec >= self.saver_delay_sec
        {
            self.active = true;
            self.tick = 0;
            return true;
        }

        if self.active {
            self.tick = self.tick.wrapping_add(1);
            match self.mode {
                ScreensaverMode::Starfield => {
                    for i in 0..STAR_COUNT {
                        self.stars[i].z -= 12;
                        if self.stars[i].z <= 16 {
                            self.stars[i].x = (self.next_rand() % 2048) as i32 - 1024;
                            self.stars[i].y = (self.next_rand() % 2048) as i32 - 1024;
                            self.stars[i].z = 1020;
                        }
                    }
                }
                ScreensaverMode::Matrix => {
                    for i in 0..MATRIX_COLS {
                        self.matrix_y[i] += self.matrix_spd[i];
                        if self.matrix_y[i] > 1100 {
                            self.matrix_y[i] = -((self.next_rand() % 260) as i32);
                            self.matrix_spd[i] = 8 + (self.next_rand() % 11) as i32;
                        }
                    }
                }
                _ => {}
            }
            return true;
        }
        false
    }

    #[inline]
    pub fn is_engaged(&self) -> bool {
        self.active || self.blanked
    }

    pub fn render(&self, comp: &mut FluxCompositor, rtc: RtcTime, power: &PowerInfo) {
        let w = comp.width;
        let h = comp.height;
        if self.blanked {
            comp.fill_rect(0, 0, w, h, 0x000000);
            return;
        }
        match self.mode {
            ScreensaverMode::Starfield => self.render_starfield(comp, w, h, rtc),
            ScreensaverMode::Aurora => self.render_aurora(comp, w, h, rtc, power),
            ScreensaverMode::CrystalClock => self.render_clock(comp, w, h, rtc, power),
            ScreensaverMode::Matrix => self.render_matrix(comp, w, h),
            ScreensaverMode::Off => comp.fill_rect(0, 0, w, h, 0x000000),
        }
    }

    fn render_starfield(&self, comp: &mut FluxCompositor, w: i32, h: i32, rtc: RtcTime) {
        comp.fill_gradient_v(0, 0, w, h, 0x020510, 0x060C1E);
        let cx = w / 2;
        let cy = h / 2;
        // Soft distant nebula orbs
        let nx = cx + (sin64(self.tick / 3) * w) / 500;
        let ny = cy + (cos64(self.tick / 4) * h) / 600;
        comp.draw_radial_glow(nx, ny, (w / 4).min(240), 0x1D4ED8, 34);
        comp.draw_radial_glow(w - nx, h - ny, (w / 5).min(200), 0x7C3AED, 28);

        for s in &self.stars {
            let z = s.z.max(16);
            let px = cx + (s.x * (w / 2)) / z;
            let py = cy + (s.y * (h / 2)) / z;
            if px < 0 || px >= w || py < 0 || py >= h {
                continue;
            }
            // Previous frame streak for warp motion
            let pz = (z + 26).min(1040);
            let px0 = cx + (s.x * (w / 2)) / pz;
            let py0 = cy + (s.y * (h / 2)) / pz;
            let bright = ((1024 - z) * 255 / 1024).clamp(45, 255) as u32;
            let streak_col = blend_rgb_fast(0x030714, s.col, bright);
            comp.draw_line_aa(px0, py0, px, py, streak_col);
            let r = if z < 220 { 3 } else if z < 520 { 2 } else { 1 };
            comp.fill_circle_aa(px, py, r, s.col, bright);
        }

        // Subtle floating time + wake hint at bottom
        self.draw_overlay_badge(comp, w, h, rtc, "Cosmic Starfield  |  Move mouse or press any key to wake");
    }

    fn render_aurora(&self, comp: &mut FluxCompositor, w: i32, h: i32, rtc: RtcTime, power: &PowerInfo) {
        comp.fill_gradient_v(0, 0, w, h, 0x030816, 0x08162B);

        // Undulating layered aurora curtain glows
        let t = self.tick;
        let bands = 14i32;
        for i in 0..bands {
            let bx = (w * (i + 1)) / (bands + 1);
            let ph1 = t / 2 + (i as u32) * 5;
            let ph2 = t / 3 + (i as u32) * 7 + 19;
            let y1 = (h * 34) / 100 + (sin64(ph1) * h) / 700;
            let y2 = (h * 56) / 100 + (cos64(ph2) * h) / 620;
            let c1 = if i % 2 == 0 { 0x10B981 } else { 0x06B6D4 };
            let c2 = if i % 3 == 0 { 0x8B5CF6 } else { 0x38BDF8 };
            comp.draw_radial_glow(bx, y1, (h / 4).clamp(90, 175), c1, 64);
            comp.draw_radial_glow(bx + 18, y2, (h / 5).clamp(75, 150), c2, 52);
        }

        // Gentle twinkling zenith stars
        for s in 0..24i32 {
            let sx = ((s * 197 + 43) % w.max(1)).abs();
            let sy = ((s * 89 + 19) % (h / 2).max(1)).abs();
            let tw = (sin64(t * 2 + (s as u32) * 11) + 100) as u32;
            comp.fill_circle_aa(sx, sy, 1, 0xE2E8F0, (tw + 40).min(230));
        }

        // Center frosted crystal clock card
        self.draw_floating_clock_card(comp, w / 2, h / 2, rtc, power);
        self.draw_overlay_badge(comp, w, h, rtc, "Aurora Ribbons  |  Move mouse or press any key to wake");
    }

    fn render_clock(&self, comp: &mut FluxCompositor, w: i32, h: i32, rtc: RtcTime, power: &PowerInfo) {
        comp.fill_gradient_v(0, 0, w, h, 0x050914, 0x0B1325);
        // Slowly drifting center coordinate to prevent static burn-in
        let cx = w / 2 + (sin64(self.tick / 6) * (w / 5)) / 100;
        let cy = h / 2 + (cos64(self.tick / 8) * (h / 6)) / 100;
        comp.draw_radial_glow(cx, cy, 190, 0x0284C7, 44);
        self.draw_floating_clock_card(comp, cx, cy, rtc, power);
    }

    fn draw_floating_clock_card(&self, comp: &mut FluxCompositor, cx: i32, cy: i32, rtc: RtcTime, power: &PowerInfo) {
        let cw = 320;
        let ch = 136;
        let x = cx - cw / 2;
        let y = cy - ch / 2;
        comp.fill_rounded_rect_r(x, y, cw, ch, 14, 0x091122, 185);
        comp.stroke_rounded_rect_r(x, y, cw, ch, 14, 0x38BDF8, 125);
        comp.fill_rect_alpha(x + 14, y + 1, cw - 28, 1, 0xFFFFFF, 85);

        let mut tb = [0u8; 16];
        let mut tw = BufWriter::new(&mut tb);
        let _ = write!(tw, "{:02}:{:02}:{:02}", rtc.hour, rtc.minute, rtc.second);
        let ts = core::str::from_utf8(tw.as_bytes()).unwrap_or("00:00:00");
        let t_px = font_ui_28().measure_str(ts);
        comp.draw_heading(cx - t_px / 2, y + 24, ts, 0xF8FAFC);

        let mut db = [0u8; 48];
        let mut dw = BufWriter::new(&mut db);
        let _ = write!(dw, "ZirvOS  |  {:04}-{:02}-{:02}", rtc.year, rtc.month, rtc.day);
        if power.battery_present != 0 {
            let _ = write!(dw, "  |  {}%", power.percent);
        }
        let ds = core::str::from_utf8(dw.as_bytes()).unwrap_or("ZirvOS");
        let d_px = font_ui_15().measure_str(ds);
        comp.draw_ui(cx - d_px / 2, y + 72, ds, 0x94A3B8);

        let hint = "Press any key or move mouse to wake";
        let h_px = font_ui_15().measure_str(hint);
        comp.draw_ui(cx - h_px / 2, y + 102, hint, 0x38BDF8);
    }

    fn render_matrix(&self, comp: &mut FluxCompositor, w: i32, h: i32) {
        comp.fill_rect(0, 0, w, h, 0x020906);
        let col_w = (w / MATRIX_COLS as i32).max(18);
        const GLYPHS: &[u8] = b"01ZIRVOS89ABCDEF#$%*+-";
        for c in 0..MATRIX_COLS {
            let gx = c as i32 * col_w + 6;
            let head_y = self.matrix_y[c];
            for trail in 0..14i32 {
                let gy = head_y - trail * 18;
                if gy < -16 || gy >= h {
                    continue;
                }
                let ch_idx = (c * 13 + trail as usize * 7 + (self.tick as usize / 3)) % GLYPHS.len();
                let ch = [GLYPHS[ch_idx]];
                let s = core::str::from_utf8(&ch).unwrap_or("1");
                let col = if trail == 0 {
                    0xECFDF5
                } else if trail < 4 {
                    0x34D399
                } else if trail < 9 {
                    0x10B981
                } else {
                    0x064E3B
                };
                comp.draw_mono(gx, gy, gx + col_w, s, col);
            }
        }
        let msg = "Matrix Rain  |  Move mouse or press any key to wake";
        let mw = font_ui_15().measure_str(msg);
        comp.fill_rounded_rect_r((w - mw) / 2 - 14, h - 40, mw + 28, 26, 8, 0x04120C, 210);
        comp.stroke_rounded_rect_r((w - mw) / 2 - 14, h - 40, mw + 28, 26, 8, 0x10B981, 160);
        comp.draw_ui((w - mw) / 2, h - 35, msg, 0xA7F3D0);
    }

    fn draw_overlay_badge(&self, comp: &mut FluxCompositor, w: i32, h: i32, rtc: RtcTime, text: &str) {
        let mut b = [0u8; 96];
        let mut bw = BufWriter::new(&mut b);
        let _ = write!(bw, "{:02}:{:02}  |  {}", rtc.hour, rtc.minute, text);
        let s = core::str::from_utf8(bw.as_bytes()).unwrap_or(text);
        let sw = font_ui_15().measure_str(s);
        let bx = (w - sw) / 2 - 16;
        let by = h - 42;
        comp.fill_rounded_rect_r(bx, by, sw + 32, 28, 10, 0x070E1D, 185);
        comp.stroke_rounded_rect_r(bx, by, sw + 32, 28, 10, 0x38BDF8, 110);
        comp.draw_ui(bx + 16, by + 6, s, 0xE2E8F0);
    }
}

const SAVER_SIN: [i32; 64] = [
    0, 10, 20, 29, 38, 47, 56, 63, 71, 77, 83, 88, 92, 96, 98, 100,
    100, 100, 98, 96, 92, 88, 83, 77, 71, 63, 56, 47, 38, 29, 20, 10,
    0, -10, -20, -29, -38, -47, -56, -63, -71, -77, -83, -88, -92, -96, -98, -100,
    -100, -100, -98, -96, -92, -88, -83, -77, -71, -63, -56, -47, -38, -29, -20, -10,
];

#[inline]
fn sin64(phase: u32) -> i32 {
    SAVER_SIN[(phase as usize) & 63]
}

#[inline]
fn cos64(phase: u32) -> i32 {
    SAVER_SIN[((phase as usize) + 16) & 63]
}
