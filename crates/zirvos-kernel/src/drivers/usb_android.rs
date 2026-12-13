//! Pure-Rust Android Phone USB Driver (`#![no_std]`):
//! 1. **Incoming USB Internet Tethering** — **RNDIS** (`0xE0:0x01:0x03`, `0x02:0x02:0xFF`,
//!    `0xEF:0x04:0x01`), **CDC-ECM** (`0x02:0x06:0x00`), and **CDC-NCM** (`0x02:0x0D:0x00`)
//!    wired directly into **ZirvNet** (`ActiveNic::AndroidUsb`) with live DHCPv4 & TCP/IP.
//! 2. **USB Storage Sharing (MTP / PTP)** — ISO 15740 / MTP 1.1 Bulk Container protocol
//!    (`OpenSession`, `GetDeviceInfo`, `GetStorageIDs`, `GetStorageInfo`, `GetObjectHandles`,
//!    `GetObjectInfo`, `GetObject`) exposing Android phone files directly at `/mnt/android`
//!    and via `android ls` / `android status` in ZirvShell & Settings.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use crate::arch;
use crate::drivers::{self, xhci, zpk, DriverDomain, DriverInfo};
use crate::kprintln;
use crate::sync::IrqSpinLock;
use core::sync::atomic::{AtomicBool, Ordering};

// RNDIS Control Message Types
const RNDIS_MSG_PACKET: u32 = 0x0000_0001;
const RNDIS_MSG_INIT: u32 = 0x0000_0002;
const RNDIS_MSG_INIT_C: u32 = 0x8000_0002;
const RNDIS_MSG_QUERY: u32 = 0x0000_0004;
const RNDIS_MSG_QUERY_C: u32 = 0x8000_0004;
const RNDIS_MSG_SET: u32 = 0x0000_0005;
const RNDIS_MSG_SET_C: u32 = 0x8000_0005;

const OID_GEN_CURRENT_PACKET_FILTER: u32 = 0x0001_010E;
const OID_802_3_CURRENT_ADDRESS: u32 = 0x0101_0102;
const RNDIS_FILTER_ALL: u32 = 0x0000_000F; // DIRECTED | MULTICAST | ALL_MULTICAST | BROADCAST

// PTP / MTP Container Types & Operation Codes
const MTP_TYPE_CMD: u16 = 1;
const MTP_TYPE_DATA: u16 = 2;
const MTP_TYPE_RESP: u16 = 3;

const MTP_OP_GET_DEVICE_INFO: u16 = 0x1001;
const MTP_OP_OPEN_SESSION: u16 = 0x1002;
const MTP_OP_GET_STORAGE_IDS: u16 = 0x1004;
const MTP_OP_GET_STORAGE_INFO: u16 = 0x1005;
const MTP_OP_GET_OBJECT_HANDLES: u16 = 0x1007;
const MTP_OP_GET_OBJECT_INFO: u16 = 0x1008;
const MTP_OP_GET_OBJECT: u16 = 0x1009;
const MTP_RESP_OK: u16 = 0x2001;
const MTP_RESP_SESSION_ALREADY_OPEN: u16 = 0x201E;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AndroidTetherProto {
    None,
    Rndis,
    CdcEcm,
    CdcNcm,
}

impl AndroidTetherProto {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Rndis => "RNDIS",
            Self::CdcEcm => "CDC-ECM",
            Self::CdcNcm => "CDC-NCM",
        }
    }
}

struct AndroidTetherState {
    present: bool,
    handle: u32,
    ctrl_iface: u8,
    proto: AndroidTetherProto,
    vid: u16,
    pid: u16,
    vendor_name: String,
    mac: [u8; 6],
    req_id: u32,
    ncm_seq: u16,
    tx_packets: u64,
    rx_packets: u64,
    rx_queue: VecDeque<Vec<u8>>,
}

