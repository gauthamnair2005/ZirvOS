//! Pure-Rust USB 3.x xHCI Host Controller & USB HID Boot Keyboard / Mouse Driver (`#![no_std]`).
//!
//! Supports both real Intel PCH xHCI controllers (e.g., 10th-Gen Comet Lake `PCI 00:14.0`,
//! 64-byte contexts `CSZ=1`, `USBLEGSUP` UEFI-to-OS BIOS handoff, Scratchpad buffers,
//! USB 2.0/3.x root ports, composite keyboard+mouse dongles) and QEMU `qemu-xhci`
//! (`-device qemu-xhci -device usb-kbd -device usb-mouse`).

use alloc::vec::Vec;
use crate::drivers::{self, keyboard, mouse, pci, DriverDomain, DriverInfo};
use crate::mm::{self, frame, phys_to_virt};
use crate::sync::IrqSpinLock;
use core::sync::atomic::{fence, AtomicBool, Ordering};

const RING_TRBS: usize = 256; // 256 * 16 bytes = 4096 bytes (exact 4 KiB page)
const MAX_HID_EPS: usize = 16;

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
const TRB_TRANSFER_EVENT: u32 = 32;
const TRB_CMD_COMPLETE: u32 = 33;

// xHCI Completion Codes
const CC_SUCCESS: u8 = 1;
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
        fence(Ordering::SeqCst);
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
    dci: u8,
    iface_num: u8,
    kind: HidKind,
    max_pkt: u16,
    ring: Ring,
    buf_phys: u64,
    buf_virt: u64,
    ep0_ring_idx: usize,
}

struct Ep0Slot {
    slot_id: u8,
    ring: Ring,
    ctrl_buf_phys: u64,
    ctrl_buf_virt: u64,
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
}

static XHCI: IrqSpinLock<Vec<XhciController>> = IrqSpinLock::new(Vec::new());
static XHCI_ACTIVE: AtomicBool = AtomicBool::new(false);
static XHCI_KBD_COUNT: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static XHCI_MOUSE_COUNT: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

#[inline]
fn delay_spins(n: u32) {
    for _ in 0..n {
        core::hint::spin_loop();
    }
}

#[derive(Clone, Copy)]
struct ParsedHidIface {
    config_val: u8,
    iface_num: u8,
    kind: HidKind,
    is_boot: bool,
    ep_num: u8,
    max_pkt: u16,
    interval: u8,
}

impl XhciController {
    #[inline]
    unsafe fn rd32(&self, base: u64, off: usize) -> u32 {
        core::ptr::read_volatile((base + off as u64) as *const u32)
    }

    #[inline]
    unsafe fn wr32(&self, base: u64, off: usize, val: u32) {
        core::ptr::write_volatile((base + off as u64) as *mut u32, val);
    }

    #[inline]
    unsafe fn wr64(&self, base: u64, off: usize, val: u64) {
        // xHCI allows 2x 32-bit writes (low then high) for 64-bit registers on all controllers
        core::ptr::write_volatile((base + off as u64) as *mut u32, val as u32);
        core::ptr::write_volatile((base + off as u64 + 4) as *mut u32, (val >> 32) as u32);
    }

