//! Anti-Aliased Typography & Generic Vector Icon Atlases for ZirvFlux.
//!
//! Embeds pre-rasterized 8-bit smooth alpha atlases built from open-source
//! **Inter** (proportional UI), **JetBrains Mono** (monospace), and MIT-licensed
//! generic vector icons (`assets/icons/*.svg`).

pub static FONT_UI_15: &[u8] = include_bytes!("../../../assets/generated/font_ui_15.bin");
pub static FONT_UI_28: &[u8] = include_bytes!("../../../assets/generated/font_ui_28.bin");
pub static FONT_MONO_14: &[u8] = include_bytes!("../../../assets/generated/font_mono_14.bin");

pub static ICONS_28: &[u8] = include_bytes!("../../../assets/generated/icons_28.bin");
pub static ICONS_18: &[u8] = include_bytes!("../../../assets/generated/icons_18.bin");
pub static ICONS_12: &[u8] = include_bytes!("../../../assets/generated/icons_12.bin");

#[derive(Clone, Copy)]
pub struct FontAtlas<'a> {
    data: &'a [u8],
    pub cell_w: usize,
    pub cell_h: usize,
    first_char: usize,
    glyph_count: usize,
}

impl<'a> FontAtlas<'a> {
    pub fn parse(data: &'a [u8]) -> Self {
        let cell_w = u16::from_le_bytes([data[4], data[5]]) as usize;
        let cell_h = u16::from_le_bytes([data[6], data[7]]) as usize;
        let first_char = u16::from_le_bytes([data[8], data[9]]) as usize;
        let glyph_count = u16::from_le_bytes([data[10], data[11]]) as usize;
        Self {
            data,
            cell_w,
            cell_h,
            first_char,
            glyph_count,
        }
    }

    #[inline]
    pub fn advance(&self, ch: u8) -> i32 {
        let idx = (ch as usize).saturating_sub(self.first_char);
        if idx < self.glyph_count {
            self.data[16 + idx] as i32
        } else {
            (self.cell_w / 2).max(4) as i32
        }
    }

    #[inline]
    pub fn glyph_alpha(&self, ch: u8) -> Option<&'a [u8]> {
        let idx = (ch as usize).checked_sub(self.first_char)?;
        if idx >= self.glyph_count {
            return None;
        }
        let stride = self.cell_w * self.cell_h;
        let start = 16 + self.glyph_count + idx * stride;
        let end = start + stride;
        self.data.get(start..end)
    }

    pub fn measure_str(&self, text: &str) -> i32 {
        let mut total = 0i32;
        for b in text.bytes() {
            total += self.advance(b);
        }
        total
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum IconId {
    Launcher = 0,
    Terminal = 1,
    SysMon = 2,
    Hardware = 3,
    Storage = 4,
    Display = 5,
    Power = 6,
    Reboot = 7,
    Close = 8,
    Network = 9,
    Notes = 10,
    Calculator = 11,
    Clock = 12,
    Minimize = 13,
    Games = 14,
}

#[derive(Clone, Copy)]
pub struct IconAtlas<'a> {
    data: &'a [u8],
    pub size: usize,
    count: usize,
}

impl<'a> IconAtlas<'a> {
    pub fn parse(data: &'a [u8]) -> Self {
        let size = u16::from_le_bytes([data[4], data[5]]) as usize;
        let count = u16::from_le_bytes([data[6], data[7]]) as usize;
        Self { data, size, count }
    }

    #[inline]
    pub fn alpha_slice(&self, id: IconId) -> Option<&'a [u8]> {
        let idx = id as usize;
        if idx >= self.count {
            return None;
        }
        let stride = self.size * self.size;
        let start = 8 + idx * stride;
        self.data.get(start..start + stride)
    }
}

pub fn font_ui_15() -> FontAtlas<'static> {
    FontAtlas::parse(FONT_UI_15)
}

pub fn font_ui_28() -> FontAtlas<'static> {
    FontAtlas::parse(FONT_UI_28)
}

pub fn font_mono_14() -> FontAtlas<'static> {
    FontAtlas::parse(FONT_MONO_14)
}

pub fn icons_28() -> IconAtlas<'static> {
    IconAtlas::parse(ICONS_28)
}

pub fn icons_18() -> IconAtlas<'static> {
    IconAtlas::parse(ICONS_18)
}

pub fn icons_12() -> IconAtlas<'static> {
    IconAtlas::parse(ICONS_12)
}
