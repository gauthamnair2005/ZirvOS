//! Procedural 3D Mesh Builders & AAA LOD/PBR Prefabs for **Zirv3D v2.0**.
//!
//! Includes:
//! - Frustum-culled, Distance-LOD illuminated skyscrapers with PBR reflective glass facades,
//!   procedural lit window grids, neon rooftop trim & aviation beacons
//! - Sculpted multi-part 3D sports cars with metallic clearcoat PBR, CarbonFiber spoiler/deck,
//!   contact ground shadows, headlight cones, taillight blooms & nitro thrusters
//! - Silhouetted 3D twilight horizon mountain ranges with Gouraud neon ridges
//! - Brushed-metal overhead highway arches, hazard-striped stunt ramps, energy crystals,
//!   police siren rigs, textured foliage trees, and on-foot characters

use crate::cmd::LodLevel;
use crate::math::{cos_f32, max_f32, sin_f32, Vec3};
use crate::pipeline::Zirv3D;
use crate::scene::Material;
use crate::texture::TexId;

/// Draw an illuminated 3D skyscraper with Frustum Culling + Automatic Distance LOD:
/// - `Lod0High`: PBR glossy glass / architectural window facades, neon rooftop trim & antenna spire
/// - `Lod1Medium`: Procedural window facades & roof
/// - `Lod2Low`: Fast SSE2 flat silhouette for distant skyline depth at minimal cost
#[allow(clippy::too_many_arguments)]
pub fn draw_building_3d(
    r: &mut Zirv3D,
    center_x: f32,
    center_z: f32,
    half_w: f32,
    height: f32,
    half_d: f32,
    wall_col: u32,
    roof_col: u32,
    neon_col: u32,
    seed: u32,
) {
    let mid = Vec3::new(center_x, height * 0.5, center_z);
    let bound_r = max_f32(half_w, half_d) * 1.45 + height * 0.58;
    if !r.frustum().contains_sphere(mid, bound_r) {
        return;
    }

    let lod = r.lod_for(mid);
    let x0 = center_x - half_w;
    let x1 = center_x + half_w;
    let y0 = 0.0;
    let y1 = height;
    let z0 = center_z - half_d;
    let z1 = center_z + half_d;

    let p000 = Vec3::new(x0, y0, z0);
    let p100 = Vec3::new(x1, y0, z0);
    let p110 = Vec3::new(x1, y1, z0);
    let p010 = Vec3::new(x0, y1, z0);
    let p001 = Vec3::new(x0, y0, z1);
    let p101 = Vec3::new(x1, y0, z1);
    let p111 = Vec3::new(x1, y1, z1);
    let p011 = Vec3::new(x0, y1, z1);

    let roof = Material::pbr(roof_col, 48, 120, TexId::Concrete);

    match lod {
        LodLevel::Lod0High => {
            // Mix reflective PBR glass skyscrapers and procedural illuminated office grids
            let use_glass = (seed % 3) == 0;
            if use_glass {
                let glass_wall = Material::pbr(
                    zirv_flux::blend_rgb_fast(wall_col, 0x94A3B8, 70),
                    135,
                    48,
                    TexId::GlassFacade,
                );
                let u_rep = max_f32(half_w * 0.38, 1.0);
                let v_rep = max_f32(height * 0.14, 1.5);
                r.draw_quad_textured(p001, p101, p111, p011, glass_wall, TexId::GlassFacade, u_rep, v_rep, false);
                r.draw_quad_textured(p100, p000, p010, p110, glass_wall, TexId::GlassFacade, u_rep, v_rep, false);
                r.draw_quad_textured(p000, p001, p011, p010, glass_wall, TexId::GlassFacade, u_rep, v_rep, false);
                r.draw_quad_textured(p101, p100, p110, p111, glass_wall, TexId::GlassFacade, u_rep, v_rep, false);
            } else {
                let wall = Material::pbr(wall_col, 32, 165, TexId::None);
                let win_tint = if (seed & 1) == 0 { 0xFEF08A } else { neon_col };
                r.draw_quad_windows(p001, p101, p111, p011, wall, win_tint, seed);
                r.draw_quad_windows(p100, p000, p010, p110, wall, win_tint, seed ^ 0x33);
                r.draw_quad_windows(p000, p001, p011, p010, wall, neon_col, seed ^ 0x55);
                r.draw_quad_windows(p101, p100, p110, p111, wall, neon_col, seed ^ 0xAA);
            }
            r.draw_quad(p011, p111, p110, p010, roof, false);

            // Glowing neon rooftop trim lines (all 4 sides for 360-degree city views)
            r.draw_line_3d(p011, p111, neon_col);
            r.draw_line_3d(p010, p110, neon_col);
            r.draw_line_3d(p010, p011, neon_col);
            r.draw_line_3d(p110, p111, neon_col);

            // Tall towers feature a glowing rooftop antenna spire & pulsing warning beacon
            if height > 21.0 {
                let top = Vec3::new(center_x, height + 4.2, center_z);
                r.draw_line_3d(Vec3::new(center_x, height, center_z), top, 0x94A3B8);
                r.draw_billboard_glow(top, 1.35, neon_col, 195);
            }
        }
        LodLevel::Lod1Medium => {
            let wall = Material::matte(wall_col);
            let win_tint = if (seed & 1) == 0 { 0xFEF08A } else { neon_col };
            r.draw_quad_windows(p001, p101, p111, p011, wall, win_tint, seed);
            r.draw_quad_windows(p100, p000, p010, p110, wall, win_tint, seed ^ 0x33);
            r.draw_quad_windows(p000, p001, p011, p010, wall, neon_col, seed ^ 0x55);
            r.draw_quad_windows(p101, p100, p110, p111, wall, neon_col, seed ^ 0xAA);
            r.draw_quad(p011, p111, p110, p010, roof, false);
            r.draw_line_3d(p011, p111, neon_col);
            r.draw_line_3d(p010, p110, neon_col);
        }
        LodLevel::Lod2Low => {
            // Fast SSE2 flat silhouette for far horizon skyline
            let wall = Material::matte(wall_col);
            r.draw_quad(p001, p101, p111, p011, wall, false);
            r.draw_quad(p100, p000, p010, p110, wall, false);
            r.draw_quad(p000, p001, p011, p010, wall, false);
            r.draw_quad(p101, p100, p110, p111, wall, false);
            r.draw_line_3d(p011, p111, neon_col);
        }
    }
}

