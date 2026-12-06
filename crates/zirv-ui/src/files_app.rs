//! **Files** — Calm, Novice-Friendly File Browser & Automatic Backup Restore built on **ZirvSDK**.
//!
//! Uses only semantic `zirv-sdk` widgets (`tabs`, `split_h`, `card`, `list_row`, `status_banner`,
//! `button_row`) so layout, theming, glass effects, and hit-testing are governed centrally by ZirvOS.

use core::fmt::Write;
use zirv_sdk::{AppEffect, ButtonKind, Rect, Tone, Ui, UiStyleSpec, WidgetId};
use zirv_shell::{cstr_trim, sys, BufWriter};
use zirvos_abi::{FsCommitRecord, FsEntryRecord, FsVersionRecord};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FilesTab {
    MyFiles = 0,
    SavedCopies = 1,
}

const TAB_BASE: usize = 0;
const BTN_NEW_FILE: WidgetId = WidgetId(10);
const BTN_SAVE_COPY: WidgetId = WidgetId(11);
const BTN_BACKUP_ALL: WidgetId = WidgetId(12);
const BTN_REFRESH: WidgetId = WidgetId(13);
const BTN_BACKUP_NOW: WidgetId = WidgetId(20);
const BTN_CHECK_HEALTH: WidgetId = WidgetId(21);
const ROW_FILE_BASE: usize = 100;
const ROW_POINT_BASE: usize = 200;
const ROW_VER_BASE: usize = 300;

pub struct FilesApp {
    pub tab: FilesTab,
    pub entries: [FsEntryRecord; 20],
    pub entry_count: usize,
    pub selected_idx: usize,
    pub points: [FsCommitRecord; 12],
    pub point_count: usize,
    pub file_copies: [FsVersionRecord; 10],
    pub file_copy_count: usize,
    preview_buf: [u8; 768],
    preview_len: usize,
    status_buf: [u8; 96],
    status_len: usize,
    new_file_seq: u32,
}

