//! Generic PCI / PCIe Configuration Bus Enumerator (Mechanism #1: 0xCF8 / 0xCFC).
//!
//! Discovers bridges, storage controllers (AHCI/NVMe/IDE), VirtIO devices,
//! display adapters, network NICs, USB controllers, and audio codecs on boot.

use crate::arch::hw::{pci_cfg_read32, pci_cfg_write32};
use crate::drivers::{self, DeviceNode, DriverDomain, DriverInfo};

#[inline]
pub fn pci_read32(bus: u8, slot: u8, func: u8, offset: u8) -> u32 {
    let addr: u32 = (1u32 << 31)
        | ((bus as u32) << 16)
        | (((slot & 0x1F) as u32) << 11)
        | (((func & 0x07) as u32) << 8)
        | ((offset & 0xFC) as u32);
    pci_cfg_read32(addr)
}

#[inline]
pub fn pci_write32(bus: u8, slot: u8, func: u8, offset: u8, value: u32) {
    let addr: u32 = (1u32 << 31)
        | ((bus as u32) << 16)
        | (((slot & 0x1F) as u32) << 11)
        | (((func & 0x07) as u32) << 8)
        | ((offset & 0xFC) as u32);
    pci_cfg_write32(addr, value);
}

/// Enable PCI Memory Space (bit 1) and Bus Mastering DMA (bit 2) on a PCI function.
pub fn enable_bus_master(bus: u8, slot: u8, func: u8) {
    let cmd = pci_read32(bus, slot, func, 0x04);
    pci_write32(bus, slot, func, 0x04, cmd | (1 << 1) | (1 << 2));
}

/// Enable PCI I/O Space (bit 0), Memory Space (bit 1), and Bus Mastering DMA (bit 2).
pub fn enable_io_bus_master(bus: u8, slot: u8, func: u8) {
    let cmd = pci_read32(bus, slot, func, 0x04);
    pci_write32(bus, slot, func, 0x04, cmd | 0x07);
}

/// Wake a PCI function out of D3hot/D2/D1 into power state D0 via PCI PM Capability (Cap ID 0x01).
pub fn ensure_d0(bus: u8, slot: u8, func: u8) {
    let status = (pci_read32(bus, slot, func, 0x04) >> 16) as u16;
    if (status & (1 << 4)) == 0 {
        return;
    }
    let mut cap = (pci_read32(bus, slot, func, 0x34) & 0xFC) as u8;
    for _ in 0..32 {
        if cap == 0 || cap < 0x40 || cap == 0xFC {
            break;
        }
        let hdr = pci_read32(bus, slot, func, cap);
        let cap_id = (hdr & 0xFF) as u8;
        let next = ((hdr >> 8) & 0xFC) as u8;
        if cap_id == 0x01 {
            let pmcsr = pci_read32(bus, slot, func, cap + 4);
            if (pmcsr & 0x03) != 0 {
                pci_write32(bus, slot, func, cap + 4, pmcsr & !0x03);
                crate::arch::busy_wait_ms(12);
            }
            break;
        }
        cap = next;
    }
}

/// Disable PCIe ASPM (L0s/L1) and Clock Power Management via PCIe Capability (`Cap ID 0x10`, Link Control `+0x10`).
/// Essential for Realtek RTL8723DE on HP/Lenovo laptops where BIOS-enabled ASPM L1 drops MMIO/DMA to `0xEA`/`0xFF`.
pub fn disable_pcie_aspm(bus: u8, slot: u8, func: u8) {
    let status = (pci_read32(bus, slot, func, 0x04) >> 16) as u16;
    if (status & (1 << 4)) == 0 {
        return;
    }
    let mut cap = (pci_read32(bus, slot, func, 0x34) & 0xFC) as u8;
    for _ in 0..32 {
        if cap == 0 || cap < 0x40 || cap == 0xFC {
            break;
        }
        let hdr = pci_read32(bus, slot, func, cap);
        let cap_id = (hdr & 0xFF) as u8;
        let next = ((hdr >> 8) & 0xFC) as u8;
        if cap_id == 0x10 {
            // Link Control is lower 16 bits at cap + 0x10: clear ASPM Control (bits 1:0) and ClockPM (bit 8)
            let lnk = pci_read32(bus, slot, func, cap + 0x10);
            let cleared = lnk & !0x0103;
            if cleared != lnk {
                pci_write32(bus, slot, func, cap + 0x10, cleared);
                crate::arch::busy_wait_ms(2);
            }
            break;
        }
        cap = next;
    }
}

