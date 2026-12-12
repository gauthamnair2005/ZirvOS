//! Full USB Bluetooth HCI Core Stack & Realtek RTL8723DE Bluetooth Driver (`bt-hci-usb`).
//!
//! Features:
//! - Full Bluetooth Core Spec 4.2 / 5.x USB HCI transport over xHCI:
//!   - EP0 Class Control OUT for HCI Commands (`bmRequestType=0x20, bRequest=0x00`)
//!   - Interrupt IN endpoint with multi-packet HCI Event reassembly
//!   - Bulk IN / Bulk OUT endpoints for ACL / L2CAP data frames
//! - Native **Realtek RTL8723DE** (`0BDA:B009`, `0BDA:D723`, `0BDA:B00A`, `0BDA:B00B`, `0BDA:B00C`)
//!   ROM version query (`0xFC6D`) & external firmware/config patch loader (`0xFC20`, loading
//!   `/lib/firmware/rtl_bt/rtl8723d_fw.bin` + `rtl8723d_config.bin` from ZirvFS or mounted drives).
//! - Classic BR/EDR Discovery (`HCI_Inquiry` + Extended Inquiry Response + `Remote_Name_Request`)
//!   AND Bluetooth Low Energy (`LE_Set_Scan_Parameters` + `LE_Set_Scan_Enable` + `LE_Advertising_Report`).
//! - Secure Simple Pairing (SSP Just-Works auto-reply), Legacy PIN fallback, Link Key storage,
//!   ACL Connection / Disconnection (`0x0405` / `0x200D` / `0x0406`), and Radio Power control.

use alloc::format;
use alloc::vec::Vec;
use crate::arch::Timeout;
use crate::drivers::{self, xhci, DriverDomain, DriverInfo};
use crate::kprintln;
use crate::sched;
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{BtDeviceRecord, BtInfo, BT_DEV_BLE, BT_DEV_CONNECTED, BT_DEV_PAIRED};

// Standard Bluetooth HCI Command Opcodes (OGF << 10 | OCF)
const HCI_INQUIRY: u16 = 0x0401;
const HCI_INQUIRY_CANCEL: u16 = 0x0402;
const HCI_CREATE_CONNECTION: u16 = 0x0405;
const HCI_DISCONNECT: u16 = 0x0406;
const HCI_ACCEPT_CONN_REQ: u16 = 0x0409;
const HCI_LINK_KEY_REQ_REPLY: u16 = 0x040B;
const HCI_LINK_KEY_REQ_NEG_REPLY: u16 = 0x040C;
const HCI_PIN_CODE_REQ_REPLY: u16 = 0x040D;
const HCI_REMOTE_NAME_REQ: u16 = 0x0419;
const HCI_IO_CAP_REQ_REPLY: u16 = 0x042B;
const HCI_USER_CONFIRM_REPLY: u16 = 0x042C;

const HCI_SET_EVENT_MASK: u16 = 0x0C01;
const HCI_RESET: u16 = 0x0C03;
const HCI_WRITE_LOCAL_NAME: u16 = 0x0C13;
const HCI_WRITE_SCAN_ENABLE: u16 = 0x0C1A;
const HCI_WRITE_CLASS_OF_DEV: u16 = 0x0C24;
const HCI_WRITE_INQUIRY_MODE: u16 = 0x0C45;
const HCI_WRITE_SSP_MODE: u16 = 0x0C56;

const HCI_READ_LOCAL_VERSION: u16 = 0x1001;
const HCI_READ_BUFFER_SIZE: u16 = 0x1005;
const HCI_READ_BD_ADDR: u16 = 0x1009;

const HCI_LE_SET_EVENT_MASK: u16 = 0x2001;
const HCI_LE_READ_BUFFER_SIZE: u16 = 0x2002;
const HCI_LE_SET_SCAN_PARAMS: u16 = 0x200B;
const HCI_LE_SET_SCAN_ENABLE: u16 = 0x200C;
const HCI_LE_CREATE_CONN: u16 = 0x200D;

// Realtek Vendor-Specific HCI Opcodes (OGF 0x3F)
const RTL_HCI_DOWNLOAD_PATCH: u16 = 0xFC20;
const RTL_HCI_READ_ROM_VER: u16 = 0xFC6D;

// Standard Bluetooth HCI Event Codes
const EVT_INQUIRY_COMPLETE: u8 = 0x01;
const EVT_INQUIRY_RESULT: u8 = 0x02;
const EVT_CONN_COMPLETE: u8 = 0x03;
const EVT_CONN_REQUEST: u8 = 0x04;
const EVT_DISCONN_COMPLETE: u8 = 0x05;
const EVT_REMOTE_NAME_COMPLETE: u8 = 0x07;
const EVT_CMD_COMPLETE: u8 = 0x0E;
const EVT_CMD_STATUS: u8 = 0x0F;
const EVT_PIN_CODE_REQ: u8 = 0x16;
const EVT_LINK_KEY_REQ: u8 = 0x17;
const EVT_LINK_KEY_NOTIFY: u8 = 0x18;
const EVT_INQUIRY_RESULT_RSSI: u8 = 0x22;
const EVT_EXTENDED_INQUIRY_RESULT: u8 = 0x2F;
const EVT_IO_CAP_REQ: u8 = 0x31;
const EVT_USER_CONFIRM_REQ: u8 = 0x33;
const EVT_LE_META: u8 = 0x3E;

const MAX_BT_DEVICES: usize = 32;

#[derive(Clone, Copy)]
struct BtPeerEntry {
    rec: BtDeviceRecord,
    conn_handle: u16,
    link_key: [u8; 16],
    has_link_key: bool,
    name_requested: bool,
    le_addr_type: u8,
}

