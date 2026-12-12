//! Pure-Rust USB 3.x xHCI Host Controller & Universal USB HID Keyboard / Mouse Driver (`#![no_std]`).
//!
//! Supports real Intel PCH xHCI controllers (10th-Gen Comet Lake `PCI 00:14.0`,
//! 64-byte contexts `CSZ=1`, `USBLEGSUP` UEFI-to-OS BIOS handoff, Scratchpad buffers,
//! calibrated wall-clock waits/timeouts, EP0 STALL recovery, 1-level USB 2.0/3.x Hubs,
//! Boot + full HID Report Descriptor parsing for 8/12/16-bit & Report-ID wired/wireless mice,
//! and live USB hot-plugging) as well as QEMU `qemu-xhci`.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use crate::arch::{self, Timeout};
use crate::drivers::hid_parse::{self, HidMouseLayout};
use crate::drivers::{self, keyboard, mouse, pci, DriverDomain, DriverInfo};
use crate::kprintln;
use crate::mm::{self, frame, phys_to_virt};
use crate::sync::IrqSpinLock;
use core::sync::atomic::{fence, AtomicBool, AtomicUsize, Ordering};

const RING_TRBS: usize = 256; // 256 * 16 bytes = 4096 bytes (exact 4 KiB page)
const MAX_HID_EPS: usize = 24;
const CTRL_BUF_MAX: usize = 2048; // Fits comfortably inside 4096-byte page

// xHCI TRB Types
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_CONFIGURE_EP: u32 = 12;
const TRB_EVALUATE_CTX: u32 = 13;
const TRB_RESET_EP: u32 = 14;
const TRB_SET_TR_DEQUEUE: u32 = 16;
const TRB_TRANSFER_EVENT: u32 = 32;
const TRB_CMD_COMPLETE: u32 = 33;
const TRB_PORT_STATUS_CHANGE: u32 = 34;

// xHCI Completion Codes
const CC_SUCCESS: u8 = 1;
const CC_USB_TX_ERROR: u8 = 4;
const CC_STALL_ERROR: u8 = 6;
const CC_SHORT_PACKET: u8 = 13;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Trb {
    param: u64,
    status: u32,
    control: u32,
}

#[repr(C, align(64))]
#[derive(Clone, Copy)]
struct ErstEntry {
    base: u64,
    size: u32,
    _rsv: u32,
}

struct Ring {
    phys: u64,
    virt: u64,
    enq: usize,
    cycle: bool,
}

impl Ring {
    fn new() -> Option<Self> {
        let phys = frame::alloc_zeroed_frame()?;
        let virt = phys_to_virt(phys);
        Some(Self {
            phys,
            virt,
            enq: 0,
            cycle: true,
        })
    }

    #[inline]
    fn enqueue_ptr_with_cycle(&self) -> u64 {
        (self.phys + (self.enq * 16) as u64) | if self.cycle { 1 } else { 0 }
    }

