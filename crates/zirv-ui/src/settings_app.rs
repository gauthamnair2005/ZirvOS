//! **Settings** — Centralized, Novice-Friendly System Settings built 100% on **ZirvSDK**.
//!
//! Covers Personalize (Theme, Wallpaper, Accent, Font Selection, Cursor Themes, Crystal Glass),
//! Display (EDID monitor details, supported Hz, Brightness, GPU acceleration tier), Sound,
//! **Wi-Fi** (Realtek RTL8723DE 802.11n + BT-Coexistence, Scan, Password Entry, Connect/Disconnect),
//! **Bluetooth** (USB Bluetooth HCI 4.2/5.x + BLE, Scan, Pair/Connect, Disconnect, Power),
//! Network (Ethernet, DHCP, Ping & SNTP Network Time Sync), Devices (Pointer Speed, NVMe/SATA drives),
//! Users & OTA (`admin` elevation, Lock Screen, Installer, Updates), and About.

use crate::apps::NetUiApp;
use core::fmt::Write;
use zirv_flux::font_ui_15;
use zirv_sdk::{
    ButtonKind, CursorTheme, FontStyle, IconId, Rect, ThemeMode, Tone, Ui, UiStyleSpec, WidgetId,
    ACCENT_PRESETS, WALLPAPER_PRESETS,
};
use zirv_shell::{cstr_trim, sys, BufWriter};
use zirvos_abi::{
    AudioInfo, BtDeviceRecord, BtInfo, CpuCaps, CpuFeatFlags, DeviceRecord, DiskRecord,
    DisplayMode, GpuInfo, KeyCode, KeyEvent, NetInfo, SessionInfo, SysInfo, WifiApRecord,
    WifiInfo, BT_DEV_BLE, BT_DEV_CONNECTED, BT_DEV_PAIRED,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Personalize = 0,
    Display = 1,
    Sound = 2,
    Wifi = 3,
    Bluetooth = 4,
    Network = 5,
    Devices = 6,
    Users = 7,
    About = 8,
}

pub const SETTINGS_NAV: [(IconId, &str); 9] = [
    (IconId::Launcher, "Personalize"),
    (IconId::Display, "Display"),
    (IconId::SysMon, "Sound"),
    (IconId::Network, "Wi-Fi"),
    (IconId::Hardware, "Bluetooth"),
    (IconId::Network, "Network"),
    (IconId::Hardware, "Devices"),
    (IconId::Notes, "Users & OTA"),
    (IconId::Clock, "About"),
];

pub const SOUND_PRESETS: [u8; 4] = [25, 50, 75, 100];
pub const HZ_OPTS: [u32; 4] = [60, 75, 120, 144];
pub const BRIGHT_OPTS: [u32; 4] = [40, 60, 80, 100];
pub const PTR_SPEED_OPTS: [u16; 5] = [50, 75, 100, 150, 200];

// Stable WidgetId ranges for Settings
pub const ID_NAV_BASE: usize = 0;          // 0..=8
pub const ID_DARK_MODE: usize = 10;
pub const ID_LIGHT_MODE: usize = 11;
pub const ID_ACCENT_BASE: usize = 20;      // 20..=25
pub const ID_GLASS_TOGGLE: usize = 30;
pub const ID_RELOAD_THEME: usize = 31;
pub const ID_MODE_BASE: usize = 40;        // 40..=47
pub const ID_HZ_BASE: usize = 50;          // 50..=53
pub const ID_BRIGHT_BASE: usize = 60;      // 60..=63
pub const ID_VSYNC_TOGGLE: usize = 70;
pub const ID_SOUND_BASE: usize = 80;       // 80..=87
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

// Interactive Wi-Fi & Bluetooth Widget IDs
pub const ID_WIFI_POWER: usize = 160;
pub const ID_WIFI_SCAN: usize = 161;
pub const ID_WIFI_DISCONNECT: usize = 162;
pub const ID_WIFI_FIELD_SSID: usize = 163;
pub const ID_WIFI_FIELD_PASS: usize = 164;
pub const ID_WIFI_TOGGLE_PASS: usize = 165;
pub const ID_WIFI_CONNECT: usize = 166;
pub const ID_WIFI_AP_BASE: usize = 170;    // 170..=185

pub const ID_BT_POWER: usize = 190;
pub const ID_BT_SCAN: usize = 191;
pub const ID_BT_REFRESH: usize = 192;
pub const ID_BT_CONNECT: usize = 193;
pub const ID_BT_DISCONNECT: usize = 194;
pub const ID_BT_DEV_BASE: usize = 200;     // 200..=215

/// Stateful controller for Settings -> **Wi-Fi** & **Bluetooth** interactive pages.
pub struct WirelessUiState {
    pub aps: [WifiApRecord; 16],
    pub ap_count: usize,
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