/// Draw a distant twilight 3D mountain range along the far horizon with Gouraud ridge gradients!
pub fn draw_mountain_range_3d(r: &mut Zirv3D, z: f32) {
    let peaks: [(f32, f32, f32, u32); 7] = [
        (-74.0, 26.0, 28.0, 0x7C3AED),
        (-48.0, 32.0, 24.0, 0xA855F7),
        (-24.0, 22.0, 18.0, 0xEC4899),
        (0.0, 17.0, 18.0, 0xF97316),
        (25.0, 24.0, 20.0, 0xEC4899),
        (50.0, 34.0, 26.0, 0xA855F7),
        (76.0, 27.0, 28.0, 0x38BDF8),
    ];
    for &(px, ph, hw, tip_col) in &peaks {
        let base_l = Vec3::new(px - hw, -0.5, z);
        let base_r = Vec3::new(px + hw, -0.5, z);
        let apex = Vec3::new(px, ph, z - 4.0);
        r.draw_triangle_gouraud(base_l, 0x0B0820, base_r, 0x130D2E, apex, tip_col, true);
    }
}

/// Draw a sculpted multi-part 3D sports car with Cook-Torrance metallic clearcoat PBR,
/// contact shadow, CarbonFiber trim, headlight beam cones, taillight blooms & nitro thrusters.
#[allow(clippy::too_many_arguments)]
pub fn draw_car_3d(
    r: &mut Zirv3D,
    pos: Vec3,
    yaw: f32,
    pitch: f32,
    body_col: u32,
    neon_col: u32,
    is_player: bool,
    boosting: bool,
) {
    if !is_player && !r.frustum().contains_sphere(pos, 4.2) {
        return;
    }

    let lod = if is_player {
        LodLevel::Lod0High
    } else {
        r.lod_for(pos)
    };

    let xform = |lx: f32, ly: f32, lz: f32| -> Vec3 {
        Vec3::new(lx, ly, lz).rot_x(pitch).rot_y(yaw).add(pos)
    };

    // Soft AAA contact shadow projected onto the road (`y = 0.04`)
    if pos.y < 3.5 && lod != LodLevel::Lod2Low {
        let sh_strength = (175.0 - pos.y * 42.0).max(30.0) as u32;
        r.draw_contact_shadow(Vec3::new(pos.x, 0.04, pos.z), 1.42, 2.65, sh_strength);
    }

    // Player projected headlight beam cones softly illuminating the 3D road ahead!
    if is_player && pos.y < 1.2 {
        let h_near_l = Vec3::new(-0.76, 0.0, -2.2)
            .rot_y(yaw)
            .add(Vec3::new(pos.x, 0.07, pos.z));
        let h_near_r = Vec3::new(0.76, 0.0, -2.2)
            .rot_y(yaw)
            .add(Vec3::new(pos.x, 0.07, pos.z));
        let h_far_r = Vec3::new(2.15, 0.0, -11.0)
            .rot_y(yaw)
            .add(Vec3::new(pos.x, 0.07, pos.z));
        let h_far_l = Vec3::new(-2.15, 0.0, -11.0)
            .rot_y(yaw)
            .add(Vec3::new(pos.x, 0.07, pos.z));
        r.draw_quad_gouraud(
            h_near_l, 0x948E66,
            h_near_r, 0x948E66,
            h_far_r, 0x333E52,
            h_far_l, 0x333E52,
            true,
        );
    }

    // Cook-Torrance metallic clearcoat paint & reflective cockpit glass
    let body = Material::pbr(body_col, 155, 44, TexId::None);
    let glass = Material::pbr(0x0E1B30, 140, 26, TexId::None);
    let dark = Material::pbr(0x1E293B, 60, 155, TexId::CarbonFiber);
    let tail_glow = Material::neon(if boosting { 0x38BDF8 } else { 0xEF4444 });
    let head_glow = Material::neon(0xFEF08A);
    let trim = Material::neon(neon_col);

    // 1. Lower sculpted chassis (`x in [-1.02, 1.02]`, `y in [0.22, 0.80]`, `z in [-2.18, 2.08]`)
    let bl0 = xform(-1.04, 0.22, 2.08);
    let br0 = xform(1.04, 0.22, 2.08);
    let br1 = xform(0.96, 0.80, 1.98);
    let bl1 = xform(-0.96, 0.80, 1.98);

    let fl0 = xform(-0.98, 0.22, -2.18);
    let fr0 = xform(0.98, 0.22, -2.18);
    let fr1 = xform(0.90, 0.62, -2.06);
    let fl1 = xform(-0.90, 0.62, -2.06);

    r.draw_quad(bl0, br0, br1, bl1, dark, false);
    r.draw_quad(fr0, fl0, fl1, fr1, body, false);
    r.draw_quad(fl0, bl0, bl1, fl1, body, false);
    r.draw_quad(br0, fr0, fr1, br1, body, false);

    // Distant traffic uses a fast low-poly silhouette (`Lod2Low`)
    if lod == LodLevel::Lod2Low {
        r.draw_quad(bl1, br1, fr1, fl1, body, false);
        r.draw_billboard_glow(xform(0.0, 0.58, 2.10), 0.52, 0xEF4444, 125);
        return;
    }

    // Gouraud metallic specular gradient across hood & rear deck
    let deck_hi = zirv_flux::blend_rgb_fast(body_col, 0xFFFFFF, 78);
    let deck_lo = zirv_flux::blend_rgb_fast(body_col, 0x090D16, 60);
    r.draw_quad_gouraud(bl1, deck_lo, br1, deck_lo, fr1, deck_hi, fl1, deck_hi, false);

    // 2. Aerodynamic cockpit cabin with tinted Gouraud glass reflection
    let cbl = xform(-0.78, 0.78, 1.15);
    let cbr = xform(0.78, 0.78, 1.15);
    let cfl = xform(-0.76, 0.68, -0.85);
    let cfr = xform(0.76, 0.68, -0.85);

    let tbl = xform(-0.62, 1.32, 0.62);
    let tbr = xform(0.62, 1.32, 0.62);
    let tfl = xform(-0.60, 1.28, -0.25);
    let tfr = xform(0.60, 1.28, -0.25);

    r.draw_quad_gouraud(
        cbl, 0x0B1222,
        cbr, 0x0B1222,
        tbr, 0x38BDF8,
        tbl, 0x1E3A5F,
        false,
    );
    r.draw_quad(cfr, cfl, tfl, tfr, glass, false);
    r.draw_quad(cfl, cbl, tbl, tfl, glass, false);
    r.draw_quad(cbr, cfr, tfr, tbr, glass, false);
    if is_player {
        // Textured CarbonFiber aerodynamic roof panel on the player supercar!
        let carbon_roof = Material::pbr(
            zirv_flux::blend_rgb_fast(body_col, 0xCBD5E1, 90),
            120,
            52,
            TexId::CarbonFiber,
        );
        r.draw_quad_textured(tbl, tbr, tfr, tfl, carbon_roof, TexId::CarbonFiber, 2.0, 2.0, false);
    } else {
        r.draw_quad_gouraud(tbl, deck_lo, tbr, deck_lo, tfr, deck_hi, tfl, deck_hi, false);
    }

    // 3. Glowing Taillight Bar (+Z) & Headlights (-Z)
    let tl0 = xform(-0.86, 0.48, 2.09);
    let tl1 = xform(0.86, 0.48, 2.09);
    let tl2 = xform(0.86, 0.66, 2.06);
    let tl3 = xform(-0.86, 0.66, 2.06);
    r.draw_quad(tl0, tl1, tl2, tl3, tail_glow, true);

    let hl0 = xform(0.82, 0.38, -2.19);
    let hl1 = xform(-0.82, 0.38, -2.19);
    let hl2 = xform(-0.80, 0.52, -2.14);
    let hl3 = xform(0.80, 0.52, -2.14);
    r.draw_quad(hl0, hl1, hl2, hl3, head_glow, true);

    // 4. Player Rear Neon Wing Spoiler, Taillight Blooms & Twin Nitro Exhaust Plumes
    if is_player {
        let wl0 = xform(-1.08, 1.06, 1.98);
        let wr0 = xform(1.08, 1.06, 1.98);
        let wr1 = xform(1.08, 1.11, 1.64);
        let wl1 = xform(-1.08, 1.11, 1.64);
        r.draw_quad(wl0, wr0, wr1, wl1, trim, true);
        r.draw_line_3d(xform(-0.78, 0.78, 1.90), xform(-0.84, 1.06, 1.90), neon_col);
        r.draw_line_3d(xform(0.78, 0.78, 1.90), xform(0.84, 1.06, 1.90), neon_col);
        r.draw_line_3d(bl0, fl0, neon_col);
        r.draw_line_3d(br0, fr0, neon_col);

        // Luminous 3D radial taillight halos (fed into HDR Bloom!)
        let glow_col = if boosting { 0x38BDF8 } else { 0xEF4444 };
        let glow_rad = if boosting { 0.88 } else { 0.58 };
        r.draw_billboard_glow(xform(-0.68, 0.56, 2.15), glow_rad, glow_col, 175);
        r.draw_billboard_glow(xform(0.68, 0.56, 2.15), glow_rad, glow_col, 175);

        if boosting {
            let flame = Material::neon(0x7DD3FC);
            let f_len = 1.90;
            for &ex in &[-0.45f32, 0.45f32] {
                let b0 = xform(ex - 0.17, 0.36, 2.10);
                let b1 = xform(ex + 0.17, 0.36, 2.10);
                let tip = xform(ex, 0.44, 2.10 + f_len);
                r.draw_triangle(b0, b1, tip, flame, true);
                r.draw_billboard_glow(xform(ex, 0.42, 2.45), 0.76, 0x38BDF8, 195);
            }
        }
    } else {
        // Subtle glowing taillight dots on traffic cars for crisp depth readability
        r.draw_billboard_glow(xform(-0.65, 0.56, 2.12), 0.45, 0xEF4444, 130);
        r.draw_billboard_glow(xform(0.65, 0.56, 2.12), 0.45, 0xEF4444, 130);
    }
}

