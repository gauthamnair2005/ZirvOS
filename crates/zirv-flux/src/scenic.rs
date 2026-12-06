//! Native-HD Procedural Scenic Natural Landscape Wallpapers for **ZirvFlux** (`#![no_std]`, zero floats).
//!
//! Renders crisp, full-resolution natural landscapes directly onto `FluxSurface` before
//! fast 4x4 downsampling + 2-pass blur into the O(1) Crystal Glass `frosted` backdrop:
//! - **Pine Forest**: Golden-mist / starlit evergreen conifer forest with layered mountain ridges and sunbeams.
//! - **River Valley**: Winding perspective crystal river snaking through lush green valley slopes.
//! - **Lush Meadow**: Sunlit rolling green countryside hills, soft cumulus clouds, and meadow flora.
//! - **Alpine Lake**: Snow-capped jagged peaks, timberline pines, and true mirrored lake reflections.

use crate::surface::{blend_rgb_fast, FluxSurface};

/// Smooth C1-continuous integer cosine-like wave in `0..=255`.
#[inline]
pub fn smooth_wave_255(x: i32, period: i32) -> i32 {
    let p = period.max(4);
    let m = ((x % p) + p) % p;
    let half = (p / 2).max(1);
    let t = if m < half {
        ((m * 255) / half).clamp(0, 255)
    } else {
        (255 - ((m - half) * 255) / (p - half).max(1)).clamp(0, 255)
    };
    ((t * t * (768 - 2 * t)) >> 16).clamp(0, 255)
}

/// Crisp triangle ridge wave in `0..=255` (for sharp rocky alpine peaks).
#[inline]
fn tri_wave_255(x: i32, period: i32) -> i32 {
    let p = period.max(4);
    let m = ((x % p) + p) % p;
    let half = (p / 2).max(1);
    if m < half {
        ((m * 255) / half).clamp(0, 255)
    } else {
        (255 - ((m - half) * 255) / (p - half).max(1)).clamp(0, 255)
    }
}

/// Fast deterministic integer hash for starfields, tree spacing, and meadow blooms.
#[inline]
fn hash32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}

#[inline(always)]
fn blend_px(surf: &mut FluxSurface, x: i32, y: i32, rgb: u32, alpha: u32) {
    if alpha == 0 || x < 0 || y < 0 || x >= surf.width || y >= surf.height {
        return;
    }
    let idx = (y * surf.width + x) as usize;
    unsafe {
        if alpha >= 255 {
            *surf.ptr.add(idx) = rgb;
        } else {
            let bg = *surf.ptr.add(idx);
            *surf.ptr.add(idx) = blend_rgb_fast(bg, rgb, alpha);
        }
    }
}

fn fill_sky_gradient(surf: &mut FluxSurface, y_end: i32, top: u32, mid: u32, bot: u32) {
    let w = surf.width;
    let h = y_end.clamp(1, surf.height);
    for y in 0..h {
        let t = ((y * 510) / h).clamp(0, 510);
        let col = if t < 255 {
            blend_rgb_fast(top, mid, t as u32)
        } else {
            blend_rgb_fast(mid, bot, (t - 255) as u32)
        };
        let row_off = (y * w) as usize;
        for x in 0..w {
            unsafe {
                *surf.ptr.add(row_off + x as usize) = col;
            }
        }
    }
}

fn paint_orb(surf: &mut FluxSurface, cx: i32, cy: i32, radius: i32, rgb: u32, max_alpha: u32) {
    if radius <= 2 || max_alpha == 0 {
        return;
    }
    let r2 = (radius as i64) * (radius as i64);
    let x0 = (cx - radius).max(0);
    let y0 = (cy - radius).max(0);
    let x1 = (cx + radius).min(surf.width);
    let y1 = (cy + radius).min(surf.height);
    for y in y0..y1 {
        let dy = (y - cy) as i64;
        let dy2 = dy * dy;
        let row = (y * surf.width) as usize;
        for x in x0..x1 {
            let dx = (x - cx) as i64;
            let d2 = dx * dx + dy2;
            if d2 < r2 {
                let f = ((r2 - d2) * 255 / r2) as u32;
                let s = (f * f) >> 8;
                let a = (s * max_alpha) >> 8;
                if a > 0 {
                    let idx = row + x as usize;
                    unsafe {
                        let bg = *surf.ptr.add(idx);
                        *surf.ptr.add(idx) = blend_rgb_fast(bg, rgb, a);
                    }
                }
            }
        }
    }
}

