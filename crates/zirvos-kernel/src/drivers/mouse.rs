//! Unified Pointer Driver:
//! - VirtIO-Tablet (QEMU seamless ungrabbed absolute mode)
//! - USB xHCI HID Boot Mouse (external USB mice / wireless dongles)
//! - Intel Serial IO DesignWare I2C + HID-over-I2C Precision Touchpad (modern Intel laptops)
//! - PS/2 8042 IntelliMouse (safe non-destructive probe + IRQ12 + hybrid 8042 polling)

use crate::arch::{inb, outb, Timeout};
use crate::drivers::{self, keyboard, virtio_input, DriverDomain, DriverInfo};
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
    sub_x: i32,
    sub_y: i32,
    speed_pct: i32, // 25..=300 (100 = 1.0x)
    scroll_accum: i32,
    buttons: u8,
    moved: bool,
    has_wheel: bool,
    is_absolute: bool,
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
            sub_x: 0,
            sub_y: 0,
            speed_pct: 100,
            scroll_accum: 0,
            buttons: 0,
            moved: false,
            has_wheel: false,
            is_absolute: false,
            max_x: 1280,
            max_y: 800,
        }
    }

    fn apply_relative(&mut self, dx: i32, dy: i32, dz: i32, buttons: u8, has_wheel: bool) {
        if has_wheel {
            self.has_wheel = true;
        }
        // Apply configurable pointer speed (25..=300%) with smooth subpixel remainder tracking
        let sx_num = dx.saturating_mul(self.speed_pct) + self.sub_x;
        let sy_num = dy.saturating_mul(self.speed_pct) + self.sub_y;
        let sdx = sx_num / 100;
        let sdy = sy_num / 100;
        self.sub_x = sx_num % 100;
        self.sub_y = sy_num % 100;

        self.buttons = buttons & 0x07;
        self.x = (self.x + sdx).clamp(0, (self.max_x - 1).max(0));
        self.y = (self.y + sdy).clamp(0, (self.max_y - 1).max(0));
        self.dx_accum += sdx;
        self.dy_accum += sdy;
        self.scroll_accum += dz;
        self.moved = true;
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
            crate::drivers::touchpad_hal::record_packet();
            self.apply_relative(dx, dy, dz, flags & 0x07, self.packet_len == 4);
        }
    }
}

static MOUSE: IrqSpinLock<MouseInner> = IrqSpinLock::new(MouseInner::new());