/// Probe the byte size of PCI MMIO BAR `index` (0..=5) via standard write-all-1s mask probe.
pub fn probe_bar_size(bus: u8, slot: u8, func: u8, index: u8) -> u64 {
    let off = 0x10 + (index * 4);
    let orig_low = pci_read32(bus, slot, func, off);
    if (orig_low & 1) != 0 {
        return 0; // I/O BAR, not MMIO
    }
    let is_64 = ((orig_low >> 1) & 0x3) == 2 && index < 5;
    let orig_high = if is_64 { pci_read32(bus, slot, func, off + 4) } else { 0 };

    // Disable memory decode briefly while probing size mask
    let orig_cmd = pci_read32(bus, slot, func, 0x04);
    pci_write32(bus, slot, func, 0x04, orig_cmd & !(1 << 1));

    pci_write32(bus, slot, func, off, 0xFFFF_FFFF);
    let mask_low = pci_read32(bus, slot, func, off) & !0xF;
    let mask_high = if is_64 {
        pci_write32(bus, slot, func, off + 4, 0xFFFF_FFFF);
        pci_read32(bus, slot, func, off + 4)
    } else {
        0xFFFF_FFFF
    };

    // Restore original BAR and command register immediately
    pci_write32(bus, slot, func, off, orig_low);
    if is_64 {
        pci_write32(bus, slot, func, off + 4, orig_high);
    }
    pci_write32(bus, slot, func, 0x04, orig_cmd);

    let full_mask = ((mask_high as u64) << 32) | (mask_low as u64);
    if full_mask == 0 {
        0
    } else {
        (!full_mask).wrapping_add(1)
    }
}

/// Read BAR `index` (0..=5) physical base address (supporting 64-bit MMIO BARs).
pub fn read_bar(bus: u8, slot: u8, func: u8, index: u8) -> u64 {
    let off = 0x10 + (index * 4);
    let low = pci_read32(bus, slot, func, off);
    if (low & 1) == 1 {
        (low & !0x3) as u64
    } else if ((low >> 1) & 0x3) == 2 && index < 5 {
        let high = pci_read32(bus, slot, func, off + 4) as u64;
        (high << 32) | ((low & !0xF) as u64)
    } else {
        (low & !0xF) as u64
    }
}

fn vendor_name(vendor_id: u16) -> &'static str {
    match vendor_id {
        0x8086 => "Intel",
        0x1022 => "AMD",
        0x1234 => "QEMU/Bochs",
        0x1AF4 => "VirtIO",
        0x1B36 => "RedHat/QEMU",
        0x10DE => "NVIDIA",
        0x1002 => "ATI/AMD",
        0x10EC => "Realtek",
        0x15AD => "VMware",
        0x80EE => "VirtualBox",
        _ => "Generic",
    }
}

fn class_name(class: u8, subclass: u8, prog_if: u8) -> &'static str {
    match (class, subclass) {
        (0x01, 0x01) => "Storage:IDE",
        (0x01, 0x06) => "Storage:AHCI-SATA",
        (0x01, 0x08) => "Storage:NVMe",
        (0x01, _) => "Storage:Mass",
        (0x02, 0x00) => "Network:Ethernet",
        (0x02, _) => "Network:Other",
        (0x03, 0x00) => "Display:VGA",
        (0x03, _) => "Display:GPU",
        (0x04, 0x01) => "Audio:AC97",
        (0x04, 0x03) => "Audio:HDA",
        (0x04, _) => "Multimedia",
        (0x06, 0x00) => "Bridge:Host",
        (0x06, 0x01) => "Bridge:ISA",
        (0x06, 0x04) => "Bridge:PCI-PCI",
        (0x06, _) => "Bridge:Other",
        (0x0C, 0x03) => match prog_if {
            0x30 => "USB:xHCI",
            0x20 => "USB:EHCI",
            _ => "USB:Controller",
        },
        (0x0C, 0x05) => "Bus:SMBus",
        (0x0C, 0x80) => "Bus:SerialIO-I2C",
        (0x0C, _) => "Bus:Serial",
        _ => "PCI:Device",
    }
}

