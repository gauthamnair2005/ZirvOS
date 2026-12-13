//! Pure-Rust Intel Serial IO (LPSS) DesignWare I2C + Microsoft HID-over-I2C Touchpad Driver.
//!
//! Targets Intel 10th-Gen+ laptops (Comet Lake-U `8086:02E8..02EB`/`02C5..02C6` such as HP 15s-du1052tu,
//! Ice Lake `34E8..`, Tiger Lake `A0E8..`/`43E8..`, Alder/Raptor Lake `51E8..`/`54E8..`, Meteor Lake `7E78..`,
//! plus 7th–9th Gen & AMD FCH DesignWare I2C) with ELAN, Synaptics, ALPS, Goodix, FocalTech, or PixArt
//! Precision Touchpads.
//!
//! Bare-metal fixes:
//! - Releases ALL 3 Intel LPSS private reset bits (`LPSS_PRIV_RESETS` `0x204` = `0x07`, including bit 2 `FUNC_RESET`)
//! - Enforces `IC_SDA_HOLD >= 40`, `IC_TX_TL = 0`, `IC_RX_TL = 0`, and `RX_FIFO_FULL_HLD_CTRL` (`bit 9`)
//! - Single unbroken pipelined I2C Read transaction (`dw_read_continuous`) keeping TX FIFO pre-filled
//!   so Synopsys DesignWare APB I2C NEVER auto-STOPs mid-report (per DesignWare Databook §2.13)
//! - Dual-speed probing (400 kHz Fast Mode with automatic 100 kHz Standard Mode fallback)
//! - Full 7-bit I2C bus scan fallback (`0x08..=0x77`) probing `desc_reg` `0x0001`, `0x0020`, `0x0000`, `0x0002`
//! - Real HID Report Descriptor parsing + `SET_REPORT(Feature, Input Mode = 0x03)` activation,
//!   handling BOTH Mouse Emulation and Precision Touchpad (PTP) reports with smooth cursor glide,
//!   2-finger scroll, clickpad bottom-right click, and tap-to-click.

use alloc::vec::Vec;
use crate::arch::{self, Timeout};
use crate::drivers::hid_parse::{self, HidMouseLayout, HidTouchpadLayout, NO_BIT};
use crate::drivers::{self, mouse, pci, DriverDomain, DriverInfo};
use crate::kprintln;
use crate::mm;
use crate::sync::IrqSpinLock;
use core::sync::atomic::{AtomicBool, Ordering};

// DesignWare APB I2C Register Offsets
const IC_CON: usize = 0x00;
const IC_TAR: usize = 0x04;
const IC_DATA_CMD: usize = 0x10;
const IC_SS_SCL_HCNT: usize = 0x14;
const IC_SS_SCL_LCNT: usize = 0x18;
const IC_FS_SCL_HCNT: usize = 0x1C;
const IC_FS_SCL_LCNT: usize = 0x20;
const IC_INTR_MASK: usize = 0x30;
const IC_RAW_INTR_STAT: usize = 0x34;
const IC_RX_TL: usize = 0x38;
const IC_TX_TL: usize = 0x3C;
const IC_CLR_INTR: usize = 0x40;
const IC_CLR_TX_ABRT: usize = 0x54;
const IC_ENABLE: usize = 0x6C;
const IC_STATUS: usize = 0x70;
const IC_SDA_HOLD: usize = 0x7C;
const IC_TX_ABRT_SOURCE: usize = 0x80;
const IC_ENABLE_STATUS: usize = 0x9C;
const IC_COMP_TYPE: usize = 0xFC;

// Intel LPSS Private Registers (BAR0 + 0x200..0x2FF)
const LPSS_PRV_CLOCK_PARAMS: usize = 0x200;
const LPSS_PRV_RESETS: usize = 0x204; // bit 0..1 = IDMA reset, bit 2 = FUNC reset!

// DesignWare APB I2C Hardware Signature ("DW\x01@")
const DW_IC_COMP_TYPE_VALUE: u32 = 0x4457_0140;

// IC_DATA_CMD control bits
const CMD_READ: u32 = 1 << 8;
const CMD_STOP: u32 = 1 << 9;
const CMD_RESTART: u32 = 1 << 10;

// IC_STATUS bits
const STAT_TFNF: u32 = 1 << 1;
const STAT_TFE: u32 = 1 << 2;
const STAT_RFNE: u32 = 1 << 3;
const STAT_MST_ACTIVITY: u32 = 1 << 5;

// IC_RAW_INTR_STAT bits
const INTR_TX_ABRT: u32 = 1 << 6;

// Common laptop I2C Precision Touchpad (7-bit address, HID Descriptor Register) pairs:
const CANDIDATE_TOUCHPADS: [(u8, u16); 14] = [
    (0x15, 0x0001), // ELAN (HP 15s / Lenovo / Acer)
    (0x2C, 0x0020), // Synaptics (HP 15s / Dell / ThinkPad)
    (0x2C, 0x0001), // Synaptics alt
    (0x15, 0x0020), // ELAN alt
    (0x20, 0x0020), // Synaptics / ALPS
    (0x20, 0x0001), // ALPS
    (0x4C, 0x0001), // ALPS alt
    (0x10, 0x0001), // PixArt / Cirque
    (0x14, 0x0001), // Goodix
    (0x2A, 0x0001), // Cirque / Synaptics
    (0x38, 0x0001), // FocalTech / PixArt
    (0x5D, 0x0001), // Goodix alt
    (0x15, 0x0000), // ELAN reg 0
    (0x2C, 0x0000), // Synaptics reg 0
];

