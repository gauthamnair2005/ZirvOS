//! Intel E1000 / E1000e Gigabit Ethernet PCI/PCIe Driver (`8086:100E/100F/10D3/...`).
//!
//! Universal NIC driver compatible with:
//! - **QEMU** (`-device e1000`, `-device e1000e`)
//! - **VirtualBox** (default Intel PRO/1000 MT Desktop / Server)
//! - **VMware** (e1000 / e1000e)
//! - **Real Intel Gigabit Ethernet hardware** (82540EM, 82545EM, 82574L, I217/I218/I219)

use crate::drivers::pci;
use crate::drivers::DeviceNode;
use crate::mm::{self, frame, phys_to_virt};
use core::sync::atomic::{fence, Ordering};

const REG_CTRL: usize = 0x0000;
const REG_STATUS: usize = 0x0008;
const REG_EERD: usize = 0x0014;
const REG_ICR: usize = 0x00C0;
const REG_IMC: usize = 0x00D8;
const REG_RCTL: usize = 0x0100;
const REG_TCTL: usize = 0x0400;
const REG_TIPG: usize = 0x0410;
const REG_RDBAL: usize = 0x2800;
const REG_RDBAH: usize = 0x2804;
const REG_RDLEN: usize = 0x2808;
const REG_RDH: usize = 0x2810;
const REG_RDT: usize = 0x2818;
const REG_TDBAL: usize = 0x3800;
const REG_TDBAH: usize = 0x3804;
const REG_TDLEN: usize = 0x3808;
const REG_TDH: usize = 0x3810;
const REG_TDT: usize = 0x3818;
const REG_MTA: usize = 0x5200;
const REG_RAL0: usize = 0x5400;
const REG_RAH0: usize = 0x5404;

const CTRL_SLU: u32 = 1 << 6;
const CTRL_RST: u32 = 1 << 26;

const RCTL_EN: u32 = 1 << 1;
const RCTL_SBP: u32 = 1 << 2;
const RCTL_UPE: u32 = 1 << 3;
const RCTL_MPE: u32 = 1 << 4;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_BSIZE_2048: u32 = 0 << 16;
const RCTL_SECRC: u32 = 1 << 26;

const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;
const TCTL_CT_SHIFT: u32 = 4;
const TCTL_COLD_SHIFT: u32 = 12;

const TX_CMD_EOP: u8 = 1 << 0;
const TX_CMD_IFCS: u8 = 1 << 1;
const TX_CMD_RS: u8 = 1 << 3;

