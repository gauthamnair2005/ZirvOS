//! **Settings** — Clean, Novice-Friendly System Settings built on **ZirvSDK**.

use crate::apps::NetUiApp;
use core::fmt::Write;
use zirv_sdk::{
    ButtonKind, CursorTheme, FontStyle, IconId, Rect, ThemeMode, Tone, Ui, UiStyleSpec,
    VisualStyle, WidgetId,
};
use zirv_shell::{cstr_trim, sys, BufWriter};
use zirvos_abi::{
    AudioInfo, BtDeviceRecord, BtInfo, CpuCaps, DeviceRecord, DiskRecord,
    DisplayMode, GpuAccelFlags, GpuInfo, KeyCode, KeyEvent, NetInfo, PowerInfo, SessionInfo,
    SysInfo, WifiApRecord, WifiInfo, BT_DEV_A2DP_ACTIVE, BT_DEV_AUDIO_SHARED, BT_DEV_AUDIO_SINK,
    BT_DEV_BLE, BT_DEV_CONNECTED, BT_DEV_PAIRED,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Personalize = 0,
    Display = 1,
    Sound = 2,
    Power = 3,
    Wifi = 4,
    Bluetooth = 5,
    Network = 6,
    Devices = 7,
    Users = 8,
    About = 9,
}

pub const SETTINGS_NAV: [(IconId, &str); 10] = [
    (IconId::Launcher, "Personalize"),
    (IconId::Display, "Display"),
    (IconId::SysMon, "Sound"),
    (IconId::Power, "Power & Saver"),
    (IconId::Network, "Wi-Fi"),
    (IconId::Hardware, "Bluetooth"),
    (IconId::Network, "Network"),
    (IconId::Hardware, "Devices"),
    (IconId::Notes, "Users & System"),
    (IconId::Clock, "About"),
];

pub const UI_SCALE_OPTS: [u16; 4] = [100, 115, 125, 140];
pub const HZ_OPTS: [u32; 4] = [60, 75, 120, 144];
pub const PTR_SPEED_OPTS: [u16; 5] = [50, 75, 100, 150, 200];
pub const SAVER_DELAY_OPTS: [u32; 4] = [0, 60, 180, 300];
pub const BLANK_DELAY_OPTS: [u32; 4] = [0, 120, 300, 600];

// Stable WidgetId ranges for Settings
pub const ID_NAV_BASE: usize = 0;          // 0..=9
pub const ID_DARK_MODE: usize = 10;
pub const ID_LIGHT_MODE: usize = 11;
pub const ID_STYLE_METRO: usize = 12;
pub const ID_STYLE_GLASS: usize = 13;
pub const ID_ACCENT_BASE: usize = 20;      // 20..=25
pub const ID_RELOAD_THEME: usize = 31;
pub const ID_SCALE_BASE: usize = 32;       // 32..=35 (100%, 115%, 125%, 140%)
pub const ID_MODE_BASE: usize = 40;        // 40..=47
pub const ID_HZ_BASE: usize = 50;          // 50..=53
pub const ID_BRIGHT_SLIDER: usize = 64;    // interactive brightness slider (10..=100%)
pub const ID_VSYNC_TOGGLE: usize = 70;
pub const ID_SOUND_BASE: usize = 80;       // 82 = Mute/Unmute, 83 = Test Sound
pub const ID_VOL_SLIDER: usize = 88;       // interactive volume slider (0..=100%)
pub const ID_NET_BASE: usize = 90;         // 90..=92 (92 = SNTP Sync)
pub const ID_WALLPAPER_BASE: usize = 100;  // 100..=108
pub const ID_FONT_BASE: usize = 120;       // 120..=123
pub const ID_CURSOR_BASE: usize = 130;     // 130..=133
pub const ID_PTR_SPEED_BASE: usize = 140;  // 140..=144
pub const ID_USER_ADMIN_TOGGLE: usize = 150;
pub const ID_USER_LOCK: usize = 151;
pub const ID_OPEN_INSTALLER: usize = 152;
pub const ID_OPEN_UPDATER: usize = 153;
pub const ID_OPEN_STORE: usize = 154;

// Interactive Wi-Fi & Bluetooth Widget IDs + Scrollbars
pub const ID_WIFI_POWER: usize = 160;
pub const ID_WIFI_SCAN: usize = 161;
pub const ID_WIFI_DISCONNECT: usize = 162;
pub const ID_WIFI_FIELD_SSID: usize = 163;
pub const ID_WIFI_FIELD_PASS: usize = 164;
pub const ID_WIFI_TOGGLE_PASS: usize = 165;
pub const ID_WIFI_CONNECT: usize = 166;
pub const ID_WIFI_AP_BASE: usize = 300;    // 300..=331 (up to 32 Wi-Fi networks)
pub const ID_WIFI_SCROLL_UP: usize = 186;
pub const ID_WIFI_SCROLL_DN: usize = 187;
pub const ID_WIFI_SCROLL_TRACK: usize = 188;

pub const ID_BT_POWER: usize = 190;
pub const ID_BT_SCAN: usize = 191;
pub const ID_BT_REFRESH: usize = 192;
pub const ID_BT_CONNECT: usize = 193;
pub const ID_BT_DISCONNECT: usize = 194;
pub const ID_BT_AUDIO_CONNECT: usize = 195;
pub const ID_BT_AUDIO_SHARE: usize = 196;
pub const ID_BT_DEV_BASE: usize = 340;     // 340..=371 (up to 32 Bluetooth devices)
pub const ID_BT_SCROLL_UP: usize = 216;
pub const ID_BT_SCROLL_DN: usize = 217;
pub const ID_BT_SCROLL_TRACK: usize = 218;

pub const ID_SOUND_SINK_BASE: usize = 220; // 220..=223 (Local, BT, Share, Both)
pub const ID_ANDROID_TETHER: usize = 226;

// Power, Screensaver & Screen Blank Widget IDs
pub const ID_SAVER_MODE_BASE: usize = 230;  // 230..=234 (Off, Starfield, Aurora, Clock, Matrix)
pub const ID_SAVER_DELAY_BASE: usize = 236; // 236..=239
pub const ID_BLANK_DELAY_BASE: usize = 240; // 240..=243
pub const ID_SAVER_PREVIEW: usize = 244;
pub const ID_BLANK_NOW: usize = 245;

pub const WIFI_VISIBLE_ROWS: usize = 4;
pub const BT_VISIBLE_ROWS: usize = 4;

/// Stateful controller for Settings -> **Wi-Fi** & **Bluetooth** interactive pages.
pub struct WirelessUiState {
    pub aps: [WifiApRecord; 32],
    pub ap_count: usize,
    pub wifi_scroll: usize,
    pub selected_ap: Option<usize>,
    pub ssid_buf: [u8; 32],
    pub ssid_len: usize,
    pub pass_buf: [u8; 64],
    pub pass_len: usize,
    /// `0` = none, `1` = editing SSID, `2` = editing Password.
    pub active_field: u8,
    pub show_password: bool,
    pub wifi_msg: [u8; 96],
    pub wifi_msg_len: usize,

    pub bt_devs: [BtDeviceRecord; 32],
    pub bt_count: usize,
    pub bt_scroll: usize,
    pub selected_bt: Option<usize>,
    pub bt_msg: [u8; 96],
    pub bt_msg_len: usize,
}

impl WirelessUiState {
    pub const fn new() -> Self {
        Self {
            aps: [WifiApRecord {
                ssid: [0; 32],
                bssid: [0; 6],
                channel: 1,
                signal_pct: 0,
                security: 1,
                _pad: [0; 3],
            }; 32],
            ap_count: 0,
            wifi_scroll: 0,
            selected_ap: None,
            ssid_buf: [0; 32],
            ssid_len: 0,
            pass_buf: [0; 64],
            pass_len: 0,
            active_field: 0,
            show_password: false,
            wifi_msg: [0; 96],
            wifi_msg_len: 0,
            bt_devs: [BtDeviceRecord {
                bd_addr: [0; 6],
                rssi: -60,
                connected: 0,
                class_of_dev: 0,
                name: [0; 32],
            }; 32],
            bt_count: 0,
            bt_scroll: 0,
            selected_bt: None,
            bt_msg: [0; 96],
            bt_msg_len: 0,
        }
    }

    pub fn scroll_wifi(&mut self, delta: i32) {
        let max_off = self.ap_count.saturating_sub(WIFI_VISIBLE_ROWS);
        let cur = self.wifi_scroll as i32 + delta;
        self.wifi_scroll = cur.clamp(0, max_off as i32) as usize;
    }

    pub fn jump_wifi(&mut self, rel_y: i32, track_h: i32) {
        let max_off = self.ap_count.saturating_sub(WIFI_VISIBLE_ROWS);
        if max_off == 0 || track_h <= 1 {
            self.wifi_scroll = 0;
            return;
        }
        let frac = rel_y.clamp(0, track_h - 1) as usize;
        self.wifi_scroll = (frac * (max_off + 1) / (track_h as usize)).min(max_off);
    }

