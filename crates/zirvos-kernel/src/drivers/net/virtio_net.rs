//! VirtIO 1.0 Modern PCI Network Driver (`virtio-net-pci`, `1AF4:1041` / `1AF4:1000`).
//!
//! Provides high-throughput paravirtualized Gigabit/10GbE networking in QEMU/KVM & cloud VMs.

use crate::drivers::pci;
use crate::drivers::DeviceNode;
use crate::mm::{self, frame, phys_to_virt};
use core::sync::atomic::{fence, Ordering};

const VIRTIO_VENDOR: u16 = 0x1AF4;
const VIRTIO_PCI_CAP_COMMON_CFG: u8 = 1;
const VIRTIO_PCI_CAP_NOTIFY_CFG: u8 = 2;
const VIRTIO_PCI_CAP_DEVICE_CFG: u8 = 4;

const VIRTIO_STATUS_ACKNOWLEDGE: u8 = 1;
const VIRTIO_STATUS_DRIVER: u8 = 2;
const VIRTIO_STATUS_DRIVER_OK: u8 = 4;
const VIRTIO_STATUS_FEATURES_OK: u8 = 8;

const VIRTQ_DESC_F_WRITE: u16 = 2;
const Q_LEN: usize = 32;
const VIRTIO_NET_HDR_SIZE: usize = 12;

