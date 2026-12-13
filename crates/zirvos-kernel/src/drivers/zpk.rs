//! Pure-Rust `#![no_std]` **`ZPK1` Driver & Firmware Compression Engine**.
//!
//! All embedded hardware firmware binaries (including the official Realtek **RTL8723DE**
//! Wi-Fi 8051 MCU firmware `rtw8723d_fw.bin` and Bluetooth EPATCH firmware `rtl8723d_fw.bin`)
//! and the Generic Hardware Driver ID Database (`hw_db`) are LZ77-compressed at build time
//! with Castagnoli CRC32C verification and decompressed on demand in Ring-0.

use alloc::string::String;
use alloc::vec::Vec;
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::sync::IrqSpinLock;

static RTW8723D_WIFI_ZPK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rtw8723d_fw.zpk"));
static RTL8723D_BT_ZPK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rtl8723d_fw.zpk"));
static RTL8723D_BT_CFG_ZPK: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/rtl8723d_config.zpk"));
static HW_DB_ZPK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hw_db.zpk"));

static HW_DB_CACHE: IrqSpinLock<Option<String>> = IrqSpinLock::new(None);

/// Castagnoli CRC32C (0x82F63B78) matching build-time compressor.
fn crc32c_sw(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0x82F6_3B78 & mask);
        }
    }
    !crc
}

/// Read header sizes `(orig_bytes, comp_bytes)` from any `ZPK1` blob without decompressing.
pub fn blob_sizes(blob: &[u8]) -> (usize, usize) {
    if blob.len() < 16 || &blob[0..4] != b"ZPK1" {
        return (0, blob.len());
    }
    let orig = u32::from_le_bytes([blob[4], blob[5], blob[6], blob[7]]) as usize;
    (orig, blob.len())
}

/// Decompress a `ZPK1` LZ77 archive and verify its Castagnoli CRC32C digest.
pub fn decompress(blob: &[u8]) -> Option<Vec<u8>> {
    if blob.len() < 16 || &blob[0..4] != b"ZPK1" {
        return None;
    }
    let orig_len = u32::from_le_bytes([blob[4], blob[5], blob[6], blob[7]]) as usize;
    let comp_len = u32::from_le_bytes([blob[8], blob[9], blob[10], blob[11]]) as usize;
    let want_crc = u32::from_le_bytes([blob[12], blob[13], blob[14], blob[15]]);
    if orig_len > 2 * 1024 * 1024 || 16 + comp_len != blob.len() {
        return None;
    }

    let mut out = Vec::with_capacity(orig_len);
    let mut p = 16usize;
    while p < blob.len() {
        let tok = blob[p];
        p += 1;
        if (tok & 0x80) == 0 {
            let cnt = (tok as usize) + 1;
            if p + cnt > blob.len() || out.len() + cnt > orig_len {
                return None;
            }
            out.extend_from_slice(&blob[p..p + cnt]);
            p += cnt;
        } else {
            let len = ((tok & 0x7F) as usize) + 3;
            if p + 2 > blob.len() {
                return None;
            }
            let dist = u16::from_le_bytes([blob[p], blob[p + 1]]) as usize;
            p += 2;
            if dist == 0 || dist > out.len() || out.len() + len > orig_len {
                return None;
            }
            let start = out.len() - dist;
            for k in 0..len {
                let b = out[start + k];
                out.push(b);
            }
        }
    }

    if out.len() != orig_len || crc32c_sw(&out) != want_crc {
        return None;
    }
    Some(out)
}

/// Initialize the compressed driver/firmware archive subsystem and warm the hardware DB cache.
pub fn init() {
    if let Some(raw) = decompress(HW_DB_ZPK) {
        if let Ok(s) = String::from_utf8(raw) {
            *HW_DB_CACHE.lock() = Some(s);
        }
    }
    drivers::register(DriverInfo {
        name: "zpk1-fw-compress",
        category: "firmware",
        domain: DriverDomain::InKernel,
        active: true,
    });
}

/// Decompress embedded Realtek **RTL8723DE Wi-Fi 8051 MCU firmware** (`rtw8723d_fw.bin`).
pub fn load_rtl8723de_wifi_fw() -> Option<Vec<u8>> {
    let data = decompress(RTW8723D_WIFI_ZPK)?;
    if data.len() < 32 {
        return None;
    }
    Some(data)
}

