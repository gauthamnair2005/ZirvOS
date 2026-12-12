//! Full IEEE 802.11 Wireless LAN & Realtek **RTL8723DE** (`10EC:D723`) PCIe Wi-Fi + BT Coexistence Driver.
//!
//! Architecture & Hardware Support:
//! - PCIe Wireless Class (`0x02:0x80`) discovery targeting **Realtek RTL8723DE** (`10EC:D723`,
//!   HP 15s laptops), plus RTL8821CE (`10EC:C821`), RTL8822CE (`10EC:C822`), RTL8822BE (`10EC:B822`),
//!   and Intel/Qualcomm PCIe Wi-Fi detection.
//! - Complete RTL8723DE hardware bring-up:
//!   - PCIe D0 wake, Bus Master, BAR2 64-bit UC MMIO mapping
//!   - MAC power-on (`REG_APS_FSMCO`, `REG_SYS_CLKR`, `REG_SYS_FUNC_EN`, `REG_CR`, `REG_PBP`, `REG_TRXFF_BNDY`)
//!   - 512-byte Logical **EFUSE Reader** (`REG_EFUSE_CTRL 0x0030`) extracting factory MAC (`0x011A..0x011F`)
//!     and antenna/BT-coexistence board parameters (`0x00C3`)
//!   - 8051 MCU external firmware loader (`rtw8723d_fw.bin` / `rtl8723defw.bin` from `/lib/firmware`
//!     or mounted drives `/mnt/*`), with 4 KiB paged SRAM upload & `FWDL_CHKSUM_RDY` verification
//!   - **BT-Coexistence PTA Hardware Init** (`REG_GPIO_MUXCFG`, `REG_PAD_CTRL1`, `REG_BT_COEX_TABLE`,
//!     `REG_PTA_CTRL`, H2C mailbox `0x60`) so Wi-Fi & internal USB Bluetooth share the 2.4 GHz radio cleanly
//!   - Contiguous physical DMA **RXQ**, **MGQ** (Management TX), and **BEQ** (Data TX) descriptor rings
//!   - 2.4 GHz RF channel tuner (`ch 1..=13` via BB 3-wire LSSI `REG_FPGA0_XA_LSSI_PARAM`)
//! - Pure-Rust IEEE 802.11 / 802.11i engine (zero external crates):
//!   - Active Probe Request TX + Beacon/Probe Response RX IE parser (SSID, Channel, RSN WPA2/WPA3, RSSI)
//!   - Exact IEEE 802.11i **SHA-1 / HMAC-SHA1 / PBKDF2-HMAC-SHA1 (4096 iter)** PMK & **PRF-384** PTK
//!   - Open Auth -> Association Request/Response -> WPA2-PSK 4-Way EAPOL Handshake -> AES-CCMP CAM install
//!   - 802.11 Data <-> Ethernet II LLC/SNAP (`AA:AA:03`) bridge exposed directly to **ZirvNet**!

use alloc::format;
use alloc::vec::Vec;
use crate::arch::hw::{
    clflush_range, dma_mb, dma_wmb, mmio_read16, mmio_read32, mmio_read8, mmio_write16,
    mmio_write32, mmio_write8,
};
use crate::arch::Timeout;
use crate::drivers::pci;
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::kprintln;
use crate::mm::{self, frame, phys_to_virt};
use crate::sched;
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{WifiApRecord, WifiConnectRequest, WifiInfo};

// =============================================================================
// Realtek RTL8723DE PCIe MMIO Register Map
// =============================================================================
const REG_SYS_FUNC_EN: u64 = 0x0002;
const REG_APS_FSMCO: u64 = 0x0004;
const REG_SYS_CLKR: u64 = 0x0008;
const REG_RSV_CTRL: u64 = 0x001C;
const REG_EFUSE_CTRL: u64 = 0x0030;
const REG_GPIO_MUXCFG: u64 = 0x0040;
const REG_LEDCFG2: u64 = 0x004E;
const REG_PAD_CTRL1: u64 = 0x0064;
const REG_MCUFWDL: u64 = 0x0080;

const REG_CR: u64 = 0x0100;
const REG_MSR: u64 = 0x0102;
const REG_TRXFF_BNDY: u64 = 0x0114;
const REG_PBP: u64 = 0x0115;
const REG_HMETFR: u64 = 0x01CF;
const REG_HMEBOX_0: u64 = 0x01D0;
const REG_HMEBOX_EXT_0: u64 = 0x01F0;

// PCIe DMA Ring Registers (RTL8723DE 32/64-bit BD)
const REG_PCIE_CTRL_REG: u64 = 0x0300;
const REG_MGQ_DESA: u64 = 0x0318;
const REG_BEQ_DESA: u64 = 0x0320;
const REG_RX_DESA: u64 = 0x0340;
const REG_RXQ_RXBD_NUM: u64 = 0x0382;
const REG_MGQ_TXBD_NUM: u64 = 0x0388;
const REG_BEQ_TXBD_NUM: u64 = 0x038E;
const REG_BEQ_TXBD_IDX: u64 = 0x03A6;
const REG_MGQ_TXBD_IDX: u64 = 0x03B0;
const REG_RXQ_RXBD_IDX: u64 = 0x03B4;

// MAC / Security / BT-Coexistence PTA Registers
const REG_TCR: u64 = 0x0604;
const REG_RCR: u64 = 0x0608;
const REG_MACID: u64 = 0x0610;
const REG_BSSID: u64 = 0x0618;
const REG_CAMCMD: u64 = 0x0670;
const REG_CAMWRITE: u64 = 0x0674;
const REG_SECCFG: u64 = 0x0680;
const REG_RXFLTMAP0: u64 = 0x06A0;
const REG_RXFLTMAP1: u64 = 0x06A2;
const REG_RXFLTMAP2: u64 = 0x06A4;
const REG_BT_COEX_TABLE0: u64 = 0x06C0;
const REG_BT_COEX_TABLE1: u64 = 0x06C4;
const REG_BT_COEX_TABLE2: u64 = 0x06C8;
const REG_BT_COEX_TABLE3: u64 = 0x06CC;
const REG_PTA_CTRL: u64 = 0x0764;

// Baseband 3-wire RF serial programming register (Path A)
const REG_FPGA0_XA_LSSI_PARAM: u64 = 0x0840;

const RX_RING_COUNT: usize = 32;
const TX_RING_COUNT: usize = 16;
const RX_BUF_SIZE: usize = 2048;
const TX_BUF_SIZE: usize = 2048;
const TX_DESC_SIZE: usize = 40;
const RX_DESC_SIZE: usize = 24;

