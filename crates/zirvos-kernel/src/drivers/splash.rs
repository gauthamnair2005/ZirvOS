//! Early-Boot Graphical Bootsplash, Loading Icon & Power State Screens for ZirvOS.
//!
//! Renders a crisp, double-buffered full-screen bootsplash directly onto the UEFI GOP
//! framebuffer as soon as `mm` & `console` initialize — replacing raw text boot logs on
//! screen (while keeping full boot logs streaming over COM1 serial and restoring text on
//! panic). Uses pre-rasterized anti-aliased **Inter** font atlases, an original geometric
//! **ZirvOS** emblem, a 12-dot orbital loading icon, and a glossy progress bar.

use crate::drivers::console;

static FONT_UI_28: &[u8] = include_bytes!("../../../../assets/generated/font_ui_28.bin");
static FONT_UI_15: &[u8] = include_bytes!("../../../../assets/generated/font_ui_15.bin");

#[derive(Clone, Copy)]
struct SplashFont<'a> {
    data: &'a [u8],
    cell_w: usize,
    cell_h: usize,
    first_char: usize,
    glyph_count: usize,
}

impl<'a> SplashFont<'a> {
    fn parse(data: &'a [u8]) -> Self {
        Self {
            data,
            cell_w: u16::from_le_bytes([data[4], data[5]]) as usize,
            cell_h: u16::from_le_bytes([data[6], data[7]]) as usize,
            first_char: u16::from_le_bytes([data[8], data[9]]) as usize,
            glyph_count: u16::from_le_bytes([data[10], data[11]]) as usize,
        }
    }

    #[inline]
    fn advance(&self, ch: u8) -> i32 {
        let idx = (ch as usize).saturating_sub(self.first_char);
        if idx < self.glyph_count {
            self.data[16 + idx] as i32
        } else {
            (self.cell_w / 2).max(4) as i32
        }
    }

    #[inline]
    fn glyph_alpha(&self, ch: u8) -> Option<&'a [u8]> {
        let idx = (ch as usize).checked_sub(self.first_char)?;
        if idx >= self.glyph_count {
            return None;
        }
        let stride = self.cell_w * self.cell_h;
        let start = 16 + self.glyph_count + idx * stride;
        self.data.get(start..start + stride)
    }

    fn measure(&self, text: &str) -> i32 {
        let mut total = 0i32;
        for b in text.bytes() {
            total += self.advance(b);
        }
        total
    }
}