/// Draw a glowing brushed-metal 3D neon highway arch spanning across the road at world `z`.
pub fn draw_highway_arch_3d(
    r: &mut Zirv3D,
    z: f32,
    half_w: f32,
    height: f32,
    pillar_col: u32,
    neon_col: u32,
) {
    let mid = Vec3::new(0.0, height * 0.5, z);
    if !r.frustum().contains_sphere(mid, half_w + height) {
        return;
    }
    let lod = r.lod_for(mid);
    let p_mat = Material::metal(pillar_col, 82);
    let n_mat = Material::neon(neon_col);
    let pw = 0.75;
    let pd = 0.75;

    for &sign in &[-1.0f32, 1.0f32] {
        let cx = sign * (half_w + pw);
        let x0 = cx - pw;
        let x1 = cx + pw;
        let p0 = Vec3::new(x0, 0.0, z + pd);
        let p1 = Vec3::new(x1, 0.0, z + pd);
        let p2 = Vec3::new(x1, height, z + pd);
        let p3 = Vec3::new(x0, height, z + pd);
        if lod == LodLevel::Lod0High {
            r.draw_quad_textured(p0, p1, p2, p3, p_mat, TexId::BrushedMetal, 1.0, 4.0, true);
        } else {
            r.draw_quad(p0, p1, p2, p3, p_mat, true);
        }
        let ix = if sign < 0.0 { x1 + 0.05 } else { x0 - 0.05 };
        r.draw_line_3d(Vec3::new(ix, 0.2, z + pd), Vec3::new(ix, height, z + pd), neon_col);
        r.draw_billboard_glow(Vec3::new(cx, height - 0.3, z + pd + 0.2), 1.4, neon_col, 140);
    }

    r.draw_quad(
        Vec3::new(-half_w - pw * 2.0, height - 0.9, z + pd),
        Vec3::new(half_w + pw * 2.0, height - 0.9, z + pd),
        Vec3::new(half_w + pw * 2.0, height + 0.2, z + pd),
        Vec3::new(-half_w - pw * 2.0, height + 0.2, z + pd),
        n_mat,
        true,
    );
}