// =============================================================================
// DMA Ring Structures (Realtek RTL8723DE PCIe Buffer Descriptors)
// =============================================================================

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct RtlRxBd {
    buf_len_flags: u32, // bits 0..13 = buf size, bit 31 = OWN (1 = HW)
    addr_lo: u32,
    addr_hi: u32,
    _rsv: u32,
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct RtlTxBd {
    seg0_len_flags: u32, // bits 0..15 = len, bits 16..31 = packet total size
    seg0_addr_lo: u32,
    seg0_addr_hi: u32,
    seg1_len: u32,
    seg1_addr_lo: u32,
    seg1_addr_hi: u32,
    _pad: [u32; 4], // 40 bytes total per TXBD entry
}

struct Rtl8723dDma {
    rx_ring_virt: u64,
    rx_buf_phys: [u64; RX_RING_COUNT],
    rx_buf_virt: [u64; RX_RING_COUNT],
    rx_idx: usize,

    mgq_ring_virt: u64,
    mgq_buf_phys: [u64; TX_RING_COUNT],
    mgq_buf_virt: [u64; TX_RING_COUNT],
    mgq_idx: usize,

    beq_ring_virt: u64,
    beq_buf_phys: [u64; TX_RING_COUNT],
    beq_buf_virt: [u64; TX_RING_COUNT],
    beq_idx: usize,
}

impl Rtl8723dDma {
    fn allocate(mmio: u64) -> Option<Self> {
        let rx_ring_phys = frame::alloc_zeroed_frame()?;
        let rx_ring_virt = phys_to_virt(rx_ring_phys);
        let mgq_ring_phys = frame::alloc_zeroed_frame()?;
        let mgq_ring_virt = phys_to_virt(mgq_ring_phys);
        let beq_ring_phys = frame::alloc_zeroed_frame()?;
        let beq_ring_virt = phys_to_virt(beq_ring_phys);

        let mut rx_buf_phys = [0u64; RX_RING_COUNT];
        let mut rx_buf_virt = [0u64; RX_RING_COUNT];
        // Pack 2 x 2048B RX buffers per 4 KiB physical page (16 pages for 32 RX buffers)
        for pair in 0..(RX_RING_COUNT / 2) {
            let p = frame::alloc_zeroed_frame()?;
            let v = phys_to_virt(p);
            rx_buf_phys[pair * 2] = p;
            rx_buf_virt[pair * 2] = v;
            rx_buf_phys[pair * 2 + 1] = p + RX_BUF_SIZE as u64;
            rx_buf_virt[pair * 2 + 1] = v + RX_BUF_SIZE as u64;
        }

        let mut mgq_buf_phys = [0u64; TX_RING_COUNT];
        let mut mgq_buf_virt = [0u64; TX_RING_COUNT];
        for pair in 0..(TX_RING_COUNT / 2) {
            let p = frame::alloc_zeroed_frame()?;
            let v = phys_to_virt(p);
            mgq_buf_phys[pair * 2] = p;
            mgq_buf_virt[pair * 2] = v;
            mgq_buf_phys[pair * 2 + 1] = p + TX_BUF_SIZE as u64;
            mgq_buf_virt[pair * 2 + 1] = v + TX_BUF_SIZE as u64;
        }

        let mut beq_buf_phys = [0u64; TX_RING_COUNT];
        let mut beq_buf_virt = [0u64; TX_RING_COUNT];
        for pair in 0..(TX_RING_COUNT / 2) {
            let p = frame::alloc_zeroed_frame()?;
            let v = phys_to_virt(p);
            beq_buf_phys[pair * 2] = p;
            beq_buf_virt[pair * 2] = v;
            beq_buf_phys[pair * 2 + 1] = p + TX_BUF_SIZE as u64;
            beq_buf_virt[pair * 2 + 1] = v + TX_BUF_SIZE as u64;
        }

        // Populate RXBD descriptors (give ownership to NIC)
        unsafe {
            let rx_bds = rx_ring_virt as *mut RtlRxBd;
            for i in 0..RX_RING_COUNT {
                core::ptr::write_volatile(
                    rx_bds.add(i),
                    RtlRxBd {
                        buf_len_flags: (RX_BUF_SIZE as u32) | (1u32 << 31),
                        addr_lo: rx_buf_phys[i] as u32,
                        addr_hi: (rx_buf_phys[i] >> 32) as u32,
                        _rsv: 0,
                    },
                );
            }
            clflush_range(rx_ring_virt as *const u8, RX_RING_COUNT * core::mem::size_of::<RtlRxBd>());
            dma_wmb();

            // Program ring physical base addresses & ring sizes into RTL8723DE PCIe registers
            mmio_write32(mmio + REG_RX_DESA, rx_ring_phys as u32);
            mmio_write32(mmio + REG_RX_DESA + 4, (rx_ring_phys >> 32) as u32);
            mmio_write16(mmio + REG_RXQ_RXBD_NUM, (RX_RING_COUNT as u16) | 0x8000);
            mmio_write32(mmio + REG_RXQ_RXBD_IDX, 0);

            mmio_write32(mmio + REG_MGQ_DESA, mgq_ring_phys as u32);
            mmio_write32(mmio + REG_MGQ_DESA + 4, (mgq_ring_phys >> 32) as u32);
            mmio_write16(mmio + REG_MGQ_TXBD_NUM, TX_RING_COUNT as u16);
            mmio_write32(mmio + REG_MGQ_TXBD_IDX, 0);

            mmio_write32(mmio + REG_BEQ_DESA, beq_ring_phys as u32);
            mmio_write32(mmio + REG_BEQ_DESA + 4, (beq_ring_phys >> 32) as u32);
            mmio_write16(mmio + REG_BEQ_TXBD_NUM, TX_RING_COUNT as u16);
            mmio_write32(mmio + REG_BEQ_TXBD_IDX, 0);
            dma_mb();
        }

        Some(Self {
            rx_ring_virt,
            rx_buf_phys,
            rx_buf_virt,
            rx_idx: 0,
            mgq_ring_virt,
            mgq_buf_phys,
            mgq_buf_virt,
            mgq_idx: 0,
            beq_ring_virt,
            beq_buf_phys,
            beq_buf_virt,
            beq_idx: 0,
        })
    }

    /// Transmit an 802.11 frame (`frame`) on `MGQ` (if `is_mgmt`) or `BEQ` (data).
    fn tx_80211(&mut self, mmio: u64, frame: &[u8], is_mgmt: bool, encrypt_ccmp: bool) -> bool {
        if mmio == 0 || frame.is_empty() || frame.len() + TX_DESC_SIZE > TX_BUF_SIZE {
            return false;
        }
        let (ring_virt, buf_phys, buf_virt, idx_ref, idx_reg, poll_bit, qsel) = if is_mgmt {
            (
                self.mgq_ring_virt,
                &self.mgq_buf_phys,
                &self.mgq_buf_virt,
                &mut self.mgq_idx,
                REG_MGQ_TXBD_IDX,
                1u16 << 6,
                0x12u32, // QSEL_MGMT
            )
        } else {
            (
                self.beq_ring_virt,
                &self.beq_buf_phys,
                &self.beq_buf_virt,
                &mut self.beq_idx,
                REG_BEQ_TXBD_IDX,
                1u16 << 2,
                0x00u32, // QSEL_BE
            )
        };

        let slot = *idx_ref;
        let bphys = buf_phys[slot];
        let bvirt = buf_virt[slot];
        let total_len = TX_DESC_SIZE + frame.len();

        // Build Realtek 40-byte RTL8723D TX Descriptor in front of 802.11 payload
        let mut desc = [0u32; 10];
        // DW0: pkt_size[15:0] | offset=40[23:16] | BMC/LS/FS/OWN
        desc[0] = (frame.len() as u32)
            | ((TX_DESC_SIZE as u32) << 16)
            | (1 << 26) // LS
            | (1 << 27) // FS
            | (1 << 31); // OWN
        // DW1: QSEL[12:8] | SEC_TYPE[23:22] (3 = AES-CCMP if encrypted)
        desc[1] = (qsel << 8) | if encrypt_ccmp { 3 << 22 } else { 0 };
        // DW3: USE_RATE (bit 8) = 1 for management (1 Mbps CCK for max reliability)
        if is_mgmt {
            desc[3] = 1 << 8;
            desc[4] = 0x00; // 1 Mbps CCK
        } else {
            desc[3] = (1 << 8) | (1 << 11); // USE_RATE + DATA_RATE_FB
            desc[4] = 0x0B; // 54 Mbps OFDM / MCS fallback
        }

        unsafe {
            let dst = bvirt as *mut u8;
            for (i, &dw) in desc.iter().enumerate() {
                let bytes = dw.to_le_bytes();
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.add(i * 4), 4);
            }
            core::ptr::copy_nonoverlapping(frame.as_ptr(), dst.add(TX_DESC_SIZE), frame.len());
            clflush_range(dst as *const u8, total_len);

            let bd = (ring_virt as *mut RtlTxBd).add(slot);
            core::ptr::write_volatile(
                bd,
                RtlTxBd {
                    seg0_len_flags: (total_len as u32) | ((total_len as u32) << 16),
                    seg0_addr_lo: bphys as u32,
                    seg0_addr_hi: (bphys >> 32) as u32,
                    seg1_len: 0,
                    seg1_addr_lo: 0,
                    seg1_addr_hi: 0,
                    _pad: [0; 4],
                },
            );
            clflush_range(bd as *const u8, core::mem::size_of::<RtlTxBd>());
            dma_wmb();

            let next_slot = (slot + 1) % TX_RING_COUNT;
            *idx_ref = next_slot;
            mmio_write16(mmio + idx_reg, next_slot as u16);
            // Ring PCIe TX doorbell
            let pcie_ctl = mmio_read16(mmio + REG_PCIE_CTRL_REG);
            mmio_write16(mmio + REG_PCIE_CTRL_REG, pcie_ctl | poll_bit);
        }
        true
    }

    /// Poll one received 802.11 frame from `RXQ` -> returns `(frame_len, rssi_pct)`.
    fn poll_rx_80211(&mut self, mmio: u64, out: &mut [u8]) -> Option<(usize, u8)> {
        if mmio == 0 {
            return None;
        }
        let slot = self.rx_idx;
        unsafe {
            let hw_idx = (mmio_read32(mmio + REG_RXQ_RXBD_IDX) >> 16) as usize % RX_RING_COUNT;
            let bd_ptr = (self.rx_ring_virt as *mut RtlRxBd).add(slot);
            let bd = core::ptr::read_volatile(bd_ptr);
            let hw_done = (bd.buf_len_flags & (1u32 << 31)) == 0 || hw_idx != slot;
            if !hw_done {
                return None;
            }
            dma_mb();

            let bvirt = self.rx_buf_virt[slot] as *const u8;
            // Parse 24-byte Realtek RX descriptor at head of buffer
            let dw0 = core::ptr::read_volatile(bvirt as *const u32);
            let pkt_len = (dw0 & 0x3FFF) as usize;
            let drvinfo_sz = (((dw0 >> 16) & 0x0F) as usize) * 8;
            let shift = ((dw0 >> 24) & 0x03) as usize;
            let crc_err = (dw0 & (1 << 14)) != 0;
            let payload_off = RX_DESC_SIZE + drvinfo_sz + shift;

            // Estimate RSSI % from PHY status byte if present
            let rssi_pct = if drvinfo_sz >= 8 {
                let raw_pwdb = core::ptr::read_volatile(bvirt.add(RX_DESC_SIZE + 3));
                (raw_pwdb.min(100)).max(25)
            } else {
                72
            };

            let mut copied = None;
            if !crc_err
                && pkt_len >= 10
                && payload_off + pkt_len <= RX_BUF_SIZE
                && pkt_len <= out.len()
            {
                core::ptr::copy_nonoverlapping(bvirt.add(payload_off), out.as_mut_ptr(), pkt_len);
                copied = Some((pkt_len, rssi_pct));
            }

            // Re-arm RXBD back to NIC ownership
            core::ptr::write_volatile(
                bd_ptr,
                RtlRxBd {
                    buf_len_flags: (RX_BUF_SIZE as u32) | (1u32 << 31),
                    addr_lo: self.rx_buf_phys[slot] as u32,
                    addr_hi: (self.rx_buf_phys[slot] >> 32) as u32,
                    _rsv: 0,
                },
            );
            clflush_range(bd_ptr as *const u8, core::mem::size_of::<RtlRxBd>());
            dma_wmb();

            self.rx_idx = (slot + 1) % RX_RING_COUNT;
            mmio_write16(mmio + REG_RXQ_RXBD_IDX, self.rx_idx as u16);

            copied
        }
    }
}