/// 12-point unit circle lookup table scaled by 1000 (`(cos, sin) * 1000`) for orbital loading ring.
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

    fn fill_rounded_rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32, alpha: u32) {
        if w < 6 || h < 6 {
            self.fill_rect_alpha(x, y, w, h, rgb, alpha);
            return;
        }
        self.fill_rect_alpha(x + 2, y, w - 4, 1, rgb, alpha);
        self.fill_rect_alpha(x + 1, y + 1, w - 2, 1, rgb, alpha);
        self.fill_rect_alpha(x, y + 2, w, h - 4, rgb, alpha);
        self.fill_rect_alpha(x + 1, y + h - 2, w - 2, 1, rgb, alpha);
        self.fill_rect_alpha(x + 2, y + h - 1, w - 4, 1, rgb, alpha);
    }

    /// Draw an anti-aliased filled disc centered at `(cx, cy)` with radius `r`.
    fn fill_circle_aa(&mut self, cx: i32, cy: i32, r: i32, rgb: u32, alpha: u32) {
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
    #[allow(dead_code)]
    fn draw_ring_aa(&mut self, cx: i32, cy: i32, r_in: i32, r_out: i32, rgb: u32, alpha: u32) {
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

    fn draw_text_centered(&mut self, font: &SplashFont<'_>, cx: i32, y: i32, text: &str, rgb: u32) {
        let tw = font.measure(text);
        let mut x = cx - tw / 2;
        for b in text.bytes() {
            let adv = font.advance(b);
            if let Some(alpha_map) = font.glyph_alpha(b) {
                for gy in 0..font.cell_h {
                    let py = y + gy as i32;
                    if py < 0 || py >= self.h {
                        continue;
                    }
                    let row = gy * font.cell_w;
                    for gx in 0..font.cell_w {
                        let a = alpha_map[row + gx] as u32;
                        if a > 0 {
                            self.blend_px(x + gx as i32, py, rgb, a);
                        }
                    }
                }
            }
            x += adv;
        }
    }

    /// Paint a calm, executive alabaster-platinum architectural vertical gradient backdrop.
    fn draw_backdrop_region(&mut self, rx0: i32, ry0: i32, rx1: i32, ry1: i32) {
        let x0 = rx0.max(0);
        let y0 = ry0.max(0);
        let x1 = rx1.min(self.w);
        let y1 = ry1.min(self.h);
        let h = self.h.max(1);
        for py in y0..y1 {
            let t = (py * 255) / h;
            // Refined Executive Light canvas: #F8FAFC top -> #E9EEF5 bottom
            let r = 248u32.saturating_sub(((t * 15) >> 8) as u32);
            let g = 250u32.saturating_sub(((t * 12) >> 8) as u32);
            let b = 252u32.saturating_sub(((t * 7) >> 8) as u32);
            let enc = encode((r << 16) | (g << 8) | b, self.swap_rb);
            let start = (py * self.stride + x0) as usize;
            let end = (py * self.stride + x1) as usize;
            if end <= self.buf.len() {
                self.buf[start..end].fill(enc);
            }
        }
    }

    /// Draw a clean rounded square with subtle radius for the ZirvOS Architectural Monogram.
    fn fill_squircle(&mut self, x: i32, y: i32, s: i32, r: i32, rgb: u32, alpha: u32) {
        let rad = r.clamp(0, s / 2);
        let r2 = (rad as i64) * (rad as i64);
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + s).min(self.w);
        let y1 = (y + s).min(self.h);
        for py in y0..y1 {
            let ly = py - y;
            let dy = if ly < rad {
                rad - ly
            } else if ly >= s - rad {
                ly - (s - 1 - rad)
            } else {
                0
            };
            let dy2 = (dy as i64) * (dy as i64);
            for px in x0..x1 {
                let lx = px - x;
                let dx = if lx < rad {
                    rad - lx
                } else if lx >= s - rad {
                    lx - (s - 1 - rad)
                } else {
                    0
                };
                if dx == 0 && dy == 0 {
                    self.blend_px(px, py, rgb, alpha);
                } else {
                    let d2 = (dx as i64) * (dx as i64) + dy2;
                    if d2 <= r2 {
                        self.blend_px(px, py, rgb, alpha);
                    } else if d2 <= r2 + (rad as i64) * 2 {
                        let span = ((rad as i64) * 2).max(1);
                        let cov = (((r2 + span - d2) * 255) / span) as u32;
                        self.blend_px(px, py, rgb, (cov * alpha) >> 8);
                    }
                }
            }
        }
    }

    /// Render the revamped **ZirvOS Architectural Monogram** (Executive Navy squircle with
    /// Swiss-precision layered 'Z' ribbon and atomic capability keystone).
    fn draw_emblem(&mut self, cx: i32, cy: i32, accent: u32) {
        let size = 84;
        let x = cx - size / 2;
        let y = cy - size / 2;
        let rad = 18;

        // Subtle crisp architectural drop shadow (no neon bloom)
        self.fill_squircle(x, y + 4, size, rad, 0x0F172A, 22);
        self.fill_squircle(x, y + 2, size, rad, 0x0F172A, 18);

        // Executive Deep Navy architectural container (#0F294A)
        self.fill_squircle(x, y, size, rad, 0x0F294A, 255);
        // Subtle refined upper directional lighting band
        self.fill_rect_alpha(x + rad, y + 1, size - rad * 2, 1, 0x3B6EA8, 120);
        // Subtle bottom inner trim
        self.fill_rect_alpha(x + rad, y + size - 2, size - rad * 2, 1, 0x08172B, 140);

        // 1. Upper horizontal precision bar (crisp white — Userspace clarity)
        self.fill_rounded_rect(cx - 22, cy - 22, 44, 8, 0xFFFFFF, 255);

        // 2. Clean parallel diagonal structural beam (top-right -> bottom-left)
        let steps = 28i32;
        for step in 0..steps {
            let py = cy - 15 + step;
            let px = cx + 11 - (step * 33) / steps;
            self.fill_rect_alpha(px, py, 10, 2, 0xE2E8F0, 250);
        }

        // 3. Lower foundation bar (Executive Cobalt — Zirvium Kernel & ZirvFS)
        let base_col = if accent == 0xB45309 { 0xF59E0B } else { 0x3B82F6 };
        self.fill_rounded_rect(cx - 22, cy + 14, 44, 8, base_col, 255);

        // 4. Precision atomic capability keystone dot (middle-right negative space)
        self.fill_rounded_rect(cx + 15, cy + 2, 7, 7, 0x60A5FA, 255);
    }

    /// Draw a calm 12-dot orbital loading indicator centered at `(cx, cy)`.
    fn draw_loading_spinner(&mut self, cx: i32, cy: i32, phase: usize, accent: u32) {
        let orbit_r = 20i32;
        for i in 0..12usize {
            let (ox, oy) = ORBIT_12[i];
            let dx = cx + (ox * orbit_r) / 1000;
            let dy = cy + (oy * orbit_r) / 1000;
            let dist = (phase + 12 - i) % 12;
            let (dot_r, col, alpha) = match dist {
                0 => (3, 0x0F294A, 255),
                1 => (3, accent, 230),
                2 => (3, accent, 185),
                3 => (2, accent, 145),
                4 => (2, 0x64748B, 110),
                5 => (2, 0x94A3B8, 85),
                _ => (2, 0xCBD5E1, 130),
            };
            self.fill_circle_aa(dx, dy, dot_r, col, alpha);
        }
    }

    /// Draw a crisp executive progress bar.
    fn draw_progress(&mut self, cx: i32, y: i32, bar_w: i32, pct: u32, accent: u32) {
        let x = cx - bar_w / 2;
        let h = 6;
        self.fill_rounded_rect(x, y, bar_w, h, 0xDCE3EE, 255);
        let fill_w = ((bar_w as u64) * (pct.min(100) as u64) / 100) as i32;
        if fill_w > 0 {
            self.fill_rounded_rect(x, y, fill_w, h, accent, 255);
        }
    }
}

