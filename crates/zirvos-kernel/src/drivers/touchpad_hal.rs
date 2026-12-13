//! Unified **Touchpad Generic HAL** (`touchpad-hal`) for Bare-Metal Laptops & VMs (`#![no_std]`).
//!
//! Abstracts all physical touchpad & precision pointer transports behind one clean HAL:
//! - **Intel LPSS / AMD FCH / Generic DesignWare I2C-HID** (ELAN, Synaptics, ALPS, Goodix,
//!   FocalTech, PixArt, Cirque Precision Touchpads & Mouse Emulation)
//! - **PS/2 Extended Touchpad Protocols** (Synaptics, ELAN PS/2, ALPS GlidePoint, IntelliMouse
//!   4-byte scroll wheel, and universal 3-byte PS/2 fallback with anti-desync)
//! - **USB HID Touchpad / Precision Pointer** (via xHCI HID report parser)
//!
//! Provides unified gesture filtering (tap-to-click, 2-finger scroll, natural scroll toggle,
//! sensitivity scaling, palm rejection) and detailed hardware probe diagnostics.

use alloc::format;
use alloc::string::String;
use crate::drivers::{self, zpk, DriverDomain, DriverInfo};
use crate::sync::IrqSpinLock;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchpadTransport {
    None,
    I2cHid,
    Ps2Synaptics,
    Ps2Elan,
    Ps2Alps,
    Ps2Generic,
    UsbHid,
}

impl TouchpadTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            TouchpadTransport::None => "None",
            TouchpadTransport::I2cHid => "I2C-HID (LPSS/DesignWare)",
            TouchpadTransport::Ps2Synaptics => "PS/2 Synaptics TouchPad",
            TouchpadTransport::Ps2Elan => "PS/2 ELAN Touchpad",
            TouchpadTransport::Ps2Alps => "PS/2 ALPS GlidePoint",
            TouchpadTransport::Ps2Generic => "PS/2 Generic AUX Touchpad",
            TouchpadTransport::UsbHid => "USB HID Touchpad",
        }
    }
}

#[allow(dead_code)]
struct TouchpadHalState {
    transport: TouchpadTransport,
    vendor_id: u16,
    product_id: u16,
    i2c_addr: u8,
    vendor_name: String,
    tap_to_click: bool,
    two_finger_scroll: bool,
    natural_scroll: bool,
    palm_reject: bool,
    sensitivity_pct: u16,
    max_contacts: u8,
    i2c_bus_count: u8,
}

impl TouchpadHalState {
    const fn new() -> Self {
        Self {
            transport: TouchpadTransport::None,
            vendor_id: 0,
            product_id: 0,
            i2c_addr: 0,
            vendor_name: String::new(),
            tap_to_click: true,
            two_finger_scroll: true,
            natural_scroll: false,
            palm_reject: true,
            sensitivity_pct: 100,
            max_contacts: 2,
            i2c_bus_count: 0,
        }
    }
}

static HAL: IrqSpinLock<TouchpadHalState> = IrqSpinLock::new(TouchpadHalState::new());
static HAL_READY: AtomicBool = AtomicBool::new(false);
static PACKET_COUNT: AtomicU64 = AtomicU64::new(0);

/// Initialize the Touchpad Generic HAL registry.
pub fn init() {
    HAL_READY.store(true, Ordering::Release);
    drivers::register(DriverInfo {
        name: "touchpad-hal-generic",
        category: "input",
        domain: DriverDomain::InKernel,
        active: true,
    });
}

/// Record how many I2C host controllers were probed by `i2c_hid`.
pub fn set_i2c_bus_count(count: usize) {
    HAL.lock().i2c_bus_count = count.min(255) as u8;
}

/// Register a discovered touchpad transport with the Generic HAL (higher-priority I2C-HID
/// automatically takes precedence over legacy PS/2 generic emulation).
pub fn register_device(
    transport: TouchpadTransport,
    vendor_id: u16,
    product_id: u16,
    i2c_addr: u8,
    max_contacts: u8,
) {
    let mut st = HAL.lock();
    let priority = |t: TouchpadTransport| -> u8 {
        match t {
            TouchpadTransport::None => 0,
            TouchpadTransport::Ps2Generic => 1,
            TouchpadTransport::Ps2Alps | TouchpadTransport::Ps2Elan | TouchpadTransport::Ps2Synaptics => 2,
            TouchpadTransport::UsbHid => 3,
            TouchpadTransport::I2cHid => 4,
        }
    };
    if priority(transport) < priority(st.transport) {
        return;
    }
    st.transport = transport;
    st.vendor_id = vendor_id;
    st.product_id = product_id;
    st.i2c_addr = i2c_addr;
    st.max_contacts = max_contacts.max(1);
    st.vendor_name = if vendor_id != 0 {
        zpk::lookup_touchpad_vendor(vendor_id).unwrap_or_else(|| {
            format!("HID Touchpad ({:04X}:{:04X})", vendor_id, product_id)
        })
    } else {
        String::from(transport.as_str())
    };
}

/// Record a processed touchpad motion/gesture packet.
#[inline]
pub fn record_packet() {
    PACKET_COUNT.fetch_add(1, Ordering::Relaxed);
}

#[allow(dead_code)]
#[inline]
pub fn tap_to_click_enabled() -> bool {
    HAL.lock().tap_to_click
}

#[inline]
pub fn natural_scroll_enabled() -> bool {
    HAL.lock().natural_scroll
}

#[allow(dead_code)]
pub fn set_options(tap_to_click: bool, two_finger_scroll: bool, natural_scroll: bool, sensitivity_pct: u16) {
    let mut st = HAL.lock();
    st.tap_to_click = tap_to_click;
    st.two_finger_scroll = two_finger_scroll;
    st.natural_scroll = natural_scroll;
    st.sensitivity_pct = sensitivity_pct.clamp(40, 250);
}

/// Format a crisp single-line or detailed Touchpad HAL hardware summary for `hwprobe` / Settings.
pub fn summary_line() -> String {
    let st = HAL.lock();
    let pkts = PACKET_COUNT.load(Ordering::Relaxed);
    if st.transport == TouchpadTransport::None {
        return format!(
            "Generic Standby (I2C buses={}, PS/2+USB fallback active, pkts={})",
            st.i2c_bus_count, pkts
        );
    }
    let tr = st.transport.as_str();
    if st.vendor_name == tr {
        format!(
            "{} (addr=0x{:02X}, contacts={}, tap={}, 2f-scroll={}, pkts={})",
            tr,
            st.i2c_addr,
            st.max_contacts,
            if st.tap_to_click { "ON" } else { "OFF" },
            if st.two_finger_scroll { "ON" } else { "OFF" },
            pkts
        )
    } else {
        format!(
            "{} [{}] (addr=0x{:02X}, contacts={}, tap={}, 2f-scroll={}, pkts={})",
            st.vendor_name,
            tr,
            st.i2c_addr,
            st.max_contacts,
            if st.tap_to_click { "ON" } else { "OFF" },
            if st.two_finger_scroll { "ON" } else { "OFF" },
            pkts
        )
    }
}