/// Draw a textured hazard-chevron 3D stunt launch ramp on the highway (sloping up toward `-Z`).
pub fn draw_ramp_3d(r: &mut Zirv3D, x: f32, z: f32, half_w: f32, length: f32, height: f32) {
    let mid = Vec3::new(x, height * 0.5, z);
    if !r.frustum().contains_sphere(mid, length * 0.7 + half_w) {
        return;
    }
    let lod = r.lod_for(mid);
    let stripe_mat = Material::neon(0xFEF08A);
    let side_mat = Material::pbr(0x78350F, 90, 120, TexId::BrushedMetal);

    let z_near = z + length * 0.5;
    let z_far = z - length * 0.5;

    let bl = Vec3::new(x - half_w, 0.04, z_near);
    let br = Vec3::new(x + half_w, 0.04, z_near);
    let tr = Vec3::new(x + half_w, height, z_far);
    let tl = Vec3::new(x - half_w, height, z_far);
    let fl = Vec3::new(x - half_w, 0.04, z_far);
    let fr = Vec3::new(x + half_w, 0.04, z_far);

    if lod == LodLevel::Lod0High {
        let deck_mat = Material::pbr(0xFACC15, 70, 96, TexId::Hazard);
        r.draw_quad_textured(bl, br, tr, tl, deck_mat, TexId::Hazard, 2.0, 3.0, true);
    } else {
        r.draw_quad_gouraud(bl, 0xB45309, br, 0xB45309, tr, 0xFDE047, tl, 0xFDE047, true);
    }

    let sw = half_w * 0.26;
    r.draw_quad(
        Vec3::new(x - sw, 0.09, z_near - 0.4),
        Vec3::new(x + sw, 0.09, z_near - 0.4),
        Vec3::new(x + sw, height + 0.06, z_far + 0.3),
        Vec3::new(x - sw, height + 0.06, z_far + 0.3),
        stripe_mat,
        true,
    );
    r.draw_triangle(bl, tl, fl, side_mat, true);
    r.draw_triangle(br, fr, tr, side_mat, true);
}

