//! CMOS Real-Time Clock (RTC) Generic Driver (ports 0x70 / 0x71).

use crate::arch::{inb, outb};
use crate::drivers::{self, DriverDomain, DriverInfo};
use zirvos_abi::RtcTime;

const CMOS_ADDR: u16 = 0x70;
const CMOS_DATA: u16 = 0x71;

unsafe fn read_cmos(reg: u8) -> u8 {
    outb(CMOS_ADDR, reg);
    inb(CMOS_DATA)
}

#[inline]
fn bcd_to_bin(val: u8) -> u8 {
    (val & 0x0F) + ((val >> 4) * 10)
}

pub fn init() {
    drivers::register(DriverInfo {
        name: "cmos-rtc",
        category: "clock",
        domain: DriverDomain::InKernel,
        active: true,
    });
}

/// Read current UTC date and time from the hardware CMOS RTC.
pub fn read_utc() -> RtcTime {
    unsafe {
        // Wait while update-in-progress bit (bit 7 of Status Register A) is set
        let mut guard = 0u32;
        while (read_cmos(0x0A) & 0x80) != 0 && guard < 10_000 {
            guard += 1;
        }

        let mut sec = read_cmos(0x00);
        let mut min = read_cmos(0x02);
        let mut hour = read_cmos(0x04);
        let mut day = read_cmos(0x07);
        let mut month = read_cmos(0x08);
        let mut year = read_cmos(0x09);
        let status_b = read_cmos(0x0B);

        let is_binary = (status_b & 0x04) != 0;
        let is_24h = (status_b & 0x02) != 0;

        if !is_binary {
            sec = bcd_to_bin(sec);
            min = bcd_to_bin(min);
            let pm = (hour & 0x80) != 0;
            hour = bcd_to_bin(hour & 0x7F);
            if !is_24h && pm && hour < 12 {
                hour += 12;
            }
            day = bcd_to_bin(day);
            month = bcd_to_bin(month);
            year = bcd_to_bin(year);
        }

        RtcTime {
            year: 2000 + (year as u16),
            month,
            day,
            hour,
            minute: min,
            second: sec,
            _pad: 0,
        }
    }
}