/// Initialize the full-screen ZirvOS graphical bootsplash (suppressing raw console text over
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
        let cy = cv.h / 2 - 44;

        cv.draw_backdrop_region(0, 0, cv.w, cv.h);
        cv.draw_emblem(cx, cy - 58, 0x1D4ED8);

        let f28 = SplashFont::parse(FONT_UI_28);
        let f15 = SplashFont::parse(FONT_UI_15);
        cv.draw_text_centered(&f28, cx, cy + 8, "ZirvOS", 0x0F172A);
        cv.draw_loading_spinner(cx, cy + 88, 0, 0x1D4ED8);
        cv.draw_progress(cx, cy + 132, 280, 14, 0x1D4ED8);
        cv.draw_text_centered(&f15, cx, cy + 154, status, 0x475569);
    });
    if rendered {
        console::flush_full();
    }
}

/// Advance the bootsplash loading spinner, progress bar, and status line with a
/// fast partial VRAM blit (no full-screen redraw!).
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
        let cy = cv.h / 2 - 44;
        let f15 = SplashFont::parse(FONT_UI_15);

        let rx0 = (cx - 240).max(0);
        let ry0 = (cy + 58).max(0);
        let rx1 = (cx + 240).min(cv.w);
        let ry1 = (cy + 190).min(cv.h);

        cv.draw_backdrop_region(rx0, ry0, rx1, ry1);
        cv.draw_loading_spinner(cx, cy + 88, phase, 0x1D4ED8);
        cv.draw_progress(cx, cy + 132, 280, pct, 0x1D4ED8);
        cv.draw_text_centered(&f15, cx, cy + 154, status, 0x475569);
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

/// Render a clean full-screen shutdown / reboot splash screen right before ACPI poweroff or reset.
pub fn show_power_screen(is_reboot: bool) {
    console::set_splash_mode(true);
    let accent = if is_reboot { 0xB45309 } else { 0x1D4ED8 };
    let msg = if is_reboot {
        "Restarting..."
    } else {
        "Shutting down..."
    };
    let rendered = console::with_backbuffer(|buf, w, h, stride, swap_rb| {
        let mut cv = Canvas {
            buf,
            w: w as i32,
            h: h as i32,
            stride: stride as i32,
            swap_rb,
        };
        let cx = cv.w / 2;
        let cy = cv.h / 2 - 20;
        let f28 = SplashFont::parse(FONT_UI_28);
        let f15 = SplashFont::parse(FONT_UI_15);

        cv.draw_backdrop_region(0, 0, cv.w, cv.h);
        cv.draw_emblem(cx, cy - 58, accent);
        cv.draw_text_centered(&f28, cx, cy + 8, "ZirvOS", 0x0F172A);
        cv.draw_loading_spinner(cx, cy + 76, 3, accent);
        cv.draw_text_centered(&f15, cx, cy + 118, msg, 0x475569);
    });
    if rendered {
        console::flush_full();
    }
}