    pub fn scroll_bt(&mut self, delta: i32) {
        let max_off = self.bt_count.saturating_sub(BT_VISIBLE_ROWS);
        let cur = self.bt_scroll as i32 + delta;
        self.bt_scroll = cur.clamp(0, max_off as i32) as usize;
    }

    pub fn jump_bt(&mut self, rel_y: i32, track_h: i32) {
        let max_off = self.bt_count.saturating_sub(BT_VISIBLE_ROWS);
        if max_off == 0 || track_h <= 1 {
            self.bt_scroll = 0;
            return;
        }
        let frac = rel_y.clamp(0, track_h - 1) as usize;
        self.bt_scroll = (frac * (max_off + 1) / (track_h as usize)).min(max_off);
    }

    #[inline]
    pub fn is_typing(&self) -> bool {
        self.active_field == 1 || self.active_field == 2
    }

    pub fn set_wifi_msg(&mut self, msg: &str) {
        let b = msg.as_bytes();
        let n = b.len().min(self.wifi_msg.len());
        self.wifi_msg[..n].copy_from_slice(&b[..n]);
        self.wifi_msg_len = n;
    }

    pub fn wifi_msg_str(&self) -> &str {
        if self.wifi_msg_len == 0 {
            "Click Scan Networks or enter a network name and password to connect."
        } else {
            core::str::from_utf8(&self.wifi_msg[..self.wifi_msg_len]).unwrap_or("")
        }
    }

    pub fn set_bt_msg(&mut self, msg: &str) {
        let b = msg.as_bytes();
        let n = b.len().min(self.bt_msg.len());
        self.bt_msg[..n].copy_from_slice(&b[..n]);
        self.bt_msg_len = n;
    }

    pub fn bt_msg_str(&self) -> &str {
        if self.bt_msg_len == 0 {
            "Click Scan Devices to find nearby headphones, speakers, or accessories."
        } else {
            core::str::from_utf8(&self.bt_msg[..self.bt_msg_len]).unwrap_or("")
        }
    }

    pub fn ssid_str(&self) -> &str {
        core::str::from_utf8(&self.ssid_buf[..self.ssid_len]).unwrap_or("")
    }

    pub fn pass_str(&self) -> &str {
        core::str::from_utf8(&self.pass_buf[..self.pass_len]).unwrap_or("")
    }

    pub fn select_ap(&mut self, idx: usize) {
        if idx >= self.ap_count {
            return;
        }
        self.selected_ap = Some(idx);
        let ap = self.aps[idx];
        let name = cstr_trim(&ap.ssid);
        let nb = name.as_bytes();
        let n = nb.len().min(self.ssid_buf.len());
        self.ssid_buf.fill(0);
        self.ssid_buf[..n].copy_from_slice(&nb[..n]);
        self.ssid_len = n;
        self.active_field = if ap.security > 0 { 2 } else { 0 };
        self.set_wifi_msg(if ap.security > 0 {
            "Network selected. Enter the password below and click Connect."
        } else {
            "Open network selected. Click Connect to join."
        });
    }

    pub fn toggle_wifi_power(&mut self, tel_wifi: &mut WifiInfo) -> (&'static str, Tone) {
        let target_on = tel_wifi.radio_enabled == 0;
        match sys::wifi_set_power(target_on) {
            Ok(()) => {
                if let Ok(w) = sys::wifi_status() {
                    *tel_wifi = w;
                }
                if target_on {
                    self.set_wifi_msg("Wi-Fi is on. Click Scan Networks to find nearby networks.");
                    ("Wi-Fi turned on", Tone::Positive)
                } else {
                    self.ap_count = 0;
                    self.selected_ap = None;
                    self.set_wifi_msg("Wi-Fi is turned off.");
                    ("Wi-Fi turned off", Tone::Neutral)
                }
            }
            Err(_) => {
                self.set_wifi_msg("No Wi-Fi adapter was found on this computer.");
                ("No Wi-Fi adapter found", Tone::Caution)
            }
        }
    }

    pub fn scan_wifi(&mut self, tel_wifi: &mut WifiInfo) -> (&'static str, Tone) {
        if let Ok(w) = sys::wifi_status() {
            *tel_wifi = w;
        }
        if tel_wifi.present == 0 {
            self.ap_count = 0;
            self.selected_ap = None;
            self.set_wifi_msg("No Wi-Fi adapter was found on this computer.");
            return ("No Wi-Fi adapter found", Tone::Caution);
        }
        if tel_wifi.radio_enabled == 0 {
            self.set_wifi_msg("Turn Wi-Fi on before scanning for networks.");
            return ("Wi-Fi is turned off", Tone::Caution);
        }
        match sys::wifi_scan(&mut self.aps) {
            Ok(n) => {
                self.ap_count = n;
                self.wifi_scroll = 0;
                if let Ok(w) = sys::wifi_status() {
                    *tel_wifi = w;
                }
                if n > 0 {
                    if self.selected_ap.is_none() || self.selected_ap.unwrap_or(0) >= n {
                        self.select_ap(0);
                    }
                    self.set_wifi_msg("Scan complete. Choose a network below to connect.");
                    ("Wi-Fi scan complete", Tone::Positive)
                } else {
                    self.set_wifi_msg("No wireless networks found nearby. Move closer or try again.");
                    ("No networks found", Tone::Neutral)
                }
            }
            Err(_) => {
                self.set_wifi_msg("Could not scan for Wi-Fi networks right now.");
                ("Wi-Fi scan failed", Tone::Danger)
            }
        }
    }

    pub fn connect_wifi(&mut self, tel_wifi: &mut WifiInfo, tel_net: &mut NetInfo) -> (&'static str, Tone) {
        if self.ssid_len == 0 {
            self.active_field = 1;
            self.set_wifi_msg("Enter a Wi-Fi network name first.");
            return ("Enter network name first", Tone::Caution);
        }
        let ssid = core::str::from_utf8(&self.ssid_buf[..self.ssid_len]).unwrap_or("");
        let pass = core::str::from_utf8(&self.pass_buf[..self.pass_len]).unwrap_or("");
        let res = sys::wifi_connect(ssid, pass);
        if let Ok(w) = sys::wifi_status() {
            *tel_wifi = w;
        }
        if let Ok(n) = sys::net_info() {
            *tel_net = n;
        }
        match res {
            Ok(()) => {
                self.active_field = 0;
                self.set_wifi_msg("Connected to Wi-Fi!");
                ("Connected to Wi-Fi", Tone::Positive)
            }
            Err(zirvos_abi::status::Status::NotFound) => {
                self.set_wifi_msg("No Wi-Fi adapter was found on this computer.");
                ("No Wi-Fi adapter found", Tone::Caution)
            }
            Err(zirvos_abi::status::Status::AccessDenied) => {
                let note = cstr_trim(&tel_wifi.status_note);
                if !note.is_empty() {
                    self.set_wifi_msg(note);
                } else {
                    self.set_wifi_msg("Incorrect password. Please double-check and try again.");
                }
                ("Incorrect Wi-Fi password", Tone::Danger)
            }
            Err(_) => {
                let note = cstr_trim(&tel_wifi.status_note);
                if !note.is_empty() {
                    self.set_wifi_msg(note);
                } else {
                    self.set_wifi_msg("Could not connect to that network. Check signal and try again.");
                }
                ("Could not connect", Tone::Danger)
            }
        }
    }

    pub fn disconnect_wifi(&mut self, tel_wifi: &mut WifiInfo) -> (&'static str, Tone) {
        match sys::wifi_disconnect() {
            Ok(()) => {
                if let Ok(w) = sys::wifi_status() {
                    *tel_wifi = w;
                }
                self.set_wifi_msg("Disconnected from Wi-Fi.");
                ("Wi-Fi disconnected", Tone::Neutral)
            }
            Err(_) => {
                self.set_wifi_msg("No active Wi-Fi connection to disconnect.");
                ("Not connected", Tone::Caution)
            }
        }
    }

    pub fn toggle_bt_power(&mut self, tel_bt: &mut BtInfo) -> (&'static str, Tone) {
        let target_on = tel_bt.powered == 0;
        match sys::bt_set_power(target_on) {
            Ok(()) => {
                if let Ok(b) = sys::bt_status() {
                    *tel_bt = b;
                }
                if target_on {
                    self.set_bt_msg("Bluetooth is on. Your computer is discoverable as 'ZirvOS'.");
                    ("Bluetooth turned on", Tone::Positive)
                } else {
                    self.set_bt_msg("Bluetooth is turned off.");
                    ("Bluetooth turned off", Tone::Neutral)
                }
            }
            Err(_) => {
                self.set_bt_msg("No Bluetooth adapter was found on this computer.");
                ("No Bluetooth adapter", Tone::Caution)
            }
        }
    }

