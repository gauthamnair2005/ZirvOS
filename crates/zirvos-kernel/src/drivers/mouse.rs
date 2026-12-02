//! Unified Pointer Driver: VirtIO-Tablet (Seamless Ungrabbed Absolute Mode) +
//! PS/2 8042 IntelliMouse (IRQ12 with Scroll Wheel & Relative Fallback).
//!
//! When `virtio-tablet-pci` is present, pointer coordinates are 1:1 absolute and
//! never trap the host cursor inside QEMU; otherwise falls back cleanly to PS/2 IntelliMouse.

use crate::arch::{inb, outb};
use crate::drivers::{self, virtio_input, DriverDomain, DriverInfo};
use crate::sync::IrqSpinLock;
use zirvos_abi::MouseState;

const PS2_DATA: u16 = 0x60;
const PS2_STATUS: u16 = 0x64;
const PS2_CMD: u16 = 0x64;

struct MouseInner {
    cycle: u8,
    packet_len: u8, // 3 (standard PS/2) or 4 (IntelliMouse scroll wheel)
    packet: [u8; 4],
    x: i32,
    y: i32,
    dx_accum: i32,
    dy_accum: i32,
    scroll_accum: i32,
    buttons: u8,
    moved: bool,
    has_wheel: bool,
    max_x: i32,
    max_y: i32,
}

impl MouseInner {
    const fn new() -> Self {
        Self {
            cycle: 0,
            packet_len: 3,
            packet: [0; 4],
            x: 320,
            y: 240,
            dx_accum: 0,
            dy_accum: 0,
            scroll_accum: 0,
            buttons: 0,
            moved: false,
            has_wheel: false,
            max_x: 1280,
            max_y: 800,
        }
    }

    fn feed_byte(&mut self, b: u8) {
        if self.cycle == 0 {
            if (b & 0x08) == 0 {
                return; // Re-sync on bit 3 == 1
            }
            self.packet[0] = b;
            self.cycle = 1;
            return;
        }
        let idx = self.cycle as usize;
        if idx < 4 {
            self.packet[idx] = b;
        }
        self.cycle += 1;

        if self.cycle >= self.packet_len {
            self.cycle = 0;
            let flags = self.packet[0];
            if (flags & 0xC0) != 0 {
                return; // Overflow packet
            }
            let dx = self.packet[1] as i8 as i32;
            let dy = -(self.packet[2] as i8 as i32);
            let dz = if self.packet_len == 4 {
                -(self.packet[3] as i8 as i32) // PS/2 wheel: negative = scroll up
            } else {
                0
            };

            self.buttons = flags & 0x07;
            self.x = (self.x + dx).clamp(0, (self.max_x - 1).max(0));
            self.y = (self.y + dy).clamp(0, (self.max_y - 1).max(0));
            self.dx_accum += dx;
            self.dy_accum += dy;
            self.scroll_accum += dz;
            self.moved = true;
        }
    }
}

static MOUSE: IrqSpinLock<MouseInner> = IrqSpinLock::new(MouseInner::new());

unsafe fn wait_write() {
    for _ in 0..50_000 {
        if (inb(PS2_STATUS) & 0x02) == 0 {
            return;
        }
    }
}

unsafe fn wait_read() -> bool {
    for _ in 0..50_000 {
        if (inb(PS2_STATUS) & 0x01) != 0 {
            return true;
        }
    }
    false
}

unsafe fn mouse_cmd(cmd: u8) -> u8 {
    wait_write();
    outb(PS2_CMD, 0xD4);
    wait_write();
    outb(PS2_DATA, cmd);
    if wait_read() {
        inb(PS2_DATA)
    } else {
        0
    }
}

unsafe fn set_sample_rate(rate: u8) {
    let _ = mouse_cmd(0xF3);
    let _ = mouse_cmd(rate);
}

/// Update pointer coordinate clamp bounds after a live display resolution change.
pub fn set_bounds(screen_w: u32, screen_h: u32) {
    let mut m = MOUSE.lock();
    if screen_w > 0 && screen_h > 0 {
        m.max_x = screen_w as i32;
        m.max_y = screen_h as i32;
        m.x = m.x.clamp(0, m.max_x - 1);
        m.y = m.y.clamp(0, m.max_y - 1);
    }
}