fn paint_stars(surf: &mut FluxSurface, y_limit: i32, count: u32, seed: u32) {
    let w = surf.width.max(1) as u32;
    let h = y_limit.clamp(16, surf.height) as u32;
    for i in 0..count {
        let h1 = hash32(i.wrapping_mul(73) ^ seed);
        let h2 = hash32(h1 ^ 0xA5A5_5A5A);
        let sx = (h1 % w) as i32;
        let sy = (h2 % h) as i32;
        let bright = 110 + ((h1 >> 24) % 140);
        let col = if (h2 & 7) == 0 {
            0xBAE6FD
        } else if (h2 & 7) == 1 {
            0xFEF3C7
        } else {
            0xFFFFFF
        };
        blend_px(surf, sx, sy, col, bright);
        if (h2 & 15) == 0 {
            blend_px(surf, sx - 1, sy, col, bright / 3);
            blend_px(surf, sx + 1, sy, col, bright / 3);
            blend_px(surf, sx, sy - 1, col, bright / 3);
            blend_px(surf, sx, sy + 1, col, bright / 3);
        }
    }
}

fn paint_cloud(surf: &mut FluxSurface, cx: i32, cy: i32, rx: i32, ry: i32, col: u32, alpha: u32) {
    if rx <= 4 || ry <= 2 {
        return;
    }
    let puffs = [
        (0, 0, rx, ry),
        (-rx / 2, ry / 5, (rx * 65) / 100, (ry * 75) / 100),
        (rx / 2, ry / 6, (rx * 60) / 100, (ry * 72) / 100),
        (-rx / 5, -ry / 3, (rx * 55) / 100, (ry * 80) / 100),
        (rx / 4, -ry / 4, (rx * 50) / 100, (ry * 75) / 100),
    ];
    for &(ox, oy, prx, pry) in &puffs {
        let px0 = (cx + ox - prx).max(0);
        let py0 = (cy + oy - pry).max(0);
        let px1 = (cx + ox + prx).min(surf.width);
        let py1 = (cy + oy + pry).min(surf.height);
        let rx2 = (prx.max(1) as i64) * (prx.max(1) as i64);
        let ry2 = (pry.max(1) as i64) * (pry.max(1) as i64);
        for y in py0..py1 {
            let dy = (y - (cy + oy)) as i64;
            let ny = (dy * dy * 256) / ry2;
            let row = (y * surf.width) as usize;
            for x in px0..px1 {
                let dx = (x - (cx + ox)) as i64;
                let nx = (dx * dx * 256) / rx2;
                let d = nx + ny;
                if d < 256 {
                    let f = (256 - d) as u32;
                    let a = (((f * f) >> 8) * alpha) >> 8;
                    if a > 0 {
                        let idx = row + x as usize;
                        unsafe {
                            let bg = *surf.ptr.add(idx);
                            *surf.ptr.add(idx) = blend_rgb_fast(bg, col, a);
                        }
                    }
                }
            }
        }
    }
}

/// Draw a layered painterly evergreen conifer / pine tree anchored at `(bx, by)`.
#[allow(clippy::too_many_arguments)]
fn draw_pine_tree(
    surf: &mut FluxSurface,
    bx: i32,
    by: i32,
    height: i32,
    half_w: i32,
    dark_col: u32,
    lit_col: u32,
    trunk_col: u32,
    sun_right: bool,
) {
    if height < 12 || half_w < 3 {
        return;
    }
    let w = surf.width;
    let h = surf.height;

    // Trunk
    let trunk_h = (height / 5).max(3);
    let trunk_w = (half_w / 5).max(1);
    for y in (by - trunk_h).max(0)..by.min(h) {
        let row = (y * w) as usize;
        for x in (bx - trunk_w).max(0)..=(bx + trunk_w).min(w - 1) {
            unsafe {
                *surf.ptr.add(row + x as usize) = trunk_col;
            }
        }
    }

    // 4 overlapping tapered conifer bough tiers
    let tiers = 4i32;
    let crown_h = height - trunk_h / 2;
    let top_y = by - height;
    for t in 0..tiers {
        let tier_top = top_y + (t * crown_h * 58) / (tiers * 100);
        let tier_h = ((crown_h * (34 + t * 6)) / 100).max(6);
        let tier_hw = ((half_w * (42 + t * 20)) / 100).max(2);
        let y0 = tier_top.max(0);
        let y1 = (tier_top + tier_h).min(h);
        for y in y0..y1 {
            let progress = ((y - tier_top) * 256) / tier_h.max(1);
            // Slight organic pine-needle ripple along bough edge
            let jagged = ((y - tier_top) & 3) - 1;
            let span = ((tier_hw * progress) >> 8) + if progress > 40 { jagged.max(0) } else { 0 };
            let x0 = (bx - span).max(0);
            let x1 = (bx + span).min(w - 1);
            let row = (y * w) as usize;
            let shade_y = ((y - tier_top) * 55 / tier_h.max(1)).clamp(0, 55) as u32;
            for x in x0..=x1 {
                let side_lit = if sun_right { x >= bx } else { x <= bx };
                let dist_edge = (span - (x - bx).abs()).max(0);
                let base_c = if side_lit && dist_edge <= (span / 2 + 2) {
                    let k = if span > 0 {
                        (((x - bx).abs() * 190) / span.max(1)).clamp(0, 210) as u32
                    } else {
                        128
                    };
                    blend_rgb_fast(dark_col, lit_col, k)
                } else {
                    dark_col
                };
                let final_c = blend_rgb_fast(base_c, 0x050C08, shade_y);
                unsafe {
                    *surf.ptr.add(row + x as usize) = final_c;
                }
            }
        }
    }
}

