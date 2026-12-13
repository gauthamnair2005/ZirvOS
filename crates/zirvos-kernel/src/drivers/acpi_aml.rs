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

/// Discovered ACPI EC byte offsets & bit sizes from DSDT/SSDT `Field` blocks for battery & AC.
#[derive(Debug, Clone, Copy)]
pub struct AcpiEcField {
    pub offset: u8,
    pub bit_off: u8,
    pub bit_len: u8,
    pub valid: bool,
}

impl AcpiEcField {
    pub const NONE: Self = Self {
        offset: 0,
        bit_off: 0,
        bit_len: 0,
        valid: false,
    };
}

/// Complete ACPI Platform Power, Chassis Form-Factor & Embedded Controller descriptor.
#[derive(Debug, Clone, Copy)]
pub struct AcpiPowerDesc {
    pub acpi_rev: u8,
    pub pm_profile: u8,
    pub is_laptop: bool,
    pub is_tablet: bool,
    pub ec_present: bool,
    pub ec_cmd_port: u16,
    pub ec_data_port: u16,
    pub has_battery_dev: bool,
    pub has_ac_dev: bool,
    pub pm1a_cnt_blk: u16,
    pub pm1b_cnt_blk: u16,
    pub s5_slp_typa: u8,
    pub s5_slp_typb: u8,
    pub s5_valid: bool,
    pub f_ac: AcpiEcField,
    pub f_pct: AcpiEcField,
    pub f_rem: AcpiEcField,
    pub f_full: AcpiEcField,
    pub f_design: AcpiEcField,
    pub f_volt: AcpiEcField,
    pub f_rate: AcpiEcField,
    pub f_stat: AcpiEcField,
}

