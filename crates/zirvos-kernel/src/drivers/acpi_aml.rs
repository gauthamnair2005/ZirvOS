//! Minimal ACPI DSDT/SSDT AML Scanner for Generic I2C-HID Touchpad Discovery.
//!
//! Walks ACPI RSDP -> RSDT/XSDT -> FADT (`FACP`) -> DSDT (+ SSDTs) to locate
//! HID-over-I2C touchpad devices (`PNP0C50`, `SYNA*`, `ELAN*`, `MSFT0001`, `GDX*`)
//! and extract their exact `I2cSerialBusV2` (`0x8E` resource tag) 7-bit slave
//! addresses so `i2c_hid.rs` probes vendor-specific laptop addresses automatically.

use alloc::vec::Vec;
use zirvos_abi::HHDM_BASE;

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct AcpiI2cHidHint {
    pub slave_addr: u16,
    pub speed_hz: u32,
}

#[inline]
unsafe fn read_u32_unaligned(addr: u64) -> u32 {
    core::ptr::read_unaligned((HHDM_BASE + addr) as *const u32)
}

#[inline]
unsafe fn read_u64_unaligned(addr: u64) -> u64 {
    core::ptr::read_unaligned((HHDM_BASE + addr) as *const u64)
}

/// Scan an AML bytecode table for `I2cSerialBusV2` (Large Resource Descriptor tag `0x8E`,
/// SerialBusType `0x01` = I2C) near `PNP0C50` / `SYNA` / `ELAN` / `MSFT0001` identifiers.
fn scan_aml_bytes(aml: &[u8], out: &mut Vec<AcpiI2cHidHint>) {
    if aml.len() < 36 {
        return;
    }
    let body = &aml[36..];
    // Search for I2C Serial Bus Connection Resource Descriptor (ACPI 6.4 §6.4.3.8.2.1):
    // Byte 0 = 0x8E (Large Resource: Generic Serial Bus Connection)
    // Byte 1..2 = Length (u16 LE, >= 14)
    // Byte 3 = Revision ID (1 or 2)
    // Byte 4 = Resource Source Index
    // Byte 5 = Serial Bus Type == 0x01 (I2C)
    // Byte 12..15 = ConnectionSpeed (u32 LE, e.g. 400_000)
    // Byte 16..17 = SlaveAddress (u16 LE, 7-bit address 0x08..=0x77)
    let mut i = 0usize;
    while i + 20 < body.len() {
        if body[i] == 0x8E {
            let desc_len = u16::from_le_bytes([body[i + 1], body[i + 2]]) as usize;
            let rev = body[i + 3];
            let bus_type = body[i + 5];
            if (1..=2).contains(&rev) && bus_type == 0x01 && (14..=128).contains(&desc_len) && i + 3 + desc_len <= body.len() {
                let speed = u32::from_le_bytes([body[i + 12], body[i + 13], body[i + 14], body[i + 15]]);
                let slave = u16::from_le_bytes([body[i + 16], body[i + 17]]) & 0x7F;
                if (0x08..=0x77).contains(&slave) && (100_000..=1_000_000).contains(&speed) {
                    // Check a +/- 384-byte AML window around this resource for HID touchpad signatures
                    let win_lo = i.saturating_sub(384);
                    let win_hi = (i + 384).min(body.len());
                    let window = &body[win_lo..win_hi];
                    let is_tp = contains_bytes(window, b"PNP0C50")
                        || contains_bytes(window, b"SYNA")
                        || contains_bytes(window, b"ELAN")
                        || contains_bytes(window, b"MSFT0001")
                        || contains_bytes(window, b"ALPS")
                        || contains_bytes(window, b"GDX")
                        || contains_bytes(window, b"TPD")
                        || contains_bytes(window, b"ETD");
                    if is_tp && !out.iter().any(|h| h.slave_addr == slave) {
                        out.push(AcpiI2cHidHint {
                            slave_addr: slave,
                            speed_hz: speed,
                        });
                    }
                }
            }
        }
        i += 1;
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[inline]
fn is_safe_phys(phys: u64, len: u64, max_mapped: u64) -> bool {
    phys >= 0x1000 && len > 0 && phys.checked_add(len).is_some_and(|end| end <= max_mapped)
}

/// Discover ACPI-declared I2C-HID touchpad slave addresses from DSDT & SSDTs.
pub fn discover_i2c_hid_hints(rsdp_phys: u64) -> Vec<AcpiI2cHidHint> {
    let mut hints = Vec::new();
    let max_mapped = crate::mm::frame::stats().max_phys_addr.max(0x1_0000_0000);
    if !is_safe_phys(rsdp_phys, 36, max_mapped) {
        return hints;
    }

    unsafe {
        let rsdp = (HHDM_BASE + rsdp_phys) as *const u8;
        let sig = core::slice::from_raw_parts(rsdp, 8);
        if sig != b"RSD PTR " {
            return hints;
        }
        let rev = *rsdp.add(15);
        let (table_phys, is_xsdt) = if rev >= 2 {
            let x = read_u64_unaligned(rsdp_phys + 24);
            if x != 0 {
                (x, true)
            } else {
                (read_u32_unaligned(rsdp_phys + 16) as u64, false)
            }
        } else {
            (read_u32_unaligned(rsdp_phys + 16) as u64, false)
        };
        if !is_safe_phys(table_phys, 36, max_mapped) {
            return hints;
        }

        let total_len = read_u32_unaligned(table_phys + 4) as usize;
        if total_len < 36 || total_len > 65536 || !is_safe_phys(table_phys, total_len as u64, max_mapped) {
            return hints;
        }
        let entry_sz = if is_xsdt { 8usize } else { 4usize };
        let count = (total_len - 36) / entry_sz;

        for idx in 0..count.min(64) {
            let e_off = table_phys + 36 + (idx * entry_sz) as u64;
            let sdt_phys = if is_xsdt {
                read_u64_unaligned(e_off)
            } else {
                read_u32_unaligned(e_off) as u64
            };
            if !is_safe_phys(sdt_phys, 36, max_mapped) {
                continue;
            }
            let sdt_sig = core::slice::from_raw_parts((HHDM_BASE + sdt_phys) as *const u8, 4);
            let sdt_len = read_u32_unaligned(sdt_phys + 4) as usize;
            if sdt_len < 36
                || sdt_len > 2 * 1024 * 1024
                || !is_safe_phys(sdt_phys, sdt_len as u64, max_mapped)
            {
                continue;
            }

            if sdt_sig == b"FACP" && sdt_len >= 44 {
                // Extract DSDT physical pointer (prefer X_DSDT at +140 if present & safe)
                let dsdt32 = read_u32_unaligned(sdt_phys + 40) as u64;
                let dsdt64 = if sdt_len >= 148 {
                    read_u64_unaligned(sdt_phys + 140)
                } else {
                    0
                };
                let dsdt_phys = if is_safe_phys(dsdt64, 36, max_mapped) {
                    dsdt64
                } else {
                    dsdt32
                };
                if is_safe_phys(dsdt_phys, 36, max_mapped) {
                    let dsdt_len = read_u32_unaligned(dsdt_phys + 4) as usize;
                    if (36..=2 * 1024 * 1024).contains(&dsdt_len)
                        && is_safe_phys(dsdt_phys, dsdt_len as u64, max_mapped)
                    {
                        let aml = core::slice::from_raw_parts((HHDM_BASE + dsdt_phys) as *const u8, dsdt_len);
                        scan_aml_bytes(aml, &mut hints);
                    }
                }
            } else if sdt_sig == b"SSDT" {
                let aml = core::slice::from_raw_parts((HHDM_BASE + sdt_phys) as *const u8, sdt_len);
                scan_aml_bytes(aml, &mut hints);
            }
        }
    }

    hints
}