#[repr(C)]
#[derive(Clone, Copy)]
struct VirtqDesc {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

#[repr(C)]
struct VirtqAvail {
    flags: u16,
    idx: u16,
    ring: [u16; Q_LEN],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VirtqUsedElem {
    id: u32,
    len: u32,
}

#[repr(C)]
struct VirtqUsed {
    flags: u16,
    idx: u16,
    ring: [VirtqUsedElem; Q_LEN],
}

pub struct VirtioNetNic {
    pub mac: [u8; 6],
    rx_q_size: u16,
    rx_avail_virt: u64,
    rx_used_virt: u64,
    rx_bufs_virt: [u64; Q_LEN],
    rx_notify_addr: u64,
    rx_last_used: u16,
    rx_avail_idx: u16,
    tx_q_size: u16,
    tx_desc_virt: u64,
    tx_avail_virt: u64,
    tx_used_virt: u64,
    tx_buf_virt: u64,
    tx_notify_addr: u64,
    tx_avail_idx: u16,
}

impl VirtioNetNic {
    pub fn probe(dev: &DeviceNode) -> Option<Self> {
        if dev.vendor_id != VIRTIO_VENDOR
            || (dev.device_id != 0x1041 && dev.device_id != 0x1000)
            || dev.class_code != 0x02
        {
            return None;
        }
        pci::enable_bus_master(dev.bus, dev.slot, dev.func);

        let status = (pci::pci_read32(dev.bus, dev.slot, dev.func, 0x04) >> 16) as u16;
        if (status & (1 << 4)) == 0 {
            return None;
        }

        let mut common_cfg = 0u64;
        let mut notify_base = 0u64;
        let mut notify_mult = 0u32;
        let mut dev_cfg = 0u64;

        let mut cap_ptr = (pci::pci_read32(dev.bus, dev.slot, dev.func, 0x34) & 0xFC) as u8;
        let mut guard = 0;
        while cap_ptr != 0 && guard < 48 {
            guard += 1;
            let hdr = pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr);
            let cap_id = (hdr & 0xFF) as u8;
            let next = ((hdr >> 8) & 0xFC) as u8;
            if cap_id == 0x09 {
                let cfg_type = ((hdr >> 24) & 0xFF) as u8;
                let bar_idx = (pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr + 4) & 0xFF) as u8;
                let offset = pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr + 8) as u64;
                let bar_phys = pci::read_bar(dev.bus, dev.slot, dev.func, bar_idx);
                if bar_phys != 0 && (bar_phys & 1) == 0 {
                    let phys = bar_phys + offset;
                    mm::ensure_mmio_mapped(phys & !0xFFF, 0x4000);
                    let virt = phys_to_virt(phys);
                    match cfg_type {
                        VIRTIO_PCI_CAP_COMMON_CFG => common_cfg = virt,
                        VIRTIO_PCI_CAP_NOTIFY_CFG => {
                            notify_base = virt;
                            notify_mult = pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr + 16);
                        }
                        VIRTIO_PCI_CAP_DEVICE_CFG => dev_cfg = virt,
                        _ => {}
                    }
                }
            }
            cap_ptr = next;
        }
        if common_cfg == 0 || notify_base == 0 {
            return None;
        }

        unsafe {
            // Reset -> ACK -> DRIVER
            core::ptr::write_volatile((common_cfg + 0x14) as *mut u8, 0);
            core::ptr::write_volatile((common_cfg + 0x14) as *mut u8, VIRTIO_STATUS_ACKNOWLEDGE);
            core::ptr::write_volatile(
                (common_cfg + 0x14) as *mut u8,
                VIRTIO_STATUS_ACKNOWLEDGE | VIRTIO_STATUS_DRIVER,
            );

            // Negotiate VIRTIO_F_VERSION_1 (bit 32) + VIRTIO_NET_F_MAC (bit 5)
            core::ptr::write_volatile((common_cfg + 0x00) as *mut u32, 0);
            let f0 = core::ptr::read_volatile((common_cfg + 0x04) as *const u32);
            core::ptr::write_volatile((common_cfg + 0x08) as *mut u32, 0);
            core::ptr::write_volatile((common_cfg + 0x0C) as *mut u32, f0 & (1 << 5));

            core::ptr::write_volatile((common_cfg + 0x00) as *mut u32, 1);
            let f1 = core::ptr::read_volatile((common_cfg + 0x04) as *const u32);
            core::ptr::write_volatile((common_cfg + 0x08) as *mut u32, 1);
            core::ptr::write_volatile((common_cfg + 0x0C) as *mut u32, f1 & 1);

            core::ptr::write_volatile(
                (common_cfg + 0x14) as *mut u8,
                VIRTIO_STATUS_ACKNOWLEDGE | VIRTIO_STATUS_DRIVER | VIRTIO_STATUS_FEATURES_OK,
            );
            let st = core::ptr::read_volatile((common_cfg + 0x14) as *const u8);
            if (st & VIRTIO_STATUS_FEATURES_OK) == 0 {
                return None;
            }
        }

        // Read hardware MAC from device config
        let mut mac = [0x52, 0x54, 0x00, 0x12, 0x34, 0x57];
        if dev_cfg != 0 {
            for i in 0..6 {
                mac[i] = unsafe { core::ptr::read_volatile((dev_cfg + i as u64) as *const u8) };
            }
        }

        // Setup RX Queue 0
        let (rx_q_size, rx_desc_virt, rx_avail_virt, rx_used_virt, rx_notify_addr) =
            Self::setup_queue(common_cfg, notify_base, notify_mult, 0)?;
        let mut rx_bufs_virt = [0u64; Q_LEN];
        let mut rx_avail_idx = 0u16;
        let rx_descs = rx_desc_virt as *mut VirtqDesc;
        let rx_avail = rx_avail_virt as *mut VirtqAvail;
        for i in 0..(rx_q_size as usize) {
            let p = frame::alloc_zeroed_frame()?;
            rx_bufs_virt[i] = phys_to_virt(p);
            unsafe {
                *rx_descs.add(i) = VirtqDesc {
                    addr: p,
                    len: 2048,
                    flags: VIRTQ_DESC_F_WRITE,
                    next: 0,
                };
                (*rx_avail).ring[i] = i as u16;
            }
            rx_avail_idx = rx_avail_idx.wrapping_add(1);
        }
        fence(Ordering::SeqCst);
        unsafe {
            core::ptr::write_volatile(&mut (*rx_avail).idx, rx_avail_idx);
        }

        // Setup TX Queue 1
        let (tx_q_size, tx_desc_virt, tx_avail_virt, tx_used_virt, tx_notify_addr) =
            Self::setup_queue(common_cfg, notify_base, notify_mult, 1)?;
        let tx_buf_phys = frame::alloc_zeroed_frame()?;
        let tx_buf_virt = phys_to_virt(tx_buf_phys);
        unsafe {
            *(tx_desc_virt as *mut VirtqDesc) = VirtqDesc {
                addr: tx_buf_phys,
                len: 0,
                flags: 0,
                next: 0,
            };
        }

        // DRIVER_OK + kick RX queue
        unsafe {
            core::ptr::write_volatile(
                (common_cfg + 0x14) as *mut u8,
                VIRTIO_STATUS_ACKNOWLEDGE
                    | VIRTIO_STATUS_DRIVER
                    | VIRTIO_STATUS_FEATURES_OK
                    | VIRTIO_STATUS_DRIVER_OK,
            );
            fence(Ordering::SeqCst);
            core::ptr::write_volatile(rx_notify_addr as *mut u16, 0);
        }

        Some(Self {
            mac,
            rx_q_size,
            rx_avail_virt,
            rx_used_virt,
            rx_bufs_virt,
            rx_notify_addr,
            rx_last_used: 0,
            rx_avail_idx,
            tx_q_size,
            tx_desc_virt,
            tx_avail_virt,
            tx_used_virt,
            tx_buf_virt,
            tx_notify_addr,
            tx_avail_idx: 0,
        })
    }

    fn setup_queue(
        common_cfg: u64,
        notify_base: u64,
        notify_mult: u32,
        queue_idx: u16,
    ) -> Option<(u16, u64, u64, u64, u64)> {
        unsafe {
            core::ptr::write_volatile((common_cfg + 0x16) as *mut u16, queue_idx);
            let max_sz = core::ptr::read_volatile((common_cfg + 0x18) as *const u16);
            if max_sz == 0 {
                return None;
            }
            let q_size = max_sz.min(Q_LEN as u16);
            core::ptr::write_volatile((common_cfg + 0x18) as *mut u16, q_size);

            let desc_phys = frame::alloc_zeroed_frame()?;
            let avail_phys = frame::alloc_zeroed_frame()?;
            let used_phys = frame::alloc_zeroed_frame()?;

            core::ptr::write_volatile((common_cfg + 0x20) as *mut u32, desc_phys as u32);
            core::ptr::write_volatile((common_cfg + 0x24) as *mut u32, (desc_phys >> 32) as u32);
            core::ptr::write_volatile((common_cfg + 0x28) as *mut u32, avail_phys as u32);
            core::ptr::write_volatile((common_cfg + 0x2C) as *mut u32, (avail_phys >> 32) as u32);
            core::ptr::write_volatile((common_cfg + 0x30) as *mut u32, used_phys as u32);
            core::ptr::write_volatile((common_cfg + 0x34) as *mut u32, (used_phys >> 32) as u32);
            core::ptr::write_volatile((common_cfg + 0x1C) as *mut u16, 1);

            let notify_off = core::ptr::read_volatile((common_cfg + 0x1E) as *const u16);
            let notify_addr = notify_base + (notify_off as u64) * (notify_mult as u64);

            Some((
                q_size,
                phys_to_virt(desc_phys),
                phys_to_virt(avail_phys),
                phys_to_virt(used_phys),
                notify_addr,
            ))
        }
    }

    pub fn link_status(&self) -> (bool, u32) {
        (true, 1000)
    }

    pub fn send_frame(&mut self, data: &[u8]) -> bool {
        if data.is_empty() || data.len() > 1518 {
            return false;
        }
        unsafe {
            let buf = self.tx_buf_virt as *mut u8;
            // Zero 12-byte virtio_net_hdr
            core::ptr::write_bytes(buf, 0, VIRTIO_NET_HDR_SIZE);
            core::ptr::copy_nonoverlapping(data.as_ptr(), buf.add(VIRTIO_NET_HDR_SIZE), data.len());

            let desc = self.tx_desc_virt as *mut VirtqDesc;
            (*desc).len = (VIRTIO_NET_HDR_SIZE + data.len()) as u32;
            (*desc).flags = 0;

            let avail = self.tx_avail_virt as *mut VirtqAvail;
            let ring_slot = (self.tx_avail_idx as usize) % (self.tx_q_size as usize);
            (*avail).ring[ring_slot] = 0;
            self.tx_avail_idx = self.tx_avail_idx.wrapping_add(1);
            fence(Ordering::SeqCst);
            core::ptr::write_volatile(&mut (*avail).idx, self.tx_avail_idx);
            core::ptr::write_volatile(self.tx_notify_addr as *mut u16, 1);

            let used = self.tx_used_virt as *const VirtqUsed;
            for _ in 0..100_000 {
                if core::ptr::read_volatile(&(*used).idx) == self.tx_avail_idx {
                    break;
                }
                core::hint::spin_loop();
            }
        }
        true
    }

    pub fn poll_rx(&mut self, out: &mut [u8]) -> Option<usize> {
        let used = self.rx_used_virt as *const VirtqUsed;
        fence(Ordering::Acquire);
        let used_idx = unsafe { core::ptr::read_volatile(&(*used).idx) };
        if used_idx == self.rx_last_used {
            return None;
        }
        let elem = unsafe {
            core::ptr::read_volatile(&(*used).ring[(self.rx_last_used as usize) % (self.rx_q_size as usize)])
        };
        self.rx_last_used = self.rx_last_used.wrapping_add(1);

        let desc_id = (elem.id as usize) % (self.rx_q_size as usize);
        let total = elem.len as usize;
        let payload_len = if total > VIRTIO_NET_HDR_SIZE {
            (total - VIRTIO_NET_HDR_SIZE).min(out.len())
        } else {
            0
        };
        if payload_len > 0 {
            unsafe {
                core::ptr::copy_nonoverlapping(
                    (self.rx_bufs_virt[desc_id] as *const u8).add(VIRTIO_NET_HDR_SIZE),
                    out.as_mut_ptr(),
                    payload_len,
                );
            }
        }

        // Recycle descriptor back to RX avail ring
        let avail = self.rx_avail_virt as *mut VirtqAvail;
        unsafe {
            (*avail).ring[(self.rx_avail_idx as usize) % (self.rx_q_size as usize)] = desc_id as u16;
            self.rx_avail_idx = self.rx_avail_idx.wrapping_add(1);
            fence(Ordering::SeqCst);
            core::ptr::write_volatile(&mut (*avail).idx, self.rx_avail_idx);
            core::ptr::write_volatile(self.rx_notify_addr as *mut u16, 0);
        }

        if payload_len > 0 { Some(payload_len) } else { None }
    }
}
