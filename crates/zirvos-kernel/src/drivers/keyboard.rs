//! Unified Keyboard Input Driver:
//! - PS/2 8042 Keyboard (Set 1 scancodes + Hardware `0xED` Caps/Num/Scroll Lock LEDs + Hybrid IRQ1/Polling)
//! - USB xHCI HID Boot Keyboard (`push_hid_boot_report` — full Usage Page `0x07` decoding)
//! - COM1 Serial UART RX (ANSI escape arrow sequences)
//!
//! Uses a fixed zero-allocation ring buffer (safe inside IRQ1 and non-blocking polling).

use crate::arch::{inb, outb, Timeout};
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::sync::IrqSpinLock;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use zirvos_abi::{KeyCode, KeyEvent};

pub const PS2_DATA: u16 = 0x60;
pub const PS2_STATUS: u16 = 0x64;
pub const PS2_CMD: u16 = 0x64;

const RING_CAP: usize = 256;

const EMPTY_KEY: KeyEvent = KeyEvent {
    code: KeyCode::Char,
    modifiers: 0,
    ascii: 0,
};

/// Dedicated short-held lock serializing raw I/O port `0x60`/`0x64` accesses between
/// PS/2 keyboard, PS/2 aux mouse, LED commands, and hybrid polling.
static PS2_IO_LOCK: IrqSpinLock<()> = IrqSpinLock::new(());
static PS2_PRESENT: AtomicBool = AtomicBool::new(false);
static LEDS_DIRTY: AtomicBool = AtomicBool::new(false);
static LED_MASK: AtomicU8 = AtomicU8::new(0);

#[inline]
pub fn ps2_present() -> bool {
    PS2_PRESENT.load(Ordering::Relaxed)
}

struct KeyboardState {
    lshift: bool,
    rshift: bool,
    lctrl: bool,
    rctrl: bool,
    lalt: bool,
    ralt: bool,
    super_down: bool,
    super_combo_used: bool,
    caps_down: bool,
    num_down: bool,
    scroll_down: bool,
    caps_lock: bool,
    num_lock: bool,
    scroll_lock: bool,
    extended: bool,
    pause_skip: u8,
    serial_esc: u8, // 0 = normal, 1 = saw ESC (0x1B), 2 = saw CSI '['
    prev_hid_gui: bool,
    hid_gui_combo_used: bool,
    prev_hid_keys: [u8; 6],
    ring: [KeyEvent; RING_CAP],
    head: usize,
    tail: usize,
    count: usize,
}

impl KeyboardState {
    const fn new() -> Self {
        Self {
            lshift: false,
            rshift: false,
            lctrl: false,
            rctrl: false,
            lalt: false,
            ralt: false,
            super_down: false,
            super_combo_used: false,
            caps_down: false,
            num_down: false,
            scroll_down: false,
            caps_lock: false,
            num_lock: false,
            scroll_lock: false,
            extended: false,
            pause_skip: 0,
            serial_esc: 0,
            prev_hid_gui: false,
            hid_gui_combo_used: false,
            prev_hid_keys: [0; 6],
            ring: [EMPTY_KEY; RING_CAP],
            head: 0,
            tail: 0,
            count: 0,
        }
    }

    #[inline]
    fn shift(&self) -> bool {
        self.lshift || self.rshift
    }

    #[inline]
    fn ctrl(&self) -> bool {
        self.lctrl || self.rctrl
    }

    #[inline]
    fn alt(&self) -> bool {
        self.lalt || self.ralt
    }

    fn sync_led_flags(&self) {
        let mut mask = 0u8;
        if self.scroll_lock {
            mask |= 0x01;
        }
        if self.num_lock {
            mask |= 0x02;
        }
        if self.caps_lock {
            mask |= 0x04;
        }
        LED_MASK.store(mask, Ordering::Relaxed);
        LEDS_DIRTY.store(true, Ordering::Release);
    }

    fn modifiers(&self) -> u8 {
        let mut m = 0u8;
        if self.shift() {
            m |= KeyEvent::MOD_SHIFT;
        }
        if self.ctrl() {
            m |= KeyEvent::MOD_CTRL;
        }
        if self.alt() {
            m |= KeyEvent::MOD_ALT;
        }
        if self.super_down || self.prev_hid_gui {
            m |= KeyEvent::MOD_SUPER;
        }
        m
    }

