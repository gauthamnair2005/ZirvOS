//! Realtek RTL8168 / RTL8111 / RTL8169 / RTL8125 PCIe Gigabit Ethernet Driver.
//!
//! Covers onboard RJ45 Gigabit LAN found on HP 15s laptops (`10EC:8168`), desktops,
//! and motherboards with zero proprietary firmware blobs required.

use crate::arch::hw::{
    clflush_range, dma_mb, dma_rmb, dma_wmb, mmio_read8, mmio_write16, mmio_write32, mmio_write8,
};
use crate::arch::Timeout;
use crate::drivers::net::NetDriver;
use crate::drivers::{pci, DeviceNode};
use crate::mm;
use zirvos_abi::HHDM_BASE;

const RX_DESC_COUNT: usize = 32;
const TX_DESC_COUNT: usize = 16;
const BUF_SIZE: usize = 2048;

// Realtek 8168/8169 MMIO Registers
const REG_IDR0: u64 = 0x00;
const REG_TNPDS_LO: u64 = 0x20;
const REG_TNPDS_HI: u64 = 0x24;
const REG_CR: u64 = 0x37;
const REG_TPPOLL: u64 = 0x38;
const REG_IMR: u64 = 0x3C;
const REG_ISR: u64 = 0x3E;
const REG_TCR: u64 = 0x40;
const REG_RCR: u64 = 0x44;
const REG_9346CR: u64 = 0x50;
const REG_PHYSTATUS: u64 = 0x6C;
const REG_RMS: u64 = 0xDA;
const REG_CPLUS_CMD: u64 = 0xE0;
const REG_RDSAR_LO: u64 = 0xE4;
const REG_RDSAR_HI: u64 = 0xE8;
const REG_MTPS: u64 = 0xEC;

const DESC_OWN: u32 = 1 << 31;
const DESC_EOR: u32 = 1 << 30;
const DESC_FS: u32 = 1 << 29;
const DESC_LS: u32 = 1 << 28;

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct RtlDesc {
    opts1: u32,
    opts2: u32,
    addr_lo: u32,
    addr_hi: u32,
}

pub struct Rtl8168Nic {
    mmio: u64,
    pub mac: [u8; 6],
    pub adapter_name: &'static str,
    rx_ring_phys: u64,
    tx_ring_phys: u64,
    rx_buf_phys: [u64; RX_DESC_COUNT],
    tx_buf_phys: [u64; TX_DESC_COUNT],
    rx_idx: usize,
    tx_idx: usize,
}

fn alloc_zero_page() -> Option<u64> {
    // Keep RTL8168 rings/buffers strictly below 4 GiB (CPLUS_CMD DAC=0 on 20 GiB+ systems!)
    mm::frame::alloc_zeroed_frame_below_4g()
}

