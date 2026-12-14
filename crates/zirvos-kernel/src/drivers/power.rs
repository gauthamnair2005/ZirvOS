//! Hardware ACPI Power Management, Laptop/Desktop Detection & Battery Driver (`drivers/power.rs`).
//!
//! Features:
//! - Automatic **Laptop vs. Desktop** identification via ACPI FADT `Preferred_PM_Profile`,
//!   `ECDT`, and DSDT/SSDT `PNP0C0A` (Control Method Battery) + `ACPI0003` (AC Adapter).
//! - Safe bounded-timeout **ACPI Embedded Controller (`0x62/0x66`)** reader using exact
//!   DSDT/SSDT `EmbeddedControl` `Field()` byte offsets for live battery percentage, charging /
//!   discharging status, AC online state, pack voltage (mV), energy (mWh), and low-battery red
//!   warning (`<= 15%` unplugged).
//! - Real **ACPI S5 hardware shutdown** via FADT `PM1a_CNT_BLK` + `\_S5` sleep package (with
//!   QEMU / Bochs / VirtualBox fallbacks) and PCI `0xCF9` / 8042 platform reset.

use crate::arch::{disable_interrupts, hlt, inb, outb, outw, Timeout};
use crate::drivers::acpi_aml::{self, AcpiEcField, AcpiPowerDesc};
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::kprintln;
use crate::sync::IrqSpinLock;
use zirvos_abi::PowerInfo;

const EC_STAT_OBF: u8 = 1 << 0;
const EC_STAT_IBF: u8 = 1 << 1;
const EC_CMD_READ: u8 = 0x80;

struct PowerState {
    acpi: AcpiPowerDesc,
    cached: PowerInfo,
    last_poll_ns: u64,
    initialized: bool,
}

static POWER: IrqSpinLock<PowerState> = IrqSpinLock::new(PowerState {
    acpi: AcpiPowerDesc {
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
    },
    cached: PowerInfo {
        form_factor: 1,
        acpi_rev: 0,
        pm_profile: 0,
        ec_present: 0,
        battery_present: 0,
        ac_online: 1,
        charging: 0,
        discharging: 0,
        critical_low: 0,
        percent: 100,
        s5_ready: 0,
        _pad: 0,
        voltage_mv: 0,
        rate_mw: 0,
        estimated_mins: 0,
        chassis_type: 0,
        remaining_mwh: 0,
        full_mwh: 0,
        design_mwh: 0,
        chassis_label: [0; 24],
        battery_model: [0; 24],
    },
    last_poll_ns: 0,
    initialized: false,
});

fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let b = s.as_bytes();
    let n = b.len().min(N);
    out[..n].copy_from_slice(&b[..n]);
    out
}

/// Safe bounded-timeout ACPI Embedded Controller byte read (`RD_EC = 0x80`).
fn ec_read_u8(cmd_port: u16, data_port: u16, offset: u8) -> Option<u8> {
    unsafe {
        let st0 = inb(cmd_port);
        if st0 == 0xFF {
            return None;
        }
        // Drain any stale OBF byte first
        if (st0 & EC_STAT_OBF) != 0 {
            let _ = inb(data_port);
        }
        let dl1 = Timeout::from_ms(2);
        while (inb(cmd_port) & EC_STAT_IBF) != 0 {
            if dl1.expired() {
                return None;
            }
            core::hint::spin_loop();
        }
        outb(cmd_port, EC_CMD_READ);

        let dl2 = Timeout::from_ms(2);
        while (inb(cmd_port) & EC_STAT_IBF) != 0 {
            if dl2.expired() {
                return None;
            }
            core::hint::spin_loop();
        }
        outb(data_port, offset);

        let dl3 = Timeout::from_ms(3);
        while (inb(cmd_port) & EC_STAT_OBF) == 0 {
            if dl3.expired() {
                return None;
            }
            core::hint::spin_loop();
        }
        Some(inb(data_port))
    }
}

fn ec_read_u16(cmd_port: u16, data_port: u16, offset: u8) -> Option<u16> {
    let lo = ec_read_u8(cmd_port, data_port, offset)? as u16;
    let hi = ec_read_u8(cmd_port, data_port, offset.wrapping_add(1))? as u16;
    Some(lo | (hi << 8))
}

