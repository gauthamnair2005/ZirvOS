//! VirtIO 1.0 Modern PCI Seamless Absolute Pointer (`virtio-tablet-pci`, `1AF4:1052`).
//!
//! Enables **automatic, ungrabbed seamless mouse integration** in QEMU/KVM:
//! your host cursor glides freely into and out of the ZirvOS window with 1:1
//! pixel accuracy, left/right/middle clicks, and vertical scroll wheel — never
//! trapping or locking the host mouse!

use crate::drivers::pci;
use crate::drivers::{self, DriverDomain, DriverInfo};
use crate::mm::{self, frame, phys_to_virt};
use crate::sync::IrqSpinLock;
use core::sync::atomic::{fence, Ordering};

const VIRTIO_VENDOR: u16 = 0x1AF4;
const VIRTIO_DEV_INPUT: u16 = 0x1052; // Modern VirtIO Input (0x1040 + 18)

const VIRTIO_PCI_CAP_COMMON_CFG: u8 = 1;
const VIRTIO_PCI_CAP_NOTIFY_CFG: u8 = 2;

const VIRTIO_STATUS_ACKNOWLEDGE: u8 = 1;
const VIRTIO_STATUS_DRIVER: u8 = 2;
const VIRTIO_STATUS_DRIVER_OK: u8 = 4;
const VIRTIO_STATUS_FEATURES_OK: u8 = 8;

const VIRTQ_DESC_F_WRITE: u16 = 2;
const QUEUE_LEN: usize = 64;

// Linux evdev / VirtIO-Input event codes
const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const EV_ABS: u16 = 0x03;

const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;
const REL_WHEEL: u16 = 0x08;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;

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
    ring: [u16; QUEUE_LEN],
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
    ring: [VirtqUsedElem; QUEUE_LEN],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VirtioInputEvent {
    ty: u16,
    code: u16,
    value: u32,
}

#[derive(Clone, Copy)]
pub struct TabletSample {
    pub abs_x: i32,
    pub abs_y: i32,
    pub buttons: u8,
    pub scroll: i32,
    pub updated: bool,
}

struct VirtioTablet {
    active: bool,
    q_size: u16,
    avail_virt: u64,
    used_virt: u64,
    events_virt: u64,
    notify_addr: u64,
    last_used_idx: u16,
    avail_idx: u16,
    raw_x: u32,
    raw_y: u32,
    buttons: u8,
    scroll_accum: i32,
    dirty: bool,
}

impl VirtioTablet {
    const fn inactive() -> Self {
        Self {
            active: false,
            q_size: 0,
            avail_virt: 0,
            used_virt: 0,
            events_virt: 0,
            notify_addr: 0,
            last_used_idx: 0,
            avail_idx: 0,
            raw_x: 16384,
            raw_y: 16384,
            buttons: 0,
            scroll_accum: 0,
            dirty: false,
        }
    }

    fn poll(&mut self, screen_w: i32, screen_h: i32) -> Option<TabletSample> {
        if !self.active || self.q_size == 0 {
            return None;
        }
        unsafe {
            let used = &*(self.used_virt as *const VirtqUsed);
            let avail = &mut *(self.avail_virt as *mut VirtqAvail);
            let events = self.events_virt as *const VirtioInputEvent;
            let q = self.q_size;
            let mut reposted = false;

            fence(Ordering::Acquire);
            while self.last_used_idx != core::ptr::read_volatile(&used.idx) {
                let slot = (self.last_used_idx % q) as usize;
                let elem = core::ptr::read_volatile(&used.ring[slot]);
                let desc_id = (elem.id as u16) % q;
                let ev = core::ptr::read_volatile(events.add(desc_id as usize));

                match ev.ty {
                    EV_ABS => match ev.code {
                        ABS_X => {
                            self.raw_x = ev.value.min(32767);
                            self.dirty = true;
                        }
                        ABS_Y => {
                            self.raw_y = ev.value.min(32767);
                            self.dirty = true;
                        }
                        _ => {}
                    },
                    EV_KEY => {
                        let bit = match ev.code {
                            BTN_LEFT => 1 << 0,
                            BTN_RIGHT => 1 << 1,
                            BTN_MIDDLE => 1 << 2,
                            _ => 0,
                        };
                        if bit != 0 {
                            if ev.value != 0 {
                                self.buttons |= bit;
                            } else {
                                self.buttons &= !bit;
                            }
                            self.dirty = true;
                        }
                    }
                    EV_REL => {
                        if ev.code == REL_WHEEL {
                            self.scroll_accum += ev.value as i32;
                            self.dirty = true;
                        }
                    }
                    EV_SYN => {}
                    _ => {}
                }

                // Re-post descriptor back into avail ring
                let a_slot = (self.avail_idx % q) as usize;
                core::ptr::write_volatile(&mut avail.ring[a_slot], desc_id);
                self.avail_idx = self.avail_idx.wrapping_add(1);
                self.last_used_idx = self.last_used_idx.wrapping_add(1);
                reposted = true;
            }

            if reposted {
                fence(Ordering::Release);
                core::ptr::write_volatile(&mut avail.idx, self.avail_idx);
                fence(Ordering::SeqCst);
                core::ptr::write_volatile(self.notify_addr as *mut u16, 0);
            }
        }

        let w = screen_w.max(1) as u64;
        let h = screen_h.max(1) as u64;
        let px = ((self.raw_x as u64 * w) / 32768) as i32;
        let py = ((self.raw_y as u64 * h) / 32768) as i32;
        let scroll = self.scroll_accum;
        let updated = self.dirty;
        self.scroll_accum = 0;
        self.dirty = false;

        Some(TabletSample {
            abs_x: px.clamp(0, (screen_w - 1).max(0)),
            abs_y: py.clamp(0, (screen_h - 1).max(0)),
            buttons: self.buttons,
            scroll,
            updated,
        })
    }
}

