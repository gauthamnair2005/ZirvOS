//! 16550 UART Serial Driver (COM1 @ 0x3F8, 115200 8N1) with TX + RX support.
//!
//! Performs a real hardware 16550 scratch-register (`COM1 + 7`) presence probe on boot.
//! Modern laptops without a physical COM1 UART return `0xFF` on floating I/O port reads;
//! detecting absence cleanly prevents `try_read_byte()` from reading phantom `0xFF` bytes
//! infinitely on bare metal!

use crate::arch::{inb, outb};
use crate::sync::IrqSpinLock;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

const COM1: u16 = 0x3F8;

static SERIAL_PRESENT: AtomicBool = AtomicBool::new(false);

struct SerialPort;

impl SerialPort {
    fn init(&mut self) -> bool {
        unsafe {
            // Probe hardware 16550 UART presence via Scratch Register (COM1 + 7) & LSR (COM1 + 5).
            // Absent ports on modern laptops float high (0xFF) and fail scratch readback.
            outb(COM1 + 7, 0x5A);
            let r1 = inb(COM1 + 7);
            outb(COM1 + 7, 0xA5);
            let r2 = inb(COM1 + 7);
            if r1 != 0x5A || r2 != 0xA5 {
                return false;
            }

            outb(COM1 + 1, 0x00); // Disable interrupts
            outb(COM1 + 3, 0x80); // Enable DLAB
            outb(COM1 + 0, 0x01); // 115200 baud
            outb(COM1 + 1, 0x00);
            outb(COM1 + 3, 0x03); // 8N1
            outb(COM1 + 2, 0x07); // Enable FIFO, clear RX/TX, 1-byte RX trigger
            outb(COM1 + 4, 0x0B); // IRQs enabled (OUT2), RTS/DSR set

            // Verify Line Status Register isn't stuck floating at 0xFF
            if inb(COM1 + 5) == 0xFF {
                return false;
            }

            // Drain any stale RX bytes (bounded)
            for _ in 0..16 {
                let lsr = inb(COM1 + 5);
                if lsr == 0xFF || (lsr & 0x01) == 0 {
                    break;
                }
                let _ = inb(COM1);
            }
            let _ = inb(COM1 + 2); // Clear pending IIR
            outb(COM1 + 1, 0x01); // Enable Received Data Available interrupt (IRQ4)
            true
        }
    }

    fn write_byte(&mut self, byte: u8) {
        if !SERIAL_PRESENT.load(Ordering::Relaxed) {
            return;
        }
        unsafe {
            let mut spin = 0u32;
            while (inb(COM1 + 5) & 0x20) == 0 && spin < 100_000 {
                spin += 1;
                core::hint::spin_loop();
            }
            outb(COM1, byte);
        }
    }

    fn try_read_byte(&mut self) -> Option<u8> {
        if !SERIAL_PRESENT.load(Ordering::Relaxed) {
            return None;
        }
        unsafe {
            let lsr = inb(COM1 + 5);
            if lsr == 0xFF || (lsr & 0x01) == 0 {
                None
            } else {
                Some(inb(COM1))
            }
        }
    }
}

impl Write for SerialPort {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if !SERIAL_PRESENT.load(Ordering::Relaxed) {
            return Ok(());
        }
        for b in s.bytes() {
            if b == b'\n' {
                self.write_byte(b'\r');
            }
            self.write_byte(b);
        }
        Ok(())
    }
}

static SERIAL: IrqSpinLock<SerialPort> = IrqSpinLock::new(SerialPort);

pub fn init() {
    let ok = SERIAL.lock().init();
    SERIAL_PRESENT.store(ok, Ordering::SeqCst);
}

#[inline]
pub fn is_present() -> bool {
    SERIAL_PRESENT.load(Ordering::Relaxed)
}

pub fn write_byte(b: u8) {
    if !SERIAL_PRESENT.load(Ordering::Relaxed) {
        return;
    }
    SERIAL.lock().write_byte(b);
}

pub fn write_str(s: &str) {
    if !SERIAL_PRESENT.load(Ordering::Relaxed) {
        return;
    }
    let _ = SERIAL.lock().write_str(s);
}

pub fn try_read_byte() -> Option<u8> {
    if !SERIAL_PRESENT.load(Ordering::Relaxed) {
        return None;
    }
    SERIAL.lock().try_read_byte()
}