    /// Push a TRB onto this producer ring (auto-wrapping via Link TRB at slot 255)
    /// and return its physical address.
    fn push(&mut self, param: u64, status: u32, control_no_cycle: u32) -> u64 {
        let idx = self.enq;
        let trb_phys = self.phys + (idx * 16) as u64;
        let cyc = if self.cycle { 1u32 } else { 0u32 };

        unsafe {
            let ptr = (self.virt as *mut Trb).add(idx);
            core::ptr::write_volatile(
                ptr,
                Trb {
                    param,
                    status,
                    control: (control_no_cycle & !1) | cyc,
                },
            );
        }

        self.enq += 1;
        if self.enq >= RING_TRBS - 1 {
            // Write Link TRB at slot 255 pointing back to slot 0 with Toggle Cycle (bit 1)
            let link_ctrl = (TRB_LINK << 10) | (1 << 1) | cyc;
            unsafe {
                let link_ptr = (self.virt as *mut Trb).add(RING_TRBS - 1);
                core::ptr::write_volatile(
                    link_ptr,
                    Trb {
                        param: self.phys,
                        status: 0,
                        control: link_ctrl,
                    },
                );
            }
            self.enq = 0;
            self.cycle = !self.cycle;
        }
        unsafe {
            arch::hw::clflush_range((self.virt + (idx * 16) as u64) as *const u8, 16);
            if self.enq == 0 {
                arch::hw::clflush_range((self.virt + ((RING_TRBS - 1) * 16) as u64) as *const u8, 16);
            }
        }
        arch::hw::dma_wmb();
        trb_phys
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HidKind {
    Keyboard,
    Mouse,
}

struct HidEndpoint {
    slot_id: u8,
    root_port_idx: u8,
    dci: u8,
    iface_num: u8,
    kind: HidKind,
    boot_active: bool,
    mouse_layout: HidMouseLayout,
    fallback_layout: HidMouseLayout,
    max_pkt: u16,
    ring: Ring,
    buf_phys: u64,
    buf_virt: u64,
    ep0_ring_idx: usize,
    active: bool,
    err_streak: u8,
}

struct Ep0Slot {
    slot_id: u8,
    ring: Ring,
    ctrl_buf_phys: u64,
    ctrl_buf_virt: u64,
}

/// Bound USB Bluetooth HCI Primary Controller transport pipes (EP0 Cmd + Intr IN Evt + Bulk IN/OUT ACL).
struct BtUsbDevice {
    slot_id: u8,
    root_port_idx: u8,
    ep0_ring_idx: usize,
    iface_num: u8,
    evt_dci: u8,
    evt_mps: u16,
    evt_ring: Ring,
    evt_buf_phys: u64,
    evt_buf_virt: u64,
    evt_reasm: [u8; 264],
    evt_reasm_len: usize,
    evt_rx_queue: VecDeque<([u8; 260], usize)>,
    acl_in_dci: u8,
    acl_in_ring: Option<Ring>,
    acl_in_buf_phys: u64,
    acl_in_buf_virt: u64,
    acl_rx_queue: VecDeque<([u8; 512], usize)>,
    acl_out_dci: u8,
    acl_out_ring: Option<Ring>,
    acl_out_buf_phys: u64,
    acl_out_buf_virt: u64,
    active: bool,
    err_streak: u8,
}

#[derive(Clone, Copy)]
struct ParsedBtIface {
    config_val: u8,
    iface_num: u8,
    intr_in_ep: u8,
    intr_in_mps: u16,
    intr_in_interval: u8,
    bulk_in_ep: Option<(u8, u16)>,
    bulk_out_ep: Option<(u8, u16)>,
}

struct XhciController {
    op_base: u64,
    rt_base: u64,
    db_base: u64,
    csz: usize, // 32 or 64 bytes per context
    max_slots: u8,
    max_ports: u8,
    dcbaa_virt: u64,
    cmd_ring: Ring,
    evt_phys: u64,
    evt_virt: u64,
    evt_deq: usize,
    evt_cycle: bool,
    ep0_slots: Vec<Ep0Slot>,
    hid_eps: Vec<HidEndpoint>,
    bt_dev: Option<BtUsbDevice>,
    port_connected: [bool; 32],
    hotplug_mask: u32,
    hotplug_ready_tsc: u64,
    last_port_scan_tsc: u64,
}

static XHCI: IrqSpinLock<Vec<XhciController>> = IrqSpinLock::new(Vec::new());
static XHCI_ACTIVE: AtomicBool = AtomicBool::new(false);
static XHCI_KBD_COUNT: AtomicUsize = AtomicUsize::new(0);
static XHCI_MOUSE_COUNT: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
struct ParsedHidIface {
    config_val: u8,
    iface_num: u8,
    proto: u8, // 0 = Generic/Report, 1 = Keyboard, 2 = Mouse
    is_boot: bool,
    ep_num: u8,
    max_pkt: u16,
    interval: u8,
    hid_report_desc_len: u16,
}

/// Ensure a PCI function is in power state D0 before MMIO access.
fn wake_pci_d0(bus: u8, slot: u8, func: u8) {
    pci::ensure_d0(bus, slot, func);
}

impl XhciController {
    #[inline]
    unsafe fn rd32(&self, base: u64, off: usize) -> u32 {
        arch::hw::mmio_read32(base + off as u64)
    }

    #[inline]
    unsafe fn wr32(&self, base: u64, off: usize, val: u32) {
        arch::hw::mmio_write32(base + off as u64, val);
    }

    #[inline]
    unsafe fn wr64(&self, base: u64, off: usize, val: u64) {
        arch::hw::mmio_write64_split(base + off as u64, val);
    }

    #[inline]
    unsafe fn ring_doorbell(&self, slot_id: u8, target: u32) {
        arch::hw::dma_mb();
        self.wr32(self.db_base, (slot_id as usize) * 4, target);
    }

    /// Perform UEFI BIOS -> OS Legacy Support Ownership Handoff (`USBLEGSUP`, Cap ID = 1).
    unsafe fn bios_handoff(mmio: u64, hccparams1: u32) {
        let mut xecp = (((hccparams1 >> 16) & 0xFFFF) as usize) * 4;
        if xecp == 0 {
            return;
        }
        for _ in 0..32 {
            let val = core::ptr::read_volatile((mmio + xecp as u64) as *const u32);
            if val == 0xFFFF_FFFF || val == 0 {
                break;
            }
            let cap_id = (val & 0xFF) as u8;
            if cap_id == 1 {
                // Request OS ownership (bit 24)
                core::ptr::write_volatile((mmio + xecp as u64) as *mut u32, val | (1 << 24));
                // Wait up to 500 ms for BIOS Owned Semaphore (bit 16) to clear on real UEFI firmware
                let deadline = Timeout::from_ms(500);
                while !deadline.expired() {
                    let cur = core::ptr::read_volatile((mmio + xecp as u64) as *const u32);
                    if (cur & (1 << 16)) == 0 {
                        break;
                    }
                    core::hint::spin_loop();
                }
                // Clear legacy SMI enables in USBLEGCTLSTS while preserving RW1C status bits
                let ctl_addr = (mmio + xecp as u64 + 4) as *mut u32;
                let ctl = core::ptr::read_volatile(ctl_addr);
                core::ptr::write_volatile(ctl_addr, (ctl & 0x000E_0000) | 0xE000_0000);
                break;
            }
            let next = (((val >> 8) & 0xFF) as usize) * 4;
            if next == 0 {
                break;
            }
            xecp += next;
        }
    }

    /// Pop the next ready Event TRB from Interrupter 0's Event Ring (non-blocking).
    fn pop_event(&mut self) -> Option<Trb> {
        unsafe {
            let ptr = (self.evt_virt as *const Trb).add(self.evt_deq);
            let trb = core::ptr::read_volatile(ptr);
            let cyc = (trb.control & 1) != 0;
            if cyc != self.evt_cycle {
                return None;
            }
            fence(Ordering::Acquire);
            self.evt_deq += 1;
            if self.evt_deq >= RING_TRBS {
                self.evt_deq = 0;
                self.evt_cycle = !self.evt_cycle;
            }
            let next_phys = self.evt_phys + (self.evt_deq * 16) as u64;
            // Write ERDP with EHB (bit 3) = 1 to clear Event Handler Busy
            self.wr64(self.rt_base + 0x20, 0x18, next_phys | (1 << 3));
            // Clear EINT if set
            let sts = self.rd32(self.op_base, 0x04);
            if (sts & (1 << 3)) != 0 {
                self.wr32(self.op_base, 0x04, 1 << 3);
            }
            Some(trb)
        }
    }

    /// Submit a Command TRB on the Command Ring and wait synchronously (real wall-clock timeout)
    /// for its matching Command Completion Event.
    fn run_command(&mut self, param: u64, status: u32, control: u32) -> Option<(u8, u8)> {
        let cmd_phys = self.cmd_ring.push(param, status, control);
        unsafe {
            self.ring_doorbell(0, 0);
        }
        let deadline = Timeout::from_ms(500);
        while !deadline.expired() {
            if let Some(ev) = self.pop_event() {
                let ev_type = (ev.control >> 10) & 0x3F;
                if ev_type == TRB_CMD_COMPLETE && ev.param == cmd_phys {
                    let cc = ((ev.status >> 24) & 0xFF) as u8;
                    let slot_id = ((ev.control >> 24) & 0xFF) as u8;
                    return Some((cc, slot_id));
                } else if ev_type == TRB_TRANSFER_EVENT {
                    self.handle_bt_transfer_event(ev);
                }
            } else {
                core::hint::spin_loop();
            }
        }
        None
    }

    /// Handle an asynchronous Bluetooth HCI Event (Interrupt IN) or ACL RX (Bulk IN) transfer event.
    /// Returns `true` if the event belonged to the bound USB Bluetooth controller.
    fn handle_bt_transfer_event(&mut self, ev: Trb) -> bool {
        let slot_id = ((ev.control >> 24) & 0xFF) as u8;
        let dci = ((ev.control >> 16) & 0x1F) as u8;
        let cc = ((ev.status >> 24) & 0xFF) as u8;
        let residual = (ev.status & 0x00FF_FFFF) as usize;

        let mut ring_db: Option<(u8, u32)> = None;
        let mut matched = false;

        if let Some(ref mut bt) = self.bt_dev {
            if bt.active && bt.slot_id == slot_id {
                if dci == bt.evt_dci {
                    matched = true;
                    if cc == CC_SUCCESS || cc == CC_SHORT_PACKET {
                        bt.err_streak = 0;
                        let transferred = (bt.evt_mps as usize).saturating_sub(residual);
                        if transferred > 0 {
                            let avail = bt.evt_reasm.len().saturating_sub(bt.evt_reasm_len);
                            let take = transferred.min(avail);
                            unsafe {
                                core::ptr::copy_nonoverlapping(
                                    bt.evt_buf_virt as *const u8,
                                    bt.evt_reasm.as_mut_ptr().add(bt.evt_reasm_len),
                                    take,
                                );
                            }
                            bt.evt_reasm_len += take;
                            // Reassemble complete HCI Event packet(s): [evt_code, param_len, params...]
                            while bt.evt_reasm_len >= 2 {
                                let expected = 2usize + (bt.evt_reasm[1] as usize);
                                if expected > 260 {
                                    bt.evt_reasm_len = 0;
                                    break;
                                }
                                if bt.evt_reasm_len < expected {
                                    break;
                                }
                                let mut pkt = [0u8; 260];
                                pkt[..expected].copy_from_slice(&bt.evt_reasm[..expected]);
                                if bt.evt_rx_queue.len() >= 32 {
                                    bt.evt_rx_queue.pop_front();
                                }
                                bt.evt_rx_queue.push_back((pkt, expected));
                                let rem = bt.evt_reasm_len - expected;
                                if rem > 0 {
                                    bt.evt_reasm.copy_within(expected..bt.evt_reasm_len, 0);
                                }
                                bt.evt_reasm_len = rem;
                            }
                        }
                        // Re-arm Interrupt IN TRB immediately
                        let mps = bt.evt_mps as u32;
                        let buf_phys = bt.evt_buf_phys;
                        bt.evt_ring
                            .push(buf_phys, mps, (TRB_NORMAL << 10) | (1 << 5) | (1 << 2));
                        ring_db = Some((slot_id, dci as u32));
                    } else if cc == CC_STALL_ERROR || cc == CC_USB_TX_ERROR {
                        bt.err_streak = bt.err_streak.saturating_add(1);
                        if bt.err_streak > 8 {
                            bt.active = false;
                        }
                    }
                } else if bt.acl_in_dci != 0 && dci == bt.acl_in_dci {
                    matched = true;
                    if cc == CC_SUCCESS || cc == CC_SHORT_PACKET {
                        let req_len = 512usize;
                        let transferred = req_len.saturating_sub(residual);
                        if transferred > 0 {
                            let mut pkt = [0u8; 512];
                            let n = transferred.min(pkt.len());
                            unsafe {
                                core::ptr::copy_nonoverlapping(
                                    bt.acl_in_buf_virt as *const u8,
                                    pkt.as_mut_ptr(),
                                    n,
                                );
                            }
                            if bt.acl_rx_queue.len() >= 16 {
                                bt.acl_rx_queue.pop_front();
                            }
                            bt.acl_rx_queue.push_back((pkt, n));
                        }
                        if let Some(ref mut ring) = bt.acl_in_ring {
                            ring.push(
                                bt.acl_in_buf_phys,
                                512,
                                (TRB_NORMAL << 10) | (1 << 5) | (1 << 2),
                            );
                            ring_db = Some((slot_id, dci as u32));
                        }
                    }
                }
            }
        }

        if let Some((sid, db)) = ring_db {
            unsafe {
                self.ring_doorbell(sid, db);
            }
        }
        matched
    }

    /// Recover a Halted EP0 after a STALL or USB error so subsequent control transfers succeed.
    fn recover_ep0_stall(&mut self, slot_id: u8, ep0_idx: usize) {
        let _ = self.run_command(
            0,
            0,
            (TRB_RESET_EP << 10) | (1 << 16) | ((slot_id as u32) << 24),
        );
        let new_dq = self.ep0_slots[ep0_idx].ring.enqueue_ptr_with_cycle();
        let _ = self.run_command(
            new_dq,
            0,
            (TRB_SET_TR_DEQUEUE << 10) | (1 << 16) | ((slot_id as u32) << 24),
        );
    }

    /// Execute a synchronous Control Transfer on EP0 of `ep0_idx`.
    fn control_transfer(
        &mut self,
        ep0_idx: usize,
        bm_req_type: u8,
        b_request: u8,
        w_value: u16,
        w_index: u16,
        data_in: bool,
        data_len: u16,
        out_payload: Option<&[u8]>,
    ) -> bool {
        let (slot_id, buf_phys, buf_virt) = {
            let ep0 = &self.ep0_slots[ep0_idx];
            (ep0.slot_id, ep0.ctrl_buf_phys, ep0.ctrl_buf_virt)
        };

        let clamped_len = (data_len as usize).min(CTRL_BUF_MAX) as u16;
        if let Some(src) = out_payload {
            let n = src.len().min(CTRL_BUF_MAX);
            unsafe {
                core::ptr::copy_nonoverlapping(src.as_ptr(), buf_virt as *mut u8, n);
            }
        } else if data_in && clamped_len > 0 {
            unsafe {
                core::ptr::write_bytes(buf_virt as *mut u8, 0, clamped_len as usize);
            }
        }

        let setup_pkt: u64 = (bm_req_type as u64)
            | ((b_request as u64) << 8)
            | ((w_value as u64) << 16)
            | ((w_index as u64) << 32)
            | ((clamped_len as u64) << 48);

        let trt: u32 = if clamped_len == 0 {
            0 // No Data Stage
        } else if data_in {
            3 // IN Data Stage
        } else {
            2 // OUT Data Stage
        };

        let status_trb_phys = {
            let ep0 = &mut self.ep0_slots[ep0_idx];
            // 1. Setup Stage TRB (IDT = bit 6, Transfer Length = 8)
            ep0.ring.push(
                setup_pkt,
                8,
                (TRB_SETUP << 10) | (1 << 6) | (trt << 16),
            );
            // 2. Optional Data Stage TRB
            if clamped_len > 0 {
                let dir_bit = if data_in { 1u32 << 16 } else { 0 };
                ep0.ring.push(
                    buf_phys,
                    clamped_len as u32,
                    (TRB_DATA << 10) | dir_bit,
                );
            }
            // 3. Status Stage TRB (DIR = IN if no-data or OUT-data; DIR = OUT if IN-data; IOC = bit 5)
            let status_dir = if clamped_len > 0 && data_in { 0 } else { 1u32 << 16 };
            ep0.ring
                .push(0, 0, (TRB_STATUS << 10) | status_dir | (1 << 5))
        };

        unsafe {
            self.ring_doorbell(slot_id, 1); // DCI 1 = EP0
        }

        let deadline = Timeout::from_ms(500);
        while !deadline.expired() {
            if let Some(ev) = self.pop_event() {
                let ev_type = (ev.control >> 10) & 0x3F;
                if ev_type == TRB_TRANSFER_EVENT {
                    let ev_slot = ((ev.control >> 24) & 0xFF) as u8;
                    let ev_dci = ((ev.control >> 16) & 0x1F) as u8;
                    let cc = ((ev.status >> 24) & 0xFF) as u8;
                    if ev_slot == slot_id && ev_dci == 1 {
                        if ev.param == status_trb_phys {
                            if cc == CC_SUCCESS || cc == CC_SHORT_PACKET {
                                return true;
                            }
                            self.recover_ep0_stall(slot_id, ep0_idx);
                            return false;
                        }
                        if cc != CC_SUCCESS && cc != CC_SHORT_PACKET {
                            self.recover_ep0_stall(slot_id, ep0_idx);
                            return false;
                        }
                    } else {
                        self.handle_bt_transfer_event(ev);
                    }
                }
            } else {
                core::hint::spin_loop();
            }
        }
        self.recover_ep0_stall(slot_id, ep0_idx);
        false
    }

    /// Write a u32 into Context index `ctx_idx` at dword `dw` inside `base_virt`.
    #[inline]
    unsafe fn ctx_write(&self, base_virt: u64, ctx_idx: usize, dw: usize, val: u32) {
        let addr = (base_virt as usize) + ctx_idx * self.csz + dw * 4;
        core::ptr::write_volatile(addr as *mut u32, val);
    }

    #[inline]
    unsafe fn ctx_read(&self, base_virt: u64, ctx_idx: usize, dw: usize) -> u32 {
        let addr = (base_virt as usize) + ctx_idx * self.csz + dw * 4;
        core::ptr::read_volatile(addr as *const u32)
    }

    fn probe_and_init(dev: &drivers::DeviceNode) -> Option<Self> {
        let bar0 = pci::read_bar(dev.bus, dev.slot, dev.func, 0);
        if bar0 == 0 || (bar0 & 1) != 0 {
            return None;
        }
        wake_pci_d0(dev.bus, dev.slot, dev.func);
        pci::enable_bus_master(dev.bus, dev.slot, dev.func);
        let bar_size = pci::probe_bar_size(dev.bus, dev.slot, dev.func, 0)
            .clamp(64 * 1024, 2 * 1024 * 1024);
        let mmio = mm::map_mmio_uc(bar0, bar_size)?;

        unsafe {
            let caplength = core::ptr::read_volatile(mmio as *const u8) as u64;
            if caplength < 0x20 || caplength > 0x200 {
                return None;
            }
            let hcsparams1 = core::ptr::read_volatile((mmio + 0x04) as *const u32);
            let hcsparams2 = core::ptr::read_volatile((mmio + 0x08) as *const u32);
            let hccparams1 = core::ptr::read_volatile((mmio + 0x10) as *const u32);
            let dboff = (core::ptr::read_volatile((mmio + 0x14) as *const u32) & !0x3) as u64;
            let rtsoff = (core::ptr::read_volatile((mmio + 0x18) as *const u32) & !0x1F) as u64;

            if hcsparams1 == 0xFFFF_FFFF || hcsparams1 == 0 {
                return None;
            }

            // 1. UEFI BIOS -> OS Ownership Handoff (critical on real Intel laptops!)
            Self::bios_handoff(mmio, hccparams1);

            let op_base = mmio + caplength;
            let rt_base = mmio + rtsoff;
            let db_base = mmio + dboff;

            let csz = if (hccparams1 & (1 << 2)) != 0 { 64 } else { 32 };
            let max_slots = ((hcsparams1 & 0xFF) as u8).clamp(1, 32);
            let max_ports = (((hcsparams1 >> 24) & 0xFF) as u8).min(32);

            // 2. Halt controller (clear RS bit 0)
            let cmd = core::ptr::read_volatile(op_base as *const u32);
            core::ptr::write_volatile(op_base as *mut u32, cmd & !1);
            let halt_dl = Timeout::from_ms(250);
            while !halt_dl.expired() {
                if (core::ptr::read_volatile((op_base + 0x04) as *const u32) & 1) != 0 {
                    break;
                }
                core::hint::spin_loop();
            }

            // 3. Reset controller (HCRST bit 1) and wait for HCRST == 0 && CNR (bit 11) == 0
            core::ptr::write_volatile(op_base as *mut u32, 1 << 1);
            let rst_dl = Timeout::from_ms(500);
            while !rst_dl.expired() {
                let c = core::ptr::read_volatile(op_base as *const u32);
                let s = core::ptr::read_volatile((op_base + 0x04) as *const u32);
                if (c & (1 << 1)) == 0 && (s & (1 << 11)) == 0 {
                    break;
                }
                core::hint::spin_loop();
            }
            let sts_after = core::ptr::read_volatile((op_base + 0x04) as *const u32);
            if (sts_after & (1 << 11)) != 0 {
                return None;
            }

            // 4. Allocate DCBAA + Intel Scratchpad Buffers (HCSPARAMS2 bits 21..25 & 27..31)
            let dcbaa_phys = frame::alloc_zeroed_frame()?;
            let dcbaa_virt = phys_to_virt(dcbaa_phys);

            let max_sp_hi = (hcsparams2 >> 21) & 0x1F;
            let max_sp_lo = (hcsparams2 >> 27) & 0x1F;
            let max_scratchpads = ((max_sp_hi << 5) | max_sp_lo) as usize;
            if max_scratchpads > 0 && max_scratchpads <= 512 {
                let sp_arr_phys = frame::alloc_zeroed_frame()?;
                let sp_arr_virt = phys_to_virt(sp_arr_phys) as *mut u64;
                for i in 0..max_scratchpads {
                    let sp_page = frame::alloc_zeroed_frame()?;
                    core::ptr::write_volatile(sp_arr_virt.add(i), sp_page);
                }
                core::ptr::write_volatile(dcbaa_virt as *mut u64, sp_arr_phys);
            }

            // 5. Allocate Command Ring, Event Ring, and ERST
            let cmd_ring = Ring::new()?;
            let evt_phys = frame::alloc_zeroed_frame()?;
            let evt_virt = phys_to_virt(evt_phys);
            let erst_phys = frame::alloc_zeroed_frame()?;
            let erst_virt = phys_to_virt(erst_phys) as *mut ErstEntry;
            core::ptr::write_volatile(
                erst_virt,
                ErstEntry {
                    base: evt_phys,
                    size: RING_TRBS as u32,
                    _rsv: 0,
                },
            );

            let mut ctrl = Self {
                op_base,
                rt_base,
                db_base,
                csz,
                max_slots,
                max_ports,
                dcbaa_virt,
                cmd_ring,
                evt_phys,
                evt_virt,
                evt_deq: 0,
                evt_cycle: true,
                ep0_slots: Vec::new(),
                hid_eps: Vec::new(),
                bt_dev: None,
                port_connected: [false; 32],
                hotplug_mask: 0,
                hotplug_ready_tsc: 0,
                last_port_scan_tsc: arch::rdtsc(),
            };

            // 6. Program CONFIG, DCBAAP, CRCR, Interrupter 0 Event Ring, and start controller
            ctrl.wr32(op_base, 0x38, max_slots as u32);
            ctrl.wr64(op_base, 0x30, dcbaa_phys);
            ctrl.wr64(op_base, 0x18, ctrl.cmd_ring.phys | 1);

            ctrl.wr32(rt_base + 0x20, 0x00, 0); // IMAN = 0 (clean polled Event Ring)
            ctrl.wr32(rt_base + 0x20, 0x08, 1); // ERSTSZ = 1
            ctrl.wr64(rt_base + 0x20, 0x18, evt_phys); // ERDP
            ctrl.wr64(rt_base + 0x20, 0x10, erst_phys); // ERSTBA (must be written after ERSTSZ)

            // Start host controller (USBCMD.RS = 1)
            ctrl.wr32(op_base, 0x00, 1);
            let run_dl = Timeout::from_ms(250);
            while !run_dl.expired() {
                if (ctrl.rd32(op_base, 0x04) & 1) == 0 {
                    break;
                }
                core::hint::spin_loop();
            }
            if (ctrl.rd32(op_base, 0x04) & 1) != 0 {
                return None;
            }

            // Ensure Port Power (PP = bit 9) is enabled on all root hub ports
            for p in 0..ctrl.max_ports {
                let off = 0x400 + (p as usize) * 0x10;
                let ps = ctrl.rd32(op_base, off);
                if (ps & (1 << 9)) == 0 {
                    ctrl.wr32(op_base, off, (ps & 0x0E00_0000) | (1 << 9));
                }
            }

            // Real USB 2.0/1.1 VBUS power-good + attach debounce settle window (200 ms)
            arch::busy_wait_ms(200);

            // Drain any initial startup port-change events before first full port scan
            for _ in 0..64 {
                if ctrl.pop_event().is_none() {
                    break;
                }
            }

            kprintln!(
                "[xhci] {:02x}:{:02x}.{} {:04x}:{:04x} online ({} ports, CSZ={}B, scratchpads={})",
                dev.bus,
                dev.slot,
                dev.func,
                dev.vendor_id,
                dev.device_id,
                max_ports,
                csz,
                max_scratchpads
            );

            // 7. Enumerate all connected root hub ports (including 1-level USB hubs)
            ctrl.enumerate_ports();
            Some(ctrl)
        }
    }

    fn enumerate_ports(&mut self) {
        for port_idx in 0..self.max_ports {
            self.enumerate_root_port(port_idx);
        }
    }

    fn enumerate_root_port(&mut self, port_idx: u8) {
        if port_idx >= self.max_ports {
            return;
        }
        let port_id = port_idx + 1;
        let port_off = 0x400 + (port_idx as usize) * 0x10;
        let portsc = unsafe { self.rd32(self.op_base, port_off) };
        // Check CCS (bit 0 = Current Connect Status)
        if (portsc & 1) == 0 {
            self.port_connected[port_idx as usize] = false;
            return;
        }

        // Clear any stale Connect Status Change before resetting
        if (portsc & (1 << 17)) != 0 {
            unsafe {
                self.wr32(self.op_base, port_off, (portsc & 0x0E00_0200) | (1 << 17));
            }
        }

        // If USB 1.x/2.x port isn't enabled yet, issue Port Reset (PR = bit 4)
        let portsc = unsafe { self.rd32(self.op_base, port_off) };
        if (portsc & (1 << 1)) == 0 {
            unsafe {
                let preserve = portsc & 0x0E00_0200; // Preserve PP (bit 9) & wake enables
                self.wr32(self.op_base, port_off, preserve | (1 << 4));
            }
            let rst_dl = Timeout::from_ms(250);
            while !rst_dl.expired() {
                let ps = unsafe { self.rd32(self.op_base, port_off) };
                if (ps & (1 << 21)) != 0 || ((ps & (1 << 4)) == 0 && (ps & (1 << 1)) != 0) {
                    break;
                }
                core::hint::spin_loop();
            }
            // Clear PRC/CSC/PEC status change bits (RW1C) without touching PED
            let ps = unsafe { self.rd32(self.op_base, port_off) };
            unsafe {
                self.wr32(
                    self.op_base,
                    port_off,
                    (ps & 0x0E00_0200) | (1 << 21) | (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20),
                );
            }
            // Mandatory USB 2.0 TRSTRCY post-reset recovery time (>= 10 ms; use 20 ms)
            arch::busy_wait_ms(20);
        }

        let ps = unsafe { self.rd32(self.op_base, port_off) };
        if (ps & 0x03) != 0x03 {
            return; // Not connected + enabled
        }

        self.port_connected[port_idx as usize] = true;
        let speed = (ps >> 10) & 0x0F;
        let _ = self.setup_device(port_id, speed, 0, 0, 0, 0);
    }

    fn setup_device(
        &mut self,
        root_port_id: u8,
        speed: u32,
        route_string: u32,
        tt_hub_slot: u8,
        tt_port_num: u8,
        depth: u8,
    ) -> Option<()> {
        // 1. Enable Slot
        let (cc, slot_id) = self.run_command(0, 0, TRB_ENABLE_SLOT << 10)?;
        if cc != CC_SUCCESS || slot_id == 0 || slot_id > self.max_slots {
            return None;
        }

        // 2. Allocate Output Device Context, Input Context, EP0 Ring, Control Buffer
        let dev_ctx_phys = frame::alloc_zeroed_frame()?;
        let dev_ctx_virt = phys_to_virt(dev_ctx_phys);
        let in_ctx_phys = frame::alloc_zeroed_frame()?;
        let in_ctx_virt = phys_to_virt(in_ctx_phys);
        let ep0_ring = Ring::new()?;
        let ctrl_buf_phys = frame::alloc_zeroed_frame()?;
        let ctrl_buf_virt = phys_to_virt(ctrl_buf_phys);

        unsafe {
            core::ptr::write_volatile(
                (self.dcbaa_virt as *mut u64).add(slot_id as usize),
                dev_ctx_phys,
            );
        }

        let mut ep0_max_pkt: u32 = match speed {
            1 => 8,   // Full Speed (refined after 8-byte device descriptor)
            2 => 8,   // Low Speed
            3 => 64,  // High Speed
            _ => 512, // SuperSpeed / SuperSpeed+
        };

        // 3. Populate Input Context for Address Device (Slot + EP0), with 1 retry for slow mice
        let mut addressed = false;
        for attempt in 0..2 {
            unsafe {
                core::ptr::write_bytes(in_ctx_virt as *mut u8, 0, 4096);
                // Input Control Context (ctx 0): Add Slot (bit 0) + EP0 (bit 1)
                self.ctx_write(in_ctx_virt, 0, 1, (1 << 0) | (1 << 1));
                // Slot Context (ctx 1): Context Entries = 1, Speed, Route String
                self.ctx_write(
                    in_ctx_virt,
                    1,
                    0,
                    (1 << 27) | ((speed & 0xF) << 20) | (route_string & 0x000F_FFFF),
                );
                // Slot DW1: Root Hub Port Number (bits 16..23)
                self.ctx_write(in_ctx_virt, 1, 1, (root_port_id as u32) << 16);
                // Slot DW2: TT Hub Slot ID (0..7) & TT Port Number (8..15) for LS/FS behind HS Hub
                if tt_hub_slot != 0 {
                    self.ctx_write(
                        in_ctx_virt,
                        1,
                        2,
                        (tt_hub_slot as u32) | ((tt_port_num as u32) << 8),
                    );
                }
                // EP0 Context (ctx 2 = DCI 1): CErr=3, EP Type=4 (Control), MaxPacketSize, Dequeue|1, AvgTRB=8
                self.ctx_write(in_ctx_virt, 2, 1, (ep0_max_pkt << 16) | (4 << 3) | (3 << 1));
                let dq = ep0_ring.phys | 1;
                self.ctx_write(in_ctx_virt, 2, 2, dq as u32);
                self.ctx_write(in_ctx_virt, 2, 3, (dq >> 32) as u32);
                self.ctx_write(in_ctx_virt, 2, 4, 8);
            }
            fence(Ordering::SeqCst);

            if let Some((cc_addr, _)) = self.run_command(
                in_ctx_phys,
                0,
                (TRB_ADDRESS_DEVICE << 10) | ((slot_id as u32) << 24),
            ) {
                if cc_addr == CC_SUCCESS {
                    addressed = true;
                    break;
                }
            }
            if attempt == 0 {
                arch::busy_wait_ms(25);
            }
        }
        if !addressed {
            return None;
        }
        // USB 2.0 spec §9.2.6.3: >= 2 ms SET_ADDRESS recovery window
        arch::busy_wait_ms(5);

        let ep0_idx = self.ep0_slots.len();
        self.ep0_slots.push(Ep0Slot {
            slot_id,
            ring: ep0_ring,
            ctrl_buf_phys,
            ctrl_buf_virt,
        });

        // 4. GET_DESCRIPTOR(Device, 8 bytes) to refine bMaxPacketSize0 for Full Speed devices
        if !self.control_transfer(ep0_idx, 0x80, 6, 0x0100, 0, true, 8, None) {
            return None;
        }
        let b_max_pkt0 = unsafe { core::ptr::read_volatile((ctrl_buf_virt + 7) as *const u8) } as u32;
        if speed == 1 && matches!(b_max_pkt0, 8 | 16 | 32 | 64) && b_max_pkt0 != ep0_max_pkt {
            ep0_max_pkt = b_max_pkt0;
            unsafe {
                core::ptr::write_bytes(in_ctx_virt as *mut u8, 0, 4096);
                self.ctx_write(in_ctx_virt, 0, 1, 1 << 1); // Evaluate EP0 only
                self.ctx_write(in_ctx_virt, 2, 1, (ep0_max_pkt << 16) | (4 << 3) | (3 << 1));
            }
            fence(Ordering::SeqCst);
            let _ = self.run_command(
                in_ctx_phys,
                0,
                (TRB_EVALUATE_CTX << 10) | ((slot_id as u32) << 24),
            );
        }

        // Read full 18-byte Device Descriptor to inspect bDeviceClass/SubClass/Proto + VID:PID
        let mut dev_class = 0u8;
        let mut dev_subclass = 0u8;
        let mut dev_proto = 0u8;
        let mut vid = 0u16;
        let mut pid = 0u16;
        if self.control_transfer(ep0_idx, 0x80, 6, 0x0100, 0, true, 18, None) {
            unsafe {
                dev_class = core::ptr::read_volatile((ctrl_buf_virt + 4) as *const u8);
                dev_subclass = core::ptr::read_volatile((ctrl_buf_virt + 5) as *const u8);
                dev_proto = core::ptr::read_volatile((ctrl_buf_virt + 6) as *const u8);
                let vlo = core::ptr::read_volatile((ctrl_buf_virt + 8) as *const u8) as u16;
                let vhi = core::ptr::read_volatile((ctrl_buf_virt + 9) as *const u8) as u16;
                let plo = core::ptr::read_volatile((ctrl_buf_virt + 10) as *const u8) as u16;
                let phi = core::ptr::read_volatile((ctrl_buf_virt + 11) as *const u8) as u16;
                vid = (vhi << 8) | vlo;
                pid = (phi << 8) | plo;
            }
        }

        // 5. GET_DESCRIPTOR(Configuration, 9 bytes) -> then full config descriptor (up to 2048B)
        if !self.control_transfer(ep0_idx, 0x80, 6, 0x0200, 0, true, 9, None) {
            return None;
        }
        let cfg_total = unsafe {
            let lo = core::ptr::read_volatile((ctrl_buf_virt + 2) as *const u8) as u16;
            let hi = core::ptr::read_volatile((ctrl_buf_virt + 3) as *const u8) as u16;
            ((hi << 8) | lo).clamp(9, CTRL_BUF_MAX as u16)
        };
        if !self.control_transfer(ep0_idx, 0x80, 6, 0x0200, 0, true, cfg_total, None) {
            return None;
        }

        let mut cfg_buf = [0u8; CTRL_BUF_MAX];
        let cfg_len = cfg_total as usize;
        unsafe {
            core::ptr::copy_nonoverlapping(ctrl_buf_virt as *const u8, cfg_buf.as_mut_ptr(), cfg_len);
        }

        // 6A. USB Hub (Class 0x09): enumerate 1 level of downstream hub ports!
        if dev_class == 0x09 && depth == 0 {
            let config_val = if cfg_len >= 6 { cfg_buf[5].max(1) } else { 1 };
            return self.setup_hub(
                slot_id,
                ep0_idx,
                root_port_id,
                speed,
                dev_ctx_virt,
                in_ctx_phys,
                in_ctx_virt,
                config_val,
                &cfg_buf[..cfg_len],
                vid,
                pid,
            );
        }

        // 6A2. USB Bluetooth HCI Primary Controller (Class 0xE0:0x01:0x01 — e.g. Realtek RTL8723DE BT / Intel / CSR / QEMU)
        let dev_is_bt = (dev_class == 0xE0 && dev_subclass == 0x01 && dev_proto == 0x01)
            || (vid == 0x0BDA
                && matches!(
                    pid,
                    0xB009 | 0xD723 | 0xB00A | 0xB00B | 0xB00C | 0xB023 | 0x8771 | 0x8723
                ));
        if let Some(bt_if) = parse_bt_hci_iface(&cfg_buf[..cfg_len], dev_is_bt) {
            return self.setup_bt_hci(
                slot_id,
                ep0_idx,
                root_port_id,
                speed,
                dev_ctx_virt,
                in_ctx_phys,
                in_ctx_virt,
                bt_if,
                vid,
                pid,
            );
        }

        // 6B. Parse Configuration Descriptor for ALL HID interfaces (Boot + Report Protocol)
        let hid_ifaces = parse_hid_interfaces(&cfg_buf[..cfg_len]);
        if hid_ifaces.is_empty() {
            return None;
        }

        // 7. SET_CONFIGURATION(config_val)
        let config_val = hid_ifaces[0].config_val as u16;
        if !self.control_transfer(ep0_idx, 0x00, 9, config_val, 0, false, 0, None) {
            return None;
        }
        arch::busy_wait_ms(5);

        // 8. Configure each matched HID Interrupt IN endpoint (supports composite kbd+mouse dongles!)
        let mut max_dci = 1u32;
        for iface in hid_ifaces {
            if self.hid_eps.len() >= MAX_HID_EPS {
                break;
            }

            // Fetch & parse HID Report Descriptor for Mouse and Generic (proto=0) HID interfaces
            let mut parsed_desc = hid_parse::ParsedHidDescriptor::empty();
            if iface.proto == 0 || iface.proto == 2 {
                let rlen = if iface.hid_report_desc_len > 0 {
                    iface.hid_report_desc_len.clamp(16, CTRL_BUF_MAX as u16)
                } else {
                    256
                };
                if self.control_transfer(
                    ep0_idx,
                    0x81, // Standard Interface IN
                    6,    // GET_DESCRIPTOR
                    0x2200, // HID Report Descriptor
                    iface.iface_num as u16,
                    true,
                    rlen,
                    None,
                ) {
                    let mut rbuf = [0u8; CTRL_BUF_MAX];
                    let n = rlen as usize;
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            ctrl_buf_virt as *const u8,
                            rbuf.as_mut_ptr(),
                            n,
                        );
                    }
                    parsed_desc = hid_parse::parse_report_descriptor(&rbuf[..n]);
                }
            }

            let (kind, boot_active, mouse_layout, fallback_layout) = if iface.proto == 1 {
                // Boot / HID Keyboard
                let boot_ok = if iface.is_boot {
                    self.control_transfer(
                        ep0_idx,
                        0x21,
                        0x0B, // SET_PROTOCOL(Boot)
                        0,
                        iface.iface_num as u16,
                        false,
                        0,
                        None,
                    )
                } else {
                    false
                };
                (
                    HidKind::Keyboard,
                    boot_ok,
                    HidMouseLayout::empty(),
                    HidMouseLayout::empty(),
                )
            } else if iface.proto == 2 {
                // Boot or Report Mouse
                let boot_ok = if iface.is_boot {
                    self.control_transfer(
                        ep0_idx,
                        0x21,
                        0x0B, // SET_PROTOCOL(Boot)
                        0,
                        iface.iface_num as u16,
                        false,
                        0,
                        None,
                    )
                } else {
                    false
                };
                if boot_ok {
                    (
                        HidKind::Mouse,
                        true,
                        HidMouseLayout::boot_mouse(),
                        parsed_desc.mouse,
                    )
                } else if parsed_desc.mouse.valid {
                    (HidKind::Mouse, false, parsed_desc.mouse, parsed_desc.mouse)
                } else {
                    (
                        HidKind::Mouse,
                        true,
                        HidMouseLayout::boot_mouse(),
                        HidMouseLayout::empty(),
                    )
                }
            } else {
                // Generic HID (proto == 0): promote only if Report Descriptor has Mouse or Keyboard
                if parsed_desc.mouse.valid {
                    (HidKind::Mouse, false, parsed_desc.mouse, parsed_desc.mouse)
                } else if parsed_desc.has_keyboard {
                    (
                        HidKind::Keyboard,
                        false,
                        HidMouseLayout::empty(),
                        HidMouseLayout::empty(),
                    )
                } else {
                    continue;
                }
            };

            // SET_IDLE(0) so device reports cleanly on movement/key change (ignore STALL safely)
            let _ = self.control_transfer(
                ep0_idx,
                0x21,
                0x0A,
                0,
                iface.iface_num as u16,
                false,
                0,
                None,
            );

            let dci = iface.ep_num * 2 + 1; // Interrupt IN endpoint DCI
            if dci < 3 || dci > 31 {
                continue;
            }
            let Some(mut ep_ring) = Ring::new() else {
                continue;
            };
            let Some(buf_phys) = frame::alloc_zeroed_frame() else {
                continue;
            };
            let buf_virt = phys_to_virt(buf_phys);

            if (dci as u32) > max_dci {
                max_dci = dci as u32;
            }

            let xhci_interval = compute_xhci_interval(speed, iface.interval);
            let mps = (iface.max_pkt as u32).clamp(1, 1024);

            unsafe {
                core::ptr::write_bytes(in_ctx_virt as *mut u8, 0, 4096);
                // Input Control Context: add Slot (bit 0) + this Interrupt IN EP (bit dci)
                self.ctx_write(in_ctx_virt, 0, 1, (1 << 0) | (1u32 << dci));
                // Copy current Output Slot Context -> Input Slot Context, updating Context Entries
                let slot_dw0 = self.ctx_read(dev_ctx_virt, 0, 0);
                let slot_dw1 = self.ctx_read(dev_ctx_virt, 0, 1);
                let slot_dw2 = self.ctx_read(dev_ctx_virt, 0, 2);
                let slot_dw3 = self.ctx_read(dev_ctx_virt, 0, 3);
                self.ctx_write(in_ctx_virt, 1, 0, (slot_dw0 & !(0x1F << 27)) | (max_dci << 27));
                self.ctx_write(in_ctx_virt, 1, 1, slot_dw1);
                self.ctx_write(in_ctx_virt, 1, 2, slot_dw2);
                self.ctx_write(in_ctx_virt, 1, 3, slot_dw3);

                let ep_ctx_idx = 1 + (dci as usize);
                self.ctx_write(in_ctx_virt, ep_ctx_idx, 0, (xhci_interval as u32) << 16);
                self.ctx_write(
                    in_ctx_virt,
                    ep_ctx_idx,
                    1,
                    (mps << 16) | (7 << 3) | (3 << 1),
                );
                let dq = ep_ring.phys | 1;
                self.ctx_write(in_ctx_virt, ep_ctx_idx, 2, dq as u32);
                self.ctx_write(in_ctx_virt, ep_ctx_idx, 3, (dq >> 32) as u32);
                self.ctx_write(in_ctx_virt, ep_ctx_idx, 4, (mps << 16) | mps);
            }
            fence(Ordering::SeqCst);

            let Some((cc_cfg, _)) = self.run_command(
                in_ctx_phys,
                0,
                (TRB_CONFIGURE_EP << 10) | ((slot_id as u32) << 24),
            ) else {
                continue;
            };
            if cc_cfg != CC_SUCCESS {
                continue;
            }

            // Queue initial Normal TRB (IOC = bit 5, ISP = bit 2) and ring doorbell
            ep_ring.push(buf_phys, mps, (TRB_NORMAL << 10) | (1 << 5) | (1 << 2));
            unsafe {
                self.ring_doorbell(slot_id, dci as u32);
            }

            match kind {
                HidKind::Keyboard => {
                    XHCI_KBD_COUNT.fetch_add(1, Ordering::Relaxed);
                    kprintln!(
                        "[xhci] port {} (route {:#x}) {:04x}:{:04x} USB Keyboard online (if={}, ep={}, mps={})",
                        root_port_id,
                        route_string,
                        vid,
                        pid,
                        iface.iface_num,
                        iface.ep_num,
                        mps
                    );
                }
                HidKind::Mouse => {
                    XHCI_MOUSE_COUNT.fetch_add(1, Ordering::Relaxed);
                    kprintln!(
                        "[xhci] port {} (route {:#x}) {:04x}:{:04x} USB Mouse online (if={}, boot={}, rid={}, x={}b@{}, mps={})",
                        root_port_id,
                        route_string,
                        vid,
                        pid,
                        iface.iface_num,
                        boot_active,
                        mouse_layout.report_id,
                        mouse_layout.x_size,
                        mouse_layout.x_bit,
                        mps
                    );
                }
            }

            self.hid_eps.push(HidEndpoint {
                slot_id,
                root_port_idx: root_port_id.saturating_sub(1),
                dci,
                iface_num: iface.iface_num,
                kind,
                boot_active,
                mouse_layout,
                fallback_layout,
                max_pkt: mps as u16,
                ring: ep_ring,
                buf_phys,
                buf_virt,
                ep0_ring_idx: ep0_idx,
                active: true,
                err_streak: 0,
            });
        }

        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn setup_hub(
        &mut self,
        slot_id: u8,
        ep0_idx: usize,
        root_port_id: u8,
        hub_speed: u32,
        dev_ctx_virt: u64,
        in_ctx_phys: u64,
        in_ctx_virt: u64,
        config_val: u8,
        cfg_buf: &[u8],
        vid: u16,
        pid: u16,
    ) -> Option<()> {
        if !self.control_transfer(ep0_idx, 0x00, 9, config_val as u16, 0, false, 0, None) {
            return None;
        }
        arch::busy_wait_ms(10);

        let ctrl_buf_virt = self.ep0_slots[ep0_idx].ctrl_buf_virt;

        // Read USB 2.0 Hub Descriptor (0x2900) or USB 3.0 Hub Descriptor (0x2A00)
        let desc_type = if hub_speed >= 4 { 0x2A00u16 } else { 0x2900u16 };
        let ok = self.control_transfer(ep0_idx, 0xA0, 6, desc_type, 0, true, 12, None)
            || (desc_type == 0x2A00
                && self.control_transfer(ep0_idx, 0xA0, 6, 0x2900, 0, true, 9, None));
        if !ok {
            return None;
        }

        let (n_ports, hub_chars, pwr_on_2ms) = unsafe {
            let np = core::ptr::read_volatile((ctrl_buf_virt + 2) as *const u8).clamp(1, 15);
            let ch_lo = core::ptr::read_volatile((ctrl_buf_virt + 3) as *const u8) as u16;
            let ch_hi = core::ptr::read_volatile((ctrl_buf_virt + 4) as *const u8) as u16;
            let pwr = core::ptr::read_volatile((ctrl_buf_virt + 5) as *const u8);
            (np, (ch_hi << 8) | ch_lo, pwr)
        };

        // Find optional Hub Status Interrupt IN endpoint so CONFIGURE_EP is universally accepted
        let hub_ep = parse_first_intr_in_ep(cfg_buf);
        let ttt: u32 = if hub_speed == 3 {
            ((hub_chars >> 5) & 0x03) as u32
        } else {
            0
        };

        unsafe {
            core::ptr::write_bytes(in_ctx_virt as *mut u8, 0, 4096);
            let slot_dw0 = self.ctx_read(dev_ctx_virt, 0, 0);
            let slot_dw1 = self.ctx_read(dev_ctx_virt, 0, 1);
            let slot_dw2 = self.ctx_read(dev_ctx_virt, 0, 2);
            let slot_dw3 = self.ctx_read(dev_ctx_virt, 0, 3);

            if let Some((ep_num, mps, interval)) = hub_ep {
                let dci = ep_num * 2 + 1;
                if let Some(hub_ring) = Ring::new() {
                    self.ctx_write(in_ctx_virt, 0, 1, (1 << 0) | (1u32 << dci));
                    // Slot DW0: Context Entries = dci, Hub = 1 (bit 26)
                    self.ctx_write(
                        in_ctx_virt,
                        1,
                        0,
                        (slot_dw0 & !(0x1F << 27)) | ((dci as u32) << 27) | (1 << 26),
                    );
                    // Slot DW1: Number of Ports (bits 24..31)
                    self.ctx_write(
                        in_ctx_virt,
                        1,
                        1,
                        (slot_dw1 & 0x00FF_FFFF) | ((n_ports as u32) << 24),
                    );
                    // Slot DW2: TTT (bits 16..17)
                    self.ctx_write(
                        in_ctx_virt,
                        1,
                        2,
                        (slot_dw2 & !(0x03 << 16)) | (ttt << 16),
                    );
                    self.ctx_write(in_ctx_virt, 1, 3, slot_dw3);

                    let xhci_interval = compute_xhci_interval(hub_speed, interval);
                    let mps32 = (mps as u32).clamp(1, 64);
                    let ep_ctx_idx = 1 + (dci as usize);
                    self.ctx_write(in_ctx_virt, ep_ctx_idx, 0, (xhci_interval as u32) << 16);
                    self.ctx_write(
                        in_ctx_virt,
                        ep_ctx_idx,
                        1,
                        (mps32 << 16) | (7 << 3) | (3 << 1),
                    );
                    let dq = hub_ring.phys | 1;
                    self.ctx_write(in_ctx_virt, ep_ctx_idx, 2, dq as u32);
                    self.ctx_write(in_ctx_virt, ep_ctx_idx, 3, (dq >> 32) as u32);
                    self.ctx_write(in_ctx_virt, ep_ctx_idx, 4, (mps32 << 16) | mps32);
                    // Keep hub_ring frame allocated for controller lifetime
                    core::mem::forget(hub_ring);
                }
            } else {
                self.ctx_write(in_ctx_virt, 0, 1, 1 << 0);
                self.ctx_write(in_ctx_virt, 1, 0, slot_dw0 | (1 << 26));
                self.ctx_write(
                    in_ctx_virt,
                    1,
                    1,
                    (slot_dw1 & 0x00FF_FFFF) | ((n_ports as u32) << 24),
                );
                self.ctx_write(
                    in_ctx_virt,
                    1,
                    2,
                    (slot_dw2 & !(0x03 << 16)) | (ttt << 16),
                );
                self.ctx_write(in_ctx_virt, 1, 3, slot_dw3);
            }
        }
        fence(Ordering::SeqCst);

        let _ = self.run_command(
            in_ctx_phys,
            0,
            (TRB_CONFIGURE_EP << 10) | ((slot_id as u32) << 24),
        );

        kprintln!(
            "[xhci] port {} {:04x}:{:04x} USB Hub online ({} downstream ports, speed={})",
            root_port_id,
            vid,
            pid,
            n_ports,
            hub_speed
        );

        // Power on all downstream hub ports (PORT_POWER = 8)
        for p in 1..=n_ports {
            let _ = self.control_transfer(ep0_idx, 0x23, 3, 8, p as u16, false, 0, None);
        }
        let pwr_wait = ((pwr_on_2ms as u64) * 2).clamp(120, 350);
        arch::busy_wait_ms(pwr_wait);

        // Enumerate each connected downstream port
        for p in 1..=n_ports {
            if !self.control_transfer(ep0_idx, 0xA3, 0, 0, p as u16, true, 4, None) {
                continue;
            }
            let port_st = unsafe {
                let b0 = core::ptr::read_volatile(ctrl_buf_virt as *const u8) as u16;
                let b1 = core::ptr::read_volatile((ctrl_buf_virt + 1) as *const u8) as u16;
                (b1 << 8) | b0
            };
            if (port_st & 0x0001) == 0 {
                continue; // No device attached on this hub port
            }

            // Issue downstream PORT_RESET (feature = 4)
            if !self.control_transfer(ep0_idx, 0x23, 3, 4, p as u16, false, 0, None) {
                continue;
            }
            let rst_dl = Timeout::from_ms(200);
            while !rst_dl.expired() {
                arch::busy_wait_ms(10);
                if self.control_transfer(ep0_idx, 0xA3, 0, 0, p as u16, true, 4, None) {
                    let st = unsafe {
                        let b0 = core::ptr::read_volatile(ctrl_buf_virt as *const u8) as u16;
                        let b1 = core::ptr::read_volatile((ctrl_buf_virt + 1) as *const u8) as u16;
                        let b2 = core::ptr::read_volatile((ctrl_buf_virt + 2) as *const u8) as u16;
                        let b3 = core::ptr::read_volatile((ctrl_buf_virt + 3) as *const u8) as u16;
                        (((b1 << 8) | b0), ((b3 << 8) | b2))
                    };
                    if (st.1 & (1 << 4)) != 0 || (st.0 & (1 << 4)) == 0 {
                        break;
                    }
                }
            }
            // Clear C_PORT_RESET (20) & C_PORT_CONNECTION (16)
            let _ = self.control_transfer(ep0_idx, 0x23, 1, 20, p as u16, false, 0, None);
            let _ = self.control_transfer(ep0_idx, 0x23, 1, 16, p as u16, false, 0, None);
            arch::busy_wait_ms(20);

            if !self.control_transfer(ep0_idx, 0xA3, 0, 0, p as u16, true, 4, None) {
                continue;
            }
            let final_st = unsafe {
                let b0 = core::ptr::read_volatile(ctrl_buf_virt as *const u8) as u16;
                let b1 = core::ptr::read_volatile((ctrl_buf_virt + 1) as *const u8) as u16;
                (b1 << 8) | b0
            };
            if (final_st & 0x0003) != 0x0003 {
                continue; // Not connected + enabled
            }

            let child_speed = if hub_speed >= 4 {
                hub_speed
            } else if (final_st & (1 << 9)) != 0 {
                2 // Low Speed
            } else if (final_st & (1 << 10)) != 0 {
                3 // High Speed
            } else {
                1 // Full Speed
            };

            let (tt_slot, tt_port) = if hub_speed == 3 && child_speed < 3 {
                (slot_id, p)
            } else {
                (0, 0)
            };

            let _ = self.setup_device(root_port_id, child_speed, p as u32, tt_slot, tt_port, 1);
        }

        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn setup_bt_hci(
        &mut self,
        slot_id: u8,
        ep0_idx: usize,
        root_port_id: u8,
        speed: u32,
        dev_ctx_virt: u64,
        in_ctx_phys: u64,
        in_ctx_virt: u64,
        bt_if: ParsedBtIface,
        vid: u16,
        pid: u16,
    ) -> Option<()> {
        // 1. SET_CONFIGURATION
        if !self.control_transfer(ep0_idx, 0x00, 9, bt_if.config_val as u16, 0, false, 0, None) {
            return None;
        }
        arch::busy_wait_ms(10);

        // 2. Allocate Interrupt IN ring + buffer (HCI Events) & optional Bulk IN/OUT (ACL)
        let evt_dci = bt_if.intr_in_ep * 2 + 1;
        if !(3..=31).contains(&evt_dci) {
            return None;
        }
        let mut evt_ring = Ring::new()?;
        let evt_buf_phys = frame::alloc_zeroed_frame()?;
        let evt_buf_virt = phys_to_virt(evt_buf_phys);
        let evt_mps = (bt_if.intr_in_mps as u32).clamp(8, 256);

        let mut add_flags: u32 = (1 << 0) | (1u32 << evt_dci);
        let mut max_dci: u32 = evt_dci as u32;

        let mut acl_in_dci = 0u8;
        let mut acl_in_mps = 0u16;
        let mut acl_in_ring: Option<Ring> = None;
        let mut acl_in_buf_phys = 0u64;
        let mut acl_in_buf_virt = 0u64;
        if let Some((ep, mps)) = bt_if.bulk_in_ep {
            let dci = ep * 2 + 1;
            if (3..=31).contains(&dci) && dci != evt_dci {
                if let (Some(ring), Some(bphys)) = (Ring::new(), frame::alloc_zeroed_frame()) {
                    acl_in_dci = dci;
                    acl_in_mps = mps.clamp(8, 512);
                    acl_in_buf_phys = bphys;
                    acl_in_buf_virt = phys_to_virt(bphys);
                    acl_in_ring = Some(ring);
                    add_flags |= 1u32 << dci;
                    if (dci as u32) > max_dci {
                        max_dci = dci as u32;
                    }
                }
            }
        }

        let mut acl_out_dci = 0u8;
        let mut acl_out_mps = 0u16;
        let mut acl_out_ring: Option<Ring> = None;
        let mut acl_out_buf_phys = 0u64;
        let mut acl_out_buf_virt = 0u64;
        if let Some((ep, mps)) = bt_if.bulk_out_ep {
            let dci = ep * 2;
            if (2..=31).contains(&dci) {
                if let (Some(ring), Some(bphys)) = (Ring::new(), frame::alloc_zeroed_frame()) {
                    acl_out_dci = dci;
                    acl_out_mps = mps.clamp(8, 512);
                    acl_out_buf_phys = bphys;
                    acl_out_buf_virt = phys_to_virt(bphys);
                    acl_out_ring = Some(ring);
                    add_flags |= 1u32 << dci;
                    if (dci as u32) > max_dci {
                        max_dci = dci as u32;
                    }
                }
            }
        }

        // 3. Configure xHCI endpoints (Interrupt IN + Bulk IN + Bulk OUT) in a single CONFIGURE_EP command
        let evt_interval = compute_xhci_interval(speed, bt_if.intr_in_interval);
        unsafe {
            core::ptr::write_bytes(in_ctx_virt as *mut u8, 0, 4096);
            self.ctx_write(in_ctx_virt, 0, 1, add_flags);
            let slot_dw0 = self.ctx_read(dev_ctx_virt, 0, 0);
            let slot_dw1 = self.ctx_read(dev_ctx_virt, 0, 1);
            let slot_dw2 = self.ctx_read(dev_ctx_virt, 0, 2);
            let slot_dw3 = self.ctx_read(dev_ctx_virt, 0, 3);
            self.ctx_write(in_ctx_virt, 1, 0, (slot_dw0 & !(0x1F << 27)) | (max_dci << 27));
            self.ctx_write(in_ctx_virt, 1, 1, slot_dw1);
            self.ctx_write(in_ctx_virt, 1, 2, slot_dw2);
            self.ctx_write(in_ctx_virt, 1, 3, slot_dw3);

            // Interrupt IN Endpoint Context (EP Type = 7)
            let ei = 1 + (evt_dci as usize);
            self.ctx_write(in_ctx_virt, ei, 0, (evt_interval as u32) << 16);
            self.ctx_write(in_ctx_virt, ei, 1, (evt_mps << 16) | (7 << 3) | (3 << 1));
            let dq = evt_ring.phys | 1;
            self.ctx_write(in_ctx_virt, ei, 2, dq as u32);
            self.ctx_write(in_ctx_virt, ei, 3, (dq >> 32) as u32);
            self.ctx_write(in_ctx_virt, ei, 4, (evt_mps << 16) | evt_mps);

            // Bulk IN Endpoint Context (EP Type = 6)
            if let Some(ref ring) = acl_in_ring {
                let bi = 1 + (acl_in_dci as usize);
                let mps32 = acl_in_mps as u32;
                self.ctx_write(in_ctx_virt, bi, 0, 0);
                self.ctx_write(in_ctx_virt, bi, 1, (mps32 << 16) | (6 << 3) | (3 << 1));
                let bdq = ring.phys | 1;
                self.ctx_write(in_ctx_virt, bi, 2, bdq as u32);
                self.ctx_write(in_ctx_virt, bi, 3, (bdq >> 32) as u32);
                self.ctx_write(in_ctx_virt, bi, 4, mps32.max(64));
            }

            // Bulk OUT Endpoint Context (EP Type = 2)
            if let Some(ref ring) = acl_out_ring {
                let bo = 1 + (acl_out_dci as usize);
                let mps32 = acl_out_mps as u32;
                self.ctx_write(in_ctx_virt, bo, 0, 0);
                self.ctx_write(in_ctx_virt, bo, 1, (mps32 << 16) | (2 << 3) | (3 << 1));
                let bdq = ring.phys | 1;
                self.ctx_write(in_ctx_virt, bo, 2, bdq as u32);
                self.ctx_write(in_ctx_virt, bo, 3, (bdq >> 32) as u32);
                self.ctx_write(in_ctx_virt, bo, 4, mps32.max(64));
            }
        }
        fence(Ordering::SeqCst);

        let (cc_cfg, _) = self.run_command(
            in_ctx_phys,
            0,
            (TRB_CONFIGURE_EP << 10) | ((slot_id as u32) << 24),
        )?;
        if cc_cfg != CC_SUCCESS {
            kprintln!(
                "[xhci] port {} {:04x}:{:04x} BT CONFIGURE_EP failed (cc={})",
                root_port_id,
                vid,
                pid,
                cc_cfg
            );
            return None;
        }

        // 4. Arm Interrupt IN (HCI Events) & Bulk IN (ACL RX) immediately
        evt_ring.push(evt_buf_phys, evt_mps, (TRB_NORMAL << 10) | (1 << 5) | (1 << 2));
        unsafe {
            self.ring_doorbell(slot_id, evt_dci as u32);
        }
        if let Some(ref mut ring) = acl_in_ring {
            ring.push(acl_in_buf_phys, 512, (TRB_NORMAL << 10) | (1 << 5) | (1 << 2));
            unsafe {
                self.ring_doorbell(slot_id, acl_in_dci as u32);
            }
        }

        self.bt_dev = Some(BtUsbDevice {
            slot_id,
            root_port_idx: root_port_id.saturating_sub(1),
            ep0_ring_idx: ep0_idx,
            iface_num: bt_if.iface_num,
            evt_dci,
            evt_mps: evt_mps as u16,
            evt_ring,
            evt_buf_phys,
            evt_buf_virt,
            evt_reasm: [0u8; 264],
            evt_reasm_len: 0,
            evt_rx_queue: VecDeque::with_capacity(16),
            acl_in_dci,
            acl_in_ring,
            acl_in_buf_phys,
            acl_in_buf_virt,
            acl_rx_queue: VecDeque::with_capacity(8),
            acl_out_dci,
            acl_out_ring,
            acl_out_buf_phys,
            acl_out_buf_virt,
            active: true,
            err_streak: 0,
        });

        kprintln!(
            "[xhci] port {} {:04x}:{:04x} USB Bluetooth HCI bound (if={}, evt_ep={}, acl_in={}, acl_out={})",
            root_port_id,
            vid,
            pid,
            bt_if.iface_num,
            bt_if.intr_in_ep,
            acl_in_dci / 2,
            acl_out_dci / 2
        );

        let fallback_bd = [
            (pid & 0xFF) as u8,
            (pid >> 8) as u8,
            (vid & 0xFF) as u8,
            (vid >> 8) as u8,
            root_port_id,
            0x23,
        ];
        crate::drivers::bt_hci::register_usb_hci(vid, pid, 0x08, fallback_bd);
        Some(())
    }

    fn bt_send_cmd_inner(&mut self, cmd: &[u8]) -> bool {
        let Some((ep0_idx, iface_num)) = self.bt_dev.as_ref().and_then(|b| {
            if b.active {
                Some((b.ep0_ring_idx, b.iface_num))
            } else {
                None
            }
        }) else {
            return false;
        };
        if cmd.len() < 3 || cmd.len() > 260 {
            return false;
        }
        // USB Bluetooth HCI Command Transport: Class Request OUT (0x20), bRequest=0, wValue=0, wIndex=iface
        self.control_transfer(
            ep0_idx,
            0x20,
            0x00,
            0x0000,
            iface_num as u16,
            false,
            cmd.len() as u16,
            Some(cmd),
        )
    }

    fn bt_send_acl_inner(&mut self, pkt: &[u8]) -> bool {
        let (slot_id, dci, trb_phys) = {
            let Some(ref mut bt) = self.bt_dev else {
                return false;
            };
            if !bt.active || bt.acl_out_dci == 0 || pkt.is_empty() || pkt.len() > 1024 {
                return false;
            }
            let Some(ref mut ring) = bt.acl_out_ring else {
                return false;
            };
            unsafe {
                core::ptr::copy_nonoverlapping(pkt.as_ptr(), bt.acl_out_buf_virt as *mut u8, pkt.len());
            }
            let tp = ring.push(
                bt.acl_out_buf_phys,
                pkt.len() as u32,
                (TRB_NORMAL << 10) | (1 << 5),
            );
            (bt.slot_id, bt.acl_out_dci, tp)
        };
        unsafe {
            self.ring_doorbell(slot_id, dci as u32);
        }
        let dl = Timeout::from_ms(200);
        while !dl.expired() {
            if let Some(ev) = self.pop_event() {
                let ev_type = (ev.control >> 10) & 0x3F;
                if ev_type == TRB_TRANSFER_EVENT {
                    let ev_slot = ((ev.control >> 24) & 0xFF) as u8;
                    let ev_dci = ((ev.control >> 16) & 0x1F) as u8;
                    if ev_slot == slot_id && ev_dci == dci && ev.param == trb_phys {
                        let cc = ((ev.status >> 24) & 0xFF) as u8;
                        return cc == CC_SUCCESS || cc == CC_SHORT_PACKET;
                    }
                    self.handle_bt_transfer_event(ev);
                }
            } else {
                core::hint::spin_loop();
            }
        }
        false
    }

    fn poll_events(&mut self) {
        let mut need_reset_ep: Option<(u8, u8, u64)> = None;

        for _ in 0..32 {
            let Some(ev) = self.pop_event() else {
                break;
            };
            let ev_type = (ev.control >> 10) & 0x3F;

            if ev_type == TRB_PORT_STATUS_CHANGE {
                let port_id = ((ev.param >> 24) & 0xFF) as u8;
                if port_id >= 1 && port_id <= self.max_ports {
                    let idx = (port_id - 1) as usize;
                    let off = 0x400 + idx * 0x10;
                    let ps = unsafe { self.rd32(self.op_base, off) };
                    // Acknowledge CSC/PRC/PEC change bits
                    unsafe {
                        self.wr32(
                            self.op_base,
                            off,
                            (ps & 0x0E00_0200) | (1 << 17) | (1 << 18) | (1 << 21),
                        );
                    }
                    if (ps & 1) == 0 {
                        self.port_connected[idx] = false;
                        self.hotplug_mask &= !(1u32 << idx);
                        for ep in self.hid_eps.iter_mut() {
                            if ep.root_port_idx as usize == idx {
                                ep.active = false;
                            }
                        }
                        if let Some(ref mut bt) = self.bt_dev {
                            if bt.root_port_idx as usize == idx {
                                bt.active = false;
                            }
                        }
                    } else if !self.port_connected[idx] {
                        self.hotplug_mask |= 1u32 << idx;
                        self.hotplug_ready_tsc = arch::rdtsc().wrapping_add(arch::ticks_for_us(180_000));
                    }
                }
                continue;
            }

            if ev_type != TRB_TRANSFER_EVENT {
                continue;
            }
            if self.handle_bt_transfer_event(ev) {
                continue;
            }
            let slot_id = ((ev.control >> 24) & 0xFF) as u8;
            let dci = ((ev.control >> 16) & 0x1F) as u8;
            let cc = ((ev.status >> 24) & 0xFF) as u8;
            let residual = (ev.status & 0x00FF_FFFF) as usize;

            if let Some(ep) = self
                .hid_eps
                .iter_mut()
                .find(|e| e.active && e.slot_id == slot_id && e.dci == dci)
            {
                if cc == CC_SUCCESS || cc == CC_SHORT_PACKET {
                    ep.err_streak = 0;
                    let transferred = (ep.max_pkt as usize).saturating_sub(residual);
                    let mut report = [0u8; 64];
                    let copy_len = transferred.min(report.len());
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            ep.buf_virt as *const u8,
                            report.as_mut_ptr(),
                            copy_len,
                        );
                    }
                    match ep.kind {
                        HidKind::Keyboard if copy_len >= 8 => {
                            let mut krep = [0u8; 8];
                            krep.copy_from_slice(&report[..8]);
                            keyboard::push_hid_boot_report(&krep);
                        }
                        HidKind::Mouse if copy_len >= 3 => {
                            let slice = &report[..copy_len];
                            if ep.boot_active {
                                // Handle dongles that ACK SET_PROTOCOL(0) yet emit Report-ID packets
                                if ep.fallback_layout.valid
                                    && ep.fallback_layout.report_id != 0
                                    && copy_len > 4
                                    && slice[0] == ep.fallback_layout.report_id
                                {
                                    if let Some((btns, dx, dy, dz, is_abs)) =
                                        ep.fallback_layout.decode(slice)
                                    {
                                        dispatch_mouse_sample(
                                            &ep.fallback_layout,
                                            btns,
                                            dx,
                                            dy,
                                            dz,
                                            is_abs,
                                        );
                                    }
                                } else {
                                    let buttons = slice[0] & 0x07;
                                    let dx = slice[1] as i8 as i32;
                                    let dy = slice[2] as i8 as i32;
                                    let dz = if copy_len >= 4 { slice[3] as i8 as i32 } else { 0 };
                                    mouse::push_relative(dx, dy, dz, buttons);
                                }
                            } else if let Some((btns, dx, dy, dz, is_abs)) =
                                ep.mouse_layout.decode(slice)
                            {
                                dispatch_mouse_sample(
                                    &ep.mouse_layout,
                                    btns,
                                    dx,
                                    dy,
                                    dz,
                                    is_abs,
                                );
                            }
                        }
                        _ => {}
                    }

                    // Re-arm the next Interrupt IN transfer immediately
                    let mps = ep.max_pkt as u32;
                    let buf_phys = ep.buf_phys;
                    ep.ring
                        .push(buf_phys, mps, (TRB_NORMAL << 10) | (1 << 5) | (1 << 2));
                    unsafe {
                        self.ring_doorbell(slot_id, dci as u32);
                    }
                } else if cc == CC_STALL_ERROR || cc == CC_USB_TX_ERROR {
                    ep.err_streak = ep.err_streak.saturating_add(1);
                    if ep.err_streak <= 3 {
                        let mps = ep.max_pkt as u32;
                        let buf_phys = ep.buf_phys;
                        let dq = ep.ring.enqueue_ptr_with_cycle();
                        ep.ring
                            .push(buf_phys, mps, (TRB_NORMAL << 10) | (1 << 5) | (1 << 2));
                        need_reset_ep = Some((slot_id, dci, dq));
                    } else {
                        ep.active = false;
                    }
                }
            }
        }

        if let Some((slot_id, dci, dq)) = need_reset_ep {
            let _ = self.run_command(
                0,
                0,
                (TRB_RESET_EP << 10) | ((dci as u32) << 16) | ((slot_id as u32) << 24),
            );
            let _ = self.run_command(
                dq,
                0,
                (TRB_SET_TR_DEQUEUE << 10) | ((dci as u32) << 16) | ((slot_id as u32) << 24),
            );
            unsafe {
                self.ring_doorbell(slot_id, dci as u32);
            }
        }

        // Periodic cheap root-port connect scan (~once per second) to catch late-powering mice
        let now = arch::rdtsc();
        if now.wrapping_sub(self.last_port_scan_tsc) >= arch::ticks_for_us(1_000_000) {
            self.last_port_scan_tsc = now;
            for idx in 0..(self.max_ports as usize) {
                let ps = unsafe { self.rd32(self.op_base, 0x400 + idx * 0x10) };
                if (ps & 1) == 0 {
                    if self.port_connected[idx] {
                        self.port_connected[idx] = false;
                        for ep in self.hid_eps.iter_mut() {
                            if ep.root_port_idx as usize == idx {
                                ep.active = false;
                            }
                        }
                    }
                } else if !self.port_connected[idx] && (self.hotplug_mask & (1u32 << idx)) == 0 {
                    self.hotplug_mask |= 1u32 << idx;
                    self.hotplug_ready_tsc = now.wrapping_add(arch::ticks_for_us(180_000));
                }
            }
        }

        // Process debounced hot-plug ports once settle window elapses
        if self.hotplug_mask != 0 && now.wrapping_sub(self.hotplug_ready_tsc) < (1u64 << 63) {
            let mask = self.hotplug_mask;
            self.hotplug_mask = 0;
            for idx in 0..(self.max_ports as usize) {
                if (mask & (1u32 << idx)) != 0 && !self.port_connected[idx] {
                    self.enumerate_root_port(idx as u8);
                }
            }
        }
    }