impl BtPeerEntry {
    fn new(bd_addr: [u8; 6], rssi: i8, cod: u32, is_ble: bool, le_addr_type: u8) -> Self {
        Self {
            rec: BtDeviceRecord {
                bd_addr,
                rssi,
                connected: if is_ble { BT_DEV_BLE } else { 0 },
                class_of_dev: cod,
                name: [0; 32],
            },
            conn_handle: 0xFFFF,
            link_key: [0; 16],
            has_link_key: false,
            name_requested: false,
            le_addr_type,
        }
    }
}

struct BtState {
    present: bool,
    initialized: bool,
    powered: bool,
    scanning: bool,
    fw_loaded: bool,
    hci_version: u8,
    lmp_subversion: u16,
    vendor_id: u16,
    product_id: u16,
    bd_addr: [u8; 6],
    acl_mtu: u16,
    controller_name: &'static str,
    peers: Vec<BtPeerEntry>,
}

impl BtState {
    const fn new() -> Self {
        Self {
            present: false,
            initialized: false,
            powered: false,
            scanning: false,
            fw_loaded: false,
            hci_version: 0x08, // Bluetooth 4.2 default
            lmp_subversion: 0,
            vendor_id: 0,
            product_id: 0,
            bd_addr: [0; 6],
            acl_mtu: 256,
            controller_name: "No Bluetooth Controller",
            peers: Vec::new(),
        }
    }

    fn upsert_peer(
        &mut self,
        bd_addr: [u8; 6],
        rssi: i8,
        cod: u32,
        is_ble: bool,
        le_addr_type: u8,
        name: Option<&[u8]>,
    ) -> usize {
        if let Some(pos) = self.peers.iter().position(|p| p.rec.bd_addr == bd_addr) {
            let p = &mut self.peers[pos];
            p.rec.rssi = rssi;
            if cod != 0 {
                p.rec.class_of_dev = cod;
            }
            if is_ble {
                p.rec.connected |= BT_DEV_BLE;
                p.le_addr_type = le_addr_type;
            }
            if let Some(nb) = name {
                if !nb.is_empty() {
                    copy_name_bytes(&mut p.rec.name, nb);
                }
            }
            pos
        } else {
            if self.peers.len() >= MAX_BT_DEVICES {
                // Evict oldest unconnected peer
                if let Some(evict) = self
                    .peers
                    .iter()
                    .position(|p| (p.rec.connected & (BT_DEV_CONNECTED | BT_DEV_PAIRED)) == 0)
                {
                    self.peers.remove(evict);
                } else {
                    return 0;
                }
            }
            let mut entry = BtPeerEntry::new(bd_addr, rssi, cod, is_ble, le_addr_type);
            if let Some(nb) = name {
                if !nb.is_empty() {
                    copy_name_bytes(&mut entry.rec.name, nb);
                }
            }
            self.peers.push(entry);
            self.peers.len() - 1
        }
    }
}

static BT: IrqSpinLock<BtState> = IrqSpinLock::new(BtState::new());

fn copy_fixed<const N: usize>(dst: &mut [u8; N], src: &str) {
    dst.fill(0);
    let b = src.as_bytes();
    let n = b.len().min(N);
    dst[..n].copy_from_slice(&b[..n]);
}

fn copy_name_bytes(dst: &mut [u8; 32], src: &[u8]) {
    dst.fill(0);
    let mut out = 0usize;
    for &b in src {
        if b == 0 || out >= dst.len() {
            break;
        }
        if (0x20..=0x7E).contains(&b) {
            dst[out] = b;
            out += 1;
        }
    }
}

/// Extract Complete Local Name (`0x09`) or Shortened Local Name (`0x08`) from EIR / BLE AD bytes.
fn parse_ad_local_name(ad: &[u8]) -> Option<&[u8]> {
    let mut i = 0usize;
    let mut short_name: Option<&[u8]> = None;
    while i < ad.len() {
        let len = ad[i] as usize;
        if len == 0 || i + 1 + len > ad.len() {
            break;
        }
        let ad_type = ad[i + 1];
        let payload = &ad[i + 2..i + 1 + len];
        if ad_type == 0x09 && !payload.is_empty() {
            return Some(payload);
        }
        if ad_type == 0x08 && !payload.is_empty() && short_name.is_none() {
            short_name = Some(payload);
        }
        i += 1 + len;
    }
    short_name
}

/// Build and send an HCI Command packet `[ocf_lo, ogf_hi, param_len, params...]`.
fn send_hci_cmd(opcode: u16, params: &[u8]) -> bool {
    if params.len() > 255 {
        return false;
    }
    let mut pkt = [0u8; 258];
    pkt[0] = (opcode & 0xFF) as u8;
    pkt[1] = (opcode >> 8) as u8;
    pkt[2] = params.len() as u8;
    pkt[3..3 + params.len()].copy_from_slice(params);
    xhci::bt_send_cmd(&pkt[..3 + params.len()])
}

/// Send an HCI Command and wait up to `timeout_ms` for its `Command_Complete (0x0E)` or
/// `Command_Status (0x0F)`, processing any unrelated HCI events cleanly along the way.
/// Returns `Some((status, return_params_vec))` on match.
fn send_hci_cmd_sync(opcode: u16, params: &[u8], timeout_ms: u64) -> Option<(u8, Vec<u8>)> {
    if !send_hci_cmd(opcode, params) {
        return None;
    }
    let dl = Timeout::from_ms(timeout_ms);
    let mut ev_buf = [0u8; 260];
    while !dl.expired() {
        xhci::bt_pump();
        while let Some(n) = xhci::bt_pop_event(&mut ev_buf) {
            if n < 2 {
                continue;
            }
            let code = ev_buf[0];
            let plen = (ev_buf[1] as usize).min(n - 2);
            let body = &ev_buf[2..2 + plen];
            if code == EVT_CMD_COMPLETE && body.len() >= 4 {
                let op = u16::from_le_bytes([body[1], body[2]]);
                if op == opcode {
                    let st = body[3];
                    let ret = if body.len() > 4 {
                        body[4..].to_vec()
                    } else {
                        Vec::new()
                    };
                    return Some((st, ret));
                }
            } else if code == EVT_CMD_STATUS && body.len() >= 4 {
                let op = u16::from_le_bytes([body[2], body[3]]);
                if op == opcode {
                    return Some((body[0], Vec::new()));
                }
            } else {
                handle_hci_event(code, body);
            }
        }
        core::hint::spin_loop();
    }
    None
}

