//! Hardware x86_64 SSE2 128-bit SIMD Vector Kernels for **Zirv3D v2.0** (`#![no_std]`).
//!
//! Bypasses `x86_64-unknown-none` soft-float emulation by executing native single-cycle
//! hardware `sqrtss`, `rsqrtss`, `mulps`, `addps`, `pcmpeqw`, `pcmpgtw`, and 128-bit
//! `movdqu` span rasterization directly (100% preemption-safe via kernel `FXSAVE64`/`FXRSTOR64`).

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};
use zirvos_abi::CpuFeatFlags;

static CPU_CAPS_FLAGS: AtomicU64 = AtomicU64::new(CpuFeatFlags::SSE2);

/// Configure Zirv3D runtime SIMD dispatch from kernel `Syscall::HardwareCaps`.
/// Strictly preserves non-mandatory AVX2 (safe on Intel Pentium Gold 6405U and all x86_64 CPUs).
pub fn set_cpu_caps_flags(flags: u64) {
    CPU_CAPS_FLAGS.store(flags | CpuFeatFlags::SSE2, Ordering::Relaxed);
}

/// Read the active runtime-probed Zirv3D CPU acceleration tier.
pub fn cpu_accel_tier_label() -> &'static str {
    let f = CPU_CAPS_FLAGS.load(Ordering::Relaxed);
    if (f & CpuFeatFlags::AVX2) != 0 && (f & CpuFeatFlags::OSXSAVE) != 0 {
        "AVX2 + SSE4.2 (Optional Probed)"
    } else if (f & CpuFeatFlags::SSE4_2) != 0 {
        "SSE4.2 + SSE4.1 (Probed)"
    } else if (f & CpuFeatFlags::SSE4_1) != 0 {
        "SSE4.1 + SSE2 (Probed)"
    } else {
        "SSE2 Baseline (Universal)"
    }
}

#[inline(always)]
pub fn has_cpu_feat(bit: u64) -> bool {
    (CPU_CAPS_FLAGS.load(Ordering::Relaxed) & bit) != 0
}

/// Hardware single-instruction `sqrtss` (replaces slow soft-float Newton-Raphson loops).
#[inline(always)]
pub fn hw_sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 || !x.is_finite() {
        return 0.0;
    }
    let bits = x.to_bits();
    let out: u32;
    unsafe {
        asm!(
            "movd xmm0, {i:e}",
            "sqrtss xmm0, xmm0",
            "movd {o:e}, xmm0",
            i = in(reg) bits,
            o = out(reg) out,
            options(nomem, nostack, preserves_flags)
        );
    }
    f32::from_bits(out)
}

/// Hardware `rsqrtss` + 1 Newton-Raphson refinement (~23-bit precision in ~4 cycles).
#[inline(always)]
pub fn hw_rsqrt_f32(x: f32) -> f32 {
    if x <= 1e-12 || !x.is_finite() {
        return 0.0;
    }
    let bits = x.to_bits();
    let three = 3.0f32.to_bits();
    let half = 0.5f32.to_bits();
    let out: u32;
    unsafe {
        asm!(
            "movd xmm0, {x:e}",
            "rsqrtss xmm1, xmm0",
            "movaps xmm2, xmm1",
            "mulss xmm2, xmm1",
            "mulss xmm2, xmm0",
            "movd xmm3, {t:e}",
            "subss xmm3, xmm2",
            "mulss xmm1, xmm3",
            "movd xmm4, {h:e}",
            "mulss xmm1, xmm4",
            "movd {o:e}, xmm1",
            x = in(reg) bits,
            t = in(reg) three,
            h = in(reg) half,
            o = out(reg) out,
            options(nomem, nostack, preserves_flags)
        );
    }
    f32::from_bits(out)
}

