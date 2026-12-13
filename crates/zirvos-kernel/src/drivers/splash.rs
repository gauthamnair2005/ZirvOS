//! Early-Boot Graphical Bootsplash, Unique Buffer Progress Circle & Power Screens for ZirvOS.
//!
//! Renders a minimal, double-buffered pitch-black (`#000000`) full-screen bootsplash directly
//! onto the UEFI GOP framebuffer as soon as `mm` & `console` initialize — replacing raw text
//! boot logs on screen (while keeping full boot logs streaming over COM1 serial and restoring
//! text on panic). Displays only the crisp centered **ZirvOS** monogram logo and the signature
//! dual-orbital buffer progress circle, matching Ring-3 `ZirvFlux` pixel-for-pixel.

use crate::drivers::console;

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

#[inline(always)]
fn encode(rgb: u32, swap_rb: bool) -> u32 {
    if swap_rb {
        let r = (rgb >> 16) & 0xFF;
        let g = (rgb >> 8) & 0xFF;
        let b = rgb & 0xFF;
        (b << 16) | (g << 8) | r
    } else {
        rgb
    }
}

#[inline(always)]
fn decode(px: u32, swap_rb: bool) -> u32 {
    encode(px, swap_rb)
}

#[inline(always)]
fn blend_rgb(bg: u32, fg: u32, alpha: u32) -> u32 {
    if alpha == 0 {
        return bg;
    }
    if alpha >= 255 {
        return fg;
    }
    let a = alpha + (alpha >> 7);
    let inv = 256 - a;
    let rb = (((fg & 0x00FF_00FF) * a + (bg & 0x00FF_00FF) * inv) >> 8) & 0x00FF_00FF;
    let g = (((fg & 0x0000_FF00) * a + (bg & 0x0000_FF00) * inv) >> 8) & 0x0000_FF00;
    rb | g
}

struct Canvas<'a> {
    buf: &'a mut [u32],
    w: i32,
    h: i32,
    stride: i32,
    swap_rb: bool,
}

impl<'a> Canvas<'a> {
    #[inline(always)]
    fn blend_px(&mut self, x: i32, y: i32, rgb: u32, alpha: u32) {
        if alpha == 0 || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let idx = (y * self.stride + x) as usize;
        if idx >= self.buf.len() {
            return;
        }
        if alpha >= 255 {
            self.buf[idx] = encode(rgb, self.swap_rb);
            return;
        }
        let bg = decode(self.buf[idx], self.swap_rb);
        self.buf[idx] = encode(blend_rgb(bg, rgb, alpha), self.swap_rb);
    }