unsafe fn wait_write() -> bool {
    let dl = Timeout::from_ms(25);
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

unsafe fn wait_read() -> bool {
    let dl = Timeout::from_ms(25);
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

unsafe fn wait_aux_read() -> Option<u8> {
    let dl = Timeout::from_ms(25);
    while !dl.expired() {
        let st = inb(PS2_STATUS);
        if st == 0xFF {
            return None;
        }
        if (st & 0x01) != 0 {
            let b = inb(PS2_DATA);
            if (st & 0x20) != 0 {
                return Some(b);
            }
            // Ignore any non-aux byte rather than mistaking it for an aux ACK
        }
        core::hint::spin_loop();
    }
    None
}

unsafe fn mouse_cmd(cmd: u8) -> Option<u8> {
    if !wait_write() {
        return None;
    }
    outb(PS2_CMD, 0xD4);
    if !wait_write() {
        return None;
    }
    outb(PS2_DATA, cmd);
    // Allow skipping up to 2 stale BAT bytes (0xAA/0x00) if a laptop EC just woke Port 2
    for _ in 0..3 {
        let b = wait_aux_read()?;
        if b == 0xFA || b == 0xFE {
            return Some(b);
        }
    }
    None
}

unsafe fn set_sample_rate(rate: u8) {
    let _ = mouse_cmd(0xF3);
    let _ = mouse_cmd(rate);
}

/// Update global pointer speed percentage (25..=300, default 100 = 1.0x).
pub fn set_pointer_speed_pct(pct: u16) {
    let clamped = pct.clamp(25, 300);
    MOUSE.lock().speed_pct = clamped as i32;
    crate::arch::caps::set_pointer_speed_pct(clamped);
}

pub fn pointer_speed_pct() -> u16 {
    MOUSE.lock().speed_pct.clamp(25, 300) as u16
}

/// Probe generic PS/2 laptop touchpads (Synaptics `0x47`, ELAN, ALPS) via status-request magic.
/// Returns `2`=Synaptics, `3`=ELAN, `4`=ALPS, or `1`=Standard PS/2 mouse.
unsafe fn detect_ps2_touchpad_vendor() -> u8 {
    // Synaptics Identify: 4x Set Resolution 0 (E8 00) followed by Status Request (E9) -> byte[1] == 0x47
    for _ in 0..4 {
        let _ = mouse_cmd(0xE8);
        let _ = mouse_cmd(0x00);
    }
    if mouse_cmd(0xE9) == Some(0xFA) {
        let b0 = wait_aux_read().unwrap_or(0);
        let b1 = wait_aux_read().unwrap_or(0);
        let b2 = wait_aux_read().unwrap_or(0);
        if b1 == 0x47 {
            return 2; // Synaptics PS/2 Touchpad
        }
        if b0 == 0x3C && b1 == 0x03 {
            return 3; // ELAN PS/2 Touchpad
        }
        if (b0 == 0x73 && (b1 == 0x02 || b1 == 0x03)) || (b0 == 0x63 && b2 == 0x14) {
            return 4; // ALPS GlidePoint Touchpad
        }
    }
    1 // Standard PS/2 Mouse / Generic relative touchpad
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

/// Feed a single PS/2 auxiliary mouse byte (from IRQ12 or `keyboard::poll_ps2`).
pub fn feed_ps2_byte(byte: u8) {
    MOUSE.lock().feed_byte(byte);
}

/// Inject a relative pointer delta + scroll + buttons from USB HID Mouse or I2C-HID Touchpad.
pub fn push_relative(dx: i32, dy: i32, dz: i32, buttons: u8) {
    MOUSE.lock().apply_relative(dx, dy, dz, buttons, true);
}

/// Inject an absolute pointer position (scaled to screen bounds) from USB/I2C touch devices.
#[allow(dead_code)]
pub fn push_absolute(abs_x: i32, abs_y: i32, src_max_x: i32, src_max_y: i32, buttons: u8, dz: i32) {
    let mut m = MOUSE.lock();
    let sx = if src_max_x > 0 {
        ((abs_x as i64 * m.max_x as i64) / src_max_x as i64) as i32
    } else {
        abs_x
    }
    .clamp(0, (m.max_x - 1).max(0));
    let sy = if src_max_y > 0 {
        ((abs_y as i64 * m.max_y as i64) / src_max_y as i64) as i32
    } else {
        abs_y
    }
    .clamp(0, (m.max_y - 1).max(0));
    let dx = sx - m.x;
    let dy = sy - m.y;
    m.x = sx;
    m.y = sy;
    m.dx_accum += dx;
    m.dy_accum += dy;
    m.scroll_accum += dz;
    m.buttons = buttons & 0x07;
    m.is_absolute = true;
    m.has_wheel = true;
    m.moved = true;
}

/// Initialize VirtIO-Input Seamless Tablet (preferred) and safely probe PS/2 IntelliMouse (Port 2).
/// On modern Intel laptops with I2C-only touchpads (no PS/2 AUX device), probing aborts immediately
/// on the first missing ACK without wedging the 8042 Embedded Controller!
pub fn init(screen_w: u32, screen_h: u32) -> bool {
    set_bounds(screen_w, screen_h);
    {
        let mut m = MOUSE.lock();
        m.x = (screen_w / 2) as i32;
        m.y = (screen_h / 2) as i32;
    }

    // 1. Try seamless ungrabbed VirtIO-Input Tablet first
    let seamless = virtio_input::init();

    // 2. Safely probe PS/2 AUX (Port 2) without ever wedging I2C-touchpad laptop ECs
    let mut ps2_mouse_ok = false;
    let mut has_wheel = false;
    let mut ps2_tp_kind = 0u8;
    if keyboard::ps2_present() {
        keyboard::with_ps2_io_lock(|| unsafe {
            // Drain any stale bytes sitting in the 8042 output buffer before probing Port 2
            for _ in 0..32 {
                let st = inb(PS2_STATUS);
                if st == 0xFF || (st & 0x01) == 0 {
                    break;
                }
                let _ = inb(PS2_DATA);
            }

            if wait_write() {
                outb(PS2_CMD, 0xA8); // Enable auxiliary PS/2 port
            }

            if wait_write() {
                outb(PS2_CMD, 0x20);
                if wait_read() {
                    let mut cfg = inb(PS2_DATA);
                    cfg |= 0x03;  // Enable IRQ1 + IRQ12
                    cfg &= !0x10; // Ensure Port 1 keyboard clock stays enabled
                    cfg &= !0x20; // Enable Port 2 mouse clock
                    if wait_write() {
                        outb(PS2_CMD, 0x60);
                        if wait_write() {
                            outb(PS2_DATA, cfg);
                        }
                    }
                }
            }

            // Probe Port 2 presence:
            // 1) Set Defaults (0xF6)
            // 2) Fallback: Full PS/2 Reset (0xFF -> wait 0xFA + BAT 0xAA 0x00) to recover
            //    Synaptics/ELAN PS/2 touchpads left in 6-byte mode by firmware!
            // 3) Direct Enable Streaming (0xF4)
            let ack = mouse_cmd(0xF6) == Some(0xFA)
                || {
                    if mouse_cmd(0xFF) == Some(0xFA) {
                        // Wait up to 350 ms for BAT OK (0xAA) + Device ID (0x00)
                        let bat_dl = Timeout::from_ms(350);
                        while !bat_dl.expired() {
                            if wait_aux_read() == Some(0xAA) {
                                let _ = wait_aux_read(); // Device ID 0x00
                                break;
                            }
                        }
                        mouse_cmd(0xF6) == Some(0xFA)
                    } else {
                        false
                    }
                }
                || mouse_cmd(0xF4) == Some(0xFA);
            if ack {
                ps2_mouse_ok = true;
                ps2_tp_kind = detect_ps2_touchpad_vendor();
                if ps2_tp_kind >= 2 {
                    // Laptop PS/2 Touchpad (Synaptics=2, ELAN=3, ALPS=4):
                    // Perform a clean PS/2 Reset (0xFF) after the E8 00 x4 identify knock so
                    // Elantech/Synaptics firmware exits special query / absolute state into
                    // standard 3-byte PS/2 relative streaming, and SKIP the IntelliMouse
                    // 200/100/80 sequence which stalls HP Elantech v4 touchpads!
                    if mouse_cmd(0xFF) == Some(0xFA) {
                        let bat_dl = Timeout::from_ms(450);
                        while !bat_dl.expired() {
                            if wait_aux_read() == Some(0xAA) {
                                let _ = wait_aux_read(); // Device ID 0x00
                                break;
                            }
                        }
                    }
                    let _ = mouse_cmd(0xF6); // Set Defaults (100 Hz, 1:1 scaling, Stream Mode)
                    let _ = mouse_cmd(0xE6); // Scaling 1:1
                    let _ = mouse_cmd(0xEA); // Stream Mode
                    let _ = mouse_cmd(0xF4); // Enable Data Reporting
                } else {
                    // Standard PS/2 Mouse: try IntelliMouse scroll-wheel knock (200, 100, 80 -> 0xF2)
                    let _ = mouse_cmd(0xF6);
                    set_sample_rate(200);
                    set_sample_rate(100);
                    set_sample_rate(80);
                    if mouse_cmd(0xF2) == Some(0xFA) {
                        if let Some(id) = wait_aux_read() {
                            if id == 3 || id == 4 {
                                has_wheel = true;
                            }
                        }
                    }
                    // Set smooth 100 Hz reporting rate & enable packet streaming
                    set_sample_rate(100);
                    let _ = mouse_cmd(0xF4);
                }
            } else {
                // No PS/2 AUX mouse attached (e.g., I2C Precision Touchpad laptop):
                // Disable Port 2 cleanly so it cannot interfere with Port 1 keyboard IRQ1!
                if wait_write() {
                    outb(PS2_CMD, 0xA7);
                }
                if wait_write() {
                    outb(PS2_CMD, 0x20);
                    if wait_read() {
                        let mut cfg = inb(PS2_DATA);
                        cfg &= !0x02; // Disable IRQ12
                        cfg |= 0x01;  // Keep IRQ1 enabled
                        cfg &= !0x10; // Keep Port 1 keyboard clock enabled
                        if wait_write() {
                            outb(PS2_CMD, 0x60);
                            if wait_write() {
                                outb(PS2_DATA, cfg);
                            }
                        }
                    }
                }
            }

            // Drain any trailing ACK bytes so the 8042 output buffer starts completely clean
            for _ in 0..32 {
                let st = inb(PS2_STATUS);
                if st == 0xFF || (st & 0x01) == 0 {
                    break;
                }
                let _ = inb(PS2_DATA);
            }
        });
    }

    {
        let mut m = MOUSE.lock();
        m.has_wheel = has_wheel;
        m.packet_len = if has_wheel { 4 } else { 3 };
    }

    if ps2_tp_kind != 0 {
        crate::arch::caps::set_touchpad_kind(ps2_tp_kind);
        let tr = match ps2_tp_kind {
            2 => crate::drivers::touchpad_hal::TouchpadTransport::Ps2Synaptics,
            3 => crate::drivers::touchpad_hal::TouchpadTransport::Ps2Elan,
            4 => crate::drivers::touchpad_hal::TouchpadTransport::Ps2Alps,
            _ => crate::drivers::touchpad_hal::TouchpadTransport::Ps2Generic,
        };
        crate::drivers::touchpad_hal::register_device(tr, 0, 0, 0x60, 2);
    }

    crate::kprintln!(
        "[ps2]  AUX Port 2 mouse/touchpad={} (wheel={}, kind={})",
        ps2_mouse_ok,
        has_wheel,
        ps2_tp_kind
    );

    drivers::register(DriverInfo {
        name: if has_wheel { "ps2-intellimouse" } else { "ps2-mouse" },
        category: "input",
        domain: DriverDomain::InKernel,
        active: ps2_mouse_ok,
    });

    seamless
}

/// Invoked from IDT vector 44 (IRQ12).
pub fn handle_irq() {
    keyboard::poll_ps2();
}

/// Snapshot unified pointer coordinates, buttons, scroll wheel, and seamless mode status.
pub fn read_state() -> MouseState {
    // Poll all hardware input backends (fast lock-free / single-read no-op when idle)
    keyboard::poll_ps2();
    crate::drivers::xhci::poll();
    crate::drivers::i2c_hid::poll();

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
            m.is_absolute = true;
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

    // Unified relative/absolute state from PS/2, USB xHCI HID, or Intel LPSS I2C-HID
    let mut m = MOUSE.lock();
    let st = MouseState {
        x: m.x,
        y: m.y,
        dx: m.dx_accum,
        dy: m.dy_accum,
        scroll: m.scroll_accum,
        buttons: m.buttons,
        moved: if m.moved { 1 } else { 0 },
        is_absolute: if m.is_absolute { 1 } else { 0 },
        has_wheel: if m.has_wheel { 1 } else { 0 },
    };
    m.dx_accum = 0;
    m.dy_accum = 0;
    m.scroll_accum = 0;
    m.moved = false;
    st
}
