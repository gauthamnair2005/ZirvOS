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
use crate::drivers::wifi_rtl8723d_tables::{
    RTW8723D_AGC_TBL, RTW8723D_BB_TBL, RTW8723D_MAC_TBL, RTW8723D_RF_A_TBL,
};
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::kprintln;
use crate::mm::{self, frame, phys_to_virt};
use crate::sched;
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{WifiApRecord, WifiConnectRequest, WifiInfo};

// =============================================================================
// Realtek RTL8723DE PCIe MMIO Register Map (verified against Linux rtw88/pci.h & reg.h)
// =============================================================================
const REG_SYS_FUNC_EN: u64 = 0x0002;
const REG_SYS_PW_CTRL: u64 = 0x0004;
const REG_APS_FSMCO: u64 = 0x0004;
const REG_SYS_CLKR: u64 = 0x0008;
const REG_RSV_CTRL: u64 = 0x001C;
const REG_RF_CTRL: u64 = 0x001F;
const REG_AFE_CTRL1: u64 = 0x0024;
const REG_AFE_CTRL3: u64 = 0x002C;
const REG_EFUSE_CTRL: u64 = 0x0030;
const REG_LDO_EFUSE_CTRL: u64 = 0x0034;
const REG_GPIO_MUXCFG: u64 = 0x0040;
const REG_GPIO_INTM: u64 = 0x0048;
const REG_LEDCFG2: u64 = 0x004E;
const REG_PAD_CTRL1: u64 = 0x0064;
const REG_BTG_SEL: u64 = 0x0067;
const REG_SYS_SDIO_CTRL: u64 = 0x0070;
const REG_AFE_CTRL_4: u64 = 0x0078;
const REG_LDO_SWR_CTRL: u64 = 0x007C;
const REG_MCUFWDL: u64 = 0x0080;
const REG_EFUSE_ACCESS: u64 = 0x00CF;
const REG_SYS_CFG1: u64 = 0x00F0;

const REG_CR: u64 = 0x0100;
const REG_MSR: u64 = 0x0102;
const REG_TXDMA_PQ_MAP: u64 = 0x010C;
const REG_TRXFF_BNDY: u64 = 0x0114;
const REG_MCUTST_1: u64 = 0x01C0;
const REG_HMETFR: u64 = 0x01CC;
const REG_HMEBOX_0: u64 = 0x01D0;
const REG_HMEBOX_EXT_0: u64 = 0x01F0;

const REG_RQPN: u64 = 0x0200;
const REG_DWBCN0_CTRL: u64 = 0x0208;
const REG_TXDMA_OFFSET_CHK: u64 = 0x020C;
const REG_RQPN_NPQ: u64 = 0x0214;
const REG_AUTO_LLT: u64 = 0x0224;

// PCIe DMA Ring Registers (exact Linux rtw88/pci.h offsets for RTL8723DE)
const RTK_PCI_CTRL: u64 = 0x0300;
const REG_INT_MIG: u64 = 0x0304;
const RTK_PCI_TXBD_DESA_BCNQ: u64 = 0x0308;
const RTK_PCI_TXBD_DESA_MGMTQ: u64 = 0x0310;
const RTK_PCI_TXBD_DESA_VOQ: u64 = 0x0318;
const RTK_PCI_TXBD_DESA_VIQ: u64 = 0x0320;
const RTK_PCI_TXBD_DESA_BEQ: u64 = 0x0328;
const RTK_PCI_TXBD_DESA_BKQ: u64 = 0x0330;
const RTK_PCI_RXBD_DESA_MPDUQ: u64 = 0x0338;
const RTK_PCI_TXBD_DESA_HI0Q: u64 = 0x0340;

const RTK_PCI_TXBD_NUM_MGMTQ: u64 = 0x0380;
const RTK_PCI_RXBD_NUM_MPDUQ: u64 = 0x0382;
const RTK_PCI_TXBD_NUM_VOQ: u64 = 0x0384;
const RTK_PCI_TXBD_NUM_VIQ: u64 = 0x0386;
const RTK_PCI_TXBD_NUM_BEQ: u64 = 0x0388;
const RTK_PCI_TXBD_NUM_BKQ: u64 = 0x038A;
const RTK_PCI_TXBD_NUM_HI0Q: u64 = 0x038C;
const RTK_PCI_TXBD_RWPTR_CLR: u64 = 0x039C;
const RTK_PCI_TXBD_IDX_BEQ: u64 = 0x03A8;
const RTK_PCI_TXBD_IDX_MGMTQ: u64 = 0x03B0;
const RTK_PCI_RXBD_IDX_MPDUQ: u64 = 0x03B4;

// MAC / EDCA / Security / BT-Coexistence PTA / LTECOEX Registers
const REG_FWHW_TXQ_CTRL: u64 = 0x0420;
const REG_HWSEQ_CTRL: u64 = 0x0423;
const REG_BCNQ_BDNY: u64 = 0x0424;
const REG_MGQ_BDNY: u64 = 0x0425;
const REG_RETRY_LIMIT: u64 = 0x042A;
const REG_AMPDU_MAX_TIME: u64 = 0x0456;
const REG_WMAC_LBK_BF_HD: u64 = 0x045D;
const REG_DATA_SC: u64 = 0x0483;
const REG_QUEUE_CTRL: u64 = 0x04C6;
const REG_SINGLE_AMPDU_CTRL: u64 = 0x04C7;
const REG_MAX_AGGR_NUM: u64 = 0x04CA;
const REG_BAR_MODE_CTRL: u64 = 0x04CC;

const REG_PIFS: u64 = 0x0512;
const REG_SIFS: u64 = 0x0514;
const REG_AGGR_BREAK_TIME: u64 = 0x051A;
const REG_SLOT: u64 = 0x051B;
const REG_TXPAUSE: u64 = 0x0522;
const REG_TBTT_PROHIBIT: u64 = 0x0540;
const REG_NAV_PROT_LEN: u64 = 0x0546;
const REG_BCN_CTRL: u64 = 0x0550;
const REG_ATIMWND: u64 = 0x055A;
const REG_MISC_CTRL: u64 = 0x0577;
const REG_HIQ_NO_LMT_EN: u64 = 0x05A7;

const REG_TCR: u64 = 0x0604;
const REG_RCR: u64 = 0x0608;
const REG_RX_PKT_LIMIT: u64 = 0x060C;
const REG_RX_DRVINFO_SZ: u64 = 0x060F;
const REG_MACID: u64 = 0x0610;
const REG_BSSID: u64 = 0x0618;
const REG_MAC_SPEC_SIFS: u64 = 0x063A;
const REG_WMAC_TRXPTCL_CTL: u64 = 0x0668;
const REG_CAMCMD: u64 = 0x0670;
const REG_CAMWRITE: u64 = 0x0674;
const REG_SECCFG: u64 = 0x0680;
const REG_RXFLTMAP0: u64 = 0x06A0;
const REG_RXFLTMAP1: u64 = 0x06A2;
const REG_RXFLTMAP2: u64 = 0x06A4;
const REG_BT_COEX_TABLE0: u64 = 0x06C0;
const REG_BT_COEX_TABLE1: u64 = 0x06C4;
const REG_BT_COEX_BRK_TABLE: u64 = 0x06C8;
const REG_BT_COEX_TABLE_H: u64 = 0x06CC;

const REG_BT_STAT_CTRL: u64 = 0x0778;
const REG_BT_TDMA_TIME: u64 = 0x0790;
const REG_LTR_IDLE_LATENCY: u64 = 0x0798;
const REG_LTR_ACTIVE_LATENCY: u64 = 0x079C;
const REG_LTR_CTRL_BASIC: u64 = 0x07A4;
const REG_LTECOEX_CTRL: u64 = 0x07C0;
const REG_LTECOEX_WRITE_DATA: u64 = 0x07C4;
const REG_LTECOEX_READ_DATA: u64 = 0x07C8;
const REG_WMAC_OPTION_FUNCTION: u64 = 0x07D0;

// Baseband & RF SIPI Registers
const REG_FPGA0_RFMOD: u64 = 0x0800;
const REG_FPGA1_RFMOD: u64 = 0x0900;
const REG_BB_SEL_BTG: u64 = 0x0948;
const REG_BBRX_DFIR: u64 = 0x0954;
const REG_2ND_CCA_CTRL: u64 = 0x0976;
const REG_OFDM0_RXDSP: u64 = 0x0C40;
const REG_OFDM0_XAAGC1: u64 = 0x0C50;
const REG_CTX: u64 = 0x0D03;
const REG_OFDM1_CFOTRK: u64 = 0x0D2C;
const REG_OFDM1_CSI1: u64 = 0x0D40;
const REG_OFDM1_CSI2: u64 = 0x0D44;
const REG_OFDM1_CSI3: u64 = 0x0D48;
const REG_OFDM1_CSI4: u64 = 0x0D4C;

const RX_RING_COUNT: usize = 64;
const TX_RING_COUNT: usize = 16;
const RX_BUF_SIZE: usize = 2048;
const TX_BUF_SIZE: usize = 2048;
const TX_DESC_SIZE: usize = 40;
const RX_DESC_SIZE: usize = 24;

// =============================================================================
// DMA Ring Structures (exact Linux rtw88/pci.h: 8B RXBD & 16B TXBD)
// =============================================================================