/// Hardware SSE2 4-wide row-major `Mat4 * Vec4(x, y, z, 1.0)` vertex transform.
/// Computes all 3 output coordinates in parallel using `mulps` + horizontal `addps`.
#[inline(always)]
pub fn hw_mat4_transform_point(m: &[[f32; 4]; 4], x: f32, y: f32, z: f32) -> (f32, f32, f32) {
    let v = [x, y, z, 1.0f32];
    let ox: u32;
    let oy: u32;
    let oz: u32;
    unsafe {
        asm!(
            "movups xmm0, [{vp}]",
            // Row 0
            "movups xmm1, [{mp}]",
            "mulps xmm1, xmm0",
            "movaps xmm4, xmm1",
            "shufps xmm4, xmm4, 0x4E",
            "addps xmm1, xmm4",
            "movaps xmm4, xmm1",
            "shufps xmm4, xmm4, 0xB1",
            "addss xmm1, xmm4",
            // Row 1
            "movups xmm2, [{mp} + 16]",
            "mulps xmm2, xmm0",
            "movaps xmm4, xmm2",
            "shufps xmm4, xmm4, 0x4E",
            "addps xmm2, xmm4",
            "movaps xmm4, xmm2",
            "shufps xmm4, xmm4, 0xB1",
            "addss xmm2, xmm4",
            // Row 2
            "movups xmm3, [{mp} + 32]",
            "mulps xmm3, xmm0",
            "movaps xmm4, xmm3",
            "shufps xmm4, xmm4, 0x4E",
            "addps xmm3, xmm4",
            "movaps xmm4, xmm3",
            "shufps xmm4, xmm4, 0xB1",
            "addss xmm3, xmm4",
            "movd {ox:e}, xmm1",
            "movd {oy:e}, xmm2",
            "movd {oz:e}, xmm3",
            vp = in(reg) v.as_ptr(),
            mp = in(reg) m.as_ptr(),
            ox = out(reg) ox,
            oy = out(reg) oy,
            oz = out(reg) oz,
            options(readonly, nostack, preserves_flags)
        );
    }
    (f32::from_bits(ox), f32::from_bits(oy), f32::from_bits(oz))
}

/// Hardware SSE2 dot product of two `Vec3`s.
#[inline(always)]
pub fn hw_dot3(ax: f32, ay: f32, az: f32, bx: f32, by: f32, bz: f32) -> f32 {
    let a = [ax, ay, az, 0.0f32];
    let b = [bx, by, bz, 0.0f32];
    let out: u32;
    unsafe {
        asm!(
            "movups xmm0, [{ap}]",
            "movups xmm1, [{bp}]",
            "mulps xmm0, xmm1",
            "movaps xmm2, xmm0",
            "shufps xmm2, xmm2, 0x4E",
            "addps xmm0, xmm2",
            "movaps xmm2, xmm0",
            "shufps xmm2, xmm2, 0xB1",
            "addss xmm0, xmm2",
            "movd {o:e}, xmm0",
            ap = in(reg) a.as_ptr(),
            bp = in(reg) b.as_ptr(),
            o = out(reg) out,
            options(readonly, nostack, preserves_flags)
        );
    }
    f32::from_bits(out)
}

/// Hardware SSE2 32-pixel-per-iteration `0xFFFF` Z-buffer clear (64 bytes/iter via `movdqu`).
#[inline]
pub unsafe fn zbuf_clear_sse2(mut ptr: *mut u16, mut count: usize) {
    let blocks = count >> 5; // 32 u16 pixels = 64 bytes per iteration
    if blocks > 0 {
        let mut p = ptr;
        asm!(
            "pcmpeqw xmm0, xmm0",
            "2:",
            "movdqu [{p}], xmm0",
            "movdqu [{p} + 16], xmm0",
            "movdqu [{p} + 32], xmm0",
            "movdqu [{p} + 48], xmm0",
            "add {p}, 64",
            "dec {n}",
            "jnz 2b",
            p = inout(reg) p,
            n = inout(reg) blocks => _,
            options(nostack)
        );
        ptr = p;
        count &= 31;
    }
    for i in 0..count {
        *ptr.add(i) = u16::MAX;
    }
}

/// Hardware SSE2 16-pixel-per-iteration ARGB32 solid span fill (64 bytes/iter via `movdqu`).
#[inline]
pub unsafe fn fill_span_u32_sse2(mut dst: *mut u32, mut count: usize, color: u32) {
    let blocks16 = count >> 4;
    if blocks16 > 0 {
        let mut p = dst;
        asm!(
            "movd xmm0, {c:e}",
            "pshufd xmm0, xmm0, 0",
            "2:",
            "movdqu [{p}], xmm0",
            "movdqu [{p} + 16], xmm0",
            "movdqu [{p} + 32], xmm0",
            "movdqu [{p} + 48], xmm0",
            "add {p}, 64",
            "dec {n}",
            "jnz 2b",
            c = in(reg) color,
            p = inout(reg) p,
            n = inout(reg) blocks16 => _,
            options(nostack)
        );
        dst = p;
        count &= 15;
    }
    let blocks4 = count >> 2;
    if blocks4 > 0 {
        let mut p = dst;
        asm!(
            "movd xmm0, {c:e}",
            "pshufd xmm0, xmm0, 0",
            "2:",
            "movdqu [{p}], xmm0",
            "add {p}, 16",
            "dec {n}",
            "jnz 2b",
            c = in(reg) color,
            p = inout(reg) p,
            n = inout(reg) blocks4 => _,
            options(nostack)
        );
        dst = p;
        count &= 3;
    }
    for i in 0..count {
        *dst.add(i) = color;
    }
}