/// Search ZirvFS and all mounted partitions for a Realtek BT firmware/config file.
fn load_firmware_blob(filename: &str) -> Option<Vec<u8>> {
    let static_paths = [
        format!("/lib/firmware/rtl_bt/{}", filename),
        format!("/etc/firmware/rtl_bt/{}", filename),
        format!("/tmp/{}", filename),
    ];
    for path in &static_paths {
        if let Ok(data) = crate::zirvfs::read_file(path) {
            if !data.is_empty() {
                return Some(data);
            }
        }
    }
    // Also inspect mounted drives (/mnt/*) so external USB/HDD firmware works automatically
    let mounts = crate::zirvfs::list_mounts(16);
    for m in &mounts {
        let mp = core::str::from_utf8(&m.mountpoint)
            .unwrap_or("")
            .trim_end_matches('\0');
        if mp.starts_with("/mnt/") {
            for sub in &["lib/firmware/rtl_bt", "firmware/rtl_bt", "firmware"] {
                let path = format!("{}/{}/{}", mp, sub, filename);
                if let Ok(data) = crate::zirvfs::read_file(&path) {
                    if !data.is_empty() {
                        return Some(data);
                    }
                }
            }
        }
    }
    None
}

/// Parse a Realtek `"Realtech"` multi-patch container (`rtl8723d_fw.bin`) for `rom_ver`,
/// optionally append `rtl8723d_config.bin`, and download in 252-byte chunks via `0xFC20`.
fn upload_realtek_rtl8723d_patch(rom_ver: u8) -> bool {
    let Some(fw_raw) = load_firmware_blob("rtl8723d_fw.bin") else {
        return false;
    };
    let mut payload: Vec<u8> = Vec::new();

    // Check Realtek 8-byte signature "Realtech"
    if fw_raw.len() >= 14 && &fw_raw[0..8] == b"Realtech" {
        let fw_ver = u32::from_le_bytes([fw_raw[8], fw_raw[9], fw_raw[10], fw_raw[11]]);
        let num_patches = u16::from_le_bytes([fw_raw[12], fw_raw[13]]) as usize;
        let target_chip = (rom_ver as u16).saturating_add(1);
        let table_base = 14usize;
        // Layout: chip_id[N] (u16), patch_len[N] (u16), patch_off[N] (u32)
        if num_patches > 0 && table_base + num_patches * 8 <= fw_raw.len() {
            let mut chosen: Option<(usize, usize)> = None;
            for i in 0..num_patches {
                let cid_off = table_base + i * 2;
                let len_off = table_base + num_patches * 2 + i * 2;
                let off_off = table_base + num_patches * 4 + i * 4;
                let cid = u16::from_le_bytes([fw_raw[cid_off], fw_raw[cid_off + 1]]);
                let plen = u16::from_le_bytes([fw_raw[len_off], fw_raw[len_off + 1]]) as usize;
                let poff = u32::from_le_bytes([
                    fw_raw[off_off],
                    fw_raw[off_off + 1],
                    fw_raw[off_off + 2],
                    fw_raw[off_off + 3],
                ]) as usize;
                if poff + plen <= fw_raw.len() && plen >= 4 {
                    if cid == target_chip {
                        chosen = Some((poff, plen));
                        break;
                    }
                    if chosen.is_none() {
                        chosen = Some((poff, plen));
                    }
                }
            }
            if let Some((poff, plen)) = chosen {
                payload.extend_from_slice(&fw_raw[poff..poff + plen - 4]);
                payload.extend_from_slice(&fw_ver.to_le_bytes());
            }
        }
    }
    if payload.is_empty() {
        payload = fw_raw;
    }

    // Append Realtek RTL8723D BT board/antenna config blob if present
    if let Some(cfg) = load_firmware_blob("rtl8723d_config.bin") {
        payload.extend_from_slice(&cfg);
    }

    if payload.is_empty() || payload.len() > 128 * 1024 {
        return false;
    }

    const FRAG_LEN: usize = 252;
    let total_frags = (payload.len() + FRAG_LEN - 1) / FRAG_LEN;
    for i in 0..total_frags {
        let start = i * FRAG_LEN;
        let end = (start + FRAG_LEN).min(payload.len());
        let is_last = i + 1 == total_frags;
        // Realtek download index wraps 1..=0x7F after 0x7F, with bit 7 set on final fragment
        let raw_idx = if i < 0x80 {
            i as u8
        } else {
            (((i - 0x80) % 0x7F) + 1) as u8
        };
        let hdr_idx = if is_last { raw_idx | 0x80 } else { raw_idx };

        let mut cmd_params = [0u8; 253];
        cmd_params[0] = hdr_idx;
        let clen = end - start;
        cmd_params[1..1 + clen].copy_from_slice(&payload[start..end]);

        match send_hci_cmd_sync(RTL_HCI_DOWNLOAD_PATCH, &cmd_params[..1 + clen], 300) {
            Some((0x00, _)) => {}
            _ => {
                kprintln!("[bt]  Realtek RTL8723D patch fragment {}/{} failed", i + 1, total_frags);
                return false;
            }
        }
    }

    kprintln!(
        "[bt]  Realtek RTL8723D firmware patch uploaded ({} B in {} fragments)",
        payload.len(),
        total_frags
    );
    true
}