/// Decompress embedded Realtek **RTL8723DE Bluetooth EPATCH firmware** (`rtl8723d_fw.bin`).
pub fn load_rtl8723de_bt_fw() -> Option<Vec<u8>> {
    let data = decompress(RTL8723D_BT_ZPK)?;
    if data.len() < 32 {
        return None;
    }
    Some(data)
}

/// Decompress embedded Realtek **RTL8723DE Bluetooth board/RF config** (`rtl8723d_config.bin`).
pub fn load_rtl8723de_bt_config() -> Option<Vec<u8>> {
    let data = decompress(RTL8723D_BT_CFG_ZPK)?;
    if data.len() < 6 {
        return None;
    }
    Some(data)
}

/// Aggregate compression stats across all embedded driver & firmware archives:
/// returns `(uncompressed_bytes, compressed_bytes, archive_count)`.
pub fn compression_stats() -> (usize, usize, usize) {
    let (o1, c1) = blob_sizes(RTW8723D_WIFI_ZPK);
    let (o2, c2) = blob_sizes(RTL8723D_BT_ZPK);
    let (o3, c3) = blob_sizes(RTL8723D_BT_CFG_ZPK);
    let (o4, c4) = blob_sizes(HW_DB_ZPK);
    (o1 + o2 + o3 + o4, c1 + c2 + c3 + c4, 4)
}

fn lookup_db(kind: &str, hex_key: &str) -> Option<String> {
    let guard = HW_DB_CACHE.lock();
    let db = guard.as_deref()?;
    for line in db.lines() {
        let mut parts = line.splitn(3, '|');
        let k = parts.next()?;
        let id = parts.next()?;
        let name = parts.next()?;
        if k == kind && id.eq_ignore_ascii_case(hex_key) {
            return Some(String::from(name));
        }
    }
    None
}

fn hex_u16(v: u16) -> [u8; 4] {
    const H: &[u8; 16] = b"0123456789ABCDEF";
    [
        H[((v >> 12) & 0xF) as usize],
        H[((v >> 8) & 0xF) as usize],
        H[((v >> 4) & 0xF) as usize],
        H[(v & 0xF) as usize],
    ]
}

fn hex_u32(v: u32) -> [u8; 8] {
    let hi = hex_u16((v >> 16) as u16);
    let lo = hex_u16((v & 0xFFFF) as u16);
    [hi[0], hi[1], hi[2], hi[3], lo[0], lo[1], lo[2], lo[3]]
}

fn hex_oui(oui: [u8; 3]) -> [u8; 6] {
    const H: &[u8; 16] = b"0123456789ABCDEF";
    [
        H[(oui[0] >> 4) as usize],
        H[(oui[0] & 0xF) as usize],
        H[(oui[1] >> 4) as usize],
        H[(oui[1] & 0xF) as usize],
        H[(oui[2] >> 4) as usize],
        H[(oui[2] & 0xF) as usize],
    ]
}

/// Look up an HDA audio codec name from the compressed hardware database (e.g., `0x10EC0236` -> `Realtek ALC236 HD Audio`).
pub fn lookup_hda_codec(vendor_device: u32) -> Option<String> {
    let h = hex_u32(vendor_device);
    let key = core::str::from_utf8(&h).ok()?;
    lookup_db("HDA", key)
}

/// Look up an Android USB vendor name from the compressed hardware database.
pub fn lookup_android_vendor(vid: u16) -> Option<String> {
    let h = hex_u16(vid);
    let key = core::str::from_utf8(&h).ok()?;
    lookup_db("AND", key)
}

/// Look up a Bluetooth device manufacturer from its 3-byte OUI (`bd_addr[5], bd_addr[4], bd_addr[3]`).
pub fn lookup_bt_oui_vendor(oui: [u8; 3]) -> Option<String> {
    let h = hex_oui(oui);
    let key = core::str::from_utf8(&h).ok()?;
    lookup_db("OUI", key)
}

/// Look up a Precision Touchpad vendor name by HID Vendor ID (`0x04F3` ELAN, `0x06CB` Synaptics, etc.).
pub fn lookup_touchpad_vendor(vid: u16) -> Option<String> {
    let h = hex_u16(vid);
    let key = core::str::from_utf8(&h).ok()?;
    lookup_db("TP", key)
}