/// Draw a spinning floating 3D diamond/octahedron energy crystal with a glowing 3D aura bloom.
pub fn draw_crystal_3d(r: &mut Zirv3D, pos: Vec3, radius: f32, spin: f32, color: u32) {
    if !r.frustum().contains_sphere(pos, radius * 2.6) {
        return;
    }
    let mat_hi = Material::neon(color);
    let mat_lo = Material::pbr(color, 180, 32, TexId::None);

    let top = Vec3::new(pos.x, pos.y + radius * 1.45, pos.z);
    let bot = Vec3::new(pos.x, pos.y - radius * 1.45, pos.z);
    let mut ring = [Vec3::ZERO; 4];
    for i in 0..4 {
        let a = spin + (i as f32) * 1.5707963;
        ring[i] = Vec3::new(
            pos.x + cos_f32(a) * radius,
            pos.y,
            pos.z + sin_f32(a) * radius,
        );
    }

    for i in 0..4 {
        let j = (i + 1) % 4;
        r.draw_triangle(ring[i], ring[j], top, mat_hi, true);
        r.draw_triangle(ring[j], ring[i], bot, mat_lo, true);
    }

    r.draw_billboard_glow(pos, radius * 2.25, color, 145);
}

/// Draw a flashing red/blue 3D rooftop police siren bar with radial light blooms.
pub fn draw_police_siren_3d(r: &mut Zirv3D, car_pos: Vec3, yaw: f32, tick: u32) {
    if !r.frustum().contains_sphere(car_pos, 3.0) {
        return;
    }
    let red_left = (tick / 5) % 2 == 0;
    let c_left = if red_left { 0xEF4444 } else { 0x3B82F6 };
    let c_right = if red_left { 0x3B82F6 } else { 0xEF4444 };
    let p_left = Vec3::new(-0.34, 1.44, 0.12).rot_y(yaw).add(car_pos);
    let p_right = Vec3::new(0.34, 1.44, 0.12).rot_y(yaw).add(car_pos);
    r.draw_billboard_glow(p_left, 1.05, c_left, 225);
    r.draw_billboard_glow(p_right, 1.05, c_right, 225);
}