/// Called by `xhci.rs` whenever a USB Bluetooth HCI controller (`0xE0:0x01:0x01`) is bound.
pub fn register_usb_hci(vid: u16, pid: u16, hci_ver: u8, bd_addr: [u8; 6]) {
    let name = match (vid, pid) {
        (0x0BDA, 0xB009)
        | (0x0BDA, 0xD723)
        | (0x0BDA, 0xB00A)
        | (0x0BDA, 0xB00B)
        | (0x0BDA, 0xB00C)
        | (0x0BDA, 0xB023)
        | (0x0BDA, 0x8723) => "Realtek RTL8723DE Bluetooth HCI",
        (0x0BDA, _) => "Realtek USB Bluetooth HCI",
        (0x8087, _) => "Intel Wireless Bluetooth HCI",
        (0x0A12, _) => "CSR8510 USB Bluetooth HCI",
        (0x0CF3, _) => "Qualcomm Atheros Bluetooth HCI",
        (0x0489, _) | (0x13D3, _) => "IMC/Realtek Combo Bluetooth HCI",
        _ => "Generic USB Bluetooth HCI",
    };
    {
        let mut bt = BT.lock();
        bt.present = true;
        bt.powered = true;
        bt.hci_version = hci_ver;
        bt.vendor_id = vid;
        bt.product_id = pid;
        bt.bd_addr = bd_addr;
        bt.controller_name = name;
    }
    kprintln!(
        "[bt]  {:04x}:{:04x} {} detected (BD {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x})",
        vid,
        pid,
        name,
        bd_addr[5],
        bd_addr[4],
        bd_addr[3],
        bd_addr[2],
        bd_addr[1],
        bd_addr[0]
    );
}

/// Execute full Bluetooth HCI bring-up (after ZirvFS / storage mounts are online so Realtek
/// RTL8723DE firmware & config blobs can be loaded from `/lib/firmware/rtl_bt/`).
pub fn initialize_controller() {
    let (present, vid, pid) = {
        let bt = BT.lock();
        if !bt.present || bt.initialized {
            return;
        }
        (bt.present, bt.vendor_id, bt.product_id)
    };
    if !present {
        return;
    }

    // 1. HCI_Reset (0x0C03)
    let _ = send_hci_cmd_sync(HCI_RESET, &[], 500);

    // 2. Read Local Version Information (0x1001)
    let mut hci_ver = 0x08u8;
    let mut lmp_sub = 0u16;
    if let Some((0, ret)) = send_hci_cmd_sync(HCI_READ_LOCAL_VERSION, &[], 350) {
        if ret.len() >= 8 {
            hci_ver = ret[0];
            lmp_sub = u16::from_le_bytes([ret[6], ret[7]]);
        }
    }

    // 3. Realtek RTL8723DE / Realtek USB BT ROM check & patch download
    let mut fw_loaded = false;
    if vid == 0x0BDA || vid == 0x13D3 {
        let rom_ver = match send_hci_cmd_sync(RTL_HCI_READ_ROM_VER, &[], 250) {
            Some((0, ret)) if !ret.is_empty() => ret[0],
            _ => 0x01,
        };
        kprintln!(
            "[bt]  Realtek {:04x}:{:04x} ROM v{} LMP subver {:#06x}",
            vid,
            pid,
            rom_ver,
            lmp_sub
        );
        if upload_realtek_rtl8723d_patch(rom_ver) {
            fw_loaded = true;
            // Post-patch HCI Reset & re-read local version
            let _ = send_hci_cmd_sync(HCI_RESET, &[], 500);
            if let Some((0, ret)) = send_hci_cmd_sync(HCI_READ_LOCAL_VERSION, &[], 350) {
                if ret.len() >= 8 {
                    hci_ver = ret[0];
                    lmp_sub = u16::from_le_bytes([ret[6], ret[7]]);
                }
            }
        }
    } else {
        // Non-Realtek adapters (CSR8510, QEMU usb-bt-dongle, etc.) have ROM firmware ready
        fw_loaded = true;
    }

    // 4. Read real hardware BD_ADDR (0x1009)
    let mut hw_bd = None;
    if let Some((0, ret)) = send_hci_cmd_sync(HCI_READ_BD_ADDR, &[], 350) {
        if ret.len() >= 6 {
            let mut a = [0u8; 6];
            a.copy_from_slice(&ret[0..6]);
            if a != [0; 6] && a != [0xFF; 6] {
                hw_bd = Some(a);
            }
        }
    }

    // 5. Read ACL buffer MTU (0x1005)
    let mut acl_mtu = 256u16;
    if let Some((0, ret)) = send_hci_cmd_sync(HCI_READ_BUFFER_SIZE, &[], 250) {
        if ret.len() >= 2 {
            let m = u16::from_le_bytes([ret[0], ret[1]]);
            if m >= 64 {
                acl_mtu = m;
            }
        }
    }

    // 6. Standard HCI Host Setup: Event Mask, SSP, EIR Inquiry Mode, Local Name, CoD, Scan Enable
    let evt_mask: u64 = 0x2000_1FFF_FFFF_FFFF; // Classic + SSP + LE Meta
    let _ = send_hci_cmd_sync(HCI_SET_EVENT_MASK, &evt_mask.to_le_bytes(), 250);
    let _ = send_hci_cmd_sync(HCI_WRITE_SSP_MODE, &[0x01], 250);
    let _ = send_hci_cmd_sync(HCI_WRITE_INQUIRY_MODE, &[0x02], 250); // Extended Inquiry Response

    let mut local_name = [0u8; 248];
    let nm = b"ZirvOS Workstation";
    local_name[..nm.len()].copy_from_slice(nm);
    let _ = send_hci_cmd_sync(HCI_WRITE_LOCAL_NAME, &local_name, 250);

    // Class of Device: Desktop Workstation (Major=Computer 0x01, Minor=Desktop 0x04, Service=Networking+Audio)
    let _ = send_hci_cmd_sync(HCI_WRITE_CLASS_OF_DEV, &[0x04, 0x01, 0x22], 250);

    // Enable Inquiry Scan + Page Scan (discoverable & connectable)
    let _ = send_hci_cmd_sync(HCI_WRITE_SCAN_ENABLE, &[0x03], 250);

    // Enable LE Meta Event Mask & Read LE Buffer Size (Bluetooth 4.0+)
    let le_mask: u64 = 0x0000_0000_0000_001F;
    let _ = send_hci_cmd_sync(HCI_LE_SET_EVENT_MASK, &le_mask.to_le_bytes(), 200);
    let _ = send_hci_cmd_sync(HCI_LE_READ_BUFFER_SIZE, &[], 200);

    {
        let mut bt = BT.lock();
        bt.initialized = true;
        bt.powered = true;
        bt.fw_loaded = fw_loaded;
        bt.hci_version = hci_ver;
        bt.lmp_subversion = lmp_sub;
        bt.acl_mtu = acl_mtu;
        if let Some(a) = hw_bd {
            bt.bd_addr = a;
        }
    }

    let st = status();
    kprintln!(
        "[bt]  HCI initialized: {} (BT HCI v{}, fw={}, BD {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, ACL MTU={})",
        BT.lock().controller_name,
        st.hci_version,
        st.fw_loaded != 0,
        st.bd_addr[5],
        st.bd_addr[4],
        st.bd_addr[3],
        st.bd_addr[2],
        st.bd_addr[1],
        st.bd_addr[0],
        acl_mtu
    );
}