    fn push(&mut self, ev: KeyEvent) {
        if self.count < RING_CAP {
            self.ring[self.tail] = ev;
            self.tail = (self.tail + 1) % RING_CAP;
            self.count += 1;
        }
    }

    fn pop(&mut self) -> Option<KeyEvent> {
        if self.count == 0 {
            return None;
        }
        let ev = self.ring[self.head];
        self.head = (self.head + 1) % RING_CAP;
        self.count -= 1;
        Some(ev)
    }

    fn decode_scancode(&mut self, sc: u8) {
        // Ignore PS/2 protocol bytes (NEVER filter 0xAA — 0xAA is Set-1 Left Shift release!)
        if matches!(sc, 0x00 | 0xEE | 0xFA | 0xFE | 0xFF) {
            return;
        }
        if self.pause_skip > 0 {
            self.pause_skip -= 1;
            return;
        }
        if sc == 0xE1 {
            self.pause_skip = 2;
            return;
        }
        if sc == 0xE0 {
            self.extended = true;
            return;
        }
        let is_ext = self.extended;
        self.extended = false;

        let released = (sc & 0x80) != 0;
        let code = sc & 0x7F;

        if is_ext {
            if released {
                if code == 0x1D {
                    self.rctrl = false;
                } else if code == 0x38 {
                    self.ralt = false;
                } else if code == 0x5B || code == 0x5C {
                    let was_standalone = self.super_down && !self.super_combo_used;
                    self.super_down = false;
                    self.super_combo_used = false;
                    if was_standalone {
                        self.push(KeyEvent {
                            code: KeyCode::Super,
                            modifiers: self.modifiers(),
                            ascii: 0,
                        });
                    }
                }
                return;
            }
            let key = match code {
                0x1D => {
                    self.rctrl = true;
                    return;
                }
                0x38 => {
                    self.ralt = true;
                    return;
                }
                0x5B | 0x5C => {
                    if !self.super_down {
                        self.super_down = true;
                        self.super_combo_used = false;
                    }
                    return;
                }
                0x35 => {
                    // Extended Numpad '/'
                    if self.super_down {
                        self.super_combo_used = true;
                    }
                    self.push(KeyEvent {
                        code: KeyCode::Char,
                        modifiers: self.modifiers(),
                        ascii: b'/',
                    });
                    return;
                }
                0x48 => KeyCode::Up,
                0x50 => KeyCode::Down,
                0x4B => KeyCode::Left,
                0x4D => KeyCode::Right,
                0x47 => KeyCode::Home,
                0x4F => KeyCode::End,
                0x49 => KeyCode::PageUp,
                0x51 => KeyCode::PageDown,
                0x52 => KeyCode::Insert,
                0x53 => KeyCode::Delete,
                0x37 => KeyCode::PrintScreen,
                0x1C => KeyCode::Enter,
                // OEM Laptop / USB Multimedia & ACPI Function Scancodes (HP, Dell, Lenovo, ASUS, Acer, Generic)
                0x30 => KeyCode::VolumeUp,
                0x2E => KeyCode::VolumeDown,
                0x20 => KeyCode::VolumeMute,
                0x22 => KeyCode::MediaPlayPause,
                0x19 => KeyCode::MediaNext,
                0x10 => KeyCode::MediaPrev,
                0x24 => KeyCode::MediaStop,
                0x6C | 0x21 | 0x05 | 0x4C | 0x17 | 0x5F | 0x0B => KeyCode::BrightnessDown,
                0x65 | 0x1E | 0x06 | 0x54 | 0x12 | 0x63 | 0x0C => KeyCode::BrightnessUp,
                0x6E | 0x2B => KeyCode::KbdBacklight,
                _ => return,
            };
            if self.super_down {
                self.super_combo_used = true;
            }
            self.push(KeyEvent {
                code: key,
                modifiers: self.modifiers(),
                ascii: 0,
            });
            return;
        }

        // Modifier & lock keys (Left/Right tracked separately + repeat guards on locks)
        match code {
            0x2A => {
                self.lshift = !released;
                return;
            }
            0x36 => {
                self.rshift = !released;
                return;
            }
            0x1D => {
                self.lctrl = !released;
                return;
            }
            0x38 => {
                self.lalt = !released;
                return;
            }
            0x3A => {
                if released {
                    self.caps_down = false;
                } else if !self.caps_down {
                    self.caps_down = true;
                    self.caps_lock = !self.caps_lock;
                    self.sync_led_flags();
                }
                return;
            }
            0x45 => {
                if released {
                    self.num_down = false;
                } else if !self.num_down {
                    self.num_down = true;
                    self.num_lock = !self.num_lock;
                    self.sync_led_flags();
                }
                return;
            }
            0x46 => {
                if released {
                    self.scroll_down = false;
                } else if !self.scroll_down {
                    self.scroll_down = true;
                    self.scroll_lock = !self.scroll_lock;
                    self.sync_led_flags();
                }
                return;
            }
            _ => {}
        }

        if released {
            return;
        }

        if self.super_down {
            self.super_combo_used = true;
        }
        let mods = self.modifiers();
        match code {
            0x01 => self.push(KeyEvent { code: KeyCode::Escape, modifiers: mods, ascii: 0 }),
            0x0E => self.push(KeyEvent { code: KeyCode::Backspace, modifiers: mods, ascii: 0 }),
            0x0F => self.push(KeyEvent { code: KeyCode::Tab, modifiers: mods, ascii: 0 }),
            0x1C => self.push(KeyEvent { code: KeyCode::Enter, modifiers: mods, ascii: 0 }),
            // Function row F1..F12 (HP/Dell/Lenovo & standard AT Set-1)
            0x3B => self.push(KeyEvent { code: KeyCode::F1, modifiers: mods, ascii: 0 }),
            0x3C => self.push(KeyEvent { code: KeyCode::F2, modifiers: mods, ascii: 0 }),
            0x3D => self.push(KeyEvent { code: KeyCode::F3, modifiers: mods, ascii: 0 }),
            0x3E => self.push(KeyEvent { code: KeyCode::F4, modifiers: mods, ascii: 0 }),
            0x3F => self.push(KeyEvent { code: KeyCode::F5, modifiers: mods, ascii: 0 }),
            0x40 => self.push(KeyEvent { code: KeyCode::F6, modifiers: mods, ascii: 0 }),
            0x41 => self.push(KeyEvent { code: KeyCode::F7, modifiers: mods, ascii: 0 }),
            0x42 => self.push(KeyEvent { code: KeyCode::F8, modifiers: mods, ascii: 0 }),
            0x43 => self.push(KeyEvent { code: KeyCode::F9, modifiers: mods, ascii: 0 }),
            0x44 => self.push(KeyEvent { code: KeyCode::F10, modifiers: mods, ascii: 0 }),
            0x57 => self.push(KeyEvent { code: KeyCode::F11, modifiers: mods, ascii: 0 }),
            0x58 => self.push(KeyEvent { code: KeyCode::F12, modifiers: mods, ascii: 0 }),
            // Numpad cluster (0x47..=0x53): emits digits when NumLock ON, nav keys when NumLock OFF
            0x4A => self.push(KeyEvent { code: KeyCode::Char, modifiers: mods, ascii: b'-' }),
            0x4E => self.push(KeyEvent { code: KeyCode::Char, modifiers: mods, ascii: b'+' }),
            0x47..=0x53 => {
                if self.num_lock && !self.shift() {
                    let ch = match code {
                        0x47 => Some(b'7'),
                        0x48 => Some(b'8'),
                        0x49 => Some(b'9'),
                        0x4B => Some(b'4'),
                        0x4C => Some(b'5'),
                        0x4D => Some(b'6'),
                        0x4F => Some(b'1'),
                        0x50 => Some(b'2'),
                        0x51 => Some(b'3'),
                        0x52 => Some(b'0'),
                        0x53 => Some(b'.'),
                        _ => None,
                    };
                    if let Some(ascii) = ch {
                        self.push(KeyEvent { code: KeyCode::Char, modifiers: mods, ascii });
                    }
                } else {
                    let nav = match code {
                        0x47 => Some(KeyCode::Home),
                        0x48 => Some(KeyCode::Up),
                        0x4B => Some(KeyCode::Left),
                        0x4D => Some(KeyCode::Right),
                        0x4F => Some(KeyCode::End),
                        0x50 => Some(KeyCode::Down),
                        0x53 => Some(KeyCode::Delete),
                        _ => None,
                    };
                    if let Some(kc) = nav {
                        self.push(KeyEvent { code: kc, modifiers: mods, ascii: 0 });
                    }
                }
            }
            // ISO 102nd key (`\` / `|` on UK/EU/India laptops)
            0x56 => self.push(KeyEvent {
                code: KeyCode::Char,
                modifiers: mods,
                ascii: if self.shift() { b'|' } else { b'\\' },
            }),
            _ => {
                if let Some(ch) = scancode_to_ascii(code, self.shift(), self.caps_lock) {
                    self.push(KeyEvent {
                        code: KeyCode::Char,
                        modifiers: mods,
                        ascii: ch,
                    });
                }
            }
        }
    }