    pub fn scan_bt(&mut self, tel_bt: &mut BtInfo) -> (&'static str, Tone) {
        if let Ok(b) = sys::bt_status() {
            *tel_bt = b;
        }
        if tel_bt.present == 0 {
            self.bt_count = 0;
            self.selected_bt = None;
            self.set_bt_msg("No Bluetooth adapter was found on this computer.");
            return ("No Bluetooth adapter", Tone::Caution);
        }
        if tel_bt.powered == 0 {
            self.set_bt_msg("Turn Bluetooth on before searching for devices.");
            return ("Bluetooth is off", Tone::Caution);
        }
        match sys::bt_scan(&mut self.bt_devs) {
            Ok(n) => {
                self.bt_count = n;
                self.bt_scroll = 0;
                if let Ok(b) = sys::bt_status() {
                    *tel_bt = b;
                }
                if n > 0 {
                    if self.selected_bt.is_none() || self.selected_bt.unwrap_or(0) >= n {
                        self.selected_bt = Some(0);
                    }
                    self.set_bt_msg("Scan complete. Pick a device and click Pair & Connect.");
                    ("Bluetooth scan complete", Tone::Positive)
                } else {
                    self.set_bt_msg("No nearby devices found. Make sure pairing mode is enabled.");
                    ("No devices found", Tone::Neutral)
                }
            }
            Err(_) => {
                self.set_bt_msg("Bluetooth scan could not complete.");
                ("Bluetooth scan failed", Tone::Danger)
            }
        }
    }

    pub fn refresh_bt_status(&mut self, tel_bt: &mut BtInfo) -> (&'static str, Tone) {
        if let Ok(b) = sys::bt_status() {
            *tel_bt = b;
        }
        self.set_bt_msg(if tel_bt.present != 0 {
            "Bluetooth status updated."
        } else {
            "No Bluetooth adapter detected right now."
        });
        ("Status updated", Tone::Accent)
    }

    pub fn connect_bt_selected(&mut self, tel_bt: &mut BtInfo) -> (&'static str, Tone) {
        let Some(sel) = self.selected_bt else {
            self.set_bt_msg("Select a device from the list first.");
            return ("Select a device first", Tone::Caution);
        };
        if sel >= self.bt_count {
            return ("No device selected", Tone::Caution);
        }
        let bd = self.bt_devs[sel].bd_addr;
        let res = sys::bt_connect(bd);
        if let Ok(b) = sys::bt_status() {
            *tel_bt = b;
        }
        match res {
            Ok(()) => {
                self.bt_devs[sel].connected |= BT_DEV_CONNECTED | BT_DEV_PAIRED;
                self.set_bt_msg("Device paired and connected!");
                ("Device connected", Tone::Positive)
            }
            Err(zirvos_abi::status::Status::BadState) => {
                self.set_bt_msg("Turn Bluetooth on before connecting.");
                ("Bluetooth is off", Tone::Caution)
            }
            Err(_) => {
                self.set_bt_msg("Connection timed out. Put your device in pairing mode and retry.");
                ("Could not connect", Tone::Danger)
            }
        }
    }

    pub fn disconnect_bt_selected(&mut self, tel_bt: &mut BtInfo) -> (&'static str, Tone) {
        let Some(sel) = self.selected_bt else {
            self.set_bt_msg("Select a connected device to disconnect.");
            return ("Select a device first", Tone::Caution);
        };
        if sel >= self.bt_count {
            return ("No device selected", Tone::Caution);
        }
        let bd = self.bt_devs[sel].bd_addr;
        let res = sys::bt_disconnect(bd);
        if let Ok(b) = sys::bt_status() {
            *tel_bt = b;
        }
        match res {
            Ok(()) => {
                self.bt_devs[sel].connected &=
                    !(BT_DEV_CONNECTED | BT_DEV_A2DP_ACTIVE | BT_DEV_AUDIO_SHARED);
                self.set_bt_msg("Device disconnected.");
                ("Device disconnected", Tone::Neutral)
            }
            Err(_) => {
                self.set_bt_msg("Could not disconnect device.");
                ("Disconnect failed", Tone::Caution)
            }
        }
    }

    pub fn connect_bt_audio_selected(&mut self, tel_bt: &mut BtInfo) -> (&'static str, Tone) {
        let Some(sel) = self.selected_bt else {
            self.set_bt_msg("Select headphones or a speaker first.");
            return ("Select an audio device", Tone::Caution);
        };
        if sel >= self.bt_count {
            return ("No device selected", Tone::Caution);
        }
        let bd = self.bt_devs[sel].bd_addr;
        let res = sys::bt_connect_audio(bd);
        if let Ok(b) = sys::bt_status() {
            *tel_bt = b;
        }
        match res {
            Ok(()) => {
                self.bt_devs[sel].connected |=
                    BT_DEV_CONNECTED | BT_DEV_PAIRED | BT_DEV_AUDIO_SINK | BT_DEV_A2DP_ACTIVE;
                self.set_bt_msg("Wireless audio connected! Sound will play through this device.");
                ("Bluetooth audio connected", Tone::Positive)
            }
            Err(zirvos_abi::status::Status::BadState) => {
                self.set_bt_msg("Turn Bluetooth on before connecting audio.");
                ("Bluetooth is off", Tone::Caution)
            }
            Err(_) => {
                self.set_bt_msg("Audio connection timed out. Put your headphones in pairing mode.");
                ("Audio connect failed", Tone::Danger)
            }
        }
    }

    pub fn toggle_bt_audio_share(&mut self) -> (&'static str, Tone) {
        let cur_on = sys::bt_audio_share(2).map(|(on, _)| on).unwrap_or(false);
        let next = if cur_on { 0 } else { 1 };
        match sys::bt_audio_share(next) {
            Ok((on, _sinks)) => {
                if on {
                    self.set_bt_msg("Audio Sharing ON: listen on up to 2 headphones or speakers at once!");
                    ("Audio Sharing ON", Tone::Positive)
                } else {
                    self.set_bt_msg("Audio Sharing OFF (single wireless audio output).");
                    ("Audio Sharing OFF", Tone::Neutral)
                }
            }
            Err(_) => ("Audio Sharing unavailable", Tone::Caution),
        }
    }

    pub fn paste_text(&mut self, txt: &str) -> bool {
        if !self.is_typing() {
            return false;
        }
        let mut changed = false;
        for &b in txt.as_bytes() {
            if !(0x20..=0x7E).contains(&b) {
                continue;
            }
            if self.active_field == 1 && self.ssid_len < self.ssid_buf.len() {
                self.ssid_buf[self.ssid_len] = b;
                self.ssid_len += 1;
                changed = true;
            } else if self.active_field == 2 && self.pass_len < self.pass_buf.len() {
                self.pass_buf[self.pass_len] = b;
                self.pass_len += 1;
                changed = true;
            }
        }
        changed
    }

    /// Handle keyboard typing when focused in Settings -> Wi-Fi SSID / Password fields.
    pub fn handle_key(
        &mut self,
        ev: KeyEvent,
        tel_wifi: &mut WifiInfo,
        tel_net: &mut NetInfo,
    ) -> (bool, Option<(&'static str, Tone)>) {
        if !self.is_typing() {
            return (false, None);
        }
        match ev.code {
            KeyCode::Escape => {
                self.active_field = 0;
                (true, None)
            }
            KeyCode::Tab => {
                self.active_field = if self.active_field == 1 { 2 } else { 1 };
                (true, None)
            }
            KeyCode::Enter => {
                let toast = self.connect_wifi(tel_wifi, tel_net);
                (true, Some(toast))
            }
            KeyCode::Backspace => {
                if self.active_field == 1 && self.ssid_len > 0 {
                    self.ssid_len -= 1;
                    return (true, None);
                }
                if self.active_field == 2 && self.pass_len > 0 {
                    self.pass_len -= 1;
                    return (true, None);
                }
                (false, None)
            }
            KeyCode::Char
                if (ev.modifiers & (KeyEvent::MOD_CTRL | KeyEvent::MOD_ALT | KeyEvent::MOD_SUPER)) == 0 =>
            {
                let b = ev.ascii;
                if (0x20..=0x7E).contains(&b) {
                    if self.active_field == 1 && self.ssid_len < self.ssid_buf.len() {
                        self.ssid_buf[self.ssid_len] = b;
                        self.ssid_len += 1;
                        return (true, None);
                    }
                    if self.active_field == 2 && self.pass_len < self.pass_buf.len() {
                        self.pass_buf[self.pass_len] = b;
                        self.pass_len += 1;
                        return (true, None);
                    }
                }
                (false, None)
            }
            _ => (false, None),
        }
    }
}

/// Human-friendly Bluetooth device category derived from Major Class of Device (`CoD[12:8]`).
fn bt_device_class_label(cod: u32, flags: u8) -> &'static str {
    if (flags & BT_DEV_BLE) != 0 {
        return "Accessory";
    }
    match (cod >> 8) & 0x1F {
        0x01 => "Computer",
        0x02 => "Phone",
        0x03 => "Network",
        0x04 => "Audio",
        0x05 => {
            let minor = (cod >> 6) & 0x03;
            match minor {
                1 => "Keyboard",
                2 => "Mouse",
                3 => "Keyboard & Mouse",
                _ => "Accessory",
            }
        }
        0x06 => "Printer",
        0x07 => "Wearable",
        _ => "Device",
    }
}

fn bt_signal_label(rssi: i8) -> &'static str {
    if rssi >= -60 {
        "Strong"
    } else if rssi >= -75 {
        "Good"
    } else {
        "Fair"
    }
}