impl AndroidTetherState {
    const fn empty() -> Self {
        Self {
            present: false,
            handle: 0,
            ctrl_iface: 0,
            proto: AndroidTetherProto::None,
            vid: 0,
            pid: 0,
            vendor_name: String::new(),
            mac: [0x02, 0xAD, 0x5A, 0x10, 0x00, 0x01],
            req_id: 1,
            ncm_seq: 1,
            tx_packets: 0,
            rx_packets: 0,
            rx_queue: VecDeque::new(),
        }
    }
}

#[derive(Clone)]
pub struct MtpFileEntry {
    pub handle: u32,
    pub name: String,
    pub size: u32,
    pub is_dir: bool,
}

struct AndroidMtpState {
    present: bool,
    probed: bool,
    handle: u32,
    vid: u16,
    pid: u16,
    vendor_name: String,
    model_name: String,
    storage_id: u32,
    storage_desc: String,
    max_capacity: u64,
    free_space: u64,
    tx_id: u32,
    files: Vec<MtpFileEntry>,
}

impl AndroidMtpState {
    const fn empty() -> Self {
        Self {
            present: false,
            probed: false,
            handle: 0,
            vid: 0,
            pid: 0,
            vendor_name: String::new(),
            model_name: String::new(),
            storage_id: 0,
            storage_desc: String::new(),
            max_capacity: 0,
            free_space: 0,
            tx_id: 1,
            files: Vec::new(),
        }
    }
}

static TETHER: IrqSpinLock<AndroidTetherState> = IrqSpinLock::new(AndroidTetherState::empty());
static MTP: IrqSpinLock<AndroidMtpState> = IrqSpinLock::new(AndroidMtpState::empty());
static TETHER_DRV_REG: AtomicBool = AtomicBool::new(false);
static MTP_DRV_REG: AtomicBool = AtomicBool::new(false);

fn rndis_ctrl_exchange(handle: u32, ctrl_iface: u8, req: &[u8], resp: &mut [u8]) -> Option<usize> {
    let mut tx = alloc::vec![0u8; req.len()];
    tx.copy_from_slice(req);
    // SEND_ENCAPSULATED_COMMAND (bm=0x21, bRequest=0x00)
    if !xhci::bulk_ctrl_xfer(handle, 0x21, 0x00, 0, ctrl_iface as u16, false, &mut tx) {
        return None;
    }
    for _ in 0..3 {
        arch::busy_wait_ms(5);
        // GET_ENCAPSULATED_RESPONSE (bm=0xA1, bRequest=0x01)
        if xhci::bulk_ctrl_xfer(handle, 0xA1, 0x01, 0, ctrl_iface as u16, true, resp) {
            if resp.len() >= 8 {
                let rlen = u32::from_le_bytes([resp[4], resp[5], resp[6], resp[7]]) as usize;
                if rlen >= 8 && rlen <= resp.len() {
                    return Some(rlen);
                }
            }
        }
    }
    None
}

