//! Zirvium Pure-Rust Audio Subsystem & Hardware Drivers (`#![no_std]`).
//!
//! Hardware Audio Controllers (auto-detected via PCI/PCIe bus):
//! - **Intel High Definition Audio (HDA)** (`class 0x04, subclass 0x03`):
//!   Works in QEMU (`-device intel-hda -device hda-duplex`), VirtualBox, VMware, and modern PCs.
//!   Initializes BAR0 MMIO, controller reset (`GCTL`), codec discovery (`STATESTS`), Immediate
//!   Command (`ICW`/`IRR`/`ICS`) verb transport, DAC & Output Pin Widget unmuting, and an Output
//!   Stream Descriptor (`OSD0`) 48 kHz 16-bit Stereo PCM DMA buffer with BDL.
//! - **Intel AC'97 Audio** (`class 0x04, subclass 0x01`):
//!   Works in QEMU (`-device AC97`), VirtualBox ICH AC97, and legacy PCI audio hardware.
//!   Initializes NAMBAR/NABMBAR I/O ports, cold reset, master & PCM volume, and PCM Out BDL DMA.
//! - **PC Speaker (PIT Channel 2)** fallback:
//!   Universal square-wave audio output when no PCI audio controller is attached.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use crate::arch::{hw, inb, inl, inw, io_wait, outb, outl, outw, Timeout};
use crate::drivers::{self, pci, zpk, DeviceNode, DriverDomain, DriverInfo};
use crate::mm::{self, frame, phys_to_virt};
use crate::sync::IrqSpinLock;
use core::sync::atomic::{fence, AtomicBool, AtomicU8, Ordering};
use zirvos_abi::AudioInfo;

const SAMPLE_RATE: u32 = 48_000;
const DMA_PCM_PAGES: usize = 8; // 32 KiB PCM buffer (~170 ms stereo @ 48 kHz 16-bit)
const DMA_PCM_BYTES: usize = DMA_PCM_PAGES * 4096;

// Intel HDA MMIO registers
const HDA_GCAP: usize = 0x00;
const HDA_GCTL: usize = 0x08;
const HDA_STATESTS: usize = 0x0E;
const HDA_INTCTL: usize = 0x20;
const HDA_CORBLBASE: usize = 0x40;
const HDA_CORBUBASE: usize = 0x44;
const HDA_CORBWP: usize = 0x48;
const HDA_CORBRP: usize = 0x4A;
const HDA_CORBCTL: usize = 0x4C;
const HDA_CORBSIZE: usize = 0x4E;
const HDA_RIRBLBASE: usize = 0x50;
const HDA_RIRBUBASE: usize = 0x54;
const HDA_RIRBWP: usize = 0x58;
const HDA_RINTCNT: usize = 0x5A;
const HDA_RIRBCTL: usize = 0x5C;
const HDA_RIRBSIZE: usize = 0x5E;
const HDA_ICW: usize = 0x60;
const HDA_IRR: usize = 0x64;
const HDA_ICS: usize = 0x68;

// Intel HDA Stream Descriptor offsets (relative to stream base)
const SD_CTL: usize = 0x00;
const SD_STS: usize = 0x03;
const SD_LPIB: usize = 0x04;
const SD_CBL: usize = 0x08;
const SD_LVI: usize = 0x0C;
const SD_FMT: usize = 0x12;
const SD_BDPL: usize = 0x18;
const SD_BDPU: usize = 0x1C;

// Intel AC'97 NAM (Mixer) & NABM (Bus Master) I/O offsets
const AC97_NAM_RESET: u16 = 0x00;
const AC97_NAM_MASTER_VOL: u16 = 0x02;
const AC97_NAM_PCM_VOL: u16 = 0x18;
const AC97_NABM_PO_BDBAR: u16 = 0x10;
const AC97_NABM_PO_LVI: u16 = 0x15;
const AC97_NABM_PO_SR: u16 = 0x16;
const AC97_NABM_PO_CR: u16 = 0x1B;
const AC97_NABM_GLOB_CNT: u16 = 0x2C;

#[repr(C)]
#[derive(Clone, Copy)]
struct HdaBdlEntry {
    addr: u64,
    len: u32,
    ioc: u32,
}
const _: () = assert!(core::mem::size_of::<HdaBdlEntry>() == 16);

#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct Ac97BdlEntry {
    addr: u32,
    len_samples: u16,
    flags: u16,
}

struct HdaController {
    mmio: u64,
    pci_bdf: (u8, u8, u8),
    pci_vid_did: (u16, u16),
    out_sd_base: usize,
    codec_addr: u32,
    codec_vendor_device: u32,
    codec_name: String,
    is_realtek: bool,
    use_corb_rirb: bool,
    corb_virt: u64,
    rirb_virt: u64,
    corb_wp: u16,
    rirb_rp: u16,
    dac_nids: Vec<u32>,
    pin_nids: Vec<u32>,
    speaker_pins: u8,
    hp_pins: u8,
    hdmi_pins: u8,
    bdl_phys: u64,
    bdl_virt: u64,
    pcm_phys: u64,
    pcm_virt: u64,
    silence_phys: u64,
    active_audio_bytes: u32,
    prev_lpib: u32,
    device_name: &'static str,
}

impl HdaController {
    #[inline]
    fn rd8(&self, off: usize) -> u8 {
        unsafe { core::ptr::read_volatile((self.mmio + off as u64) as *const u8) }
    }
    #[inline]
    fn wr8(&self, off: usize, v: u8) {
        unsafe { core::ptr::write_volatile((self.mmio + off as u64) as *mut u8, v) }
    }
    #[inline]
    fn rd16(&self, off: usize) -> u16 {
        unsafe { core::ptr::read_volatile((self.mmio + off as u64) as *const u16) }
    }
    #[inline]
    fn wr16(&self, off: usize, v: u16) {
        unsafe { core::ptr::write_volatile((self.mmio + off as u64) as *mut u16, v) }
    }
    #[inline]
    fn rd32(&self, off: usize) -> u32 {
        unsafe { core::ptr::read_volatile((self.mmio + off as u64) as *const u32) }
    }
    #[inline]
    fn wr32(&self, off: usize, v: u32) {
        unsafe { core::ptr::write_volatile((self.mmio + off as u64) as *mut u32, v) }
    }