    fn fill_rect_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32, alpha: u32) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.w);
        let y1 = (y + h).min(self.h);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if alpha >= 255 {
            let enc = encode(rgb, self.swap_rb);
            for py in y0..y1 {
                let start = (py * self.stride + x0) as usize;
                let end = (py * self.stride + x1) as usize;
                if end <= self.buf.len() {
                    self.buf[start..end].fill(enc);
                }
            }
            return;
        }
        for py in y0..y1 {
            for px in x0..x1 {
                self.blend_px(px, py, rgb, alpha);
            }
        }
    }

    /// Smooth clipped radial glow halo for the pure-black bootsplash emblem.
    fn draw_radial_glow(&mut self, cx: i32, cy: i32, radius: i32, rgb: u32, max_alpha: u32) {
        if radius <= 2 || max_alpha == 0 {
            return;
        }
        let x0 = (cx - radius).max(0);
        let y0 = (cy - radius).max(0);
        let x1 = (cx + radius).min(self.w);
        let y1 = (cy + radius).min(self.h);
        let r2 = (radius as i64) * (radius as i64);
        for py in y0..y1 {
            let dy = (py - cy) as i64;
            let dy2 = dy * dy;
            for px in x0..x1 {
                let dx = (px - cx) as i64;
                let d2 = dx * dx + dy2;
                if d2 < r2 {
                    let f = ((r2 - d2) * 255 / r2) as u32;
                    let a = (((f * f) >> 8) * max_alpha) >> 8;
                    if a > 0 {
                        self.blend_px(px, py, rgb, a);
                    }
                }
            }
        }
    }

    /// Draw an anti-aliased filled disc centered at `(cx, cy)` with radius `r`.
    fn fill_circle_aa(&mut self, cx: i32, cy: i32, r: i32, rgb: u32, alpha: u32) {
        if alpha == 0 || r <= 0 {
            return;
        }
        let x0 = (cx - r - 1).max(0);
        let y0 = (cy - r - 1).max(0);
        let x1 = (cx + r + 2).min(self.w);
        let y1 = (cy + r + 2).min(self.h);
        let r_inner_sq = ((r - 1).max(0) as i64) * ((r - 1).max(0) as i64);
        let r_outer_sq = ((r + 1) as i64) * ((r + 1) as i64);
        let span = (r_outer_sq - r_inner_sq).max(1);

        for py in y0..y1 {
            let dy = (py - cy) as i64;
            let dy2 = dy * dy;
            for px in x0..x1 {
                let dx = (px - cx) as i64;
                let d2 = dx * dx + dy2;
                if d2 <= r_inner_sq {
                    self.blend_px(px, py, rgb, alpha);
                } else if d2 < r_outer_sq {
                    let cov = ((r_outer_sq - d2) * 255 / span) as u32;
                    let a = (cov * alpha) >> 8;
                    if a > 0 {
                        self.blend_px(px, py, rgb, a);
                    }
                }
            }
        }
    }

    /// Draw a smooth anti-aliased ring centered at `(cx, cy)` with inner/outer radii.
    fn draw_ring_aa(&mut self, cx: i32, cy: i32, r_in: i32, r_out: i32, rgb: u32, alpha: u32) {
        if alpha == 0 || r_out <= r_in {
            return;
        }
        let x0 = (cx - r_out - 2).max(0);
        let y0 = (cy - r_out - 2).max(0);
        let x1 = (cx + r_out + 2).min(self.w);
        let y1 = (cy + r_out + 2).min(self.h);
        let in0 = ((r_in - 1).max(0) as i64) * ((r_in - 1).max(0) as i64);
        let in1 = (r_in as i64) * (r_in as i64);
        let out0 = (r_out as i64) * (r_out as i64);
        let out1 = ((r_out + 1) as i64) * ((r_out + 1) as i64);

        for py in y0..y1 {
            let dy = (py - cy) as i64;
            let dy2 = dy * dy;
            for px in x0..x1 {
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
                    self.blend_px(px, py, rgb, a);
                }
            }
        }
    }

    /// Paint pure pitch-black `#000000` over the target region.
    fn clear_black_region(&mut self, rx0: i32, ry0: i32, rx1: i32, ry1: i32) {
        self.fill_rect_alpha(rx0, ry0, rx1 - rx0, ry1 - ry0, 0x000000, 255);
    }

    /// Render the purely non-alphabetic **ZirvOS Tri-Facet Crystal Core Emblem** (`112x112`)
    /// with 4×4 sub-pixel supersampled anti-aliasing floating cleanly on pure `#000000`
    /// (matches the Ring-3 ZirvFlux splash pixel-for-pixel).
    fn draw_emblem(&mut self, cx: i32, cy: i32, is_reboot: bool) {
        let glow_col = if is_reboot { 0xF59E0B } else { 0x0EA5E9 };
        let cols: [u32; 9] = if is_reboot {
            [0xFFFFFF, 0xFEF3C7, 0xFDE68A, 0xF59E0B, 0xFBBF24, 0xD97706, 0xFFFFFF, 0xFDE68A, 0xF59E0B]
        } else {
            [0xFFFFFF, 0xD8F3FF, 0x7DD3FC, 0x0EA5E9, 0x38BDF8, 0x2563EB, 0xFFFFFF, 0xBAE6FD, 0x38BDF8]
        };

        self.draw_radial_glow(cx, cy, 72, glow_col, 36);

        let size = 112i32;
        let x0 = cx - size / 2;
        let y0 = cy - size / 2;
        let bx0 = x0.max(0);
        let by0 = y0.max(0);
        let bx1 = (x0 + size).min(self.w);
        let by1 = (y0 + size).min(self.h);
        let denom = size * 8;

        for py in by0..by1 {
            let ly8 = (py - y0) * 8;
            for px in bx0..bx1 {
                let lx8 = (px - x0) * 8;
                let mut r_sum = 0u32;
                let mut g_sum = 0u32;
                let mut b_sum = 0u32;
                let mut hits = 0u32;

                for sy in [1i32, 3, 5, 7] {
                    let v = ((ly8 + sy) * 1000) / denom;
                    let dy = v - 500;
                    if dy.abs() > 405 {
                        continue;
                    }
                    for sx in [1i32, 3, 5, 7] {
                        let u = ((lx8 + sx) * 1000) / denom;
                        let dx = u - 500;
                        let ax = dx.abs() * 1000;
                        if ax > 348_000 {
                            continue;
                        }
                        let d_tr = 500 * dx + 866 * dy;
                        let d_tl = 500 * dx - 866 * dy;
                        let hex_d = ax.max(d_tr.abs()).max(d_tl.abs());

                        let idx = if hex_d <= 93_500 {
                            if d_tr < 0 && d_tl > 0 {
                                6
                            } else if dx >= 0 {
                                7
                            } else {
                                8
                            }
                        } else if (187_000..=346_400).contains(&hex_d) {
                            if (dy > 0 && ax < 22_000)
                                || ((866 * dx - 500 * dy) > 0 && d_tr.abs() < 22_000)
                                || ((-866 * dx - 500 * dy) > 0 && d_tl.abs() < 22_000)
                            {
                                continue;
                            }
                            if d_tr < 0 && d_tl > 0 {
                                if dx < 0 { 0 } else { 1 }
                            } else if dx > 0 && d_tr > 0 {
                                if 866 * dy < 500 * dx { 2 } else { 3 }
                            } else if 866 * dy < -500 * dx {
                                4
                            } else {
                                5
                            }
                        } else {
                            continue;
                        };

                        let c = cols[idx];
                        r_sum += (c >> 16) & 0xFF;
                        g_sum += (c >> 8) & 0xFF;
                        b_sum += c & 0xFF;
                        hits += 1;
                    }
                }

                if hits == 0 {
                    continue;
                }
                let col = ((r_sum / hits) << 16) | ((g_sum / hits) << 8) | (b_sum / hits);
                let cov = (hits * 255) / 16;
                if cov > 0 {
                    self.blend_px(px, py, col, cov);
                }
            }
        }
    }

    /// Interpolate smoothly along the 36-point circle (`step72` in `0..72`, `5 deg` resolution).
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

    /// Draw the signature **ZirvOS Dual-Orbital Buffer Progress Circle**:
    /// - Precision dark circular track
    /// - Outer progress-filling arc (`0..=100%`)
    /// - Sweeping tapered luminous outer comet arc (clockwise)
    /// - Counter-rotating inner micro-comet (counter-clockwise)
    /// - Breathing diamond prism core
    fn draw_buffer_circle(&mut self, cx: i32, cy: i32, pct: u32, phase: usize, is_reboot: bool) {
        let primary = if is_reboot { 0xF59E0B } else { 0x38BDF8 };
        let deep = if is_reboot { 0xB45309 } else { 0x1D4ED8 };
        let track = 0x141C2B;

        // 1. Subtle outer precision track ring
        self.draw_ring_aa(cx, cy, 20, 22, track, 220);

        // 2. Progress-aware outer fill arc (clockwise from 12 o'clock)
        let fill_steps = ((pct.min(100) as usize) * 72) / 100;
        for s in 0..fill_steps {
            let (px, py) = Self::orbit_pt(cx, cy, 21, s);
            self.fill_circle_aa(px, py, 2, deep, 155);
        }

        // 3. Outer sweeping luminous comet arc (22 smooth 5-degree steps)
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
        // Soft specular bloom on the leading head orb
        let (hx, hy) = Self::orbit_pt(cx, cy, 21, head);
        self.fill_circle_aa(hx, hy, 5, primary, 68);
        self.fill_circle_aa(hx, hy, 2, 0xFFFFFF, 255);

        // 4. Counter-rotating inner micro-orbital whisper (radius = 12)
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

        // 5. Breathing geometric prism diamond at center
        let pulse = match phase % 12 {
            0..=5 => 95 + (phase % 12) as u32 * 26,
            p => 95 + (11 - p) as u32 * 26,
        };
        self.fill_rect_alpha(cx, cy - 3, 1, 7, primary, pulse);
        self.fill_rect_alpha(cx - 1, cy - 2, 3, 5, primary, pulse);
        self.fill_rect_alpha(cx - 2, cy - 1, 5, 3, primary, (pulse * 3) / 4);
        self.fill_rect_alpha(cx - 1, cy - 1, 3, 3, 0xFFFFFF, pulse);
    }

    /// Draw a clean, centered 8x8 monochrome status caption below the orbital spinner so
    /// bare-metal boots without a serial port always show live hardware progress.
    fn draw_centered_text(&mut self, cx: i32, y: i32, text: &str, rgb: u32) {
        let len = text.len().min(64);
        if len == 0 {
            return;
        }
        let total_w = (len as i32) * 8;
        let x0 = cx - total_w / 2;
        for (idx, b) in text.bytes().take(len).enumerate() {
            let glyph = console::glyph_8x8(b);
            let gx_base = x0 + (idx as i32) * 8;
            for (row, &bits) in glyph.iter().enumerate() {
                if bits == 0 {
                    continue;
                }
                let py = y + row as i32;
                for col in 0..8i32 {
                    if (bits & (0x80 >> col)) != 0 {
                        self.blend_px(gx_base + col, py, rgb, 255);
                    }
                }
            }
        }
    }
}