fn rndis_handshake(handle: u32, ctrl_iface: u8, req_id: &mut u32) -> (bool, Option<[u8; 6]>) {
    let mut resp = [0u8; 256];

    // 1. RNDIS_INITIALIZE_MSG (24 bytes)
    let id1 = *req_id;
    *req_id = req_id.wrapping_add(1);
    let mut init_msg = [0u8; 24];
    init_msg[0..4].copy_from_slice(&RNDIS_MSG_INIT.to_le_bytes());
    init_msg[4..8].copy_from_slice(&24u32.to_le_bytes());
    init_msg[8..12].copy_from_slice(&id1.to_le_bytes());
    init_msg[12..16].copy_from_slice(&1u32.to_le_bytes()); // major 1
    init_msg[16..20].copy_from_slice(&0u32.to_le_bytes()); // minor 0
    init_msg[20..24].copy_from_slice(&8192u32.to_le_bytes()); // max xfer

    let init_ok = rndis_ctrl_exchange(handle, ctrl_iface, &init_msg, &mut resp)
        .is_some_and(|n| {
            n >= 16 && u32::from_le_bytes([resp[0], resp[1], resp[2], resp[3]]) == RNDIS_MSG_INIT_C
        });

    // 2. Query OID_802_3_CURRENT_ADDRESS (28 bytes)
    let mut mac_opt = None;
    let id2 = *req_id;
    *req_id = req_id.wrapping_add(1);
    let mut q_msg = [0u8; 28];
    q_msg[0..4].copy_from_slice(&RNDIS_MSG_QUERY.to_le_bytes());
    q_msg[4..8].copy_from_slice(&28u32.to_le_bytes());
    q_msg[8..12].copy_from_slice(&id2.to_le_bytes());
    q_msg[12..16].copy_from_slice(&OID_802_3_CURRENT_ADDRESS.to_le_bytes());
    if let Some(n) = rndis_ctrl_exchange(handle, ctrl_iface, &q_msg, &mut resp) {
        if n >= 24 && u32::from_le_bytes([resp[0], resp[1], resp[2], resp[3]]) == RNDIS_MSG_QUERY_C
        {
            let info_len = u32::from_le_bytes([resp[16], resp[17], resp[18], resp[19]]) as usize;
            let info_off =
                8 + u32::from_le_bytes([resp[20], resp[21], resp[22], resp[23]]) as usize;
            if info_len >= 6 && info_off + 6 <= n {
                let mut m = [0u8; 6];
                m.copy_from_slice(&resp[info_off..info_off + 6]);
                if m != [0; 6] {
                    mac_opt = Some(m);
                }
            }
        }
    }

    // 3. Set OID_GEN_CURRENT_PACKET_FILTER = RNDIS_FILTER_ALL (32 bytes)
    let id3 = *req_id;
    *req_id = req_id.wrapping_add(1);
    let mut set_msg = [0u8; 32];
    set_msg[0..4].copy_from_slice(&RNDIS_MSG_SET.to_le_bytes());
    set_msg[4..8].copy_from_slice(&32u32.to_le_bytes());
    set_msg[8..12].copy_from_slice(&id3.to_le_bytes());
    set_msg[12..16].copy_from_slice(&OID_GEN_CURRENT_PACKET_FILTER.to_le_bytes());
    set_msg[16..20].copy_from_slice(&4u32.to_le_bytes()); // InfoBufLen
    set_msg[20..24].copy_from_slice(&20u32.to_le_bytes()); // InfoBufOffset from byte 8
    set_msg[28..32].copy_from_slice(&RNDIS_FILTER_ALL.to_le_bytes());
    let _ = rndis_ctrl_exchange(handle, ctrl_iface, &set_msg, &mut resp);
    let _ = RNDIS_MSG_SET_C;

    (init_ok, mac_opt)
}

/// Called by xHCI (outside `XHCI` lock!) when an Android USB Tethering interface attaches.
pub fn on_tether_attached(
    handle: u32,
    proto: AndroidTetherProto,
    vid: u16,
    pid: u16,
    ctrl_iface: u8,
    port_id: u8,
) {
    let vendor_name = zpk::lookup_android_vendor(vid)
        .unwrap_or_else(|| String::from("Android USB Phone"));
    let mut req_id = 1u32;
    let mut mac = [
        0x02,
        0xAD,
        (vid >> 8) as u8,
        (vid & 0xFF) as u8,
        (pid >> 8) as u8,
        (pid & 0xFF) as u8,
    ];

    match proto {
        AndroidTetherProto::Rndis => {
            let (_ok, hw_mac) = rndis_handshake(handle, ctrl_iface, &mut req_id);
            if let Some(m) = hw_mac {
                // Use locally administered variant for host side so phone & host MACs never collide
                mac = m;
                mac[0] |= 0x02;
                mac[5] ^= 0x01;
            }
        }
        AndroidTetherProto::CdcEcm | AndroidTetherProto::CdcNcm => {
            // SET_ETHERNET_PACKET_FILTER (bm=0x21, bRequest=0x43, wValue=0x000F)
            let _ = xhci::bulk_ctrl_xfer(handle, 0x21, 0x43, 0x000F, ctrl_iface as u16, false, &mut []);
        }
        AndroidTetherProto::None => return,
    }

    if !TETHER_DRV_REG.swap(true, Ordering::SeqCst) {
        drivers::register(DriverInfo {
            name: "android-usb-net",
            category: "network",
            domain: DriverDomain::InKernel,
            active: true,
        });
    }

    {
        let mut st = TETHER.lock();
        st.present = true;
        st.handle = handle;
        st.ctrl_iface = ctrl_iface;
        st.proto = proto;
        st.vid = vid;
        st.pid = pid;
        st.vendor_name = vendor_name.clone();
        st.mac = mac;
        st.req_id = req_id;
        st.rx_queue.clear();
    }

    kprintln!(
        "[android-net] {} USB Tethering online on port {} ({:04x}:{:04x}, {}, MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x})",
        vendor_name,
        port_id,
        vid,
        pid,
        proto.as_str(),
        mac[0],
        mac[1],
        mac[2],
        mac[3],
        mac[4],
        mac[5]
    );

    // Bind Phone USB Internet non-blockingly so hot-plugging never stalls the desktop or mouse!
    crate::zirvnet::bind_android_usb_nonblocking();
}

