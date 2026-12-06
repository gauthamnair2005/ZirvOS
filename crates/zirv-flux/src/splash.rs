//! Ring-3 **ZirvFlux** Pure-Black Bootsplash, Signature Buffer Progress Circle & Monogram Mark.
//!
//! Matches the kernel early-boot splash pixel-for-pixel (pure `#000000` canvas, centered
//! **ZirvOS** monogram logo, and the signature dual-orbital buffer progress circle) so the
//! handoff from kernel to Ring-3 desktop is completely seamless and flicker-free.

use crate::dirty::DirtyRect;
use crate::FluxCompositor;

/// 36-point unit circle lookup table scaled by 1000 (`(sin, -cos) * 1000`, clockwise from 12 o'clock).
const ORBIT_36: [(i32, i32); 36] = [
    (0, -1000),
    (174, -985),
    (342, -940),
    (500, -866),
    (643, -766),
    (766, -643),
    (866, -500),
    (940, -342),
    (985, -174),
    (1000, 0),
    (985, 174),
    (940, 342),
    (866, 500),
    (766, 643),
    (643, 766),
    (500, 866),
    (342, 940),
    (174, 985),
    (0, 1000),
    (-174, 985),
    (-342, 940),
    (-500, 866),
    (-643, 766),
    (-766, 643),
    (-866, 500),
    (-940, 342),
    (-985, 174),
    (-1000, 0),
    (-985, -174),
    (-940, -342),
    (-866, -500),
    (-766, -643),
    (-643, -766),
    (-500, -866),
    (-342, -940),
    (-174, -985),
];

impl FluxCompositor {
    /// Draw a clipped anti-aliased filled circle on `scene`.
    pub fn fill_circle_aa(&mut self, cx: i32, cy: i32, r: i32, rgb: u32, alpha: u32) {
        if alpha == 0 || r <= 0 {
            return;
        }
        let bounds = DirtyRect::new(cx - r - 1, cy - r - 1, (r + 2) * 2, (r + 2) * 2)
            .intersect(self.clip_rect());
        if bounds.is_empty() {
            return;
        }
        let r_in_sq = ((r - 1).max(0) as i64) * ((r - 1).max(0) as i64);
        let r_out_sq = ((r + 1) as i64) * ((r + 1) as i64);
        let span = (r_out_sq - r_in_sq).max(1);

        for py in bounds.y0..bounds.y1 {
            let dy = (py - cy) as i64;
            let dy2 = dy * dy;
            for px in bounds.x0..bounds.x1 {
                let dx = (px - cx) as i64;
                let d2 = dx * dx + dy2;
                if d2 <= r_in_sq {
                    self.blend_pixel(px, py, rgb, alpha);
                } else if d2 < r_out_sq {
                    let cov = ((r_out_sq - d2) * 255 / span) as u32;
                    let a = (cov * alpha) >> 8;
                    if a > 0 {
                        self.blend_pixel(px, py, rgb, a);
                    }
                }
            }
        }
    }

    /// Draw a clipped anti-aliased circular ring on `scene`.
    pub fn draw_ring_aa(&mut self, cx: i32, cy: i32, r_in: i32, r_out: i32, rgb: u32, alpha: u32) {
        if alpha == 0 || r_out <= r_in {
            return;
        }
        let bounds = DirtyRect::new(cx - r_out - 2, cy - r_out - 2, (r_out + 2) * 2, (r_out + 2) * 2)
            .intersect(self.clip_rect());
        if bounds.is_empty() {
            return;
        }
        let in0 = ((r_in - 1).max(0) as i64) * ((r_in - 1).max(0) as i64);
        let in1 = (r_in as i64) * (r_in as i64);
        let out0 = (r_out as i64) * (r_out as i64);
        let out1 = ((r_out + 1) as i64) * ((r_out + 1) as i64);

        for py in bounds.y0..bounds.y1 {
            let dy = (py - cy) as i64;
            let dy2 = dy * dy;
            for px in bounds.x0..bounds.x1 {
                let dx = (px - cx) as i64;
                let d2 = dx * dx + dy2;
                if d2 <= in0 || d2 >= out1 {
                    continue;
                }
                let cov = if d2 < in1 {
                    ((d2 - in0) * 255 / (in1 - in0).max(1)) as u32
                } else if d2 > out0 {
                    ((out1 - d2) * 255 / (out1 - out0).max(1)) as u32
                } else {
                    255
                };
                let a = (cov * alpha) >> 8;
                if a > 0 {
                    self.blend_pixel(px, py, rgb, a);
                }
            }
        }
    }

