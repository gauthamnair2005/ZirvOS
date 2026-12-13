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
pub use surface::{
    add_rgb_clamped, blend_rgb_fast, blend_span_solid_sse2, fill_span_u32_fast, lerp_rgb,
    FluxSurface,
};
pub use theme::{
    AccentPreset, CursorTheme, FontStyle, ThemeMode, ThemePalette, UiStyleSpec, VisualStyle,
    WallpaperPreset, ACCENT_PRESETS, WALLPAPER_PRESETS,
};

use zirv_shell::sys;
use zirvos_abi::GpuInfo;

pub const CURSOR_W: i32 = 24;
pub const CURSOR_H: i32 = 26;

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
    cursor_theme: CursorTheme,
    last_cursor_theme: CursorTheme,
    font_style: FontStyle,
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
            cursor_theme: CursorTheme::CrystalLight,
            last_cursor_theme: CursorTheme::CrystalLight,
            font_style: FontStyle::UiSans,
            cursor_drawn: false,
            hardware_supported: hw_ok,
            transparent_theme: enabled,
            theme_mode: ThemeMode::Light,
            accent_idx: 0,
            wallpaper_idx: 1,
            style: UiStyleSpec::default_metro(),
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
        self.transparent_theme && self.style.visual_style.is_glass()
    }

    #[inline]
    pub fn is_glass_enabled(&self) -> bool {
        self.transparent_theme
    }

    #[inline]
    pub fn visual_style(&self) -> VisualStyle {
        self.style.visual_style
    }

    #[inline]
    pub fn is_metro(&self) -> bool {
        self.style.visual_style.is_metro()
    }

    pub fn set_visual_style(&mut self, vs: VisualStyle) -> bool {
        if self.style.visual_style != vs {
            self.style.visual_style = vs;
            true
        } else {
            false
        }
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
    pub fn font_style(&self) -> FontStyle {
        self.font_style
    }

    pub fn set_font_style(&mut self, style: FontStyle) -> bool {
        if self.font_style != style {
            self.font_style = style;
            true
        } else {
            false
        }
    }

    #[inline]
    pub fn has_translucency(&self) -> bool {
        self.transparent_theme
    }

    #[inline]
    pub fn ui_scale_pct(&self) -> u16 {
        self.style.ui_scale_pct.clamp(100, 140)
    }

    pub fn set_ui_scale_pct(&mut self, pct: u16) -> bool {
        let clamped = match pct {
            0..=107 => 100,
            108..=120 => 115,
            121..=132 => 125,
            _ => 140,
        };
        if self.style.ui_scale_pct != clamped {
            self.style.ui_scale_pct = clamped;
            true
        } else {
            false
        }
    }

    #[inline]
    pub fn cursor_theme(&self) -> CursorTheme {
        self.cursor_theme
    }

    pub fn set_cursor_theme(&mut self, theme: CursorTheme) -> bool {
        if self.cursor_theme != theme {
            self.cursor_theme = theme;
            true
        } else {
            false
        }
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

    #[inline]
    pub fn set_clip(&mut self, rect: DirtyRect) {
        self.clip = rect;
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
            CursorShape::Arrow => DirtyRect::new(x - 1, y - 1, CURSOR_W + 2, CURSOR_H + 2),
            _ => DirtyRect::new(x - 10, y - 10, 22, 22),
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
        let theme = self.cursor_theme;
        let new_rect = self.cursor_bounds(cursor_x, cursor_y, shape);

        // Restore old cursor footprint if it lies outside `d`
        if !old_rect.is_empty() {
            self.present.copy_rect_from(&self.scene, old_rect);
        }
        // Copy newly composited scene damage into present buffer
        self.present.copy_rect_from(&self.scene, d);
        // Overlay crisp anti-aliased cursor on present buffer
        Self::draw_cursor_on(&mut self.present, cursor_x, cursor_y, shape, theme);
        self.last_cursor = (cursor_x, cursor_y);
        self.last_cursor_rect = new_rect;
        self.last_cursor_shape = shape;
        self.last_cursor_theme = theme;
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
            // Only merge damage + cursor into a single VRAM blit when they are nearby;
            // otherwise issue two tiny separate blits so a bottom-right toast + top-left cursor
            // NEVER explodes into a full-screen 6 MiB VRAM copy + VSync stall!
            let merged = d.union(new_rect).clamp(self.width, self.height);
            let d_area = (d.width() as i64) * (d.height() as i64);
            let c_area = (new_rect.width() as i64) * (new_rect.height() as i64);
            let m_area = (merged.width() as i64) * (merged.height() as i64);
            if !new_rect.is_empty() && m_area <= (d_area + c_area) * 2 + 4096 {
                self.blit_rect(merged);
                if !old_rect.is_empty()
                    && !merged.intersects(old_rect.x0, old_rect.y0, old_rect.width(), old_rect.height())
                {
                    self.blit_rect(old_rect);
                }
            } else {
                self.blit_rect(d);
                let cur_merged = if !old_rect.is_empty() {
                    old_rect.union(new_rect).clamp(self.width, self.height)
                } else {
                    new_rect
                };
                if !cur_merged.is_empty() && cur_merged.width() * cur_merged.height() <= 64 * 64 {
                    self.blit_rect(cur_merged);
                } else {
                    if !old_rect.is_empty()
                        && !d.intersects(old_rect.x0, old_rect.y0, old_rect.width(), old_rect.height())
                    {
                        self.blit_rect(old_rect);
                    }
                    if !new_rect.is_empty()
                        && !d.intersects(new_rect.x0, new_rect.y0, new_rect.width(), new_rect.height())
                    {
                        self.blit_rect(new_rect);
                    }
                }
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
        let theme = self.cursor_theme;
        if self.cursor_drawn
            && self.last_cursor == (new_x, new_y)
            && self.last_cursor_shape == shape
            && self.last_cursor_theme == theme
        {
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
        Self::draw_cursor_on(&mut self.present, new_x, new_y, shape, theme);
        self.last_cursor = (new_x, new_y);
        self.last_cursor_rect = new_rect;
        self.last_cursor_shape = shape;
        self.last_cursor_theme = theme;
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
        let span = r.width() as usize;
        for py in r.y0..r.y1 {
            let row_off = (py * self.width + r.x0) as usize;
            unsafe {
                blend_span_solid_sse2(self.scene.ptr.add(row_off), span, rgb, alpha);
            }
        }
    }

    /// Symmetric half-pixel SDF corner alpha coverage (`0..=255`) for a rounded rectangle
    /// of dimensions `(w, h)` with corner radius `r`, evaluated at local pixel `(lx, ly)`.
    #[inline(always)]
    fn rrect_cov(lx: i32, ly: i32, w: i32, h: i32, r: i32) -> u32 {
        if r <= 0 {
            return 255;
        }
        let rad = r.min(w / 2).min(h / 2);
        if rad <= 0 {
            return 255;
        }
        let r2 = rad * 2;
        let px2 = lx * 2 + 1;
        let py2 = ly * 2 + 1;
        let dx = if px2 < r2 {
            r2 - px2
        } else if px2 > w * 2 - r2 {
            px2 - (w * 2 - r2)
        } else {
            0
        };
        let dy = if py2 < r2 {
            r2 - py2
        } else if py2 > h * 2 - r2 {
            py2 - (h * 2 - r2)
        } else {
            0
        };
        if dx == 0 || dy == 0 {
            return 255;
        }
        let d2 = dx * dx + dy * dy;
        let r_in = (r2 - 2).max(0);
        let r_in_sq = r_in * r_in;
        let r_out_sq = r2 * r2;
        if d2 <= r_in_sq {
            255
        } else if d2 >= r_out_sq {
            0
        } else {
            (((r_out_sq - d2) * 255) / (r_out_sq - r_in_sq).max(1)) as u32
        }
    }

    /// Smooth anti-aliased 1px ring coverage (`0..=255`) along the rounded rectangle perimeter.
    #[inline(always)]
    fn rrect_stroke_cov(lx: i32, ly: i32, w: i32, h: i32, r: i32) -> u32 {
        if r <= 0 {
            return if lx == 0 || lx == w - 1 || ly == 0 || ly == h - 1 { 255 } else { 0 };
        }
        let rad = r.min(w / 2).min(h / 2);
        if rad <= 0 {
            return if lx == 0 || lx == w - 1 || ly == 0 || ly == h - 1 { 255 } else { 0 };
        }
        let r2 = rad * 2;
        let px2 = lx * 2 + 1;
        let py2 = ly * 2 + 1;
        let dx = if px2 < r2 {
            r2 - px2
        } else if px2 > w * 2 - r2 {
            px2 - (w * 2 - r2)
        } else {
            0
        };
        let dy = if py2 < r2 {
            r2 - py2
        } else if py2 > h * 2 - r2 {
            py2 - (h * 2 - r2)
        } else {
            0
        };
        if dx == 0 && dy == 0 {
            return 0;
        }
        if dx == 0 || dy == 0 {
            return if lx == 0 || lx == w - 1 || ly == 0 || ly == h - 1 { 255 } else { 0 };
        }
        let d2 = dx * dx + dy * dy;
        let eval = |edge: i32| -> u32 {
            let lo = (edge - 2).max(0);
            let lo2 = lo * lo;
            let hi2 = edge * edge;
            if d2 <= lo2 {
                255
            } else if d2 >= hi2 {
                0
            } else {
                (((hi2 - d2) * 255) / (hi2 - lo2).max(1)) as u32
            }
        };
        eval(r2 + 1).saturating_sub(eval((r2 - 1).max(0)))
    }

    /// Fill a smooth anti-aliased rounded rectangle with explicit corner radius `radius`.
    #[allow(clippy::too_many_arguments)]
    pub fn fill_rounded_rect_r(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        rgb: u32,
        alpha: u32,
    ) {
        if alpha == 0 || w <= 0 || h <= 0 {
            return;
        }
        let rad = radius.clamp(0, (w.min(h) / 2).max(0));
        if rad <= 0 {
            self.fill_rect_alpha(x, y, w, h, rgb, alpha);
            return;
        }
        let r = DirtyRect::new(x, y, w, h).intersect(self.clip);
        if r.is_empty() {
            return;
        }
        let mid_y0 = (y + rad).max(r.y0);
        let mid_y1 = (y + h - rad).min(r.y1);
        for py in r.y0..r.y1 {
            let ly = py - y;
            let row_off = (py * self.width) as usize;
            if py >= mid_y0 && py < mid_y1 {
                if alpha >= 255 {
                    unsafe {
                        fill_span_u32_fast(
                            self.scene.ptr.add(row_off + r.x0 as usize),
                            (r.x1 - r.x0) as usize,
                            rgb,
                        );
                    }
                } else {
                    for px in r.x0..r.x1 {
                        let idx = row_off + px as usize;
                        let bg = unsafe { *self.scene.ptr.add(idx) };
                        unsafe { *self.scene.ptr.add(idx) = blend_rgb_fast(bg, rgb, alpha) };
                    }
                }
            } else {
                for px in r.x0..r.x1 {
                    let cov = Self::rrect_cov(px - x, ly, w, h, rad);
                    if cov > 0 {
                        let a = if cov >= 255 { alpha } else { (alpha * cov) >> 8 };
                        if a > 0 {
                            let idx = row_off + px as usize;
                            let bg = unsafe { *self.scene.ptr.add(idx) };
                            unsafe { *self.scene.ptr.add(idx) = blend_rgb_fast(bg, rgb, a) };
                        }
                    }
                }
            }
        }
    }

    /// Stroke a crisp 1px anti-aliased rounded rectangle perimeter with corner radius `radius`.
    #[allow(clippy::too_many_arguments)]
    pub fn stroke_rounded_rect_r(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        rgb: u32,
        alpha: u32,
    ) {
        if alpha == 0 || w <= 1 || h <= 1 {
            return;
        }
        let rad = radius.clamp(0, (w.min(h) / 2).max(0));
        if rad <= 0 {
            self.stroke_rect_alpha(x, y, w, h, rgb, alpha);
            return;
        }
        let r = DirtyRect::new(x, y, w, h).intersect(self.clip);
        if r.is_empty() {
            return;
        }
        // Straight segments (fast spans)
        self.fill_rect_alpha(x + rad, y, (w - rad * 2).max(0), 1, rgb, alpha);
        self.fill_rect_alpha(x + rad, y + h - 1, (w - rad * 2).max(0), 1, rgb, alpha);
        self.fill_rect_alpha(x, y + rad, 1, (h - rad * 2).max(0), rgb, alpha);
        self.fill_rect_alpha(x + w - 1, y + rad, 1, (h - rad * 2).max(0), rgb, alpha);

        // Smooth AA corner arcs (4 small rad x rad corner boxes)
        let corners = [
            DirtyRect::new(x, y, rad, rad),
            DirtyRect::new(x + w - rad, y, rad, rad),
            DirtyRect::new(x, y + h - rad, rad, rad),
            DirtyRect::new(x + w - rad, y + h - rad, rad, rad),
        ];
        for cb in corners {
            let cr = cb.intersect(r);
            if cr.is_empty() {
                continue;
            }
            for py in cr.y0..cr.y1 {
                let ly = py - y;
                let row_off = (py * self.width) as usize;
                for px in cr.x0..cr.x1 {
                    let cov = Self::rrect_stroke_cov(px - x, ly, w, h, rad);
                    if cov > 0 {
                        let a = (alpha * cov) >> 8;
                        if a > 0 {
                            let idx = row_off + px as usize;
                            let bg = unsafe { *self.scene.ptr.add(idx) };
                            unsafe { *self.scene.ptr.add(idx) = blend_rgb_fast(bg, rgb, a) };
                        }
                    }
                }
            }
        }
    }

    pub fn fill_rounded_rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32, alpha: u32) {
        let rad = if w < 10 || h < 10 { 2 } else { 6 };
        self.fill_rounded_rect_r(x, y, w, h, rad, rgb, alpha);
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

    /// Perceived BT.601 luminance (`0..=255`) of a 24-bit RGB color.
    #[inline(always)]
    fn rgb_luma(rgb: u32) -> u32 {
        let r = (rgb >> 16) & 0xFF;
        let g = (rgb >> 8) & 0xFF;
        let b = rgb & 0xFF;
        (r * 77 + g * 150 + b * 29) >> 8
    }

    /// Sample average perceived luminance (`0..=255`) of the live composited scene behind
    /// `(x, y, w, h)` in O(1) using 5 distributed points.
    pub fn sample_scene_luma(&self, x: i32, y: i32, w: i32, h: i32) -> u32 {
        if self.width <= 0 || self.height <= 0 {
            return 128;
        }
        let mw = w.max(1);
        let cy = (y + h / 2).clamp(0, self.height - 1);
        let y0 = (y + h / 4).clamp(0, self.height - 1);
        let y1 = (y + (h * 3) / 4).clamp(0, self.height - 1);
        let mut sum = 0u32;
        for i in 0..5i32 {
            let sx = (x + (mw * (i * 2 + 1)) / 10).clamp(0, self.width - 1);
            let sy = match i {
                1 => y0,
                3 => y1,
                _ => cy,
            };
            sum += Self::rgb_luma(self.scene.get_pixel_unchecked(sx, sy));
        }
        sum / 5
    }

    /// Render a smooth, feathered, luminance-adaptive white tint glow wrapping tightly
    /// around a title font.
    ///
    /// Uses a capsule distance field matched to the exact rendered text width with smooth
    /// quadratic edge falloff `(1 - d^2)^2` (zero hard boxy edges), dynamically boosting
    /// luminance when the glass passes over dark scenery and softening over bright skies.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_title_glow(
        &mut self,
        text_x: i32,
        text_y: i32,
        text_w: i32,
        text_h: i32,
        clip_bounds: DirtyRect,
        opacity: u32,
        focused: bool,
    ) {
        if opacity == 0 || !self.transparent_theme || text_w <= 0 || text_h <= 0 {
            return;
        }
        let luma = self.sample_scene_luma(text_x, text_y, text_w, text_h);
        let darkness = 255u32.saturating_sub(luma);
        let peak = if focused {
            138u32 + (darkness * 104) / 255 // 138..242
        } else {
            86u32 + (darkness * 74) / 255 // 86..160
        };
        let eff_peak = (peak * opacity) >> 8;
        if eff_peak == 0 {
            return;
        }

        let inset = 4.min(text_w / 2);
        let cx0 = text_x + inset;
        let cx1 = (text_x + text_w - inset).max(cx0);
        let cy = text_y + text_h / 2;

        let rx = 28i32;
        let ry = (text_h / 2 + 10).max(16);
        let rx2 = rx * rx;
        let ry2 = ry * ry;

        let r = DirtyRect::new(cx0 - rx, cy - ry, (cx1 - cx0) + rx * 2 + 1, ry * 2 + 1)
            .intersect(clip_bounds)
            .intersect(self.clip);
        if r.is_empty() {
            return;
        }

        for py in r.y0..r.y1 {
            let dy = py - cy;
            let dy_term = (dy * dy * 256) / ry2;
            if dy_term >= 256 {
                continue;
            }
            let row_off = (py * self.width) as usize;
            for px in r.x0..r.x1 {
                let nx = px.clamp(cx0, cx1);
                let dx = px - nx;
                let norm2 = ((dx * dx * 256) / rx2) + dy_term;
                if norm2 < 256 {
                    let t = (256 - norm2) as u32;
                    // Silky atmospheric mist feathering: smooth cubic-blended edge falloff
                    let falloff = (t * t * (t + 96)) / (256 * 352);
                    let a = (eff_peak * falloff) >> 8;
                    if a > 0 {
                        let idx = row_off + px as usize;
                        let bg = unsafe { *self.scene.ptr.add(idx) };
                        unsafe { *self.scene.ptr.add(idx) = blend_rgb_fast(bg, 0xFFFFFF, a) };
                    }
                }
            }
        }
    }

    /// Render a smooth anti-aliased **Mica** translucent surface (subtle desktop wallpaper tinting
    /// blended into a calm matte base with soft rounded corners and subtle luminous top edge).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_mica_panel(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        tint_rgb: u32,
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
        let rad = radius.clamp(0, (w.min(h) / 2).max(0));
        let is_light = self.theme_mode == ThemeMode::Light;
        if !self.transparent_theme {
            self.fill_rounded_rect_r(x, y, w, h, rad, tint_rgb, opacity);
            self.stroke_rounded_rect_r(x, y, w, h, rad, border_rgb, opacity);
            return;
        }

        // Calm Mica balance: ~81% clean surface + ~19% live pre-blurred wallpaper ambiance
        let base_a = if is_light { 206u32 } else { 200u32 };
        let eff_op = opacity;
        for py in r.y0..r.y1 {
            let row_off = (py * self.width) as usize;
            let ly = py - y;
            let in_corner_band = rad > 0 && (ly < rad || ly >= h - rad);
            for px in r.x0..r.x1 {
                let cov = if in_corner_band {
                    let lx = px - x;
                    if lx < rad || lx >= w - rad {
                        Self::rrect_cov(lx, ly, w, h, rad)
                    } else {
                        255
                    }
                } else {
                    255
                };
                if cov == 0 {
                    continue;
                }
                let idx = row_off + px as usize;
                let under = unsafe { *self.scene.ptr.add(idx) };
                let blur = self.sample_frosted(px, py);
                let mica = blend_rgb_fast(blur, tint_rgb, base_a);
                let a = (eff_op * cov) >> 8;
                let out = if a >= 255 { mica } else { blend_rgb_fast(under, mica, a) };
                unsafe { *self.scene.ptr.add(idx) = out };
            }
        }
        if w > 6 && h > 4 {
            let top_a = ((if is_light { 165u32 } else { 52u32 }) * opacity) >> 8;
            self.fill_rect_alpha(x + rad.max(2), y + 1, (w - rad.max(2) * 2).max(0), 1, 0xFFFFFF, top_a);
        }
        self.stroke_rounded_rect_r(x, y, w, h, rad, border_rgb, (215 * opacity) >> 8);
    }

    /// Render a smooth anti-aliased **Acrylic** translucent surface (rich frosted backdrop +
    /// delicate micro-noise luminosity texture + luminous inner rim) for Taskbar, Start Menu, & Flyouts.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_acrylic_panel(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        tint_rgb: u32,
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
        let rad = radius.clamp(0, (w.min(h) / 2).max(0));
        let is_light = self.theme_mode == ThemeMode::Light;
        if !self.transparent_theme {
            self.fill_rounded_rect_r(x, y, w, h, rad, tint_rgb, opacity);
            self.stroke_rounded_rect_r(x, y, w, h, rad, border_rgb, opacity);
            return;
        }

        // Rich Acrylic depth: ~66% calm tint + ~34% live blurred backdrop + delicate micro-grain
        let tint_a = if is_light { 166u32 } else { 174u32 };
        let eff_op = opacity;
        for py in r.y0..r.y1 {
            let row_off = (py * self.width) as usize;
            let ly = py - y;
            let in_corner_band = rad > 0 && (ly < rad || ly >= h - rad);
            for px in r.x0..r.x1 {
                let cov = if in_corner_band {
                    let lx = px - x;
                    if lx < rad || lx >= w - rad {
                        Self::rrect_cov(lx, ly, w, h, rad)
                    } else {
                        255
                    }
                } else {
                    255
                };
                if cov == 0 {
                    continue;
                }
                let idx = row_off + px as usize;
                let under = unsafe { *self.scene.ptr.add(idx) };
                let blur = self.sample_frosted(px, py);
                // Blend live underlying scene lightly into frosted blur for authentic layered Acrylic
                let frosted = blend_rgb_fast(under, blur, 212);
                let mut acrylic = blend_rgb_fast(frosted, tint_rgb, tint_a);
                // Subtle deterministic micro-grain (1-bit luminosity shimmer, never noisy)
                let grain = (((px.wrapping_mul(37)) ^ (py.wrapping_mul(17))) & 7) as u32;
                if grain == 0 {
                    acrylic = blend_rgb_fast(acrylic, 0xFFFFFF, if is_light { 12 } else { 8 });
                } else if grain == 5 {
                    acrylic = blend_rgb_fast(acrylic, 0x040812, if is_light { 7 } else { 10 });
                }
                let a = (eff_op * cov) >> 8;
                let out = if a >= 255 { acrylic } else { blend_rgb_fast(under, acrylic, a) };
                unsafe { *self.scene.ptr.add(idx) = out };
            }
        }
        if w > 6 && h > 4 {
            let rim_side = ((if is_light { 140u32 } else { 44u32 }) * opacity) >> 8;
            let inner_r = (rad - 1).max(0);
            self.stroke_rounded_rect_r(x + 1, y + 1, w - 2, h - 2, inner_r, 0xFFFFFF, rim_side);
        }
        self.stroke_rounded_rect_r(x, y, w, h, rad, border_rgb, (195 * opacity) >> 8);
    }

    /// Render a pure transparent **Crystal Glass panel** (`ZirvGlass`) with smooth anti-aliased
    /// rounded corners (`radius`), O(1) frosted backdrop refraction, minor crisp white shine
    /// streaks, and a physical double-bevel crystal rim (zero milky white wash when `tint_alpha == 0`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glass_panel_rounded(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        tint_rgb: u32,
        tint_alpha: u32,
        subtle_rim: bool,
        border_rgb: u32,
        opacity: u32,
    ) {
        if opacity == 0 || w <= 0 || h <= 0 {
            return;
        }
        if self.is_metro() {
            self.draw_acrylic_panel(x, y, w, h, radius, tint_rgb, border_rgb, opacity);
            return;
        }
        let r = DirtyRect::new(x, y, w, h).intersect(self.clip);
        if r.is_empty() {
            return;
        }
        let rad = radius.clamp(0, (w.min(h) / 2).max(0));

        if !self.is_transparent() {
            if rad == 0 {
                self.fill_rect_alpha(x, y, w, h, tint_rgb, opacity);
                self.stroke_rect_alpha(x, y, w, h, border_rgb, opacity);
            } else {
                self.fill_rounded_rect_r(x, y, w, h, rad, tint_rgb, opacity);
                self.stroke_rounded_rect_r(x, y, w, h, rad, border_rgb, opacity);
            }
            return;
        }

        let is_light = self.theme_mode == ThemeMode::Light;
        // Strong frosted refraction (~94%) keeps wallpaper vivid while suppressing sharp text bleed-through
        let eff_frost = (self.style.glass_strength.max(240) * opacity) >> 8;
        let eff_tint = (tint_alpha * opacity) >> 8;
        let sheen_h = (h / 6).clamp(4, 10);

        for py in r.y0..r.y1 {
            let row_off = (py * self.width) as usize;
            let ly = py - y;
            let in_corner_band = rad > 0 && (ly < rad || ly >= h - rad);
            // Minor crisp upper-edge white shine tint (never milky)
            let top_gloss = if ly >= 1 && ly < sheen_h {
                let base = if is_light { 22u32 } else { 16u32 };
                ((base * (sheen_h - ly) as u32) / sheen_h.max(1) as u32) * opacity >> 8
            } else {
                0
            };

            for px in r.x0..r.x1 {
                let cov = if in_corner_band {
                    let lx = px - x;
                    if lx < rad || lx >= w - rad {
                        Self::rrect_cov(lx, ly, w, h, rad)
                    } else {
                        255
                    }
                } else {
                    255
                };
                if cov == 0 {
                    continue;
                }
                let idx = row_off + px as usize;
                let under = unsafe { *self.scene.ptr.add(idx) };
                let blur = self.sample_frosted(px, py);
                let mut col = blend_rgb_fast(under, blur, eff_frost);
                if eff_tint > 0 {
                    col = blend_rgb_fast(col, tint_rgb, eff_tint);
                }

                // Delicate dual-band diagonal crystal glass white shine glints
                let diag = ((px - x) + (py - y) * 2) & 0xFF;
                let streak = if (diag >= 28 && diag < 52) || (diag >= 146 && diag < 164) {
                    let peak = if diag < 52 {
                        12 - (diag - 40).abs()
                    } else {
                        9 - (diag - 155).abs()
                    }
                    .max(0) as u32;
                    let strength = if is_light { peak + (peak >> 1) } else { peak + (peak >> 2) };
                    (strength * opacity) >> 8
                } else {
                    0
                };

                let highlight = (top_gloss + streak).min(36);
                if highlight > 0 {
                    col = blend_rgb_fast(col, 0xFFFFFF, highlight);
                }
                let final_col = if cov >= 255 {
                    col
                } else {
                    blend_rgb_fast(under, col, cov)
                };
                unsafe { *self.scene.ptr.add(idx) = final_col };
            }
        }

        // Physical Crystal Glass double-bevel rounded border:
        // 1. Crisp outer architectural rounded rim
        let outer_a = (195 * opacity) >> 8;
        self.stroke_rounded_rect_r(x, y, w, h, rad, border_rgb, outer_a);

        // 2. Razor-crisp 1px bright white concentric inner crystal glass bevel shine
        if subtle_rim && w > 4 && h > 4 {
            let rim_top = ((if is_light { 165u32 } else { 102u32 }) * opacity) >> 8;
            let rim_side = ((if is_light { 96u32 } else { 58u32 }) * opacity) >> 8;
            let inner_r = (rad - 1).max(0);
            self.stroke_rounded_rect_r(x + 1, y + 1, w - 2, h - 2, inner_r, 0xFFFFFF, rim_side);
            // Brighter top specular highlight edge
            let top_inset = inner_r.max(1);
            self.fill_rect_alpha(
                x + 1 + top_inset,
                y + 1,
                (w - 2 - top_inset * 2).max(0),
                1,
                0xFFFFFF,
                rim_top.saturating_sub(rim_side),
            );
        }
    }

    /// Render a pure transparent **Crystal Glass panel** (`ZirvGlass`) with smooth 10px rounded corners.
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
        self.draw_glass_panel_rounded(
            x, y, w, h, 10, tint_rgb, tint_alpha, subtle_rim, border_rgb, opacity,
        );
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

        // Modern Metro Mica/Acrylic theme: smooth anti-aliased rounded Mica window (r = 10)
        // with soft floating elevation shadow, gentle frosted wallpaper tint, and flush modern captions.
        if self.is_metro() {
            let win_r = if maximized { 0 } else { 10 };
            if !maximized {
                let s1 = ((if pal.is_light { if focused { 18u32 } else { 10u32 } } else if focused { 36 } else { 20 }) * opacity) >> 8;
                let s2 = ((if pal.is_light { if focused { 30u32 } else { 16u32 } } else if focused { 58 } else { 32 }) * opacity) >> 8;
                let s3 = ((if pal.is_light { if focused { 44u32 } else { 24u32 } } else if focused { 84 } else { 44 }) * opacity) >> 8;
                self.fill_rounded_rect_r(x - 8, y + 6, w + 16, h + 12, 16, 0x050A14, s1);
                self.fill_rounded_rect_r(x - 4, y + 4, w + 8, h + 7, 13, 0x050A14, s2);
                self.fill_rounded_rect_r(x - 1, y + 2, w + 2, h + 3, 11, 0x000000, s3);
            }

            let outer_border = if focused {
                blend_rgb_fast(pal.card_border, accent, if pal.is_light { 165 } else { 190 })
            } else if pal.is_light {
                0xC4CBD6
            } else {
                0x2B313F
            };

            // Full Mica translucent rounded window surface (calm ~81% surface + ~19% live blurred wallpaper)
            self.draw_mica_panel(x, y, w, h, win_r, pal.well_bg, outer_border, opacity);

            // Subtle translucent titlebar wash at top (rounded top edges clipped softly inside frame)
            let tb_wash = if focused {
                if pal.is_light { 0xFFFFFF } else { 0x1E2534 }
            } else if pal.is_light {
                0xE6E9EF
            } else {
                0x131720
            };
            self.fill_rounded_rect_r(
                x + 1,
                y + 1,
                (w - 2).max(0),
                titlebar_h - 1,
                if win_r > 1 { win_r - 1 } else { 0 },
                tb_wash,
                ((if focused { 118u32 } else { 78u32 }) * opacity) >> 8,
            );
            // Flatten bottom strip of titlebar wash so it meets the hairline cleanly
            self.fill_rect_alpha(
                x + 1,
                y + titlebar_h - 8,
                (w - 2).max(0),
                7,
                tb_wash,
                ((if focused { 118u32 } else { 78u32 }) * opacity) >> 8,
            );
            self.fill_rect_alpha(x + 1, y + titlebar_h - 1, (w - 2).max(0), 1, pal.divider, (185 * opacity) >> 8);

            // Crisp icon + typography in titlebar
            self.draw_icon_18(icon, x + 12, y + 8, if focused { accent } else { pal.text_muted });
            let title_col = if focused { pal.text_primary } else { pal.text_muted };
            self.draw_ui_clipped(x + 36, y + 8, x + w - 124, title, title_col);

            // Smooth rounded-pill Modern caption buttons (exact same hit rectangles as Crystal Glass)
            let pill_x = x + w - 114;
            let btn_y = y + 4;
            let bh = (titlebar_h - 8).max(22);
            let min_w = 31;
            let max_w = 31;
            let close_w = 42;
            let hov_neutral = if pal.is_light { 0x0F172A } else { 0xFFFFFF };
            let cap_fg = if focused { pal.text_primary } else { pal.text_muted };

            // Minimize
            if hovered_min {
                self.fill_rounded_rect_r(pill_x, btn_y, min_w, bh, 6, hov_neutral, ((if pal.is_light { 24u32 } else { 32u32 }) * opacity) >> 8);
            }
            self.draw_icon_12(IconId::Minimize, pill_x + 9, btn_y + (bh - 12) / 2, cap_fg);

            // Maximize / Restore
            let max_x = pill_x + min_w + 1;
            if hovered_max {
                self.fill_rounded_rect_r(max_x, btn_y, max_w, bh, 6, hov_neutral, ((if pal.is_light { 24u32 } else { 32u32 }) * opacity) >> 8);
            }
            let gx = max_x + 10;
            let gy = btn_y + (bh - 10) / 2;
            if maximized {
                self.fill_rect_alpha(gx + 3, gy, 8, 2, cap_fg, opacity);
                self.fill_rect_alpha(gx + 10, gy, 1, 7, cap_fg, opacity);
                self.fill_rect_alpha(gx + 8, gy + 6, 3, 1, cap_fg, opacity);
                self.fill_rect_alpha(gx, gy + 3, 8, 2, cap_fg, opacity);
                self.stroke_rect_alpha(gx, gy + 3, 8, 7, cap_fg, opacity);
            } else {
                self.fill_rect_alpha(gx, gy, 10, 2, cap_fg, opacity);
                self.stroke_rect_alpha(gx, gy, 10, 9, cap_fg, opacity);
            }

            // Close (smooth rounded vivid crimson on hover)
            let close_x = max_x + max_w + 1;
            if hovered_close {
                self.fill_rounded_rect_r(close_x, btn_y, close_w, bh, 6, 0xE81123, (238 * opacity) >> 8);
            }
            self.draw_icon_12(
                IconId::Close,
                close_x + (close_w - 12) / 2,
                btn_y + (bh - 12) / 2,
                if hovered_close { 0xFFFFFF } else { cap_fg },
            );

            // Re-stroke crisp AA outer rounded border cleanly
            self.stroke_rounded_rect_r(x, y, w, h, win_r, outer_border, (220 * opacity) >> 8);

            // Subtle smooth bottom-right resize grip dots
            if !maximized && w > 80 && h > 60 {
                let rx = x + w - 8;
                let ry = y + h - 8;
                let gc = if pal.is_light { 0x94A3B8 } else { 0x64748B };
                let ga = (155 * opacity) >> 8;
                self.fill_circle_aa(rx, ry, 1, gc, ga);
                self.fill_circle_aa(rx - 4, ry, 1, gc, ga);
                self.fill_circle_aa(rx, ry - 4, 1, gc, ga);
            }
            return;
        }

        let win_r = if maximized { 0 } else { 11 };

        // 1. 3-layer soft rounded floating ambient drop shadow (omitted when edge-to-edge maximized)
        if !maximized {
            if self.transparent_theme {
                let s1 = ((if pal.is_light { if focused { 18u32 } else { 10u32 } } else if focused { 32 } else { 18 }) * opacity) >> 8;
                let s2 = ((if pal.is_light { if focused { 30u32 } else { 18u32 } } else if focused { 54 } else { 30 }) * opacity) >> 8;
                let s3 = ((if pal.is_light { if focused { 46u32 } else { 26u32 } } else if focused { 82 } else { 44 }) * opacity) >> 8;
                self.fill_rounded_rect_r(x - 8, y + 6, w + 16, h + 12, 16, 0x050A14, s1);
                self.fill_rounded_rect_r(x - 4, y + 4, w + 8, h + 7, 13, 0x050A14, s2);
                self.fill_rounded_rect_r(x - 1, y + 2, w + 2, h + 3, 12, 0x000000, s3);
            } else {
                self.fill_rounded_rect_r(
                    x + 4,
                    y + 5,
                    w,
                    h,
                    win_r,
                    if pal.is_light { 0x94A3B8 } else { 0x050810 },
                    opacity,
                );
            }
        }

        // 2. Pure transparent Crystal Glass outer frame & titlebar (zero white wash, rounded corners)
        let base_tint = if focused {
            pal.frame_focused
        } else {
            pal.frame_unfocused
        };
        let frame_alpha = 0u32;
        let outer_border = if focused {
            if pal.is_light {
                blend_rgb_fast(0x1E293B, accent, 85)
            } else {
                blend_rgb_fast(0x0B1220, accent, 95)
            }
        } else if pal.is_light {
            0x475569
        } else {
            0x1E293B
        };

        self.draw_glass_panel_rounded(
            x,
            y,
            w,
            h,
            win_r,
            base_tint,
            frame_alpha,
            true,
            outer_border,
            opacity,
        );

        // 3. Minor top crystal glint + dynamic feathered white glow tightly hugging the title font
        if self.transparent_theme && w > 24 {
            let minor_glint = if hovered_title {
                26u32
            } else if focused {
                18u32
            } else {
                10u32
            };
            let glint_pad = win_r.max(2);
            self.fill_rect_alpha(
                x + glint_pad,
                y + 2,
                (w - glint_pad * 2).max(0),
                6,
                0xFFFFFF,
                (minor_glint * opacity) >> 8,
            );
            let max_tw = (w - 160).max(16);
            let tw = font_ui_15().measure_str(title).min(max_tw).max(16);
            let title_clip = DirtyRect::new(x + 2, y + 2, (w - 4).max(0), (titlebar_h - 3).max(0));
            // Subtle crisp white halo behind the 18x18 titlebar app icon
            let prev_clip = self.clip;
            self.clip = self.clip.intersect(title_clip);
            let icon_glow = ((if focused { 118u32 } else { 72u32 }) * opacity) >> 8;
            self.draw_radial_glow(x + 21, y + 17, 15, 0xFFFFFF, icon_glow);
            self.clip = prev_clip;
            // Dynamic luminance-adaptive feathered white mist wrapping the title font
            self.draw_title_glow(x + 36, y + 8, tw, 16, title_clip, opacity, focused);
        }

        // 4. Titlebar icon + crisp anti-aliased title text inside the dynamic white glow
        self.draw_icon_18(icon, x + 12, y + 8, if focused { pal.accent } else { pal.text_muted });
        let title_col = if self.transparent_theme {
            if focused { 0x0B1220 } else { 0x1E293B }
        } else if focused {
            pal.text_primary
        } else {
            pal.text_muted
        };
        self.draw_ui_clipped(x + 36, y + 8, x + w - 124, title, title_col);

        // 5. Connected 3-Button Jewel Crystal Caption Pill (Minimize | Maximize/Restore | Close)
        let pill_x = x + w - 114;
        let pill_y = y + 1;
        let min_w = 31;
        let max_w = 31;
        let close_w = 42;
        let bh = 22;
        let tray_border = if pal.is_light { 0x334155 } else { 0x0F172A };

        // Connected recessed outer bezel around all three caption buttons
        self.fill_rect_alpha(
            pill_x - 1,
            pill_y,
            min_w + max_w + close_w + 4,
            bh + 1,
            tray_border,
            (135 * opacity) >> 8,
        );

        // Sample live luminance behind Min/Max clear glass buttons for razor-crisp glyph contrast
        let caption_luma = self.sample_scene_luma(pill_x, pill_y, min_w + max_w, bh);
        let caption_fg = if caption_luma < 132 {
            if focused { 0xFFFFFF } else { 0xCBD5E1 }
        } else if focused {
            0x0B1220
        } else {
            0x334155
        };

        // 5a. Minimize button clear crystal glass jewel
        if hovered_min {
            self.fill_rect_alpha(
                pill_x,
                pill_y,
                min_w,
                bh,
                0x0284C7,
                (198 * opacity) >> 8,
            );
            self.draw_glass_pill_glow(pill_x, pill_y, min_w, bh, 0x38BDF8, (115 * opacity) >> 8);
        } else if !self.transparent_theme {
            self.fill_rect_alpha(
                pill_x,
                pill_y,
                min_w,
                bh,
                if pal.is_light { 0xE2ECF7 } else { 0x273449 },
                (180 * opacity) >> 8,
            );
        }
        self.fill_rect_alpha(
            pill_x,
            pill_y,
            min_w,
            bh / 2,
            0xFFFFFF,
            ((if hovered_min { 72u32 } else { 28u32 }) * opacity) >> 8,
        );
        self.fill_rect_alpha(pill_x, pill_y, min_w, 1, 0xFFFFFF, (115 * opacity) >> 8);
        self.draw_icon_12(
            IconId::Minimize,
            pill_x + 9,
            pill_y + 5,
            if hovered_min { 0xFFFFFF } else { caption_fg },
        );

        // 5b. Maximize / Restore toggle button clear crystal glass jewel
        let max_x = pill_x + min_w + 1;
        if hovered_max {
            self.fill_rect_alpha(
                max_x,
                pill_y,
                max_w,
                bh,
                0x0284C7,
                (198 * opacity) >> 8,
            );
            self.draw_glass_pill_glow(max_x, pill_y, max_w, bh, 0x38BDF8, (115 * opacity) >> 8);
        } else if !self.transparent_theme {
            self.fill_rect_alpha(
                max_x,
                pill_y,
                max_w,
                bh,
                if pal.is_light { 0xE2ECF7 } else { 0x273449 },
                (180 * opacity) >> 8,
            );
        }
        self.fill_rect_alpha(
            max_x,
            pill_y,
            max_w,
            bh / 2,
            0xFFFFFF,
            ((if hovered_max { 72u32 } else { 28u32 }) * opacity) >> 8,
        );
        self.fill_rect_alpha(max_x, pill_y, max_w, 1, 0xFFFFFF, (115 * opacity) >> 8);
        let max_fg = if hovered_max { 0xFFFFFF } else { caption_fg };
        if maximized {
            // Restore (overlapping twin-window glyph)
            let gx = max_x + 10;
            let gy = pill_y + 6;
            self.fill_rect_alpha(gx + 3, gy, 8, 2, max_fg, opacity);
            self.fill_rect_alpha(gx + 10, gy, 1, 7, max_fg, opacity);
            self.fill_rect_alpha(gx + 8, gy + 6, 3, 1, max_fg, opacity);
            self.fill_rect_alpha(gx, gy + 3, 8, 2, max_fg, opacity);
            self.stroke_rect_alpha(gx, gy + 3, 8, 7, max_fg, opacity);
        } else {
            // Maximize (crisp single window frame with 2px title cap)
            let gx = max_x + 10;
            let gy = pill_y + 6;
            self.fill_rect_alpha(gx, gy, 10, 2, max_fg, opacity);
            self.stroke_rect_alpha(gx, gy, 10, 9, max_fg, opacity);
        }

        // 5c. Close button translucent ruby crystal jewel
        let close_x = max_x + max_w + 1;
        let close_base = if hovered_close {
            0xE11D48
        } else if focused {
            0xDC2626
        } else {
            0x991B1B
        };
        let close_alpha = if hovered_close {
            232u32
        } else if focused {
            142u32
        } else {
            58u32
        };
        self.fill_rect_alpha(close_x, pill_y, close_w, bh, close_base, (close_alpha * opacity) >> 8);
        self.fill_rect_alpha(
            close_x,
            pill_y,
            close_w,
            bh / 2,
            0xFFFFFF,
            ((if hovered_close { 82u32 } else { 42u32 }) * opacity) >> 8,
        );
        if hovered_close {
            self.draw_glass_pill_glow(close_x, pill_y, close_w, bh, 0xFB7185, (145 * opacity) >> 8);
        }
        self.fill_rect_alpha(close_x, pill_y, close_w, 1, 0xFFFFFF, (125 * opacity) >> 8);
        self.draw_icon_12(
            IconId::Close,
            close_x + 15,
            pill_y + 5,
            if hovered_close || focused { 0xFFFFFF } else { caption_fg },
        );

        // 6. Recessed rounded inner app content space (calibrated less-transparent frosted
        //    surface so app text and controls stay calm and crisp while the surrounding
        //    titlebar, outer bezel, taskbar, and menus remain pure clear crystal glass!)
        let bezel = 7;
        let wx = x + bezel;
        let wy = y + titlebar_h;
        let ww = w - bezel * 2;
        let wh = h - titlebar_h - bezel;
        let well_r = if maximized { 0 } else { 7 };
        if ww > 8 && wh > 8 {
            if self.transparent_theme {
                self.stroke_rounded_rect_r(
                    wx - 1,
                    wy - 1,
                    ww + 2,
                    wh + 2,
                    if well_r > 0 { well_r + 1 } else { 0 },
                    0xFFFFFF,
                    ((if pal.is_light { 135u32 } else { 62u32 }) * opacity) >> 8,
                );
                // Calibrated frosted app content well (~77% crisp readability + ~23% live frosted backdrop)
                let well_alpha = ((if pal.is_light { 196u32 } else { 202u32 }) * opacity) >> 8;
                self.fill_rounded_rect_r(wx, wy, ww, wh, well_r, pal.well_bg, well_alpha);
                self.stroke_rounded_rect_r(wx, wy, ww, wh, well_r, outer_border, (150 * opacity) >> 8);
            } else {
                self.fill_rounded_rect_r(wx, wy, ww, wh, well_r, pal.well_bg, opacity);
                self.stroke_rounded_rect_r(wx, wy, ww, wh, well_r, outer_border, (165 * opacity) >> 8);
            }
        }

        // 7. Subtle diagonal bottom-right Crystal Glass resize grip cue (when windowed)
        if !maximized && w > 80 && h > 60 {
            let gx = x + w - 7;
            let gy = y + h - 7;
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

    /// Render a section card inside an application window (adapts automatically to Modern Metro Mica vs Crystal Glass).
    pub fn draw_glass_card(&mut self, x: i32, y: i32, w: i32, h: i32, tint_rgb: u32, border_rgb: u32) {
        if !self.clip.intersects(x, y, w, h) {
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;
        if self.is_metro() {
            let rad = 8;
            if w > 8 && h > 8 {
                self.fill_rounded_rect_r(x + 1, y + 2, w - 2, h, rad, 0x050A14, if is_light { 14 } else { 42 });
            }
            let a = if self.transparent_theme {
                if is_light { 216u32 } else { 212u32 }
            } else {
                255
            };
            self.fill_rounded_rect_r(x, y, w, h, rad, tint_rgb, a);
            if h >= 10 && w >= 16 {
                self.fill_rect_alpha(x + rad, y + 1, (w - rad * 2).max(0), 1, 0xFFFFFF, if is_light { 170 } else { 34 });
            }
            self.stroke_rounded_rect_r(x, y, w, h, rad, border_rgb, if is_light { 190 } else { 195 });
            return;
        }
        let rad = 9;
        // Subtle 1px ambient elevation drop shadow below card
        if w > 8 && h > 8 {
            self.fill_rounded_rect_r(
                x + 1,
                y + 2,
                w - 2,
                h,
                rad,
                0x040914,
                if is_light { 22 } else { 64 },
            );
        }
        if self.is_transparent() {
            let fill = if is_light { tint_rgb } else { 0x162030 };
            let alpha = if is_light { 184u32 } else { 192u32 };
            self.fill_rounded_rect_r(x, y, w, h, rad, fill, alpha);
            if h >= 10 && w >= 16 {
                self.fill_rect_alpha(
                    x + rad,
                    y + 1,
                    (w - rad * 2).max(0),
                    1,
                    0xFFFFFF,
                    if is_light { 190 } else { 54 },
                );
            }
            let rim = if border_rgb == 0xE2E8F0 || border_rgb == 0x263142 {
                if is_light { 0xCBD5E1 } else { 0x334155 }
            } else {
                border_rgb
            };
            self.stroke_rounded_rect_r(x, y, w, h, rad, rim, if is_light { 185 } else { 175 });
        } else {
            self.fill_rounded_rect_r(x, y, w, h, rad, tint_rgb, 255);
            self.stroke_rounded_rect_r(x, y, w, h, rad, border_rgb, 195);
        }
    }

    /// Render a flat, borderless **Horizontal Navigation Tab** (distinct from buttons!):
    /// Adapts automatically: sharp Modern Metro flush underline bar vs rounded Crystal Glass wash.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_nav_tab(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        accent_rgb: u32,
        active: bool,
        hovered: bool,
    ) {
        if !self.clip.intersects(x, y, w, h) || w <= 4 || h <= 6 {
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;
        if self.is_metro() {
            if active {
                self.fill_rounded_rect_r(x, y + 1, w, h - 4, 6, accent_rgb, if is_light { 20 } else { 36 });
                let ind_w = (w - 10).max(16).min(w);
                let ind_x = x + (w - ind_w) / 2;
                self.fill_rounded_rect_r(ind_x, y + h - 3, ind_w, 3, 2, accent_rgb, 255);
            } else if hovered {
                self.fill_rounded_rect_r(
                    x,
                    y + 1,
                    w,
                    h - 3,
                    6,
                    if is_light { 0x0F172A } else { 0xFFFFFF },
                    if is_light { 14 } else { 18 },
                );
                let ind_w = (w - 18).max(12).min(w);
                let ind_x = x + (w - ind_w) / 2;
                self.fill_rounded_rect_r(
                    ind_x,
                    y + h - 2,
                    ind_w,
                    2,
                    1,
                    if is_light { 0x64748B } else { 0x94A3B8 },
                    140,
                );
            }
            return;
        }
        if active {
            // Soft top-rounded accent wash (never a boxed button!)
            self.fill_rounded_rect_r(
                x,
                y + 1,
                w,
                h - 3,
                6,
                accent_rgb,
                if is_light { 24 } else { 42 },
            );
            // Bold 3px luminous bottom underline indicator bar
            let ind_w = (w - 14).max(16).min(w);
            let ind_x = x + (w - ind_w) / 2;
            self.fill_rounded_rect_r(ind_x, y + h - 3, ind_w, 3, 2, accent_rgb, 250);
            self.fill_rect_alpha(ind_x + 2, y + h - 3, (ind_w - 4).max(0), 1, 0xFFFFFF, 110);
        } else if hovered {
            // Whisper-soft flat hover wash + subtle muted bottom preview line
            self.fill_rounded_rect_r(
                x,
                y + 1,
                w,
                h - 3,
                6,
                if is_light { 0x0F172A } else { 0xFFFFFF },
                if is_light { 16 } else { 22 },
            );
            let ind_w = (w - 22).max(12).min(w);
            let ind_x = x + (w - ind_w) / 2;
            self.fill_rounded_rect_r(
                ind_x,
                y + h - 2,
                ind_w,
                2,
                1,
                if is_light { 0x64748B } else { 0x94A3B8 },
                115,
            );
        }
    }

    /// Render a flat, borderless **Sidebar Navigation Rail Item** (distinct from buttons!):
    /// Adapts automatically: crisp Modern Metro 4px flush vertical bar vs rounded Crystal Glass pill.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_nav_rail_item(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        accent_rgb: u32,
        active: bool,
        hovered: bool,
    ) {
        if !self.clip.intersects(x, y, w, h) || w <= 8 || h <= 8 {
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;
        if self.is_metro() {
            if active {
                self.fill_rounded_rect_r(x, y, w, h, 7, accent_rgb, if is_light { 26 } else { 48 });
                let ph = (h - 10).max(12);
                self.fill_rounded_rect_r(x + 2, y + (h - ph) / 2, 3, ph, 2, accent_rgb, 255);
            } else if hovered {
                self.fill_rounded_rect_r(
                    x,
                    y,
                    w,
                    h,
                    7,
                    if is_light { 0x0F172A } else { 0xFFFFFF },
                    if is_light { 14 } else { 18 },
                );
            }
            return;
        }
        if active {
            self.fill_rounded_rect_r(
                x,
                y,
                w,
                h,
                7,
                accent_rgb,
                if is_light { 30 } else { 52 },
            );
            // Crisp 3px vertical rounded accent indicator pill on the left edge
            let pill_h = (h - 12).max(12);
            let pill_y = y + (h - pill_h) / 2;
            self.fill_rounded_rect_r(x + 2, pill_y, 3, pill_h, 2, accent_rgb, 255);
        } else if hovered {
            self.fill_rounded_rect_r(
                x,
                y,
                w,
                h,
                7,
                if is_light { 0x0F172A } else { 0xFFFFFF },
                if is_light { 16 } else { 20 },
            );
        }
    }

    /// Render a tactile **Action Button** (`style`: `0`=Primary/Solid CTA, `1`=Secondary,
    /// `2`=Subtle Ghost, `3`=Danger) — adapts automatically between sharp flat Modern Metro
    /// blocks and sculpted rounded Crystal Glass buttons.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_action_button(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        base_rgb: u32,
        accent_rgb: u32,
        style: u8,
        hovered: bool,
    ) {
        if !self.clip.intersects(x - 1, y - 1, w + 2, h + 3) || w <= 4 || h <= 6 {
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;
        if self.is_metro() {
            let rad = 6;
            match style {
                0 => {
                    // Primary / Positive CTA: smooth AA rounded button with clean elevation edge
                    self.fill_rounded_rect_r(x, y + 1, w, h, rad, 0x050A14, if is_light { 34 } else { 72 });
                    let fill = if hovered {
                        blend_rgb_fast(accent_rgb, 0xFFFFFF, 22)
                    } else {
                        accent_rgb
                    };
                    self.fill_rounded_rect_r(x, y, w, h, rad, fill, 250);
                    if h >= 10 && w >= 14 {
                        self.fill_rect_alpha(x + rad, y + 1, (w - rad * 2).max(0), 1, 0xFFFFFF, 88);
                    }
                    let rim = blend_rgb_fast(accent_rgb, 0x050A14, 42);
                    self.stroke_rounded_rect_r(x, y, w, h, rad, rim, 215);
                }
                2 => {
                    // Subtle / Ghost modern rounded button
                    let fill = if hovered {
                        if is_light { 0xFFFFFF } else { 0x262E3D }
                    } else if is_light {
                        0xFFFFFF
                    } else {
                        0x1A202C
                    };
                    let a = if hovered { 215 } else if is_light { 130 } else { 125 };
                    self.fill_rounded_rect_r(x, y, w, h, rad, fill, a);
                    let border = if hovered {
                        accent_rgb
                    } else if is_light {
                        0xCBD5E1
                    } else {
                        0x334155
                    };
                    self.stroke_rounded_rect_r(x, y, w, h, rad, border, if hovered { 215 } else { 165 });
                }
                3 => {
                    // Danger modern rounded button
                    if hovered {
                        self.fill_rounded_rect_r(x, y + 1, w, h, rad, 0x050A14, 42);
                        self.fill_rounded_rect_r(x, y, w, h, rad, accent_rgb, 245);
                        self.stroke_rounded_rect_r(x, y, w, h, rad, blend_rgb_fast(accent_rgb, 0x000000, 48), 220);
                    } else {
                        self.fill_rounded_rect_r(x, y, w, h, rad, accent_rgb, if is_light { 24 } else { 44 });
                        self.stroke_rounded_rect_r(x, y, w, h, rad, accent_rgb, 200);
                    }
                }
                _ => {
                    // Elevated Secondary Mica/Fluent rounded button
                    self.fill_rounded_rect_r(x, y + 1, w, h, rad, 0x050A14, if is_light { 24 } else { 64 });
                    let fill = if hovered {
                        if is_light { 0xFFFFFF } else { 0x2B3344 }
                    } else if is_light {
                        0xFFFFFF
                    } else {
                        base_rgb
                    };
                    let a = if self.transparent_theme {
                        if hovered { 238 } else if is_light { 218 } else { 212 }
                    } else {
                        255
                    };
                    self.fill_rounded_rect_r(x, y, w, h, rad, fill, a);
                    if h >= 10 && w >= 14 {
                        self.fill_rect_alpha(x + rad, y + 1, (w - rad * 2).max(0), 1, 0xFFFFFF, if is_light { 195 } else { 42 });
                    }
                    let border = if hovered {
                        accent_rgb
                    } else if is_light {
                        0xB8C2D0
                    } else {
                        0x3E485B
                    };
                    self.stroke_rounded_rect_r(x, y, w, h, rad, border, if hovered { 225 } else { 190 });
                }
            }
            return;
        }
        let rad = 7;

        match style {
            0 => {
                // Solid Primary / Positive / Active CTA: crisp elevation shadow + vibrant sculpted fill
                self.fill_rounded_rect_r(x, y + 2, w, h, rad, 0x040914, if is_light { 42 } else { 88 });
                let fill = if hovered {
                    blend_rgb_fast(accent_rgb, 0xFFFFFF, 26)
                } else {
                    accent_rgb
                };
                self.fill_rounded_rect_r(x, y, w, h, rad, fill, 246);
                if h >= 10 && w >= 12 {
                    let top_h = ((h - 2) * 44) / 100;
                    self.fill_rounded_rect_r(x + 2, y + 1, w - 4, top_h.max(2), 5, 0xFFFFFF, 34);
                    self.fill_rect_alpha(x + rad, y + 1, (w - rad * 2).max(0), 1, 0xFFFFFF, 148);
                }
                let rim = blend_rgb_fast(accent_rgb, 0x09111F, if is_light { 55 } else { 30 });
                self.stroke_rounded_rect_r(x, y, w, h, rad, rim, 230);
            }
            2 => {
                // Subtle / Ghost utility button: calm hairline border, lights up cleanly on hover
                let fill = if hovered {
                    blend_rgb_fast(if is_light { 0xFFFFFF } else { base_rgb }, accent_rgb, 28)
                } else if is_light {
                    0xFFFFFF
                } else {
                    base_rgb
                };
                let alpha = if hovered {
                    if is_light { 195u32 } else { 185u32 }
                } else if is_light {
                    115u32
                } else {
                    110u32
                };
                self.fill_rounded_rect_r(x, y, w, h, rad, fill, alpha);
                let border = if hovered {
                    accent_rgb
                } else if is_light {
                    0xCBD5E1
                } else {
                    0x334155
                };
                self.stroke_rounded_rect_r(x, y, w, h, rad, border, if hovered { 215 } else { 155 });
            }
            3 => {
                // Danger button: refined rose-tinted surface + crimson border, solid crimson on hover
                if hovered {
                    self.fill_rounded_rect_r(x, y + 2, w, h, rad, 0x040914, 48);
                    self.fill_rounded_rect_r(x, y, w, h, rad, accent_rgb, 240);
                    self.fill_rect_alpha(x + rad, y + 1, (w - rad * 2).max(0), 1, 0xFFFFFF, 130);
                    self.stroke_rounded_rect_r(x, y, w, h, rad, blend_rgb_fast(accent_rgb, 0x09111F, 55), 235);
                } else {
                    self.fill_rounded_rect_r(x, y + 1, w, h, rad, 0x040914, if is_light { 22 } else { 52 });
                    self.fill_rounded_rect_r(x, y, w, h, rad, accent_rgb, if is_light { 24 } else { 42 });
                    self.stroke_rounded_rect_r(x, y, w, h, rad, accent_rgb, 190);
                }
            }
            _ => {
                // Elevated Secondary Action Button: crisp lifted card surface + 1px bottom lip + border
                self.fill_rounded_rect_r(x, y + 1, w, h, rad, 0x040914, if is_light { 34 } else { 84 });
                let fill = if hovered {
                    blend_rgb_fast(if is_light { 0xFFFFFF } else { base_rgb }, accent_rgb, if is_light { 24 } else { 42 })
                } else if is_light {
                    0xFFFFFF
                } else {
                    blend_rgb_fast(base_rgb, 0xFFFFFF, 10)
                };
                let alpha = if self.transparent_theme {
                    if hovered { 232u32 } else if is_light { 218u32 } else { 215u32 }
                } else {
                    255
                };
                self.fill_rounded_rect_r(x, y, w, h, rad, fill, alpha);
                if h >= 10 && w >= 12 {
                    self.fill_rect_alpha(
                        x + rad,
                        y + 1,
                        (w - rad * 2).max(0),
                        1,
                        0xFFFFFF,
                        if is_light { 215 } else { 72 },
                    );
                }
                let border = if hovered {
                    accent_rgb
                } else if is_light {
                    0x94A3B8
                } else {
                    0x475569
                };
                self.stroke_rounded_rect_r(x, y, w, h, rad, border, if hovered { 225 } else { 180 });
            }
        }
    }

    /// Render an authentic **Toggle Switch** — adapts automatically: sharp architectural
    /// rectangular Modern Metro switch vs rounded Crystal Glass pill switch.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_toggle_switch(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        accent_rgb: u32,
        enabled: bool,
        hovered: bool,
    ) {
        if !self.clip.intersects(x - 1, y - 1, w + 2, h + 2) || w < 24 || h < 14 {
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;
        if self.is_metro() {
            let rad = h / 2;
            let track_fill = if enabled {
                if hovered { blend_rgb_fast(accent_rgb, 0xFFFFFF, 22) } else { accent_rgb }
            } else if hovered {
                if is_light { 0xB8C4D4 } else { 0x3D4658 }
            } else if is_light {
                0xCBD5E1
            } else {
                0x2B3242
            };
            let track_a = if enabled { 248 } else if self.transparent_theme { 205 } else { 255 };
            self.fill_rounded_rect_r(x, y, w, h, rad, track_fill, track_a);
            let track_border = if enabled {
                blend_rgb_fast(accent_rgb, 0x050A14, 34)
            } else if hovered {
                accent_rgb
            } else if is_light {
                0x94A3B8
            } else {
                0x475569
            };
            self.stroke_rounded_rect_r(x, y, w, h, rad, track_border, 210);
            let thumb_r = (h / 2 - 3).max(5);
            let cx = if enabled { x + w - rad } else { x + rad };
            let cy = y + h / 2;
            self.fill_circle_aa(cx, cy + 1, thumb_r, 0x050A14, 52);
            self.fill_circle_aa(cx, cy, thumb_r, 0xFFFFFF, 255);
            return;
        }
        let rad = h / 2;
        let track_col = if enabled {
            if hovered { blend_rgb_fast(accent_rgb, 0xFFFFFF, 22) } else { accent_rgb }
        } else if hovered {
            if is_light { 0x94A3B8 } else { 0x475569 }
        } else if is_light {
            0xCBD5E1
        } else {
            0x334155
        };
        self.fill_rounded_rect_r(x, y, w, h, rad, track_col, if enabled { 242 } else { 220 });
        self.stroke_rounded_rect_r(
            x,
            y,
            w,
            h,
            rad,
            if enabled { blend_rgb_fast(accent_rgb, 0x09111F, 42) } else if is_light { 0x94A3B8 } else { 0x475569 },
            195,
        );
        // Circular sliding thumb knob
        let thumb_r = (h / 2 - 3).max(5);
        let cx = if enabled { x + w - rad } else { x + rad };
        let cy = y + h / 2;
        self.fill_circle_aa(cx, cy + 1, thumb_r, 0x040914, 58);
        self.fill_circle_aa(cx, cy, thumb_r, 0xFFFFFF, 255);
    }

    /// Render an **Option Choice Selector** — adapts automatically: sharp architectural
    /// Modern Metro selector tiles vs rounded Crystal Glass capsule chips.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_choice_chip(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        accent_rgb: u32,
        selected: bool,
        hovered: bool,
    ) {
        if !self.clip.intersects(x - 1, y - 1, w + 2, h + 2) || w <= 8 || h <= 8 {
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;
        if self.is_metro() {
            let rad = 7;
            if selected {
                self.fill_rounded_rect_r(x, y, w, h, rad, accent_rgb, if is_light { 26 } else { 52 });
                self.stroke_rounded_rect_r(x, y, w, h, rad, accent_rgb, 240);
                // Smooth rounded left accent bar inside selector
                let bar_h = (h - 10).max(8);
                self.fill_rounded_rect_r(x + 3, y + (h - bar_h) / 2, 3, bar_h, 2, accent_rgb, 255);
            } else {
                let fill = if hovered {
                    if is_light { 0xFFFFFF } else { 0x262E3F }
                } else if is_light {
                    0xFFFFFF
                } else {
                    0x191F2C
                };
                let a = if self.transparent_theme {
                    if hovered { 228 } else if is_light { 188 } else { 182 }
                } else {
                    255
                };
                self.fill_rounded_rect_r(x, y, w, h, rad, fill, a);
                let border = if hovered {
                    accent_rgb
                } else if is_light {
                    0xCBD5E1
                } else {
                    0x334155
                };
                self.stroke_rounded_rect_r(x, y, w, h, rad, border, if hovered { 215 } else { 175 });
            }
            return;
        }
        let rad = (h / 2).clamp(8, 15);
        if selected {
            self.fill_rounded_rect_r(x, y, w, h, rad, accent_rgb, if is_light { 34 } else { 58 });
            self.stroke_rounded_rect_r(x, y, w, h, rad, accent_rgb, 235);
            // Small luminous selection indicator dot on the left inside the capsule
            self.fill_circle_aa(x + 11, y + h / 2, 3, accent_rgb, 255);
        } else {
            let fill = if hovered {
                if is_light { 0xFFFFFF } else { 0x263246 }
            } else if is_light {
                0xF8FAFC
            } else {
                0x1B2434
            };
            self.fill_rounded_rect_r(x, y, w, h, rad, fill, if hovered { 215 } else { 155 });
            let border = if hovered {
                accent_rgb
            } else if is_light {
                0xCBD5E1
            } else {
                0x334155
            };
            self.stroke_rounded_rect_r(x, y, w, h, rad, border, if hovered { 205 } else { 155 });
        }
    }

    /// Render a **Text Input Box** — adapts automatically: sharp flat Modern Metro input
    /// with bold 2px focus accent underline vs rounded recessed Crystal Glass input.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_input_box(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        accent_rgb: u32,
        focused: bool,
        hovered: bool,
    ) {
        if !self.clip.intersects(x - 2, y - 2, w + 4, h + 4) || w <= 8 || h <= 10 {
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;
        if self.is_metro() {
            let rad = 6;
            let fill = if is_light { 0xFFFFFF } else { 0x101521 };
            let a = if self.transparent_theme { if is_light { 236 } else { 228 } } else { 255 };
            self.fill_rounded_rect_r(x, y, w, h, rad, fill, a);
            if focused {
                self.stroke_rounded_rect_r(x, y, w, h, rad, accent_rgb, 245);
                self.fill_rounded_rect_r(x + 4, y + h - 2, (w - 8).max(4), 2, 1, accent_rgb, 255);
            } else {
                let rim = if hovered {
                    0x64748B
                } else if is_light {
                    0xB8C2D0
                } else {
                    0x384152
                };
                self.stroke_rounded_rect_r(x, y, w, h, rad, rim, 210);
            }
            return;
        }
        let rad = 6;
        let fill = if is_light { 0xFFFFFF } else { 0x0C1320 };
        self.fill_rounded_rect_r(x, y, w, h, rad, fill, if is_light { 238 } else { 230 });
        // Subtle recessed inner top shadow (opposite of raised buttons!)
        self.fill_rect_alpha(x + rad, y + 1, (w - rad * 2).max(0), 1, 0x040914, if is_light { 22 } else { 75 });
        if focused {
            self.stroke_rounded_rect_r(x - 1, y - 1, w + 2, h + 2, rad + 1, accent_rgb, 115);
            self.stroke_rounded_rect_r(x, y, w, h, rad, accent_rgb, 248);
        } else {
            let rim = if hovered {
                if is_light { 0x64748B } else { 0x64748B }
            } else if is_light {
                0xCBD5E1
            } else {
                0x334155
            };
            self.stroke_rounded_rect_r(x, y, w, h, rad, rim, 200);
        }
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
        let rad = 6;
        if self.transparent_theme {
            let bg = if pal.is_light { 0xE2E8F0 } else { 0x0B1220 };
            self.fill_rounded_rect_r(x, y, w, h, rad, bg, if pal.is_light { 155 } else { 182 });
        } else {
            let bg = if pal.is_light { 0xF3F4F6 } else { 0x0E1015 };
            self.fill_rounded_rect_r(x, y, w, h, rad, bg, 255);
        }
        for q in 1..4 {
            let gy = y + (h * q) / 4;
            self.fill_rect_alpha(x + 2, gy, w - 4, 1, pal.divider, 90);
        }
        for q in 1..5 {
            let gx = x + (w * q) / 5;
            self.fill_rect_alpha(gx, y + 2, 1, h - 4, pal.divider, 65);
        }
        if samples.len() >= 2 {
            let n = samples.len();
            let mut prev_x = x + 3;
            let mut prev_y = y + h - 3 - (((samples[0].min(100) as i32) * (h - 8)) / 100);
            for i in 1..n {
                let sx = x + 3 + ((i as i32) * (w - 6)) / ((n - 1) as i32);
                let sy = y + h - 3 - (((samples[i].min(100) as i32) * (h - 8)) / 100);
                let span_w = (sx - prev_x).max(1);
                let mid_y = (prev_y + sy) / 2;
                let fill_h = (y + h - 2 - mid_y).max(0);
                if fill_h > 0 {
                    self.fill_rect_alpha(prev_x, mid_y, span_w, fill_h, line_rgb, if pal.is_light { 54 } else { 62 });
                }
                self.draw_line_aa(prev_x, prev_y, sx, sy, line_rgb);
                prev_x = sx;
                prev_y = sy;
            }
        }
        if rad == 0 {
            self.stroke_rect_alpha(x, y, w, h, pal.card_border, 255);
        } else {
            self.stroke_rounded_rect_r(x, y, w, h, rad, if pal.is_light { 0x94A3B8 } else { pal.card_border }, 175);
        }
    }

    /// Render a general UI button (adapts automatically to Modern Metro flat block vs Crystal Glass bevel).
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
        if self.is_metro() {
            self.draw_action_button(x, y, w, h, base_rgb, accent_rgb, if active { 0 } else { 1 }, hovered);
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;
        let rad = 6;

        if self.is_transparent() {
            if active {
                let fill = if hovered {
                    blend_rgb_fast(accent_rgb, 0xFFFFFF, 24)
                } else {
                    accent_rgb
                };
                self.fill_rounded_rect_r(x, y, w, h, rad, fill, 228);
                if h >= 10 && w >= 12 {
                    let half_h = ((h - 2) * 42) / 100;
                    self.fill_rounded_rect_r(x + 2, y + 1, w - 4, half_h.max(2), 4, 0xFFFFFF, 46);
                    self.fill_rect_alpha(x + rad, y + 1, (w - rad * 2).max(0), 1, 0xFFFFFF, 155);
                    self.draw_glass_pill_glow(x + 1, y + 1, w - 2, h - 2, accent_rgb, 72);
                }
            } else {
                let fill = if hovered {
                    blend_rgb_fast(if is_light { 0xFFFFFF } else { base_rgb }, accent_rgb, if is_light { 34 } else { 46 })
                } else if is_light {
                    0xFFFFFF
                } else {
                    base_rgb
                };
                let alpha = if hovered {
                    if is_light { 188u32 } else { 182u32 }
                } else if is_light {
                    152u32
                } else {
                    162u32
                };
                self.fill_rounded_rect_r(x, y, w, h, rad, fill, alpha);
                if h >= 10 && w >= 12 {
                    let half_h = ((h - 2) * 42) / 100;
                    self.fill_rounded_rect_r(
                        x + 2,
                        y + 1,
                        w - 4,
                        half_h.max(2),
                        4,
                        0xFFFFFF,
                        if hovered { if is_light { 58 } else { 28 } } else if is_light { 36 } else { 16 },
                    );
                    self.fill_rect_alpha(
                        x + rad,
                        y + 1,
                        (w - rad * 2).max(0),
                        1,
                        0xFFFFFF,
                        if is_light { 165 } else { 68 },
                    );
                    if hovered {
                        self.draw_glass_pill_glow(x + 1, y + 1, w - 2, h - 2, accent_rgb, 62);
                    }
                }
            }
        } else {
            let fill = if active {
                accent_rgb
            } else if hovered {
                blend_rgb_fast(base_rgb, accent_rgb, 36)
            } else {
                base_rgb
            };
            self.fill_rounded_rect_r(x, y, w, h, rad, fill, 255);
        }

        let border = if active {
            blend_rgb_fast(accent_rgb, 0x0F172A, if is_light { 35 } else { 0 })
        } else if hovered {
            blend_rgb_fast(if is_light { 0x64748B } else { 0x64748B }, accent_rgb, 145)
        } else if is_light {
            0x94A3B8
        } else {
            0x475569
        };
        self.stroke_rounded_rect_r(x, y, w, h, rad, border, if active || hovered { 215 } else { 155 });
    }

    /// Render a pure transparent rounded crystal button for clear-glass shell surfaces
    /// (Start Menu, Audio Flyout, Taskbar tray) with zero milky white tint wash.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_clear_glass_button(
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
        if self.is_metro() {
            self.draw_action_button(x, y, w, h, base_rgb, accent_rgb, if active { 0 } else { 1 }, hovered);
            return;
        }
        let is_light = self.theme_mode == ThemeMode::Light;
        let rad = 6;

        if self.is_transparent() {
            if active {
                let fill = if hovered {
                    blend_rgb_fast(accent_rgb, 0xFFFFFF, 24)
                } else {
                    accent_rgb
                };
                self.fill_rounded_rect_r(x, y, w, h, rad, fill, 212);
                if h >= 10 && w >= 12 {
                    let half_h = ((h - 2) * 42) / 100;
                    self.fill_rounded_rect_r(x + 2, y + 1, w - 4, half_h.max(2), 4, 0xFFFFFF, 44);
                    self.fill_rect_alpha(x + rad, y + 1, (w - rad * 2).max(0), 1, 0xFFFFFF, 145);
                    self.draw_glass_pill_glow(x + 1, y + 1, w - 2, h - 2, accent_rgb, 72);
                }
            } else {
                let depth_a = if hovered {
                    if is_light { 16u32 } else { 44u32 }
                } else if is_light {
                    8u32
                } else {
                    30u32
                };
                self.fill_rounded_rect_r(x, y, w, h, rad, 0x050A14, depth_a);
                if h >= 10 && w >= 12 {
                    let half_h = ((h - 2) * 42) / 100;
                    let gloss_a = if hovered {
                        if is_light { 40u32 } else { 26u32 }
                    } else if is_light {
                        24u32
                    } else {
                        14u32
                    };
                    self.fill_rounded_rect_r(x + 2, y + 1, w - 4, half_h.max(2), 4, 0xFFFFFF, gloss_a);
                    self.fill_rect_alpha(
                        x + rad,
                        y + 1,
                        (w - rad * 2).max(0),
                        1,
                        0xFFFFFF,
                        if hovered { 155 } else if is_light { 120 } else { 64 },
                    );
                    if hovered {
                        self.draw_glass_pill_glow(x + 1, y + 1, w - 2, h - 2, accent_rgb, 68);
                    }
                }
            }
        } else {
            let fill = if active {
                accent_rgb
            } else if hovered {
                blend_rgb_fast(base_rgb, accent_rgb, 36)
            } else {
                base_rgb
            };
            self.fill_rounded_rect_r(x, y, w, h, rad, fill, 255);
        }

        let border = if active {
            blend_rgb_fast(accent_rgb, 0x0F172A, if is_light { 35 } else { 0 })
        } else if hovered {
            blend_rgb_fast(if is_light { 0x334155 } else { 0x64748B }, accent_rgb, 145)
        } else if is_light {
            0x334155
        } else {
            0x475569
        };
        self.stroke_rounded_rect_r(x, y, w, h, rad, border, if active || hovered { 215 } else { 145 });
    }

    /// Render the bottom desktop taskbar — adapts automatically between frosted Acrylic
    /// Modern Metro bar and translucent specular Crystal Glass taskbar.
    pub fn draw_glass_taskbar(&mut self, y: i32, h: i32) {
        let pal = self.palette();
        if self.is_metro() {
            self.draw_acrylic_panel(0, y, self.width, h, 0, pal.taskbar_tint, pal.divider, 255);
            self.fill_rect_alpha(
                0,
                y + 1,
                self.width,
                1,
                0xFFFFFF,
                if pal.is_light { 130 } else { 36 },
            );
            return;
        }
        let outer = if pal.is_light { 0x1E293B } else { 0x060A14 };
        self.draw_glass_panel_rounded(0, y, self.width, h, 0, pal.taskbar_tint, 0, false, outer, 255);
        if self.is_transparent() {
            // Double specular top bezel (crisp outer edge + bright white 1px crystal bevel)
            self.fill_rect_alpha(0, y, self.width, 1, outer, 175);
            self.fill_rect_alpha(0, y + 1, self.width, 1, 0xFFFFFF, if pal.is_light { 165 } else { 96 });
            // Minor whisper-thin upper shine line (never milky)
            self.fill_rect_alpha(0, y + 2, self.width, 10, 0xFFFFFF, if pal.is_light { 20 } else { 12 });
            // Subtle bottom depth anchor
            self.fill_rect_alpha(0, y + h - 2, self.width, 2, 0x050A14, if pal.is_light { 28 } else { 52 });
        }
    }

    /// Render a smooth AA rounded progress bar — adapts automatically to Modern Metro Mica
    /// and translucent Crystal Glass themes.
    pub fn draw_progress_bar(&mut self, x: i32, y: i32, w: i32, h: i32, pct: u32, fill_rgb: u32) {
        let pal = self.palette();
        let rad = (h / 2).clamp(2, 6);
        if self.is_metro() {
            let track = if pal.is_light { 0xD8E0EC } else { 0x252C3D };
            self.fill_rounded_rect_r(x, y, w, h, rad, track, if self.transparent_theme { 205 } else { 255 });
            let fw = ((w as u64) * (pct.min(100) as u64) / 100) as i32;
            if fw > 0 {
                self.fill_rounded_rect_r(x, y, fw.max(rad * 2).min(w), h, rad, fill_rgb, 248);
            }
            return;
        }
        if self.is_transparent() {
            self.fill_rounded_rect_r(x, y, w, h, rad, 0x050A14, if pal.is_light { 46 } else { 105 });
            self.fill_rect_alpha(x + rad, y + 1, (w - rad * 2).max(0), 1, 0xFFFFFF, 48);
            self.stroke_rounded_rect_r(x, y, w, h, rad, if pal.is_light { 0x64748B } else { pal.card_border }, 155);
        } else {
            let track = if pal.is_light { 0xD2DCE8 } else { 0x1E2636 };
            self.fill_rounded_rect_r(x, y, w, h, rad, track, 255);
            self.stroke_rounded_rect_r(x, y, w, h, rad, pal.card_border, 175);
        }
        let fw = ((w as u64) * (pct.min(100) as u64) / 100) as i32;
        if fw > 0 {
            self.fill_rounded_rect_r(x, y, fw, h, rad, fill_rgb, 238);
            if h >= 6 && fw >= 6 {
                self.fill_rect_alpha(x + rad, y + 1, (fw - rad * 2).max(1), (h / 2 - 1).max(1), 0xFFFFFF, 62);
            }
        }
    }

    /// Render a smooth, tactile, anti-aliased horizontal slider (`pct` in `0..=100`) with
    /// elevated circular thumb, soft shadow, and vibrant accent fill — works seamlessly in both
    /// Modern Metro Mica and Crystal Glass themes.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_slider(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        pct: u32,
        accent_rgb: u32,
        hovered: bool,
    ) {
        if w < 24 || h < 12 || !self.clip.intersects(x - 10, y - 4, w + 20, h + 8) {
            return;
        }
        let pal = self.palette();
        let pct_c = pct.min(100);
        let track_h = 6i32;
        let track_r = 3i32;
        let track_y = y + (h - track_h) / 2;
        let pad_x = 8i32;
        let usable_w = (w - pad_x * 2).max(8);
        let tx0 = x + pad_x;

        // Track background
        let track_bg = if pal.is_light { 0xCBD5E1 } else { 0x2B3447 };
        self.fill_rounded_rect_r(
            tx0,
            track_y,
            usable_w,
            track_h,
            track_r,
            track_bg,
            if self.transparent_theme { 205 } else { 255 },
        );
        self.stroke_rounded_rect_r(
            tx0,
            track_y,
            usable_w,
            track_h,
            track_r,
            if pal.is_light { 0x94A3B8 } else { 0x475569 },
            140,
        );

        // Filled active track
        let thumb_cx = tx0 + ((usable_w as u64 * pct_c as u64) / 100) as i32;
        let fill_w = (thumb_cx - tx0).max(0);
        if fill_w > 0 {
            let fill_col = if hovered {
                blend_rgb_fast(accent_rgb, 0xFFFFFF, 20)
            } else {
                accent_rgb
            };
            self.fill_rounded_rect_r(
                tx0,
                track_y,
                fill_w.max(track_r * 2).min(usable_w),
                track_h,
                track_r,
                fill_col,
                250,
            );
        }

        // Elevated AA circular thumb
        let cy = y + h / 2;
        let thumb_r = if hovered { 9 } else { 8 };
        if hovered {
            self.fill_circle_aa(thumb_cx, cy, thumb_r + 4, accent_rgb, 46);
        }
        self.fill_circle_aa(thumb_cx, cy + 1, thumb_r, 0x050A14, 68);
        self.fill_circle_aa(
            thumb_cx,
            cy,
            thumb_r,
            if pal.is_light { 0xFFFFFF } else { 0xF1F5F9 },
            255,
        );
        let inner_r = if hovered { 5 } else { 4 };
        self.fill_circle_aa(thumb_cx, cy, inner_r, accent_rgb, 255);
    }

    /// Render a sleek, proportional anti-aliased vertical scrollbar whenever `total > visible`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_scrollbar(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        offset: usize,
        visible: usize,
        total: usize,
        accent_rgb: u32,
        hovered: bool,
    ) {
        if w < 6 || h < 24 || total <= visible || visible == 0 || !self.clip.intersects(x, y, w, h) {
            return;
        }
        let pal = self.palette();
        let rad = (w / 2).clamp(2, 6);
        // Subtle pill track
        let track_col = if pal.is_light { 0xCBD5E1 } else { 0x1E2636 };
        self.fill_rounded_rect_r(
            x,
            y,
            w,
            h,
            rad,
            track_col,
            if hovered { 125 } else { 78 },
        );

        let pad = 2i32;
        let inner_h = (h - pad * 2).max(16);
        let thumb_h = (((inner_h as u64) * (visible as u64)) / (total as u64)) as i32;
        let thumb_h = thumb_h.clamp(22, inner_h);
        let max_off = total.saturating_sub(visible).max(1);
        let clamped_off = offset.min(max_off);
        let travel = (inner_h - thumb_h).max(0);
        let thumb_y = y + pad + (((travel as u64) * (clamped_off as u64)) / (max_off as u64)) as i32;

        let thumb_col = if hovered {
            accent_rgb
        } else if pal.is_light {
            0x64748B
        } else {
            0x94A3B8
        };
        let thumb_a = if hovered { 235 } else { 178 };
        let tw = (w - 2).max(4);
        let tr = (tw / 2).clamp(2, 5);
        self.fill_rounded_rect_r(x + 1, thumb_y, tw, thumb_h, tr, thumb_col, thumb_a);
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
        if y + ch <= self.clip.y0 || y >= self.clip.y1 || x >= self.clip.x1 || text.is_empty() {
            return;
        }
        let cw = atlas.cell_w;

        // Adaptive luminance contrast for pure clear transparent glass surfaces:
        // preserves exact requested color when contrast is already strong, and cleanly
        // lifts/anchors text + micro-shadow whenever transparent glass passes over dark scenery.
        let mut eff_rgb = rgb;
        let mut drop_shadow = false;
        if self.transparent_theme {
            let mut tw = 0i32;
            for b in text.bytes() {
                let adv = atlas.advance(b);
                if x + tw + adv > max_x {
                    break;
                }
                tw += adv;
            }
            if tw > 0 {
                let bg_luma = self.sample_scene_luma(x, y, tw, ch);
                let fg_luma = Self::rgb_luma(rgb);
                let r = (rgb >> 16) & 0xFF;
                let g = (rgb >> 8) & 0xFF;
                let b = rgb & 0xFF;
                let sat = r.max(g).max(b) - r.min(g).min(b);
                if fg_luma.abs_diff(bg_luma) < 126 {
                    if bg_luma < 146 {
                        eff_rgb = if sat < 34 {
                            if fg_luma > 88 { 0xE2E8F0 } else { 0xF8FAFC }
                        } else {
                            blend_rgb_fast(rgb, 0xFFFFFF, 140)
                        };
                        drop_shadow = true;
                    } else {
                        eff_rgb = if sat < 34 {
                            if fg_luma > 88 { 0x1E293B } else { 0x09111F }
                        } else {
                            blend_rgb_fast(rgb, 0x09111F, 125)
                        };
                    }
                } else if fg_luma >= 195 && (42..=178).contains(&bg_luma) {
                    drop_shadow = true;
                }
            }
        }

        let mut cx = x;
        for b in text.bytes() {
            let adv = atlas.advance(b);
            if cx + adv > max_x {
                break;
            }
            if cx + (cw as i32) > self.clip.x0 && cx < self.clip.x1 {
                if let Some(alpha_map) = atlas.glyph_alpha(b) {
                    if drop_shadow {
                        for gy in 0..atlas.cell_h {
                            let sy = y + gy as i32 + 1;
                            if sy < self.clip.y0 || sy >= self.clip.y1 {
                                continue;
                            }
                            let row_off = gy * cw;
                            for gx in 0..cw {
                                let sx = cx + gx as i32 + 1;
                                if sx < self.clip.x0 || sx >= self.clip.x1 {
                                    continue;
                                }
                                let a = (alpha_map[row_off + gx] as u32 * 145) >> 8;
                                if a > 0 {
                                    let bg = self.scene.get_pixel_unchecked(sx, sy);
                                    self.scene.put_pixel_unchecked(sx, sy, blend_rgb_fast(bg, 0x040812, a));
                                }
                            }
                        }
                    }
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
                                self.scene.put_pixel_unchecked(px, py, blend_rgb_fast(bg, eff_rgb, a));
                            }
                        }
                    }
                }
            }
            cx += adv;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_font_text_styled(
        &mut self,
        atlas: &FontAtlas<'_>,
        x: i32,
        y: i32,
        max_x: i32,
        text: &str,
        rgb: u32,
        compact: bool,
        scale_pct: u16,
    ) {
        let scale_num = (scale_pct.clamp(100, 240)) as i32;
        let scale_den = 100i32;
        if scale_num == 100 && !compact {
            self.draw_font_text(atlas, x, y, max_x, text, rgb);
            return;
        }
        let out_ch = (atlas.cell_h as i32 * scale_num + scale_den / 2) / scale_den;
        let out_cw = (atlas.cell_w as i32 * scale_num + scale_den / 2) / scale_den;
        if y + out_ch <= self.clip.y0 || y >= self.clip.y1 || x >= self.clip.x1 || text.is_empty() {
            return;
        }

        // Preserve transparent Mica/Glass adaptive contrast + subtle shadow on dark translucent surfaces
        let mut eff_rgb = rgb;
        let mut drop_shadow = false;
        if self.transparent_theme {
            let tw = (atlas.measure_str(text) * scale_num / scale_den).min(max_x - x).max(1);
            let bg_luma = self.sample_scene_luma(x, y, tw, out_ch);
            let fg_luma = Self::rgb_luma(rgb);
            let r = (rgb >> 16) & 0xFF;
            let g = (rgb >> 8) & 0xFF;
            let b = rgb & 0xFF;
            let sat = r.max(g).max(b) - r.min(g).min(b);
            if fg_luma.abs_diff(bg_luma) < 120 {
                if bg_luma < 146 {
                    eff_rgb = if sat < 34 { 0xF8FAFC } else { blend_rgb_fast(rgb, 0xFFFFFF, 140) };
                    drop_shadow = true;
                } else {
                    eff_rgb = if sat < 34 { 0x09111F } else { blend_rgb_fast(rgb, 0x09111F, 125) };
                }
            } else if fg_luma >= 195 && (42..=178).contains(&bg_luma) {
                drop_shadow = true;
            }
        }

        let cw = atlas.cell_w;
        let ch = atlas.cell_h;
        let y_shift = if scale_num > 100 { -((out_ch - ch as i32) / 2) } else { 0 };
        let mut cx = x;
        for b in text.bytes() {
            let raw_adv = atlas.advance(b);
            let adv = if compact && scale_num == 100 {
                (raw_adv - if raw_adv > 6 { 1 } else { 0 }).max(3)
            } else {
                let a = (raw_adv * scale_num + scale_den / 2) / scale_den;
                if compact { (a - if a > 6 { 1 } else { 0 }).max(3) } else { a }
            };
            if cx + adv > max_x {
                break;
            }
            if cx + out_cw > self.clip.x0 && cx < self.clip.x1 {
                if let Some(alpha_map) = atlas.glyph_alpha(b) {
                    if scale_num == 100 {
                        // SharpCompact at 100%: gamma-sharpened anti-aliased rendering
                        for gy in 0..ch {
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
                                let raw_a = alpha_map[row_off + gx] as u32;
                                if raw_a > 0 {
                                    let a = (raw_a + (raw_a >> 3)).min(255);
                                    let bg = self.scene.get_pixel_unchecked(px, py);
                                    self.scene.put_pixel_unchecked(px, py, blend_rgb_fast(bg, eff_rgb, a));
                                }
                            }
                        }
                    } else {
                        // Smooth 4-tap bilinear upscaled anti-aliased glyph (115%..150% UI scaling)
                        for dy in 0..out_ch {
                            let py = y + dy + y_shift;
                            if py < self.clip.y0 || py >= self.clip.y1 {
                                continue;
                            }
                            let sy_fp = (dy * 256 * scale_den) / scale_num;
                            let sy0 = ((sy_fp >> 8) as usize).min(ch - 1);
                            let sy1 = (sy0 + 1).min(ch - 1);
                            let fy = (sy_fp & 0xFF) as u32;
                            for dx in 0..out_cw {
                                let px = cx + dx;
                                if px < self.clip.x0 || px >= self.clip.x1 {
                                    continue;
                                }
                                let sx_fp = (dx * 256 * scale_den) / scale_num;
                                let sx0 = ((sx_fp >> 8) as usize).min(cw - 1);
                                let sx1 = (sx0 + 1).min(cw - 1);
                                let fx = (sx_fp & 0xFF) as u32;

                                let a00 = alpha_map[sy0 * cw + sx0] as u32;
                                let a10 = alpha_map[sy0 * cw + sx1] as u32;
                                let a01 = alpha_map[sy1 * cw + sx0] as u32;
                                let a11 = alpha_map[sy1 * cw + sx1] as u32;
                                let top = a00 + (((a10 as i32 - a00 as i32) * fx as i32) >> 8) as u32;
                                let bot = a01 + (((a11 as i32 - a01 as i32) * fx as i32) >> 8) as u32;
                                let raw_a = (top + (((bot as i32 - top as i32) * fy as i32) >> 8) as u32).min(255);
                                // Subtle AA contrast lift eliminates bilinear haze while staying silky smooth
                                let a = if raw_a > 12 { (raw_a + (raw_a >> 4)).min(255) } else { 0 };
                                if a > 0 {
                                    if drop_shadow && px + 1 < self.clip.x1 && py + 1 < self.clip.y1 {
                                        let sbg = self.scene.get_pixel_unchecked(px + 1, py + 1);
                                        let sa = (a * 120) >> 8;
                                        self.scene.put_pixel_unchecked(px + 1, py + 1, blend_rgb_fast(sbg, 0x040812, sa));
                                    }
                                    let bg = self.scene.get_pixel_unchecked(px, py);
                                    self.scene.put_pixel_unchecked(px, py, blend_rgb_fast(bg, eff_rgb, a));
                                }
                            }
                        }
                    }
                }
            }
            cx += adv;
        }
    }

    #[inline]
    pub fn effective_ui_scale_pct(&self) -> u16 {
        let base = self.style.ui_scale_pct.clamp(100, 140);
        match self.font_style {
            FontStyle::LargeReadable => (base + 15).min(150),
            _ => base,
        }
    }

    /// Measure UI text width in pixels honoring both active `FontStyle` and `ui_scale_pct`.
    pub fn measure_ui(&self, text: &str) -> i32 {
        let scale = self.effective_ui_scale_pct() as i32;
        let base = match self.font_style {
            FontStyle::MonoCode => font_mono_14().measure_str(text),
            FontStyle::SharpCompact => {
                let f = font_ui_15();
                let mut w = 0i32;
                for b in text.bytes() {
                    let a = f.advance(b);
                    w += (a - if a > 6 { 1 } else { 0 }).max(3);
                }
                w
            }
            _ => font_ui_15().measure_str(text),
        };
        (base * scale + 50) / 100
    }

    /// Effective UI text line height in pixels honoring `ui_scale_pct`.
    pub fn ui_line_h(&self) -> i32 {
        (16 * self.effective_ui_scale_pct() as i32 + 50) / 100
    }

    pub fn draw_ui(&mut self, x: i32, y: i32, text: &str, rgb: u32) {
        self.draw_ui_clipped(x, y, self.width, text, rgb);
    }

    /// Draw native 100%-scale crisp UI text (for fixed-geometry taskbar tray & icon labels
    /// that must remain strictly aligned even at 125%-140% global UI scaling).
    pub fn draw_ui_fixed(&mut self, x: i32, y: i32, max_x: i32, text: &str, rgb: u32) {
        let f = font_ui_15();
        self.draw_font_text(&f, x, y, max_x.min(self.width), text, rgb);
    }

    pub fn draw_ui_clipped(&mut self, x: i32, y: i32, max_x: i32, text: &str, rgb: u32) {
        let lim = max_x.min(self.width);
        let scale = self.effective_ui_scale_pct();
        match self.font_style {
            FontStyle::UiSans => {
                let f = font_ui_15();
                self.draw_font_text_styled(&f, x, y, lim, text, rgb, false, scale);
            }
            FontStyle::MonoCode => {
                let f = font_mono_14();
                self.draw_font_text_styled(&f, x, y + 1, lim, text, rgb, false, scale);
            }
            FontStyle::SharpCompact => {
                let f = font_ui_15();
                self.draw_font_text_styled(&f, x, y, lim, text, rgb, true, scale);
            }
            FontStyle::LargeReadable => {
                let f = font_ui_15();
                self.draw_font_text_styled(&f, x, y, lim, text, rgb, false, scale);
            }
        }
    }

    pub fn draw_heading(&mut self, x: i32, y: i32, text: &str, rgb: u32) {
        let f = font_ui_28();
        self.draw_font_text(&f, x, y, self.width, text, rgb);
    }

    /// Measure scaled anti-aliased heading width (`scale_pct` in `100..=240`).
    pub fn measure_heading_scaled(&self, text: &str, scale_pct: u16) -> i32 {
        let s = scale_pct.clamp(100, 240) as i32;
        (font_ui_28().measure_str(text) * s + 50) / 100
    }

    /// Draw smooth 4-tap bilinear anti-aliased scaled heading typography (e.g. Lock Screen hero clock)
    /// honoring exact foreground `rgb` without transparent-theme auto-inversion.
    pub fn draw_heading_scaled(&mut self, x: i32, y: i32, text: &str, rgb: u32, scale_pct: u16) {
        let f = font_ui_28();
        let saved = self.transparent_theme;
        self.transparent_theme = false;
        self.draw_font_text_styled(&f, x, y, self.width, text, rgb, false, scale_pct.clamp(100, 240));
        self.transparent_theme = saved;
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
        let mut eff_rgb = rgb;
        if self.transparent_theme {
            let bg_luma = self.sample_scene_luma(x, y, sz, sz);
            let fg_luma = Self::rgb_luma(rgb);
            if fg_luma.abs_diff(bg_luma) < 88 {
                let r = (rgb >> 16) & 0xFF;
                let g = (rgb >> 8) & 0xFF;
                let b = rgb & 0xFF;
                let sat = r.max(g).max(b) - r.min(g).min(b);
                if bg_luma < 132 {
                    eff_rgb = if sat < 34 {
                        0xF1F5F9
                    } else {
                        blend_rgb_fast(rgb, 0xFFFFFF, 118)
                    };
                } else {
                    eff_rgb = if sat < 34 {
                        0x0F172A
                    } else {
                        blend_rgb_fast(rgb, 0x0B1220, 118)
                    };
                }
            }
        }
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
                    self.scene.put_pixel_unchecked(px, py, blend_rgb_fast(bg, eff_rgb, a));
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
    // Crisp Anti-Aliased Multi-Theme Vector Cursor Overlay (4x4 Supersampled)
    // =========================================================================

    #[inline]
    fn point_in_poly(px: i32, py: i32, poly: &[(i32, i32)]) -> bool {
        let mut inside = false;
        let n = poly.len();
        let mut j = n - 1;
        for i in 0..n {
            let (xi, yi) = poly[i];
            let (xj, yj) = poly[j];
            if (yi > py) != (yj > py) {
                let lhs = (px - xi) as i64 * (yj - yi) as i64;
                let rhs = (xj - xi) as i64 * (py - yi) as i64;
                if (yj > yi && lhs < rhs) || (yj < yi && lhs > rhs) {
                    inside = !inside;
                }
            }
            j = i;
        }
        inside
    }

    fn draw_cursor_on(
        surf: &mut FluxSurface,
        x: i32,
        y: i32,
        shape: CursorShape,
        theme: CursorTheme,
    ) {
        let (fill_rgb, rim_rgb, fill_alpha, scale_num) = match theme {
            CursorTheme::CrystalLight => (0xF8FAFCu32, 0x0B1220u32, 255u32, 100i32),
            CursorTheme::ObsidianDark => (0x0F172Au32, 0xF8FAFCu32, 255u32, 100i32),
            CursorTheme::SapphireGlass => (0x38BDF8u32, 0xF8FAFCu32, 212u32, 105i32),
            CursorTheme::HighContrastLarge => (0xFEF08Au32, 0x000000u32, 255u32, 132i32),
        };

        if shape == CursorShape::Arrow {
            // 4x4 supersampled vector arrow polygon (coordinates in 1000-scaled pixel units)
            const OUTER: [(i32, i32); 9] = [
                (0, 0),
                (0, 15200),
                (3800, 11800),
                (6400, 17400),
                (8900, 16300),
                (6300, 10800),
                (11200, 10800),
                (0, 0),
                (0, 0),
            ];
            const INNER: [(i32, i32); 7] = [
                (1100, 2400),
                (1100, 12800),
                (3850, 10300),
                (6700, 16100),
                (7650, 15650),
                (4850, 9750),
                (8750, 9750),
            ];
            let max_w = (14 * scale_num / 100).min(CURSOR_W);
            let max_h = (20 * scale_num / 100).min(CURSOR_H);
            for dy in 0..max_h {
                let py = y + dy;
                if py < 0 || py >= surf.height {
                    continue;
                }
                for dx in 0..max_w {
                    let px = x + dx;
                    if px < 0 || px >= surf.width {
                        continue;
                    }
                    let mut out_hits = 0u32;
                    let mut in_hits = 0u32;
                    let mut sh_hits = 0u32;
                    for sy in [125i32, 375, 625, 875] {
                        let uy = ((dy * 1000 + sy) * 100) / scale_num;
                        for sx in [125i32, 375, 625, 875] {
                            let ux = ((dx * 1000 + sx) * 100) / scale_num;
                            if Self::point_in_poly(ux, uy, &OUTER[..7]) {
                                out_hits += 1;
                                if Self::point_in_poly(ux, uy, &INNER) {
                                    in_hits += 1;
                                }
                            } else if ux >= 1200
                                && uy >= 1600
                                && Self::point_in_poly(ux - 1100, uy - 1500, &OUTER[..7])
                            {
                                sh_hits += 1;
                            }
                        }
                    }
                    if out_hits > 0 {
                        let bg = surf.get_pixel_unchecked(px, py);
                        let rim_only = out_hits.saturating_sub(in_hits);
                        let mut col = bg;
                        if rim_only > 0 {
                            let ra = (rim_only * 255) / 16;
                            col = blend_rgb_fast(col, rim_rgb, ra);
                        }
                        if in_hits > 0 {
                            let fa = (((in_hits * 255) / 16) * fill_alpha) >> 8;
                            // Subtle vertical glossy sheen on cursor body
                            let sheen = if dy < 7 {
                                blend_rgb_fast(fill_rgb, 0xFFFFFF, 42)
                            } else {
                                fill_rgb
                            };
                            col = blend_rgb_fast(col, sheen, fa);
                        }
                        surf.put_pixel_unchecked(px, py, col);
                    } else if sh_hits > 0 {
                        let bg = surf.get_pixel_unchecked(px, py);
                        let sa = (sh_hits * 88) / 16;
                        surf.put_pixel_unchecked(px, py, blend_rgb_fast(bg, 0x000000, sa));
                    }
                }
            }
            return;
        }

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
            CursorShape::ResizeEW => (&RESIZE_EW, -7, -6),
            CursorShape::ResizeNS => (&RESIZE_NS, -7, -7),
            CursorShape::ResizeNWSE => (&RESIZE_NWSE, -7, -7),
            CursorShape::ResizeNESW => (&RESIZE_NESW, -7, -7),
            CursorShape::Arrow => (&RESIZE_EW, -7, -6),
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
                        surf.put_pixel_unchecked(px, py, rim_rgb);
                    }
                    b'.' => surf.put_pixel_unchecked(px, py, fill_rgb),
                    _ => {}
                }
            }
        }
    }
}