pub fn is_tether_present() -> bool {
    TETHER.lock().present
}

pub fn tether_mac() -> [u8; 6] {
    TETHER.lock().mac
}

pub fn tether_adapter_name() -> &'static str {
    "Phone USB Internet"
}

/// Transmit one raw Ethernet frame over Android USB Tethering (RNDIS / CDC-ECM / CDC-NCM).
pub fn tether_send_ethernet(frame: &[u8]) -> bool {
    if frame.is_empty() || frame.len() > 1600 {
        return false;
    }
    let (handle, proto, seq) = {
        let mut st = TETHER.lock();
        if !st.present {
            return false;
        }
        let s = st.ncm_seq;
        st.ncm_seq = st.ncm_seq.wrapping_add(1);
        (st.handle, st.proto, s)
    };

    let ok = match proto {
        AndroidTetherProto::Rndis => {
            let total_len = 44 + frame.len();
            let mut pkt = alloc::vec![0u8; total_len];
            pkt[0..4].copy_from_slice(&RNDIS_MSG_PACKET.to_le_bytes());
            pkt[4..8].copy_from_slice(&(total_len as u32).to_le_bytes());
            pkt[8..12].copy_from_slice(&36u32.to_le_bytes()); // DataOffset from byte 8
            pkt[12..16].copy_from_slice(&(frame.len() as u32).to_le_bytes());
            pkt[44..44 + frame.len()].copy_from_slice(frame);
            xhci::bulk_out(handle, &pkt, 50)
        }
        AndroidTetherProto::CdcEcm => xhci::bulk_out(handle, frame, 50),
        AndroidTetherProto::CdcNcm => {
            // Minimal NTH16 (12B) + NDP16 (16B) + Ethernet payload
            let hdr_len = 28usize;
            let total = hdr_len + frame.len();
            let mut pkt = alloc::vec![0u8; total];
            // NTH16
            pkt[0..4].copy_from_slice(b"NCMH");
            pkt[4..6].copy_from_slice(&12u16.to_le_bytes());
            pkt[6..8].copy_from_slice(&seq.to_le_bytes());
            pkt[8..10].copy_from_slice(&(total as u16).to_le_bytes());
            pkt[10..12].copy_from_slice(&12u16.to_le_bytes()); // wNdpIndex
            // NDP16
            pkt[12..16].copy_from_slice(b"NCM0");
            pkt[16..18].copy_from_slice(&16u16.to_le_bytes());
            pkt[18..20].copy_from_slice(&0u16.to_le_bytes());
            pkt[20..22].copy_from_slice(&(hdr_len as u16).to_le_bytes());
            pkt[22..24].copy_from_slice(&(frame.len() as u16).to_le_bytes());
            pkt[24..28].fill(0);
            pkt[hdr_len..total].copy_from_slice(frame);
            xhci::bulk_out(handle, &pkt, 50)
        }
        AndroidTetherProto::None => false,
    };

    if ok {
        let mut st = TETHER.lock();
        st.tx_packets = st.tx_packets.wrapping_add(1);
    }
    ok
}