    fn update_kbd_leds(&mut self, ps2_led_mask: u8) {
        // Convert PS/2 LED bit order (0=Scroll, 1=Num, 2=Caps) -> USB HID bit order (0=Num, 1=Caps, 2=Scroll)
        let usb_leds = ((ps2_led_mask >> 1) & 1)
            | (((ps2_led_mask >> 2) & 1) << 1)
            | ((ps2_led_mask & 1) << 2);
        let targets: Vec<(usize, u8)> = self
            .hid_eps
            .iter()
            .filter(|e| e.active && e.kind == HidKind::Keyboard)
            .map(|e| (e.ep0_ring_idx, e.iface_num))
            .collect();
        for (ep0_idx, iface_num) in targets {
            let _ = self.control_transfer(
                ep0_idx,
                0x21,
                0x09,   // SET_REPORT
                0x0200, // Output Report, ID 0
                iface_num as u16,
                false,
                1,
                Some(&[usb_leds]),
            );
        }
    }
}

#[inline]
fn dispatch_mouse_sample(
    layout: &HidMouseLayout,
    buttons: u8,
    dx: i32,
    dy: i32,
    dz: i32,
    is_abs: bool,
) {
    if is_abs {
        let rx = (layout.x_max - layout.x_min).max(1);
        let ry = (layout.y_max - layout.y_min).max(1);
        let ax = (dx - layout.x_min).clamp(0, rx);
        let ay = (dy - layout.y_min).clamp(0, ry);
        mouse::push_absolute(ax, ay, rx, ry, buttons, dz);
    } else {
        mouse::push_relative(dx, dy, dz, buttons);
    }
}

