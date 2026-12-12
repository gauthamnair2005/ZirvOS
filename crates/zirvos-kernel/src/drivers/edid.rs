//! VESA EDID 1.4 Monitor Capability & Refresh-Rate (`Hz`) Parser (`drivers/edid.rs`).
//!
//! Extracts physical monitor model name (`0xFC` descriptor), physical size (mm),
//! native resolution, and maximum vertical refresh rate (`60 / 75 / 120 / 144 Hz`)
//! from raw 128-byte EDID blocks (read via Intel GMBUS DDC I2C or GPU firmware).

#![allow(dead_code)]

use alloc::string::String;
use zirvos_abi::DisplayMode;

#[derive(Debug, Clone)]
pub struct ParsedEdid {
    pub monitor_name: String,
    pub width_mm: u16,
    pub height_mm: u16,
    pub native_w: u32,
    pub native_h: u32,
    pub max_hz: u16,
    pub supported_hz: [u16; 6],
    pub supported_hz_count: usize,
}

impl ParsedEdid {
    pub fn fallback(w: u32, h: u32, name: &str) -> Self {
        Self {
            monitor_name: String::from(name),
            width_mm: 344,
            height_mm: 194,
            native_w: w.max(640),
            native_h: h.max(480),
            max_hz: 60,
            supported_hz: [60, 0, 0, 0, 0, 0],
            supported_hz_count: 1,
        }
    }
}

/// Validate and parse a standard 128-byte VESA EDID 1.3/1.4 block.
pub fn parse_edid_128(raw: &[u8]) -> Option<ParsedEdid> {
    if raw.len() < 128 {
        return None;
    }
    const HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
    if raw[0..8] != HEADER {
        return None;
    }
    let checksum: u8 = raw[0..128].iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    if checksum != 0 {
        return None;
    }

    let width_mm = (raw[21] as u16) * 10;
    let height_mm = (raw[22] as u16) * 10;

    let mut native_w = 0u32;
    let mut native_h = 0u32;
    let mut max_hz = 60u16;
    let mut name = String::new();
    let mut hz_list = [0u16; 6];
    let mut hz_n = 0usize;

    let mut push_hz = |hz: u16| {
        if hz < 48 || hz > 360 {
            return;
        }
        if hz > max_hz {
            max_hz = hz;
        }
        if !hz_list[..hz_n].contains(&hz) && hz_n < hz_list.len() {
            hz_list[hz_n] = hz;
            hz_n += 1;
        }
    };

    // Inspect the four 18-byte descriptor blocks at offsets 54, 72, 90, 108
    for idx in 0..4 {
        let off = 54 + idx * 18;
        let d = &raw[off..off + 18];
        let pix_clk_10khz = u16::from_le_bytes([d[0], d[1]]) as u64;
        if pix_clk_10khz != 0 {
            // Detailed Timing Descriptor (DTD)
            let h_active = (d[2] as u32) | (((d[4] >> 4) as u32) << 8);
            let h_blank = (d[3] as u32) | (((d[4] & 0x0F) as u32) << 8);
            let v_active = (d[5] as u32) | (((d[7] >> 4) as u32) << 8);
            let v_blank = (d[6] as u32) | (((d[7] & 0x0F) as u32) << 8);
            let total_px = (h_active + h_blank) as u64 * (v_active + v_blank) as u64;
            if total_px > 0 {
                let hz = ((pix_clk_10khz * 10_000 + total_px / 2) / total_px) as u16;
                push_hz(hz);
            }
            if native_w == 0 && h_active >= 640 && v_active >= 480 {
                native_w = h_active;
                native_h = v_active;
            }
        } else if d[3] == 0xFC {
            // Monitor Name ASCII string (up to 13 chars, terminated by 0x0A)
            let raw_name = &d[5..18];
            let end = raw_name.iter().position(|&b| b == 0x0A || b == 0x00).unwrap_or(raw_name.len());
            if let Ok(s) = core::str::from_utf8(&raw_name[..end]) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    name = String::from(trimmed);
                }
            }
        } else if d[3] == 0xFD {
            // Monitor Range Limits: d[6] = max vertical refresh Hz
            let range_max_hz = d[6] as u16;
            if (60..=360).contains(&range_max_hz) {
                push_hz(range_max_hz);
            }
        }
    }

    if hz_n == 0 {
        hz_list[0] = 60;
        hz_n = 1;
    }
    if name.is_empty() {
        name = String::from("EDID Digital Panel");
    }
    Some(ParsedEdid {
        monitor_name: name,
        width_mm: if width_mm > 0 { width_mm } else { 344 },
        height_mm: if height_mm > 0 { height_mm } else { 194 },
        native_w,
        native_h,
        max_hz,
        supported_hz: hz_list,
        supported_hz_count: hz_n,
    })
}

/// Build an enriched list of display modes combining base resolutions with detected monitor Hz tiers.
pub fn build_modes(native_w: u32, native_h: u32, max_hz: u16) -> [DisplayMode; 12] {
    let mut modes = [DisplayMode::default(); 12];
    let mut n = 0usize;
    let mut add = |w: u32, h: u32, hz: u32| {
        if n >= modes.len() || w == 0 || h == 0 {
            return;
        }
        if modes[..n].iter().any(|m| m.width == w && m.height == h && m.refresh_hz == hz) {
            return;
        }
        modes[n] = DisplayMode {
            width: w,
            height: h,
            bpp: 32,
            refresh_hz: hz,
        };
        n += 1;
    };

    // Native resolution at all supported refresh tiers
    add(native_w, native_h, 60);
    if max_hz >= 75 {
        add(native_w, native_h, 75);
    }
    if max_hz >= 120 {
        add(native_w, native_h, 120);
    }
    if max_hz >= 144 {
        add(native_w, native_h, 144);
    }
    for &(w, h) in &[
        (1920u32, 1080u32),
        (1600, 900),
        (1366, 768),
        (1280, 800),
        (1280, 720),
        (1024, 768),
    ] {
        add(w, h, 60);
    }
    modes
}
