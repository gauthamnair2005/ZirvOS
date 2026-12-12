//! RFC 5905 SNTP v4 Network Time Sync Client (`zirvnet/sntp.rs`).
//!
//! Queries UDP port `123` (`time.cloudflare.com` `162.159.200.1` or user-specified server)
//! and converts the 64-bit NTP timestamp to UTC `RtcTime` via Howard Hinnant's exact civil
//! calendar algorithm (zero floating-point, zero external crates).

use zirvos_abi::RtcTime;

pub const NTP_PORT: u16 = 123;
/// Seconds between NTP epoch (1900-01-01) and Unix epoch (1970-01-01).
const NTP_TO_UNIX_SECS: u64 = 2_208_988_800;

/// Build a 48-byte RFC 5905 SNTP v4 Client Request (`LI=0, VN=4, Mode=3`).
pub fn build_sntp_request() -> [u8; 48] {
    let mut pkt = [0u8; 48];
    pkt[0] = 0x23; // LI=0 (no warning), VN=4 (NTPv4), Mode=3 (Client)
    pkt
}

/// Parse a 48-byte SNTP v4 Server Reply, returning `(unix_secs, stratum)`.
pub fn parse_sntp_reply(pkt: &[u8]) -> Option<(u64, u8)> {
    if pkt.len() < 48 {
        return None;
    }
    let mode = pkt[0] & 0x07;
    let stratum = pkt[1];
    if mode != 4 && mode != 5 {
        return None;
    }
    let tx_secs = u32::from_be_bytes([pkt[40], pkt[41], pkt[42], pkt[43]]) as u64;
    if tx_secs < NTP_TO_UNIX_SECS {
        return None;
    }
    Some((tx_secs - NTP_TO_UNIX_SECS, stratum))
}

/// Convert Unix epoch seconds (UTC) into a calendar `RtcTime`.
pub fn unix_to_rtc(unix_secs: u64) -> RtcTime {
    let days = (unix_secs / 86_400) as i64;
    let rem = (unix_secs % 86_400) as u32;
    let hour = (rem / 3600) as u8;
    let minute = ((rem % 3600) / 60) as u8;
    let second = (rem % 60) as u8;

    // Civil-from-days algorithm (exact proleptic Gregorian calendar)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = (y + if m <= 2 { 1 } else { 0 }) as u16;

    RtcTime {
        year,
        month: m as u8,
        day: d as u8,
        hour,
        minute,
        second,
        _pad: 0,
    }
}
