//! Hardware Power Management Driver (ACPI/QEMU Shutdown & Platform Reset).

use crate::arch::{disable_interrupts, hlt, outb, outw};
use crate::drivers::{self, DriverDomain, DriverInfo};

pub fn init() {
    drivers::register(DriverInfo {
        name: "acpi-power",
        category: "system",
        domain: DriverDomain::InKernel,
        active: true,
    });
}

/// Perform a clean hardware reboot via PCI Reset Control (`0xCF9`) and 8042 pulse (`0x64`).
pub fn reboot() -> ! {
    crate::drivers::splash::show_power_screen(true);
    crate::kprintln!("\n[power] Zirvium rebooting platform...");
    disable_interrupts();
    unsafe {
        // Intel ICH9 / Q35 Reset Control Register (0xCF9): Full hard reset
        outb(0xCF9, 0x06);
        // Legacy 8042 keyboard controller CPU reset line
        outb(0x64, 0xFE);
    }
    loop {
        hlt();
    }
}

/// Perform a clean shutdown via QEMU/Bochs/VirtualBox ACPI PM1a_CNT S5 ports.
pub fn shutdown() -> ! {
    crate::drivers::splash::show_power_screen(false);
    crate::kprintln!("\n[power] Zirvium powering off ZirvOS. Goodbye!");
    disable_interrupts();
    unsafe {
        // QEMU (q35 / i440fx) ACPI S5 poweroff
        outw(0x604, 0x2000);
        // Bochs / older QEMU
        outw(0xB004, 0x2000);
        // VirtualBox ACPI shutdown
        outw(0x4004, 0x3400);
    }
    loop {
        hlt();
    }
}