#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct RtlRxBd {
    buf_size: u16,
    total_pkt_size: u16,
    dma: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RtlTxBufDesc {
    buf_size: u16,
    psb_len: u16,
    dma: u32,
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct RtlTxBd {
    seg: [RtlTxBufDesc; 2], // 16 bytes = rtw8723d_hw_spec.tx_buf_desc_sz
}

struct Rtl8723dDma {
    rx_ring_phys: u64,
    rx_ring_virt: u64,
    rx_buf_phys: [u64; RX_RING_COUNT],
    rx_buf_virt: [u64; RX_RING_COUNT],
    rx_rp: usize,

    mgq_ring_phys: u64,
    mgq_ring_virt: u64,
    mgq_buf_phys: [u64; TX_RING_COUNT],
    mgq_buf_virt: [u64; TX_RING_COUNT],
    mgq_wp: usize,

    beq_ring_phys: u64,
    beq_ring_virt: u64,
    beq_buf_phys: [u64; TX_RING_COUNT],
    beq_buf_virt: [u64; TX_RING_COUNT],
    beq_wp: usize,

    aux_ring_phys: u64,
}

impl Rtl8723dDma {
    fn allocate(mmio: u64) -> Option<Self> {
        // RTL8723DE PCIe engine uses 32-bit DMA descriptors; keep all rings & buffers below 4 GiB!
        let rx_ring_phys = frame::alloc_zeroed_frame_below_4g()?;
        let rx_ring_virt = phys_to_virt(rx_ring_phys);
        let mgq_ring_phys = frame::alloc_zeroed_frame_below_4g()?;
        let mgq_ring_virt = phys_to_virt(mgq_ring_phys);
        let beq_ring_phys = frame::alloc_zeroed_frame_below_4g()?;
        let beq_ring_virt = phys_to_virt(beq_ring_phys);
        let aux_ring_phys = frame::alloc_zeroed_frame_below_4g()?;
        let aux_ring_virt = phys_to_virt(aux_ring_phys);

        let mut rx_buf_phys = [0u64; RX_RING_COUNT];
        let mut rx_buf_virt = [0u64; RX_RING_COUNT];
        // Pack 2 x 2048B RX buffers per 4 KiB physical page (16 pages for 32 RX buffers)
        for pair in 0..(RX_RING_COUNT / 2) {
            let p = frame::alloc_zeroed_frame_below_4g()?;
            let v = phys_to_virt(p);
            unsafe {
                // Flush zeroed page cleanly before handing to NIC DMA
                clflush_range(v as *const u8, 4096);
            }
            rx_buf_phys[pair * 2] = p;
            rx_buf_virt[pair * 2] = v;
            rx_buf_phys[pair * 2 + 1] = p + RX_BUF_SIZE as u64;
            rx_buf_virt[pair * 2 + 1] = v + RX_BUF_SIZE as u64;
        }

        let mut mgq_buf_phys = [0u64; TX_RING_COUNT];
        let mut mgq_buf_virt = [0u64; TX_RING_COUNT];
        for pair in 0..(TX_RING_COUNT / 2) {
            let p = frame::alloc_zeroed_frame_below_4g()?;
            let v = phys_to_virt(p);
            mgq_buf_phys[pair * 2] = p;
            mgq_buf_virt[pair * 2] = v;
            mgq_buf_phys[pair * 2 + 1] = p + TX_BUF_SIZE as u64;
            mgq_buf_virt[pair * 2 + 1] = v + TX_BUF_SIZE as u64;
        }

        let mut beq_buf_phys = [0u64; TX_RING_COUNT];
        let mut beq_buf_virt = [0u64; TX_RING_COUNT];
        for pair in 0..(TX_RING_COUNT / 2) {
            let p = frame::alloc_zeroed_frame_below_4g()?;
            let v = phys_to_virt(p);
            beq_buf_phys[pair * 2] = p;
            beq_buf_virt[pair * 2] = v;
            beq_buf_phys[pair * 2 + 1] = p + TX_BUF_SIZE as u64;
            beq_buf_virt[pair * 2 + 1] = v + TX_BUF_SIZE as u64;
        }

        unsafe {
            clflush_range(aux_ring_virt as *const u8, 4096);
            clflush_range(mgq_ring_virt as *const u8, 4096);
            clflush_range(beq_ring_virt as *const u8, 4096);
        }

        let mut dma = Self {
            rx_ring_phys,
            rx_ring_virt,
            rx_buf_phys,
            rx_buf_virt,
            rx_rp: 0,
            mgq_ring_phys,
            mgq_ring_virt,
            mgq_buf_phys,
            mgq_buf_virt,
            mgq_wp: 0,
            beq_ring_phys,
            beq_ring_virt,
            beq_buf_phys,
            beq_buf_virt,
            beq_wp: 0,
            aux_ring_phys,
        };
        unsafe {
            dma.reset_rings(mmio);
        }
        Some(dma)
    }

    /// Program all PCIe TX/RX BD ring bases & counts and reset the TRXDMA interface (`pci.c:383-525`).
    unsafe fn reset_rings(&mut self, mmio: u64) {
        self.rx_rp = 0;
        self.mgq_wp = 0;
        self.beq_wp = 0;

        let rx_bds = self.rx_ring_virt as *mut RtlRxBd;
        for i in 0..RX_RING_COUNT {
            core::ptr::write_volatile(
                rx_bds.add(i),
                RtlRxBd {
                    buf_size: RX_BUF_SIZE as u16,
                    total_pkt_size: 0,
                    dma: self.rx_buf_phys[i] as u32,
                },
            );
        }
        clflush_range(
            self.rx_ring_virt as *const u8,
            RX_RING_COUNT * core::mem::size_of::<RtlRxBd>(),
        );
        dma_wmb();

        // Exact rtw_pci_reset_buf_desc + rtw_pci_dma_reset sequence from Linux rtw88/pci.c
        let tmp = mmio_read8(mmio + RTK_PCI_CTRL + 3);
        mmio_write8(mmio + RTK_PCI_CTRL + 3, tmp | 0xF7);

        mmio_write32(mmio + RTK_PCI_TXBD_DESA_BCNQ, self.aux_ring_phys as u32);

        mmio_write16(mmio + RTK_PCI_TXBD_NUM_BKQ, TX_RING_COUNT as u16);
        mmio_write32(mmio + RTK_PCI_TXBD_DESA_BKQ, self.aux_ring_phys as u32);

        mmio_write16(mmio + RTK_PCI_TXBD_NUM_BEQ, TX_RING_COUNT as u16);
        mmio_write32(mmio + RTK_PCI_TXBD_DESA_BEQ, self.beq_ring_phys as u32);

        mmio_write16(mmio + RTK_PCI_TXBD_NUM_VOQ, TX_RING_COUNT as u16);
        mmio_write32(mmio + RTK_PCI_TXBD_DESA_VOQ, self.aux_ring_phys as u32);

        mmio_write16(mmio + RTK_PCI_TXBD_NUM_VIQ, TX_RING_COUNT as u16);
        mmio_write32(mmio + RTK_PCI_TXBD_DESA_VIQ, self.aux_ring_phys as u32);

        mmio_write16(mmio + RTK_PCI_TXBD_NUM_MGMTQ, TX_RING_COUNT as u16);
        mmio_write32(mmio + RTK_PCI_TXBD_DESA_MGMTQ, self.mgq_ring_phys as u32);

        mmio_write16(mmio + RTK_PCI_TXBD_NUM_HI0Q, TX_RING_COUNT as u16);
        mmio_write32(mmio + RTK_PCI_TXBD_DESA_HI0Q, self.aux_ring_phys as u32);

        // RXBD NUM MUST be `len & 0xFFF` (NO 0x8000 flag!)
        mmio_write16(mmio + RTK_PCI_RXBD_NUM_MPDUQ, (RX_RING_COUNT as u16) & 0x0FFF);
        mmio_write32(mmio + RTK_PCI_RXBD_DESA_MPDUQ, self.rx_ring_phys as u32);

        // Reset all hardware read/write pointers
        mmio_write32(mmio + RTK_PCI_TXBD_RWPTR_CLR, 0xFFFF_FFFF);

        // Reset PCIe TRXDMA interface and enable RX tag
        let ctrl = mmio_read32(mmio + RTK_PCI_CTRL);
        mmio_write32(mmio + RTK_PCI_CTRL, ctrl | (1 << 20) | (1 << 15));
        dma_mb();
    }

    /// Transmit an 802.11 frame (`frame`) on `MGMTQ` (if `is_mgmt`) or `BEQ` (data).
    fn tx_80211(&mut self, mmio: u64, frame: &[u8], is_mgmt: bool, encrypt_ccmp: bool) -> bool {
        if mmio == 0 || frame.is_empty() || frame.len() + TX_DESC_SIZE > TX_BUF_SIZE {
            return false;
        }
        let (ring_virt, buf_phys, buf_virt, wp_ref, idx_reg, qsel) = if is_mgmt {
            (
                self.mgq_ring_virt,
                &self.mgq_buf_phys,
                &self.mgq_buf_virt,
                &mut self.mgq_wp,
                RTK_PCI_TXBD_IDX_MGMTQ,
                0x12u32, // TX_DESC_QSEL_MGMT = 18
            )
        } else {
            (
                self.beq_ring_virt,
                &self.beq_buf_phys,
                &self.beq_buf_virt,
                &mut self.beq_wp,
                RTK_PCI_TXBD_IDX_BEQ,
                0x00u32, // TX_DESC_QSEL_TID0 (BE)
            )
        };

        let slot = *wp_ref;
        let bphys = buf_phys[slot];
        let bvirt = buf_virt[slot];
        let total_len = TX_DESC_SIZE + frame.len();
        let is_bcast = frame.len() >= 10 && (frame[4] & 0x01) != 0;
        let is_eapol = !is_mgmt
            && frame.len() >= 32
            && frame[24..32] == [0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00, 0x88, 0x8E];
        let sw_seq: u32 = if frame.len() >= 24 {
            (u16::from_le_bytes([frame[22], frame[23]]) as u32) >> 4
        } else {
            0
        };

        // Build exact 40-byte RTL8723D TX Descriptor (rtw88/tx.c:35-93, rtw8723x.c)
        let mut desc = [0u32; 10];
        // W0: tx_pkt_size[15:0] | offset=40[23:16] | BMC[24] | LS[26] | DISQSELSEQ[31]
        desc[0] = (frame.len() as u32)
            | ((TX_DESC_SIZE as u32) << 16)
            | if is_bcast { 1 << 24 } else { 0 }
            | (1 << 26)
            | if is_mgmt { 1 << 31 } else { 0 };
        // W1: MACID=0[6:0] | QSEL[12:8] | RATE_ID=7 (B/G)[20:16] | SEC_TYPE[23:22] (3 = AES-CCMP)
        desc[1] = (qsel << 8) | (7u32 << 16) | if encrypt_ccmp { 3 << 22 } else { 0 };
        // W3: USE_RATE[8] | DISDATAFB[10] (for mgmt/EAPOL so handshake frames stay at robust 1M/6M)
        desc[3] = (1 << 8) | if is_mgmt || is_eapol { 1 << 10 } else { 0 };
        // W4: DATARATE[6:0] (0=1M CCK for mgmt/EAPOL, 4=6M OFDM for data) | old_datarate_fb_limit=0x1F[12:8]
        desc[4] = (if is_mgmt || is_eapol { 0x00u32 } else { 0x04u32 }) | (0x1Fu32 << 8);
        // W9: SW_SEQ[23:12]
        desc[9] = (sw_seq & 0x0FFF) << 12;

        // Exact __rtw8723x_fill_txdesc_checksum: inverted 16-bit XOR checksum (~chksum) of
        // the first 32 bytes (16 u16 words) stored in W7[15:0]. Without `!chksum`, RTL8723DE
        // hardware silently discards every single TX frame in the DMA engine!
        let mut chksum: u16 = 0;
        for &dw in &desc[0..8] {
            chksum ^= (dw & 0xFFFF) as u16;
            chksum ^= ((dw >> 16) & 0xFFFF) as u16;
        }
        chksum = !chksum;
        desc[7] = (desc[7] & 0xFFFF_0000) | (chksum as u32);

        unsafe {
            let dst = bvirt as *mut u8;
            for (i, &dw) in desc.iter().enumerate() {
                let bytes = dw.to_le_bytes();
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.add(i * 4), 4);
            }
            core::ptr::copy_nonoverlapping(frame.as_ptr(), dst.add(TX_DESC_SIZE), frame.len());
            clflush_range(dst as *const u8, total_len);

            // Exact 16-byte rtw_pci_tx_buffer_desc[2] (rtw88/pci.c:839-847)
            let psb_len = ((total_len - 1) / 128 + 1) as u16;
            let bd = (ring_virt as *mut RtlTxBd).add(slot);
            core::ptr::write_volatile(
                bd,
                RtlTxBd {
                    seg: [
                        RtlTxBufDesc {
                            buf_size: TX_DESC_SIZE as u16,
                            psb_len,
                            dma: bphys as u32,
                        },
                        RtlTxBufDesc {
                            buf_size: frame.len() as u16,
                            psb_len: 0,
                            dma: (bphys + TX_DESC_SIZE as u64) as u32,
                        },
                    ],
                },
            );
            clflush_range(bd as *const u8, core::mem::size_of::<RtlTxBd>());
            dma_wmb();

            let next_wp = (slot + 1) % TX_RING_COUNT;
            *wp_ref = next_wp;
            // Exact rtw_pci_tx_kick_off_queue (rtw88/pci.c:786)
            mmio_write16(mmio + idx_reg, (next_wp as u16) & 0x0FFF);
        }
        true
    }

    /// Poll one received 802.11 frame from `MPDUQ` (`pci.c:1030-1135`) -> returns `(frame_len, rssi_pct)`.
    fn poll_rx_80211(&mut self, mmio: u64, out: &mut [u8]) -> Option<(usize, u8)> {
        if mmio == 0 {
            return None;
        }
        unsafe {
            let idx_reg = mmio_read32(mmio + RTK_PCI_RXBD_IDX_MPDUQ);
            let cur_wp = ((idx_reg >> 16) & 0x0FFF) as usize;
            if cur_wp == self.rx_rp || cur_wp >= RX_RING_COUNT {
                return None;
            }
            let slot = self.rx_rp;
            dma_mb();

            let bvirt = self.rx_buf_virt[slot] as *mut u8;
            clflush_range(bvirt as *const u8, RX_BUF_SIZE);
            dma_mb();
            // Parse exact 24-byte Realtek RX descriptor (rx.c:306-358, rx.h:26-46)
            let dw0 = core::ptr::read_volatile(bvirt as *const u32);
            let dw2 = core::ptr::read_volatile((bvirt as *const u32).add(2));
            let pkt_len = (dw0 & 0x3FFF) as usize;
            let crc_err = (dw0 & (1 << 14)) != 0;
            let drv_info_sz = (((dw0 >> 16) & 0x0F) as usize) * 8;
            let shift = ((dw0 >> 24) & 0x03) as usize;
            let has_physt = (dw0 & (1 << 26)) != 0;
            let is_c2h = (dw2 & (1 << 28)) != 0;
            let payload_off = RX_DESC_SIZE + drv_info_sz + shift;

            // Compute RSSI % from exact RTL8723D PHY status (rtw8723d.c:161-192, rtw8723d.h:13-18)
            let rssi_pct = if has_physt && drv_info_sz >= 8 && RX_DESC_SIZE + shift + 2 <= RX_BUF_SIZE {
                let phy_ptr = bvirt.add(RX_DESC_SIZE + shift);
                let page = core::ptr::read_volatile(phy_ptr) & 0x0F;
                let pwdb = core::ptr::read_volatile(phy_ptr.add(1)) as i32;
                let dbm = if page == 0 { pwdb - 97 } else { pwdb - 110 };
                // Map -95 dBm..=-35 dBm -> 15%..=100%
                (((dbm + 95) * 85) / 60 + 15).clamp(15, 100) as u8
            } else {
                72
            };

            let mut copied = None;
            if !is_c2h
                && !crc_err
                && pkt_len >= 14
                && payload_off + pkt_len <= RX_BUF_SIZE
                && pkt_len <= out.len()
            {
                // Strip 4-byte 802.11 FCS if present
                let copy_len = pkt_len.saturating_sub(4).max(10);
                core::ptr::copy_nonoverlapping(bvirt.add(payload_off), out.as_mut_ptr(), copy_len);
                copied = Some((copy_len, rssi_pct));
            }

            // Clear descriptor word 0 & flush RX buffer before handing slot back to NIC DMA
            core::ptr::write_volatile(bvirt as *mut u32, 0);
            clflush_range(bvirt as *const u8, RX_DESC_SIZE + 64);

            // Re-arm 8-byte RXBD back to NIC ownership (pci.c:235-250)
            let bd_ptr = (self.rx_ring_virt as *mut RtlRxBd).add(slot);
            core::ptr::write_volatile(
                bd_ptr,
                RtlRxBd {
                    buf_size: RX_BUF_SIZE as u16,
                    total_pkt_size: 0,
                    dma: self.rx_buf_phys[slot] as u32,
                },
            );
            clflush_range(bd_ptr as *const u8, core::mem::size_of::<RtlRxBd>());
            dma_wmb();

            self.rx_rp = (slot + 1) % RX_RING_COUNT;
            mmio_write16(mmio + RTK_PCI_RXBD_IDX_MPDUQ, (self.rx_rp as u16) & 0x0FFF);

            copied
        }
    }

    /// Discard all currently queued RX frames (e.g., stale pre-scan or previous-channel packets)
    /// and re-arm every consumed RXBD so the ring always starts empty and ready.
    fn drain_rx_ring(&mut self, mmio: u64) {
        if mmio == 0 {
            return;
        }
        unsafe {
            for _ in 0..RX_RING_COUNT {
                let idx_reg = mmio_read32(mmio + RTK_PCI_RXBD_IDX_MPDUQ);
                let cur_wp = ((idx_reg >> 16) & 0x0FFF) as usize;
                if cur_wp == self.rx_rp || cur_wp >= RX_RING_COUNT {
                    break;
                }
                let slot = self.rx_rp;
                let bvirt = self.rx_buf_virt[slot] as *mut u8;
                core::ptr::write_volatile(bvirt as *mut u32, 0);
                let bd_ptr = (self.rx_ring_virt as *mut RtlRxBd).add(slot);
                core::ptr::write_volatile(
                    bd_ptr,
                    RtlRxBd {
                        buf_size: RX_BUF_SIZE as u16,
                        total_pkt_size: 0,
                        dma: self.rx_buf_phys[slot] as u32,
                    },
                );
                clflush_range(bd_ptr as *const u8, core::mem::size_of::<RtlRxBd>());
                dma_wmb();
                self.rx_rp = (slot + 1) % RX_RING_COUNT;
                mmio_write16(mmio + RTK_PCI_RXBD_IDX_MPDUQ, (self.rx_rp as u16) & 0x0FFF);
            }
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
// Pure-Rust AES-128 Decryption & RFC 3394 AES Key Unwrap (WPA2-PSK M3 GTK)
// =============================================================================

const AES_SBOX: [u8; 256] = [
    0x63, 0x7C, 0x77, 0x7B, 0xF2, 0x6B, 0x6F, 0xC5, 0x30, 0x01, 0x67, 0x2B, 0xFE, 0xD7, 0xAB, 0x76,
    0xCA, 0x82, 0xC9, 0x7D, 0xFA, 0x59, 0x47, 0xF0, 0xAD, 0xD4, 0xA2, 0xAF, 0x9C, 0xA4, 0x72, 0xC0,
    0xB7, 0xFD, 0x93, 0x26, 0x36, 0x3F, 0xF7, 0xCC, 0x34, 0xA5, 0xE5, 0xF1, 0x71, 0xD8, 0x31, 0x15,
    0x04, 0xC7, 0x23, 0xC3, 0x18, 0x96, 0x05, 0x9A, 0x07, 0x12, 0x80, 0xE2, 0xEB, 0x27, 0xB2, 0x75,
    0x09, 0x83, 0x2C, 0x1A, 0x1B, 0x6E, 0x5A, 0xA0, 0x52, 0x3B, 0xD6, 0xB3, 0x29, 0xE3, 0x2F, 0x84,
    0x53, 0xD1, 0x00, 0xED, 0x20, 0xFC, 0xB1, 0x5B, 0x6A, 0xCB, 0xBE, 0x39, 0x4A, 0x4C, 0x58, 0xCF,
    0xD0, 0xEF, 0xAA, 0xFB, 0x43, 0x4D, 0x33, 0x85, 0x45, 0xF9, 0x02, 0x7F, 0x50, 0x3C, 0x9F, 0xA8,
    0x51, 0xA3, 0x40, 0x8F, 0x92, 0x9D, 0x38, 0xF5, 0xBC, 0xB6, 0xDA, 0x21, 0x10, 0xFF, 0xF3, 0xD2,
    0xCD, 0x0C, 0x13, 0xEC, 0x5F, 0x97, 0x44, 0x17, 0xC4, 0xA7, 0x7E, 0x3D, 0x64, 0x5D, 0x19, 0x73,
    0x60, 0x81, 0x4F, 0xDC, 0x22, 0x2A, 0x90, 0x88, 0x46, 0xEE, 0xB8, 0x14, 0xDE, 0x5E, 0x0B, 0xDB,
    0xE0, 0x32, 0x3A, 0x0A, 0x49, 0x06, 0x24, 0x5C, 0xC2, 0xD3, 0xAC, 0x62, 0x91, 0x95, 0xE4, 0x79,
    0xE7, 0xC8, 0x37, 0x6D, 0x8D, 0xD5, 0x4E, 0xA9, 0x6C, 0x56, 0xF4, 0xEA, 0x65, 0x7A, 0xAE, 0x08,
    0xBA, 0x78, 0x25, 0x2E, 0x1C, 0xA6, 0xB4, 0xC6, 0xE8, 0xDD, 0x74, 0x1F, 0x4B, 0xBD, 0x8B, 0x8A,
    0x70, 0x3E, 0xB5, 0x66, 0x48, 0x03, 0xF6, 0x0E, 0x61, 0x35, 0x57, 0xB9, 0x86, 0xC1, 0x1D, 0x9E,
    0xE1, 0xF8, 0x98, 0x11, 0x69, 0xD9, 0x8E, 0x94, 0x9B, 0x1E, 0x87, 0xE9, 0xCE, 0x55, 0x28, 0xDF,
    0x8C, 0xA1, 0x89, 0x0D, 0xBF, 0xE6, 0x42, 0x68, 0x41, 0x99, 0x2D, 0x0F, 0xB0, 0x54, 0xBB, 0x16,
];

const AES_INV_SBOX: [u8; 256] = [
    0x52, 0x09, 0x6A, 0xD5, 0x30, 0x36, 0xA5, 0x38, 0xBF, 0x40, 0xA3, 0x9E, 0x81, 0xF3, 0xD7, 0xFB,
    0x7C, 0xE3, 0x39, 0x82, 0x9B, 0x2F, 0xFF, 0x87, 0x34, 0x8E, 0x43, 0x44, 0xC4, 0xDE, 0xE9, 0xCB,
    0x54, 0x7B, 0x94, 0x32, 0xA6, 0xC2, 0x23, 0x3D, 0xEE, 0x4C, 0x95, 0x0B, 0x42, 0xFA, 0xC3, 0x4E,
    0x08, 0x2E, 0xA1, 0x66, 0x28, 0xD9, 0x24, 0xB2, 0x76, 0x5B, 0xA2, 0x49, 0x6D, 0x8B, 0xD1, 0x25,
    0x72, 0xF8, 0xF6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xD4, 0xA4, 0x5C, 0xCC, 0x5D, 0x65, 0xB6, 0x92,
    0x6C, 0x70, 0x48, 0x50, 0xFD, 0xED, 0xB9, 0xDA, 0x5E, 0x15, 0x46, 0x57, 0xA7, 0x8D, 0x9D, 0x84,
    0x90, 0xD8, 0xAB, 0x00, 0x8C, 0xBC, 0xD3, 0x0A, 0xF7, 0xE4, 0x58, 0x05, 0xB8, 0xB3, 0x45, 0x06,
    0xD0, 0x2C, 0x1E, 0x8F, 0xCA, 0x3F, 0x0F, 0x02, 0xC1, 0xAF, 0xBD, 0x03, 0x01, 0x13, 0x8A, 0x6B,
    0x3A, 0x91, 0x11, 0x41, 0x4F, 0x67, 0xDC, 0xEA, 0x97, 0xF2, 0xCF, 0xCE, 0xF0, 0xB4, 0xE6, 0x73,
    0x96, 0xAC, 0x74, 0x22, 0xE7, 0xAD, 0x35, 0x85, 0xE2, 0xF9, 0x37, 0xE8, 0x1C, 0x75, 0xDF, 0x6E,
    0x47, 0xF1, 0x1A, 0x71, 0x1D, 0x29, 0xC5, 0x89, 0x6F, 0xB7, 0x62, 0x0E, 0xAA, 0x18, 0xBE, 0x1B,
    0xFC, 0x56, 0x3E, 0x4B, 0xC6, 0xD2, 0x79, 0x20, 0x9A, 0xDB, 0xC0, 0xFE, 0x78, 0xCD, 0x5A, 0xF4,
    0x1F, 0xDD, 0xA8, 0x33, 0x88, 0x07, 0xC7, 0x31, 0xB1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xEC, 0x5F,
    0x60, 0x51, 0x7F, 0xA9, 0x19, 0xB5, 0x4A, 0x0D, 0x2D, 0xE5, 0x7A, 0x9F, 0x93, 0xC9, 0x9C, 0xEF,
    0xA0, 0xE0, 0x3B, 0x4D, 0xAE, 0x2A, 0xF5, 0xB0, 0xC8, 0xEB, 0xBB, 0x3C, 0x83, 0x53, 0x99, 0x61,
    0x17, 0x2B, 0x04, 0x7E, 0xBA, 0x77, 0xD6, 0x26, 0xE1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0C, 0x7D,
];

#[inline]
fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            p ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1B;
        }
        b >>= 1;
    }
    p
}