    fn decode_hid_boot_report(&mut self, report: &[u8; 8]) {
        let mod_byte = report[0];
        self.lctrl = (mod_byte & 0x01) != 0;
        self.lshift = (mod_byte & 0x02) != 0;
        self.lalt = (mod_byte & 0x04) != 0;
        self.rctrl = (mod_byte & 0x10) != 0;
        self.rshift = (mod_byte & 0x20) != 0;
        self.ralt = (mod_byte & 0x40) != 0;
        let shift = self.shift();
        let gui = (mod_byte & 0x88) != 0; // Bit 3 = Left GUI (Super), Bit 7 = Right GUI (Super)

        if !gui && self.prev_hid_gui && !self.hid_gui_combo_used {
            self.prev_hid_gui = false;
            self.push(KeyEvent {
                code: KeyCode::Super,
                modifiers: self.modifiers(),
                ascii: 0,
            });
        } else {
            if gui && !self.prev_hid_gui {
                self.hid_gui_combo_used = false;
            }
            self.prev_hid_gui = gui;
        }
        let mods = self.modifiers();
        let keys = &report[2..8];

        // Ignore rollover error reports (all 0x01)
        if keys[0] == 0x01 {
            return;
        }

        for &usage in keys {
            if usage == 0 {
                continue;
            }
            // Emit key-down events only on newly pressed keys (not present in previous report)
            if self.prev_hid_keys.contains(&usage) {
                continue;
            }
            if gui {
                self.hid_gui_combo_used = true;
            }
            match usage {
                0x39 => {
                    self.caps_lock = !self.caps_lock;
                    self.sync_led_flags();
                }
                0x53 => {
                    self.num_lock = !self.num_lock;
                    self.sync_led_flags();
                }
                0x47 => {
                    self.scroll_lock = !self.scroll_lock;
                    self.sync_led_flags();
                }
                0x28 | 0x58 => self.push(KeyEvent { code: KeyCode::Enter, modifiers: mods, ascii: 0 }),
                0x29 => self.push(KeyEvent { code: KeyCode::Escape, modifiers: mods, ascii: 0 }),
                0x2A => self.push(KeyEvent { code: KeyCode::Backspace, modifiers: mods, ascii: 0 }),
                0x2B => self.push(KeyEvent { code: KeyCode::Tab, modifiers: mods, ascii: 0 }),
                0x3A => self.push(KeyEvent { code: KeyCode::F1, modifiers: mods, ascii: 0 }),
                0x3B => self.push(KeyEvent { code: KeyCode::F2, modifiers: mods, ascii: 0 }),
                0x3C => self.push(KeyEvent { code: KeyCode::F3, modifiers: mods, ascii: 0 }),
                0x3D => self.push(KeyEvent { code: KeyCode::F4, modifiers: mods, ascii: 0 }),
                0x3E => self.push(KeyEvent { code: KeyCode::F5, modifiers: mods, ascii: 0 }),
                0x3F => self.push(KeyEvent { code: KeyCode::F6, modifiers: mods, ascii: 0 }),
                0x40 => self.push(KeyEvent { code: KeyCode::F7, modifiers: mods, ascii: 0 }),
                0x41 => self.push(KeyEvent { code: KeyCode::F8, modifiers: mods, ascii: 0 }),
                0x42 => self.push(KeyEvent { code: KeyCode::F9, modifiers: mods, ascii: 0 }),
                0x43 => self.push(KeyEvent { code: KeyCode::F10, modifiers: mods, ascii: 0 }),
                0x44 => self.push(KeyEvent { code: KeyCode::F11, modifiers: mods, ascii: 0 }),
                0x45 => self.push(KeyEvent { code: KeyCode::F12, modifiers: mods, ascii: 0 }),
                0x46 => self.push(KeyEvent { code: KeyCode::PrintScreen, modifiers: mods, ascii: 0 }),
                0x49 => self.push(KeyEvent { code: KeyCode::Insert, modifiers: mods, ascii: 0 }),
                0x4A => self.push(KeyEvent { code: KeyCode::Home, modifiers: mods, ascii: 0 }),
                0x4B => self.push(KeyEvent { code: KeyCode::PageUp, modifiers: mods, ascii: 0 }),
                0x4C => self.push(KeyEvent { code: KeyCode::Delete, modifiers: mods, ascii: 0 }),
                0x4D => self.push(KeyEvent { code: KeyCode::End, modifiers: mods, ascii: 0 }),
                0x4E => self.push(KeyEvent { code: KeyCode::PageDown, modifiers: mods, ascii: 0 }),
                0x4F => self.push(KeyEvent { code: KeyCode::Right, modifiers: mods, ascii: 0 }),
                0x50 => self.push(KeyEvent { code: KeyCode::Left, modifiers: mods, ascii: 0 }),
                0x51 => self.push(KeyEvent { code: KeyCode::Down, modifiers: mods, ascii: 0 }),
                0x52 => self.push(KeyEvent { code: KeyCode::Up, modifiers: mods, ascii: 0 }),
                0x7F => self.push(KeyEvent { code: KeyCode::VolumeMute, modifiers: mods, ascii: 0 }),
                0x80 => self.push(KeyEvent { code: KeyCode::VolumeUp, modifiers: mods, ascii: 0 }),
                0x81 => self.push(KeyEvent { code: KeyCode::VolumeDown, modifiers: mods, ascii: 0 }),
                _ => {
                    if let Some(ch) = hid_usage_to_ascii(usage, shift, self.caps_lock) {
                        self.push(KeyEvent {
                            code: KeyCode::Char,
                            modifiers: mods,
                            ascii: ch,
                        });
                    }
                }
            }
        }

        self.prev_hid_keys.copy_from_slice(keys);
    }