impl Rtl8168Nic {
    pub fn probe(dev: &DeviceNode) -> Option<Self> {
        if dev.vendor_id != 0x10EC {
            return None;
        }
        let adapter_name = match dev.device_id {
            0x8168 | 0x8161 => "Realtek RTL8111/8168 Gigabit",
            0x8169 => "Realtek RTL8169 Gigabit",
            0x8136 => "Realtek RTL810xE Fast Ethernet",
            0x8125 => "Realtek RTL8125 2.5GbE",
            _ => return None,
        };

        pci::ensure_d0(dev.bus, dev.slot, dev.func);
        pci::enable_io_bus_master(dev.bus, dev.slot, dev.func);

        // RTL8168 typically exposes MMIO on BAR2, fallback to BAR0
        let mut bar_phys = 0u64;
        for &idx in &[2u8, 0u8] {
            let b = pci::read_bar(dev.bus, dev.slot, dev.func, idx);
            if b != 0 && (b & 1) == 0 {
                bar_phys = b & !0xFFF;
                if bar_phys != 0 {
                    break;
                }
            }
        }
        if bar_phys == 0 {
            return None;
        }

        let mmio = mm::map_mmio_uc(bar_phys, 0x1000)?;
        if unsafe { mmio_read8(mmio + REG_CR) } == 0xFF {
            return None;
        }
        let rx_ring_phys = alloc_zero_page()?;
        let tx_ring_phys = alloc_zero_page()?;

        let mut rx_buf_phys = [0u64; RX_DESC_COUNT];
        for i in 0..RX_DESC_COUNT {
            rx_buf_phys[i] = alloc_zero_page()?;
        }
        let mut tx_buf_phys = [0u64; TX_DESC_COUNT];
        for i in 0..TX_DESC_COUNT {
            tx_buf_phys[i] = alloc_zero_page()?;
        }

        let mut mac = [0u8; 6];
        unsafe {
            // 1. Software Reset
            mmio_write8(mmio + REG_CR, 0x10);
            let dl = Timeout::from_ms(100);
            while !dl.expired() && (mmio_read8(mmio + REG_CR) & 0x10) != 0 {
                core::hint::spin_loop();
            }

            // 2. Read MAC address from IDR0..IDR5
            for i in 0..6u64 {
                mac[i as usize] = mmio_read8(mmio + REG_IDR0 + i);
            }

            // 3. Populate RX & TX descriptor rings
            let rx_ring = (HHDM_BASE + rx_ring_phys) as *mut RtlDesc;
            for i in 0..RX_DESC_COUNT {
                let eor = if i + 1 == RX_DESC_COUNT { DESC_EOR } else { 0 };
                core::ptr::write_volatile(
                    rx_ring.add(i),
                    RtlDesc {
                        opts1: DESC_OWN | eor | (BUF_SIZE as u32),
                        opts2: 0,
                        addr_lo: rx_buf_phys[i] as u32,
                        addr_hi: (rx_buf_phys[i] >> 32) as u32,
                    },
                );
            }
            let tx_ring = (HHDM_BASE + tx_ring_phys) as *mut RtlDesc;
            for i in 0..TX_DESC_COUNT {
                let eor = if i + 1 == TX_DESC_COUNT { DESC_EOR } else { 0 };
                core::ptr::write_volatile(
                    tx_ring.add(i),
                    RtlDesc {
                        opts1: eor,
                        opts2: 0,
                        addr_lo: tx_buf_phys[i] as u32,
                        addr_hi: (tx_buf_phys[i] >> 32) as u32,
                    },
                );
            }
            clflush_range(rx_ring as *const u8, RX_DESC_COUNT * core::mem::size_of::<RtlDesc>());
            clflush_range(tx_ring as *const u8, TX_DESC_COUNT * core::mem::size_of::<RtlDesc>());
            dma_mb();

            // 4. Unlock config registers, set RX/TX rings, max packet size, enable RX+TX
            mmio_write8(mmio + REG_9346CR, 0xC0);
            mmio_write16(mmio + REG_IMR, 0x0000); // Polling mode
            mmio_write16(mmio + REG_ISR, 0xFFFF);
            mmio_write16(mmio + REG_RMS, 0x3FFF);
            mmio_write8(mmio + REG_MTPS, 0x3B);
            mmio_write16(mmio + REG_CPLUS_CMD, 0x0000);
            mmio_write32(mmio + REG_TNPDS_LO, tx_ring_phys as u32);
            mmio_write32(mmio + REG_TNPDS_HI, (tx_ring_phys >> 32) as u32);
            mmio_write32(mmio + REG_RDSAR_LO, rx_ring_phys as u32);
            mmio_write32(mmio + REG_RDSAR_HI, (rx_ring_phys >> 32) as u32);
            mmio_write32(mmio + REG_TCR, 0x0300_0700);
            mmio_write32(mmio + REG_RCR, 0x0000_E70F); // Accept Broadcast/Multicast/MyPhys/AllPhys
            mmio_write8(mmio + REG_CR, 0x0C); // RE | TE
            mmio_write8(mmio + REG_9346CR, 0x00); // Lock config
        }

        Some(Self {
            mmio,
            mac,
            adapter_name,
            rx_ring_phys,
            tx_ring_phys,
            rx_buf_phys,
            tx_buf_phys,
            rx_idx: 0,
            tx_idx: 0,
        })
    }
}

