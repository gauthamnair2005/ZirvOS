//! Realtek RTL8139 Fast Ethernet PCI Driver (`10EC:8139`).
//!
//! Works across QEMU (`-device rtl8139`), VirtualBox, and legacy/embedded Realtek hardware.

use crate::arch::{inb, inw, outb, outl, outw};
use crate::drivers::pci;
use crate::drivers::DeviceNode;
use crate::mm::{frame, phys_to_virt};
use core::sync::atomic::{fence, Ordering};

const REG_IDR0: u16 = 0x00;
const REG_TSD0: u16 = 0x10;
const REG_TSAD0: u16 = 0x20;
const REG_RBSTART: u16 = 0x30;
const REG_CMD: u16 = 0x37;
const REG_CAPR: u16 = 0x38;
const REG_IMR: u16 = 0x3C;
const REG_ISR: u16 = 0x3E;
const REG_RCR: u16 = 0x44;
const REG_CONFIG1: u16 = 0x52;
const REG_BMCR: u16 = 0x62;
const REG_BMSR: u16 = 0x64;

const RX_RING_SIZE: usize = 8192;

pub struct Rtl8139Nic {
    io_base: u16,
    pub mac: [u8; 6],
    rx_buf_virt: u64,
    rx_offset: usize,
    tx_bufs_phys: [u64; 4],
    tx_bufs_virt: [u64; 4],
    tx_cur: usize,
}

impl Rtl8139Nic {
    pub fn probe(dev: &DeviceNode) -> Option<Self> {
        if dev.vendor_id != 0x10EC || dev.device_id != 0x8139 {
            return None;
        }
        let bar0 = pci::read_bar(dev.bus, dev.slot, dev.func, 0);
        if bar0 == 0 || bar0 > 0xFFFF {
            return None;
        }
        pci::enable_io_bus_master(dev.bus, dev.slot, dev.func);
        let io = bar0 as u16;

        // Power on and software reset
        unsafe {
            outb(io + REG_CONFIG1, 0x00);
            outb(io + REG_CMD, 0x10);
            for _ in 0..50_000 {
                if (inb(io + REG_CMD) & 0x10) == 0 {
                    break;
                }
                core::hint::spin_loop();
            }
        }

        // Read hardware MAC
        let mut mac = [0u8; 6];
        for i in 0..6u16 {
            mac[i as usize] = unsafe { inb(io + REG_IDR0 + i) };
        }

        // Allocate contiguous 16 KiB (4 pages) for 8 KiB + wrap RX ring buffer
        let rx_phys = frame::alloc_contiguous(4)?;
        let rx_virt = phys_to_virt(rx_phys);
        unsafe {
            core::ptr::write_bytes(rx_virt as *mut u8, 0, 4 * 4096);
        }

        let mut tx_bufs_phys = [0u64; 4];
        let mut tx_bufs_virt = [0u64; 4];
        for i in 0..4 {
            let p = frame::alloc_zeroed_frame_below_4g()?;
            tx_bufs_phys[i] = p;
            tx_bufs_virt[i] = phys_to_virt(p);
        }

        unsafe {
            outl(io + REG_RBSTART, rx_phys as u32);
            outw(io + REG_IMR, 0x0000); // Polling mode
            outw(io + REG_ISR, 0xFFFF);
            // Accept Broadcast + Multicast + My Physical + Promiscuous + WRAP (bit 7)
            outl(io + REG_RCR, 0x0000_008F);
            // Enable RX & TX
            outb(io + REG_CMD, 0x0C);
            let _ = inw(io + REG_BMCR);
        }

        fence(Ordering::SeqCst);
        Some(Self {
            io_base: io,
            mac,
            rx_buf_virt: rx_virt,
            rx_offset: 0,
            tx_bufs_phys,
            tx_bufs_virt,
            tx_cur: 0,
        })
    }

    pub fn link_status(&self) -> (bool, u32) {
        let bmsr = unsafe { inw(self.io_base + REG_BMSR) };
        let up = (bmsr & (1 << 2)) != 0 || bmsr == 0xFFFF;
        (up, if up { 100 } else { 0 })
    }

    pub fn send_frame(&mut self, data: &[u8]) -> bool {
        if data.is_empty() || data.len() > 1518 {
            return false;
        }
        let slot = self.tx_cur;
        let len = data.len().max(60);
        unsafe {
            let dst = self.tx_bufs_virt[slot] as *mut u8;
            core::ptr::write_bytes(dst, 0, len);
            core::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            fence(Ordering::SeqCst);
            outl(self.io_base + REG_TSAD0 + (slot as u16) * 4, self.tx_bufs_phys[slot] as u32);
            outl(self.io_base + REG_TSD0 + (slot as u16) * 4, (len as u32) & 0x1FFF);
        }
        self.tx_cur = (self.tx_cur + 1) % 4;
        true
    }

    pub fn poll_rx(&mut self, out: &mut [u8]) -> Option<usize> {
        let cmd = unsafe { inb(self.io_base + REG_CMD) };
        if (cmd & 0x01) != 0 {
            return None; // BUFE = RX buffer empty
        }
        let base = self.rx_buf_virt as *const u8;
        let hdr = unsafe {
            core::ptr::read_unaligned(base.add(self.rx_offset) as *const u32)
        };
        let status = (hdr & 0xFFFF) as u16;
        let pkt_len = ((hdr >> 16) & 0xFFFF) as usize;
        if (status & 1) == 0 || pkt_len < 4 || pkt_len > 2048 {
            return None;
        }

        let payload_len = (pkt_len - 4).min(out.len());
        unsafe {
            core::ptr::copy_nonoverlapping(
                base.add(self.rx_offset + 4),
                out.as_mut_ptr(),
                payload_len,
            );
        }
        self.rx_offset = (self.rx_offset + pkt_len + 4 + 3) & !3;
        self.rx_offset %= RX_RING_SIZE;
        unsafe {
            outw(self.io_base + REG_CAPR, self.rx_offset.wrapping_sub(16) as u16);
            outw(self.io_base + REG_ISR, 0x0001);
        }
        Some(payload_len)
    }
}