pub fn init_driver_record() {
    let active = BT.lock().present;
    drivers::register(DriverInfo {
        name: "bt-hci-usb",
        category: "wireless",
        domain: DriverDomain::InKernel,
        active,
    });
}

/// Process a single decoded HCI Event packet without holding the `XHCI` lock.
fn handle_hci_event(code: u8, body: &[u8]) {
    match code {
        EVT_INQUIRY_COMPLETE => {
            BT.lock().scanning = false;
        }
        EVT_INQUIRY_RESULT => {
            if body.is_empty() {
                return;
            }
            let num = body[0] as usize;
            let mut need_names: Vec<[u8; 6]> = Vec::new();
            {
                let mut bt = BT.lock();
                for i in 0..num {
                    let base = 1 + i * 14;
                    if base + 14 > body.len() {
                        break;
                    }
                    let mut bd = [0u8; 6];
                    bd.copy_from_slice(&body[base..base + 6]);
                    let cod = (body[base + 9] as u32)
                        | ((body[base + 10] as u32) << 8)
                        | ((body[base + 11] as u32) << 16);
                    let idx = bt.upsert_peer(bd, -65, cod, false, 0, None);
                    if idx < bt.peers.len()
                        && bt.peers[idx].rec.name[0] == 0
                        && !bt.peers[idx].name_requested
                    {
                        bt.peers[idx].name_requested = true;
                        need_names.push(bd);
                    }
                }
            }
            for bd in need_names {
                request_remote_name(bd);
            }
        }
        EVT_INQUIRY_RESULT_RSSI => {
            if body.is_empty() {
                return;
            }
            let num = body[0] as usize;
            let mut need_names: Vec<[u8; 6]> = Vec::new();
            {
                let mut bt = BT.lock();
                for i in 0..num {
                    let base = 1 + i * 14;
                    if base + 14 > body.len() {
                        break;
                    }
                    let mut bd = [0u8; 6];
                    bd.copy_from_slice(&body[base..base + 6]);
                    let cod = (body[base + 8] as u32)
                        | ((body[base + 9] as u32) << 8)
                        | ((body[base + 10] as u32) << 16);
                    let rssi = body[base + 13] as i8;
                    let idx = bt.upsert_peer(bd, rssi, cod, false, 0, None);
                    if idx < bt.peers.len()
                        && bt.peers[idx].rec.name[0] == 0
                        && !bt.peers[idx].name_requested
                    {
                        bt.peers[idx].name_requested = true;
                        need_names.push(bd);
                    }
                }
            }
            for bd in need_names {
                request_remote_name(bd);
            }
        }
        EVT_EXTENDED_INQUIRY_RESULT => {
            if body.len() >= 15 {
                let mut bd = [0u8; 6];
                bd.copy_from_slice(&body[1..7]);
                let cod = (body[9] as u32) | ((body[10] as u32) << 8) | ((body[11] as u32) << 16);
                let rssi = body[14] as i8;
                let eir = if body.len() > 15 { &body[15..] } else { &[] };
                let name = parse_ad_local_name(eir);
                let mut ask_name = false;
                {
                    let mut bt = BT.lock();
                    let idx = bt.upsert_peer(bd, rssi, cod, false, 0, name);
                    if idx < bt.peers.len()
                        && bt.peers[idx].rec.name[0] == 0
                        && !bt.peers[idx].name_requested
                    {
                        bt.peers[idx].name_requested = true;
                        ask_name = true;
                    }
                }
                if ask_name {
                    request_remote_name(bd);
                }
            }
        }
        EVT_REMOTE_NAME_COMPLETE => {
            if body.len() >= 8 && body[0] == 0 {
                let mut bd = [0u8; 6];
                bd.copy_from_slice(&body[1..7]);
                let name_slice = &body[7..];
                let mut bt = BT.lock();
                if let Some(p) = bt.peers.iter_mut().find(|p| p.rec.bd_addr == bd) {
                    copy_name_bytes(&mut p.rec.name, name_slice);
                }
            }
        }
        EVT_CONN_REQUEST => {
            // Auto-accept incoming BR/EDR connection requests as Peripheral role (0x01)
            if body.len() >= 10 {
                let mut params = [0u8; 7];
                params[0..6].copy_from_slice(&body[0..6]);
                params[6] = 0x01; // Remain peripheral / allow role switch
                let _ = send_hci_cmd(HCI_ACCEPT_CONN_REQ, &params);
            }
        }
        EVT_CONN_COMPLETE => {
            if body.len() >= 11 {
                let st = body[0];
                let handle = u16::from_le_bytes([body[1], body[2]]) & 0x0FFF;
                let mut bd = [0u8; 6];
                bd.copy_from_slice(&body[3..9]);
                let mut bt = BT.lock();
                if st == 0 {
                    let idx = bt.upsert_peer(bd, -55, 0, false, 0, None);
                    if idx < bt.peers.len() {
                        bt.peers[idx].conn_handle = handle;
                        bt.peers[idx].rec.connected |= BT_DEV_CONNECTED | BT_DEV_PAIRED;
                    }
                    kprintln!(
                        "[bt]  Connected ACL handle={:#06x} peer {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        handle,
                        bd[5], bd[4], bd[3], bd[2], bd[1], bd[0]
                    );
                }
            }
        }
        EVT_DISCONN_COMPLETE => {
            if body.len() >= 4 && body[0] == 0 {
                let handle = u16::from_le_bytes([body[1], body[2]]) & 0x0FFF;
                let mut bt = BT.lock();
                for p in bt.peers.iter_mut() {
                    if p.conn_handle == handle {
                        p.conn_handle = 0xFFFF;
                        p.rec.connected &= !BT_DEV_CONNECTED;
                    }
                }
            }
        }
        EVT_PIN_CODE_REQ => {
            if body.len() >= 6 {
                let mut params = [0u8; 23];
                params[0..6].copy_from_slice(&body[0..6]);
                params[6] = 4; // PIN length = 4 ("0000")
                params[7..11].copy_from_slice(b"0000");
                let _ = send_hci_cmd(HCI_PIN_CODE_REQ_REPLY, &params);
            }
        }
        EVT_LINK_KEY_REQ => {
            if body.len() >= 6 {
                let mut bd = [0u8; 6];
                bd.copy_from_slice(&body[0..6]);
                let saved = {
                    let bt = BT.lock();
                    bt.peers
                        .iter()
                        .find(|p| p.rec.bd_addr == bd && p.has_link_key)
                        .map(|p| p.link_key)
                };
                if let Some(key) = saved {
                    let mut params = [0u8; 22];
                    params[0..6].copy_from_slice(&bd);
                    params[6..22].copy_from_slice(&key);
                    let _ = send_hci_cmd(HCI_LINK_KEY_REQ_REPLY, &params);
                } else {
                    let _ = send_hci_cmd(HCI_LINK_KEY_REQ_NEG_REPLY, &bd);
                }
            }
        }
        EVT_LINK_KEY_NOTIFY => {
            if body.len() >= 22 {
                let mut bd = [0u8; 6];
                bd.copy_from_slice(&body[0..6]);
                let mut key = [0u8; 16];
                key.copy_from_slice(&body[6..22]);
                let mut bt = BT.lock();
                let idx = bt.upsert_peer(bd, -55, 0, false, 0, None);
                if idx < bt.peers.len() {
                    bt.peers[idx].link_key = key;
                    bt.peers[idx].has_link_key = true;
                    bt.peers[idx].rec.connected |= BT_DEV_PAIRED;
                }
            }
        }
        EVT_IO_CAP_REQ => {
            if body.len() >= 6 {
                let mut params = [0u8; 9];
                params[0..6].copy_from_slice(&body[0..6]);
                params[6] = 0x03; // NoInputNoOutput (SSP Just Works)
                params[7] = 0x00; // OOB Data Not Present
                params[8] = 0x04; // General Bonding, MITM Not Required
                let _ = send_hci_cmd(HCI_IO_CAP_REQ_REPLY, &params);
            }
        }
        EVT_USER_CONFIRM_REQ => {
            if body.len() >= 6 {
                let _ = send_hci_cmd(HCI_USER_CONFIRM_REPLY, &body[0..6]);
            }
        }
        EVT_LE_META => {
            if body.is_empty() {
                return;
            }
            let sub = body[0];
            if sub == 0x02 && body.len() >= 2 {
                // LE Advertising Report
                let num = body[1] as usize;
                let mut off = 2usize;
                let mut bt = BT.lock();
                for _ in 0..num {
                    if off + 9 > body.len() {
                        break;
                    }
                    let addr_type = body[off + 1];
                    let mut bd = [0u8; 6];
                    bd.copy_from_slice(&body[off + 2..off + 8]);
                    let dlen = body[off + 8] as usize;
                    if off + 9 + dlen + 1 > body.len() {
                        break;
                    }
                    let ad = &body[off + 9..off + 9 + dlen];
                    let rssi = body[off + 9 + dlen] as i8;
                    let name = parse_ad_local_name(ad);
                    bt.upsert_peer(bd, rssi, 0x0000_0500, true, addr_type, name);
                    off += 10 + dlen;
                }
            } else if sub == 0x01 && body.len() >= 12 {
                // LE Connection Complete
                let st = body[1];
                let handle = u16::from_le_bytes([body[2], body[3]]) & 0x0FFF;
                let addr_type = body[5];
                let mut bd = [0u8; 6];
                bd.copy_from_slice(&body[6..12]);
                if st == 0 {
                    let mut bt = BT.lock();
                    let idx = bt.upsert_peer(bd, -55, 0x0000_0500, true, addr_type, None);
                    if idx < bt.peers.len() {
                        bt.peers[idx].conn_handle = handle;
                        bt.peers[idx].rec.connected |= BT_DEV_CONNECTED | BT_DEV_PAIRED;
                    }
                }
            }
        }
        _ => {}
    }
}

