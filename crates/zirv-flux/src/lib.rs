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
pub mod splash;
pub mod surface;
pub mod theme;

pub use assets::{
    font_mono_14, font_ui_15, font_ui_28, icons_12, icons_18, icons_28, FontAtlas, IconAtlas,
    IconId,
};
pub use dirty::DirtyRect;
pub use surface::{add_rgb_clamped, blend_rgb_fast, fill_span_u32_fast, lerp_rgb, FluxSurface};
pub use theme::{AccentPreset, ThemeMode, ThemePalette, ACCENT_PRESETS};

use zirv_shell::sys;
use zirvos_abi::GpuInfo;

pub const CURSOR_W: i32 = 16;
pub const CURSOR_H: i32 = 18;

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
    cursor_drawn: bool,
    hardware_supported: bool,
    transparent_theme: bool,
    theme_mode: ThemeMode,
    accent_idx: usize,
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
            cursor_drawn: false,
            hardware_supported: hw_ok,
            transparent_theme: enabled,
            theme_mode: ThemeMode::Dark,
            accent_idx: 0,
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
    pub fn palette(&self) -> ThemePalette {
        ThemePalette::build(self.theme_mode, self.accent_idx)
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

    /// Pre-render the refined architectural wallpaper at 1/4 scale, upscale smoothly into
    /// `wallpaper`, and apply a single crisp minor blur pass (`radius = 2`) to produce
    /// the `frosted` O(1) subtle-blur translucent backdrop VMO.
    fn rebuild_wallpaper_cache(&mut self) {
        let w = self.width;
        let h = self.height.max(1);
        let fw = self.frosted.width;
        let fh = self.frosted.height.max(1);
        let pal = self.palette();

        if pal.is_light {
            // Executive Light Mode: crisp corporate platinum & warm stone architectural gradient
            for y in 0..fh {
                let ty = (y * 255) / fh;
                let base_r = 242u32.saturating_sub(((ty * 14) >> 8) as u32);
                let base_g = 244u32.saturating_sub(((ty * 13) >> 8) as u32);
                let base_b = 247u32.saturating_sub(((ty * 10) >> 8) as u32);
                let row_off = (y * fw) as usize;
                for x in 0..fw {
                    let tx = (x * 255) / fw.max(1);
                    // Subtle architectural diagonal light plane
                    let diag = if (x * 3 + y * 5) > (fw * 3) { 4u32 } else { 0u32 };
                    let r = base_r.saturating_sub(((tx * 8) >> 8) as u32).saturating_sub(diag).min(255);
                    let g = base_g.saturating_sub(((tx * 7) >> 8) as u32).saturating_sub(diag).min(255);
                    let b = base_b.saturating_sub(diag / 2).min(255);
                    unsafe {
                        *self.frosted.ptr.add(row_off + x as usize) = (r << 16) | (g << 8) | b;
                    }
                }
            }
            Self::paint_radial_orb(&mut self.frosted, (fw * 82) / 100, (fh * 18) / 100, (fw * 46) / 100, pal.accent, 18);
            Self::paint_radial_orb(&mut self.frosted, (fw * 18) / 100, (fh * 82) / 100, (fw * 44) / 100, 0x9CA3AF, 16);
        } else {
            // Executive Dark Mode: neutral obsidian-charcoal with architectural diagonal tonal planes
            for y in 0..fh {
                let ty = (y * 255) / fh;
                let base_r = 14 + ((ty * 8) >> 8) as u32;
                let base_g = 16 + ((ty * 10) >> 8) as u32;
                let base_b = 20 + ((ty * 13) >> 8) as u32;
                let row_off = (y * fw) as usize;
                for x in 0..fw {
                    let tx = (x * 255) / fw.max(1);
                    let diag = if (x * 3 + y * 5) > (fw * 3) { 3u32 } else { 0u32 };
                    let r = (base_r + ((tx * 6) >> 8) as u32 + diag).min(255);
                    let g = (base_g + ((tx * 7) >> 8) as u32 + diag).min(255);
                    let b = (base_b + ((tx * 10) >> 8) as u32 + diag + 1).min(255);
                    unsafe {
                        *self.frosted.ptr.add(row_off + x as usize) = (r << 16) | (g << 8) | b;
                    }
                }
            }
            // Understated executive ambient highlights (neutral, crisp, boardroom aesthetic)
            Self::paint_radial_orb(&mut self.frosted, (fw * 80) / 100, (fh * 20) / 100, (fw * 42) / 100, pal.accent, 22);
            Self::paint_radial_orb(&mut self.frosted, (fw * 22) / 100, (fh * 78) / 100, (fw * 40) / 100, 0x374151, 26);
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

        // Single crisp minor blur pass (`radius = 2` on 1/4-scale = subtle ~6-8px frosted diffusion)
        if let Some(mut scratch) = FluxSurface::create(fw as u32, fh as u32) {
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

    /// Commit `dirty` from `scene` -> `present`, overlay cursor, and blit ONLY the
    /// damaged area(s) to hardware VRAM.
    pub fn commit_frame(&mut self, dirty: DirtyRect, cursor_x: i32, cursor_y: i32) {
        let d = dirty.clamp(self.width, self.height);
        if d.is_empty() {
            return;
        }

        let old_rect = if self.cursor_drawn {
            DirtyRect::new(self.last_cursor.0, self.last_cursor.1, CURSOR_W, CURSOR_H)
                .clamp(self.width, self.height)
        } else {
            DirtyRect::EMPTY
        };
        let new_rect = DirtyRect::new(cursor_x, cursor_y, CURSOR_W, CURSOR_H)
            .clamp(self.width, self.height);

        // Restore old cursor footprint if it lies outside `d`
        if !old_rect.is_empty() {
            self.present.copy_rect_from(&self.scene, old_rect);
        }
        // Copy newly composited scene damage into present buffer
        self.present.copy_rect_from(&self.scene, d);
        // Overlay crisp cursor on present buffer
        Self::draw_cursor_on(&mut self.present, cursor_x, cursor_y);
        self.last_cursor = (cursor_x, cursor_y);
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

    /// Ultra-fast cursor-only update path: restores only the old `14x16` cursor patch,
    /// draws the new cursor, and blits ~1 KiB to VRAM (no scene re-compositing!).
    pub fn move_cursor_fast(&mut self, new_x: i32, new_y: i32) {
        if self.cursor_drawn && self.last_cursor == (new_x, new_y) {
            return;
        }
        let old_rect = if self.cursor_drawn {
            DirtyRect::new(self.last_cursor.0, self.last_cursor.1, CURSOR_W, CURSOR_H)
                .clamp(self.width, self.height)
        } else {
            DirtyRect::EMPTY
        };
        let new_rect = DirtyRect::new(new_x, new_y, CURSOR_W, CURSOR_H)
            .clamp(self.width, self.height);

        if !old_rect.is_empty() {
            self.present.copy_rect_from(&self.scene, old_rect);
        }
        Self::draw_cursor_on(&mut self.present, new_x, new_y);
        self.last_cursor = (new_x, new_y);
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

    /// Render a refined **Transparent Theme panel** with clean minor-blur translucency
    /// and crisp architectural hairline borders (no heavy glossy streaks).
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
        let r = DirtyRect::new(x, y, w, h).intersect(self.clip);
        if r.is_empty() {
            return;
        }

        if !self.transparent_theme {
            self.fill_rect(x, y, w, h, tint_rgb);
            self.stroke_rect(x, y, w, h, border_rgb);
            return;
        }

        for py in r.y0..r.y1 {
            let row_off = (py * self.width) as usize;
            for px in r.x0..r.x1 {
                let idx = row_off + px as usize;
                let under = unsafe { *self.scene.ptr.add(idx) };
                let blur = self.sample_frosted(px, py);
                // Subtle minor-blur blend preserves gentle wallpaper depth without muddiness
                let frosted_bg = blend_rgb_fast(under, blur, 145);
                let col = blend_rgb_fast(frosted_bg, tint_rgb, tint_alpha);
                unsafe { *self.scene.ptr.add(idx) = col };
            }
        }

        // Clean 1px architectural hairline border + whisper-soft top edge specular line
        self.stroke_rect_alpha(x, y, w, h, border_rgb, 185);
        if subtle_rim {
            let rim_alpha = if self.theme_mode == ThemeMode::Light { 95 } else { 36 };
            self.fill_rect_alpha(x + 1, y + 1, (w - 2).max(0), 1, 0xFFFFFF, rim_alpha);
        }
    }

    /// Render a refined professional **Transparent Theme window frame** with soft ambient
    /// elevation shadow, minor-blurred translucent titlebar, minimalist monochrome window
    /// controls, and clean translucent content surface.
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
        hovered_title: bool,
        hovered_min: bool,
        hovered_close: bool,
        icon: IconId,
        title: &str,
    ) {
        let pal = self.palette();

        // 1. Clean soft elevation drop shadow
        if self.transparent_theme {
            let sh_alpha1 = if pal.is_light { 18 } else { 34 };
            let sh_alpha2 = if pal.is_light { 32 } else { 64 };
            self.fill_rounded_rect(x - 5, y + 5, w + 10, h + 8, 0x090D16, sh_alpha1);
            self.fill_rounded_rect(x - 2, y + 3, w + 4, h + 4, 0x000000, sh_alpha2);
        } else {
            self.fill_rect(x + 4, y + 5, w, h, if pal.is_light { 0x94A3B8 } else { 0x050810 });
        }

        // 2. Refined smoked translucent window frame (minor blur, neutral professional tone)
        let frame_tint = if focused {
            if hovered_title {
                blend_rgb_fast(pal.frame_focused, if pal.is_light { 0xFFFFFF } else { 0x334155 }, 28)
            } else {
                pal.frame_focused
            }
        } else {
            pal.frame_unfocused
        };
        let frame_alpha = if pal.is_light {
            if focused { 212 } else { 222 }
        } else if focused {
            192
        } else {
            208
        };
        let outer_border = if focused {
            blend_rgb_fast(pal.divider, accent, if pal.is_light { 75 } else { 68 })
        } else {
            pal.divider
        };

        self.draw_glass_panel(x, y, w, h, frame_tint, frame_alpha, true, outer_border);

        // 3. Titlebar icon + crisp anti-aliased title text
        self.draw_icon_18(icon, x + 12, y + 8, if focused { pal.accent } else { pal.text_muted });
        self.draw_ui_clipped(
            x + 36,
            y + 8,
            x + w - 82,
            title,
            if focused { pal.text_primary } else { pal.text_muted },
        );

        // 4. Minimalist flat-translucent Minimize button
        let mx = x + w - 68;
        let my = y + 6;
        let bw = 26;
        let bh = 22;
        if hovered_min {
            let hcol = if pal.is_light { 0xD1D8E3 } else { 0x2B3345 };
            self.fill_rounded_rect(mx, my, bw, bh, hcol, 220);
        }
        self.draw_icon_12(IconId::Minimize, mx + 7, my + 5, if focused { pal.text_secondary } else { pal.text_muted });

        // 5. Minimalist Close button (clean monochrome at rest, refined crimson ONLY on hover)
        let cx = x + w - 36;
        let cy = y + 6;
        if hovered_close {
            self.fill_rounded_rect(cx, cy, bw, bh, 0xDC2626, 230);
            self.draw_icon_12(IconId::Close, cx + 7, cy + 5, 0xFFFFFF);
        } else {
            self.draw_icon_12(IconId::Close, cx + 7, cy + 5, if focused { pal.text_secondary } else { pal.text_muted });
        }

        // 6. Clean translucent content area separated by a subtle 1px hairline
        let wx = x + 1;
        let wy = y + titlebar_h;
        let ww = w - 2;
        let wh = h - titlebar_h - 1;
        if ww > 4 && wh > 4 {
            let well_alpha = if self.transparent_theme {
                if pal.is_light { 232 } else { 224 }
            } else {
                255
            };
            self.fill_rect_alpha(wx, wy, ww, wh, pal.well_bg, well_alpha);
            self.fill_rect_alpha(wx, wy, ww, 1, pal.divider, 170);
        }
    }

    /// Render a clean subtle section card inside an application window.
    pub fn draw_glass_card(&mut self, x: i32, y: i32, w: i32, h: i32, tint_rgb: u32, border_rgb: u32) {
        if !self.clip.intersects(x, y, w, h) {
            return;
        }
        let alpha = if self.transparent_theme {
            if self.theme_mode == ThemeMode::Light { 225 } else { 196 }
        } else {
            255
        };
        self.fill_rounded_rect(x, y, w, h, tint_rgb, alpha);
        self.stroke_rect_alpha(x, y, w, h, border_rgb, 155);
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
        // Subtle 25%/50%/75% horizontal guide lines
        for q in 1..4 {
            let gy = y + (h * q) / 4;
            self.fill_rect_alpha(x + 1, gy, w - 2, 1, pal.divider, 95);
        }
        // Subtle vertical grid lines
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
                // Translucent vertical area fill under each segment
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

    /// Render a refined modern interactive button (clean flat-translucent surface, subtle hover shift).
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
                blend_rgb_fast(accent_rgb, 0xFFFFFF, if is_light { 24 } else { 32 })
            } else {
                accent_rgb
            }
        } else if hovered {
            blend_rgb_fast(base_rgb, if is_light { 0x0F172A } else { 0xFFFFFF }, if is_light { 16 } else { 22 })
        } else {
            base_rgb
        };

        let alpha = if self.transparent_theme {
            if active { 236 } else if hovered { 215 } else { 180 }
        } else {
            255
        };

        self.fill_rounded_rect(x, y, w, h, fill, alpha);

        let border = if active {
            accent_rgb
        } else if hovered {
            blend_rgb_fast(if is_light { 0x94A3B8 } else { 0x475569 }, accent_rgb, 90)
        } else if is_light {
            0xCBD5E1
        } else {
            0x333C4F
        };
        self.stroke_rect_alpha(x, y, w, h, border, if active || hovered { 210 } else { 145 });
    }

    /// Render a sleek translucent taskbar across the bottom of the screen with minor blur.
    pub fn draw_glass_taskbar(&mut self, y: i32, h: i32) {
        let pal = self.palette();
        let alpha = if pal.is_light { 212 } else { 188 };
        self.draw_glass_panel(0, y, self.width, h, pal.taskbar_tint, alpha, false, pal.divider);
        self.fill_rect_alpha(
            0,
            y,
            self.width,
            1,
            if pal.is_light { 0xCBD5E1 } else { 0xFFFFFF },
            if pal.is_light { 190 } else { 34 },
        );
    }

    /// Render a crisp modern progress bar.
    pub fn draw_progress_bar(&mut self, x: i32, y: i32, w: i32, h: i32, pct: u32, fill_rgb: u32) {
        let pal = self.palette();
        let track = if pal.is_light { 0xD8DEE9 } else { 0x222836 };
        self.fill_rounded_rect(x, y, w, h, track, 235);
        let fw = ((w as u64) * (pct.min(100) as u64) / 100) as i32;
        if fw > 0 {
            self.fill_rounded_rect(x, y, fw, h, fill_rgb, 245);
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

    fn draw_cursor_on(surf: &mut FluxSurface, x: i32, y: i32) {
        const CURSOR: [&str; 16] = [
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
        for (dy, row) in CURSOR.iter().enumerate() {
            let py = y + dy as i32;
            if py < 0 || py >= surf.height {
                continue;
            }
            for (dx, ch) in row.bytes().enumerate() {
                let px = x + dx as i32;
                if px < 0 || px >= surf.width {
                    continue;
                }
                match ch {
                    b'X' => {
                        // Subtle shadow 1px right/down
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
