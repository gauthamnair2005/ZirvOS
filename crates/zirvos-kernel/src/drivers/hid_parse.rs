//! Compact `#![no_std]` HID Report Descriptor Parser.
//!
//! Shared between USB HID (`xhci.rs`) and I2C-HID (`i2c_hid.rs`) so both wired/wireless
//! USB mice (8/12/16-bit, Report-ID, composite dongles) and laptop Precision Touchpads
//! (ELAN, Synaptics, ALPS, Goodix in either Mouse Emulation or PTP Absolute mode)
//! decode with exact bit offsets straight from the device's own HID Report Descriptor.

pub const NO_BIT: u16 = u16::MAX;

#[derive(Clone, Copy, Debug)]
pub struct HidMouseLayout {
    pub valid: bool,
    /// Non-zero when the report starts with a 1-byte Report ID prefix.
    pub report_id: u8,
    /// Bit offsets for Left, Right, Middle buttons (`NO_BIT` if absent).
    pub btn_bits: [u16; 3],
    pub x_bit: u16,
    pub x_size: u8,
    pub x_rel: bool,
    pub x_min: i32,
    pub x_max: i32,
    pub y_bit: u16,
    pub y_size: u8,
    pub y_rel: bool,
    pub y_min: i32,
    pub y_max: i32,
    pub wheel_bit: u16,
    pub wheel_size: u8,
}

impl HidMouseLayout {
    pub const fn empty() -> Self {
        Self {
            valid: false,
            report_id: 0,
            btn_bits: [NO_BIT; 3],
            x_bit: NO_BIT,
            x_size: 0,
            x_rel: true,
            x_min: -127,
            x_max: 127,
            y_bit: NO_BIT,
            y_size: 0,
            y_rel: true,
            y_min: -127,
            y_max: 127,
            wheel_bit: NO_BIT,
            wheel_size: 0,
        }
    }

    /// Standard USB HID Boot Mouse layout: `[buttons(8), dx(8), dy(8), wheel(8)]`.
    pub const fn boot_mouse() -> Self {
        Self {
            valid: true,
            report_id: 0,
            btn_bits: [0, 1, 2],
            x_bit: 8,
            x_size: 8,
            x_rel: true,
            x_min: -127,
            x_max: 127,
            y_bit: 16,
            y_size: 8,
            y_rel: true,
            y_min: -127,
            y_max: 127,
            wheel_bit: 24,
            wheel_size: 8,
        }
    }

