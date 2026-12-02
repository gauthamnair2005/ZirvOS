//! PS/2 8042 Keyboard Driver (Set 1 scancodes + extended arrows/modifiers) &
//! Unified Console Input Queue (PS/2 IRQ1 + Serial UART RX).
//!
//! Uses a fixed lock-free-allocation ring buffer (zero heap allocations inside IRQ1).

use crate::arch::{inb, outb};
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::sync::IrqSpinLock;
use zirvos_abi::{KeyCode, KeyEvent};

const PS2_DATA: u16 = 0x60;
const PS2_STATUS: u16 = 0x64;
const PS2_CMD: u16 = 0x64;

const RING_CAP: usize = 256;

const EMPTY_KEY: KeyEvent = KeyEvent {
    code: KeyCode::Char,
    modifiers: 0,
    ascii: 0,
};

struct KeyboardState {
    shift: bool,
    ctrl: bool,
    alt: bool,
    caps_lock: bool,
    extended: bool,
    serial_esc: u8, // 0 = normal, 1 = saw ESC (0x1B), 2 = saw CSI '['
    ring: [KeyEvent; RING_CAP],
    head: usize,
    tail: usize,
    count: usize,
}

impl KeyboardState {
    const fn new() -> Self {
        Self {
            shift: false,
            ctrl: false,
            alt: false,
            caps_lock: false,
            extended: false,
            serial_esc: 0,
            ring: [EMPTY_KEY; RING_CAP],
            head: 0,
            tail: 0,
            count: 0,
        }
    }

    fn modifiers(&self) -> u8 {
        let mut m = 0u8;
        if self.shift {
            m |= KeyEvent::MOD_SHIFT;
        }
        if self.ctrl {
            m |= KeyEvent::MOD_CTRL;
        }
        if self.alt {
            m |= KeyEvent::MOD_ALT;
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
                    self.ctrl = false;
                } else if code == 0x38 {
                    self.alt = false;
                }
                return;
            }
            let key = match code {
                0x1D => {
                    self.ctrl = true;
                    return;
                }
                0x38 => {
                    self.alt = true;
                    return;
                }
                0x48 => KeyCode::Up,
                0x50 => KeyCode::Down,
                0x4B => KeyCode::Left,
                0x4D => KeyCode::Right,
                0x47 => KeyCode::Home,
                0x4F => KeyCode::End,
                0x53 => KeyCode::Delete,
                0x1C => KeyCode::Enter,
                _ => return,
            };
            self.push(KeyEvent {
                code: key,
                modifiers: self.modifiers(),
                ascii: 0,
            });
            return;
        }

        // Modifier keys
        match code {
            0x2A | 0x36 => {
                self.shift = !released;
                return;
            }
            0x1D => {
                self.ctrl = !released;
                return;
            }
            0x38 => {
                self.alt = !released;
                return;
            }
            0x3A => {
                if !released {
                    self.caps_lock = !self.caps_lock;
                }
                return;
            }
            _ => {}
        }

        if released {
            return;
        }

        let mods = self.modifiers();
        match code {
            0x01 => self.push(KeyEvent { code: KeyCode::Escape, modifiers: mods, ascii: 0 }),
            0x0E => self.push(KeyEvent { code: KeyCode::Backspace, modifiers: mods, ascii: 0 }),
            0x0F => self.push(KeyEvent { code: KeyCode::Tab, modifiers: mods, ascii: 0 }),
            0x1C => self.push(KeyEvent { code: KeyCode::Enter, modifiers: mods, ascii: 0 }),
            _ => {
                if let Some(ch) = scancode_to_ascii(code, self.shift, self.caps_lock) {
                    self.push(KeyEvent {
                        code: KeyCode::Char,
                        modifiers: mods,
                        ascii: ch,
                    });
                }
            }
        }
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

static KEYBOARD: IrqSpinLock<KeyboardState> = IrqSpinLock::new(KeyboardState::new());

/// Initialize the 8042 PS/2 keyboard controller (drain stale buffer and enable IRQ1).
pub fn init() {
    unsafe {
        // Drain any pending bytes in the 8042 output buffer
        for _ in 0..32 {
            if (inb(PS2_STATUS) & 0x01) != 0 {
                let _ = inb(PS2_DATA);
            } else {
                break;
            }
        }
        // Enable first PS/2 port
        let _ = wait_input_clear();
        outb(PS2_CMD, 0xAE);
        // Read controller configuration byte
        if wait_input_clear() {
            outb(PS2_CMD, 0x20);
            if wait_output_ready() {
                let mut cfg = inb(PS2_DATA);
                cfg |= 0x01; // Enable IRQ1
                cfg |= 0x40; // Enable Set 1 scancode translation
                if wait_input_clear() {
                    outb(PS2_CMD, 0x60);
                    if wait_input_clear() {
                        outb(PS2_DATA, cfg);
                    }
                }
            }
        }
    }
    drivers::register(DriverInfo {
        name: "ps2-kbd",
        category: "input",
        domain: DriverDomain::InKernel,
        active: true,
    });
}

unsafe fn wait_input_clear() -> bool {
    for _ in 0..10_000 {
        if (inb(PS2_STATUS) & 0x02) == 0 {
            return true;
        }
    }
    false
}

unsafe fn wait_output_ready() -> bool {
    for _ in 0..10_000 {
        if (inb(PS2_STATUS) & 0x01) != 0 {
            return true;
        }
    }
    false
}

/// Invoked from IDT vector 33 (IRQ1 — PS/2 Keyboard).
pub fn handle_irq() {
    let status = unsafe { inb(PS2_STATUS) };
    if (status & 0x01) == 0 || (status & 0x20) != 0 {
        return; // Not a keyboard byte (aux mouse data or empty buffer)
    }
    let sc = unsafe { inb(PS2_DATA) };
    KEYBOARD.lock().decode_scancode(sc);
}

/// Invoked from IDT vector 36 (IRQ4 — COM1 Serial RX).
pub fn handle_serial_irq() {
    while let Some(b) = crate::drivers::serial::try_read_byte() {
        KEYBOARD.lock().feed_serial_byte(b);
    }
}

/// Non-blocking poll for the next `KeyEvent` from either PS/2 IRQ1 or COM1 Serial RX.
pub fn try_read_key() -> Option<KeyEvent> {
    // Drain any incoming serial console bytes into the unified key queue.
    while let Some(b) = crate::drivers::serial::try_read_byte() {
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
