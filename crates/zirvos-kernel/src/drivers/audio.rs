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

use crate::arch::{inb, inl, inw, io_wait, outb, outl, outw};
use crate::drivers::{self, pci, DeviceNode, DriverDomain, DriverInfo};
use crate::mm::{self, frame, phys_to_virt};
use crate::sync::IrqSpinLock;
use core::sync::atomic::{fence, AtomicBool, Ordering};
use zirvos_abi::AudioInfo;

const SAMPLE_RATE: u32 = 48_000;
const DMA_PCM_PAGES: usize = 8; // 32 KiB PCM buffer (~170 ms stereo @ 48 kHz 16-bit)
const DMA_PCM_BYTES: usize = DMA_PCM_PAGES * 4096;

// Intel HDA MMIO registers
const HDA_GCAP: usize = 0x00;
const HDA_GCTL: usize = 0x08;
const HDA_STATESTS: usize = 0x0E;
const HDA_INTCTL: usize = 0x20;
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
    out_sd_base: usize,
    codec_addr: u32,
    dac_nid: u32,
    pin_nid: u32,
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

    /// Issue a 32-bit HDA Codec Verb via Immediate Command registers (`ICW`/`IRR`/`ICS`).
    fn verb(&self, codec: u32, nid: u32, verb_payload: u32) -> Option<u32> {
        // Wait for Immediate Command Busy (ICB, bit 0) clear
        for _ in 0..20_000 {
            if (self.rd16(HDA_ICS) & 1) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        // Clear IRV (bit 1) by writing 1 to it
        self.wr16(HDA_ICS, 1 << 1);
        let cmd = ((codec & 0xF) << 28) | ((nid & 0xFF) << 20) | (verb_payload & 0xF_FFFF);
        self.wr32(HDA_ICW, cmd);
        // Set ICB (bit 0) to dispatch
        self.wr16(HDA_ICS, 1);

        for _ in 0..40_000 {
            let st = self.rd16(HDA_ICS);
            if (st & (1 << 1)) != 0 {
                let resp = self.rd32(HDA_IRR);
                self.wr16(HDA_ICS, 1 << 1);
                return Some(resp);
            }
            core::hint::spin_loop();
        }
        None
    }

    fn probe(dev: &DeviceNode) -> Option<Self> {
        if dev.class_code != 0x04 || dev.subclass != 0x03 {
            return None;
        }
        let bar0 = pci::read_bar(dev.bus, dev.slot, dev.func, 0);
        if bar0 == 0 || (bar0 & 1) != 0 {
            return None;
        }
        pci::enable_bus_master(dev.bus, dev.slot, dev.func);
        let mmio = mm::map_mmio_uc(bar0, 16 * 1024).unwrap_or_else(|| {
            mm::ensure_mmio_mapped(bar0, 16 * 1024);
            phys_to_virt(bar0)
        });

        let bdl_phys = frame::alloc_frame()?;
        let pcm_phys = frame::alloc_contiguous(DMA_PCM_PAGES)?;
        let silence_phys = frame::alloc_contiguous(DMA_PCM_PAGES)?;
        let bdl_virt = phys_to_virt(bdl_phys);
        let pcm_virt = phys_to_virt(pcm_phys);
        let silence_virt = phys_to_virt(silence_phys);
        unsafe {
            core::ptr::write_bytes(bdl_virt as *mut u8, 0, 4096);
            core::ptr::write_bytes(pcm_virt as *mut u8, 0, DMA_PCM_BYTES);
            core::ptr::write_bytes(silence_virt as *mut u8, 0, DMA_PCM_BYTES);
        }

        let device_name = match (dev.vendor_id, dev.device_id) {
            (0x8086, 0x2668) => "Intel ICH6 HD Audio",
            (0x8086, 0x293E) => "Intel ICH9 HD Audio",
            (0x8086, _) => "Intel High Definition Audio",
            (0x1022, _) | (0x1002, _) => "AMD High Definition Audio",
            (0x10DE, _) => "NVIDIA HD Audio",
            _ => "High Definition Audio",
        };

        let mut hda = Self {
            mmio,
            out_sd_base: 0x100,
            codec_addr: 0,
            dac_nid: 2,
            pin_nid: 3,
            bdl_phys,
            bdl_virt,
            pcm_phys,
            pcm_virt,
            silence_phys,
            active_audio_bytes: 0,
            prev_lpib: 0,
            device_name,
        };

        // 1. Controller Reset (`GCTL.CRST = 0` -> wait -> `GCTL.CRST = 1`)
        hda.wr32(HDA_GCTL, 0);
        for _ in 0..50_000 {
            if (hda.rd32(HDA_GCTL) & 1) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        hda.wr32(HDA_GCTL, 1);
        for _ in 0..100_000 {
            if (hda.rd32(HDA_GCTL) & 1) != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        if (hda.rd32(HDA_GCTL) & 1) == 0 {
            return None;
        }
        // Wait briefly for codecs to enumerate in STATESTS
        for _ in 0..30_000 {
            if hda.rd16(HDA_STATESTS) != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        hda.wr32(HDA_INTCTL, 0);

        // Compute first Output Stream Descriptor offset: `0x80 + num_iss * 0x20`
        let gcap = hda.rd16(HDA_GCAP);
        let num_iss = ((gcap >> 8) & 0x0F) as usize;
        let num_oss = ((gcap >> 12) & 0x0F) as usize;
        if num_oss == 0 {
            return None;
        }
        hda.out_sd_base = 0x80 + num_iss * 0x20;

        // Discover active codec address from STATESTS bitmask
        let statests = hda.rd16(HDA_STATESTS);
        let mut codec = 0u32;
        for c in 0..15u32 {
            if (statests & (1u16 << c)) != 0 {
                codec = c;
                break;
            }
        }
        hda.codec_addr = codec;

        // Discover Audio Function Group & Output DAC / Output Pin Widgets
        if let Some(sub) = hda.verb(codec, 0, 0xF00_04) {
            let afg_start = (sub >> 16) & 0xFF;
            let afg_count = sub & 0xFF;
            let mut afg_nid = 1u32;
            for i in 0..afg_count.min(8) {
                let n = afg_start + i;
                if let Some(ft) = hda.verb(codec, n, 0xF00_05) {
                    if (ft & 0xFF) == 0x01 {
                        afg_nid = n;
                        break;
                    }
                }
            }
            // Power up AFG (D0)
            let _ = hda.verb(codec, afg_nid, 0x705_00);
            if let Some(wn) = hda.verb(codec, afg_nid, 0xF00_04) {
                let w_start = (wn >> 16) & 0xFF;
                let w_count = (wn & 0xFF).min(32);
                let mut found_dac = None;
                let mut found_pin = None;
                for i in 0..w_count {
                    let nid = w_start + i;
                    if let Some(caps) = hda.verb(codec, nid, 0xF00_09) {
                        let wtype = (caps >> 20) & 0xF;
                        if wtype == 0x0 && found_dac.is_none() {
                            found_dac = Some(nid);
                        } else if wtype == 0x4 && found_pin.is_none() {
                            // Check Pin Capabilities (output capable = bit 4)
                            if let Some(pc) = hda.verb(codec, nid, 0xF00_0C) {
                                if (pc & (1 << 4)) != 0 {
                                    found_pin = Some(nid);
                                }
                            }
                        }
                    }
                }
                if let Some(d) = found_dac {
                    hda.dac_nid = d;
                }
                if let Some(p) = found_pin {
                    hda.pin_nid = p;
                }
            }
        }

        // Configure Output DAC (stream tag = 1, ch = 0, format = 48 kHz 16-bit Stereo = 0x0011)
        let _ = hda.verb(hda.codec_addr, hda.dac_nid, 0x705_00); // Power D0
        let _ = hda.verb(hda.codec_addr, hda.dac_nid, 0x706_10); // Stream 1, channel 0
        let _ = hda.verb(hda.codec_addr, hda.dac_nid, 0x200_11); // 48 kHz, 16-bit, 2 ch
        let _ = hda.verb(hda.codec_addr, hda.dac_nid, 0x3B0_7F); // Unmute output amp, max gain

        // Configure Output Pin Widget (enable output + headphone amp + EAPD + unmute)
        let _ = hda.verb(hda.codec_addr, hda.pin_nid, 0x705_00); // Power D0
        let _ = hda.verb(hda.codec_addr, hda.pin_nid, 0x707_C0); // Pin Out Enable + HP Enable
        let _ = hda.verb(hda.codec_addr, hda.pin_nid, 0x70C_02); // EAPD Enable
        let _ = hda.verb(hda.codec_addr, hda.pin_nid, 0x3B0_7F); // Unmute pin output amp

        hda.setup_bdl();
        Some(hda)
    }

    fn setup_bdl(&self) {
        // 2-entry BDL covering the full 32 KiB PCM buffer (HDA spec requires >= 2 BDL entries)
        let half = (DMA_PCM_BYTES / 2) as u32;
        let bdl = self.bdl_virt as *mut HdaBdlEntry;
        unsafe {
            *bdl.add(0) = HdaBdlEntry {
                addr: self.pcm_phys,
                len: half,
                ioc: 0,
            };
            *bdl.add(1) = HdaBdlEntry {
                addr: self.pcm_phys + half as u64,
                len: half,
                ioc: 0,
            };
        }
        fence(Ordering::SeqCst);
    }

    fn set_hw_volume(&self, volume_pct: u8, muted: bool) {
        let gain: u32 = if muted || volume_pct == 0 {
            0x80 // Mute bit
        } else {
            ((volume_pct as u32) * 0x7F) / 100
        };
        let _ = self.verb(self.codec_addr, self.dac_nid, 0x3B000 | gain);
        let _ = self.verb(self.codec_addr, self.pin_nid, 0x3B000 | gain);
    }

    fn stop_stream(&mut self) {
        let base = self.out_sd_base;
        // Clear RUN (bit 1) while preserving Stream Tag so QEMU/HW cleanly stops output DMA.
        self.wr8(base + SD_CTL, 0);
        for _ in 0..2_000 {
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

        // Stop & reset stream descriptor
        self.wr8(base + SD_CTL, 0);
        for _ in 0..10_000 {
            if (self.rd8(base + SD_CTL) & 0x02) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.wr8(base + SD_CTL, 0x01); // SRST
        for _ in 0..10_000 {
            if (self.rd8(base + SD_CTL) & 0x01) != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.wr8(base + SD_CTL, 0x00);
        for _ in 0..10_000 {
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
        }
        fence(Ordering::SeqCst);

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

enum ActiveAudio {
    Hda(HdaController),
    Ac97(Ac97Controller),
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

/// Probe PCI audio devices (Intel HDA first, then AC'97, then PC Speaker fallback).
pub fn init() -> AudioInfo {
    let devs = drivers::snapshot_devices();
    let mut found: Option<ActiveAudio> = None;

    // 1. Intel HD Audio (Class 0x04, Subclass 0x03)
    for d in &devs {
        if d.class_code == 0x04 && d.subclass == 0x03 {
            if let Some(hda) = HdaController::probe(d) {
                hda.set_hw_volume(75, false);
                drivers::register(DriverInfo {
                    name: "hda-audio",
                    category: "audio",
                    domain: DriverDomain::InKernel,
                    active: true,
                });
                found = Some(ActiveAudio::Hda(hda));
                break;
            }
        }
    }

    // 2. Intel AC'97 (Class 0x04, Subclass 0x01)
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

    // 3. Universal PC Speaker Fallback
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
    let (kind, dev_name, drv_name, sr, ch, bits) = match &st.backend {
        ActiveAudio::Hda(h) => (1u16, h.device_name, "hda-audio", SAMPLE_RATE, 2u8, 16u16),
        ActiveAudio::Ac97(a) => (2u16, a.device_name, "ac97-audio", SAMPLE_RATE, 2u8, 16u16),
        ActiveAudio::PcSpeaker => (3u16, "PC Speaker (PIT Ch.2)", "pcspeaker", 11931, 1u8, 1u16),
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
        device_name: copy_fixed::<32>(dev_name),
        driver_name: copy_fixed::<16>(drv_name),
    }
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
        ActiveAudio::PcSpeaker => true,
    };
    if done {
        match &mut st.backend {
            ActiveAudio::Hda(h) => h.stop_stream(),
            ActiveAudio::Ac97(a) => a.stop_stream(),
            ActiveAudio::PcSpeaker => {}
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
        ActiveAudio::PcSpeaker => {}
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
        ActiveAudio::PcSpeaker => {}
    }
}

pub fn play_tone(freq_hz: u32, duration_ms: u32) {
    let mut st = AUDIO.lock();
    if st.muted || st.volume_pct == 0 {
        return;
    }
    let vol = st.volume_pct;
    let dur_ns = match &mut st.backend {
        ActiveAudio::Hda(h) => {
            let frames = synth_tone_into(h.pcm_buf_mut(), freq_hz, duration_ms, vol);
            h.play_pcm_slice(frames)
        }
        ActiveAudio::Ac97(a) => {
            let frames = synth_tone_into(a.pcm_buf_mut(), freq_hz, duration_ms, vol);
            a.play_pcm_slice(frames)
        }
        ActiveAudio::PcSpeaker => {
            pc_speaker_beep(freq_hz, duration_ms);
            0
        }
    };
    if dur_ns > 0 {
        // Primary stop is hardware LPIB advancing into the 170 ms trailing silence buffer;
        // generous wall-clock fallback guarantees halt even if virtual audio clock lags.
        st.stop_deadline_ns = crate::sched::monotonic_ns().saturating_add(dur_ns * 3 + 250_000_000);
        PLAYBACK_ACTIVE.store(true, Ordering::Release);
    }
    st.streams_played = st.streams_played.wrapping_add(1);
}

pub fn play_chime() {
    let mut st = AUDIO.lock();
    if st.muted || st.volume_pct == 0 {
        return;
    }
    let vol = st.volume_pct;
    let dur_ns = match &mut st.backend {
        ActiveAudio::Hda(h) => {
            let frames = synth_chime_into(h.pcm_buf_mut(), vol);
            h.play_pcm_slice(frames)
        }
        ActiveAudio::Ac97(a) => {
            let frames = synth_chime_into(a.pcm_buf_mut(), vol);
            a.play_pcm_slice(frames)
        }
        ActiveAudio::PcSpeaker => {
            pc_speaker_beep(523, 35);
            pc_speaker_beep(784, 45);
            0
        }
    };
    if dur_ns > 0 {
        st.stop_deadline_ns = crate::sched::monotonic_ns().saturating_add(dur_ns * 3 + 250_000_000);
        PLAYBACK_ACTIVE.store(true, Ordering::Release);
    }
    st.streams_played = st.streams_played.wrapping_add(1);
}