    fn feed_serial_byte(&mut self, b: u8) {
        match self.serial_esc {
            1 => {
                if b == b'[' {
                    self.serial_esc = 2;
                    return;
                }
                self.serial_esc = 0;
                self.push(KeyEvent {
                    code: KeyCode::Escape,
                    modifiers: 0,
                    ascii: 0,
                });
            }
            2 => {
                self.serial_esc = 0;
                let code = match b {
                    b'A' => KeyCode::Up,
                    b'B' => KeyCode::Down,
                    b'C' => KeyCode::Right,
                    b'D' => KeyCode::Left,
                    b'H' => KeyCode::Home,
                    b'F' => KeyCode::End,
                    _ => return,
                };
                self.push(KeyEvent {
                    code,
                    modifiers: 0,
                    ascii: 0,
                });
                return;
            }
            _ => {}
        }

        match b {
            0x1B => self.serial_esc = 1,
            b'\r' | b'\n' => self.push(KeyEvent {
                code: KeyCode::Enter,
                modifiers: 0,
                ascii: 0,
            }),
            0x08 | 0x7F => self.push(KeyEvent {
                code: KeyCode::Backspace,
                modifiers: 0,
                ascii: 0,
            }),
            b'\t' => self.push(KeyEvent {
                code: KeyCode::Tab,
                modifiers: 0,
                ascii: 0,
            }),
            0x03 => self.push(KeyEvent {
                code: KeyCode::Char,
                modifiers: KeyEvent::MOD_CTRL,
                ascii: b'c',
            }),
            0x0C => self.push(KeyEvent {
                code: KeyCode::Char,
                modifiers: KeyEvent::MOD_CTRL,
                ascii: b'l',
            }),
            0x20..=0x7E => self.push(KeyEvent {
                code: KeyCode::Char,
                modifiers: 0,
                ascii: b,
            }),
            _ => {}
        }
    }
}

