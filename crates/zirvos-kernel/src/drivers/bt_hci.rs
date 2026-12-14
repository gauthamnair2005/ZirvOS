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
use alloc::string::String;
use alloc::vec::Vec;
use crate::arch::Timeout;
use crate::drivers::{self, bt_audio, xhci, zpk, DriverDomain, DriverInfo};
use crate::kprintln;
use crate::sched;
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{
    BtDeviceRecord, BtInfo, BT_DEV_A2DP_ACTIVE, BT_DEV_AUDIO_SHARED, BT_DEV_AUDIO_SINK,
    BT_DEV_BLE, BT_DEV_CONNECTED, BT_DEV_PAIRED,
};

// Standard Bluetooth HCI Command Opcodes (OGF << 10 | OCF)
const HCI_INQUIRY: u16 = 0x0401;
const HCI_INQUIRY_CANCEL: u16 = 0x0402;
const HCI_CREATE_CONNECTION: u16 = 0x0405;
const HCI_DISCONNECT: u16 = 0x0406;
const HCI_CREATE_CONNECTION_CANCEL: u16 = 0x0408;
const HCI_ACCEPT_CONN_REQ: u16 = 0x0409;
const HCI_LINK_KEY_REQ_REPLY: u16 = 0x040B;
const HCI_LINK_KEY_REQ_NEG_REPLY: u16 = 0x040C;
const HCI_PIN_CODE_REQ_REPLY: u16 = 0x040D;
const HCI_AUTHENTICATION_REQUESTED: u16 = 0x0411;
const HCI_SET_CONN_ENCRYPTION: u16 = 0x0413;
const HCI_REMOTE_NAME_REQ: u16 = 0x0419;
const HCI_IO_CAP_REQ_REPLY: u16 = 0x042B;
const HCI_USER_CONFIRM_REPLY: u16 = 0x042C;
const HCI_USER_PASSKEY_NEG_REPLY: u16 = 0x042F;

const HCI_WRITE_DEFAULT_LINK_POLICY: u16 = 0x080F;

const HCI_SET_EVENT_MASK: u16 = 0x0C01;
const HCI_RESET: u16 = 0x0C03;
const HCI_WRITE_LOCAL_NAME: u16 = 0x0C13;
const HCI_WRITE_PAGE_TIMEOUT: u16 = 0x0C18;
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
const HCI_LE_CREATE_CONN_CANCEL: u16 = 0x200E;

// Realtek Vendor-Specific HCI Opcodes (OGF 0x3F)
const RTL_HCI_DOWNLOAD_PATCH: u16 = 0xFC20;
const RTL_HCI_READ_ROM_VER: u16 = 0xFC6D;

// Standard Bluetooth HCI Event Codes
const EVT_INQUIRY_COMPLETE: u8 = 0x01;
const EVT_INQUIRY_RESULT: u8 = 0x02;
const EVT_CONN_COMPLETE: u8 = 0x03;
const EVT_CONN_REQUEST: u8 = 0x04;
const EVT_DISCONN_COMPLETE: u8 = 0x05;
const EVT_AUTH_COMPLETE: u8 = 0x06;
const EVT_REMOTE_NAME_COMPLETE: u8 = 0x07;
const EVT_ENCRYPTION_CHANGE: u8 = 0x08;
const EVT_CMD_COMPLETE: u8 = 0x0E;
const EVT_CMD_STATUS: u8 = 0x0F;
const EVT_PIN_CODE_REQ: u8 = 0x16;
const EVT_LINK_KEY_REQ: u8 = 0x17;
const EVT_LINK_KEY_NOTIFY: u8 = 0x18;
const EVT_INQUIRY_RESULT_RSSI: u8 = 0x22;
const EVT_EXTENDED_INQUIRY_RESULT: u8 = 0x2F;
const EVT_IO_CAP_REQ: u8 = 0x31;
const EVT_IO_CAP_RESP: u8 = 0x32;
const EVT_USER_CONFIRM_REQ: u8 = 0x33;
const EVT_USER_PASSKEY_REQ: u8 = 0x34;
const EVT_SIMPLE_PAIRING_COMPLETE: u8 = 0x36;
const EVT_LE_META: u8 = 0x3E;

const MAX_BT_DEVICES: usize = 32;

#[derive(Clone, Copy)]
struct BtPeerEntry {
    rec: BtDeviceRecord,
    conn_handle: u16,
    link_key: [u8; 16],
    has_link_key: bool,
    has_real_name: bool,
    name_requested: bool,
    seen_classic: bool,
    seen_ble: bool,
    ble_connectable: bool,
    auth_done: bool,
    encrypted: bool,
    page_scan_rep_mode: u8,
    clock_offset: u16,
    le_addr_type: u8,
}

impl BtPeerEntry {
    fn new(bd_addr: [u8; 6], rssi: i8, cod: u32, is_ble: bool, le_addr_type: u8) -> Self {
        let mut flags = if is_ble { BT_DEV_BLE } else { 0 };
        if is_audio_cod(cod) {
            flags |= BT_DEV_AUDIO_SINK;
        }
        Self {
            rec: BtDeviceRecord {
                bd_addr,
                rssi,
                connected: flags,
                class_of_dev: cod,
                name: [0; 32],
            },
            conn_handle: 0xFFFF,
            link_key: [0; 16],
            has_link_key: false,
            has_real_name: false,
            name_requested: false,
            seen_classic: !is_ble,
            seen_ble: is_ble,
            ble_connectable: is_ble,
            auth_done: false,
            encrypted: false,
            page_scan_rep_mode: 0x01,
            clock_offset: 0,
            le_addr_type,
        }
    }
}

fn is_audio_cod(cod: u32) -> bool {
    let major = (cod >> 8) & 0x1F;
    let service_rendering = (cod & (1 << 18)) != 0;
    let service_audio = (cod & (1 << 21)) != 0;
    major == 0x04 || service_rendering || service_audio
}

fn mfg_company_name(mfg_id: u16) -> Option<&'static str> {
    match mfg_id {
        0x0006 => Some("Microsoft"),
        0x000A => Some("Qualcomm"),
        0x004C => Some("Apple"),
        0x0057 => Some("Harman/JBL"),
        0x005D => Some("Realtek"),
        0x0075 => Some("Samsung"),
        0x0087 => Some("Garmin"),
        0x009E => Some("Bose"),
        0x00E0 => Some("Google"),
        0x012D => Some("Sony"),
        0x0131 => Some("Anker/Soundcore"),
        0x0157 => Some("Huawei"),
        0x0171 => Some("Amazon"),
        0x038F => Some("Xiaomi"),
        0x0499 => Some("OnePlus"),
        0x079A => Some("Nothing"),
        _ => None,
    }
}