/// Poll one received Ethernet frame from Android USB Tethering (0ms non-blocking async queue pop).
pub fn tether_poll_ethernet(out: &mut [u8]) -> Option<usize> {
    let (handle, proto) = {
        let mut st = TETHER.lock();
        if let Some(pkt) = st.rx_queue.pop_front() {
            let n = pkt.len().min(out.len());
            out[..n].copy_from_slice(&pkt[..n]);
            return Some(n);
        }
        if !st.present {
            return None;
        }
        (st.handle, st.proto)
    };

    let mut raw = [0u8; 4096];
    let n = xhci::bulk_pop_rx(handle, &mut raw)?;
    if n < 14 {
        return None;
    }

    let mut extracted: Vec<Vec<u8>> = Vec::new();
    match proto {
        AndroidTetherProto::Rndis => {
            let mut off = 0usize;
            while off + 44 <= n {
                let mtype = u32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]);
                let mlen =
                    u32::from_le_bytes([raw[off + 4], raw[off + 5], raw[off + 6], raw[off + 7]])
                        as usize;
                if mtype != RNDIS_MSG_PACKET || mlen < 44 || off + mlen > n {
                    break;
                }
                let doff =
                    u32::from_le_bytes([raw[off + 8], raw[off + 9], raw[off + 10], raw[off + 11]])
                        as usize;
                let dlen = u32::from_le_bytes([
                    raw[off + 12],
                    raw[off + 13],
                    raw[off + 14],
                    raw[off + 15],
                ]) as usize;
                let start = off + 8 + doff;
                if dlen >= 14 && start + dlen <= off + mlen {
                    extracted.push(raw[start..start + dlen].to_vec());
                }
                off += mlen;
            }
        }
        AndroidTetherProto::CdcEcm => {
            extracted.push(raw[..n].to_vec());
        }
        AndroidTetherProto::CdcNcm => {
            if n >= 28 && &raw[0..4] == b"NCMH" {
                let mut ndp_idx = u16::from_le_bytes([raw[10], raw[11]]) as usize;
                while ndp_idx != 0 && ndp_idx + 16 <= n && &raw[ndp_idx..ndp_idx + 3] == b"NCM" {
                    let ndp_len = u16::from_le_bytes([raw[ndp_idx + 4], raw[ndp_idx + 5]]) as usize;
                    let next_ndp =
                        u16::from_le_bytes([raw[ndp_idx + 6], raw[ndp_idx + 7]]) as usize;
                    let mut p = ndp_idx + 8;
                    let end = (ndp_idx + ndp_len).min(n);
                    while p + 4 <= end {
                        let d_idx = u16::from_le_bytes([raw[p], raw[p + 1]]) as usize;
                        let d_len = u16::from_le_bytes([raw[p + 2], raw[p + 3]]) as usize;
                        if d_idx == 0 || d_len == 0 {
                            break;
                        }
                        if d_len >= 14 && d_idx + d_len <= n {
                            extracted.push(raw[d_idx..d_idx + d_len].to_vec());
                        }
                        p += 4;
                    }
                    ndp_idx = next_ndp;
                }
            }
        }
        AndroidTetherProto::None => {}
    }

    if extracted.is_empty() {
        return None;
    }

    let first = extracted.remove(0);
    {
        let mut st = TETHER.lock();
        st.rx_packets = st.rx_packets.wrapping_add(1 + extracted.len() as u64);
        for extra in extracted {
            if st.rx_queue.len() < 16 {
                st.rx_queue.push_back(extra);
            }
        }
    }
    let take = first.len().min(out.len());
    out[..take].copy_from_slice(&first[..take]);
    Some(take)
}

// ---------------------------------------------------------------------------
// Android USB Storage Sharing (MTP / PTP Bulk Container Engine)
// ---------------------------------------------------------------------------