    /// Draw a clean anti-aliased rounded square (squircle) on `scene`.
    pub fn fill_squircle_aa(&mut self, x: i32, y: i32, s: i32, r: i32, rgb: u32, alpha: u32) {
        if alpha == 0 || s <= 0 {
            return;
        }
        let bounds = DirtyRect::new(x, y, s, s).intersect(self.clip_rect());
        if bounds.is_empty() {
            return;
        }
        let rad = r.clamp(0, s / 2);
        let r2 = (rad as i64) * (rad as i64);
        let edge_span = ((rad as i64) * 2).max(1);

        for py in bounds.y0..bounds.y1 {
            let ly = py - y;
            let dy = if ly < rad {
                rad - ly
            } else if ly >= s - rad {
                ly - (s - 1 - rad)
            } else {
                0
            };
            let dy2 = (dy as i64) * (dy as i64);
            for px in bounds.x0..bounds.x1 {
                let lx = px - x;
                let dx = if lx < rad {
                    rad - lx
                } else if lx >= s - rad {
                    lx - (s - 1 - rad)
                } else {
                    0
                };
                if dx == 0 && dy == 0 {
                    self.blend_pixel(px, py, rgb, alpha);
                } else {
                    let d2 = (dx as i64) * (dx as i64) + dy2;
                    if d2 <= r2 {
                        self.blend_pixel(px, py, rgb, alpha);
                    } else if d2 < r2 + edge_span {
                        let cov = (((r2 + edge_span - d2) * 255) / edge_span) as u32;
                        let a = (cov * alpha) >> 8;
                        if a > 0 {
                            self.blend_pixel(px, py, rgb, a);
                        }
                    }
                }
            }
        }
    }

    /// Render the **ZirvOS Architectural Monogram** at any UI scale `(x, y, size)`
    /// for Taskbar Start button (`20px`), Start Menu header (`22px`), About card (`48px`),
    /// and Boot Splash (`92px`).
    pub fn draw_zirvos_mark(&mut self, x: i32, y: i32, size: i32, accent: u32, inverted: bool) {
        let s = size.max(14);
        let rad = (s * 22 / 100).max(3);

        let bg = if inverted { 0xFFFFFF } else { 0x0F294A };
        let top_bar = if inverted { 0x0F294A } else { 0xFFFFFF };
        let diag_col = if inverted { 0x1E3A5F } else { 0xE2E8F0 };
        let bot_bar = if inverted {
            accent
        } else if accent == 0xB45309 || accent == 0xF59E0B {
            0xF59E0B
        } else {
            0x3B82F6
        };
        let keystone = if inverted { 0x1D4ED8 } else { 0x60A5FA };

        if !inverted && s >= 40 {
            self.fill_squircle_aa(x, y + 3, s, rad, 0x0F172A, 22);
        }
        self.fill_squircle_aa(x, y, s, rad, bg, 255);
        if !inverted {
            self.fill_rect_alpha(x + rad, y + 1, (s - rad * 2).max(1), 1, 0x3B6EA8, 105);
        }

        let pad_x = (s * 24) / 100;
        let pad_y = (s * 24) / 100;
        let inner_w = (s - pad_x * 2).max(6);
        let bar_h = ((s * 11) / 100).max(2);

        self.fill_rect_alpha(x + pad_x, y + pad_y, inner_w, bar_h, top_bar, 255);

        let diag_y0 = y + pad_y + bar_h - 1;
        let diag_y1 = y + s - pad_y - bar_h + 1;
        let steps = (diag_y1 - diag_y0).max(2);
        let ribbon_w = ((s * 13) / 100).max(2);
        let span_x = (inner_w - ribbon_w).max(1);
        for st in 0..steps {
            let py = diag_y0 + st;
            let px = x + pad_x + span_x - (st * span_x) / steps;
            self.fill_rect_alpha(px, py, ribbon_w, 2, diag_col, 248);
        }

        self.fill_rect_alpha(x + pad_x, y + s - pad_y - bar_h, inner_w, bar_h, bot_bar, 255);

        let ks = ((s * 9) / 100).max(2);
        let kx = x + s - pad_x - ks;
        let ky = y + (s * 51) / 100;
        self.fill_rect_alpha(kx, ky, ks, ks, keystone, 255);
    }