/// Hardware SSE2 **4-pixel-wide branchless Z-buffered flat span rasterizer**!
///
/// Simultaneously depth-tests, updates the 16-bit Z-buffer, and writes 4 ARGB32 pixels
/// per loop iteration using exact unsigned-to-signed bias (`^ 0x8000`) + `pcmpgtw` masking.
#[inline]
pub unsafe fn raster_span_flat_sse2(
    mut zp: *mut u16,
    mut fb: *mut u32,
    mut count: usize,
    mut z_fp: i32,
    dz_fp: i32,
    color: u32,
) {
    let chunks = count >> 2;
    if chunks > 0 {
        let z_init: [i32; 4] = [
            z_fp,
            z_fp.wrapping_add(dz_fp),
            z_fp.wrapping_add(dz_fp.wrapping_mul(2)),
            z_fp.wrapping_add(dz_fp.wrapping_mul(3)),
        ];
        let dz4 = dz_fp.wrapping_mul(4);
        let dz_step: [i32; 4] = [dz4, dz4, dz4, dz4];
        let bias32: [i32; 4] = [0x8000, 0x8000, 0x8000, 0x8000];
        let bias16: [u16; 8] = [0x8000; 8];

        let mut p_z = zp;
        let mut p_fb = fb;
        asm!(
            "movups xmm0, [{z0}]",      // 4 packed z_fp (i32x4)
            "movups xmm1, [{dz}]",      // 4 packed 4*dz_fp (i32x4)
            "movups xmm6, [{b32}]",     // [32768; 4] (i32x4)
            "movups xmm7, [{b16}]",     // [0x8000; 8] (u16x8)
            "movd xmm8, {col:e}",
            "pshufd xmm8, xmm8, 0",     // [color; 4] (u32x4)
            "pxor xmm9, xmm9",          // [0; 4]
            "2:",
            // 1. Clamp z_fp >= 0 and shift >> 15 into u16 range [0..65534]
            "movdqa xmm2, xmm0",
            "pcmpgtd xmm2, xmm9",
            "pand xmm2, xmm0",
            "psrld xmm2, 15",
            // 2. Subtract 32768 and saturate-pack to i16x4 (exact unsigned->signed ordering!)
            "psubd xmm2, xmm6",
            "packssdw xmm2, xmm2",      // xmm2[0..4] = new_z_signed (i16)
            // 3. Load 4 old Z values and bias by ^ 0x8000
            "movq xmm3, [{pz}]",        // xmm3 = old_z_raw (u16x4)
            "movdqa xmm4, xmm3",
            "pxor xmm4, xmm7",          // xmm4 = old_z_signed
            // 4. fail_mask = (new_z_signed > old_z_signed) => 0xFFFF where occluded, 0x0000 where visible
            "movdqa xmm5, xmm2",
            "pcmpgtw xmm5, xmm4",       // xmm5 = fail16
            // 5. Compute un-biased new_z_raw = new_z_signed ^ 0x8000
            "pxor xmm2, xmm7",          // xmm2 = new_z_raw
            // 6. Masked Z merge: (old_z_raw & fail16) | (new_z_raw & ~fail16)
            "pand xmm3, xmm5",
            "movdqa xmm4, xmm5",
            "pandn xmm4, xmm2",
            "por xmm3, xmm4",
            "movq [{pz}], xmm3",
            // 7. Expand fail16 -> fail32 (4 x u32) and merge framebuffer colors
            "punpcklwd xmm5, xmm5",     // xmm5 = fail32
            "movdqu xmm3, [{pfb}]",     // old_fb
            "pand xmm3, xmm5",          // old_fb where occluded
            "pandn xmm5, xmm8",         // color where visible
            "por xmm3, xmm5",
            "movdqu [{pfb}], xmm3",
            // 8. Advance pointers and z_fp vector
            "paddd xmm0, xmm1",
            "add {pz}, 8",
            "add {pfb}, 16",
            "dec {n}",
            "jnz 2b",
            z0 = in(reg) z_init.as_ptr(),
            dz = in(reg) dz_step.as_ptr(),
            b32 = in(reg) bias32.as_ptr(),
            b16 = in(reg) bias16.as_ptr(),
            col = in(reg) color,
            pz = inout(reg) p_z,
            pfb = inout(reg) p_fb,
            n = inout(reg) chunks => _,
            options(nostack)
        );
        zp = p_z;
        fb = p_fb;
        z_fp = z_fp.wrapping_add(dz_fp.wrapping_mul((chunks << 2) as i32));
        count &= 3;
    }

    for _ in 0..count {
        let z_u16 = (z_fp.max(0) >> 15) as u16;
        if z_u16 <= *zp {
            *zp = z_u16;
            *fb = color;
        }
        zp = zp.add(1);
        fb = fb.add(1);
        z_fp = z_fp.wrapping_add(dz_fp);
    }
}