fn scancode_to_ascii(code: u8, shift: bool, caps: bool) -> Option<u8> {
    const NORMAL: [u8; 58] = [
        0, 0, b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0', b'-', b'=', 0, 0,
        b'q', b'w', b'e', b'r', b't', b'y', b'u', b'i', b'o', b'p', b'[', b']', 0, 0, b'a', b's',
        b'd', b'f', b'g', b'h', b'j', b'k', b'l', b';', b'\'', b'`', 0, b'\\', b'z', b'x', b'c',
        b'v', b'b', b'n', b'm', b',', b'.', b'/', 0, b'*', 0, b' ',
    ];
    const SHIFTED: [u8; 58] = [
        0, 0, b'!', b'@', b'#', b'$', b'%', b'^', b'&', b'*', b'(', b')', b'_', b'+', 0, 0,
        b'Q', b'W', b'E', b'R', b'T', b'Y', b'U', b'I', b'O', b'P', b'{', b'}', 0, 0, b'A', b'S',
        b'D', b'F', b'G', b'H', b'J', b'K', b'L', b':', b'"', b'~', 0, b'|', b'Z', b'X', b'C',
        b'V', b'B', b'N', b'M', b'<', b'>', b'?', 0, b'*', 0, b' ',
    ];

    if (code as usize) >= NORMAL.len() {
        return None;
    }
    let base = NORMAL[code as usize];
    if base == 0 {
        return None;
    }
    if base.is_ascii_lowercase() {
        if shift ^ caps {
            Some(base.to_ascii_uppercase())
        } else {
            Some(base)
        }
    } else if shift {
        Some(SHIFTED[code as usize])
    } else {
        Some(base)
    }
}