static TABLET: IrqSpinLock<VirtioTablet> = IrqSpinLock::new(VirtioTablet::inactive());

/// Probe PCI for VirtIO-Input Tablet (`1AF4:1052`) and bring up seamless absolute pointer mode.
pub fn init() -> bool {
    let devices = drivers::snapshot_devices();
    let Some(dev) = devices
        .iter()
        .find(|d| d.vendor_id == VIRTIO_VENDOR && d.device_id == VIRTIO_DEV_INPUT)
    else {
        return false;
    };

    pci::enable_bus_master(dev.bus, dev.slot, dev.func);

    // Check PCI Capabilities List bit (Status bit 4)
    let status = (pci::pci_read32(dev.bus, dev.slot, dev.func, 0x04) >> 16) as u16;
    if (status & 0x10) == 0 {
        return false;
    }

    let mut cap_ptr = (pci::pci_read32(dev.bus, dev.slot, dev.func, 0x34) & 0xFC) as u8;
    let mut common_phys: u64 = 0;
    let mut notify_phys: u64 = 0;
    let mut notify_mult: u32 = 0;

    let mut guard = 0;
    while cap_ptr != 0 && guard < 64 {
        guard += 1;
        let dw0 = pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr);
        let cap_id = (dw0 & 0xFF) as u8;
        let cap_next = ((dw0 >> 8) & 0xFC) as u8;
        let cfg_type = ((dw0 >> 24) & 0xFF) as u8;

        if cap_id == 0x09 {
            let bar = (pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr + 4) & 0xFF) as u8;
            let offset = pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr + 8) as u64;
            let bar_base = pci::read_bar(dev.bus, dev.slot, dev.func, bar);
            if bar_base != 0 {
                if cfg_type == VIRTIO_PCI_CAP_COMMON_CFG {
                    common_phys = bar_base + offset;
                } else if cfg_type == VIRTIO_PCI_CAP_NOTIFY_CFG {
                    notify_phys = bar_base + offset;
                    notify_mult = pci::pci_read32(dev.bus, dev.slot, dev.func, cap_ptr + 16);
                }
            }
        }
        cap_ptr = cap_next;
    }

    if common_phys == 0 || notify_phys == 0 {
        return false;
    }

    mm::ensure_mmio_mapped(common_phys, 4096);
    mm::ensure_mmio_mapped(notify_phys, 4096);

    let common = phys_to_virt(common_phys) as usize;

    let Some(desc_phys) = frame::alloc_zeroed_frame_below_4g() else { return false };
    let Some(avail_phys) = frame::alloc_zeroed_frame_below_4g() else { return false };
    let Some(used_phys) = frame::alloc_zeroed_frame_below_4g() else { return false };
    let Some(events_phys) = frame::alloc_zeroed_frame_below_4g() else { return false };

    unsafe {
        let status_ptr = (common + 0x14) as *mut u8;
        // 1. Reset device
        core::ptr::write_volatile(status_ptr, 0);
        fence(Ordering::SeqCst);
        // 2. ACKNOWLEDGE | DRIVER
        core::ptr::write_volatile(status_ptr, VIRTIO_STATUS_ACKNOWLEDGE | VIRTIO_STATUS_DRIVER);
        // 3. Negotiate VIRTIO_F_VERSION_1 (bank 1, bit 0)
        core::ptr::write_volatile((common + 0x08) as *mut u32, 1);
        core::ptr::write_volatile((common + 0x0C) as *mut u32, 1);
        core::ptr::write_volatile((common + 0x08) as *mut u32, 0);
        core::ptr::write_volatile((common + 0x0C) as *mut u32, 0);
        // 4. FEATURES_OK
        core::ptr::write_volatile(
            status_ptr,
            VIRTIO_STATUS_ACKNOWLEDGE | VIRTIO_STATUS_DRIVER | VIRTIO_STATUS_FEATURES_OK,
        );
        if (core::ptr::read_volatile(status_ptr) & VIRTIO_STATUS_FEATURES_OK) == 0 {
            return false;
        }

        // 5. Setup Queue 0 (eventq)
        core::ptr::write_volatile((common + 0x16) as *mut u16, 0);
        let max_q = core::ptr::read_volatile((common + 0x18) as *const u16);
        if max_q == 0 {
            return false;
        }
        let q_size = max_q.min(QUEUE_LEN as u16);
        core::ptr::write_volatile((common + 0x18) as *mut u16, q_size);

        // Program queue physical addresses
        core::ptr::write_volatile((common + 0x20) as *mut u32, desc_phys as u32);
        core::ptr::write_volatile((common + 0x24) as *mut u32, (desc_phys >> 32) as u32);
        core::ptr::write_volatile((common + 0x28) as *mut u32, avail_phys as u32);
        core::ptr::write_volatile((common + 0x2C) as *mut u32, (avail_phys >> 32) as u32);
        core::ptr::write_volatile((common + 0x30) as *mut u32, used_phys as u32);
        core::ptr::write_volatile((common + 0x34) as *mut u32, (used_phys >> 32) as u32);

        // Pre-populate all event buffers so device can immediately deliver pointer packets
        let desc_ptr = phys_to_virt(desc_phys) as *mut VirtqDesc;
        let avail = &mut *(phys_to_virt(avail_phys) as *mut VirtqAvail);
        for i in 0..(q_size as usize) {
            core::ptr::write_volatile(
                desc_ptr.add(i),
                VirtqDesc {
                    addr: events_phys + (i as u64) * 8,
                    len: 8,
                    flags: VIRTQ_DESC_F_WRITE,
                    next: 0,
                },
            );
            avail.ring[i] = i as u16;
        }
        fence(Ordering::Release);
        core::ptr::write_volatile(&mut avail.idx, q_size);

        let notify_off = core::ptr::read_volatile((common + 0x1E) as *const u16) as u64;
        let notify_addr = phys_to_virt(notify_phys + notify_off * (notify_mult as u64));

        // Enable queue 0 & set DRIVER_OK (immediately switches QEMU to seamless ungrabbed mode!)
        core::ptr::write_volatile((common + 0x1C) as *mut u16, 1);
        fence(Ordering::SeqCst);
        core::ptr::write_volatile(
            status_ptr,
            VIRTIO_STATUS_ACKNOWLEDGE
                | VIRTIO_STATUS_DRIVER
                | VIRTIO_STATUS_FEATURES_OK
                | VIRTIO_STATUS_DRIVER_OK,
        );
        fence(Ordering::SeqCst);
        core::ptr::write_volatile(notify_addr as *mut u16, 0);

        let mut tab = TABLET.lock();
        tab.active = true;
        tab.q_size = q_size;
        tab.avail_virt = phys_to_virt(avail_phys);
        tab.used_virt = phys_to_virt(used_phys);
        tab.events_virt = phys_to_virt(events_phys);
        tab.notify_addr = notify_addr;
        tab.last_used_idx = 0;
        tab.avail_idx = q_size;
    }

    drivers::register(DriverInfo {
        name: "virtio-tablet",
        category: "input",
        domain: DriverDomain::InKernel,
        active: true,
    });
    true
}

#[allow(dead_code)]
pub fn is_active() -> bool {
    TABLET.lock().active
}

pub fn poll(screen_w: i32, screen_h: i32) -> Option<TabletSample> {
    TABLET.lock().poll(screen_w, screen_h)
}
