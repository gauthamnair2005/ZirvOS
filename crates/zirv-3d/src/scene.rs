//! Camera, Cook-Torrance PBR Materials, Dynamic Multi-Light Rig, 6-Plane Frustum & Quality/DRS (`Zirv3D v2.0`).

use crate::math::{abs_f32, max_f32, tan_f32, Vec3};
use crate::simd::hw_dot3;
use crate::texture::TexId;

pub const MAX_POINT_LIGHTS: usize = 8;

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub pos: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    /// Vertical field of view in radians (e.g., `1.02` ~ 58 deg).
    pub fov_y: f32,
    pub near: f32,
    pub far: f32,
    /// Optional camera roll in radians (for dynamic corner banking).
    pub roll: f32,
}

impl Camera {
    pub const fn new(pos: Vec3, target: Vec3) -> Self {
        Self {
            pos,
            target,
            up: Vec3::UP,
            fov_y: 1.02,
            near: 0.4,
            far: 180.0,
            roll: 0.0,
        }
    }
}

/// Real-time dynamic 3D point light (headlights, police sirens, neon signs, nitro thrusters, explosions).
#[derive(Clone, Copy, Debug)]
pub struct PointLight {
    pub pos: Vec3,
    pub color: u32,
    pub radius: f32,
    pub intensity: f32,
}

impl PointLight {
    pub const ZERO: Self = Self {
        pos: Vec3::ZERO,
        color: 0,
        radius: 1.0,
        intensity: 0.0,
    };

    #[inline(always)]
    pub const fn new(pos: Vec3, color: u32, radius: f32, intensity: f32) -> Self {
        Self {
            pos,
            color,
            radius,
            intensity,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LightRig {
    /// Unit vector pointing TOWARD the directional sun/key light.
    pub sun_dir: Vec3,
    pub sun_color: u32,
    /// Hemisphere ambient sky color (for upward-facing normals & metallic sky reflection).
    pub ambient_sky: u32,
    /// Hemisphere ambient ground bounce color (for downward-facing normals).
    pub ambient_ground: u32,
    /// Distance atmospheric fog color (`0xRRGGBB`).
    pub fog_color: u32,
    pub fog_start: f32,
    pub fog_end: f32,
    /// Sky dome zenith & horizon colors for the procedural 3D backdrop.
    pub sky_top: u32,
    pub sky_horizon: u32,
    pub sun_glow: u32,
    /// Active dynamic 3D point lights (headlights, sirens, beacons, nitro glow).
    pub point_lights: [PointLight; MAX_POINT_LIGHTS],
    pub point_light_count: usize,
}

impl LightRig {
    pub fn synth_sunset() -> Self {
        Self {
            sun_dir: Vec3::new(-0.32, 0.72, -0.61).normalize(),
            sun_color: 0xFFE4B5,
            ambient_sky: 0x38BDF8,
            ambient_ground: 0x31104F,
            fog_color: 0x1B113B,
            fog_start: 38.0,
            fog_end: 145.0,
            sky_top: 0x05081B,
            sky_horizon: 0x3B1254,
            sun_glow: 0xF97316,
            point_lights: [PointLight::ZERO; MAX_POINT_LIGHTS],
            point_light_count: 0,
        }
    }

    #[inline]
    pub fn clear_point_lights(&mut self) {
        self.point_light_count = 0;
    }

    #[inline]
    pub fn push_point_light(&mut self, pos: Vec3, color: u32, radius: f32, intensity: f32) {
        if self.point_light_count < MAX_POINT_LIGHTS && radius > 0.1 && intensity > 0.01 {
            self.point_lights[self.point_light_count] = PointLight::new(pos, color, radius, intensity);
            self.point_light_count += 1;
        }
    }
}

/// Cook-Torrance Physically-Based Rendering (PBR) surface material with optional mipmapped texture.
#[derive(Clone, Copy, Debug)]
pub struct Material {
    pub albedo: u32,
    /// Additive emissive glow (`0..=255`, 255 = unlit full-bright neon / HDR bloom source).
    pub emissive: u8,
    /// Specular sheen strength (`0..=255`).
    pub specular: u8,
    /// PBR metallic factor (`0 = dielectric`, `255 = pure reflective metal`).
    pub metallic: u8,
    /// PBR microfacet roughness (`0 = mirror smooth`, `255 = rough matte`).
    pub roughness: u8,
    /// Optional procedural mipmapped surface texture.
    pub tex: TexId,
}

impl Material {
    #[inline(always)]
    pub const fn matte(albedo: u32) -> Self {
        Self {
            albedo,
            emissive: 0,
            specular: 28,
            metallic: 0,
            roughness: 210,
            tex: TexId::None,
        }
    }

    #[inline(always)]
    pub const fn glossy(albedo: u32) -> Self {
        Self {
            albedo,
            emissive: 10,
            specular: 165,
            metallic: 75,
            roughness: 68,
            tex: TexId::None,
        }
    }

    #[inline(always)]
    pub const fn metal(albedo: u32, roughness: u8) -> Self {
        Self {
            albedo,
            emissive: 6,
            specular: 220,
            metallic: 210,
            roughness,
            tex: TexId::BrushedMetal,
        }
    }

    #[inline(always)]
    pub const fn pbr(albedo: u32, metallic: u8, roughness: u8, tex: TexId) -> Self {
        Self {
            albedo,
            emissive: 0,
            specular: 255 - (roughness >> 1),
            metallic,
            roughness,
            tex,
        }
    }

    #[inline(always)]
    pub const fn neon(albedo: u32) -> Self {
        Self {
            albedo,
            emissive: 235,
            specular: 80,
            metallic: 20,
            roughness: 48,
            tex: TexId::None,
        }
    }
}

/// Per-triangle fragment shading mode for **Zirv3D v2.0**.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderMode {
    /// Hardware-SSE2 PBR lit + multi-light + distance-fogged flat span.
    Flat,
    /// Procedural glowing architectural window grid on 3D building facades.
    BuildingWindows { win_col: u32, seed: u32 },
    /// Perspective-subdivided mipmapped PBR textured span.
    Textured { tex: TexId },
}

/// AAA Quality & Dynamic Resolution Scaling (DRS) presets tuned for iGPUs & low resource usage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityPreset {
    /// Automatically adjusts internal render resolution (`100%` / `75%` / `67%` / `50%`) to hold 60 FPS!
    AutoDrs = 0,
    /// Native `100%` resolution + PBR + Textures + HDR Bloom + ACES.
    Ultra = 1,
    /// `75%` internal resolution + ZirvUpscale CAS sharpening + PBR + Bloom.
    High = 2,
    /// `50%` internal resolution + ZirvUpscale CAS sharpening (4x fewer pixels shaded, maximum iGPU FPS!).
    Performance = 3,
}

impl QualityPreset {
    pub fn next(self) -> Self {
        match self {
            Self::AutoDrs => Self::Ultra,
            Self::Ultra => Self::High,
            Self::High => Self::Performance,
            Self::Performance => Self::AutoDrs,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AutoDrs => "Auto-DRS",
            Self::Ultra => "Ultra 100%",
            Self::High => "High 75%",
            Self::Performance => "Perf 50%",
        }
    }
}

/// Fast view-space camera frustum for O(1) mesh/sphere culling before triangle submission.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    pub pos: Vec3,
    pub fwd: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub near: f32,
    pub far: f32,
    pub tan_y: f32,
    pub tan_x: f32,
}