fn hid_usage_to_ascii(usage: u8, shift: bool, caps: bool) -> Option<u8> {
    if (0x04..=0x1D).contains(&usage) {
        let lower = b'a' + (usage - 0x04);
        return Some(if shift ^ caps {
            lower.to_ascii_uppercase()
        } else {
            lower
        });
    }
    let (norm, sh) = match usage {
        0x1E => (b'1', b'!'),
        0x1F => (b'2', b'@'),
        0x20 => (b'3', b'#'),
        0x21 => (b'4', b'$'),
        0x22 => (b'5', b'%'),
        0x23 => (b'6', b'^'),
        0x24 => (b'7', b'&'),
        0x25 => (b'8', b'*'),
        0x26 => (b'9', b'('),
        0x27 => (b'0', b')'),
        0x2C => (b' ', b' '),
        0x2D => (b'-', b'_'),
        0x2E => (b'=', b'+'),
        0x2F => (b'[', b'{'),
        0x30 => (b']', b'}'),
        0x31 | 0x32 => (b'\\', b'|'),
        0x33 => (b';', b':'),
        0x34 => (b'\'', b'"'),
        0x35 => (b'`', b'~'),
        0x36 => (b',', b'<'),
        0x37 => (b'.', b'>'),
        0x38 => (b'/', b'?'),
        0x54 => (b'/', b'/'),
        0x55 => (b'*', b'*'),
        0x56 => (b'-', b'-'),
        0x57 => (b'+', b'+'),
        0x59 => (b'1', b'1'),
        0x5A => (b'2', b'2'),
        0x5B => (b'3', b'3'),
        0x5C => (b'4', b'4'),
        0x5D => (b'5', b'5'),
        0x5E => (b'6', b'6'),
        0x5F => (b'7', b'7'),
        0x60 => (b'8', b'8'),
        0x61 => (b'9', b'9'),
        0x62 => (b'0', b'0'),
        0x63 => (b'.', b'.'),
        _ => return None,
    };
    Some(if shift { sh } else { norm })
}

static KEYBOARD: IrqSpinLock<KeyboardState> = IrqSpinLock::new(KeyboardState::new());