    /// Decode a mouse input report (excluding any I2C-HID 2-byte length prefix).
    /// Returns `Some((buttons, dx, dy, wheel, is_abs))`.
    pub fn decode(&self, report: &[u8]) -> Option<(u8, i32, i32, i32, bool)> {
        if !self.valid || self.x_bit == NO_BIT || self.y_bit == NO_BIT {
            return None;
        }
        if self.report_id != 0 {
            if report.is_empty() || report[0] != self.report_id {
                return None;
            }
        }
        let max_bit = (report.len() * 8) as u16;
        if self.x_bit.saturating_add(self.x_size as u16) > max_bit
            || self.y_bit.saturating_add(self.y_size as u16) > max_bit
        {
            return None;
        }

        let mut buttons = 0u8;
        for (i, &bit) in self.btn_bits.iter().enumerate() {
            if bit != NO_BIT && extract_unsigned(report, bit, 1) != 0 {
                buttons |= 1 << i;
            }
        }

        let is_abs = !self.x_rel || !self.y_rel;
        let dx = if self.x_rel || self.x_min < 0 {
            extract_signed(report, self.x_bit, self.x_size)
        } else {
            extract_unsigned(report, self.x_bit, self.x_size) as i32
        };
        let dy = if self.y_rel || self.y_min < 0 {
            extract_signed(report, self.y_bit, self.y_size)
        } else {
            extract_unsigned(report, self.y_bit, self.y_size) as i32
        };
        let wheel = if self.wheel_bit != NO_BIT
            && self.wheel_size > 0
            && self.wheel_bit.saturating_add(self.wheel_size as u16) <= max_bit
        {
            extract_signed(report, self.wheel_bit, self.wheel_size)
        } else {
            0
        };

        Some((buttons, dx, dy, wheel, is_abs))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct HidTouchpadLayout {
    pub valid: bool,
    pub report_id: u8,
    pub tip_bit: u16,
    pub conf_bit: u16,
    pub x_bit: u16,
    pub x_size: u8,
    pub x_min: i32,
    pub x_max: i32,
    pub y_bit: u16,
    pub y_size: u8,
    pub y_min: i32,
    pub y_max: i32,
    pub contact_count_bit: u16,
    pub contact_count_size: u8,
    pub btn_left_bit: u16,
    pub btn_right_bit: u16,
}

impl HidTouchpadLayout {
    pub const fn empty() -> Self {
        Self {
            valid: false,
            report_id: 0,
            tip_bit: NO_BIT,
            conf_bit: NO_BIT,
            x_bit: NO_BIT,
            x_size: 0,
            x_min: 0,
            x_max: 3200,
            y_bit: NO_BIT,
            y_size: 0,
            y_min: 0,
            y_max: 1800,
            contact_count_bit: NO_BIT,
            contact_count_size: 0,
            btn_left_bit: NO_BIT,
            btn_right_bit: NO_BIT,
        }
    }

    /// Decode a Precision Touchpad / Digitizer report (excluding any I2C-HID 2-byte length prefix).
    /// Returns `Some((tip_active, x, y, buttons, contact_count))`.
    pub fn decode(&self, report: &[u8]) -> Option<(bool, i32, i32, u8, u8)> {
        if !self.valid || self.x_bit == NO_BIT || self.y_bit == NO_BIT {
            return None;
        }
        if self.report_id != 0 {
            if report.is_empty() || report[0] != self.report_id {
                return None;
            }
        }
        let max_bit = (report.len() * 8) as u16;
        if self.x_bit.saturating_add(self.x_size as u16) > max_bit
            || self.y_bit.saturating_add(self.y_size as u16) > max_bit
        {
            return None;
        }

        let tip = if self.tip_bit != NO_BIT && self.tip_bit < max_bit {
            extract_unsigned(report, self.tip_bit, 1) != 0
        } else {
            true
        };

        let x = extract_unsigned(report, self.x_bit, self.x_size) as i32;
        let y = extract_unsigned(report, self.y_bit, self.y_size) as i32;

        let mut buttons = 0u8;
        if self.btn_left_bit != NO_BIT
            && self.btn_left_bit < max_bit
            && extract_unsigned(report, self.btn_left_bit, 1) != 0
        {
            buttons |= 1;
        }
        if self.btn_right_bit != NO_BIT
            && self.btn_right_bit < max_bit
            && extract_unsigned(report, self.btn_right_bit, 1) != 0
        {
            buttons |= 2;
        }

        let contacts = if self.contact_count_bit != NO_BIT
            && self.contact_count_size > 0
            && self.contact_count_bit.saturating_add(self.contact_count_size as u16) <= max_bit
        {
            extract_unsigned(report, self.contact_count_bit, self.contact_count_size) as u8
        } else if tip {
            1
        } else {
            0
        };

        Some((tip, x, y, buttons, contacts))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ParsedHidDescriptor {
    pub mouse: HidMouseLayout,
    pub touchpad: HidTouchpadLayout,
    pub has_keyboard: bool,
    pub has_consumer: bool,
    pub consumer_report_id: u8,
    pub uses_report_ids: bool,
    /// Report ID for Digitizer `Input Mode` (Usage Page 0x0D, Usage 0x52) Feature Report, if present.
    pub input_mode_feature_id: Option<u8>,
    /// Report ID for Digitizer `Selective Reporting` (Usage Page 0x0D, Usage 0x55 / 0x57 / 0x58).
    pub selective_report_feature_id: Option<u8>,
}

impl ParsedHidDescriptor {
    pub const fn empty() -> Self {
        Self {
            mouse: HidMouseLayout::empty(),
            touchpad: HidTouchpadLayout::empty(),
            has_keyboard: false,
            has_consumer: false,
            consumer_report_id: 0,
            uses_report_ids: false,
            input_mode_feature_id: None,
            selective_report_feature_id: None,
        }
    }
}

#[derive(Clone, Copy)]
struct GlobalState {
    usage_page: u16,
    log_min: i32,
    log_max: i32,
    report_size: u32,
    report_count: u32,
    report_id: u8,
}

impl GlobalState {
    const fn default() -> Self {
        Self {
            usage_page: 0,
            log_min: 0,
            log_max: 0,
            report_size: 0,
            report_count: 0,
            report_id: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppKind {
    None,
    Mouse,
    Keyboard,
    Touchpad,
    Other,
}

/// Parse a raw HID Report Descriptor byte slice.
pub fn parse_report_descriptor(desc: &[u8]) -> ParsedHidDescriptor {
    let mut out = ParsedHidDescriptor::empty();
    let mut global = GlobalState::default();
    let mut stack = [GlobalState::default(); 8];
    let mut sp = 0usize;

    let mut usages = [0u32; 32];
    let mut usage_count = 0usize;
    let mut usage_min = 0u32;
    let mut usage_max = 0u32;
    let mut has_usage_range = false;

    let mut col_depth = 0u32;
    let mut app_kind = AppKind::None;
    let mut finger_depth: Option<u32> = None;
    let mut finger_count = 0u32;

    // Per-report-ID running bit offset for Input items.
    let mut report_bits: [(u8, u16); 16] = [(0, 0); 16];
    let mut report_bits_used = 0usize;

    let mut i = 0usize;
    while i < desc.len() {
        let prefix = desc[i];
        i += 1;

        if prefix == 0xFE {
            // Long item: [0xFE, data_len, long_tag, data...]
            if i + 2 > desc.len() {
                break;
            }
            let dlen = desc[i] as usize;
            i = i.saturating_add(2 + dlen);
            continue;
        }

        let size_code = prefix & 0x03;
        let size = if size_code == 3 { 4 } else { size_code as usize };
        if i + size > desc.len() {
            break;
        }

        let mut uval = 0u32;
        for b in 0..size {
            uval |= (desc[i + b] as u32) << (b * 8);
        }
        let sval: i32 = match size {
            0 => 0,
            1 => (uval as u8) as i8 as i32,
            2 => (uval as u16) as i16 as i32,
            _ => uval as i32,
        };
        i += size;

        let item_type = (prefix >> 2) & 0x03;
        let tag = (prefix >> 4) & 0x0F;

        match item_type {
            // Global
            1 => match tag {
                0x0 => global.usage_page = uval as u16,
                0x1 => global.log_min = sval,
                0x2 => {
                    // Handle common HID quirk where positive Logical Maximum >= 32768
                    // is encoded in 2 bytes without a leading 0x00 sign byte.
                    global.log_max = if global.log_min >= 0 && sval < 0 && size < 4 {
                        uval as i32
                    } else {
                        sval
                    };
                }
                0x7 => global.report_size = uval,
                0x8 => {
                    global.report_id = uval as u8;
                    if global.report_id != 0 {
                        out.uses_report_ids = true;
                    }
                }
                0x9 => global.report_count = uval,
                0xA => {
                    if sp < stack.len() {
                        stack[sp] = global;
                        sp += 1;
                    }
                }
                0xB => {
                    if sp > 0 {
                        sp -= 1;
                        global = stack[sp];
                    }
                }
                _ => {}
            },

            // Local
            2 => match tag {
                0x0 => {
                    let full = if size == 4 {
                        uval
                    } else {
                        ((global.usage_page as u32) << 16) | (uval & 0xFFFF)
                    };
                    if usage_count < usages.len() {
                        usages[usage_count] = full;
                        usage_count += 1;
                    }
                }
                0x1 => {
                    usage_min = if size == 4 {
                        uval
                    } else {
                        ((global.usage_page as u32) << 16) | (uval & 0xFFFF)
                    };
                    has_usage_range = true;
                }
                0x2 => {
                    usage_max = if size == 4 {
                        uval
                    } else {
                        ((global.usage_page as u32) << 16) | (uval & 0xFFFF)
                    };
                    has_usage_range = true;
                }
                _ => {}
            },

            // Main
            0 => {
                match tag {
                    // Collection
                    0xA => {
                        let first_u = if usage_count > 0 { usages[0] } else { 0 };
                        let up = (first_u >> 16) as u16;
                        let u = (first_u & 0xFFFF) as u16;
                        if col_depth == 0 {
                            app_kind = match (up, u) {
                                (0x01, 0x02) | (0x01, 0x01) => AppKind::Mouse,
                                (0x01, 0x06) => {
                                    out.has_keyboard = true;
                                    AppKind::Keyboard
                                }
                                (0x0D, 0x05) | (0x0D, 0x04) => AppKind::Touchpad,
                                (0x0C, 0x01) => {
                                    out.has_consumer = true;
                                    if global.report_id != 0 {
                                        out.consumer_report_id = global.report_id;
                                    }
                                    AppKind::Other
                                }
                                _ => AppKind::Other,
                            };
                            finger_count = 0;
                            finger_depth = None;
                        } else if app_kind == AppKind::Touchpad && up == 0x0D && u == 0x22 {
                            finger_depth = Some(col_depth);
                        }
                        col_depth += 1;
                    }

                    // End Collection
                    0xC => {
                        col_depth = col_depth.saturating_sub(1);
                        if finger_depth == Some(col_depth) {
                            finger_depth = None;
                            finger_count += 1;
                        }
                        if col_depth == 0 {
                            app_kind = AppKind::None;
                        }
                    }

                    // Input
                    0x8 => {
                        let rid = global.report_id;
                        // Locate or allocate bit offset slot for this report_id.
                        let mut slot_idx = None;
                        for s in 0..report_bits_used {
                            if report_bits[s].0 == rid {
                                slot_idx = Some(s);
                                break;
                            }
                        }
                        let idx = match slot_idx {
                            Some(s) => s,
                            None => {
                                let s = report_bits_used.min(report_bits.len() - 1);
                                // Reserve 8 bits for the Report ID byte itself when report IDs are used.
                                let init_bit = if rid != 0 { 8 } else { 0 };
                                report_bits[s] = (rid, init_bit);
                                if report_bits_used < report_bits.len() {
                                    report_bits_used += 1;
                                }
                                s
                            }
                        };

                        let is_const = (uval & 0x01) != 0;
                        let is_var = (uval & 0x02) != 0;
                        let is_rel = (uval & 0x04) != 0;
                        let rsize = global.report_size.min(32);
                        let rcnt = global.report_count.min(64);
                        let base_bit = report_bits[idx].1;

                        if !is_const && is_var && rsize > 0 {
                            for k in 0..rcnt {
                                let full = if usage_count > 0 {
                                    usages[(k as usize).min(usage_count - 1)]
                                } else if has_usage_range {
                                    usage_min.saturating_add(k).min(usage_max)
                                } else {
                                    0
                                };
                                let up = (full >> 16) as u16;
                                let u = (full & 0xFFFF) as u16;
                                let bit = base_bit.saturating_add((k * rsize) as u16);

                                match app_kind {
                                    AppKind::Mouse => {
                                        if out.mouse.report_id == 0 || out.mouse.report_id == rid {
                                            if up == 0x09 && (1..=3).contains(&u) {
                                                let bi = (u - 1) as usize;
                                                if out.mouse.btn_bits[bi] == NO_BIT {
                                                    out.mouse.btn_bits[bi] = bit;
                                                    out.mouse.report_id = rid;
                                                }
                                            } else if up == 0x01 && u == 0x30 && out.mouse.x_bit == NO_BIT {
                                                out.mouse.x_bit = bit;
                                                out.mouse.x_size = rsize as u8;
                                                out.mouse.x_rel = is_rel;
                                                out.mouse.x_min = global.log_min;
                                                out.mouse.x_max = global.log_max;
                                                out.mouse.report_id = rid;
                                            } else if up == 0x01 && u == 0x31 && out.mouse.y_bit == NO_BIT {
                                                out.mouse.y_bit = bit;
                                                out.mouse.y_size = rsize as u8;
                                                out.mouse.y_rel = is_rel;
                                                out.mouse.y_min = global.log_min;
                                                out.mouse.y_max = global.log_max;
                                                out.mouse.report_id = rid;
                                            } else if up == 0x01 && u == 0x38 && out.mouse.wheel_bit == NO_BIT {
                                                out.mouse.wheel_bit = bit;
                                                out.mouse.wheel_size = rsize as u8;
                                                out.mouse.report_id = rid;
                                            }
                                        }
                                    }
                                    AppKind::Touchpad => {
                                        if out.touchpad.report_id == 0 || out.touchpad.report_id == rid {
                                            if finger_count == 0 {
                                                if up == 0x0D && u == 0x42 && out.touchpad.tip_bit == NO_BIT {
                                                    out.touchpad.tip_bit = bit;
                                                    out.touchpad.report_id = rid;
                                                } else if up == 0x0D && u == 0x47 && out.touchpad.conf_bit == NO_BIT {
                                                    out.touchpad.conf_bit = bit;
                                                    out.touchpad.report_id = rid;
                                                } else if up == 0x01 && u == 0x30 && out.touchpad.x_bit == NO_BIT {
                                                    out.touchpad.x_bit = bit;
                                                    out.touchpad.x_size = rsize as u8;
                                                    out.touchpad.x_min = global.log_min;
                                                    out.touchpad.x_max = if global.log_max > 0 { global.log_max } else { 3200 };
                                                    out.touchpad.report_id = rid;
                                                } else if up == 0x01 && u == 0x31 && out.touchpad.y_bit == NO_BIT {
                                                    out.touchpad.y_bit = bit;
                                                    out.touchpad.y_size = rsize as u8;
                                                    out.touchpad.y_min = global.log_min;
                                                    out.touchpad.y_max = if global.log_max > 0 { global.log_max } else { 1800 };
                                                    out.touchpad.report_id = rid;
                                                }
                                            }
                                            if up == 0x0D && u == 0x54 && out.touchpad.contact_count_bit == NO_BIT {
                                                out.touchpad.contact_count_bit = bit;
                                                out.touchpad.contact_count_size = rsize as u8;
                                                out.touchpad.report_id = rid;
                                            } else if up == 0x09 && u == 0x01 && out.touchpad.btn_left_bit == NO_BIT {
                                                out.touchpad.btn_left_bit = bit;
                                                out.touchpad.report_id = rid;
                                            } else if up == 0x09 && u == 0x02 && out.touchpad.btn_right_bit == NO_BIT {
                                                out.touchpad.btn_right_bit = bit;
                                                out.touchpad.report_id = rid;
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }

                        report_bits[idx].1 = base_bit.saturating_add((global.report_count * global.report_size) as u16);
                    }

                    // Feature (detect Digitizer Input Mode = 0x0D:0x52 & Selective Reporting = 0x0D:0x55/0x57)
                    0xB => {
                        for k in 0..usage_count {
                            if usages[k] == ((0x0Du32 << 16) | 0x52) && out.input_mode_feature_id.is_none() {
                                out.input_mode_feature_id = Some(global.report_id);
                            } else if (usages[k] == ((0x0Du32 << 16) | 0x55)
                                || usages[k] == ((0x0Du32 << 16) | 0x57)
                                || usages[k] == ((0x0Du32 << 16) | 0x58))
                                && out.selective_report_feature_id.is_none()
                            {
                                out.selective_report_feature_id = Some(global.report_id);
                            }
                        }
                    }

                    _ => {}
                }

                // Local items always reset after every Main item.
                usage_count = 0;
                has_usage_range = false;
            }
            _ => {}
        }
    }

    out.mouse.valid = out.mouse.x_bit != NO_BIT && out.mouse.y_bit != NO_BIT;
    out.touchpad.valid = out.touchpad.x_bit != NO_BIT && out.touchpad.y_bit != NO_BIT;
    out
}

/// Extract an unsigned little-endian bitfield (`1..=32` bits) at `bit_offset`.
#[inline]
pub fn extract_unsigned(buf: &[u8], bit_offset: u16, bit_size: u8) -> u32 {
    if bit_size == 0 || bit_size > 32 {
        return 0;
    }
    let mut val = 0u32;
    for b in 0..(bit_size as u16) {
        let pos = bit_offset + b;
        let byte_idx = (pos / 8) as usize;
        let bit_idx = (pos % 8) as u8;
        if byte_idx >= buf.len() {
            break;
        }
        if (buf[byte_idx] & (1u8 << bit_idx)) != 0 {
            val |= 1u32 << b;
        }
    }
    val
}

/// Extract a signed two's-complement little-endian bitfield (`1..=32` bits) at `bit_offset`.
#[inline]
pub fn extract_signed(buf: &[u8], bit_offset: u16, bit_size: u8) -> i32 {
    if bit_size == 0 || bit_size > 32 {
        return 0;
    }
    let u = extract_unsigned(buf, bit_offset, bit_size);
    if bit_size == 32 {
        u as i32
    } else {
        let sign_bit = 1u32 << (bit_size - 1);
        if (u & sign_bit) != 0 {
            let mask = !((1u32 << bit_size) - 1);
            (u | mask) as i32
        } else {
            u as i32
        }
    }
}