fn mtp_command(
    handle: u32,
    tx_id: &mut u32,
    op_code: u16,
    params: &[u32],
    max_data: usize,
) -> Option<(u16, Vec<u8>)> {
    let tid = *tx_id;
    *tx_id = tx_id.wrapping_add(1);
    let cmd_len = 12 + params.len() * 4;
    let mut cmd = alloc::vec![0u8; cmd_len];
    cmd[0..4].copy_from_slice(&(cmd_len as u32).to_le_bytes());
    cmd[4..6].copy_from_slice(&MTP_TYPE_CMD.to_le_bytes());
    cmd[6..8].copy_from_slice(&op_code.to_le_bytes());
    cmd[8..12].copy_from_slice(&tid.to_le_bytes());
    for (i, &p) in params.iter().enumerate() {
        let off = 12 + i * 4;
        cmd[off..off + 4].copy_from_slice(&p.to_le_bytes());
    }
    if !xhci::bulk_out(handle, &cmd, 120) {
        return None;
    }

    let mut data_out = Vec::new();
    let mut rx = [0u8; 4096];
    for _ in 0..4 {
        let n = xhci::bulk_in(handle, &mut rx, 150)?;
        if n < 12 {
            return None;
        }
        let total = u32::from_le_bytes([rx[0], rx[1], rx[2], rx[3]]) as usize;
        let ctype = u16::from_le_bytes([rx[4], rx[5]]);
        let code = u16::from_le_bytes([rx[6], rx[7]]);
        if ctype == MTP_TYPE_DATA {
            let take = (n - 12).min(max_data);
            data_out.extend_from_slice(&rx[12..12 + take]);
            let mut got = n;
            while got < total && data_out.len() < max_data {
                let Some(more) = xhci::bulk_in(handle, &mut rx, 150) else {
                    break;
                };
                if more == 0 {
                    break;
                }
                let rem = max_data - data_out.len();
                data_out.extend_from_slice(&rx[..more.min(rem)]);
                got += more;
            }
        } else if ctype == MTP_TYPE_RESP {
            return Some((code, data_out));
        }
    }
    None
}

fn read_mtp_utf16_string(buf: &[u8], off: &mut usize) -> String {
    if *off >= buf.len() {
        return String::new();
    }
    let chars = buf[*off] as usize;
    *off += 1;
    let mut s = String::new();
    for _ in 0..chars {
        if *off + 2 > buf.len() {
            break;
        }
        let ch = u16::from_le_bytes([buf[*off], buf[*off + 1]]);
        *off += 2;
        if ch != 0 && ch < 128 {
            s.push(ch as u8 as char);
        }
    }
    s
}

/// Called by xHCI (outside `XHCI` lock!) when an Android MTP/PTP storage interface attaches.
/// Registers the phone immediately in < 1 ms without blocking USB input or freezing on locked phones.
/// Full MTP session + directory enumeration happens lazily when the user opens `/mnt/android`.
pub fn on_mtp_attached(handle: u32, vid: u16, pid: u16, port_id: u8) {
    let vendor_name = zpk::lookup_android_vendor(vid)
        .unwrap_or_else(|| String::from("Android"));
    let model_name = format!("{} Phone", vendor_name);

    if !MTP_DRV_REG.swap(true, Ordering::SeqCst) {
        drivers::register(DriverInfo {
            name: "android-usb-mtp",
            category: "storage",
            domain: DriverDomain::InKernel,
            active: true,
        });
    }

    {
        let mut st = MTP.lock();
        st.present = true;
        st.probed = false;
        st.handle = handle;
        st.vid = vid;
        st.pid = pid;
        st.vendor_name = vendor_name;
        st.model_name = model_name.clone();
        st.storage_id = 0;
        st.storage_desc = String::from("Phone Storage");
        st.max_capacity = 0;
        st.free_space = 0;
        st.tx_id = 1;
        st.files.clear();
    }

    kprintln!(
        "[android-mtp] '{}' attached on port {} ({:04x}:{:04x}, lazy browse ready at /mnt/android)",
        model_name,
        port_id,
        vid,
        pid
    );
}

