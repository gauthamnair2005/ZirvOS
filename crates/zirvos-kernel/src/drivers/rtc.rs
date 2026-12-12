//! CMOS Real-Time Clock (RTC) Generic Driver (ports 0x70 / 0x71).

use crate::arch::{inb, outb};
use crate::drivers::{self, DriverDomain, DriverInfo};
use core::sync::atomic::{AtomicU64, Ordering};
use zirvos_abi::RtcTime;

static NTP_BASE_UNIX: AtomicU64 = AtomicU64::new(0);
static NTP_BASE_MONO_NS: AtomicU64 = AtomicU64::new(0);

/// Record a network-synchronized UTC Unix timestamp from RFC 5905 SNTP.
pub fn set_ntp_sync(unix_secs: u64) {
    let mono = crate::sched::monotonic_ns();
    NTP_BASE_MONO_NS.store(mono, Ordering::Relaxed);
    NTP_BASE_UNIX.store(unix_secs, Ordering::Release);
}

#[allow(dead_code)]
pub fn is_ntp_synced() -> bool {
    NTP_BASE_UNIX.load(Ordering::Relaxed) != 0
}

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

/// Read current UTC date and time (uses SNTP-synchronized monotonic clock when synced, else CMOS RTC).
pub fn read_utc() -> RtcTime {
    let ntp_unix = NTP_BASE_UNIX.load(Ordering::Acquire);
    if ntp_unix != 0 {
        let base_ns = NTP_BASE_MONO_NS.load(Ordering::Relaxed);
        let elapsed_s = crate::sched::monotonic_ns().saturating_sub(base_ns) / 1_000_000_000;
        return crate::zirvnet::sntp::unix_to_rtc(ntp_unix.saturating_add(elapsed_s));
    }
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
