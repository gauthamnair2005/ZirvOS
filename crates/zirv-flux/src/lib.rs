//! **ZirvFlux** — High-FPS Ring-3 Userspace Graphics Driver & Transparent Theme Compositor.
//!
//! Design goals:
//! - **Low-Resource Transparent Theme**: Pre-computes a 1/4-resolution separable box-blurred
//!   backdrop VMO once on startup/modeset, enabling silky frosted translucent glass surfaces,
//!   specular top highlights, subtle diagonal gloss reflections, and soft shadows at O(1)
//!   per-pixel cost without per-frame 2D convolution.
//! - **Automatic Hardware Capability Gating**: Queries `GpuInfo.transparency_supported`
//!   (32bpp double-buffered framebuffer + >= 16 MiB dedicated VRAM). When hardware is
//!   unsupported or Transparent Theme is toggled off, renders crisp opaque surfaces with
//!   zero blending overhead.
//! - **Butter-Fluid High-FPS Motion**: Uses clipped dirty-rectangle compositing (`DirtyRect`)
//!   and an instant `16x16` cursor patch restore path so pointer movement blits ~1 KiB instead
//!   of an entire 8 MiB framebuffer.

#![no_std]

pub mod assets;
pub mod dirty;
pub mod scenic;
pub mod splash;
pub mod surface;
pub mod theme;

pub use assets::{
    font_mono_14, font_ui_15, font_ui_28, icons_12, icons_18, icons_28, FontAtlas, IconAtlas,
    IconId,
};
pub use dirty::DirtyRect;
pub use surface::{add_rgb_clamped, blend_rgb_fast, fill_span_u32_fast, lerp_rgb, FluxSurface};
pub use theme::{
    AccentPreset, ThemeMode, ThemePalette, UiStyleSpec, WallpaperPreset, ACCENT_PRESETS,
    WALLPAPER_PRESETS,
};

use zirv_shell::sys;
use zirvos_abi::GpuInfo;

pub const CURSOR_W: i32 = 16;
pub const CURSOR_H: i32 = 18;

/// Dynamic hardware-style mouse pointer shape.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Arrow,
    ResizeEW,
    ResizeNS,
    ResizeNWSE,
    ResizeNESW,
}

/// Runtime diagnostics exposed by the ZirvFlux userspace graphics driver.
#[derive(Clone, Copy)]
pub struct FluxStats {
    pub width: i32,
    pub height: i32,
    pub vram_mib: u64,
    pub hardware_supported: bool,
    pub transparent_theme: bool,
    pub fps: u32,
    pub partial_blits: u64,
    pub full_blits: u64,
}

/// Ring-3 VMO-backed High-FPS Compositor & Transparent Theme Engine.
pub struct FluxCompositor {
    wallpaper: FluxSurface,
    frosted: FluxSurface,
    scene: FluxSurface,
    present: FluxSurface,
    pub width: i32,
    pub height: i32,
    clip: DirtyRect,
    last_cursor: (i32, i32),
    last_cursor_rect: DirtyRect,
    last_cursor_shape: CursorShape,
    cursor_shape: CursorShape,
    cursor_drawn: bool,
    hardware_supported: bool,
    transparent_theme: bool,
    theme_mode: ThemeMode,
    accent_idx: usize,
    wallpaper_idx: usize,
    style: UiStyleSpec,
    vram_mib: u64,
    fps_window_start_ns: u64,
    fps_frame_count: u32,
    current_fps: u32,
    partial_blits: u64,
    full_blits: u64,
}

impl FluxCompositor {
    /// Initialize ZirvFlux surfaces sized to `gpu` and pre-build the cached wallpaper
    /// and low-resource frosted backdrop VMO.
    pub fn create(gpu: &GpuInfo) -> Option<Self> {
        let w = gpu.width.max(320);
        let h = gpu.height.max(240);
        let fw = (w / 4).max(16);
        let fh = (h / 4).max(16);

        let wallpaper = FluxSurface::create(w, h)?;
        let frosted = FluxSurface::create(fw, fh)?;
        let scene = FluxSurface::create(w, h)?;
        let present = FluxSurface::create(w, h)?;

        let hw_ok = gpu.transparency_supported != 0;
        let enabled = hw_ok && gpu.transparency_enabled != 0;

        let mut comp = Self {
            wallpaper,
            frosted,
            scene,
            present,
            width: w as i32,
            height: h as i32,
            clip: DirtyRect::full(w as i32, h as i32),
            last_cursor: (w as i32 / 2, h as i32 / 2),
            last_cursor_rect: DirtyRect::EMPTY,
            last_cursor_shape: CursorShape::Arrow,
            cursor_shape: CursorShape::Arrow,
            cursor_drawn: false,
            hardware_supported: hw_ok,
            transparent_theme: enabled,
            theme_mode: ThemeMode::Light,
            accent_idx: 0,
            wallpaper_idx: 0,
            style: UiStyleSpec::default_crystal(),
            vram_mib: gpu.vram_size / (1024 * 1024),
            fps_window_start_ns: sys::clock_monotonic(),
            fps_frame_count: 0,
            current_fps: gpu.refresh_hz.max(60),
            partial_blits: 0,
            full_blits: 0,
        };

        comp.rebuild_wallpaper_cache();
        Some(comp)
    }

    pub fn close(self) {
        self.wallpaper.close();
        self.frosted.close();
        self.scene.close();
        self.present.close();
    }

    /// Sync Transparent Theme hardware/toggle state from `GpuInfo`.
    /// Returns `true` if the visual theme state changed (caller should trigger a full redraw).
    pub fn sync_gpu_state(&mut self, gpu: &GpuInfo) -> bool {
        self.vram_mib = gpu.vram_size / (1024 * 1024);
        self.hardware_supported = gpu.transparency_supported != 0;
        let next = self.hardware_supported && gpu.transparency_enabled != 0;
        if next != self.transparent_theme {
            self.transparent_theme = next;
            true
        } else {
            false
        }
    }

    #[inline]
    pub fn is_transparent(&self) -> bool {
        self.transparent_theme
    }

    #[inline]
    pub fn is_hardware_supported(&self) -> bool {
        self.hardware_supported
    }

    #[inline]
    pub fn theme_mode(&self) -> ThemeMode {
        self.theme_mode
    }

    #[inline]
    pub fn accent_index(&self) -> usize {
        self.accent_idx
    }

    #[inline]
    pub fn wallpaper_index(&self) -> usize {
        self.wallpaper_idx
    }

    #[inline]
    pub fn style(&self) -> &UiStyleSpec {
        &self.style
    }

    pub fn set_style(&mut self, style: UiStyleSpec) {
        self.style = style;
    }

    #[inline]
    pub fn palette(&self) -> ThemePalette {
        ThemePalette::build_with_style(self.theme_mode, self.accent_idx, &self.style)
    }

    /// Switch live between Light/Dark mode and Accent Color preset.
    /// Rebuilds the cached wallpaper + 1/4-res frosted backdrop VMO (~60 ms) when changed.
    pub fn set_theme(&mut self, mode: ThemeMode, accent_idx: usize) -> bool {
        let idx = accent_idx % ACCENT_PRESETS.len();
        if self.theme_mode == mode && self.accent_idx == idx {
            return false;
        }
        self.theme_mode = mode;
        self.accent_idx = idx;
        self.rebuild_wallpaper_cache();
        true
    }

    /// Switch live between curated procedural wallpapers (`0..WALLPAPER_PRESETS.len()`).
    /// Rebuilds both full-res `wallpaper` and 2-pass blurred `frosted` Crystal Glass VMO.
    pub fn set_wallpaper(&mut self, wallpaper_idx: usize) -> bool {
        let idx = wallpaper_idx % WALLPAPER_PRESETS.len();
        if self.wallpaper_idx == idx {
            return false;
        }
        self.wallpaper_idx = idx;
        self.rebuild_wallpaper_cache();
        true
    }

    #[inline]
    pub fn clip_rect(&self) -> DirtyRect {
        self.clip
    }

    /// Raw clipped scene buffer access for high-speed 3D rasterizers (`Zirv3D`).
    /// Returns `(scene_ptr, stride_px, height_px, active_clip_rect)`.
    #[inline]
    pub fn raw_scene_target(&mut self) -> (*mut u32, i32, i32, DirtyRect) {
        (self.scene.ptr, self.width, self.height, self.clip)
    }

    pub fn stats(&self) -> FluxStats {
        FluxStats {
            width: self.width,
            height: self.height,
            vram_mib: self.vram_mib,
            hardware_supported: self.hardware_supported,
            transparent_theme: self.transparent_theme,
            fps: self.current_fps,
            partial_blits: self.partial_blits,
            full_blits: self.full_blits,
        }
    }

