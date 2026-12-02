//! Compact L2-Cache-Friendly Mipmapped Procedural Texture Atlas for **Zirv3D v2.0** (`#![no_std]`).
//!
//! Synthesizes 8 AAA surface textures (with 4 mip levels: `64x64`, `32x32`, `16x16`, `8x8`)
//! once into a single ~176 KiB VMO — zero disk/ELF bloat, zero per-frame allocation, and
//! 100% resident inside Intel/AMD iGPU L2/L3 cache for blazing fill rates!

use zirv_shell::sys;
use zirvos_abi::{Handle, VmoMapFlags};

pub const TEX_BASE_SIZE: usize = 64;
pub const TEX_COUNT: usize = 8;

/// Per-texture mip chain offsets (in u32 texels): 64x64 + 32x32 + 16x16 + 8x8 = 5440 texels (~21.25 KiB).
const MIP0_OFF: usize = 0;
const MIP1_OFF: usize = 64 * 64; // 4096
const MIP2_OFF: usize = MIP1_OFF + 32 * 32; // 5120
const MIP3_OFF: usize = MIP2_OFF + 16 * 16; // 5376
const TEX_STRIDE_TEXELS: usize = MIP3_OFF + 8 * 8; // 5440
const TOTAL_TEXELS: usize = TEX_COUNT * TEX_STRIDE_TEXELS; // 43,520 texels (~174 KiB)

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexId {
    None = 0,
    /// Wet dark urban asphalt with fine mineral grain and subtle specular sheen variation.
    Asphalt = 1,
    /// Architectural concrete sidewalk slabs with subtle expansion joints.
    Concrete = 2,
    /// AAA skyscraper curtain-wall glass with illuminated office bays & dark steel mullions.
    GlassFacade = 3,
    /// Anisotropic brushed titanium/aluminum metal for chassis & highway arches.
    BrushedMetal = 4,
    /// Diagonal motorsport carbon-fiber weave for sports-car hoods & spoilers.
    CarbonFiber = 5,
    /// Lush dappled foliage / city park turf.
    Foliage = 6,
    /// High-visibility stunt ramp chevron hazard stripes.
    Hazard = 7,
    /// Modern architectural masonry / brick facade.
    BrickWall = 8,
}

impl TexId {
    #[inline(always)]
    pub fn slot(self) -> Option<usize> {
        let v = self as usize;
        if v >= 1 && v <= TEX_COUNT {
            Some(v - 1)
        } else {
            None
        }
    }
}

#[inline(always)]
fn hash2d(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ seed.wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^ (h >> 16)
}