/// 1. **Pine Forest** — Sunlit misty evergreen mountains & layered conifer forest.
pub fn render_pine_forest(surf: &mut FluxSurface, is_light: bool) {
    let w = surf.width.max(1);
    let h = surf.height.max(1);

    if is_light {
        fill_sky_gradient(surf, h, 0x7DD3FC, 0xCFEFFB, 0xFEF3C7);
        paint_orb(surf, (w * 74) / 100, (h * 24) / 100, (w * 34) / 100, 0xFDE68A, 118);
        paint_orb(surf, (w * 74) / 100, (h * 24) / 100, (w * 9) / 100, 0xFFFFFF, 195);
        paint_cloud(surf, (w * 26) / 100, (h * 18) / 100, (w * 14) / 100, (h * 4) / 100, 0xFFFFFF, 145);
        paint_cloud(surf, (w * 54) / 100, (h * 14) / 100, (w * 11) / 100, (h * 3) / 100, 0xFFFBEB, 120);
    } else {
        fill_sky_gradient(surf, h, 0x050C1B, 0x0D1E38, 0x16324F);
        paint_stars(surf, (h * 52) / 100, 140, 0x1047_9921);
        paint_orb(surf, (w * 74) / 100, (h * 22) / 100, (w * 26) / 100, 0x38BDF8, 65);
        paint_orb(surf, (w * 74) / 100, (h * 22) / 100, (w * 4) / 100, 0xE0F2FE, 220);
    }

    // 3 rolling misty mountain / forest ridges
    let layers: [(i32, i32, u32, u32, u32); 3] = if is_light {
        [
            (48, 12, 0x8DBAC8, 0x679AA8, 0xE0F2FE),
            (60, 10, 0x3D8070, 0x245C50, 0xA7F3D0),
            (73, 8, 0x1E5643, 0x0E3327, 0x34D399),
        ]
    } else {
        [
            (48, 12, 0x132B40, 0x0D1F30, 0x1E3A5F),
            (60, 10, 0x0F332F, 0x092220, 0x115E59),
            (73, 8, 0x09241E, 0x041410, 0x0F4C3A),
        ]
    };

    for (li, &(base_pct, amp_pct, top_c, bot_c, mist_c)) in layers.iter().enumerate() {
        let base_y = (h * base_pct) / 100;
        let amp = (h * amp_pct) / 100;
        let seed_off = (li as i32) * 211;
        for x in 0..w {
            let w1 = smooth_wave_255(x + seed_off, (w * 5) / 4);
            let w2 = smooth_wave_255(x * 2 + seed_off * 3, (w * 3) / 4);
            let w3 = smooth_wave_255(x * 5 + seed_off, w / 2);
            let ridge = base_y - ((w1 * 5 + w2 * 3 + w3 * 2) * amp) / 2550;
            for y in ridge.max(0)..h {
                let depth = (((y - ridge) * 255) / (h - ridge).max(1)).clamp(0, 255) as u32;
                let mut col = blend_rgb_fast(top_c, bot_c, depth);
                // Soft atmospheric valley mist near ridge crest
                if y - ridge < (h / 14).max(12) {
                    let m = (((h / 14).max(12) - (y - ridge)) * if is_light { 42 } else { 26 })
                        / (h / 14).max(12);
                    col = blend_rgb_fast(col, mist_c, m as u32);
                }
                unsafe {
                    *surf.ptr.add((y * w + x) as usize) = col;
                }
            }
        }

        // Populate procedural pine trees along ridge 1 (mid) and ridge 2 (foreground)
        if li == 1 {
            let count = (w / 32).clamp(24, 56);
            for i in 0..count {
                let hh = hash32((i as u32).wrapping_mul(97) ^ 0x51A3);
                let tx = ((i * w) / count) + ((hh % 18) as i32) - 9;
                let w1 = smooth_wave_255(tx + seed_off, (w * 5) / 4);
                let w2 = smooth_wave_255(tx * 2 + seed_off * 3, (w * 3) / 4);
                let w3 = smooth_wave_255(tx * 5 + seed_off, w / 2);
                let ty = base_y - ((w1 * 5 + w2 * 3 + w3 * 2) * amp) / 2550 + 18 + ((hh >> 8) % 28) as i32;
                let th = (h * (8 + ((hh >> 16) % 5) as i32)) / 100;
                let tw = (th * 30) / 100;
                let (dc, lc, tc) = if is_light {
                    (0x1E5444, 0x3D8A6B, 0x2B2118)
                } else {
                    (0x0A2420, 0x164E46, 0x0B1014)
                };
                draw_pine_tree(surf, tx, ty, th, tw, dc, lc, tc, true);
            }
        } else if li == 2 {
            // Fast division-free diagonal golden sunbeams before foreground trees
            if is_light {
                for y in (h * 35 / 100)..(h * 82 / 100) {
                    let row = (y * w) as usize;
                    for x in (w * 20 / 100)..(w * 92 / 100) {
                        let phase = ((x + y * 2) >> 1) & 255;
                        let tri = if phase < 128 { phase * 2 } else { (255 - phase) * 2 };
                        if tri > 180 {
                            let a = (((tri - 180) * 28) / 76) as u32;
                            let idx = row + x as usize;
                            unsafe {
                                let bg = *surf.ptr.add(idx);
                                *surf.ptr.add(idx) = blend_rgb_fast(bg, 0xFEF9C3, a);
                            }
                        }
                    }
                }
            }

            let count = (w / 46).clamp(18, 36);
            for i in 0..count {
                let hh = hash32((i as u32).wrapping_mul(131) ^ 0x99F1);
                let tx = ((i * w) / count) + ((hh % 26) as i32) - 13;
                // Taller framing pines on left/right edges, gentler valley opening in center
                let edge_dist = ((tx - w / 2).abs() * 100) / (w / 2).max(1);
                let scale_boost = if edge_dist > 55 { 10 } else { 0 };
                let ty = h - 4 + ((hh >> 8) % 18) as i32;
                let th = (h * (14 + scale_boost + ((hh >> 16) % 7) as i32)) / 100;
                let tw = (th * 34) / 100;
                let (dc, lc, tc) = if is_light {
                    (0x0D3326, 0x266B4F, 0x1F1812)
                } else {
                    (0x051713, 0x0F3D34, 0x060A0E)
                };
                draw_pine_tree(surf, tx, ty, th, tw, dc, lc, tc, true);
            }
        }
    }
}