/// Read-only snapshot passed into `view_settings` so Settings stays purely declarative.
pub struct SettingsViewData<'a> {
    pub tab: SettingsTab,
    pub theme_mode: ThemeMode,
    pub accent_idx: usize,
    pub wallpaper_idx: usize,
    pub font_style: FontStyle,
    pub cursor_theme: CursorTheme,
    pub pointer_speed_pct: u16,
    pub saver_mode: u8,
    pub saver_delay_sec: u32,
    pub blank_delay_sec: u32,
    pub style: UiStyleSpec,
    pub sys: &'a SysInfo,
    pub gpu: &'a GpuInfo,
    pub caps: &'a CpuCaps,
    pub audio: &'a AudioInfo,
    pub net: &'a NetInfo,
    pub wifi: &'a WifiInfo,
    pub bt: &'a BtInfo,
    pub power: &'a PowerInfo,
    pub session: &'a SessionInfo,
    pub net_ui: &'a NetUiApp,
    pub wireless: &'a WirelessUiState,
    pub modes: &'a [DisplayMode],
    pub mode_count: usize,
    pub disks: &'a [DiskRecord],
    pub disk_count: usize,
    #[allow(dead_code)]
    pub devices: &'a [DeviceRecord],
    #[allow(dead_code)]
    pub device_count: usize,
    pub is_installed: bool,
}

pub fn hit_test_settings(
    data: &SettingsViewData,
    rect: Rect,
    px: i32,
    py: i32,
) -> Option<WidgetId> {
    Ui::hit_test(&data.style, rect, px, py, |ui| view_settings(data, ui))
}

pub fn find_settings_rect(
    data: &SettingsViewData,
    rect: Rect,
    target: WidgetId,
) -> Option<Rect> {
    Ui::find_rect(&data.style, rect, target, |ui| view_settings(data, ui))
}

pub fn view_settings(data: &SettingsViewData, ui: &mut Ui) {
    let h = ui.remaining_height().max(340);
    let nav_w = ui.style().scaled(174).clamp(174, 228);
    ui.split_fixed_left(
        nav_w,
        h,
        |left| {
            left.sidebar_nav(&SETTINGS_NAV, data.tab as usize, ID_NAV_BASE);
        },
        |right| match data.tab {
            SettingsTab::Personalize => view_personalize(data, right),
            SettingsTab::Display => view_display(data, right),
            SettingsTab::Sound => view_sound(data, right),
            SettingsTab::Power => view_power(data, right),
            SettingsTab::Wifi => view_wifi(data, right),
            SettingsTab::Bluetooth => view_bluetooth(data, right),
            SettingsTab::Network => view_network(data, right),
            SettingsTab::Devices => view_devices(data, right),
            SettingsTab::Users => view_users(data, right),
            SettingsTab::About => view_about(data, right),
        },
    );
}

fn view_personalize(data: &SettingsViewData, ui: &mut Ui) {
    ui.page_header(
        "Personalize",
        "Style, theme, scaling, wallpaper, accent, font, and cursor.",
    );

    let is_dark = data.theme_mode == ThemeMode::Dark;
    let is_metro = data.style.visual_style == VisualStyle::ModernMetro;
    let row_h = (ui.style().eff_button_h() + 2).clamp(34, 42);
    ui.split_h(
        56,
        row_h,
        |l| {
            l.chip_grid(
                &[
                    (WidgetId(ID_STYLE_METRO), "Modern Metro", is_metro),
                    (WidgetId(ID_STYLE_GLASS), "Crystal Glass", !is_metro),
                ],
                2,
                Tone::Accent,
            );
        },
        |r| {
            r.chip_grid(
                &[
                    (WidgetId(ID_LIGHT_MODE), "Light", !is_dark),
                    (WidgetId(ID_DARK_MODE), "Dark", is_dark),
                ],
                2,
                Tone::Accent,
            );
        },
    );

    let cur_scale = data.style.ui_scale_pct;
    ui.split_h(
        76,
        row_h,
        |l| {
            l.chip_grid(
                &[
                    (WidgetId(ID_SCALE_BASE), "100%", cur_scale == 100),
                    (WidgetId(ID_SCALE_BASE + 1), "115%", cur_scale == 115),
                    (WidgetId(ID_SCALE_BASE + 2), "125%", cur_scale == 125),
                    (WidgetId(ID_SCALE_BASE + 3), "140%", cur_scale == 140),
                ],
                4,
                Tone::Positive,
            );
        },
        |r| {
            r.button_row_h(
                (row_h - 4).max(30),
                &[(WidgetId(ID_RELOAD_THEME), "Reload", ButtonKind::Secondary, false)],
            );
        },
    );

    ui.section_title("Wallpaper", Tone::Secondary);
    ui.wallpaper_grid(ID_WALLPAPER_BASE, data.wallpaper_idx, 3);

    ui.section_title("Accent Color", Tone::Secondary);
    ui.accent_swatch_grid(ID_ACCENT_BASE, data.accent_idx, 3);

    ui.section_title("Font & Cursor Style", Tone::Secondary);
    let font_chips = [
        (WidgetId(ID_FONT_BASE), "Inter Sans", data.font_style == FontStyle::UiSans),
        (WidgetId(ID_FONT_BASE + 1), "Mono Code", data.font_style == FontStyle::MonoCode),
        (WidgetId(ID_FONT_BASE + 2), "Compact", data.font_style == FontStyle::SharpCompact),
        (WidgetId(ID_FONT_BASE + 3), "Large", data.font_style == FontStyle::LargeReadable),
    ];
    ui.chip_grid(&font_chips, 4, Tone::Accent);

    let cur_chips = [
        (WidgetId(ID_CURSOR_BASE), "Crystal", data.cursor_theme == CursorTheme::CrystalLight),
        (WidgetId(ID_CURSOR_BASE + 1), "Obsidian", data.cursor_theme == CursorTheme::ObsidianDark),
        (WidgetId(ID_CURSOR_BASE + 2), "Sapphire", data.cursor_theme == CursorTheme::SapphireGlass),
        (WidgetId(ID_CURSOR_BASE + 3), "Large XL", data.cursor_theme == CursorTheme::HighContrastLarge),
    ];
    ui.chip_grid(&cur_chips, 4, Tone::Positive);
}

