//! UEFI GOP Linear Framebuffer Console with crisp built-in 8x8 pixel font (scaled 2x -> 16x16 or native 8x12).
//!
//! Renders kernel and userland logs directly onto the linear framebuffer with automatic scrolling.

use alloc::vec;
use alloc::vec::Vec;
use crate::arch::{hw, inb};
use crate::mm::phys_to_virt;
use crate::object::vmo::Vmo;
use crate::sync::SpinLock;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{FramebufferInfo, PixelFormat};

static UI_OWNED: AtomicBool = AtomicBool::new(false);
static SPLASH_ACTIVE: AtomicBool = AtomicBool::new(false);
static VSYNC_ENABLED: AtomicBool = AtomicBool::new(false);
static BRIGHTNESS_PCT: AtomicU8 = AtomicU8::new(100);

const CHAR_W: u32 = 8;
const CHAR_H: u32 = 10;

/// Compact 8x8 ASCII bitmap font (printable ASCII 0x20..=0x7E).
pub fn glyph_8x8(ch: u8) -> [u8; 8] {
    match ch {
        b' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'!' => [0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x18, 0x00],
        b'"' => [0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'#' => [0x6C, 0x6C, 0xFE, 0x6C, 0xFE, 0x6C, 0x6C, 0x00],
        b'$' => [0x18, 0x3E, 0x60, 0x3C, 0x06, 0x7C, 0x18, 0x00],
        b'%' => [0x62, 0x64, 0x08, 0x10, 0x26, 0x46, 0x00, 0x00],
        b'&' => [0x38, 0x6C, 0x38, 0x76, 0xDC, 0xCC, 0x76, 0x00],
        b'\'' => [0x18, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'(' => [0x0C, 0x18, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00],
        b')' => [0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00],
        b'*' => [0x00, 0x66, 0x3C, 0xFF, 0x3C, 0x66, 0x00, 0x00],
        b'+' => [0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00],
        b',' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30],
        b'-' => [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00],
        b'.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00],
        b'/' => [0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x00],
        b'0' => [0x3C, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x3C, 0x00],
        b'1' => [0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00],
        b'2' => [0x3C, 0x66, 0x06, 0x1C, 0x30, 0x60, 0x7E, 0x00],
        b'3' => [0x3C, 0x66, 0x06, 0x1C, 0x06, 0x66, 0x3C, 0x00],
        b'4' => [0x0E, 0x1E, 0x36, 0x66, 0x7F, 0x06, 0x06, 0x00],
        b'5' => [0x7E, 0x60, 0x7C, 0x06, 0x06, 0x66, 0x3C, 0x00],
        b'6' => [0x3C, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x3C, 0x00],
        b'7' => [0x7E, 0x66, 0x0C, 0x18, 0x18, 0x18, 0x18, 0x00],
        b'8' => [0x3C, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x3C, 0x00],
        b'9' => [0x3C, 0x66, 0x66, 0x3E, 0x06, 0x0C, 0x38, 0x00],
        b':' => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00],
        b';' => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x30, 0x00],
        b'<' => [0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x00],
        b'=' => [0x00, 0x00, 0x7E, 0x00, 0x7E, 0x00, 0x00, 0x00],
        b'>' => [0x30, 0x18, 0x0C, 0x06, 0x0C, 0x18, 0x30, 0x00],
        b'?' => [0x3C, 0x66, 0x06, 0x1C, 0x18, 0x00, 0x18, 0x00],
        b'@' => [0x3C, 0x66, 0x6E, 0x6A, 0x6E, 0x60, 0x3C, 0x00],
        b'A' => [0x18, 0x3C, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x00],
        b'B' => [0x7C, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x7C, 0x00],
        b'C' => [0x3C, 0x66, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00],
        b'D' => [0x78, 0x6C, 0x66, 0x66, 0x66, 0x6C, 0x78, 0x00],
        b'E' => [0x7E, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x7E, 0x00],
        b'F' => [0x7E, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x60, 0x00],
        b'G' => [0x3C, 0x66, 0x60, 0x6E, 0x66, 0x66, 0x3E, 0x00],
        b'H' => [0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00],
        b'I' => [0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00],
        b'J' => [0x1E, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C, 0x38, 0x00],
        b'K' => [0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x00],
        b'L' => [0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00],
        b'M' => [0x63, 0x77, 0x7F, 0x6B, 0x63, 0x63, 0x63, 0x00],
        b'N' => [0x66, 0x76, 0x7E, 0x7E, 0x6E, 0x66, 0x66, 0x00],
        b'O' => [0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00],
        b'P' => [0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x00],
        b'Q' => [0x3C, 0x66, 0x66, 0x66, 0x6A, 0x6C, 0x36, 0x00],
        b'R' => [0x7C, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x00],
        b'S' => [0x3C, 0x66, 0x60, 0x3C, 0x06, 0x66, 0x3C, 0x00],
        b'T' => [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        b'U' => [0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00],
        b'V' => [0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00],
        b'W' => [0x63, 0x63, 0x63, 0x6B, 0x7F, 0x77, 0x63, 0x00],
        b'X' => [0x66, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x66, 0x00],
        b'Y' => [0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x00],
        b'Z' => [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x7E, 0x00],
        b'[' => [0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00],
        b'\\' => [0x80, 0x40, 0x20, 0x10, 0x08, 0x04, 0x02, 0x00],
        b']' => [0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00],
        b'^' => [0x18, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x00],
        b'`' => [0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'a' => [0x00, 0x00, 0x3C, 0x06, 0x3E, 0x66, 0x3E, 0x00],
        b'b' => [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x00],
        b'c' => [0x00, 0x00, 0x3C, 0x60, 0x60, 0x60, 0x3C, 0x00],
        b'd' => [0x06, 0x06, 0x3E, 0x66, 0x66, 0x66, 0x3E, 0x00],
        b'e' => [0x00, 0x00, 0x3C, 0x66, 0x7E, 0x60, 0x3C, 0x00],
        b'f' => [0x1C, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x30, 0x00],
        b'g' => [0x00, 0x00, 0x3E, 0x66, 0x66, 0x3E, 0x06, 0x3C],
        b'h' => [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x00],
        b'i' => [0x18, 0x00, 0x38, 0x18, 0x18, 0x18, 0x3C, 0x00],
        b'j' => [0x0C, 0x00, 0x1C, 0x0C, 0x0C, 0x0C, 0x6C, 0x38],
        b'k' => [0x60, 0x60, 0x66, 0x6C, 0x78, 0x6C, 0x66, 0x00],
        b'l' => [0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00],
        b'm' => [0x00, 0x00, 0x76, 0x7F, 0x6B, 0x6B, 0x63, 0x00],
        b'n' => [0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x00],
        b'o' => [0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0x00],
        b'p' => [0x00, 0x00, 0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60],
        b'q' => [0x00, 0x00, 0x3E, 0x66, 0x66, 0x3E, 0x06, 0x06],
        b'r' => [0x00, 0x00, 0x7C, 0x66, 0x60, 0x60, 0x60, 0x00],
        b's' => [0x00, 0x00, 0x3E, 0x60, 0x3C, 0x06, 0x7C, 0x00],
        b't' => [0x30, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x1C, 0x00],
        b'u' => [0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x00],
        b'v' => [0x00, 0x00, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00],
        b'w' => [0x00, 0x00, 0x63, 0x6B, 0x6B, 0x7F, 0x36, 0x00],
        b'x' => [0x00, 0x00, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x00],
        b'y' => [0x00, 0x00, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x3C],
        b'z' => [0x00, 0x00, 0x7E, 0x0C, 0x18, 0x30, 0x7E, 0x00],
        b'{' => [0x0E, 0x18, 0x18, 0x70, 0x18, 0x18, 0x0E, 0x00],
        b'|' => [0x18, 0x18, 0x18, 0x00, 0x18, 0x18, 0x18, 0x00],
        b'}' => [0x70, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x70, 0x00],
        b'~' => [0x32, 0x4C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        _ => [0x7E, 0x42, 0x42, 0x42, 0x42, 0x42, 0x7E, 0x00],
    }
}

struct FramebufferConsole {
    ptr: *mut u32,
    backbuf: Vec<u32>,
    width: u32,
    height: u32,
    stride: u32,
    format: PixelFormat,
    virtio_scanout: bool,
    col: u32,
    row: u32,
    fg: u32,
    bg: u32,
}

unsafe impl Send for FramebufferConsole {}

impl FramebufferConsole {
    const fn empty() -> Self {
        Self {
            ptr: core::ptr::null_mut(),
            backbuf: Vec::new(),
            width: 0,
            height: 0,
            stride: 0,
            format: PixelFormat::Unknown,
            virtio_scanout: false,
            col: 0,
            row: 0,
            fg: 0x00E6_EDF3,
            bg: 0x000D_1117,
        }
    }

    fn encode_rgb(&self, rgb: u32) -> u32 {
        let r = (rgb >> 16) & 0xFF;
        let g = (rgb >> 8) & 0xFF;
        let b = rgb & 0xFF;
        match self.format {
            PixelFormat::Rgbx8888 => (b << 16) | (g << 8) | r,
            _ => (r << 16) | (g << 8) | b,
        }
    }

    fn init(&mut self, fb: &FramebufferInfo) -> bool {
        if fb.phys_base == 0 || fb.width == 0 || fb.height == 0 {
            return false;
        }
        self.ptr = phys_to_virt(fb.phys_base) as *mut u32;
        self.width = fb.width;
        self.height = fb.height;
        self.stride = fb.stride;
        self.format = fb.format;
        self.fg = self.encode_rgb(0x00E6_EDF3);
        self.bg = self.encode_rgb(0x000D_1117);
        self.col = 0;
        self.row = 0;

        // Allocate a cached RAM backbuffer for fast double-buffered rendering & scrolling
        let total_pixels = (self.stride as usize).saturating_mul(self.height as usize);
        if total_pixels > 0 && total_pixels <= 4_194_304 {
            self.backbuf = vec![self.bg; total_pixels];
        }
        self.clear();
        !self.backbuf.is_empty()
    }

    #[inline]
    fn put_pixel(&mut self, x: u32, y: u32, color: u32) {
        let idx = (y * self.stride + x) as usize;
        if !self.backbuf.is_empty() {
            self.backbuf[idx] = color;
        }
        unsafe { core::ptr::write_volatile(self.ptr.add(idx), color) };
    }

    fn flush_all(&self) {
        if self.ptr.is_null() || self.backbuf.is_empty() {
            return;
        }
        unsafe {
            hw::fb_copy_wc(
                self.ptr as *mut u8,
                self.backbuf.as_ptr() as *const u8,
                self.backbuf.len() * 4,
            );
        }
    }

    fn clear(&mut self) {
        if self.ptr.is_null() {
            return;
        }
        if !self.backbuf.is_empty() {
            self.backbuf.fill(self.bg);
            self.flush_all();
        } else {
            for y in 0..self.height {
                let row_off = (y * self.stride) as usize;
                unsafe {
                    hw::fb_fill32_wc(self.ptr.add(row_off), self.bg, self.width as usize);
                }
            }
        }
    }

    fn scroll_up(&mut self) {
        if self.ptr.is_null() || self.height <= CHAR_H {
            return;
        }
        let rows_to_copy = self.height - CHAR_H;
        let shift = (CHAR_H * self.stride) as usize;
        let keep = (rows_to_copy * self.stride) as usize;
        if !self.backbuf.is_empty() {
            // Fast cached RAM shift + single write-only burst blit to VRAM (no slow VRAM reads!)
            self.backbuf.copy_within(shift..shift + keep, 0);
            self.backbuf[keep..].fill(self.bg);
            self.flush_all();
        } else {
            unsafe {
                let src = self.ptr.add(shift);
                core::ptr::copy(src, self.ptr, keep);
                for y in rows_to_copy..self.height {
                    let row_off = (y * self.stride) as usize;
                    for x in 0..self.width {
                        core::ptr::write_volatile(self.ptr.add(row_off + x as usize), self.bg);
                    }
                }
            }
        }
    }

    fn newline(&mut self) {
        self.col = 0;
        let max_rows = (self.height / CHAR_H).saturating_sub(1);
        if self.row >= max_rows {
            self.scroll_up();
        } else {
            self.row += 1;
        }
    }

    fn write_char(&mut self, ch: u8) {
        if self.ptr.is_null() {
            return;
        }
        if ch == b'\n' {
            self.newline();
            return;
        }
        if ch == b'\r' {
            self.col = 0;
            return;
        }
        if ch == 0x08 {
            // Visual Backspace: move cursor left one cell and erase glyph
            if self.col > 0 {
                self.col -= 1;
                let px = self.col * CHAR_W;
                let py = self.row * CHAR_H;
                for gy in 0..CHAR_H {
                    let y = py + gy;
                    if y >= self.height {
                        break;
                    }
                    for gx in 0..CHAR_W {
                        let x = px + gx;
                        if x < self.width {
                            self.put_pixel(x, y, self.bg);
                        }
                    }
                }
            }
            return;
        }
        let max_cols = self.width / CHAR_W;
        if self.col >= max_cols {
            self.newline();
        }

        let px = self.col * CHAR_W;
        let py = self.row * CHAR_H;
        let bitmap = glyph_8x8(ch);
        for gy in 0..8u32 {
            let bits = bitmap[gy as usize];
            let y = py + gy + 1;
            if y >= self.height {
                break;
            }
            for gx in 0..8u32 {
                let x = px + gx;
                if x >= self.width {
                    break;
                }
                let color = if (bits & (0x80 >> gx)) != 0 {
                    self.fg
                } else {
                    self.bg
                };
                self.put_pixel(x, y, color);
            }
        }
        self.col += 1;
    }

    fn write_str(&mut self, s: &str) {
        for b in s.bytes() {
            self.write_char(b);
        }
    }
}

static CONSOLE: SpinLock<FramebufferConsole> = SpinLock::new(FramebufferConsole::empty());

pub fn init(fb: &FramebufferInfo) -> bool {
    CONSOLE.lock().init(fb)
}

pub fn write_str(s: &str) {
    if UI_OWNED.load(Ordering::Relaxed) || SPLASH_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    CONSOLE.lock().write_str(s);
}

pub fn clear() {
    if UI_OWNED.load(Ordering::Relaxed) || SPLASH_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    let mut c = CONSOLE.lock();
    c.col = 0;
    c.row = 0;
    c.clear();
}

pub fn set_splash_mode(enable: bool) {
    SPLASH_ACTIVE.store(enable, Ordering::Release);
}

/// Provide direct mutable access to the kernel's cached RAM framebuffer backbuffer for
/// fast flicker-free bootsplash rendering. Returns `false` if headless or unbuffered.
pub fn with_backbuffer<F>(f: F) -> bool
where
    F: FnOnce(&mut [u32], u32, u32, u32, bool),
{
    let mut c = CONSOLE.lock();
    if c.ptr.is_null() || c.backbuf.is_empty() || c.width == 0 || c.height == 0 {
        return false;
    }
    let w = c.width;
    let h = c.height;
    let stride = c.stride;
    let swap_rb = c.format == PixelFormat::Rgbx8888;
    f(&mut c.backbuf, w, h, stride, swap_rb);
    true
}

/// Upgrade the active framebuffer pointer to a hardware PAT Write-Combining alias or a
/// VirtIO-GPU DMA scanout buffer (zero-copy DMA host scanout).
pub fn upgrade_framebuffer_ptr(wc_ptr: *mut u32, virtio_fb: *mut u32, virtio_w: u32, virtio_h: u32) {
    let mut c = CONSOLE.lock();
    if !virtio_fb.is_null() && virtio_w > 0 && virtio_h > 0 {
        c.ptr = virtio_fb;
        c.width = virtio_w;
        c.height = virtio_h;
        c.stride = virtio_w;
        c.format = PixelFormat::Bgrx8888;
        c.virtio_scanout = true;
        if !c.backbuf.is_empty() {
            let total = (virtio_w as usize).saturating_mul(virtio_h as usize);
            if total > 0 && total <= 4_194_304 && c.backbuf.len() != total {
                c.backbuf = vec![c.bg; total];
            }
        }
    } else if !wc_ptr.is_null() {
        c.ptr = wc_ptr;
    }
}

/// Flush the entire RAM backbuffer to hardware VRAM.
pub fn flush_full() {
    let (virtio, w, h) = {
        let c = CONSOLE.lock();
        c.flush_all();
        (c.virtio_scanout, c.width, c.height)
    };
    if virtio {
        crate::drivers::virtio_gpu::flush_rect(0, 0, w, h);
    }
}

/// Flush only a sub-rectangle `(x, y, w, h)` from the RAM backbuffer to hardware VRAM.
pub fn flush_rect(x: u32, y: u32, w: u32, h: u32) {
    let virtio = {
        let c = CONSOLE.lock();
        if c.ptr.is_null() || c.backbuf.is_empty() || c.width == 0 || c.height == 0 {
            return;
        }
        let x0 = x.min(c.width);
        let y0 = y.min(c.height);
        let cw = w.min(c.width.saturating_sub(x0)) as usize;
        let ch = h.min(c.height.saturating_sub(y0)) as usize;
        if cw == 0 || ch == 0 {
            return;
        }
        let stride = c.stride as usize;
        for row in 0..ch {
            let off = ((y0 as usize + row) * stride) + (x0 as usize);
            if off + cw <= c.backbuf.len() {
                unsafe {
                    hw::fb_copy_wc(
                        c.ptr.add(off) as *mut u8,
                        c.backbuf.as_ptr().add(off) as *const u8,
                        cw * 4,
                    );
                }
            }
        }
        hw::dma_wmb();
        c.virtio_scanout
    };
    if virtio {
        crate::drivers::virtio_gpu::flush_rect(x, y, w, h);
    } else {
        crate::drivers::intel_gpu::flush_plane_mmio();
    }
}

pub fn resolution() -> (u32, u32) {
    let c = CONSOLE.lock();
    (c.width, c.height)
}

/// Hand over exclusive ownership of the GOP linear framebuffer to ZirvUI (or restore kernel fbcon).
pub fn set_ui_takeover(enable: bool) {
    UI_OWNED.store(enable, Ordering::Release);
}

/// Update active framebuffer dimensions after a runtime Bochs VBE Dispi resolution change.
pub fn reconfigure_mode(width: u32, height: u32, stride: u32) {
    let mut c = CONSOLE.lock();
    c.width = width;
    c.height = height;
    c.stride = stride;
    c.col = 0;
    c.row = 0;
    if !c.backbuf.is_empty() {
        let total = (stride as usize).saturating_mul(height as usize);
        if total > 0 && total <= 4_194_304 {
            c.backbuf = vec![c.bg; total];
        }
    }
}

pub fn set_vsync(enable: bool) {
    VSYNC_ENABLED.store(enable, Ordering::Relaxed);
}

pub fn set_brightness(pct: u8) {
    let val = if pct == 0 { 0 } else { pct.clamp(10, 100) };
    BRIGHTNESS_PCT.store(val, Ordering::Relaxed);
}

/// Wait briefly for hardware VGA vertical retrace (port `0x3DA` bit 3) when VSync is enabled.
fn wait_vga_vsync() {
    if !VSYNC_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    // Prefer real Intel Display Engine hardware VBlank frame counter when available
    if crate::drivers::intel_gpu::wait_vblank() {
        return;
    }
    unsafe {
        if inb(0x3DA) == 0xFF {
            return; // No legacy VGA status port on pure UEFI / Intel iGPU hardware
        }
        // Wait for current retrace to end, then wait for start of next vertical blank (bounded)
        let mut g = 0u32;
        while (inb(0x3DA) & 0x08) != 0 && g < 100_000 {
            g += 1;
            core::hint::spin_loop();
        }
        g = 0;
        while (inb(0x3DA) & 0x08) == 0 && g < 100_000 {
            g += 1;
            core::hint::spin_loop();
        }
    }
}

/// Blit a dirty sub-rectangle `(dst_x, dst_y, w, h)` from a Ring-3 `Vmo` ARGB32 surface
/// (`0x00RRGGBB`, row stride `src_stride_px`) directly into the hardware GOP framebuffer.
pub fn present_vmo(
    vmo: &Vmo,
    dst_x: u32,
    dst_y: u32,
    w: u32,
    h: u32,
    src_stride_px: u32,
) -> KResult<()> {
    let c = CONSOLE.lock();
    if c.ptr.is_null() || c.width == 0 || c.height == 0 {
        return Ok(()); // Headless mode: no-op
    }
    let copy_w = w.min(c.width.saturating_sub(dst_x)) as usize;
    let copy_h = h.min(c.height.saturating_sub(dst_y)) as usize;
    if copy_w == 0 || copy_h == 0 {
        return Ok(());
    }

    // Only wait for hardware VSync on full/large frame updates, keeping micro cursor blits instant
    if copy_h >= (c.height as usize / 2) {
        wait_vga_vsync();
    }

    let stride_px = if src_stride_px == 0 { c.width } else { src_stride_px } as usize;
    let max_row_end = (((dst_y as usize + copy_h - 1) * stride_px + (dst_x as usize) + copy_w) * 4) as u64;
    if max_row_end > vmo.size() {
        return Err(Status::OutOfRange);
    }

    let swap_rb = c.format == PixelFormat::Rgbx8888;
    let bright = BRIGHTNESS_PCT.load(Ordering::Relaxed) as u32;
    let scale = (bright * 256) / 100;
    let fb_stride = c.stride as usize;
    let frames = vmo.frames(); // Lock-free direct physical frame table!
    let fast_copy = !swap_rb && bright == 100;

    for row in 0..copy_h {
        let y = dst_y as usize + row;
        let fb_row_ptr = unsafe { c.ptr.add(y * fb_stride + (dst_x as usize)) };
        let src_byte_start = (y * stride_px + (dst_x as usize)) * 4;
        let mut col_bytes = 0usize;
        let row_bytes = copy_w * 4;

        while col_bytes < row_bytes {
            let vmo_off = src_byte_start + col_bytes;
            let page_idx = vmo_off >> 12;
            let page_off = vmo_off & 0xFFF;
            let Some(&phys0) = frames.get(page_idx) else {
                return Err(Status::OutOfRange);
            };
            // Coalesce physically contiguous pages into a single 64-bit burst transfer!
            let mut chunk_bytes = (4096 - page_off).min(row_bytes - col_bytes);
            if fast_copy {
                let mut next_idx = page_idx + 1;
                let mut expected_phys = phys0 + 4096;
                while col_bytes + chunk_bytes < row_bytes {
                    if let Some(&next_p) = frames.get(next_idx) {
                        if next_p == expected_phys {
                            chunk_bytes = (chunk_bytes + 4096).min(row_bytes - col_bytes);
                            next_idx += 1;
                            expected_phys += 4096;
                            continue;
                        }
                    }
                    break;
                }
            }

            let src_ptr = unsafe { (phys_to_virt(phys0) as *const u8).add(page_off) as *const u32 };
            let dst_ptr = unsafe { fb_row_ptr.add(col_bytes >> 2) };
            let pixels = chunk_bytes >> 2;

            if fast_copy {
                // Non-temporal 64-byte MOVNTI + SFENCE Write-Combining VRAM burst transfer
                // (zero XMM clobbering, zero CPU cache pollution on Intel UHD / AMD / GOP VRAM)
                unsafe {
                    hw::fb_copy_wc(dst_ptr as *mut u8, src_ptr as *const u8, chunk_bytes);
                }
            } else {
                for i in 0..pixels {
                    let px = unsafe { *src_ptr.add(i) };
                    let mut r = (px >> 16) & 0xFF;
                    let mut g = (px >> 8) & 0xFF;
                    let mut b = px & 0xFF;
                    if bright < 100 {
                        r = (r * scale) >> 8;
                        g = (g * scale) >> 8;
                        b = (b * scale) >> 8;
                    }
                    let out = if swap_rb {
                        (b << 16) | (g << 8) | r
                    } else {
                        (r << 16) | (g << 8) | b
                    };
                    unsafe { *dst_ptr.add(i) = out };
                }
            }
            col_bytes += chunk_bytes;
        }
    }
    let virtio_scanout = c.virtio_scanout;
    drop(c);
    if virtio_scanout {
        crate::drivers::virtio_gpu::flush_rect(dst_x, dst_y, copy_w as u32, copy_h as u32);
    } else {
        crate::drivers::intel_gpu::flush_plane_mmio();
    }
    Ok(())
}