/// Draw a stylized 3D city park tree with contact shadow & mipmapped foliage canopy.
pub fn draw_tree_3d(r: &mut Zirv3D, x: f32, z: f32) {
    let center = Vec3::new(x, 2.9, z);
    if !r.frustum().contains_sphere(center, 3.6) {
        return;
    }
    let lod = r.lod_for(center);
    if lod != LodLevel::Lod2Low {
        r.draw_contact_shadow(Vec3::new(x, 0.04, z), 1.85, 1.85, 115);
    }

    let trunk = Material::matte(0x78350F);
    let leaf_lo = Material::pbr(0x16A34A, 0, 185, TexId::Foliage);
    let leaf_hi = Material::pbr(0x4ADE80, 0, 145, TexId::Foliage);

    // Trunk pillar (2 crossed quads — fast & visible from all angles)
    r.draw_quad(
        Vec3::new(x - 0.35, 0.0, z),
        Vec3::new(x + 0.35, 0.0, z),
        Vec3::new(x + 0.35, 2.4, z),
        Vec3::new(x - 0.35, 2.4, z),
        trunk,
        true,
    );
    r.draw_quad(
        Vec3::new(x, 0.0, z - 0.35),
        Vec3::new(x, 0.0, z + 0.35),
        Vec3::new(x, 2.4, z + 0.35),
        Vec3::new(x, 2.4, z - 0.35),
        trunk,
        true,
    );

    // Lower + upper pyramid foliage canopy
    let top = Vec3::new(x, 5.8, z);
    let mid = Vec3::new(x, 4.2, z);
    let c0 = Vec3::new(x - 1.9, 2.2, z - 1.9);
    let c1 = Vec3::new(x + 1.9, 2.2, z - 1.9);
    let c2 = Vec3::new(x + 1.9, 2.2, z + 1.9);
    let c3 = Vec3::new(x - 1.9, 2.2, z + 1.9);
    r.draw_triangle(c0, c1, mid, leaf_lo, true);
    r.draw_triangle(c1, c2, mid, leaf_lo, true);
    r.draw_triangle(c2, c3, mid, leaf_lo, true);
    r.draw_triangle(c3, c0, mid, leaf_lo, true);

    if lod != LodLevel::Lod2Low {
        let u0 = Vec3::new(x - 1.3, 3.6, z - 1.3);
        let u1 = Vec3::new(x + 1.3, 3.6, z - 1.3);
        let u2 = Vec3::new(x + 1.3, 3.6, z + 1.3);
        let u3 = Vec3::new(x - 1.3, 3.6, z + 1.3);
        r.draw_triangle(u0, u1, top, leaf_hi, true);
        r.draw_triangle(u1, u2, top, leaf_hi, true);
        r.draw_triangle(u2, u3, top, leaf_hi, true);
        r.draw_triangle(u3, u0, top, leaf_hi, true);
    }
}