fn view_display(data: &SettingsViewData, ui: &mut Ui) {
    let g = data.gpu;
    let c = data.caps;
    let mon = cstr_trim(&c.monitor_name);
    let mon_name = if mon.is_empty() { "Built-in Display" } else { mon };
    let mut sub = [0u8; 96];
    let mut sw = BufWriter::new(&mut sub);
    let _ = write!(
        sw,
        "{}  |  {} x {} @ {} Hz  |  Scale {}%",
        mon_name, g.width, g.height, g.refresh_hz, data.style.ui_scale_pct
    );
    ui.page_header("Display", core::str::from_utf8(sw.as_bytes()).unwrap_or(""));

    ui.section_title("Screen Resolution", Tone::Secondary);
    let mut m_bufs = [[0u8; 16]; 6];
    let mut m_lens = [0usize; 6];
    let cnt = data.mode_count.min(6);
    for i in 0..cnt {
        let m = data.modes[i];
        let mut bw = BufWriter::new(&mut m_bufs[i]);
        let _ = write!(bw, "{} x {}", m.width, m.height);
        m_lens[i] = bw.as_bytes().len();
    }
    let mut chips: [(WidgetId, &str, bool); 6] = [(WidgetId(0), "", false); 6];
    for i in 0..cnt {
        let m = data.modes[i];
        let s = core::str::from_utf8(&m_bufs[i][..m_lens[i]]).unwrap_or("");
        chips[i] = (WidgetId(ID_MODE_BASE + i), s, m.width == g.width && m.height == g.height);
    }
    if cnt > 0 {
        ui.chip_grid(&chips[..cnt], 3, Tone::Accent);
    }

    ui.section_title("Refresh Rate & UI Scaling", Tone::Secondary);
    ui.split_h(
        50,
        34,
        |l| {
            let hz_chips = [
                (WidgetId(ID_HZ_BASE), "60 Hz", g.refresh_hz == 60),
                (WidgetId(ID_HZ_BASE + 1), "75 Hz", g.refresh_hz == 75),
                (WidgetId(ID_HZ_BASE + 2), "120 Hz", g.refresh_hz == 120),
                (WidgetId(ID_HZ_BASE + 3), "144 Hz", g.refresh_hz == 144),
            ];
            l.chip_grid(&hz_chips, 4, Tone::Accent);
        },
        |r| {
            let sc = data.style.ui_scale_pct;
            let sc_chips = [
                (WidgetId(ID_SCALE_BASE), "100%", sc == 100),
                (WidgetId(ID_SCALE_BASE + 1), "115%", sc == 115),
                (WidgetId(ID_SCALE_BASE + 2), "125%", sc == 125),
                (WidgetId(ID_SCALE_BASE + 3), "140%", sc == 140),
            ];
            r.chip_grid(&sc_chips, 4, Tone::Positive);
        },
    );

    let mut br_b = [0u8; 16];
    let mut br_w = BufWriter::new(&mut br_b);
    let _ = write!(br_w, "{}%", g.brightness_pct);
    ui.slider(
        WidgetId(ID_BRIGHT_SLIDER),
        "Screen Brightness",
        core::str::from_utf8(br_w.as_bytes()).unwrap_or("100%"),
        (g.brightness_pct as u32).clamp(10, 100),
        Tone::Positive,
    );

    let vs_on = g.vsync_enabled != 0;
    ui.split_h(
        58,
        38,
        |l| {
            l.toggle_button(
                WidgetId(ID_VSYNC_TOGGLE),
                if vs_on { "Smooth Motion (VSync)" } else { "Smooth Motion" },
                vs_on,
                l.width(),
            );
        },
        |r| {
            r.button_row_h(
                36,
                &[(WidgetId(ID_BLANK_NOW), "Blank Screen Now", ButtonKind::Secondary, false)],
            );
        },
    );

    ui.card_fill(|card| {
        card.section_title("Display & Graphics Hardware", Tone::Accent);
        let max_hz = c.edid_max_hz.max(g.refresh_hz as u16);
        let mut eb = [0u8; 80];
        let mut ew = BufWriter::new(&mut eb);
        if c.edid_width_mm > 0 && c.edid_height_mm > 0 {
            let _ = write!(
                ew,
                "{} (up to {} Hz, {}x{} mm)",
                mon_name, max_hz, c.edid_width_mm, c.edid_height_mm
            );
        } else {
            let _ = write!(ew, "{} (up to {} Hz)", mon_name, max_hz);
        }
        card.key_value("Monitor:", core::str::from_utf8(ew.as_bytes()).unwrap_or(mon_name), Tone::Accent);

        let gpu_name = cstr_trim(&g.adapter_name);
        card.key_value(
            "Graphics:",
            if gpu_name.is_empty() { "Standard Display Adapter" } else { gpu_name },
            Tone::Neutral,
        );

        let mut fb = [0u8; 96];
        let mut fw = BufWriter::new(&mut fb);
        let f = g.accel_flags;
        let has_edp = (f & GpuAccelFlags::INTEL_EDP_VBLANK) != 0;
        let has_pwm = (f & GpuAccelFlags::HW_PWM_BACKLIGHT) != 0;
        let has_dgpu = (f & GpuAccelFlags::DISCRETE_GPU) != 0;
        let has_blt = (f & GpuAccelFlags::INTEL_HW_BLITTER) != 0;
        let has_wc = (f & GpuAccelFlags::PAT_WC) != 0 || g.pat_wc_enabled != 0;
        let has_virtio = (f & (GpuAccelFlags::VIRTIO_2D_DMA | GpuAccelFlags::VIRGL_3D_HW)) != 0;
        if has_edp || has_pwm || has_blt {
            let _ = write!(
                fw,
                "Intel iGPU Accelerated ({}{}{}{})",
                if has_edp { "eDP VBlank" } else { "Display Pipe" },
                if has_pwm { " + PWM" } else { "" },
                if has_blt { " + Engine" } else { "" },
                if has_wc { " + PAT-WC" } else { "" },
            );
        } else if has_dgpu {
            let _ = write!(
                fw,
                "Discrete GPU Accelerated ({})",
                if has_wc { "PAT-WC + SIMD" } else { "Hardware Pipeline" }
            );
        } else if has_virtio {
            let _ = write!(
                fw,
                "VirtIO-GPU Hardware Accelerated ({})",
                if (f & GpuAccelFlags::VIRGL_3D_HW) != 0 { "VirGL 3D" } else { "2D DMA" }
            );
        } else if has_wc {
            let _ = write!(fw, "GPU PAT-WC + SSE2 SIMD Accelerated");
        } else {
            let _ = write!(fw, "SSE2 SIMD Hardware-Accelerated Pipeline");
        }
        card.key_value(
            "Rendering:",
            core::str::from_utf8(fw.as_bytes()).unwrap_or("Hardware Accelerated"),
            Tone::Positive,
        );
        card.key_value(
            "Anti-Aliasing:",
            "Always On (8x8 MSAA / SDF / FXAA, GPU + SIMD)",
            Tone::Positive,
        );
    });
}

fn view_sound(data: &SettingsViewData, ui: &mut Ui) {
    let a = data.audio;
    let present = a.present != 0;
    let muted = a.muted != 0;

    ui.page_header("Sound", "Slide to adjust volume and choose where sound plays.");

    ui.status_banner(
        if present { "Built-in Audio" } else { "No audio output found" },
        if !present {
            "Connect speakers, headphones, or Bluetooth audio to hear sound."
        } else if muted {
            "Sound is currently muted."
        } else {
            "Audio is ready. Drag the slider below or use your keyboard volume keys."
        },
        if present && !muted { Tone::Positive } else { Tone::Muted },
    );

    let mut vb = [0u8; 16];
    let mut vw = BufWriter::new(&mut vb);
    if muted {
        let _ = write!(vw, "Muted");
    } else {
        let _ = write!(vw, "{}%", a.volume_pct);
    }
    ui.slider(
        WidgetId(ID_VOL_SLIDER),
        "Master Volume",
        core::str::from_utf8(vw.as_bytes()).unwrap_or("75%"),
        if muted { 0 } else { a.volume_pct as u32 },
        if muted { Tone::Muted } else { Tone::Accent },
    );

    ui.button_row(&[
        (WidgetId(ID_SOUND_BASE + 2), if muted { "Unmute Audio" } else { "Mute Audio" }, ButtonKind::Secondary, muted),
        (WidgetId(ID_SOUND_BASE + 3), "Play Test Chime", ButtonKind::Primary, false),
    ]);

    let (sink_mode, bt_sinks, bt_share) = sys::audio_get_sink().unwrap_or((0, 0, false));
    ui.section_title("Play Sound Through", Tone::Secondary);
    let sink_chips = [
        (WidgetId(ID_SOUND_SINK_BASE), "Speakers", sink_mode == 0),
        (WidgetId(ID_SOUND_SINK_BASE + 1), "Bluetooth", sink_mode == 1),
        (WidgetId(ID_SOUND_SINK_BASE + 2), "Share (2x)", sink_mode == 2),
        (WidgetId(ID_SOUND_SINK_BASE + 3), "Speakers+BT", sink_mode == 3),
    ];
    ui.chip_grid(&sink_chips, 4, Tone::Positive);

    ui.card_fill(|c| {
        c.section_title("Audio Output Summary", Tone::Accent);
        let active_target = match sink_mode {
            1 => "Bluetooth Headphones / Speaker",
            2 => "Bluetooth Audio Sharing (Up to 2 devices)",
            3 => "Built-in Speakers + Bluetooth",
            _ => "Built-in Speakers / Headphones",
        };
        c.key_value("Active Output:", active_target, Tone::Neutral);
        let mut sb = [0u8; 48];
        let mut sw = BufWriter::new(&mut sb);
        let _ = write!(
            sw,
            "{} connected  |  Sharing: {}",
            bt_sinks,
            if bt_share { "On" } else { "Off" }
        );
        c.key_value("Wireless Audio:", core::str::from_utf8(sw.as_bytes()).unwrap_or("-"), Tone::Secondary);
        c.text(
            "Pair wireless earphones or speakers in the Bluetooth tab to stream sound.",
            Tone::Muted,
        );
    });
}