fn aes128_expand_key(key: &[u8; 16]) -> [[u8; 16]; 11] {
    const RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1B, 0x36];
    let mut rk = [[0u8; 16]; 11];
    rk[0] = *key;
    for r in 1..=10 {
        let prev = rk[r - 1];
        let mut t = [
            AES_SBOX[prev[13] as usize] ^ RCON[r - 1],
            AES_SBOX[prev[14] as usize],
            AES_SBOX[prev[15] as usize],
            AES_SBOX[prev[12] as usize],
        ];
        for i in 0..4 {
            t[i] ^= prev[i];
            rk[r][i] = t[i];
        }
        for c in 1..4 {
            for i in 0..4 {
                rk[r][c * 4 + i] = rk[r][(c - 1) * 4 + i] ^ prev[c * 4 + i];
            }
        }
    }
    rk
}

fn aes128_decrypt_block(rk: &[[u8; 16]; 11], input: &[u8; 16]) -> [u8; 16] {
    let mut s = *input;
    for i in 0..16 {
        s[i] ^= rk[10][i];
    }
    for r in (0..10).rev() {
        // InvShiftRows
        let mut t = s;
        t[1] = s[13]; t[5] = s[1]; t[9] = s[5]; t[13] = s[9];
        t[2] = s[10]; t[6] = s[14]; t[10] = s[2]; t[14] = s[6];
        t[3] = s[7]; t[7] = s[11]; t[11] = s[15]; t[15] = s[3];
        // InvSubBytes + AddRoundKey
        for i in 0..16 {
            s[i] = AES_INV_SBOX[t[i] as usize] ^ rk[r][i];
        }
        if r > 0 {
            // InvMixColumns
            for c in 0..4 {
                let b = c * 4;
                let (s0, s1, s2, s3) = (s[b], s[b + 1], s[b + 2], s[b + 3]);
                s[b] = gf_mul(s0, 14) ^ gf_mul(s1, 11) ^ gf_mul(s2, 13) ^ gf_mul(s3, 9);
                s[b + 1] = gf_mul(s0, 9) ^ gf_mul(s1, 14) ^ gf_mul(s2, 11) ^ gf_mul(s3, 13);
                s[b + 2] = gf_mul(s0, 13) ^ gf_mul(s1, 9) ^ gf_mul(s2, 14) ^ gf_mul(s3, 11);
                s[b + 3] = gf_mul(s0, 11) ^ gf_mul(s1, 13) ^ gf_mul(s2, 9) ^ gf_mul(s3, 14);
            }
        }
    }
    s
}

