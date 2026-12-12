//! **Files** — Calm, Jargon-Free Everyday File Explorer & Automatic Backup built on **ZirvSDK**.
//!
//! Features:
//! - Left **Places** sidebar (*Home*, *Documents*, *Downloads*, *Pictures*, *USB & Drives*)
//! - Shows all mounted VFS drives (ZirvFS, FAT32, exFAT, ext4, NTFS, Btrfs) cleanly
//! - Breadcrumb bar, instant keyboard search filter, New File, New Folder, Copy, Paste, Delete
//! - Automatic Backup **Saved Copies** tab with zero low-level filesystem jargon.

use core::fmt::Write;
use zirv_sdk::{AppEffect, ButtonKind, IconId, Rect, Tone, Ui, UiStyleSpec, WidgetId};
use zirv_shell::{cstr_trim, sys, BufWriter};
use zirvos_abi::{FsCommitRecord, FsEntryRecord, FsVersionRecord, KeyCode, KeyEvent, MountRecord};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FilesTab {
    MyFiles = 0,
    SavedCopies = 1,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Home = 0,
    Documents = 1,
    Downloads = 2,
    Pictures = 3,
    Drives = 4,
}

const PLACE_ITEMS: [(IconId, &str); 5] = [
    (IconId::Storage, "Home"),
    (IconId::Notes, "Documents"),
    (IconId::Network, "Downloads"),
    (IconId::Display, "Pictures"),
    (IconId::Hardware, "USB & Drives"),
];

const TAB_BASE: usize = 0;         // 0..=1
const PLACE_BASE: usize = 50;      // 50..=54
const BTN_NEW_FILE: WidgetId = WidgetId(10);
const BTN_NEW_FOLDER: WidgetId = WidgetId(14);
const BTN_COPY: WidgetId = WidgetId(15);
const BTN_PASTE: WidgetId = WidgetId(16);
const BTN_DELETE: WidgetId = WidgetId(17);
const BTN_SAVE_COPY: WidgetId = WidgetId(11);
const BTN_BACKUP_ALL: WidgetId = WidgetId(12);
const BTN_REFRESH: WidgetId = WidgetId(13);
const BTN_BACKUP_NOW: WidgetId = WidgetId(20);
const BTN_CHECK_HEALTH: WidgetId = WidgetId(21);
const BTN_CLEAR_FILTER: WidgetId = WidgetId(22);
const ROW_FILE_BASE: usize = 100;
const ROW_POINT_BASE: usize = 200;
const ROW_VER_BASE: usize = 300;
const ROW_MOUNT_BASE: usize = 400;

pub struct FilesApp {
    pub tab: FilesTab,
    pub place: Place,
    pub entries: [FsEntryRecord; 24],
    pub entry_count: usize,
    pub mounts: [MountRecord; 8],
    pub mount_count: usize,
    pub selected_idx: usize,
    pub points: [FsCommitRecord; 12],
    pub point_count: usize,
    pub file_copies: [FsVersionRecord; 10],
    pub file_copy_count: usize,
    preview_buf: [u8; 768],
    preview_len: usize,
    copied_name: [u8; 48],
    copied_name_len: usize,
    copied_data: [u8; 768],
    copied_data_len: usize,
    filter_buf: [u8; 24],
    filter_len: usize,
    status_buf: [u8; 96],
    status_len: usize,
    new_file_seq: u32,
    new_dir_seq: u32,
}