fn view_power(data: &SettingsViewData, ui: &mut Ui) {
    let p = data.power;
    let is_laptop = p.form_factor == 2 || p.battery_present != 0;
    let chassis = cstr_trim(&p.chassis_label);
    let chassis_str = if chassis.is_empty() {
        if is_laptop { "Laptop PC" } else { "Desktop PC" }
    } else {
        chassis
    };

    ui.page_header(
        "Power, Battery & Screensaver",
        "ACPI power status, battery health, screen blanking, and animated screensavers.",
    );

    // Primary Power / Battery Status Banner (vivid Danger banner on low battery!)
    if p.critical_low != 0 {
        let mut tb = [0u8; 72];
        let mut tw = BufWriter::new(&mut tb);
        let _ = write!(tw, "Low Battery Warning | {}% Remaining!", p.percent);
        ui.status_banner(
            core::str::from_utf8(tw.as_bytes()).unwrap_or("Low Battery Warning!"),
            "Plug in your AC power adapter soon to avoid sudden shutdown.",
            Tone::Danger,
        );
    } else if is_laptop && p.battery_present != 0 {
        let mut tb = [0u8; 72];
        let mut tw = BufWriter::new(&mut tb);
        let state = if p.charging != 0 {
            "Charging"
        } else if p.ac_online != 0 {
            "Plugged In"
        } else {
            "On Battery"
        };
        let _ = write!(tw, "{}  |  {}% ({})", chassis_str, p.percent, state);
        let mut db = [0u8; 88];
        let mut dw = BufWriter::new(&mut db);
        if p.estimated_mins > 0 {
            let _ = write!(
                dw,
                "Estimated {}h {}m  |  ACPI {}.0 Power Management Active",
                p.estimated_mins / 60,
                p.estimated_mins % 60,
                p.acpi_rev.max(1)
            );
        } else {
            let _ = write!(dw, "ACPI {}.0 Embedded Controller battery telemetry active.", p.acpi_rev.max(1));
        }
        ui.status_banner(
            core::str::from_utf8(tw.as_bytes()).unwrap_or("Laptop Battery"),
            core::str::from_utf8(dw.as_bytes()).unwrap_or(""),
            if p.charging != 0 || p.percent >= 35 { Tone::Positive } else { Tone::Caution },
        );
    } else {
        let mut tb = [0u8; 64];
        let mut tw = BufWriter::new(&mut tb);
        let _ = write!(tw, "{}  |  AC Mains Power", chassis_str);
        let mut db = [0u8; 88];
        let mut dw = BufWriter::new(&mut db);
        let _ = write!(
            dw,
            "ACPI {}.0 Active  |  Hardware S5 Shutdown: {}",
            p.acpi_rev.max(1),
            if p.s5_ready != 0 { "Ready" } else { "Fallback" }
        );
        ui.status_banner(
            core::str::from_utf8(tw.as_bytes()).unwrap_or("Desktop PC | AC Power"),
            core::str::from_utf8(dw.as_bytes()).unwrap_or(""),
            Tone::Positive,
        );
    }

    // Battery Meter & ACPI Details Card
    ui.card(116, |c| {
        if is_laptop && p.battery_present != 0 {
            let mut pb = [0u8; 16];
            let mut pw = BufWriter::new(&mut pb);
            let _ = write!(pw, "{}%", p.percent);
            let bar_tone = if p.critical_low != 0 {
                Tone::Danger
            } else if p.charging != 0 || p.percent >= 35 {
                Tone::Positive
            } else {
                Tone::Caution
            };
            c.progress("Battery Charge Level", core::str::from_utf8(pw.as_bytes()).unwrap_or(""), p.percent as u32, bar_tone);
            let mut mb = [0u8; 72];
            let mut mw = BufWriter::new(&mut mb);
            if p.voltage_mv > 0 {
                let _ = write!(mw, "{}.{} V  |  Rate {} mW", p.voltage_mv / 1000, (p.voltage_mv % 1000) / 100, p.rate_mw);
            } else {
                let _ = write!(mw, "{}", cstr_trim(&p.battery_model));
            }
            c.key_value("Battery Details:", core::str::from_utf8(mw.as_bytes()).unwrap_or("ACPI Battery"), Tone::Secondary);
        } else {
            c.section_title("Computer & ACPI Power Profile", Tone::Accent);
            c.key_value("Form Factor:", chassis_str, Tone::Neutral);
            c.key_value("Power Source:", "External AC Power (No Internal Battery)", Tone::Positive);
            c.key_value(
                "ACPI Control:",
                if p.s5_ready != 0 { "FADT S5 Soft-Off + Sleep Ready" } else { "Standard Firmware Power" },
                Tone::Secondary,
            );
        }
    });

    // Screensaver & Screen Blank Controls
    ui.card_fill(|c| {
        c.section_title("Animated Screensaver", Tone::Accent);
        let saver_modes = [
            (WidgetId(ID_SAVER_MODE_BASE), "Off", data.saver_mode == 0),
            (WidgetId(ID_SAVER_MODE_BASE + 1), "Starfield", data.saver_mode == 1),
            (WidgetId(ID_SAVER_MODE_BASE + 2), "Aurora", data.saver_mode == 2),
            (WidgetId(ID_SAVER_MODE_BASE + 3), "Clock", data.saver_mode == 3),
            (WidgetId(ID_SAVER_MODE_BASE + 4), "Matrix", data.saver_mode == 4),
        ];
        c.chip_grid(&saver_modes, 5, Tone::Accent);

        c.section_title("Screensaver Wait", Tone::Secondary);
        let sd = data.saver_delay_sec;
        let sd_chips = [
            (WidgetId(ID_SAVER_DELAY_BASE), "Off", sd == 0),
            (WidgetId(ID_SAVER_DELAY_BASE + 1), "1 min", sd == 60),
            (WidgetId(ID_SAVER_DELAY_BASE + 2), "3 min", sd == 180),
            (WidgetId(ID_SAVER_DELAY_BASE + 3), "5 min", sd == 300),
        ];
        c.chip_grid(&sd_chips, 4, Tone::Accent);

        c.section_title("Blank Screen After", Tone::Secondary);
        let bd = data.blank_delay_sec;
        let bd_chips = [
            (WidgetId(ID_BLANK_DELAY_BASE), "Never", bd == 0),
            (WidgetId(ID_BLANK_DELAY_BASE + 1), "2 min", bd == 120),
            (WidgetId(ID_BLANK_DELAY_BASE + 2), "5 min", bd == 300),
            (WidgetId(ID_BLANK_DELAY_BASE + 3), "10 min", bd == 600),
        ];
        c.chip_grid(&bd_chips, 4, Tone::Positive);

        c.button_row_h(
            32,
            &[
                (WidgetId(ID_SAVER_PREVIEW), "Preview Screensaver", ButtonKind::Primary, false),
                (WidgetId(ID_BLANK_NOW), "Blank Screen Now", ButtonKind::Secondary, false),
            ],
        );
    });
}

fn view_wifi(data: &SettingsViewData, ui: &mut Ui) {
    let w = data.wifi;
    let ws = data.wireless;
    let present = w.present != 0;
    let radio_on = present && w.radio_enabled != 0;
    let connected = radio_on && w.associated != 0;

    ui.page_header(
        "Wi-Fi",
        "Connect to nearby wireless networks.",
    );

    let mut title_b = [0u8; 64];
    let mut title_w = BufWriter::new(&mut title_b);
    if connected {
        let _ = write!(title_w, "Connected to {} ({}%)", cstr_trim(&w.ssid), w.signal_pct);
    } else if radio_on {
        let _ = write!(title_w, "Wi-Fi is On");
    } else if present {
        let _ = write!(title_w, "Wi-Fi is Off");
    } else {
        let _ = write!(title_w, "No Wi-Fi Adapter Found");
    }

    let detail = if connected {
        "Wireless internet connection is active."
    } else if radio_on {
        "Click Scan Networks to find available wireless networks."
    } else if present {
        "Turn Wi-Fi on to see and join wireless networks."
    } else {
        "This computer does not have an active Wi-Fi adapter."
    };
    ui.status_banner(
        core::str::from_utf8(title_w.as_bytes()).unwrap_or("Wi-Fi"),
        detail,
        if connected {
            Tone::Positive
        } else if radio_on {
            Tone::Accent
        } else {
            Tone::Muted
        },
    );

    ui.split_h(
        48,
        38,
        |l| {
            l.toggle_button(WidgetId(ID_WIFI_POWER), "Wi-Fi Radio", radio_on, l.width());
        },
        |r| {
            r.button_row_h(
                36,
                &[
                    (WidgetId(ID_WIFI_SCAN), "Scan Networks", ButtonKind::Primary, false),
                    (
                        WidgetId(ID_WIFI_DISCONNECT),
                        "Disconnect",
                        if connected { ButtonKind::Danger } else { ButtonKind::Subtle },
                        false,
                    ),
                ],
            );
        },
    );

    ui.card(172, |c| {
        let mut ahdr = [0u8; 56];
        let mut ahw = BufWriter::new(&mut ahdr);
        if ws.ap_count > 0 {
            let _ = write!(ahw, "Available Networks ({} found)", ws.ap_count);
        } else {
            let _ = write!(ahw, "Available Networks");
        }
        c.section_title(core::str::from_utf8(ahw.as_bytes()).unwrap_or("Available Networks"), Tone::Accent);
        if ws.ap_count > 0 {
            c.scroll_list(
                WIFI_VISIBLE_ROWS,
                ws.ap_count,
                ws.wifi_scroll,
                WidgetId(ID_WIFI_SCROLL_UP),
                WidgetId(ID_WIFI_SCROLL_DN),
                WidgetId(ID_WIFI_SCROLL_TRACK),
                |list, i| {
                    let ap = &ws.aps[i];
                    let ap_name = cstr_trim(&ap.ssid);
                    let is_cur = connected && ap_name == cstr_trim(&w.ssid);
                    let sec = if ap.security == 0 { "Open" } else { "Secured" };
                    let mut rb = [0u8; 32];
                    let mut rw = BufWriter::new(&mut rb);
                    if is_cur {
                        let _ = write!(rw, "Connected  {}%", ap.signal_pct);
                    } else {
                        let _ = write!(rw, "{}  {}%", sec, ap.signal_pct);
                    }
                    list.list_row(
                        WidgetId(ID_WIFI_AP_BASE + i),
                        ap_name,
                        core::str::from_utf8(rw.as_bytes()).unwrap_or(""),
                        ws.selected_ap == Some(i) || is_cur,
                    );
                },
            );
        } else {
            c.text(
                if present {
                    "No networks listed yet. Click 'Scan Networks' to search nearby."
                } else {
                    "No Wi-Fi hardware detected on this computer."
                },
                Tone::Muted,
            );
            c.text(
                "You can also type a network name and password below to join.",
                Tone::Secondary,
            );
        }
    });

    ui.card_fill(|c| {
        c.section_title("Join a Network", Tone::Secondary);

        c.input_field(
            WidgetId(ID_WIFI_FIELD_SSID),
            "Network Name",
            ws.ssid_str(),
            "Select a network or click to type...",
            ws.active_field == 1,
        );

        let mut pb = [0u8; 64];
        let mut pw = BufWriter::new(&mut pb);
        if ws.show_password {
            let _ = write!(pw, "{}", ws.pass_str());
        } else {
            for _ in 0..ws.pass_len.min(32) {
                let _ = write!(pw, "*");
            }
        }
        c.input_field(
            WidgetId(ID_WIFI_FIELD_PASS),
            "Password",
            core::str::from_utf8(pw.as_bytes()).unwrap_or(""),
            "Enter Wi-Fi password...",
            ws.active_field == 2,
        );

        c.button_row_h(
            32,
            &[
                (
                    WidgetId(ID_WIFI_TOGGLE_PASS),
                    if ws.show_password { "Hide Password" } else { "Show Password" },
                    ButtonKind::Secondary,
                    false,
                ),
                (WidgetId(ID_WIFI_CONNECT), "Connect", ButtonKind::Positive, false),
            ],
        );
        c.text(ws.wifi_msg_str(), Tone::Muted);
    });
}

