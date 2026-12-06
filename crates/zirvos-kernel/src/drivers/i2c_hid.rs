//! Pure-Rust Intel Serial IO (LPSS) DesignWare I2C + Microsoft HID-over-I2C Touchpad Driver.
//!
//! Targets modern Intel laptops (7th–14th Gen, including HP 15s-du1052tu 10th-Gen Comet Lake-U
//! `PCI 00:15.0`/`00:15.1` `8086:02E8..02EB`) whose Precision Touchpads (ELAN / Synaptics / ALPS)
//! connect via Intel LPSS DesignWare APB I2C (`0x0C:0x80`) rather than legacy PS/2 AUX.
//!
//! Strictly validates `IC_COMP_TYPE == 0x4457_0140` (DesignWare magic) and the 30-byte
//! HID-over-I2C v1.0 descriptor (`wHIDDescLength == 30`, `bcdVersion == 0x0100`) before issuing
//! any touchpad commands, with bounded timeouts on every bus cycle.

use alloc::vec::Vec;
use crate::drivers::{self, mouse, pci, DriverDomain, DriverInfo};
use crate::mm;
use crate::sync::IrqSpinLock;
use core::sync::atomic::{AtomicBool, Ordering};

// DesignWare APB I2C Register Offsets
const IC_CON: usize = 0x00;
const IC_TAR: usize = 0x04;
const IC_DATA_CMD: usize = 0x10;
const IC_FS_SCL_HCNT: usize = 0x1C;
const IC_FS_SCL_LCNT: usize = 0x20;
const IC_INTR_MASK: usize = 0x30;
const IC_RAW_INTR_STAT: usize = 0x34;
const IC_CLR_INTR: usize = 0x40;
const IC_CLR_TX_ABRT: usize = 0x54;
const IC_ENABLE: usize = 0x6C;
const IC_STATUS: usize = 0x70;
const IC_SDA_HOLD: usize = 0x7C;
const IC_ENABLE_STATUS: usize = 0x9C;
const IC_COMP_TYPE: usize = 0xFC;

// Intel LPSS Private Register (Reset Control)
const LPSS_PRV_RESETS: usize = 0x204;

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
// ELAN (HP 15s / Lenovo / Acer) = 0x15 @ 0x0001; Synaptics = 0x2C @ 0x0020 / 0x0001; ALPS = 0x20/0x4C.
const CANDIDATE_TOUCHPADS: [(u8, u16); 7] = [
    (0x15, 0x0001),
    (0x2C, 0x0020),
    (0x2C, 0x0001),
    (0x20, 0x0020),
    (0x20, 0x0001),
    (0x15, 0x0020),
    (0x4C, 0x0001),
];

struct I2cHidTouchpad {
    mmio: u64,
    i2c_addr: u8,
    max_input_len: usize,
    vendor_id: u16,
    product_id: u16,
    // Relative tracking state for PTP absolute contact packets
    touch_active: bool,
    last_x: i32,
    last_y: i32,
}

static TOUCHPADS: IrqSpinLock<Vec<I2cHidTouchpad>> = IrqSpinLock::new(Vec::new());
static I2C_HID_ACTIVE: AtomicBool = AtomicBool::new(false);

#[inline]
unsafe fn rd32(mmio: u64, off: usize) -> u32 {
    core::ptr::read_volatile((mmio + off as u64) as *const u32)
}

#[inline]
unsafe fn wr32(mmio: u64, off: usize, val: u32) {
    core::ptr::write_volatile((mmio + off as u64) as *mut u32, val);
}

#[inline]
fn spin_delay(iters: u32) {
    for _ in 0..iters {
        core::hint::spin_loop();
    }
}

/// Wake a PCI function out of D3hot into D0 via its PCI Power Management Capability (Cap ID 0x01).
fn ensure_pci_d0(bus: u8, slot: u8, func: u8) {
    let status = (pci::pci_read32(bus, slot, func, 0x04) >> 16) as u16;
    if (status & (1 << 4)) == 0 {
        return; // No capabilities list
    }
    let mut cap = (pci::pci_read32(bus, slot, func, 0x34) & 0xFC) as u8;
    for _ in 0..32 {
        if cap == 0 || cap < 0x40 {
            break;
        }
        let hdr = pci::pci_read32(bus, slot, func, cap);
        let cap_id = (hdr & 0xFF) as u8;
        let next = ((hdr >> 8) & 0xFC) as u8;
        if cap_id == 0x01 {
            let pmcsr = pci::pci_read32(bus, slot, func, cap + 4);
            if (pmcsr & 0x03) != 0 {
                pci::pci_write32(bus, slot, func, cap + 4, pmcsr & !0x03);
                spin_delay(100_000);
            }
            break;
        }
        cap = next;
    }
}

