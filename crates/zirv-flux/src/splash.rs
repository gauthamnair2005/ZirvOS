//! Ring-3 **ZirvFlux** Bootsplash, Animated Loading Icon, Welcome & Power Screens.
//!
//! Uses **ZirvFlux**'s frosted Transparent Theme glass panels, anti-aliased **Inter** fonts,
//! and clipped dirty-rectangle partial VRAM blits so the 12-dot orbital loading icon
//! animates at high FPS with minimal CPU and memory overhead.

use crate::assets::{font_ui_15, font_ui_28};
use crate::dirty::DirtyRect;
use crate::FluxCompositor;

/// 12-point unit circle lookup table scaled by 1000 (`(cos, sin) * 1000`).
const ORBIT_12: [(i32, i32); 12] = [
    (0, -1000),
    (500, -866),
    (866, -500),
    (1000, 0),
    (866, 500),
    (500, 866),
    (0, 1000),
    (-500, 866),
    (-866, 500),
    (-1000, 0),
    (-866, -500),
    (-500, -866),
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

    /// Render the revamped **ZirvOS Architectural Monogram** at any UI scale `(x, y, size)`
    /// for Taskbar Start button (`20px`), Start Menu header (`22px`), About card (`48px`),
    /// and Boot/Welcome Splash (`84px`).
    pub fn draw_zirvos_mark(&mut self, x: i32, y: i32, size: i32, accent: u32, inverted: bool) {
        let s = size.max(14);
        let rad = (s * 22 / 100).max(3);

        // Container fill: crisp Executive Navy (#0F294A) by default, or pure white when inverted on active accent
        let bg = if inverted { 0xFFFFFF } else { 0x0F294A };
        let top_bar = if inverted { 0x0F294A } else { 0xFFFFFF };
        let diag_col = if inverted { 0x1E3A5F } else { 0xE2E8F0 };
        let bot_bar = if inverted {
            accent
        } else if accent == 0xB45309 {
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

        // Precision proportional coordinates on a 64x64 grid
        let pad_x = (s * 24) / 100;
        let pad_y = (s * 24) / 100;
        let inner_w = (s - pad_x * 2).max(6);
        let bar_h = ((s * 11) / 100).max(2);

        // 1. Upper horizontal bar (Userspace clarity)
        self.fill_rect_alpha(x + pad_x, y + pad_y, inner_w, bar_h, top_bar, 255);

        // 2. Clean diagonal structural ribbon (top-right -> bottom-left)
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

        // 3. Lower foundation bar (Zirvium Kernel & ZirvFS)
        self.fill_rect_alpha(x + pad_x, y + s - pad_y - bar_h, inner_w, bar_h, bot_bar, 255);

        // 4. Atomic capability keystone dot (middle-right negative space)
        let ks = ((s * 9) / 100).max(2);
        let kx = x + s - pad_x - ks;
        let ky = y + (s * 51) / 100;
        self.fill_rect_alpha(kx, ky, ks, ks, keystone, 255);
    }

    /// Render the revamped **ZirvOS Architectural Monogram** centered at `(cx, cy)` (`84x84`).
    pub fn draw_zirvos_emblem(&mut self, cx: i32, cy: i32, accent: u32) {
        self.draw_zirvos_mark(cx - 42, cy - 42, 84, accent, false);
    }

    /// Render a calm 12-dot orbital loading indicator centered at `(cx, cy)`.
    pub fn draw_loading_spinner(&mut self, cx: i32, cy: i32, radius: i32, phase: usize, accent: u32) {
        let is_light = self.palette().is_light;
        for i in 0..12usize {
            let (ox, oy) = ORBIT_12[i];
            let dx = cx + (ox * radius) / 1000;
            let dy = cy + (oy * radius) / 1000;
            let dist = (phase + 12 - i) % 12;
            let (dot_r, col, alpha) = if is_light {
                match dist {
                    0 => (3, 0x0F294A, 255),
                    1 => (3, accent, 230),
                    2 => (3, accent, 185),
                    3 => (2, accent, 145),
                    4 => (2, 0x64748B, 110),
                    5 => (2, 0x94A3B8, 85),
                    _ => (2, 0xCBD5E1, 130),
                }
            } else {
                match dist {
                    0 => (3, 0xFFFFFF, 255),
                    1 => (3, 0x93C5FD, 230),
                    2 => (3, accent, 195),
                    3 => (2, accent, 150),
                    4 => (2, accent, 110),
                    5 => (2, 0x64748B, 85),
                    _ => (2, 0x334155, 70),
                }
            };
            self.fill_circle_aa(dx, dy, dot_r, col, alpha);
        }
    }

    /// Render the full-screen **ZirvFlux Executive Welcome / Loading Screen**.
    ///
    /// Pass `full_frame = true` on the first frame, then `full_frame = false` on subsequent
    /// animation frames to blit ONLY the compact central card region at high FPS.
    pub fn render_loading_screen(
        &mut self,
        phase: usize,
        progress_pct: u32,
        heading: &str,
        status: &str,
        footer: &str,
        accent: u32,
        full_frame: bool,
    ) {
        let w = self.width;
        let h = self.height;
        let cx = w / 2;
        let cy = h / 2;
        let pal = self.palette();

        let card_w = 460;
        let card_h = 332;
        let card_x = cx - card_w / 2;
        let card_y = cy - card_h / 2 - 14;

        let dirty = if full_frame {
            DirtyRect::full(w, h)
        } else {
            DirtyRect::new(card_x + 12, card_y + 180, card_w - 24, card_h - 190)
        };

        let clip = self.begin_frame(dirty);
        if clip.is_empty() {
            return;
        }

        // Subtle serene dimming veil matching Light or Dark theme
        if pal.is_light {
            self.fill_rect_alpha(0, 0, w, h, 0xF1F5F9, 135);
            self.fill_rounded_rect(card_x - 4, card_y + 6, card_w + 8, card_h + 10, 0x0F172A, 22);
            self.draw_glass_panel(card_x, card_y, card_w, card_h, 0xFFFFFF, 236, true, 0xCBD5E1);
        } else {
            self.fill_rect_alpha(0, 0, w, h, 0x0B0F17, 130);
            self.fill_rounded_rect(card_x - 6, card_y + 6, card_w + 12, card_h + 12, 0x000000, 75);
            self.draw_glass_panel(card_x, card_y, card_w, card_h, 0x161D28, 228, true, 0x2E3B4E);
        }

        // Revamped ZirvOS Architectural Monogram + wordmark
        self.draw_zirvos_emblem(cx, card_y + 80, accent);

        let f28 = font_ui_28();
        let hw = f28.measure_str(heading);
        self.draw_heading(cx - hw / 2, card_y + 140, heading, pal.text_primary);

        // Calm 12-dot loading indicator
        self.draw_loading_spinner(cx, card_y + 214, 20, phase, accent);

        // Crisp progress bar
        self.draw_progress_bar(cx - 145, card_y + 258, 290, 6, progress_pct, accent);

        // Centered status text
        let f15 = font_ui_15();
        let sw = f15.measure_str(status);
        self.draw_ui(cx - sw / 2, card_y + 282, status, pal.text_secondary);

        if full_frame && !footer.is_empty() {
            let fw = f15.measure_str(footer);
            self.draw_ui(cx - fw / 2, h - 38, footer, pal.text_muted);
        }

        self.commit_frame_no_cursor(clip);
    }

    /// Render an executive **Shutting down / Restarting** screen with animated spinner.
    pub fn render_power_screen(&mut self, is_reboot: bool, phase: usize, full_frame: bool) {
        let accent = if is_reboot { 0xB45309 } else { 0x1D4ED8 };
        let status = if is_reboot {
            "Restarting..."
        } else {
            "Shutting down..."
        };
        self.render_loading_screen(
            phase,
            100,
            "ZirvOS",
            status,
            "",
            accent,
            full_frame,
        );
    }
}