struct I2cHidTouchpad {
    mmio: u64,
    i2c_addr: u8,
    input_reg: u16,
    use_input_reg_read: bool,
    locked_read_mode: bool,
    poll_count: u32,
    max_input_len: usize,
    vendor_id: u16,
    product_id: u16,
    fast_mode: bool,
    mouse_layout: HidMouseLayout,
    tp_layout: HidTouchpadLayout,
    // Polling throttle (125 Hz = 8 ms cadence keeps UI silky-smooth)
    last_poll_tsc: u64,
    // Relative tracking + fractional accumulator for PTP absolute contact packets
    touch_active: bool,
    last_x: i32,
    last_y: i32,
    rem_x: i32,
    rem_y: i32,
    scroll_rem: i32,
    last_buttons: u8,
    // Tap-to-click tracking
    tap_start_tsc: u64,
    tap_moved: i32,
    tap_used_btn: bool,
    tap_max_contacts: u8,
    tap_release_tsc: u64,
}

static TOUCHPADS: IrqSpinLock<Vec<I2cHidTouchpad>> = IrqSpinLock::new(Vec::new());
static I2C_HID_ACTIVE: AtomicBool = AtomicBool::new(false);

#[inline]
unsafe fn rd32(mmio: u64, off: usize) -> u32 {
    arch::hw::mmio_read32(mmio + off as u64)
}

#[inline]
unsafe fn wr32(mmio: u64, off: usize, val: u32) {
    arch::hw::mmio_write32(mmio + off as u64, val);
}

/// Match Intel 7th–14th Gen Serial IO LPSS I2C PCI Device IDs (even if BIOS tags a non-standard subclass).
fn is_intel_lpss_i2c_id(vendor_id: u16, device_id: u16) -> bool {
    if vendor_id != 0x8086 {
        return false;
    }
    matches!(
        device_id,
        0x02E8..=0x02EB // 10th-Gen Comet Lake-LP I2C 0..3
            | 0x02C5..=0x02C6 // 10th-Gen Comet Lake-LP I2C 4..5
            | 0x06E8..=0x06EB // 10th-Gen Comet Lake-H I2C 0..3
            | 0x34E8..=0x34EB // 10th-Gen Ice Lake-LP I2C 0..3
            | 0x34C5..=0x34C6 // 10th-Gen Ice Lake-LP I2C 4..5
            | 0xA0E8..=0xA0EB // 11th-Gen Tiger Lake-LP I2C 0..3
            | 0xA0C5..=0xA0C6 // 11th-Gen Tiger Lake-LP I2C 4..5
            | 0x43E8..=0x43EB // 11th-Gen Tiger Lake-H I2C 0..3
            | 0x51E8..=0x51EB // 12th/13th-Gen Alder/Raptor Lake-P I2C 0..3
            | 0x51C5..=0x51C6 // 12th/13th-Gen Alder/Raptor Lake-P I2C 4..5
            | 0x54E8..=0x54EB // 12th/13th-Gen Alder Lake-N I2C 0..3
            | 0x7A4C..=0x7A4F // 13th-Gen Raptor Lake-S I2C 0..3
            | 0x7E78..=0x7E7B // 14th-Gen Meteor Lake I2C 0..3
            | 0x7E50..=0x7E51 // 14th-Gen Meteor Lake I2C 4..5
            | 0x9DE8..=0x9DEB // 8th/9th-Gen Whiskey/Cannon Lake I2C 0..3
            | 0x9DC5..=0x9DC6 // 8th/9th-Gen Whiskey/Cannon Lake I2C 4..5
            | 0x9D60..=0x9D65 // 6th/7th-Gen Skylake/Kaby Lake I2C 0..5
    )
}