/// Lazily enumerate Android MTP storage with a strict 500 ms wall-clock budget so locked phones never hang.
fn ensure_mtp_probed() {
    let (handle, vendor_name) = {
        let mut st = MTP.lock();
        if !st.present || st.probed {
            return;
        }
        st.probed = true;
        (st.handle, st.vendor_name.clone())
    };

    let budget = arch::Timeout::from_ms(500);
    let mut tx_id = 1u32;

    // 1. OpenSession(1)
    let open_ok = mtp_command(handle, &mut tx_id, MTP_OP_OPEN_SESSION, &[1], 64)
        .is_some_and(|(rc, _)| rc == MTP_RESP_OK || rc == MTP_RESP_SESSION_ALREADY_OPEN);
    if !open_ok || budget.expired() {
        return;
    }

    // 2. GetDeviceInfo -> Model name
    let mut model_name = format!("{} Phone", vendor_name);
    if let Some((MTP_RESP_OK, info)) =
        mtp_command(handle, &mut tx_id, MTP_OP_GET_DEVICE_INFO, &[], 2048)
    {
        if info.len() > 20 {
            let mut off = 8usize;
            let _ = read_mtp_utf16_string(&info, &mut off);
            off = off.saturating_add(2);
            for _ in 0..5 {
                if off + 4 > info.len() {
                    break;
                }
                let cnt = u32::from_le_bytes([
                    info[off],
                    info[off + 1],
                    info[off + 2],
                    info[off + 3],
                ]) as usize;
                off = off.saturating_add(4 + cnt.saturating_mul(2));
            }
            let mfg = read_mtp_utf16_string(&info, &mut off);
            let mdl = read_mtp_utf16_string(&info, &mut off);
            if !mdl.is_empty() {
                model_name = if !mfg.is_empty() && !mdl.starts_with(&mfg) {
                    format!("{} {}", mfg, mdl)
                } else {
                    mdl
                };
            }
        }
    }
    if budget.expired() {
        let mut st = MTP.lock();
        st.model_name = model_name;
        st.tx_id = tx_id;
        return;
    }

    // 3. GetStorageIDs + GetStorageInfo + Root GetObjectHandles (capped at 16 items)
    let mut storage_id = 0u32;
    let mut storage_desc = String::from("Phone Storage");
    let mut max_cap = 0u64;
    let mut free_sp = 0u64;
    let mut files: Vec<MtpFileEntry> = Vec::new();

    if let Some((MTP_RESP_OK, sids)) =
        mtp_command(handle, &mut tx_id, MTP_OP_GET_STORAGE_IDS, &[], 256)
    {
        if sids.len() >= 8 {
            let cnt = u32::from_le_bytes([sids[0], sids[1], sids[2], sids[3]]) as usize;
            if cnt >= 1 {
                storage_id = u32::from_le_bytes([sids[4], sids[5], sids[6], sids[7]]);
            }
        }
    }
    if storage_id != 0 && !budget.expired() {
        if let Some((MTP_RESP_OK, sinfo)) =
            mtp_command(handle, &mut tx_id, MTP_OP_GET_STORAGE_INFO, &[storage_id], 512)
        {
            if sinfo.len() >= 26 {
                max_cap = u64::from_le_bytes([
                    sinfo[6], sinfo[7], sinfo[8], sinfo[9], sinfo[10], sinfo[11], sinfo[12],
                    sinfo[13],
                ]);
                free_sp = u64::from_le_bytes([
                    sinfo[14], sinfo[15], sinfo[16], sinfo[17], sinfo[18], sinfo[19],
                    sinfo[20], sinfo[21],
                ]);
                let mut off = 26usize;
                let d = read_mtp_utf16_string(&sinfo, &mut off);
                if !d.is_empty() {
                    storage_desc = d;
                }
            }
        }
        if !budget.expired() {
            if let Some((MTP_RESP_OK, hbuf)) = mtp_command(
                handle,
                &mut tx_id,
                MTP_OP_GET_OBJECT_HANDLES,
                &[storage_id, 0, 0xFFFF_FFFF],
                1024,
            ) {
                if hbuf.len() >= 4 {
                    let cnt = (u32::from_le_bytes([hbuf[0], hbuf[1], hbuf[2], hbuf[3]]) as usize)
                        .min(16);
                    for i in 0..cnt {
                        if budget.expired() {
                            break;
                        }
                        let off = 4 + i * 4;
                        if off + 4 > hbuf.len() {
                            break;
                        }
                        let oh = u32::from_le_bytes([
                            hbuf[off],
                            hbuf[off + 1],
                            hbuf[off + 2],
                            hbuf[off + 3],
                        ]);
                        if let Some((MTP_RESP_OK, oinfo)) =
                            mtp_command(handle, &mut tx_id, MTP_OP_GET_OBJECT_INFO, &[oh], 512)
                        {
                            if oinfo.len() > 52 {
                                let fmt = u16::from_le_bytes([oinfo[4], oinfo[5]]);
                                let size = u32::from_le_bytes([
                                    oinfo[8], oinfo[9], oinfo[10], oinfo[11],
                                ]);
                                let mut noff = 52usize;
                                let name = read_mtp_utf16_string(&oinfo, &mut noff);
                                if !name.is_empty() {
                                    files.push(MtpFileEntry {
                                        handle: oh,
                                        name,
                                        size,
                                        is_dir: fmt == 0x3001,
                                    });
                                }
                            }
                        } else {
                            break;
                        }
                    }
                }
            }
        }
    }

    let mut st = MTP.lock();
    if st.present && st.handle == handle {
        st.model_name = model_name;
        st.storage_id = storage_id;
        st.storage_desc = storage_desc;
        st.max_capacity = max_cap;
        st.free_space = free_sp;
        st.tx_id = tx_id;
        st.files = files;
    }
}

