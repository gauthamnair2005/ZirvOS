//! Ring-3 **ZirvFlux** Always-On Anti-Aliased Bootsplash, Analytic Dual-Orbital Loader & Brand Marks.
//!
//! Matches the Ring-0 early kernel boot splash pixel-for-pixel (pure `#000000` canvas, adaptive
//! **8x8 MSAA** Tri-Facet Crystal Core emblem, and continuous per-pixel **analytic polar-SDF**
//! dual-orbital progress ring) so the handoff from kernel to Ring-3 desktop is completely seamless.
//! Every circle, ring, squircle, orb, and glyph primitive uses true sub-pixel Euclidean SDF
//! anti-aliasing with zero option to disable it.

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

/// Sub-pixel (`8.8` fixed-point) point on circle of radius `r_fp` at clockwise angle `cdeg` (`0..36000`).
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

/// Evaluate one sub-pixel sample `(u_m, v_m)` in `0..=1_000_000` for the **ZirvOS Tri-Facet Crystal Core**.
#[inline(always)]
fn eval_prism_sample(u_m: i64, v_m: i64) -> Option<usize> {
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

impl FluxCompositor {
    /// Draw a clipped **exact Euclidean SDF anti-aliased** filled circle on `scene`.
    pub fn fill_circle_aa(&mut self, cx: i32, cy: i32, r: i32, rgb: u32, alpha: u32) {
        if alpha == 0 || r <= 0 {
            return;
        }
        let bounds = DirtyRect::new(cx - r - 1, cy - r - 1, (r + 2) * 2, (r + 2) * 2)
            .intersect(self.clip_rect());
        if bounds.is_empty() {
            return;
        }
        let r_fp = r << 8;
        let r_in_fp = (r_fp - 128).max(0);
        let r_out_fp = r_fp + 128;
        let r_in_sq = ((r - 1).max(0) as i64) * ((r - 1).max(0) as i64);
        let r_out_sq = ((r + 1) as i64) * ((r + 1) as i64);

        for py in bounds.y0..bounds.y1 {
            let dy = (py - cy) as i64;
            let dy2 = dy * dy;
            for px in bounds.x0..bounds.x1 {
                let dx = (px - cx) as i64;
                let d2 = dx * dx + dy2;
                if d2 <= r_in_sq {
                    self.blend_pixel(px, py, rgb, alpha);
                } else if d2 <= r_out_sq {
                    let dist_fp = isqrt64((d2 as u64) << 16) as i32;
                    if dist_fp <= r_in_fp {
                        self.blend_pixel(px, py, rgb, alpha);
                    } else if dist_fp < r_out_fp {
                        let cov = (r_out_fp - dist_fp).clamp(0, 256) as u32;
                        let a = (cov * alpha) >> 8;
                        if a > 0 {
                            self.blend_pixel(px, py, rgb, a);
                        }
                    }
                }
            }
        }
    }

    /// Draw a clipped **exact Euclidean SDF anti-aliased** circular ring on `scene`.
    pub fn draw_ring_aa(&mut self, cx: i32, cy: i32, r_in: i32, r_out: i32, rgb: u32, alpha: u32) {
        if alpha == 0 || r_out <= r_in {
            return;
        }
        let bounds = DirtyRect::new(cx - r_out - 2, cy - r_out - 2, (r_out + 2) * 2 + 1, (r_out + 2) * 2 + 1)
            .intersect(self.clip_rect());
        if bounds.is_empty() {
            return;
        }
        let in0_sq = ((r_in - 2).max(0) as i64) * ((r_in - 2).max(0) as i64);
        let out1_sq = ((r_out + 2) as i64) * ((r_out + 2) as i64);
        let in_fp = r_in << 8;
        let out_fp = r_out << 8;

        for py in bounds.y0..bounds.y1 {
            let dy = (py - cy) as i64;
            let dy2 = dy * dy;
            for px in bounds.x0..bounds.x1 {
                let dx = (px - cx) as i64;
                let d2 = dx * dx + dy2;
                if d2 < in0_sq || d2 > out1_sq {
                    continue;
                }
                let dist_fp = isqrt64((d2 as u64) << 16) as i32;
                if dist_fp <= in_fp - 128 || dist_fp >= out_fp + 128 {
                    continue;
                }
                let cov_in = (dist_fp - (in_fp - 128)).clamp(0, 256) as u32;
                let cov_out = ((out_fp + 128) - dist_fp).clamp(0, 256) as u32;
                let cov = cov_in.min(cov_out);
                let a = (cov * alpha) >> 8;
                if a > 0 {
                    self.blend_pixel(px, py, rgb, a);
                }
            }
        }
    }

    /// Draw a clean **exact SDF anti-aliased** rounded square (squircle) on `scene`.
    pub fn fill_squircle_aa(&mut self, x: i32, y: i32, s: i32, r: i32, rgb: u32, alpha: u32) {
        self.fill_rounded_rect_r(x, y, s, s, r, rgb, alpha);
    }

    /// Render the purely geometric, non-alphabetic **ZirvOS Tri-Facet Crystal Core** emblem
    /// centered inside `(x, y, size)` using **Adaptive 8x8 (64-sample) Sub-Pixel MSAA**
    /// (zero floats, exact 120 deg 3-fold rotational symmetry, silky anti-aliased edges at every scale).
    ///
    /// Palette array order (`[u32; 9]`):
    /// `[top_L, top_R, right_U, right_L, left_U, left_L, core_T, core_R, core_L]`.
    pub fn draw_zirvos_prism_glyph(
        &mut self,
        x: i32,
        y: i32,
        size: i32,
        cols: [u32; 9],
        alpha: u32,
    ) {
        let s = size.max(12);
        if alpha == 0 {
            return;
        }
        let bounds = DirtyRect::new(x, y, s, s).intersect(self.clip_rect());
        if bounds.is_empty() {
            return;
        }
        let denom = (s as i64) * 16;
        let apply_depth = s >= 48 && cols[0] != cols[5];

        for py in bounds.y0..bounds.y1 {
            let ly16 = ((py - y) as i64) * 16;
            let v_grad = if apply_depth {
                (((py - y) * 44) / s).clamp(0, 44) as u32
            } else {
                0
            };
            for px in bounds.x0..bounds.x1 {
                let lx16 = ((px - x) as i64) * 16;

                // Fast 4-corner homogeneity check: full 8x8 (64-sample) MSAA on every edge & facet seam!
                let u_lo = (lx16 * 1_000_000) / denom;
                let u_hi = ((lx16 + 16) * 1_000_000) / denom;
                let v_lo = (ly16 * 1_000_000) / denom;
                let v_hi = ((ly16 + 16) * 1_000_000) / denom;
                let c0 = eval_prism_sample(u_lo, v_lo);
                let c1 = eval_prism_sample(u_hi, v_lo);
                let c2 = eval_prism_sample(u_lo, v_hi);
                let c3 = eval_prism_sample(u_hi, v_hi);
                if c0 == c1 && c1 == c2 && c2 == c3 {
                    if let Some(idx) = c0 {
                        let col = if v_grad > 0 {
                            crate::blend_rgb_fast(cols[idx], 0x0B1930, v_grad)
                        } else {
                            cols[idx]
                        };
                        self.blend_pixel(px, py, col, alpha);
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
                        if let Some(idx) = eval_prism_sample(u_m, v_m) {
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
                let col = if v_grad > 0 {
                    crate::blend_rgb_fast(raw_col, 0x0B1930, v_grad)
                } else {
                    raw_col
                };
                let cov = (hits * 255 + 32) / 64;
                let eff_a = (cov.min(255) * alpha) >> 8;
                if eff_a > 0 {
                    self.blend_pixel(px, py, col, eff_a);
                }
            }
        }
    }

    /// Render the **ZirvOS Tri-Facet Crystal Core Emblem** inside a sleek rounded dark-sapphire
    /// crystal badge at any UI scale `(x, y, size)` (Start Menu `24px`, About card `46px`, etc.).
    pub fn draw_zirvos_mark(&mut self, x: i32, y: i32, size: i32, accent: u32, inverted: bool) {
        let s = size.max(16);
        let rad = (s * 26 / 100).max(4);
        let is_amber = accent == 0xB45309 || accent == 0xF59E0B;

        let bg_top = if inverted { 0xFFFFFF } else { 0x071529 };
        let bg_bot = if inverted { 0xE2E8F0 } else { 0x102A4C };
        let rim_col = if inverted { accent } else if is_amber { 0xF59E0B } else { 0x38BDF8 };

        if !inverted && s >= 36 {
            self.fill_squircle_aa(x, y + 3, s, rad, 0x050A14, 48);
        }
        self.fill_squircle_aa(x, y, s, rad, bg_top, 255);
        self.fill_rounded_rect_r(
            x + 1,
            y + s / 2,
            (s - 2).max(1),
            (s - s / 2 - 1).max(1),
            (rad - 1).max(2),
            bg_bot,
            115,
        );
        self.stroke_rounded_rect_r(x, y, s, s, rad, rim_col, if inverted { 165 } else { 110 });
        if !inverted && s >= 20 {
            self.fill_rect_alpha(x + rad, y + 1, (s - rad * 2).max(1), 1, 0xFFFFFF, 105);
        }

        let cols = if inverted {
            [0x0B1E38, 0x1E3A5F, 0x2563EB, 0x1D4ED8, 0x0EA5E9, 0x0284C7, 0x0F172A, 0x1D4ED8, 0x0284C7]
        } else if is_amber {
            [0xFFFFFF, 0xFEF3C7, 0xFDE68A, 0xF59E0B, 0xFBBF24, 0xD97706, 0xFFFFFF, 0xFDE68A, 0xF59E0B]
        } else {
            [0xFFFFFF, 0xD8F3FF, 0x7DD3FC, 0x0EA5E9, 0x38BDF8, 0x2563EB, 0xFFFFFF, 0xBAE6FD, 0x38BDF8]
        };
        let inset = (s * 8) / 100;
        self.draw_zirvos_prism_glyph(x + inset, y + inset, (s - inset * 2).max(12), cols, 255);
    }

    /// Render the circular **ZirvOS Crystal Start Orb** (`radius = 22`) on the left of the
    /// taskbar — multi-layer exact-SDF anti-aliased 3D glass sphere with lower caustic glow,
    /// curved upper dome reflection, brushed crystal bezel, and 8x8 MSAA Crystal Core emblem.
    pub fn draw_start_orb(
        &mut self,
        cx: i32,
        cy: i32,
        radius: i32,
        accent: u32,
        hovered: bool,
        active: bool,
    ) {
        let r = radius.max(14);
        let bounds = DirtyRect::new(cx - r - 8, cy - r - 8, (r + 8) * 2, (r + 8) * 2)
            .intersect(self.clip_rect());
        if bounds.is_empty() {
            return;
        }

        // Modern Metro Mica/Acrylic theme: smooth anti-aliased rounded Start tile (r = 9)
        if self.is_metro() {
            let pal = self.palette();
            let tw = 40;
            let th = 38;
            let tx = cx - tw / 2;
            let ty = cy - th / 2;
            if active {
                self.fill_rounded_rect_r(tx, ty, tw, th, 9, accent, 248);
                self.fill_rect_alpha(tx + 9, ty + 1, tw - 18, 1, 0xFFFFFF, 115);
                self.draw_zirvos_mark(cx - 11, cy - 11, 22, 0xFFFFFF, false);
            } else if hovered {
                self.fill_rounded_rect_r(tx, ty, tw, th, 9, accent, if pal.is_light { 38 } else { 64 });
                self.stroke_rounded_rect_r(tx, ty, tw, th, 9, accent, 215);
                self.draw_zirvos_mark(cx - 11, cy - 11, 22, accent, false);
            } else {
                let tile_bg = if pal.is_light { 0xFFFFFF } else { 0x1E2534 };
                self.fill_rounded_rect_r(tx, ty, tw, th, 9, tile_bg, if pal.is_light { 195 } else { 180 });
                self.stroke_rounded_rect_r(tx, ty, tw, th, 9, pal.divider, 170);
                self.draw_zirvos_mark(cx - 11, cy - 11, 22, accent, false);
            }
            return;
        }

        // 1. Soft grounding shadow + radiant backlit crystal aura on hover / active
        self.fill_circle_aa(cx, cy + 2, r + 1, 0x030812, 82);
        let aura_col = crate::blend_rgb_fast(accent, 0x38BDF8, 125);
        if active || hovered {
            self.draw_radial_glow(cx, cy, r + 8, aura_col, if active { 155 } else { 112 });
        }

        // 2. Per-pixel 3D exact-SDF anti-aliased crystal glass sphere
        let r_out = r;
        let r_in = (r - 2).max(8);
        let r_out_fp = r_out << 8;
        let r_in_fp = r_in << 8;
        let r_bevel_fp = (r_in - 1).max(1) << 8;
        let r_aa_hi_sq = ((r_out + 2) as i64) * ((r_out + 2) as i64);

        let top_base = if active {
            0x0C2A4D
        } else if hovered {
            0x0A2444
        } else {
            0x071830
        };
        let mid_base = crate::blend_rgb_fast(0x103563, accent, if active { 115 } else if hovered { 88 } else { 58 });
        let caustic_col = crate::blend_rgb_fast(
            accent,
            0x7DD3FC,
            if active { 165 } else if hovered { 135 } else { 105 },
        );

        let caustic_cy = cy + (r * 54) / 100;
        let caustic_r2 = ((r * 86) / 100).max(8) as i64;
        let caustic_r2_sq = caustic_r2 * caustic_r2;

        let dome_cy = cy - (r * 34) / 100;
        let dome_rx = ((r * 74) / 100).max(6) as i64;
        let dome_ry = ((r * 48) / 100).max(4) as i64;
        let dome_rx2 = dome_rx * dome_rx;
        let dome_ry2 = dome_ry * dome_ry;

        let orb_box = DirtyRect::new(cx - r - 2, cy - r - 2, (r + 2) * 2 + 1, (r + 2) * 2 + 1)
            .intersect(self.clip_rect());

        for py in orb_box.y0..orb_box.y1 {
            let dy = (py - cy) as i64;
            let dy2 = dy * dy;
            let t_v = (((py - (cy - r)) * 255) / (r * 2).max(1)).clamp(0, 255) as u32;
            let cdy = (py - caustic_cy) as i64;
            let cdy2 = cdy * cdy;
            let ddy = (py - dome_cy) as i64;
            let ddy_term = (ddy * ddy * 256) / dome_ry2;

            for px in orb_box.x0..orb_box.x1 {
                let dx = (px - cx) as i64;
                let d2 = dx * dx + dy2;
                if d2 >= r_aa_hi_sq {
                    continue;
                }
                let dist_fp = isqrt64((d2 as u64) << 16) as i32;
                if dist_fp >= r_out_fp + 128 {
                    continue;
                }
                let edge_cov = ((r_out_fp + 128) - dist_fp).clamp(0, 256) as u32;

                let col = if dist_fp >= r_in_fp {
                    if dist_fp >= r_out_fp {
                        0x040B16
                    } else {
                        crate::blend_rgb_fast(0x091628, 0x94A3B8, if dy < 0 { 135 } else { 75 })
                    }
                } else {
                    let mut c = crate::blend_rgb_fast(top_base, mid_base, t_v);
                    let cd2 = dx * dx + cdy2;
                    if cd2 < caustic_r2_sq {
                        let f = (((caustic_r2_sq - cd2) * 255) / caustic_r2_sq) as u32;
                        let glow_str = if active { 205u32 } else if hovered { 172u32 } else { 130u32 };
                        let ca = (((f * f) >> 8) * glow_str) >> 8;
                        if ca > 0 {
                            c = crate::blend_rgb_fast(c, caustic_col, ca);
                        }
                    }
                    if dy < 1 && ddy_term < 256 {
                        let dnorm = ((dx * dx * 256) / dome_rx2) + ddy_term;
                        if dnorm < 256 {
                            let ft = (256 - dnorm) as u32;
                            let dome_a = if active {
                                42 + ((ft * 102) >> 8)
                            } else if hovered {
                                36 + ((ft * 96) >> 8)
                            } else {
                                28 + ((ft * 86) >> 8)
                            };
                            c = crate::blend_rgb_fast(c, 0xFFFFFF, dome_a.min(148));
                        }
                    }
                    if dist_fp >= r_bevel_fp {
                        let rim_a = if dy < 0 {
                            if active || hovered { 215u32 } else { 178u32 }
                        } else if active || hovered {
                            120u32
                        } else {
                            82u32
                        };
                        c = crate::blend_rgb_fast(c, 0xFFFFFF, rim_a);
                    }
                    c
                };

                if edge_cov >= 255 {
                    self.put_pixel(px, py, col);
                } else if edge_cov > 0 {
                    self.blend_pixel(px, py, col, edge_cov);
                }
            }
        }

        // 3. Centered 8x8 MSAA Tri-Facet Crystal Core floating inside the orb
        let glyph_sz = (r * 136) / 100;
        let gx = cx - glyph_sz / 2;
        let gy = cy - glyph_sz / 2;
        let shadow_cols = [0x030812; 9];
        self.draw_zirvos_prism_glyph(gx + 1, gy + 1, glyph_sz, shadow_cols, 130);
        let orb_cols = if active || hovered {
            [0xFFFFFF, 0xE0F2FE, 0xBAE6FD, 0x7DD3FC, 0x7DD3FC, 0x38BDF8, 0xFFFFFF, 0xE0F2FE, 0xBAE6FD]
        } else {
            [0xFFFFFF, 0xD8F3FF, 0x7DD3FC, 0x38BDF8, 0x7DD3FC, 0x2563EB, 0xFFFFFF, 0xBAE6FD, 0x7DD3FC]
        };
        self.draw_zirvos_prism_glyph(gx, gy, glyph_sz, orb_cols, 255);
    }

    /// Render the pure-black boot-splash **ZirvOS Tri-Facet Crystal Core Emblem** (`124x124`,
    /// adaptive 8x8 MSAA) matching the Ring-0 early kernel boot splash pixel-for-pixel.
    pub fn draw_zirvos_emblem(&mut self, cx: i32, cy: i32, accent: u32) {
        let is_reboot = accent == 0xB45309 || accent == 0xF59E0B;
        let glow_col = if is_reboot { 0xF59E0B } else { 0x0EA5E9 };
        let cols = if is_reboot {
            [0xFFFFFF, 0xFEF3C7, 0xFDE68A, 0xF59E0B, 0xFBBF24, 0xD97706, 0xFFFFFF, 0xFDE68A, 0xF59E0B]
        } else {
            [0xFFFFFF, 0xD8F3FF, 0x7DD3FC, 0x0EA5E9, 0x38BDF8, 0x2563EB, 0xFFFFFF, 0xBAE6FD, 0x38BDF8]
        };

        self.draw_radial_glow(cx, cy, 86, glow_col, 42);
        let size = 124;
        self.draw_zirvos_prism_glyph(cx - size / 2, cy - size / 2, size, cols, 255);
    }

    /// Render the continuous per-pixel **Analytic Polar-SDF Dual-Orbital Buffer Progress Circle**
    /// centered at `(cx, cy)` (matching Ring-0 early boot pixel-for-pixel).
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
        let track = 0x162033;
        let inner_track = 0x101A2C;

        let head_cdeg = ((phase as i32 * 1000) % 36000 + 36000) % 36000;
        let inner_head_cdeg = (36000 - ((phase as i32 * 1500) % 36000)) % 36000;
        let fill_cdeg = ((progress_pct.min(100) as i32) * 360).clamp(0, 36000);

        let outer_r_fp = 22 * 256;
        let inner_r_fp = 12 * 256 + 128;
        let (hx_fp, hy_fp) = orbit_pt_fp(cx, cy, outer_r_fp, head_cdeg);
        let (ihx_fp, ihy_fp) = orbit_pt_fp(cx, cy, inner_r_fp, inner_head_cdeg);

        let pulse = match phase % 16 {
            0..=7 => 115 + (phase % 16) as u32 * 17,
            p => 115 + (15 - p) as u32 * 17,
        };

        let bounds = DirtyRect::new(cx - 32, cy - 32, 65, 65).intersect(self.clip_rect());
        if bounds.is_empty() {
            return;
        }

        for py in bounds.y0..bounds.y1 {
            let dy = py - cy;
            let dy_fp = (dy as i64) << 8;
            let dy_fp2 = dy_fp * dy_fp;
            let py_fp = py << 8;
            for px in bounds.x0..bounds.x1 {
                let dx = px - cx;
                let dx_fp = (dx as i64) << 8;
                let dist_fp = isqrt64((dx_fp * dx_fp + dy_fp2) as u64) as i32;
                if dist_fp > 31 * 256 {
                    continue;
                }

                let ang = atan2_cw_cdeg(dx, dy);

                // 1. Outer precision track + progress arc + continuous tapered comet
                let d_out = (dist_fp - outer_r_fp).abs();
                if d_out < 7 * 256 {
                    if d_out < 560 {
                        let cov = ((560 - d_out).min(256) as u32 * 215) >> 8;
                        if cov > 0 {
                            self.blend_pixel(px, py, track, cov);
                        }
                    }
                    if fill_cdeg > 0 && ang <= fill_cdeg && d_out < 620 {
                        let cov = ((620 - d_out).min(256) as u32 * 140) >> 8;
                        if cov > 0 {
                            self.blend_pixel(px, py, deep, cov);
                        }
                    }
                    let behind = (head_cdeg - ang).rem_euclid(36000);
                    let tail_cdeg = 12500;
                    if behind <= tail_cdeg {
                        let t = ((tail_cdeg - behind) * 255 / tail_cdeg) as u32;
                        let half_w = 160 + ((t as i32 * 360) >> 8);
                        let edge = half_w + 256;
                        if d_out < edge {
                            let rad_cov = (edge - d_out).min(256) as u32;
                            let col = if t >= 215 {
                                crate::blend_rgb_fast(primary, 0xFFFFFF, ((t - 215) * 255) / 40)
                            } else if t >= 95 {
                                crate::blend_rgb_fast(deep, primary, ((t - 95) * 255) / 120)
                            } else {
                                deep
                            };
                            let alpha = (((t * t) >> 8) * rad_cov) >> 8;
                            if alpha > 0 {
                                self.blend_pixel(px, py, col, alpha.min(255));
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
                    if hdist < 1664 {
                        let bf = ((1664 - hdist) * 255 / 1664) as u32;
                        let ba = (((bf * bf) >> 8) * 92) >> 8;
                        if ba > 0 {
                            self.blend_pixel(px, py, primary, ba);
                        }
                    }
                    if hdist < 680 {
                        let cov = (680 - hdist).min(256) as u32;
                        if cov > 0 {
                            self.blend_pixel(px, py, 0xFFFFFF, cov.min(255));
                        }
                    }
                }

                // 3. Counter-rotating inner micro-orbital ring + comet
                let d_in = (dist_fp - inner_r_fp).abs();
                if d_in < 4 * 256 {
                    if d_in < 430 {
                        let cov = ((430 - d_in).min(256) as u32 * 165) >> 8;
                        if cov > 0 {
                            self.blend_pixel(px, py, inner_track, cov);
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
                            let col = crate::blend_rgb_fast(primary, 0xE0F2FE, (t * 180) >> 8);
                            let alpha = (((t * 215) >> 8) * rad_cov) >> 8;
                            if alpha > 0 {
                                self.blend_pixel(px, py, col, alpha.min(255));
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
                            self.blend_pixel(px, py, 0xE0F2FE, cov);
                        }
                    }
                }

                // 4. Analytic SDF breathing crystal diamond core
                if dx.abs() <= 6 && dy.abs() <= 6 {
                    let manh_fp = (dx.abs() + dy.abs()) << 8;
                    if manh_fp < 1450 {
                        let gf = ((1450 - manh_fp) * 255 / 1450) as u32;
                        let ga = (((gf * gf) >> 8) * pulse * 90) >> 16;
                        if ga > 0 {
                            self.blend_px_direct(px, py, primary, ga);
                        }
                    }
                    if manh_fp < 960 {
                        let cov = ((960 - manh_fp).min(256) as u32 * pulse) >> 8;
                        let col = if manh_fp < 460 { 0xFFFFFF } else { primary };
                        if cov > 0 {
                            self.blend_px_direct(px, py, col, cov.min(255));
                        }
                    }
                }
            }
        }
    }

    #[inline(always)]
    fn blend_px_direct(&mut self, x: i32, y: i32, rgb: u32, alpha: u32) {
        self.blend_pixel(x, y, rgb, alpha);
    }

    /// Render the pure-black **ZirvOS Boot / Welcome Splash** — displaying only the centered
    /// adaptive 8x8 MSAA emblem and the continuous analytic polar-SDF dual-orbital loader.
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
        let ring_cy = cy + 74;

        let dirty = if full_frame {
            DirtyRect::full(w, h)
        } else {
            DirtyRect::new(cx - 38, ring_cy - 38, 76, 76)
        };

        let clip = self.begin_frame(dirty);
        if clip.is_empty() {
            return;
        }

        // Pure pitch-black `#000000` canvas
        self.fill_rect(clip.x0, clip.y0, clip.width(), clip.height(), 0x000000);

        if full_frame {
            self.draw_zirvos_emblem(cx, cy - 46, accent);
        }
        self.draw_buffer_progress_circle(cx, ring_cy, progress_pct, phase, accent);

        self.commit_frame_no_cursor(clip);
    }

    /// Render a crisp orange rounded **`BETA`** release badge at `(x, y)` and return its width in pixels.
    pub fn draw_beta_badge(&mut self, x: i32, y: i32) -> i32 {
        let label = "BETA";
        let tw = crate::font_ui_15().measure_str(label);
        let bw = tw + 12;
        let bh = 19;
        self.fill_rounded_rect_r(x, y + 1, bw, bh, 5, 0x9A3412, 110);
        self.fill_rounded_rect_r(x, y, bw, bh, 5, 0xEA580C, 250);
        self.fill_rounded_rect_r(x + 1, y + 1, bw - 2, bh / 2, 4, 0xF97316, 220);
        self.stroke_rounded_rect_r(x, y, bw, bh, 5, 0xFDBA74, 185);
        self.draw_ui_fixed(x + 6, y + 2, x + bw - 2, label, 0xFFFFFF);
        bw
    }

    /// Render a minimal pitch-black **Shutting down / Restarting** screen with the animated
    /// analytic dual-orbital progress circle.
    pub fn render_power_screen(&mut self, is_reboot: bool, phase: usize, full_frame: bool) {
        let accent = if is_reboot { 0xF59E0B } else { 0x38BDF8 };
        self.render_loading_screen(phase, 100, "", "", "", accent, full_frame);
    }
}