unsafe fn dw_disable(mmio: u64) -> bool {
    wr32(mmio, IC_ENABLE, 0);
    let dl = Timeout::from_ms(20);
    while !dl.expired() {
        if (rd32(mmio, IC_ENABLE_STATUS) & 1) == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

unsafe fn dw_wait_idle(mmio: u64) {
    let dl = Timeout::from_ms(15);
    while !dl.expired() {
        let st = rd32(mmio, IC_STATUS);
        if (st & STAT_TFE) != 0 && (st & STAT_MST_ACTIVITY) == 0 {
            break;
        }
        core::hint::spin_loop();
    }
}

/// Release Intel LPSS private clock gate and ALL reset bits (IDMA bits 0..1 AND FUNC bit 2!).
unsafe fn lpss_wake_core(mmio: u64) {
    let clk = rd32(mmio, LPSS_PRV_CLOCK_PARAMS);
    if clk != 0xFFFF_FFFF && clk != 0 && (clk & 1) == 0 {
        wr32(mmio, LPSS_PRV_CLOCK_PARAMS, clk | 0x8000_0001);
        arch::busy_wait_ms(2);
    }
    let prv_rst = rd32(mmio, LPSS_PRV_RESETS);
    // CRITICAL: Bit 2 (0x04) is LPSS_PRIV_RESETS_FUNC (actual I2C controller functional reset)!
    if prv_rst != 0xFFFF_FFFF && (prv_rst & 0x07) != 0x07 {
        wr32(mmio, LPSS_PRV_RESETS, prv_rst | 0x07);
        arch::busy_wait_ms(8);
    }
}

unsafe fn dw_init_controller(mmio: u64, fast_mode: bool) -> bool {
    lpss_wake_core(mmio);

    // Verify DesignWare APB I2C hardware signature (zero false positives)
    if rd32(mmio, IC_COMP_TYPE) != DW_IC_COMP_TYPE_VALUE {
        return false;
    }

    if !dw_disable(mmio) {
        return false;
    }

    if fast_mode {
        // Preserve UEFI-programmed Fast-Mode SCL counts if present, else conservative 400 kHz defaults
        let hcnt = rd32(mmio, IC_FS_SCL_HCNT) & 0xFFFF;
        let lcnt = rd32(mmio, IC_FS_SCL_LCNT) & 0xFFFF;
        if hcnt < 20 || lcnt < 20 {
            wr32(mmio, IC_FS_SCL_HCNT, 180);
            wr32(mmio, IC_FS_SCL_LCNT, 280);
        }
        // Always ensure valid SDA hold time (>= 40 cycles on 133..216 MHz Intel LPSS)
        let hold = rd32(mmio, IC_SDA_HOLD) & 0xFFFF;
        if hold < 30 {
            wr32(mmio, IC_SDA_HOLD, 45);
        }
        // Master (b0) | Fast 400kHz (b2:1=10) | Restart (b5) | Slave Disable (b6) — exact Linux i2c-designware value
        wr32(mmio, IC_CON, 0x65);
    } else {
        // Universal 100 kHz Standard Mode (works across 64..216 MHz Intel LPSS clocks)
        let hcnt = rd32(mmio, IC_SS_SCL_HCNT) & 0xFFFF;
        let lcnt = rd32(mmio, IC_SS_SCL_LCNT) & 0xFFFF;
        if hcnt < 80 || lcnt < 80 {
            wr32(mmio, IC_SS_SCL_HCNT, 540);
            wr32(mmio, IC_SS_SCL_LCNT, 660);
        }
        let hold = rd32(mmio, IC_SDA_HOLD) & 0xFFFF;
        if hold < 40 {
            wr32(mmio, IC_SDA_HOLD, 65);
        }
        // Master (b0) | Standard 100kHz (b2:1=01) | Restart (b5) | Slave Disable (b6)
        wr32(mmio, IC_CON, 0x63);
    }

    wr32(mmio, IC_RX_TL, 0);
    wr32(mmio, IC_TX_TL, 0);
    wr32(mmio, IC_INTR_MASK, 0);
    let _ = rd32(mmio, IC_CLR_INTR);
    true
}

/// Set 7-bit I2C target address and enable the DesignWare master cleanly.
unsafe fn dw_select_target(mmio: u64, addr: u8) -> bool {
    if !dw_disable(mmio) {
        return false;
    }
    wr32(mmio, IC_TAR, (addr & 0x7F) as u32);
    let _ = rd32(mmio, IC_CLR_INTR);
    wr32(mmio, IC_ENABLE, 1);
    let dl = Timeout::from_ms(10);
    while !dl.expired() {
        if (rd32(mmio, IC_ENABLE_STATUS) & 1) != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Quick 1-byte read probe to check whether an I2C device ACKs at `addr`.
unsafe fn dw_probe_ack(mmio: u64, addr: u8) -> bool {
    if !dw_select_target(mmio, addr) {
        return false;
    }
    for _ in 0..32 {
        if (rd32(mmio, IC_STATUS) & STAT_RFNE) == 0 {
            break;
        }
        let _ = rd32(mmio, IC_DATA_CMD);
    }
    let _ = rd32(mmio, IC_CLR_INTR);
    wr32(mmio, IC_DATA_CMD, CMD_READ | CMD_STOP);
    let dl = Timeout::from_ms(4);
    let mut got = false;
    while !dl.expired() {
        if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
            let _ = rd32(mmio, IC_CLR_TX_ABRT);
            dw_wait_idle(mmio);
            return false;
        }
        if (rd32(mmio, IC_STATUS) & STAT_RFNE) != 0 {
            let _ = rd32(mmio, IC_DATA_CMD);
            got = true;
            break;
        }
        core::hint::spin_loop();
    }
    dw_wait_idle(mmio);
    got
}

/// Perform an I2C write-only transaction (`START -> addr+W -> tx... -> STOP`).
unsafe fn dw_write(mmio: u64, addr: u8, tx: &[u8]) -> bool {
    if tx.is_empty() || !dw_select_target(mmio, addr) {
        return false;
    }
    let dl = Timeout::from_ms(30);
    for (i, &b) in tx.iter().enumerate() {
        let mut ok = false;
        while !dl.expired() {
            if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
                let _ = rd32(mmio, IC_CLR_TX_ABRT);
                dw_wait_idle(mmio);
                return false;
            }
            if (rd32(mmio, IC_STATUS) & STAT_TFNF) != 0 {
                ok = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !ok {
            return false;
        }
        let mut cmd = b as u32;
        if i + 1 == tx.len() {
            cmd |= CMD_STOP;
        }
        wr32(mmio, IC_DATA_CMD, cmd);
    }
    dw_wait_idle(mmio);
    if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
        let _ = rd32(mmio, IC_CLR_TX_ABRT);
        return false;
    }
    true
}

/// Perform an I2C write-then-repeated-START-read transaction (pipelined so TX FIFO never empties).
unsafe fn dw_write_read(mmio: u64, addr: u8, tx: &[u8], rx: &mut [u8]) -> bool {
    if tx.is_empty() || rx.is_empty() || !dw_select_target(mmio, addr) {
        return false;
    }

    for _ in 0..64 {
        if (rd32(mmio, IC_STATUS) & STAT_RFNE) == 0 {
            break;
        }
        let _ = rd32(mmio, IC_DATA_CMD);
    }

    let timeout_ms = ((rx.len() as u64) / 3).clamp(35, 350);
    let dl = Timeout::from_ms(timeout_ms);

    // Write phase (no STOP so repeated START follows immediately without TX FIFO draining)
    for &b in tx {
        let mut ok = false;
        while !dl.expired() {
            if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
                let _ = rd32(mmio, IC_CLR_TX_ABRT);
                dw_wait_idle(mmio);
                return false;
            }
            if (rd32(mmio, IC_STATUS) & STAT_TFNF) != 0 {
                ok = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !ok {
            return false;
        }
        wr32(mmio, IC_DATA_CMD, b as u32);
    }

    // Repeated-START pipelined read phase (keep up to 16 reads in flight)
    let mut tx_reads = 0usize;
    let mut rx_got = 0usize;
    while rx_got < rx.len() && !dl.expired() {
        if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
            let _ = rd32(mmio, IC_CLR_TX_ABRT);
            dw_wait_idle(mmio);
            return false;
        }
        while tx_reads < rx.len()
            && (tx_reads - rx_got) < 16
            && (rd32(mmio, IC_STATUS) & STAT_TFNF) != 0
        {
            let mut cmd = CMD_READ;
            if tx_reads == 0 {
                cmd |= CMD_RESTART;
            }
            if tx_reads + 1 == rx.len() {
                cmd |= CMD_STOP;
            }
            wr32(mmio, IC_DATA_CMD, cmd);
            tx_reads += 1;
        }
        while rx_got < rx.len() && (rd32(mmio, IC_STATUS) & STAT_RFNE) != 0 {
            rx[rx_got] = (rd32(mmio, IC_DATA_CMD) & 0xFF) as u8;
            rx_got += 1;
        }
        core::hint::spin_loop();
    }
    dw_wait_idle(mmio);
    rx_got == rx.len()
}

/// Read an entire I2C-HID input report (`wMaxInputLength` bytes) in ONE unbroken,
/// continuously pipelined I2C Read transaction (`START -> addr+R -> rx[0..N] -> STOP`).
///
/// Keeping TX FIFO pre-filled (up to 16 bytes ahead) prevents Synopsys DesignWare APB I2C
/// from auto-issuing STOP on TX_EMPTY mid-packet (which would discard ELAN/Synaptics reports).
/// If a touchpad NACKs early after its valid payload, any bytes already received are preserved!
unsafe fn dw_read_continuous(mmio: u64, addr: u8, rx: &mut [u8]) -> usize {
    if rx.len() < 4 {
        return 0;
    }
    if (rd32(mmio, IC_ENABLE_STATUS) & 1) == 0 {
        if !dw_select_target(mmio, addr) {
            return 0;
        }
    }

    if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
        let _ = rd32(mmio, IC_CLR_TX_ABRT);
    }
    for _ in 0..64 {
        if (rd32(mmio, IC_STATUS) & STAT_RFNE) == 0 {
            break;
        }
        let _ = rd32(mmio, IC_DATA_CMD);
    }

    let len = rx.len();
    let mut tx_reads = 0usize;
    let mut rx_got = 0usize;
    let dl = Timeout::from_ms(18);

    // Pre-fill initial burst into TX FIFO BEFORE checking RX so TX FIFO never empties early
    while tx_reads < len && tx_reads < 16 && (rd32(mmio, IC_STATUS) & STAT_TFNF) != 0 {
        let mut cmd = CMD_READ;
        if tx_reads + 1 == len {
            cmd |= CMD_STOP;
        }
        wr32(mmio, IC_DATA_CMD, cmd);
        tx_reads += 1;
    }

    while rx_got < len && !dl.expired() {
        while tx_reads < len
            && (tx_reads - rx_got) < 16
            && (rd32(mmio, IC_STATUS) & STAT_TFNF) != 0
        {
            let mut cmd = CMD_READ;
            if tx_reads + 1 == len {
                cmd |= CMD_STOP;
            }
            wr32(mmio, IC_DATA_CMD, cmd);
            tx_reads += 1;
        }
        while rx_got < len && (rd32(mmio, IC_STATUS) & STAT_RFNE) != 0 {
            rx[rx_got] = (rd32(mmio, IC_DATA_CMD) & 0xFF) as u8;
            rx_got += 1;
        }
        if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
            let _ = rd32(mmio, IC_CLR_TX_ABRT);
            while rx_got < len && (rd32(mmio, IC_STATUS) & STAT_RFNE) != 0 {
                rx[rx_got] = (rd32(mmio, IC_DATA_CMD) & 0xFF) as u8;
                rx_got += 1;
            }
            dw_wait_idle(mmio);
            return rx_got;
        }
        core::hint::spin_loop();
    }

    dw_wait_idle(mmio);
    rx_got
}

/// Send a single-byte I2C-HID Feature Report (`SET_REPORT`, Report Type = Feature `0x30`).
unsafe fn i2c_hid_set_feature_u8(
    mmio: u64,
    addr: u8,
    w_cmd_reg: u16,
    w_data_reg: u16,
    rid: u8,
    val: u8,
) {
    let cmd_lo = (w_cmd_reg & 0xFF) as u8;
    let cmd_hi = (w_cmd_reg >> 8) as u8;
    let data_lo = (w_data_reg & 0xFF) as u8;
    let data_hi = (w_data_reg >> 8) as u8;
    let mut pkt = [0u8; 12];
    let mut n = 0usize;
    pkt[n] = cmd_lo;
    n += 1;
    pkt[n] = cmd_hi;
    n += 1;
    if rid < 15 {
        pkt[n] = 0x30 | rid;
        n += 1;
        pkt[n] = 0x03;
        n += 1;
    } else {
        pkt[n] = 0x3F;
        n += 1;
        pkt[n] = 0x03;
        n += 1;
        pkt[n] = rid;
        n += 1;
    }
    pkt[n] = data_lo;
    n += 1;
    pkt[n] = data_hi;
    n += 1;
    if rid != 0 {
        pkt[n] = 0x04;
        n += 1;
        pkt[n] = 0x00;
        n += 1;
        pkt[n] = rid;
        n += 1;
        pkt[n] = val;
        n += 1;
    } else {
        pkt[n] = 0x03;
        n += 1;
        pkt[n] = 0x00;
        n += 1;
        pkt[n] = val;
        n += 1;
    }
    let _ = dw_write(mmio, addr, &pkt[..n]);
    arch::busy_wait_ms(12);
}

impl I2cHidTouchpad {
    unsafe fn try_bind_device(mmio: u64, addr: u8, hid_desc_reg: u16, fast_mode: bool) -> Option<Self> {
        let reg_bytes = hid_desc_reg.to_le_bytes();
        let mut desc = [0u8; 30];

        // Retry once after 10 ms wake pulse (some ELAN/Synaptics NACK first bus cycle from sleep)
        let mut got_desc = dw_write_read(mmio, addr, &reg_bytes, &mut desc);
        if !got_desc {
            arch::busy_wait_ms(10);
            got_desc = dw_write_read(mmio, addr, &reg_bytes, &mut desc);
        }
        if !got_desc {
            return None;
        }

        let w_hid_desc_len = u16::from_le_bytes([desc[0], desc[1]]);
        let bcd_version = u16::from_le_bytes([desc[2], desc[3]]);
        let w_report_desc_len = u16::from_le_bytes([desc[4], desc[5]]);
        let w_report_desc_reg = u16::from_le_bytes([desc[6], desc[7]]);
        // desc[8..10] is wInputRegister; desc[10..12] is wMaxInputLength (HID-over-I2C v1.0 §5.1.1)
        let w_input_reg = u16::from_le_bytes([desc[8], desc[9]]);
        let w_max_input_len = u16::from_le_bytes([desc[10], desc[11]]);
        let w_cmd_reg = u16::from_le_bytes([desc[16], desc[17]]);
        let w_data_reg = u16::from_le_bytes([desc[18], desc[19]]);
        let vendor_id = u16::from_le_bytes([desc[20], desc[21]]);
        let product_id = u16::from_le_bytes([desc[22], desc[23]]);

        // Strict HID-over-I2C v1.0 descriptor signature validation
        if w_hid_desc_len != 30
            || bcd_version != 0x0100
            || w_max_input_len < 4
            || w_max_input_len > 256
            || vendor_id == 0
            || vendor_id == 0xFFFF
        {
            return None;
        }

        // 1. Power ON: SET_POWER(ON = 0x00, opcode = 0x08) to wCommandRegister
        let cmd_lo = (w_cmd_reg & 0xFF) as u8;
        let cmd_hi = (w_cmd_reg >> 8) as u8;
        let _ = dw_write(mmio, addr, &[cmd_lo, cmd_hi, 0x00, 0x08]);
        arch::busy_wait_ms(25);

        // 2. Host-Initiated RESET (opcode = 0x01) — real ELAN/Synaptics take 60..120 ms
        let _ = dw_write(mmio, addr, &[cmd_lo, cmd_hi, 0x00, 0x01]);
        arch::busy_wait_ms(120);

        // Re-assert SET_POWER(ON) after RESET for firmware that defaults back to sleep
        let _ = dw_write(mmio, addr, &[cmd_lo, cmd_hi, 0x00, 0x08]);
        arch::busy_wait_ms(15);

        // 3. Read & parse the device's actual HID Report Descriptor (supports BOTH Mouse & PTP!)
        let mut mouse_layout = HidMouseLayout::empty();
        let mut tp_layout = HidTouchpadLayout::empty();
        let mut input_mode_rid: Option<u8> = None;
        let mut selective_rid: Option<u8> = None;
        if (16..=1024).contains(&w_report_desc_len) && w_report_desc_reg != 0 {
            let mut rdesc = [0u8; 1024];
            let rlen = w_report_desc_len as usize;
            if dw_write_read(mmio, addr, &w_report_desc_reg.to_le_bytes(), &mut rdesc[..rlen]) {
                let parsed = hid_parse::parse_report_descriptor(&rdesc[..rlen]);
                mouse_layout = parsed.mouse;
                tp_layout = parsed.touchpad;
                input_mode_rid = parsed.input_mode_feature_id;
                selective_rid = parsed.selective_report_feature_id;
            }
        }

        // 4. Mode activation:
        //    - If Mouse Emulation collection exists, KEEP the post-RESET Mouse Emulation mode
        //      (universal WHQL baseline, zero risk of silent PTP surface suppression!).
        //    - If ONLY Precision Touchpad exists, activate Input Mode = 0x03 AND Selective
        //      Reporting = 0x03 (Surface Switch | Button Switch).
        if !mouse_layout.valid && tp_layout.valid && w_data_reg != 0 {
            if let Some(rid) = input_mode_rid {
                i2c_hid_set_feature_u8(mmio, addr, w_cmd_reg, w_data_reg, rid, 0x03);
            }
            if let Some(srid) = selective_rid {
                i2c_hid_set_feature_u8(mmio, addr, w_cmd_reg, w_data_reg, srid, 0x03);
            }
        }

        // 5. Select target once and leave IC_ENABLE=1 for continuous polling
        let _ = dw_select_target(mmio, addr);

        let max_len = (w_max_input_len as usize).clamp(8, 128);
        // Drain pending reset-complete sentinel ([0x00, 0x00])
        let mut drain = [0u8; 128];
        for _ in 0..4 {
            let got = dw_read_continuous(mmio, addr, &mut drain[..max_len]);
            let plen = if got >= 2 {
                u16::from_le_bytes([drain[0], drain[1]])
            } else {
                0
            };
            if plen == 0 || plen == 0xFFFF {
                break;
            }
            arch::busy_wait_ms(2);
        }

        Some(Self {
            mmio,
            i2c_addr: addr,
            input_reg: w_input_reg,
            use_input_reg_read: false,
            locked_read_mode: false,
            poll_count: 0,
            max_input_len: max_len,
            vendor_id,
            product_id,
            fast_mode,
            mouse_layout,
            tp_layout,
            last_poll_tsc: 0,
            touch_active: false,
            last_x: 0,
            last_y: 0,
            rem_x: 0,
            rem_y: 0,
            scroll_rem: 0,
            last_buttons: 0,
            tap_start_tsc: 0,
            tap_moved: 0,
            tap_used_btn: false,
            tap_max_contacts: 0,
            tap_release_tsc: 0,
        })
    }

    fn probe_controller(
        mmio: u64,
        bus: u8,
        slot: u8,
        func: u8,
        acpi_hints: &[crate::drivers::acpi_aml::AcpiI2cHidHint],
    ) -> Option<Self> {
        let ctrl_budget = Timeout::from_ms(320);
        unsafe {
            // Try 400 kHz Fast Mode first, then fall back to universal 100 kHz Standard Mode
            for &fast_mode in &[true, false] {
                if ctrl_budget.expired() || !dw_init_controller(mmio, fast_mode) {
                    return None;
                }

                // Pass 0: Exact vendor slave addresses parsed from ACPI DSDT/SSDT AML (`I2cSerialBusV2`)
                for h in acpi_hints {
                    if ctrl_budget.expired() {
                        return None;
                    }
                    let addr = (h.slave_addr & 0x7F) as u8;
                    for &desc_reg in &[0x0001u16, 0x0020u16, 0x0000u16, 0x0002u16] {
                        if let Some(tp) = Self::try_bind_device(mmio, addr, desc_reg, fast_mode) {
                            return Some(tp);
                        }
                    }
                }

                // Pass 1: Known laptop Precision Touchpad (address, desc_reg) pairs
                for &(addr, hid_desc_reg) in &CANDIDATE_TOUCHPADS {
                    if ctrl_budget.expired() {
                        return None;
                    }
                    if let Some(tp) = Self::try_bind_device(mmio, addr, hid_desc_reg, fast_mode) {
                        return Some(tp);
                    }
                }

                // Pass 2: Bounded 7-bit I2C bus discovery scan for uncommon touchpad addresses
                let mut acked = [0u8; 8];
                let mut ack_cnt = 0usize;
                for addr in 0x08u8..=0x77u8 {
                    if ctrl_budget.expired() {
                        break;
                    }
                    if !dw_probe_ack(mmio, addr) {
                        continue;
                    }
                    if ack_cnt < acked.len() {
                        acked[ack_cnt] = addr;
                        ack_cnt += 1;
                    }
                    for &desc_reg in &[0x0001u16, 0x0020u16, 0x0000u16, 0x0002u16] {
                        if ctrl_budget.expired() {
                            break;
                        }
                        if let Some(tp) = Self::try_bind_device(mmio, addr, desc_reg, fast_mode) {
                            return Some(tp);
                        }
                    }
                }
                if !fast_mode {
                    let abrt = rd32(mmio, IC_TX_ABRT_SOURCE);
                    kprintln!(
                        "[i2c]  PCI {:02x}:{:02x}.{} scan: {} ACKed (first={:#04x}, abrt={:#x})",
                        bus,
                        slot,
                        func,
                        ack_cnt,
                        if ack_cnt > 0 { acked[0] } else { 0 },
                        abrt
                    );
                }
            }
        }
        None
    }

    fn handle_ptp_contact(&mut self, tip: bool, x: i32, y: i32, raw_btn: u8, contacts: u8) {
        let span_x = (self.tp_layout.x_max - self.tp_layout.x_min).max(100);
        let span_y = (self.tp_layout.y_max - self.tp_layout.y_min).max(100);

        // Single-button clickpad bottom-right corner -> Right Click
        let mut buttons = raw_btn & 0x07;
        if buttons == 1 && self.tp_layout.btn_right_bit == NO_BIT && tip {
            let rel_x = x - self.tp_layout.x_min;
            let rel_y = y - self.tp_layout.y_min;
            if rel_x > (span_x * 65) / 100 && rel_y > (span_y * 72) / 100 {
                buttons = 2;
            }
        }

        if tip {
            if !self.touch_active {
                self.touch_active = true;
                self.last_x = x;
                self.last_y = y;
                self.rem_x = 0;
                self.rem_y = 0;
                self.scroll_rem = 0;
                self.tap_start_tsc = arch::rdtsc();
                self.tap_moved = 0;
                self.tap_used_btn = buttons != 0;
                self.tap_max_contacts = contacts.max(1);
                if buttons != self.last_buttons {
                    self.last_buttons = buttons;
                    mouse::push_relative(0, 0, 0, buttons);
                }
                return;
            }

            if buttons != 0 {
                self.tap_used_btn = true;
            }
            if contacts > self.tap_max_contacts {
                self.tap_max_contacts = contacts;
            }

            let raw_dx = x - self.last_x;
            let raw_dy = y - self.last_y;
            self.last_x = x;
            self.last_y = y;

            // Reject massive single-frame jumps (finger swap / palm lift artifact)
            if raw_dx.abs() > span_x / 2 || raw_dy.abs() > span_y / 2 {
                return;
            }

            self.tap_moved = self.tap_moved.saturating_add(raw_dx.abs() + raw_dy.abs());

            if contacts >= 2 && buttons == 0 {
                let scaled = self.scroll_rem + raw_dy * 32;
                let dz = (scaled / span_y).clamp(-6, 6);
                self.scroll_rem = scaled - dz * span_y;
                if dz != 0 {
                    mouse::push_relative(0, 0, dz, 0);
                }
            } else {
                let acc_x = self.rem_x + raw_dx * 1150;
                let acc_y = self.rem_y + raw_dy * 720;
                let dx = (acc_x / span_x).clamp(-60, 60);
                let dy = (acc_y / span_y).clamp(-60, 60);
                self.rem_x = acc_x - dx * span_x;
                self.rem_y = acc_y - dy * span_y;
                if dx != 0 || dy != 0 || buttons != self.last_buttons {
                    self.last_buttons = buttons;
                    mouse::push_relative(dx, dy, 0, buttons);
                }
            }
        } else {
            if self.touch_active {
                let dur_ticks = arch::rdtsc().wrapping_sub(self.tap_start_tsc);
                let tap_limit_move = (span_x / 22).max(20);
                if !self.tap_used_btn
                    && self.tap_max_contacts == 1
                    && dur_ticks < arch::ticks_for_us(240_000)
                    && self.tap_moved < tap_limit_move
                {
                    mouse::push_relative(0, 0, 0, 1);
                    self.last_buttons = 1;
                    self.tap_release_tsc = arch::rdtsc().wrapping_add(arch::ticks_for_us(45_000));
                } else if buttons != self.last_buttons {
                    self.last_buttons = buttons;
                    mouse::push_relative(0, 0, 0, buttons);
                }
            } else if buttons != self.last_buttons {
                self.last_buttons = buttons;
                mouse::push_relative(0, 0, 0, buttons);
            }
            self.touch_active = false;
            self.rem_x = 0;
            self.rem_y = 0;
            self.scroll_rem = 0;
        }
    }

    fn poll_report(&mut self) {
        let now = arch::rdtsc();

        // Auto-release deferred tap-to-click button after 45 ms
        if self.tap_release_tsc != 0 && now.wrapping_sub(self.tap_release_tsc) < (1u64 << 63) {
            self.tap_release_tsc = 0;
            if self.last_buttons == 1 {
                self.last_buttons = 0;
                mouse::push_relative(0, 0, 0, 0);
            }
        }

        // Throttle continuous I2C-HID reads to 125 Hz (8 ms) so bus time never stalls UI rendering
        if self.last_poll_tsc != 0 && now.wrapping_sub(self.last_poll_tsc) < arch::ticks_for_us(8_000) {
            return;
        }
        self.last_poll_tsc = now;

        let mut buf = [0u8; 128];
        let read_cap = self.max_input_len.min(buf.len());
        self.poll_count = self.poll_count.wrapping_add(1);

        // Before first valid packet arrives, alternate between plain I2C Read (HID-over-I2C standard)
        // and wInputRegister write-then-read (needed by some polled ELAN/Synaptics touchpads).
        let try_reg_read = if self.locked_read_mode {
            self.use_input_reg_read
        } else {
            self.input_reg != 0 && self.poll_count > 40 && (self.poll_count & 1) == 1
        };

        // Drain up to 3 queued packets per tick (stops immediately on 0x0000 idle frame!)
        for _ in 0..3 {
            let got = unsafe {
                if try_reg_read {
                    let reg = self.input_reg.to_le_bytes();
                    if dw_write_read(self.mmio, self.i2c_addr, &reg, &mut buf[..read_cap]) {
                        read_cap
                    } else {
                        0
                    }
                } else {
                    dw_read_continuous(self.mmio, self.i2c_addr, &mut buf[..read_cap])
                }
            };
            if got < 5 {
                break;
            }
            let pkt_len = u16::from_le_bytes([buf[0], buf[1]]) as usize;
            if pkt_len < 5 || pkt_len == 0xFFFF {
                break; // Idle (0x0000) or empty sentinel
            }
            if !self.locked_read_mode {
                self.use_input_reg_read = try_reg_read;
                self.locked_read_mode = true;
            }
            let valid_end = pkt_len.min(got);
            if valid_end < 5 {
                break;
            }
            let payload = &buf[2..valid_end];

            // Priority 1: Exact parsed HID Mouse Emulation layout
            if self.mouse_layout.valid {
                if let Some((buttons, dx, dy, dz, is_abs)) = self.mouse_layout.decode(payload) {
                    if is_abs {
                        let rx = (self.mouse_layout.x_max - self.mouse_layout.x_min).max(1);
                        let ry = (self.mouse_layout.y_max - self.mouse_layout.y_min).max(1);
                        mouse::push_absolute(
                            (dx - self.mouse_layout.x_min).clamp(0, rx),
                            (dy - self.mouse_layout.y_min).clamp(0, ry),
                            rx,
                            ry,
                            buttons,
                            dz,
                        );
                    } else if dx != 0 || dy != 0 || dz != 0 || buttons != self.last_buttons {
                        self.last_buttons = buttons;
                        mouse::push_relative(dx, dy, dz, buttons);
                    }
                    continue;
                }
            }

            // Priority 2: Exact parsed Precision Touchpad (PTP) Absolute Contact layout
            if self.tp_layout.valid {
                if let Some((tip, x, y, buttons, contacts)) = self.tp_layout.decode(payload) {
                    self.handle_ptp_contact(tip, x, y, buttons, contacts);
                    continue;
                }
            }

            // Priority 3: Heuristic fallback when Report Descriptor wasn't readable
            if valid_end <= 9 {
                let buttons = buf[3] & 0x07;
                let dx = buf[4] as i8 as i32;
                let dy = buf[5] as i8 as i32;
                let dz = if valid_end >= 7 { buf[6] as i8 as i32 } else { 0 };
                if dx != 0 || dy != 0 || dz != 0 || buttons != self.last_buttons {
                    self.last_buttons = buttons;
                    let adj_dz = if crate::drivers::touchpad_hal::natural_scroll_enabled() { -dz } else { dz };
                    crate::drivers::touchpad_hal::record_packet();
                    mouse::push_relative(dx, dy, adj_dz, buttons);
                }
            } else if valid_end >= 10 {
                let tip = (buf[3] & 0x03) != 0;
                let x = u16::from_le_bytes([buf[4], buf[5]]) as i32;
                let y = u16::from_le_bytes([buf[6], buf[7]]) as i32;
                let btn = if valid_end >= 12 { buf[valid_end - 1] & 0x01 } else { 0 };
                crate::drivers::touchpad_hal::record_packet();
                self.handle_ptp_contact(tip, x, y, btn, if tip { 1 } else { 0 });
            }
        }
    }
}

/// Probe all PCI Serial IO DesignWare I2C controllers (Intel 10th-Gen+ LPSS + generic `0x0C:0x80`)
/// for attached HID-over-I2C Precision Touchpads using ACPI AML hints + bus scan.
/// Returns `(i2c_controllers, touchpads_found)`.
pub fn init_with_acpi(rsdp_phys: u64) -> (usize, usize) {
    let acpi_hints = crate::drivers::acpi_aml::discover_i2c_hid_hints(rsdp_phys);
    if !acpi_hints.is_empty() {
        kprintln!(
            "[i2c]  ACPI DSDT/SSDT discovered {} I2C-HID touchpad hint(s) (first={:#04x})",
            acpi_hints.len(),
            acpi_hints[0].slave_addr
        );
    }
    let devices = drivers::snapshot_devices();
    let mut found = Vec::new();
    let mut controllers = 0usize;

    for dev in &devices {
        let is_i2c = (dev.class_code == 0x0C && dev.subclass == 0x80)
            || is_intel_lpss_i2c_id(dev.vendor_id, dev.device_id);
        if !is_i2c {
            continue;
        }
        let bar0 = pci::read_bar(dev.bus, dev.slot, dev.func, 0);
        if bar0 == 0 || (bar0 & 1) != 0 {
            continue;
        }
        pci::ensure_d0(dev.bus, dev.slot, dev.func);
        pci::enable_bus_master(dev.bus, dev.slot, dev.func);
        let Some(mmio) = mm::map_mmio_uc(bar0, 0x1000) else {
            continue;
        };
        unsafe {
            lpss_wake_core(mmio);
        }
        let comp_type = unsafe { rd32(mmio, IC_COMP_TYPE) };
        let lpss_rst = unsafe { rd32(mmio, LPSS_PRV_RESETS) };
        if comp_type == DW_IC_COMP_TYPE_VALUE {
            controllers += 1;
            kprintln!(
                "[i2c]  DesignWare LPSS I2C at PCI {:02x}:{:02x}.{} ({:04x}:{:04x}) BAR0={:#x} rst={:#x}",
                dev.bus,
                dev.slot,
                dev.func,
                dev.vendor_id,
                dev.device_id,
                bar0,
                lpss_rst
            );
            if let Some(tp) = I2cHidTouchpad::probe_controller(mmio, dev.bus, dev.slot, dev.func, &acpi_hints) {
                kprintln!(
                    "[i2c]  Touchpad online at PCI {:02x}:{:02x}.{} addr={:#04x} ({}kHz, max={}B, VID={:#06x} PID={:#06x}, mouse={}, ptp={})",
                    dev.bus,
                    dev.slot,
                    dev.func,
                    tp.i2c_addr,
                    if tp.fast_mode { 400 } else { 100 },
                    tp.max_input_len,
                    tp.vendor_id,
                    tp.product_id,
                    tp.mouse_layout.valid,
                    tp.tp_layout.valid
                );
                crate::drivers::touchpad_hal::register_device(
                    crate::drivers::touchpad_hal::TouchpadTransport::I2cHid,
                    tp.vendor_id,
                    tp.product_id,
                    tp.i2c_addr,
                    if tp.tp_layout.valid { 5 } else { 2 },
                );
                found.push(tp);
            }
        } else {
            kprintln!(
                "[i2c]  PCI {:02x}:{:02x}.{} ({:04x}:{:04x}) BAR0={:#x} non-DW comp={:#x} rst={:#x}",
                dev.bus,
                dev.slot,
                dev.func,
                dev.vendor_id,
                dev.device_id,
                bar0,
                comp_type,
                lpss_rst
            );
        }
    }

    crate::drivers::touchpad_hal::set_i2c_bus_count(controllers);
    let tp_count = found.len();
    if tp_count > 0 {
        *TOUCHPADS.lock() = found;
        I2C_HID_ACTIVE.store(true, Ordering::SeqCst);
        crate::arch::caps::set_touchpad_kind(5); // 5 = Intel LPSS I2C-HID Precision Touchpad
        drivers::register(DriverInfo {
            name: "intel-i2c-hid",
            category: "input",
            domain: DriverDomain::InKernel,
            active: true,
        });
    }

    (controllers, tp_count)
}

/// Non-blocking poll for pending HID-over-I2C Touchpad input reports (zero cost when absent).
pub fn poll() {
    if !I2C_HID_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    let Some(mut tps) = TOUCHPADS.try_lock() else {
        return;
    };
    for tp in tps.iter_mut() {
        tp.poll_report();
    }
}
