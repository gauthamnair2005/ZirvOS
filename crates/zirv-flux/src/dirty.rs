//! Dirty-Rectangle Damage Tracking & Clipping Geometry for ZirvFlux.

/// Half-open pixel rectangle `[x0, x1) x [y0, y1)` used for partial VRAM blitting
/// and clipped Ring-3 compositing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DirtyRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl DirtyRect {
    pub const EMPTY: Self = Self {
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    };

    #[inline]
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        if w <= 0 || h <= 0 {
            Self::EMPTY
        } else {
            Self {
                x0: x,
                y0: y,
                x1: x + w,
                y1: y + h,
            }
        }
    }

    #[inline]
    pub const fn full(w: i32, h: i32) -> Self {
        Self::new(0, 0, w, h)
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    #[inline]
    pub const fn width(&self) -> i32 {
        if self.x1 > self.x0 {
            self.x1 - self.x0
        } else {
            0
        }
    }

    #[inline]
    pub const fn height(&self) -> i32 {
        if self.y1 > self.y0 {
            self.y1 - self.y0
        } else {
            0
        }
    }

    #[inline]
    pub fn clamp(self, max_w: i32, max_h: i32) -> Self {
        if self.is_empty() {
            return Self::EMPTY;
        }
        let x0 = self.x0.clamp(0, max_w);
        let y0 = self.y0.clamp(0, max_h);
        let x1 = self.x1.clamp(0, max_w);
        let y1 = self.y1.clamp(0, max_h);
        if x0 >= x1 || y0 >= y1 {
            Self::EMPTY
        } else {
            Self { x0, y0, x1, y1 }
        }
    }

    #[inline]
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    #[inline]
    pub fn intersect(self, other: Self) -> Self {
        if self.is_empty() || other.is_empty() {
            return Self::EMPTY;
        }
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1);
        let y1 = self.y1.min(other.y1);
        if x0 >= x1 || y0 >= y1 {
            Self::EMPTY
        } else {
            Self { x0, y0, x1, y1 }
        }
    }

    #[inline]
    pub fn intersects(&self, x: i32, y: i32, w: i32, h: i32) -> bool {
        if self.is_empty() || w <= 0 || h <= 0 {
            return false;
        }
        self.x0 < x + w && self.x1 > x && self.y0 < y + h && self.y1 > y
    }

    #[inline]
    pub fn expand(self, pad: i32) -> Self {
        if self.is_empty() {
            return Self::EMPTY;
        }
        Self {
            x0: self.x0 - pad,
            y0: self.y0 - pad,
            x1: self.x1 + pad,
            y1: self.y1 + pad,
        }
    }
}