fn read_ec_field(acpi: &AcpiPowerDesc, f: AcpiEcField) -> Option<u16> {
    if !f.valid || !acpi.ec_present {
        return None;
    }
    if f.bit_len == 16 {
        ec_read_u16(acpi.ec_cmd_port, acpi.ec_data_port, f.offset)
    } else if f.bit_len == 1 {
        let b = ec_read_u8(acpi.ec_cmd_port, acpi.ec_data_port, f.offset)?;
        Some(((b >> f.bit_off) & 1) as u16)
    } else {
        let b = ec_read_u8(acpi.ec_cmd_port, acpi.ec_data_port, f.offset)?;
        let mask = if f.bit_len >= 8 { 0xFF } else { (1u8 << f.bit_len) - 1 };
        Some(((b >> f.bit_off) & mask) as u16)
    }
}

fn refresh_power_locked(st: &mut PowerState, now_ns: u64) {
    let a = st.acpi;
    let mut info = PowerInfo::default();
    info.acpi_rev = a.acpi_rev;
    info.pm_profile = a.pm_profile;
    info.ec_present = u8::from(a.ec_present);
    info.s5_ready = u8::from(a.s5_valid && a.pm1a_cnt_blk != 0);
    info.chassis_type = a.pm_profile as u16;

    if a.is_tablet {
        info.form_factor = 3;
        info.chassis_label = copy_fixed("Tablet / Convertible");
    } else if a.is_laptop {
        info.form_factor = 2;
        info.chassis_label = copy_fixed("Laptop PC");
    } else {
        info.form_factor = 1;
        let lbl = match a.pm_profile {
            3 => "Workstation PC",
            4 | 5 | 7 => "Server System",
            _ => "Desktop PC",
        };
        info.chassis_label = copy_fixed(lbl);
    }

    if !a.is_laptop {
        // Desktop / Workstation / VM without ACPI battery: pure AC power
        info.battery_present = 0;
        info.ac_online = 1;
        info.percent = 100;
        info.battery_model = copy_fixed("AC Mains Power");
        st.cached = info;
        st.last_poll_ns = now_ns;
        return;
    }

    // Laptop / Mobile platform: poll ACPI Embedded Controller safely for live battery telemetry
    info.battery_present = u8::from(a.has_battery_dev || a.ec_present);
    info.battery_model = copy_fixed("ACPI Smart Battery");
    info.ac_online = 1;
    info.percent = 100;

    if a.ec_present {
        // Check if EC responds at all before reading fields
        if let Some(ec_st) = unsafe {
            let v = inb(a.ec_cmd_port);
            if v == 0xFF { None } else { Some(v) }
        } {
            let _ = ec_st;
            if let Some(ac) = read_ec_field(&a, a.f_ac) {
                info.ac_online = u8::from(ac != 0);
            }
            let rem = read_ec_field(&a, a.f_rem).filter(|&v| v > 0 && v < 65000);
            let full = read_ec_field(&a, a.f_full).filter(|&v| v > 50 && v < 65000);
            let design = read_ec_field(&a, a.f_design).filter(|&v| v > 50 && v < 65000);
            let volt = read_ec_field(&a, a.f_volt).filter(|&v| (5000..=22000).contains(&v));
            let rate = read_ec_field(&a, a.f_rate).filter(|&v| v < 60000);
            let pct_direct = read_ec_field(&a, a.f_pct).filter(|&v| v <= 100);
            let bstat = read_ec_field(&a, a.f_stat);

            if let Some(v) = volt {
                info.voltage_mv = v;
            }
            if let Some(r) = rate {
                // Signed 16-bit EC current/rate (negative = discharging on some ECs)
                let sr = r as i16;
                if sr < 0 {
                    info.rate_mw = sr.unsigned_abs();
                    info.discharging = 1;
                    info.ac_online = 0;
                } else {
                    info.rate_mw = r;
                }
            }
            if let Some(d) = design {
                info.design_mwh = (d as u32) * 10;
            }
            if let (Some(r), Some(f)) = (rem, full) {
                info.remaining_mwh = (r as u32) * 10;
                info.full_mwh = (f as u32) * 10;
                info.percent = (((r as u32) * 100) / (f as u32).max(1)).min(100) as u8;
                info.battery_present = 1;
                if info.rate_mw > 10 && info.discharging != 0 {
                    info.estimated_mins = (((r as u32) * 60) / (info.rate_mw as u32).max(1)).min(999) as u16;
                }
            } else if let Some(p) = pct_direct {
                info.percent = p as u8;
                info.battery_present = 1;
            }

            if let Some(bs) = bstat {
                // Standard ACPI _BST bits: bit 0 = discharging, bit 1 = charging, bit 2 = critical
                if (bs & 0x01) != 0 {
                    info.discharging = 1;
                    info.charging = 0;
                    info.ac_online = 0;
                } else if (bs & 0x02) != 0 {
                    info.charging = 1;
                    info.discharging = 0;
                    info.ac_online = 1;
                }
                if (bs & 0x04) != 0 {
                    info.critical_low = 1;
                }
            } else if info.ac_online != 0 && info.percent < 99 {
                info.charging = 1;
                info.discharging = 0;
            } else if info.ac_online == 0 {
                info.discharging = 1;
                info.charging = 0;
            }
        }
    }

    if info.battery_present != 0 && info.ac_online == 0 && info.percent <= 15 {
        info.critical_low = 1;
    }

    st.cached = info;
    st.last_poll_ns = now_ns;
}