unsafe fn wait_input_clear() -> bool {
    let dl = Timeout::from_ms(15);
    while !dl.expired() {
        let st = inb(PS2_STATUS);
        if st == 0xFF {
            return false;
        }
        if (st & 0x02) == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

unsafe fn wait_output_ready() -> bool {
    let dl = Timeout::from_ms(15);
    while !dl.expired() {
        let st = inb(PS2_STATUS);
        if st == 0xFF {
            return false;
        }
        if (st & 0x01) != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Send a byte directly to the PS/2 Port 1 keyboard and wait briefly for ACK (`0xFA`).
unsafe fn kbd_send_cmd(byte: u8) -> Option<u8> {
    if !wait_input_clear() {
        return None;
    }
    outb(PS2_DATA, byte);
    let dl = Timeout::from_ms(20);
    while !dl.expired() {
        let st = inb(PS2_STATUS);
        if st == 0xFF {
            return None;
        }
        if (st & 0x01) != 0 && (st & 0x20) == 0 {
            return Some(inb(PS2_DATA));
        }
        core::hint::spin_loop();
    }
    None
}

/// Drain any stale bytes sitting in the 8042 output buffer (essential right before `sti`
/// on real hardware so edge-triggered IRQ1/IRQ12 are never wedged by a buffered byte!).
pub fn drain_ps2() {
    if !PS2_PRESENT.load(Ordering::Relaxed) {
        return;
    }
    let _guard = PS2_IO_LOCK.lock();
    unsafe {
        for _ in 0..64 {
            let st = inb(PS2_STATUS);
            if st == 0xFF || (st & 0x01) == 0 {
                break;
            }
            let _ = inb(PS2_DATA);
        }
    }
}

/// Initialize the 8042 PS/2 keyboard controller cleanly for real bare-metal laptops & QEMU.
pub fn init() {
    let present = unsafe {
        let _guard = PS2_IO_LOCK.lock();
        let initial_st = inb(PS2_STATUS);
        if initial_st == 0xFF {
            false
        } else {
            // 1. Drain any stale bytes left by UEFI firmware
            for _ in 0..64 {
                let st = inb(PS2_STATUS);
                if st == 0xFF || (st & 0x01) == 0 {
                    break;
                }
                let _ = inb(PS2_DATA);
            }

            // 2. Enable Port 1 on the 8042 controller
            if wait_input_clear() {
                outb(PS2_CMD, 0xAE);
            }

            // 3. Read & patch 8042 Controller Configuration Byte:
            //    - Bit 0 = 1: Enable Port 1 IRQ1
            //    - Bit 4 = 0: ENABLE Port 1 Clock (critical on HP/InsydeH2O UEFI laptops!)
            //    - Bit 6 = 1: Enable Set 1 scancode translation
            if wait_input_clear() {
                outb(PS2_CMD, 0x20);
                if wait_output_ready() {
                    let mut cfg = inb(PS2_DATA);
                    cfg |= 0x01;  // Enable IRQ1
                    cfg |= 0x40;  // Enable Set 1 translation
                    cfg &= !0x10; // Clear Port 1 clock disable
                    if wait_input_clear() {
                        outb(PS2_CMD, 0x60);
                        if wait_input_clear() {
                            outb(PS2_DATA, cfg);
                        }
                    }
                }
            }

            // 4. Send 0xF4 (Enable Scanning) to Port 1 keyboard so real laptop EC keyboards start sending scancodes
            let _ = kbd_send_cmd(0xF4);

            // 5. Reset hardware LEDs (Caps/Num/Scroll = off) via 0xED
            if kbd_send_cmd(0xED) == Some(0xFA) {
                let _ = kbd_send_cmd(0x00);
            }

            // 6. Drain any trailing ACK bytes
            for _ in 0..16 {
                let st = inb(PS2_STATUS);
                if st == 0xFF || (st & 0x01) == 0 {
                    break;
                }
                let _ = inb(PS2_DATA);
            }
            true
        }
    };

    PS2_PRESENT.store(present, Ordering::SeqCst);
    drivers::register(DriverInfo {
        name: "ps2-kbd",
        category: "input",
        domain: DriverDomain::InKernel,
        active: present,
    });
}

/// Non-blocking hybrid poll of the 8042 output buffer for BOTH keyboard and mouse bytes.
/// Guarantees PS/2 input works even if an OEM laptop ACPI/IOAPIC drops or masks edge IRQ1/IRQ12,
/// and prevents the 8042 buffer from ever wedging on a missed interrupt edge.
pub fn poll_ps2() {
    if !PS2_PRESENT.load(Ordering::Relaxed) {
        return;
    }

    let mut batch = [(false, 0u8); 32];
    let mut n = 0usize;
    {
        let Some(_guard) = PS2_IO_LOCK.try_lock() else {
            return;
        };
        unsafe {
            while n < batch.len() {
                let st = inb(PS2_STATUS);
                if st == 0xFF || (st & 0x01) == 0 {
                    break;
                }
                let is_aux = (st & 0x20) != 0;
                let byte = inb(PS2_DATA);
                batch[n] = (is_aux, byte);
                n += 1;
            }
        }
    }

    if n > 0 {
        for &(is_aux, byte) in &batch[..n] {
            if is_aux {
                crate::drivers::mouse::feed_ps2_byte(byte);
            } else {
                KEYBOARD.lock().decode_scancode(byte);
            }
        }
    }
}

/// Flush pending Caps/Num/Scroll Lock LED changes to PS/2 (`0xED`) and USB HID keyboards.
/// Safe to invoke from non-IRQ poll paths (`try_read_key`).
fn flush_hardware_leds() {
    if !LEDS_DIRTY.swap(false, Ordering::AcqRel) {
        return;
    }
    let mask = LED_MASK.load(Ordering::Relaxed);

    if PS2_PRESENT.load(Ordering::Relaxed) {
        let mut stray = [(false, 0u8); 16];
        let mut stray_n = 0usize;
        {
            let _guard = PS2_IO_LOCK.lock();
            unsafe {
                // Save any unread user bytes before sending 0xED so we never lose a keystroke
                while stray_n < stray.len() {
                    let st = inb(PS2_STATUS);
                    if st == 0xFF || (st & 0x01) == 0 {
                        break;
                    }
                    stray[stray_n] = ((st & 0x20) != 0, inb(PS2_DATA));
                    stray_n += 1;
                }
                if kbd_send_cmd(0xED) == Some(0xFA) {
                    let _ = kbd_send_cmd(mask & 0x07);
                }
            }
        }
        for &(is_aux, byte) in &stray[..stray_n] {
            if is_aux {
                crate::drivers::mouse::feed_ps2_byte(byte);
            } else {
                KEYBOARD.lock().decode_scancode(byte);
            }
        }
    }

    crate::drivers::xhci::set_keyboard_leds(mask);
}

/// Invoked from IDT vector 33 (IRQ1 — PS/2 Keyboard).
pub fn handle_irq() {
    poll_ps2();
}

/// Invoked from IDT vector 36 (IRQ4 — COM1 Serial RX).
pub fn handle_serial_irq() {
    for _ in 0..32 {
        let Some(b) = crate::drivers::serial::try_read_byte() else {
            break;
        };
        KEYBOARD.lock().feed_serial_byte(b);
    }
}

/// Inject an 8-byte USB HID Boot Protocol Keyboard report from `drivers::xhci`.
pub fn push_hid_boot_report(report: &[u8; 8]) {
    KEYBOARD.lock().decode_hid_boot_report(report);
}

/// Inject a USB HID Consumer Control usage (`Usage Page 0x0C` media/brightness keys) from `drivers::xhci`.
pub fn push_hid_consumer_usage(usage: u16) {
    let code = match usage {
        0x00E9 => KeyCode::VolumeUp,
        0x00EA => KeyCode::VolumeDown,
        0x00E2 => KeyCode::VolumeMute,
        0x006F => KeyCode::BrightnessUp,
        0x0070 => KeyCode::BrightnessDown,
        0x00CD => KeyCode::MediaPlayPause,
        0x00B5 => KeyCode::MediaNext,
        0x00B6 => KeyCode::MediaPrev,
        0x00B7 => KeyCode::MediaStop,
        _ => return,
    };
    let mut k = KEYBOARD.lock();
    let mods = k.modifiers();
    k.push(KeyEvent { code, modifiers: mods, ascii: 0 });
}

/// Non-blocking poll for the next `KeyEvent` from PS/2 (IRQ1 + hybrid poll), USB xHCI HID, or COM1 Serial.
pub fn try_read_key() -> Option<KeyEvent> {
    poll_ps2();
    crate::drivers::xhci::poll();
    flush_hardware_leds();
    for _ in 0..32 {
        let Some(b) = crate::drivers::serial::try_read_byte() else {
            break;
        };
        KEYBOARD.lock().feed_serial_byte(b);
    }
    KEYBOARD.lock().pop()
}

/// Read the next `KeyEvent` (blocking cooperatively via scheduler yield if `blocking == true`).
pub fn read_key(blocking: bool) -> Option<KeyEvent> {
    loop {
        if let Some(ev) = try_read_key() {
            return Some(ev);
        }
        if !blocking {
            return None;
        }
        crate::sched::yield_now();
    }
}

/// Acquire raw 8042 port lock safely for `drivers::mouse::init()` aux probing.
pub(crate) fn with_ps2_io_lock<R, F: FnOnce() -> R>(f: F) -> R {
    let _guard = PS2_IO_LOCK.lock();
    f()
}
