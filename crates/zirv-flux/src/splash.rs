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

    /// Render the original geometric **ZirvOS** crystalline emblem centered at `(cx, cy)`.
    pub fn draw_zirvos_emblem(&mut self, cx: i32, cy: i32, accent: u32) {
        // Soft ambient glow halo
        self.fill_circle_aa(cx, cy, 74, accent, 22);
        self.fill_circle_aa(cx, cy, 54, accent, 34);
        // Dark translucent crystal medallion
        self.fill_circle_aa(cx, cy, 46, 0x0A1426, 225);
        // Outer luminous rim + bright specular inner accent
        self.draw_ring_aa(cx, cy, 43, 47, accent, 240);
        self.draw_ring_aa(cx, cy, 41, 43, 0xE0F2FE, 130);

        // Precision geometric 'Z' prism core
        self.fill_rounded_rect(cx - 20, cy - 18, 40, 7, 0xF8FAFC, 255);
        self.fill_rounded_rect(cx - 20, cy + 11, 40, 7, accent, 255);
        for step in 0..24 {
            let py = cy - 12 + step;
            let px = cx + 11 - (step * 30) / 24;
            self.fill_rect_alpha(px, py, 9, 2, 0xBAE6FD, 245);
        }
        // Subtle glossy upper glass reflection
        self.fill_circle_aa(cx, cy - 16, 25, 0xFFFFFF, 22);
    }

    /// Render a smooth 12-dot orbital loading icon centered at `(cx, cy)`.
    pub fn draw_loading_spinner(&mut self, cx: i32, cy: i32, radius: i32, phase: usize, accent: u32) {
        for i in 0..12usize {
            let (ox, oy) = ORBIT_12[i];
            let dx = cx + (ox * radius) / 1000;
            let dy = cy + (oy * radius) / 1000;
            let dist = (phase + 12 - i) % 12;
            let (dot_r, col, alpha) = match dist {
                0 => (4, 0xFFFFFF, 255),
                1 => (4, 0xBAE6FD, 232),
                2 => (3, accent, 200),
                3 => (3, accent, 155),
                4 => (3, accent, 115),
                5 => (2, accent, 82),
                _ => (2, 0x334155, 58),
            };
            if dist <= 1 {
                self.fill_circle_aa(dx, dy, dot_r + 3, accent, 72);
            }
            self.fill_circle_aa(dx, dy, dot_r, col, alpha);
        }
    }

    /// Render the full-screen **ZirvFlux Transparent Loading / Welcome Screen**.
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

        let card_w = 480;
        let card_h = 340;
        let card_x = cx - card_w / 2;
        let card_y = cy - card_h / 2 - 16;

        let dirty = if full_frame {
            DirtyRect::full(w, h)
        } else {
            // Only re-composite the animated lower half of the glass card (spinner + bar + status)
            DirtyRect::new(card_x + 12, card_y + 184, card_w - 24, card_h - 196)
        };

        let clip = self.begin_frame(dirty);
        if clip.is_empty() {
            return;
        }

        // Subtle atmospheric dimming veil over the luminous cached wallpaper
        self.fill_rect_alpha(0, 0, w, h, 0x040814, 108);

        // Soft drop shadow + centered frosted glass welcome card
        self.fill_rounded_rect(card_x - 6, card_y + 6, card_w + 12, card_h + 12, 0x000000, 88);
        self.draw_glass_panel(card_x, card_y, card_w, card_h, 0x0C1A30, 148, true, accent);

        // Emblem + heading (clipped out cleanly on partial animation frames!)
        self.draw_zirvos_emblem(cx, card_y + 82, accent);

        let f28 = font_ui_28();
        let hw = f28.measure_str(heading);
        self.draw_heading(cx - hw / 2, card_y + 146, heading, 0xF8FAFC);

        // Animated 12-dot orbital loading icon
        self.draw_loading_spinner(cx, card_y + 220, 22, phase, accent);

        // Glossy progress bar
        self.draw_progress_bar(cx - 160, card_y + 266, 320, 9, progress_pct, accent);

        // Crisp centered status text
        let f15 = font_ui_15();
        let sw = f15.measure_str(status);
        self.draw_ui(cx - sw / 2, card_y + 290, status, 0xE2E8F0);

        // Subtle hardware & graphics engine footer
        if full_frame && !footer.is_empty() {
            let fw = f15.measure_str(footer);
            self.draw_ui(cx - fw / 2, h - 38, footer, 0x94A3B8);
        }

        // Present cleanly WITHOUT drawing a mouse cursor over the bootsplash
        self.commit_frame_no_cursor(clip);
    }

    /// Render a frosted glass **Shutting down / Restarting** screen with animated spinner.
    pub fn render_power_screen(&mut self, is_reboot: bool, phase: usize, full_frame: bool) {
        let accent = if is_reboot { 0xF59E0B } else { 0x38BDF8 };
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