#[inline(always)]
fn pack_rgb(r: u32, g: u32, b: u32) -> u32 {
    (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
}

/// VMO-backed mipmapped texture atlas shared across a `Zirv3D` rendering context.
pub struct TextureAtlas {
    vmo: Handle,
    ptr: *mut u32,
    initialized: bool,
}

impl TextureAtlas {
    pub const fn empty() -> Self {
        Self {
            vmo: Handle::INVALID,
            ptr: core::ptr::null_mut(),
            initialized: false,
        }
    }

    pub fn ensure(&mut self) -> bool {
        if self.initialized && !self.ptr.is_null() {
            return true;
        }
        let bytes = ((TOTAL_TEXELS * 4) as u64 + 4095) & !4095;
        let Ok(vmo) = sys::vmo_create(bytes) else {
            return false;
        };
        let Ok(addr) = sys::vmo_map(
            vmo,
            0,
            bytes,
            VmoMapFlags(VmoMapFlags::READ.0 | VmoMapFlags::WRITE.0),
        ) else {
            let _ = sys::handle_close(vmo);
            return false;
        };
        self.vmo = vmo;
        self.ptr = addr as *mut u32;
        self.generate_all();
        self.initialized = true;
        true
    }

    /// Sample a texel at mip level `0..=3` using fast bitmask wrap (`u_px`, `v_px` in mip texel space).
    #[inline(always)]
    pub fn sample_mip(&self, tex: TexId, mip: usize, u_px: i32, v_px: i32) -> u32 {
        let Some(slot) = tex.slot() else {
            return 0xFFFFFF;
        };
        if self.ptr.is_null() {
            return 0xFFFFFF;
        }
        let m = mip.min(3);
        let (off, shift, mask) = match m {
            0 => (MIP0_OFF, 6, 63),
            1 => (MIP1_OFF, 5, 31),
            2 => (MIP2_OFF, 4, 15),
            _ => (MIP3_OFF, 3, 7),
        };
        let tx = (u_px & mask) as usize;
        let ty = (v_px & mask) as usize;
        let base = slot * TEX_STRIDE_TEXELS + off;
        unsafe { *self.ptr.add(base + (ty << shift) + tx) }
    }

    /// Return `(mip_base_ptr, coord_mask, row_shift)` once per triangle for zero-overhead inner loops.
    #[inline(always)]
    pub fn mip_raw(&self, tex: TexId, mip: usize) -> Option<(*const u32, usize, usize)> {
        if !self.initialized || self.ptr.is_null() {
            return None;
        }
        let slot = tex.slot()?;
        let (off, mask, shift) = match mip {
            0 => (MIP0_OFF, 63usize, 6usize),
            1 => (MIP1_OFF, 31usize, 5usize),
            2 => (MIP2_OFF, 15usize, 4usize),
            _ => (MIP3_OFF, 7usize, 3usize),
        };
        let base = slot * TEX_STRIDE_TEXELS + off;
        Some((unsafe { self.ptr.add(base) as *const u32 }, mask, shift))
    }

    fn generate_all(&mut self) {
        for slot in 0..TEX_COUNT {
            let base = slot * TEX_STRIDE_TEXELS;
            // 1. Synthesize base 64x64 mip 0
            for y in 0..TEX_BASE_SIZE {
                for x in 0..TEX_BASE_SIZE {
                    let px = synth_texel(slot, x as u32, y as u32);
                    unsafe {
                        *self.ptr.add(base + MIP0_OFF + y * 64 + x) = px;
                    }
                }
            }
            // 2. Generate 2x2 box-filtered mip chain (32x32, 16x16, 8x8)
            self.downsample_mip(base + MIP0_OFF, base + MIP1_OFF, 64);
            self.downsample_mip(base + MIP1_OFF, base + MIP2_OFF, 32);
            self.downsample_mip(base + MIP2_OFF, base + MIP3_OFF, 16);
        }
    }

    fn downsample_mip(&mut self, src_off: usize, dst_off: usize, src_sz: usize) {
        let dst_sz = src_sz >> 1;
        for y in 0..dst_sz {
            for x in 0..dst_sz {
                unsafe {
                    let s00 = *self.ptr.add(src_off + (y * 2) * src_sz + x * 2);
                    let s10 = *self.ptr.add(src_off + (y * 2) * src_sz + x * 2 + 1);
                    let s01 = *self.ptr.add(src_off + (y * 2 + 1) * src_sz + x * 2);
                    let s11 = *self.ptr.add(src_off + (y * 2 + 1) * src_sz + x * 2 + 1);
                    let r = (((s00 >> 16) & 0xFF) + ((s10 >> 16) & 0xFF) + ((s01 >> 16) & 0xFF) + ((s11 >> 16) & 0xFF)) >> 2;
                    let g = (((s00 >> 8) & 0xFF) + ((s10 >> 8) & 0xFF) + ((s01 >> 8) & 0xFF) + ((s11 >> 8) & 0xFF)) >> 2;
                    let b = ((s00 & 0xFF) + (s10 & 0xFF) + (s01 & 0xFF) + (s11 & 0xFF)) >> 2;
                    *self.ptr.add(dst_off + y * dst_sz + x) = (r << 16) | (g << 8) | b;
                }
            }
        }
    }
}

/// Synthesize bright/modulated grayscale or tinted PBR detail texels (multiplied with material albedo).
fn synth_texel(slot: usize, x: u32, y: u32) -> u32 {
    match slot {
        // 0: Wet Asphalt (fine aggregate grain + subtle wet reflection streaks)
        0 => {
            let grain = (hash2d(x, y, 11) & 31) as u32;
            let wet = if ((hash2d(x >> 2, y >> 2, 29) & 7) == 0) && ((x + y) & 3) != 0 { 22 } else { 0 };
            let tire = if (x >= 10 && x <= 18) || (x >= 46 && x <= 54) { 14 } else { 0 };
            let base = 188u32.saturating_sub(tire) + grain + wet;
            pack_rgb(base, base + 4, base + 14)
        }
        // 1: Architectural Concrete Sidewalk Slabs
        1 => {
            let seam = x == 0 || y == 0 || x == 32 || y == 32;
            let grain = (hash2d(x, y, 47) & 15) as u32;
            if seam {
                pack_rgb(132, 138, 148)
            } else {
                let v = 212 + grain;
                pack_rgb(v, v + 2, v + 6)
            }
        }
        // 2: Skyscraper Curtain-Wall Glass Facade (mullions + illuminated office bays + glass reflections)
        2 => {
            let cell_x = x & 7;
            let cell_y = y & 7;
            let bx = x >> 3;
            let by = y >> 3;
            if cell_x == 0 || cell_y == 0 || cell_y == 1 {
                // Dark anodized steel spandrel & mullions
                pack_rgb(92, 102, 120)
            } else {
                let h = hash2d(bx, by, 93);
                if (h & 3) != 0 {
                    // Warm/cool illuminated interior office pane with vertical gradient
                    let grad = 210 + cell_y * 6;
                    if (h & 4) == 0 {
                        pack_rgb(grad, grad.saturating_sub(8), grad.saturating_sub(36))
                    } else {
                        pack_rgb(grad.saturating_sub(24), grad, (grad + 18).min(255))
                    }
                } else {
                    // Reflective dark curtain glass with subtle diagonal sky sheen
                    let sheen = if ((x + y) & 15) < 4 { 34 } else { 0 };
                    pack_rgb(122 + sheen, 138 + sheen, 168 + sheen)
                }
            }
        }
        // 3: Anisotropic Brushed Metal
        3 => {
            let streak = (hash2d(x >> 3, y, 131) & 31) as u32;
            let micro = (hash2d(x, y, 137) & 7) as u32;
            let v = 204 + streak + micro;
            pack_rgb(v, v + 3, v + 8)
        }
        // 4: Motorsport Carbon Fiber Diagonal Twill Weave
        4 => {
            let diag = (x + y) & 7;
            let checker = ((x >> 2) ^ (y >> 2)) & 1;
            let v = if diag < 4 {
                if checker == 0 { 165 } else { 215 }
            } else if checker == 0 {
                205
            } else {
                148
            };
            pack_rgb(v, v + 4, v + 10)
        }
        // 5: Dappled Park Foliage & Turf
        5 => {
            let blade = (hash2d(x, y, 191) & 47) as u32;
            let patch = (hash2d(x >> 2, y >> 2, 197) & 31) as u32;
            let g = 175 + blade + (patch >> 1);
            pack_rgb(130 + (patch >> 1), g, 125 + (blade >> 2))
        }
        // 6: Glowing Stunt Ramp Chevron Hazard Stripes
        6 => {
            let dx = if x < 32 { x } else { 63 - x };
            let band = ((dx + y) >> 3) & 1;
            if band == 0 {
                pack_rgb(255, 224, 96)
            } else {
                pack_rgb(95, 110, 140)
            }
        }
        // 7: Modern Architectural Brick / Masonry
        _ => {
            let row = y >> 3;
            let ox = if (row & 1) == 0 { x } else { (x + 8) & 63 };
            let mortar = (y & 7) == 0 || (ox & 15) == 0;
            if mortar {
                pack_rgb(148, 146, 144)
            } else {
                let vary = (hash2d(ox >> 4, row, 251) & 31) as u32;
                let grain = (hash2d(x, y, 257) & 11) as u32;
                pack_rgb(192 + vary + grain, 178 + (vary >> 1) + grain, 172 + grain)
            }
        }
    }
}