/// Initialize the pitch-black ZirvOS graphical bootsplash (suppressing raw console text over
/// the framebuffer while keeping full COM1 serial logs active).
pub fn init(status: &str) {
    console::set_splash_mode(true);
    let rendered = console::with_backbuffer(|buf, w, h, stride, swap_rb| {
        let mut cv = Canvas {
            buf,
            w: w as i32,
            h: h as i32,
            stride: stride as i32,
            swap_rb,
        };
        let cx = cv.w / 2;
        let cy = cv.h / 2;

        cv.clear_black_region(0, 0, cv.w, cv.h);
        cv.draw_emblem(cx, cy - 42, false);
        cv.draw_buffer_circle(cx, cy + 72, 12, 0, false);
        cv.draw_centered_text(cx, cy + 124, status, 0x64748B);
    });
    if rendered {
        console::flush_full();
    }
}

/// Advance the bootsplash buffer progress circle and status caption with a fast partial VRAM blit.
pub fn update(pct: u32, phase: usize, status: &str, _footer: Option<&str>) {
    let mut dirty = (0u32, 0u32, 0u32, 0u32);

    let ok = console::with_backbuffer(|buf, w, h, stride, swap_rb| {
        let mut cv = Canvas {
            buf,
            w: w as i32,
            h: h as i32,
            stride: stride as i32,
            swap_rb,
        };
        let cx = cv.w / 2;
        let ring_cy = cv.h / 2 + 72;

        let rx0 = (cx - 260).max(0);
        let ry0 = (ring_cy - 40).max(0);
        let rx1 = (cx + 260).min(cv.w);
        let ry1 = (ring_cy + 68).min(cv.h);

        cv.clear_black_region(rx0, ry0, rx1, ry1);
        cv.draw_buffer_circle(cx, ring_cy, pct, phase * 3, false);
        cv.draw_centered_text(cx, ring_cy + 52, status, 0x64748B);
        dirty = (
            rx0 as u32,
            ry0 as u32,
            (rx1 - rx0).max(0) as u32,
            (ry1 - ry0).max(0) as u32,
        );
    });

    if ok && dirty.2 > 0 && dirty.3 > 0 {
        console::flush_rect(dirty.0, dirty.1, dirty.2, dirty.3);
    }
}

/// Render a clean pitch-black shutdown / reboot splash screen right before ACPI poweroff or reset.
pub fn show_power_screen(is_reboot: bool) {
    console::set_splash_mode(true);
    let rendered = console::with_backbuffer(|buf, w, h, stride, swap_rb| {
        let mut cv = Canvas {
            buf,
            w: w as i32,
            h: h as i32,
            stride: stride as i32,
            swap_rb,
        };
        let cx = cv.w / 2;
        let cy = cv.h / 2;

        cv.clear_black_region(0, 0, cv.w, cv.h);
        cv.draw_emblem(cx, cy - 42, is_reboot);
        cv.draw_buffer_circle(cx, cy + 72, 100, 9, is_reboot);
    });
    if rendered {
        console::flush_full();
    }
}