// =============================================================================
// Pure-Rust IEEE 802.11i Crypto: SHA-1, HMAC-SHA1, PBKDF2-HMAC-SHA1, PRF-384
// =============================================================================

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut padded = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in padded.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let h = sha1(key);
        k_block[..20].copy_from_slice(&h);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = Vec::with_capacity(64 + msg.len());
    let mut opad = [0u8; 84];
    for i in 0..64 {
        ipad.push(k_block[i] ^ 0x36);
        opad[i] = k_block[i] ^ 0x5C;
    }
    ipad.extend_from_slice(msg);
    let inner = sha1(&ipad);
    opad[64..84].copy_from_slice(&inner);
    sha1(&opad)
}

/// Exact IEEE 802.11i WPA2-PSK Pairwise Master Key (`PBKDF2-HMAC-SHA1`, 4096 iterations, 32 bytes).
fn pbkdf2_hmac_sha1_wpa2(passphrase: &[u8], ssid: &[u8]) -> [u8; 32] {
    let mut pmk = [0u8; 32];
    for blk in 1u32..=2 {
        let mut salt_blk = Vec::with_capacity(ssid.len() + 4);
        salt_blk.extend_from_slice(ssid);
        salt_blk.extend_from_slice(&blk.to_be_bytes());
        let mut u = hmac_sha1(passphrase, &salt_blk);
        let mut t = u;
        for _ in 1..4096 {
            u = hmac_sha1(passphrase, &u);
            for j in 0..20 {
                t[j] ^= u[j];
            }
        }
        if blk == 1 {
            pmk[0..20].copy_from_slice(&t);
        } else {
            pmk[20..32].copy_from_slice(&t[0..12]);
        }
    }
    pmk
}

/// IEEE 802.11i PRF-384 for WPA2-PSK PTK derivation (`KCK[16] | KEK[16] | TK[16]`).
fn prf_384(pmk: &[u8; 32], aa: [u8; 6], spa: [u8; 6], anonce: &[u8; 32], snonce: &[u8; 32]) -> [u8; 48] {
    let label = b"Pairwise key expansion";
    let (m1, m2) = if aa < spa { (aa, spa) } else { (spa, aa) };
    let (n1, n2) = if anonce < snonce { (anonce, snonce) } else { (snonce, anonce) };

    let mut data = Vec::with_capacity(label.len() + 1 + 12 + 64 + 1);
    data.extend_from_slice(label);
    data.push(0x00);
    data.extend_from_slice(&m1);
    data.extend_from_slice(&m2);
    data.extend_from_slice(n1);
    data.extend_from_slice(n2);
    data.push(0x00);

    let mut ptk = [0u8; 48];
    let last_idx = data.len() - 1;
    for i in 0u8..3 {
        data[last_idx] = i;
        let h = hmac_sha1(pmk, &data);
        let dst_off = (i as usize) * 20;
        let take = (48 - dst_off).min(20);
        ptk[dst_off..dst_off + take].copy_from_slice(&h[..take]);
    }
    ptk
}

// =============================================================================
// Driver State & Hardware Helpers
// =============================================================================

struct WifiState {
    present: bool,
    radio_enabled: bool,
    firmware_loaded: bool,
    bt_coex_active: bool,
    efuse_mac_ok: bool,
    associated: bool,
    ccmp_active: bool,
    vendor_id: u16,
    device_id: u16,
    mmio: u64,
    mac: [u8; 6],
    bssid: [u8; 6],
    channel: u8,
    signal_pct: u8,
    security: u8,
    seq_num: u16,
    chip_name: &'static str,
    ssid: [u8; 32],
    status_note: &'static str,
    pmk: [u8; 32],
    ptk: [u8; 48],
    dma: Option<Rtl8723dDma>,
    aps: Vec<WifiApRecord>,
}

impl WifiState {
    const fn new() -> Self {
        Self {
            present: false,
            radio_enabled: false,
            firmware_loaded: false,
            bt_coex_active: false,
            efuse_mac_ok: false,
            associated: false,
            ccmp_active: false,
            vendor_id: 0,
            device_id: 0,
            mmio: 0,
            mac: [0; 6],
            bssid: [0xFF; 6],
            channel: 6,
            signal_pct: 0,
            security: 1,
            seq_num: 1,
            chip_name: "No Wi-Fi Adapter",
            ssid: [0; 32],
            status_note: "No PCIe 802.11 adapter detected",
            pmk: [0; 32],
            ptk: [0; 48],
            dma: None,
            aps: Vec::new(),
        }
    }

    fn next_seq_ctrl(&mut self) -> u16 {
        let s = self.seq_num & 0x0FFF;
        self.seq_num = self.seq_num.wrapping_add(1) & 0x0FFF;
        s << 4
    }
}

static WIFI: IrqSpinLock<WifiState> = IrqSpinLock::new(WifiState::new());

fn copy_fixed<const N: usize>(dst: &mut [u8; N], src: &str) {
    dst.fill(0);
    let b = src.as_bytes();
    let n = b.len().min(N);
    dst[..n].copy_from_slice(&b[..n]);
}

/// Read a single byte from Realtek physical EFUSE via `REG_EFUSE_CTRL (0x0030)`.
unsafe fn efuse_read_phys_byte(mmio: u64, addr: u16) -> Option<u8> {
    let mut val = mmio_read32(mmio + REG_EFUSE_CTRL);
    val = (val & !0x0003_FF00) | (((addr as u32) & 0x03FF) << 8);
    val &= !0x8000_0000; // Clear bit 31 to issue read
    mmio_write32(mmio + REG_EFUSE_CTRL, val);

    let dl = Timeout::from_ms(5);
    while !dl.expired() {
        let r = mmio_read32(mmio + REG_EFUSE_CTRL);
        if (r & 0x8000_0000) != 0 {
            return Some((r & 0xFF) as u8);
        }
        core::hint::spin_loop();
    }
    None
}

/// Parse Realtek RTL8723DE 512-byte logical EFUSE map to extract factory MAC (`0x011A..0x011F`)
/// and BT-coexistence antenna count byte (`0x00C3`).
unsafe fn read_efuse_rtl8723d(mmio: u64) -> (Option<[u8; 6]>, u8) {
    let mut logical = [0xFFu8; 512];
    let mut phys_addr: u16 = 0;

    while phys_addr < 512 {
        let Some(hdr) = efuse_read_phys_byte(mmio, phys_addr) else {
            break;
        };
        if hdr == 0xFF {
            break;
        }
        phys_addr += 1;
        let (offset, word_en) = if (hdr & 0x1F) == 0x0F {
            // Extended 2-byte EFUSE header
            let Some(hdr2) = efuse_read_phys_byte(mmio, phys_addr) else {
                break;
            };
            phys_addr += 1;
            let off = (((hdr2 & 0xF0) as usize) << 1) | (((hdr & 0xE0) as usize) >> 5);
            (off, hdr2 & 0x0F)
        } else {
            (((hdr >> 4) as usize) & 0x0F, hdr & 0x0F)
        };

        let base = offset * 8;
        for w in 0..4usize {
            if (word_en & (1 << w)) == 0 {
                let b0 = efuse_read_phys_byte(mmio, phys_addr).unwrap_or(0xFF);
                let b1 = efuse_read_phys_byte(mmio, phys_addr + 1).unwrap_or(0xFF);
                phys_addr += 2;
                let dst = base + w * 2;
                if dst + 1 < logical.len() {
                    logical[dst] = b0;
                    logical[dst + 1] = b1;
                }
            }
        }
    }

    let mut mac = [0u8; 6];
    mac.copy_from_slice(&logical[0x011A..0x0120]);
    let valid_mac = mac != [0; 6] && mac != [0xFF; 6] && (mac[0] & 0x01) == 0;
    let bt_ant_cfg = logical[0x00C3];
    (if valid_mac { Some(mac) } else { None }, bt_ant_cfg)
}

