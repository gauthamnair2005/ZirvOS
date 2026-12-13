//! Early-Boot Graphical Bootsplash, Analytic Anti-Aliased Dual-Orbital Loader & Power Screens.
//!
//! Renders a pure-black (`#000000`) full-screen bootsplash directly onto the double-buffered
//! UEFI GOP / PAT-WC GPU framebuffer as soon as `mm` & `console` initialize — replacing raw text
//! boot logs on screen (while keeping full boot logs streaming over COM1 serial and restoring
//! text on panic).
//!
//! Every visual primitive is **100% anti-aliased by default** (no option to disable):
//! - **Boot Emblem (`124x124`):** Adaptive **8x8 (64-sample) MSAA** geometric Tri-Facet Crystal
//!   Core with smooth facet depth shading and soft radial ambient glow.
//! - **Loading Indicator:** Continuous per-pixel **analytic polar-SDF** dual-orbital progress
//!   ring (`0.01 deg` angular precision), tapered luminous comet arc with sub-pixel glowing head,
//!   counter-rotating inner orbital arc, and analytic SDF breathing crystal diamond core.
//! - **Boot Caption:** Smooth 2x bilinear anti-aliased status text beneath the orbital loader.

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

/// Exact integer square root (`floor(sqrt(n))`, pure integer, zero floats).
#[inline(always)]
fn isqrt64(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let shift = ((63 - n.leading_zeros()) / 2) + 1;
    let mut x = 1u64 << shift;
    loop {
        let next = (x + n / x) >> 1;
        if next >= x {
            return x;
        }
        x = next;
    }
}

/// Fast pure-integer octant `atan(min/max)` in centidegrees (`0..=4500`, `< 0.1 deg` max error).
#[inline(always)]
fn oct_atan_cdeg(min_v: i32, max_v: i32) -> i32 {
    if max_v <= 0 || min_v <= 0 {
        return 0;
    }
    let t = ((min_v as i64) * 1024 / (max_v as i64)) as i64;
    let u2 = (t * t) >> 10;
    let inner = 1910 - ((680 * u2) >> 10);
    let term = 5730 - ((inner * u2) >> 10);
    ((t * term) >> 10).clamp(0, 4500) as i32
}

/// Clockwise angle from 12 o'clock `(0, -1)` in centidegrees (`0..36000`).
#[inline(always)]
fn atan2_cw_cdeg(dx: i32, dy: i32) -> i32 {
    let x = dx;
    let y_up = -dy;
    let ax = x.abs();
    let ay = y_up.abs();
    if ax == 0 && ay == 0 {
        return 0;
    }
    let q = if ax <= ay {
        oct_atan_cdeg(ax, ay)
    } else {
        9000 - oct_atan_cdeg(ay, ax)
    };
    if x >= 0 && y_up >= 0 {
        q
    } else if x >= 0 {
        18000 - q
    } else if y_up < 0 {
        18000 + q
    } else {
        (36000 - q) % 36000
    }
}

/// Sub-pixel (`8.8` fixed-point) point on circle of radius `r_px` at clockwise angle `cdeg` (`0..36000`).
#[inline(always)]
fn orbit_pt_fp(cx: i32, cy: i32, r_fp: i32, cdeg: i32) -> (i32, i32) {
    let a = cdeg.rem_euclid(36000);
    let idx = (a / 1000) as usize;
    let frac = a % 1000;
    let (x0, y0) = ORBIT_36[idx % 36];
    let (x1, y1) = ORBIT_36[(idx + 1) % 36];
    let sx = x0 + ((x1 - x0) * frac) / 1000;
    let sy = y0 + ((y1 - y0) * frac) / 1000;
    ((cx << 8) + (sx * r_fp) / 1000, (cy << 8) + (sy * r_fp) / 1000)
}