pub fn on_device_detached(handle: u32) {
    let mut tether_detached = false;
    {
        let mut t = TETHER.lock();
        if t.present && t.handle == handle {
            t.present = false;
            t.proto = AndroidTetherProto::None;
            t.rx_queue.clear();
            tether_detached = true;
        }
    }
    if tether_detached {
        crate::zirvnet::on_android_usb_detached();
    }
    {
        let mut m = MTP.lock();
        if m.present && m.handle == handle {
            m.present = false;
            m.probed = false;
            m.files.clear();
        }
    }
}

pub fn is_mtp_present() -> bool {
    MTP.lock().present
}

pub fn mtp_list_files() -> Vec<MtpFileEntry> {
    ensure_mtp_probed();
    MTP.lock().files.clone()
}

pub fn mtp_read_file(name: &str, max_bytes: usize) -> Option<Vec<u8>> {
    ensure_mtp_probed();
    let (handle, obj_handle, mut tx_id) = {
        let st = MTP.lock();
        if !st.present {
            return None;
        }
        let f = st.files.iter().find(|e| !e.is_dir && e.name == name)?;
        (st.handle, f.handle, st.tx_id)
    };
    let cap = max_bytes.min(256 * 1024);
    let res = mtp_command(handle, &mut tx_id, MTP_OP_GET_OBJECT, &[obj_handle], cap);
    MTP.lock().tx_id = tx_id;
    match res {
        Some((MTP_RESP_OK, data)) => Some(data),
        _ => None,
    }
}

/// Human-readable status summary for ZirvShell `android status`.
pub fn status_report() -> String {
    let t = TETHER.lock();
    let m = MTP.lock();
    let mut out = String::new();
    if t.present {
        out.push_str(&format!(
            "Phone USB Internet: Connected ({}, tx={} rx={})\n",
            t.vendor_name, t.tx_packets, t.rx_packets
        ));
    } else {
        out.push_str("Phone USB Internet: Not connected (plug in your phone and enable USB Tethering)\n");
    }
    if m.present {
        out.push_str(&format!(
            "Phone Storage: Connected ({}, open /mnt/android to browse files)",
            m.model_name
        ));
    } else {
        out.push_str("Phone Storage: Not connected (plug in your phone in File Transfer mode)");
    }
    out
}

pub fn summary_line() -> String {
    let t = TETHER.lock();
    let m = MTP.lock();
    match (t.present, m.present) {
        (true, true) => format!("{} (Internet & Storage)", t.vendor_name),
        (true, false) => format!("{} (USB Internet)", t.vendor_name),
        (false, true) => format!("{} (Phone Storage)", m.model_name),
        (false, false) => String::from("No phone connected"),
    }
}