    /// Render the boot-splash **ZirvOS Monogram** (`92x92`) matching the kernel early splash.
    pub fn draw_zirvos_emblem(&mut self, cx: i32, cy: i32, accent: u32) {
        let is_reboot = accent == 0xB45309 || accent == 0xF59E0B;
        let size = 92;
        let x = cx - size / 2;
        let y = cy - size / 2;
        let rad = 22;

        let rim_col = if is_reboot { 0xF59E0B } else { 0x38BDF8 };
        let base_col = if is_reboot { 0xF59E0B } else { 0x3B82F6 };
        let key_col = if is_reboot { 0xFCD34D } else { 0x7DD3FC };

        self.fill_squircle_aa(x - 1, y - 1, size + 2, rad + 1, rim_col, 72);
        self.fill_squircle_aa(x, y, size, rad, 0x0B1E38, 255);
        self.fill_rect_alpha(x + rad, y + 1, size - rad * 2, 1, rim_col, 145);
        self.fill_rect_alpha(x + rad, y + size - 2, size - rad * 2, 1, 0x050E1C, 200);

        self.fill_rounded_rect(cx - 24, cy - 24, 48, 9, 0xFFFFFF, 255);

        let steps = 31i32;
        for step in 0..steps {
            let py = cy - 16 + step;
            let px = cx + 12 - (step * 36) / steps;
            self.fill_rect_alpha(px, py, 11, 2, 0xE2E8F0, 252);
        }

        self.fill_rounded_rect(cx - 24, cy + 15, 48, 9, base_col, 255);
        self.fill_rounded_rect(cx + 16, cy + 2, 8, 8, key_col, 255);
    }

    #[inline]
    fn orbit_pt(cx: i32, cy: i32, radius: i32, step72: usize) -> (i32, i32) {
        let s = step72 % 72;
        let idx = s / 2;
        let (x0, y0) = ORBIT_36[idx];
        if (s & 1) == 0 {
            (cx + (x0 * radius) / 1000, cy + (y0 * radius) / 1000)
        } else {
            let (x1, y1) = ORBIT_36[(idx + 1) % 36];
            let mx = (x0 + x1) / 2;
            let my = (y0 + y1) / 2;
            (cx + (mx * radius) / 1000, cy + (my * radius) / 1000)
        }
    }