impl Default for AcpiPowerDesc {
    fn default() -> Self {
        Self {
            acpi_rev: 0,
            pm_profile: 0,
            is_laptop: false,
            is_tablet: false,
            ec_present: false,
            ec_cmd_port: 0x66,
            ec_data_port: 0x62,
            has_battery_dev: false,
            has_ac_dev: false,
            pm1a_cnt_blk: 0,
            pm1b_cnt_blk: 0,
            s5_slp_typa: 0,
            s5_slp_typb: 0,
            s5_valid: false,
            f_ac: AcpiEcField::NONE,
            f_pct: AcpiEcField::NONE,
            f_rem: AcpiEcField::NONE,
            f_full: AcpiEcField::NONE,
            f_design: AcpiEcField::NONE,
            f_volt: AcpiEcField::NONE,
            f_rate: AcpiEcField::NONE,
            f_stat: AcpiEcField::NONE,
        }
    }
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

/// Decode AML PkgLength at `buf[pos]`, returning `(pkg_total_len, header_bytes)`.
fn decode_pkg_len(buf: &[u8], pos: usize) -> Option<(usize, usize)> {
    let b0 = *buf.get(pos)?;
    let follow = (b0 >> 6) as usize;
    if follow == 0 {
        return Some(((b0 & 0x3F) as usize, 1));
    }
    if pos + 1 + follow > buf.len() {
        return None;
    }
    let mut val = (b0 & 0x0F) as usize;
    for k in 0..follow {
        val |= (buf[pos + 1 + k] as usize) << (4 + k * 8);
    }
    Some((val, 1 + follow))
}

#[inline]
fn is_aml_name_char(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'
}

fn match_ec_field_name(name: &[u8; 4], byte_off: u8, bit_off: u8, bit_len: u8, out: &mut AcpiPowerDesc) {
    let f = AcpiEcField {
        offset: byte_off,
        bit_off,
        bit_len,
        valid: true,
    };
    if bit_len == 1 {
        if !out.f_ac.valid
            && matches!(
                name,
                b"ACAD" | b"ACIN" | b"ACST" | b"ADPT" | b"PWRS" | b"ACOK" | b"ACEX" | b"ADP1"
            )
        {
            out.f_ac = f;
        }
        return;
    }
    if bit_len == 8 {
        if !out.f_pct.valid
            && matches!(name, b"B1PC" | b"RSOC" | b"BPER" | b"BATP" | b"B0PC" | b"BRSC")
        {
            out.f_pct = f;
        } else if !out.f_stat.valid
            && matches!(name, b"B1ST" | b"BST0" | b"BSTS" | b"BFLG" | b"BSTA" | b"MBST" | b"B0ST")
        {
            out.f_stat = f;
        }
        return;
    }
    if bit_len == 16 {
        if !out.f_rem.valid
            && matches!(name, b"B1RC" | b"BRMC" | b"BRM0" | b"BRCA" | b"RCAP" | b"B0RC" | b"MB1R")
        {
            out.f_rem = f;
        } else if !out.f_full.valid
            && matches!(name, b"B1FC" | b"BFCC" | b"BFC0" | b"FCAP" | b"B0FC" | b"MB1F")
        {
            out.f_full = f;
        } else if !out.f_design.valid
            && matches!(name, b"B1DC" | b"BDCA" | b"BDC0" | b"DCAP" | b"B0DC")
        {
            out.f_design = f;
        } else if !out.f_volt.valid
            && matches!(name, b"B1PV" | b"BPV0" | b"BVLT" | b"BVOL" | b"B0PV" | b"MB1V")
        {
            out.f_volt = f;
        } else if !out.f_rate.valid
            && matches!(name, b"B1PR" | b"B1CR" | b"BPR0" | b"BCRT" | b"BCUR" | b"B0PR")
        {
            out.f_rate = f;
        }
    }
}

/// Scan DSDT/SSDT AML for `PNP0C09` (EC), `PNP0C0A` (Battery), `ACPI0003` (AC), `\_S5`,
/// and `OperationRegion(..., EmbeddedControl [0x03])` + `Field(...)` battery offsets.
fn scan_aml_power(aml: &[u8], out: &mut AcpiPowerDesc) {
    if aml.len() < 36 {
        return;
    }
    let body = &aml[36..];
    // ACPI EISAIDs are encoded either as ASCII strings or 32-bit compressed EISAIDs:
    // PNP0C09 -> 0x090CD041 (LE: 41 D0 0C 09)
    // PNP0C0A -> 0x0A0CD041 (LE: 41 D0 0C 0A)
    if contains_bytes(body, b"PNP0C09") || contains_bytes(body, &[0x41, 0xD0, 0x0C, 0x09]) {
        out.ec_present = true;
    }
    if contains_bytes(body, b"PNP0C0A")
        || contains_bytes(body, &[0x41, 0xD0, 0x0C, 0x0A])
        || contains_bytes(body, b"_BST")
    {
        out.has_battery_dev = true;
    }
    if contains_bytes(body, b"ACPI0003") || contains_bytes(body, b"_PSR") {
        out.has_ac_dev = true;
    }

    // Extract \_S5 sleep type package for real hardware ACPI S5 shutdown
    if !out.s5_valid {
        let mut i = 0usize;
        while i + 8 < body.len() {
            if &body[i..i + 4] == b"_S5_" && body[i + 4] == 0x12 {
                if let Some((pkg_len, hdr_sz)) = decode_pkg_len(body, i + 5) {
                    let mut p = i + 5 + hdr_sz;
                    let end = (i + 5 + pkg_len).min(body.len());
                    if p + 2 <= end {
                        // Skip NumElements byte
                        p += 1;
                        let read_int = |idx: &mut usize| -> Option<u8> {
                            let op = *body.get(*idx)?;
                            match op {
                                0x00 => {
                                    *idx += 1;
                                    Some(0)
                                }
                                0x01 => {
                                    *idx += 1;
                                    Some(1)
                                }
                                0x0A => {
                                    let v = *body.get(*idx + 1)?;
                                    *idx += 2;
                                    Some(v)
                                }
                                0x0B => {
                                    let v = *body.get(*idx + 1)?;
                                    *idx += 3;
                                    Some(v)
                                }
                                _ => None,
                            }
                        };
                        if let Some(typa) = read_int(&mut p) {
                            let typb = read_int(&mut p).unwrap_or(typa);
                            out.s5_slp_typa = typa & 0x07;
                            out.s5_slp_typb = typb & 0x07;
                            out.s5_valid = true;
                            break;
                        }
                    }
                }
            }
            i += 1;
        }
    }

    // Locate EmbeddedControl OperationRegions (ExtOp 0x5B 0x80 <4-char Name> <RegionSpace == 0x03>)
    // and collect their region names (up to 4) so we can decode matching Field(RegionName, ...) blocks!
    let mut ec_regions = [[0u8; 4]; 4];
    let mut ec_reg_cnt = 0usize;
    let mut i = 0usize;
    while i + 8 < body.len() {
        if body[i] == 0x5B && body[i + 1] == 0x80 {
            let n = &body[i + 2..i + 6];
            if n.iter().all(|&b| is_aml_name_char(b)) && body[i + 6] == 0x03 && ec_reg_cnt < 4 {
                ec_regions[ec_reg_cnt].copy_from_slice(n);
                ec_reg_cnt += 1;
                out.ec_present = true;
            }
        }
        i += 1;
    }

    if ec_reg_cnt == 0 {
        return;
    }

    // Parse FieldOp (0x5B 0x81 <PkgLength> <4-char RegionName> <FieldFlags> <FieldList...>)
    let mut i = 0usize;
    while i + 10 < body.len() {
        if body[i] == 0x5B && body[i + 1] == 0x81 {
            if let Some((pkg_len, hdr_sz)) = decode_pkg_len(body, i + 2) {
                let start = i + 2 + hdr_sz;
                let end = (i + 2 + pkg_len).min(body.len());
                if start + 5 < end {
                    let rname = &body[start..start + 4];
                    let matches_ec = ec_regions[..ec_reg_cnt].iter().any(|r| r == rname);
                    if matches_ec {
                        let mut p = start + 5; // skip RegionName(4) + FieldFlags(1)
                        let mut bit_cursor = 0usize;
                        while p < end && bit_cursor < 256 * 8 {
                            let tag = body[p];
                            if tag == 0x00 {
                                // ReservedField: 0x00 <PkgLength = bit skip>
                                if let Some((bits, h)) = decode_pkg_len(body, p + 1) {
                                    bit_cursor += bits;
                                    p += 1 + h;
                                } else {
                                    break;
                                }
                            } else if tag == 0x01 {
                                // AccessField: 0x01 <AccessType> <AccessAttrib>
                                p += 3;
                            } else if tag == 0x02 || tag == 0x03 {
                                // ConnectField / ExtendedAccessField — stop this block safely
                                break;
                            } else if p + 5 <= end && body[p..p + 4].iter().all(|&b| is_aml_name_char(b)) {
                                // NamedField: <4-char NameSeg> <PkgLength = bit width>
                                let mut fname = [0u8; 4];
                                fname.copy_from_slice(&body[p..p + 4]);
                                if let Some((bits, h)) = decode_pkg_len(body, p + 4) {
                                    let byte_off = (bit_cursor / 8).min(255) as u8;
                                    let bit_off = (bit_cursor % 8) as u8;
                                    if bits <= 32 {
                                        match_ec_field_name(&fname, byte_off, bit_off, bits as u8, out);
                                    }
                                    bit_cursor += bits;
                                    p += 4 + h;
                                } else {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                    }
                }
                if pkg_len > 2 {
                    i += 2 + hdr_sz;
                    continue;
                }
            }
        }
        i += 1;
    }
}

/// Walk ACPI RSDP -> XSDT/RSDT -> FADT (`FACP`) + `ECDT` + DSDT/SSDTs to identify
/// Laptop vs Desktop form-factor, Embedded Controller ports, S5 poweroff, and battery EC fields.
pub fn discover_acpi_power(rsdp_phys: u64) -> AcpiPowerDesc {
    let mut desc = AcpiPowerDesc::default();
    let max_mapped = crate::mm::frame::stats().max_phys_addr.max(0x1_0000_0000);
    if !is_safe_phys(rsdp_phys, 36, max_mapped) {
        return desc;
    }

    unsafe {
        let rsdp = (HHDM_BASE + rsdp_phys) as *const u8;
        if core::slice::from_raw_parts(rsdp, 8) != b"RSD PTR " {
            return desc;
        }
        let rev = *rsdp.add(15);
        desc.acpi_rev = if rev >= 2 { rev } else { 1 };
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
            return desc;
        }

        let total_len = read_u32_unaligned(table_phys + 4) as usize;
        if total_len < 36 || total_len > 65536 || !is_safe_phys(table_phys, total_len as u64, max_mapped) {
            return desc;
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
            let sdt_ptr = (HHDM_BASE + sdt_phys) as *const u8;
            let sdt_sig = core::slice::from_raw_parts(sdt_ptr, 4);
            let sdt_len = read_u32_unaligned(sdt_phys + 4) as usize;
            if sdt_len < 36
                || sdt_len > 2 * 1024 * 1024
                || !is_safe_phys(sdt_phys, sdt_len as u64, max_mapped)
            {
                continue;
            }

            if sdt_sig == b"FACP" && sdt_len >= 76 {
                // FADT byte +45: Preferred_PM_Profile (1=Desktop, 2=Mobile/Laptop, 8=Tablet)
                desc.pm_profile = *sdt_ptr.add(45);
                desc.pm1a_cnt_blk = read_u32_unaligned(sdt_phys + 64) as u16;
                desc.pm1b_cnt_blk = read_u32_unaligned(sdt_phys + 68) as u16;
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
                        scan_aml_power(aml, &mut desc);
                    }
                }
            } else if sdt_sig == b"ECDT" && sdt_len >= 60 {
                // ECDT: EC_CONTROL GAS at +36 (address at +40), EC_DATA GAS at +48 (address at +52)
                let cmd_addr = read_u64_unaligned(sdt_phys + 40) as u16;
                let data_addr = read_u64_unaligned(sdt_phys + 52) as u16;
                if cmd_addr != 0 && data_addr != 0 {
                    desc.ec_present = true;
                    desc.ec_cmd_port = cmd_addr;
                    desc.ec_data_port = data_addr;
                }
            } else if sdt_sig == b"SSDT" {
                let aml = core::slice::from_raw_parts(sdt_ptr, sdt_len);
                scan_aml_power(aml, &mut desc);
            }
        }
    }

    // Form-factor decision: FADT Preferred_PM_Profile OR ACPI Battery (`PNP0C0A`) presence
    desc.is_tablet = desc.pm_profile == 8;
    desc.is_laptop = desc.pm_profile == 2 || desc.is_tablet || desc.has_battery_dev;
    desc
}
