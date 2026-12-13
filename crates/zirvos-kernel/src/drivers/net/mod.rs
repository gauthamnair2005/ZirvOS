//! Hardware Network Interface Card (NIC) Driver Abstraction Layer (`drivers/net`).
//!
//! Cleanly separates physical PCI/PCIe NIC hardware drivers from the **ZirvNet**
//! TCP/IP protocol stack (`crate::zirvnet`).
//!
//! Supported PCI/PCIe Ethernet Controllers (auto-probed):
//! - **Intel E1000 / E1000e** (`8086:100E/100F/10D3/...` — QEMU, VirtualBox, VMware, bare metal)
//! - **VirtIO 1.0 Modern Net** (`1AF4:1041/1000` — QEMU/KVM & cloud)
//! - **Realtek RTL8139** (`10EC:8139` — QEMU, VirtualBox, legacy PCI)

pub mod e1000;
pub mod rtl8139;
pub mod rtl8168;
pub mod virtio_net;

use crate::drivers::{self, DriverDomain, DriverInfo};
use e1000::E1000Nic;
use rtl8139::Rtl8139Nic;
use rtl8168::Rtl8168Nic;
use virtio_net::VirtioNetNic;

/// Uniform hardware NIC driver contract consumed by **ZirvNet**.
pub trait NetDriver {
    fn is_present(&self) -> bool;
    fn mac(&self) -> [u8; 6];
    fn names(&self) -> (&'static str, &'static str);
    fn mtu(&self) -> u16;
    fn link_status(&self) -> (bool, u32);
    fn send_frame(&mut self, frame: &[u8]) -> bool;
    fn poll_rx(&mut self, out: &mut [u8]) -> Option<usize>;
}

/// Concrete bound PCI/PCIe or USB NIC device instance owned by **ZirvNet**.
pub enum ActiveNic {
    None,
    E1000(E1000Nic),
    Virtio(VirtioNetNic),
    Rtl8168(Rtl8168Nic),
    Rtl8139(Rtl8139Nic),
    Wifi,
    AndroidUsb,
}

impl NetDriver for ActiveNic {
    #[inline]
    fn is_present(&self) -> bool {
        match self {
            ActiveNic::None => false,
            ActiveNic::Wifi => crate::drivers::wifi::is_present(),
            ActiveNic::AndroidUsb => crate::drivers::usb_android::is_tether_present(),
            _ => true,
        }
    }

    #[inline]
    fn mac(&self) -> [u8; 6] {
        match self {
            ActiveNic::None => [0; 6],
            ActiveNic::E1000(n) => n.mac,
            ActiveNic::Virtio(n) => n.mac,
            ActiveNic::Rtl8168(n) => n.mac,
            ActiveNic::Rtl8139(n) => n.mac,
            ActiveNic::Wifi => crate::drivers::wifi::mac_addr(),
            ActiveNic::AndroidUsb => crate::drivers::usb_android::tether_mac(),
        }
    }

    #[inline]
    fn names(&self) -> (&'static str, &'static str) {
        match self {
            ActiveNic::None => ("No Network Adapter", "none"),
            ActiveNic::E1000(n) => (n.adapter_name, "e1000-net"),
            ActiveNic::Virtio(_) => ("VirtIO Paravirtual Ethernet", "virtio-net"),
            ActiveNic::Rtl8168(n) => (n.adapter_name, "rtl8168-net"),
            ActiveNic::Rtl8139(_) => ("Realtek RTL8139 Fast Ethernet", "rtl8139-net"),
            ActiveNic::Wifi => (crate::drivers::wifi::chip_name(), "rtl8723de-wifi"),
            ActiveNic::AndroidUsb => (
                crate::drivers::usb_android::tether_adapter_name(),
                "android-usb-net",
            ),
        }
    }

    #[inline]
    fn mtu(&self) -> u16 {
        1500
    }

    #[inline]
    fn link_status(&self) -> (bool, u32) {
        match self {
            ActiveNic::None => (false, 0),
            ActiveNic::E1000(n) => n.link_status(),
            ActiveNic::Virtio(n) => n.link_status(),
            ActiveNic::Rtl8168(n) => n.link_status(),
            ActiveNic::Rtl8139(n) => n.link_status(),
            ActiveNic::Wifi => (crate::drivers::wifi::is_associated(), 150),
            ActiveNic::AndroidUsb => (crate::drivers::usb_android::is_tether_present(), 480),
        }
    }

    #[inline]
    fn send_frame(&mut self, frame: &[u8]) -> bool {
        match self {
            ActiveNic::None => false,
            ActiveNic::E1000(n) => n.send_frame(frame),
            ActiveNic::Virtio(n) => n.send_frame(frame),
            ActiveNic::Rtl8168(n) => n.send_frame(frame),
            ActiveNic::Rtl8139(n) => n.send_frame(frame),
            ActiveNic::Wifi => crate::drivers::wifi::net_send_ethernet(frame),
            ActiveNic::AndroidUsb => crate::drivers::usb_android::tether_send_ethernet(frame),
        }
    }

    #[inline]
    fn poll_rx(&mut self, out: &mut [u8]) -> Option<usize> {
        match self {
            ActiveNic::None => None,
            ActiveNic::E1000(n) => n.poll_rx(out),
            ActiveNic::Virtio(n) => n.poll_rx(out),
            ActiveNic::Rtl8168(n) => n.poll_rx(out),
            ActiveNic::Rtl8139(n) => n.poll_rx(out),
            ActiveNic::Wifi => crate::drivers::wifi::net_poll_ethernet(out),
            ActiveNic::AndroidUsb => crate::drivers::usb_android::tether_poll_ethernet(out),
        }
    }
}

/// Probe the PCI/PCIe bus for supported network adapters and register the active NIC driver.
pub fn probe_primary_nic() -> ActiveNic {
    let devices = drivers::snapshot_devices();

    // Prefer VirtIO-Net, then Intel E1000/E1000e, then Realtek RTL8168/8111 GbE, then RTL8139.
    for dev in &devices {
        if dev.class_code != 0x02 {
            continue;
        }
        if let Some(n) = VirtioNetNic::probe(dev) {
            let nic = ActiveNic::Virtio(n);
            register_nic_driver(&nic);
            return nic;
        }
    }
    for dev in &devices {
        if dev.class_code != 0x02 {
            continue;
        }
        if let Some(n) = E1000Nic::probe(dev) {
            let nic = ActiveNic::E1000(n);
            register_nic_driver(&nic);
            return nic;
        }
    }
    for dev in &devices {
        if dev.class_code != 0x02 {
            continue;
        }
        if let Some(n) = Rtl8168Nic::probe(dev) {
            let nic = ActiveNic::Rtl8168(n);
            register_nic_driver(&nic);
            return nic;
        }
    }
    for dev in &devices {
        if dev.class_code != 0x02 {
            continue;
        }
        if let Some(n) = Rtl8139Nic::probe(dev) {
            let nic = ActiveNic::Rtl8139(n);
            register_nic_driver(&nic);
            return nic;
        }
    }

    ActiveNic::None
}

fn register_nic_driver(nic: &ActiveNic) {
    let (_, drv_name) = nic.names();
    drivers::register(DriverInfo {
        name: drv_name,
        category: "network",
        domain: DriverDomain::InKernel,
        active: true,
    });
}