fn cod_or_appearance_kind(cod: u32, appearance: u16, is_audio_uuid: bool) -> &'static str {
    if appearance != 0 {
        return match appearance {
            0x0941 => "Headphones",
            0x0942 => "Earbuds",
            0x0943 => "Speaker",
            0x0944 => "Headset",
            0x0040..=0x007F => "Phone",
            0x0080..=0x00BF => "PC",
            0x00C0..=0x00FF => "Watch",
            0x03C1 => "Keyboard",
            0x03C2 => "Mouse",
            0x03C3 | 0x03C4 => "Gamepad",
            _ if (appearance >> 6) == 0x25 => "Audio Device",
            _ => if is_audio_uuid { "Earphones" } else { "BT Device" },
        };
    }
    let major = (cod >> 8) & 0x1F;
    let minor = (cod >> 2) & 0x3F;
    match major {
        0x01 => "Computer",
        0x02 => "Phone",
        0x04 => match minor {
            0x01 | 0x02 => "Headset",
            0x05 => "Speaker",
            0x06 => "Headphones",
            0x07 => "Earphones",
            0x08 => "Car Audio",
            _ => "Audio Device",
        },
        0x05 => match (minor >> 4) & 0x03 {
            1 => "Keyboard",
            2 => "Mouse",
            3 => "Combo HID",
            _ => "Controller",
        },
        0x06 => "Printer",
        0x07 => "Wearable",
        _ => {
            if is_audio_uuid {
                "BT Earphones"
            } else {
                "Bluetooth Device"
            }
        }
    }
}

fn synthesize_friendly_name(
    bd_addr: [u8; 6],
    cod: u32,
    appearance: u16,
    mfg_id: u16,
    is_audio_uuid: bool,
) -> String {
    let kind = cod_or_appearance_kind(cod, appearance, is_audio_uuid);
    // BD_ADDR is stored little-endian (`bd[5]:bd[4]:bd[3]` = IEEE OUI prefix)
    let oui = [bd_addr[5], bd_addr[4], bd_addr[3]];
    if let Some(mfg) = mfg_company_name(mfg_id) {
        return format!("{} {} ({:02X}{:02X})", mfg, kind, bd_addr[1], bd_addr[0]);
    }
    if let Some(vendor) = zpk::lookup_bt_oui_vendor(oui) {
        return format!("{} {} ({:02X}{:02X})", vendor, kind, bd_addr[1], bd_addr[0]);
    }
    format!("{} {:02X}:{:02X}", kind, bd_addr[1], bd_addr[0])
}

struct ParsedAdMeta<'a> {
    name: Option<&'a [u8]>,
    is_audio_sink: bool,
    appearance: u16,
    mfg_id: u16,
}