/// 2. **River Valley** — Winding crystal river flowing through lush green hillsides.
pub fn render_river_valley(surf: &mut FluxSurface, is_light: bool) {
    let w = surf.width.max(1);
    let h = surf.height.max(1);
    let horizon = (h * 46) / 100;

    if is_light {
        fill_sky_gradient(surf, horizon + 40, 0x38BDF8, 0xBAE6FD, 0xF0F9FF);
        paint_orb(surf, (w * 52) / 100, (h * 26) / 100, (w * 32) / 100, 0xFEF9C3, 105);
        paint_orb(surf, (w * 52) / 100, (h * 26) / 100, (w * 6) / 100, 0xFFFFFF, 185);
        paint_cloud(surf, (w * 20) / 100, (h * 16) / 100, (w * 13) / 100, (h * 4) / 100, 0xFFFFFF, 165);
        paint_cloud(surf, (w * 78) / 100, (h * 20) / 100, (w * 15) / 100, (h * 4) / 100, 0xFFFFFF, 150);
    } else {
        fill_sky_gradient(surf, horizon + 40, 0x051021, 0x0E2444, 0x1D3E66);
        paint_stars(surf, horizon, 130, 0x7712_4489);
        paint_orb(surf, (w * 52) / 100, (h * 24) / 100, (w * 24) / 100, 0x38BDF8, 62);
        paint_orb(surf, (w * 52) / 100, (h * 24) / 100, (w * 4) / 100, 0xE0F2FE, 220);
    }

    // Distant blue-green mountain range dipping at center valley pass (x ≈ 52%)
    let m_top = if is_light { 0x6499AE } else { 0x16304B };
    let m_bot = if is_light { 0x8EC5B6 } else { 0x0F263B };
    for x in 0..w {
        let valley_dip = 100 - (((x - (w * 52) / 100).abs() * 100) / (w / 2).max(1)).min(100);
        let w1 = smooth_wave_255(x * 2 + 40, w);
        let w2 = smooth_wave_255(x * 5 + 90, w);
        let ridge = horizon - (h * 14) / 100 + (valley_dip * h) / 950 - ((w1 * 3 + w2) * h) / 14_000;
        for y in ridge.max(0)..(horizon + (h * 12) / 100).min(h) {
            let t = (((y - ridge) * 255) / (h / 5).max(1)).clamp(0, 255) as u32;
            unsafe {
                *surf.ptr.add((y * w + x) as usize) = blend_rgb_fast(m_top, m_bot, t);
            }
        }
    }

    // Lush rolling green hillsides flanking the valley & perspective winding river
    let (grass_lit, grass_mid, grass_deep) = if is_light {
        (0x65C76A, 0x2F9654, 0x165E3B)
    } else {
        (0x165946, 0x0F3D34, 0x07211E)
    };
    let (water_far, water_mid, water_near, water_glint) = if is_light {
        (0xBAE6FD, 0x38BDF8, 0x0284C7, 0xFFFFFF)
    } else {
        (0x1E4B75, 0x0D365C, 0x07203B, 0x7DD3FC)
    };
    let bank_col = if is_light { 0x94A67A } else { 0x153136 };

    let river_y0 = (h * 49) / 100;
    let span_y = (h - river_y0).max(1);
    let pass_x = (w * 52) / 100;

    // 1. Fast column-major rolling green hillsides flanking the valley pass (1 wave eval per column!)
    for x in 0..w {
        let pass_dist = ((x - pass_x).abs() * 100) / (w / 2).max(1);
        let hill_crest = river_y0
            - (pass_dist.min(100) * h) / 1450
            - (smooth_wave_255(x * 2 + 120, (w * 5) / 4) * h) / 7200;
        let hill_wave = smooth_wave_255(x * 2 + 30, (w * 4) / 3);
        let slope_lit = (((x - pass_x).abs() * 70) / (w / 2).max(1)).clamp(0, 70) as u32;
        let col_span = (h - hill_crest).max(1);

        for y in hill_crest.max(0)..h {
            let ty = (((y - hill_crest) * 255) / col_span).clamp(0, 255);
            let d_t = ((ty * 205 + hill_wave * 50) >> 8).clamp(0, 255) as u32;
            let base_g = if d_t < 128 {
                blend_rgb_fast(grass_lit, grass_mid, d_t * 2)
            } else {
                blend_rgb_fast(grass_mid, grass_deep, (d_t - 128) * 2)
            };
            let crest_d = y - hill_crest;
            let c_lit = if crest_d < 20 {
                (((20 - crest_d) * if is_light { 92 } else { 40 }) / 20) as u32
            } else {
                0
            };
            let px_col = blend_rgb_fast(base_g, grass_lit, (slope_lit + c_lit).min(148));
            unsafe {
                *surf.ptr.add((y * w + x) as usize) = px_col;
            }
        }
    }

    // 2. Paint ONLY the winding perspective crystal river + organic riverbank channel
    for y in river_y0..h {
        let ty = ((y - river_y0) * 255) / span_y;
        let s_curve = smooth_wave_255((ty * 3) / 2 + 55, 255) - 128;
        let river_cx = pass_x + (s_curve * w * (20 + ty / 2)) / (128 * 420);
        let half_w = 5 + ((ty * ty * w) / 470_000);
        let bank_w = 3 + (ty / 28);
        let total_hw = half_w + bank_w;
        let x0 = (river_cx - total_hw).max(0);
        let x1 = (river_cx + total_hw).min(w - 1);
        let row = (y * w) as usize;

        let w_depth = ty as u32;
        let base_w = if w_depth < 128 {
            blend_rgb_fast(water_far, water_mid, w_depth * 2)
        } else {
            blend_rgb_fast(water_mid, water_near, (w_depth - 128) * 2)
        };
        let band_p = (y * 13) & 63;
        let band_y = if band_p < 32 { band_p * 8 } else { (63 - band_p) * 8 };

        for x in x0..=x1 {
            let dist_r = (x - river_cx).abs();
            let idx = row + x as usize;
            if dist_r <= half_w {
                let center_f = (((half_w - dist_r) * 125) / half_w.max(1)).clamp(0, 125) as u32;
                let mut wc = blend_rgb_fast(base_w, water_far, center_f);
                if band_y > 205 && dist_r < (half_w * 74) / 100 {
                    let dp = (x * 3 + (y >> 2) * 29) & 127;
                    let dash_x = if dp < 64 { dp * 4 } else { (127 - dp) * 4 };
                    if dash_x > 160 {
                        let ga = (((band_y - 205) * (dash_x - 160)) >> 5).min(185) as u32;
                        wc = blend_rgb_fast(wc, water_glint, ga);
                    }
                }
                if half_w - dist_r < 3 {
                    let edge_a = (((3 - (half_w - dist_r)) * 130) / 3) as u32;
                    wc = blend_rgb_fast(wc, bank_col, edge_a);
                }
                unsafe { *surf.ptr.add(idx) = wc };
            } else {
                let bt = (((dist_r - half_w) * 255) / bank_w.max(1)).clamp(0, 255) as u32;
                unsafe {
                    let bg = *surf.ptr.add(idx);
                    *surf.ptr.add(idx) = blend_rgb_fast(bank_col, bg, bt);
                }
            }
        }
    }

    // Scatter riverside evergreen trees along both lush banks (respecting river clearance!)
    for i in 0..34u32 {
        let hh = hash32(i.wrapping_mul(149) ^ 0x33C7);
        let ty = 18 + ((hh % 210) as i32);
        let y = river_y0 + (ty * span_y) / 255;
        let s_curve = smooth_wave_255((ty * 3) / 2 + 55, 255) - 128;
        let river_cx = (w * 52) / 100 + (s_curve * w * (20 + ty / 2)) / (128 * 420);
        let half_w = 5 + ((ty * ty * w) / 470_000);
        let left_side = (hh & 1) == 0;
        let offset = half_w + 18 + (((hh >> 8) % (w as u32 / 3).max(20)) as i32);
        let tx = if left_side { river_cx - offset } else { river_cx + offset };
        if tx < 10 || tx > w - 10 {
            continue;
        }
        let th = (14 + (ty * h) / 1700).clamp(16, h / 5);
        let tw = (th * 34) / 100;
        let (dc, lc, tc) = if is_light {
            (0x165B3A, 0x3BA164, 0x2B2118)
        } else {
            (0x06211B, 0x134E42, 0x070D10)
        };
        draw_pine_tree(surf, tx, y, th, tw, dc, lc, tc, !left_side);
    }
}