fn view_bluetooth(data: &SettingsViewData, ui: &mut Ui) {
    let b = data.bt;
    let ws = data.wireless;
    let present = b.present != 0;
    let powered = present && b.powered != 0;

    ui.page_header(
        "Bluetooth",
        "Connect wireless headphones, speakers, mice, and phones.",
    );

    let title = if powered {
        "Bluetooth is On"
    } else if present {
        "Bluetooth is Off"
    } else {
        "No Bluetooth Adapter Found"
    };

    let mut det_b = [0u8; 88];
    let mut det_w = BufWriter::new(&mut det_b);
    if powered {
        let _ = write!(
            det_w,
            "Discoverable as 'ZirvOS'  |  {} paired device(s)",
            b.paired_count
        );
    } else if present {
        let _ = write!(det_w, "Turn Bluetooth on to pair nearby wireless devices.");
    } else {
        let _ = write!(det_w, "Connect a Bluetooth adapter to pair wireless devices.");
    }
    ui.status_banner(
        title,
        core::str::from_utf8(det_w.as_bytes()).unwrap_or(""),
        if powered {
            Tone::Positive
        } else if present {
            Tone::Caution
        } else {
            Tone::Muted
        },
    );

    let (share_on, a2dp_sinks) = sys::bt_audio_share(2).unwrap_or((false, 0));
    ui.split_h(
        42,
        38,
        |l| {
            l.toggle_button(WidgetId(ID_BT_POWER), "Bluetooth", powered, l.width());
        },
        |r| {
            r.button_row_h(
                36,
                &[
                    (WidgetId(ID_BT_SCAN), "Scan Devices", ButtonKind::Primary, false),
                    (
                        WidgetId(ID_BT_AUDIO_SHARE),
                        if share_on { "Share: On" } else { "Audio Share" },
                        ButtonKind::Secondary,
                        share_on,
                    ),
                    (WidgetId(ID_BT_REFRESH), "Refresh", ButtonKind::Subtle, false),
                ],
            );
        },
    );

    ui.card(182, |c| {
        let mut shdr = [0u8; 64];
        let mut shw = BufWriter::new(&mut shdr);
        if a2dp_sinks > 0 {
            let _ = write!(shw, "Nearby Devices ({} found, {} audio active)", ws.bt_count, a2dp_sinks);
        } else if ws.bt_count > 0 {
            let _ = write!(shw, "Nearby Devices ({} found)", ws.bt_count);
        } else {
            let _ = write!(shw, "Nearby Devices");
        }
        c.section_title(core::str::from_utf8(shw.as_bytes()).unwrap_or("Nearby Devices"), Tone::Accent);
        if ws.bt_count > 0 {
            c.scroll_list(
                BT_VISIBLE_ROWS,
                ws.bt_count,
                ws.bt_scroll,
                WidgetId(ID_BT_SCROLL_UP),
                WidgetId(ID_BT_SCROLL_DN),
                WidgetId(ID_BT_SCROLL_TRACK),
                |list, i| {
                    let d = &ws.bt_devs[i];
                    let nm = cstr_trim(&d.name);
                    let cls = if (d.connected & BT_DEV_AUDIO_SINK) != 0 {
                        "Audio"
                    } else {
                        bt_device_class_label(d.class_of_dev, d.connected)
                    };
                    let mut lb = [0u8; 64];
                    let mut lw = BufWriter::new(&mut lb);
                    if nm.is_empty() {
                        let _ = write!(lw, "Bluetooth {}", cls);
                    } else {
                        let _ = write!(lw, "{}  ({})", nm, cls);
                    }

                    let state = if (d.connected & BT_DEV_AUDIO_SHARED) != 0 {
                        "Shared Audio"
                    } else if (d.connected & BT_DEV_A2DP_ACTIVE) != 0 {
                        "Audio Active"
                    } else if (d.connected & BT_DEV_CONNECTED) != 0 {
                        "Connected"
                    } else if (d.connected & BT_DEV_PAIRED) != 0 {
                        "Paired"
                    } else {
                        "Available"
                    };
                    let mut rb = [0u8; 32];
                    let mut rw = BufWriter::new(&mut rb);
                    let _ = write!(rw, "{}  |  {}", state, bt_signal_label(d.rssi));

                    list.list_row(
                        WidgetId(ID_BT_DEV_BASE + i),
                        core::str::from_utf8(lw.as_bytes()).unwrap_or("Bluetooth Device"),
                        core::str::from_utf8(rw.as_bytes()).unwrap_or(""),
                        ws.selected_bt == Some(i) || (d.connected & BT_DEV_CONNECTED) != 0,
                    );
                },
            );
        } else {
            c.text(
                if powered {
                    "No devices found yet. Put your device in pairing mode and click Scan."
                } else if present {
                    "Bluetooth is off. Turn it on to search for nearby devices."
                } else {
                    "No Bluetooth hardware detected on this computer."
                },
                Tone::Muted,
            );
            c.text(
                "Supports earphones, speakers, keyboards, mice, and dual audio sharing.",
                Tone::Secondary,
            );
        }
    });

    ui.card_fill(|c| {
        c.section_title("Device Actions", Tone::Secondary);
        if let Some(sel) = ws.selected_bt.filter(|&i| i < ws.bt_count) {
            let d = &ws.bt_devs[sel];
            let nm = cstr_trim(&d.name);
            let mut ab = [0u8; 64];
            let mut aw = BufWriter::new(&mut ab);
            let _ = write!(
                aw,
                "{}  |  Signal: {}",
                if nm.is_empty() { "Bluetooth Device" } else { nm },
                bt_signal_label(d.rssi)
            );
            c.key_value("Selected:", core::str::from_utf8(aw.as_bytes()).unwrap_or("-"), Tone::Accent);
        } else {
            c.key_value(
                "Computer Name:",
                if powered { "ZirvOS (Visible to nearby devices)" } else { "ZirvOS (Hidden)" },
                Tone::Neutral,
            );
        }

        let sel_conn = ws
            .selected_bt
            .filter(|&i| i < ws.bt_count)
            .is_some_and(|i| (ws.bt_devs[i].connected & BT_DEV_CONNECTED) != 0);
        c.button_row_h(
            32,
            &[
                (
                    WidgetId(ID_BT_CONNECT),
                    if sel_conn { "Reconnect" } else { "Pair & Connect" },
                    ButtonKind::Primary,
                    false,
                ),
                (
                    WidgetId(ID_BT_AUDIO_CONNECT),
                    "Play Audio Here",
                    ButtonKind::Positive,
                    false,
                ),
                (
                    WidgetId(ID_BT_DISCONNECT),
                    "Disconnect",
                    if sel_conn { ButtonKind::Danger } else { ButtonKind::Secondary },
                    false,
                ),
            ],
        );
        c.text(ws.bt_msg_str(), Tone::Muted);
    });
}

fn view_network(data: &SettingsViewData, ui: &mut Ui) {
    ui.page_header(
        "Network & Time",
        "Check internet connectivity and keep your system clock accurate.",
    );
    data.net_ui.view(data.net, ui, ID_NET_BASE);

    ui.card(94, |c| {
        c.section_title("Wireless Status", Tone::Accent);
        let mut wb = [0u8; 72];
        let mut ww = BufWriter::new(&mut wb);
        if data.wifi.present != 0 {
            if data.wifi.associated != 0 {
                let _ = write!(ww, "Connected ({})", cstr_trim(&data.wifi.ssid));
            } else if data.wifi.radio_enabled != 0 {
                let _ = write!(ww, "On (Not connected)");
            } else {
                let _ = write!(ww, "Turned off");
            }
        } else {
            let _ = write!(ww, "Not available on this device");
        }
        c.key_value("Wi-Fi:", core::str::from_utf8(ww.as_bytes()).unwrap_or("-"), Tone::Neutral);

        let bt_status = if data.bt.present != 0 {
            if data.bt.powered != 0 { "On" } else { "Turned off" }
        } else {
            "Not available on this device"
        };
        c.key_value("Bluetooth:", bt_status, Tone::Secondary);
    });

    ui.button(WidgetId(ID_NET_BASE + 2), "Sync Clock Automatically", ButtonKind::Secondary, false);
}