    pub bt_devs: [BtDeviceRecord; 16],
    pub bt_count: usize,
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
            }; 16],
            ap_count: 0,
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
            }; 16],
            bt_count: 0,
            selected_bt: None,
            bt_msg: [0; 96],
            bt_msg_len: 0,
        }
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
            "Click Scan Networks or enter a Wi-Fi name and password to connect."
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
            "Click Scan Devices to discover nearby Bluetooth Classic & BLE peripherals."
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
            "Network selected. Type the WPA2 password below and press Enter or Connect."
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
                    self.set_wifi_msg("Wi-Fi radio turned ON. Click Scan Networks to find APs.");
                    ("Wi-Fi turned on", Tone::Positive)
                } else {
                    self.ap_count = 0;
                    self.selected_ap = None;
                    self.set_wifi_msg("Wi-Fi radio turned OFF.");
                    ("Wi-Fi turned off", Tone::Neutral)
                }
            }
            Err(_) => {
                self.set_wifi_msg("No PCIe Wi-Fi adapter detected (RTL8723DE driver ready on bare metal).");
                ("No Wi-Fi hardware in VM", Tone::Caution)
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
            self.set_wifi_msg("No PCIe Wi-Fi card present in this VM. RTL8723DE activates on real hardware.");
            return ("No Wi-Fi adapter detected", Tone::Caution);
        }
        if tel_wifi.radio_enabled == 0 {
            self.set_wifi_msg("Turn Wi-Fi ON before scanning for networks.");
            return ("Wi-Fi radio is off", Tone::Caution);
        }
        match sys::wifi_scan(&mut self.aps) {
            Ok(n) => {
                self.ap_count = n;
                if let Ok(w) = sys::wifi_status() {
                    *tel_wifi = w;
                }
                if n > 0 {
                    if self.selected_ap.is_none() {
                        self.select_ap(0);
                    }
                    self.set_wifi_msg("Scan complete. Click any network below to connect.");
                    ("Wi-Fi scan complete", Tone::Positive)
                } else if tel_wifi.firmware_loaded == 0 {
                    self.set_wifi_msg("RTL8723DE ready; place rtw8723d_fw.bin in /lib/firmware to scan.");
                    ("Wi-Fi firmware required", Tone::Caution)
                } else {
                    self.set_wifi_msg("Scan finished - no 2.4 GHz networks responded yet. Try again.");
                    ("No Wi-Fi networks found", Tone::Neutral)
                }
            }
            Err(_) => {
                self.set_wifi_msg("Wi-Fi scan failed. Check adapter power and firmware.");
                ("Wi-Fi scan failed", Tone::Danger)
            }
        }
    }

    pub fn connect_wifi(&mut self, tel_wifi: &mut WifiInfo, tel_net: &mut NetInfo) -> (&'static str, Tone) {
        if self.ssid_len == 0 {
            self.active_field = 1;
            self.set_wifi_msg("Enter a Wi-Fi network name (SSID) first.");
            return ("Enter Wi-Fi SSID first", Tone::Caution);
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
                self.set_wifi_msg("Connected to Wi-Fi! ZirvNet DHCPv4 lease refreshed.");
                ("Connected to Wi-Fi", Tone::Positive)
            }
            Err(zirvos_abi::status::Status::NotFound) => {
                self.set_wifi_msg("No PCIe Wi-Fi adapter detected in this VM (driver ready for RTL8723DE).");
                ("No Wi-Fi hardware detected", Tone::Caution)
            }
            Err(zirvos_abi::status::Status::NotSupported) => {
                self.set_wifi_msg("PMK derived; add rtw8723d_fw.bin to /lib/firmware for RTL8723DE.");
                ("RTL8723DE firmware needed", Tone::Caution)
            }
            Err(zirvos_abi::status::Status::AccessDenied) => {
                self.set_wifi_msg("WPA2-PSK 4-way handshake failed. Check password and retry.");
                ("Incorrect Wi-Fi password", Tone::Danger)
            }
            Err(_) => {
                self.set_wifi_msg("Could not associate with Access Point (timeout or out of range).");
                ("Wi-Fi connection timed out", Tone::Danger)
            }
        }
    }

    pub fn disconnect_wifi(&mut self, tel_wifi: &mut WifiInfo) -> (&'static str, Tone) {
        match sys::wifi_disconnect() {
            Ok(()) => {
                if let Ok(w) = sys::wifi_status() {
                    *tel_wifi = w;
                }
                self.set_wifi_msg("Disconnected from Wi-Fi network.");
                ("Wi-Fi disconnected", Tone::Neutral)
            }
            Err(_) => {
                self.set_wifi_msg("No active Wi-Fi adapter to disconnect.");
                ("No Wi-Fi adapter", Tone::Caution)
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
                    self.set_bt_msg("Bluetooth radio ON (discoverable as 'ZirvOS Workstation').");
                    ("Bluetooth turned on", Tone::Positive)
                } else {
                    self.set_bt_msg("Bluetooth radio turned OFF.");
                    ("Bluetooth turned off", Tone::Neutral)
                }
            }
            Err(_) => {
                self.set_bt_msg("No USB Bluetooth HCI controller attached (RTL8723DE BT binds via xHCI).");
                ("No Bluetooth hardware", Tone::Caution)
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
            self.set_bt_msg("No USB Bluetooth HCI adapter attached. Plug a dongle or boot on RTL8723DE laptop.");
            return ("No Bluetooth adapter", Tone::Caution);
        }
        if tel_bt.powered == 0 {
            self.set_bt_msg("Turn Bluetooth ON before scanning for devices.");
            return ("Bluetooth is off", Tone::Caution);
        }
        match sys::bt_scan(&mut self.bt_devs) {
            Ok(n) => {
                self.bt_count = n;
                if let Ok(b) = sys::bt_status() {
                    *tel_bt = b;
                }
                if n > 0 {
                    if self.selected_bt.is_none() || self.selected_bt.unwrap_or(0) >= n {
                        self.selected_bt = Some(0);
                    }
                    self.set_bt_msg("Bluetooth scan complete. Select a device and click Pair & Connect.");
                    ("Bluetooth scan complete", Tone::Positive)
                } else {
                    self.set_bt_msg("Scan complete - no nearby discoverable Bluetooth devices responded.");
                    ("No Bluetooth devices found", Tone::Neutral)
                }
            }
            Err(_) => {
                self.set_bt_msg("Bluetooth HCI scan failed.");
                ("Bluetooth scan failed", Tone::Danger)
            }
        }
    }

    pub fn refresh_bt_status(&mut self, tel_bt: &mut BtInfo) -> (&'static str, Tone) {
        if let Ok(b) = sys::bt_status() {
            *tel_bt = b;
        }
        self.set_bt_msg(if tel_bt.present != 0 {
            "Bluetooth controller status refreshed."
        } else {
            "USB Bluetooth HCI driver loaded and waiting for controller."
        });
        ("Bluetooth status refreshed", Tone::Accent)
    }

    pub fn connect_bt_selected(&mut self, tel_bt: &mut BtInfo) -> (&'static str, Tone) {
        let Some(sel) = self.selected_bt else {
            self.set_bt_msg("Select a discovered Bluetooth device first.");
            return ("Select a Bluetooth device", Tone::Caution);
        };
        if sel >= self.bt_count {
            return ("No device selected", Tone::Caution);
        }
        let bd = self.bt_devs[sel].bd_addr;
        let res = sys::bt_connect(bd);
        if let Ok(b) = sys::bt_status() {
            *tel_bt = b;
        }
        if let Ok(n) = sys::bt_scan(&mut self.bt_devs) {
            self.bt_count = n;
        }
        match res {
            Ok(()) => {
                self.set_bt_msg("Bluetooth device paired & connected (ACL link active)!");
                ("Bluetooth device connected", Tone::Positive)
            }
            Err(zirvos_abi::status::Status::BadState) => {
                self.set_bt_msg("Turn Bluetooth ON before connecting.");
                ("Bluetooth is powered off", Tone::Caution)
            }
            Err(_) => {
                self.set_bt_msg("Connection timed out - put peer in pairing mode and retry.");
                ("Bluetooth connect failed", Tone::Danger)
            }
        }
    }

    pub fn disconnect_bt_selected(&mut self, tel_bt: &mut BtInfo) -> (&'static str, Tone) {
        let Some(sel) = self.selected_bt else {
            self.set_bt_msg("Select a connected Bluetooth device to disconnect.");
            return ("Select a Bluetooth device", Tone::Caution);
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
                self.bt_devs[sel].connected &= !BT_DEV_CONNECTED;
                self.set_bt_msg("Disconnected Bluetooth device cleanly.");
                ("Bluetooth disconnected", Tone::Neutral)
            }
            Err(_) => {
                self.set_bt_msg("Could not disconnect device.");
                ("Disconnect failed", Tone::Caution)
            }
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
        return "BLE Device";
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
                3 => "Combo HID",
                _ => "Peripheral",
            }
        }
        0x06 => "Imaging",
        0x07 => "Wearable",
        _ => "Bluetooth",
    }
}