/// Initialize both VirtIO-Input Seamless Tablet (preferred) and PS/2 IntelliMouse (IRQ12).
pub fn init(screen_w: u32, screen_h: u32) -> bool {
    set_bounds(screen_w, screen_h);
    {
        let mut m = MOUSE.lock();
        m.x = (screen_w / 2) as i32;
        m.y = (screen_h / 2) as i32;
    }

    // 1. Try seamless ungrabbed VirtIO-Input Tablet first
    let seamless = virtio_input::init();

    // 2. Always initialize PS/2 IntelliMouse (IRQ12) as hardware fallback / dual input
    let mut has_wheel = false;
    unsafe {
        wait_write();
        outb(PS2_CMD, 0xA8); // Enable auxiliary PS/2 port

        wait_write();
        outb(PS2_CMD, 0x20);
        if wait_read() {
            let mut cfg = inb(PS2_DATA);
            cfg |= 0x03;  // Enable IRQ1 + IRQ12
            cfg &= !0x20; // Enable mouse clock
            wait_write();
            outb(PS2_CMD, 0x60);
            wait_write();
            outb(PS2_DATA, cfg);
        }

        let _ = mouse_cmd(0xF6); // Defaults
        // Magic IntelliMouse scroll-wheel activation sequence: 200, 100, 80 -> Get ID (0xF2)
        set_sample_rate(200);
        set_sample_rate(100);
        set_sample_rate(80);
        let _ = mouse_cmd(0xF2);
        if wait_read() {
            let id = inb(PS2_DATA);
            if id == 3 || id == 4 {
                has_wheel = true;
            }
        }
        // Set smooth 100 Hz reporting rate & enable packet streaming
        set_sample_rate(100);
        let _ = mouse_cmd(0xF4);
    }

    {
        let mut m = MOUSE.lock();
        m.has_wheel = has_wheel;
        m.packet_len = if has_wheel { 4 } else { 3 };
    }

    drivers::register(DriverInfo {
        name: if has_wheel { "ps2-intellimouse" } else { "ps2-mouse" },
        category: "input",
        domain: DriverDomain::InKernel,
        active: true,
    });

    seamless
}

/// Invoked from IDT vector 44 (IRQ12).
pub fn handle_irq() {
    let status = unsafe { inb(PS2_STATUS) };
    if (status & 0x21) != 0x21 {
        return; // Not an auxiliary mouse byte
    }
    let byte = unsafe { inb(PS2_DATA) };
    MOUSE.lock().feed_byte(byte);
}

/// Snapshot unified pointer coordinates, buttons, scroll wheel, and seamless mode status.
pub fn read_state() -> MouseState {
    let (max_x, max_y) = {
        let m = MOUSE.lock();
        (m.max_x, m.max_y)
    };

    // Poll VirtIO-Tablet (seamless absolute mode) if active
    if let Some(sample) = virtio_input::poll(max_x, max_y) {
        let mut m = MOUSE.lock();
        if sample.updated {
            let dx = sample.abs_x - m.x;
            let dy = sample.abs_y - m.y;
            m.x = sample.abs_x;
            m.y = sample.abs_y;
            m.dx_accum += dx;
            m.dy_accum += dy;
            m.buttons = sample.buttons;
            m.scroll_accum += sample.scroll;
            m.moved = true;
        }
        let st = MouseState {
            x: m.x,
            y: m.y,
            dx: m.dx_accum,
            dy: m.dy_accum,
            scroll: m.scroll_accum,
            buttons: m.buttons,
            moved: if m.moved { 1 } else { 0 },
            is_absolute: 1,
            has_wheel: 1,
        };
        m.dx_accum = 0;
        m.dy_accum = 0;
        m.scroll_accum = 0;
        m.moved = false;
        return st;
    }

    // Fallback: PS/2 IntelliMouse (relative)
    let mut m = MOUSE.lock();
    let st = MouseState {
        x: m.x,
        y: m.y,
        dx: m.dx_accum,
        dy: m.dy_accum,
        scroll: m.scroll_accum,
        buttons: m.buttons,
        moved: if m.moved { 1 } else { 0 },
        is_absolute: 0,
        has_wheel: if m.has_wheel { 1 } else { 0 },
    };
    m.dx_accum = 0;
    m.dy_accum = 0;
    m.scroll_accum = 0;
    m.moved = false;
    st
}