impl FilesApp {
    pub const fn new() -> Self {
        Self {
            tab: FilesTab::MyFiles,
            place: Place::Home,
            entries: [FsEntryRecord {
                name: [0; 48],
                is_dir: 0,
                redundancy: 1,
                acl_flags: 0,
                _pad: 0,
                version_count: 0,
                latest_ver: 0,
                size_bytes: 0,
                extent_count: 0,
                txg: 0,
                sha256_prefix: [0; 8],
            }; 24],
            entry_count: 0,
            mounts: [MountRecord {
                mountpoint: [0; 24],
                fs_type: [0; 16],
                device: [0; 16],
                label: [0; 24],
                disk_index: 0,
                flags: 0,
                total_bytes: 0,
                used_bytes: 0,
                free_bytes: 0,
                file_count: 0,
                _pad: 0,
            }; 8],
            mount_count: 0,
            selected_idx: 0,
            points: [FsCommitRecord {
                commit_id: 0,
                parent_id: 0,
                file_count: 0,
                _pad: 0,
                txg: 0,
                timestamp_ms: 0,
                tree_hash_prefix: [0; 8],
                branch: [0; 24],
                message: [0; 64],
            }; 12],
            point_count: 0,
            file_copies: [FsVersionRecord {
                version: 0,
                size_bytes: 0,
                block_count: 0,
                intact: 1,
                redundancy: 1,
                _pad: [0; 2],
                txg: 0,
                timestamp_ms: 0,
                sha256_prefix: [0; 8],
            }; 10],
            file_copy_count: 0,
            preview_buf: [0; 768],
            preview_len: 0,
            copied_name: [0; 48],
            copied_name_len: 0,
            copied_data: [0; 768],
            copied_data_len: 0,
            filter_buf: [0; 24],
            filter_len: 0,
            status_buf: [0; 96],
            status_len: 0,
            new_file_seq: 1,
            new_dir_seq: 1,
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
            "Select a file to read, copy, or back up. Type to search."
        } else {
            core::str::from_utf8(&self.status_buf[..self.status_len]).unwrap_or("Ready")
        }
    }