/// 3. **Lush Meadow** — Radiant sunlit rolling green countryside hills & soft meadow blooms.
pub fn render_lush_meadow(surf: &mut FluxSurface, is_light: bool) {
    let w = surf.width.max(1);
    let h = surf.height.max(1);

    if is_light {
        fill_sky_gradient(surf, (h * 64) / 100, 0x38BDF8, 0xBAE6FD, 0xECFCCB);
        paint_orb(surf, (w * 24) / 100, (h * 20) / 100, (w * 34) / 100, 0xFEF08A, 108);
        paint_orb(surf, (w * 24) / 100, (h * 20) / 100, (w * 7) / 100, 0xFFFFFF, 210);
        paint_cloud(surf, (w * 46) / 100, (h * 16) / 100, (w * 15) / 100, (h * 4) / 100, 0xFFFFFF, 175);
        paint_cloud(surf, (w * 78) / 100, (h * 22) / 100, (w * 17) / 100, (h * 5) / 100, 0xFFFFFF, 165);
        paint_cloud(surf, (w * 14) / 100, (h * 28) / 100, (w * 10) / 100, (h * 3) / 100, 0xFFFFFF, 130);
    } else {
        fill_sky_gradient(surf, (h * 64) / 100, 0x051519, 0x0C2E33, 0x154A44);
        paint_stars(surf, (h * 46) / 100, 125, 0x4482_1193);
        paint_orb(surf, (w * 24) / 100, (h * 20) / 100, (w * 26) / 100, 0x34D399, 68);
        paint_orb(surf, (w * 24) / 100, (h * 20) / 100, (w * 4) / 100, 0xD1FAE5, 220);
    }

    // 5 lush cascading rolling green hills
    let hills: [(i32, i32, i32, u32, u32); 5] = if is_light {
        [
            (48, 8, 90, 0x86EFAC, 0x4ADE80),
            (58, 9, 310, 0x6EE787, 0x22C55E),
            (68, 10, 520, 0x84CC16, 0x16A34A),
            (79, 9, 170, 0x4ADE80, 0x15803D),
            (89, 7, 440, 0x22C55E, 0x14532D),
        ]
    } else {
        [
            (48, 8, 90, 0x134E4A, 0x0F3D39),
            (58, 9, 310, 0x115E4B, 0x0B3D31),
            (68, 10, 520, 0x0F513C, 0x083326),
            (79, 9, 170, 0x0C422F, 0x06291D),
            (89, 7, 440, 0x083022, 0x041A13),
        ]
    };

    for &(base_pct, amp_pct, phase_x, crest_col, deep_col) in &hills {
        let base_y = (h * base_pct) / 100;
        let amp = (h * amp_pct) / 100;
        for x in 0..w {
            let w1 = smooth_wave_255(x + phase_x, (w * 3) / 2);
            let w2 = smooth_wave_255(x * 2 + phase_x * 2, w);
            let ridge = base_y - ((w1 * 7 + w2 * 3) * amp) / 2550;
            // Soft sunlit rim right on the top crest of every hill
            let crest_band = (h / 18).max(10);
            for y in ridge.max(0)..h {
                let d = y - ridge;
                let t = ((d * 255) / (h - ridge).max(1)).clamp(0, 255) as u32;
                let mut col = blend_rgb_fast(crest_col, deep_col, t);
                if d < crest_band && is_light {
                    let rim_a = (((crest_band - d) * 70) / crest_band) as u32;
                    col = blend_rgb_fast(col, 0xECFCCB, rim_a);
                }
                unsafe {
                    *surf.ptr.add((y * w + x) as usize) = col;
                }
            }
        }
    }

    // Subtle meadow wildflower flecks & soft foreground grass tufts along lower meadow
    let grass_col = if is_light { 0x14532D } else { 0x03140E };
    let grass_lit = if is_light { 0x4ADE80 } else { 0x10B981 };
    for i in 0..95u32 {
        let hh = hash32(i.wrapping_mul(113) ^ 0x77A1);
        let fx = (hh % (w as u32)) as i32;
        let fy = (h * 74) / 100 + (((hh >> 10) % ((h * 24) / 100).max(1) as u32) as i32);
        let fcol = if is_light {
            match (hh >> 24) % 3 {
                0 => 0xFEF08A,
                1 => 0xFFFFFF,
                _ => 0xFBCFE8,
            }
        } else {
            match (hh >> 24) % 3 {
                0 => 0x6EE7B7,
                1 => 0xA7F3D0,
                _ => 0xFDE68A,
            }
        };
        blend_px(surf, fx, fy, fcol, if is_light { 195 } else { 115 });
        blend_px(surf, fx + 1, fy, fcol, if is_light { 155 } else { 85 });
    }
    let blade_step = (w / 140).max(6);
    let mut gx = 0;
    while gx < w {
        let hh = hash32((gx as u32).wrapping_mul(59) ^ 0x22E9);
        let bh = (12 + ((hh % 24) as i32)) * h / 800;
        let lean = ((hh >> 8) % 7) as i32 - 3;
        for s in 0..bh.max(6) {
            let py = h - 1 - s;
            let px = gx + (lean * s) / bh.max(1);
            let col = if s > (bh * 2) / 3 { grass_lit } else { grass_col };
            blend_px(surf, px, py, col, 175);
            blend_px(surf, px + 1, py, col, 120);
        }
        gx += blade_step;
    }
}

