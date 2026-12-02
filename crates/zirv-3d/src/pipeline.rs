//! **Zirv3D v2.0** AAA Hardware-Accelerated & iGPU-Optimized 3D Pipeline (`#![no_std]`).
//!
//! Architecture:
//! - Compact L2-cache-resident VMO-backed **Color Target** + **16-bit Z-Buffer** (SSE2 cleared)
//!   + **16x16 Hierarchical Early-Z (`Hi-Z`)** tile occlusion pyramid (< 1.5 MiB total working set!).
//! - **Hardware x86_64 SSE2 128-bit SIMD** 4-pixel-wide branchless Z-buffered span rasterizer.
//! - **Perspective-Correct 16px-Subdivided Mipmapped Texture Rasterizer** (`draw_quad_textured` /
//!   `draw_triangle_textured`) with automatic mipmap LOD selection from screen/UV density.
//! - **Cook-Torrance PBR + Up to 8 Dynamic Point Lights** (headlights, sirens, beacons, nitro glow).
//! - **Fused `end_frame()` AAA Post-Processing & ZirvUpscale (FSR-style CAS)** + **Selective 1/4-Res
//!   HDR Bloom** + **ACES Filmic Tone Mapping** + **Adaptive Dynamic Resolution Scaling (Auto-DRS)**.
//! - **VirtIO-GPU VirGL 3D** hardware capability binding & VMO command submission.

use crate::cmd::{GpuCmdBuffer, LodLevel};
use crate::math::{abs_f32, clamp_f32, max_f32, tan_f32, Mat4, Vec2, Vec3};
use crate::pbr::{apply_fog_rgb, shade_pbr};
use crate::postfx::{present_with_postfx, BloomBuffers};
use crate::scene::{
    Camera, Frustum, LightRig, Material, QualityPreset, RenderStats, ShaderMode,
};
use crate::simd::{fill_span_u32_sse2, raster_span_flat_sse2, zbuf_clear_sse2};
use crate::texture::{TexId, TextureAtlas};
use zirv_flux::{blend_rgb_fast, DirtyRect, FluxCompositor};
use zirv_shell::sys;
use zirvos_abi::{GpuAccelFlags, GpuCaps, Handle, VmoMapFlags};

const HIZ_SHIFT: i32 = 4; // 16x16 pixel Hi-Z occlusion tiles
const DRS_PCTS: [i32; 4] = [50, 67, 75, 100]; // 4 clean DRS tiers (Performance -> Ultra Native)

/// Compact VMO-backed internal ARGB32 color buffer + 16-bit Z-buffer + 16x16 Hi-Z tile pyramid.
struct RenderTargets {
    color_vmo: Handle,
    color_ptr: *mut u32,
    color_cap: usize,
    z_vmo: Handle,
    z_ptr: *mut u16,
    z_cap: usize,
    hiz_vmo: Handle,
    hiz_ptr: *mut u16,
    hiz_cap: usize,
    width: i32,
    height: i32,
    hiz_w: i32,
    hiz_h: i32,
}

impl RenderTargets {
    const fn empty() -> Self {
        Self {
            color_vmo: Handle::INVALID,
            color_ptr: core::ptr::null_mut(),
            color_cap: 0,
            z_vmo: Handle::INVALID,
            z_ptr: core::ptr::null_mut(),
            z_cap: 0,
            hiz_vmo: Handle::INVALID,
            hiz_ptr: core::ptr::null_mut(),
            hiz_cap: 0,
            width: 0,
            height: 0,
            hiz_w: 0,
            hiz_h: 0,
        }
    }

    fn alloc_vmo_raw(bytes: u64) -> Option<(Handle, u64, usize)> {
        let aligned = (bytes + 4095) & !4095;
        let vmo = sys::vmo_create(aligned).ok()?;
        let Ok(addr) = sys::vmo_map(
            vmo,
            0,
            aligned,
            VmoMapFlags(VmoMapFlags::READ.0 | VmoMapFlags::WRITE.0),
        ) else {
            let _ = sys::handle_close(vmo);
            return None;
        };
        Some((vmo, addr, aligned as usize))
    }

    fn ensure(&mut self, w: i32, h: i32) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        let needed = (w as usize).saturating_mul(h as usize);
        if needed > self.color_cap || self.color_ptr.is_null() {
            if self.color_vmo != Handle::INVALID {
                let _ = sys::handle_close(self.color_vmo);
                self.color_vmo = Handle::INVALID;
                self.color_ptr = core::ptr::null_mut();
                self.color_cap = 0;
            }
            let Some((vmo, addr, bytes)) = Self::alloc_vmo_raw((needed * 4) as u64) else {
                return false;
            };
            self.color_vmo = vmo;
            self.color_ptr = addr as *mut u32;
            self.color_cap = bytes / 4;
        }

        if needed > self.z_cap || self.z_ptr.is_null() {
            if self.z_vmo != Handle::INVALID {
                let _ = sys::handle_close(self.z_vmo);
                self.z_vmo = Handle::INVALID;
                self.z_ptr = core::ptr::null_mut();
                self.z_cap = 0;
            }
            let Some((vmo, addr, bytes)) = Self::alloc_vmo_raw((needed * 2) as u64) else {
                return false;
            };
            self.z_vmo = vmo;
            self.z_ptr = addr as *mut u16;
            self.z_cap = bytes / 2;
        }

        let hw = (w + 15) >> HIZ_SHIFT;
        let hh = (h + 15) >> HIZ_SHIFT;
        let hiz_needed = (hw as usize).saturating_mul(hh as usize).max(16);
        if hiz_needed > self.hiz_cap || self.hiz_ptr.is_null() {
            if self.hiz_vmo != Handle::INVALID {
                let _ = sys::handle_close(self.hiz_vmo);
                self.hiz_vmo = Handle::INVALID;
                self.hiz_ptr = core::ptr::null_mut();
                self.hiz_cap = 0;
            }
            let Some((vmo, addr, bytes)) = Self::alloc_vmo_raw((hiz_needed * 2) as u64) else {
                return false;
            };
            self.hiz_vmo = vmo;
            self.hiz_ptr = addr as *mut u16;
            self.hiz_cap = bytes / 2;
        }