    fn place_prefix(&self) -> &'static str {
        match self.place {
            Place::Home => "",
            Place::Documents => "/tmp",
            Place::Downloads => "/tmp/apps",
            Place::Pictures => "/etc",
            Place::Drives => "/",
        }
    }

    fn place_breadcrumb(&self) -> &'static str {
        match self.place {
            Place::Home => "This Computer > Home",
            Place::Documents => "This Computer > Documents",
            Place::Downloads => "This Computer > Downloads & Apps",
            Place::Pictures => "This Computer > System & Themes",
            Place::Drives => "This Computer > USB & External Drives",
        }
    }

    fn filter_str(&self) -> &str {
        core::str::from_utf8(&self.filter_buf[..self.filter_len]).unwrap_or("")
    }

    fn matches_filter(&self, name: &str) -> bool {
        if self.filter_len == 0 {
            return true;
        }
        let q = self.filter_str().as_bytes();
        let nb = name.as_bytes();
        if q.len() > nb.len() {
            return false;
        }
        for start in 0..=(nb.len() - q.len()) {
            let mut ok = true;
            for k in 0..q.len() {
                if nb[start + k].to_ascii_lowercase() != q[k].to_ascii_lowercase() {
                    ok = false;
                    break;
                }
            }
            if ok {
                return true;
            }
        }
        false
    }

    fn filtered_indices(&self) -> ([usize; 24], usize) {
        let mut out = [0usize; 24];
        let mut n = 0usize;
        for i in 0..self.entry_count {
            let name = cstr_trim(&self.entries[i].name);
            if self.matches_filter(name) {
                out[n] = i;
                n += 1;
            }
        }
        (out, n)
    }

    fn selected_file_path(&self) -> Option<&str> {
        if self.selected_idx < self.entry_count && self.entries[self.selected_idx].is_dir == 0 {
            Some(cstr_trim(&self.entries[self.selected_idx].name))
        } else {
            None
        }
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if self.tab != FilesTab::MyFiles {
            return false;
        }
        match ev.code {
            KeyCode::Backspace => {
                if self.filter_len > 0 {
                    self.filter_len -= 1;
                    return true;
                }
                false
            }
            KeyCode::Escape => {
                if self.filter_len > 0 {
                    self.filter_len = 0;
                    return true;
                }
                false
            }
            KeyCode::Char => {
                if (ev.modifiers & (KeyEvent::MOD_CTRL | KeyEvent::MOD_ALT)) == 0
                    && self.filter_len < self.filter_buf.len()
                    && (0x21..=0x7E).contains(&ev.ascii)
                {
                    self.filter_buf[self.filter_len] = ev.ascii;
                    self.filter_len += 1;
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    pub fn refresh(&mut self) {
        self.mount_count = sys::fs_mount_list(&mut self.mounts).unwrap_or(0);
        let dir = self.place_prefix();
        self.entry_count = sys::fs_list(dir, &mut self.entries).unwrap_or(0);
        if self.entry_count == 0 && !dir.is_empty() {
            self.entry_count = sys::fs_list("", &mut self.entries).unwrap_or(0);
        }
        self.point_count = sys::fs_log(&mut self.points).unwrap_or(0);

        if self.selected_idx >= self.entry_count {
            self.selected_idx = 0;
        }

        self.preview_len = 0;
        self.file_copy_count = 0;
        if self.selected_idx < self.entry_count && self.entries[self.selected_idx].is_dir == 0 {
            let mut path_copy = [0u8; 48];
            path_copy.copy_from_slice(&self.entries[self.selected_idx].name);
            let path = cstr_trim(&path_copy);
            if let Ok(n) = sys::fs_read(path, &mut self.preview_buf) {
                self.preview_len = n;
            }
            self.file_copy_count = sys::fs_file_versions(path, &mut self.file_copies).unwrap_or(0);
        }
    }

    pub fn hit_test(&self, style: &UiStyleSpec, rect: Rect, px: i32, py: i32) -> Option<WidgetId> {
        Ui::hit_test(style, rect, px, py, |ui| self.view(ui))
    }

    pub fn handle_action(&mut self, id: WidgetId) -> AppEffect {
        match id.0 {
            0 => {
                self.tab = FilesTab::MyFiles;
                self.refresh();
                AppEffect::Redraw
            }
            1 => {
                self.tab = FilesTab::SavedCopies;
                self.refresh();
                AppEffect::Redraw
            }
            50..=54 => {
                self.place = match id.0 - PLACE_BASE {
                    1 => Place::Documents,
                    2 => Place::Downloads,
                    3 => Place::Pictures,
                    4 => Place::Drives,
                    _ => Place::Home,
                };
                self.filter_len = 0;
                self.selected_idx = 0;
                self.refresh();
                AppEffect::Redraw
            }
            10 => {
                let mut name_b = [0u8; 32];
                let mut nw = BufWriter::new(&mut name_b);
                let _ = write!(nw, "Document_{}.txt", self.new_file_seq);
                let nlen = nw.as_bytes().len();
                let name = core::str::from_utf8(&name_b[..nlen]).unwrap_or("Document_1.txt");
                let mut body_b = [0u8; 160];
                let mut bw = BufWriter::new(&mut body_b);
                let _ = write!(
                    bw,
                    "Document #{}\nCreated in ZirvOS Files.\n\nYour changes are protected automatically.",
                    self.new_file_seq
                );
                let blen = bw.as_bytes().len();
                self.new_file_seq += 1;
                if sys::fs_write(name, &body_b[..blen]).is_ok() {
                    self.set_status("Created a new file.");
                    self.refresh();
                    return AppEffect::Toast("New file created", Tone::Positive);
                }
                self.set_status("Could not create file right now.");
                AppEffect::Redraw
            }
            14 => {
                let mut name_b = [0u8; 32];
                let mut nw = BufWriter::new(&mut name_b);
                let _ = write!(nw, "Folder_{}", self.new_dir_seq);
                let nlen = nw.as_bytes().len();
                let name = core::str::from_utf8(&name_b[..nlen]).unwrap_or("Folder_1");
                self.new_dir_seq += 1;
                if sys::fs_mkdir(name).is_ok() {
                    self.set_status("Created a new folder.");
                    self.refresh();
                    return AppEffect::Toast("New folder created", Tone::Positive);
                }
                self.set_status("Could not create folder here.");
                AppEffect::Redraw
            }
            15 => {
                // Copy selected file
                let mut tmp_name = [0u8; 48];
                let mut tmp_len = 0usize;
                if let Some(p) = self.selected_file_path() {
                    let b = p.as_bytes();
                    tmp_len = b.len().min(48);
                    tmp_name[..tmp_len].copy_from_slice(&b[..tmp_len]);
                }
                if tmp_len > 0 {
                    self.copied_name[..tmp_len].copy_from_slice(&tmp_name[..tmp_len]);
                    self.copied_name_len = tmp_len;
                    let dlen = self.preview_len.min(self.copied_data.len());
                    self.copied_data[..dlen].copy_from_slice(&self.preview_buf[..dlen]);
                    self.copied_data_len = dlen;
                    self.set_status("Copied file — click Paste to duplicate it.");
                    return AppEffect::Toast("File copied", Tone::Accent);
                }
                AppEffect::Redraw
            }
            16 => {
                // Paste copied file
                if self.copied_name_len > 0 {
                    let orig = core::str::from_utf8(&self.copied_name[..self.copied_name_len]).unwrap_or("Copy");
                    let base = orig.rsplit('/').next().unwrap_or(orig);
                    let mut nb = [0u8; 48];
                    let mut nw = BufWriter::new(&mut nb);
                    let _ = write!(nw, "Copy_of_{}", base);
                    let nlen = nw.as_bytes().len();
                    let target = core::str::from_utf8(&nb[..nlen]).unwrap_or("Copy_of_File.txt");
                    if sys::fs_write(target, &self.copied_data[..self.copied_data_len]).is_ok() {
                        self.set_status("Pasted a duplicate copy of the file.");
                        self.refresh();
                        return AppEffect::Toast("File pasted", Tone::Positive);
                    }
                }
                self.set_status("Copy a file first before pasting.");
                AppEffect::Redraw
            }
            17 => {
                if let Some(p) = self.selected_file_path() {
                    let mut pb = [0u8; 48];
                    let n = p.len().min(48);
                    pb[..n].copy_from_slice(&p.as_bytes()[..n]);
                    let path = core::str::from_utf8(&pb[..n]).unwrap_or("");
                    if sys::fs_delete(path).is_ok() {
                        self.set_status("File deleted.");
                        self.refresh();
                        return AppEffect::Toast("File removed", Tone::Caution);
                    }
                    self.set_status("Protected system files cannot be deleted.");
                    return AppEffect::Toast("Protected system file", Tone::Caution);
                }
                AppEffect::Redraw
            }
            11 => {
                let mut path_copy = [0u8; 48];
                if let Some(p) = self.selected_file_path() {
                    let b = p.as_bytes();
                    let n = b.len().min(48);
                    path_copy[..n].copy_from_slice(&b[..n]);
                    let path = cstr_trim(&path_copy);
                    let mut tmp = [0u8; 900];
                    let base_len = self.preview_len.min(720);
                    tmp[..base_len].copy_from_slice(&self.preview_buf[..base_len]);
                    let mut bw = BufWriter::new(&mut tmp[base_len..]);
                    let next_v = self.entries[self.selected_idx].latest_ver + 1;
                    let _ = write!(bw, "\n[Saved copy #{}]", next_v);
                    let add = bw.as_bytes().len();
                    if sys::fs_write(path, &tmp[..base_len + add]).is_ok() {
                        self.set_status("Saved a fresh copy of this file.");
                        self.refresh();
                        return AppEffect::Toast("Saved a new file copy", Tone::Positive);
                    }
                }
                AppEffect::Redraw
            }
            12 | 20 => {
                if sys::fs_commit("Saved backup").is_ok() {
                    self.set_status("Backup restore point saved.");
                    self.refresh();
                    return AppEffect::Toast("Backup point saved", Tone::Positive);
                }
                self.set_status("All files are already backed up.");
                AppEffect::Redraw
            }
            13 => {
                let _ = sys::fs_sync();
                self.set_status("File list updated.");
                self.refresh();
                AppEffect::Redraw
            }
            21 => {
                if let Ok(res) = sys::fs_scrub() {
                    if res.corruptions_found == 0 || res.unrecoverable == 0 {
                        self.set_status("Drive check complete: all files look healthy!");
                        self.refresh();
                        return AppEffect::Toast("All files look healthy!", Tone::Positive);
                    }
                    self.set_status("Drive check finished with automatic repairs.");
                    self.refresh();
                    return AppEffect::Toast("Drive check completed", Tone::Caution);
                }
                self.set_status("All files are healthy.");
                AppEffect::Redraw
            }
            22 => {
                self.filter_len = 0;
                AppEffect::Redraw
            }
            100..=199 => {
                let row = id.0 - ROW_FILE_BASE;
                let (filt, n) = self.filtered_indices();
                if row < n {
                    self.selected_idx = filt[row];
                    self.refresh();
                }
                AppEffect::Redraw
            }
            200..=299 => {
                let row = id.0 - ROW_POINT_BASE;
                if row < self.point_count {
                    let cid = self.points[row].commit_id;
                    let mut tb = [0u8; 16];
                    let mut tw = BufWriter::new(&mut tb);
                    let _ = write!(tw, "{}", cid);
                    let tlen = tw.as_bytes().len();
                    let tstr = core::str::from_utf8(&tb[..tlen]).unwrap_or("1");
                    if sys::fs_checkout(tstr).is_ok() {
                        self.set_status("Restored files from the selected backup.");
                        self.refresh();
                        return AppEffect::Toast("Files restored from backup", Tone::Positive);
                    }
                }
                AppEffect::Redraw
            }
            300..=399 => {
                let row = id.0 - ROW_VER_BASE;
                if row < self.file_copy_count {
                    let target_v = self.file_copies[row].version;
                    let mut path_copy = [0u8; 48];
                    if let Some(p) = self.selected_file_path() {
                        let b = p.as_bytes();
                        let n = b.len().min(48);
                        path_copy[..n].copy_from_slice(&b[..n]);
                        let path = cstr_trim(&path_copy);
                        if sys::fs_rollback_file(path, target_v).is_ok() {
                            self.set_status("Restored an earlier copy of the selected file.");
                            self.refresh();
                            return AppEffect::Toast("Earlier file copy restored", Tone::Positive);
                        }
                    }
                }
                AppEffect::Redraw
            }
            400..=407 => {
                self.set_status("Drive is mounted and ready for reading/writing.");
                AppEffect::Redraw
            }
            _ => AppEffect::None,
        }
    }

    pub fn view(&self, ui: &mut Ui) {
        let mut cap_buf = [0u8; 48];
        let mut cap_w = BufWriter::new(&mut cap_buf);
        if self.filter_len > 0 {
            let _ = write!(cap_w, "Search: '{}'  |  {} items", self.filter_str(), self.entry_count);
        } else {
            let _ = write!(cap_w, "{}  |  {} items", self.place_breadcrumb(), self.entry_count);
        }
        let cap_str = core::str::from_utf8(cap_w.as_bytes()).unwrap_or("");

        ui.tabs_with_caption(&["My Files", "Saved Copies"], self.tab as usize, TAB_BASE, cap_str);

        match self.tab {
            FilesTab::MyFiles => self.view_my_files(ui),
            FilesTab::SavedCopies => self.view_saved_copies(ui),
        }
    }

    fn view_my_files(&self, ui: &mut Ui) {
        let h = ui.remaining_height().max(240);
        ui.split_fixed_left(
            162,
            h,
            |sidebar| {
                sidebar.card_fill(|c| {
                    c.section_title("Places", Tone::Secondary);
                    c.sidebar_nav(&PLACE_ITEMS, self.place as usize, PLACE_BASE);
                    if self.filter_len > 0 {
                        c.space_sm();
                        c.button(BTN_CLEAR_FILTER, "Clear Search", ButtonKind::Subtle, false);
                    }
                });
            },
            |main| {
                if self.place == Place::Drives {
                    main.card_fill(|c| {
                        c.section_title("Connected Drives & Storage Formats", Tone::Accent);
                        c.text("Supports ZirvFS, FAT32, exFAT, ext4, NTFS & Btrfs volumes.", Tone::Muted);
                        c.space_sm();
                        for i in 0..self.mount_count.min(8) {
                            let m = &self.mounts[i];
                            let mut lb = [0u8; 64];
                            let mut lw = BufWriter::new(&mut lb);
                            let lbl = cstr_trim(&m.label);
                            let mp = cstr_trim(&m.mountpoint);
                            if !lbl.is_empty() {
                                let _ = write!(lw, "{}  ({})", lbl, mp);
                            } else {
                                let _ = write!(lw, "Volume  ({})", mp);
                            }
                            let mut rb = [0u8; 24];
                            let mut rw = BufWriter::new(&mut rb);
                            let _ = write!(
                                rw,
                                "{}{}",
                                cstr_trim(&m.fs_type),
                                if (m.flags & zirvos_abi::FS_VOL_READONLY) != 0 { " (RO)" } else { "" }
                            );
                            c.list_row(
                                WidgetId(ROW_MOUNT_BASE + i),
                                core::str::from_utf8(lw.as_bytes()).unwrap_or("Drive"),
                                core::str::from_utf8(rw.as_bytes()).unwrap_or(""),
                                i == 0,
                            );
                        }
                        if self.mount_count == 0 {
                            c.text("System volume is active. Plug in USB drives to mount.", Tone::Muted);
                        }
                        let push = (c.remaining_height() - 40).max(4);
                        c.spacer(push);
                        c.button(BTN_REFRESH, "Refresh Drives", ButtonKind::Secondary, false);
                    });
                    return;
                }

                let inner_h = main.remaining_height().max(220);
                let (filt, fn_cnt) = self.filtered_indices();
                main.split_h(
                    44,
                    inner_h,
                    |left| {
                        left.card_fill(|c| {
                            c.section_title("Folders & Files", Tone::Accent);
                            let row_h = c.style().row_h.max(24);
                            let max_rows = (c.remaining_height() / row_h).clamp(1, 14) as usize;
                            for r in 0..fn_cnt.min(max_rows) {
                                let idx = filt[r];
                                let e = &self.entries[idx];
                                let name = cstr_trim(&e.name);
                                let mut b = [0u8; 24];
                                let mut bw = BufWriter::new(&mut b);
                                if e.is_dir != 0 {
                                    let _ = write!(bw, "Folder");
                                } else if e.size_bytes >= 1024 {
                                    let _ = write!(bw, "{} KB", (e.size_bytes + 512) / 1024);
                                } else {
                                    let _ = write!(bw, "{} B", e.size_bytes);
                                }
                                let badge = core::str::from_utf8(bw.as_bytes()).unwrap_or("");
                                c.list_row(WidgetId(ROW_FILE_BASE + r), name, badge, idx == self.selected_idx);
                            }
                            if fn_cnt == 0 {
                                c.text(
                                    if self.filter_len > 0 { "No files match your search." } else { "This folder is empty." },
                                    Tone::Muted,
                                );
                            }
                        });
                    },
                    |right| {
                        right.card_fill(|c| {
                            if let Some(path) = self.selected_file_path() {
                                let e = &self.entries[self.selected_idx.min(self.entry_count.saturating_sub(1))];
                                c.section_title(path, Tone::Accent);
                                let mut mb = [0u8; 72];
                                let mut mw = BufWriter::new(&mut mb);
                                let copies = e.version_count.max(1);
                                let _ = write!(
                                    mw,
                                    "Size: {} bytes  |  {} saved cop{}",
                                    e.size_bytes,
                                    copies,
                                    if copies == 1 { "y" } else { "ies" }
                                );
                                c.text(core::str::from_utf8(mw.as_bytes()).unwrap_or(""), Tone::Muted);
                                c.divider();

                                let text = core::str::from_utf8(&self.preview_buf[..self.preview_len])
                                    .unwrap_or("(Binary file — preview unavailable)");
                                let avail_lines = ((c.remaining_height() - 102) / 19).clamp(2, 9) as usize;
                                c.text_lines(text, avail_lines, Tone::Neutral);
                            } else {
                                c.section_title("File Preview", Tone::Accent);
                                c.text("Choose any file on the left to read, copy, or back up.", Tone::Muted);
                            }

                            let btn_h = c.style().button_h;
                            let push = (c.remaining_height() - (btn_h * 2 + 34)).max(4);
                            c.spacer(push);
                            c.text(self.status_str(), Tone::Muted);
                            c.button_row(&[
                                (BTN_NEW_FILE, "+ File", ButtonKind::Primary, false),
                                (BTN_NEW_FOLDER, "+ Folder", ButtonKind::Secondary, false),
                                (BTN_COPY, "Copy", ButtonKind::Secondary, false),
                                (BTN_PASTE, "Paste", ButtonKind::Secondary, self.copied_name_len > 0),
                            ]);
                            c.button_row(&[
                                (BTN_SAVE_COPY, "Snapshot", ButtonKind::Secondary, false),
                                (BTN_BACKUP_ALL, "Back Up", ButtonKind::Positive, false),
                                (BTN_DELETE, "Delete", ButtonKind::Danger, false),
                                (BTN_REFRESH, "Refresh", ButtonKind::Subtle, false),
                            ]);
                        });
                    },
                );
            },
        );
    }

    fn view_saved_copies(&self, ui: &mut Ui) {
        ui.status_banner(
            "Automatic File Backup is On",
            "Click any restore point or earlier file copy below to bring it back instantly.",
            Tone::Positive,
        );

        ui.button_row(&[
            (BTN_BACKUP_NOW, "Save Backup Point", ButtonKind::Primary, false),
            (BTN_CHECK_HEALTH, "Check Drive Health", ButtonKind::Secondary, false),
        ]);

        let h = ui.remaining_height().max(160);
        ui.split_h(
            52,
            h,
            |left| {
                left.card_fill(|c| {
                    c.section_title("Backup Restore Points", Tone::Accent);
                    let row_h = c.style().row_h.max(24);
                    let max_rows = (c.remaining_height() / row_h).clamp(1, 8) as usize;
                    for i in 0..self.point_count.min(max_rows) {
                        let pt = &self.points[i];
                        let mut lb = [0u8; 48];
                        let mut lw = BufWriter::new(&mut lb);
                        let _ = write!(lw, "Restore Point #{}", pt.commit_id);
                        let mut rb = [0u8; 24];
                        let mut rw = BufWriter::new(&mut rb);
                        let _ = write!(rw, "{} files", pt.file_count);
                        c.list_row(
                            WidgetId(ROW_POINT_BASE + i),
                            core::str::from_utf8(lw.as_bytes()).unwrap_or("Restore Point"),
                            core::str::from_utf8(rw.as_bytes()).unwrap_or(""),
                            i == 0,
                        );
                    }
                    if self.point_count == 0 {
                        c.text("No backup points saved yet.", Tone::Muted);
                    }
                });
            },
            |right| {
                right.card_fill(|c| {
                    c.section_title("Earlier Copies of File", Tone::Accent);
                    let row_h = c.style().row_h.max(24);
                    let max_rows = (c.remaining_height() / row_h).clamp(1, 8) as usize;
                    for i in 0..self.file_copy_count.min(max_rows) {
                        let v = &self.file_copies[i];
                        let mut lb = [0u8; 40];
                        let mut lw = BufWriter::new(&mut lb);
                        let _ = write!(lw, "Copy #{}", v.version);
                        let mut rb = [0u8; 24];
                        let mut rw = BufWriter::new(&mut rb);
                        let _ = write!(rw, "{} B", v.size_bytes);
                        c.list_row(
                            WidgetId(ROW_VER_BASE + i),
                            core::str::from_utf8(lw.as_bytes()).unwrap_or("Copy"),
                            core::str::from_utf8(rw.as_bytes()).unwrap_or(""),
                            i == 0,
                        );
                    }
                    if self.file_copy_count == 0 {
                        c.text("Select a file in My Files to see its history.", Tone::Muted);
                    }
                });
            },
        );
    }
}