    /// Smooth C1-continuous integer cosine-like wave in `0..=255` (zero floats).
    #[inline]
    fn smooth_wave_255(x: i32, period: i32) -> i32 {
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

    /// Pre-render the active curated wallpaper (native HD for scenic natural landscapes, or
    /// 1/4-scale bilinear upscale for smooth abstract themes) and build the double-pass blurred
    /// 1/4-scale `frosted` VMO for O(1) Crystal Glass refraction.
    fn rebuild_wallpaper_cache(&mut self) {
        let w = self.width;
        let h = self.height.max(1);
        let fw = self.frosted.width.max(1);
        let fh = self.frosted.height.max(1);
        let pal = self.palette();
        let wp_idx = self.wallpaper_idx % WALLPAPER_PRESETS.len();
        let wp = WALLPAPER_PRESETS[wp_idx];

        if wp.is_scenic {
            // Render crisp native-HD scenic landscape directly onto `self.wallpaper`
            match wp_idx {
                1 => scenic::render_pine_forest(&mut self.wallpaper, pal.is_light),
                2 => scenic::render_river_valley(&mut self.wallpaper, pal.is_light),
                3 => scenic::render_lush_meadow(&mut self.wallpaper, pal.is_light),
                _ => scenic::render_alpine_lake(&mut self.wallpaper, pal.is_light),
            }
            // Fast 4x4 box-average downsample from `wallpaper` -> 1/4-scale `frosted`
            for fy in 0..fh {
                let sy0 = (fy * 4).min(h - 1);
                let sy1 = (sy0 + 2).min(h - 1);
                let dst_row = (fy * fw) as usize;
                let srow0 = (sy0 * w) as usize;
                let srow1 = (sy1 * w) as usize;
                for fx in 0..fw {
                    let sx0 = (fx * 4).min(w - 1);
                    let sx1 = (sx0 + 2).min(w - 1);
                    let c0 = unsafe { *self.wallpaper.ptr.add(srow0 + sx0 as usize) };
                    let c1 = unsafe { *self.wallpaper.ptr.add(srow0 + sx1 as usize) };
                    let c2 = unsafe { *self.wallpaper.ptr.add(srow1 + sx0 as usize) };
                    let c3 = unsafe { *self.wallpaper.ptr.add(srow1 + sx1 as usize) };
                    let avg = blend_rgb_fast(blend_rgb_fast(c0, c1, 128), blend_rgb_fast(c2, c3, 128), 128);
                    unsafe {
                        *self.frosted.ptr.add(dst_row + fx as usize) = avg;
                    }
                }
            }
            // Double-pass separable box blur for silky Crystal Glass refraction
            if let Some(mut scratch) = FluxSurface::create(fw as u32, fh as u32) {
                self.frosted.box_blur_separable(&mut scratch, 3);
                self.frosted.box_blur_separable(&mut scratch, 2);
                scratch.close();
            }
            return;
        }

        let (c_top, c_mid, c_bot) = if pal.is_light {
            (wp.light_top, wp.light_mid, wp.light_bot)
        } else {
            (wp.dark_top, wp.dark_mid, wp.dark_bot)
        };

        // 1. Base 3-stop smooth atmospheric backdrop gradient
        for y in 0..fh {
            let ty = ((y * 510) / fh).clamp(0, 510);
            let base = if ty < 255 {
                blend_rgb_fast(c_top, c_mid, ty as u32)
            } else {
                blend_rgb_fast(c_mid, c_bot, (ty - 255) as u32)
            };
            let row_off = (y * fw) as usize;
            for x in 0..fw {
                unsafe {
                    *self.frosted.ptr.add(row_off + x as usize) = base;
                }
            }
        }

        // 2. Signature artistic procedural overlay for abstract themes
        match wp_idx {
            0 => {
                // Crystal Prism: sweeping luminous diagonal prism ribbons + glowing orbs
                for y in 0..fh {
                    let row_off = (y * fw) as usize;
                    for x in 0..fw {
                        let wave_center = (fh * 58) / 100 - ((x * fh) / (fw * 3))
                            + (((x * x) / fw) * 18) / fw;
                        let dist = (y - wave_center).abs();
                        let band = (fh / 5).max(12);
                        let ribbon = if dist < band {
                            (((band - dist) * if pal.is_light { 70 } else { 58 }) / band) as u32
                        } else {
                            0
                        };
                        let fold_d = (x * 2 + y * 5 - fw * 3).abs();
                        let fold_b = (fw / 3).max(12);
                        let fold = if fold_d < fold_b {
                            (((fold_b - fold_d) * if pal.is_light { 38 } else { 36 }) / fold_b) as u32
                        } else {
                            0
                        };
                        let idx = row_off + x as usize;
                        let mut col = unsafe { *self.frosted.ptr.add(idx) };
                        if ribbon > 0 {
                            col = blend_rgb_fast(col, if pal.is_light { 0xFFFFFF } else { 0x38BDF8 }, ribbon);
                        }
                        if fold > 0 {
                            col = blend_rgb_fast(col, if pal.is_light { 0xF0F9FF } else { 0x60A5FA }, fold);
                        }
                        unsafe { *self.frosted.ptr.add(idx) = col };
                    }
                }
                Self::paint_radial_orb(&mut self.frosted, (fw * 78) / 100, (fh * 20) / 100, (fw * 46) / 100, pal.accent, if pal.is_light { 38 } else { 48 });
                Self::paint_radial_orb(&mut self.frosted, (fw * 18) / 100, (fh * 78) / 100, (fw * 44) / 100, if pal.is_light { 0x60A5FA } else { 0x1D4ED8 }, 38);
                Self::paint_radial_orb(&mut self.frosted, (fw * 52) / 100, (fh * 44) / 100, (fw * 38) / 100, if pal.is_light { 0xFFFFFF } else { 0x38BDF8 }, if pal.is_light { 50 } else { 26 });
            }
            5 => {
                // Aurora Veil: undulating emerald, cyan & violet northern-lights curtains
                let c_em = if pal.is_light { 0x34D399 } else { 0x10B981 };
                let c_cy = if pal.is_light { 0x38BDF8 } else { 0x06B6D4 };
                let c_vi = if pal.is_light { 0xA78BFA } else { 0x7C3AED };
                for y in 0..fh {
                    let row_off = (y * fw) as usize;
                    for x in 0..fw {
                        let w1 = Self::smooth_wave_255(x * 2 + fw / 5, fw);
                        let w2 = Self::smooth_wave_255(x * 3 + fw / 2, fw);
                        let arc1 = (fh * 22) / 100 + (w1 * fh) / 850;
                        let arc2 = (fh * 36) / 100 + (w2 * fh) / 720;
                        let shimmer = Self::smooth_wave_255(x * 7 + y / 2, fw) as u32;
                        let idx = row_off + x as usize;
                        let mut col = unsafe { *self.frosted.ptr.add(idx) };
                        let d1 = (y - arc1).abs();
                        let h1 = (fh * 28 / 100).max(16);
                        if d1 < h1 {
                            let k = (((h1 - d1) * (if pal.is_light { 68 } else { 115 })) / h1) as u32;
                            let a = ((k * (160 + shimmer / 3)) >> 8).min(165);
                            col = blend_rgb_fast(col, c_em, a);
                        }
                        let d2 = (y - arc2).abs();
                        let h2 = (fh * 26 / 100).max(16);
                        if d2 < h2 {
                            let k = (((h2 - d2) * (if pal.is_light { 58 } else { 96 })) / h2) as u32;
                            let a = ((k * (170 + (255 - shimmer) / 3)) >> 8).min(150);
                            col = blend_rgb_fast(col, if x < fw / 2 { c_cy } else { c_vi }, a);
                        }
                        unsafe { *self.frosted.ptr.add(idx) = col };
                    }
                }
                Self::paint_radial_orb(&mut self.frosted, (fw * 26) / 100, (fh * 24) / 100, (fw * 44) / 100, c_em, if pal.is_light { 42 } else { 62 });
                Self::paint_radial_orb(&mut self.frosted, (fw * 74) / 100, (fh * 32) / 100, (fw * 46) / 100, c_vi, if pal.is_light { 38 } else { 58 });
                Self::paint_radial_orb(&mut self.frosted, (fw * 50) / 100, (fh * 18) / 100, (fw * 36) / 100, c_cy, if pal.is_light { 36 } else { 44 });
            }
            6 => {
                // Sunset Horizon: glowing solar orb, warm sky band & velvety twilight silhouette waves
                let sun_x = (fw * 64) / 100;
                let sun_y = (fh * 54) / 100;
                Self::paint_radial_orb(&mut self.frosted, sun_x, sun_y, (fw * 52) / 100, if pal.is_light { 0xFEF3C7 } else { 0xF97316 }, if pal.is_light { 92 } else { 112 });
                Self::paint_radial_orb(&mut self.frosted, sun_x, sun_y, (fw * 24) / 100, if pal.is_light { 0xFFFFFF } else { 0xFDE68A }, if pal.is_light { 120 } else { 135 });
                Self::paint_radial_orb(&mut self.frosted, (fw * 22) / 100, (fh * 28) / 100, (fw * 44) / 100, if pal.is_light { 0xF9A8D4 } else { 0x9D174D }, if pal.is_light { 46 } else { 62 });

                let ridge1_col = if pal.is_light { 0xD8A7CA } else { 0x3B1839 };
                let ridge2_col = if pal.is_light { 0xBE8EB8 } else { 0x220F28 };
                for y in 0..fh {
                    let y16 = y * 16;
                    let row_off = (y * fw) as usize;
                    for x in 0..fw {
                        let r1_16 = (fh * 16 * 66) / 100
                            + (Self::smooth_wave_255(x + fw / 4, (fw * 4) / 3) * fh * 16) / 1900;
                        let r2_16 = (fh * 16 * 78) / 100
                            + (Self::smooth_wave_255(x * 2 + fw / 3, fw) * fh * 16) / 2200;
                        let idx = row_off + x as usize;
                        let mut col = unsafe { *self.frosted.ptr.add(idx) };
                        if y16 > r1_16 {
                            let blend_a = (((y16 - r1_16) * 210) / 128).min(210) as u32;
                            col = blend_rgb_fast(col, ridge1_col, blend_a);
                        }
                        if y16 > r2_16 {
                            let blend_a = (((y16 - r2_16) * 230) / 112).min(230) as u32;
                            col = blend_rgb_fast(col, ridge2_col, blend_a);
                        }
                        unsafe { *self.frosted.ptr.add(idx) = col };
                    }
                }
            }
            7 => {
                // Amethyst Silk: flowing intersecting S-curve satin ribbons + luminous pearl orb
                let c_rib1 = if pal.is_light { 0xFFFFFF } else { 0xC084FC };
                let c_rib2 = if pal.is_light { 0xF0ABFC } else { 0x818CF8 };
                for y in 0..fh {
                    let row_off = (y * fw) as usize;
                    for x in 0..fw {
                        let s1 = (fh * 30) / 100 + (Self::smooth_wave_255(x + fw / 8, (fw * 5) / 4) * fh) / 700;
                        let s2 = (fh * 68) / 100 - (Self::smooth_wave_255(x + fw / 3, (fw * 4) / 3) * fh) / 720;
                        let idx = row_off + x as usize;
                        let mut col = unsafe { *self.frosted.ptr.add(idx) };
                        let b1 = (fh / 4).max(14);
                        let d1 = (y - s1).abs();
                        if d1 < b1 {
                            let a = (((b1 - d1) * if pal.is_light { 90 } else { 78 }) / b1) as u32;
                            col = blend_rgb_fast(col, c_rib1, a);
                        }
                        let b2 = (fh / 4).max(14);
                        let d2 = (y - s2).abs();
                        if d2 < b2 {
                            let a = (((b2 - d2) * if pal.is_light { 72 } else { 68 }) / b2) as u32;
                            col = blend_rgb_fast(col, c_rib2, a);
                        }
                        unsafe { *self.frosted.ptr.add(idx) = col };
                    }
                }
                Self::paint_radial_orb(&mut self.frosted, (fw * 24) / 100, (fh * 26) / 100, (fw * 42) / 100, if pal.is_light { 0xFFFFFF } else { 0xA855F7 }, if pal.is_light { 68 } else { 58 });
                Self::paint_radial_orb(&mut self.frosted, (fw * 76) / 100, (fh * 72) / 100, (fw * 46) / 100, if pal.is_light { 0xE879F9 } else { 0xEC4899 }, if pal.is_light { 42 } else { 44 });
            }
            _ => {
                // Obsidian Wave: architectural monochrome titanium-silver light folds
                for y in 0..fh {
                    let row_off = (y * fw) as usize;
                    for x in 0..fw {
                        let diag1 = x * 3 + y * 5;
                        let w1 = Self::smooth_wave_255(diag1, fw * 3);
                        let ridge = (fh * 52) / 100 - ((x * fh) / (fw * 4)) + (w1 * fh) / 2000;
                        let idx = row_off + x as usize;
                        let mut col = unsafe { *self.frosted.ptr.add(idx) };
                        let band = (fh / 3).max(16);
                        let d = (y - ridge).abs();
                        if d < band {
                            let a = (((band - d) * if pal.is_light { 74 } else { 54 }) / band) as u32;
                            col = blend_rgb_fast(col, if pal.is_light { 0xFFFFFF } else { 0x94A3B8 }, a);
                        }
                        if y > ridge {
                            let shade = (((y - ridge) * if pal.is_light { 24 } else { 32 }) / fh).min(48) as u32;
                            col = blend_rgb_fast(col, if pal.is_light { 0x94A3B8 } else { 0x05080E }, shade);
                        }
                        unsafe { *self.frosted.ptr.add(idx) = col };
                    }
                }
                Self::paint_radial_orb(&mut self.frosted, (fw * 72) / 100, (fh * 24) / 100, (fw * 48) / 100, if pal.is_light { 0xFFFFFF } else { 0xCBD5E1 }, if pal.is_light { 62 } else { 28 });
                Self::paint_radial_orb(&mut self.frosted, (fw * 22) / 100, (fh * 76) / 100, (fw * 44) / 100, pal.accent, if pal.is_light { 24 } else { 28 });
            }
        }

        // Fast bilinear upscale from 1/4-scale `frosted` -> full-resolution `wallpaper`
        for y in 0..h {
            let fy0 = (y >> 2).min(fh - 1);
            let fy1 = (fy0 + 1).min(fh - 1);
            let wy = ((y & 3) * 64) as u32;
            let dst_row = (y * w) as usize;
            let src_row0 = (fy0 * fw) as usize;
            let src_row1 = (fy1 * fw) as usize;

            for fx in 0..fw {
                let fx1 = (fx + 1).min(fw - 1);
                let c00 = unsafe { *self.frosted.ptr.add(src_row0 + fx as usize) };
                let c10 = unsafe { *self.frosted.ptr.add(src_row0 + fx1 as usize) };
                let c01 = unsafe { *self.frosted.ptr.add(src_row1 + fx as usize) };
                let c11 = unsafe { *self.frosted.ptr.add(src_row1 + fx1 as usize) };

                let left = blend_rgb_fast(c00, c01, wy);
                let right = blend_rgb_fast(c10, c11, wy);

                let bx = fx * 4;
                if bx + 4 <= w {
                    unsafe {
                        *self.wallpaper.ptr.add(dst_row + bx as usize) = left;
                        *self.wallpaper.ptr.add(dst_row + (bx + 1) as usize) = blend_rgb_fast(left, right, 64);
                        *self.wallpaper.ptr.add(dst_row + (bx + 2) as usize) = blend_rgb_fast(left, right, 128);
                        *self.wallpaper.ptr.add(dst_row + (bx + 3) as usize) = blend_rgb_fast(left, right, 192);
                    }
                } else {
                    for sub in 0..4 {
                        let px = bx + sub;
                        if px < w {
                            let wx = (sub * 64) as u32;
                            unsafe {
                                *self.wallpaper.ptr.add(dst_row + px as usize) =
                                    blend_rgb_fast(left, right, wx);
                            }
                        }
                    }
                }
            }
        }

        // Double-pass separable box blur (`radius = 3` on 1/4-scale = silky ~14px Gaussian-grade frost)
        if let Some(mut scratch) = FluxSurface::create(fw as u32, fh as u32) {
            self.frosted.box_blur_separable(&mut scratch, 3);
            self.frosted.box_blur_separable(&mut scratch, 2);
            scratch.close();
        }
    }

    fn paint_radial_orb(
        surf: &mut FluxSurface,
        cx: i32,
        cy: i32,
        radius: i32,
        rgb: u32,
        max_alpha: u32,
    ) {
        if radius <= 4 {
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
                    let falloff = ((r2 - d2) * 255 / r2) as u32;
                    let smooth = (falloff * falloff) >> 8;
                    let a = (smooth * max_alpha) >> 8;
                    if a > 0 {
                        let idx = row + x as usize;
                        let bg = unsafe { *surf.ptr.add(idx) };
                        unsafe { *surf.ptr.add(idx) = blend_rgb_fast(bg, rgb, a) };
                    }
                }
            }
        }
    }

    #[allow(dead_code)]
    fn blit_font_raw(
        surf: &mut FluxSurface,
        atlas: &FontAtlas<'_>,
        x: i32,
        y: i32,
        max_x: i32,
        text: &str,
        rgb: u32,
    ) {
        let mut cx = x;
        for b in text.bytes() {
            let adv = atlas.advance(b);
            if cx + adv > max_x {
                break;
            }
            if let Some(alpha_map) = atlas.glyph_alpha(b) {
                for gy in 0..atlas.cell_h {
                    let py = y + gy as i32;
                    if py < 0 || py >= surf.height {
                        continue;
                    }
                    let row_off = gy * atlas.cell_w;
                    for gx in 0..atlas.cell_w {
                        let px = cx + gx as i32;
                        if px < 0 || px >= surf.width {
                            continue;
                        }
                        let a = alpha_map[row_off + gx] as u32;
                        if a > 0 {
                            let bg = surf.get_pixel_unchecked(px, py);
                            surf.put_pixel_unchecked(px, py, blend_rgb_fast(bg, rgb, a));
                        }
                    }
                }
            }
            cx += adv;
        }
    }

    // =========================================================================
    // High-FPS Dirty-Rectangle Frame Lifecycle & Cursor Fast-Path
    // =========================================================================

    /// Begin compositing `dirty` into the off-screen `scene` VMO.
    /// Restores ONLY `dirty` from the cached `wallpaper` VMO and sets the clip rect.
    pub fn begin_frame(&mut self, dirty: DirtyRect) -> DirtyRect {
        let clipped = dirty.clamp(self.width, self.height);
        self.clip = clipped;
        if !clipped.is_empty() {
            self.scene.copy_rect_from(&self.wallpaper, clipped);
        }
        clipped
    }

    /// Ultra-fast direct viewport begin (for opaque full-repaint apps like 3D games):
    /// sets the clip rect WITHOUT copying the wallpaper or redrawing frosted glass chrome!
    #[inline]
    pub fn begin_direct_viewport(&mut self, rect: DirtyRect) -> DirtyRect {
        let clipped = rect.clamp(self.width, self.height);
        self.clip = clipped;
        clipped
    }

    #[inline]
    pub fn set_cursor_shape(&mut self, shape: CursorShape) -> bool {
        if self.cursor_shape != shape {
            self.cursor_shape = shape;
            true
        } else {
            false
        }
    }

    #[inline]
    fn cursor_bounds(&self, x: i32, y: i32, shape: CursorShape) -> DirtyRect {
        let r = match shape {
            CursorShape::Arrow => DirtyRect::new(x, y, CURSOR_W, CURSOR_H),
            _ => DirtyRect::new(x - 7, y - 7, 17, 17),
        };
        r.clamp(self.width, self.height)
    }

    /// Commit `dirty` from `scene` -> `present`, overlay cursor, and blit ONLY the
    /// damaged area(s) to hardware VRAM.
    pub fn commit_frame(&mut self, dirty: DirtyRect, cursor_x: i32, cursor_y: i32) {
        let d = dirty.clamp(self.width, self.height);
        if d.is_empty() {
            return;
        }

        let old_rect = if self.cursor_drawn {
            self.last_cursor_rect
        } else {
            DirtyRect::EMPTY
        };
        let shape = self.cursor_shape;
        let new_rect = self.cursor_bounds(cursor_x, cursor_y, shape);

        // Restore old cursor footprint if it lies outside `d`
        if !old_rect.is_empty() {
            self.present.copy_rect_from(&self.scene, old_rect);
        }
        // Copy newly composited scene damage into present buffer
        self.present.copy_rect_from(&self.scene, d);
        // Overlay crisp cursor on present buffer
        Self::draw_cursor_on(&mut self.present, cursor_x, cursor_y, shape);
        self.last_cursor = (cursor_x, cursor_y);
        self.last_cursor_rect = new_rect;
        self.last_cursor_shape = shape;
        self.cursor_drawn = true;

        // Present damaged region(s) to VRAM
        let is_full = d.width() >= self.width && d.height() >= self.height;
        if is_full {
            let _ = sys::fb_present(
                self.present.vmo,
                0,
                0,
                self.width as u32,
                self.height as u32,
                self.width as u32,
            );
            self.full_blits += 1;
        } else {
            let main_blit = d.union(new_rect).clamp(self.width, self.height);
            self.blit_rect(main_blit);
            if !old_rect.is_empty() && !main_blit.intersects(old_rect.x0, old_rect.y0, old_rect.width(), old_rect.height()) {
                self.blit_rect(old_rect);
            }
            self.partial_blits += 1;
        }

        self.record_present_tick();
    }

    /// Commit `dirty` from `scene` -> `present` and blit to VRAM WITHOUT overlaying the cursor
    /// (used by full-screen bootsplash, loading, welcome, and shutdown/reboot screens).
    pub fn commit_frame_no_cursor(&mut self, dirty: DirtyRect) {
        let d = dirty.clamp(self.width, self.height);
        if d.is_empty() {
            return;
        }
        self.present.copy_rect_from(&self.scene, d);
        self.cursor_drawn = false;
        self.last_cursor_rect = DirtyRect::EMPTY;
        let is_full = d.width() >= self.width && d.height() >= self.height;
        if is_full {
            let _ = sys::fb_present(
                self.present.vmo,
                0,
                0,
                self.width as u32,
                self.height as u32,
                self.width as u32,
            );
            self.full_blits += 1;
        } else {
            self.blit_rect(d);
            self.partial_blits += 1;
        }
        self.record_present_tick();
    }

    /// Ultra-fast cursor-only update path: restores only the old cursor patch,
    /// draws the new cursor, and blits ~1 KiB to VRAM (no scene re-compositing!).
    pub fn move_cursor_fast(&mut self, new_x: i32, new_y: i32) {
        let shape = self.cursor_shape;
        if self.cursor_drawn && self.last_cursor == (new_x, new_y) && self.last_cursor_shape == shape {
            return;
        }
        let old_rect = if self.cursor_drawn {
            self.last_cursor_rect
        } else {
            DirtyRect::EMPTY
        };
        let new_rect = self.cursor_bounds(new_x, new_y, shape);

        if !old_rect.is_empty() {
            self.present.copy_rect_from(&self.scene, old_rect);
        }
        Self::draw_cursor_on(&mut self.present, new_x, new_y, shape);
        self.last_cursor = (new_x, new_y);
        self.last_cursor_rect = new_rect;
        self.last_cursor_shape = shape;
        self.cursor_drawn = true;

        // If old & new rects are close, merge into one tiny blit; otherwise blit both
        let merged = old_rect.union(new_rect);
        if !merged.is_empty() && merged.width() * merged.height() <= 64 * 64 {
            self.blit_rect(merged);
        } else {
            if !old_rect.is_empty() {
                self.blit_rect(old_rect);
            }
            if !new_rect.is_empty() {
                self.blit_rect(new_rect);
            }
        }
        self.partial_blits += 1;
        self.record_present_tick();
    }

    #[inline]
    fn blit_rect(&self, r: DirtyRect) {
        if r.is_empty() {
            return;
        }
        let _ = sys::fb_present(
            self.present.vmo,
            r.x0 as u32,
            r.y0 as u32,
            r.width() as u32,
            r.height() as u32,
            self.width as u32,
        );
    }

    fn record_present_tick(&mut self) {
        self.fps_frame_count += 1;
        let now = sys::clock_monotonic();
        let elapsed = now.saturating_sub(self.fps_window_start_ns);
        if elapsed >= 500_000_000 {
            let fps = ((self.fps_frame_count as u64) * 1_000_000_000 / elapsed.max(1)) as u32;
            self.current_fps = fps.max(1);
            self.fps_frame_count = 0;
            self.fps_window_start_ns = now;
        }
    }

    // =========================================================================
    // Low-Level Clipped Drawing Primitives (on `self.scene`)
    // =========================================================================

    #[inline(always)]
    pub fn put_pixel(&mut self, x: i32, y: i32, rgb: u32) {
        if x >= self.clip.x0 && x < self.clip.x1 && y >= self.clip.y0 && y < self.clip.y1 {
            self.scene.put_pixel_unchecked(x, y, rgb);
        }
    }

    #[inline(always)]
    pub fn blend_pixel(&mut self, x: i32, y: i32, rgb: u32, alpha: u32) {
        if alpha == 0 || x < self.clip.x0 || x >= self.clip.x1 || y < self.clip.y0 || y >= self.clip.y1 {
            return;
        }
        let bg = self.scene.get_pixel_unchecked(x, y);
        self.scene.put_pixel_unchecked(x, y, blend_rgb_fast(bg, rgb, alpha));
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        let r = DirtyRect::new(x, y, w, h).intersect(self.clip);
        if r.is_empty() {
            return;
        }
        let span = r.width() as usize;
        for py in r.y0..r.y1 {
            unsafe {
                fill_span_u32_fast(self.scene.ptr.add((py * self.width + r.x0) as usize), span, rgb);
            }
        }
    }

    /// Fast clipped vertical color gradient (`top_rgb` -> `bot_rgb`) using 64-bit row fills.
    pub fn fill_gradient_v(&mut self, x: i32, y: i32, w: i32, h: i32, top_rgb: u32, bot_rgb: u32) {
        if h <= 0 || w <= 0 {
            return;
        }
        let r = DirtyRect::new(x, y, w, h).intersect(self.clip);
        if r.is_empty() {
            return;
        }
        let span = r.width() as usize;
        let denom = (h - 1).max(1);
        for py in r.y0..r.y1 {
            let t = (((py - y) * 255) / denom).clamp(0, 255) as u32;
            let col = blend_rgb_fast(top_rgb, bot_rgb, t);
            unsafe {
                fill_span_u32_fast(self.scene.ptr.add((py * self.width + r.x0) as usize), span, col);
            }
        }
    }

    /// Smooth clipped radial additive glow halo (for headlights, neon blooms & UI highlights).
    pub fn draw_radial_glow(&mut self, cx: i32, cy: i32, radius: i32, rgb: u32, max_alpha: u32) {
        if radius <= 2 || max_alpha == 0 {
            return;
        }
        let r = DirtyRect::new(cx - radius, cy - radius, radius * 2, radius * 2).intersect(self.clip);
        if r.is_empty() {
            return;
        }
        let r2 = (radius as i64) * (radius as i64);
        for py in r.y0..r.y1 {
            let dy = (py - cy) as i64;
            let dy2 = dy * dy;
            let row = (py * self.width) as usize;
            for px in r.x0..r.x1 {
                let dx = (px - cx) as i64;
                let d2 = dx * dx + dy2;
                if d2 < r2 {
                    let f = ((r2 - d2) * 255 / r2) as u32;
                    let a = (((f * f) >> 8) * max_alpha) >> 8;
                    if a > 0 {
                        let idx = row + px as usize;
                        let bg = unsafe { *self.scene.ptr.add(idx) };
                        unsafe { *self.scene.ptr.add(idx) = blend_rgb_fast(bg, rgb, a) };
                    }
                }
            }
        }
    }

    /// Crisp anti-aliased line primitive (sub-pixel alpha coverage along minor axis).
    pub fn draw_line_aa(&mut self, mut x0: i32, mut y0: i32, mut x1: i32, mut y1: i32, rgb: u32) {
        let steep = (y1 - y0).abs() > (x1 - x0).abs();
        if steep {
            core::mem::swap(&mut x0, &mut y0);
            core::mem::swap(&mut x1, &mut y1);
        }
        if x0 > x1 {
            core::mem::swap(&mut x0, &mut x1);
            core::mem::swap(&mut y0, &mut y1);
        }
        let dx = (x1 - x0).max(1);
        let dy = y1 - y0;
        let grad_fp = ((dy as i64) << 8) / (dx as i64);
        let mut y_fp = (y0 as i64) << 8;

        for x in x0..=x1 {
            let yi = (y_fp >> 8) as i32;
            let frac = (y_fp & 0xFF) as u32;
            let inv = 255 - frac;
            if steep {
                self.blend_pixel(yi, x, rgb, inv);
                self.blend_pixel(yi + 1, x, rgb, frac);
            } else {
                self.blend_pixel(x, yi, rgb, inv);
                self.blend_pixel(x, yi + 1, rgb, frac);
            }
            y_fp += grad_fp;
        }
    }

    pub fn fill_rect_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32, alpha: u32) {
        if alpha == 0 {
            return;
        }
        if alpha >= 255 {
            self.fill_rect(x, y, w, h, rgb);
            return;
        }
        let r = DirtyRect::new(x, y, w, h).intersect(self.clip);
        if r.is_empty() {
            return;
        }
        for py in r.y0..r.y1 {
            let row_off = (py * self.width) as usize;
            for px in r.x0..r.x1 {
                let idx = row_off + px as usize;
                let bg = unsafe { *self.scene.ptr.add(idx) };
                unsafe { *self.scene.ptr.add(idx) = blend_rgb_fast(bg, rgb, alpha) };
            }
        }
    }

    pub fn fill_rounded_rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32, alpha: u32) {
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

    pub fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        self.fill_rect(x, y, w, 1, rgb);
        self.fill_rect(x, y + h - 1, w, 1, rgb);
        self.fill_rect(x, y, 1, h, rgb);
        self.fill_rect(x + w - 1, y, 1, h, rgb);
    }

    pub fn stroke_rect_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32, alpha: u32) {
        self.fill_rect_alpha(x, y, w, 1, rgb, alpha);
        self.fill_rect_alpha(x, y + h - 1, w, 1, rgb, alpha);
        self.fill_rect_alpha(x, y + 1, 1, h - 2, rgb, alpha);
        self.fill_rect_alpha(x + w - 1, y + 1, 1, h - 2, rgb, alpha);
    }

    // =========================================================================
    // Transparent Theme Glass Primitives (Low-Resource O(1) Frosted Backdrop)
    // =========================================================================

    /// Sample the pre-blurred 1/4-resolution backdrop at screen coordinate `(x, y)` in O(1).
    #[inline(always)]
    fn sample_frosted(&self, x: i32, y: i32) -> u32 {
        let fx = (x >> 2).clamp(0, self.frosted.width - 1);
        let fy = (y >> 2).clamp(0, self.frosted.height - 1);
        self.frosted.get_pixel_unchecked(fx, fy)
    }

    /// Render a refined **Crystal Glass panel** (`ZirvGlass`) with O(1) frosted backdrop
    /// diffusion, delicate diagonal light-refraction streaks, upper specular sheen, and
    /// a physical double-bevel rim (outer hairline + bright inner highlight).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glass_panel_opacity(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        tint_rgb: u32,
        tint_alpha: u32,
        subtle_rim: bool,
        border_rgb: u32,
        opacity: u32,
    ) {
        if opacity == 0 || w <= 0 || h <= 0 {
            return;
        }
        let r = DirtyRect::new(x, y, w, h).intersect(self.clip);
        if r.is_empty() {
            return;
        }

        if !self.transparent_theme {
            self.fill_rect_alpha(x, y, w, h, tint_rgb, opacity);
            self.stroke_rect_alpha(x, y, w, h, border_rgb, opacity);
            return;
        }

        let is_light = self.theme_mode == ThemeMode::Light;
        let eff_frost = (self.style.glass_strength * opacity) >> 8;
        let eff_tint = (tint_alpha * opacity) >> 8;
        let sheen_h = (h / 3).clamp(10, 26);

        for py in r.y0..r.y1 {
            let row_off = (py * self.width) as usize;
            let ly = py - y;
            // Subtle upper-band specular luminance fade
            let top_gloss = if ly >= 0 && ly < sheen_h {
                let base = if is_light { 58u32 } else { 32u32 };
                ((base * (sheen_h - ly) as u32) / sheen_h.max(1) as u32) * opacity >> 8
            } else {
                0
            };

            for px in r.x0..r.x1 {
                // Skip 1px outer corners for refined rounded crystal silhouette
                if (px == x || px == x + w - 1) && (py == y || py == y + h - 1) {
                    continue;
                }
                let idx = row_off + px as usize;
                let under = unsafe { *self.scene.ptr.add(idx) };
                let blur = self.sample_frosted(px, py);
                let frosted_bg = blend_rgb_fast(under, blur, eff_frost);
                let mut col = blend_rgb_fast(frosted_bg, tint_rgb, eff_tint);

                // Dual-band subtle diagonal crystal glass light reflection streaks
                let diag = ((px - x) + (py - y) * 2) & 0xFF;
                let streak = if (diag >= 24 && diag < 56) || (diag >= 142 && diag < 164) {
                    let peak = if diag < 56 {
                        16 - (diag - 40).abs()
                    } else {
                        11 - (diag - 153).abs()
                    }
                    .max(0) as u32;
                    let strength = if is_light { peak * 2 } else { peak + (peak >> 1) };
                    (strength * opacity) >> 8
                } else {
                    0
                };

                let highlight = (top_gloss + streak).min(78);
                if highlight > 0 {
                    col = blend_rgb_fast(col, 0xFFFFFF, highlight);
                }
                unsafe { *self.scene.ptr.add(idx) = col };
            }
        }

        // Physical Crystal Glass double-bevel border:
        // 1. Crisp outer architectural rim
        let outer_a = (210 * opacity) >> 8;
        self.fill_rect_alpha(x + 1, y, (w - 2).max(0), 1, border_rgb, outer_a);
        self.fill_rect_alpha(x + 1, y + h - 1, (w - 2).max(0), 1, border_rgb, outer_a);
        self.fill_rect_alpha(x, y + 1, 1, (h - 2).max(0), border_rgb, outer_a);
        self.fill_rect_alpha(x + w - 1, y + 1, 1, (h - 2).max(0), border_rgb, outer_a);

        // 2. Luminous bright white inner glass bevel highlight
        if subtle_rim && w > 4 && h > 4 {
            let rim_top = ((if is_light { 195u32 } else { 96u32 }) * opacity) >> 8;
            let rim_side = ((if is_light { 135u32 } else { 58u32 }) * opacity) >> 8;
            self.fill_rect_alpha(x + 1, y + 1, w - 2, 1, 0xFFFFFF, rim_top);
            self.fill_rect_alpha(x + 1, y + 2, 1, h - 3, 0xFFFFFF, rim_side);
            self.fill_rect_alpha(x + w - 2, y + 2, 1, h - 3, 0xFFFFFF, rim_side);
            self.fill_rect_alpha(x + 2, y + h - 2, w - 4, 1, 0xFFFFFF, rim_side >> 1);
        }
    }

    /// Render a full-opacity **Crystal Glass panel** (`ZirvGlass`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glass_panel(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        tint_rgb: u32,
        tint_alpha: u32,
        subtle_rim: bool,
        border_rgb: u32,
    ) {
        self.draw_glass_panel_opacity(x, y, w, h, tint_rgb, tint_alpha, subtle_rim, border_rgb, 255);
    }

    /// Render a luminous radial crystal backlight inside a pill/button region.
    pub fn draw_glass_pill_glow(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        accent_rgb: u32,
        intensity: u32,
    ) {
        if intensity == 0 || !self.transparent_theme {
            return;
        }
        let prev = self.clip;
        self.clip = self.clip.intersect(DirtyRect::new(x, y, w, h));
        if !self.clip.is_empty() {
            let rad = (w.max(h) * 65) / 100;
            self.draw_radial_glow(x + w / 2, y + h - 2, rad.max(10), accent_rgb, intensity);
        }
        self.clip = prev;
    }

    /// Render a refined **Crystal Glass window frame** (`ZirvGlass`) with multi-layer
    /// floating ambient shadow, translucent beveled crystal borders with diagonal light
    /// reflections, connected jewel-like glass Minimize/Close caption pills, and recessed
    /// inner content well. Supports `opacity` (`0..=255`) for smooth open/close animations.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glass_window_chrome_alpha(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        titlebar_h: i32,
        accent: u32,
        focused: bool,
        maximized: bool,
        hovered_title: bool,
        hovered_min: bool,
        hovered_max: bool,
        hovered_close: bool,
        icon: IconId,
        title: &str,
        opacity: u32,
    ) {
        if opacity == 0 {
            return;
        }
        let pal = self.palette();

        // 1. 3-layer soft floating ambient drop shadow (omitted when edge-to-edge maximized)
        if !maximized {
            if self.transparent_theme {
                let s1 = ((if pal.is_light { if focused { 18u32 } else { 10u32 } } else if focused { 32 } else { 18 }) * opacity) >> 8;
                let s2 = ((if pal.is_light { if focused { 30u32 } else { 18u32 } } else if focused { 54 } else { 30 }) * opacity) >> 8;
                let s3 = ((if pal.is_light { if focused { 46u32 } else { 26u32 } } else if focused { 82 } else { 44 }) * opacity) >> 8;
                self.fill_rounded_rect(x - 8, y + 6, w + 16, h + 12, 0x050A14, s1);
                self.fill_rounded_rect(x - 4, y + 4, w + 8, h + 7, 0x050A14, s2);
                self.fill_rounded_rect(x - 1, y + 2, w + 2, h + 3, 0x000000, s3);
            } else {
                self.fill_rect_alpha(
                    x + 4,
                    y + 5,
                    w,
                    h,
                    if pal.is_light { 0x94A3B8 } else { 0x050810 },
                    opacity,
                );
            }
        }

        // 2. Translucent Crystal Glass outer frame with tinted depth & diagonal reflections
        let base_tint = if focused {
            let tinted = blend_rgb_fast(
                pal.frame_focused,
                accent,
                if pal.is_light { 34 } else { 42 },
            );
            if hovered_title {
                blend_rgb_fast(tinted, 0xFFFFFF, if pal.is_light { 26 } else { 18 })
            } else {
                tinted
            }
        } else {
            pal.frame_unfocused
        };
        let frame_alpha = if pal.is_light {
            if focused { 150 } else { 172 }
        } else if focused {
            142
        } else {
            168
        };
        let outer_border = if focused {
            if pal.is_light {
                blend_rgb_fast(0x475569, accent, 80)
            } else {
                blend_rgb_fast(0x0B1220, accent, 95)
            }
        } else if pal.is_light {
            0x94A3B8
        } else {
            0x1E293B
        };

        self.draw_glass_panel_opacity(x, y, w, h, base_tint, frame_alpha, true, outer_border, opacity);

        // 3. Soft glossy titlebar highlight band & frosted halo behind title caption
        if self.transparent_theme && w > 24 {
            let title_gloss = ((if pal.is_light { 68u32 } else { 30u32 }) * opacity) >> 8;
            self.fill_rect_alpha(x + 2, y + 2, w - 4, (titlebar_h / 2).max(12), 0xFFFFFF, title_gloss);
            if pal.is_light && focused {
                let tw = (font_ui_15().measure_str(title) + 22).min((w - 160).max(40)).max(40);
                self.fill_rounded_rect(x + 30, y + 6, tw, 22, 0xFFFFFF, (118 * opacity) >> 8);
            }
        }

        // 4. Titlebar icon + crisp anti-aliased title text
        self.draw_icon_18(icon, x + 12, y + 8, if focused { pal.accent } else { pal.text_muted });
        self.draw_ui_clipped(
            x + 36,
            y + 8,
            x + w - 124,
            title,
            if focused { pal.text_primary } else { pal.text_muted },
        );

        // 5. Connected 3-Button Jewel Crystal Caption Pill (Minimize | Maximize/Restore | Close)
        let pill_x = x + w - 114;
        let pill_y = y + 1;
        let min_w = 31;
        let max_w = 31;
        let close_w = 42;
        let bh = 22;
        let tray_border = if pal.is_light { 0x64748B } else { 0x0F172A };

        // Connected recessed outer bezel around all three caption buttons
        self.fill_rect_alpha(
            pill_x - 1,
            pill_y,
            min_w + max_w + close_w + 4,
            bh + 1,
            tray_border,
            (150 * opacity) >> 8,
        );

        // 5a. Minimize button glass jewel
        let min_base = if hovered_min {
            if pal.is_light { 0x7DD3FC } else { 0x0284C7 }
        } else if pal.is_light {
            0xE2ECF7
        } else {
            0x273449
        };
        self.fill_rect_alpha(
            pill_x,
            pill_y,
            min_w,
            bh,
            min_base,
            ((if hovered_min { 225u32 } else { 155u32 }) * opacity) >> 8,
        );
        self.fill_rect_alpha(
            pill_x,
            pill_y,
            min_w,
            bh / 2,
            0xFFFFFF,
            ((if hovered_min { 95u32 } else { 62u32 }) * opacity) >> 8,
        );
        if hovered_min {
            self.draw_glass_pill_glow(pill_x, pill_y, min_w, bh, 0x38BDF8, (115 * opacity) >> 8);
        }
        self.fill_rect_alpha(pill_x, pill_y, min_w, 1, 0xFFFFFF, (120 * opacity) >> 8);
        self.draw_icon_12(
            IconId::Minimize,
            pill_x + 9,
            pill_y + 5,
            if hovered_min { 0xFFFFFF } else if focused { pal.text_primary } else { pal.text_muted },
        );

        // 5b. Maximize / Restore toggle button glass jewel
        let max_x = pill_x + min_w + 1;
        let max_base = if hovered_max {
            if pal.is_light { 0x7DD3FC } else { 0x0284C7 }
        } else if pal.is_light {
            0xE2ECF7
        } else {
            0x273449
        };
        self.fill_rect_alpha(
            max_x,
            pill_y,
            max_w,
            bh,
            max_base,
            ((if hovered_max { 225u32 } else { 155u32 }) * opacity) >> 8,
        );
        self.fill_rect_alpha(
            max_x,
            pill_y,
            max_w,
            bh / 2,
            0xFFFFFF,
            ((if hovered_max { 95u32 } else { 62u32 }) * opacity) >> 8,
        );
        if hovered_max {
            self.draw_glass_pill_glow(max_x, pill_y, max_w, bh, 0x38BDF8, (115 * opacity) >> 8);
        }
        self.fill_rect_alpha(max_x, pill_y, max_w, 1, 0xFFFFFF, (120 * opacity) >> 8);
        let max_fg = if hovered_max {
            0xFFFFFF
        } else if focused {
            pal.text_primary
        } else {
            pal.text_muted
        };
        if maximized {
            // Restore (overlapping twin-window glyph)
            let gx = max_x + 10;
            let gy = pill_y + 6;
            // Back window frame (top-right offset)
            self.fill_rect_alpha(gx + 3, gy, 8, 2, max_fg, opacity);
            self.fill_rect_alpha(gx + 10, gy, 1, 7, max_fg, opacity);
            self.fill_rect_alpha(gx + 8, gy + 6, 3, 1, max_fg, opacity);
            // Front window frame (bottom-left)
            self.fill_rect_alpha(gx, gy + 3, 8, 2, max_fg, opacity);
            self.stroke_rect_alpha(gx, gy + 3, 8, 7, max_fg, opacity);
        } else {
            // Maximize (crisp single window frame with 2px title cap)
            let gx = max_x + 10;
            let gy = pill_y + 6;
            self.fill_rect_alpha(gx, gy, 10, 2, max_fg, opacity);
            self.stroke_rect_alpha(gx, gy, 10, 9, max_fg, opacity);
        }

        // 5c. Close button ruby crystal jewel
        let close_x = max_x + max_w + 1;

        // Close button ruby crystal jewel (subtle tinted at rest when focused, backlit ruby glow on hover!)
        let close_base = if hovered_close {
            0xE11D48
        } else if focused {
            if pal.is_light { 0xE07A7A } else { 0x991B1B }
        } else if pal.is_light {
            0xCBD5E1
        } else {
            0x334155
        };
        let close_alpha = if hovered_close {
            242u32
        } else if focused {
            if pal.is_light { 195u32 } else { 175u32 }
        } else {
            135u32
        };
        self.fill_rect_alpha(close_x, pill_y, close_w, bh, close_base, (close_alpha * opacity) >> 8);
        // Upper glossy specular reflection
        self.fill_rect_alpha(
            close_x,
            pill_y,
            close_w,
            bh / 2,
            0xFFFFFF,
            ((if hovered_close { 112u32 } else { 68u32 }) * opacity) >> 8,
        );
        if hovered_close {
            self.draw_glass_pill_glow(close_x, pill_y, close_w, bh, 0xFB7185, (145 * opacity) >> 8);
        }
        self.fill_rect_alpha(close_x, pill_y, close_w, 1, 0xFFFFFF, (135 * opacity) >> 8);
        self.draw_icon_12(
            IconId::Close,
            close_x + 15,
            pill_y + 5,
            if hovered_close || focused { 0xFFFFFF } else { pal.text_muted },
        );

        // 6. Recessed inner content well framed inside the 7px crystal glass border!
        let bezel = 7;
        let wx = x + bezel;
        let wy = y + titlebar_h;
        let ww = w - bezel * 2;
        let wh = h - titlebar_h - bezel;
        if ww > 8 && wh > 8 {
            // Outer white glass inner-rim + dark recessed inner frame
            self.stroke_rect_alpha(wx - 1, wy - 1, ww + 2, wh + 2, 0xFFFFFF, ((if pal.is_light { 165u32 } else { 65u32 }) * opacity) >> 8);
            let well_alpha = if self.transparent_theme {
                ((if pal.is_light { 244u32 } else { 236u32 }) * opacity) >> 8
            } else {
                opacity
            };
            self.fill_rect_alpha(wx, wy, ww, wh, pal.well_bg, well_alpha);
            self.stroke_rect_alpha(wx, wy, ww, wh, outer_border, (155 * opacity) >> 8);
        }

        // 7. Subtle diagonal bottom-right Crystal Glass resize grip cue (when windowed)
        if !maximized && w > 80 && h > 60 {
            let gx = x + w - 4;
            let gy = y + h - 4;
            let grip_col = if pal.is_light { 0x475569 } else { 0x94A3B8 };
            let ga = (165 * opacity) >> 8;
            for i in 0..3 {
                let d = i * 3;
                self.fill_rect_alpha(gx - d, gy, 2, 2, grip_col, ga);
                if i < 2 {
                    self.fill_rect_alpha(gx, gy - (i + 1) * 3, 2, 2, grip_col, ga);
                }
            }
            self.fill_rect_alpha(gx - 3, gy - 3, 2, 2, grip_col, ga);
        }
    }

    /// Render a full-opacity **Crystal Glass window frame** (`ZirvGlass`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glass_window_chrome(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        titlebar_h: i32,
        accent: u32,
        focused: bool,
        maximized: bool,
        hovered_title: bool,
        hovered_min: bool,
        hovered_max: bool,
        hovered_close: bool,
        icon: IconId,
        title: &str,
    ) {
        self.draw_glass_window_chrome_alpha(
            x,
            y,
            w,
            h,
            titlebar_h,
            accent,
            focused,
            maximized,
            hovered_title,
            hovered_min,
            hovered_max,
            hovered_close,
            icon,
            title,
            255,
        );
    }

    /// Render a refined beveled crystal section card inside an application window.
    pub fn draw_glass_card(&mut self, x: i32, y: i32, w: i32, h: i32, tint_rgb: u32, border_rgb: u32) {
        if !self.clip.intersects(x, y, w, h) {
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;
        let alpha = if self.transparent_theme {
            if is_light { 235 } else { 212 }
        } else {
            255
        };
        self.fill_rounded_rect(x, y, w, h, tint_rgb, alpha);
        // Subtle top bevel sheen
        self.fill_rect_alpha(x + 2, y + 1, (w - 4).max(0), 1, 0xFFFFFF, if is_light { 165 } else { 42 });
        self.stroke_rect_alpha(x, y, w, h, border_rgb, 175);
    }

    /// Render a real-time executive telemetry area/line sparkline chart (`samples` in `0..=100`).
    pub fn draw_sparkline_graph(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        samples: &[u8],
        line_rgb: u32,
    ) {
        if w < 8 || h < 8 || !self.clip.intersects(x, y, w, h) {
            return;
        }
        let pal = self.palette();
        let bg = if pal.is_light { 0xF3F4F6 } else { 0x0E1015 };
        self.fill_rect_alpha(x, y, w, h, bg, 225);
        for q in 1..4 {
            let gy = y + (h * q) / 4;
            self.fill_rect_alpha(x + 1, gy, w - 2, 1, pal.divider, 95);
        }
        for q in 1..5 {
            let gx = x + (w * q) / 5;
            self.fill_rect_alpha(gx, y + 1, 1, h - 2, pal.divider, 65);
        }
        if samples.len() >= 2 {
            let n = samples.len();
            let mut prev_x = x + 2;
            let mut prev_y = y + h - 2 - (((samples[0].min(100) as i32) * (h - 6)) / 100);
            for i in 1..n {
                let sx = x + 2 + ((i as i32) * (w - 4)) / ((n - 1) as i32);
                let sy = y + h - 2 - (((samples[i].min(100) as i32) * (h - 6)) / 100);
                let span_w = (sx - prev_x).max(1);
                let mid_y = (prev_y + sy) / 2;
                let fill_h = (y + h - 1 - mid_y).max(0);
                if fill_h > 0 {
                    self.fill_rect_alpha(prev_x, mid_y, span_w, fill_h, line_rgb, if pal.is_light { 42 } else { 52 });
                }
                self.draw_line_aa(prev_x, prev_y, sx, sy, line_rgb);
                prev_x = sx;
                prev_y = sy;
            }
        }
        self.stroke_rect_alpha(x, y, w, h, pal.card_border, 190);
    }

    /// Render a glossy beveled **Crystal Glass button** with upper-half specular reflection,
    /// inner white bevel edge, and luminous backlit hover/active glow.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glass_button(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        base_rgb: u32,
        accent_rgb: u32,
        active: bool,
        hovered: bool,
    ) {
        if !self.clip.intersects(x - 1, y - 1, w + 2, h + 2) {
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;

        let fill = if active {
            if hovered {
                blend_rgb_fast(accent_rgb, 0xFFFFFF, if is_light { 26 } else { 36 })
            } else {
                accent_rgb
            }
        } else if hovered {
            blend_rgb_fast(base_rgb, accent_rgb, if is_light { 36 } else { 44 })
        } else {
            base_rgb
        };

        let alpha = if self.transparent_theme {
            if active { 238 } else if hovered { 218 } else { 188 }
        } else {
            255
        };

        self.fill_rounded_rect(x, y, w, h, fill, alpha);

        // Signature Crystal Glass upper-half glossy specular band + inner top bevel
        if self.transparent_theme && h >= 10 && w >= 10 {
            let half_h = ((h - 2) * 46) / 100;
            let gloss_a = if active {
                68
            } else if hovered {
                if is_light { 86 } else { 48 }
            } else if is_light {
                64
            } else {
                28
            };
            self.fill_rect_alpha(x + 2, y + 1, w - 4, half_h.max(2), 0xFFFFFF, gloss_a);
            self.fill_rect_alpha(x + 2, y + 1, w - 4, 1, 0xFFFFFF, if is_light { 165 } else { 78 });
            if hovered || active {
                self.draw_glass_pill_glow(x + 1, y + 1, w - 2, h - 2, accent_rgb, if active { 75 } else { 62 });
            }
        }

        let border = if active {
            blend_rgb_fast(accent_rgb, 0x0F172A, if is_light { 35 } else { 0 })
        } else if hovered {
            blend_rgb_fast(if is_light { 0x64748B } else { 0x475569 }, accent_rgb, 130)
        } else if is_light {
            0xB6C4D6
        } else {
            0x364359
        };
        self.stroke_rect_alpha(x, y, w, h, border, if active || hovered { 225 } else { 165 });
    }

    /// Render a luminous frosted **Crystal Glass taskbar** across the bottom of the desktop
    /// with diagonal glass reflections, upper-half glossy sheen, and double top specular rim.
    pub fn draw_glass_taskbar(&mut self, y: i32, h: i32) {
        let pal = self.palette();
        let alpha = if pal.is_light { 164 } else { 154 };
        let outer = if pal.is_light { 0x64748B } else { 0x060A14 };
        self.draw_glass_panel_opacity(0, y, self.width, h, pal.taskbar_tint, alpha, false, outer, 255);
        if self.transparent_theme {
            // Double specular top bezel (crisp dark outer edge + luminous bright white crystal bevel)
            self.fill_rect_alpha(0, y, self.width, 1, outer, 190);
            self.fill_rect_alpha(0, y + 1, self.width, 1, 0xFFFFFF, if pal.is_light { 205 } else { 96 });
            // Upper-half translucent glass sheen across the entire taskbar
            self.fill_rect_alpha(0, y + 2, self.width, (h / 2) - 3, 0xFFFFFF, if pal.is_light { 58 } else { 26 });
            // Subtle bottom depth anchor
            self.fill_rect_alpha(0, y + h - 3, self.width, 3, 0x050A14, if pal.is_light { 24 } else { 52 });
        }
    }

    /// Render a glossy crystal progress bar with specular highlight strip.
    pub fn draw_progress_bar(&mut self, x: i32, y: i32, w: i32, h: i32, pct: u32, fill_rgb: u32) {
        let pal = self.palette();
        let track = if pal.is_light { 0xD2DCE8 } else { 0x1E2636 };
        self.fill_rounded_rect(x, y, w, h, track, 235);
        self.stroke_rect_alpha(x, y, w, h, pal.card_border, 170);
        let fw = ((w as u64) * (pct.min(100) as u64) / 100) as i32;
        if fw > 0 {
            self.fill_rounded_rect(x, y, fw, h, fill_rgb, 245);
            if h >= 6 && fw >= 4 {
                self.fill_rect_alpha(x + 1, y + 1, fw - 2, (h / 2).max(2), 0xFFFFFF, 78);
            }
        }
    }

    // =========================================================================
    // Clipped Anti-Aliased Typography & Vector Icon Rendering
    // =========================================================================

    pub fn draw_font_text(
        &mut self,
        atlas: &FontAtlas<'_>,
        x: i32,
        y: i32,
        max_x: i32,
        text: &str,
        rgb: u32,
    ) {
        let ch = atlas.cell_h as i32;
        if y + ch <= self.clip.y0 || y >= self.clip.y1 || x >= self.clip.x1 {
            return;
        }
        let cw = atlas.cell_w;
        let mut cx = x;
        for b in text.bytes() {
            let adv = atlas.advance(b);
            if cx + adv > max_x {
                break;
            }
            if cx + (cw as i32) > self.clip.x0 && cx < self.clip.x1 {
                if let Some(alpha_map) = atlas.glyph_alpha(b) {
                    for gy in 0..atlas.cell_h {
                        let py = y + gy as i32;
                        if py < self.clip.y0 || py >= self.clip.y1 {
                            continue;
                        }
                        let row_off = gy * cw;
                        for gx in 0..cw {
                            let px = cx + gx as i32;
                            if px < self.clip.x0 || px >= self.clip.x1 {
                                continue;
                            }
                            let a = alpha_map[row_off + gx] as u32;
                            if a > 0 {
                                let bg = self.scene.get_pixel_unchecked(px, py);
                                self.scene.put_pixel_unchecked(px, py, blend_rgb_fast(bg, rgb, a));
                            }
                        }
                    }
                }
            }
            cx += adv;
        }
    }

    pub fn draw_ui(&mut self, x: i32, y: i32, text: &str, rgb: u32) {
        let f = font_ui_15();
        self.draw_font_text(&f, x, y, self.width, text, rgb);
    }

    pub fn draw_ui_clipped(&mut self, x: i32, y: i32, max_x: i32, text: &str, rgb: u32) {
        let f = font_ui_15();
        self.draw_font_text(&f, x, y, max_x.min(self.width), text, rgb);
    }

    pub fn draw_heading(&mut self, x: i32, y: i32, text: &str, rgb: u32) {
        let f = font_ui_28();
        self.draw_font_text(&f, x, y, self.width, text, rgb);
    }

    pub fn draw_mono(&mut self, x: i32, y: i32, max_x: i32, text: &str, rgb: u32) {
        let f = font_mono_14();
        self.draw_font_text(&f, x, y, max_x.min(self.width), text, rgb);
    }

    pub fn draw_icon_atlas(&mut self, atlas: &IconAtlas<'_>, id: IconId, x: i32, y: i32, rgb: u32) {
        let sz = atlas.size as i32;
        if !self.clip.intersects(x, y, sz, sz) {
            return;
        }
        let Some(alpha_map) = atlas.alpha_slice(id) else {
            return;
        };
        let sz_u = atlas.size;
        for iy in 0..sz_u {
            let py = y + iy as i32;
            if py < self.clip.y0 || py >= self.clip.y1 {
                continue;
            }
            let row_off = iy * sz_u;
            for ix in 0..sz_u {
                let px = x + ix as i32;
                if px < self.clip.x0 || px >= self.clip.x1 {
                    continue;
                }
                let a = alpha_map[row_off + ix] as u32;
                if a > 0 {
                    let bg = self.scene.get_pixel_unchecked(px, py);
                    self.scene.put_pixel_unchecked(px, py, blend_rgb_fast(bg, rgb, a));
                }
            }
        }
    }

    pub fn draw_icon_28(&mut self, id: IconId, x: i32, y: i32, rgb: u32) {
        let a = icons_28();
        self.draw_icon_atlas(&a, id, x, y, rgb);
    }

    pub fn draw_icon_18(&mut self, id: IconId, x: i32, y: i32, rgb: u32) {
        let a = icons_18();
        self.draw_icon_atlas(&a, id, x, y, rgb);
    }

    pub fn draw_icon_12(&mut self, id: IconId, x: i32, y: i32, rgb: u32) {
        let a = icons_12();
        self.draw_icon_atlas(&a, id, x, y, rgb);
    }

    // =========================================================================
    // Crisp Hardware-Style Cursor Overlay (drawn on `present` surface)
    // =========================================================================

    fn draw_cursor_on(surf: &mut FluxSurface, x: i32, y: i32, shape: CursorShape) {
        const ARROW: [&str; 16] = [
            "X             ",
            "XX            ",
            "X.X           ",
            "X..X          ",
            "X...X         ",
            "X....X        ",
            "X.....X       ",
            "X......X      ",
            "X.......X     ",
            "X........X    ",
            "X.....XXXX    ",
            "X..X..X       ",
            "X.X X..X      ",
            "XX   X..X     ",
            "      X..X    ",
            "      XXXX    ",
        ];
        const RESIZE_EW: [&str; 15] = [
            "               ",
            "               ",
            "               ",
            "   XX     XX   ",
            "  X.X     X.X  ",
            " X..XXXXXXX..X ",
            "X.............X",
            " X..XXXXXXX..X ",
            "  X.X     X.X  ",
            "   XX     XX   ",
            "               ",
            "               ",
            "               ",
            "               ",
            "               ",
        ];
        const RESIZE_NS: [&str; 15] = [
            "       X       ",
            "      X.X      ",
            "     X...X     ",
            "    X.....X    ",
            "    XXX.XXX    ",
            "      X.X      ",
            "      X.X      ",
            "      X.X      ",
            "      X.X      ",
            "      X.X      ",
            "    XXX.XXX    ",
            "    X.....X    ",
            "     X...X     ",
            "      X.X      ",
            "       X       ",
        ];
        const RESIZE_NWSE: [&str; 15] = [
            "               ",
            " XXXXXX        ",
            " X....X        ",
            " X...X         ",
            " X..X.X        ",
            " X.X X.X       ",
            " XX   X.X      ",
            "       X.X     ",
            "        X.X XX ",
            "         X.X.X ",
            "          X..X ",
            "         X...X ",
            "        X....X ",
            "        XXXXXX ",
            "               ",
        ];
        const RESIZE_NESW: [&str; 15] = [
            "               ",
            "        XXXXXX ",
            "        X....X ",
            "         X...X ",
            "        X.X..X ",
            "       X.X X.X ",
            "      X.X   XX ",
            "     X.X       ",
            " XX X.X        ",
            " X.X.X         ",
            " X..X          ",
            " X...X         ",
            " X....X        ",
            " XXXXXX        ",
            "               ",
        ];

        let (rows, ox, oy): (&[&str], i32, i32) = match shape {
            CursorShape::Arrow => (&ARROW, 0, 0),
            CursorShape::ResizeEW => (&RESIZE_EW, -7, -6),
            CursorShape::ResizeNS => (&RESIZE_NS, -7, -7),
            CursorShape::ResizeNWSE => (&RESIZE_NWSE, -7, -7),
            CursorShape::ResizeNESW => (&RESIZE_NESW, -7, -7),
        };
        for (dy, row) in rows.iter().enumerate() {
            let py = y + oy + dy as i32;
            if py < 0 || py >= surf.height {
                continue;
            }
            for (dx, ch) in row.bytes().enumerate() {
                let px = x + ox + dx as i32;
                if px < 0 || px >= surf.width {
                    continue;
                }
                match ch {
                    b'X' => {
                        if px + 1 < surf.width && py + 1 < surf.height {
                            let bg = surf.get_pixel_unchecked(px + 1, py + 1);
                            surf.put_pixel_unchecked(px + 1, py + 1, blend_rgb_fast(bg, 0x000000, 95));
                        }
                        surf.put_pixel_unchecked(px, py, 0x090D16);
                    }
                    b'.' => surf.put_pixel_unchecked(px, py, 0xF8FAFC),
                    _ => {}
                }
            }
        }
    }
}