impl Frustum {
    pub fn from_camera(cam: Camera, aspect: f32) -> Self {
        let fwd = cam.target.sub(cam.pos).normalize();
        let right = fwd.cross(cam.up).normalize();
        let up = right.cross(fwd);
        let tan_y = max_f32(tan_f32(cam.fov_y * 0.5), 0.15);
        Self {
            pos: cam.pos,
            fwd,
            right,
            up,
            near: cam.near,
            far: cam.far,
            tan_y,
            tan_x: tan_y * max_f32(aspect, 0.5),
        }
    }

    /// Returns `true` if a world-space bounding sphere `(center, radius)` intersects the camera frustum.
    #[inline]
    pub fn contains_sphere(&self, center: Vec3, radius: f32) -> bool {
        let dx = center.x - self.pos.x;
        let dy = center.y - self.pos.y;
        let dz = center.z - self.pos.z;
        let z = hw_dot3(dx, dy, dz, self.fwd.x, self.fwd.y, self.fwd.z);
        if z + radius < self.near || z - radius > self.far {
            return false;
        }
        let z_pos = max_f32(z, self.near);
        let x = abs_f32(hw_dot3(dx, dy, dz, self.right.x, self.right.y, self.right.z));
        if x - radius > z_pos * self.tan_x * 1.15 {
            return false;
        }
        let y = abs_f32(hw_dot3(dx, dy, dz, self.up.x, self.up.y, self.up.z));
        y - radius <= z_pos * self.tan_y * 1.15
    }

    /// Distance along camera forward axis for automatic Distance LOD selection.
    #[inline]
    pub fn depth_of(&self, center: Vec3) -> f32 {
        let dx = center.x - self.pos.x;
        let dy = center.y - self.pos.y;
        let dz = center.z - self.pos.z;
        hw_dot3(dx, dy, dz, self.fwd.x, self.fwd.y, self.fwd.z)
    }
}

/// Real-time Zirv3D v2.0 render & hardware telemetry counters.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderStats {
    pub triangles_submitted: u32,
    pub triangles_drawn: u32,
    pub triangles_culled: u32,
    pub triangles_occluded: u32,
    pub triangles_clipped: u32,
    pub billboards_drawn: u32,
    pub lights_active: u32,
    pub frame_time_us: u32,
    pub render_scale_pct: u32,
    pub virgl_hw: bool,
}