unsafe fn dw_disable(mmio: u64) -> bool {
    wr32(mmio, IC_ENABLE, 0);
    for _ in 0..20_000 {
        if (rd32(mmio, IC_ENABLE_STATUS) & 1) == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

unsafe fn dw_wait_idle(mmio: u64) {
    for _ in 0..30_000 {
        let st = rd32(mmio, IC_STATUS);
        if (st & STAT_TFE) != 0 && (st & STAT_MST_ACTIVITY) == 0 {
            break;
        }
        core::hint::spin_loop();
    }
}

unsafe fn dw_init_controller(mmio: u64) -> bool {
    // 1. Release Intel LPSS private controller + IDMA reset bits if held in reset
    let prv_rst = rd32(mmio, LPSS_PRV_RESETS);
    if prv_rst != 0xFFFF_FFFF && (prv_rst & 0x03) != 0x03 {
        wr32(mmio, LPSS_PRV_RESETS, prv_rst | 0x07);
        spin_delay(50_000);
    }

    // 2. Verify DesignWare APB I2C hardware signature (zero false positives!)
    if rd32(mmio, IC_COMP_TYPE) != DW_IC_COMP_TYPE_VALUE {
        return false;
    }

    if !dw_disable(mmio) {
        return false;
    }

    // 3. Preserve UEFI-programmed Fast-Mode SCL counts if present, else use safe 400 kHz defaults
    let hcnt = rd32(mmio, IC_FS_SCL_HCNT) & 0xFFFF;
    let lcnt = rd32(mmio, IC_FS_SCL_LCNT) & 0xFFFF;
    if hcnt == 0 || lcnt == 0 {
        wr32(mmio, IC_FS_SCL_HCNT, 130);
        wr32(mmio, IC_FS_SCL_LCNT, 200);
        wr32(mmio, IC_SDA_HOLD, 30);
    }

    // Master Mode (bit 0) | Fast Mode 400 kHz (bits 2:1 = 10) | Restart Enable (bit 5) | Slave Disable (bit 6)
    wr32(mmio, IC_CON, 0x65);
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
    for _ in 0..10_000 {
        if (rd32(mmio, IC_ENABLE_STATUS) & 1) != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Perform an I2C write-only transaction (`START -> addr+W -> tx... -> STOP`).
unsafe fn dw_write(mmio: u64, addr: u8, tx: &[u8]) -> bool {
    if tx.is_empty() || !dw_select_target(mmio, addr) {
        return false;
    }
    for (i, &b) in tx.iter().enumerate() {
        let mut ok = false;
        for _ in 0..40_000 {
            if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
                let _ = rd32(mmio, IC_CLR_TX_ABRT);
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

/// Perform an I2C write-then-repeated-START-read transaction.
unsafe fn dw_write_read(mmio: u64, addr: u8, tx: &[u8], rx: &mut [u8]) -> bool {
    if tx.is_empty() || rx.is_empty() || !dw_select_target(mmio, addr) {
        return false;
    }

    // Drain any stale RX FIFO bytes
    for _ in 0..64 {
        if (rd32(mmio, IC_STATUS) & STAT_RFNE) == 0 {
            break;
        }
        let _ = rd32(mmio, IC_DATA_CMD);
    }

    // Write phase (no STOP so repeated START follows cleanly)
    for &b in tx {
        let mut ok = false;
        for _ in 0..40_000 {
            if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
                let _ = rd32(mmio, IC_CLR_TX_ABRT);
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

    // Repeated-START read phase
    let mut tx_reads = 0usize;
    let mut rx_got = 0usize;
    let mut guard = 0u32;
    while rx_got < rx.len() && guard < 200_000 {
        guard += 1;
        if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
            let _ = rd32(mmio, IC_CLR_TX_ABRT);
            return false;
        }
        while tx_reads < rx.len() && (tx_reads - rx_got) < 8 && (rd32(mmio, IC_STATUS) & STAT_TFNF) != 0 {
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
    rx_got == rx.len()
}

/// Perform a plain I2C read transaction (`START -> addr+R -> rx... -> STOP`) for HID input reports.
unsafe fn dw_read(mmio: u64, addr: u8, rx: &mut [u8]) -> bool {
    if rx.is_empty() || !dw_select_target(mmio, addr) {
        return false;
    }
    for _ in 0..64 {
        if (rd32(mmio, IC_STATUS) & STAT_RFNE) == 0 {
            break;
        }
        let _ = rd32(mmio, IC_DATA_CMD);
    }

    let mut tx_reads = 0usize;
    let mut rx_got = 0usize;
    let mut guard = 0u32;
    while rx_got < rx.len() && guard < 40_000 {
        guard += 1;
        if (rd32(mmio, IC_RAW_INTR_STAT) & INTR_TX_ABRT) != 0 {
            let _ = rd32(mmio, IC_CLR_TX_ABRT);
            return false;
        }
        while tx_reads < rx.len() && (tx_reads - rx_got) < 8 && (rd32(mmio, IC_STATUS) & STAT_TFNF) != 0 {
            let mut cmd = CMD_READ;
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
    rx_got == rx.len()
}

impl I2cHidTouchpad {
    fn probe_controller(mmio: u64) -> Option<Self> {
        unsafe {
            if !dw_init_controller(mmio) {
                return None;
            }

            for &(addr, hid_desc_reg) in &CANDIDATE_TOUCHPADS {
                let reg_bytes = hid_desc_reg.to_le_bytes();
                let mut desc = [0u8; 30];
                if !dw_write_read(mmio, addr, &reg_bytes, &mut desc) {
                    continue;
                }

                let w_hid_desc_len = u16::from_le_bytes([desc[0], desc[1]]);
                let bcd_version = u16::from_le_bytes([desc[2], desc[3]]);
                let w_max_input_len = u16::from_le_bytes([desc[8], desc[9]]);
                let w_cmd_reg = u16::from_le_bytes([desc[16], desc[17]]);
                let vendor_id = u16::from_le_bytes([desc[20], desc[21]]);
                let product_id = u16::from_le_bytes([desc[22], desc[23]]);

                // Strict HID-over-I2C 1.0 descriptor signature validation
                if w_hid_desc_len != 30
                    || bcd_version != 0x0100
                    || w_max_input_len < 4
                    || w_max_input_len > 128
                    || vendor_id == 0
                    || vendor_id == 0xFFFF
                {
                    continue;
                }

                // 1. Power ON: SET_POWER(ON = 0x00, opcode = 0x08) to wCommandRegister
                let cmd_lo = (w_cmd_reg & 0xFF) as u8;
                let cmd_hi = (w_cmd_reg >> 8) as u8;
                let _ = dw_write(mmio, addr, &[cmd_lo, cmd_hi, 0x00, 0x08]);
                spin_delay(120_000);

                // 2. Host Initiated RESET (opcode = 0x01) -> touchpad wakes in Mouse Emulation Mode
                let _ = dw_write(mmio, addr, &[cmd_lo, cmd_hi, 0x00, 0x01]);
                spin_delay(300_000);

                // 3. Drain 2-byte reset-complete sentinel ([0x00, 0x00])
                let mut sentinel = [0u8; 2];
                let _ = dw_read(mmio, addr, &mut sentinel);

                return Some(Self {
                    mmio,
                    i2c_addr: addr,
                    max_input_len: (w_max_input_len as usize).clamp(6, 64),
                    vendor_id,
                    product_id,
                    touch_active: false,
                    last_x: 0,
                    last_y: 0,
                });
            }
        }
        None
    }

    fn poll_report(&mut self) {
        let mut buf = [0u8; 64];
        let read_len = self.max_input_len.min(buf.len());
        let ok = unsafe { dw_read(self.mmio, self.i2c_addr, &mut buf[..read_len]) };
        if !ok {
            return;
        }

        let pkt_len = u16::from_le_bytes([buf[0], buf[1]]) as usize;
        if pkt_len < 5 || pkt_len > read_len || pkt_len == 0xFFFF {
            return; // Empty / idle (0x0000) or invalid frame
        }

        // Case 1: Standard HID-over-I2C Mouse Collection Emulation Report (default after RESET):
        // Format: [len_lo, len_hi, report_id, buttons, dx(i8), dy(i8), (wheel)]
        if pkt_len <= 9 {
            let buttons = buf[3] & 0x07;
            let dx = buf[4] as i8 as i32;
            let dy = buf[5] as i8 as i32;
            let dz = if pkt_len >= 7 { buf[6] as i8 as i32 } else { 0 };
            if dx != 0 || dy != 0 || dz != 0 || buttons != 0 {
                mouse::push_relative(dx, dy, dz, buttons);
            }
            return;
        }

        // Case 2: Precision Touchpad (PTP) Absolute Contact Report (e.g., ELAN/Synaptics 10..64B):
        // Typical layout: [len_lo, len_hi, report_id, flags(bit0=tip/conf), x_lo, x_hi, y_lo, y_hi, ..., btn]
        let tip = (buf[3] & 0x03) != 0;
        let x = u16::from_le_bytes([buf[4], buf[5]]) as i32;
        let y = u16::from_le_bytes([buf[6], buf[7]]) as i32;
        let btn = if pkt_len >= 12 { buf[pkt_len - 1] & 0x01 } else { 0 };

        if tip {
            if self.touch_active {
                let dx = ((x - self.last_x) / 3).clamp(-48, 48);
                let dy = ((y - self.last_y) / 3).clamp(-48, 48);
                if dx != 0 || dy != 0 || btn != 0 {
                    mouse::push_relative(dx, dy, 0, btn);
                }
            } else if btn != 0 {
                mouse::push_relative(0, 0, 0, btn);
            }
            self.last_x = x;
            self.last_y = y;
            self.touch_active = true;
        } else {
            if self.touch_active {
                mouse::push_relative(0, 0, 0, btn);
            }
            self.touch_active = false;
        }
    }
}

/// Probe all Intel Serial IO (LPSS) DesignWare I2C controllers (`8086` `0x0C:0x80`) for
/// attached HID-over-I2C Precision Touchpads. Returns `(i2c_controllers, touchpads_found)`.
pub fn init() -> (usize, usize) {
    let devices = drivers::snapshot_devices();
    let mut found = Vec::new();
    let mut controllers = 0usize;

    for dev in &devices {
        if dev.vendor_id == 0x8086 && dev.class_code == 0x0C && dev.subclass == 0x80 {
            let bar0 = pci::read_bar(dev.bus, dev.slot, dev.func, 0);
            if bar0 == 0 || (bar0 & 1) != 0 {
                continue;
            }
            ensure_pci_d0(dev.bus, dev.slot, dev.func);
            pci::enable_bus_master(dev.bus, dev.slot, dev.func);
            let Some(mmio) = mm::map_mmio_uc(bar0, 0x1000) else {
                continue;
            };
            // Only count confirmed DesignWare I2C controllers
            if unsafe { rd32(mmio, IC_COMP_TYPE) } == DW_IC_COMP_TYPE_VALUE
                || unsafe {
                    let r = rd32(mmio, LPSS_PRV_RESETS);
                    if r != 0xFFFF_FFFF && (r & 0x03) != 0x03 {
                        wr32(mmio, LPSS_PRV_RESETS, r | 0x07);
                        spin_delay(50_000);
                    }
                    rd32(mmio, IC_COMP_TYPE) == DW_IC_COMP_TYPE_VALUE
                }
            {
                controllers += 1;
                if let Some(tp) = I2cHidTouchpad::probe_controller(mmio) {
                    crate::kprintln!(
                        "[i2c]  HID-over-I2C Touchpad online at PCI {:02x}:{:02x}.{} addr={:#04x} (VID={:#06x} PID={:#06x})",
                        dev.bus,
                        dev.slot,
                        dev.func,
                        tp.i2c_addr,
                        tp.vendor_id,
                        tp.product_id
                    );
                    found.push(tp);
                }
            }
        }
    }

    let tp_count = found.len();
    if tp_count > 0 {
        *TOUCHPADS.lock() = found;
        I2C_HID_ACTIVE.store(true, Ordering::SeqCst);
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