/// Search ZirvFS and all mounted partitions for Realtek RTL8723D 8051 MCU firmware.
fn find_rtl8723d_firmware() -> Option<Vec<u8>> {
    let static_paths = [
        "/lib/firmware/rtw8723d_fw.bin",
        "/lib/firmware/rtlwifi/rtl8723defw.bin",
        "/etc/firmware/rtw8723d_fw.bin",
        "/tmp/rtw8723d_fw.bin",
    ];
    for p in &static_paths {
        if let Ok(data) = crate::zirvfs::read_file(p) {
            if data.len() > 32 {
                return Some(data);
            }
        }
    }
    let mounts = crate::zirvfs::list_mounts(16);
    for m in &mounts {
        let mp = core::str::from_utf8(&m.mountpoint)
            .unwrap_or("")
            .trim_end_matches('\0');
        if mp.starts_with("/mnt/") {
            for rel in &[
                "lib/firmware/rtw8723d_fw.bin",
                "lib/firmware/rtlwifi/rtl8723defw.bin",
                "firmware/rtw8723d_fw.bin",
                "firmware/rtl8723defw.bin",
            ] {
                let p = format!("{}/{}", mp, rel);
                if let Ok(data) = crate::zirvfs::read_file(&p) {
                    if data.len() > 32 {
                        return Some(data);
                    }
                }
            }
        }
    }
    None
}