fn request_remote_name(bd: [u8; 6]) {
    let mut params = [0u8; 10];
    params[0..6].copy_from_slice(&bd);
    params[6] = 0x01; // Page Scan Repetition Mode R1
    params[7] = 0x00;
    params[8] = 0x00;
    params[9] = 0x00;
    let _ = send_hci_cmd(HCI_REMOTE_NAME_REQ, &params);
}

/// Send an L2CAP Signaling Information Request (Extended Features) over ACL Bulk OUT on a new handle.
fn send_l2cap_info_probe(conn_handle: u16) {
    // HCI ACL Header (4 bytes): handle | PB=0b10 (first auto-flushable) | BC=0b00, length=10
    // L2CAP Header (4 bytes): len=6, CID=0x0001 (Signaling)
    // L2CAP Info Req (6 bytes): code=0x0A, id=0x01, len=2, info_type=0x0002 (Extended Features)
    let hdr_h = (conn_handle & 0x0FFF) | 0x2000;
    let pkt: [u8; 14] = [
        (hdr_h & 0xFF) as u8,
        (hdr_h >> 8) as u8,
        10,
        0,
        6,
        0,
        0x01,
        0x00,
        0x0A,
        0x01,
        0x02,
        0x00,
        0x02,
        0x00,
    ];
    let _ = xhci::bt_send_acl(&pkt);
}