/// 4. **Alpine Lake** — Snow-capped jagged mountain peaks, timberline pines & mirrored lake reflection.
pub fn render_alpine_lake(surf: &mut FluxSurface, is_light: bool) {
    let w = surf.width.max(1);
    let h = surf.height.max(1);
    let shore_y = (h * 62) / 100;

    // 1. Sky above the alpine shoreline
    if is_light {
        fill_sky_gradient(surf, shore_y, 0x3B82F6, 0x93C5FD, 0xFDE68A);
        paint_orb(surf, (w * 66) / 100, (h * 26) / 100, (w * 30) / 100, 0xFEF08A, 118);
        paint_orb(surf, (w * 66) / 100, (h * 26) / 100, (w * 6) / 100, 0xFFFFFF, 210);
        paint_cloud(surf, (w * 28) / 100, (h * 18) / 100, (w * 15) / 100, (h * 4) / 100, 0xFFFBEB, 145);
    } else {
        fill_sky_gradient(surf, shore_y, 0x070B1E, 0x1D1E4B, 0x7E2D52);
        paint_stars(surf, (h * 42) / 100, 150, 0x9183_5521);
        paint_orb(surf, (w * 66) / 100, (h * 24) / 100, (w * 24) / 100, 0xF97316, 72);
        paint_orb(surf, (w * 66) / 100, (h * 24) / 100, (w * 4) / 100, 0xFEF3C7, 225);
    }

    // 2. Jagged snow-capped mountain range (2 depth layers)
    let (far_rock, far_snow) = if is_light { (0x6B8EB8, 0xF8FAFC) } else { (0x252D54, 0xCBD5E1) };
    let (near_rock_lit, near_rock_shd, near_snow_lit, near_snow_shd) = if is_light {
        (0x4E6E8A, 0x2F465E, 0xFFFFFF, 0xCBD5E1)
    } else {
        (0x31395E, 0x151B33, 0xE2E8F0, 0x64748B)
    };

    // Far peaks
    for x in 0..w {
        let p1 = tri_wave_255(x + w / 7, (w * 2) / 3);
        let p2 = tri_wave_255(x * 2 + w / 3, w / 2);
        let peak_y = shore_y - (h * 10) / 100 - ((p1 * 6 + p2 * 4) * h) / 11_000;
        let snow_line = peak_y + (h * 7) / 100;
        for y in peak_y.max(0)..shore_y {
            let col = if y < snow_line {
                let st = (((y - peak_y) * 255) / (snow_line - peak_y).max(1)).clamp(0, 255) as u32;
                blend_rgb_fast(far_snow, far_rock, st)
            } else {
                far_rock
            };
            unsafe {
                *surf.ptr.add((y * w + x) as usize) = col;
            }
        }
    }

    // Primary heroic jagged alpine range with smooth macro-faceted sunlit vs shaded slopes
    let alpine_height = |qx: i32| -> i32 {
        let p1 = tri_wave_255(qx + w / 5, (w * 3) / 5);
        let p2 = tri_wave_255(qx * 3 + w / 9, (w * 2) / 3);
        let p3 = tri_wave_255(qx * 7, w / 2);
        shore_y - (h * 6) / 100 - ((p1 * 6 + p2 * 3 + p3) * h) / 7600
    };
    let macro_height = |qx: i32| -> i32 {
        let p1 = tri_wave_255(qx + w / 5, (w * 3) / 5);
        let p2 = tri_wave_255(qx * 3 + w / 9, (w * 2) / 3);
        shore_y - (h * 6) / 100 - ((p1 * 6 + p2 * 3) * h) / 7000
    };
    for x in 0..w {
        let peak_y = alpine_height(x);
        // Smooth macro-facet normal across +/- 16px eliminates vertical micro-striping
        let slope_delta = macro_height(x + 16) - macro_height(x - 16);
        let lit_mix = ((slope_delta * 4 + 128).clamp(0, 255)) as u32;
        let snow_band = (h * 9) / 100 + (smooth_wave_255(x * 7, w / 3) * h) / 7500;
        let rock_c = blend_rgb_fast(near_rock_shd, near_rock_lit, lit_mix);
        let snow_c = blend_rgb_fast(near_snow_shd, near_snow_lit, lit_mix);
        for y in peak_y.max(0)..shore_y {
            let d = y - peak_y;
            let col = if d < snow_band {
                let st = if d > (snow_band * 2) / 3 {
                    (((d - (snow_band * 2) / 3) * 255) / (snow_band / 3).max(1)).clamp(0, 255) as u32
                } else {
                    0
                };
                blend_rgb_fast(snow_c, rock_c, st)
            } else {
                let dt = (((d - snow_band) * 140) / (shore_y - peak_y).max(1)).clamp(0, 140) as u32;
                blend_rgb_fast(rock_c, if is_light { 0x1E3A4C } else { 0x0B1324 }, dt)
            };
            unsafe {
                *surf.ptr.add((y * w + x) as usize) = col;
            }
        }
    }

    // 3. Timberline pine forest along the water's edge
    let pine_count = (w / 22).clamp(32, 72);
    for i in 0..pine_count {
        let hh = hash32((i as u32).wrapping_mul(83) ^ 0x62F1);
        let tx = ((i * w) / pine_count) + ((hh % 14) as i32) - 7;
        let th = (h * (4 + ((hh >> 8) % 5) as i32)) / 100;
        let tw = (th * 34) / 100;
        let (dc, lc, tc) = if is_light {
            (0x0E3A2F, 0x1F634F, 0x1C1917)
        } else {
            (0x06191D, 0x103940, 0x070B10)
        };
        draw_pine_tree(surf, tx, shore_y, th, tw, dc, lc, tc, true);
    }

    // 4. Mirror-still Alpine Lake reflection across y = shore_y .. h with gentle horizontal ripples!
    let lake_tint = if is_light { 0x1E4E6E } else { 0x08172B };
    let shimmer_col = if is_light { 0xFEF9C3 } else { 0xFDBA74 };
    let lake_h = (h - shore_y).max(1);
    for y in shore_y..h {
        let dy = y - shore_y;
        let depth = ((dy * 255) / lake_h).clamp(0, 255) as u32;
        let src_y = (shore_y - 1 - (dy * 95) / 100).clamp(0, shore_y - 1);
        let rip_amp = 1 + (dy * 5) / lake_h;
        let rip_shift = ((smooth_wave_255(dy * 11, 48) - 128) * rip_amp) / 128;
        let tint_a = 62 + (depth * 76) / 255;
        let dst_row = (y * w) as usize;
        let src_row = (src_y * w) as usize;
        for x in 0..w {
            let sx = (x + rip_shift).clamp(0, w - 1);
            let mirrored = unsafe { *surf.ptr.add(src_row + sx as usize) };
            let mut col = blend_rgb_fast(mirrored, lake_tint, tint_a);
            // Fast division-free water gleam under the sun/moon reflection column (x ≈ 66%)
            let sun_dx = (x - (w * 66) / 100).abs();
            let sun_span = (w * (5 + (dy * 10) / lake_h)) / 100;
            if sun_dx < sun_span {
                let gp = (x * 2 + dy * 17) & 63;
                let wave_g = if gp < 32 { gp * 8 } else { (63 - gp) * 8 };
                if wave_g > 185 {
                    let ga = ((((sun_span - sun_dx) * 145) / sun_span.max(1)) * (wave_g - 185) / 70)
                        .clamp(0, 145) as u32;
                    col = blend_rgb_fast(col, shimmer_col, ga);
                }
            }
            unsafe {
                *surf.ptr.add(dst_row + x as usize) = col;
            }
        }
    }
    // Crisp misty shoreline highlight seam
    for x in 0..w {
        blend_px(surf, x, shore_y, if is_light { 0xE0F2FE } else { 0x64748B }, 95);
    }
}