/// Human-friendly Bluetooth Core Spec version string from HCI Version byte.
fn bt_hci_ver_label(ver: u8) -> &'static str {
    match ver {
        0x06 => "4.0",
        0x07 => "4.1",
        0x08 => "4.2",
        0x09 => "5.0",
        0x0A => "5.1",
        0x0B => "5.2",
        0x0C => "5.3",
        0x0D => "5.4",
        _ => "4.2+",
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
    pub style: UiStyleSpec,
    pub sys: &'a SysInfo,
    pub gpu: &'a GpuInfo,
    pub caps: &'a CpuCaps,
    pub audio: &'a AudioInfo,
    pub net: &'a NetInfo,
    pub wifi: &'a WifiInfo,
    pub bt: &'a BtInfo,
    pub session: &'a SessionInfo,
    pub net_ui: &'a NetUiApp,
    pub wireless: &'a WirelessUiState,
    pub modes: &'a [DisplayMode],
    pub mode_count: usize,
    pub disks: &'a [DiskRecord],
    pub disk_count: usize,
    pub devices: &'a [DeviceRecord],
    pub device_count: usize,
}

pub fn hit_test_settings(
    data: &SettingsViewData,
    rect: Rect,
    px: i32,
    py: i32,
) -> Option<WidgetId> {
    Ui::hit_test(&data.style, rect, px, py, |ui| view_settings(data, ui))
}