        self.width = w;
        self.height = h;
        self.hiz_w = hw;
        self.hiz_h = hh;
        true
    }

    fn clear_depth(&mut self) {
        if self.z_ptr.is_null() || self.width <= 0 || self.height <= 0 {
            return;
        }
        let n = ((self.width as usize) * (self.height as usize)).min(self.z_cap);
        unsafe { zbuf_clear_sse2(self.z_ptr, n) };
        let hn = ((self.hiz_w as usize) * (self.hiz_h as usize)).min(self.hiz_cap);
        unsafe { zbuf_clear_sse2(self.hiz_ptr, hn) };
    }

    /// O(1) conservative 16x16 Hi-Z occlusion check: returns `true` if the bounding box's closest
    /// depth `min_z` is strictly behind every covered 16x16 tile's farthest depth (`tile_max_z`).
    #[inline]
    fn is_occluded(&self, x0: i32, y0: i32, x1: i32, y1: i32, min_z: u16) -> bool {
        if self.hiz_ptr.is_null() || x0 >= x1 || y0 >= y1 {
            return false;
        }
        let tx0 = (x0 >> HIZ_SHIFT).clamp(0, self.hiz_w - 1);
        let ty0 = (y0 >> HIZ_SHIFT).clamp(0, self.hiz_h - 1);
        let tx1 = ((x1 - 1) >> HIZ_SHIFT).clamp(0, self.hiz_w - 1);
        let ty1 = ((y1 - 1) >> HIZ_SHIFT).clamp(0, self.hiz_h - 1);
        let hw = self.hiz_w;
        for ty in ty0..=ty1 {
            let row = (ty * hw) as usize;
            for tx in tx0..=tx1 {
                let tile_max = unsafe { *self.hiz_ptr.add(row + tx as usize) };
                if min_z <= tile_max {
                    return false;
                }
            }
        }
        true
    }

    /// Tighten a covered 16x16 tile's conservative `tile_max_z` when an opaque polygon completely
    /// covers the tile (called for large foreground buildings / hulls to reject city blocks behind them!).
    #[inline]
    fn seal_tile_range(&mut self, tx0: i32, ty0: i32, tx1: i32, ty1: i32, max_z: u16) {
        if self.hiz_ptr.is_null() || tx0 > tx1 || ty0 > ty1 {
            return;
        }
        let hw = self.hiz_w;
        for ty in ty0..=ty1 {
            let row = (ty * hw) as usize;
            for tx in tx0..=tx1 {
                let p = unsafe { self.hiz_ptr.add(row + tx as usize) };
                unsafe {
                    if max_z < *p {
                        *p = max_z;
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ScreenVert {
    x: f32,
    y: f32,
    z: f32, // depth mapped to [0.0, 65534.0]
}

#[derive(Clone, Copy)]
struct TexScreenVert {
    x: f32,
    y: f32,
    z: f32,
    inv_d: f32,
    u_over_d: f32,
    v_over_d: f32,
}

#[derive(Clone, Copy)]
struct ClipVertUv {
    v: Vec3,
    uv: Vec2,
}

#[derive(Clone, Copy)]
struct GouraudVert {
    x: i32,
    y: i32,
    z: i32,
    r: i32,
    g: i32,
    b: i32,
}

#[derive(Clone, Copy)]
struct ClipVertCol {
    v: Vec3,
    col: u32,
}

#[inline(always)]
fn lerp_rgb_f32(c0: u32, c1: u32, t: f32) -> u32 {
    blend_rgb_fast(c0, c1, (clamp_f32(t, 0.0, 1.0) * 255.0) as u32)
}

/// Primary **Zirv3D v2.0** AAA Rendering Context.
pub struct Zirv3D {
    targets: RenderTargets,
    atlas: TextureAtlas,
    bloom: BloomBuffers,
    cmdbuf: GpuCmdBuffer,
    gpu_caps: GpuCaps,
    caps_probed: bool,
    quality: QualityPreset,
    drs_tier: usize, // index into DRS_PCTS: 0=50%, 1=67%, 2=75%, 3=100%
    drs_cooldown: u8,
    bloom_enabled: bool,
    aces_enabled: bool,
    textures_enabled: bool,
    frame_start_ns: u64,
    fb_ptr: *mut u32,
    fb_stride: i32,
    fb_h: i32,
    vp_x: i32,
    vp_y: i32,
    vp_w: i32,
    vp_h: i32,
    out_x0: i32,
    out_y0: i32,
    out_x1: i32,
    out_y1: i32,
    rw: i32,
    rh: i32,
    clip_x0: i32,
    clip_y0: i32,
    clip_x1: i32,
    clip_y1: i32,
    camera: Camera,
    lights: LightRig,
    frustum: Frustum,
    view_mat: Mat4,
    focal_y: f32,
    half_w: f32,
    half_h: f32,
    inv_depth_span: f32,
    ready: bool,
    presented: bool,
    pub stats: RenderStats,
}

impl Zirv3D {
    pub const fn new() -> Self {
        Self {
            targets: RenderTargets::empty(),
            atlas: TextureAtlas::empty(),
            bloom: BloomBuffers::empty(),
            cmdbuf: GpuCmdBuffer::empty(),
            gpu_caps: GpuCaps {
                api_version: 0x0002_0000,
                accel_flags: 0,
                gpu_class: 0,
                virgl_supported: 0,
                uma_integrated: 0,
                pat_wc_active: 0,
                max_texture_dim: 256,
                max_point_lights: 8,
                vram_budget_mb: 64,
                smp_cores: 1,
                submitted_cmdbufs: 0,
                last_fence: 0,
                backend_name: [0; 24],
            },
            caps_probed: false,
            quality: QualityPreset::AutoDrs,
            drs_tier: 2, // Start crisp at 75% + ZirvUpscale CAS, auto-adjusts to 100% or 50%
            drs_cooldown: 0,
            bloom_enabled: true,
            aces_enabled: true,
            textures_enabled: true,
            frame_start_ns: 0,
            fb_ptr: core::ptr::null_mut(),
            fb_stride: 0,
            fb_h: 0,
            vp_x: 0,
            vp_y: 0,
            vp_w: 0,
            vp_h: 0,
            out_x0: 0,
            out_y0: 0,
            out_x1: 0,
            out_y1: 0,
            rw: 0,
            rh: 0,
            clip_x0: 0,
            clip_y0: 0,
            clip_x1: 0,
            clip_y1: 0,
            camera: Camera::new(Vec3::new(0.0, 4.0, 10.0), Vec3::ZERO),
            lights: LightRig {
                sun_dir: Vec3::new(-0.3, 0.7, -0.6),
                sun_color: 0xFFE4B5,
                ambient_sky: 0x38BDF8,
                ambient_ground: 0x31104F,
                fog_color: 0x1B113B,
                fog_start: 38.0,
                fog_end: 145.0,
                sky_top: 0x05081B,
                sky_horizon: 0x3B1254,
                sun_glow: 0xF97316,
                point_lights: [crate::scene::PointLight::ZERO; 8],
                point_light_count: 0,
            },
            frustum: Frustum {
                pos: Vec3::ZERO,
                fwd: Vec3::new(0.0, 0.0, -1.0),
                right: Vec3::new(1.0, 0.0, 0.0),
                up: Vec3::UP,
                near: 0.4,
                far: 180.0,
                tan_y: 0.56,
                tan_x: 0.9,
            },
            view_mat: Mat4::IDENTITY,
            focal_y: 180.0,
            half_w: 160.0,
            half_h: 100.0,
            inv_depth_span: 1.0 / 180.0,
            ready: false,
            presented: false,
            stats: RenderStats {
                triangles_submitted: 0,
                triangles_drawn: 0,
                triangles_culled: 0,
                triangles_occluded: 0,
                triangles_clipped: 0,
                billboards_drawn: 0,
                lights_active: 0,
                frame_time_us: 0,
                render_scale_pct: 75,
                virgl_hw: false,
            },
        }
    }

    #[inline]
    pub fn set_quality(&mut self, preset: QualityPreset) {
        self.quality = preset;
        match preset {
            QualityPreset::Ultra => self.drs_tier = 3,
            QualityPreset::High => self.drs_tier = 2,
            QualityPreset::Performance => self.drs_tier = 0,
            QualityPreset::AutoDrs => {}
        }
    }

    #[inline]
    pub fn quality(&self) -> QualityPreset {
        self.quality
    }

    #[inline]
    pub fn set_bloom(&mut self, enable: bool) {
        self.bloom_enabled = enable;
    }

    #[inline]
    pub fn bloom_enabled(&self) -> bool {
        self.bloom_enabled
    }

    /// Backwards-compatible scale setter (`1` -> Ultra 100%, `2` -> Performance 50%).
    #[inline]
    pub fn set_render_scale(&mut self, scale: i32) {
        if scale <= 1 {
            self.set_quality(QualityPreset::Ultra);
        } else {
            self.set_quality(QualityPreset::Performance);
        }
    }

    #[inline]
    pub fn render_scale(&self) -> i32 {
        if self.active_scale_pct() >= 90 { 1 } else { 2 }
    }

    #[inline]
    pub fn active_scale_pct(&self) -> i32 {
        match self.quality {
            QualityPreset::Ultra => 100,
            QualityPreset::High => 75,
            QualityPreset::Performance => 50,
            QualityPreset::AutoDrs => DRS_PCTS[self.drs_tier.min(3)],
        }
    }

    #[inline]
    pub fn frustum(&self) -> Frustum {
        self.frustum
    }

    #[inline]
    pub fn lod_for(&self, center: Vec3) -> LodLevel {
        LodLevel::from_depth(self.frustum.depth_of(center))
    }

    #[inline]
    pub fn backend_short_tag(&self) -> &'static str {
        if self.gpu_caps.virgl_supported != 0 {
            "VirGL+SSE2"
        } else if self.gpu_caps.uma_integrated != 0 {
            "iGPU-UMA"
        } else if (self.gpu_caps.accel_flags & GpuAccelFlags::VIRTIO_2D_DMA) != 0 {
            "VirtIO+SSE2"
        } else if self.gpu_caps.pat_wc_active != 0 {
            "SSE2+WC"
        } else {
            "SSE2"
        }
    }

    /// Begin a Zirv3D v2.0 frame targeting `(vx, vy, vw, vh)` inside `comp`'s scene buffer.
    pub fn begin_frame(
        &mut self,
        comp: &mut FluxCompositor,
        vx: i32,
        vy: i32,
        vw: i32,
        vh: i32,
        camera: Camera,
        lights: LightRig,
    ) -> bool {
        if !self.caps_probed {
            self.caps_probed = true;
            if let Ok(caps) = sys::gpu_caps() {
                self.gpu_caps = caps;
            }
            let _ = self.atlas.ensure();
        }

        self.frame_start_ns = sys::clock_monotonic();
        let prev_us = self.stats.frame_time_us;
        self.stats = RenderStats {
            lights_active: lights.point_light_count as u32,
            frame_time_us: prev_us,
            render_scale_pct: self.active_scale_pct() as u32,
            virgl_hw: self.gpu_caps.virgl_supported != 0,
            ..RenderStats::default()
        };
        self.ready = false;
        self.presented = false;

        if vw <= 8 || vh <= 8 {
            return false;
        }
        let (fb_ptr, fb_w, fb_h, dirty_clip) = comp.raw_scene_target();
        if fb_ptr.is_null() {
            return false;
        }

        let vp_rect = DirtyRect::new(vx, vy, vw, vh)
            .clamp(fb_w, fb_h)
            .intersect(dirty_clip);
        if vp_rect.is_empty() {
            return false;
        }

        let pct = self.active_scale_pct();
        let rw = ((vw * pct) / 100).clamp(16, vw);
        let rh = ((vh * pct) / 100).clamp(16, vh);

        if !self.targets.ensure(rw, rh) {
            return false;
        }
        self.targets.clear_depth();

        self.fb_ptr = fb_ptr;
        self.fb_stride = fb_w;
        self.fb_h = fb_h;
        self.vp_x = vx;
        self.vp_y = vy;
        self.vp_w = vw;
        self.vp_h = vh;
        self.out_x0 = (vp_rect.x0 - vx).clamp(0, vw);
        self.out_y0 = (vp_rect.y0 - vy).clamp(0, vh);
        self.out_x1 = (vp_rect.x1 - vx).clamp(0, vw);
        self.out_y1 = (vp_rect.y1 - vy).clamp(0, vh);
        self.rw = rw;
        self.rh = rh;
        self.clip_x0 = ((self.out_x0 * rw) / vw).clamp(0, rw);
        self.clip_y0 = ((self.out_y0 * rh) / vh).clamp(0, rh);
        self.clip_x1 = ((self.out_x1 * rw + vw - 1) / vw).clamp(0, rw);
        self.clip_y1 = ((self.out_y1 * rh + vh - 1) / vh).clamp(0, rh);

        self.camera = camera;
        self.lights = lights;
        let aspect = (rw as f32) / max_f32(rh as f32, 1.0);
        self.frustum = Frustum::from_camera(camera, aspect);

        let base_view = Mat4::look_at(camera.pos, camera.target, camera.up);
        self.view_mat = if abs_f32(camera.roll) > 0.0005 {
            Mat4::rotate_z(camera.roll).mul(base_view)
        } else {
            base_view
        };

        let half_fov = clamp_f32(camera.fov_y * 0.5, 0.2, 1.35);
        self.half_w = (rw as f32) * 0.5;
        self.half_h = (rh as f32) * 0.5;
        self.focal_y = self.half_h / tan_f32(half_fov).max(0.15);
        let span = max_f32(camera.far - camera.near, 1.0);
        self.inv_depth_span = 65530.0 / span;

        if self.gpu_caps.virgl_supported != 0 {
            self.cmdbuf.reset();
            self.cmdbuf.encode_viewport(rw, rh);
        }

        self.ready = true;
        true
    }

    /// Finish the frame: run Selective HDR Bloom, ACES Filmic Tone Mapping, **ZirvUpscale CAS**
    /// presentation into `FluxCompositor`, optional VirGL hardware sync, and Auto-DRS tuning.
    pub fn end_frame(&mut self) {
        if !self.ready || self.presented {
            return;
        }
        self.presented = true;

        present_with_postfx(
            self.targets.color_ptr,
            self.rw,
            self.rh,
            self.fb_ptr,
            self.fb_stride,
            self.vp_x,
            self.vp_y,
            self.vp_w,
            self.vp_h,
            self.out_x0,
            self.out_y0,
            self.out_x1,
            self.out_y1,
            &mut self.bloom,
            self.bloom_enabled,
            self.aces_enabled,
        );

        if self.gpu_caps.virgl_supported != 0 {
            let _ = self.cmdbuf.submit();
        }

        // Real-time frame duration & responsive Auto-DRS hysteresis controller (targets 60 FPS = 16.6 ms)
        let elapsed_ns = sys::clock_monotonic().saturating_sub(self.frame_start_ns);
        let us = (elapsed_ns / 1000) as u32;
        self.stats.frame_time_us = us;
        self.stats.render_scale_pct = self.active_scale_pct() as u32;

        if self.quality == QualityPreset::AutoDrs {
            if self.drs_cooldown > 0 {
                self.drs_cooldown -= 1;
            } else if us > 34_000 && self.drs_tier > 0 {
                self.drs_tier -= 1;
                self.drs_cooldown = 4;
            } else if us > 18_500 && self.drs_tier > 0 {
                self.drs_tier -= 1;
                self.drs_cooldown = 10;
            } else if us < 8_500 && self.drs_tier < 3 {
                self.drs_tier += 1;
                self.drs_cooldown = 24;
            }
        }
    }

    #[inline(always)]
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    #[inline(always)]
    unsafe fn write_px(&self, lx: i32, ly: i32, color: u32) {
        *self.targets.color_ptr.add((ly * self.rw + lx) as usize) = color;
    }

    #[inline(always)]
    unsafe fn blend_px(&self, lx: i32, ly: i32, color: u32, alpha: u32) {
        let p = self.targets.color_ptr.add((ly * self.rw + lx) as usize);
        *p = blend_rgb_fast(*p, color, alpha);
    }

    /// Fast SSE2 16-pixel-per-iteration solid background clear into compact L2-resident color target.
    pub fn clear_solid(&mut self, color: u32) {
        if !self.ready {
            return;
        }
        if self.gpu_caps.virgl_supported != 0 {
            self.cmdbuf.encode_clear(color);
        }
        let span = (self.clip_x1 - self.clip_x0).max(0) as usize;
        for ly in self.clip_y0..self.clip_y1 {
            unsafe {
                let row = self.targets.color_ptr.add((ly * self.rw + self.clip_x0) as usize);
                fill_span_u32_sse2(row, span, color);
            }
        }
    }

    /// Render the procedural twilight sky dome, starfield, glowing synth sun disk, and horizon glow
    /// using SSE2 128-bit paired-pixel row bursts.
    pub fn draw_sky_and_sun(&mut self, horizon_offset_px: i32, sun_x_offset: f32, tick: u32) {
        if !self.ready {
            return;
        }
        let scale_f = (self.rw as f32) / max_f32(self.vp_w as f32, 1.0);
        let horizon_y = ((self.rh as f32) * 0.44) as i32 + ((horizon_offset_px as f32) * scale_f) as i32;
        let hy = horizon_y.clamp(8, self.rh - 8);
        let sun_cx = (self.rw as f32 * 0.5 + sun_x_offset * scale_f) as i32;
        let sun_cy = hy - ((28.0 * scale_f) as i32).max(10);
        let sun_r = (self.rh / 7).clamp(12, 64);
        let sun_r2 = sun_r * sun_r;
        let halo_r = sun_r + ((26.0 * scale_f) as i32).max(10);
        let halo_r2 = halo_r * halo_r;
        let halo_span = (halo_r2 - sun_r2).max(1);
        let span = (self.clip_x1 - self.clip_x0).max(0) as usize;

        for ly in self.clip_y0..self.clip_y1 {
            if ly < hy {
                let t = ((ly * 255) / hy.max(1)).clamp(0, 255) as u32;
                let t_curve = (t * t) >> 8;
                let sky_col = blend_rgb_fast(self.lights.sky_top, self.lights.sky_horizon, t_curve);
                let dy = ly - sun_cy;
                if dy.abs() > halo_r {
                    unsafe {
                        let row = self.targets.color_ptr.add((ly * self.rw + self.clip_x0) as usize);
                        fill_span_u32_sse2(row, span, sky_col);
                    }
                } else {
                    for lx in self.clip_x0..self.clip_x1 {
                        let dx = lx - sun_cx;
                        let d2 = dx * dx + dy * dy;
                        let col = if d2 <= sun_r2 {
                            let slice_gap = dy > 2 && ((dy * 2 + ((tick / 6) as i32 % 4)) % 7 < 2);
                            if slice_gap {
                                sky_col
                            } else {
                                let st = (((dy + sun_r) * 255) / (sun_r * 2).max(1)).clamp(0, 255) as u32;
                                blend_rgb_fast(0xFEF08A, 0xEC4899, st)
                            }
                        } else if d2 <= halo_r2 {
                            let halo = (255 - ((d2 - sun_r2) * 255 / halo_span)).clamp(0, 255) as u32;
                            blend_rgb_fast(sky_col, self.lights.sun_glow, (halo * 125) >> 8)
                        } else {
                            sky_col
                        };
                        unsafe { self.write_px(lx, ly, col) };
                    }
                }
            } else if ly == hy {
                unsafe {
                    let row = self.targets.color_ptr.add((ly * self.rw + self.clip_x0) as usize);
                    fill_span_u32_sse2(row, span, 0xEC4899);
                }
            } else {
                let gspan = (self.rh - hy).max(1);
                let gt = (((ly - hy) * 255) / gspan).clamp(0, 255) as u32;
                let ground_col = blend_rgb_fast(self.lights.fog_color, 0x060916, gt);
                unsafe {
                    let row = self.targets.color_ptr.add((ly * self.rw + self.clip_x0) as usize);
                    fill_span_u32_sse2(row, span, ground_col);
                }
            }
        }

        // Crisp twilight starfield
        let max_star_y = (hy - 8).max(4);
        for i in 0..44u32 {
            let h = i.wrapping_mul(2654435761);
            let sx = ((h >> 8) % (self.rw as u32).max(1)) as i32;
            let sy = ((h >> 19) % (max_star_y as u32).max(1)) as i32;
            if sx >= self.clip_x0 && sx < self.clip_x1 && sy >= self.clip_y0 && sy < self.clip_y1 {
                let scol = if ((tick / 5 + i * 7) % 10) < 7 {
                    if (i & 3) == 0 { 0xBAE6FD } else { 0xE2E8F0 }
                } else {
                    0x475569
                };
                unsafe { self.write_px(sx, sy, scol) };
            }
        }
    }

    #[inline(always)]
    fn project_view(&self, v: Vec3) -> ScreenVert {
        let d = max_f32(-v.z, self.camera.near);
        let inv_d = 1.0 / d;
        let sx = clamp_f32(self.half_w + v.x * inv_d * self.focal_y, -4096.0, 4096.0);
        let sy = clamp_f32(self.half_h - v.y * inv_d * self.focal_y, -4096.0, 4096.0);
        let z = clamp_f32((d - self.camera.near) * self.inv_depth_span, 0.0, 65534.0);
        ScreenVert { x: sx, y: sy, z }
    }

    #[inline(always)]
    fn project_view_uv(&self, v: Vec3, uv: Vec2) -> TexScreenVert {
        let d = max_f32(-v.z, self.camera.near);
        let inv_d = 1.0 / d;
        let sx = clamp_f32(self.half_w + v.x * inv_d * self.focal_y, -4096.0, 4096.0);
        let sy = clamp_f32(self.half_h - v.y * inv_d * self.focal_y, -4096.0, 4096.0);
        let z = clamp_f32((d - self.camera.near) * self.inv_depth_span, 0.0, 65534.0);
        TexScreenVert {
            x: sx,
            y: sy,
            z,
            inv_d,
            u_over_d: uv.x * inv_d,
            v_over_d: uv.y * inv_d,
        }
    }

    /// Submit a world-space 3D triangle shaded with Cook-Torrance PBR + 8 Dynamic Point Lights + Fog.
    pub fn draw_triangle_shaded(
        &mut self,
        w0: Vec3,
        w1: Vec3,
        w2: Vec3,
        mat: Material,
        double_sided: bool,
        shader: ShaderMode,
    ) {
        if !self.ready {
            return;
        }
        self.stats.triangles_submitted += 1;

        let e1 = w1.sub(w0);
        let e2 = w2.sub(w0);
        let mut normal = e1.cross(e2);
        let nlsq = normal.len_sq();
        if nlsq < 1e-10 {
            self.stats.triangles_culled += 1;
            return;
        }
        normal = normal.scale(crate::simd::hw_rsqrt_f32(nlsq));

        let facing = normal.dot(self.camera.pos.sub(w0));
        if facing <= 0.0 {
            if !double_sided {
                self.stats.triangles_culled += 1;
                return;
            }
            normal = normal.scale(-1.0);
        }

        let v0 = self.view_mat.transform_point(w0);
        let v1 = self.view_mat.transform_point(w1);
        let v2 = self.view_mat.transform_point(w2);

        let near = self.camera.near;
        let far = self.camera.far;
        let d0 = -v0.z;
        let d1 = -v1.z;
        let d2 = -v2.z;

        if (d0 < near && d1 < near && d2 < near) || (d0 > far && d1 > far && d2 > far) {
            self.stats.triangles_culled += 1;
            return;
        }

        let center = Vec3::new(
            (w0.x + w1.x + w2.x) * 0.3333333,
            (w0.y + w1.y + w2.y) * 0.3333333,
            (w0.z + w1.z + w2.z) * 0.3333333,
        );
        let avg_d = max_f32((d0 + d1 + d2) * 0.3333333, near);
        let color = shade_pbr(self.camera.pos, &self.lights, center, normal, avg_d, mat);
        let eff_shader = match shader {
            ShaderMode::BuildingWindows { win_col, seed } => ShaderMode::BuildingWindows {
                win_col: apply_fog_rgb(&self.lights, win_col, avg_d),
                seed,
            },
            other => other,
        };

        if d0 >= near && d1 >= near && d2 >= near {
            let s0 = self.project_view(v0);
            let s1 = self.project_view(v1);
            let s2 = self.project_view(v2);
            self.rasterize_screen_tri(s0, s1, s2, color, eff_shader);
            return;
        }

        self.stats.triangles_clipped += 1;
        let mut inside = [Vec3::ZERO; 3];
        let mut outside = [Vec3::ZERO; 3];
        let mut n_in = 0usize;
        let mut n_out = 0usize;
        for &v in &[v0, v1, v2] {
            if -v.z >= near {
                inside[n_in] = v;
                n_in += 1;
            } else {
                outside[n_out] = v;
                n_out += 1;
            }
        }

        let clip_edge = |a: Vec3, b: Vec3| -> Vec3 {
            let da = -a.z;
            let db = -b.z;
            let denom = db - da;
            let t = if abs_f32(denom) < 1e-6 {
                0.5
            } else {
                clamp_f32((near - da) / denom, 0.0, 1.0)
            };
            a.lerp(b, t)
        };

        if n_in == 1 && n_out == 2 {
            let c1 = clip_edge(inside[0], outside[0]);
            let c2 = clip_edge(inside[0], outside[1]);
            let s0 = self.project_view(inside[0]);
            let s1 = self.project_view(c1);
            let s2 = self.project_view(c2);
            self.rasterize_screen_tri(s0, s1, s2, color, eff_shader);
        } else if n_in == 2 && n_out == 1 {
            let c0 = clip_edge(inside[0], outside[0]);
            let c1 = clip_edge(inside[1], outside[0]);
            let s0 = self.project_view(inside[0]);
            let s1 = self.project_view(inside[1]);
            let sc0 = self.project_view(c0);
            let sc1 = self.project_view(c1);
            self.rasterize_screen_tri(s0, s1, sc0, color, eff_shader);
            self.rasterize_screen_tri(s1, sc1, sc0, color, eff_shader);
        }
    }

    #[inline]
    pub fn draw_triangle(
        &mut self,
        w0: Vec3,
        w1: Vec3,
        w2: Vec3,
        mat: Material,
        double_sided: bool,
    ) {
        self.draw_triangle_shaded(w0, w1, w2, mat, double_sided, ShaderMode::Flat);
    }

    #[inline]
    pub fn draw_quad(
        &mut self,
        w0: Vec3,
        w1: Vec3,
        w2: Vec3,
        w3: Vec3,
        mat: Material,
        double_sided: bool,
    ) {
        self.draw_triangle_shaded(w0, w1, w2, mat, double_sided, ShaderMode::Flat);
        self.draw_triangle_shaded(w0, w2, w3, mat, double_sided, ShaderMode::Flat);
    }

    /// Submit a **Perspective-Correct Mipmapped Textured + PBR Lit 3D Triangle**!
    #[allow(clippy::too_many_arguments)]
    pub fn draw_triangle_textured(
        &mut self,
        w0: Vec3,
        uv0: Vec2,
        w1: Vec3,
        uv1: Vec2,
        w2: Vec3,
        uv2: Vec2,
        mat: Material,
        tex: TexId,
        double_sided: bool,
    ) {
        if !self.ready {
            return;
        }
        if !self.textures_enabled || tex == TexId::None {
            self.draw_triangle(w0, w1, w2, mat, double_sided);
            return;
        }
        self.stats.triangles_submitted += 1;

        let e1 = w1.sub(w0);
        let e2 = w2.sub(w0);
        let mut normal = e1.cross(e2);
        let nlsq = normal.len_sq();
        if nlsq < 1e-10 {
            self.stats.triangles_culled += 1;
            return;
        }
        normal = normal.scale(crate::simd::hw_rsqrt_f32(nlsq));

        let facing = normal.dot(self.camera.pos.sub(w0));
        if facing <= 0.0 {
            if !double_sided {
                self.stats.triangles_culled += 1;
                return;
            }
            normal = normal.scale(-1.0);
        }

        let v0 = self.view_mat.transform_point(w0);
        let v1 = self.view_mat.transform_point(w1);
        let v2 = self.view_mat.transform_point(w2);

        let near = self.camera.near;
        let far = self.camera.far;
        let d0 = -v0.z;
        let d1 = -v1.z;
        let d2 = -v2.z;

        if (d0 < near && d1 < near && d2 < near) || (d0 > far && d1 > far && d2 > far) {
            self.stats.triangles_culled += 1;
            return;
        }

        let center = Vec3::new(
            (w0.x + w1.x + w2.x) * 0.3333333,
            (w0.y + w1.y + w2.y) * 0.3333333,
            (w0.z + w1.z + w2.z) * 0.3333333,
        );
        let avg_d = max_f32((d0 + d1 + d2) * 0.3333333, near);

        // Automatic distance mipmap LOD (keeps distant geometry crisp, shimmer-free, and L2-cached!)
        let mip = if avg_d < 22.0 {
            0usize
        } else if avg_d < 50.0 {
            1usize
        } else if avg_d < 92.0 {
            2usize
        } else {
            3usize
        };

        // Compute PBR lit color BEFORE fog, then fog after texture modulation (preserves rich shadows!)
        let mut un_fogged_lights = self.lights;
        un_fogged_lights.fog_start = 1e6;
        let lit_col = shade_pbr(self.camera.pos, &un_fogged_lights, center, normal, avg_d, mat);
        let fog_alpha = if avg_d > self.lights.fog_start {
            let span = max_f32(self.lights.fog_end - self.lights.fog_start, 1.0);
            (clamp_f32((avg_d - self.lights.fog_start) / span, 0.0, 0.94) * 255.0) as u32
        } else {
            0
        };

        if d0 >= near && d1 >= near && d2 >= near {
            let s0 = self.project_view_uv(v0, uv0);
            let s1 = self.project_view_uv(v1, uv1);
            let s2 = self.project_view_uv(v2, uv2);
            self.rasterize_textured_tri(s0, s1, s2, lit_col, fog_alpha, tex, mip);
            return;
        }

        self.stats.triangles_clipped += 1;
        let verts = [
            ClipVertUv { v: v0, uv: uv0 },
            ClipVertUv { v: v1, uv: uv1 },
            ClipVertUv { v: v2, uv: uv2 },
        ];
        let mut inside = [verts[0]; 3];
        let mut outside = [verts[0]; 3];
        let mut n_in = 0usize;
        let mut n_out = 0usize;
        for &cv in &verts {
            if -cv.v.z >= near {
                inside[n_in] = cv;
                n_in += 1;
            } else {
                outside[n_out] = cv;
                n_out += 1;
            }
        }

        let clip_edge = |a: ClipVertUv, b: ClipVertUv| -> ClipVertUv {
            let da = -a.v.z;
            let db = -b.v.z;
            let denom = db - da;
            let t = if abs_f32(denom) < 1e-6 {
                0.5
            } else {
                clamp_f32((near - da) / denom, 0.0, 1.0)
            };
            ClipVertUv {
                v: a.v.lerp(b.v, t),
                uv: Vec2::new(a.uv.x + (b.uv.x - a.uv.x) * t, a.uv.y + (b.uv.y - a.uv.y) * t),
            }
        };

        if n_in == 1 && n_out == 2 {
            let c1 = clip_edge(inside[0], outside[0]);
            let c2 = clip_edge(inside[0], outside[1]);
            let s0 = self.project_view_uv(inside[0].v, inside[0].uv);
            let s1 = self.project_view_uv(c1.v, c1.uv);
            let s2 = self.project_view_uv(c2.v, c2.uv);
            self.rasterize_textured_tri(s0, s1, s2, lit_col, fog_alpha, tex, mip);
        } else if n_in == 2 && n_out == 1 {
            let ca = clip_edge(inside[0], outside[0]);
            let cb = clip_edge(inside[1], outside[0]);
            let s0 = self.project_view_uv(inside[0].v, inside[0].uv);
            let s1 = self.project_view_uv(inside[1].v, inside[1].uv);
            let sa = self.project_view_uv(ca.v, ca.uv);
            let sb = self.project_view_uv(cb.v, cb.uv);
            self.rasterize_textured_tri(s0, s1, sa, lit_col, fog_alpha, tex, mip);
            self.rasterize_textured_tri(s1, sb, sa, lit_col, fog_alpha, tex, mip);
        }
    }

    /// Submit a Perspective-Correct Mipmapped Textured 3D Quad with UV tiling `(u_rep, v_rep)`.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn draw_quad_textured(
        &mut self,
        w0: Vec3,
        w1: Vec3,
        w2: Vec3,
        w3: Vec3,
        mat: Material,
        tex: TexId,
        u_rep: f32,
        v_rep: f32,
        double_sided: bool,
    ) {
        let uv0 = Vec2::new(0.0, v_rep);
        let uv1 = Vec2::new(u_rep, v_rep);
        let uv2 = Vec2::new(u_rep, 0.0);
        let uv3 = Vec2::new(0.0, 0.0);
        self.draw_triangle_textured(w0, uv0, w1, uv1, w2, uv2, mat, tex, double_sided);
        self.draw_triangle_textured(w0, uv0, w2, uv2, w3, uv3, mat, tex, double_sided);
    }

    /// Submit a 3D building facade quad with procedural illuminated architectural window grids!
    #[inline]
    pub fn draw_quad_windows(
        &mut self,
        w0: Vec3,
        w1: Vec3,
        w2: Vec3,
        w3: Vec3,
        mat: Material,
        win_col: u32,
        seed: u32,
    ) {
        let sh = ShaderMode::BuildingWindows { win_col, seed };
        self.draw_triangle_shaded(w0, w1, w2, mat, false, sh);
        self.draw_triangle_shaded(w0, w2, w3, mat, false, sh);
    }

    /// Render a soft AAA contact ground shadow blob under a vehicle, building, tree, or character.
    pub fn draw_contact_shadow(&mut self, world_pos: Vec3, radius_x: f32, radius_z: f32, strength: u32) {
        if !self.ready || strength == 0 {
            return;
        }
        let v = self.view_mat.transform_point(world_pos);
        let d = -v.z;
        if d < self.camera.near + 0.2 || d > self.camera.far * 0.75 {
            return;
        }
        let sv = self.project_view(v);
        let rx = ((radius_x * self.focal_y) / d) as i32;
        let ry = (((radius_z * 0.45) * self.focal_y) / d) as i32;
        if rx <= 1 || ry <= 1 || rx > self.rw {
            return;
        }
        let cx = sv.x as i32;
        let cy = sv.y as i32;
        let z_val = clamp_f32(sv.z - 12.0, 0.0, 65534.0) as u16;
        let x0 = (cx - rx).max(self.clip_x0);
        let x1 = (cx + rx + 1).min(self.clip_x1);
        let y0 = (cy - ry).max(self.clip_y0);
        let y1 = (cy + ry + 1).min(self.clip_y1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let rx2 = (rx * rx).max(1) as i64;
        let ry2 = (ry * ry).max(1) as i64;
        let lim = rx2 * ry2;
        for py in y0..y1 {
            let dy = (py - cy) as i64;
            let dy_term = dy * dy * rx2;
            let row = (py * self.rw) as usize;
            for px in x0..x1 {
                let dx = (px - cx) as i64;
                let dist = dx * dx * ry2 + dy_term;
                if dist <= lim {
                    let z_at = unsafe { *self.targets.z_ptr.add(row + px as usize) };
                    if z_val <= z_at.saturating_add(48) {
                        let a = (strength * ((lim - dist) as u32)) / (lim as u32).max(1);
                        unsafe { self.blend_px(px, py, 0x04070F, a) };
                    }
                }
            }
        }
    }

    /// Submit a **Gouraud per-vertex color & per-vertex fog** 3D triangle.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_triangle_gouraud(
        &mut self,
        w0: Vec3,
        c0: u32,
        w1: Vec3,
        c1: u32,
        w2: Vec3,
        c2: u32,
        double_sided: bool,
    ) {
        if !self.ready {
            return;
        }
        self.stats.triangles_submitted += 1;

        if !double_sided {
            let n = w1.sub(w0).cross(w2.sub(w0));
            if n.dot(self.camera.pos.sub(w0)) <= 0.0 {
                self.stats.triangles_culled += 1;
                return;
            }
        }

        let v0 = self.view_mat.transform_point(w0);
        let v1 = self.view_mat.transform_point(w1);
        let v2 = self.view_mat.transform_point(w2);

        let near = self.camera.near;
        let far = self.camera.far;
        let d0 = -v0.z;
        let d1 = -v1.z;
        let d2 = -v2.z;

        if (d0 < near && d1 < near && d2 < near) || (d0 > far && d1 > far && d2 > far) {
            self.stats.triangles_culled += 1;
            return;
        }

        let f0 = apply_fog_rgb(&self.lights, c0, max_f32(d0, near));
        let f1 = apply_fog_rgb(&self.lights, c1, max_f32(d1, near));
        let f2 = apply_fog_rgb(&self.lights, c2, max_f32(d2, near));

        let to_gv = |sv: ScreenVert, col: u32| -> GouraudVert {
            GouraudVert {
                x: sv.x as i32,
                y: sv.y as i32,
                z: clamp_f32(sv.z, 0.0, 65534.0) as i32,
                r: ((col >> 16) & 0xFF) as i32,
                g: ((col >> 8) & 0xFF) as i32,
                b: (col & 0xFF) as i32,
            }
        };

        if d0 >= near && d1 >= near && d2 >= near {
            let g0 = to_gv(self.project_view(v0), f0);
            let g1 = to_gv(self.project_view(v1), f1);
            let g2 = to_gv(self.project_view(v2), f2);
            self.rasterize_gouraud_tri(g0, g1, g2);
            return;
        }

        self.stats.triangles_clipped += 1;
        let verts = [
            ClipVertCol { v: v0, col: f0 },
            ClipVertCol { v: v1, col: f1 },
            ClipVertCol { v: v2, col: f2 },
        ];
        let mut inside = [verts[0]; 3];
        let mut outside = [verts[0]; 3];
        let mut n_in = 0usize;
        let mut n_out = 0usize;
        for &cv in &verts {
            if -cv.v.z >= near {
                inside[n_in] = cv;
                n_in += 1;
            } else {
                outside[n_out] = cv;
                n_out += 1;
            }
        }

        let clip_edge = |a: ClipVertCol, b: ClipVertCol| -> ClipVertCol {
            let da = -a.v.z;
            let db = -b.v.z;
            let denom = db - da;
            let t = if abs_f32(denom) < 1e-6 {
                0.5
            } else {
                clamp_f32((near - da) / denom, 0.0, 1.0)
            };
            ClipVertCol {
                v: a.v.lerp(b.v, t),
                col: lerp_rgb_f32(a.col, b.col, t),
            }
        };

        if n_in == 1 && n_out == 2 {
            let c1 = clip_edge(inside[0], outside[0]);
            let c2 = clip_edge(inside[0], outside[1]);
            let g0 = to_gv(self.project_view(inside[0].v), inside[0].col);
            let g1 = to_gv(self.project_view(c1.v), c1.col);
            let g2 = to_gv(self.project_view(c2.v), c2.col);
            self.rasterize_gouraud_tri(g0, g1, g2);
        } else if n_in == 2 && n_out == 1 {
            let ca = clip_edge(inside[0], outside[0]);
            let cb = clip_edge(inside[1], outside[0]);
            let g0 = to_gv(self.project_view(inside[0].v), inside[0].col);
            let g1 = to_gv(self.project_view(inside[1].v), inside[1].col);
            let ga = to_gv(self.project_view(ca.v), ca.col);
            let gb = to_gv(self.project_view(cb.v), cb.col);
            self.rasterize_gouraud_tri(g0, g1, ga);
            self.rasterize_gouraud_tri(g1, gb, ga);
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn draw_quad_gouraud(
        &mut self,
        w0: Vec3,
        c0: u32,
        w1: Vec3,
        c1: u32,
        w2: Vec3,
        c2: u32,
        w3: Vec3,
        c3: u32,
        double_sided: bool,
    ) {
        self.draw_triangle_gouraud(w0, c0, w1, c1, w2, c2, double_sided);
        self.draw_triangle_gouraud(w0, c0, w2, c2, w3, c3, double_sided);
    }

    /// **Hardware SSE2 + Hi-Z Occlusion-Culled Scanline Triangle Rasterizer**.
    fn rasterize_screen_tri(
        &mut self,
        a: ScreenVert,
        b: ScreenVert,
        c: ScreenVert,
        color: u32,
        shader: ShaderMode,
    ) {
        let mut v0 = (a.x as i32, a.y as i32, clamp_f32(a.z, 0.0, 65534.0) as i32);
        let mut v1 = (b.x as i32, b.y as i32, clamp_f32(b.z, 0.0, 65534.0) as i32);
        let mut v2 = (c.x as i32, c.y as i32, clamp_f32(c.z, 0.0, 65534.0) as i32);

        let min_x = v0.0.min(v1.0).min(v2.0).max(self.clip_x0);
        let max_x = (v0.0.max(v1.0).max(v2.0) + 1).min(self.clip_x1);
        let min_y = v0.1.min(v1.1).min(v2.1).max(self.clip_y0);
        let max_y = (v0.1.max(v1.1).max(v2.1) + 1).min(self.clip_y1);

        if min_x >= max_x || min_y >= max_y {
            return;
        }

        // O(1) 16x16 Hi-Z Early-Z Occlusion Rejection!
        let min_z = v0.2.min(v1.2).min(v2.2).clamp(0, 65534) as u16;
        if self.targets.is_occluded(min_x, min_y, max_x, max_y, min_z) {
            self.stats.triangles_occluded += 1;
            return;
        }

        if v1.1 < v0.1 { core::mem::swap(&mut v0, &mut v1); }
        if v2.1 < v0.1 { core::mem::swap(&mut v0, &mut v2); }
        if v2.1 < v1.1 { core::mem::swap(&mut v1, &mut v2); }

        let total_h = v2.1 - v0.1;
        if total_h <= 0 {
            return;
        }
        self.stats.triangles_drawn += 1;

        let y_start = v0.1.max(self.clip_y0);
        let y_end = (v2.1 + 1).min(self.clip_y1);
        if y_start >= y_end {
            return;
        }

        let dx_long = (((v2.0 - v0.0) as i64) << 16) / (total_h as i64);
        let dz_long = (((v2.2 - v0.2) as i64) << 15) / (total_h as i64);
        let top_h = v1.1 - v0.1;
        let bot_h = v2.1 - v1.1;
        let dx_top = if top_h > 0 { (((v1.0 - v0.0) as i64) << 16) / (top_h as i64) } else { 0 };
        let dz_top = if top_h > 0 { (((v1.2 - v0.2) as i64) << 15) / (top_h as i64) } else { 0 };
        let dx_bot = if bot_h > 0 { (((v2.0 - v1.0) as i64) << 16) / (bot_h as i64) } else { 0 };
        let dz_bot = if bot_h > 0 { (((v2.2 - v1.2) as i64) << 15) / (bot_h as i64) } else { 0 };

        let rw = self.rw;
        let mut x_long = ((v0.0 as i64) << 16) + dx_long * ((y_start - v0.1) as i64);
        let mut z_long = ((v0.2 as i64) << 15) + dz_long * ((y_start - v0.1) as i64);

        // Track fully covered inner tile spans to conservatively tighten Hi-Z on large occluders
        let max_z = v0.2.max(v1.2).max(v2.2).clamp(0, 65534) as u16;
        let track_occluder = (max_x - min_x) >= 32 && (max_y - min_y) >= 32;
        let mut cov_x0 = self.clip_x0;
        let mut cov_x1 = self.clip_x1;
        let mut cur_tile_y = y_start >> HIZ_SHIFT;
        let mut tile_rows_ok = 0i32;

        for ly in y_start..y_end {
            let (x_short, z_short) = if ly < v1.1 && top_h > 0 {
                let dy = (ly - v0.1) as i64;
                (((v0.0 as i64) << 16) + dx_top * dy, ((v0.2 as i64) << 15) + dz_top * dy)
            } else if bot_h > 0 {
                let dy = (ly - v1.1) as i64;
                (((v1.0 as i64) << 16) + dx_bot * dy, ((v1.2 as i64) << 15) + dz_bot * dy)
            } else {
                ((v1.0 as i64) << 16, (v1.2 as i64) << 15)
            };

            let (xl_fp, zl_fp, xr_fp, zr_fp) = if x_long <= x_short {
                (x_long, z_long, x_short, z_short)
            } else {
                (x_short, z_short, x_long, z_long)
            };

            let xl = (xl_fp >> 16) as i32;
            let xr = (xr_fp >> 16) as i32;
            let x0 = xl.max(self.clip_x0);
            let x1 = (xr + 1).min(self.clip_x1);

            if x0 < x1 {
                let span_full = (xr - xl).max(1) as i64;
                let dz_fp = ((zr_fp - zl_fp) / span_full) as i32;
                let mut z_fp = (zl_fp as i32).wrapping_add(dz_fp.wrapping_mul(x0 - xl));
                let row_off = (ly * rw + x0) as usize;
                let mut zp = unsafe { self.targets.z_ptr.add(row_off) };
                let mut fb = unsafe { self.targets.color_ptr.add(row_off) };
                let count = (x1 - x0) as usize;

                let win_row = match shader {
                    ShaderMode::BuildingWindows { win_col, seed } => {
                        let wy = ly - v0.1;
                        if wy > 2 && (wy & 7) >= 3 && (wy & 7) <= 5 {
                            Some((win_col, seed ^ ((wy as u32 >> 3).wrapping_mul(0x9E37_79B9))))
                        } else {
                            None
                        }
                    }
                    _ => None,
                };

                if let Some((wcol, row_hash)) = win_row {
                    for i in 0..count {
                        let z_u16 = (z_fp.max(0) >> 15) as u16;
                        unsafe {
                            if z_u16 <= *zp {
                                *zp = z_u16;
                                let wx = (x0 - xl + i as i32) & 7;
                                let cell = ((x0 - xl + i as i32) >> 3) as u32;
                                let lit = ((row_hash ^ cell.wrapping_mul(0x45D9F3B)) & 3) != 0;
                                *fb = if lit && wx >= 2 && wx <= 5 { wcol } else { color };
                            }
                            zp = zp.add(1);
                            fb = fb.add(1);
                        }
                        z_fp = z_fp.wrapping_add(dz_fp);
                    }
                } else {
                    // Hardware SSE2 4-pixel-wide Z-buffered span burst!
                    unsafe {
                        raster_span_flat_sse2(zp, fb, count, z_fp, dz_fp, color);
                    }
                }

                if track_occluder {
                    let ty = ly >> HIZ_SHIFT;
                    if ty != cur_tile_y {
                        if tile_rows_ok == 16 && cov_x0 + 16 <= cov_x1 {
                            let tx0 = (cov_x0 + 15) >> HIZ_SHIFT;
                            let tx1 = (cov_x1 >> HIZ_SHIFT) - 1;
                            self.targets.seal_tile_range(tx0, cur_tile_y, tx1, cur_tile_y, max_z);
                        }
                        cur_tile_y = ty;
                        cov_x0 = x0;
                        cov_x1 = x1;
                        tile_rows_ok = if (ly & 15) == 0 { 1 } else { 0 };
                    } else if tile_rows_ok > 0 {
                        cov_x0 = cov_x0.max(x0);
                        cov_x1 = cov_x1.min(x1);
                        tile_rows_ok += 1;
                    }
                }
            }

            x_long += dx_long;
            z_long += dz_long;
        }
    }

    /// **100% Pure-Integer 32px Perspective-Subdivided Mipmapped Textured + PBR + Fog Rasterizer**!
    ///
    /// ZERO `f32` operations inside the scanline/span loop (bypassing `+soft-float` overhead on
    /// `x86_64-unknown-none`)! Evaluates exact perspective `(u, v) = (u/z, v/z) / (1/z)` every
    /// 32 pixels with 1 single hardware `idiv`, and indexes the L2-resident mipmap directly.
    #[allow(clippy::too_many_arguments)]
    fn rasterize_textured_tri(
        &mut self,
        mut v0: TexScreenVert,
        mut v1: TexScreenVert,
        mut v2: TexScreenVert,
        lit_col: u32,
        fog_alpha: u32,
        tex: TexId,
        mip: usize,
    ) {
        let Some((tex_base, tex_mask, tex_shift)) = self.atlas.mip_raw(tex, mip) else {
            return;
        };

        let min_x = (v0.x.min(v1.x).min(v2.x) as i32).max(self.clip_x0);
        let max_x = ((v0.x.max(v1.x).max(v2.x) as i32) + 1).min(self.clip_x1);
        let min_y = (v0.y.min(v1.y).min(v2.y) as i32).max(self.clip_y0);
        let max_y = ((v0.y.max(v1.y).max(v2.y) as i32) + 1).min(self.clip_y1);

        if min_x >= max_x || min_y >= max_y {
            return;
        }

        let min_z = clamp_f32(v0.z.min(v1.z).min(v2.z), 0.0, 65534.0) as u16;
        if self.targets.is_occluded(min_x, min_y, max_x, max_y, min_z) {
            self.stats.triangles_occluded += 1;
            return;
        }

        if v1.y < v0.y { core::mem::swap(&mut v0, &mut v1); }
        if v2.y < v0.y { core::mem::swap(&mut v0, &mut v2); }
        if v2.y < v1.y { core::mem::swap(&mut v1, &mut v2); }

        let y0_i = v0.y as i32;
        let y1_i = v1.y as i32;
        let y2_i = v2.y as i32;
        let total_h = y2_i - y0_i;
        if total_h <= 0 {
            return;
        }
        self.stats.triangles_drawn += 1;

        let y_start = y0_i.max(self.clip_y0);
        let y_end = (y2_i + 1).min(self.clip_y1);
        if y_start >= y_end {
            return;
        }

        // Convert vertex attributes ONCE into pure 64-bit integer fixed-point:
        // x: Q16, z: Q15, w (1/d): Q24, u_tex/d & v_tex/d: Q20
        // Ratio: `(u_q << 20) / w_q == u_tex << 16` (exact Q16 texel coords!)
        let tex_dim = (64 >> mip.min(3)) as f32;
        let uv_scale = tex_dim * 1_048_576.0;
        let w_scale = 16_777_216.0;

        let vx0 = (v0.x as i64) << 16;
        let vx1 = (v1.x as i64) << 16;
        let vx2 = (v2.x as i64) << 16;
        let vz0 = (v0.z as i64) << 15;
        let vz1 = (v1.z as i64) << 15;
        let vz2 = (v2.z as i64) << 15;
        let vw0 = (v0.inv_d * w_scale) as i64;
        let vw1 = (v1.inv_d * w_scale) as i64;
        let vw2 = (v2.inv_d * w_scale) as i64;
        let vu0 = (v0.u_over_d * uv_scale) as i64;
        let vu1 = (v1.u_over_d * uv_scale) as i64;
        let vu2 = (v2.u_over_d * uv_scale) as i64;
        let vv0 = (v0.v_over_d * uv_scale) as i64;
        let vv1 = (v1.v_over_d * uv_scale) as i64;
        let vv2 = (v2.v_over_d * uv_scale) as i64;

        let th = total_h as i64;
        let dx_l = (vx2 - vx0) / th;
        let dz_l = (vz2 - vz0) / th;
        let dw_l = (vw2 - vw0) / th;
        let du_l = (vu2 - vu0) / th;
        let dv_l = (vv2 - vv0) / th;

        let top_h = y1_i - y0_i;
        let bot_h = y2_i - y1_i;
        let (dx_t, dz_t, dw_t, du_t, dv_t) = if top_h > 0 {
            let h = top_h as i64;
            ((vx1 - vx0) / h, (vz1 - vz0) / h, (vw1 - vw0) / h, (vu1 - vu0) / h, (vv1 - vv0) / h)
        } else {
            (0, 0, 0, 0, 0)
        };
        let (dx_b, dz_b, dw_b, du_b, dv_b) = if bot_h > 0 {
            let h = bot_h as i64;
            ((vx2 - vx1) / h, (vz2 - vz1) / h, (vw2 - vw1) / h, (vu2 - vu1) / h, (vv2 - vv1) / h)
        } else {
            (0, 0, 0, 0, 0)
        };

        let fog_col = self.lights.fog_color;
        let lit_r = (lit_col >> 16) & 0xFF;
        let lit_g = (lit_col >> 8) & 0xFF;
        let lit_b = lit_col & 0xFF;
        let rw = self.rw;
        let max_z = clamp_f32(v0.z.max(v1.z).max(v2.z), 0.0, 65534.0) as u16;
        let track_occluder = (max_x - min_x) >= 32 && (max_y - min_y) >= 32;
        let mut cov_x0 = self.clip_x0;
        let mut cov_x1 = self.clip_x1;
        let mut cur_tile_y = y_start >> HIZ_SHIFT;
        let mut tile_rows_ok = 0i32;

        let dy0 = (y_start - y0_i) as i64;
        let mut xl_e = vx0 + dx_l * dy0;
        let mut zl_e = vz0 + dz_l * dy0;
        let mut wl_e = vw0 + dw_l * dy0;
        let mut ul_e = vu0 + du_l * dy0;
        let mut vl_e = vv0 + dv_l * dy0;

        for ly in y_start..y_end {
            let (xs, zs, ws, us, vs) = if ly < y1_i && top_h > 0 {
                let d = (ly - y0_i) as i64;
                (vx0 + dx_t * d, vz0 + dz_t * d, vw0 + dw_t * d, vu0 + du_t * d, vv0 + dv_t * d)
            } else if bot_h > 0 {
                let d = (ly - y1_i) as i64;
                (vx1 + dx_b * d, vz1 + dz_b * d, vw1 + dw_b * d, vu1 + du_b * d, vv1 + dv_b * d)
            } else {
                (vx1, vz1, vw1, vu1, vv1)
            };

            let (x0_fp, z0_fp, w0_q, u0_q, v0_q, x1_fp, z1_fp, w1_q, u1_q, v1_q) = if xl_e <= xs {
                (xl_e, zl_e, wl_e, ul_e, vl_e, xs, zs, ws, us, vs)
            } else {
                (xs, zs, ws, us, vs, xl_e, zl_e, wl_e, ul_e, vl_e)
            };

            let xl = (x0_fp >> 16) as i32;
            let xr = (x1_fp >> 16) as i32;
            let x0 = xl.max(self.clip_x0);
            let x1 = (xr + 1).min(self.clip_x1);

            if x0 < x1 {
                let span_full = (xr - xl).max(1) as i64;
                let dz_fp = ((z1_fp - z0_fp) / span_full) as i32;
                let dw_dx = (w1_q - w0_q) / span_full;
                let du_dx = (u1_q - u0_q) / span_full;
                let dv_dx = (v1_q - v0_q) / span_full;

                let skip = (x0 - xl) as i64;
                let mut z_fp = (z0_fp as i32).wrapping_add(dz_fp.wrapping_mul(skip as i32));
                let mut cur_w = w0_q + dw_dx * skip;
                let mut cur_u = u0_q + du_dx * skip;
                let mut cur_v = v0_q + dv_dx * skip;

                let row_off = (ly * rw + x0) as usize;
                let mut zp = unsafe { self.targets.z_ptr.add(row_off) };
                let mut fb = unsafe { self.targets.color_ptr.add(row_off) };

                // Initial perspective-correct Q16 texel coords (1 integer divide)
                let w_safe0 = cur_w.max(64);
                let mut u0_fp = ((cur_u << 20) / w_safe0) as i32;
                let mut v0_fp = ((cur_v << 20) / w_safe0) as i32;

                let mut rem = x1 - x0;
                while rem > 0 {
                    let seg = rem.min(32);
                    let seg64 = seg as i64;
                    cur_w += dw_dx * seg64;
                    cur_u += du_dx * seg64;
                    cur_v += dv_dx * seg64;

                    let w_safe1 = cur_w.max(64);
                    let u1_fp = ((cur_u << 20) / w_safe1) as i32;
                    let v1_fp = ((cur_v << 20) / w_safe1) as i32;

                    let (du_step, dv_step) = if seg == 32 {
                        ((u1_fp.wrapping_sub(u0_fp)) >> 5, (v1_fp.wrapping_sub(v0_fp)) >> 5)
                    } else {
                        ((u1_fp.wrapping_sub(u0_fp)) / seg, (v1_fp.wrapping_sub(v0_fp)) / seg)
                    };
                    let mut u_fp = u0_fp;
                    let mut v_fp = v0_fp;

                    if fog_alpha == 0 {
                        for _ in 0..seg {
                            let z_u16 = (z_fp.max(0) >> 15) as u16;
                            unsafe {
                                if z_u16 <= *zp {
                                    *zp = z_u16;
                                    let tx = ((u_fp >> 16) as usize) & tex_mask;
                                    let ty = ((v_fp >> 16) as usize) & tex_mask;
                                    let texel = *tex_base.add((ty << tex_shift) | tx);
                                    let r = (lit_r * ((texel >> 16) & 0xFF)) >> 8;
                                    let g = (lit_g * ((texel >> 8) & 0xFF)) >> 8;
                                    let b = (lit_b * (texel & 0xFF)) >> 8;
                                    *fb = (r << 16) | (g << 8) | b;
                                }
                                zp = zp.add(1);
                                fb = fb.add(1);
                            }
                            z_fp = z_fp.wrapping_add(dz_fp);
                            u_fp = u_fp.wrapping_add(du_step);
                            v_fp = v_fp.wrapping_add(dv_step);
                        }
                    } else {
                        for _ in 0..seg {
                            let z_u16 = (z_fp.max(0) >> 15) as u16;
                            unsafe {
                                if z_u16 <= *zp {
                                    *zp = z_u16;
                                    let tx = ((u_fp >> 16) as usize) & tex_mask;
                                    let ty = ((v_fp >> 16) as usize) & tex_mask;
                                    let texel = *tex_base.add((ty << tex_shift) | tx);
                                    let r = (lit_r * ((texel >> 16) & 0xFF)) >> 8;
                                    let g = (lit_g * ((texel >> 8) & 0xFF)) >> 8;
                                    let b = (lit_b * (texel & 0xFF)) >> 8;
                                    *fb = blend_rgb_fast((r << 16) | (g << 8) | b, fog_col, fog_alpha);
                                }
                                zp = zp.add(1);
                                fb = fb.add(1);
                            }
                            z_fp = z_fp.wrapping_add(dz_fp);
                            u_fp = u_fp.wrapping_add(du_step);
                            v_fp = v_fp.wrapping_add(dv_step);
                        }
                    }

                    u0_fp = u1_fp;
                    v0_fp = v1_fp;
                    rem -= seg;
                }

                if track_occluder {
                    let ty = ly >> HIZ_SHIFT;
                    if ty != cur_tile_y {
                        if tile_rows_ok == 16 && cov_x0 + 16 <= cov_x1 {
                            let tx0 = (cov_x0 + 15) >> HIZ_SHIFT;
                            let tx1 = (cov_x1 >> HIZ_SHIFT) - 1;
                            self.targets.seal_tile_range(tx0, cur_tile_y, tx1, cur_tile_y, max_z);
                        }
                        cur_tile_y = ty;
                        cov_x0 = x0;
                        cov_x1 = x1;
                        tile_rows_ok = if (ly & 15) == 0 { 1 } else { 0 };
                    } else if tile_rows_ok > 0 {
                        cov_x0 = cov_x0.max(x0);
                        cov_x1 = cov_x1.min(x1);
                        tile_rows_ok += 1;
                    }
                }
            }

            xl_e += dx_l;
            zl_e += dz_l;
            wl_e += dw_l;
            ul_e += du_l;
            vl_e += dv_l;
        }
    }

    /// Pure-integer fixed-point **Gouraud Smooth-Shaded** Z-buffered scanline triangle rasterizer.
    fn rasterize_gouraud_tri(&mut self, mut v0: GouraudVert, mut v1: GouraudVert, mut v2: GouraudVert) {
        let min_x = v0.x.min(v1.x).min(v2.x).max(self.clip_x0);
        let max_x = (v0.x.max(v1.x).max(v2.x) + 1).min(self.clip_x1);
        let min_y = v0.y.min(v1.y).min(v2.y).max(self.clip_y0);
        let max_y = (v0.y.max(v1.y).max(v2.y) + 1).min(self.clip_y1);

        if min_x >= max_x || min_y >= max_y {
            return;
        }
        let min_z = v0.z.min(v1.z).min(v2.z).clamp(0, 65534) as u16;
        if self.targets.is_occluded(min_x, min_y, max_x, max_y, min_z) {
            self.stats.triangles_occluded += 1;
            return;
        }

        if v1.y < v0.y { core::mem::swap(&mut v0, &mut v1); }
        if v2.y < v0.y { core::mem::swap(&mut v0, &mut v2); }
        if v2.y < v1.y { core::mem::swap(&mut v1, &mut v2); }

        let total_h = v2.y - v0.y;
        if total_h <= 0 {
            return;
        }
        self.stats.triangles_drawn += 1;

        let y_start = v0.y.max(self.clip_y0);
        let y_end = (v2.y + 1).min(self.clip_y1);
        if y_start >= y_end {
            return;
        }

        let th = total_h as i64;
        let dx_l = (((v2.x - v0.x) as i64) << 16) / th;
        let dz_l = (((v2.z - v0.z) as i64) << 15) / th;
        let dr_l = (((v2.r - v0.r) as i64) << 12) / th;
        let dg_l = (((v2.g - v0.g) as i64) << 12) / th;
        let db_l = (((v2.b - v0.b) as i64) << 12) / th;

        let top_h = v1.y - v0.y;
        let bot_h = v2.y - v1.y;
        let (dx_t, dz_t, dr_t, dg_t, db_t) = if top_h > 0 {
            let h = top_h as i64;
            (
                (((v1.x - v0.x) as i64) << 16) / h,
                (((v1.z - v0.z) as i64) << 15) / h,
                (((v1.r - v0.r) as i64) << 12) / h,
                (((v1.g - v0.g) as i64) << 12) / h,
                (((v1.b - v0.b) as i64) << 12) / h,
            )
        } else {
            (0, 0, 0, 0, 0)
        };
        let (dx_b, dz_b, dr_b, dg_b, db_b) = if bot_h > 0 {
            let h = bot_h as i64;
            (
                (((v2.x - v1.x) as i64) << 16) / h,
                (((v2.z - v1.z) as i64) << 15) / h,
                (((v2.r - v1.r) as i64) << 12) / h,
                (((v2.g - v1.g) as i64) << 12) / h,
                (((v2.b - v1.b) as i64) << 12) / h,
            )
        } else {
            (0, 0, 0, 0, 0)
        };

        let rw = self.rw;
        let dy0 = (y_start - v0.y) as i64;
        let mut xl_e = ((v0.x as i64) << 16) + dx_l * dy0;
        let mut zl_e = ((v0.z as i64) << 15) + dz_l * dy0;
        let mut rl_e = ((v0.r as i64) << 12) + dr_l * dy0;
        let mut gl_e = ((v0.g as i64) << 12) + dg_l * dy0;
        let mut bl_e = ((v0.b as i64) << 12) + db_l * dy0;

        for ly in y_start..y_end {
            let (xs, zs, rs, gs, bs) = if ly < v1.y && top_h > 0 {
                let d = (ly - v0.y) as i64;
                (
                    ((v0.x as i64) << 16) + dx_t * d,
                    ((v0.z as i64) << 15) + dz_t * d,
                    ((v0.r as i64) << 12) + dr_t * d,
                    ((v0.g as i64) << 12) + dg_t * d,
                    ((v0.b as i64) << 12) + db_t * d,
                )
            } else if bot_h > 0 {
                let d = (ly - v1.y) as i64;
                (
                    ((v1.x as i64) << 16) + dx_b * d,
                    ((v1.z as i64) << 15) + dz_b * d,
                    ((v1.r as i64) << 12) + dr_b * d,
                    ((v1.g as i64) << 12) + dg_b * d,
                    ((v1.b as i64) << 12) + db_b * d,
                )
            } else {
                (
                    (v1.x as i64) << 16,
                    (v1.z as i64) << 15,
                    (v1.r as i64) << 12,
                    (v1.g as i64) << 12,
                    (v1.b as i64) << 12,
                )
            };

            let (x0_fp, z0_fp, r0_fp, g0_fp, b0_fp, x1_fp, z1_fp, r1_fp, g1_fp, b1_fp) =
                if xl_e <= xs {
                    (xl_e, zl_e, rl_e, gl_e, bl_e, xs, zs, rs, gs, bs)
                } else {
                    (xs, zs, rs, gs, bs, xl_e, zl_e, rl_e, gl_e, bl_e)
                };

            let xl = (x0_fp >> 16) as i32;
            let xr = (x1_fp >> 16) as i32;
            let x0 = xl.max(self.clip_x0);
            let x1 = (xr + 1).min(self.clip_x1);

            if x0 < x1 {
                let span_full = (xr - xl).max(1) as i64;
                let dz_s = ((z1_fp - z0_fp) / span_full) as i32;
                let dr_s = ((r1_fp - r0_fp) / span_full) as i32;
                let dg_s = ((g1_fp - g0_fp) / span_full) as i32;
                let db_s = ((b1_fp - b0_fp) / span_full) as i32;

                let skip = x0 - xl;
                let mut z_fp = (z0_fp as i32).wrapping_add(dz_s.wrapping_mul(skip));
                let mut r_fp = (r0_fp as i32).wrapping_add(dr_s.wrapping_mul(skip));
                let mut g_fp = (g0_fp as i32).wrapping_add(dg_s.wrapping_mul(skip));
                let mut b_fp = (b0_fp as i32).wrapping_add(db_s.wrapping_mul(skip));

                let row_off = (ly * rw + x0) as usize;
                let mut zp = unsafe { self.targets.z_ptr.add(row_off) };
                let mut fb = unsafe { self.targets.color_ptr.add(row_off) };
                let count = (x1 - x0) as usize;

                for _ in 0..count {
                    let z_u16 = (z_fp.max(0) >> 15) as u16;
                    unsafe {
                        if z_u16 <= *zp {
                            *zp = z_u16;
                            let rr = (r_fp >> 12).clamp(0, 255) as u32;
                            let gg = (g_fp >> 12).clamp(0, 255) as u32;
                            let bb = (b_fp >> 12).clamp(0, 255) as u32;
                            *fb = (rr << 16) | (gg << 8) | bb;
                        }
                        zp = zp.add(1);
                        fb = fb.add(1);
                    }
                    z_fp = z_fp.wrapping_add(dz_s);
                    r_fp = r_fp.wrapping_add(dr_s);
                    g_fp = g_fp.wrapping_add(dg_s);
                    b_fp = b_fp.wrapping_add(db_s);
                }
            }

            xl_e += dx_l;
            zl_e += dz_l;
            rl_e += dr_l;
            gl_e += dg_l;
            bl_e += db_l;
        }
    }

    /// Render a depth-tested 3D radial light bloom billboard (headlight flares, sirens, crystal auras, nitro).
    pub fn draw_billboard_glow(&mut self, world_pos: Vec3, world_radius: f32, color: u32, max_alpha: u32) {
        if !self.ready || max_alpha == 0 {
            return;
        }
        let v = self.view_mat.transform_point(world_pos);
        let d = -v.z;
        if d < self.camera.near + 0.1 || d > self.camera.far {
            return;
        }
        let sv = self.project_view(v);
        let r_px = ((world_radius * self.focal_y) / d) as i32;
        if r_px <= 0 || r_px > (self.rh / 2) {
            return;
        }
        let cx = sv.x as i32;
        let cy = sv.y as i32;
        let z_val = clamp_f32(sv.z - 25.0, 0.0, 65534.0) as u16;
        let x0 = (cx - r_px).max(self.clip_x0);
        let x1 = (cx + r_px + 1).min(self.clip_x1);
        let y0 = (cy - r_px).max(self.clip_y0);
        let y1 = (cy + r_px + 1).min(self.clip_y1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        self.stats.billboards_drawn += 1;

        let r2 = (r_px * r_px).max(1);
        let col = apply_fog_rgb(&self.lights, color, d);
        let rw = self.rw;

        for py in y0..y1 {
            let dy = py - cy;
            let dy2 = dy * dy;
            let row = (py * rw) as usize;
            for px in x0..x1 {
                let dx = px - cx;
                let dist2 = dx * dx + dy2;
                if dist2 <= r2 {
                    let z_at = unsafe { *self.targets.z_ptr.add(row + px as usize) };
                    if z_val <= z_at {
                        let falloff = (r2 - dist2) as u32;
                        let a = (max_alpha * falloff) / (r2 as u32);
                        if a > 6 {
                            unsafe { self.blend_px(px, py, col, a) };
                        }
                    }
                }
            }
        }
    }

    /// Render a depth-tested 3D neon vector line segment (lane grids, speed lines, sky beacons).
    pub fn draw_line_3d(&mut self, w0: Vec3, w1: Vec3, color: u32) {
        if !self.ready {
            return;
        }
        let mut v0 = self.view_mat.transform_point(w0);
        let mut v1 = self.view_mat.transform_point(w1);
        let near = self.camera.near;
        let d0 = -v0.z;
        let d1 = -v1.z;
        if d0 < near && d1 < near {
            return;
        }
        if d0 < near {
            let t = clamp_f32((near - d0) / max_f32(d1 - d0, 1e-5), 0.0, 1.0);
            v0 = v0.lerp(v1, t);
        } else if d1 < near {
            let t = clamp_f32((near - d1) / max_f32(d0 - d1, 1e-5), 0.0, 1.0);
            v1 = v1.lerp(v0, t);
        }
        let avg_d = max_f32((-v0.z - v1.z) * 0.5, near);
        let col = apply_fog_rgb(&self.lights, color, avg_d);

        let s0 = self.project_view(v0);
        let s1 = self.project_view(v1);
        let mut x0 = s0.x as i32;
        let mut y0 = s0.y as i32;
        let x1 = s1.x as i32;
        let y1 = s1.y as i32;

        if (x0 < self.clip_x0 && x1 < self.clip_x0)
            || (x0 >= self.clip_x1 && x1 >= self.clip_x1)
            || (y0 < self.clip_y0 && y1 < self.clip_y0)
            || (y0 >= self.clip_y1 && y1 >= self.clip_y1)
        {
            return;
        }

        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let steps = dx.max(-dy).max(1);
        let dz = (s1.z - s0.z) / (steps as f32);
        let mut z = s0.z;
        let mut err = dx + dy;
        let rw = self.rw;

        for _ in 0..=steps.min(self.rw + self.rh) {
            if x0 >= self.clip_x0 && x0 < self.clip_x1 && y0 >= self.clip_y0 && y0 < self.clip_y1 {
                let z_u16 = clamp_f32(z, 0.0, 65534.0) as u16;
                let idx = (y0 * rw + x0) as usize;
                unsafe {
                    if z_u16 <= *self.targets.z_ptr.add(idx) {
                        *self.targets.z_ptr.add(idx) = z_u16;
                        self.write_px(x0, y0, col);
                    }
                }
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = err * 2;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
            z += dz;
        }
    }
}