/// Compute xHCI Endpoint Context `Interval` value per xHCI Spec Section 6.2.3.6.
fn compute_xhci_interval(speed: u32, b_interval: u8) -> u8 {
    let raw = b_interval.max(1);
    if speed >= 3 {
        // HS / SS: 2^(bInterval - 1) * 125 us
        (raw - 1).min(15)
    } else {
        // FS / LS: bInterval is in 1 ms frames -> convert to 125 us microframes (x8)
        let mf = (raw as u32) * 8;
        let mut exp = 3u8;
        while exp < 10 && (1u32 << (exp + 1)) <= mf {
            exp += 1;
        }
        exp
    }
}

/// Find the first Interrupt IN endpoint in a Hub configuration descriptor.
fn parse_first_intr_in_ep(buf: &[u8]) -> Option<(u8, u16, u8)> {
    let mut off = 0usize;
    while off + 2 <= buf.len() {
        let len = buf[off] as usize;
        let dtype = buf[off + 1];
        if len < 2 || off + len > buf.len() {
            break;
        }
        if dtype == 5 && len >= 7 {
            let ep_addr = buf[off + 2];
            let attrs = buf[off + 3];
            if (ep_addr & 0x80) != 0 && (attrs & 0x03) == 0x03 {
                let ep_num = ep_addr & 0x0F;
                let max_pkt = (buf[off + 4] as u16) | ((buf[off + 5] as u16) << 8);
                let interval = buf[off + 6];
                if (1..=15).contains(&ep_num) {
                    return Some((ep_num, max_pkt, interval));
                }
            }
        }
        off += len;
    }
    None
}