    #[inline]
    unsafe fn ring_doorbell(&self, slot_id: u8, target: u32) {
        fence(Ordering::SeqCst);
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
                // Wait for BIOS Owned Semaphore (bit 16) to clear
                for _ in 0..500_000 {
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

    /// Submit a Command TRB on the Command Ring and wait synchronously (bounded timeout)
    /// for its matching Command Completion Event.
    fn run_command(&mut self, param: u64, status: u32, control: u32) -> Option<(u8, u8)> {
        let cmd_phys = self.cmd_ring.push(param, status, control);
        unsafe {
            self.ring_doorbell(0, 0);
        }
        for _ in 0..800_000 {
            if let Some(ev) = self.pop_event() {
                let ev_type = (ev.control >> 10) & 0x3F;
                if ev_type == TRB_CMD_COMPLETE && ev.param == cmd_phys {
                    let cc = ((ev.status >> 24) & 0xFF) as u8;
                    let slot_id = ((ev.control >> 24) & 0xFF) as u8;
                    return Some((cc, slot_id));
                }
            } else {
                core::hint::spin_loop();
            }
        }
        None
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

        if let Some(src) = out_payload {
            let n = src.len().min(512);
            unsafe {
                core::ptr::copy_nonoverlapping(src.as_ptr(), buf_virt as *mut u8, n);
            }
        } else if data_in && data_len > 0 {
            unsafe {
                core::ptr::write_bytes(buf_virt as *mut u8, 0, (data_len as usize).min(512));
            }
        }

        let setup_pkt: u64 = (bm_req_type as u64)
            | ((b_request as u64) << 8)
            | ((w_value as u64) << 16)
            | ((w_index as u64) << 32)
            | ((data_len as u64) << 48);

        let trt: u32 = if data_len == 0 {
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
            if data_len > 0 {
                let dir_bit = if data_in { 1u32 << 16 } else { 0 };
                ep0.ring.push(
                    buf_phys,
                    data_len as u32,
                    (TRB_DATA << 10) | dir_bit,
                );
            }
            // 3. Status Stage TRB (DIR = IN if no-data or OUT-data; DIR = OUT if IN-data; IOC = bit 5)
            let status_dir = if data_len > 0 && data_in { 0 } else { 1u32 << 16 };
            ep0.ring
                .push(0, 0, (TRB_STATUS << 10) | status_dir | (1 << 5))
        };

        unsafe {
            self.ring_doorbell(slot_id, 1); // DCI 1 = EP0
        }

        for _ in 0..800_000 {
            if let Some(ev) = self.pop_event() {
                let ev_type = (ev.control >> 10) & 0x3F;
                if ev_type == TRB_TRANSFER_EVENT {
                    let ev_slot = ((ev.control >> 24) & 0xFF) as u8;
                    let ev_dci = ((ev.control >> 16) & 0x1F) as u8;
                    let cc = ((ev.status >> 24) & 0xFF) as u8;
                    if ev_slot == slot_id && ev_dci == 1 && ev.param == status_trb_phys {
                        return cc == CC_SUCCESS || cc == CC_SHORT_PACKET;
                    }
                    // Also handle early error on Setup/Data stage for this EP0
                    if ev_slot == slot_id && ev_dci == 1 && cc != CC_SUCCESS && cc != CC_SHORT_PACKET {
                        return false;
                    }
                }
            } else {
                core::hint::spin_loop();
            }
        }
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
            for _ in 0..500_000 {
                if (core::ptr::read_volatile((op_base + 0x04) as *const u32) & 1) != 0 {
                    break;
                }
                core::hint::spin_loop();
            }

            // 3. Reset controller (HCRST bit 1) and wait for HCRST == 0 && CNR (bit 11) == 0
            core::ptr::write_volatile(op_base as *mut u32, 1 << 1);
            for _ in 0..1_000_000 {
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
            for _ in 0..500_000 {
                if (ctrl.rd32(op_base, 0x04) & 1) == 0 {
                    break;
                }
                core::hint::spin_loop();
            }
            if (ctrl.rd32(op_base, 0x04) & 1) != 0 {
                return None;
            }

            // Allow root hub ports a short settle delay after controller start
            delay_spins(150_000);

            // 7. Enumerate all connected root hub ports for USB HID keyboards & mice
            ctrl.enumerate_ports();
            Some(ctrl)
        }
    }

    fn enumerate_ports(&mut self) {
        for port_idx in 0..self.max_ports {
            let port_id = port_idx + 1;
            let port_off = 0x400 + (port_idx as usize) * 0x10;
            let portsc = unsafe { self.rd32(self.op_base, port_off) };
            // Check CCS (bit 0 = Current Connect Status)
            if (portsc & 1) == 0 {
                continue;
            }

            // If USB 1.x/2.x port isn't enabled yet, issue Port Reset (PR = bit 4)
            if (portsc & (1 << 1)) == 0 {
                unsafe {
                    let preserve = portsc & 0x0E00_0200; // Preserve PP (bit 9) & wake enables
                    self.wr32(self.op_base, port_off, preserve | (1 << 4));
                }
                for _ in 0..600_000 {
                    let ps = unsafe { self.rd32(self.op_base, port_off) };
                    if (ps & (1 << 21)) != 0 || ((ps & (1 << 4)) == 0 && (ps & (1 << 1)) != 0) {
                        break;
                    }
                    core::hint::spin_loop();
                }
                // Clear PRC/CSC status change bits (RW1C) without touching PED
                let ps = unsafe { self.rd32(self.op_base, port_off) };
                unsafe {
                    self.wr32(
                        self.op_base,
                        port_off,
                        (ps & 0x0E00_0200) | (1 << 21) | (1 << 17) | (1 << 18),
                    );
                }
                delay_spins(80_000);
            }

            let ps = unsafe { self.rd32(self.op_base, port_off) };
            if (ps & 0x03) != 0x03 {
                continue; // Not connected + enabled
            }

            let speed = (ps >> 10) & 0x0F;
            let _ = self.setup_port_device(port_id, speed);
        }
    }

    fn setup_port_device(&mut self, port_id: u8, speed: u32) -> Option<()> {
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
            core::ptr::write_volatile((self.dcbaa_virt as *mut u64).add(slot_id as usize), dev_ctx_phys);
        }

        let mut ep0_max_pkt: u32 = match speed {
            1 => 8,   // Full Speed (refine after 8-byte device descriptor)
            2 => 8,   // Low Speed
            3 => 64,  // High Speed
            _ => 512, // SuperSpeed / SuperSpeed+
        };

        // 3. Populate Input Context for Address Device (Slot + EP0)
        unsafe {
            // Input Control Context (ctx 0): Add Slot (bit 0) + EP0 (bit 1)
            self.ctx_write(in_ctx_virt, 0, 1, (1 << 0) | (1 << 1));
            // Slot Context (ctx 1): Context Entries = 1, Speed = speed, Root Hub Port = port_id
            self.ctx_write(in_ctx_virt, 1, 0, (1 << 27) | ((speed & 0xF) << 20));
            self.ctx_write(in_ctx_virt, 1, 1, (port_id as u32) << 16);
            // EP0 Context (ctx 2 = DCI 1): CErr=3, EP Type=4 (Control), MaxPacketSize, Dequeue|1, AvgTRB=8
            self.ctx_write(in_ctx_virt, 2, 1, (ep0_max_pkt << 16) | (4 << 3) | (3 << 1));
            let dq = ep0_ring.phys | 1;
            self.ctx_write(in_ctx_virt, 2, 2, dq as u32);
            self.ctx_write(in_ctx_virt, 2, 3, (dq >> 32) as u32);
            self.ctx_write(in_ctx_virt, 2, 4, 8);
        }
        fence(Ordering::SeqCst);

        let (cc_addr, _) = self.run_command(
            in_ctx_phys,
            0,
            (TRB_ADDRESS_DEVICE << 10) | ((slot_id as u32) << 24),
        )?;
        if cc_addr != CC_SUCCESS {
            return None;
        }

        let ep0_idx = self.ep0_slots.len();
        self.ep0_slots.push(Ep0Slot {
            slot_id,
            ring: ep0_ring,
            ctrl_buf_phys,
            ctrl_buf_virt,
        });

        // 4. GET_DESCRIPTOR(Device, 8 bytes) to discover actual bMaxPacketSize0 for Full Speed devices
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

        // 5. GET_DESCRIPTOR(Configuration, 9 bytes) -> then read full config descriptor (up to 512B)
        if !self.control_transfer(ep0_idx, 0x80, 6, 0x0200, 0, true, 9, None) {
            return None;
        }
        let cfg_total = unsafe {
            let lo = core::ptr::read_volatile((ctrl_buf_virt + 2) as *const u8) as u16;
            let hi = core::ptr::read_volatile((ctrl_buf_virt + 3) as *const u8) as u16;
            ((hi << 8) | lo).clamp(9, 512)
        };
        if !self.control_transfer(ep0_idx, 0x80, 6, 0x0200, 0, true, cfg_total, None) {
            return None;
        }

        // 6. Parse Configuration Descriptor for ALL HID Keyboard / Mouse interfaces
        let mut cfg_buf = [0u8; 512];
        let cfg_len = cfg_total as usize;
        unsafe {
            core::ptr::copy_nonoverlapping(ctrl_buf_virt as *const u8, cfg_buf.as_mut_ptr(), cfg_len);
        }
        let hid_ifaces = parse_hid_interfaces(&cfg_buf[..cfg_len]);
        if hid_ifaces.is_empty() {
            return None;
        }

        // 7. SET_CONFIGURATION(config_val)
        let config_val = hid_ifaces[0].config_val as u16;
        if !self.control_transfer(ep0_idx, 0x00, 9, config_val, 0, false, 0, None) {
            return None;
        }

        // 8. Configure each matched HID Interrupt IN endpoint (supports composite kbd+mouse dongles!)
        let mut max_dci = 1u32;
        for iface in hid_ifaces {
            if self.hid_eps.len() >= MAX_HID_EPS {
                break;
            }
            // Request Boot Protocol (0) for boot-capable HID interfaces; ignore STALL on non-boot devices
            if iface.is_boot {
                let _ = self.control_transfer(
                    ep0_idx,
                    0x21,
                    0x0B, // SET_PROTOCOL
                    0,    // Boot Protocol
                    iface.iface_num as u16,
                    false,
                    0,
                    None,
                );
            }
            // SET_IDLE(0) so device sends reports cleanly on state change
            let _ = self.control_transfer(
                ep0_idx,
                0x21,
                0x0A, // SET_IDLE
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
            let mps = (iface.max_pkt as u32).clamp(4, 64);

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

                // Endpoint Context (ctx index = 1 + dci):
                // dw0: Interval in bits 16..23
                // dw1: MaxPacketSize(16..31) | MaxBurst=0(8..15) | EPType=7 Interrupt IN(3..5) | CErr=3(1..2)
                // dw2/3: TR Dequeue Ptr | DCS(1)
                // dw4: MaxESITPayload(16..31) | AvgTRBLength(0..15)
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

            match iface.kind {
                HidKind::Keyboard => {
                    XHCI_KBD_COUNT.fetch_add(1, Ordering::Relaxed);
                }
                HidKind::Mouse => {
                    XHCI_MOUSE_COUNT.fetch_add(1, Ordering::Relaxed);
                }
            }

            self.hid_eps.push(HidEndpoint {
                slot_id,
                dci,
                iface_num: iface.iface_num,
                kind: iface.kind,
                max_pkt: mps as u16,
                ring: ep_ring,
                buf_phys,
                buf_virt,
                ep0_ring_idx: ep0_idx,
            });
        }

        Some(())
    }

    fn poll_events(&mut self) {
        for _ in 0..32 {
            let Some(ev) = self.pop_event() else {
                break;
            };
            let ev_type = (ev.control >> 10) & 0x3F;
            if ev_type != TRB_TRANSFER_EVENT {
                continue;
            }
            let slot_id = ((ev.control >> 24) & 0xFF) as u8;
            let dci = ((ev.control >> 16) & 0x1F) as u8;
            let cc = ((ev.status >> 24) & 0xFF) as u8;
            let residual = (ev.status & 0x00FF_FFFF) as usize;

            if let Some(ep) = self
                .hid_eps
                .iter_mut()
                .find(|e| e.slot_id == slot_id && e.dci == dci)
            {
                if cc == CC_SUCCESS || cc == CC_SHORT_PACKET {
                    let transferred = (ep.max_pkt as usize).saturating_sub(residual);
                    let mut report = [0u8; 16];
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
                            let buttons = report[0] & 0x07;
                            let dx = report[1] as i8 as i32;
                            let dy = report[2] as i8 as i32;
                            let dz = if copy_len >= 4 {
                                report[3] as i8 as i32
                            } else {
                                0
                            };
                            mouse::push_relative(dx, dy, dz, buttons);
                        }
                        _ => {}
                    }
                }

                // Re-arm the next Interrupt IN transfer immediately
                let mps = ep.max_pkt as u32;
                let buf_phys = ep.buf_phys;
                ep.ring
                    .push(buf_phys, mps, (TRB_NORMAL << 10) | (1 << 5) | (1 << 2));
                unsafe {
                    self.ring_doorbell(slot_id, dci as u32);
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
            .filter(|e| e.kind == HidKind::Keyboard)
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

/// Walk a USB Configuration Descriptor blob to extract all HID Keyboard and Mouse interfaces.
fn parse_hid_interfaces(buf: &[u8]) -> Vec<ParsedHidIface> {
    let mut out = Vec::new();
    if buf.len() < 9 || buf[1] != 2 {
        return out;
    }
    let config_val = buf[5].max(1);
    let mut off = 0usize;
    let mut cur_iface: Option<(u8, HidKind, bool)> = None;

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
                if subclass == 0x01 && proto == 0x01 {
                    cur_iface = Some((iface_num, HidKind::Keyboard, true));
                } else if subclass == 0x01 && proto == 0x02 {
                    cur_iface = Some((iface_num, HidKind::Mouse, true));
                } else if proto == 0x01 {
                    cur_iface = Some((iface_num, HidKind::Keyboard, false));
                } else if proto == 0x02 {
                    cur_iface = Some((iface_num, HidKind::Mouse, false));
                }
            }
        } else if dtype == 5 && len >= 7 {
            // Endpoint Descriptor
            if let Some((iface_num, kind, is_boot)) = cur_iface {
                let ep_addr = buf[off + 2];
                let attrs = buf[off + 3];
                let is_in = (ep_addr & 0x80) != 0;
                let is_intr = (attrs & 0x03) == 0x03;
                if is_in && is_intr {
                    let ep_num = ep_addr & 0x0F;
                    let max_pkt = (buf[off + 4] as u16) | ((buf[off + 5] as u16) << 8);
                    let interval = buf[off + 6];
                    if ep_num >= 1 && ep_num <= 15 && max_pkt >= 3 {
                        out.push(ParsedHidIface {
                            config_val,
                            iface_num,
                            kind,
                            is_boot,
                            ep_num,
                            max_pkt,
                            interval,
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

/// Probe all PCI USB xHCI controllers (`0x0C:0x03:0x30`) and bring up connected USB HID devices.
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
    let Some(mut ctrls) = XHCI.try_lock() else {
        return;
    };
    for c in ctrls.iter_mut() {
        c.poll_events();
    }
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
