//! Pure-Rust `#![no_std]` 3D Linear Algebra & Fast Deterministic Trigonometry (`Zirv3D`).

use crate::simd::{hw_dot3, hw_mat4_transform_point, hw_rsqrt_f32, hw_sqrt_f32};

pub const PI: f32 = 3.14159265;
pub const TAU: f32 = 6.28318530;
pub const HALF_PI: f32 = 1.57079632;

#[inline(always)]
pub fn abs_f32(x: f32) -> f32 {
    f32::from_bits(x.to_bits() & 0x7FFF_FFFF)
}

#[inline(always)]
pub fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

#[inline(always)]
pub fn min_f32(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

#[inline(always)]
pub fn max_f32(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

#[inline(always)]
pub fn floor_i32(x: f32) -> i32 {
    let i = x as i32;
    if (i as f32) > x { i - 1 } else { i }
}

/// Hardware SSE2 `sqrtss` square root (NaN-safe, single instruction).
#[inline(always)]
pub fn sqrt_f32(x: f32) -> f32 {
    hw_sqrt_f32(x)
}

/// Fast `#![no_std]` sine accurate to `< 2e-4` over all radians using range reduction + 5th-order polynomial.
#[inline]
pub fn sin_f32(mut x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    // Wrap into [-PI, PI]
    let k = ((x + PI) / TAU) as i32;
    x -= (k as f32) * TAU;
    if x > PI {
        x -= TAU;
    } else if x < -PI {
        x += TAU;
    }
    // Fold into [-PI/2, PI/2]
    if x > HALF_PI {
        x = PI - x;
    } else if x < -HALF_PI {
        x = -PI - x;
    }
    let x2 = x * x;
    // 7th-order Taylor/minimax polynomial on [-PI/2, PI/2]
    x * (1.0 - x2 * (0.16666667 - x2 * (0.00833333 - x2 * 0.00019841)))
}

#[inline]
pub fn cos_f32(x: f32) -> f32 {
    sin_f32(x + HALF_PI)
}

#[inline]
pub fn tan_f32(x: f32) -> f32 {
    let c = cos_f32(x);
    if abs_f32(c) < 1e-5 {
        if c >= 0.0 { 1e5 } else { -1e5 }
    } else {
        sin_f32(x) / c
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    #[inline(always)]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0, z: 0.0 };
    pub const UP: Self = Self { x: 0.0, y: 1.0, z: 0.0 };

    #[inline(always)]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    #[inline(always)]
    pub fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }

    #[inline(always)]
    pub fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }

    #[inline(always)]
    pub fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    #[inline(always)]
    pub fn dot(self, o: Self) -> f32 {
        hw_dot3(self.x, self.y, self.z, o.x, o.y, o.z)
    }

    #[inline(always)]
    pub fn cross(self, o: Self) -> Self {
        Self::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    #[inline(always)]
    pub fn len_sq(self) -> f32 {
        self.dot(self)
    }

    #[inline]
    pub fn length(self) -> f32 {
        sqrt_f32(self.len_sq())
    }

    #[inline(always)]
    pub fn normalize(self) -> Self {
        let lsq = self.len_sq();
        if lsq > 1e-10 {
            self.scale(hw_rsqrt_f32(lsq))
        } else {
            Self::new(0.0, 1.0, 0.0)
        }
    }

    #[inline(always)]
    pub fn lerp(self, o: Self, t: f32) -> Self {
        Self::new(
            self.x + (o.x - self.x) * t,
            self.y + (o.y - self.y) * t,
            self.z + (o.z - self.z) * t,
        )
    }

    /// Rotate vector around Y axis by `yaw` radians.
    #[inline]
    pub fn rot_y(self, yaw: f32) -> Self {
        let c = cos_f32(yaw);
        let s = sin_f32(yaw);
        Self::new(self.x * c + self.z * s, self.y, -self.x * s + self.z * c)
    }

    /// Rotate vector around X axis by `pitch` radians.
    #[inline]
    pub fn rot_x(self, pitch: f32) -> Self {
        let c = cos_f32(pitch);
        let s = sin_f32(pitch);
        Self::new(self.x, self.y * c - self.z * s, self.y * s + self.z * c)
    }

    /// Rotate vector around Z axis by `roll` radians.
    #[inline]
    pub fn rot_z(self, roll: f32) -> Self {
        let c = cos_f32(roll);
        let s = sin_f32(roll);
        Self::new(self.x * c - self.y * s, self.x * s + self.y * c, self.z)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Vec4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Vec4 {
    #[inline(always)]
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }
}

/// Row-major 4x4 transformation matrix (`m[row][col]`).
#[derive(Clone, Copy, Debug)]
pub struct Mat4 {
    pub m: [[f32; 4]; 4],
}

impl Mat4 {
    pub const IDENTITY: Self = Self {
        m: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };

    /// Right-handed look-at view matrix (camera looks down `-Z` in view space).
    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Self {
        let f = target.sub(eye).normalize(); // forward
        let r = f.cross(up).normalize(); // right
        let u = r.cross(f); // orthogonal up
        Self {
            m: [
                [r.x, r.y, r.z, -r.dot(eye)],
                [u.x, u.y, u.z, -u.dot(eye)],
                [-f.x, -f.y, -f.z, f.dot(eye)],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    /// Apply camera banking roll around view Z axis.
    pub fn rotate_z(rad: f32) -> Self {
        let c = cos_f32(rad);
        let s = sin_f32(rad);
        Self {
            m: [
                [c, -s, 0.0, 0.0],
                [s, c, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    pub fn mul(self, rhs: Self) -> Self {
        let mut out = [[0.0f32; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                out[r][c] = self.m[r][0] * rhs.m[0][c]
                    + self.m[r][1] * rhs.m[1][c]
                    + self.m[r][2] * rhs.m[2][c]
                    + self.m[r][3] * rhs.m[3][c];
            }
        }
        Self { m: out }
    }

    #[inline(always)]
    pub fn transform_point(self, p: Vec3) -> Vec3 {
        let (x, y, z) = hw_mat4_transform_point(&self.m, p.x, p.y, p.z);
        Vec3::new(x, y, z)
    }

    #[inline(always)]
    pub fn transform_dir(self, d: Vec3) -> Vec3 {
        Vec3::new(
            self.m[0][0] * d.x + self.m[0][1] * d.y + self.m[0][2] * d.z,
            self.m[1][0] * d.x + self.m[1][1] * d.y + self.m[1][2] * d.z,
            self.m[2][0] * d.x + self.m[2][1] * d.y + self.m[2][2] * d.z,
        )
    }
}