pub fn init_with_acpi(rsdp_phys: u64) {
    let acpi = acpi_aml::discover_acpi_power(rsdp_phys);
    let now = crate::sched::monotonic_ns();
    {
        let mut st = POWER.lock();
        st.acpi = acpi;
        st.initialized = true;
        refresh_power_locked(&mut st, now);
    }

    drivers::register(DriverInfo {
        name: "acpi-power",
        category: "system",
        domain: DriverDomain::InKernel,
        active: true,
    });

    let snap = query_power_info();
    let chassis = core::str::from_utf8(&snap.chassis_label)
        .unwrap_or("PC")
        .trim_end_matches('\0');
    kprintln!(
        "[acpi] {} (ACPI v{}, pm_profile={}, EC={}, bat={}, AC={}, {}%, S5={})",
        chassis,
        snap.acpi_rev,
        snap.pm_profile,
        snap.ec_present != 0,
        snap.battery_present != 0,
        snap.ac_online != 0,
        snap.percent,
        snap.s5_ready != 0
    );
}

/// Query current ACPI power & battery snapshot (polls EC at most once per 2 seconds).
pub fn query_power_info() -> PowerInfo {
    let now = crate::sched::monotonic_ns();
    let Some(mut st) = POWER.try_lock() else {
        return PowerInfo::default();
    };
    if st.initialized && st.acpi.is_laptop && now.saturating_sub(st.last_poll_ns) >= 2_000_000_000 {
        refresh_power_locked(&mut st, now);
    }
    st.cached
}

/// Perform a clean hardware reboot via PCI Reset Control (`0xCF9`) and 8042 pulse (`0x64`).
pub fn reboot() -> ! {
    let _ = crate::zirvfs::sync();
    crate::drivers::splash::show_power_screen(true);
    crate::kprintln!("\n[power] Zirvium rebooting platform...");
    disable_interrupts();
    unsafe {
        // Intel ICH9 / Q35 / PCH Reset Control Register (0xCF9): Full hard reset
        outb(0xCF9, 0x06);
        // Legacy 8042 keyboard controller CPU reset line
        outb(0x64, 0xFE);
    }
    loop {
        hlt();
    }
}

/// Perform a clean shutdown via real ACPI FADT PM1a_CNT S5 (with QEMU/Bochs/VirtualBox fallbacks).
pub fn shutdown() -> ! {
    let _ = crate::zirvfs::sync();
    let (pm1a, pm1b, typa, typb, s5_ok) = {
        let st = POWER.lock();
        (
            st.acpi.pm1a_cnt_blk,
            st.acpi.pm1b_cnt_blk,
            st.acpi.s5_slp_typa,
            st.acpi.s5_slp_typb,
            st.acpi.s5_valid,
        )
    };
    crate::drivers::splash::show_power_screen(false);
    crate::kprintln!("\n[power] Zirvium powering off ZirvOS. Goodbye!");
    disable_interrupts();
    unsafe {
        if s5_ok && pm1a != 0 {
            let val_a = ((typa as u16) << 10) | (1u16 << 13);
            outw(pm1a, val_a);
            if pm1b != 0 {
                let val_b = ((typb as u16) << 10) | (1u16 << 13);
                outw(pm1b, val_b);
            }
        }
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