/// Draw a stylized 3D on-foot character (jacket torso, head, and soft contact shadow).
pub fn draw_person_3d(r: &mut Zirv3D, pos: Vec3, yaw: f32, jacket_col: u32) {
    if !r.frustum().contains_sphere(Vec3::new(pos.x, pos.y + 1.0, pos.z), 1.6) {
        return;
    }
    r.draw_contact_shadow(Vec3::new(pos.x, 0.04, pos.z), 0.55, 0.55, 130);

    let xform = |lx: f32, ly: f32, lz: f32| -> Vec3 {
        Vec3::new(lx, ly, lz).rot_y(yaw).add(pos)
    };
    let jacket = Material::glossy(jacket_col);
    let head = Material::matte(0xFDE68A);
    let pants = Material::matte(0x1E293B);

    // Legs / lower body
    r.draw_quad(
        xform(-0.32, 0.0, 0.20),
        xform(0.32, 0.0, 0.20),
        xform(0.32, 0.78, 0.20),
        xform(-0.32, 0.78, 0.20),
        pants,
        true,
    );
    // Jacket torso (front + back + sides)
    let t0 = xform(-0.42, 0.76, 0.26);
    let t1 = xform(0.42, 0.76, 0.26);
    let t2 = xform(0.42, 1.52, 0.26);
    let t3 = xform(-0.42, 1.52, 0.26);
    let b0 = xform(-0.42, 0.76, -0.26);
    let b1 = xform(0.42, 0.76, -0.26);
    let b2 = xform(0.42, 1.52, -0.26);
    let b3 = xform(-0.42, 1.52, -0.26);
    r.draw_quad(t0, t1, t2, t3, jacket, true);
    r.draw_quad(b1, b0, b3, b2, jacket, true);
    r.draw_quad(b0, t0, t3, b3, jacket, true);
    r.draw_quad(t1, b1, b2, t2, jacket, true);
    // Head
    r.draw_quad(
        xform(-0.26, 1.54, 0.22),
        xform(0.26, 1.54, 0.22),
        xform(0.26, 2.02, 0.22),
        xform(-0.26, 2.02, 0.22),
        head,
        true,
    );
    r.draw_quad(
        xform(0.26, 1.54, -0.22),
        xform(-0.26, 1.54, -0.22),
        xform(-0.26, 2.02, -0.22),
        xform(0.26, 2.02, -0.22),
        head,
        true,
    );
}