/// Extract Complete/Short Local Name (`0x09`/`0x08`), Audio Service UUIDs (`0x02`/`0x03`),
/// BLE Appearance (`0x19`), and Manufacturer ID (`0xFF`) from EIR / BLE AD bytes.
fn parse_ad_metadata(ad: &[u8]) -> ParsedAdMeta<'_> {
    let mut i = 0usize;
    let mut full_name: Option<&[u8]> = None;
    let mut short_name: Option<&[u8]> = None;
    let mut is_audio_sink = false;
    let mut appearance = 0u16;
    let mut mfg_id = 0u16;

    while i < ad.len() {
        let len = ad[i] as usize;
        if len == 0 || i + 1 + len > ad.len() {
            break;
        }
        let ad_type = ad[i + 1];
        let payload = &ad[i + 2..i + 1 + len];
        match ad_type {
            0x09 if !payload.is_empty() => full_name = Some(payload),
            0x08 if !payload.is_empty() && short_name.is_none() => short_name = Some(payload),
            0x02 | 0x03 => {
                // 16-bit Service Class UUIDs (A2DP Sink 0x110B, HFP 0x111E, HSP 0x1108, AdvAudio 0x110D)
                let mut k = 0usize;
                while k + 1 < payload.len() {
                    let u = u16::from_le_bytes([payload[k], payload[k + 1]]);
                    if matches!(u, 0x110B | 0x111E | 0x1108 | 0x110D | 0x110E | 0x184E | 0x1853) {
                        is_audio_sink = true;
                    }
                    k += 2;
                }
            }
            0x19 if payload.len() >= 2 => {
                appearance = u16::from_le_bytes([payload[0], payload[1]]);
                if matches!(appearance, 0x0940..=0x094F) {
                    is_audio_sink = true;
                }
            }
            0xFF if payload.len() >= 2 => {
                mfg_id = u16::from_le_bytes([payload[0], payload[1]]);
            }
            _ => {}
        }
        i += 1 + len;
    }

    ParsedAdMeta {
        name: full_name.or(short_name),
        is_audio_sink,
        appearance,
        mfg_id,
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
    last_conn_err: u8,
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
            last_conn_err: 0,
            controller_name: "No Bluetooth Controller",
            peers: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_peer(
        &mut self,
        bd_addr: [u8; 6],
        rssi: i8,
        cod: u32,
        is_ble: bool,
        le_addr_type: u8,
        name: Option<&[u8]>,
        audio_hint: bool,
        appearance: u16,
        mfg_id: u16,
        psr: u8,
        clk_off: u16,
    ) -> usize {
        if let Some(pos) = self.peers.iter().position(|p| p.rec.bd_addr == bd_addr) {
            let p = &mut self.peers[pos];
            p.rec.rssi = rssi;
            if cod != 0 {
                p.rec.class_of_dev = cod;
                if is_audio_cod(cod) {
                    p.rec.connected |= BT_DEV_AUDIO_SINK;
                }
            }
            if audio_hint {
                p.rec.connected |= BT_DEV_AUDIO_SINK;
            }
            if psr != 0 {
                p.page_scan_rep_mode = psr;
            }
            if clk_off != 0 {
                p.clock_offset = clk_off;
            }
            if is_ble {
                p.seen_ble = true;
                p.le_addr_type = le_addr_type;
                // Only mark as BLE-only if not already discovered over Classic BR/EDR!
                if !p.seen_classic {
                    p.rec.connected |= BT_DEV_BLE;
                }
            } else {
                p.seen_classic = true;
                p.rec.connected &= !BT_DEV_BLE;
            }
            if let Some(nb) = name {
                if !nb.is_empty() {
                    copy_name_bytes(&mut p.rec.name, nb);
                    if p.rec.name[0] != 0 {
                        p.has_real_name = true;
                    }
                }
            } else if !p.has_real_name {
                let fallback = synthesize_friendly_name(
                    bd_addr,
                    p.rec.class_of_dev,
                    appearance,
                    mfg_id,
                    (p.rec.connected & BT_DEV_AUDIO_SINK) != 0,
                );
                copy_name_bytes(&mut p.rec.name, fallback.as_bytes());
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
            if audio_hint {
                entry.rec.connected |= BT_DEV_AUDIO_SINK;
            }
            entry.page_scan_rep_mode = if psr != 0 { psr } else { 0x01 };
            entry.clock_offset = clk_off;
            if let Some(nb) = name {
                if !nb.is_empty() {
                    copy_name_bytes(&mut entry.rec.name, nb);
                    if entry.rec.name[0] != 0 {
                        entry.has_real_name = true;
                    }
                }
            }
            if !entry.has_real_name {
                let fallback = synthesize_friendly_name(
                    bd_addr,
                    cod,
                    appearance,
                    mfg_id,
                    (entry.rec.connected & BT_DEV_AUDIO_SINK) != 0,
                );
                copy_name_bytes(&mut entry.rec.name, fallback.as_bytes());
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
    // Fallback to built-in ZPK1-compressed Realtek RTL8723DE Bluetooth firmware & config
    if filename == "rtl8723d_fw.bin" {
        return crate::drivers::zpk::load_rtl8723de_bt_fw();
    }
    if filename == "rtl8723d_config.bin" {
        return crate::drivers::zpk::load_rtl8723de_bt_config();
    }
    None
}

/// Parse a Realtek `"Realtech"` multi-patch container (`rtl8723d_fw.bin`) for `rom_ver`,
/// append authentic `rtl8723d_config.bin` (`55 AB 23 87 ...`), and download in 252-byte chunks
/// via `0xFC20` matching Linux `drivers/bluetooth/btrtl.c:819-886` byte-for-byte.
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

    // Append authentic Realtek RTL8723D BT board/antenna config blob (`rtl8723d_config.bin`)
    let base_len = payload.len();
    let mut cfg_len = 0usize;
    if let Some(cfg) = load_firmware_blob("rtl8723d_config.bin") {
        cfg_len = cfg.len();
        payload.extend_from_slice(&cfg);
    }

    if payload.is_empty() || payload.len() > 128 * 1024 {
        return false;
    }

    // Helper implementing exact btrtl.c:823-869 fragment loop:
    // frag_num = fw_len / 252 + 1 (final fragment sets index |= 0x80 and len = fw_len % 252)
    let send_blob = |blob: &[u8]| -> bool {
        const FRAG_LEN: usize = 252;
        let total_frags = (blob.len() / FRAG_LEN) + 1;
        let total_dl = Timeout::from_ms(10_000);
        let mut j: u8 = 0;

        for i in 0..total_frags {
            if total_dl.expired() {
                kprintln!(
                    "[bt]  Realtek BT patch timed out at {}/{}",
                    i + 1,
                    total_frags
                );
                return false;
            }
            let mut idx = j;
            j = j.wrapping_add(1);
            if idx == 0x7F {
                j = 1;
            }
            let is_last = i + 1 == total_frags;
            let start = i * FRAG_LEN;
            let clen = if is_last {
                idx |= 0x80;
                blob.len() % FRAG_LEN
            } else {
                FRAG_LEN
            };

            let mut cmd_params = [0u8; 253];
            cmd_params[0] = idx;
            if clen > 0 {
                cmd_params[1..1 + clen].copy_from_slice(&blob[start..start + clen]);
            }

            // Final fragment triggers full CRC verify + RAM patch reboot inside RTL8723D MCU (~150-600 ms!)
            let frag_timeout = if is_last { 2000 } else { 300 };
            match send_hci_cmd_sync(RTL_HCI_DOWNLOAD_PATCH, &cmd_params[..1 + clen], frag_timeout) {
                Some((0x00, _)) => {}
                other => {
                    kprintln!(
                        "[bt]  Realtek BT patch fragment {}/{} failed (idx={:#04x}, len={}, resp={:?})",
                        i + 1,
                        total_frags,
                        idx,
                        clen,
                        other.map(|(s, _)| s)
                    );
                    return false;
                }
            }
        }
        true
    };

    if !send_blob(&payload) {
        // Fallback: if controller rejected config trailer, reset & retry pure patch payload once
        if cfg_len > 0 && base_len > 0 {
            let _ = send_hci_cmd_sync(HCI_RESET, &[], 700);
            crate::arch::busy_wait_ms(40);
            cfg_len = 0;
            payload.truncate(base_len);
            if !send_blob(&payload) {
                return false;
            }
        } else {
            return false;
        }
    }

    // Exact btrtl.c:871-881: read local version after final fragment to confirm patch activation
    let _ = send_hci_cmd_sync(HCI_READ_LOCAL_VERSION, &[], 500);
    crate::arch::busy_wait_ms(50);

    kprintln!(
        "[bt]  Realtek RTL8723D patch uploaded ({} B + {} B cfg in {} fragments)",
        payload.len().saturating_sub(cfg_len),
        cfg_len,
        (payload.len() / 252) + 1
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
        if !bt.present || (bt.initialized && bt.fw_loaded) {
            return;
        }
        (bt.present, bt.vendor_id, bt.product_id)
    };
    if !present {
        return;
    }

    // 1. HCI_Reset (0x0C03): allow generous cold-boot window (700 ms + 1 retry)
    if send_hci_cmd_sync(HCI_RESET, &[], 700).is_none() {
        crate::arch::busy_wait_ms(60);
        if send_hci_cmd_sync(HCI_RESET, &[], 700).is_none() {
            kprintln!("[bt]  HCI_Reset timed out (will retry lazily when Bluetooth is used)");
            return;
        }
    }

    // 2. Read Local Version Information (0x1001)
    let mut hci_ver = 0x08u8;
    let mut lmp_sub = 0u16;
    if let Some((0, ret)) = send_hci_cmd_sync(HCI_READ_LOCAL_VERSION, &[], 350) {
        if ret.len() >= 8 {
            hci_ver = ret[0];
            lmp_sub = u16::from_le_bytes([ret[6], ret[7]]);
        }
    }

    // 3. Realtek RTL8723DE / rebranded Foxconn/AzureWave/Lite-On USB BT ROM check & patch download
    let is_realtek =
        matches!(vid, 0x0BDA | 0x13D3 | 0x0489 | 0x04CA) || lmp_sub == 0x8723;
    let mut fw_loaded = false;
    if is_realtek {
        let rom_ver = match send_hci_cmd_sync(RTL_HCI_READ_ROM_VER, &[], 300) {
            Some((0, ret)) if !ret.is_empty() => ret[0],
            _ => 0x02, // RTL8723D B-cut default
        };
        kprintln!(
            "[bt]  Realtek {:04x}:{:04x} ROM v{} LMP subver {:#06x}",
            vid,
            pid,
            rom_ver,
            lmp_sub
        );
        if lmp_sub != 0 && lmp_sub != 0x8723 {
            // Firmware patch already active in controller RAM (warm reboot)
            fw_loaded = true;
        } else if upload_realtek_rtl8723d_patch(rom_ver) {
            fw_loaded = true;
            // Post-patch HCI Reset & re-read local version to confirm new firmware revision
            let _ = send_hci_cmd_sync(HCI_RESET, &[], 700);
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
    if let Some((0, ret)) = send_hci_cmd_sync(HCI_READ_BD_ADDR, &[], 400) {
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
    if let Some((0, ret)) = send_hci_cmd_sync(HCI_READ_BUFFER_SIZE, &[], 300) {
        if ret.len() >= 2 {
            let m = u16::from_le_bytes([ret[0], ret[1]]);
            if m >= 64 {
                acl_mtu = m;
            }
        }
    }

    // 6. Standard HCI Host Setup: Spec-strict zero-reserved-bit Event Mask, SSP, EIR, Local Name,
    //    CoD, Page Timeout, Default Link Policy, and Scan Enable.
    //    CRITICAL: Setting reserved bits (e.g. 0x20FF_FFFF_FFFF_FFFF) makes Realtek RTL8723D reject
    //    HCI_Set_Event_Mask with 0x12, leaving bit 61 (LE Meta), bit 46 (EIR) & bits 48..53 (SSP) OFF!
    //    Exact zero-reserved-bit Bluetooth 4.2 mask: [FF, FF, FB, FF, 07, F8, BF, 3D]
    let evt_mask: [u8; 8] = [0xFF, 0xFF, 0xFB, 0xFF, 0x07, 0xF8, 0xBF, 0x3D];
    let mask_res = send_hci_cmd_sync(HCI_SET_EVENT_MASK, &evt_mask, 350);
    let mask_st = mask_res.as_ref().map(|(s, _)| *s).unwrap_or(0xFF);
    if mask_st != 0x00 {
        // Minimal safe fallback (Core + RSSI + EIR + SSP + LE Meta, zero optional bits)
        let fallback_mask: [u8; 8] = [0xFF, 0xFF, 0xFB, 0xFF, 0x07, 0xC0, 0x3F, 0x20];
        let fb_st = send_hci_cmd_sync(HCI_SET_EVENT_MASK, &fallback_mask, 350)
            .map(|(s, _)| s)
            .unwrap_or(0xFF);
        kprintln!(
            "[bt]  HCI_Set_Event_Mask primary={:#04x}, fallback={:#04x}",
            mask_st,
            fb_st
        );
    }

    let ssp_st = send_hci_cmd_sync(HCI_WRITE_SSP_MODE, &[0x01], 300)
        .map(|(s, _)| s)
        .unwrap_or(0xFF);
    let _ = send_hci_cmd_sync(HCI_WRITE_INQUIRY_MODE, &[0x02], 300); // Extended Inquiry Response
    let _ = send_hci_cmd_sync(HCI_WRITE_DEFAULT_LINK_POLICY, &[0x05, 0x00], 300); // Role Switch + Sniff
    let _ = send_hci_cmd_sync(HCI_WRITE_PAGE_TIMEOUT, &[0x00, 0x20], 300); // 5.12s page timeout

    let mut local_name = [0u8; 248];
    let nm = b"ZirvOS Workstation";
    local_name[..nm.len()].copy_from_slice(nm);
    let _ = send_hci_cmd_sync(HCI_WRITE_LOCAL_NAME, &local_name, 300);

    // Class of Device: Desktop Workstation (Major=Computer 0x01, Minor=Desktop 0x04, Service=Networking+Audio)
    let _ = send_hci_cmd_sync(HCI_WRITE_CLASS_OF_DEV, &[0x04, 0x01, 0x22], 300);

    // Enable Inquiry Scan + Page Scan (discoverable & connectable)
    let _ = send_hci_cmd_sync(HCI_WRITE_SCAN_ENABLE, &[0x03], 300);

    // Enable LE Meta Event Mask (Conn Complete, Adv Report, Conn Update, Read Remote Features, LTK Req)
    let le_mask: u64 = 0x0000_0000_0000_001F;
    let le_st = send_hci_cmd_sync(HCI_LE_SET_EVENT_MASK, &le_mask.to_le_bytes(), 300)
        .map(|(s, _)| s)
        .unwrap_or(0xFF);
    let _ = send_hci_cmd_sync(HCI_LE_READ_BUFFER_SIZE, &[], 300);
    kprintln!(
        "[bt]  HCI masks configured: evt_mask={:#04x} ssp={:#04x} le_mask={:#04x}",
        mask_st,
        ssp_st,
        le_st
    );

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
            let mut bt = BT.lock();
            for i in 0..num {
                let base = 1 + i * 14;
                if base + 14 > body.len() {
                    break;
                }
                let mut bd = [0u8; 6];
                bd.copy_from_slice(&body[base..base + 6]);
                let psr = body[base + 6];
                let cod = (body[base + 9] as u32)
                    | ((body[base + 10] as u32) << 8)
                    | ((body[base + 11] as u32) << 16);
                let clk = u16::from_le_bytes([body[base + 12], body[base + 13]]);
                bt.upsert_peer(bd, -65, cod, false, 0, None, false, 0, 0, psr, clk);
            }
        }
        EVT_INQUIRY_RESULT_RSSI => {
            if body.is_empty() {
                return;
            }
            let num = body[0] as usize;
            let mut bt = BT.lock();
            for i in 0..num {
                let base = 1 + i * 14;
                if base + 14 > body.len() {
                    break;
                }
                let mut bd = [0u8; 6];
                bd.copy_from_slice(&body[base..base + 6]);
                let psr = body[base + 6];
                let cod = (body[base + 8] as u32)
                    | ((body[base + 9] as u32) << 8)
                    | ((body[base + 10] as u32) << 16);
                let clk = u16::from_le_bytes([body[base + 11], body[base + 12]]);
                let rssi = body[base + 13] as i8;
                bt.upsert_peer(bd, rssi, cod, false, 0, None, false, 0, 0, psr, clk);
            }
        }
        EVT_EXTENDED_INQUIRY_RESULT => {
            if body.len() >= 15 {
                let mut bd = [0u8; 6];
                bd.copy_from_slice(&body[1..7]);
                let psr = body[7];
                let cod = (body[9] as u32) | ((body[10] as u32) << 8) | ((body[11] as u32) << 16);
                let clk = u16::from_le_bytes([body[12], body[13]]);
                let rssi = body[14] as i8;
                let eir = if body.len() > 15 { &body[15..] } else { &[] };
                let meta = parse_ad_metadata(eir);
                let mut bt = BT.lock();
                bt.upsert_peer(
                    bd,
                    rssi,
                    cod,
                    false,
                    0,
                    meta.name,
                    meta.is_audio_sink,
                    meta.appearance,
                    meta.mfg_id,
                    psr,
                    clk,
                );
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
                    if p.rec.name[0] != 0 {
                        p.has_real_name = true;
                    }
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
                    bt.last_conn_err = 0;
                    let idx = bt.upsert_peer(bd, -55, 0, false, 0, None, false, 0, 0, 0, 0);
                    if idx < bt.peers.len() {
                        bt.peers[idx].conn_handle = handle;
                        bt.peers[idx].rec.connected |= BT_DEV_CONNECTED | BT_DEV_PAIRED;
                    }
                    kprintln!(
                        "[bt]  Connected Classic ACL handle={:#06x} peer {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        handle,
                        bd[5], bd[4], bd[3], bd[2], bd[1], bd[0]
                    );
                } else {
                    bt.last_conn_err = st;
                    kprintln!(
                        "[bt]  Classic ACL connect failed (status={:#04x}) peer {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        st,
                        bd[5], bd[4], bd[3], bd[2], bd[1], bd[0]
                    );
                }
            }
        }
        EVT_DISCONN_COMPLETE => {
            if body.len() >= 4 && body[0] == 0 {
                let handle = u16::from_le_bytes([body[1], body[2]]) & 0x0FFF;
                bt_audio::disconnect_a2dp(handle);
                let mut bt = BT.lock();
                for p in bt.peers.iter_mut() {
                    if p.conn_handle == handle {
                        p.conn_handle = 0xFFFF;
                        p.rec.connected &=
                            !(BT_DEV_CONNECTED | BT_DEV_A2DP_ACTIVE | BT_DEV_AUDIO_SHARED);
                    }
                }
            }
        }
        EVT_AUTH_COMPLETE => {
            if body.len() >= 3 {
                let st = body[0];
                let handle = u16::from_le_bytes([body[1], body[2]]) & 0x0FFF;
                if st == 0 {
                    // Enable link encryption once authentication completes (required by phones & headsets!)
                    let enc_params = [(handle & 0xFF) as u8, (handle >> 8) as u8, 0x01];
                    let _ = send_hci_cmd(HCI_SET_CONN_ENCRYPTION, &enc_params);
                    let mut bt = BT.lock();
                    for p in bt.peers.iter_mut() {
                        if p.conn_handle == handle {
                            p.auth_done = true;
                            p.rec.connected |= BT_DEV_PAIRED;
                        }
                    }
                } else {
                    kprintln!("[bt]  Auth complete handle={:#06x} status={:#04x}", handle, st);
                    let mut bt = BT.lock();
                    for p in bt.peers.iter_mut() {
                        if p.conn_handle == handle {
                            p.auth_done = true;
                        }
                    }
                }
            }
        }
        EVT_ENCRYPTION_CHANGE => {
            if body.len() >= 4 {
                let st = body[0];
                let handle = u16::from_le_bytes([body[1], body[2]]) & 0x0FFF;
                let enc = body[3];
                if st == 0 && enc != 0 {
                    let mut bt = BT.lock();
                    for p in bt.peers.iter_mut() {
                        if p.conn_handle == handle {
                            p.encrypted = true;
                            p.auth_done = true;
                            p.rec.connected |= BT_DEV_PAIRED;
                        }
                    }
                }
                kprintln!(
                    "[bt]  Encryption change handle={:#06x} status={:#04x} enc={}",
                    handle,
                    st,
                    enc
                );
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
                let idx = bt.upsert_peer(bd, -55, 0, false, 0, None, false, 0, 0, 0, 0);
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
        EVT_IO_CAP_RESP => {}
        EVT_USER_CONFIRM_REQ => {
            if body.len() >= 6 {
                let _ = send_hci_cmd(HCI_USER_CONFIRM_REPLY, &body[0..6]);
            }
        }
        EVT_USER_PASSKEY_REQ => {
            if body.len() >= 6 {
                let _ = send_hci_cmd(HCI_USER_PASSKEY_NEG_REPLY, &body[0..6]);
            }
        }
        EVT_SIMPLE_PAIRING_COMPLETE => {
            if body.len() >= 7 {
                kprintln!(
                    "[bt]  SSP complete status={:#04x} peer {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                    body[0],
                    body[6], body[5], body[4], body[3], body[2], body[1]
                );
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
                    let evt_type = body[off]; // 0x00=ADV_IND, 0x01=ADV_DIRECT_IND (connectable!)
                    let addr_type = body[off + 1];
                    let mut bd = [0u8; 6];
                    bd.copy_from_slice(&body[off + 2..off + 8]);
                    let dlen = body[off + 8] as usize;
                    if off + 9 + dlen + 1 > body.len() {
                        break;
                    }
                    let ad = &body[off + 9..off + 9 + dlen];
                    let rssi = body[off + 9 + dlen] as i8;
                    let meta = parse_ad_metadata(ad);
                    let cod = if meta.is_audio_sink { 0x0024_0404 } else { 0x0000_0500 };
                    let idx = bt.upsert_peer(
                        bd,
                        rssi,
                        cod,
                        true,
                        addr_type,
                        meta.name,
                        meta.is_audio_sink,
                        meta.appearance,
                        meta.mfg_id,
                        0,
                        0,
                    );
                    if idx < bt.peers.len() {
                        if evt_type == 0x00 || evt_type == 0x01 {
                            bt.peers[idx].ble_connectable = true;
                        } else if evt_type == 0x03 {
                            bt.peers[idx].ble_connectable = false;
                        }
                    }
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
                    let need_gatt_name = {
                        let mut bt = BT.lock();
                        bt.last_conn_err = 0;
                        let idx = bt.upsert_peer(
                            bd,
                            -55,
                            0x0000_0500,
                            true,
                            addr_type,
                            None,
                            false,
                            0,
                            0,
                            0,
                            0,
                        );
                        if idx < bt.peers.len() {
                            bt.peers[idx].conn_handle = handle;
                            bt.peers[idx].rec.connected |= BT_DEV_CONNECTED | BT_DEV_PAIRED;
                            !bt.peers[idx].has_real_name
                        } else {
                            false
                        }
                    };
                    kprintln!(
                        "[bt]  Connected BLE handle={:#06x} peer {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        handle,
                        bd[5], bd[4], bd[3], bd[2], bd[1], bd[0]
                    );
                    if need_gatt_name {
                        send_ble_gatt_read_device_name(handle);
                    }
                } else {
                    BT.lock().last_conn_err = st;
                    kprintln!(
                        "[bt]  BLE connect failed (status={:#04x}) peer {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        st,
                        bd[5], bd[4], bd[3], bd[2], bd[1], bd[0]
                    );
                }
            }
        }
        _ => {}
    }
}

/// Issue a single Classic BR/EDR `HCI_Remote_Name_Request` (`0x0419`) and wait briefly for
/// `EVT_REMOTE_NAME_COMPLETE (0x07)` so real Realtek controllers never drop concurrent requests.
fn resolve_remote_name_sync(bd: [u8; 6], psr: u8, clk_off: u16, timeout_ms: u64) {
    let mut params = [0u8; 10];
    params[0..6].copy_from_slice(&bd);
    params[6] = psr;
    params[7] = 0x00;
    let clk_val = if clk_off != 0 { clk_off | 0x8000 } else { 0 };
    params[8..10].copy_from_slice(&clk_val.to_le_bytes());
    if !send_hci_cmd(HCI_REMOTE_NAME_REQ, &params) {
        return;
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
            handle_hci_event(code, body);
            if code == EVT_REMOTE_NAME_COMPLETE && body.len() >= 7 && body[1..7] == bd {
                return;
            }
            if code == EVT_CMD_STATUS && body.len() >= 4 {
                let op = u16::from_le_bytes([body[2], body[3]]);
                if op == HCI_REMOTE_NAME_REQ && body[0] != 0 {
                    return;
                }
            }
        }
        sched::sleep_ns(8_000_000);
    }
}

/// Send a BLE ATT `Read By Type Request (0x08)` for GAP Device Name (`UUID 0x2A00`) on `CID 0x0004`.
fn send_ble_gatt_read_device_name(conn_handle: u16) {
    let hdr_h = (conn_handle & 0x0FFF) | 0x2000;
    let pkt: [u8; 15] = [
        (hdr_h & 0xFF) as u8,
        (hdr_h >> 8) as u8,
        11,
        0,
        7,
        0,
        0x04,
        0x00, // ATT CID 0x0004
        0x08, // ATT_READ_BY_TYPE_REQ
        0x01,
        0x00, // Start Handle 0x0001
        0xFF,
        0xFF, // End Handle 0xFFFF
        0x00,
        0x2A, // UUID 0x2A00 (GAP Device Name)
    ];
    let _ = xhci::bt_send_acl(&pkt);
}

/// Send an L2CAP Signaling Information Request (Extended Features) over ACL Bulk OUT on a new handle.
fn send_l2cap_info_probe(conn_handle: u16) {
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

/// Called by `bt_audio` once AVDTP SBC streaming begins or stops for a peer.
pub fn mark_peer_a2dp_state(bd_addr: [u8; 6], streaming: bool, shared: bool) {
    let mut bt = BT.lock();
    for p in bt.peers.iter_mut() {
        if p.rec.bd_addr == bd_addr {
            p.rec.connected |= BT_DEV_AUDIO_SINK;
            if streaming {
                p.rec.connected |= BT_DEV_A2DP_ACTIVE;
            } else {
                p.rec.connected &= !BT_DEV_A2DP_ACTIVE;
            }
        }
        if (p.rec.connected & BT_DEV_A2DP_ACTIVE) != 0 {
            if shared {
                p.rec.connected |= BT_DEV_AUDIO_SHARED;
            } else {
                p.rec.connected &= !BT_DEV_AUDIO_SHARED;
            }
        } else {
            p.rec.connected &= !BT_DEV_AUDIO_SHARED;
        }
    }
}

/// Drain pending HCI Events & ACL RX packets queued by `xhci::poll()`, dispatching
/// L2CAP/AVDTP packets to `bt_audio` and BLE ATT Device Name responses to peer records!
pub fn poll_events() {
    let mut buf = [0u8; 260];
    for _ in 0..128 {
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
    for _ in 0..32 {
        let Some(n) = xhci::bt_pop_acl(&mut acl) else {
            break;
        };
        if n >= 8 {
            let conn_handle = u16::from_le_bytes([acl[0], acl[1]]) & 0x0FFF;
            let cid = u16::from_le_bytes([acl[6], acl[7]]);
            if cid == 0x0004 && n >= 12 && acl[8] == 0x09 {
                // BLE ATT_READ_BY_TYPE_RSP for UUID 0x2A00 (GAP Device Name)
                let pair_len = acl[9] as usize;
                if pair_len > 2 && 10 + pair_len <= n {
                    let name_bytes = &acl[12..10 + pair_len];
                    let mut bt = BT.lock();
                    if let Some(p) = bt.peers.iter_mut().find(|p| p.conn_handle == conn_handle) {
                        copy_name_bytes(&mut p.rec.name, name_bytes);
                        if p.rec.name[0] != 0 {
                            p.has_real_name = true;
                        }
                    }
                }
            } else {
                bt_audio::handle_acl_rx(&acl[..n]);
            }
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

fn peer_sort_rank(p: &BtPeerEntry) -> (u8, i16) {
    let tier = if (p.rec.connected & BT_DEV_CONNECTED) != 0 {
        5
    } else if (p.rec.connected & BT_DEV_PAIRED) != 0 {
        4
    } else if p.has_real_name && (p.seen_classic || (p.rec.connected & BT_DEV_AUDIO_SINK) != 0) {
        3
    } else if p.has_real_name && p.ble_connectable {
        2
    } else if p.seen_classic || p.ble_connectable {
        1
    } else {
        0
    };
    (tier, p.rec.rssi as i16)
}

/// Trigger a sequential Classic BR/EDR (`HCI_Inquiry`) -> BLE (`LE_Set_Scan_Enable`) discovery scan,
/// then run sequential `HCI_Remote_Name_Request` resolution so every nearby Bluetooth device shows
/// its true friendly name (never just a bare MAC address!).
/// Running Classic and BLE scans sequentially (rather than concurrently) is essential on single-radio
/// Realtek RTL8723DE combos where concurrent Inquiry + LE Scan stalls baseband scheduling.
pub fn scan(max: usize) -> Vec<BtDeviceRecord> {
    let (present, need_init) = {
        let bt = BT.lock();
        (bt.present, bt.present && (!bt.initialized || !bt.fw_loaded))
    };
    if !present {
        return Vec::new();
    }
    if need_init {
        initialize_controller();
    }

    let powered = BT.lock().powered;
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
    // Give Bluetooth full single-antenna RF priority on RTL8723DE combo cards while scanning
    crate::drivers::wifi::coex_favor_bt(true);

    // Ensure any stale scan state is cleared before starting
    let _ = send_hci_cmd_sync(HCI_INQUIRY_CANCEL, &[], 120);
    let _ = send_hci_cmd_sync(HCI_LE_SET_SCAN_ENABLE, &[0x00, 0x00], 120);

    // 1. Phase 1: Classic BR/EDR General Inquiry (LAP=0x9E8B33, len=4 [~5.12s], max_resp=0 [unlimited])
    let inq_params = [0x33u8, 0x8B, 0x9E, 0x04, 0x00];
    let inq_st = send_hci_cmd_sync(HCI_INQUIRY, &inq_params, 350)
        .map(|(s, _)| s)
        .unwrap_or(0xFF);
    let dl_classic = Timeout::from_ms(3400);
    while !dl_classic.expired() {
        xhci::bt_pump();
        poll_events();
        sched::sleep_ns(2_000_000);
    }
    let _ = send_hci_cmd_sync(HCI_INQUIRY_CANCEL, &[], 200);
    sched::sleep_ns(60_000_000); // Allow RTL8723D radio baseband to settle before switching to BLE

    let classic_seen = BT.lock().peers.iter().filter(|p| p.seen_classic).count();

    // 2. Phase 2: Bluetooth Low Energy Active Scan (interval=0x0040 [40ms], window=0x0038 [35ms] = 87.5% duty)
    //    filter_duplicates=0 so Active Scan receives both ADV_IND and SCAN_RSP carrying friendly names.
    let le_params = [0x01u8, 0x40, 0x00, 0x38, 0x00, 0x00, 0x00];
    let le_p_st = send_hci_cmd_sync(HCI_LE_SET_SCAN_PARAMS, &le_params, 300)
        .map(|(s, _)| s)
        .unwrap_or(0xFF);
    let le_e_st = send_hci_cmd_sync(HCI_LE_SET_SCAN_ENABLE, &[0x01, 0x00], 300)
        .map(|(s, _)| s)
        .unwrap_or(0xFF);
    let dl_ble = Timeout::from_ms(2600);
    while !dl_ble.expired() {
        xhci::bt_pump();
        poll_events();
        sched::sleep_ns(2_000_000);
    }
    let _ = send_hci_cmd_sync(HCI_LE_SET_SCAN_ENABLE, &[0x00, 0x00], 200);
    sched::sleep_ns(40_000_000);

    // 3. Phase 3: Sequential HCI_Remote_Name_Request (1 in-flight at a time, up to 10 Classic peers)
    let to_resolve: Vec<([u8; 6], u8, u16)> = {
        let mut bt = BT.lock();
        let mut list = Vec::new();
        for p in bt.peers.iter_mut() {
            if list.len() >= 10 {
                break;
            }
            if !p.has_real_name && p.seen_classic && !p.name_requested {
                p.name_requested = true;
                list.push((p.rec.bd_addr, p.page_scan_rep_mode, p.clock_offset));
            }
        }
        list
    };
    for (bd, psr, clk) in to_resolve {
        resolve_remote_name_sync(bd, psr, clk, 450);
    }

    crate::drivers::wifi::coex_favor_bt(false);

    let (peers, ble_seen, init_ok, fw_ok) = {
        let mut bt = BT.lock();
        bt.scanning = false;
        // Sort most relevant devices (Connected, Paired, Named Classic/Audio, Named Connectable BLE, Strongest RSSI) first
        bt.peers.sort_by(|a, b| peer_sort_rank(b).cmp(&peer_sort_rank(a)));
        let ble_cnt = bt.peers.iter().filter(|p| p.seen_ble).count();
        let out: Vec<BtDeviceRecord> = bt.peers.iter().map(|p| p.rec).take(max).collect();
        (out, ble_cnt, bt.initialized, bt.fw_loaded)
    };
    kprintln!(
        "[bt]  scan complete: peers={} (classic={}, ble={}, inq={:#04x}, le_p={:#04x}, le_e={:#04x}, init={}, fw={})",
        peers.len(),
        classic_seen,
        ble_seen,
        inq_st,
        le_p_st,
        le_e_st,
        init_ok,
        fw_ok
    );
    peers
}

/// Toggle Bluetooth controller radio power (`on = true` enables Inquiry+Page Scan;
/// `on = false` cancels scans, disconnects active ACL & A2DP handles, and disables radio visibility).
pub fn set_power(on: bool) -> KResult<()> {
    let (present, need_init) = {
        let bt = BT.lock();
        (bt.present, bt.present && (!bt.initialized || !bt.fw_loaded))
    };
    if !present {
        return Err(Status::NotFound);
    }
    if on {
        if need_init {
            initialize_controller();
        }
        let _ = send_hci_cmd_sync(HCI_WRITE_SCAN_ENABLE, &[0x03], 250);
        BT.lock().powered = true;
    } else {
        let _ = send_hci_cmd_sync(HCI_INQUIRY_CANCEL, &[], 150);
        let _ = send_hci_cmd_sync(HCI_LE_SET_SCAN_ENABLE, &[0x00, 0x00], 150);
        bt_audio::disconnect_all();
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
            p.rec.connected &= !(BT_DEV_CONNECTED | BT_DEV_A2DP_ACTIVE | BT_DEV_AUDIO_SHARED);
        }
    }
    Ok(())
}

/// Pair & establish an ACL connection to `bd_addr` (Classic BR/EDR or BLE).
/// Uses Classic BR/EDR first whenever the device was seen via Classic Inquiry or is an Audio Sink,
/// falls back cleanly between Classic and connectable BLE, cancels any timed-out pending requests
/// so Realtek controllers never wedge in `0x0C Command Disallowed`, runs SSP Authentication +
/// Link Encryption on Classic ACL links, and opens A2DP SBC streaming for Bluetooth audio sinks!
pub fn connect(bd_addr: [u8; 6]) -> KResult<()> {
    let (present, need_init) = {
        let bt = BT.lock();
        (bt.present, bt.present && (!bt.initialized || !bt.fw_loaded))
    };
    if !present {
        return Err(Status::NotFound);
    }
    if need_init {
        initialize_controller();
    }

    let (powered, seen_classic, seen_ble, ble_conn, le_addr_type, is_audio, psr, clk_off) = {
        let bt = BT.lock();
        let peer = bt.peers.iter().find(|p| p.rec.bd_addr == bd_addr);
        (
            bt.powered,
            peer.map(|p| p.seen_classic).unwrap_or(false),
            peer.map(|p| p.seen_ble).unwrap_or(false),
            peer.map(|p| p.ble_connectable).unwrap_or(false),
            peer.map(|p| p.le_addr_type).unwrap_or(0),
            peer.is_some_and(|p| (p.rec.connected & BT_DEV_AUDIO_SINK) != 0),
            peer.map(|p| p.page_scan_rep_mode).unwrap_or(0x01),
            peer.map(|p| p.clock_offset).unwrap_or(0),
        )
    };
    if !powered {
        return Err(Status::BadState);
    }

    crate::drivers::wifi::coex_favor_bt(true);

    // Cancel any ongoing scan or stale pending connection before initiating paging
    let _ = send_hci_cmd_sync(HCI_INQUIRY_CANCEL, &[], 150);
    let _ = send_hci_cmd_sync(HCI_LE_SET_SCAN_ENABLE, &[0x00, 0x00], 150);
    let _ = send_hci_cmd_sync(HCI_LE_CREATE_CONN_CANCEL, &[], 120);
    sched::sleep_ns(40_000_000);

    // Build explicit transport attempt list:
    // - Classic/Audio/Dual-Mode: try Classic BR/EDR first, then connectable BLE if seen
    // - Pure BLE: try BLE first (if connectable), then Classic BR/EDR fallback if Public BD_ADDR
    let prefer_classic = seen_classic || is_audio || !seen_ble;
    let mut attempts: Vec<bool> = Vec::with_capacity(2);
    if prefer_classic {
        attempts.push(false);
        if seen_ble && ble_conn {
            attempts.push(true);
        }
    } else {
        if ble_conn {
            attempts.push(true);
        }
        if le_addr_type == 0 || !ble_conn {
            attempts.push(false);
        }
    }

    let mut connected_handle: Option<(u16, bool)> = None;

    for &use_ble in &attempts {
        {
            let mut bt = BT.lock();
            bt.last_conn_err = 0;
            if let Some(p) = bt.peers.iter_mut().find(|p| p.rec.bd_addr == bd_addr) {
                p.auth_done = false;
                p.encrypted = false;
            }
        }

        let cmd_res = if use_ble {
            let mut p = [0u8; 25];
            p[0..2].copy_from_slice(&0x0060u16.to_le_bytes()); // Scan Interval 60ms
            p[2..4].copy_from_slice(&0x0050u16.to_le_bytes()); // Scan Window 50ms
            p[4] = 0x00; // Filter Policy: use peer addr
            p[5] = le_addr_type;
            p[6..12].copy_from_slice(&bd_addr);
            p[12] = 0x00; // Own addr type: Public
            p[13..15].copy_from_slice(&0x0018u16.to_le_bytes()); // Conn Interval Min (30ms)
            p[15..17].copy_from_slice(&0x0028u16.to_le_bytes()); // Conn Interval Max (50ms)
            p[17..19].copy_from_slice(&0u16.to_le_bytes()); // Latency 0
            p[19..21].copy_from_slice(&0x0190u16.to_le_bytes()); // Supervision Timeout (4.0s)
            send_hci_cmd_sync(HCI_LE_CREATE_CONN, &p, 450)
        } else {
            let mut p = [0u8; 13];
            p[0..6].copy_from_slice(&bd_addr);
            p[6..8].copy_from_slice(&0xCC18u16.to_le_bytes()); // DM1/DH1/DM3/DH3/DM5/DH5
            p[8] = psr;
            p[9] = 0x00;
            let clk = if clk_off != 0 { clk_off | 0x8000 } else { 0 };
            p[10..12].copy_from_slice(&clk.to_le_bytes());
            p[12] = 0x01; // Allow Role Switch
            send_hci_cmd_sync(HCI_CREATE_CONNECTION, &p, 450)
        };

        let cmd_st = cmd_res.map(|(s, _)| s).unwrap_or(0xFF);
        if cmd_st != 0x00 {
            kprintln!(
                "[bt]  {} create_conn cmd rejected (st={:#04x}) for {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                if use_ble { "BLE" } else { "Classic" },
                cmd_st,
                bd_addr[5], bd_addr[4], bd_addr[3], bd_addr[2], bd_addr[1], bd_addr[0]
            );
            continue;
        }

        // Wait up to 6.5s (Classic) / 4.5s (BLE) at 2ms poll cadence while servicing SSP events
        let wait_ms = if use_ble { 4500 } else { 6500 };
        let dl = Timeout::from_ms(wait_ms);
        while !dl.expired() {
            xhci::bt_pump();
            poll_events();
            let (h_opt, err_code) = {
                let bt = BT.lock();
                let h = bt
                    .peers
                    .iter()
                    .find(|p| p.rec.bd_addr == bd_addr && (p.rec.connected & BT_DEV_CONNECTED) != 0)
                    .map(|p| p.conn_handle);
                (h, bt.last_conn_err)
            };
            if let Some(h) = h_opt {
                if h != 0xFFFF {
                    connected_handle = Some((h, use_ble));
                    break;
                }
            }
            if err_code != 0 {
                break;
            }
            sched::sleep_ns(2_000_000);
        }

        if connected_handle.is_some() {
            break;
        }

        // CRITICAL: cancel pending controller connection state if we timed out so controller never wedges!
        if use_ble {
            let _ = send_hci_cmd_sync(HCI_LE_CREATE_CONN_CANCEL, &[], 250);
        } else {
            let _ = send_hci_cmd_sync(HCI_CREATE_CONNECTION_CANCEL, &bd_addr, 250);
        }
        sched::sleep_ns(50_000_000);
        xhci::bt_pump();
        poll_events();
    }

    if let Some((h, was_ble)) = connected_handle {
        if !was_ble {
            // Proactively authenticate + encrypt Classic ACL link so phones & earbuds complete SSP pairing
            let auth_params = [(h & 0xFF) as u8, (h >> 8) as u8];
            let _ = send_hci_cmd_sync(HCI_AUTHENTICATION_REQUESTED, &auth_params, 350);
            let auth_dl = Timeout::from_ms(4500);
            while !auth_dl.expired() {
                xhci::bt_pump();
                poll_events();
                let done = {
                    let bt = BT.lock();
                    bt.peers
                        .iter()
                        .find(|p| p.conn_handle == h)
                        .is_some_and(|p| p.encrypted || (p.auth_done && p.has_link_key))
                };
                if done {
                    break;
                }
                sched::sleep_ns(2_000_000);
            }
            send_l2cap_info_probe(h);
            if is_audio {
                let _ = bt_audio::connect_a2dp(h, bd_addr);
                let adl = Timeout::from_ms(1200);
                while !adl.expired() && !bt_audio::is_peer_streaming(bd_addr) {
                    xhci::bt_pump();
                    poll_events();
                    sched::sleep_ns(4_000_000);
                }
            }
        }
        crate::drivers::wifi::coex_favor_bt(false);
        return Ok(());
    }

    crate::drivers::wifi::coex_favor_bt(false);
    Err(Status::TimedOut)
}

/// Explicitly connect (or upgrade) a Bluetooth peer to **A2DP Audio Sink** (BT Earphones / Speaker /
/// Dual-Device Bluetooth Audio Sharing)!
pub fn connect_audio(bd_addr: [u8; 6]) -> KResult<()> {
    let existing_handle = {
        let mut bt = BT.lock();
        if !bt.present {
            return Err(Status::NotFound);
        }
        if !bt.powered {
            return Err(Status::BadState);
        }
        if let Some(p) = bt.peers.iter_mut().find(|p| p.rec.bd_addr == bd_addr) {
            p.rec.connected |= BT_DEV_AUDIO_SINK;
            if (p.rec.connected & BT_DEV_CONNECTED) != 0 && p.conn_handle != 0xFFFF {
                Some(p.conn_handle)
            } else {
                None
            }
        } else {
            None
        }
    };

    let handle = if let Some(h) = existing_handle {
        h
    } else {
        connect(bd_addr)?;
        BT.lock()
            .peers
            .iter()
            .find(|p| p.rec.bd_addr == bd_addr)
            .map(|p| p.conn_handle)
            .filter(|&h| h != 0xFFFF)
            .ok_or(Status::NotFound)?
    };

    if !bt_audio::connect_a2dp(handle, bd_addr) {
        return Err(Status::Internal);
    }

    let dl = Timeout::from_ms(1200);
    while !dl.expired() && !bt_audio::is_peer_streaming(bd_addr) {
        xhci::bt_pump();
        poll_events();
        sched::sleep_ns(12_000_000);
    }
    Ok(())
}

/// Disconnect an active Bluetooth peer (and any active A2DP audio stream) by `bd_addr`.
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
        bt_audio::disconnect_a2dp(handle);
        let params = [(handle & 0xFF) as u8, (handle >> 8) as u8, 0x13];
        let _ = send_hci_cmd_sync(HCI_DISCONNECT, &params, 350);
    }
    let mut bt = BT.lock();
    if let Some(p) = bt.peers.iter_mut().find(|p| p.rec.bd_addr == bd_addr) {
        p.conn_handle = 0xFFFF;
        p.rec.connected &= !(BT_DEV_CONNECTED | BT_DEV_A2DP_ACTIVE | BT_DEV_AUDIO_SHARED);
    }
    Ok(())
}