    fn stop_corb_rirb(&mut self) {
        self.wr8(HDA_CORBCTL, 0);
        self.wr8(HDA_RIRBCTL, 0);
        let dl = Timeout::from_ms(5);
        while !dl.expired() {
            if (self.rd8(HDA_CORBCTL) & 0x02) == 0 && (self.rd8(HDA_RIRBCTL) & 0x02) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.use_corb_rirb = false;
    }

    fn init_corb_rirb(&mut self) -> bool {
        let Some(ring_phys) = frame::alloc_zeroed_frame_below_4g().or_else(frame::alloc_zeroed_frame)
        else {
            return false;
        };
        let ring_virt = phys_to_virt(ring_phys);
        let corb_phys = ring_phys;
        let rirb_phys = ring_phys + 2048;

        self.stop_corb_rirb();
        if (self.rd8(HDA_CORBSIZE) & 0x40) == 0 || (self.rd8(HDA_RIRBSIZE) & 0x40) == 0 {
            return false;
        }
        self.wr8(HDA_CORBSIZE, 0x02);
        self.wr32(HDA_CORBLBASE, corb_phys as u32);
        self.wr32(HDA_CORBUBASE, (corb_phys >> 32) as u32);
        self.wr16(HDA_CORBRP, 0x8000);
        let dl1 = Timeout::from_ms(5);
        while !dl1.expired() {
            if (self.rd16(HDA_CORBRP) & 0x8000) != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.wr16(HDA_CORBRP, 0);
        let dl2 = Timeout::from_ms(5);
        while !dl2.expired() {
            if (self.rd16(HDA_CORBRP) & 0x8000) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.wr16(HDA_CORBWP, 0);

        self.wr8(HDA_RIRBSIZE, 0x02);
        self.wr32(HDA_RIRBLBASE, rirb_phys as u32);
        self.wr32(HDA_RIRBUBASE, (rirb_phys >> 32) as u32);
        self.wr16(HDA_RIRBWP, 0x8000);
        self.wr16(HDA_RINTCNT, 1);

        unsafe {
            hw::clflush_range(ring_virt as *const u8, 4096);
            hw::dma_mb();
        }
        self.wr8(HDA_CORBCTL, 0x02);
        self.wr8(HDA_RIRBCTL, 0x02);
        let dl3 = Timeout::from_ms(5);
        while !dl3.expired() {
            if (self.rd8(HDA_CORBCTL) & 0x02) != 0 && (self.rd8(HDA_RIRBCTL) & 0x02) != 0 {
                self.corb_virt = ring_virt;
                self.rirb_virt = ring_virt + 2048;
                self.corb_wp = 0;
                self.rirb_rp = self.rd16(HDA_RIRBWP) & 0xFF;
                self.use_corb_rirb = true;
                return true;
            }
            core::hint::spin_loop();
        }
        self.stop_corb_rirb();
        false
    }

    fn verb(&mut self, codec: u32, nid: u32, verb_payload: u32) -> Option<u32> {
        let cmd = ((codec & 0xF) << 28) | ((nid & 0xFF) << 20) | (verb_payload & 0xF_FFFF);
        if self.use_corb_rirb {
            let next_wp = (self.corb_wp + 1) & 0xFF;
            unsafe {
                let slot_ptr = (self.corb_virt as *mut u32).add(next_wp as usize);
                core::ptr::write_volatile(slot_ptr, cmd);
                hw::clflush_range(slot_ptr as *const u8, 4);
                hw::dma_mb();
            }
            self.corb_wp = next_wp;
            self.wr16(HDA_CORBWP, next_wp);
            let dl = Timeout::from_ms(2);
            while !dl.expired() {
                let wp = self.rd16(HDA_RIRBWP) & 0xFF;
                if wp != self.rirb_rp {
                    self.rirb_rp = (self.rirb_rp + 1) & 0xFF;
                    let entry = unsafe {
                        let rptr = (self.rirb_virt as *const u64).add(self.rirb_rp as usize);
                        hw::clflush_range(rptr as *const u8, 8);
                        hw::dma_rmb();
                        core::ptr::read_volatile(rptr)
                    };
                    return Some(entry as u32);
                }
                core::hint::spin_loop();
            }
            // Intel HDA Spec §3.3.28: NEVER touch ICW/IRR while CORB/RIRB is enabled!
            // If CORB/RIRB failed to deliver a response, stop it cleanly before falling back.
            self.stop_corb_rirb();
        }

        let dl_busy = Timeout::from_ms(2);
        while !dl_busy.expired() {
            if (self.rd16(HDA_ICS) & 1) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        if (self.rd16(HDA_ICS) & 1) != 0 {
            return None;
        }
        self.wr16(HDA_ICS, 1 << 1);
        self.wr32(HDA_ICW, cmd);
        self.wr16(HDA_ICS, 1);

        let dl_resp = Timeout::from_ms(2);
        while !dl_resp.expired() {
            let st = self.rd16(HDA_ICS);
            if st == 0xFFFF {
                return None;
            }
            if (st & (1 << 1)) != 0 {
                let resp = self.rd32(HDA_IRR);
                self.wr16(HDA_ICS, 1 << 1);
                return Some(resp);
            }
            core::hint::spin_loop();
        }
        None
    }

    fn apply_realtek_init(&mut self) {
        let c = self.codec_addr;
        let _ = self.verb(c, 0x20, 0x500_10);
        if let Some(v) = self.verb(c, 0x20, 0xC00_00) {
            let _ = self.verb(c, 0x20, 0x400_00 | ((v | 0x0020) & 0xFFFF));
        }
        let _ = self.verb(c, 0x01, 0x716_03);
        let _ = self.verb(c, 0x01, 0x717_03);
        let _ = self.verb(c, 0x01, 0x715_03);
    }

    fn probe(dev: &DeviceNode) -> Option<Self> {
        let is_std_hda = dev.class_code == 0x04 && dev.subclass == 0x03;
        let is_intel_cavs = dev.vendor_id == 0x8086 && dev.class_code == 0x04 && dev.subclass == 0x01;
        if !is_std_hda && !is_intel_cavs {
            return None;
        }
        let bar0 = pci::read_bar(dev.bus, dev.slot, dev.func, 0);
        if bar0 == 0 || (bar0 & 1) != 0 {
            return None;
        }
        pci::ensure_d0(dev.bus, dev.slot, dev.func);
        pci::enable_bus_master(dev.bus, dev.slot, dev.func);
        if dev.vendor_id == 0x8086 {
            let tc = pci::pci_read32(dev.bus, dev.slot, dev.func, 0x44);
            pci::pci_write32(dev.bus, dev.slot, dev.func, 0x44, tc & !0x07);
        }
        let mmio = mm::map_mmio_uc(bar0, 16 * 1024).unwrap_or_else(|| {
            mm::ensure_mmio_mapped(bar0, 16 * 1024);
            phys_to_virt(bar0)
        });

        // Master-abort / non-HDA sanity check BEFORE allocating DMA buffers or resetting GCTL
        let pre_gcap = unsafe { core::ptr::read_volatile((mmio + HDA_GCAP as u64) as *const u16) };
        let pre_gctl = unsafe { core::ptr::read_volatile((mmio + HDA_GCTL as u64) as *const u32) };
        if pre_gcap == 0 || pre_gcap == 0xFFFF || pre_gctl == 0xFFFF_FFFF {
            return None;
        }
        let pre_oss = ((pre_gcap >> 12) & 0x0F) as usize;
        if pre_oss == 0 {
            return None;
        }

        let bdl_phys = frame::alloc_zeroed_frame_below_4g().or_else(frame::alloc_zeroed_frame)?;
        let pcm_phys = frame::alloc_contiguous(DMA_PCM_PAGES)?;
        let silence_phys = frame::alloc_contiguous(DMA_PCM_PAGES)?;
        let bdl_virt = phys_to_virt(bdl_phys);
        let pcm_virt = phys_to_virt(pcm_phys);
        let silence_virt = phys_to_virt(silence_phys);
        unsafe {
            core::ptr::write_bytes(bdl_virt as *mut u8, 0, 4096);
            core::ptr::write_bytes(pcm_virt as *mut u8, 0, DMA_PCM_BYTES);
            core::ptr::write_bytes(silence_virt as *mut u8, 0, DMA_PCM_BYTES);
            hw::clflush_range(silence_virt as *const u8, DMA_PCM_BYTES);
        }

        let device_name = match (dev.vendor_id, dev.device_id) {
            (0x8086, 0x02C8) => "Intel Comet Lake cAVS HD Audio",
            (0x8086, 0xA0C8) => "Intel Tiger Lake cAVS HD Audio",
            (0x8086, 0x51C8) | (0x8086, 0x54C8) => "Intel Alder/Raptor Lake HD Audio",
            (0x8086, 0x9DC8) => "Intel Cannon Lake cAVS HD Audio",
            (0x8086, 0x2668) => "Intel ICH6 HD Audio",
            (0x8086, 0x293E) => "Intel ICH9 HD Audio",
            (0x8086, _) => "Intel High Definition Audio",
            (0x1022, _) | (0x1002, _) => "AMD High Definition Audio",
            (0x10DE, _) => "NVIDIA HD Audio",
            _ => "Generic High Definition Audio",
        };

        let mut hda = Self {
            mmio,
            pci_bdf: (dev.bus, dev.slot, dev.func),
            pci_vid_did: (dev.vendor_id, dev.device_id),
            out_sd_base: 0x100,
            codec_addr: 0,
            codec_vendor_device: 0,
            codec_name: String::from(device_name),
            is_realtek: false,
            use_corb_rirb: false,
            corb_virt: 0,
            rirb_virt: 0,
            corb_wp: 0,
            rirb_rp: 0,
            dac_nids: Vec::new(),
            pin_nids: Vec::new(),
            speaker_pins: 0,
            hp_pins: 0,
            hdmi_pins: 0,
            bdl_phys,
            bdl_virt,
            pcm_phys,
            pcm_virt,
            silence_phys,
            active_audio_bytes: 0,
            prev_lpib: 0,
            device_name,
        };

        let probe_budget = Timeout::from_ms(140);

        hda.wr32(HDA_GCTL, 0);
        let dl_r0 = Timeout::from_ms(15);
        while !dl_r0.expired() {
            if (hda.rd32(HDA_GCTL) & 1) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        hda.wr32(HDA_GCTL, 1);
        let dl_r1 = Timeout::from_ms(20);
        while !dl_r1.expired() {
            if (hda.rd32(HDA_GCTL) & 1) != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        if (hda.rd32(HDA_GCTL) & 1) == 0 {
            return None;
        }
        let dl_st = Timeout::from_ms(10);
        while !dl_st.expired() {
            let st = hda.rd16(HDA_STATESTS);
            if st != 0 && st != 0xFFFF {
                break;
            }
            core::hint::spin_loop();
        }
        hda.wr32(HDA_INTCTL, 0);

        let gcap = hda.rd16(HDA_GCAP);
        if gcap == 0 || gcap == 0xFFFF {
            return None;
        }
        let num_iss = ((gcap >> 8) & 0x0F) as usize;
        let num_oss = ((gcap >> 12) & 0x0F) as usize;
        if num_oss == 0 {
            return None;
        }
        hda.out_sd_base = 0x80 + num_iss * 0x20;
        let _ = hda.init_corb_rirb();

        let statests = hda.rd16(HDA_STATESTS);
        if statests == 0 || statests == 0xFFFF {
            return None;
        }
        let mut chosen_codec = 0u32;
        let mut chosen_vid_did = 0u32;
        for c in 0..15u32 {
            if probe_budget.expired() {
                break;
            }
            if (statests & (1u16 << c)) != 0 {
                let vid_did = hda.verb(c, 0, 0xF00_00).unwrap_or(0);
                if vid_did == 0 || vid_did == 0xFFFF_FFFF {
                    continue;
                }
                let vid = (vid_did >> 16) as u16;
                if chosen_vid_did == 0 || vid == 0x10EC {
                    chosen_codec = c;
                    chosen_vid_did = vid_did;
                    if vid == 0x10EC {
                        break;
                    }
                }
            }
        }
        if chosen_vid_did == 0 {
            // No responding HDA codec -> avoid spending time on dead/DSP-locked controller
            return None;
        }
        hda.codec_addr = chosen_codec;
        hda.codec_vendor_device = chosen_vid_did;
        hda.is_realtek = (chosen_vid_did >> 16) == 0x10EC;
        hda.codec_name = zpk::lookup_hda_codec(chosen_vid_did).unwrap_or_else(|| {
            if hda.is_realtek {
                format!("Realtek ALC{:04X} HD Audio", chosen_vid_did & 0xFFFF)
            } else {
                format!(
                    "{} ({:04X}:{:04X})",
                    device_name,
                    chosen_vid_did >> 16,
                    chosen_vid_did & 0xFFFF
                )
            }
        });

        if !probe_budget.expired() {
            if let Some(sub) = hda.verb(chosen_codec, 0, 0xF00_04) {
                let afg_start = (sub >> 16) & 0xFF;
                let afg_count = (sub & 0xFF).min(8);
                let mut afg_nid = 1u32;
                for i in 0..afg_count {
                    if probe_budget.expired() {
                        break;
                    }
                    let n = afg_start + i;
                    if let Some(ft) = hda.verb(chosen_codec, n, 0xF00_05) {
                        if (ft & 0xFF) == 0x01 {
                            afg_nid = n;
                            break;
                        }
                    }
                }
                let _ = hda.verb(chosen_codec, afg_nid, 0x705_00);
                if let Some(wn) = hda.verb(chosen_codec, afg_nid, 0xF00_04) {
                    let w_start = (wn >> 16) & 0xFF;
                    let w_count = (wn & 0xFF).min(48);
                    let mut fail_streak = 0u8;
                    for i in 0..w_count {
                        if probe_budget.expired() || fail_streak >= 4 {
                            break;
                        }
                        let nid = w_start + i;
                        if let Some(caps) = hda.verb(chosen_codec, nid, 0xF00_09) {
                            fail_streak = 0;
                            let wtype = (caps >> 20) & 0xF;
                            match wtype {
                                0x0 => {
                                    if hda.dac_nids.len() < 4 {
                                        hda.dac_nids.push(nid);
                                    }
                                }
                                0x2 | 0x3 => {
                                    let _ = hda.verb(chosen_codec, nid, 0x705_00);
                                    let _ = hda.verb(chosen_codec, nid, 0x3B0_7F);
                                    let _ = hda.verb(chosen_codec, nid, 0x370_00);
                                }
                                0x4 => {
                                    if let Some(pc) = hda.verb(chosen_codec, nid, 0xF00_0C) {
                                        if (pc & (1 << 4)) != 0 {
                                            let cfg =
                                                hda.verb(chosen_codec, nid, 0xF1C_00).unwrap_or(0);
                                            let port_conn = (cfg >> 30) & 0x3;
                                            let dev_type = (cfg >> 20) & 0xF;
                                            if port_conn != 1 || hda.pin_nids.is_empty() {
                                                match dev_type {
                                                    0x1 => {
                                                        hda.speaker_pins =
                                                            hda.speaker_pins.saturating_add(1)
                                                    }
                                                    0x2 => {
                                                        hda.hp_pins = hda.hp_pins.saturating_add(1)
                                                    }
                                                    0x5 | 0x6 | 0x9 => {
                                                        hda.hdmi_pins =
                                                            hda.hdmi_pins.saturating_add(1)
                                                    }
                                                    _ => {}
                                                }
                                                if hda.pin_nids.len() < 8 {
                                                    hda.pin_nids.push(nid);
                                                }
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        } else {
                            fail_streak = fail_streak.saturating_add(1);
                        }
                    }
                }
            }
        }
        if hda.dac_nids.is_empty() {
            hda.dac_nids.push(2);
        }
        if hda.pin_nids.is_empty() {
            hda.pin_nids.push(3);
        }
        if hda.is_realtek && !probe_budget.expired() {
            hda.apply_realtek_init();
        }

        let dacs = hda.dac_nids.clone();
        for dac in dacs {
            let _ = hda.verb(chosen_codec, dac, 0x705_00);
            let _ = hda.verb(chosen_codec, dac, 0x706_10);
            let _ = hda.verb(chosen_codec, dac, 0x200_11);
            let _ = hda.verb(chosen_codec, dac, 0x3B0_7F);
        }
        let pins = hda.pin_nids.clone();
        for pin in pins {
            let _ = hda.verb(chosen_codec, pin, 0x705_00);
            let _ = hda.verb(chosen_codec, pin, 0x707_C0);
            let _ = hda.verb(chosen_codec, pin, 0x70C_02);
            let _ = hda.verb(chosen_codec, pin, 0x3B0_7F);
            let _ = hda.verb(chosen_codec, pin, 0x701_00);
        }

        hda.setup_bdl();
        Some(hda)
    }

    fn setup_bdl(&self) {
        let half = (DMA_PCM_BYTES / 2) as u32;
        let bdl = self.bdl_virt as *mut HdaBdlEntry;
        unsafe {
            *bdl.add(0) = HdaBdlEntry { addr: self.pcm_phys, len: half, ioc: 0 };
            *bdl.add(1) = HdaBdlEntry { addr: self.pcm_phys + half as u64, len: half, ioc: 0 };
        }
        fence(Ordering::SeqCst);
    }

    fn set_hw_volume(&mut self, volume_pct: u8, muted: bool) {
        let gain: u32 = if muted || volume_pct == 0 {
            0x80
        } else {
            ((volume_pct as u32) * 0x7F) / 100
        };
        let c = self.codec_addr;
        let dacs = self.dac_nids.clone();
        let pins = self.pin_nids.clone();
        for dac in dacs {
            let _ = self.verb(c, dac, 0x3B000 | gain);
        }
        for pin in pins {
            let _ = self.verb(c, pin, 0x3B000 | gain);
        }
    }

    fn stop_stream(&mut self) {
        let base = self.out_sd_base;
        // Clear RUN (bit 1) while preserving Stream Tag so QEMU/HW cleanly stops output DMA.
        self.wr8(base + SD_CTL, 0);
        let dl = Timeout::from_ms(5);
        while !dl.expired() {
            if (self.rd8(base + SD_CTL) & 0x02) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.wr8(base + SD_STS, 0x1C);
        self.active_audio_bytes = 0;
        self.prev_lpib = 0;
    }

    fn is_playback_finished(&mut self, now_ns: u64, deadline_ns: u64) -> bool {
        if self.active_audio_bytes == 0 {
            return true;
        }
        let base = self.out_sd_base;
        let lpib = self.rd32(base + SD_LPIB);
        // Let DMA advance ~85 ms into the 170 ms trailing silence buffer (BDL[1]) so QEMU's
        // codec FIFO fully flushes the fade-out + silence before halting RUN=0 (zero cutoff/pop).
        let drain_margin = 16384u32.min((DMA_PCM_BYTES / 2) as u32);
        let past_silence = lpib >= self.active_audio_bytes.saturating_add(drain_margin);
        let wrapped = self.prev_lpib > 0 && lpib < self.prev_lpib;
        self.prev_lpib = lpib;
        past_silence || wrapped || now_ns >= deadline_ns
    }

    fn play_pcm_slice(&mut self, samples_stereo: usize) -> u64 {
        let base = self.out_sd_base;
        let raw_bytes = (samples_stereo * 4).min(DMA_PCM_BYTES);
        if raw_bytes < 128 {
            return 0;
        }
        let audio_bytes = ((raw_bytes + 127) & !127).min(DMA_PCM_BYTES);
        if audio_bytes > raw_bytes {
            unsafe {
                core::ptr::write_bytes(
                    (self.pcm_virt + raw_bytes as u64) as *mut u8,
                    0,
                    audio_bytes - raw_bytes,
                );
            }
        }

        // Stop & reset stream descriptor with calibrated wall-clock deadlines
        self.wr8(base + SD_CTL, 0);
        let dl1 = Timeout::from_ms(5);
        while !dl1.expired() {
            if (self.rd8(base + SD_CTL) & 0x02) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.wr8(base + SD_CTL, 0x01); // SRST
        let dl2 = Timeout::from_ms(5);
        while !dl2.expired() {
            if (self.rd8(base + SD_CTL) & 0x01) != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.wr8(base + SD_CTL, 0x00);
        let dl3 = Timeout::from_ms(5);
        while !dl3.expired() {
            if (self.rd8(base + SD_CTL) & 0x01) == 0 {
                break;
            }
            core::hint::spin_loop();
        }

        // Clear status bits
        self.wr8(base + SD_STS, 0x1C);

        // 2-entry BDL:
        //   BDL[0] = one-shot synthesized PCM audio (`audio_bytes`, 128B aligned)
        //   BDL[1] = 32 KiB (~170 ms) of pure digital silence so the cyclic HDA ring
        //            outputs zeros immediately after BDL[0] until the timer stops RUN=0.
        let silence_bytes = DMA_PCM_BYTES as u32;
        let bdl = self.bdl_virt as *mut HdaBdlEntry;
        unsafe {
            *bdl.add(0) = HdaBdlEntry {
                addr: self.pcm_phys,
                len: audio_bytes as u32,
                ioc: 1,
            };
            *bdl.add(1) = HdaBdlEntry {
                addr: self.silence_phys,
                len: silence_bytes,
                ioc: 0,
            };
            hw::clflush_range(self.pcm_virt as *const u8, audio_bytes);
            hw::clflush_range(phys_to_virt(self.silence_phys) as *const u8, DMA_PCM_BYTES);
            hw::clflush_range(self.bdl_virt as *const u8, 64);
        }
        hw::dma_mb();

        self.wr32(base + SD_CBL, audio_bytes as u32 + silence_bytes);
        self.wr16(base + SD_LVI, 1);
        self.wr16(base + SD_FMT, 0x0011); // 48 kHz, 16-bit, 2 ch
        self.wr32(base + SD_BDPL, self.bdl_phys as u32);
        self.wr32(base + SD_BDPU, (self.bdl_phys >> 32) as u32);

        self.active_audio_bytes = audio_bytes as u32;
        self.prev_lpib = 0;

        // Stream Tag = 1 (bits 23:20) + RUN (bit 1)
        self.wr32(base + SD_CTL, (1 << 20) | (1 << 1));

        ((samples_stereo as u64) * 1_000_000_000) / (SAMPLE_RATE as u64)
    }

    fn pcm_buf_mut(&mut self) -> &mut [i16] {
        unsafe { core::slice::from_raw_parts_mut(self.pcm_virt as *mut i16, DMA_PCM_BYTES / 2) }
    }
}

struct Ac97Controller {
    nambar: u16,
    nabmbar: u16,
    bdl_phys: u64,
    bdl_virt: u64,
    pcm_phys: u64,
    pcm_virt: u64,
    device_name: &'static str,
}

impl Ac97Controller {
    fn probe(dev: &DeviceNode) -> Option<Self> {
        if dev.class_code != 0x04 || dev.subclass != 0x01 {
            return None;
        }
        let b0 = pci::pci_read32(dev.bus, dev.slot, dev.func, 0x10);
        let b1 = pci::pci_read32(dev.bus, dev.slot, dev.func, 0x14);
        if (b0 & 1) == 0 || (b1 & 1) == 0 {
            return None;
        }
        let nambar = (b0 & !0x3) as u16;
        let nabmbar = (b1 & !0x3) as u16;
        if nambar == 0 || nabmbar == 0 {
            return None;
        }
        pci::enable_io_bus_master(dev.bus, dev.slot, dev.func);

        let bdl_phys = frame::alloc_frame()?;
        let pcm_phys = frame::alloc_contiguous(DMA_PCM_PAGES)?;
        if bdl_phys >= 0x1_0000_0000 || pcm_phys >= 0x1_0000_0000 {
            return None; // AC'97 BDL uses 32-bit physical addresses
        }
        let bdl_virt = phys_to_virt(bdl_phys);
        let pcm_virt = phys_to_virt(pcm_phys);
        unsafe {
            core::ptr::write_bytes(bdl_virt as *mut u8, 0, 4096);
            core::ptr::write_bytes(pcm_virt as *mut u8, 0, DMA_PCM_BYTES);
            // Global Cold Reset + unmute
            let gc = inl(nabmbar + AC97_NABM_GLOB_CNT);
            outl(nabmbar + AC97_NABM_GLOB_CNT, gc | 0x02);
            for _ in 0..1000 {
                io_wait();
            }
            outw(nambar + AC97_NAM_RESET, 0xFFFF);
            for _ in 0..1000 {
                io_wait();
            }
            // Set initial master & PCM volume (0x0404 = near max, unmuted)
            outw(nambar + AC97_NAM_MASTER_VOL, 0x0404);
            outw(nambar + AC97_NAM_PCM_VOL, 0x0404);
        }

        Some(Self {
            nambar,
            nabmbar,
            bdl_phys,
            bdl_virt,
            pcm_phys,
            pcm_virt,
            device_name: "Intel AC'97 Audio Controller",
        })
    }

    fn set_hw_volume(&self, volume_pct: u8, muted: bool) {
        let reg_val: u16 = if muted || volume_pct == 0 {
            0x8000 // Mute bit
        } else {
            let atten = (((100 - volume_pct.min(100)) as u16) * 31) / 100;
            (atten << 8) | atten
        };
        unsafe {
            outw(self.nambar + AC97_NAM_MASTER_VOL, reg_val);
            outw(self.nambar + AC97_NAM_PCM_VOL, reg_val);
        }
    }

    fn stop_stream(&mut self) {
        unsafe {
            outb(self.nabmbar + AC97_NABM_PO_CR, 0x00);
            let sr = inw(self.nabmbar + AC97_NABM_PO_SR);
            outw(self.nabmbar + AC97_NABM_PO_SR, sr | 0x1C);
        }
    }

    fn play_pcm_slice(&mut self, samples_stereo: usize) -> u64 {
        let total_i16 = (samples_stereo * 2).min(DMA_PCM_BYTES / 2).min(65534);
        if total_i16 < 64 {
            return 0;
        }
        let bdl = self.bdl_virt as *mut Ac97BdlEntry;
        unsafe {
            *bdl.add(0) = Ac97BdlEntry {
                addr: self.pcm_phys as u32,
                len_samples: total_i16 as u16,
                flags: 0x4000, // BUP (last entry plays silence after finishing)
            };
        }
        fence(Ordering::SeqCst);
        unsafe {
            // Reset PCM Out channel
            outb(self.nabmbar + AC97_NABM_PO_CR, 0x02);
            for _ in 0..500 {
                if (inb(self.nabmbar + AC97_NABM_PO_CR) & 0x02) == 0 {
                    break;
                }
                io_wait();
            }
            let sr = inw(self.nabmbar + AC97_NABM_PO_SR);
            outw(self.nabmbar + AC97_NABM_PO_SR, sr | 0x1C);
            outl(self.nabmbar + AC97_NABM_PO_BDBAR, self.bdl_phys as u32);
            outb(self.nabmbar + AC97_NABM_PO_LVI, 0);
            outb(self.nabmbar + AC97_NABM_PO_CR, 0x01); // Run bus master
        }
        ((samples_stereo as u64) * 1_000_000_000) / (SAMPLE_RATE as u64)
    }

    fn pcm_buf_mut(&mut self) -> &mut [i16] {
        unsafe { core::slice::from_raw_parts_mut(self.pcm_virt as *mut i16, DMA_PCM_BYTES / 2) }
    }
}

/// Audio output sink routing mode.
/// - `0`: Local Speakers / Headphones (HDA / AC'97 / PC Speaker)
/// - `1`: Bluetooth Earphones (Primary A2DP Sink)
/// - `2`: Bluetooth Audio Sharing (Dual Simultaneous BT Earphones/Speakers)
/// - `3`: Speakers + Bluetooth (Simulcast)
pub const AUDIO_SINK_LOCAL: u8 = 0;
pub const AUDIO_SINK_BT_SINGLE: u8 = 1;
pub const AUDIO_SINK_BT_SHARE: u8 = 2;
pub const AUDIO_SINK_BOTH: u8 = 3;

static AUDIO_SINK_MODE: AtomicU8 = AtomicU8::new(AUDIO_SINK_LOCAL);

pub fn sink_mode() -> u8 {
    AUDIO_SINK_MODE.load(Ordering::Relaxed)
}

pub fn sink_mode_name(mode: u8) -> &'static str {
    match mode {
        AUDIO_SINK_LOCAL => "Local Speakers",
        AUDIO_SINK_BT_SINGLE => "BT Earphones",
        AUDIO_SINK_BT_SHARE => "BT Audio Share",
        AUDIO_SINK_BOTH => "Speakers + BT",
        _ => "Local Speakers",
    }
}

pub fn set_sink_mode(mode: u8) -> u8 {
    let clamped = mode.min(AUDIO_SINK_BOTH);
    AUDIO_SINK_MODE.store(clamped, Ordering::Relaxed);
    crate::drivers::bt_audio::set_audio_sharing(clamped == AUDIO_SINK_BT_SHARE || clamped == AUDIO_SINK_BOTH);
    clamped
}

enum ActiveAudio {
    Hda(HdaController),
    Ac97(Ac97Controller),
    GenericPci {
        device_name: &'static str,
        vendor_id: u16,
        device_id: u16,
        subclass: u8,
    },
    PcSpeaker,
}

struct AudioState {
    backend: ActiveAudio,
    volume_pct: u8,
    muted: bool,
    streams_played: u32,
    stop_deadline_ns: u64,
}

static PLAYBACK_ACTIVE: AtomicBool = AtomicBool::new(false);

static AUDIO: IrqSpinLock<AudioState> = IrqSpinLock::new(AudioState {
    backend: ActiveAudio::PcSpeaker,
    volume_pct: 75,
    muted: false,
    streams_played: 0,
    stop_deadline_ns: 0,
});

fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let b = s.as_bytes();
    let n = b.len().min(N);
    out[..n].copy_from_slice(&b[..n]);
    out
}

/// Fast pure-integer triangle/sine-like wave approximation in `[-32767, +32767]`.
/// Uses a smooth parabolic sine curve (zero floating point, zero LUT bloat, warm sound!).
#[inline]
fn smooth_wave_i16(phase_q16: u32) -> i32 {
    // phase_q16 in [0, 65536) represents [0, 2*PI)
    let p = (phase_q16 & 0xFFFF) as i32;
    let half = p & 0x7FFF; // 0..32767
    // Parabola: 4 * x * (1 - x) scaled to 32767
    let norm = (half as i64) * ((32767 - half) as i64);
    let val = ((norm * 4) >> 15) as i32; // 0..32767
    if p < 32768 { val } else { -val }
}

/// Synthesize a clean, click-free stereo PCM tone with smooth attack/release envelope.
fn synth_tone_into(buf: &mut [i16], freq_hz: u32, duration_ms: u32, volume_pct: u8) -> usize {
    let freq = freq_hz.clamp(120, 4000);
    let max_frames = buf.len() / 2;
    let frames = (((duration_ms.clamp(20, 160) as u64) * (SAMPLE_RATE as u64)) / 1000)
        .min(max_frames as u64) as usize;
    let phase_step = (((freq as u64) << 16) / (SAMPLE_RATE as u64)) as u32;
    let amp = ((volume_pct as i32) * 14000) / 100;
    let fade = (frames / 8).clamp(64, 480);

    let mut phase = 0u32;
    for i in 0..frames {
        let env = if i < fade {
            (i as i32 * 256) / (fade as i32)
        } else if i + fade > frames {
            ((frames - i) as i32 * 256) / (fade as i32)
        } else {
            256
        };
        let w = smooth_wave_i16(phase);
        let s = (((w * amp) >> 15) * env) >> 8;
        let sample = s.clamp(-32000, 32000) as i16;
        buf[i * 2] = sample;
        buf[i * 2 + 1] = sample;
        phase = phase.wrapping_add(phase_step);
    }
    // Zero-tail to prevent stale audio clicks
    let tail_start = frames * 2;
    let tail_end = buf.len().min((frames + 256) * 2);
    for s in &mut buf[tail_start..tail_end] {
        *s = 0;
    }
    frames
}

/// Synthesize an understated, pleasant 2-note business chime (C5 -> G5 soft harmonic).
fn synth_chime_into(buf: &mut [i16], volume_pct: u8) -> usize {
    let max_frames = buf.len() / 2;
    let frames = max_frames.min(7680); // ~160 ms stereo @ 48 kHz
    let half = frames / 2;
    let step1 = ((523u64 << 16) / (SAMPLE_RATE as u64)) as u32; // C5
    let step2 = ((784u64 << 16) / (SAMPLE_RATE as u64)) as u32; // G5
    let amp = ((volume_pct as i32) * 13500) / 100;

    let mut p1 = 0u32;
    let mut p2 = 0u32;
    for i in 0..frames {
        let s = if i < half {
            let env = if i < 240 {
                (i as i32 * 256) / 240
            } else {
                256 - (((i - 240) as i32 * 180) / (half.saturating_sub(240).max(1) as i32))
            };
            let w = smooth_wave_i16(p1);
            p1 = p1.wrapping_add(step1);
            (((w * amp) >> 15) * env) >> 8
        } else {
            let j = i - half;
            let rem = frames - half;
            let env = if j < 240 {
                (j as i32 * 256) / 240
            } else {
                ((rem - j) as i32 * 256) / (rem.saturating_sub(240).max(1) as i32)
            };
            let w = (smooth_wave_i16(p2) * 3 + smooth_wave_i16(p1)) >> 2;
            p1 = p1.wrapping_add(step1);
            p2 = p2.wrapping_add(step2);
            (((w * amp) >> 15) * env) >> 8
        };
        let sample = s.clamp(-32000, 32000) as i16;
        buf[i * 2] = sample;
        buf[i * 2 + 1] = sample;
    }
    frames
}

/// Short non-blocking PC Speaker PIT Channel 2 beep (used only when no PCI audio controller exists).
fn pc_speaker_beep(freq_hz: u32, duration_ms: u32) {
    let freq = freq_hz.clamp(120, 4000);
    let divisor = (1_193_180u32 / freq).clamp(19, 65535) as u16;
    unsafe {
        outb(0x43, 0xB6);
        outb(0x42, (divisor & 0xFF) as u8);
        outb(0x42, (divisor >> 8) as u8);
        let tmp = inb(0x61);
        outb(0x61, tmp | 0x03);
    }
    let loops = (duration_ms.min(80) as usize) * 8000;
    for _ in 0..loops {
        core::hint::spin_loop();
    }
    unsafe {
        let tmp = inb(0x61);
        outb(0x61, tmp & !0x03);
    }
}

/// Probe PCI audio devices (Realtek/Intel HDA + cAVS first, then AC'97, then Ultra-Generic PCI Audio, then PC Speaker).
pub fn init() -> AudioInfo {
    let devs = drivers::snapshot_devices();
    let mut found: Option<ActiveAudio> = None;

    // 1. Intel HD Audio & Realtek ALC / cAVS (Class 0x04 Subclass 0x03, or Intel cAVS 8086 + 0x04:0x01 MMIO)
    for d in &devs {
        let is_hda_or_cavs = d.class_code == 0x04
            && (d.subclass == 0x03 || (d.subclass == 0x01 && d.vendor_id == 0x8086));
        if is_hda_or_cavs {
            if let Some(mut hda) = HdaController::probe(d) {
                hda.set_hw_volume(75, false);
                let drv_name = if hda.is_realtek { "realtek-hda" } else { "hda-audio" };
                drivers::register(DriverInfo {
                    name: drv_name,
                    category: "audio",
                    domain: DriverDomain::InKernel,
                    active: true,
                });
                crate::kprintln!(
                    "[audio] {} online on {:02x}:{:02x}.{} ({:04x}:{:04x}) codec=0x{:08x} ({}) via {} [{} DACs, {} pins: spk={} hp={} hdmi={}]",
                    drv_name,
                    hda.pci_bdf.0,
                    hda.pci_bdf.1,
                    hda.pci_bdf.2,
                    hda.pci_vid_did.0,
                    hda.pci_vid_did.1,
                    hda.codec_vendor_device,
                    hda.codec_name,
                    if hda.use_corb_rirb { "CORB/RIRB" } else { "ICW" },
                    hda.dac_nids.len(),
                    hda.pin_nids.len(),
                    hda.speaker_pins,
                    hda.hp_pins,
                    hda.hdmi_pins
                );
                found = Some(ActiveAudio::Hda(hda));
                break;
            }
        }
    }

    // 2. Intel AC'97 (Class 0x04, Subclass 0x01 with I/O BARs)
    if found.is_none() {
        for d in &devs {
            if d.class_code == 0x04 && d.subclass == 0x01 {
                if let Some(ac97) = Ac97Controller::probe(d) {
                    ac97.set_hw_volume(75, false);
                    drivers::register(DriverInfo {
                        name: "ac97-audio",
                        category: "audio",
                        domain: DriverDomain::InKernel,
                        active: true,
                    });
                    found = Some(ActiveAudio::Ac97(ac97));
                    break;
                }
            }
        }
    }

    // 3. Ultra-Generic PCI Multimedia Audio Fallback (VirtIO-Sound 1AF4:1059, Creative/ESS/Yamaha/USB/DSP)
    if found.is_none() {
        for d in &devs {
            if d.class_code == 0x04 {
                let name = match (d.vendor_id, d.device_id) {
                    (0x1AF4, 0x1059) => "VirtIO-Sound Audio (Generic)",
                    (0x10EC, _) => "Realtek PCI Audio (Generic)",
                    (0x8086, _) => "Intel cAVS/DSP Audio (Generic)",
                    (0x1022, _) | (0x1002, _) => "AMD HD/ACP Audio (Generic)",
                    (0x10DE, _) => "NVIDIA HDMI Audio (Generic)",
                    (0x1102, _) => "Creative Sound Blaster (Generic)",
                    (0x1274, _) => "Ensoniq AudioPCI (Generic)",
                    _ => "Generic PCI Audio Device",
                };
                drivers::register(DriverInfo {
                    name: "generic-audio",
                    category: "audio",
                    domain: DriverDomain::InKernel,
                    active: true,
                });
                found = Some(ActiveAudio::GenericPci {
                    device_name: name,
                    vendor_id: d.vendor_id,
                    device_id: d.device_id,
                    subclass: d.subclass,
                });
                break;
            }
        }
    }

    // 4. Universal PC Speaker Fallback
    if found.is_none() {
        drivers::register(DriverInfo {
            name: "pcspeaker",
            category: "audio",
            domain: DriverDomain::InKernel,
            active: true,
        });
        found = Some(ActiveAudio::PcSpeaker);
    }

    {
        let mut st = AUDIO.lock();
        st.backend = found.unwrap();
        st.volume_pct = 75;
        st.muted = false;
    }

    info()
}

pub fn info() -> AudioInfo {
    let st = AUDIO.lock();
    let (kind, dev_name_buf, drv_name, sr, ch, bits) = match &st.backend {
        ActiveAudio::Hda(h) => {
            let label = if !h.codec_name.is_empty() {
                h.codec_name.as_str()
            } else {
                h.device_name
            };
            let drv = if h.is_realtek { "realtek-hda" } else { "hda-audio" };
            (1u16, copy_fixed::<32>(label), drv, SAMPLE_RATE, 2u8, 16u16)
        }
        ActiveAudio::Ac97(a) => (2u16, copy_fixed::<32>(a.device_name), "ac97-audio", SAMPLE_RATE, 2u8, 16u16),
        ActiveAudio::GenericPci { device_name, .. } => {
            (4u16, copy_fixed::<32>(device_name), "generic-audio", SAMPLE_RATE, 2u8, 16u16)
        }
        ActiveAudio::PcSpeaker => (3u16, copy_fixed::<32>("PC Speaker (PIT Ch.2)"), "pcspeaker", 11931, 1u8, 1u16),
    };
    AudioInfo {
        present: 1,
        muted: if st.muted { 1 } else { 0 },
        volume_pct: st.volume_pct,
        channels: ch,
        sample_rate: sr,
        bits_per_sample: bits,
        controller_kind: kind,
        streams_played: st.streams_played,
        device_name: dev_name_buf,
        driver_name: copy_fixed::<16>(drv_name),
    }
}

/// Detailed hardware audio probe report for Settings -> Sound and `audio probe` in ZirvShell.
pub fn probe_report() -> String {
    let mut out = String::new();
    let mode = sink_mode();
    let bt_sinks = crate::drivers::bt_audio::active_sinks();
    let bt_share = crate::drivers::bt_audio::audio_sharing_enabled();
    let (vol, muted, streams, backend_desc) = {
        let st = AUDIO.lock();
        let desc = match &st.backend {
            ActiveAudio::Hda(h) => format!(
                "Driver: {} ({})\nPCI Controller: {:02x}:{:02x}.{} [{:04x}:{:04x}]\nCodec: {} (ID 0x{:08x} @ addr {})\nVerb Transport: {}\nTopology: {} DACs, {} Output Pins (Speakers={}, Headphones={}, HDMI={})\nFormat: {} Hz, 16-bit Stereo PCM (DMA BDL)",
                if h.is_realtek { "realtek-hda" } else { "hda-audio" },
                h.device_name,
                h.pci_bdf.0,
                h.pci_bdf.1,
                h.pci_bdf.2,
                h.pci_vid_did.0,
                h.pci_vid_did.1,
                h.codec_name,
                h.codec_vendor_device,
                h.codec_addr,
                if h.use_corb_rirb { "CORB/RIRB DMA" } else { "Immediate Command (ICW/IRR)" },
                h.dac_nids.len(),
                h.pin_nids.len(),
                h.speaker_pins,
                h.hp_pins,
                h.hdmi_pins,
                SAMPLE_RATE
            ),
            ActiveAudio::Ac97(a) => format!(
                "Driver: ac97-audio ({})\nI/O BARs: NAMBAR=0x{:04x} NABMBAR=0x{:04x}\nFormat: {} Hz, 16-bit Stereo PCM",
                a.device_name, a.nambar, a.nabmbar, SAMPLE_RATE
            ),
            ActiveAudio::GenericPci {
                device_name,
                vendor_id,
                device_id,
                subclass,
            } => format!(
                "Driver: generic-audio ({})\nPCI ID: {:04x}:{:04x} (Class 04:{:02x})\nFallback Routing: BT A2DP / PIT Ch.2",
                device_name, vendor_id, device_id, subclass
            ),
            ActiveAudio::PcSpeaker => String::from(
                "Driver: pcspeaker (PIT Channel 2)\nPCI Audio: None active (using universal speaker fallback)",
            ),
        };
        (st.volume_pct, st.muted, st.streams_played, desc)
    };

    out.push_str(&backend_desc);
    out.push_str(&format!(
        "\nVolume: {}% ({}) | Streams Played: {}\nOutput Sink: {} | BT A2DP Sinks: {} (Audio Sharing: {})",
        vol,
        if muted { "Muted" } else { "Active" },
        streams,
        sink_mode_name(mode),
        bt_sinks,
        if bt_share { "ON (Dual)" } else { "OFF" }
    ));

    let devs = drivers::snapshot_devices();
    let mut pci_audio_cnt = 0usize;
    for d in &devs {
        if d.class_code == 0x04 {
            if pci_audio_cnt == 0 {
                out.push_str("\nPCI Multimedia Bus Scan:");
            }
            pci_audio_cnt += 1;
            out.push_str(&format!(
                "\n  [{:02x}:{:02x}.{}] {:04x}:{:04x} class=04:{:02x} ({})",
                d.bus, d.slot, d.func, d.vendor_id, d.device_id, d.subclass, d.vendor_name
            ));
        }
    }
    out
}

/// Periodic 250 Hz timer hook: halts one-shot HDA / AC'97 DMA streams as soon as playback
/// finishes draining through the trailing silence buffer so tones never loop indefinitely.
pub fn on_timer_tick(now_ns: u64) {
    if !PLAYBACK_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let Some(mut st) = AUDIO.try_lock() else {
        return;
    };
    let deadline = st.stop_deadline_ns;
    if deadline == 0 {
        PLAYBACK_ACTIVE.store(false, Ordering::Release);
        return;
    }
    let done = match &mut st.backend {
        ActiveAudio::Hda(h) => h.is_playback_finished(now_ns, deadline),
        ActiveAudio::Ac97(_) => now_ns >= deadline,
        ActiveAudio::GenericPci { .. } | ActiveAudio::PcSpeaker => true,
    };
    if done {
        match &mut st.backend {
            ActiveAudio::Hda(h) => h.stop_stream(),
            ActiveAudio::Ac97(a) => a.stop_stream(),
            ActiveAudio::GenericPci { .. } | ActiveAudio::PcSpeaker => {}
        }
        st.stop_deadline_ns = 0;
        PLAYBACK_ACTIVE.store(false, Ordering::Release);
    }
}

pub fn set_volume(pct: u8) {
    let mut st = AUDIO.lock();
    st.volume_pct = pct.min(100);
    if st.volume_pct > 0 && st.muted {
        st.muted = false;
    }
    let vol = st.volume_pct;
    let muted = st.muted;
    match &mut st.backend {
        ActiveAudio::Hda(h) => {
            h.set_hw_volume(vol, muted);
            if muted || vol == 0 {
                h.stop_stream();
                st.stop_deadline_ns = 0;
                PLAYBACK_ACTIVE.store(false, Ordering::Release);
            }
        }
        ActiveAudio::Ac97(a) => {
            a.set_hw_volume(vol, muted);
            if muted || vol == 0 {
                a.stop_stream();
                st.stop_deadline_ns = 0;
                PLAYBACK_ACTIVE.store(false, Ordering::Release);
            }
        }
        ActiveAudio::GenericPci { .. } | ActiveAudio::PcSpeaker => {}
    }
}

pub fn set_mute(muted: bool) {
    let mut st = AUDIO.lock();
    st.muted = muted;
    let vol = st.volume_pct;
    match &mut st.backend {
        ActiveAudio::Hda(h) => {
            h.set_hw_volume(vol, muted);
            if muted {
                h.stop_stream();
                st.stop_deadline_ns = 0;
                PLAYBACK_ACTIVE.store(false, Ordering::Release);
            }
        }
        ActiveAudio::Ac97(a) => {
            a.set_hw_volume(vol, muted);
            if muted {
                a.stop_stream();
                st.stop_deadline_ns = 0;
                PLAYBACK_ACTIVE.store(false, Ordering::Release);
            }
        }
        ActiveAudio::GenericPci { .. } | ActiveAudio::PcSpeaker => {}
    }
}

pub fn play_tone(freq_hz: u32, duration_ms: u32) {
    let mode = sink_mode();
    let bt_active = crate::drivers::bt_audio::active_sinks() > 0;
    let send_bt = bt_active && mode != AUDIO_SINK_LOCAL;
    let play_local = !send_bt || mode == AUDIO_SINK_BOTH;

    let vol = {
        let mut st = AUDIO.lock();
        if st.muted || st.volume_pct == 0 {
            return;
        }
        let vol = st.volume_pct;
        if play_local {
            let dur_ns = match &mut st.backend {
                ActiveAudio::Hda(h) => {
                    let frames = synth_tone_into(h.pcm_buf_mut(), freq_hz, duration_ms, vol);
                    h.play_pcm_slice(frames)
                }
                ActiveAudio::Ac97(a) => {
                    let frames = synth_tone_into(a.pcm_buf_mut(), freq_hz, duration_ms, vol);
                    a.play_pcm_slice(frames)
                }
                ActiveAudio::GenericPci { .. } | ActiveAudio::PcSpeaker => {
                    pc_speaker_beep(freq_hz, duration_ms);
                    0
                }
            };
            if dur_ns > 0 {
                st.stop_deadline_ns =
                    crate::sched::monotonic_ns().saturating_add(dur_ns * 3 + 250_000_000);
                PLAYBACK_ACTIVE.store(true, Ordering::Release);
            }
        }
        st.streams_played = st.streams_played.wrapping_add(1);
        vol
    };

    if send_bt {
        let mut pcm = alloc::vec![0i16; 4096 * 2];
        let frames = synth_tone_into(&mut pcm, freq_hz, duration_ms.min(85), vol);
        crate::drivers::bt_audio::stream_pcm_48k_stereo(&pcm[..frames * 2], vol);
    }
}

pub fn play_chime() {
    let mode = sink_mode();
    let bt_active = crate::drivers::bt_audio::active_sinks() > 0;
    let send_bt = bt_active && mode != AUDIO_SINK_LOCAL;
    let play_local = !send_bt || mode == AUDIO_SINK_BOTH;

    let vol = {
        let mut st = AUDIO.lock();
        if st.muted || st.volume_pct == 0 {
            return;
        }
        let vol = st.volume_pct;
        if play_local {
            let dur_ns = match &mut st.backend {
                ActiveAudio::Hda(h) => {
                    let frames = synth_chime_into(h.pcm_buf_mut(), vol);
                    h.play_pcm_slice(frames)
                }
                ActiveAudio::Ac97(a) => {
                    let frames = synth_chime_into(a.pcm_buf_mut(), vol);
                    a.play_pcm_slice(frames)
                }
                ActiveAudio::GenericPci { .. } | ActiveAudio::PcSpeaker => {
                    pc_speaker_beep(523, 35);
                    pc_speaker_beep(784, 45);
                    0
                }
            };
            if dur_ns > 0 {
                st.stop_deadline_ns =
                    crate::sched::monotonic_ns().saturating_add(dur_ns * 3 + 250_000_000);
                PLAYBACK_ACTIVE.store(true, Ordering::Release);
            }
        }
        st.streams_played = st.streams_played.wrapping_add(1);
        vol
    };

    if send_bt {
        let mut pcm = alloc::vec![0i16; 7680 * 2];
        let frames = synth_chime_into(&mut pcm, vol);
        crate::drivers::bt_audio::stream_pcm_48k_stereo(&pcm[..frames * 2], vol);
    }
}