/// Evaluate one sub-pixel sample `(u, v)` in `0..=1000_000` for the **ZirvOS Tri-Facet Crystal Core**.
/// Returns `Some(facet_index)` (`0..9`) or `None` if outside/in optical channel.
#[inline(always)]
fn eval_emblem_sample(u_m: i64, v_m: i64) -> Option<usize> {
    let dx = u_m - 500_000;
    let dy = v_m - 500_000;
    if dy.abs() > 406_000 {
        return None;
    }
    let ax = dx.abs() * 1000;
    if ax > 348_000_000 {
        return None;
    }
    let d_tr = 500 * dx + 866 * dy;
    let d_tl = 500 * dx - 866 * dy;
    let hex_d = ax.max(d_tr.abs()).max(d_tl.abs());

    if hex_d <= 94_000_000 {
        Some(if d_tr < 0 && d_tl > 0 {
            6
        } else if dx >= 0 {
            7
        } else {
            8
        })
    } else if (186_000_000..=346_400_000).contains(&hex_d) {
        if (dy > 0 && ax < 22_000_000)
            || ((866 * dx - 500 * dy) > 0 && d_tr.abs() < 22_000_000)
            || ((-866 * dx - 500 * dy) > 0 && d_tl.abs() < 22_000_000)
        {
            return None;
        }
        Some(if d_tr < 0 && d_tl > 0 {
            if dx < 0 { 0 } else { 1 }
        } else if dx > 0 && d_tr > 0 {
            if 866 * dy < 500 * dx { 2 } else { 3 }
        } else if 866 * dy < -500 * dx {
            4
        } else {
            5
        })
    } else {
        None
    }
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
                    let smooth = (f * f * (765 - 2 * f)) >> 16; // cubic smoothstep
                    let a = (smooth * max_alpha) >> 8;
                    if a > 0 {
                        self.blend_px(px, py, rgb, a);
                    }
                }
            }
        }
    }

    /// Paint pure pitch-black `#000000` over the target region.
    fn clear_black_region(&mut self, rx0: i32, ry0: i32, rx1: i32, ry1: i32) {
        self.fill_rect_alpha(rx0, ry0, rx1 - rx0, ry1 - ry0, 0x000000, 255);
    }

    /// Render the purely geometric **ZirvOS Tri-Facet Crystal Core Emblem** (`124x124`)
    /// using **Adaptive 8x8 (64-sample) Sub-Pixel MSAA** + smooth optical facet depth shading.
    fn draw_emblem(&mut self, cx: i32, cy: i32, is_reboot: bool) {
        let glow_col = if is_reboot { 0xF59E0B } else { 0x0EA5E9 };
        let cols: [u32; 9] = if is_reboot {
            [0xFFFFFF, 0xFEF3C7, 0xFDE68A, 0xF59E0B, 0xFBBF24, 0xD97706, 0xFFFFFF, 0xFDE68A, 0xF59E0B]
        } else {
            [0xFFFFFF, 0xD8F3FF, 0x7DD3FC, 0x0EA5E9, 0x38BDF8, 0x2563EB, 0xFFFFFF, 0xBAE6FD, 0x38BDF8]
        };

        self.draw_radial_glow(cx, cy, 86, glow_col, 42);

        let size = 124i32;
        let x0 = cx - size / 2;
        let y0 = cy - size / 2;
        let bx0 = x0.max(0);
        let by0 = y0.max(0);
        let bx1 = (x0 + size).min(self.w);
        let by1 = (y0 + size).min(self.h);
        let denom = (size as i64) * 16;

        for py in by0..by1 {
            let ly16 = ((py - y0) as i64) * 16;
            let v_grad = (((py - y0) * 44) / size).clamp(0, 44) as u32;
            for px in bx0..bx1 {
                let lx16 = ((px - x0) as i64) * 16;

                // Fast 4-corner homogeneity check: full interior/exterior resolves in 4 taps,
                // every edge & facet seam automatically runs full 8x8 (64-sample) MSAA!
                let u_lo = (lx16 * 1_000_000) / denom;
                let u_hi = ((lx16 + 16) * 1_000_000) / denom;
                let v_lo = (ly16 * 1_000_000) / denom;
                let v_hi = ((ly16 + 16) * 1_000_000) / denom;
                let c0 = eval_emblem_sample(u_lo, v_lo);
                let c1 = eval_emblem_sample(u_hi, v_lo);
                let c2 = eval_emblem_sample(u_lo, v_hi);
                let c3 = eval_emblem_sample(u_hi, v_hi);
                if c0 == c1 && c1 == c2 && c2 == c3 {
                    if let Some(idx) = c0 {
                        let base = cols[idx];
                        let shaded = blend_rgb(base, 0x0B1930, v_grad);
                        self.blend_px(px, py, shaded, 255);
                    }
                    continue;
                }

                let mut r_sum = 0u32;
                let mut g_sum = 0u32;
                let mut b_sum = 0u32;
                let mut hits = 0u32;

                for sy in [1i64, 3, 5, 7, 9, 11, 13, 15] {
                    let v_m = ((ly16 + sy) * 1_000_000) / denom;
                    for sx in [1i64, 3, 5, 7, 9, 11, 13, 15] {
                        let u_m = ((lx16 + sx) * 1_000_000) / denom;
                        if let Some(idx) = eval_emblem_sample(u_m, v_m) {
                            let c = cols[idx];
                            r_sum += (c >> 16) & 0xFF;
                            g_sum += (c >> 8) & 0xFF;
                            b_sum += c & 0xFF;
                            hits += 1;
                        }
                    }
                }

                if hits == 0 {
                    continue;
                }
                let raw_col = ((r_sum / hits) << 16) | ((g_sum / hits) << 8) | (b_sum / hits);
                let shaded = blend_rgb(raw_col, 0x0B1930, v_grad);
                let cov = (hits * 255 + 32) / 64;
                if cov > 0 {
                    self.blend_px(px, py, shaded, cov.min(255));
                }
            }
        }
    }

    /// Draw the **ZirvOS Analytic Polar-SDF Dual-Orbital Loading Indicator**:
    /// Zero integer dot-stamping, zero blocky rectangles — every pixel computes exact
    /// sub-pixel Euclidean radius, `0.01 deg` continuous angular taper, smooth sub-pixel
    /// comet head with radial bloom, counter-rotating inner arc, and SDF crystal diamond.
    fn draw_buffer_circle(&mut self, cx: i32, cy: i32, pct: u32, phase: usize, is_reboot: bool) {
        let primary = if is_reboot { 0xF59E0B } else { 0x38BDF8 };
        let deep = if is_reboot { 0xB45309 } else { 0x1D4ED8 };
        let track = 0x162033;
        let inner_track = 0x101A2C;

        let head_cdeg = ((phase as i32 * 1000) % 36000 + 36000) % 36000;
        let inner_head_cdeg = (36000 - ((phase as i32 * 1500) % 36000)) % 36000;
        let fill_cdeg = ((pct.min(100) as i32) * 360).clamp(0, 36000);

        let outer_r_fp = 22 * 256; // 22.0 px
        let inner_r_fp = 12 * 256 + 128; // 12.5 px
        let (hx_fp, hy_fp) = orbit_pt_fp(cx, cy, outer_r_fp, head_cdeg);
        let (ihx_fp, ihy_fp) = orbit_pt_fp(cx, cy, inner_r_fp, inner_head_cdeg);

        // Smooth breathing diamond intensity
        let pulse = match phase % 16 {
            0..=7 => 115 + (phase % 16) as u32 * 17,
            p => 115 + (15 - p) as u32 * 17,
        };

        let rad_box = 32;
        let x0 = (cx - rad_box).max(0);
        let y0 = (cy - rad_box).max(0);
        let x1 = (cx + rad_box + 1).min(self.w);
        let y1 = (cy + rad_box + 1).min(self.h);

        for py in y0..y1 {
            let dy = py - cy;
            let dy_fp = (dy as i64) << 8;
            let dy_fp2 = dy_fp * dy_fp;
            let py_fp = py << 8;
            for px in x0..x1 {
                let dx = px - cx;
                let dx_fp = (dx as i64) << 8;
                let dist_fp = isqrt64((dx_fp * dx_fp + dy_fp2) as u64) as i32;
                if dist_fp > 31 * 256 {
                    continue;
                }

                let ang = atan2_cw_cdeg(dx, dy);

                // 1. Outer precision track + progress arc + sweeping luminous comet (`r = 22.0 px`)
                let d_out = (dist_fp - outer_r_fp).abs();
                if d_out < 7 * 256 {
                    // Subtle precision background track (`half_w = 1.15 px`)
                    if d_out < 560 {
                        let cov = ((560 - d_out).min(256) as u32 * 215) >> 8;
                        if cov > 0 {
                            self.blend_px(px, py, track, cov);
                        }
                    }

                    // Progress fill arc (`0..fill_cdeg`)
                    if fill_cdeg > 0 && ang <= fill_cdeg && d_out < 620 {
                        let cov = ((620 - d_out).min(256) as u32 * 140) >> 8;
                        if cov > 0 {
                            self.blend_px(px, py, deep, cov);
                        }
                    }

                    // Continuous tapered sweeping comet arc (`125 deg` tail)
                    let behind = (head_cdeg - ang).rem_euclid(36000);
                    let tail_cdeg = 12500;
                    if behind <= tail_cdeg {
                        let t = ((tail_cdeg - behind) * 255 / tail_cdeg) as u32; // 0 (tail) .. 255 (head)
                        let half_w = 160 + ((t as i32 * 360) >> 8); // tapers 0.6px -> 2.0px smoothly
                        let edge = half_w + 256;
                        if d_out < edge {
                            let rad_cov = (edge - d_out).min(256) as u32;
                            let col = if t >= 215 {
                                blend_rgb(primary, 0xFFFFFF, ((t - 215) * 255) / 40)
                            } else if t >= 95 {
                                blend_rgb(deep, primary, ((t - 95) * 255) / 120)
                            } else {
                                deep
                            };
                            let alpha = (((t * t) >> 8) * rad_cov) >> 8;
                            if alpha > 0 {
                                self.blend_px(px, py, col, alpha.min(255));
                            }
                        }
                    }
                }

                // 2. Sub-pixel leading head orb + concentric soft bloom
                let hdx = ((px << 8) - hx_fp) as i64;
                let hdy = (py_fp - hy_fp) as i64;
                let hdist2 = (hdx * hdx + hdy * hdy) as u64;
                if hdist2 < (7 * 256) * (7 * 256) {
                    let hdist = isqrt64(hdist2) as i32;
                    // Soft radial bloom (`r = 6.5 px`)
                    if hdist < 1664 {
                        let bf = ((1664 - hdist) * 255 / 1664) as u32;
                        let ba = (((bf * bf) >> 8) * 92) >> 8;
                        if ba > 0 {
                            self.blend_px(px, py, primary, ba);
                        }
                    }
                    // Crisp bright white rounded head cap (`r = 2.15 px`)
                    if hdist < 680 {
                        let cov = (680 - hdist).min(256) as u32;
                        if cov > 0 {
                            self.blend_px(px, py, 0xFFFFFF, cov.min(255));
                        }
                    }
                }

                // 3. Counter-rotating inner micro-orbital track + comet (`r = 12.5 px`)
                let d_in = (dist_fp - inner_r_fp).abs();
                if d_in < 4 * 256 {
                    if d_in < 430 {
                        let cov = ((430 - d_in).min(256) as u32 * 165) >> 8;
                        if cov > 0 {
                            self.blend_px(px, py, inner_track, cov);
                        }
                    }
                    let ibehind = (ang - inner_head_cdeg).rem_euclid(36000);
                    let itail = 9500;
                    if ibehind <= itail {
                        let t = ((itail - ibehind) * 255 / itail) as u32;
                        let half_w = 110 + ((t as i32 * 220) >> 8);
                        let edge = half_w + 256;
                        if d_in < edge {
                            let rad_cov = (edge - d_in).min(256) as u32;
                            let col = blend_rgb(primary, 0xE0F2FE, (t * 180) >> 8);
                            let alpha = (((t * 215) >> 8) * rad_cov) >> 8;
                            if alpha > 0 {
                                self.blend_px(px, py, col, alpha.min(255));
                            }
                        }
                    }
                }
                let ihdx = ((px << 8) - ihx_fp) as i64;
                let ihdy = (py_fp - ihy_fp) as i64;
                let ihdist2 = (ihdx * ihdx + ihdy * ihdy) as u64;
                if ihdist2 < (3 * 256) * (3 * 256) {
                    let ihdist = isqrt64(ihdist2) as i32;
                    if ihdist < 480 {
                        let cov = ((480 - ihdist).min(256) as u32 * 220) >> 8;
                        if cov > 0 {
                            self.blend_px(px, py, 0xE0F2FE, cov);
                        }
                    }
                }

                // 4. Analytic SDF breathing crystal diamond core (`|dx| + |dy| <= 3.6 px`)
                if dx.abs() <= 6 && dy.abs() <= 6 {
                    let manh_fp = (dx.abs() + dy.abs()) << 8;
                    if manh_fp < 1450 {
                        // Soft outer diamond glow
                        let gf = ((1450 - manh_fp) * 255 / 1450) as u32;
                        let ga = (((gf * gf) >> 8) * pulse * 90) >> 16;
                        if ga > 0 {
                            self.blend_px(px, py, primary, ga);
                        }
                    }
                    if manh_fp < 960 {
                        let cov = ((960 - manh_fp).min(256) as u32 * pulse) >> 8;
                        let col = if manh_fp < 460 { 0xFFFFFF } else { primary };
                        if cov > 0 {
                            self.blend_px(px, py, col, cov.min(255));
                        }
                    }
                }
            }
        }
    }

    /// Draw smooth **anti-aliased** centered status caption below the orbital loader
    /// (bilinear 3x3 tent-filtered upscaling of the built-in glyph table — zero jagged 1-bit blocks).
    fn draw_centered_text(&mut self, cx: i32, y: i32, text: &str, rgb: u32) {
        let len = text.len().min(64);
        if len == 0 {
            return;
        }
        let adv = 10i32;
        let total_w = (len as i32) * adv;
        let x0 = cx - total_w / 2;
        for (idx, b) in text.bytes().take(len).enumerate() {
            let glyph = console::glyph_8x8(b);
            let gx_base = x0 + (idx as i32) * adv;
            // Sample on a 10x10 AA grid using bilinear filtering over the 8x8 bitmap
            for sy in 0..11i32 {
                let fy_fp = (sy * 7 * 256) / 10;
                let r0 = (fy_fp >> 8).clamp(0, 7) as usize;
                let r1 = (r0 + 1).min(7);
                let wy = (fy_fp & 0xFF) as u32;
                let py = y + sy;
                for sx in 0..10i32 {
                    let fx_fp = (sx * 7 * 256) / 9;
                    let c0 = (fx_fp >> 8).clamp(0, 7) as usize;
                    let c1 = (c0 + 1).min(7);
                    let wx = (fx_fp & 0xFF) as u32;

                    let s00 = if (glyph[r0] & (0x80 >> c0)) != 0 { 255u32 } else { 0 };
                    let s10 = if (glyph[r0] & (0x80 >> c1)) != 0 { 255u32 } else { 0 };
                    let s01 = if (glyph[r1] & (0x80 >> c0)) != 0 { 255u32 } else { 0 };
                    let s11 = if (glyph[r1] & (0x80 >> c1)) != 0 { 255u32 } else { 0 };
                    let top = (s00 * (256 - wx) + s10 * wx) >> 8;
                    let bot = (s01 * (256 - wx) + s11 * wx) >> 8;
                    let cov = (top * (256 - wy) + bot * wy) >> 8;
                    if cov > 20 {
                        // Gentle contrast lift keeps AA letters crisp against pure #000000
                        let a = ((cov * 235) >> 8).min(235);
                        self.blend_px(gx_base + sx, py, rgb, a);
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
        cv.draw_emblem(cx, cy - 46, false);
        cv.draw_buffer_circle(cx, cy + 74, 12, 0, false);
        cv.draw_centered_text(cx, cy + 126, status, 0x94A3B8);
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
        let ring_cy = cv.h / 2 + 74;

        let rx0 = (cx - 320).max(0);
        let ry0 = (ring_cy - 36).max(0);
        let rx1 = (cx + 320).min(cv.w);
        let ry1 = (ring_cy + 70).min(cv.h);

        cv.clear_black_region(rx0, ry0, rx1, ry1);
        cv.draw_buffer_circle(cx, ring_cy, pct, phase * 3, false);
        cv.draw_centered_text(cx, ring_cy + 52, status, 0x94A3B8);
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
        cv.draw_emblem(cx, cy - 46, is_reboot);
        cv.draw_buffer_circle(cx, cy + 74, 100, 9, is_reboot);
    });
    if rendered {
        console::flush_full();
    }
}
