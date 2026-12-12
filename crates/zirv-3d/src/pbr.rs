//! Cook-Torrance Microfacet PBR & Multi-Point-Light Shader (`Zirv3D v2.0`, `#![no_std]`).
//!
//! Designed for maximum visual fidelity on iGPUs & low-power CPUs:
//! - Energy-conserving diffuse `(1 - metallic) * albedo`
//! - GGX-like specular lobe controlled by `roughness` (zero `powf`, pure fast multiply chain)
//! - Fresnel-Schlick grazing reflection & hemisphere sky/horizon IBL environment bounce
//! - Up to 8 real-time dynamic point lights with smooth inverse-square falloff

use crate::math::{clamp_f32, max_f32, Vec3};
use crate::scene::{LightRig, Material};
use crate::simd::{hw_dot3, hw_rsqrt_f32};
use zirv_flux::blend_rgb_fast;

/// Evaluate full Cook-Torrance PBR + Dynamic Point Lights + Atmospheric Fog for a 3D surface point.
#[inline]
pub fn shade_pbr(
    cam_pos: Vec3,
    lights: &LightRig,
    pos: Vec3,
    normal: Vec3,
    avg_depth: f32,
    mat: Material,
) -> u32 {
    let base_r = ((mat.albedo >> 16) & 0xFF) as f32;
    let base_g = ((mat.albedo >> 8) & 0xFF) as f32;
    let base_b = (mat.albedo & 0xFF) as f32;

    let (mut r, mut g, mut b) = if mat.emissive >= 245 {
        (base_r, base_g, base_b)
    } else {
        let ndotl = max_f32(
            0.0,
            hw_dot3(normal.x, normal.y, normal.z, lights.sun_dir.x, lights.sun_dir.y, lights.sun_dir.z),
        );
        let hemi = clamp_f32((normal.y + 1.0) * 0.5, 0.0, 1.0);

        let sky_r = ((lights.ambient_sky >> 16) & 0xFF) as f32 * (1.0 / 255.0);
        let sky_g = ((lights.ambient_sky >> 8) & 0xFF) as f32 * (1.0 / 255.0);
        let sky_b = (lights.ambient_sky & 0xFF) as f32 * (1.0 / 255.0);

        let gnd_r = ((lights.ambient_ground >> 16) & 0xFF) as f32 * (1.0 / 255.0);
        let gnd_g = ((lights.ambient_ground >> 8) & 0xFF) as f32 * (1.0 / 255.0);
        let gnd_b = (lights.ambient_ground & 0xFF) as f32 * (1.0 / 255.0);

        let metal = (mat.metallic as f32) * (1.0 / 255.0);
        let rough = clamp_f32((mat.roughness as f32) * (1.0 / 255.0), 0.08, 1.0);
        let smooth = 1.0 - rough;
        let diff_k = 1.0 - metal * 0.65;

        // Procedural micro-detail normal relief & ground-contact SSAO approximation
        let micro_hash = ((pos.x * 3.7 + pos.z * 2.9 + pos.y * 5.1) as i32)
            .wrapping_mul(1103515245)
            .wrapping_add(12345);
        let micro_var = (((micro_hash >> 16) & 0x1F) as f32 - 15.5) * (0.004 * rough);
        let ground_ao = clamp_f32(0.76 + pos.y * 0.14 + hemi * 0.18, 0.70, 1.0);
        // Directional soft shadow modulation for downward-facing / back-facing crevices
        let soft_shadow = if ndotl < 0.08 { 0.80 } else { 0.80 + 0.20 * clamp_f32(ndotl * 2.5, 0.0, 1.0) };

        // Hemisphere IBL ambient + subtle metallic sky/horizon reflection bounce + SSAO
        let amb_r = (0.22 + (gnd_r + (sky_r - gnd_r) * hemi) * 0.44) * ground_ao + micro_var;
        let amb_g = (0.22 + (gnd_g + (sky_g - gnd_g) * hemi) * 0.44) * ground_ao + micro_var;
        let amb_b = (0.26 + (gnd_b + (sky_b - gnd_b) * hemi) * 0.46) * ground_ao + micro_var;

        let sun_r = ((lights.sun_color >> 16) & 0xFF) as f32 * (0.94 / 255.0) * soft_shadow;
        let sun_g = ((lights.sun_color >> 8) & 0xFF) as f32 * (0.94 / 255.0) * soft_shadow;
        let sun_b = (lights.sun_color & 0xFF) as f32 * (0.94 / 255.0) * soft_shadow;

        // View direction using fast hardware `rsqrtss`
        let vx = cam_pos.x - pos.x;
        let vy = cam_pos.y - pos.y;
        let vz = cam_pos.z - pos.z;
        let v_inv = hw_rsqrt_f32(vx * vx + vy * vy + vz * vz + 1e-6);
        let vdx = vx * v_inv;
        let vdy = vy * v_inv;
        let vdz = vz * v_inv;

        let ndotv = clamp_f32(hw_dot3(normal.x, normal.y, normal.z, vdx, vdy, vdz), 0.0, 1.0);
        let omv = 1.0 - ndotv;
        let fresnel = (omv * omv) * (omv * omv) * omv; // Schlick (1 - N.V)^5

        // Microfacet GGX-approximated directional sun specular + metallic tint
        let mut spec_r = 0.0f32;
        let mut spec_g = 0.0f32;
        let mut spec_b = 0.0f32;
        if mat.specular > 0 && ndotl > 0.03 {
            let hx = lights.sun_dir.x + vdx;
            let hy = lights.sun_dir.y + vdy;
            let hz = lights.sun_dir.z + vdz;
            let h_inv = hw_rsqrt_f32(hx * hx + hy * hy + hz * hz + 1e-6);
            let ndoth = max_f32(0.0, hw_dot3(normal.x, normal.y, normal.z, hx * h_inv, hy * h_inv, hz * h_inv));
            let s2 = ndoth * ndoth;
            let s4 = s2 * s2;
            let lobe = if smooth > 0.55 { s4 * s4 } else { s4 };
            let spec_str = lobe * (0.35 + smooth * 0.95) * (mat.specular as f32) * (0.55 + fresnel * 0.45);
            // Metals tint specular reflections with base albedo; dielectrics reflect neutral sun tint
            let sr_tint = 1.0 - metal + metal * (base_r * (1.0 / 255.0));
            let sg_tint = 1.0 - metal + metal * (base_g * (1.0 / 255.0));
            let sb_tint = 1.0 - metal + metal * (base_b * (1.0 / 255.0));
            spec_r += spec_str * sr_tint;
            spec_g += spec_str * sg_tint;
            spec_b += spec_str * sb_tint;
        }

        // Grazing Fresnel environment sky reflection (makes cars, wet roads & glass buildings pop!)
        let env_k = (metal * 0.42 + fresnel * (0.12 + smooth * 0.34)) * smooth;
        let env_r = (sky_r * 255.0) * env_k;
        let env_g = (sky_g * 255.0) * env_k;
        let env_b = (sky_b * 255.0) * env_k;

        let mut lit_r = base_r * diff_k * (amb_r + ndotl * sun_r) + spec_r + env_r;
        let mut lit_g = base_g * diff_k * (amb_g + ndotl * sun_g) + spec_g + env_g;
        let mut lit_b = base_b * diff_k * (amb_b + ndotl * sun_b) + spec_b + env_b;

        // Dynamic Multi-Point-Light Accumulation (headlights, police sirens, nitro, beacons!)
        let n_pl = lights.point_light_count.min(lights.point_lights.len());
        for i in 0..n_pl {
            let pl = lights.point_lights[i];
            let lx = pl.pos.x - pos.x;
            let ly = pl.pos.y - pos.y;
            let lz = pl.pos.z - pos.z;
            let d2 = lx * lx + ly * ly + lz * lz;
            let r2 = pl.radius * pl.radius;
            if d2 >= r2 {
                continue;
            }
            let inv_d = hw_rsqrt_f32(d2 + 0.25);
            let ndl = max_f32(0.18, hw_dot3(normal.x, normal.y, normal.z, lx * inv_d, ly * inv_d, lz * inv_d));
            let falloff = 1.0 - (d2 / r2);
            let atten = falloff * falloff * pl.intensity * ndl;
            let pr = ((pl.color >> 16) & 0xFF) as f32;
            let pg = ((pl.color >> 8) & 0xFF) as f32;
            let pb = (pl.color & 0xFF) as f32;
            lit_r += (base_r * (1.0 / 255.0) * 0.72 + 0.28) * pr * atten;
            lit_g += (base_g * (1.0 / 255.0) * 0.72 + 0.28) * pg * atten;
            lit_b += (base_b * (1.0 / 255.0) * 0.72 + 0.28) * pb * atten;
        }

        if mat.emissive > 0 {
            let e = (mat.emissive as f32) * (1.0 / 255.0);
            (
                lit_r + (base_r - lit_r) * e,
                lit_g + (base_g - lit_g) * e,
                lit_b + (base_b - lit_b) * e,
            )
        } else {
            (lit_r, lit_g, lit_b)
        }
    };

    r = clamp_f32(r, 0.0, 255.0);
    g = clamp_f32(g, 0.0, 255.0);
    b = clamp_f32(b, 0.0, 255.0);
    let shaded = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
    apply_fog_rgb(lights, shaded, avg_depth)
}

#[inline(always)]
pub fn apply_fog_rgb(lights: &LightRig, rgb: u32, depth: f32) -> u32 {
    if depth > lights.fog_start {
        let span = max_f32(lights.fog_end - lights.fog_start, 1.0);
        let ft = clamp_f32((depth - lights.fog_start) / span, 0.0, 0.94);
        blend_rgb_fast(rgb, lights.fog_color, (ft * 255.0) as u32)
    } else {
        rgb
    }
}