impl NetDriver for Rtl8168Nic {
    fn is_present(&self) -> bool {
        true
    }

    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn names(&self) -> (&'static str, &'static str) {
        (self.adapter_name, "rtl8168-net")
    }

    fn mtu(&self) -> u16 {
        1500
    }

    fn link_status(&self) -> (bool, u32) {
        let phy = unsafe { mmio_read8(self.mmio + REG_PHYSTATUS) };
        if phy == 0xFF {
            return (false, 0);
        }
        let up = (phy & 0x02) != 0;
        let speed = if (phy & 0x10) != 0 {
            1000
        } else if (phy & 0x08) != 0 {
            100
        } else if up {
            10
        } else {
            0
        };
        (up, speed)
    }

    fn send_frame(&mut self, frame: &[u8]) -> bool {
        if frame.is_empty() || frame.len() > BUF_SIZE {
            return false;
        }
        let idx = self.tx_idx;
        unsafe {
            let tx_ring = (HHDM_BASE + self.tx_ring_phys) as *mut RtlDesc;
            let desc_ptr = tx_ring.add(idx);
            clflush_range(desc_ptr as *const u8, core::mem::size_of::<RtlDesc>());
            dma_rmb();
            let d = core::ptr::read_volatile(desc_ptr);
            if (d.opts1 & DESC_OWN) != 0 {
                return false;
            }
            let buf = (HHDM_BASE + self.tx_buf_phys[idx]) as *mut u8;
            core::ptr::copy_nonoverlapping(frame.as_ptr(), buf, frame.len());
            clflush_range(buf as *const u8, frame.len());
            let eor = if idx + 1 == TX_DESC_COUNT { DESC_EOR } else { 0 };
            core::ptr::write_volatile(
                desc_ptr,
                RtlDesc {
                    opts1: DESC_OWN | eor | DESC_FS | DESC_LS | (frame.len() as u32),
                    opts2: 0,
                    addr_lo: self.tx_buf_phys[idx] as u32,
                    addr_hi: (self.tx_buf_phys[idx] >> 32) as u32,
                },
            );
            clflush_range(desc_ptr as *const u8, core::mem::size_of::<RtlDesc>());
            dma_wmb();
            mmio_write8(self.mmio + REG_TPPOLL, 0x40); // Normal Priority Queue Poll
        }
        self.tx_idx = (idx + 1) % TX_DESC_COUNT;
        true
    }

    fn poll_rx(&mut self, out: &mut [u8]) -> Option<usize> {
        let idx = self.rx_idx;
        unsafe {
            let rx_ring = (HHDM_BASE + self.rx_ring_phys) as *mut RtlDesc;
            let desc_ptr = rx_ring.add(idx);
            clflush_range(desc_ptr as *const u8, core::mem::size_of::<RtlDesc>());
            dma_rmb();
            let d = core::ptr::read_volatile(desc_ptr);
            if (d.opts1 & DESC_OWN) != 0 {
                return None;
            }
            let raw_len = (d.opts1 & 0x3FFF) as usize;
            let copy_len = raw_len.saturating_sub(4).min(out.len());
            if copy_len > 0 {
                let buf = (HHDM_BASE + self.rx_buf_phys[idx]) as *const u8;
                clflush_range(buf, copy_len);
                dma_rmb();
                core::ptr::copy_nonoverlapping(buf, out.as_mut_ptr(), copy_len);
            }
            let eor = if idx + 1 == RX_DESC_COUNT { DESC_EOR } else { 0 };
            core::ptr::write_volatile(
                desc_ptr,
                RtlDesc {
                    opts1: DESC_OWN | eor | (BUF_SIZE as u32),
                    opts2: 0,
                    addr_lo: self.rx_buf_phys[idx] as u32,
                    addr_hi: (self.rx_buf_phys[idx] >> 32) as u32,
                },
            );
            clflush_range(desc_ptr as *const u8, core::mem::size_of::<RtlDesc>());
            dma_wmb();
            self.rx_idx = (idx + 1) % RX_DESC_COUNT;
            if copy_len > 0 {
                Some(copy_len)
            } else {
                None
            }
        }
    }
}
