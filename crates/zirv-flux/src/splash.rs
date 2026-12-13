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

    /// Render the purely geometric, non-alphabetic **ZirvOS Tri-Facet Crystal Core** emblem
    /// centered inside `(x, y, size)` using 4×4 sub-pixel supersampled anti-aliasing
    /// (zero floats, exact 120° 3-fold rotational symmetry).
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
        let denom = s * 8;
        for py in bounds.y0..bounds.y1 {
            let ly8 = (py - y) * 8;
            for px in bounds.x0..bounds.x1 {
                let lx8 = (px - x) * 8;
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
                            // Central floating 3D cut isometric crystal core
                            if d_tr < 0 && d_tl > 0 {
                                6
                            } else if dx >= 0 {
                                7
                            } else {
                                8
                            }
                        } else if (187_000..=346_400).contains(&hex_d) {
                            // Crisp 44-unit negative-space optical channels along -30, +90, -150 deg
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
                let eff_a = (cov * alpha) >> 8;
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
    /// taskbar — multi-layer anti-aliased 3D glass sphere with lower caustic glow, curved upper
    /// dome reflection, brushed crystal bezel, and the centered 3-Facet Prism-Z emblem.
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

        // 2. Per-pixel 3D anti-aliased crystal glass sphere
        let r_out = r;
        let r_in = (r - 2).max(8);
        let r_out_sq = (r_out as i64) * (r_out as i64);
        let r_aa_lo_sq = ((r_out - 1).max(1) as i64) * ((r_out - 1).max(1) as i64);
        let r_aa_hi_sq = ((r_out + 1) as i64) * ((r_out + 1) as i64);
        let r_in_sq = (r_in as i64) * (r_in as i64);
        let r_bevel_sq = ((r_in - 1).max(1) as i64) * ((r_in - 1).max(1) as i64);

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

                let edge_cov = if d2 <= r_aa_lo_sq {
                    255u32
                } else {
                    (((r_aa_hi_sq - d2) * 255) / (r_aa_hi_sq - r_aa_lo_sq).max(1)) as u32
                };

                let col = if d2 >= r_in_sq {
                    // Outer dark metallic-crystal contour ring
                    if d2 >= r_out_sq {
                        0x040B16
                    } else {
                        crate::blend_rgb_fast(0x091628, 0x94A3B8, if dy < 0 { 135 } else { 75 })
                    }
                } else {
                    // Deep spherical sapphire-crystal interior
                    let mut c = crate::blend_rgb_fast(top_base, mid_base, t_v);

                    // Radiant lower caustic glow inside the glass marble
                    let cd2 = dx * dx + cdy2;
                    if cd2 < caustic_r2_sq {
                        let f = (((caustic_r2_sq - cd2) * 255) / caustic_r2_sq) as u32;
                        let glow_str = if active { 205u32 } else if hovered { 172u32 } else { 130u32 };
                        let ca = (((f * f) >> 8) * glow_str) >> 8;
                        if ca > 0 {
                            c = crate::blend_rgb_fast(c, caustic_col, ca);
                        }
                    }

                    // Curved upper-hemisphere liquid-crystal specular dome highlight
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

                    // Crisp 1px bright inner crystal glass rim
                    if d2 >= r_bevel_sq {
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

        // 3. Centered Tri-Facet Crystal Core floating inside the orb with subtle 3D depth shadow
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

    /// Render the pure-black boot-splash **ZirvOS Tri-Facet Crystal Core Emblem** (`112x112`)
    /// matching the Ring-0 early kernel boot splash pixel-for-pixel.
    pub fn draw_zirvos_emblem(&mut self, cx: i32, cy: i32, accent: u32) {
        let is_reboot = accent == 0xB45309 || accent == 0xF59E0B;
        let glow_col = if is_reboot { 0xF59E0B } else { 0x0EA5E9 };
        let cols = if is_reboot {
            [0xFFFFFF, 0xFEF3C7, 0xFDE68A, 0xF59E0B, 0xFBBF24, 0xD97706, 0xFFFFFF, 0xFDE68A, 0xF59E0B]
        } else {
            [0xFFFFFF, 0xD8F3FF, 0x7DD3FC, 0x0EA5E9, 0x38BDF8, 0x2563EB, 0xFFFFFF, 0xBAE6FD, 0x38BDF8]
        };

        // Delicate ambient optical aura on pure #000000
        self.draw_radial_glow(cx, cy, 72, glow_col, 36);
        let size = 112;
        self.draw_zirvos_prism_glyph(cx - size / 2, cy - size / 2, size, cols, 255);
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

    /// Render a crisp orange rounded **`BETA`** release badge at `(x, y)` and return its width in pixels.
    pub fn draw_beta_badge(&mut self, x: i32, y: i32) -> i32 {
        let label = "BETA";
        let tw = crate::font_ui_15().measure_str(label);
        let bw = tw + 12;
        let bh = 19;
        // Soft warm drop shadow + rich orange rounded pill with top specular highlight
        self.fill_rounded_rect_r(x, y + 1, bw, bh, 5, 0x9A3412, 110);
        self.fill_rounded_rect_r(x, y, bw, bh, 5, 0xEA580C, 250);
        self.fill_rounded_rect_r(x + 1, y + 1, bw - 2, bh / 2, 4, 0xF97316, 220);
        self.stroke_rounded_rect_r(x, y, bw, bh, 5, 0xFDBA74, 185);
        self.draw_ui(x + 6, y + 2, label, 0xFFFFFF);
        bw
    }

    /// Render a minimal pitch-black **Shutting down / Restarting** screen with the animated
    /// buffer progress circle.
    pub fn render_power_screen(&mut self, is_reboot: bool, phase: usize, full_frame: bool) {
        let accent = if is_reboot { 0xF59E0B } else { 0x38BDF8 };
        self.render_loading_screen(phase, 100, "", "", "", accent, full_frame);
    }
}