/// Walk a USB Configuration Descriptor blob to extract all HID interfaces
/// (Boot Keyboard, Boot Mouse, and Generic Report-Protocol HID interfaces).
fn parse_hid_interfaces(buf: &[u8]) -> Vec<ParsedHidIface> {
    let mut out = Vec::new();
    if buf.len() < 9 || buf[1] != 2 {
        return out;
    }
    let config_val = buf[5].max(1);
    let mut off = 0usize;
    // (iface_num, proto, is_boot, hid_report_desc_len)
    let mut cur_iface: Option<(u8, u8, bool, u16)> = None;

    while off + 2 <= buf.len() {
        let len = buf[off] as usize;
        let dtype = buf[off + 1];
        if len < 2 || off + len > buf.len() {
            break;
        }
        if dtype == 4 && len >= 9 {
            // Interface Descriptor
            let iface_num = buf[off + 2];
            let alt = buf[off + 3];
            let class = buf[off + 5];
            let subclass = buf[off + 6];
            let proto = buf[off + 7];
            cur_iface = None;
            if alt == 0 && class == 0x03 {
                let is_boot = subclass == 0x01 && (proto == 0x01 || proto == 0x02);
                let norm_proto = if proto == 0x01 || proto == 0x02 { proto } else { 0 };
                cur_iface = Some((iface_num, norm_proto, is_boot, 0));
            }
        } else if dtype == 0x21 && len >= 9 {
            // HID Class Descriptor: wDescriptorLength at bytes 7..9 for Report Descriptor (0x22)
            if let Some(ref mut cur) = cur_iface {
                let rtype = buf[off + 6];
                let rlen = (buf[off + 7] as u16) | ((buf[off + 8] as u16) << 8);
                if rtype == 0x22 && rlen > 0 {
                    cur.3 = rlen;
                }
            }
        } else if dtype == 5 && len >= 7 {
            // Endpoint Descriptor
            if let Some((iface_num, proto, is_boot, rlen)) = cur_iface {
                let ep_addr = buf[off + 2];
                let attrs = buf[off + 3];
                let is_in = (ep_addr & 0x80) != 0;
                let is_intr = (attrs & 0x03) == 0x03;
                if is_in && is_intr {
                    let ep_num = ep_addr & 0x0F;
                    let max_pkt = (buf[off + 4] as u16) | ((buf[off + 5] as u16) << 8);
                    let interval = buf[off + 6];
                    if (1..=15).contains(&ep_num) && max_pkt >= 3 {
                        out.push(ParsedHidIface {
                            config_val,
                            iface_num,
                            proto,
                            is_boot,
                            ep_num,
                            max_pkt,
                            interval,
                            hid_report_desc_len: rlen,
                        });
                        cur_iface = None; // Take first Interrupt IN endpoint per interface
                    }
                }
            }
        }
        off += len;
    }
    out
}