/// Drain pending HCI Events & ACL RX packets queued by `xhci::poll()`.
pub fn poll_events() {
    let mut buf = [0u8; 260];
    for _ in 0..16 {
        let Some(n) = xhci::bt_pop_event(&mut buf) else {
            break;
        };
        if n >= 2 {
            let code = buf[0];
            let plen = (buf[1] as usize).min(n - 2);
            handle_hci_event(code, &buf[2..2 + plen]);
        }
    }
    let mut acl = [0u8; 512];
    for _ in 0..8 {
        if xhci::bt_pop_acl(&mut acl).is_none() {
            break;
        }
    }
}

pub fn is_present() -> bool {
    BT.lock().present
}

pub fn status() -> BtInfo {
    poll_events();
    let bt = BT.lock();
    let paired_or_conn = bt
        .peers
        .iter()
        .filter(|p| (p.rec.connected & (BT_DEV_CONNECTED | BT_DEV_PAIRED)) != 0)
        .count()
        .min(255) as u8;
    let mut info = BtInfo {
        present: if bt.present { 1 } else { 0 },
        powered: if bt.powered { 1 } else { 0 },
        hci_version: bt.hci_version,
        paired_count: paired_or_conn,
        vendor_id: bt.vendor_id,
        product_id: bt.product_id,
        bd_addr: bt.bd_addr,
        scanning: if bt.scanning { 1 } else { 0 },
        fw_loaded: if bt.fw_loaded { 1 } else { 0 },
        controller_name: [0; 32],
    };
    copy_fixed(&mut info.controller_name, bt.controller_name);
    info
}

/// Trigger an active Classic BR/EDR (`HCI_Inquiry`) + BLE (`LE_Set_Scan_Enable`) discovery scan
/// and return up to `max` discovered/paired Bluetooth devices.
pub fn scan(max: usize) -> Vec<BtDeviceRecord> {
    let (present, powered) = {
        let bt = BT.lock();
        (bt.present, bt.powered)
    };
    if !present {
        return Vec::new();
    }
    if !powered {
        return BT
            .lock()
            .peers
            .iter()
            .map(|p| p.rec)
            .take(max)
            .collect();
    }

    BT.lock().scanning = true;

    // 1. Start Classic BR/EDR General Inquiry (LAP=0x9E8B33, len=3 [~3.84s], max_resp=16)
    let inq_params = [0x33u8, 0x8B, 0x9E, 0x03, 0x10];
    let _ = send_hci_cmd_sync(HCI_INQUIRY, &inq_params, 250);

    // 2. Start Bluetooth Low Energy Active Scan (interval=0x0060 [60ms], window=0x0030 [30ms])
    let le_params = [0x01u8, 0x60, 0x00, 0x30, 0x00, 0x00, 0x00];
    let _ = send_hci_cmd_sync(HCI_LE_SET_SCAN_PARAMS, &le_params, 200);
    let _ = send_hci_cmd_sync(HCI_LE_SET_SCAN_ENABLE, &[0x01, 0x01], 200);

    // 3. Actively collect inquiry & BLE advertising reports (~1.6 s responsive window)
    let dl = Timeout::from_ms(1600);
    while !dl.expired() {
        xhci::bt_pump();
        poll_events();
        sched::sleep_ns(12_000_000);
    }

    // 4. Disable LE scan cleanly after discovery burst
    let _ = send_hci_cmd_sync(HCI_LE_SET_SCAN_ENABLE, &[0x00, 0x00], 150);
    BT.lock().scanning = false;

    BT.lock()
        .peers
        .iter()
        .map(|p| p.rec)
        .take(max)
        .collect()
}