fn match_generic_driver(vendor_id: u16, class: u8, subclass: u8, prog_if: u8) -> &'static str {
    if vendor_id == 0x1AF4 {
        return "virtio-generic";
    }
    match (class, subclass) {
        (0x01, 0x06) => "ahci-generic",
        (0x01, 0x08) => "nvme-generic",
        (0x02, 0x00) => "nic-generic",
        (0x03, _) => "gop-fbcon",
        (0x04, 0x01) => "ac97-audio",
        (0x04, 0x03) => "hda-audio",
        (0x06, _) => "pci-bus",
        (0x0C, 0x03) if prog_if == 0x30 => "xhci-usb-hid",
        (0x0C, 0x05) => "smbus-generic",
        (0x0C, 0x80) if vendor_id == 0x8086 => "intel-i2c-hid",
        _ => "unbound",
    }
}

/// Enumerate PCI buses 0..=15 (covers modern Intel/AMD laptops, q35/i440fx + bridged hierarchies).
pub fn init() -> usize {
    drivers::register(DriverInfo {
        name: "pci-bus",
        category: "bus",
        domain: DriverDomain::InKernel,
        active: true,
    });

    let mut count = 0usize;
    for bus in 0u8..16 {
        for slot in 0u8..32 {
            let id0 = pci_read32(bus, slot, 0, 0x00);
            let vendor0 = (id0 & 0xFFFF) as u16;
            // On Intel PCH (bus 0, slots 0x14..0x1F such as Serial IO I2C 00:15.x / 00:19.x),
            // BIOS often hides Function 0 while leaving Function 1..3 enabled (e.g., touchpad on 00:15.1).
            let force_multifunc = bus == 0 && (0x14..=0x1F).contains(&slot);
            if (vendor0 == 0xFFFF || vendor0 == 0x0000) && !force_multifunc {
                continue;
            }
            let max_func = if force_multifunc {
                8
            } else {
                let header_type = ((pci_read32(bus, slot, 0, 0x0C) >> 16) & 0xFF) as u8;
                if (header_type & 0x80) != 0 { 8 } else { 1 }
            };

            for func in 0u8..max_func {
                let id = pci_read32(bus, slot, func, 0x00);
                let vendor_id = (id & 0xFFFF) as u16;
                let device_id = ((id >> 16) & 0xFFFF) as u16;
                if vendor_id == 0xFFFF || vendor_id == 0x0000 {
                    continue;
                }

                let class_reg = pci_read32(bus, slot, func, 0x08);
                let class_code = ((class_reg >> 24) & 0xFF) as u8;
                let subclass = ((class_reg >> 16) & 0xFF) as u8;
                let prog_if = ((class_reg >> 8) & 0xFF) as u8;
                let irq = (pci_read32(bus, slot, func, 0x3C) & 0xFF) as u8;

                let bar0_low = pci_read32(bus, slot, func, 0x10);
                let bar0 = if (bar0_low & 1) == 0 && ((bar0_low >> 1) & 0x3) == 2 {
                    let bar1 = pci_read32(bus, slot, func, 0x14) as u64;
                    ((bar1) << 32) | ((bar0_low & !0xF) as u64)
                } else if (bar0_low & 1) == 1 {
                    (bar0_low & !0x3) as u64
                } else {
                    (bar0_low & !0xF) as u64
                };

                drivers::register_device(DeviceNode {
                    bus,
                    slot,
                    func,
                    irq,
                    vendor_id,
                    device_id,
                    class_code,
                    subclass,
                    prog_if,
                    bar0,
                    class_name: class_name(class_code, subclass, prog_if),
                    vendor_name: vendor_name(vendor_id),
                    driver_name: match_generic_driver(vendor_id, class_code, subclass, prog_if),
                });
                count += 1;
            }
        }
    }
    count
}
