//! Zirvium Hybrid & Generic Driver Framework.
//!
//! Core latency-critical drivers (UART, GOP Console, PS/2 Keyboard, PCI Bus, CMOS RTC,
//! RAMBlock Storage, Power Control, APIC Timer) operate in-kernel behind a unified
//! device & driver registry, while higher-level drivers can run in isolated Ring-3 tasks.

pub mod acpi_aml;
pub mod ahci;
pub mod audio;
pub mod bt_audio;
pub mod bt_hci;
pub mod console;
pub mod edid;
pub mod gpu;
pub mod hid_parse;
pub mod i2c_hid;
pub mod intel_gpu;
pub mod keyboard;
pub mod mouse;
pub mod net;
pub mod nvme;
pub mod pci;
pub mod power;
pub mod rtc;
pub mod serial;
pub mod splash;
pub mod storage;
pub mod touchpad_hal;
pub mod usb_android;
pub mod usb_storage;
pub mod virtio_gpu;
pub mod virtio_input;
pub mod wifi;
pub mod wifi_rtl8723d_tables;
pub mod xhci;
pub mod zpk;

use alloc::vec::Vec;
use crate::sync::IrqSpinLock;
use zirvos_abi::{DeviceRecord, DriverRecord};

#[derive(Debug, Clone, Copy)]
pub enum DriverDomain {
    InKernel,
    #[allow(dead_code)]
    UserSpace,
}

impl DriverDomain {
    pub fn as_str(self) -> &'static str {
        match self {
            DriverDomain::InKernel => "InKernel",
            DriverDomain::UserSpace => "UserSpace",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DriverInfo {
    pub name: &'static str,
    pub category: &'static str,
    pub domain: DriverDomain,
    pub active: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct DeviceNode {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub irq: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_code: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub bar0: u64,
    pub class_name: &'static str,
    pub vendor_name: &'static str,
    pub driver_name: &'static str,
}

static DRIVERS: IrqSpinLock<Vec<DriverInfo>> = IrqSpinLock::new(Vec::new());
static DEVICES: IrqSpinLock<Vec<DeviceNode>> = IrqSpinLock::new(Vec::new());

fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let bytes = s.as_bytes();
    let len = bytes.len().min(N);
    out[..len].copy_from_slice(&bytes[..len]);
    out
}

pub fn register(info: DriverInfo) {
    DRIVERS.lock().push(info);
}

pub fn register_device(dev: DeviceNode) {
    DEVICES.lock().push(dev);
}

#[allow(dead_code)]
pub fn list() -> Vec<DriverInfo> {
    DRIVERS.lock().clone()
}

pub fn snapshot_devices() -> Vec<DeviceNode> {
    DEVICES.lock().clone()
}

pub fn device_count() -> usize {
    DEVICES.lock().len()
}

pub fn driver_count() -> usize {
    DRIVERS.lock().len()
}

pub fn list_driver_records(max: usize) -> Vec<DriverRecord> {
    let drvs = DRIVERS.lock();
    drvs.iter()
        .take(max)
        .map(|d| DriverRecord {
            name: copy_fixed::<24>(d.name),
            category: copy_fixed::<16>(d.category),
            domain: copy_fixed::<12>(d.domain.as_str()),
            active: if d.active { 1 } else { 0 },
            _pad: [0; 3],
        })
        .collect()
}

pub fn list_device_records(max: usize) -> Vec<DeviceRecord> {
    let devs = DEVICES.lock();
    devs.iter()
        .take(max)
        .map(|d| DeviceRecord {
            bus: d.bus,
            slot: d.slot,
            func: d.func,
            irq: d.irq,
            vendor_id: d.vendor_id,
            device_id: d.device_id,
            class_code: d.class_code,
            subclass: d.subclass,
            prog_if: d.prog_if,
            _pad: 0,
            bar0: d.bar0,
            class_name: copy_fixed::<24>(d.class_name),
            vendor_name: copy_fixed::<16>(d.vendor_name),
            driver_name: copy_fixed::<16>(d.driver_name),
        })
        .collect()
}