/// Walk a USB Configuration Descriptor blob to find a Bluetooth HCI Primary Controller interface
/// (`Class 0xE0:0x01:0x01` or device-level BT class) and extract its Interrupt IN (HCI Event) and
/// Bulk IN/OUT (ACL) endpoints.
fn parse_bt_hci_iface(buf: &[u8], dev_is_bt: bool) -> Option<ParsedBtIface> {
    if buf.len() < 9 || buf[1] != 2 {
        return None;
    }
    let config_val = buf[5].max(1);
    let mut off = 0usize;
    let mut in_bt_iface = false;
    let mut iface_num = 0u8;
    let mut intr_in: Option<(u8, u16, u8)> = None;
    let mut bulk_in: Option<(u8, u16)> = None;
    let mut bulk_out: Option<(u8, u16)> = None;

    while off + 2 <= buf.len() {
        let len = buf[off] as usize;
        let dtype = buf[off + 1];
        if len < 2 || off + len > buf.len() {
            break;
        }
        if dtype == 4 && len >= 9 {
            let num = buf[off + 2];
            let alt = buf[off + 3];
            let class = buf[off + 5];
            let subclass = buf[off + 6];
            let proto = buf[off + 7];
            let is_bt_if = alt == 0
                && ((class == 0xE0 && subclass == 0x01 && proto == 0x01)
                    || (dev_is_bt && num == 0));
            if is_bt_if && intr_in.is_none() {
                in_bt_iface = true;
                iface_num = num;
            } else if in_bt_iface && intr_in.is_some() {
                break;
            } else {
                in_bt_iface = false;
            }
        } else if dtype == 5 && len >= 7 && in_bt_iface {
            let ep_addr = buf[off + 2];
            let attrs = buf[off + 3] & 0x03;
            let ep_num = ep_addr & 0x0F;
            let is_in = (ep_addr & 0x80) != 0;
            let mps = (buf[off + 4] as u16) | ((buf[off + 5] as u16) << 8);
            let interval = buf[off + 6];
            if (1..=15).contains(&ep_num) {
                if attrs == 0x03 && is_in && intr_in.is_none() {
                    intr_in = Some((ep_num, mps.max(16), interval));
                } else if attrs == 0x02 && is_in && bulk_in.is_none() {
                    bulk_in = Some((ep_num, mps.max(64)));
                } else if attrs == 0x02 && !is_in && bulk_out.is_none() {
                    bulk_out = Some((ep_num, mps.max(64)));
                }
            }
        }
        off += len;
    }

    let (intr_in_ep, intr_in_mps, intr_in_interval) = intr_in?;
    Some(ParsedBtIface {
        config_val,
        iface_num,
        intr_in_ep,
        intr_in_mps,
        intr_in_interval,
        bulk_in_ep: bulk_in,
        bulk_out_ep: bulk_out,
    })
}

