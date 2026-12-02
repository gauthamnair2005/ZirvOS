//! 16550 UART Serial Driver (COM1 @ 0x3F8, 115200 8N1) with TX + RX support.

use crate::arch::{inb, outb};
use crate::sync::IrqSpinLock;
use core::fmt::{self, Write};

const COM1: u16 = 0x3F8;

struct SerialPort;

impl SerialPort {
    fn init(&mut self) {
        unsafe {
            outb(COM1 + 1, 0x00); // Disable interrupts
            outb(COM1 + 3, 0x80); // Enable DLAB
            outb(COM1 + 0, 0x01); // 115200 baud
            outb(COM1 + 1, 0x00);
            outb(COM1 + 3, 0x03); // 8N1
            outb(COM1 + 2, 0x07); // Enable FIFO, clear RX/TX, 1-byte RX trigger
            outb(COM1 + 4, 0x0B); // IRQs enabled (OUT2), RTS/DSR set
            let _ = inb(COM1);    // Drain any stale RX byte
            let _ = inb(COM1 + 2); // Clear pending IIR
            outb(COM1 + 1, 0x01); // Enable Received Data Available interrupt (IRQ4)
        }
    }

    fn write_byte(&mut self, byte: u8) {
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
        unsafe {
            if (inb(COM1 + 5) & 0x01) != 0 {
                Some(inb(COM1))
            } else {
                None
            }
        }
    }
}

impl Write for SerialPort {
    fn write_str(&mut self, s: &str) -> fmt::Result {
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
    SERIAL.lock().init();
}

pub fn write_byte(b: u8) {
    SERIAL.lock().write_byte(b);
}

pub fn write_str(s: &str) {
    let _ = SERIAL.lock().write_str(s);
}

pub fn try_read_byte() -> Option<u8> {
    SERIAL.lock().try_read_byte()
}