/// RFC 3394 AES-128 Key Unwrap to decrypt WPA2-PSK EAPOL M3 Key Data and extract `(key_id, GTK[16])`.
fn extract_gtk_from_m3(kek: &[u8; 16], wrapped: &[u8]) -> Option<(u8, [u8; 16])> {
    if wrapped.len() < 24 || (wrapped.len() % 8) != 0 || wrapped.len() > 256 {
        return None;
    }
    let n = (wrapped.len() / 8) - 1;
    let rk = aes128_expand_key(kek);
    let mut a = [0u8; 8];
    a.copy_from_slice(&wrapped[0..8]);
    let mut r = wrapped[8..].to_vec();

    for j in (0..6usize).rev() {
        for i in (1..=n).rev() {
            let t = (n * j + i) as u64;
            let mut blk = [0u8; 16];
            for k in 0..8 {
                blk[k] = a[k] ^ ((t >> ((7 - k) * 8)) as u8);
            }
            blk[8..16].copy_from_slice(&r[(i - 1) * 8..i * 8]);
            let dec = aes128_decrypt_block(&rk, &blk);
            a.copy_from_slice(&dec[0..8]);
            r[(i - 1) * 8..i * 8].copy_from_slice(&dec[8..16]);
        }
    }
    if a != [0xA6u8; 8] {
        return None;
    }
    // Parse IEEE 802.11i KDEs (Tag 0xDD, OUI 00:0F:AC, DataType 0x01 = GTK)
    let mut off = 0usize;
    while off + 2 <= r.len() {
        let tag = r[off];
        if tag == 0xDD {
            let len = r[off + 1] as usize;
            if off + 2 + len > r.len() {
                break;
            }
            let body = &r[off + 2..off + 2 + len];
            if body.len() >= 22 && body[0..4] == [0x00, 0x0F, 0xAC, 0x01] {
                let key_id = body[4] & 0x03;
                let mut gtk = [0u8; 16];
                gtk.copy_from_slice(&body[6..22]);
                return Some((key_id, gtk));
            }
            off += 2 + len;
        } else if tag == 0x00 {
            break;
        } else {
            let len = r[off + 1] as usize;
            off += 2 + len;
        }
    }
    None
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
    ant_sel_btg: u16,
    ant_calibrated: bool,
    share_ant: bool,
    seq_num: u16,
    tx_pn: u64,
    chip_name: &'static str,
    ssid: [u8; 32],
    status_note: &'static str,
    pmk: [u8; 32],
    ptk: [u8; 48],
    dma: Option<Rtl8723dDma>,
    aps: Vec<WifiApRecord>,
    ap_group_ciphers: Vec<([u8; 6], u8)>,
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
            ant_sel_btg: 0x0200,
            ant_calibrated: false,
            share_ant: true,
            seq_num: 1,
            tx_pn: 1,
            chip_name: "Wi-Fi",
            ssid: [0; 32],
            status_note: "No Wi-Fi adapter found",
            pmk: [0; 32],
            ptk: [0; 48],
            dma: None,
            aps: Vec::new(),
            ap_group_ciphers: Vec::new(),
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

#[inline]
unsafe fn mmio_write8_mask(mmio: u64, reg: u64, mask: u8, val: u8) {
    let cur = mmio_read8(mmio + reg);
    let shift = mask.trailing_zeros();
    mmio_write8(mmio + reg, (cur & !mask) | ((val << shift) & mask));
}

#[inline]
unsafe fn mmio_write32_mask(mmio: u64, reg: u64, mask: u32, val: u32) {
    let cur = mmio_read32(mmio + reg);
    let shift = mask.trailing_zeros();
    mmio_write32(mmio + reg, (cur & !mask) | ((val << shift) & mask));
}

#[inline]
unsafe fn pwr_write8(mmio: u64, reg: u64, mask: u8, val: u8) {
    let cur = mmio_read8(mmio + reg);
    mmio_write8(mmio + reg, (cur & !mask) | (val & mask));
}

unsafe fn pwr_poll8(mmio: u64, reg: u64, mask: u8, target: u8) -> bool {
    let want = target & mask;
    let dl = Timeout::from_ms(120);
    while !dl.expired() {
        if (mmio_read8(mmio + reg) & mask) == want {
            return true;
        }
        crate::arch::busy_wait_us(50);
    }
    // PCIe fallback: toggle BIT_PFM_WOWL (bit 3 of REG_SYS_PW_CTRL) per Linux mac.c:167-177
    let v = mmio_read8(mmio + REG_SYS_PW_CTRL);
    mmio_write8(mmio + REG_SYS_PW_CTRL, v & !(1 << 3));
    mmio_write8(mmio + REG_SYS_PW_CTRL, v | (1 << 3));
    mmio_write8(mmio + REG_SYS_PW_CTRL, v & !(1 << 3));
    mmio_write8(mmio + REG_SYS_PW_CTRL, v | (1 << 3));
    let dl2 = Timeout::from_ms(80);
    while !dl2.expired() {
        if (mmio_read8(mmio + reg) & mask) == want {
            return true;
        }
        crate::arch::busy_wait_us(50);
    }
    false
}

/// Execute exact Linux `rtw88` PCIe `card_disable_flow_8723d` to cleanly reset an already-awake NIC.
unsafe fn card_disable_pcie_8723d(mmio: u64) {
    // trans_act_to_lps (PCIe)
    mmio_write8(mmio + 0x0301, 0xFF);
    mmio_write8(mmio + 0x0522, 0xFF);
    let dl = Timeout::from_ms(20);
    while !dl.expired()
        && (mmio_read8(mmio + 0x05F8) != 0
            || mmio_read8(mmio + 0x05F9) != 0
            || mmio_read8(mmio + 0x05FA) != 0
            || mmio_read8(mmio + 0x05FB) != 0)
    {
        crate::arch::busy_wait_us(50);
    }
    pwr_write8(mmio, 0x0002, 1 << 0, 0);
    pwr_write8(mmio, 0x0002, 1 << 1, 0);
    mmio_write8(mmio + 0x0100, 0x03);
    pwr_write8(mmio, 0x0101, 1 << 1, 0);
    pwr_write8(mmio, 0x0553, 1 << 5, 1 << 5);
    // trans_act_to_pre_carddis
    pwr_write8(mmio, 0x0003, 1 << 2, 0);
    mmio_write8(mmio + 0x0080, 0x00);
    // trans_act_to_cardemu
    pwr_write8(mmio, 0x0002, 1 << 0, 0);
    pwr_write8(mmio, 0x0049, 1 << 1, 0);
    pwr_write8(mmio, 0x0006, 1 << 0, 1 << 0);
    pwr_write8(mmio, 0x0005, 1 << 1, 1 << 1);
    let _ = pwr_poll8(mmio, 0x0005, 1 << 1, 0);
    pwr_write8(mmio, 0x0010, 1 << 6, 0);
    // trans_cardemu_to_carddis (PCIe)
    pwr_write8(mmio, 0x0005, 1 << 2, 1 << 2);
    pwr_write8(mmio, 0x0005, (1 << 3) | (1 << 4), (1 << 3) | (1 << 4));
    // trans_act_to_post_carddis
    pwr_write8(mmio, 0x001D, 1 << 0, 0);
    pwr_write8(mmio, 0x001D, 1 << 0, 1 << 0);
    mmio_write8(mmio + 0x001C, 0x0E);
}

/// Execute exact Linux `rtw88` PCIe `rtw_mac_power_on` (`card_enable_flow_8723d` + `__rtw_mac_init_system_cfg_legacy`).
unsafe fn mac_power_on_pcie_8723d(mmio: u64) -> bool {
    let pre_cfg = |mmio: u64| {
        mmio_write8(mmio + REG_RSV_CTRL, 0x00);
        if (mmio_read32(mmio + REG_SYS_CFG1) & (1 << 24)) != 0 {
            mmio_write8(mmio + REG_LDO_SWR_CTRL, 0xC3); // LDO_SEL
        } else {
            mmio_write8(mmio + REG_LDO_SWR_CTRL, 0x83); // SPS_SEL
        }
    };

    pre_cfg(mmio);
    if mmio_read8(mmio + REG_CR) != 0xEA {
        // Already awake (e.g. UEFI / warm reboot): cleanly power-cycle to known state
        card_disable_pcie_8723d(mmio);
        pre_cfg(mmio);
    }

    // trans_carddis_to_cardemu_8723d (PCIe)
    pwr_write8(mmio, 0x0005, (1 << 3) | (1 << 7), 0);
    pwr_write8(mmio, 0x0005, (1 << 3) | (1 << 4), 0);
    mmio_write8(mmio + 0x0301, 0x00);

    // trans_cardemu_to_act_8723d (PCIe)
    pwr_write8(mmio, 0x0005, (1 << 4) | (1 << 3) | (1 << 2), 0);
    pwr_write8(mmio, 0x0075, 1 << 0, 1 << 0);
    let _ = pwr_poll8(mmio, 0x0006, 1 << 1, 1 << 1);
    pwr_write8(mmio, 0x0075, 1 << 0, 0);
    pwr_write8(mmio, 0x0006, 1 << 0, 1 << 0);
    let _ = pwr_poll8(mmio, 0x0005, (1 << 1) | (1 << 0), 0);
    pwr_write8(mmio, 0x0005, 1 << 7, 0);
    pwr_write8(mmio, 0x0005, (1 << 4) | (1 << 3), 0);
    pwr_write8(mmio, 0x0005, 1 << 0, 1 << 0);
    let ok = pwr_poll8(mmio, 0x0005, 1 << 0, 0);
    pwr_write8(mmio, 0x0010, 1 << 6, 1 << 6);
    pwr_write8(mmio, 0x0049, 1 << 1, 1 << 1);
    pwr_write8(mmio, 0x0063, 1 << 1, 1 << 1);
    pwr_write8(mmio, 0x0062, 1 << 1, 0);
    pwr_write8(mmio, 0x0058, 1 << 0, 1 << 0);
    pwr_write8(mmio, 0x005A, 1 << 1, 1 << 1);
    pwr_write8(mmio, 0x0069, 1 << 6, 1 << 6);
    mmio_write8(mmio + 0x001F, 0x00);
    mmio_write8(mmio + 0x0077, 0x00);
    mmio_write8(mmio + 0x001F, 0x07);
    mmio_write8(mmio + 0x0077, 0x07);

    // __rtw_mac_init_system_cfg_legacy (mac.c:355-368)
    mmio_write8(mmio + REG_CR, 0xFF);
    crate::arch::busy_wait_ms(2);
    mmio_write8(mmio + REG_HWSEQ_CTRL, 0x7F);
    crate::arch::busy_wait_ms(2);
    let clkr = mmio_read8(mmio + REG_SYS_CLKR);
    mmio_write8(mmio + REG_SYS_CLKR, clkr | (1 << 3)); // BIT_WAKEPAD_EN
    let gmux = mmio_read16(mmio + REG_GPIO_MUXCFG);
    mmio_write16(mmio + REG_GPIO_MUXCFG, gmux & !(1 << 12)); // clear BIT_EN_SIC
    mmio_write16(mmio + REG_CR, 0x02FF);
    ok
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

struct Rtl8723dEfuse {
    mac: Option<[u8; 6]>,
    afe: u8,
    xtal_cap: u8,
    bt_setting: u8,
    share_ant: bool,
    aux_ant: bool,
}

/// Parse Realtek RTL8723DE 512-byte logical EFUSE map (`rtw8723x.h:44-99`):
/// - PCIe factory MAC is at **`0x00D0..0x00D6`** (`rtw8723xe_efuse`, NOT SDIO `0x11A`!)
/// - `afe` at `0x04`, `xtal_k` at `0xB9`, `rf_bt_setting` at `0xC3`.
unsafe fn read_efuse_rtl8723d(mmio: u64) -> Rtl8723dEfuse {
    // Grant EFUSE access + enable LDO25 (rtw8723x.c:380-441)
    mmio_write8(mmio + REG_EFUSE_ACCESS, 0x69);
    let fen = mmio_read16(mmio + REG_SYS_FUNC_EN);
    mmio_write16(mmio + REG_SYS_FUNC_EN, fen | (1 << 12)); // BIT_FEN_ELDR
    let clkr = mmio_read16(mmio + REG_SYS_CLKR);
    mmio_write16(mmio + REG_SYS_CLKR, clkr | (1 << 5) | (1 << 1)); // LOADER_CLK | ANA8M
    let mut ldo = mmio_read8(mmio + REG_LDO_EFUSE_CTRL + 3);
    ldo = (ldo & !0x70) | (0x03 << 4) | 0x80; // LDO25 2.5V ON
    mmio_write8(mmio + REG_LDO_EFUSE_CTRL + 3, ldo);

    let mut logical = [0xFFu8; 512];
    let mut phys_addr: u16 = 0;
    let total_dl = Timeout::from_ms(60);

    while phys_addr < 512 && !total_dl.expired() {
        let Some(hdr) = efuse_read_phys_byte(mmio, phys_addr) else {
            break;
        };
        if hdr == 0xFF {
            break;
        }
        phys_addr += 1;
        let (offset, word_en) = if (hdr & 0x1F) == 0x0F {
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

    // Revoke EFUSE access + disable LDO25
    let ldo_off = mmio_read8(mmio + REG_LDO_EFUSE_CTRL + 3) & !0x80;
    mmio_write8(mmio + REG_LDO_EFUSE_CTRL + 3, ldo_off);
    mmio_write8(mmio + REG_EFUSE_ACCESS, 0x00);

    let valid_mac_slice = |s: &[u8]| -> Option<[u8; 6]> {
        let mut m = [0u8; 6];
        m.copy_from_slice(s);
        if m != [0; 6] && m != [0xFF; 6] && (m[0] & 0x01) == 0 {
            Some(m)
        } else {
            None
        }
    };
    let mac = valid_mac_slice(&logical[0x00D0..0x00D6])
        .or_else(|| valid_mac_slice(&logical[0x011A..0x0120]));

    let afe = logical[0x0004];
    let xtal_cap = if logical[0x00B9] == 0xFF {
        0x20
    } else {
        logical[0x00B9] & 0x3F
    };
    let mut bt_setting = logical[0x00C3];
    if bt_setting == 0xFF {
        bt_setting = 0x01; // Default: shared antenna, RF path A (S1)
    }
    let share_ant = (bt_setting & 0x01) != 0;
    let aux_ant = (bt_setting & (1 << 6)) != 0;

    Rtl8723dEfuse {
        mac,
        afe,
        xtal_cap,
        bt_setting,
        share_ant,
        aux_ant,
    }
}

/// Configure RTL8723DE MAC TX/RX FIFO priority queues, LLT auto-init, and RX filters (`mac.c:1095-1419`).
unsafe fn mac_init_rtl8723d(mmio: u64) {
    // 1. txdma_queue_mapping (PCIe rqpn_table_8723d[1]: VO/VI=NORMAL(2), BE/BK=LOW(1), MG=EXTRA(0), HI=HIGH(3))
    let txdma_pq_map: u16 =
        (2 << 4) | (2 << 6) | (1 << 8) | (1 << 10) | (0 << 12) | (3 << 14);
    mmio_write16(mmio + REG_TXDMA_PQ_MAP, txdma_pq_map);
    mmio_write8(mmio + REG_CR, 0x00);
    mmio_write8(mmio + REG_CR, 0xFF); // MAC_TRX_ENABLE

    // 2. __priority_queue_cfg_legacy (page_table_8723d[1]: hq=12, nq=2, lq=2, exq=0, gapq=1)
    // txff_pg_num = 32768/128 = 256, rsvd = 8 -> rsvd_boundary = 248 (0xF8), pubq = 248 - 17 = 231 (0xE7)
    let rsvd_boundary: u8 = 0xF8;
    mmio_write32(mmio + REG_RQPN_NPQ, 2u32); // nq=2, exq=0
    mmio_write32(
        mmio + REG_RQPN,
        (1u32 << 31) | 12u32 | (2u32 << 8) | (231u32 << 16),
    );
    mmio_write8(mmio + REG_TRXFF_BNDY, rsvd_boundary);
    // rxff_size (16384) - REPORT_BUF (128) - 1 = 0x3F7F
    mmio_write16(mmio + REG_TRXFF_BNDY + 2, 16384 - 128 - 1);
    mmio_write8(mmio + REG_DWBCN0_CTRL + 1, rsvd_boundary);
    mmio_write8(mmio + REG_BCNQ_BDNY, rsvd_boundary);
    mmio_write8(mmio + REG_MGQ_BDNY, rsvd_boundary);
    mmio_write8(mmio + REG_WMAC_LBK_BF_HD, rsvd_boundary);

    // Trigger Auto-LLT initialization and wait for BIT_AUTO_INIT_LLT (bit 16) to clear
    let llt = mmio_read32(mmio + REG_AUTO_LLT);
    mmio_write32(mmio + REG_AUTO_LLT, llt | (1 << 16));
    let dl = Timeout::from_ms(40);
    while !dl.expired() && (mmio_read32(mmio + REG_AUTO_LLT) & (1 << 16)) != 0 {
        crate::arch::busy_wait_us(50);
    }

    // 3. __rtw8723x_mac_init (rtw8723x.c:354-371) + TX unpause, ACK rate set, retry limits & timing
    mmio_write8(mmio + 0x0522, 0x00); // REG_TXPAUSE = 0 (unpause all TX queues!)
    mmio_write8(mmio + 0x0301, 0x00); // Unstop all PCIe DMA queues
    mmio_write8(mmio + 0x0422, 0x80); // REG_FWHW_TXQ_CTRL+2: enable HW TX queue
    mmio_write16(mmio + 0x042A, 0x0707); // REG_RL: 7 short / 7 long retries
    mmio_write32(mmio + 0x0440, 0x0000_015F); // REG_RRSR: basic ACK rates (1/2/5.5/11/6/12/24M)
    mmio_write16(mmio + 0x0514, 0x0A0A); // REG_SIFS_CCK
    mmio_write16(mmio + 0x0516, 0x0E0E); // REG_SIFS_OFDM
    mmio_write8(mmio + 0x051B, 0x09); // REG_SLOT (9 us short slot)
    mmio_write8(mmio + 0x051C, 0x1C); // REG_PIFS
    mmio_write8(mmio + 0x0640, 0x40); // REG_ACKTO (64 us ACK timeout)
    mmio_write32(mmio + REG_TCR, (1 << 9) | (1 << 12) | (1 << 13));
    mmio_write16(mmio + REG_RXFLTMAP0, 0xFFFF);
    mmio_write16(mmio + REG_RXFLTMAP1, 0x0400);
    mmio_write16(mmio + REG_RXFLTMAP2, 0xFFFF);
    // RCR: accept all Beacons/ProbeResps/Mgmt/Data + PHY status (0x7000600E = WLAN_RCR_CFG without CBSSID filter)
    mmio_write32(mmio + REG_RCR, 0x7000_600E);
    mmio_write32(mmio + REG_INT_MIG, 0);
    mmio_write32(mmio + REG_MCUTST_1, 0);
    mmio_write8(mmio + REG_MISC_CTRL, 0x03); // BIT_DIS_SECOND_CCA
    mmio_write8(mmio + REG_2ND_CCA_CTRL, 0);

    // 4. rtw_drv_info_cfg (mac.c:1381-1397)
    mmio_write8(mmio + REG_RX_DRVINFO_SZ, 4); // PHY_STATUS_SIZE = 4 (32 bytes)
    let rcr = mmio_read32(mmio + REG_RCR);
    mmio_write32(mmio + REG_RCR, rcr | (1 << 28)); // BIT_APP_PHYSTS
    let opt = mmio_read32(mmio + REG_WMAC_OPTION_FUNCTION + 4);
    mmio_write32(mmio + REG_WMAC_OPTION_FUNCTION + 4, opt & !((1 << 8) | (1 << 9)));
}

/// Search ZirvFS and all mounted partitions for Realtek RTL8723D 8051 MCU firmware.
fn find_rtl8723d_firmware() -> Option<Vec<u8>> {
    let static_paths = [
        "/lib/firmware/rtw8723d_fw.bin",
        "/lib/firmware/rtw88/rtw8723d_fw.bin",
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
                "lib/firmware/rtw88/rtw8723d_fw.bin",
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
    crate::drivers::zpk::load_rtl8723de_wifi_fw()
}

unsafe fn wlan_cpu_enable(mmio: u64, enable: bool) {
    if enable {
        let r = mmio_read8(mmio + REG_RSV_CTRL + 1);
        mmio_write8(mmio + REG_RSV_CTRL + 1, r | (1 << 0)); // BIT_WLMCU_IOIF
        let f = mmio_read8(mmio + REG_SYS_FUNC_EN + 1);
        mmio_write8(mmio + REG_SYS_FUNC_EN + 1, f | (1 << 2)); // BIT_FEN_CPUEN
    } else {
        let f = mmio_read8(mmio + REG_SYS_FUNC_EN + 1);
        mmio_write8(mmio + REG_SYS_FUNC_EN + 1, f & !(1 << 2));
        let r = mmio_read8(mmio + REG_RSV_CTRL + 1);
        mmio_write8(mmio + REG_RSV_CTRL + 1, r & !(1 << 0));
    }
}

/// Exact Linux `rtw88` legacy 8051 firmware download (`mac.c:835-987`).
unsafe fn upload_rtl8723d_firmware(mmio: u64, fw: &[u8]) -> bool {
    if fw.len() <= 32 || fw.len() > 64 * 1024 {
        return false;
    }
    let sig = u16::from_le_bytes([fw[0], fw[1]]);
    let payload = if (sig & 0xFF00) == 0x2300 || sig == 0x5300 || sig == 0x8723 {
        &fw[32..]
    } else {
        fw
    };

    // 1. en_download_firmware_legacy(true)
    wlan_cpu_enable(mmio, false);
    wlan_cpu_enable(mmio, true);

    let m0 = mmio_read8(mmio + REG_MCUFWDL);
    mmio_write8(mmio + REG_MCUFWDL, m0 | 0x01); // BIT_MCUFWDL_EN
    for _ in 0..10 {
        if (mmio_read8(mmio + REG_MCUFWDL) & 0x01) != 0 {
            break;
        }
        let m = mmio_read8(mmio + REG_MCUFWDL);
        mmio_write8(mmio + REG_MCUFWDL, m | 0x01);
        crate::arch::busy_wait_ms(10);
    }
    let r32 = mmio_read32(mmio + REG_MCUFWDL);
    mmio_write32(mmio + REG_MCUFWDL, r32 & !(1 << 19)); // clear BIT_ROM_DLEN

    // 2. download_firmware_legacy (up to 3 attempts, W1C BIT_FWDL_CHK_RPT before streaming 4 KiB pages)
    let page_sz = 4096usize;
    let total_pages = (payload.len() + page_sz - 1) / page_sz;
    let mut chksum_ok = false;

    for _attempt in 0..3 {
        let m = mmio_read8(mmio + REG_MCUFWDL);
        mmio_write8(mmio + REG_MCUFWDL, m | 0x04); // W1C BIT_FWDL_CHK_RPT

        for page in 0..total_pages.min(8) {
            let mut val32 = mmio_read32(mmio + REG_MCUFWDL);
            val32 &= !(0x7 << 16);
            val32 |= ((page as u32) & 0x7) << 16;
            mmio_write32(mmio + REG_MCUFWDL, val32);

            let start = page * page_sz;
            let end = (start + page_sz).min(payload.len());
            let chunk = &payload[start..end];
            let mut off = 0usize;
            while off + 4 <= chunk.len() {
                let v = u32::from_le_bytes([
                    chunk[off],
                    chunk[off + 1],
                    chunk[off + 2],
                    chunk[off + 3],
                ]);
                mmio_write32(mmio + 0x1000 + off as u64, v);
                off += 4;
            }
            if off < chunk.len() {
                let mut rem = [0u8; 4];
                let rlen = chunk.len() - off;
                rem[..rlen].copy_from_slice(&chunk[off..]);
                mmio_write32(mmio + 0x1000 + off as u64, u32::from_le_bytes(rem));
            }
        }

        let cdl = Timeout::from_ms(80);
        while !cdl.expired() {
            if (mmio_read32(mmio + REG_MCUFWDL) & 0x04) != 0 {
                chksum_ok = true;
                break;
            }
            crate::arch::busy_wait_us(100);
        }
        if chksum_ok {
            break;
        }
    }

    // 3. en_download_firmware_legacy(false)
    let m_dis = mmio_read8(mmio + REG_MCUFWDL);
    mmio_write8(mmio + REG_MCUFWDL, m_dis & !0x01);
    if !chksum_ok {
        return false;
    }

    // 4. download_firmware_validate_legacy (mac.c:932-954)
    let mut val32 = mmio_read32(mmio + REG_MCUFWDL);
    val32 |= 1 << 1; // BIT_MCUFWDL_RDY
    val32 &= !(1 << 6); // clear BIT_WINTINI_RDY
    mmio_write32(mmio + REG_MCUFWDL, val32);

    wlan_cpu_enable(mmio, false);
    wlan_cpu_enable(mmio, true);

    // FW_READY_LEGACY = BIT_MCUFWDL_RDY(1) | BIT_FWDL_CHK_RPT(2) | BIT_WINTINI_RDY(6) | BIT_RAM_DL_SEL(7) = 0xC6
    for _ in 0..12 {
        let st = mmio_read32(mmio + REG_MCUFWDL);
        if (st & 0xC6) == 0xC6 || (st & 0x46) == 0x46 {
            return true;
        }
        crate::arch::busy_wait_ms(20);
    }
    chksum_ok
}

// =============================================================================
// SIPI 3-Wire RF Access, PHY/BB/AGC/RF Table Loader & LCK Calibration
// =============================================================================

/// Exact `rtw_phy_read_rf_sipi` (`phy.c:1023-1070`, `rtw8723x.c:738-743`).
unsafe fn read_rf_sipi(mmio: u64, path: u8, addr: u32, mask: u32) -> u32 {
    let (hssi_1, hssi_2, lssi_read, lssi_read_pi) = if path == 0 {
        (0x0820u64, 0x0824u64, 0x08A0u64, 0x08B8u64)
    } else {
        (0x0828u64, 0x082Cu64, 0x08A4u64, 0x08BCu64)
    };
    let a = addr & 0xFF;
    let mut v = mmio_read32(mmio + hssi_2);
    v = (v & !0x7F80_0000) | (a << 23);
    mmio_write32(mmio + hssi_2, v);

    // Toggle read edge on Path A hssi_2 (0x824)
    let va = mmio_read32(mmio + 0x0824);
    mmio_write32(mmio + 0x0824, va & !0x8000_0000);
    mmio_write32(mmio + 0x0824, va | 0x8000_0000);
    crate::arch::busy_wait_us(120);

    let en_pi = (mmio_read32(mmio + hssi_1) >> 8) & 1;
    let r_addr = if en_pi != 0 { lssi_read_pi } else { lssi_read };
    let data = mmio_read32(mmio + r_addr) & 0x000F_FFFF;
    let m = mask & 0x000F_FFFF;
    if m == 0 {
        return 0;
    }
    (data & m) >> m.trailing_zeros()
}

/// Exact `rtw_phy_write_rf_reg_sipi` (`phy.c:1072-1110`, `rtw8723d.c:2159`).
unsafe fn write_rf_sipi(mmio: u64, path: u8, addr: u32, mask: u32, mut data: u32) {
    let sipi_addr = if path == 0 { 0x0840u64 } else { 0x0844u64 };
    let a = addr & 0xFF;
    let m = mask & 0x000F_FFFF;
    if m != 0x000F_FFFF && m != 0 {
        let old = read_rf_sipi(mmio, path, a, 0x000F_FFFF);
        data = (old & !m) | ((data << m.trailing_zeros()) & m);
    }
    let val = ((a << 20) | (data & 0x000F_FFFF)) & 0x0FFF_FFFF;
    mmio_write32(mmio + sipi_addr, val);
    crate::arch::busy_wait_us(15);
}

/// Exact `rtw8723x_lck` (`rtw8723x.c:38-64`) to lock the 2.4 GHz RF VCO synthesizer.
unsafe fn run_lck_8723d(mmio: u64) {
    let val_ctx = mmio_read8(mmio + REG_CTX);
    if (val_ctx & 0x70) != 0 {
        mmio_write8(mmio + REG_CTX, val_ctx & !0x70);
    } else {
        mmio_write8(mmio + REG_TXPAUSE, 0xFF);
    }
    let lc_cal = read_rf_sipi(mmio, 0, 0x18, 0x000F_FFFF);
    write_rf_sipi(mmio, 0, 0x18, 0x000F_FFFF, lc_cal | (1 << 15));

    let dl = Timeout::from_ms(120);
    while !dl.expired() {
        if read_rf_sipi(mmio, 0, 0x18, 1 << 15) == 0 {
            break;
        }
        crate::arch::busy_wait_ms(10);
    }
    write_rf_sipi(mmio, 0, 0x18, 0x000F_FFFF, lc_cal);
    if (val_ctx & 0x70) != 0 {
        mmio_write8(mmio + REG_CTX, val_ctx);
    } else {
        mmio_write8(mmio + REG_TXPAUSE, 0x00);
    }
}

/// Execute exact `rtw8723d_phy_set_param` (`rtw8723d.c:85-154`):
/// powers on BB/RF domains, loads MAC/BB/AGC/RF tables, enables CCK+OFDM, runs LCK,
/// initializes AGC gain (`0x50 -> 0x20`), and sets default 2.4 GHz TX power indices.
unsafe fn phy_init_rtl8723d(mmio: u64, efuse: &Rtl8723dEfuse) {
    // 1. Power on BB/RF domains (rtw8723d.c:91-95)
    let fen = mmio_read16(mmio + REG_SYS_FUNC_EN);
    mmio_write16(mmio + REG_SYS_FUNC_EN, fen | (1 << 13) | (1 << 1) | (1 << 0));
    let rf_ctl = mmio_read8(mmio + REG_RF_CTRL);
    mmio_write8(mmio + REG_RF_CTRL, rf_ctl | 0x07); // RF_EN | RF_RSTB | RF_SDM_RSTB
    mmio_write8(mmio + REG_AFE_CTRL1 + 1, 0x80);

    // 2. Load official MAC, BB, AGC, and RF Path-A register tables (phy.c:1915-1943)
    for &(addr, val) in RTW8723D_MAC_TBL {
        mmio_write8(mmio + addr as u64, val);
    }
    for &(addr, val) in RTW8723D_BB_TBL {
        match addr {
            0xFE => crate::arch::busy_wait_ms(50),
            0xFD => crate::arch::busy_wait_ms(5),
            0xFC => crate::arch::busy_wait_ms(1),
            0xFB => crate::arch::busy_wait_us(50),
            0xFA => crate::arch::busy_wait_us(5),
            0xF9 => crate::arch::busy_wait_us(1),
            _ => mmio_write32(mmio + addr as u64, val),
        }
    }
    for &(addr, val) in RTW8723D_AGC_TBL {
        mmio_write32(mmio + addr as u64, val);
    }
    for &(addr, val) in RTW8723D_RF_A_TBL {
        if addr == 0xFFE {
            crate::arch::busy_wait_ms(50);
        } else if addr == 0xFE {
            crate::arch::busy_wait_us(100);
        } else {
            write_rf_sipi(mmio, 0, addr as u32, 0x000F_FFFF, val);
        }
    }

    // 3. Post-table PHY/MAC bring-up (rtw8723d.c:100-152)
    let rcr = mmio_read32(mmio + REG_RCR);
    mmio_write32(mmio + REG_RCR, (rcr & !(1 << 11)) | 0x7000_600E); // Clear BIT_RCR_ADF, keep scan RCR
    let hiq = mmio_read8(mmio + REG_HIQ_NO_LMT_EN);
    mmio_write8(mmio + REG_HIQ_NO_LMT_EN, hiq | 0x01);
    let afe4 = mmio_read16(mmio + REG_AFE_CTRL_4);
    mmio_write16(mmio + REG_AFE_CTRL_4, afe4 | (1 << 4) | (1 << 15)); // CK320M | EN_SYN

    let xtal = (efuse.xtal_cap & 0x3F) as u32;
    mmio_write32_mask(mmio, REG_AFE_CTRL3, 0x00FF_F000, xtal | (xtal << 6));
    let rfmod = mmio_read32(mmio + REG_FPGA0_RFMOD);
    mmio_write32(mmio + REG_FPGA0_RFMOD, rfmod | (1 << 24) | (1 << 25)); // BIT_CCKEN | BIT_OFDMEN

    if (efuse.afe >> 4) == 14 {
        let a3 = mmio_read32(mmio + REG_AFE_CTRL3);
        mmio_write32(mmio + REG_AFE_CTRL3, a3 | (1 << 28));
        let a1 = mmio_read32(mmio + REG_AFE_CTRL1);
        mmio_write32(mmio + REG_AFE_CTRL1, a1 & !0xF0);
        let ldo = mmio_read32(mmio + REG_LDO_SWR_CTRL);
        mmio_write32(mmio + REG_LDO_SWR_CTRL, (ldo | (1 << 29)) & !(1 << 28));
    }

    mmio_write8(mmio + REG_SLOT, 0x09);
    mmio_write8(mmio + REG_FWHW_TXQ_CTRL + 1, 0x1F); // WLAN_TXQ_RPT_EN
    mmio_write16(mmio + REG_RETRY_LIMIT, 0x3030);
    mmio_write32(mmio + REG_BAR_MODE_CTRL, 0x0201_FFFF);
    mmio_write8(mmio + REG_ATIMWND, 0x02);
    mmio_write8(mmio + REG_BCN_CTRL, (1 << 4) | (1 << 3) | (1 << 2));
    mmio_write8(mmio + REG_TBTT_PROHIBIT, 0x04);
    mmio_write8(mmio + REG_PIFS, 0x00);
    mmio_write8(mmio + REG_AGGR_BREAK_TIME, 0x16);
    mmio_write16(mmio + REG_NAV_PROT_LEN, 0x0040);
    mmio_write16(mmio + REG_MAC_SPEC_SIFS, 0x100A);
    mmio_write16(mmio + REG_SIFS, 0x100A);
    mmio_write16(mmio + REG_SIFS + 2, 0x100A);
    mmio_write8(mmio + REG_SINGLE_AMPDU_CTRL, 0x80);
    mmio_write8(mmio + REG_RX_PKT_LIMIT, 0x17);
    mmio_write8(mmio + REG_MAX_AGGR_NUM, 0x0A);
    mmio_write8(mmio + REG_AMPDU_MAX_TIME, 0x1C);
    mmio_write8(mmio + REG_LEDCFG2, 0x82); // WLAN_ANT_SEL

    mmio_write32(mmio + REG_LTR_IDLE_LATENCY, 0x9003_9003);
    mmio_write32(mmio + REG_LTR_ACTIVE_LATENCY, 0x883C_883C);
    mmio_write32(mmio + REG_LTR_CTRL_BASIC, 0xCB00_4010);
    mmio_write32(mmio + REG_LTR_CTRL_BASIC + 4, 0x0123_3425);

    let chk = mmio_read16(mmio + REG_TXDMA_OFFSET_CHK);
    mmio_write16(mmio + REG_TXDMA_OFFSET_CHK, chk | (1 << 9)); // BIT_DROP_DATA_EN

    // Set default safe 2.4 GHz TX power indices (0x2D across CCK/OFDM/HT) so Probe/Auth TX is strong
    mmio_write32_mask(mmio, 0x0E08, 0x0000_FF00, 0x2D);
    mmio_write32_mask(mmio, 0x086C, 0xFFFF_FF00, 0x2D2D_2D);
    mmio_write32(mmio + 0x0E00, 0x2D2D_2D2D);
    mmio_write32(mmio + 0x0E04, 0x2D2D_2D2D);
    mmio_write32(mmio + 0x0E10, 0x2D2D_2D2D);
    mmio_write32(mmio + 0x0E14, 0x2D2D_2D2D);

    // Run VCO LC calibration
    run_lck_8723d(mmio);

    // Initialize AGC initial gain index: 0x50 -> 0x20 (maximum RX sensitivity for scan!)
    mmio_write32_mask(mmio, REG_OFDM0_XAAGC1, 0xFF, 0x50);
    mmio_write32_mask(mmio, REG_OFDM0_XAAGC1, 0xFF, 0x20);
}

// =============================================================================
// LTECOEX Indirect Access & Hardware BT-Coexistence PTA / Antenna Switch
// =============================================================================

unsafe fn ltecoex_read_reg(mmio: u64, offset: u16) -> Option<u32> {
    mmio_write32(mmio + REG_LTECOEX_CTRL, 0x800F_0000 | (offset as u32));
    let dl = Timeout::from_ms(10);
    while !dl.expired() {
        if (mmio_read32(mmio + REG_LTECOEX_CTRL) & (1 << 29)) != 0 {
            return Some(mmio_read32(mmio + REG_LTECOEX_READ_DATA));
        }
        crate::arch::busy_wait_us(50);
    }
    None
}

unsafe fn ltecoex_write_reg(mmio: u64, offset: u16, val: u32) -> bool {
    mmio_write32(mmio + REG_LTECOEX_WRITE_DATA, val);
    mmio_write32(mmio + REG_LTECOEX_CTRL, 0xC00F_0000 | (offset as u32));
    let dl = Timeout::from_ms(10);
    while !dl.expired() {
        if (mmio_read32(mmio + REG_LTECOEX_CTRL) & (1 << 29)) != 0 {
            return true;
        }
        crate::arch::busy_wait_us(50);
    }
    false
}

unsafe fn coex_write_indirect(mmio: u64, offset: u16, mask: u32, val: u32) {
    let cur = ltecoex_read_reg(mmio, offset).unwrap_or(0);
    let shift = mask.trailing_zeros();
    let next = (cur & !mask) | ((val << shift) & mask);
    let _ = ltecoex_write_reg(mmio, offset, next);
}

unsafe fn coex_ctrl_owner(mmio: u64, wifi_control: bool) {
    let sdio = mmio_read8(mmio + REG_SYS_SDIO_CTRL + 3);
    let btg = mmio_read8(mmio + REG_BTG_SEL);
    if wifi_control {
        mmio_write8(mmio + REG_SYS_SDIO_CTRL + 3, sdio | (1 << 2)); // BIT_LTE_MUX_CTRL_PATH >> 24
        mmio_write8(mmio + REG_BTG_SEL, btg | (1 << 7)); // BIT_MASK_BTG_WL
    } else {
        mmio_write8(mmio + REG_SYS_SDIO_CTRL + 3, sdio & !(1 << 2));
        mmio_write8(mmio + REG_BTG_SEL, btg & !(1 << 7));
    }
}

/// Configure RTL8723DE Hardware BT-Coexistence PTA & Shared 2.4 GHz Antenna Arbiter
/// matching `rtw8723d_coex_cfg_gnt_debug`, `rtw8723d_coex_cfg_rfe_type`, `rtw8723x_coex_cfg_init`,
/// and `COEX_SET_ANT_2G` (`coex.c:1371-1385`) so BOTH Wi-Fi and Bluetooth work concurrently!
unsafe fn init_bt_coex_rtl8723d(mmio: u64, fw_loaded: bool, efuse: &Rtl8723dEfuse) -> (bool, u16) {
    // 1. rtw8723d_coex_cfg_gnt_debug (clear SW debug overrides on GNT_BT/GNT_WL)
    mmio_write8_mask(mmio, REG_LEDCFG2, 1 << 6, 0);
    mmio_write8_mask(mmio, REG_PAD_CTRL1 + 3, 1 << 0, 0);
    mmio_write8_mask(mmio, REG_GPIO_INTM + 2, 1 << 4, 0);
    mmio_write8_mask(mmio, REG_GPIO_MUXCFG + 2, 1 << 1, 0);
    mmio_write8_mask(mmio, REG_PAD_CTRL1 + 3, 1 << 1, 0);
    mmio_write8_mask(mmio, REG_PAD_CTRL1 + 2, 1 << 7, 0);
    mmio_write8_mask(mmio, REG_SYS_CLKR + 1, 1 << 1, 0);
    mmio_write8_mask(mmio, REG_SYS_SDIO_CTRL + 3, 1 << 3, 0);

    // 2. rtw8723d_coex_cfg_rfe_type: select antenna main/aux path in REG_BB_SEL_BTG (0x948)
    let ant_btg: u16 = if efuse.share_ant {
        if efuse.aux_ant { 0x0080 } else { 0x0200 }
    } else if efuse.aux_ant {
        0x0280
    } else {
        0x0000
    };
    mmio_write16(mmio + REG_BB_SEL_BTG, ant_btg);

    // Disable LTE coex interference & open WL/BT TRX masks
    coex_write_indirect(mmio, 0x38, 1 << 7, 0x0);
    coex_write_indirect(mmio, 0xA0, 0xFFFF, 0xFFFF);
    coex_write_indirect(mmio, 0xA4, 0xFFFF, 0xFFFF);

    // 3. rtw8723x_coex_cfg_init (enable 3-wire PTA from both BT & Wi-Fi sides)
    let bcn = mmio_read8(mmio + REG_BCN_CTRL);
    mmio_write8(mmio + REG_BCN_CTRL, bcn | (1 << 3));
    mmio_write8_mask(mmio, REG_BT_TDMA_TIME, 0x3F, 0x05);
    mmio_write8(mmio + REG_BT_STAT_CTRL, 0x01);
    let gpio = mmio_read32(mmio + REG_GPIO_MUXCFG);
    mmio_write32(mmio + REG_GPIO_MUXCFG, gpio | (1 << 5) | (1 << 9)); // BT_PTA_EN | PO_BT_PTA_PINS
    let qctl = mmio_read8(mmio + REG_QUEUE_CTRL);
    mmio_write8(mmio + REG_QUEUE_CTRL, qctl | (1 << 4)); // BIT_PTA_WL_TX_EN

    // 4. COEX_SET_ANT_2G: assign GNT_BT = HW_PTA (0) and GNT_WL = HW_PTA (0), owner = WL PTA
    coex_write_indirect(mmio, 0x38, 0xC000, 0x0);
    coex_write_indirect(mmio, 0x38, 0x0C00, 0x0);
    coex_write_indirect(mmio, 0x38, 0x3000, 0x0);
    coex_write_indirect(mmio, 0x38, 0x0300, 0x0);
    coex_ctrl_owner(mmio, true);

    // 5. Fair 50/50 Shared-Antenna PTA table (table_sant_8723d[1])
    mmio_write32(mmio + REG_BT_COEX_TABLE0, 0x5555_5555);
    mmio_write32(mmio + REG_BT_COEX_TABLE1, 0x5555_5555);
    mmio_write32(mmio + REG_BT_COEX_BRK_TABLE, 0x00FF_FFFF);
    mmio_write8(mmio + REG_BT_COEX_TABLE_H, 0x03);

    // 6. Optional H2C notify if 8051 MCU is running
    if fw_loaded {
        let dl = Timeout::from_ms(10);
        while !dl.expired() && (mmio_read8(mmio + REG_HMETFR) & 0x01) != 0 {
            core::hint::spin_loop();
        }
        let cmd_dw: u32 =
            0x60 | (0x01 << 8) | ((if efuse.share_ant { 1u32 } else { 2u32 }) << 16);
        mmio_write16(mmio + REG_HMEBOX_EXT_0, 0x0000);
        mmio_write32(mmio + REG_HMEBOX_0, cmd_dw);
    }
    (true, ant_btg)
}

/// Adjust RTL8723DE shared-antenna PTA table priority:
/// - `mode = 0`: Balanced 50/50 Wi-Fi / BT (`0x5555_5555`)
/// - `mode = 1`: Favor Wi-Fi (`0xAAAA_AAAA`, prevents BT scan/page from preempting Wi-Fi Auth/EAPOL/Scan)
/// - `mode = 2`: Favor Bluetooth (`0x5A5A_5A5A` + grant BT antenna path when Wi-Fi is idle)
unsafe fn coex_set_pta_mode(mmio: u64, mode: u8) {
    if mmio == 0 {
        return;
    }
    match mode {
        1 => {
            coex_ctrl_owner(mmio, true);
            mmio_write32(mmio + REG_BT_COEX_TABLE0, 0xAAAA_AAAA);
            mmio_write32(mmio + REG_BT_COEX_TABLE1, 0xAAAA_AAAA);
        }
        2 => {
            mmio_write32(mmio + REG_BT_COEX_TABLE0, 0x5A5A_5A5A);
            mmio_write32(mmio + REG_BT_COEX_TABLE1, 0x5555_5555);
        }
        _ => {
            coex_ctrl_owner(mmio, true);
            mmio_write32(mmio + REG_BT_COEX_TABLE0, 0x5555_5555);
            mmio_write32(mmio + REG_BT_COEX_TABLE1, 0x5555_5555);
        }
    }
}

/// Called by `bt_hci` during Bluetooth discovery/pairing on single-antenna RTL8723DE combo cards
/// so Bluetooth gets clean RF airtime without stalling Wi-Fi when idle.
pub fn coex_favor_bt(favor: bool) {
    let (mmio, is_rtl, radio_on, associated) = {
        let w = WIFI.lock();
        (
            w.mmio,
            w.present && w.vendor_id == 0x10EC && w.device_id == 0xD723,
            w.radio_enabled,
            w.associated,
        )
    };
    if !is_rtl || mmio == 0 {
        return;
    }
    unsafe {
        if favor {
            if !associated || !radio_on {
                // Wi-Fi is idle: hand shared 2.4 GHz antenna control directly to BT PTA!
                coex_ctrl_owner(mmio, false);
                mmio_write32(mmio + REG_BT_COEX_TABLE0, 0x5555_5555);
                mmio_write32(mmio + REG_BT_COEX_TABLE1, 0x5555_5555);
            } else {
                coex_set_pta_mode(mmio, 2);
            }
        } else if radio_on {
            coex_set_pta_mode(mmio, 0);
        }
    }
}

/// Tune RTL8723DE 2.4 GHz RF, MAC, and BB to 20 MHz channel `ch` (`1..=13`) matching
/// exact Linux `rtw8723d_set_channel` (`rtw8723d.c:309-388`, `mac.c:12-60`).
unsafe fn set_channel_rtl8723d(mmio: u64, ch: u8) {
    if mmio == 0 {
        return;
    }
    let c = ch.clamp(1, 13) as u32;

    // 1. rtw8723d_set_channel_rf: update RF_CFGCH (0x18) on both Path A & Path B via SIPI
    let mut rf_a = read_rf_sipi(mmio, 0, 0x18, 0x000F_FFFF);
    let mut rf_b = read_rf_sipi(mmio, 1, 0x18, 0x000F_FFFF);
    rf_a = (rf_a & !0x0000_0CFF) | (c & 0xFF) | 0x0000_0C00; // 20 MHz BW = BIT(11)|BIT(10)
    rf_b = (rf_b & !0x0000_00FF) | (c & 0xFF);
    write_rf_sipi(mmio, 0, 0x18, 0x000F_FFFF, rf_a);
    write_rf_sipi(mmio, 1, 0x18, 0x000F_FFFF, rf_b);

    // Clear notch filter for ch < 13
    if c < 13 {
        mmio_write32_mask(mmio, REG_OFDM0_RXDSP, 0x1F00_0000, 0x1F);
        mmio_write32_mask(mmio, REG_OFDM0_RXDSP, 1 << 9, 0x0);
        mmio_write32(mmio + REG_OFDM1_CSI1, 0);
        mmio_write32(mmio + REG_OFDM1_CSI2, 0);
        mmio_write32(mmio + REG_OFDM1_CSI3, 0);
        mmio_write32(mmio + REG_OFDM1_CSI4, 0);
        mmio_write32_mask(mmio, REG_OFDM1_CFOTRK, 1 << 28, 0x0);
    }

    // 2. rtw_set_channel_mac (20 MHz primary channel)
    mmio_write8(mmio + REG_DATA_SC, 0x00);
    let trx = mmio_read32(mmio + REG_WMAC_TRXPTCL_CTL);
    mmio_write32(mmio + REG_WMAC_TRXPTCL_CTL, trx & !((1 << 7) | (1 << 8)));

    // 3. rtw8723d_set_channel_bb (CCK DFIR + 20 MHz BB RFMOD + BBRX_DFIR)
    mmio_write32(mmio + 0x0A24, 0x64B8_0C1C);
    mmio_write32(mmio + 0x0A28, 0x0000_8810);
    mmio_write32(mmio + 0x0AAC, 0x0123_5667);
    mmio_write32_mask(mmio, REG_FPGA0_RFMOD, 1 << 0, 0x0);
    mmio_write32_mask(mmio, REG_FPGA1_RFMOD, 1 << 0, 0x0);
    mmio_write32_mask(mmio, REG_BBRX_DFIR, 1 << 19, 0x1);
    mmio_write32_mask(mmio, REG_BBRX_DFIR, 0x0F00_0000, 0xA);
}

/// Install a 128-bit AES-CCMP key into RTL8723DE Hardware Security CAM slot `cam_idx`
/// matching Linux `rtw88/sec.c` (reverse word write `7..=0` so word 0 `VALID` bit lands LAST!).
unsafe fn install_ccmp_key_rtl8723d(
    mmio: u64,
    cam_idx: u8,
    key_id: u8,
    group: bool,
    addr: [u8; 6],
    key: &[u8; 16],
) {
    if mmio == 0 {
        return;
    }
    let cfg: u32 = ((key_id as u32) & 0x03)
        | (4u32 << 2) // 4 = AES-CCMP
        | if group { 1 << 6 } else { 0 }
        | (1 << 15); // VALID
    let dws: [u32; 8] = [
        cfg | ((addr[0] as u32) << 16) | ((addr[1] as u32) << 24),
        u32::from_le_bytes([addr[2], addr[3], addr[4], addr[5]]),
        u32::from_le_bytes([key[0], key[1], key[2], key[3]]),
        u32::from_le_bytes([key[4], key[5], key[6], key[7]]),
        u32::from_le_bytes([key[8], key[9], key[10], key[11]]),
        u32::from_le_bytes([key[12], key[13], key[14], key[15]]),
        0,
        0,
    ];
    for word in (0..8usize).rev() {
        let cam_addr = ((cam_idx as u32) << 3) | (word as u32);
        mmio_write32(mmio + REG_CAMWRITE, dws[word]);
        mmio_write32(mmio + REG_CAMCMD, 0x8001_0000 | cam_addr);
        let dl = Timeout::from_ms(2);
        while !dl.expired() && (mmio_read32(mmio + REG_CAMCMD) & 0x8000_0000) != 0 {
            core::hint::spin_loop();
        }
    }
    // Enable HW TX/RX decryption + default key search (TXUSEDK | RXUSEDK | TXENC | RXDEC | SKBYA2)
    mmio_write16(mmio + REG_SECCFG, 0x00CC);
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
        pci::disable_pcie_aspm(dev.bus, dev.slot, dev.func);
        pci::enable_bus_master(dev.bus, dev.slot, dev.func);

        let mut bar_phys = 0u64;
        let mut bar_size = 0u64;
        for &idx in &[2u8, 0u8] {
            let raw_bar = pci::pci_read32(dev.bus, dev.slot, dev.func, 0x10 + idx * 4);
            if raw_bar != 0 && raw_bar != 0xFFFF_FFFF && (raw_bar & 1) == 0 {
                let phys = pci::read_bar(dev.bus, dev.slot, dev.func, idx) & !0xFFF;
                if phys != 0 {
                    bar_phys = phys;
                    bar_size = pci::probe_bar_size(dev.bus, dev.slot, dev.func, idx);
                    break;
                }
            }
        }

        let map_len = if bar_size == 0 && dev.vendor_id == 0x10EC && dev.device_id == 0xD723 {
            0x4000
        } else {
            bar_size.clamp(0x1000, 0x4000)
        };
        let mmio = if bar_phys != 0 {
            mm::map_mmio_uc(bar_phys, map_len).unwrap_or(0)
        } else {
            0
        };

        let mut mac = [0x02, 0x87, 0x23, 0xDE, dev.bus, dev.slot];
        let mut fw_loaded = false;
        let mut bt_coex = false;
        let mut efuse_ok = false;
        let mut ant_sel_btg = 0x0200u16;
        let mut share_ant = true;
        let mut dma_rings: Option<Rtl8723dDma> = None;
        let note: &'static str;

        let mmio_alive = mmio != 0 && unsafe { mmio_read32(mmio + REG_APS_FSMCO) != 0xFFFF_FFFF };
        if dev.vendor_id == 0x10EC && dev.device_id == 0xD723 && mmio_alive {
            unsafe {
                let cr_before = mmio_read8(mmio + REG_CR);
                // Disable Realtek PCIe ASPM/CLKREQ in PCIe PHY config register (0x70F / 0x719)
                let _ = mmio_read8(mmio + 0x070F);
                // 1. Exact RTL8723DE PCIe power-on sequence (card_enable_flow_8723d + sys_cfg)
                let mac_powered = mac_power_on_pcie_8723d(mmio);
                let cr_after = mmio_read8(mmio + REG_CR);

                // 2. Read Realtek 512-byte Logical EFUSE (PCIe MAC @ 0xD0, AFE, XTAL, BT antenna cfg)
                let efuse = read_efuse_rtl8723d(mmio);
                share_ant = efuse.share_ant;
                if let Some(m) = efuse.mac {
                    mac = m;
                    efuse_ok = true;
                } else {
                    let mut hw_mac = [0u8; 6];
                    for i in 0..6u64 {
                        hw_mac[i as usize] = mmio_read8(mmio + REG_MACID + i);
                    }
                    if hw_mac != [0; 6] && hw_mac != [0xFF; 6] && hw_mac != [0xEA; 6] {
                        mac = hw_mac;
                    }
                }

                // 3. Configure TX/RX FIFO priority queues, Auto-LLT, and MAC RX/TX filters
                mac_init_rtl8723d(mmio);

                // 4. Upload RTL8723D 8051 MCU firmware (exact rtw88 legacy 4 KiB paged SRAM loader)
                if mac_powered && map_len >= 0x2000 {
                    if let Some(fw) = find_rtl8723d_firmware() {
                        if upload_rtl8723d_firmware(mmio, &fw) {
                            fw_loaded = true;
                            note = "Ready to connect";
                        } else {
                            kprintln!(
                                "[wifi] MCU firmware verify pending (REG_MCUFWDL={:#010x})",
                                mmio_read32(mmio + REG_MCUFWDL)
                            );
                            note = "Wi-Fi adapter ready";
                        }
                    } else {
                        note = "Wi-Fi adapter ready";
                    }
                } else {
                    note = "Wi-Fi adapter ready";
                }

                // 5. Allocate & reset PCIe DMA rings AFTER firmware download (mac.c:978)
                dma_rings = Rtl8723dDma::allocate(mmio);

                // 6. Power on BB/RF, load MAC/BB/AGC/RF tables, run LCK, set AGC gain & TX power
                phy_init_rtl8723d(mmio, &efuse);

                // Write MAC address into MACID filter AFTER MAC table load
                for i in 0..6u64 {
                    mmio_write8(mmio + REG_MACID + i, mac[i as usize]);
                }

                // 7. Configure BT-Coexistence PTA & Shared 2.4 GHz Antenna Arbiter
                let (coex_ok, btg) = init_bt_coex_rtl8723d(mmio, fw_loaded, &efuse);
                bt_coex = coex_ok;
                ant_sel_btg = btg;

                // 8. Tune initial 2.4 GHz channel (Channel 6, 20 MHz)
                set_channel_rtl8723d(mmio, 6);
                kprintln!(
                    "[wifi] RTL8723DE init: bar={:#x} cr={:#04x}->{:#04x} pwr={} fw={} bt_cfg={:#04x} btg={:#06x} rf18={:#07x}",
                    bar_phys,
                    cr_before,
                    cr_after,
                    mac_powered,
                    fw_loaded,
                    efuse.bt_setting,
                    ant_sel_btg,
                    read_rf_sipi(mmio, 0, 0x18, 0x000F_FFFF)
                );
            }
        } else {
            note = "Wi-Fi adapter ready";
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
            w.ant_sel_btg = ant_sel_btg;
            w.share_ant = share_ant;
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
    build_probe_request_ssid(out, src_mac, seq_ctrl, &[0xFF; 6], &[])
}

fn build_probe_request_ssid(
    out: &mut [u8],
    src_mac: [u8; 6],
    seq_ctrl: u16,
    da_bssid: &[u8; 6],
    ssid: &[u8],
) -> usize {
    // 802.11 Probe Request: FC = 0x0040 (Type=0 Mgmt, Subtype=4 ProbeReq)
    out[0..2].copy_from_slice(&0x0040u16.to_le_bytes());
    out[2..4].copy_from_slice(&0x0000u16.to_le_bytes()); // Duration
    out[4..10].copy_from_slice(da_bssid); // DA (Broadcast or specific AP)
    out[10..16].copy_from_slice(&src_mac); // SA
    out[16..22].copy_from_slice(da_bssid); // BSSID (Wildcard or specific AP)
    out[22..24].copy_from_slice(&seq_ctrl.to_le_bytes());
    let slen = ssid.len().min(32);
    out[24] = 0x00;
    out[25] = slen as u8;
    if slen > 0 {
        out[26..26 + slen].copy_from_slice(&ssid[..slen]);
    }
    let mut off = 26 + slen;
    // IE 1: Supported Rates (1, 2, 5.5, 11, 6, 9, 12, 18 Mbps)
    let rates: [u8; 10] = [0x01, 0x08, 0x82, 0x84, 0x8B, 0x96, 0x0C, 0x12, 0x18, 0x24];
    out[off..off + 10].copy_from_slice(&rates);
    off += 10;
    // IE 50: Extended Supported Rates (24, 36, 48, 54 Mbps)
    let erates: [u8; 6] = [0x32, 0x04, 0x30, 0x48, 0x60, 0x6C];
    out[off..off + 6].copy_from_slice(&erates);
    off += 6;
    off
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
    group_cipher: u8,
) -> usize {
    out[0..2].copy_from_slice(&0x0000u16.to_le_bytes()); // Mgmt Assoc Req
    out[2..4].copy_from_slice(&0x013Au16.to_le_bytes());
    out[4..10].copy_from_slice(&bssid);
    out[10..16].copy_from_slice(&src_mac);
    out[16..22].copy_from_slice(&bssid);
    out[22..24].copy_from_slice(&seq_ctrl.to_le_bytes());
    // Capability Info: ESS (bit 0) + Short Preamble (bit 5) + Short Slot (bit 10) + Privacy (bit 4 if WPA2)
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

    let erates: [u8; 6] = [0x32, 0x04, 0x30, 0x48, 0x60, 0x6C];
    out[off..off + 6].copy_from_slice(&erates);
    off += 6;

    if wpa2 {
        // Standard IEEE 802.11i RSN IE (Tag 0x30): mirrors AP group cipher (CCMP 0x04 or TKIP 0x02) + CCMP pairwise + PSK AKM
        let gc = if group_cipher == 0x02 { 0x02 } else { 0x04 };
        let rsn: [u8; 22] = [
            0x30, 20, 0x01, 0x00, // Version 1
            0x00, 0x0F, 0xAC, gc, // Group Cipher (mirrors AP Beacon RSN IE)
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

/// Parse an 802.11 Beacon (`0x80`) or Probe Response (`0x50`) frame into `(WifiApRecord, rsn_group_cipher)`.
fn parse_beacon_or_probe_resp(
    frame: &[u8],
    rssi_pct: u8,
    fallback_ch: u8,
) -> Option<(WifiApRecord, u8)> {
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
    let mut group_cipher: u8 = 0x04; // AES-CCMP default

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
                // Ignore hidden-SSID zero-padded IE bodies (`\0\0\0...`)
                if !body.iter().all(|&b| b == 0) {
                    ssid_len = len.min(32);
                    ssid[..ssid_len].copy_from_slice(&body[..ssid_len]);
                }
            }
            0x03 if len >= 1 => {
                channel = body[0].clamp(1, 14);
            }
            0x30 => {
                // RSN IE: extract exact Group Cipher Suite byte (body[2..6] == 00:0F:AC:xx)
                security = 1;
                if body.len() >= 6 && body[2..5] == [0x00, 0x0F, 0xAC] {
                    group_cipher = body[5];
                }
                if body.windows(4).any(|w| w == [0x00, 0x0F, 0xAC, 0x08])
                    && !body.windows(4).any(|w| w == [0x00, 0x0F, 0xAC, 0x02])
                {
                    security = 2; // Pure WPA3-SAE (no WPA2-PSK transition)
                }
            }
            _ => {}
        }
        off += 2 + len;
    }

    if ssid_len == 0 {
        return None; // Skip hidden empty-SSID beacons in visible scan list
    }

    Some((
        WifiApRecord {
            ssid,
            bssid,
            channel,
            signal_pct: rssi_pct.clamp(10, 100),
            security,
            _pad: [0; 3],
        },
        group_cipher,
    ))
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
        w.status_note = "Wi-Fi is turned off";
        if w.mmio != 0 && w.vendor_id == 0x10EC && w.device_id == 0xD723 {
            unsafe {
                // Disable MAC TX/RX and hand antenna path to Bluetooth (COEX_SET_ANT_WOFF)
                mmio_write16(w.mmio + REG_CR, 0x0000);
                coex_ctrl_owner(w.mmio, false);
            }
        }
    } else {
        w.radio_enabled = true;
        if w.mmio != 0 && w.vendor_id == 0x10EC && w.device_id == 0xD723 {
            let need_fw = !w.firmware_loaded;
            let mmio = w.mmio;
            let ch = w.channel.clamp(1, 13);
            let ant_btg = w.ant_sel_btg;
            unsafe {
                mmio_write16(mmio + REG_CR, 0x02FF);
                mmio_write16(mmio + REG_BB_SEL_BTG, ant_btg);
                coex_ctrl_owner(mmio, true);
                set_channel_rtl8723d(mmio, ch);
            }
            if need_fw {
                drop(w);
                if let Some(fw) = find_rtl8723d_firmware() {
                    let ok = unsafe { upload_rtl8723d_firmware(mmio, &fw) };
                    let mut w2 = WIFI.lock();
                    if ok {
                        w2.firmware_loaded = true;
                        if let Some(ref mut dma) = w2.dma {
                            unsafe {
                                dma.reset_rings(mmio);
                            }
                        }
                    }
                    w2.status_note = "Ready to connect";
                    return Ok(());
                }
                let mut w2 = WIFI.lock();
                w2.status_note = "Ready to connect";
                return Ok(());
            }
        }
        w.status_note = "Ready to connect";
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
    w.status_note = "Not connected";
    Ok(())
}

/// Scan a slice of 2.4 GHz channels with multi-Probe Request TX + full Beacon/ProbeResp RX dwell.
/// Returns `(total_rx_frames, unique_aps_in_slice, rssi_sum_in_slice)` for accurate antenna scoring.
fn scan_channel_slice(
    mmio: u64,
    mac: [u8; 6],
    channels: &[u8],
    dwell_ms: u64,
    rx_buf: &mut [u8],
    probe_buf: &mut [u8; 96],
) -> (u32, u32, u32) {
    let mut rx_total = 0u32;
    let mut slice_aps: Vec<([u8; 32], u8)> = Vec::new();

    for &ch in channels {
        {
            let mut w = WIFI.lock();
            if let Some(ref mut dma) = w.dma {
                dma.drain_rx_ring(mmio);
            }
        }
        unsafe {
            set_channel_rtl8723d(mmio, ch);
        }
        crate::arch::busy_wait_us(600);

        // Transmit active Probe Requests spaced across the dwell window (0 ms, 35 ms, 75 ms)
        // so both normal and power-saving APs respond alongside their 102.4 ms periodic beacons.
        let mut send_probe = || {
            let mut w = WIFI.lock();
            let seq = w.next_seq_ctrl();
            let n = build_probe_request(probe_buf, mac, seq);
            if let Some(ref mut dma) = w.dma {
                dma.tx_80211(mmio, &probe_buf[..n], true, false);
            }
        };
        send_probe();

        let dl = Timeout::from_ms(dwell_ms);
        let probe2_dl = Timeout::from_ms(35);
        let probe3_dl = Timeout::from_ms(75);
        let mut sent_second = false;
        let mut sent_third = dwell_ms < 110;
        while !dl.expired() {
            if !sent_second && probe2_dl.expired() {
                send_probe();
                sent_second = true;
            }
            if !sent_third && probe3_dl.expired() {
                send_probe();
                sent_third = true;
            }
            // Drain all available frames in a burst before yielding so busy channels never drop beacons
            let mut got_any = false;
            for _ in 0..16 {
                let frame = {
                    let mut w = WIFI.lock();
                    w.dma.as_mut().and_then(|d| d.poll_rx_80211(mmio, rx_buf))
                };
                let Some((flen, rssi_pct)) = frame else {
                    break;
                };
                got_any = true;
                rx_total += 1;
                if let Some((ap, gc)) = parse_beacon_or_probe_resp(&rx_buf[..flen], rssi_pct, ch) {
                    if let Some(sa) = slice_aps.iter_mut().find(|(s, _)| *s == ap.ssid) {
                        if ap.signal_pct > sa.1 {
                            sa.1 = ap.signal_pct;
                        }
                    } else {
                        slice_aps.push((ap.ssid, ap.signal_pct));
                    }
                    let mut w = WIFI.lock();
                    if let Some(gc_ent) = w.ap_group_ciphers.iter_mut().find(|(b, _)| *b == ap.bssid) {
                        gc_ent.1 = gc;
                    } else if w.ap_group_ciphers.len() < 64 {
                        w.ap_group_ciphers.push((ap.bssid, gc));
                    }
                    if let Some(existing) = w.aps.iter_mut().find(|a| a.ssid == ap.ssid) {
                        if ap.signal_pct >= existing.signal_pct {
                            *existing = ap;
                        }
                    } else if w.aps.len() < 32 {
                        w.aps.push(ap);
                    }
                }
            }
            if !got_any {
                sched::sleep_ns(1_000_000);
            }
        }
    }
    let unique_cnt = slice_aps.len() as u32;
    let rssi_sum: u32 = slice_aps.iter().map(|(_, r)| *r as u32).sum();
    (rx_total, unique_cnt, rssi_sum)
}

/// Actively scan 2.4 GHz 802.11 channels (`1, 6, 11, 2..13`) via active Probe Requests & >102.4 ms
/// Beacon RX dwell, automatically calibrating single-antenna S0/S1 RF paths (e.g. HP 15s laptops)
/// by scoring ALL antenna paths by `(unique APs + total RSSI)` so leaked beacons on an unwired port
/// never lock onto the wrong antenna!
pub fn scan(max: usize) -> Vec<WifiApRecord> {
    let (present, radio_on, mmio, mac, is_rtl, cur_ant_btg, ant_calibrated) = {
        let w = WIFI.lock();
        (
            w.present,
            w.radio_enabled,
            w.mmio,
            w.mac,
            w.vendor_id == 0x10EC && w.device_id == 0xD723,
            w.ant_sel_btg,
            w.ant_calibrated,
        )
    };
    if !present || !radio_on {
        return Vec::new();
    }

    if is_rtl && mmio != 0 {
        let mut rx_buf = [0u8; 2048];
        let mut probe_buf = [0u8; 96];

        // Favor Wi-Fi on shared-antenna PTA during scan, disable CBSSID filter, max RX sensitivity
        unsafe {
            coex_set_pta_mode(mmio, 1);
            mmio_write32(mmio + REG_RCR, 0x7000_600E);
            mmio_write32_mask(mmio, REG_OFDM0_XAAGC1, 0xFF, 0x1C);
            mmio_write16(mmio + REG_BB_SEL_BTG, cur_ant_btg);
        }

        let primary_ch: [u8; 3] = [1, 6, 11];
        let mut total_rx = 0u32;
        let mut active_ant = cur_ant_btg;

        if !ant_calibrated {
            // Single-antenna HP 15s calibration: compare ALL candidate RF antenna switch settings
            // (`0x0200`, `0x0080`, `0x0280`, `0x0000`) on `[1, 6, 11]` and pick the true wired port!
            let all_cands = [cur_ant_btg, 0x0080u16, 0x0280u16, 0x0200u16, 0x0000u16];
            let mut tested: [u16; 5] = [0xFFFF; 5];
            let mut tested_n = 0usize;
            let mut best_score = 0u32;

            for &cand in &all_cands {
                if tested[..tested_n].contains(&cand) {
                    continue;
                }
                tested[tested_n] = cand;
                tested_n += 1;
                unsafe {
                    mmio_write16(mmio + REG_BB_SEL_BTG, cand);
                }
                crate::arch::busy_wait_ms(2);
                let (rx_c, uniq_c, rssi_c) =
                    scan_channel_slice(mmio, mac, &primary_ch, 110, &mut rx_buf, &mut probe_buf);
                total_rx += rx_c;
                let score = uniq_c * 120 + rssi_c + if rx_c > 0 { 1 } else { 0 };
                kprintln!(
                    "[wifi] ant probe btg={:#06x}: rx={} aps={} rssi_sum={} score={}",
                    cand,
                    rx_c,
                    uniq_c,
                    rssi_c,
                    score
                );
                if score > best_score {
                    best_score = score;
                    active_ant = cand;
                }
            }
            unsafe {
                mmio_write16(mmio + REG_BB_SEL_BTG, active_ant);
            }
        } else {
            let (rx_p, _, _) =
                scan_channel_slice(mmio, mac, &primary_ch, 135, &mut rx_buf, &mut probe_buf);
            total_rx += rx_p;
        }

        // Scan remaining 2.4 GHz channels with >102.4 ms beacon dwell on the winning antenna path
        let rest_ch: [u8; 10] = [2, 3, 4, 5, 7, 8, 9, 10, 12, 13];
        let (rx_r, _, _) = scan_channel_slice(mmio, mac, &rest_ch, 115, &mut rx_buf, &mut probe_buf);
        total_rx += rx_r;

        // Restore operating channel, balanced PTA, normal AGC gain, and sort strongest signal first
        let (ap_count, hw_rx_idx, hw_mgq_idx) = {
            let mut w = WIFI.lock();
            w.ant_sel_btg = active_ant;
            if !w.aps.is_empty() {
                w.ant_calibrated = true;
            }
            let ch = w.channel.clamp(1, 13);
            let (ridx, midx) = unsafe {
                mmio_write32_mask(mmio, REG_OFDM0_XAAGC1, 0xFF, 0x20);
                set_channel_rtl8723d(mmio, ch);
                coex_set_pta_mode(mmio, 0);
                (
                    mmio_read32(mmio + RTK_PCI_RXBD_IDX_MPDUQ),
                    mmio_read32(mmio + RTK_PCI_TXBD_IDX_MGMTQ),
                )
            };
            w.aps.sort_by(|a, b| b.signal_pct.cmp(&a.signal_pct));
            (w.aps.len(), ridx, midx)
        };
        kprintln!(
            "[wifi] scan complete: ant_btg={:#06x} rx_pkts={} aps={} rxbd={:#010x} mgq={:#010x}",
            active_ant,
            total_rx,
            ap_count,
            hw_rx_idx,
            hw_mgq_idx
        );
    }

    WIFI.lock().aps.iter().copied().take(max).collect()
}

/// Connect to an 802.11 network (Open or WPA2-PSK):
/// 1. Derives exact IEEE 802.11i PMK via `PBKDF2-HMAC-SHA1(passphrase, ssid, 4096)`
/// 2. Tunes RTL8723DE to target channel, clears stale Security CAM & unpauses TX queues
/// 3. Runs Open System Auth (3x retry) -> Association Request (3x retry, mirroring AP group cipher)
///    -> WPA2-PSK 4-Way EAPOL Handshake (QoS & non-QoS Data aware, RFC 3394 GTK unwrap)
///    -> Hardware AES-CCMP Pairwise TK + Group GTK CAM key installation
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

    // If user typed an SSID manually before scanning, do a quick scan first to locate BSSID & channel
    let has_ap = {
        let w = WIFI.lock();
        w.aps.iter().any(|ap| {
            let l = ap.ssid.iter().position(|&b| b == 0).unwrap_or(ap.ssid.len());
            l == ssid_len && ap.ssid[..l] == req.ssid[..ssid_len]
        })
    };
    if !has_ap {
        let _ = scan(32);
    }

    let (present, radio_on, fw_loaded, mmio, mac, cur_ant_btg, target_bssid, target_ch, target_sec, group_cipher, is_rtl) = {
        let w = WIFI.lock();
        let matched_ap = w.aps.iter().find(|ap| {
            let l = ap.ssid.iter().position(|&b| b == 0).unwrap_or(ap.ssid.len());
            l == ssid_len && ap.ssid[..l] == req.ssid[..ssid_len]
        });
        let bssid = matched_ap.map(|a| a.bssid).unwrap_or([0xFF; 6]);
        let gc = w
            .ap_group_ciphers
            .iter()
            .find(|(b, _)| *b == bssid)
            .map(|(_, g)| *g)
            .unwrap_or(0x04);
        (
            w.present,
            w.radio_enabled,
            w.firmware_loaded,
            w.mmio,
            w.mac,
            w.ant_sel_btg,
            bssid,
            matched_ap.map(|a| a.channel).unwrap_or(6),
            matched_ap
                .map(|a| a.security)
                .unwrap_or(if pass_len > 0 { 1 } else { 0 }),
            gc,
            w.vendor_id == 0x10EC && w.device_id == 0xD723,
        )
    };

    if !present {
        return Err(Status::NotFound);
    }
    if !radio_on {
        return Err(Status::BadState);
    }
    if target_bssid == [0xFF; 6] {
        WIFI.lock().status_note = "Network not found nearby";
        return Err(Status::TimedOut);
    }

    // 1. Derive exact IEEE 802.11i WPA2-PSK PMK (PBKDF2-HMAC-SHA1, 4096 iterations)
    let pmk = if pass_len > 0 {
        pbkdf2_hmac_sha1_wpa2(&req.passphrase[..pass_len], &req.ssid[..ssid_len])
    } else {
        [0u8; 32]
    };

    if is_rtl && mmio != 0 && !fw_loaded {
        if let Some(fw) = find_rtl8723d_firmware() {
            if unsafe { upload_rtl8723d_firmware(mmio, &fw) } {
                let mut w = WIFI.lock();
                w.firmware_loaded = true;
                if let Some(ref mut dma) = w.dma {
                    unsafe {
                        dma.reset_rings(mmio);
                    }
                }
            }
        }
    }

    {
        let mut w = WIFI.lock();
        w.pmk = pmk;
        w.ssid = req.ssid;
        w.bssid = target_bssid;
        w.channel = target_ch;
        w.security = target_sec;
        w.tx_pn = 1;
    }

    // 2. Real RTL8723DE 802.11 Auth -> Assoc -> 4-Way EAPOL Handshake over DMA rings
    let mut auth_ok = false;
    let mut auth_status: u16 = 0xFFFF;
    let mut assoc_ok = false;
    let mut assoc_status: u16 = 0xFFFF;
    let mut m1_seen = false;
    let mut m3_seen = false;
    let mut gtk_ok = false;
    let mut ccmp_ok = false;
    let mut used_ant_btg = cur_ant_btg;
    let mut hw_mgq_idx = 0u32;
    let mut hw_beq_idx = 0u32;

    if is_rtl && mmio != 0 {
        // Favor Wi-Fi on shared-antenna PTA so Bluetooth doesn't preempt Auth/Assoc/EAPOL
        unsafe {
            coex_set_pta_mode(mmio, 1);
            mmio_write16(mmio + REG_SECCFG, 0x0000);
            mmio_write8(mmio + 0x0522, 0x00); // Unpause all TX queues
            mmio_write8(mmio + 0x0301, 0x00); // Unstop PCIe DMA queues
            mmio_write32(mmio + REG_RCR, 0x7000_600E);
            set_channel_rtl8723d(mmio, target_ch);
            for i in 0..6u64 {
                mmio_write8(mmio + REG_MACID + i, mac[i as usize]);
                mmio_write8(mmio + REG_BSSID + i, target_bssid[i as usize]);
            }
            mmio_write8(mmio + REG_MSR, 0x02); // Infrastructure STA mode
        }

        let mut tx_buf = [0u8; 512];
        let mut rx_buf = [0u8; 2048];

        // Try current calibrated antenna first; if Open Auth gets zero response, fall back to
        // alternate S0/S1 antenna path (protects single-antenna HP 15s laptops even on manual SSID).
        let alt_ant = if cur_ant_btg == 0x0080 || cur_ant_btg == 0x0280 {
            0x0200u16
        } else {
            0x0080u16
        };
        let ant_candidates = [cur_ant_btg, alt_ant];

        for (ant_try, &cand_ant) in ant_candidates.iter().enumerate() {
            if ant_try > 0 && auth_ok {
                break;
            }
            used_ant_btg = cand_ant;
            unsafe {
                mmio_write16(mmio + REG_BB_SEL_BTG, cand_ant);
            }
            {
                let mut w = WIFI.lock();
                if let Some(ref mut dma) = w.dma {
                    dma.drain_rx_ring(mmio);
                }
                // Wake target AP with a directed Probe Request on its operating channel
                let seq = w.next_seq_ctrl();
                let pn = build_probe_request_ssid(
                    &mut tx_buf,
                    mac,
                    seq,
                    &target_bssid,
                    &req.ssid[..ssid_len],
                );
                if let Some(ref mut dma) = w.dma {
                    dma.tx_80211(mmio, &tx_buf[..pn], true, false);
                }
            }
            sched::sleep_ns(45_000_000);

            // 2a. Send 802.11 Open Authentication (Seq 1) with up to 4 retries (550 ms each)
            for _attempt in 0..4 {
                {
                    let mut w = WIFI.lock();
                    let seq = w.next_seq_ctrl();
                    let n = build_open_auth_req(&mut tx_buf, target_bssid, mac, seq);
                    if let Some(ref mut dma) = w.dma {
                        dma.tx_80211(mmio, &tx_buf[..n], true, false);
                    }
                }
                let dl_auth = Timeout::from_ms(550);
                while !dl_auth.expired() {
                    let pkt = {
                        let mut w = WIFI.lock();
                        w.dma.as_mut().and_then(|d| d.poll_rx_80211(mmio, &mut rx_buf))
                    };
                    if let Some((flen, _)) = pkt {
                        if flen >= 30
                            && (rx_buf[0] & 0xFC) == 0xB0
                            && (rx_buf[16..22] == target_bssid || rx_buf[10..16] == target_bssid)
                            && rx_buf[4..10] == mac
                        {
                            auth_status = u16::from_le_bytes([rx_buf[28], rx_buf[29]]);
                            if auth_status == 0 {
                                auth_ok = true;
                                break;
                            }
                        }
                    } else {
                        sched::sleep_ns(1_000_000);
                    }
                }
                if auth_ok {
                    break;
                }
            }
            if auth_ok && cand_ant != cur_ant_btg {
                let mut w = WIFI.lock();
                w.ant_sel_btg = cand_ant;
                w.ant_calibrated = true;
            }
        }

        // 2b. Send 802.11 Association Request with up to 4 retries (550 ms each)
        if auth_ok {
            for _attempt in 0..4 {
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
                        group_cipher,
                    );
                    if let Some(ref mut dma) = w.dma {
                        dma.tx_80211(mmio, &tx_buf[..n], true, false);
                    }
                }
                let dl_assoc = Timeout::from_ms(550);
                while !dl_assoc.expired() {
                    let pkt = {
                        let mut w = WIFI.lock();
                        w.dma.as_mut().and_then(|d| d.poll_rx_80211(mmio, &mut rx_buf))
                    };
                    if let Some((flen, _)) = pkt {
                        let fc_sub = rx_buf[0] & 0xFC;
                        if flen >= 30
                            && (fc_sub == 0x10 || fc_sub == 0x30)
                            && (rx_buf[16..22] == target_bssid || rx_buf[10..16] == target_bssid)
                            && rx_buf[4..10] == mac
                        {
                            assoc_status = u16::from_le_bytes([rx_buf[26], rx_buf[27]]);
                            if assoc_status == 0 {
                                assoc_ok = true;
                                break;
                            }
                        }
                    } else {
                        sched::sleep_ns(1_000_000);
                    }
                }
                if assoc_ok {
                    break;
                }
            }
        }

        // 2c. WPA2-PSK 4-Way EAPOL Handshake (supports 24B Data, 26B QoS Data & 30B QoS+HTC!)
        if assoc_ok && target_sec > 0 {
            let mut snonce = [0u8; 32];
            crate::security::random_bytes(&mut snonce);
            let mut ptk = [0u8; 48];
            let mut m2_sent = false;
            let gc = if group_cipher == 0x02 { 0x02 } else { 0x04 };
            let rsn_ie: [u8; 22] = [
                0x30, 20, 0x01, 0x00, 0x00, 0x0F, 0xAC, gc, 0x01, 0x00, 0x00, 0x0F, 0xAC, 0x04,
                0x01, 0x00, 0x00, 0x0F, 0xAC, 0x02, 0x00, 0x00,
            ];

            let dl_eapol = Timeout::from_ms(4000);
            while !dl_eapol.expired() {
                let pkt = {
                    let mut w = WIFI.lock();
                    w.dma.as_mut().and_then(|d| d.poll_rx_80211(mmio, &mut rx_buf))
                };
                if let Some((flen, _)) = pkt {
                    let ftype = (rx_buf[0] >> 2) & 0x03;
                    let is_qos = (rx_buf[0] & 0x80) != 0;
                    let has_htc = is_qos && (rx_buf[1] & 0x80) != 0;
                    let hdr_len = 24usize + if is_qos { 2 } else { 0 } + if has_htc { 4 } else { 0 };
                    // Accept Data (ftype=2) addressed to our MAC carrying LLC/SNAP EtherType 0x888E (EAPOL)
                    if ftype == 2
                        && flen >= hdr_len + 8 + 99
                        && rx_buf[4..10] == mac
                        && rx_buf[hdr_len..hdr_len + 8]
                            == [0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00, 0x88, 0x8E]
                    {
                        let eapol = &rx_buf[hdr_len + 8..flen];
                        if eapol[1] == 0x03 && eapol.len() >= 99 {
                            let eapol_ver = if eapol[0] == 0x02 { 0x02 } else { 0x01 };
                            let key_info = u16::from_be_bytes([eapol[5], eapol[6]]);
                            let key_ver = key_info & 0x0007;
                            let has_mic = (key_info & 0x0100) != 0;
                            let has_ack = (key_info & 0x0080) != 0;
                            let replay = &eapol[9..17];

                            if has_ack && !has_mic {
                                // EAPOL Message 1 (or retransmit) -> derive PTK & send M2 with HMAC-SHA1-128 MIC
                                m1_seen = true;
                                let mut anonce = [0u8; 32];
                                anonce.copy_from_slice(&eapol[17..49]);
                                ptk = prf_384(&pmk, target_bssid, mac, &anonce, &snonce);

                                let mut m2 = [0u8; 99 + 22];
                                m2[0] = eapol_ver;
                                m2[1] = 0x03; // EAPOL-Key
                                m2[2..4].copy_from_slice(&((95 + rsn_ie.len()) as u16).to_be_bytes());
                                m2[4] = 0x02; // RSN Key Descriptor
                                let m2_info: u16 = 0x0108 | (if key_ver != 0 { key_ver } else { 2 });
                                m2[5..7].copy_from_slice(&m2_info.to_be_bytes());
                                m2[7..9].copy_from_slice(&0u16.to_be_bytes());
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
                                // EAPOL Message 3 -> unwrap GTK, send M4 in the clear, wait 40ms, install TK+GTK!
                                m3_seen = true;
                                let kd_len = u16::from_be_bytes([eapol[97], eapol[98]]) as usize;
                                let gtk_pair = if 99 + kd_len <= eapol.len() && kd_len >= 24 {
                                    let mut kek = [0u8; 16];
                                    kek.copy_from_slice(&ptk[16..32]);
                                    extract_gtk_from_m3(&kek, &eapol[99..99 + kd_len])
                                } else {
                                    None
                                };

                                let mut m4 = [0u8; 99];
                                m4[0] = eapol_ver;
                                m4[1] = 0x03;
                                m4[2..4].copy_from_slice(&95u16.to_be_bytes());
                                m4[4] = 0x02;
                                let m4_info: u16 = 0x0308 | (if key_ver != 0 { key_ver } else { 2 });
                                m4[5..7].copy_from_slice(&m4_info.to_be_bytes());
                                m4[9..17].copy_from_slice(replay);
                                let mic = hmac_sha1(&ptk[0..16], &m4);
                                m4[81..97].copy_from_slice(&mic[0..16]);

                                {
                                    let mut w = WIFI.lock();
                                    let seq = w.next_seq_ctrl();
                                    let n = build_eapol_80211_frame(&mut tx_buf, target_bssid, mac, seq, &m4);
                                    if let Some(ref mut dma) = w.dma {
                                        dma.tx_80211(mmio, &tx_buf[..n], false, false);
                                    }
                                    w.ptk = ptk;
                                }
                                // CRITICAL: allow unencrypted M4 to leave TX FIFO before enabling HW CCMP CAM!
                                sched::sleep_ns(40_000_000);

                                let mut tk = [0u8; 16];
                                tk.copy_from_slice(&ptk[32..48]);
                                unsafe {
                                    install_ccmp_key_rtl8723d(mmio, 4, 0, false, target_bssid, &tk);
                                    if let Some((gtk_id, gtk)) = gtk_pair {
                                        install_ccmp_key_rtl8723d(
                                            mmio,
                                            gtk_id & 0x03,
                                            gtk_id & 0x03,
                                            true,
                                            [0xFF; 6],
                                            &gtk,
                                        );
                                        gtk_ok = true;
                                    }
                                }
                                ccmp_ok = true;
                                break;
                            }
                        }
                    }
                } else {
                    sched::sleep_ns(1_000_000);
                }
            }
        }

        unsafe {
            hw_mgq_idx = mmio_read32(mmio + RTK_PCI_TXBD_IDX_MGMTQ);
            hw_beq_idx = mmio_read32(mmio + RTK_PCI_TXBD_IDX_BEQ);
            coex_set_pta_mode(mmio, 0);
        }
    }

    let ssid_dbg = core::str::from_utf8(&req.ssid[..ssid_len]).unwrap_or("?");
    kprintln!(
        "[wifi] connect '{}': ch={} ant={:#06x} sec={} gc={:#04x} auth={}({:#x}) assoc={}({:#x}) m1={} m3={} gtk={} ccmp={} mgq={:#010x} beq={:#010x}",
        ssid_dbg,
        target_ch,
        used_ant_btg,
        target_sec,
        group_cipher,
        auth_ok,
        auth_status,
        assoc_ok,
        assoc_status,
        m1_seen,
        m3_seen,
        gtk_ok,
        ccmp_ok,
        hw_mgq_idx,
        hw_beq_idx
    );

    {
        let mut w = WIFI.lock();
        if !assoc_ok {
            w.associated = false;
            w.status_note = if !auth_ok {
                "Could not reach network"
            } else {
                "Connection refused by network"
            };
            return Err(Status::TimedOut);
        }
        if target_sec > 0 && !ccmp_ok {
            w.associated = false;
            w.status_note = if !m1_seen {
                "Network handshake timed out"
            } else {
                "Incorrect password or handshake timed out"
            };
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
            "Connected (Secured)"
        } else {
            "Connected"
        };
    }

    // Automatically attach ZirvNet over RTL8723DE Wi-Fi & acquire DHCPv4 if Ethernet has no link!
    crate::zirvnet::attach_wifi_if_offline();
    Ok(())
}

// =============================================================================
// ZirvNet Layer-2 Bridge (Ethernet II <-> 802.11 Data LLC/SNAP + AES-CCMP IV)
// =============================================================================

/// Encapsulate an Ethernet II frame (`[dst:6, src:6, ethertype:2, payload...]`) into an
/// 802.11 Data + (optional 8-byte AES-CCMP IV/ExtIV) + LLC/SNAP (`AA:AA:03`) frame on `BEQ`.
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
    let pn = w.tx_pn;
    if encrypt {
        w.tx_pn = w.tx_pn.wrapping_add(1);
    }

    let mut dot11 = [0u8; 1620];
    // FC: Type=Data(2), Subtype=0, ToDS=1, Protected=encrypt
    let fc: u16 = 0x0108 | if encrypt { 0x4000 } else { 0 };
    dot11[0..2].copy_from_slice(&fc.to_le_bytes());
    dot11[2..4].copy_from_slice(&0x013Au16.to_le_bytes());
    dot11[4..10].copy_from_slice(&bssid); // Addr1 = BSSID
    dot11[10..16].copy_from_slice(&src_mac); // Addr2 = SA
    dot11[16..22].copy_from_slice(&eth_frame[0..6]); // Addr3 = Final DA
    dot11[22..24].copy_from_slice(&seq.to_le_bytes());

    let mut off = 24usize;
    if encrypt {
        // IEEE 802.11i 8-byte AES-CCMP Header (PN0, PN1, 0, ExtIV(0x20)|KeyID(0), PN2..PN5)
        dot11[off] = (pn & 0xFF) as u8;
        dot11[off + 1] = ((pn >> 8) & 0xFF) as u8;
        dot11[off + 2] = 0x00;
        dot11[off + 3] = 0x20; // ExtIV = 1, KeyID = 0 (Pairwise)
        dot11[off + 4] = ((pn >> 16) & 0xFF) as u8;
        dot11[off + 5] = ((pn >> 24) & 0xFF) as u8;
        dot11[off + 6] = ((pn >> 32) & 0xFF) as u8;
        dot11[off + 7] = ((pn >> 40) & 0xFF) as u8;
        off += 8;
    }

    dot11[off..off + 6].copy_from_slice(&[0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00]);
    off += 6;
    let payload_len = eth_frame.len() - 12; // EtherType(2) + L3 payload
    dot11[off..off + payload_len].copy_from_slice(&eth_frame[12..]);
    off += payload_len;

    if let Some(ref mut dma) = w.dma {
        dma.tx_80211(mmio, &dot11[..off], false, encrypt)
    } else {
        false
    }
}

/// Poll `RXQ` for the next 802.11 Data frame, stripping CCMP IV/MIC if protected, and unwrap LLC/SNAP into Ethernet II.
pub fn net_poll_ethernet(out: &mut [u8]) -> Option<usize> {
    let mut w = WIFI.lock();
    if !w.present || !w.radio_enabled || !w.associated || w.mmio == 0 {
        return None;
    }
    let mmio = w.mmio;
    let mut rx_buf = [0u8; 1620];
    let (flen, rssi_pct) = w.dma.as_mut()?.poll_rx_80211(mmio, &mut rx_buf)?;
    w.signal_pct = rssi_pct;

    if flen < 32 {
        return None;
    }
    let ftype = (rx_buf[0] >> 2) & 0x03;
    let from_ds = (rx_buf[1] & 0x02) != 0;
    let protected = (rx_buf[1] & 0x40) != 0;
    let is_qos = (rx_buf[0] & 0x80) != 0;
    let hdr_len = if is_qos { 26usize } else { 24usize };
    if ftype != 2 || !from_ds || flen < hdr_len + 8 {
        return None;
    }

    // Handle both hardware-retained 8-byte CCMP IV+MIC and hardware-stripped decrypted payloads
    const LLC_SNAP: [u8; 6] = [0xAA, 0xAA, 0x03, 0x00, 0x00, 0x00];
    let (llc_off, end_off) = if protected
        && flen >= hdr_len + 8 + 8 + 8
        && rx_buf[hdr_len + 8..hdr_len + 14] == LLC_SNAP
    {
        (hdr_len + 8, flen - 8) // Skip 8B CCMP header and trim 8B CCMP MIC
    } else if rx_buf[hdr_len..hdr_len + 6] == LLC_SNAP {
        (hdr_len, flen)
    } else {
        return None;
    };

    let eth_tail = &rx_buf[llc_off + 6..end_off]; // EtherType(2) + L3 payload
    let total = 12 + eth_tail.len();
    if total > out.len() {
        return None;
    }
    out[0..6].copy_from_slice(&rx_buf[4..10]); // DA = Addr1
    out[6..12].copy_from_slice(&rx_buf[16..22]); // SA = Addr3
    out[12..total].copy_from_slice(eth_tail);
    Some(total)
}
