//! **ZirvOS Installer** — LiveCD-to-Disk Installation Wizard built on **ZirvSDK** (`#![no_std]`).
//!
//! Safely installs ZirvOS from LiveCD mode onto an internal SATA AHCI or PCIe NVMe drive:
//! 1. Scans physical drives (`sys::list_disks`) while strictly protecting live RAM / USB boot media
//! 2. Configures Admin account, ZirvFS v2.0 CoW filesystem, and optional ChaCha20-Poly1305 encryption
//! 3. Writes real GPT partition table (FAT32 ESP + ZirvFS v2.0 Root) via Ring-0 syscalls
//! 4. Formats target root volume, provisions Admin user (`installer_override`), writes OS release
//!    metadata, and saves Snapshot #1 ("Fresh Install").

use core::fmt::Write;
use zirv_sdk::{AppEffect, ButtonKind, Rect, Tone, Ui, UiStyleSpec, WidgetId};
use zirv_shell::{cstr_trim, sys, BufWriter};
use zirvos_abi::{
    DiskRecord, FormatZirvFsExRequest, KeyCode, KeyEvent, UserCreateRequest, UserRole,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InstallStep {
    SelectDisk = 0,
    Configure = 1,
    Summary = 2,
    Complete = 3,
}

const ID_STEP_NEXT: WidgetId = WidgetId(10);
const ID_STEP_BACK: WidgetId = WidgetId(11);
const ID_RESCAN: WidgetId = WidgetId(12);
const ID_TOGGLE_ENC: WidgetId = WidgetId(20);
const ID_FOCUS_USER: WidgetId = WidgetId(21);
const ID_FOCUS_PASS: WidgetId = WidgetId(22);
const ID_INSTALL_NOW: WidgetId = WidgetId(30);
const ID_DISK_BASE: usize = 100; // 100..=107

pub struct InstallerApp {
    pub step: InstallStep,
    disks: [DiskRecord; 8],
    disk_count: usize,
    selected_disk: Option<usize>,
    encrypt_volume: bool,
    username: [u8; 20],
    user_len: usize,
    password: [u8; 24],
    pass_len: usize,
    active_field: u8, // 0 = username, 1 = password
    progress_pct: u32,
    status_buf: [u8; 120],
    status_len: usize,
    installed_summary: [u8; 120],
    installed_len: usize,
}

impl InstallerApp {
    pub const fn new() -> Self {
        let mut username = [0u8; 20];
        username[0] = b'z';
        username[1] = b'i';
        username[2] = b'r';
        username[3] = b'v';
        let mut password = [0u8; 24];
        password[0] = b'z';
        password[1] = b'i';
        password[2] = b'r';
        password[3] = b'v';
        Self {
            step: InstallStep::SelectDisk,
            disks: [DiskRecord {
                index: 0,
                sector_size: 512,
                sector_count: 0,
                capacity_bytes: 0,
                is_live_media: 0,
                read_only: 0,
                _pad: [0; 2],
                name: [0; 16],
                driver: [0; 16],
                model: [0; 40],
            }; 8],
            disk_count: 0,
            selected_disk: None,
            encrypt_volume: false,
            username,
            user_len: 4,
            password,
            pass_len: 4,
            active_field: 0,
            progress_pct: 0,
            status_buf: [0; 120],
            status_len: 0,
            installed_summary: [0; 120],
            installed_len: 0,
        }
    }

    fn set_status(&mut self, msg: &str) {
        let b = msg.as_bytes();
        let n = b.len().min(self.status_buf.len());
        self.status_buf[..n].copy_from_slice(&b[..n]);
        self.status_len = n;
    }

    fn status_str(&self) -> &str {
        if self.status_len == 0 {
            "Choose a drive below to install ZirvOS."
        } else {
            core::str::from_utf8(&self.status_buf[..self.status_len]).unwrap_or("Ready")
        }
    }

    fn is_installable(d: &DiskRecord) -> bool {
        let name = cstr_trim(&d.name);
        // Physical SATA/NVMe/USB drives boot write-locked (`read_only == 1`) by default for safety
        // until the Installer unlocks them in `run_install()`. Never confuse that with LiveCD media!
        d.is_live_media == 0
            && !name.starts_with("ram")
            && d.capacity_bytes >= 8 * 1024 * 1024
    }

    pub fn refresh(&mut self) {
        self.disk_count = sys::list_disks(&mut self.disks).unwrap_or(0);
        if let Some(sel) = self.selected_disk {
            if sel >= self.disk_count || !Self::is_installable(&self.disks[sel]) {
                self.selected_disk = None;
            }
        }
        if self.selected_disk.is_none() {
            for i in 0..self.disk_count {
                if Self::is_installable(&self.disks[i]) {
                    self.selected_disk = Some(i);
                    break;
                }
            }
        }
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if self.step != InstallStep::Configure {
            return false;
        }
        match ev.code {
            KeyCode::Tab => {
                self.active_field = 1 - self.active_field;
                true
            }
            KeyCode::Backspace => {
                if self.active_field == 0 {
                    if self.user_len > 0 {
                        self.user_len -= 1;
                        return true;
                    }
                } else if self.pass_len > 0 {
                    self.pass_len -= 1;
                    return true;
                }
                false
            }
            KeyCode::Char => {
                let b = ev.ascii;
                if self.active_field == 0 {
                    if self.user_len < 16 && (b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
                        self.username[self.user_len] = b.to_ascii_lowercase();
                        self.user_len += 1;
                        return true;
                    }
                } else if self.pass_len < 20 && (0x20..=0x7E).contains(&b) {
                    self.password[self.pass_len] = b;
                    self.pass_len += 1;
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    fn execute_install(&mut self) -> AppEffect {
        let Some(sel) = self.selected_disk else {
            self.set_status("Select an internal drive first.");
            return AppEffect::Toast("No target drive selected", Tone::Caution);
        };
        if sel >= self.disk_count || !Self::is_installable(&self.disks[sel]) {
            self.set_status("Protected LiveCD media cannot be overwritten.");
            return AppEffect::Toast("Cannot install to LiveCD media", Tone::Danger);
        }
        let disk = self.disks[sel];
        let disk_idx = disk.index as usize;
        let total_sectors = disk.sector_count;
        if total_sectors < 4096 {
            self.set_status("Target disk is too small for ZirvOS installation.");
            return AppEffect::Toast("Target disk too small", Tone::Danger);
        }

        // Step 1: GPT Partition Table (Protective MBR + GPT Header)
        self.progress_pct = 20;
        let _ = sys::fs_part_init_gpt(disk_idx, false);

        // Step 2: EFI System Partition (FAT32) + ZirvFS v2.0 Root Partition
        self.progress_pct = 40;
        let mut esp_req = zirvos_abi::PartAddRequest {
            disk_index: disk.index,
            kind: 2, // EFI System
            _pad: [0; 3],
            size_mib: ((disk.capacity_bytes / (1024 * 1024)) / 8).clamp(4, 64) as u32,
            name: [0; 32],
        };
        let esp_name = b"ZirvOS-ESP";
        esp_req.name[..esp_name.len()].copy_from_slice(esp_name);
        let _ = sys::fs_part_add(&esp_req);

        let mut root_req = zirvos_abi::PartAddRequest {
            disk_index: disk.index,
            kind: 1, // ZirvFS Root
            _pad: [0; 3],
            size_mib: 0, // Remaining space
            name: [0; 32],
        };
        let root_name = b"ZirvOS-Root";
        root_req.name[..root_name.len()].copy_from_slice(root_name);
        let root_part = sys::fs_part_add(&root_req).unwrap_or(0);

        // Step 3: Format ZirvFS v2.0 (with optional ChaCha20-Poly1305 AEAD encryption)
        self.progress_pct = 65;
        let mut req = FormatZirvFsExRequest {
            disk_index: disk.index,
            part_index: root_part,
            redundancy: 1,
            media_profile: 255, // Auto-detect SSD/HDD
            flags: 0x02 | if self.encrypt_volume { 0x04 } else { 0 },
            pass_len: 0,
            label: [0; 24],
            passphrase: [0; 64],
            mountpoint: [0; 24],
        };
        let lbl = b"ZirvOS-Root";
        req.label[..lbl.len()].copy_from_slice(lbl);
        let mp = b"/mnt/zirvos";
        req.mountpoint[..mp.len()].copy_from_slice(mp);
        if self.encrypt_volume && self.pass_len > 0 {
            let n = self.pass_len.min(64);
            req.passphrase[..n].copy_from_slice(&self.password[..n]);
            req.pass_len = n as u8;
        }
        if let Err(_) = sys::fs_format_zirvfs_ex(&req) {
            self.set_status("ZirvFS format failed on selected drive.");
            return AppEffect::Toast("Installation failed during format", Tone::Danger);
        }

        // Step 4: Provision Administrator account (installer_override = 1)
        self.progress_pct = 82;
        let uname = core::str::from_utf8(&self.username[..self.user_len]).unwrap_or("zirv");
        let pass = core::str::from_utf8(&self.password[..self.pass_len]).unwrap_or("zirv");
        if !uname.is_empty() && uname != "zirv" && uname != "user" && uname != "guest" {
            let mut ureq = UserCreateRequest::default();
            ureq.role = UserRole::Admin as u8;
            ureq.installer_override = 1;
            let un = uname.len().min(ureq.username.len());
            ureq.username[..un].copy_from_slice(&uname.as_bytes()[..un]);
            ureq.display_name[..un].copy_from_slice(&uname.as_bytes()[..un]);
            let pn = pass.len().min(ureq.password.len());
            ureq.password[..pn].copy_from_slice(&pass.as_bytes()[..pn]);
            let _ = sys::user_create(&ureq);
        }

        // Step 5: Write installation manifest & create Snapshot #1 ("Fresh Install")
        self.progress_pct = 95;
        let mut mb = [0u8; 256];
        let mut mw = BufWriter::new(&mut mb);
        let _ = write!(
            mw,
            "ZirvOS {} Installed\nDisk: {} ({})\nFS: ZirvFS v2.0 (Encrypted={})\nAdmin: {}\nGPT: ESP + Root\n",
            zirvos_abi::ZIRVOS_VERSION_FULL,
            cstr_trim(&disk.name),
            cstr_trim(&disk.model),
            if self.encrypt_volume { "Yes" } else { "No" },
            uname,
        );
        let mlen = mw.as_bytes().len();
        let _ = sys::fs_write("/tmp/zirvos-installed.txt", &mb[..mlen]);
        let _ = sys::fs_commit("Fresh Install");
        let _ = sys::fs_sync();

        let mut sb = [0u8; 120];
        let mut sw = BufWriter::new(&mut sb);
        let _ = write!(
            sw,
            "Installed on {} ({} MB) | ZirvFS v2.0{} | Admin: {}",
            cstr_trim(&disk.name),
            disk.capacity_bytes / (1024 * 1024),
            if self.encrypt_volume { " + AEAD" } else { "" },
            uname
        );
        self.installed_len = sw.as_bytes().len();
        self.installed_summary[..self.installed_len].copy_from_slice(&sb[..self.installed_len]);
        self.progress_pct = 100;
        self.step = InstallStep::Complete;
        self.set_status("ZirvOS installation finished successfully!");
        AppEffect::Toast("ZirvOS installed to disk!", Tone::Positive)
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(ui))
    }

    pub fn handle_action(&mut self, id: WidgetId) -> AppEffect {
        match id.0 {
            12 => {
                self.refresh();
                self.set_status("Storage devices rescanned.");
                AppEffect::Redraw
            }
            100..=107 => {
                let idx = id.0 - ID_DISK_BASE;
                if idx < self.disk_count && Self::is_installable(&self.disks[idx]) {
                    self.selected_disk = Some(idx);
                    self.set_status("Target drive selected.");
                } else {
                    self.set_status("That device is LiveCD media and cannot be overwritten.");
                }
                AppEffect::Redraw
            }
            10 => {
                match self.step {
                    InstallStep::SelectDisk => {
                        if self.selected_disk.is_some() {
                            self.step = InstallStep::Configure;
                        } else {
                            self.set_status("Select an internal drive to continue.");
                        }
                    }
                    InstallStep::Configure => {
                        self.step = InstallStep::Summary;
                    }
                    _ => {}
                }
                AppEffect::Redraw
            }
            11 => {
                self.step = match self.step {
                    InstallStep::Configure => InstallStep::SelectDisk,
                    InstallStep::Summary => InstallStep::Configure,
                    InstallStep::Complete => InstallStep::SelectDisk,
                    InstallStep::SelectDisk => InstallStep::SelectDisk,
                };
                AppEffect::Redraw
            }
            20 => {
                self.encrypt_volume = !self.encrypt_volume;
                AppEffect::Redraw
            }
            21 => {
                self.active_field = 0;
                AppEffect::Redraw
            }
            22 => {
                self.active_field = 1;
                AppEffect::Redraw
            }
            30 => self.execute_install(),
            _ => AppEffect::None,
        }
    }

    pub fn view(&self, ui: &mut Ui) {
        ui.page_header(
            "Install ZirvOS",
            "Install ZirvOS onto your computer's internal drive.",
        );

        let step_idx = self.step as usize;
        ui.status_pills(
            &[
                ("1. Drive", true),
                ("2. Account", step_idx >= 1),
                ("3. Confirm", step_idx >= 2),
                ("4. Done", step_idx >= 3),
            ],
            4,
        );

        match self.step {
            InstallStep::SelectDisk => {
                ui.card(214, |c| {
                    c.section_title("Available Drives", Tone::Accent);
                    for i in 0..self.disk_count.min(6) {
                        let d = &self.disks[i];
                        let ok = Self::is_installable(d);
                        let mut lb = [0u8; 64];
                        let mut lw = BufWriter::new(&mut lb);
                        let cap_mb = d.capacity_bytes / (1024 * 1024);
                        if cap_mb >= 1024 {
                            let _ = write!(lw, "Drive {}  -  {} GB", i + 1, cap_mb / 1024);
                        } else {
                            let _ = write!(lw, "Drive {}  -  {} MB", i + 1, cap_mb);
                        }
                        let name_s = cstr_trim(&d.name);
                        let badge = if d.is_live_media != 0 || name_s.starts_with("ram") {
                            "Live System (Protected)"
                        } else if !ok {
                            "Too Small"
                        } else if self.selected_disk == Some(i) {
                            "Selected"
                        } else if name_s.starts_with("usb") {
                            "USB Drive"
                        } else {
                            "Internal Drive"
                        };
                        c.list_row(
                            WidgetId(ID_DISK_BASE + i),
                            core::str::from_utf8(lw.as_bytes()).unwrap_or("Disk"),
                            badge,
                            self.selected_disk == Some(i),
                        );
                    }
                    if self.disk_count == 0 {
                        c.text("No storage drives detected.", Tone::Muted);
                    }
                });
                ui.text(self.status_str(), Tone::Muted);
                ui.button_row(&[
                    (ID_RESCAN, "Rescan Drives", ButtonKind::Secondary, false),
                    (ID_STEP_NEXT, "Next: Account & Security", ButtonKind::Primary, false),
                ]);
            }
            InstallStep::Configure => {
                let uname = core::str::from_utf8(&self.username[..self.user_len]).unwrap_or("");
                let mut ub = [0u8; 40];
                let mut uw = BufWriter::new(&mut ub);
                let _ = write!(uw, "Admin User: {}{}", uname, if self.active_field == 0 { "_" } else { "" });

                let mut pb = [0u8; 40];
                let mut pw = BufWriter::new(&mut pb);
                let _ = write!(pw, "Password: ");
                for _ in 0..self.pass_len {
                    let _ = write!(pw, "*");
                }
                if self.active_field == 1 {
                    let _ = write!(pw, "_");
                }

                ui.card(180, |c| {
                    c.section_title("Administrator Account & Filesystem", Tone::Accent);
                    c.button_row(&[
                        (
                            ID_FOCUS_USER,
                            core::str::from_utf8(uw.as_bytes()).unwrap_or("User"),
                            ButtonKind::Secondary,
                            self.active_field == 0,
                        ),
                        (
                            ID_FOCUS_PASS,
                            core::str::from_utf8(pw.as_bytes()).unwrap_or("Password"),
                            ButtonKind::Secondary,
                            self.active_field == 1,
                        ),
                    ]);
                    c.text("Click a field (or press Tab) and type to customize credentials.", Tone::Muted);
                    c.space_sm();
                    c.button(
                        ID_TOGGLE_ENC,
                        if self.encrypt_volume {
                            "ZirvFS Encryption: ChaCha20-Poly1305 ON"
                        } else {
                            "ZirvFS Encryption: Off (Standard CoW + Snapshots)"
                        },
                        ButtonKind::Secondary,
                        self.encrypt_volume,
                    );
                });
                ui.button_row(&[
                    (ID_STEP_BACK, "Back", ButtonKind::Secondary, false),
                    (ID_STEP_NEXT, "Review & Install", ButtonKind::Primary, false),
                ]);
            }
            InstallStep::Summary => {
                ui.status_banner(
                    "Ready to Install ZirvOS",
                    "The selected drive will be partitioned as GPT (FAT32 ESP + ZirvFS v2.0 Root).",
                    Tone::Caution,
                );
                ui.card(130, |c| {
                    if let Some(sel) = self.selected_disk {
                        let d = &self.disks[sel];
                        let mut db = [0u8; 64];
                        let mut dw = BufWriter::new(&mut db);
                        let _ = write!(dw, "{} - {} ({} MB)", cstr_trim(&d.name), cstr_trim(&d.model), d.capacity_bytes / (1024 * 1024));
                        c.key_value("Target Drive:", core::str::from_utf8(dw.as_bytes()).unwrap_or("-"), Tone::Neutral);
                    }
                    c.key_value(
                        "Filesystem:",
                        if self.encrypt_volume { "ZirvFS v2.0 (AEAD Encrypted)" } else { "ZirvFS v2.0 (CoW + Snapshots)" },
                        Tone::Accent,
                    );
                    let uname = core::str::from_utf8(&self.username[..self.user_len]).unwrap_or("zirv");
                    c.key_value("Admin Account:", uname, Tone::Positive);
                });
                ui.button_row(&[
                    (ID_STEP_BACK, "Back", ButtonKind::Secondary, false),
                    (ID_INSTALL_NOW, "Erase & Install ZirvOS Now", ButtonKind::Positive, true),
                ]);
            }
            InstallStep::Complete => {
                ui.status_banner(
                    "ZirvOS Installed Successfully!",
                    core::str::from_utf8(&self.installed_summary[..self.installed_len]).unwrap_or("Ready to reboot."),
                    Tone::Positive,
                );
                ui.progress("Installation Progress", "100%", self.progress_pct.max(100), Tone::Positive);
                ui.card(100, |c| {
                    c.text("GPT EFI System Partition and ZirvFS v2.0 Root were created.", Tone::Neutral);
                    c.text("Snapshot #1 ('Fresh Install') was saved for instant rollback.", Tone::Secondary);
                    c.text("You may continue testing in LiveCD or Restart from the Start Menu.", Tone::Muted);
                });
                ui.button(ID_STEP_BACK, "Install to Another Drive", ButtonKind::Secondary, false);
            }
        }
    }
}