/// Toggle Bluetooth controller radio power (`on = true` enables Inquiry+Page Scan;
/// `on = false` cancels scans, disconnects active ACL handles, and disables radio visibility).
pub fn set_power(on: bool) -> KResult<()> {
    let present = BT.lock().present;
    if !present {
        return Err(Status::NotFound);
    }
    if on {
        let _ = send_hci_cmd_sync(HCI_WRITE_SCAN_ENABLE, &[0x03], 250);
        BT.lock().powered = true;
    } else {
        let _ = send_hci_cmd_sync(HCI_INQUIRY_CANCEL, &[], 150);
        let _ = send_hci_cmd_sync(HCI_LE_SET_SCAN_ENABLE, &[0x00, 0x00], 150);
        let active_handles: Vec<u16> = {
            let bt = BT.lock();
            bt.peers
                .iter()
                .filter(|p| p.conn_handle != 0xFFFF)
                .map(|p| p.conn_handle)
                .collect()
        };
        for h in active_handles {
            let params = [(h & 0xFF) as u8, (h >> 8) as u8, 0x13];
            let _ = send_hci_cmd_sync(HCI_DISCONNECT, &params, 200);
        }
        let _ = send_hci_cmd_sync(HCI_WRITE_SCAN_ENABLE, &[0x00], 250);
        let mut bt = BT.lock();
        bt.powered = false;
        bt.scanning = false;
        for p in bt.peers.iter_mut() {
            p.conn_handle = 0xFFFF;
            p.rec.connected &= !BT_DEV_CONNECTED;
        }
    }
    Ok(())
}

/// Pair & establish an ACL connection to `bd_addr` (Classic BR/EDR or BLE).
pub fn connect(bd_addr: [u8; 6]) -> KResult<()> {
    let (present, powered, is_ble, le_addr_type) = {
        let bt = BT.lock();
        let peer = bt.peers.iter().find(|p| p.rec.bd_addr == bd_addr);
        (
            bt.present,
            bt.powered,
            peer.is_some_and(|p| (p.rec.connected & BT_DEV_BLE) != 0),
            peer.map(|p| p.le_addr_type).unwrap_or(0),
        )
    };
    if !present {
        return Err(Status::NotFound);
    }
    if !powered {
        return Err(Status::BadState);
    }

    // Cancel any ongoing scan first so paging succeeds cleanly
    let _ = send_hci_cmd_sync(HCI_INQUIRY_CANCEL, &[], 150);
    let _ = send_hci_cmd_sync(HCI_LE_SET_SCAN_ENABLE, &[0x00, 0x00], 150);

    if is_ble {
        let mut p = [0u8; 25];
        p[0..2].copy_from_slice(&0x0060u16.to_le_bytes()); // Scan interval
        p[2..4].copy_from_slice(&0x0030u16.to_le_bytes()); // Scan window
        p[4] = 0x00; // Initiator filter policy
        p[5] = le_addr_type;
        p[6..12].copy_from_slice(&bd_addr);
        p[12] = 0x00; // Own addr type: Public
        p[13..15].copy_from_slice(&0x0018u16.to_le_bytes()); // Conn interval min (30 ms)
        p[15..17].copy_from_slice(&0x0028u16.to_le_bytes()); // Conn interval max (50 ms)
        p[17..19].copy_from_slice(&0u16.to_le_bytes()); // Latency
        p[19..21].copy_from_slice(&0x00C8u16.to_le_bytes()); // Supervision timeout (2 s)
        let _ = send_hci_cmd_sync(HCI_LE_CREATE_CONN, &p, 350);
    } else {
        // Classic BR/EDR HCI_Create_Connection (0x0405)
        let mut p = [0u8; 13];
        p[0..6].copy_from_slice(&bd_addr);
        p[6..8].copy_from_slice(&0xCC18u16.to_le_bytes()); // DM1/DH1/DM3/DH3/DM5/DH5
        p[8] = 0x01; // Page Scan Repetition Mode R1
        p[9] = 0x00;
        p[10..12].copy_from_slice(&0u16.to_le_bytes()); // Clock offset
        p[12] = 0x01; // Allow role switch
        let _ = send_hci_cmd_sync(HCI_CREATE_CONNECTION, &p, 350);
    }

    // Pump SSP pairing callbacks & wait up to 4 seconds for Connection Complete
    let dl = Timeout::from_ms(4000);
    while !dl.expired() {
        xhci::bt_pump();
        poll_events();
        let connected_handle = {
            let bt = BT.lock();
            bt.peers
                .iter()
                .find(|p| p.rec.bd_addr == bd_addr && (p.rec.connected & BT_DEV_CONNECTED) != 0)
                .map(|p| p.conn_handle)
        };
        if let Some(h) = connected_handle {
            if h != 0xFFFF {
                send_l2cap_info_probe(h);
            }
            return Ok(());
        }
        sched::sleep_ns(15_000_000);
    }

    Err(Status::TimedOut)
}

/// Disconnect an active Bluetooth peer by `bd_addr`.
pub fn disconnect(bd_addr: [u8; 6]) -> KResult<()> {
    let handle = {
        let bt = BT.lock();
        if !bt.present {
            return Err(Status::NotFound);
        }
        bt.peers
            .iter()
            .find(|p| p.rec.bd_addr == bd_addr)
            .map(|p| p.conn_handle)
            .ok_or(Status::NotFound)?
    };
    if handle != 0xFFFF {
        let params = [(handle & 0xFF) as u8, (handle >> 8) as u8, 0x13];
        let _ = send_hci_cmd_sync(HCI_DISCONNECT, &params, 350);
    }
    let mut bt = BT.lock();
    if let Some(p) = bt.peers.iter_mut().find(|p| p.rec.bd_addr == bd_addr) {
        p.conn_handle = 0xFFFF;
        p.rec.connected &= !BT_DEV_CONNECTED;
    }
    Ok(())
}