/// Upload Realtek RTL8723D 8051 MCU firmware image to chip SRAM via `REG_MCUFWDL`.
unsafe fn upload_rtl8723d_firmware(mmio: u64, fw: &[u8]) -> bool {
    if fw.len() <= 32 || fw.len() > 64 * 1024 {
        return false;
    }
    let sig = u16::from_le_bytes([fw[0], fw[1]]);
    let payload = if (sig & 0xFFF0) == 0x2300 || (sig & 0xFFF0) == 0x23F0 || sig == 0x5300 {
        &fw[32..]
    } else {
        fw
    };

    // Reset 8051 MCU cleanly before SRAM download
    let mut func_en = mmio_read16(mmio + REG_SYS_FUNC_EN);
    mmio_write16(mmio + REG_SYS_FUNC_EN, func_en & !(1 << 10));
    mmio_write8(mmio + REG_MCUFWDL, 0x00);
    mmio_write8(mmio + REG_MCUFWDL, 0x01); // MCUFWDL_EN

    let page_sz = 4096usize;
    let pages = (payload.len() + page_sz - 1) / page_sz;
    for page in 0..pages.min(8) {
        let mut reg = mmio_read32(mmio + REG_MCUFWDL);
        reg = (reg & !0x0007_0000) | (((page as u32) & 0x7) << 16);
        mmio_write32(mmio + REG_MCUFWDL, reg);
        let start = page * page_sz;
        let end = (start + page_sz).min(payload.len());
        let chunk = &payload[start..end];
        let mut off = 0usize;
        while off + 4 <= chunk.len() {
            let v = u32::from_le_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
            mmio_write32(mmio + 0x1000 + off as u64, v);
            off += 4;
        }
        while off < chunk.len() {
            mmio_write8(mmio + 0x1000 + off as u64, chunk[off]);
            off += 1;
        }
    }

    // Complete download, release 8051 from reset, and wait for checksum + WINTINI ready
    let mut reg = mmio_read32(mmio + REG_MCUFWDL);
    reg = (reg & !0x01) | 0x02;
    mmio_write32(mmio + REG_MCUFWDL, reg);
    func_en = mmio_read16(mmio + REG_SYS_FUNC_EN);
    mmio_write16(mmio + REG_SYS_FUNC_EN, func_en | (1 << 10));

    let dl = Timeout::from_ms(160);
    while !dl.expired() {
        let st = mmio_read32(mmio + REG_MCUFWDL);
        if (st & 0x04) != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Configure RTL8723DE Hardware BT-Coexistence PTA & Shared 2.4 GHz Antenna Arbiter.
unsafe fn init_bt_coex_rtl8723d(mmio: u64, fw_loaded: bool, bt_ant_cfg: u8) -> bool {
    // 1. Enable GPIO/PTA muxing for shared 2.4 GHz BT/Wi-Fi front-end
    let gpio = mmio_read32(mmio + REG_GPIO_MUXCFG);
    mmio_write32(mmio + REG_GPIO_MUXCFG, gpio | (1 << 5));
    let led2 = mmio_read8(mmio + REG_LEDCFG2);
    mmio_write8(mmio + REG_LEDCFG2, led2 | 0x80);
    let pad = mmio_read32(mmio + REG_PAD_CTRL1);
    // Single-antenna HP 15s laptops set DPDT switch control to shared PTA arbiter
    let single_ant = bt_ant_cfg == 0xFF || (bt_ant_cfg & 0x01) != 0;
    mmio_write32(
        mmio + REG_PAD_CTRL1,
        if single_ant { pad | (1 << 23) } else { pad & !(1 << 23) },
    );

    // 2. Program balanced PTA Coexistence Arbitration Table (allows simultaneous Wi-Fi + BT)
    mmio_write32(mmio + REG_BT_COEX_TABLE0, 0x5555_5555);
    mmio_write32(mmio + REG_BT_COEX_TABLE1, 0x5A5A_5A5A);
    mmio_write32(mmio + REG_BT_COEX_TABLE2, 0x00FF_FFFF);
    mmio_write8(mmio + REG_BT_COEX_TABLE3, 0x03);
    mmio_write32(mmio + REG_PTA_CTRL, 0x0000_0003);

    // 3. Notify 8051 MCU via H2C Mailbox 0 (CMD 0x60 = BT Coex Enable) if firmware is active
    if fw_loaded {
        let dl = Timeout::from_ms(10);
        while !dl.expired() && (mmio_read8(mmio + REG_HMETFR) & 0x01) != 0 {
            core::hint::spin_loop();
        }
        // H2C 0x60: [cmd=0x60, enable=1, single_ant, reserved]
        let cmd_dw: u32 = 0x60 | (0x01 << 8) | ((if single_ant { 1u32 } else { 2u32 }) << 16);
        mmio_write16(mmio + REG_HMEBOX_EXT_0, 0x0000);
        mmio_write32(mmio + REG_HMEBOX_0, cmd_dw);
    }
    true
}

/// Tune RTL8723DE 2.4 GHz RF synthesizer to channel `ch` (`1..=13`) via BB 3-wire LSSI.
unsafe fn set_channel_rtl8723d(mmio: u64, ch: u8) {
    if mmio == 0 {
        return;
    }
    let c = ch.clamp(1, 13) as u32;
    // RF Reg 0x18 (RF_CHNLBW): bits 0..7 = channel, bits 10..11 = 20 MHz BW (0x3)
    let rf_data = (0x18u32 << 20) | 0x0000_0C00 | c;
    mmio_write32(mmio + REG_FPGA0_XA_LSSI_PARAM, rf_data);
}

/// Install a 128-bit AES-CCMP Temporal Key into RTL8723DE Hardware Security CAM slot `cam_idx`.
unsafe fn install_ccmp_key_rtl8723d(mmio: u64, cam_idx: u8, bssid: [u8; 6], tk: &[u8; 16]) {
    if mmio == 0 {
        return;
    }
    // Enable TX/RX hardware encryption & key search in REG_SECCFG
    mmio_write16(mmio + REG_SECCFG, 0x00CC);

    let cfg: u32 = (1 << 15) // Valid
        | (4 << 2); // Algorithm 4 = AES-CCMP
    let dws: [u32; 6] = [
        cfg | ((bssid[0] as u32) << 16) | ((bssid[1] as u32) << 24),
        u32::from_le_bytes([bssid[2], bssid[3], bssid[4], bssid[5]]),
        u32::from_le_bytes([tk[0], tk[1], tk[2], tk[3]]),
        u32::from_le_bytes([tk[4], tk[5], tk[6], tk[7]]),
        u32::from_le_bytes([tk[8], tk[9], tk[10], tk[11]]),
        u32::from_le_bytes([tk[12], tk[13], tk[14], tk[15]]),
    ];
    for (word, &val) in dws.iter().enumerate() {
        let addr = ((cam_idx as u32) << 3) | (word as u32);
        mmio_write32(mmio + REG_CAMWRITE, val);
        mmio_write32(mmio + REG_CAMCMD, 0x8001_0000 | addr);
        let dl = Timeout::from_ms(2);
        while !dl.expired() && (mmio_read32(mmio + REG_CAMCMD) & 0x8000_0000) != 0 {
            core::hint::spin_loop();
        }
    }
}

/// Probe PCI/PCIe bus for 802.11 Wireless LAN adapters (full native bring-up for Realtek RTL8723DE).
pub fn init() -> bool {
    let devices = drivers::snapshot_devices();
    let mut found = false;

    for dev in &devices {
        if dev.class_code != 0x02 || dev.subclass != 0x80 {
            continue;
        }
        let chip_name = match (dev.vendor_id, dev.device_id) {
            (0x10EC, 0xD723) => "Realtek RTL8723DE 802.11n PCIe",
            (0x10EC, 0xC821) => "Realtek RTL8821CE 802.11ac PCIe",
            (0x10EC, 0xC822) => "Realtek RTL8822CE 802.11ac PCIe",
            (0x10EC, 0xB822) => "Realtek RTL8822BE 802.11ac PCIe",
            (0x8086, 0x2723) => "Intel Wi-Fi 6 AX200 PCIe",
            (0x8086, 0x02F0) | (0x8086, 0x9DF0) => "Intel Wireless-AC 9560 CNVi",
            (0x8086, _) => "Intel PCIe Wireless LAN",
            (0x10EC, _) => "Realtek PCIe Wireless LAN",
            (0x168C, _) => "Qualcomm Atheros PCIe Wi-Fi",
            _ => "Generic PCIe 802.11 Wi-Fi",
        };

        pci::ensure_d0(dev.bus, dev.slot, dev.func);
        pci::enable_bus_master(dev.bus, dev.slot, dev.func);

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

        let mmio = if bar_phys != 0 {
            mm::map_mmio_uc(bar_phys, 0x4000).unwrap_or(0)
        } else {
            0
        };

        let mut mac = [0x02, 0x87, 0x23, 0xDE, dev.bus, dev.slot];
        let mut fw_loaded = false;
        let mut bt_coex = false;
        let mut efuse_ok = false;
        let mut dma_rings: Option<Rtl8723dDma> = None;
        let mut note = "PCIe ready (place rtw8723d_fw.bin in /lib/firmware)";

        if dev.vendor_id == 0x10EC && dev.device_id == 0xD723 && mmio != 0 {
            unsafe {
                // 1. Unlock register bank & power-on MAC state machine
                mmio_write8(mmio + REG_RSV_CTRL, 0x00);
                let aps = mmio_read32(mmio + REG_APS_FSMCO);
                mmio_write32(mmio + REG_APS_FSMCO, (aps & !0x0002_0000) | 0x0001_0000);
                let dl = Timeout::from_ms(30);
                while !dl.expired() && (mmio_read32(mmio + REG_APS_FSMCO) & 0x0001_0000) != 0 {
                    core::hint::spin_loop();
                }

                // 2. Enable MAC/BB/RF clocks & core functions
                let clkr = mmio_read16(mmio + REG_SYS_CLKR);
                mmio_write16(mmio + REG_SYS_CLKR, clkr | 0x3800);
                let f16 = mmio_read16(mmio + REG_SYS_FUNC_EN);
                mmio_write16(mmio + REG_SYS_FUNC_EN, f16 | 0x160F);

                // 3. Read Realtek 512-byte Logical EFUSE for factory MAC & BT-coex board config
                let (efuse_mac, bt_ant_cfg) = read_efuse_rtl8723d(mmio);
                if let Some(m) = efuse_mac {
                    mac = m;
                    efuse_ok = true;
                } else {
                    let mut hw_mac = [0u8; 6];
                    for i in 0..6u64 {
                        hw_mac[i as usize] = mmio_read8(mmio + REG_MACID + i);
                    }
                    if hw_mac != [0; 6] && hw_mac != [0xFF; 6] {
                        mac = hw_mac;
                    }
                }
                // Write MAC address into MACID hardware filter
                for i in 0..6u64 {
                    mmio_write8(mmio + REG_MACID + i, mac[i as usize]);
                }

                // 4. Enable MAC Command Register, FIFO boundaries & RX/TX packet filter
                mmio_write16(mmio + REG_CR, 0x02FF);
                mmio_write8(mmio + REG_PBP, 0x11);
                mmio_write16(mmio + REG_TRXFF_BNDY, 0x00F5);
                mmio_write32(mmio + REG_TCR, 0x0000_0CF0);
                // RCR: accept unicast/multicast/broadcast/mgmt/data + PHY status for RSSI
                mmio_write32(mmio + REG_RCR, 0x7000_200E);
                mmio_write16(mmio + REG_RXFLTMAP0, 0xFFFF);
                mmio_write16(mmio + REG_RXFLTMAP1, 0xFFFF);
                mmio_write16(mmio + REG_RXFLTMAP2, 0xFFFF);

                // 5. Check / Upload RTL8723D 8051 MCU Firmware
                let mcu = mmio_read32(mmio + REG_MCUFWDL);
                if (mcu & 0x04) != 0 {
                    fw_loaded = true;
                    note = "RTL8723DE ready (MCU fw active, BT-Coex ON)";
                } else if let Some(fw) = find_rtl8723d_firmware() {
                    if upload_rtl8723d_firmware(mmio, &fw) {
                        fw_loaded = true;
                        note = "RTL8723DE firmware loaded (802.11n + BT-Coex)";
                    } else {
                        note = "RTL8723DE fw checksum timeout (check image)";
                    }
                } else {
                    note = "RTL8723DE HW ready (add rtw8723d_fw.bin to /lib/firmware)";
                }

                // 6. Initialize Hardware BT-Coexistence PTA & Shared Antenna Switch
                bt_coex = init_bt_coex_rtl8723d(mmio, fw_loaded, bt_ant_cfg);

                // 7. Allocate & Program PCIe DMA TX (MGQ/BEQ) and RX (RXQ) Rings
                dma_rings = Rtl8723dDma::allocate(mmio);
                set_channel_rtl8723d(mmio, 6);
            }
        } else if dev.vendor_id == 0x8086 {
            note = "Intel PCIe Wi-Fi detected (firmware required)";
        }

        let dma_ok = dma_rings.is_some();
        {
            let mut w = WIFI.lock();
            w.present = true;
            w.radio_enabled = true;
            w.firmware_loaded = fw_loaded;
            w.bt_coex_active = bt_coex;
            w.efuse_mac_ok = efuse_ok;
            w.vendor_id = dev.vendor_id;
            w.device_id = dev.device_id;
            w.mmio = mmio;
            w.mac = mac;
            w.chip_name = chip_name;
            w.status_note = note;
            w.dma = dma_rings;
        }

        kprintln!(
            "[wifi] {:02x}:{:02x}.{} {:04x}:{:04x} {} (fw={}, coex={}, dma={}, efuse={}, MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x})",
            dev.bus,
            dev.slot,
            dev.func,
            dev.vendor_id,
            dev.device_id,
            chip_name,
            fw_loaded,
            bt_coex,
            dma_ok,
            efuse_ok,
            mac[0],
            mac[1],
            mac[2],
            mac[3],
            mac[4],
            mac[5]
        );
        found = true;
        break;
    }

    drivers::register(DriverInfo {
        name: "rtl8723de-wifi",
        category: "network",
        domain: DriverDomain::InKernel,
        active: found,
    });
    found
}

// =============================================================================
// 802.11 Management & Data Frame Builders / Parsers
// =============================================================================

fn build_probe_request(out: &mut [u8], src_mac: [u8; 6], seq_ctrl: u16) -> usize {
    // 802.11 Probe Request: FC = 0x0040 (Type=0 Mgmt, Subtype=4 ProbeReq)
    out[0..2].copy_from_slice(&0x0040u16.to_le_bytes());
    out[2..4].copy_from_slice(&0x0000u16.to_le_bytes()); // Duration
    out[4..10].copy_from_slice(&[0xFF; 6]); // DA = Broadcast
    out[10..16].copy_from_slice(&src_mac); // SA
    out[16..22].copy_from_slice(&[0xFF; 6]); // BSSID = Wildcard
    out[22..24].copy_from_slice(&seq_ctrl.to_le_bytes());
    // IE 0: Wildcard SSID (len 0)
    out[24] = 0x00;
    out[25] = 0x00;
    // IE 1: Supported Rates (1, 2, 5.5, 11, 6, 9, 12, 18 Mbps)
    let rates: [u8; 10] = [0x01, 0x08, 0x82, 0x84, 0x8B, 0x96, 0x0C, 0x12, 0x18, 0x24];
    out[26..36].copy_from_slice(&rates);
    // IE 50: Extended Supported Rates (24, 36, 48, 54 Mbps)
    let erates: [u8; 6] = [0x32, 0x04, 0x30, 0x48, 0x60, 0x6C];
    out[36..42].copy_from_slice(&erates);
    42
}

fn build_open_auth_req(out: &mut [u8], bssid: [u8; 6], src_mac: [u8; 6], seq_ctrl: u16) -> usize {
    out[0..2].copy_from_slice(&0x00B0u16.to_le_bytes()); // Mgmt Authentication
    out[2..4].copy_from_slice(&0x013Au16.to_le_bytes());
    out[4..10].copy_from_slice(&bssid);
    out[10..16].copy_from_slice(&src_mac);
    out[16..22].copy_from_slice(&bssid);
    out[22..24].copy_from_slice(&seq_ctrl.to_le_bytes());
    out[24..26].copy_from_slice(&0x0000u16.to_le_bytes()); // Open System
    out[26..28].copy_from_slice(&0x0001u16.to_le_bytes()); // Auth Seq 1
    out[28..30].copy_from_slice(&0x0000u16.to_le_bytes()); // Status 0
    30
}

fn build_assoc_req(
    out: &mut [u8],
    bssid: [u8; 6],
    src_mac: [u8; 6],
    seq_ctrl: u16,
    ssid: &[u8],
    wpa2: bool,
) -> usize {
    out[0..2].copy_from_slice(&0x0000u16.to_le_bytes()); // Mgmt Assoc Req
    out[2..4].copy_from_slice(&0x013Au16.to_le_bytes());
    out[4..10].copy_from_slice(&bssid);
    out[10..16].copy_from_slice(&src_mac);
    out[16..22].copy_from_slice(&bssid);
    out[22..24].copy_from_slice(&seq_ctrl.to_le_bytes());
    // Capability Info: ESS (bit 0) + Short Preamble (bit 5) + Privacy (bit 4 if WPA2)
    let cap: u16 = 0x0421 | if wpa2 { 0x0010 } else { 0 };
    out[24..26].copy_from_slice(&cap.to_le_bytes());
    out[26..28].copy_from_slice(&10u16.to_le_bytes()); // Listen Interval

    let mut off = 28usize;
    let slen = ssid.len().min(32);
    out[off] = 0x00;
    out[off + 1] = slen as u8;
    out[off + 2..off + 2 + slen].copy_from_slice(&ssid[..slen]);
    off += 2 + slen;

    let rates: [u8; 10] = [0x01, 0x08, 0x82, 0x84, 0x8B, 0x96, 0x0C, 0x12, 0x18, 0x24];
    out[off..off + 10].copy_from_slice(&rates);
    off += 10;

    if wpa2 {
        // Standard IEEE 802.11i RSN IE (Tag 0x30): CCMP group/pairwise + PSK AKM
        let rsn: [u8; 22] = [
            0x30, 20, 0x01, 0x00, // Version 1
            0x00, 0x0F, 0xAC, 0x04, // Group Cipher: AES-CCMP
            0x01, 0x00, 0x00, 0x0F, 0xAC, 0x04, // 1 Pairwise Cipher: AES-CCMP
            0x01, 0x00, 0x00, 0x0F, 0xAC, 0x02, // 1 AKM: PSK
            0x00, 0x00, // RSN Capabilities
        ];
        out[off..off + rsn.len()].copy_from_slice(&rsn);
        off += rsn.len();
    }
    off
}

fn build_deauth_frame(out: &mut [u8], bssid: [u8; 6], src_mac: [u8; 6], seq_ctrl: u16) -> usize {
    out[0..2].copy_from_slice(&0x00C0u16.to_le_bytes()); // Mgmt Deauthentication
    out[2..4].copy_from_slice(&0x0000u16.to_le_bytes());
    out[4..10].copy_from_slice(&bssid);
    out[10..16].copy_from_slice(&src_mac);
    out[16..22].copy_from_slice(&bssid);
    out[22..24].copy_from_slice(&seq_ctrl.to_le_bytes());
    out[24..26].copy_from_slice(&0x0003u16.to_le_bytes()); // Reason 3: Deauth leaving BSS
    26
}

/// Parse an 802.11 Beacon (`0x80`) or Probe Response (`0x50`) frame into a `WifiApRecord`.
fn parse_beacon_or_probe_resp(frame: &[u8], rssi_pct: u8, fallback_ch: u8) -> Option<WifiApRecord> {
    if frame.len() < 36 {
        return None;
    }
    let fc0 = frame[0];
    let ftype = (fc0 >> 2) & 0x03;
    let subtype = (fc0 >> 4) & 0x0F;
    if ftype != 0 || (subtype != 8 && subtype != 5) {
        return None;
    }
    let mut bssid = [0u8; 6];
    bssid.copy_from_slice(&frame[16..22]);
    let cap_info = u16::from_le_bytes([frame[34], frame[35]]);
    let privacy = (cap_info & 0x0010) != 0;

    let mut ssid = [0u8; 32];
    let mut ssid_len = 0usize;
    let mut channel = fallback_ch;
    let mut security: u8 = if privacy { 1 } else { 0 };

    let mut off = 36usize;
    while off + 2 <= frame.len() {
        let tag = frame[off];
        let len = frame[off + 1] as usize;
        if off + 2 + len > frame.len() {
            break;
        }
        let body = &frame[off + 2..off + 2 + len];
        match tag {
            0x00 if len > 0 => {
                ssid_len = len.min(32);
                ssid[..ssid_len].copy_from_slice(&body[..ssid_len]);
            }
            0x03 if len >= 1 => {
                channel = body[0].clamp(1, 14);
            }
            0x30 => {
                // RSN IE: check if SAE (WPA3 AKM 00:0F:AC:08) is advertised
                security = 1;
                if body.windows(4).any(|w| w == [0x00, 0x0F, 0xAC, 0x08]) {
                    security = 2;
                }
            }
            _ => {}
        }
        off += 2 + len;
    }

    if ssid_len == 0 {
        return None; // Skip hidden empty-SSID beacons in visible scan list
    }

    Some(WifiApRecord {
        ssid,
        bssid,
        channel,
        signal_pct: rssi_pct.clamp(10, 100),
        security,
        _pad: [0; 3],
    })
}

/// Build an 802.11 Data + LLC/SNAP frame carrying an EAPOL-Key (M2 or M4) packet.
fn build_eapol_80211_frame(
    out: &mut [u8],
    bssid: [u8; 6],
    src_mac: [u8; 6],
    seq_ctrl: u16,
    eapol_body: &[u8],
) -> usize {
    // 802.11 Data (Type=2, Subtype=0), ToDS=1 (FC = 0x0108)
    out[0..2].copy_from_slice(&0x0108u16.to_le_bytes());
    out[2..4].copy_from_slice(&0x013Au16.to_le_bytes());
    out[4..10].copy_from_slice(&bssid); // Addr1 = BSSID
    out[10..16].copy_from_slice(&src_mac); // Addr2 = SA
    out[16..22].copy_from_slice(&bssid); // Addr3 = DA (Authenticator)
    out[22..24].copy_from_slice(&seq_ctrl.to_le_bytes());
    // LLC/SNAP header + EtherType 0x888E (PAE / EAPOL)
    out[24..32].copy_from_slice(&[0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00, 0x88, 0x8E]);
    let n = eapol_body.len().min(out.len().saturating_sub(32));
    out[32..32 + n].copy_from_slice(&eapol_body[..n]);
    32 + n
}

// =============================================================================
// Public Kernel API (Syscall + ZirvNet Integration)
// =============================================================================

#[allow(dead_code)]
pub fn is_present() -> bool {
    WIFI.lock().present
}

pub fn is_associated() -> bool {
    let w = WIFI.lock();
    w.present && w.radio_enabled && w.associated
}

pub fn mac_addr() -> [u8; 6] {
    WIFI.lock().mac
}

pub fn chip_name() -> &'static str {
    WIFI.lock().chip_name
}

pub fn status() -> WifiInfo {
    let w = WIFI.lock();
    let mut info = WifiInfo {
        present: if w.present { 1 } else { 0 },
        firmware_loaded: if w.firmware_loaded { 1 } else { 0 },
        associated: if w.associated { 1 } else { 0 },
        signal_pct: w.signal_pct,
        vendor_id: w.vendor_id,
        device_id: w.device_id,
        channel: w.channel,
        security: w.security,
        radio_enabled: if w.radio_enabled { 1 } else { 0 },
        bt_coex_active: if w.bt_coex_active { 1 } else { 0 },
        mac: w.mac,
        dma_ready: if w.dma.is_some() { 1 } else { 0 },
        efuse_mac_ok: if w.efuse_mac_ok { 1 } else { 0 },
        chip_name: [0; 32],
        ssid: w.ssid,
        status_note: [0; 48],
    };
    copy_fixed(&mut info.chip_name, w.chip_name);
    copy_fixed(&mut info.status_note, w.status_note);
    info
}

/// Toggle Wi-Fi radio power cleanly (`on = false` deauthenticates & disables MAC TX/RX).
pub fn set_power(on: bool) -> KResult<()> {
    let mut w = WIFI.lock();
    if !w.present {
        return Err(Status::NotFound);
    }
    if !on {
        if w.associated && w.mmio != 0 {
            let mut f = [0u8; 64];
            let seq = w.next_seq_ctrl();
            let bssid = w.bssid;
            let mac = w.mac;
            let n = build_deauth_frame(&mut f, bssid, mac, seq);
            let mmio = w.mmio;
            if let Some(ref mut dma) = w.dma {
                dma.tx_80211(mmio, &f[..n], true, false);
            }
        }
        w.associated = false;
        w.ccmp_active = false;
        w.radio_enabled = false;
        w.signal_pct = 0;
        w.ssid = [0; 32];
        w.status_note = "Wi-Fi radio turned off";
        if w.mmio != 0 && w.vendor_id == 0x10EC && w.device_id == 0xD723 {
            unsafe {
                // Disable MAC TX/RX while keeping BT-Coex PTA alive
                mmio_write16(w.mmio + REG_CR, 0x0000);
            }
        }
    } else {
        w.radio_enabled = true;
        if w.mmio != 0 && w.vendor_id == 0x10EC && w.device_id == 0xD723 {
            unsafe {
                mmio_write16(w.mmio + REG_CR, 0x02FF);
                set_channel_rtl8723d(w.mmio, w.channel.clamp(1, 13));
            }
        }
        w.status_note = if w.firmware_loaded {
            "RTL8723DE radio ON (ready to scan)"
        } else {
            "Wi-Fi radio ON (needs /lib/firmware/rtw8723d_fw.bin)"
        };
    }
    Ok(())
}

/// Disconnect from the active 802.11 network (transmits 802.11 Deauthentication & clears PMK/PTK).
pub fn disconnect() -> KResult<()> {
    let mut w = WIFI.lock();
    if !w.present {
        return Err(Status::NotFound);
    }
    if w.associated && w.mmio != 0 {
        let mut f = [0u8; 64];
        let seq = w.next_seq_ctrl();
        let bssid = w.bssid;
        let mac = w.mac;
        let n = build_deauth_frame(&mut f, bssid, mac, seq);
        let mmio = w.mmio;
        if let Some(ref mut dma) = w.dma {
            dma.tx_80211(mmio, &f[..n], true, false);
        }
        if w.vendor_id == 0x10EC && w.device_id == 0xD723 {
            unsafe {
                mmio_write8(mmio + REG_MSR, 0x00); // No link
                mmio_write16(mmio + REG_SECCFG, 0x0000);
            }
        }
    }
    w.associated = false;
    w.ccmp_active = false;
    w.signal_pct = 0;
    w.bssid = [0xFF; 6];
    w.ssid = [0; 32];
    crate::zirvfs::crypto::zeroize(&mut w.pmk);
    crate::zirvfs::crypto::zeroize(&mut w.ptk);
    w.status_note = "Disconnected from Wi-Fi";
    Ok(())
}

/// Actively scan 2.4 GHz 802.11 channels (`1, 6, 11, 2..13`) via Probe Requests & Beacon RX.
pub fn scan(max: usize) -> Vec<WifiApRecord> {
    let (present, radio_on, mmio, mac, is_rtl) = {
        let w = WIFI.lock();
        (
            w.present,
            w.radio_enabled,
            w.mmio,
            w.mac,
            w.vendor_id == 0x10EC && w.device_id == 0xD723,
        )
    };
    if !present || !radio_on {
        return Vec::new();
    }

    if is_rtl && mmio != 0 {
        let channels: [u8; 13] = [1, 6, 11, 2, 3, 4, 5, 7, 8, 9, 10, 12, 13];
        let mut rx_buf = [0u8; 1600];
        let mut probe_buf = [0u8; 64];

        for &ch in &channels {
            unsafe {
                set_channel_rtl8723d(mmio, ch);
            }
            {
                let mut w = WIFI.lock();
                let seq = w.next_seq_ctrl();
                let n = build_probe_request(&mut probe_buf, mac, seq);
                if let Some(ref mut dma) = w.dma {
                    dma.tx_80211(mmio, &probe_buf[..n], true, false);
                }
            }
            // Dwell ~65 ms per channel collecting Beacons & Probe Responses
            let dl = Timeout::from_ms(65);
            while !dl.expired() {
                let frame = {
                    let mut w = WIFI.lock();
                    w.dma.as_mut().and_then(|d| d.poll_rx_80211(mmio, &mut rx_buf))
                };
                if let Some((flen, rssi_pct)) = frame {
                    if let Some(ap) = parse_beacon_or_probe_resp(&rx_buf[..flen], rssi_pct, ch) {
                        let mut w = WIFI.lock();
                        if let Some(existing) = w.aps.iter_mut().find(|a| a.ssid == ap.ssid) {
                            if ap.signal_pct >= existing.signal_pct {
                                *existing = ap;
                            }
                        } else if w.aps.len() < 32 {
                            w.aps.push(ap);
                        }
                    }
                } else {
                    sched::sleep_ns(3_000_000);
                }
            }
        }

        // Restore operating channel and sort strongest signal first
        let mut w = WIFI.lock();
        let ch = w.channel.clamp(1, 13);
        unsafe {
            set_channel_rtl8723d(mmio, ch);
        }
        w.aps.sort_by(|a, b| b.signal_pct.cmp(&a.signal_pct));
    }

    WIFI.lock().aps.iter().copied().take(max).collect()
}

/// Connect to an 802.11 network (Open or WPA2-PSK):
/// 1. Derives exact IEEE 802.11i PMK via `PBKDF2-HMAC-SHA1(passphrase, ssid, 4096)`
/// 2. Tunes RTL8723DE to target channel & sets `REG_BSSID`
/// 3. Runs Open System Auth -> Association Request -> WPA2-PSK 4-Way EAPOL Handshake & CCMP CAM key install
/// 4. Notifies `ZirvNet` to bind Wi-Fi + run DHCPv4 if wired Ethernet is offline!
pub fn connect(req: &WifiConnectRequest) -> KResult<()> {
    let ssid_len = req.ssid.iter().position(|&b| b == 0).unwrap_or(req.ssid.len());
    let pass_len = req
        .passphrase
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(req.passphrase.len());
    if ssid_len == 0 {
        return Err(Status::InvalidArg);
    }

    let (present, radio_on, fw_loaded, mmio, mac, target_bssid, target_ch, target_sec, is_rtl) = {
        let w = WIFI.lock();
        let matched_ap = w.aps.iter().find(|ap| {
            let l = ap.ssid.iter().position(|&b| b == 0).unwrap_or(ap.ssid.len());
            l == ssid_len && ap.ssid[..l] == req.ssid[..ssid_len]
        });
        (
            w.present,
            w.radio_enabled,
            w.firmware_loaded,
            w.mmio,
            w.mac,
            matched_ap.map(|a| a.bssid).unwrap_or([0xFF; 6]),
            matched_ap.map(|a| a.channel).unwrap_or(6),
            matched_ap
                .map(|a| a.security)
                .unwrap_or(if pass_len > 0 { 1 } else { 0 }),
            w.vendor_id == 0x10EC && w.device_id == 0xD723,
        )
    };

    if !present {
        return Err(Status::NotFound);
    }
    if !radio_on {
        return Err(Status::BadState);
    }

    // 1. Derive exact IEEE 802.11i WPA2-PSK PMK (PBKDF2-HMAC-SHA1, 4096 iterations)
    let pmk = if pass_len > 0 {
        pbkdf2_hmac_sha1_wpa2(&req.passphrase[..pass_len], &req.ssid[..ssid_len])
    } else {
        [0u8; 32]
    };

    {
        let mut w = WIFI.lock();
        w.pmk = pmk;
        w.ssid = req.ssid;
        w.bssid = target_bssid;
        w.channel = target_ch;
        w.security = target_sec;
        if !fw_loaded {
            w.status_note = "PMK derived; awaiting /lib/firmware/rtw8723d_fw.bin";
            return Err(Status::NotSupported);
        }
    }

    // 2. Real RTL8723DE 802.11 Auth -> Assoc -> 4-Way EAPOL Handshake over DMA rings
    let mut auth_ok = false;
    let mut assoc_ok = false;
    let mut ccmp_ok = false;

    if is_rtl && mmio != 0 {
        unsafe {
            set_channel_rtl8723d(mmio, target_ch);
            for i in 0..6u64 {
                mmio_write8(mmio + REG_BSSID + i, target_bssid[i as usize]);
            }
            mmio_write8(mmio + REG_MSR, 0x02); // Infrastructure STA mode
        }

        let mut tx_buf = [0u8; 512];
        let mut rx_buf = [0u8; 1600];

        // 2a. Send 802.11 Open Authentication (Seq 1)
        {
            let mut w = WIFI.lock();
            let seq = w.next_seq_ctrl();
            let n = build_open_auth_req(&mut tx_buf, target_bssid, mac, seq);
            if let Some(ref mut dma) = w.dma {
                dma.tx_80211(mmio, &tx_buf[..n], true, false);
            }
        }
        let dl_auth = Timeout::from_ms(400);
        while !dl_auth.expired() {
            let pkt = {
                let mut w = WIFI.lock();
                w.dma.as_mut().and_then(|d| d.poll_rx_80211(mmio, &mut rx_buf))
            };
            if let Some((flen, _)) = pkt {
                if flen >= 30 && (rx_buf[0] & 0xFC) == 0xB0 && rx_buf[16..22] == target_bssid {
                    let status_code = u16::from_le_bytes([rx_buf[28], rx_buf[29]]);
                    if status_code == 0 {
                        auth_ok = true;
                        break;
                    }
                }
            } else {
                sched::sleep_ns(3_000_000);
            }
        }

        // 2b. Send 802.11 Association Request
        if auth_ok {
            {
                let mut w = WIFI.lock();
                let seq = w.next_seq_ctrl();
                let n = build_assoc_req(
                    &mut tx_buf,
                    target_bssid,
                    mac,
                    seq,
                    &req.ssid[..ssid_len],
                    target_sec > 0,
                );
                if let Some(ref mut dma) = w.dma {
                    dma.tx_80211(mmio, &tx_buf[..n], true, false);
                }
            }
            let dl_assoc = Timeout::from_ms(500);
            while !dl_assoc.expired() {
                let pkt = {
                    let mut w = WIFI.lock();
                    w.dma.as_mut().and_then(|d| d.poll_rx_80211(mmio, &mut rx_buf))
                };
                if let Some((flen, _)) = pkt {
                    if flen >= 30 && (rx_buf[0] & 0xFC) == 0x10 && rx_buf[16..22] == target_bssid {
                        let status_code = u16::from_le_bytes([rx_buf[26], rx_buf[27]]);
                        if status_code == 0 {
                            assoc_ok = true;
                            break;
                        }
                    }
                } else {
                    sched::sleep_ns(3_000_000);
                }
            }
        }

        // 2c. WPA2-PSK 4-Way EAPOL Handshake (M1 -> M2 -> M3 -> M4 -> AES-CCMP CAM install)
        if assoc_ok && target_sec > 0 {
            let mut snonce = [0u8; 32];
            crate::security::random_bytes(&mut snonce);
            let mut ptk = [0u8; 48];
            let mut m2_sent = false;

            let dl_eapol = Timeout::from_ms(1200);
            while !dl_eapol.expired() {
                let pkt = {
                    let mut w = WIFI.lock();
                    w.dma.as_mut().and_then(|d| d.poll_rx_80211(mmio, &mut rx_buf))
                };
                if let Some((flen, _)) = pkt {
                    // Check 802.11 Data frame with LLC/SNAP EtherType 0x888E (EAPOL)
                    if flen >= 32 + 99
                        && (rx_buf[0] & 0x0C) == 0x08
                        && rx_buf[24..32] == [0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00, 0x88, 0x8E]
                    {
                        let eapol = &rx_buf[32..flen];
                        if eapol[1] == 0x03 && eapol.len() >= 99 {
                            let key_info = u16::from_be_bytes([eapol[5], eapol[6]]);
                            let has_mic = (key_info & 0x0100) != 0;
                            let has_ack = (key_info & 0x0080) != 0;
                            let replay = &eapol[9..17];

                            if has_ack && !has_mic && !m2_sent {
                                // EAPOL Message 1 -> derive PTK & transmit M2 with HMAC-SHA1-128 MIC
                                let mut anonce = [0u8; 32];
                                anonce.copy_from_slice(&eapol[17..49]);
                                ptk = prf_384(&pmk, target_bssid, mac, &anonce, &snonce);

                                let rsn_ie: [u8; 22] = [
                                    0x30, 20, 0x01, 0x00, 0x00, 0x0F, 0xAC, 0x04, 0x01, 0x00, 0x00,
                                    0x0F, 0xAC, 0x04, 0x01, 0x00, 0x00, 0x0F, 0xAC, 0x02, 0x00,
                                    0x00,
                                ];
                                let mut m2 = [0u8; 99 + 22];
                                m2[0] = 0x01; // 802.1X-2001
                                m2[1] = 0x03; // EAPOL-Key
                                m2[2..4].copy_from_slice(&((95 + rsn_ie.len()) as u16).to_be_bytes());
                                m2[4] = 0x02; // RSN Key Descriptor
                                m2[5..7].copy_from_slice(&0x010Au16.to_be_bytes()); // Pairwise + MIC + HMAC-SHA1/AES
                                m2[7..9].copy_from_slice(&16u16.to_be_bytes());
                                m2[9..17].copy_from_slice(replay);
                                m2[17..49].copy_from_slice(&snonce);
                                m2[97..99].copy_from_slice(&(rsn_ie.len() as u16).to_be_bytes());
                                m2[99..99 + rsn_ie.len()].copy_from_slice(&rsn_ie);

                                let mic = hmac_sha1(&ptk[0..16], &m2);
                                m2[81..97].copy_from_slice(&mic[0..16]);

                                let mut w = WIFI.lock();
                                let seq = w.next_seq_ctrl();
                                let n = build_eapol_80211_frame(&mut tx_buf, target_bssid, mac, seq, &m2);
                                if let Some(ref mut dma) = w.dma {
                                    dma.tx_80211(mmio, &tx_buf[..n], false, false);
                                }
                                m2_sent = true;
                            } else if has_ack && has_mic && m2_sent {
                                // EAPOL Message 3 -> transmit M4 & install AES-CCMP TK in Hardware CAM
                                let mut m4 = [0u8; 99];
                                m4[0] = 0x01;
                                m4[1] = 0x03;
                                m4[2..4].copy_from_slice(&95u16.to_be_bytes());
                                m4[4] = 0x02;
                                m4[5..7].copy_from_slice(&0x030Au16.to_be_bytes()); // Secure + MIC + Pairwise
                                m4[9..17].copy_from_slice(replay);
                                let mic = hmac_sha1(&ptk[0..16], &m4);
                                m4[81..97].copy_from_slice(&mic[0..16]);

                                let mut w = WIFI.lock();
                                let seq = w.next_seq_ctrl();
                                let n = build_eapol_80211_frame(&mut tx_buf, target_bssid, mac, seq, &m4);
                                if let Some(ref mut dma) = w.dma {
                                    dma.tx_80211(mmio, &tx_buf[..n], false, false);
                                }
                                w.ptk = ptk;
                                let mut tk = [0u8; 16];
                                tk.copy_from_slice(&ptk[32..48]);
                                unsafe {
                                    install_ccmp_key_rtl8723d(mmio, 4, target_bssid, &tk);
                                }
                                ccmp_ok = true;
                                break;
                            }
                        }
                    }
                } else {
                    sched::sleep_ns(3_000_000);
                }
            }
        }
    }

    {
        let mut w = WIFI.lock();
        if !assoc_ok {
            w.associated = false;
            w.status_note = if !auth_ok {
                "AP did not respond to 802.11 Auth (check signal/SSID)"
            } else {
                "802.11 Association rejected by Access Point"
            };
            return Err(Status::TimedOut);
        }
        if target_sec > 0 && !ccmp_ok {
            w.associated = false;
            w.status_note = "WPA2 4-way handshake timed out (verify password)";
            return Err(Status::AccessDenied);
        }
        w.associated = true;
        w.ccmp_active = ccmp_ok;
        w.signal_pct = w
            .aps
            .iter()
            .find(|a| a.bssid == target_bssid)
            .map(|a| a.signal_pct)
            .unwrap_or(82);
        w.status_note = if ccmp_ok {
            "Connected (WPA2-PSK AES-CCMP)"
        } else {
            "Connected (Open 802.11n)"
        };
    }

    // Automatically attach ZirvNet over RTL8723DE Wi-Fi & acquire DHCPv4 if Ethernet has no link!
    crate::zirvnet::attach_wifi_if_offline();
    Ok(())
}

// =============================================================================
// ZirvNet Layer-2 Bridge (Ethernet II <-> 802.11 Data LLC/SNAP)
// =============================================================================

/// Encapsulate an Ethernet II frame (`[dst:6, src:6, ethertype:2, payload...]`) into an
/// 802.11 Data + LLC/SNAP (`AA:AA:03`) frame and transmit on RTL8723DE `BEQ`.
pub fn net_send_ethernet(eth_frame: &[u8]) -> bool {
    if eth_frame.len() < 14 || eth_frame.len() > 1518 {
        return false;
    }
    let mut w = WIFI.lock();
    if !w.present || !w.radio_enabled || !w.associated || w.mmio == 0 {
        return false;
    }
    let mmio = w.mmio;
    let bssid = w.bssid;
    let src_mac = w.mac;
    let encrypt = w.ccmp_active;
    let seq = w.next_seq_ctrl();

    let mut dot11 = [0u8; 1600];
    // FC: Type=Data(2), Subtype=0, ToDS=1, Protected=encrypt
    let fc: u16 = 0x0108 | if encrypt { 0x4000 } else { 0 };
    dot11[0..2].copy_from_slice(&fc.to_le_bytes());
    dot11[2..4].copy_from_slice(&0x013Au16.to_le_bytes());
    dot11[4..10].copy_from_slice(&bssid); // Addr1 = BSSID
    dot11[10..16].copy_from_slice(&src_mac); // Addr2 = SA
    dot11[16..22].copy_from_slice(&eth_frame[0..6]); // Addr3 = Final DA
    dot11[22..24].copy_from_slice(&seq.to_le_bytes());
    dot11[24..30].copy_from_slice(&[0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00]);
    let payload_len = eth_frame.len() - 12; // EtherType(2) + L3 payload
    dot11[30..30 + payload_len].copy_from_slice(&eth_frame[12..]);

    if let Some(ref mut dma) = w.dma {
        dma.tx_80211(mmio, &dot11[..30 + payload_len], false, encrypt)
    } else {
        false
    }
}

/// Poll `RXQ` for the next 802.11 Data frame and unwrap LLC/SNAP back into an Ethernet II frame.
pub fn net_poll_ethernet(out: &mut [u8]) -> Option<usize> {
    let mut w = WIFI.lock();
    if !w.present || !w.radio_enabled || !w.associated || w.mmio == 0 {
        return None;
    }
    let mmio = w.mmio;
    let mut rx_buf = [0u8; 1600];
    let (flen, rssi_pct) = w.dma.as_mut()?.poll_rx_80211(mmio, &mut rx_buf)?;
    w.signal_pct = rssi_pct;

    // Require 802.11 Data frame (Type=2, FromDS=1) with LLC/SNAP AA:AA:03:00:00:00
    if flen < 32 {
        return None;
    }
    let ftype = (rx_buf[0] >> 2) & 0x03;
    let from_ds = (rx_buf[1] & 0x02) != 0;
    let is_qos = (rx_buf[0] & 0x80) != 0;
    let hdr_len = if is_qos { 26usize } else { 24usize };
    if ftype != 2 || !from_ds || flen < hdr_len + 8 {
        return None;
    }
    if rx_buf[hdr_len..hdr_len + 6] != [0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00] {
        return None;
    }
    let eth_tail = &rx_buf[hdr_len + 6..flen]; // EtherType(2) + L3 payload
    let total = 12 + eth_tail.len();
    if total > out.len() {
        return None;
    }
    out[0..6].copy_from_slice(&rx_buf[4..10]); // DA = Addr1
    out[6..12].copy_from_slice(&rx_buf[16..22]); // SA = Addr3
    out[12..total].copy_from_slice(eth_tail);
    Some(total)
}