/// Probe all PCI USB xHCI controllers (`0x0C:0x03:0x30`) and bring up connected USB HID & Bluetooth HCI devices.
/// Returns `(controllers_online, usb_keyboards, usb_mice)`.
pub fn init() -> (usize, usize, usize) {
    let devices = drivers::snapshot_devices();
    let mut found = Vec::new();
    for dev in &devices {
        if dev.class_code == 0x0C && dev.subclass == 0x03 && dev.prog_if == 0x30 {
            if let Some(ctrl) = XhciController::probe_and_init(dev) {
                found.push(ctrl);
            }
        }
    }

    let ctrl_count = found.len();
    let kbd_count = XHCI_KBD_COUNT.load(Ordering::Relaxed);
    let mouse_count = XHCI_MOUSE_COUNT.load(Ordering::Relaxed);

    if ctrl_count > 0 {
        *XHCI.lock() = found;
        XHCI_ACTIVE.store(true, Ordering::SeqCst);
        drivers::register(DriverInfo {
            name: "xhci-usb-hid",
            category: "input",
            domain: DriverDomain::InKernel,
            active: true,
        });
    }

    (ctrl_count, kbd_count, mouse_count)
}

/// Fast non-blocking poll of all active xHCI Event Rings (zero-cost single atomic check when absent).
pub fn poll() {
    if !XHCI_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    let mut has_bt_evts = false;
    {
        let Some(mut ctrls) = XHCI.try_lock() else {
            return;
        };
        for c in ctrls.iter_mut() {
            c.poll_events();
            if let Some(ref bt) = c.bt_dev {
                if !bt.evt_rx_queue.is_empty() || !bt.acl_rx_queue.is_empty() {
                    has_bt_evts = true;
                }
            }
        }
    }
    if has_bt_evts {
        crate::drivers::bt_hci::poll_events();
    }
}