fn view_devices(data: &SettingsViewData, ui: &mut Ui) {
    ui.page_header(
        "Devices & Storage",
        "Adjust pointer speed, view your drives, and connect your phone.",
    );

    ui.section_title("Pointer Speed", Tone::Secondary);
    let ptr_chips = [
        (WidgetId(ID_PTR_SPEED_BASE), "50%", data.pointer_speed_pct == 50),
        (WidgetId(ID_PTR_SPEED_BASE + 1), "75%", data.pointer_speed_pct == 75),
        (WidgetId(ID_PTR_SPEED_BASE + 2), "100%", data.pointer_speed_pct == 100),
        (WidgetId(ID_PTR_SPEED_BASE + 3), "150%", data.pointer_speed_pct == 150),
        (WidgetId(ID_PTR_SPEED_BASE + 4), "200%", data.pointer_speed_pct == 200),
    ];
    ui.chip_grid(&ptr_chips, 5, Tone::Accent);
    ui.space_sm();

    ui.card(118, |c| {
        c.section_title("Storage Drives", Tone::Caution);
        for i in 0..data.disk_count.min(4) {
            let d = &data.disks[i];
            let drv = cstr_trim(&d.driver);
            let name_s = cstr_trim(&d.name);
            let tag = if d.is_live_media != 0 || name_s.starts_with("ram") {
                "Live System"
            } else if drv.contains("usb") || name_s.starts_with("usb") {
                "USB Drive"
            } else {
                "Internal Drive"
            };
            let cap_mb = d.capacity_bytes / (1024 * 1024);
            let mut buf = [0u8; 88];
            let mut bw = BufWriter::new(&mut buf);
            if cap_mb >= 1024 {
                let _ = write!(bw, "Drive {}  [{}]  -  {} GB", i + 1, tag, cap_mb / 1024);
            } else {
                let _ = write!(bw, "Drive {}  [{}]  -  {} MB", i + 1, tag, cap_mb);
            }
            c.text(core::str::from_utf8(bw.as_bytes()).unwrap_or(""), Tone::Neutral);
        }
        if data.disk_count == 0 {
            c.text("Running from live system memory.", Tone::Muted);
        }
    });

    ui.card_fill(|c| {
        c.section_title("Phone & Accessories", Tone::Accent);
        c.key_value("Touchpad & Mouse:", "Ready", Tone::Positive);
        c.key_value("Keyboard & Media Keys:", "Ready", Tone::Positive);
        c.text(
            "Plug in a phone via USB to share mobile internet or browse photos and files in Files.",
            Tone::Secondary,
        );
        c.button_row_h(
            30,
            &[(
                WidgetId(ID_ANDROID_TETHER),
                "Use Phone USB Internet",
                ButtonKind::Primary,
                false,
            )],
        );
    });
}

fn view_users(data: &SettingsViewData, ui: &mut Ui) {
    let s = data.session;
    let uname = cstr_trim(&s.username);
    let role_str = match s.role {
        2 => "Administrator",
        0 => "Guest",
        _ => "Standard User",
    };
    let elevated = s.admin_elevated != 0;

    ui.page_header(
        "Users & System",
        "Manage your account, administrator access, installation, and updates.",
    );

    ui.status_banner(
        if uname.is_empty() { "Signed in as zirv" } else { uname },
        if elevated {
            "Administrator access is currently active."
        } else {
            "Using standard permissions. Enable administrator mode below when needed."
        },
        if elevated { Tone::Positive } else { Tone::Accent },
    );

    ui.card(110, |c| {
        c.section_title("Account Details", Tone::Accent);
        c.key_value("Account Type:", role_str, Tone::Neutral);
        c.key_value(
            "Admin Access:",
            if elevated { "Active" } else { "Standard" },
            if elevated { Tone::Positive } else { Tone::Muted },
        );
        c.key_value("Home Folder:", cstr_trim(&s.home_path), Tone::Secondary);
    });

    ui.button_row(&[
        (
            WidgetId(ID_USER_ADMIN_TOGGLE),
            if elevated { "Leave Admin Mode" } else { "Enable Admin Mode" },
            if elevated { ButtonKind::Danger } else { ButtonKind::Primary },
            elevated,
        ),
        (WidgetId(ID_USER_LOCK), "Lock / Switch User", ButtonKind::Secondary, false),
    ]);

    ui.section_title("System Tools", Tone::Secondary);
    if data.is_installed {
        ui.button_row(&[
            (WidgetId(ID_OPEN_UPDATER), "System Updates", ButtonKind::Primary, false),
            (WidgetId(ID_OPEN_STORE), "App Store", ButtonKind::Secondary, false),
        ]);
    } else {
        ui.button_row(&[
            (WidgetId(ID_OPEN_INSTALLER), "Install ZirvOS", ButtonKind::Positive, false),
            (WidgetId(ID_OPEN_UPDATER), "System Updates", ButtonKind::Secondary, false),
            (WidgetId(ID_OPEN_STORE), "App Store", ButtonKind::Secondary, false),
        ]);
    }
}

fn view_about(data: &SettingsViewData, ui: &mut Ui) {
    let total_mb = (data.sys.total_ram_bytes / (1024 * 1024)).max(1);
    let total_gb_t = (total_mb * 10) / 1024;
    let connected = data.net.present != 0 && data.net.link_up != 0 && data.net.ip != [0; 4];

    ui.page_header("About This Computer", "Overview of your computer and ZirvOS.");

    ui.card_fill(|c| {
        let mut tb = [0u8; 28];
        let mut twb = BufWriter::new(&mut tb);
        let _ = write!(twb, "ZirvOS {}", zirvos_abi::ZIRVOS_VERSION_SHORT);
        let mut sub_b = [0u8; 56];
        let mut sub_w = BufWriter::new(&mut sub_b);
        let _ = write!(
            sub_w,
            "{} Desktop  |  {}",
            data.style.visual_style.name(),
            if data.is_installed { "Installed System" } else { "LiveCD Mode" }
        );
        c.os_brand_header(
            core::str::from_utf8(twb.as_bytes()).unwrap_or("ZirvOS"),
            core::str::from_utf8(sub_w.as_bytes()).unwrap_or("ZirvOS Desktop  |  64-bit"),
        );
        c.divider();

        let mut b1 = [0u8; 64];
        let mut w1 = BufWriter::new(&mut b1);
        let brand = cstr_trim(&data.sys.cpu_brand);
        if !brand.is_empty() {
            let _ = write!(w1, "{} ({} cores)", brand, data.sys.cpus_online);
        } else {
            let _ = write!(w1, "{} processor cores", data.sys.cpus_online);
        }
        c.key_value("Processor:", core::str::from_utf8(w1.as_bytes()).unwrap_or("-"), Tone::Neutral);

        let mut b2 = [0u8; 40];
        let mut w2 = BufWriter::new(&mut b2);
        let _ = write!(w2, "{}.{} GB", total_gb_t / 10, total_gb_t % 10);
        c.key_value("Memory:", core::str::from_utf8(w2.as_bytes()).unwrap_or("-"), Tone::Neutral);

        let chassis = cstr_trim(&data.power.chassis_label);
        c.key_value(
            "Computer Type:",
            if chassis.is_empty() {
                if data.power.form_factor == 2 { "Laptop PC" } else { "Desktop PC" }
            } else {
                chassis
            },
            Tone::Accent,
        );

        let gpu_name = cstr_trim(&data.gpu.adapter_name);
        c.key_value(
            "Graphics:",
            if gpu_name.is_empty() { "Standard Display Adapter" } else { gpu_name },
            Tone::Neutral,
        );

        let mut b3 = [0u8; 48];
        let mut w3 = BufWriter::new(&mut b3);
        let _ = write!(w3, "{} x {} ({} Hz, {}% scale)", data.gpu.width, data.gpu.height, data.gpu.refresh_hz, data.style.ui_scale_pct);
        c.key_value("Display:", core::str::from_utf8(w3.as_bytes()).unwrap_or("-"), Tone::Neutral);

        let mut b4 = [0u8; 48];
        let mut w4 = BufWriter::new(&mut b4);
        let _ = write!(w4, "{} drive(s) connected", data.sys.disk_count);
        c.key_value("Storage:", core::str::from_utf8(w4.as_bytes()).unwrap_or("-"), Tone::Neutral);

        c.key_value(
            "Network:",
            if connected { "Connected" } else { "Offline" },
            if connected { Tone::Positive } else { Tone::Muted },
        );

        let mut ed_buf = [0u8; 56];
        let mut ed_w = BufWriter::new(&mut ed_buf);
        let _ = write!(
            ed_w,
            "ZirvOS {}  |  {}",
            zirvos_abi::ZIRVOS_VERSION_FULL,
            data.style.visual_style.name(),
        );
        c.key_value(
            "Edition:",
            core::str::from_utf8(ed_w.as_bytes()).unwrap_or("ZirvOS"),
            Tone::Accent,
        );
    });
}