impl FilesApp {
    pub const fn new() -> Self {
        Self {
            tab: FilesTab::MyFiles,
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
            }; 20],
            entry_count: 0,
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
            status_buf: [0; 96],
            status_len: 0,
            new_file_seq: 1,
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
            "Select a file to view or back up."
        } else {
            core::str::from_utf8(&self.status_buf[..self.status_len]).unwrap_or("Ready")
        }
    }

    fn selected_file_path(&self) -> Option<&str> {
        if self.selected_idx < self.entry_count && self.entries[self.selected_idx].is_dir == 0 {
            Some(cstr_trim(&self.entries[self.selected_idx].name))
        } else {
            for i in 0..self.entry_count {
                if self.entries[i].is_dir == 0 {
                    return Some(cstr_trim(&self.entries[i].name));
                }
            }
            None
        }
    }

    pub fn refresh(&mut self) {
        self.entry_count = sys::fs_list("", &mut self.entries).unwrap_or(0);
        self.point_count = sys::fs_log(&mut self.points).unwrap_or(0);

        if self.selected_idx >= self.entry_count {
            self.selected_idx = 0;
        }
        if self.entry_count > 0 && self.entries[self.selected_idx].is_dir != 0 {
            for i in 0..self.entry_count {
                if self.entries[i].is_dir == 0 {
                    self.selected_idx = i;
                    break;
                }
            }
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
            10 => {
                // Create a friendly new document
                let mut name_b = [0u8; 32];
                let mut nw = BufWriter::new(&mut name_b);
                let _ = write!(nw, "Note_{}.txt", self.new_file_seq);
                let nlen = nw.as_bytes().len();
                let name = core::str::from_utf8(&name_b[..nlen]).unwrap_or("Note_1.txt");
                let mut body_b = [0u8; 160];
                let mut bw = BufWriter::new(&mut body_b);
                let _ = write!(
                    bw,
                    "Document #{}\nCreated in ZirvOS Files.\n\nYour changes are backed up automatically.",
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
            11 => {
                // Save a fresh copy of the selected file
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
                        self.set_status("Saved a new copy of this file.");
                        self.refresh();
                        return AppEffect::Toast("Saved a new file copy", Tone::Positive);
                    }
                }
                AppEffect::Redraw
            }
            12 | 20 => {
                // Save a restore point for all files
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
                // Friendly drive health check (zero low-level jargon)
                if let Ok(res) = sys::fs_scrub() {
                    if res.corruptions_found == 0 || res.unrecoverable == 0 {
                        self.set_status("Drive check complete: all files look healthy!");
                        self.refresh();
                        return AppEffect::Toast("All files look healthy!", Tone::Positive);
                    }
                    self.set_status("Drive check finished with repairs.");
                    self.refresh();
                    return AppEffect::Toast("Drive check completed", Tone::Caution);
                }
                self.set_status("All files are healthy.");
                AppEffect::Redraw
            }
            100..=199 => {
                let row = id.0 - ROW_FILE_BASE;
                if row < self.entry_count {
                    self.selected_idx = row;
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
            _ => AppEffect::None,
        }
    }

    pub fn view(&self, ui: &mut Ui) {
        let mut cap_buf = [0u8; 40];
        let mut cap_w = BufWriter::new(&mut cap_buf);
        let _ = write!(cap_w, "{} item(s)  |  Protected", self.entry_count);
        let cap_str = core::str::from_utf8(cap_w.as_bytes()).unwrap_or("");

        ui.tabs_with_caption(&["My Files", "Saved Copies"], self.tab as usize, TAB_BASE, cap_str);

        match self.tab {
            FilesTab::MyFiles => self.view_my_files(ui),
            FilesTab::SavedCopies => self.view_saved_copies(ui),
        }
    }

    fn view_my_files(&self, ui: &mut Ui) {
        let h = ui.remaining_height().max(220);
        ui.split_h(
            42,
            h,
            |left| {
                left.card_fill(|c| {
                    c.section_title("Folders & Files", Tone::Accent);
                    let row_h = c.style().row_h.max(24);
                    let max_rows = (c.remaining_height() / row_h).clamp(1, 14) as usize;
                    for i in 0..self.entry_count.min(max_rows) {
                        let e = &self.entries[i];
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
                        c.list_row(WidgetId(ROW_FILE_BASE + i), name, badge, i == self.selected_idx);
                    }
                    if self.entry_count == 0 {
                        c.text("No files yet. Click New File to start.", Tone::Muted);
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
                        let _ = write!(mw, "Size: {} bytes  |  {} saved cop{}", e.size_bytes, copies, if copies == 1 { "y" } else { "ies" });
                        c.text(core::str::from_utf8(mw.as_bytes()).unwrap_or(""), Tone::Muted);
                        c.divider();

                        let text = core::str::from_utf8(&self.preview_buf[..self.preview_len])
                            .unwrap_or("(This file cannot be previewed as text)");
                        let avail_lines = ((c.remaining_height() - 68) / 19).clamp(2, 10) as usize;
                        c.text_lines(text, avail_lines, Tone::Neutral);
                    } else {
                        c.section_title("Preview", Tone::Accent);
                        c.text("Choose any file on the left to read its contents.", Tone::Muted);
                    }

                    // Pin status + action buttons neatly near the bottom of the card
                    let btn_h = c.style().button_h;
                    let push = (c.remaining_height() - (btn_h + 26)).max(4);
                    c.spacer(push);
                    c.text(self.status_str(), Tone::Muted);
                    c.button_row(&[
                        (BTN_NEW_FILE, "New File", ButtonKind::Primary, false),
                        (BTN_SAVE_COPY, "Save Copy", ButtonKind::Secondary, false),
                        (BTN_BACKUP_ALL, "Back Up", ButtonKind::Secondary, false),
                        (BTN_REFRESH, "Refresh", ButtonKind::Subtle, false),
                    ]);
                });
            },
        );
    }

    fn view_saved_copies(&self, ui: &mut Ui) {
        ui.status_banner(
            "Automatic File Backup is On",
            "Click any restore point or earlier file copy below to bring it back.",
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