    /// Render the signature **ZirvOS Dual-Orbital Buffer Progress Circle** centered at `(cx, cy)`.
    pub fn draw_buffer_progress_circle(
        &mut self,
        cx: i32,
        cy: i32,
        progress_pct: u32,
        phase: usize,
        accent: u32,
    ) {
        let is_reboot = accent == 0xB45309 || accent == 0xF59E0B;
        let primary = if is_reboot { 0xF59E0B } else { 0x38BDF8 };
        let deep = if is_reboot { 0xB45309 } else { 0x1D4ED8 };

        // 1. Subtle outer precision track ring
        self.draw_ring_aa(cx, cy, 20, 22, 0x141C2B, 220);

        // 2. Progress-aware outer fill arc (clockwise from 12 o'clock)
        let fill_steps = ((progress_pct.min(100) as usize) * 72) / 100;
        for s in 0..fill_steps {
            let (px, py) = Self::orbit_pt(cx, cy, 21, s);
            self.fill_circle_aa(px, py, 2, deep, 155);
        }

        // 3. Sweeping luminous outer comet arc
        let head = (phase * 2) % 72;
        let tail_len = 22usize;
        for k in (0..tail_len).rev() {
            let s = (head + 72 - k) % 72;
            let (px, py) = Self::orbit_pt(cx, cy, 21, s);
            let t = ((tail_len - 1 - k) * 255) / (tail_len - 1);
            let col = if k <= 2 {
                0xFFFFFF
            } else if k <= 8 {
                primary
            } else {
                deep
            };
            let alpha = (t as u32 * 245) / 255;
            let r = if k <= 1 { 3 } else if k <= 12 { 2 } else { 1 };
            self.fill_circle_aa(px, py, r, col, alpha);
        }
        let (hx, hy) = Self::orbit_pt(cx, cy, 21, head);
        self.fill_circle_aa(hx, hy, 5, primary, 68);
        self.fill_circle_aa(hx, hy, 2, 0xFFFFFF, 255);

        // 4. Counter-rotating inner micro-orbital whisper
        self.draw_ring_aa(cx, cy, 11, 12, 0x0F172A, 175);
        let inner_head = (72 - (phase * 3) % 72) % 72;
        let inner_tail = 14usize;
        for k in (0..inner_tail).rev() {
            let s = (inner_head + k) % 72;
            let (px, py) = Self::orbit_pt(cx, cy, 12, s);
            let alpha = (((inner_tail - 1 - k) * 210) / (inner_tail - 1)) as u32;
            let col = if k == 0 { 0xE0F2FE } else { primary };
            self.fill_circle_aa(px, py, if k <= 2 { 2 } else { 1 }, col, alpha);
        }

        // 5. Breathing geometric prism diamond core
        let pulse = match phase % 12 {
            0..=5 => 95 + (phase % 12) as u32 * 26,
            p => 95 + (11 - p) as u32 * 26,
        };
        self.fill_rect_alpha(cx, cy - 3, 1, 7, primary, pulse);
        self.fill_rect_alpha(cx - 1, cy - 2, 3, 5, primary, pulse);
        self.fill_rect_alpha(cx - 2, cy - 1, 5, 3, primary, (pulse * 3) / 4);
        self.fill_rect_alpha(cx - 1, cy - 1, 3, 3, 0xFFFFFF, pulse);
    }

    /// Render the pure-black **ZirvOS Boot / Welcome Splash** — displaying only the centered
    /// ZirvOS monogram logo and the unique dual-orbital buffer progress circle.
    ///
    /// Pass `full_frame = true` on the first frame, then `full_frame = false` on subsequent
    /// animation frames to blit only the compact `80x80` buffer circle at high FPS.
    pub fn render_loading_screen(
        &mut self,
        phase: usize,
        progress_pct: u32,
        _heading: &str,
        _status: &str,
        _footer: &str,
        accent: u32,
        full_frame: bool,
    ) {
        let w = self.width;
        let h = self.height;
        let cx = w / 2;
        let cy = h / 2;
        let ring_cy = cy + 72;

        let dirty = if full_frame {
            DirtyRect::full(w, h)
        } else {
            DirtyRect::new(cx - 40, ring_cy - 40, 80, 80)
        };

        let clip = self.begin_frame(dirty);
        if clip.is_empty() {
            return;
        }

        // Pure pitch-black `#000000` canvas
        self.fill_rect(clip.x0, clip.y0, clip.width(), clip.height(), 0x000000);

        if full_frame {
            self.draw_zirvos_emblem(cx, cy - 42, accent);
        }
        self.draw_buffer_progress_circle(cx, ring_cy, progress_pct, phase, accent);

        self.commit_frame_no_cursor(clip);
    }

    /// Render a minimal pitch-black **Shutting down / Restarting** screen with the animated
    /// buffer progress circle.
    pub fn render_power_screen(&mut self, is_reboot: bool, phase: usize, full_frame: bool) {
        let accent = if is_reboot { 0xF59E0B } else { 0x38BDF8 };
        self.render_loading_screen(phase, 100, "", "", "", accent, full_frame);
    }
}