const RX_COUNT: usize = 32;
const TX_COUNT: usize = 16;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct RxDesc {
    addr: u64,
    length: u16,
    checksum: u16,
    status: u8,
    errors: u8,
    special: u16,
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct TxDesc {
    addr: u64,
    length: u16,
    cso: u8,
    cmd: u8,
    status: u8,
    css: u8,
    special: u16,
}

pub struct E1000Nic {
    mmio: u64,
    pub mac: [u8; 6],
    pub adapter_name: &'static str,
    rx_ring_virt: u64,
    rx_bufs_virt: [u64; RX_COUNT],
    rx_cur: usize,
    tx_ring_virt: u64,
    tx_bufs_virt: [u64; TX_COUNT],
    tx_cur: usize,
}

impl E1000Nic {
    #[inline]
    fn rd(&self, reg: usize) -> u32 {
        unsafe { core::ptr::read_volatile((self.mmio + reg as u64) as *const u32) }
    }

    #[inline]
    fn wr(&self, reg: usize, val: u32) {
        unsafe { core::ptr::write_volatile((self.mmio + reg as u64) as *mut u32, val) }
    }

    fn read_eeprom(&self, addr: u16) -> Option<u16> {
        // Classic E1000 uses bit 8..15 for addr and bit 4 for DONE; E1000e (82574L) uses bit 2..15 and bit 1 for DONE.
        self.wr(REG_EERD, 1 | ((addr as u32) << 8));
        for _ in 0..20_000 {
            let v = self.rd(REG_EERD);
            if (v & (1 << 4)) != 0 {
                return Some(((v >> 16) & 0xFFFF) as u16);
            }
        }
        self.wr(REG_EERD, 1 | ((addr as u32) << 2));
        for _ in 0..20_000 {
            let v = self.rd(REG_EERD);
            if (v & (1 << 1)) != 0 {
                return Some(((v >> 16) & 0xFFFF) as u16);
            }
        }
        None
    }

    pub fn probe(dev: &DeviceNode) -> Option<Self> {
        if dev.vendor_id != 0x8086 || dev.class_code != 0x02 || dev.subclass != 0x00 {
            return None;
        }
        let bar0 = pci::read_bar(dev.bus, dev.slot, dev.func, 0);
        if bar0 == 0 || (bar0 & 1) != 0 {
            return None;
        }
        pci::enable_bus_master(dev.bus, dev.slot, dev.func);
        mm::ensure_mmio_mapped(bar0, 128 * 1024);
        let mmio = phys_to_virt(bar0);

        let adapter_name = match dev.device_id {
            0x100E => "Intel PRO/1000 MT Ethernet",
            0x100F => "Intel PRO/1000 MT Server",
            0x10D3 => "Intel 82574L Gigabit Ethernet",
            0x153A | 0x15B7 | 0x15B8 | 0x15BC | 0x15F3 => "Intel Gigabit Ethernet",
            _ => "Intel E1000 Gigabit Ethernet",
        };

        let mut nic = Self {
            mmio,
            mac: [0; 6],
            adapter_name,
            rx_ring_virt: 0,
            rx_bufs_virt: [0; RX_COUNT],
            rx_cur: 0,
            tx_ring_virt: 0,
            tx_bufs_virt: [0; TX_COUNT],
            tx_cur: 0,
        };

        // Read pre-reset RAL0/RAH0 in case reset clears it on some E1000e revisions
        let pre_ral = nic.rd(REG_RAL0);
        let pre_rah = nic.rd(REG_RAH0);

        // Reset NIC and mask interrupts (we use deterministic polling + 250 Hz tick)
        nic.wr(REG_IMC, 0xFFFF_FFFF);
        nic.wr(REG_CTRL, nic.rd(REG_CTRL) | CTRL_RST);
        for _ in 0..50_000 {
            core::hint::spin_loop();
        }
        nic.wr(REG_IMC, 0xFFFF_FFFF);
        let _ = nic.rd(REG_ICR);

        // Set Link Up (SLU)
        let ctrl = nic.rd(REG_CTRL);
        nic.wr(REG_CTRL, (ctrl | CTRL_SLU) & !(1 << 3) & !(1 << 31));

        // Read MAC address: prefer RAL0/RAH0 if valid, else EEPROM, else fallback locally administered
        let ral = nic.rd(REG_RAL0);
        let rah = nic.rd(REG_RAH0);
        let (use_ral, use_rah) = if ral != 0 && ral != 0xFFFF_FFFF {
            (ral, rah)
        } else {
            (pre_ral, pre_rah)
        };

        if use_ral != 0 && use_ral != 0xFFFF_FFFF {
            nic.mac = [
                (use_ral & 0xFF) as u8,
                ((use_ral >> 8) & 0xFF) as u8,
                ((use_ral >> 16) & 0xFF) as u8,
                ((use_ral >> 24) & 0xFF) as u8,
                (use_rah & 0xFF) as u8,
                ((use_rah >> 8) & 0xFF) as u8,
            ];
        } else if let (Some(w0), Some(w1), Some(w2)) =
            (nic.read_eeprom(0), nic.read_eeprom(1), nic.read_eeprom(2))
        {
            if w0 != 0xFFFF && (w0 != 0 || w1 != 0 || w2 != 0) {
                nic.mac = [
                    (w0 & 0xFF) as u8,
                    (w0 >> 8) as u8,
                    (w1 & 0xFF) as u8,
                    (w1 >> 8) as u8,
                    (w2 & 0xFF) as u8,
                    (w2 >> 8) as u8,
                ];
            } else {
                nic.mac = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
            }
        } else {
            nic.mac = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
        }

        // Write MAC into RAL0/RAH0 with Address Valid bit (bit 31)
        let mac_lo = (nic.mac[0] as u32)
            | ((nic.mac[1] as u32) << 8)
            | ((nic.mac[2] as u32) << 16)
            | ((nic.mac[3] as u32) << 24);
        let mac_hi = (nic.mac[4] as u32) | ((nic.mac[5] as u32) << 8) | (1 << 31);
        nic.wr(REG_RAL0, mac_lo);
        nic.wr(REG_RAH0, mac_hi);

        // Clear multicast filter array
        for i in 0..128 {
            nic.wr(REG_MTA + i * 4, 0);
        }

        // Allocate RX descriptor ring (1 page holds up to 256 16-byte descriptors)
        let rx_ring_phys = frame::alloc_zeroed_frame()?;
        nic.rx_ring_virt = phys_to_virt(rx_ring_phys);
        let rx_descs = nic.rx_ring_virt as *mut RxDesc;
        for i in 0..RX_COUNT {
            let buf_phys = frame::alloc_zeroed_frame()?;
            nic.rx_bufs_virt[i] = phys_to_virt(buf_phys);
            unsafe {
                *rx_descs.add(i) = RxDesc {
                    addr: buf_phys,
                    length: 0,
                    checksum: 0,
                    status: 0,
                    errors: 0,
                    special: 0,
                };
            }
        }
        nic.wr(REG_RDBAL, rx_ring_phys as u32);
        nic.wr(REG_RDBAH, (rx_ring_phys >> 32) as u32);
        nic.wr(REG_RDLEN, (RX_COUNT * core::mem::size_of::<RxDesc>()) as u32);
        nic.wr(REG_RDH, 0);
        nic.wr(REG_RDT, (RX_COUNT - 1) as u32);
        nic.wr(
            REG_RCTL,
            RCTL_EN | RCTL_SBP | RCTL_UPE | RCTL_MPE | RCTL_BAM | RCTL_BSIZE_2048 | RCTL_SECRC,
        );

        // Allocate TX descriptor ring
        let tx_ring_phys = frame::alloc_zeroed_frame()?;
        nic.tx_ring_virt = phys_to_virt(tx_ring_phys);
        let tx_descs = nic.tx_ring_virt as *mut TxDesc;
        for i in 0..TX_COUNT {
            let buf_phys = frame::alloc_zeroed_frame()?;
            nic.tx_bufs_virt[i] = phys_to_virt(buf_phys);
            unsafe {
                *tx_descs.add(i) = TxDesc {
                    addr: buf_phys,
                    length: 0,
                    cso: 0,
                    cmd: 0,
                    status: 1, // DD = 1 (available)
                    css: 0,
                    special: 0,
                };
            }
        }
        nic.wr(REG_TDBAL, tx_ring_phys as u32);
        nic.wr(REG_TDBAH, (tx_ring_phys >> 32) as u32);
        nic.wr(REG_TDLEN, (TX_COUNT * core::mem::size_of::<TxDesc>()) as u32);
        nic.wr(REG_TDH, 0);
        nic.wr(REG_TDT, 0);
        nic.wr(
            REG_TCTL,
            TCTL_EN | TCTL_PSP | (15 << TCTL_CT_SHIFT) | (64 << TCTL_COLD_SHIFT),
        );
        nic.wr(REG_TIPG, 10 | (8 << 10) | (6 << 20));

        fence(Ordering::SeqCst);
        Some(nic)
    }

    pub fn link_status(&self) -> (bool, u32) {
        let st = self.rd(REG_STATUS);
        let up = (st & (1 << 1)) != 0;
        let speed = match (st >> 6) & 0x3 {
            0 => 10,
            1 => 100,
            _ => 1000,
        };
        (up, if up { speed } else { 0 })
    }

    pub fn send_frame(&mut self, data: &[u8]) -> bool {
        if data.is_empty() || data.len() > 1518 {
            return false;
        }
        let idx = self.tx_cur;
        let desc_ptr = unsafe { (self.tx_ring_virt as *mut TxDesc).add(idx) };
        let buf_ptr = self.tx_bufs_virt[idx] as *mut u8;

        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr(), buf_ptr, data.len());
            let mut d = core::ptr::read_volatile(desc_ptr);
            d.length = data.len() as u16;
            d.cmd = TX_CMD_EOP | TX_CMD_IFCS | TX_CMD_RS;
            d.status = 0;
            core::ptr::write_volatile(desc_ptr, d);
        }
        fence(Ordering::SeqCst);

        self.tx_cur = (self.tx_cur + 1) % TX_COUNT;
        self.wr(REG_TDT, self.tx_cur as u32);

        // Wait briefly for DMA completion (bounded)
        for _ in 0..100_000 {
            let st = unsafe { core::ptr::read_volatile(&(*desc_ptr).status) };
            if (st & 1) != 0 {
                return true;
            }
            core::hint::spin_loop();
        }
        true
    }

    pub fn poll_rx(&mut self, out: &mut [u8]) -> Option<usize> {
        let idx = self.rx_cur;
        let desc_ptr = unsafe { (self.rx_ring_virt as *mut RxDesc).add(idx) };
        let st = unsafe { core::ptr::read_volatile(&(*desc_ptr).status) };
        if (st & 1) == 0 {
            return None;
        }
        let len = unsafe { core::ptr::read_volatile(&(*desc_ptr).length) } as usize;
        let copy_len = len.min(out.len()).min(2048);
        if copy_len > 0 {
            unsafe {
                core::ptr::copy_nonoverlapping(
                    self.rx_bufs_virt[idx] as *const u8,
                    out.as_mut_ptr(),
                    copy_len,
                );
            }
        }
        unsafe {
            core::ptr::write_volatile(&mut (*desc_ptr).status, 0);
        }
        fence(Ordering::SeqCst);

        self.rx_cur = (self.rx_cur + 1) % RX_COUNT;
        self.wr(REG_RDT, idx as u32);
        Some(copy_len)
    }
}