/// Pump xHCI events once (blocking lock) for synchronous Bluetooth HCI command/response exchanges.
pub fn bt_pump() {
    if !XHCI_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    let mut ctrls = XHCI.lock();
    for c in ctrls.iter_mut() {
        c.poll_events();
    }
}

/// Transmit a raw Bluetooth HCI Command packet (`[ocf/ogf_lo, ogf_hi, param_len, params...]`) via EP0 Control OUT.
pub fn bt_send_cmd(cmd: &[u8]) -> bool {
    if !XHCI_ACTIVE.load(Ordering::Relaxed) {
        return false;
    }
    let mut ctrls = XHCI.lock();
    for c in ctrls.iter_mut() {
        if c.bt_dev.as_ref().is_some_and(|b| b.active) {
            return c.bt_send_cmd_inner(cmd);
        }
    }
    false
}

/// Pop the next reassembled Bluetooth HCI Event packet received on the Interrupt IN endpoint.
pub fn bt_pop_event(out: &mut [u8]) -> Option<usize> {
    if !XHCI_ACTIVE.load(Ordering::Relaxed) {
        return None;
    }
    let mut ctrls = XHCI.lock();
    for c in ctrls.iter_mut() {
        if let Some(ref mut bt) = c.bt_dev {
            if let Some((pkt, len)) = bt.evt_rx_queue.pop_front() {
                let n = len.min(out.len());
                out[..n].copy_from_slice(&pkt[..n]);
                return Some(n);
            }
        }
    }
    None
}

/// Transmit a Bluetooth ACL Data packet over the Bulk OUT endpoint.
pub fn bt_send_acl(pkt: &[u8]) -> bool {
    if !XHCI_ACTIVE.load(Ordering::Relaxed) {
        return false;
    }
    let mut ctrls = XHCI.lock();
    for c in ctrls.iter_mut() {
        if c.bt_dev.as_ref().is_some_and(|b| b.active && b.acl_out_dci != 0) {
            return c.bt_send_acl_inner(pkt);
        }
    }
    false
}

/// Pop the next Bluetooth ACL Data packet received on the Bulk IN endpoint.
pub fn bt_pop_acl(out: &mut [u8]) -> Option<usize> {
    if !XHCI_ACTIVE.load(Ordering::Relaxed) {
        return None;
    }
    let mut ctrls = XHCI.lock();
    for c in ctrls.iter_mut() {
        if let Some(ref mut bt) = c.bt_dev {
            if let Some((pkt, len)) = bt.acl_rx_queue.pop_front() {
                let n = len.min(out.len());
                out[..n].copy_from_slice(&pkt[..n]);
                return Some(n);
            }
        }
    }
    None
}

/// Synchronize keyboard LED state (Caps/Num/Scroll Lock) to all attached USB HID Boot Keyboards.
pub fn set_keyboard_leds(ps2_led_mask: u8) {
    if !XHCI_ACTIVE.load(Ordering::Relaxed) || XHCI_KBD_COUNT.load(Ordering::Relaxed) == 0 {
        return;
    }
    let Some(mut ctrls) = XHCI.try_lock() else {
        return;
    };
    for c in ctrls.iter_mut() {
        c.update_kbd_leds(ps2_led_mask);
    }
}