pub fn view_settings(data: &SettingsViewData, ui: &mut Ui) {
    let h = ui.remaining_height().max(340);
    ui.split_fixed_left(
        166,
        h,
        |left| {
            left.card_fill(|c| {
                c.sidebar_nav(&SETTINGS_NAV, data.tab as usize, ID_NAV_BASE);
            });
        },
        |right| match data.tab {
            SettingsTab::Personalize => view_personalize(data, right),
            SettingsTab::Display => view_display(data, right),
            SettingsTab::Sound => view_sound(data, right),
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
        "Theme, wallpaper, accent, font, cursor, and Crystal Glass.",
    );

    let is_dark = data.theme_mode == ThemeMode::Dark;
    let hw_ok = data.gpu.transparency_supported != 0;
    let glass_on = hw_ok && data.gpu.transparency_enabled != 0;
    ui.button_row_h(
        30,
        &[
            (WidgetId(ID_DARK_MODE), "Dark", ButtonKind::Secondary, is_dark),
            (WidgetId(ID_LIGHT_MODE), "Light", ButtonKind::Secondary, !is_dark),
            (
                WidgetId(ID_GLASS_TOGGLE),
                if !hw_ok { "Glass N/A" } else if glass_on { "Glass: On" } else { "Glass: Off" },
                ButtonKind::Secondary,
                glass_on,
            ),
            (WidgetId(ID_RELOAD_THEME), "Reload", ButtonKind::Subtle, false),
        ],
    );

    ui.section_title("Wallpaper", Tone::Secondary);
    ui.wallpaper_grid(ID_WALLPAPER_BASE, data.wallpaper_idx, 3);

    ui.section_title("Accent Color", Tone::Secondary);
    ui.accent_swatch_grid(ID_ACCENT_BASE, data.accent_idx, 3);

    ui.section_title("Font Selection", Tone::Secondary);
    let font_chips = [
        (WidgetId(ID_FONT_BASE), "Inter Sans", data.font_style == FontStyle::UiSans),
        (WidgetId(ID_FONT_BASE + 1), "Mono Code", data.font_style == FontStyle::MonoCode),
        (WidgetId(ID_FONT_BASE + 2), "Compact", data.font_style == FontStyle::SharpCompact),
        (WidgetId(ID_FONT_BASE + 3), "Large", data.font_style == FontStyle::LargeReadable),
    ];
    ui.chip_grid(&font_chips, 4, Tone::Accent);

    ui.section_title("Cursor Theme (Anti-Aliased)", Tone::Secondary);
    let cur_chips = [
        (WidgetId(ID_CURSOR_BASE), "Crystal", data.cursor_theme == CursorTheme::CrystalLight),
        (WidgetId(ID_CURSOR_BASE + 1), "Obsidian", data.cursor_theme == CursorTheme::ObsidianDark),
        (WidgetId(ID_CURSOR_BASE + 2), "Sapphire", data.cursor_theme == CursorTheme::SapphireGlass),
        (WidgetId(ID_CURSOR_BASE + 3), "Large XL", data.cursor_theme == CursorTheme::HighContrastLarge),
    ];
    ui.chip_grid(&cur_chips, 4, Tone::Positive);

    let mut summary = [0u8; 96];
    let mut sw = BufWriter::new(&mut summary);
    let _ = write!(
        sw,
        "{}  |  {}  |  {}  |  {}",
        WALLPAPER_PRESETS[data.wallpaper_idx % WALLPAPER_PRESETS.len()].name,
        ACCENT_PRESETS[data.accent_idx % ACCENT_PRESETS.len()].name,
        data.font_style.name(),
        data.cursor_theme.name(),
    );
    ui.text(core::str::from_utf8(sw.as_bytes()).unwrap_or(""), Tone::Muted);
}

fn view_display(data: &SettingsViewData, ui: &mut Ui) {
    let g = data.gpu;
    let c = data.caps;
    let mon = cstr_trim(&c.monitor_name);
    let mon_name = if mon.is_empty() { "Standard Display" } else { mon };
    let mut sub = [0u8; 88];
    let mut sw = BufWriter::new(&mut sub);
    let _ = write!(
        sw,
        "{}  |  {} x {} @ {} Hz  |  Brightness {}%",
        mon_name, g.width, g.height, g.refresh_hz, g.brightness_pct
    );
    ui.page_header("Display & Monitor", core::str::from_utf8(sw.as_bytes()).unwrap_or(""));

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
    ui.space_sm();

    ui.section_title("Refresh Rate (Monitor Hz Support)", Tone::Secondary);
    let hz_chips = [
        (WidgetId(ID_HZ_BASE), "60 Hz", g.refresh_hz == 60),
        (WidgetId(ID_HZ_BASE + 1), "75 Hz", g.refresh_hz == 75),
        (WidgetId(ID_HZ_BASE + 2), "120 Hz", g.refresh_hz == 120),
        (WidgetId(ID_HZ_BASE + 3), "144 Hz", g.refresh_hz == 144),
    ];
    ui.chip_grid(&hz_chips, 4, Tone::Accent);
    ui.space_sm();

    ui.section_title("Screen Brightness", Tone::Secondary);
    let br_chips = [
        (WidgetId(ID_BRIGHT_BASE), "40%", g.brightness_pct == 40),
        (WidgetId(ID_BRIGHT_BASE + 1), "60%", g.brightness_pct == 60),
        (WidgetId(ID_BRIGHT_BASE + 2), "80%", g.brightness_pct == 80),
        (WidgetId(ID_BRIGHT_BASE + 3), "100%", g.brightness_pct == 100),
    ];
    ui.chip_grid(&br_chips, 4, Tone::Positive);
    ui.space_sm();

    let vs_on = g.vsync_enabled != 0;
    ui.toggle_button(
        WidgetId(ID_VSYNC_TOGGLE),
        if vs_on { "Smooth Sync (VSync): On" } else { "Smooth Sync (VSync): Off" },
        vs_on,
        228,
    );

    ui.card(94, |card| {
        let mut ab = [0u8; 88];
        let mut aw = BufWriter::new(&mut ab);
        let tier_raw = cstr_trim(&c.gpu_tier_name);
        let tier = if tier_raw.is_empty() { "UEFI GOP / ZirvFlux" } else { tier_raw };
        let _ = write!(aw, "{}  |  {}", cstr_trim(&g.adapter_name), tier);
        card.key_value("Graphics:", core::str::from_utf8(aw.as_bytes()).unwrap_or("Ready"), Tone::Accent);

        let mut eb = [0u8; 80];
        let mut ew = BufWriter::new(&mut eb);
        let max_hz = c.edid_max_hz.max(g.refresh_hz as u16);
        if c.edid_width_mm > 0 && c.edid_height_mm > 0 {
            let _ = write!(
                ew,
                "{} ({}x{} mm, max {} Hz)",
                mon_name, c.edid_width_mm, c.edid_height_mm, max_hz
            );
        } else {
            let _ = write!(ew, "{} (Supports 60..{} Hz, 32-bit TrueColor)", mon_name, max_hz);
        }
        card.key_value("Monitor EDID:", core::str::from_utf8(ew.as_bytes()).unwrap_or("-"), Tone::Neutral);
        card.key_value(
            "Features:",
            if g.transparency_supported != 0 {
                "Crystal Glass  |  Double-Buffer  |  PAT-WC"
            } else {
                "Double-Buffer  |  Standard Mode"
            },
            Tone::Positive,
        );
    });
}

fn view_sound(data: &SettingsViewData, ui: &mut Ui) {
    let a = data.audio;
    let present = a.present != 0;
    let muted = a.muted != 0;

    ui.page_header("Sound", "Speaker output and master volume controls.");

    let dev_name = if present { cstr_trim(&a.device_name) } else { "No speakers detected" };
    ui.status_banner(
        dev_name,
        if !present {
            "Connect speakers or headphones to hear system audio."
        } else if muted {
            "Audio is currently muted."
        } else {
            "Audio output is ready. OEM volume keys (F-keys) also control volume."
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
    ui.progress(
        "Master Volume",
        core::str::from_utf8(vw.as_bytes()).unwrap_or(""),
        (a.volume_pct as u32).max(1),
        if muted { Tone::Muted } else { Tone::Accent },
    );

    ui.button_row(&[
        (WidgetId(ID_SOUND_BASE), "Volume -", ButtonKind::Secondary, false),
        (WidgetId(ID_SOUND_BASE + 1), "Volume +", ButtonKind::Secondary, false),
        (WidgetId(ID_SOUND_BASE + 2), if muted { "Unmute" } else { "Mute" }, ButtonKind::Secondary, muted),
        (WidgetId(ID_SOUND_BASE + 3), "Test Sound", ButtonKind::Primary, false),
    ]);

    ui.section_title("Quick Levels", Tone::Secondary);
    let q_chips = [
        (WidgetId(ID_SOUND_BASE + 4), "25%", !muted && a.volume_pct == 25),
        (WidgetId(ID_SOUND_BASE + 5), "50%", !muted && a.volume_pct == 50),
        (WidgetId(ID_SOUND_BASE + 6), "75%", !muted && a.volume_pct == 75),
        (WidgetId(ID_SOUND_BASE + 7), "100%", !muted && a.volume_pct == 100),
    ];
    ui.chip_grid(&q_chips, 4, Tone::Accent);
}

fn view_wifi(data: &SettingsViewData, ui: &mut Ui) {
    let w = data.wifi;
    let ws = data.wireless;
    let present = w.present != 0;
    let radio_on = present && w.radio_enabled != 0;
    let connected = radio_on && w.associated != 0;

    ui.page_header(
        "Wi-Fi & Wireless (RTL8723DE)",
        "Realtek RTL8723DE 802.11n + BT-Coexistence, Active Scan & WPA2-PSK.",
    );

    let mut title_b = [0u8; 64];
    let mut title_w = BufWriter::new(&mut title_b);
    if connected {
        let _ = write!(title_w, "Connected to {} ({}%)", cstr_trim(&w.ssid), w.signal_pct);
    } else if present {
        let _ = write!(title_w, "{}", cstr_trim(&w.chip_name));
    } else {
        let _ = write!(title_w, "RTL8723DE PCIe Driver Ready (No Wi-Fi Card in VM)");
    }

    let mut det_b = [0u8; 96];
    let mut det_w = BufWriter::new(&mut det_b);
    if present {
        let _ = write!(
            det_w,
            "MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} | FW:{} | Coex:{} | {}",
            w.mac[0],
            w.mac[1],
            w.mac[2],
            w.mac[3],
            w.mac[4],
            w.mac[5],
            if w.firmware_loaded != 0 { "OK" } else { "Pending" },
            if w.bt_coex_active != 0 { "ON" } else { "Off" },
            cstr_trim(&w.status_note),
        );
    } else {
        let _ = write!(
            det_w,
            "10EC:D723 EFUSE + DMA + BT-Coex + WPA2-PSK (bare metal)"
        );
    }
    ui.status_banner(
        core::str::from_utf8(title_w.as_bytes()).unwrap_or("Wi-Fi"),
        core::str::from_utf8(det_w.as_bytes()).unwrap_or(""),
        if connected {
            Tone::Positive
        } else if radio_on {
            Tone::Accent
        } else {
            Tone::Muted
        },
    );

    ui.button_row(&[
        (
            WidgetId(ID_WIFI_POWER),
            if radio_on { "Wi-Fi: On" } else { "Wi-Fi: Off" },
            ButtonKind::Secondary,
            radio_on,
        ),
        (WidgetId(ID_WIFI_SCAN), "Scan Networks", ButtonKind::Primary, false),
        (
            WidgetId(ID_WIFI_DISCONNECT),
            "Disconnect",
            if connected { ButtonKind::Danger } else { ButtonKind::Subtle },
            false,
        ),
    ]);

    ui.card(156, |c| {
        c.section_title("Available 802.11 Networks", Tone::Accent);
        let show = ws.ap_count.min(3);
        for i in 0..show {
            let ap = &ws.aps[i];
            let ap_name = cstr_trim(&ap.ssid);
            let mut lb = [0u8; 48];
            let mut lw = BufWriter::new(&mut lb);
            let _ = write!(lw, "{}  (Ch {})", ap_name, ap.channel);

            let is_cur = connected && ap_name == cstr_trim(&w.ssid);
            let sec = match ap.security {
                0 => "Open",
                2 => "WPA3",
                _ => "WPA2",
            };
            let mut rb = [0u8; 32];
            let mut rw = BufWriter::new(&mut rb);
            if is_cur {
                let _ = write!(rw, "Connected  {}%", ap.signal_pct);
            } else {
                let _ = write!(rw, "{}  {}%", sec, ap.signal_pct);
            }
            c.list_row(
                WidgetId(ID_WIFI_AP_BASE + i),
                core::str::from_utf8(lw.as_bytes()).unwrap_or("Network"),
                core::str::from_utf8(rw.as_bytes()).unwrap_or(""),
                ws.selected_ap == Some(i) || is_cur,
            );
        }
        if show == 0 {
            c.text(
                if present {
                    "No networks listed yet. Click 'Scan Networks' to scan channels 1-13."
                } else {
                    "No PCIe Wi-Fi card in VM. Boot on HP 15s (RTL8723DE) to scan APs."
                },
                Tone::Muted,
            );
            c.text(
                "Or enter a hidden SSID and WPA2 password below to connect.",
                Tone::Secondary,
            );
        }
    });

    ui.card_fill(|c| {
        c.section_title("Connect to Wi-Fi Network (WPA2-PSK / Open)", Tone::Secondary);

        let mut sb = [0u8; 56];
        let mut sw = BufWriter::new(&mut sb);
        let ssid_s = ws.ssid_str();
        let _ = write!(
            sw,
            "Network (SSID): {}{}",
            if ssid_s.is_empty() && ws.active_field != 1 { "<click to enter>" } else { ssid_s },
            if ws.active_field == 1 { "_" } else { "" }
        );
        c.list_row(
            WidgetId(ID_WIFI_FIELD_SSID),
            core::str::from_utf8(sw.as_bytes()).unwrap_or("Network (SSID):"),
            if ws.active_field == 1 { "Typing" } else { "Edit" },
            ws.active_field == 1,
        );

        let mut pb = [0u8; 64];
        let mut pw = BufWriter::new(&mut pb);
        let _ = write!(pw, "Password: ");
        if ws.pass_len == 0 && ws.active_field != 2 {
            let _ = write!(pw, "<click to enter>");
        } else if ws.show_password {
            let _ = write!(pw, "{}", ws.pass_str());
        } else {
            for _ in 0..ws.pass_len.min(28) {
                let _ = write!(pw, "*");
            }
        }
        if ws.active_field == 2 {
            let _ = write!(pw, "_");
        }
        c.list_row(
            WidgetId(ID_WIFI_FIELD_PASS),
            core::str::from_utf8(pw.as_bytes()).unwrap_or("Password:"),
            if ws.active_field == 2 { "Typing" } else { "Edit" },
            ws.active_field == 2,
        );

        c.button_row_h(
            30,
            &[
                (
                    WidgetId(ID_WIFI_TOGGLE_PASS),
                    if ws.show_password { "Hide Password" } else { "Show Password" },
                    ButtonKind::Secondary,
                    ws.show_password,
                ),
                (WidgetId(ID_WIFI_CONNECT), "Connect to Wi-Fi", ButtonKind::Primary, false),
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
        "Bluetooth & Wireless Devices",
        "Full USB Bluetooth HCI stack (Realtek RTL8723DE BT, Classic BR/EDR & BLE).",
    );

    let mut title_b = [0u8; 64];
    let mut title_w = BufWriter::new(&mut title_b);
    if present {
        let _ = write!(title_w, "{}", cstr_trim(&b.controller_name));
    } else {
        let _ = write!(title_w, "USB Bluetooth HCI Stack Ready (No Controller Attached)");
    }

    let mut det_b = [0u8; 96];
    let mut det_w = BufWriter::new(&mut det_b);
    if present {
        let _ = write!(
            det_w,
            "BT {} | BD {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} | FW:{} | Paired: {}",
            bt_hci_ver_label(b.hci_version),
            b.bd_addr[5],
            b.bd_addr[4],
            b.bd_addr[3],
            b.bd_addr[2],
            b.bd_addr[1],
            b.bd_addr[0],
            if b.fw_loaded != 0 { "OK" } else { "ROM" },
            b.paired_count
        );
    } else {
        let _ = write!(
            det_w,
            "Binds RTL8723DE BT (0BDA:B009/D723) & USB HCI dongles via xHCI."
        );
    }
    ui.status_banner(
        core::str::from_utf8(title_w.as_bytes()).unwrap_or("Bluetooth"),
        core::str::from_utf8(det_w.as_bytes()).unwrap_or(""),
        if powered {
            Tone::Positive
        } else if present {
            Tone::Caution
        } else {
            Tone::Muted
        },
    );

    ui.button_row(&[
        (
            WidgetId(ID_BT_POWER),
            if powered { "Bluetooth: On" } else { "Bluetooth: Off" },
            ButtonKind::Secondary,
            powered,
        ),
        (WidgetId(ID_BT_SCAN), "Scan Devices", ButtonKind::Primary, false),
        (WidgetId(ID_BT_REFRESH), "Refresh", ButtonKind::Secondary, false),
    ]);

    ui.card(186, |c| {
        c.section_title("Nearby & Paired Bluetooth Devices", Tone::Accent);
        let show = ws.bt_count.min(4);
        for i in 0..show {
            let d = &ws.bt_devs[i];
            let nm = cstr_trim(&d.name);
            let cls = bt_device_class_label(d.class_of_dev, d.connected);
            let mut lb = [0u8; 56];
            let mut lw = BufWriter::new(&mut lb);
            if nm.is_empty() {
                let _ = write!(
                    lw,
                    "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}  ({})",
                    d.bd_addr[5], d.bd_addr[4], d.bd_addr[3], d.bd_addr[2], d.bd_addr[1], d.bd_addr[0], cls
                );
            } else {
                let _ = write!(lw, "{}  ({})", nm, cls);
            }

            let state = if (d.connected & BT_DEV_CONNECTED) != 0 {
                "Connected"
            } else if (d.connected & BT_DEV_PAIRED) != 0 {
                "Paired"
            } else {
                "Available"
            };
            let mut rb = [0u8; 32];
            let mut rw = BufWriter::new(&mut rb);
            let _ = write!(rw, "{}  {} dBm", state, d.rssi);

            c.list_row(
                WidgetId(ID_BT_DEV_BASE + i),
                core::str::from_utf8(lw.as_bytes()).unwrap_or("Bluetooth Device"),
                core::str::from_utf8(rw.as_bytes()).unwrap_or(""),
                ws.selected_bt == Some(i) || (d.connected & BT_DEV_CONNECTED) != 0,
            );
        }
        if show == 0 {
            c.text(
                if powered {
                    "No devices found yet. Put peer in pairing mode and click Scan."
                } else if present {
                    "Bluetooth is currently off. Click 'Bluetooth: Off' to turn on."
                } else {
                    "Waiting for USB Bluetooth HCI (RTL8723DE BT or USB dongle)."
                },
                Tone::Muted,
            );
            c.text(
                "Supports Classic BR/EDR Inquiry, BLE Scan & SSP Just-Works pairing.",
                Tone::Secondary,
            );
        }
    });

    ui.card_fill(|c| {
        c.section_title("Device Connection Controls", Tone::Secondary);
        if let Some(sel) = ws.selected_bt.filter(|&i| i < ws.bt_count) {
            let d = &ws.bt_devs[sel];
            let mut ab = [0u8; 64];
            let mut aw = BufWriter::new(&mut ab);
            let _ = write!(
                aw,
                "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}  |  {}  |  RSSI {} dBm",
                d.bd_addr[5],
                d.bd_addr[4],
                d.bd_addr[3],
                d.bd_addr[2],
                d.bd_addr[1],
                d.bd_addr[0],
                bt_device_class_label(d.class_of_dev, d.connected),
                d.rssi
            );
            c.key_value("Selected:", core::str::from_utf8(aw.as_bytes()).unwrap_or("-"), Tone::Accent);
        } else {
            c.key_value(
                "Host Identity:",
                if powered { "ZirvOS Workstation (Discoverable & Connectable)" } else { "ZirvOS Workstation (Idle)" },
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
        "Ethernet & Network Time",
        "ZirvNet TCP/IP, DHCPv4, DNS, TLS 1.3 & SNTP network clock synchronization.",
    );
    data.net_ui.view(data.net, ui, ID_NET_BASE);

    ui.card(94, |c| {
        c.section_title("Wireless Summary (Manage in Wi-Fi & Bluetooth Tabs)", Tone::Accent);
        let mut wb = [0u8; 72];
        let mut ww = BufWriter::new(&mut wb);
        if data.wifi.present != 0 {
            let _ = write!(
                ww,
                "{} ({})",
                cstr_trim(&data.wifi.chip_name),
                if data.wifi.associated != 0 { cstr_trim(&data.wifi.ssid) } else { "Ready" }
            );
        } else {
            let _ = write!(ww, "RTL8723DE PCIe driver loaded (see Wi-Fi tab)");
        }
        c.key_value("Wi-Fi Radio:", core::str::from_utf8(ww.as_bytes()).unwrap_or("-"), Tone::Neutral);

        let mut bb = [0u8; 72];
        let mut bw = BufWriter::new(&mut bb);
        if data.bt.present != 0 {
            let _ = write!(
                bw,
                "{} ({})",
                cstr_trim(&data.bt.controller_name),
                if data.bt.powered != 0 { "Powered On" } else { "Off" }
            );
        } else {
            let _ = write!(bw, "USB Bluetooth HCI stack ready (see Bluetooth tab)");
        }
        c.key_value("Bluetooth:", core::str::from_utf8(bw.as_bytes()).unwrap_or("-"), Tone::Secondary);
    });

    ui.button(WidgetId(ID_NET_BASE + 2), "Sync Clock via Network Time (SNTP)", ButtonKind::Secondary, false);
}

fn view_devices(data: &SettingsViewData, ui: &mut Ui) {
    ui.page_header("Connected Devices & Input", "Pointer speed, NVMe/SATA drives, touchpad & hardware.");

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

    ui.card(126, |c| {
        c.section_title("Drives & Storage (NVMe + SATA + LiveCD)", Tone::Caution);
        for i in 0..data.disk_count.min(4) {
            let d = &data.disks[i];
            let mut buf = [0u8; 80];
            let mut bw = BufWriter::new(&mut buf);
            let _ = write!(
                bw,
                "{}  -  {}  ({} MB, {})",
                cstr_trim(&d.name),
                cstr_trim(&d.model),
                d.capacity_bytes / (1024 * 1024),
                cstr_trim(&d.driver)
            );
            c.text(core::str::from_utf8(bw.as_bytes()).unwrap_or(""), Tone::Neutral);
        }
        if data.disk_count == 0 {
            c.text("Running from live system image.", Tone::Muted);
        }
    });

    ui.card_fill(|c| {
        c.section_title("Input & PCIe Hardware", Tone::Accent);
        c.text("Keyboard (OEM F-keys) & Mouse/Touchpad (I2C-HID + PS/2)  -  Ready", Tone::Positive);
        for i in 0..data.device_count.min(5) {
            let d = &data.devices[i];
            let mut buf = [0u8; 80];
            let mut bw = BufWriter::new(&mut buf);
            let _ = write!(bw, "{}  ({})", cstr_trim(&d.class_name), cstr_trim(&d.vendor_name));
            c.text(core::str::from_utf8(bw.as_bytes()).unwrap_or(""), Tone::Secondary);
        }
    });
}

fn view_users(data: &SettingsViewData, ui: &mut Ui) {
    let s = data.session;
    let uname = cstr_trim(&s.username);
    let role_str = match s.role {
        2 => "Administrator",
        0 => "Live Guest",
        _ => "Standard User",
    };
    let elevated = s.admin_elevated != 0;

    ui.page_header(
        "Users, Permissions & Updates",
        "Multi-user accounts, scoped 'admin' elevation, LiveCD Installer & OTA updates.",
    );

    ui.status_banner(
        if uname.is_empty() { "Signed in as zirv" } else { uname },
        if elevated {
            "Scoped 'admin' privileges are currently ACTIVE."
        } else {
            "Running with standard privileges (use 'admin' command or toggle below)."
        },
        if elevated { Tone::Positive } else { Tone::Accent },
    );

    ui.card(110, |c| {
        c.section_title("Active Session", Tone::Accent);
        c.key_value("Account Role:", role_str, Tone::Neutral);
        c.key_value(
            "Admin Token:",
            if elevated { "Elevated (Scoped Capability)" } else { "Not Elevated" },
            if elevated { Tone::Positive } else { Tone::Muted },
        );
        c.key_value("Home Directory:", cstr_trim(&s.home_path), Tone::Secondary);
    });

    ui.button_row(&[
        (
            WidgetId(ID_USER_ADMIN_TOGGLE),
            if elevated { "Drop Admin Rights" } else { "Elevate Admin ('admin')" },
            if elevated { ButtonKind::Danger } else { ButtonKind::Primary },
            elevated,
        ),
        (WidgetId(ID_USER_LOCK), "Lock / Switch User", ButtonKind::Secondary, false),
    ]);

    ui.section_title("System Tools", Tone::Secondary);
    ui.button_row(&[
        (WidgetId(ID_OPEN_INSTALLER), "Install ZirvOS", ButtonKind::Positive, false),
        (WidgetId(ID_OPEN_UPDATER), "System Updates", ButtonKind::Secondary, false),
        (WidgetId(ID_OPEN_STORE), "App Store", ButtonKind::Secondary, false),
    ]);
}

fn view_about(data: &SettingsViewData, ui: &mut Ui) {
    let total_mb = (data.sys.total_ram_bytes / (1024 * 1024)).max(1);
    let total_gb_t = (total_mb * 10) / 1024;
    let connected = data.net.present != 0 && data.net.link_up != 0 && data.net.ip != [0; 4];
    let f = data.caps.features;

    ui.page_header("About This Computer", "System overview & runtime NASM hardware capability prober.");

    ui.card_fill(|c| {
        c.canvas(50, |comp, r| {
            let pal = comp.palette();
            comp.draw_zirvos_mark(r.x, r.y + 2, 44, pal.accent, false);
            let mut tb = [0u8; 28];
            let mut twb = BufWriter::new(&mut tb);
            let _ = write!(twb, "ZirvOS {}", zirvos_abi::ZIRVOS_VERSION_SHORT);
            let title = core::str::from_utf8(twb.as_bytes()).unwrap_or("ZirvOS");
            let tw = font_ui_15().measure_str(title);
            comp.draw_ui(r.x + 56, r.y + 6, title, pal.accent);
            comp.draw_beta_badge(r.x + 56 + tw + 8, r.y + 4);
            comp.draw_ui_clipped(
                r.x + 56,
                r.y + 26,
                r.x + r.w,
                "Crystal Glass Workstation  |  Runtime CPU/GPU Prober",
                pal.text_muted,
            );
        });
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

        let mut sb = [0u8; 72];
        let mut sw = BufWriter::new(&mut sb);
        let _ = write!(
            sw,
            "SSE2{}{}  |  AVX2: {}",
            if (f & CpuFeatFlags::SSE4_2) != 0 { "+SSE4.2+CRC32C" } else if (f & CpuFeatFlags::SSE4_1) != 0 { "+SSE4.1" } else { "" },
            if (f & CpuFeatFlags::ERMS) != 0 { "+ERMS" } else { "" },
            if (f & CpuFeatFlags::AVX2) != 0 { "Active (Optional)" } else { "Not Required (Safe)" }
        );
        c.key_value("CPU SIMD:", core::str::from_utf8(sw.as_bytes()).unwrap_or("SSE2"), Tone::Positive);

        let mut b2 = [0u8; 40];
        let mut w2 = BufWriter::new(&mut b2);
        let _ = write!(w2, "{}.{} GB", total_gb_t / 10, total_gb_t % 10);
        c.key_value("Memory:", core::str::from_utf8(w2.as_bytes()).unwrap_or("-"), Tone::Neutral);

        let mut b3 = [0u8; 48];
        let mut w3 = BufWriter::new(&mut b3);
        let _ = write!(w3, "{} x {} ({} Hz)", data.gpu.width, data.gpu.height, data.gpu.refresh_hz);
        c.key_value("Display:", core::str::from_utf8(w3.as_bytes()).unwrap_or("-"), Tone::Neutral);

        let mut b4 = [0u8; 48];
        let mut w4 = BufWriter::new(&mut b4);
        let _ = write!(w4, "{} drive(s)  |  {}", data.sys.disk_count, if connected { "Online" } else { "Offline" });
        c.key_value("Storage/Net:", core::str::from_utf8(w4.as_bytes()).unwrap_or("-"), Tone::Neutral);

        c.key_value(
            "UI Engine:",
            "Crystal Glass + ZirvFlux + ZirvSDK v2 (Zero External Crates)",
            Tone::Accent,
        );
    });
}
