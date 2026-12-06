//! **ZirvFS Explorer** (`Files` app for **ZirvUI**) — Interactive Copy-on-Write File Browser,
//! Built-in Version Control (Commits, Branches, Rollback), Self-Healing Redundancy Scrub,
//! SSD Wear-Leveling Monitor & HDD C-LOOK I/O Telemetry.

use core::fmt::Write;
use zirv_flux::{font_ui_15, FluxCompositor};
use zirv_shell::{cstr_trim, sys, BufWriter};
use zirvos_abi::{
    FsBranchRecord, FsCommitRecord, FsEntryRecord, FsInfo, FsIoStats, FsMediaProfile,
    FsRedundancy, FsScrubResult, FsVersionRecord, FsWearStats,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FilesTab {
    Explorer = 0,
    Versions = 1,
    Health = 2,
}

pub struct FilesApp {
    pub tab: FilesTab,
    pub info: FsInfo,
    pub wear: FsWearStats,
    pub io: FsIoStats,
    pub last_scrub: FsScrubResult,
    pub entries: [FsEntryRecord; 20],
    pub entry_count: usize,
    pub selected_idx: usize,
    pub commits: [FsCommitRecord; 12],
    pub commit_count: usize,
    pub branches: [FsBranchRecord; 8],
    pub branch_count: usize,
    pub file_vers: [FsVersionRecord; 10],
    pub file_ver_count: usize,
    preview_buf: [u8; 768],
    preview_len: usize,
    status_buf: [u8; 96],
    status_len: usize,
    new_file_seq: u32,
}

impl FilesApp {
    pub const fn new() -> Self {
        Self {
            tab: FilesTab::Explorer,
            info: FsInfo {
                mounted: 0,
                redundancy: 1,
                media_profile: 2,
                trim_supported: 1,
                disk_index: 0,
                block_size: 4096,
                disk_rpm: 0,
                total_blocks: 0,
                used_blocks: 0,
                free_blocks: 0,
                cow_shared_blocks: 0,
                txg: 0,
                file_count: 0,
                dir_count: 0,
                commit_count: 0,
                branch_count: 0,
                active_commit_id: 0,
                corruptions_detected: 0,
                blocks_healed: 0,
                uberblock_slot: 0,
                root_hash_prefix: [0; 8],
                active_branch: [0; 24],
                volume_label: [0; 24],
                backing_disk: [0; 24],
                vol_flags: 0,
                format_ver: 2,
                _pad2: 0,
            },
            wear: FsWearStats {
                total_blocks: 0,
                erase_groups: 0,
                min_wear: 0,
                max_wear: 0,
                avg_wear_x100: 0,
                wear_delta: 0,
                logical_writes: 0,
                physical_writes: 0,
                waf_x100: 100,
                static_migrations: 0,
                trim_reclaimed: 0,
                pending_trim: 0,
                health_pct: 100,
                _pad: [0; 3],
                histogram: [0; 8],
            },
            io: FsIoStats {
                media_profile: 2,
                _pad: [0; 3],
                head_lba: 0,
                dispatched_reads: 0,
                dispatched_writes: 0,
                coalesced_extents: 0,
                sequential_writes: 0,
                random_writes: 0,
                raw_seek_sectors: 0,
                opt_seek_sectors: 0,
                seek_reduction_pct: 0,
                cache_hits: 0,
                cache_misses: 0,
                readahead_prefetches: 0,
                readahead_hits: 0,
                outer_zone_allocs: 0,
                mid_zone_allocs: 0,
                inner_zone_allocs: 0,
            },
            last_scrub: FsScrubResult {
                blocks_checked: 0,
                replicas_checked: 0,
                corruptions_found: 0,
                blocks_healed: 0,
                unrecoverable: 0,
                elapsed_us: 0,
            },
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
            commits: [FsCommitRecord {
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
            commit_count: 0,
            branches: [FsBranchRecord {
                name: [0; 24],
                head_commit_id: 0,
                is_active: 0,
                _pad: [0; 3],
            }; 8],
            branch_count: 0,
            file_vers: [FsVersionRecord {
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
            file_ver_count: 0,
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
            "ZirvFS Ready"
        } else {
            core::str::from_utf8(&self.status_buf[..self.status_len]).unwrap_or("ZirvFS Ready")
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
        if let Ok(i) = sys::fs_info() {
            self.info = i;
        }
        if let Ok(w) = sys::fs_wear_stats() {
            self.wear = w;
        }
        if let Ok(io) = sys::fs_io_stats() {
            self.io = io;
        }
        self.entry_count = sys::fs_list("", &mut self.entries).unwrap_or(0);
        self.commit_count = sys::fs_log(&mut self.commits).unwrap_or(0);
        self.branch_count = sys::fs_branch_list(&mut self.branches).unwrap_or(0);

        if self.selected_idx >= self.entry_count {
            self.selected_idx = 0;
        }
        // Prefer selecting first non-directory file if current selection is a directory
        if self.entry_count > 0 && self.entries[self.selected_idx].is_dir != 0 {
            for i in 0..self.entry_count {
                if self.entries[i].is_dir == 0 {
                    self.selected_idx = i;
                    break;
                }
            }
        }

        self.preview_len = 0;
        self.file_ver_count = 0;
        if self.selected_idx < self.entry_count && self.entries[self.selected_idx].is_dir == 0 {
            let mut path_copy = [0u8; 48];
            path_copy.copy_from_slice(&self.entries[self.selected_idx].name);
            let path = cstr_trim(&path_copy);
            if let Ok(n) = sys::fs_read(path, &mut self.preview_buf) {
                self.preview_len = n;
            }
            self.file_ver_count = sys::fs_file_versions(path, &mut self.file_vers).unwrap_or(0);
            // Re-read FsInfo in case reading triggered live self-healing!
            if let Ok(i) = sys::fs_info() {
                self.info = i;
            }
        }
    }

    /// Button IDs:
    /// - `0..=2`: Top Tabs (Explorer, Versions, Health & I/O)
    /// - `10..=13`: Explorer actions (`10`=Save v+1, `11`=New File, `12`=Snapshot, `13`=Refresh)
    /// - `20..=22`: Versions actions (`20`=Commit Now, `21`=Branch dev, `22`=Switch main)
    /// - `30..=31`: Health actions (`30`=Scrub & Heal, `31`=Simulate Bit-Rot)
    /// - `40..=42`: Media profile (`40`=HDD, `41`=SSD, `42`=Hybrid)
    /// - `45..=47`: Redundancy (`45`=Mirror2, `46`=Parity, `47`=Single)
    /// - `100+i`: Select file row `i`
    /// - `200+i`: Checkout commit row `i`
    /// - `300+i`: Rollback selected file to version row `i`
    pub fn hit_test(&self, px: i32, py: i32, x: i32, y: i32, w: i32, h: i32) -> Option<usize> {
        let pt = |rx: i32, ry: i32, rw: i32, rh: i32| {
            px >= rx && px < rx + rw && py >= ry && py < ry + rh
        };

        // Top 3 tabs
        for i in 0..3 {
            if pt(x + (i as i32) * 116, y, 108, 28) {
                return Some(i);
            }
        }

        let cy = y + 36;
        let ch = (h - 36).max(160);

        match self.tab {
            FilesTab::Explorer => {
                // Action toolbar at bottom of right preview card
                let left_w = (w * 42) / 100;
                let right_x = x + left_w + 10;
                let right_w = w - left_w - 10;
                let row_y0 = cy + 36;
                let max_rows = ((ch - 48) / 26).max(1) as usize;
                for i in 0..self.entry_count.min(max_rows) {
                    if pt(x + 8, row_y0 + (i as i32) * 26, left_w - 16, 24) {
                        return Some(100 + i);
                    }
                }
                let btn_y = cy + ch - 38;
                let bw = ((right_w - 36) / 4).max(60);
                for i in 0..4 {
                    if pt(right_x + 10 + (i as i32) * (bw + 6), btn_y, bw, 28) {
                        return Some(10 + i);
                    }
                }
            }
            FilesTab::Versions => {
                // Top VCS buttons
                for i in 0..3 {
                    if pt(x + (i as i32) * 124, cy, 116, 28) {
                        return Some(20 + i);
                    }
                }
                let split_y = cy + 38;
                let left_w = (w * 56) / 100;
                let right_x = x + left_w + 10;
                let right_w = w - left_w - 10;
                for i in 0..self.commit_count.min(9) {
                    if pt(x + 8, split_y + 34 + (i as i32) * 28, left_w - 16, 25) {
                        return Some(200 + i);
                    }
                }
                for i in 0..self.file_ver_count.min(9) {
                    if pt(right_x + 8, split_y + 34 + (i as i32) * 28, right_w - 16, 25) {
                        return Some(300 + i);
                    }
                }
            }
            FilesTab::Health => {
                // Top Scrub + Bit-Rot action buttons
                if pt(x, cy, 146, 30) {
                    return Some(30);
                }
                if pt(x + 154, cy, 152, 30) {
                    return Some(31);
                }
                // Media Profile & Redundancy policy toggles
                let pol_y = cy + 38;
                for i in 0..3 {
                    if pt(x + 92 + (i as i32) * 86, pol_y, 80, 26) {
                        return Some(40 + i);
                    }
                }
                for i in 0..3 {
                    if pt(x + 394 + (i as i32) * 86, pol_y, 80, 26) {
                        return Some(45 + i);
                    }
                }
            }
        }
        None
    }

    pub fn handle_click(&mut self, id: usize) {
        match id {
            0 => {
                self.tab = FilesTab::Explorer;
                self.refresh();
            }
            1 => {
                self.tab = FilesTab::Versions;
                self.refresh();
            }
            2 => {
                self.tab = FilesTab::Health;
                self.refresh();
            }
            10 => {
                // Save v+1 of selected file via Copy-on-Write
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
                    let _ = write!(bw, "\n[CoW rev v{} @ TXG {}]", next_v, self.info.txg + 1);
                    let add = bw.as_bytes().len();
                    if let Ok(v) = sys::fs_write(path, &tmp[..base_len + add]) {
                        let mut sb = [0u8; 64];
                        let mut sw = BufWriter::new(&mut sb);
                        let _ = write!(sw, "CoW saved '{}' -> v{}", path, v);
                        let slen = sw.as_bytes().len();
                        self.status_buf[..slen].copy_from_slice(&sb[..slen]);
                        self.status_len = slen;
                    }
                    self.refresh();
                }
            }
            11 => {
                // Create new ZirvFS file
                let mut name_b = [0u8; 32];
                let mut nw = BufWriter::new(&mut name_b);
                let _ = write!(nw, "doc_{}.txt", self.new_file_seq);
                let nlen = nw.as_bytes().len();
                let name = core::str::from_utf8(&name_b[..nlen]).unwrap_or("doc_1.txt");
                let mut body_b = [0u8; 160];
                let mut bw = BufWriter::new(&mut body_b);
                let _ = write!(
                    bw,
                    "ZirvFS CoW Document #{}\nCreated on branch '{}' (TXG {}).\nProtected by CRC32C + Redundancy.",
                    self.new_file_seq,
                    cstr_trim(&self.info.active_branch),
                    self.info.txg + 1
                );
                let blen = bw.as_bytes().len();
                self.new_file_seq += 1;
                if sys::fs_write(name, &body_b[..blen]).is_ok() {
                    self.set_status("Created new CoW file on ZirvFS");
                }
                self.refresh();
            }
            12 | 20 => {
                // Atomic CoW Snapshot Commit
                if let Ok(cid) = sys::fs_commit("Desktop snapshot commit") {
                    let mut sb = [0u8; 64];
                    let mut sw = BufWriter::new(&mut sb);
                    let _ = write!(sw, "Committed atomic CoW snapshot #{}", cid);
                    let slen = sw.as_bytes().len();
                    self.status_buf[..slen].copy_from_slice(&sb[..slen]);
                    self.status_len = slen;
                }
                self.refresh();
            }
            13 => {
                let _ = sys::fs_sync();
                self.set_status("Synced TXG & Uberblock ring");
                self.refresh();
            }
            21 => {
                if sys::fs_branch_create("dev").is_ok() {
                    self.set_status("Created & switched to O(1) CoW branch 'dev'");
                } else if sys::fs_checkout("dev").is_ok() {
                    self.set_status("Switched to branch 'dev'");
                }
                self.refresh();
            }
            22 => {
                if sys::fs_checkout("main").is_ok() {
                    self.set_status("Checked out branch 'main'");
                }
                self.refresh();
            }
            30 => {
                if let Ok(res) = sys::fs_scrub() {
                    self.last_scrub = res;
                    let mut sb = [0u8; 88];
                    let mut sw = BufWriter::new(&mut sb);
                    let _ = write!(
                        sw,
                        "Scrub: {} blk, {} corrupt, {} healed ({}us)",
                        res.blocks_checked, res.corruptions_found, res.blocks_healed, res.elapsed_us
                    );
                    let slen = sw.as_bytes().len();
                    self.status_buf[..slen].copy_from_slice(&sb[..slen]);
                    self.status_len = slen;
                }
                self.refresh();
            }
            31 => {
                let mut path_copy = [0u8; 48];
                if let Some(p) = self.selected_file_path() {
                    let b = p.as_bytes();
                    let n = b.len().min(48);
                    path_copy[..n].copy_from_slice(&b[..n]);
                    let path = cstr_trim(&path_copy);
                    if let Ok(lba) = sys::fs_inject_corrupt(path) {
                        let mut sb = [0u8; 92];
                        let mut sw = BufWriter::new(&mut sb);
                        let _ = write!(
                            sw,
                            "Bit-rot injected at LBA {} ('{}') - click Scrub & Heal!",
                            lba, path
                        );
                        let slen = sw.as_bytes().len();
                        self.status_buf[..slen].copy_from_slice(&sb[..slen]);
                        self.status_len = slen;
                    }
                }
            }
            40 => {
                let _ = sys::fs_set_profile(FsMediaProfile::HddRotational);
                self.set_status("Optimizer: HDD C-LOOK Elevator + Read-Ahead");
                self.refresh();
            }
            41 => {
                let _ = sys::fs_set_profile(FsMediaProfile::SsdFlash);
                self.set_status("Optimizer: SSD Dynamic + Static Wear Leveling");
                self.refresh();
            }
            42 => {
                let _ = sys::fs_set_profile(FsMediaProfile::Hybrid);
                self.set_status("Optimizer: Hybrid (HDD C-LOOK + SSD Wear)");
                self.refresh();
            }
            45 => {
                let _ = sys::fs_set_redundancy(FsRedundancy::Mirror2);
                self.set_status("Redundancy: Mirror2 (2x cross-zone ditto)");
                self.refresh();
            }
            46 => {
                let _ = sys::fs_set_redundancy(FsRedundancy::ParityRaidZ);
                self.set_status("Redundancy: Parity (3+1 XOR stripe)");
                self.refresh();
            }
            47 => {
                let _ = sys::fs_set_redundancy(FsRedundancy::Single);
                self.set_status("Redundancy: Single (CRC32C check only)");
                self.refresh();
            }
            100..=199 => {
                let row = id - 100;
                if row < self.entry_count {
                    self.selected_idx = row;
                    self.refresh();
                }
            }
            200..=299 => {
                let row = id - 200;
                if row < self.commit_count {
                    let cid = self.commits[row].commit_id;
                    let mut tb = [0u8; 16];
                    let mut tw = BufWriter::new(&mut tb);
                    let _ = write!(tw, "{}", cid);
                    let tlen = tw.as_bytes().len();
                    let tstr = core::str::from_utf8(&tb[..tlen]).unwrap_or("1");
                    if sys::fs_checkout(tstr).is_ok() {
                        let mut sb = [0u8; 64];
                        let mut sw = BufWriter::new(&mut sb);
                        let _ = write!(sw, "Checked out CoW commit #{}", cid);
                        let slen = sw.as_bytes().len();
                        self.status_buf[..slen].copy_from_slice(&sb[..slen]);
                        self.status_len = slen;
                    }
                    self.refresh();
                }
            }
            300..=399 => {
                let row = id - 300;
                if row < self.file_ver_count {
                    let target_v = self.file_vers[row].version;
                    let mut path_copy = [0u8; 48];
                    if let Some(p) = self.selected_file_path() {
                        let b = p.as_bytes();
                        let n = b.len().min(48);
                        path_copy[..n].copy_from_slice(&b[..n]);
                        let path = cstr_trim(&path_copy);
                        if let Ok(new_v) = sys::fs_rollback_file(path, target_v) {
                            let mut sb = [0u8; 72];
                            let mut sw = BufWriter::new(&mut sb);
                            let _ = write!(sw, "Rolled '{}' back to v{} (-> v{})", path, target_v, new_v);
                            let slen = sw.as_bytes().len();
                            self.status_buf[..slen].copy_from_slice(&sb[..slen]);
                            self.status_len = slen;
                        }
                    }
                    self.refresh();
                }
            }
            _ => {}
        }
    }

    pub fn render(
        &self,
        comp: &mut FluxCompositor,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        hovered_btn: Option<usize>,
    ) {
        let pal = comp.palette();
        let tab_labels = ["Explorer", "Versions", "Health & I/O"];
        for (i, lbl) in tab_labels.iter().enumerate() {
            let active = self.tab as usize == i;
            let hov = hovered_btn == Some(i);
            let tx = x + (i as i32) * 116;
            comp.draw_glass_button(tx, y, 108, 28, pal.btn_base, pal.accent, active, hov);
            let tw = font_ui_15().measure_str(lbl);
            let tc = if active { 0xFFFFFF } else { pal.text_primary };
            comp.draw_ui(tx + (108 - tw) / 2, y + 6, lbl, tc);
        }

        // Right-aligned live ZirvFS v2.0 summary pill
        let mut hbuf = [0u8; 96];
        let mut hw = BufWriter::new(&mut hbuf);
        let sec_badge = if (self.info.vol_flags & zirvos_abi::FS_VOL_LOCKED) != 0 {
            " | LOCKED"
        } else if (self.info.vol_flags & zirvos_abi::FS_VOL_ENCRYPTED) != 0 {
            " | AEAD"
        } else if (self.info.vol_flags & zirvos_abi::FS_VOL_READONLY) != 0 {
            " | RO"
        } else {
            ""
        };
        let _ = write!(
            hw,
            "v{} | {} | TXG {}{} | Healed: {}",
            self.info.format_ver,
            cstr_trim(&self.info.active_branch),
            self.info.txg,
            sec_badge,
            self.info.blocks_healed
        );
        let hdr_str = core::str::from_utf8(hw.as_bytes()).unwrap_or("");
        let h_w = font_ui_15().measure_str(hdr_str);
        comp.draw_ui_clipped(x + w - h_w - 4, y + 6, x + w, hdr_str, pal.text_muted);

        let cy = y + 36;
        let ch = (h - 36).max(160);

        match self.tab {
            FilesTab::Explorer => self.render_explorer(comp, x, cy, w, ch, hovered_btn),
            FilesTab::Versions => self.render_versions(comp, x, cy, w, ch, hovered_btn),
            FilesTab::Health => self.render_health(comp, x, cy, w, ch, hovered_btn),
        }
    }

    fn render_explorer(
        &self,
        comp: &mut FluxCompositor,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        hovered_btn: Option<usize>,
    ) {
        let pal = comp.palette();
        let left_w = (w * 42) / 100;
        let right_x = x + left_w + 10;
        let right_w = w - left_w - 10;

        // Left: ZirvFS File Tree Card
        comp.draw_glass_card(x, y, left_w, h, pal.card_bg, pal.card_border);
        comp.draw_ui(x + 12, y + 10, "ZirvFS Objects (CoW)", pal.accent);

        let max_rows = ((h - 48) / 26).max(1) as usize;
        let mut rbuf = [0u8; 64];
        for i in 0..self.entry_count.min(max_rows) {
            let e = &self.entries[i];
            let ry = y + 36 + (i as i32) * 26;
            let sel = i == self.selected_idx;
            let hov = hovered_btn == Some(100 + i);
            if sel || hov {
                let bg = if sel { pal.accent } else { pal.btn_base };
                comp.fill_rect(x + 8, ry, left_w - 16, 24, bg);
            }
            let mut rw = BufWriter::new(&mut rbuf);
            if e.is_dir != 0 {
                let _ = write!(rw, "[dir] {}", cstr_trim(&e.name));
            } else {
                let _ = write!(rw, "{} (v{})", cstr_trim(&e.name), e.latest_ver);
            }
            let tc = if sel { 0xFFFFFF } else { pal.text_primary };
            comp.draw_ui_clipped(
                x + 14,
                ry + 4,
                x + left_w - 12,
                core::str::from_utf8(rw.as_bytes()).unwrap_or(""),
                tc,
            );
        }

        // Right: Verified Content Preview + CoW Actions
        comp.draw_glass_card(right_x, y, right_w, h, pal.card_bg, pal.card_border);
        let mut tbuf = [0u8; 88];
        if self.selected_idx < self.entry_count {
            let e = &self.entries[self.selected_idx];
            let mut tw = BufWriter::new(&mut tbuf);
            let rtag = match e.redundancy {
                1 => "Mirror2",
                2 => "Parity",
                _ => "Single",
            };
            let _ = write!(
                tw,
                "{} | v{} | {}B | {}",
                cstr_trim(&e.name),
                e.latest_ver,
                e.size_bytes,
                rtag
            );
            comp.draw_ui_clipped(
                right_x + 12,
                y + 10,
                right_x + right_w - 10,
                core::str::from_utf8(tw.as_bytes()).unwrap_or(""),
                pal.accent,
            );
        } else {
            comp.draw_ui(right_x + 12, y + 10, "Select a file", pal.text_muted);
        }

        // Preview body
        let preview = core::str::from_utf8(&self.preview_buf[..self.preview_len]).unwrap_or("");
        let mut py = y + 38;
        let max_py = y + h - 66;
        for line in preview.lines() {
            if py > max_py {
                break;
            }
            comp.draw_ui_clipped(right_x + 12, py, right_x + right_w - 12, line, pal.text_primary);
            py += 18;
        }

        // Status line
        let ok_col = if pal.is_light { 0x047857 } else { 0x34D399 };
        comp.draw_ui_clipped(
            right_x + 12,
            y + h - 60,
            right_x + right_w - 10,
            self.status_str(),
            ok_col,
        );

        // Action Buttons
        let btn_y = y + h - 38;
        let bw = ((right_w - 36) / 4).max(60);
        let actions = ["+ Save v+", "New File", "Snapshot", "Sync"];
        let colors = [0x047857, pal.accent, 0x0F766E, 0xB45309];
        for i in 0..4 {
            let bx = right_x + 10 + (i as i32) * (bw + 6);
            let hov = hovered_btn == Some(10 + i);
            comp.draw_glass_button(bx, btn_y, bw, 28, pal.btn_base, colors[i], false, hov);
            let lw = font_ui_15().measure_str(actions[i]);
            comp.draw_ui_clipped(bx + (bw - lw).max(4) / 2, btn_y + 6, bx + bw - 2, actions[i], pal.text_primary);
        }
    }

    fn render_versions(
        &self,
        comp: &mut FluxCompositor,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        hovered_btn: Option<usize>,
    ) {
        let pal = comp.palette();
        let btns = ["Commit Now", "Branch dev", "Switch main"];
        for i in 0..3 {
            let bx = x + (i as i32) * 124;
            let hov = hovered_btn == Some(20 + i);
            comp.draw_glass_button(bx, y, 116, 28, pal.btn_base, pal.accent, false, hov);
            let lw = font_ui_15().measure_str(btns[i]);
            comp.draw_ui(bx + (116 - lw) / 2, y + 6, btns[i], pal.text_primary);
        }
        let ok_col = if pal.is_light { 0x047857 } else { 0x34D399 };
        comp.draw_ui_clipped(x + 382, y + 6, x + w - 4, self.status_str(), ok_col);

        let sy = y + 38;
        let sh = (h - 38).max(120);
        let left_w = (w * 56) / 100;
        let right_x = x + left_w + 10;
        let right_w = w - left_w - 10;

        // Left: Whole-FS CoW Commits (click any row to checkout!)
        comp.draw_glass_card(x, sy, left_w, sh, pal.card_bg, pal.card_border);
        comp.draw_ui(x + 12, sy + 10, "Filesystem Commits (click to Checkout)", pal.accent);
        let mut cbuf = [0u8; 88];
        for i in 0..self.commit_count.min(9) {
            let c = &self.commits[i];
            let ry = sy + 34 + (i as i32) * 28;
            let active = c.commit_id == self.info.active_commit_id;
            let hov = hovered_btn == Some(200 + i);
            if active || hov {
                comp.fill_rect(x + 8, ry, left_w - 16, 25, if active { pal.accent } else { pal.btn_base });
            }
            let mut cw = BufWriter::new(&mut cbuf);
            let _ = write!(
                cw,
                "#{} [{}] {}",
                c.commit_id,
                cstr_trim(&c.branch),
                cstr_trim(&c.message)
            );
            let tc = if active { 0xFFFFFF } else { pal.text_primary };
            comp.draw_ui_clipped(
                x + 14,
                ry + 4,
                x + left_w - 12,
                core::str::from_utf8(cw.as_bytes()).unwrap_or(""),
                tc,
            );
        }

        // Right: Selected File Version Chain (click any row to O(1) Rollback!)
        comp.draw_glass_card(right_x, sy, right_w, sh, pal.card_bg, pal.card_border);
        comp.draw_ui_clipped(
            right_x + 12,
            sy + 10,
            right_x + right_w - 8,
            "File Versions (click Rollback)",
            pal.accent,
        );
        let mut vbuf = [0u8; 64];
        for i in 0..self.file_ver_count.min(9) {
            let v = &self.file_vers[i];
            let ry = sy + 34 + (i as i32) * 28;
            let hov = hovered_btn == Some(300 + i);
            if hov {
                comp.fill_rect(right_x + 8, ry, right_w - 16, 25, pal.btn_base);
            }
            let mut vw = BufWriter::new(&mut vbuf);
            let _ = write!(
                vw,
                "v{} | {}B | TXG {} | {:02x}{:02x}{:02x}",
                v.version, v.size_bytes, v.txg, v.sha256_prefix[0], v.sha256_prefix[1], v.sha256_prefix[2]
            );
            comp.draw_ui_clipped(
                right_x + 12,
                ry + 4,
                right_x + right_w - 10,
                core::str::from_utf8(vw.as_bytes()).unwrap_or(""),
                pal.text_primary,
            );
        }
    }

    fn render_health(
        &self,
        comp: &mut FluxCompositor,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        hovered_btn: Option<usize>,
    ) {
        let pal = comp.palette();
        let ok_col = if pal.is_light { 0x047857 } else { 0x34D399 };
        comp.draw_glass_button(x, y, 146, 30, pal.btn_base, 0x047857, false, hovered_btn == Some(30));
        comp.draw_ui(x + 24, y + 7, "Scrub & Heal", pal.text_primary);

        comp.draw_glass_button(x + 154, y, 152, 30, pal.btn_base, 0xB91C1C, false, hovered_btn == Some(31));
        comp.draw_ui(x + 172, y + 7, "Simulate Bit-Rot", pal.text_primary);

        comp.draw_ui_clipped(x + 318, y + 7, x + w - 4, self.status_str(), ok_col);

        // Policy Toggle Row
        let py = y + 38;
        comp.draw_ui(x, py + 5, "Optimizer:", pal.text_muted);
        let prof_labels = ["HDD", "SSD", "Hybrid"];
        for i in 0..3 {
            let active = self.info.media_profile as usize == i;
            let bx = x + 92 + (i as i32) * 86;
            comp.draw_glass_button(bx, py, 80, 26, pal.btn_base, pal.accent, active, hovered_btn == Some(40 + i));
            let lw = font_ui_15().measure_str(prof_labels[i]);
            comp.draw_ui(bx + (80 - lw) / 2, py + 5, prof_labels[i], if active { 0xFFFFFF } else { pal.text_primary });
        }

        comp.draw_ui(x + 354, py + 5, "Red:", pal.text_muted);
        let red_labels = ["Mirror2", "Parity", "Single"];
        let red_vals = [1u8, 2u8, 0u8];
        for i in 0..3 {
            let active = self.info.redundancy == red_vals[i];
            let bx = x + 394 + (i as i32) * 86;
            comp.draw_glass_button(bx, py, 80, 26, pal.btn_base, 0x0F766E, active, hovered_btn == Some(45 + i));
            let lw = font_ui_15().measure_str(red_labels[i]);
            comp.draw_ui(bx + (80 - lw) / 2, py + 5, red_labels[i], if active { 0xFFFFFF } else { pal.text_primary });
        }

        let cy = y + 74;
        let ch = (h - 74).max(160);
        let half = (w - 10) / 2;

        // Left Card: SSD & HDD Wear Leveling
        comp.draw_glass_card(x, cy, half, ch, pal.card_bg, pal.card_border);
        comp.draw_ui(x + 12, cy + 10, "SSD / Flash Wear Leveling", pal.accent);
        let mut lbuf = [0u8; 80];
        let wear_rows = [
            ("Health / Groups", 0u8),
            ("Wear min/max/d", 1),
            ("WAF (phys/log)", 2),
            ("Static Mig / TRIM", 3),
            ("Corrupt / Healed", 4),
        ];
        for (idx, (_, tag)) in wear_rows.iter().enumerate() {
            let mut lw = BufWriter::new(&mut lbuf);
            match tag {
                0 => {
                    let _ = write!(
                        lw,
                        "Health: {}%  ({} x 64KiB groups)",
                        self.wear.health_pct, self.wear.erase_groups
                    );
                }
                1 => {
                    let _ = write!(
                        lw,
                        "Cycles: min={} max={} spread={}",
                        self.wear.min_wear, self.wear.max_wear, self.wear.wear_delta
                    );
                }
                2 => {
                    let _ = write!(
                        lw,
                        "WAF: {}.{:02}x  ({}p / {}l blk)",
                        self.wear.waf_x100 / 100,
                        self.wear.waf_x100 % 100,
                        self.wear.physical_writes,
                        self.wear.logical_writes
                    );
                }
                3 => {
                    let _ = write!(
                        lw,
                        "Static Mig: {} | TRIM: {}",
                        self.wear.static_migrations, self.wear.trim_reclaimed
                    );
                }
                _ => {
                    let _ = write!(
                        lw,
                        "Bit-Rot: {} | Self-Healed: {}",
                        self.info.corruptions_detected, self.info.blocks_healed
                    );
                }
            }
            comp.draw_ui_clipped(
                x + 12,
                cy + 36 + (idx as i32) * 20,
                x + half - 10,
                core::str::from_utf8(lw.as_bytes()).unwrap_or(""),
                pal.text_primary,
            );
        }

        // 8-bucket visual wear distribution bar chart
        let bar_y = cy + ch - 52;
        let max_b = self.wear.histogram.iter().copied().max().unwrap_or(1).max(1);
        let col_w = ((half - 32) / 8).max(14);
        for b in 0..8 {
            let bh = (((self.wear.histogram[b] as u64) * 34) / (max_b as u64)).max(3) as i32;
            let bx = x + 14 + (b as i32) * col_w;
            comp.fill_rect(bx, bar_y + (34 - bh), col_w - 4, bh, pal.accent);
        }

        // Right Card: HDD C-LOOK Elevator & Platter Zones
        let rx = x + half + 10;
        comp.draw_glass_card(rx, cy, half, ch, pal.card_bg, pal.card_border);
        comp.draw_ui(rx + 12, cy + 10, "HDD C-LOOK & CoW I/O", pal.accent);
        let total_c = self.io.cache_hits + self.io.cache_misses;
        let hit_pct = if total_c > 0 { (self.io.cache_hits * 100) / total_c } else { 0 };
        for idx in 0..6 {
            let mut rw = BufWriter::new(&mut lbuf);
            match idx {
                0 => {
                    let _ = write!(
                        rw,
                        "Head LBA: {}  R={} W={}",
                        self.io.head_lba, self.io.dispatched_reads, self.io.dispatched_writes
                    );
                }
                1 => {
                    let _ = write!(
                        rw,
                        "C-LOOK Seek Saved: {}%",
                        self.io.seek_reduction_pct
                    );
                }
                2 => {
                    let _ = write!(
                        rw,
                        "Raw {} -> Opt {} sec",
                        self.io.raw_seek_sectors, self.io.opt_seek_sectors
                    );
                }
                3 => {
                    let _ = write!(
                        rw,
                        "Coalesced: {} | Seq: {}",
                        self.io.coalesced_extents, self.io.sequential_writes
                    );
                }
                4 => {
                    let _ = write!(
                        rw,
                        "Cache Hit: {}% | RA: {}",
                        hit_pct, self.io.readahead_prefetches
                    );
                }
                _ => {
                    let _ = write!(
                        rw,
                        "Zones O:{} M:{} I:{}",
                        self.io.outer_zone_allocs, self.io.mid_zone_allocs, self.io.inner_zone_allocs
                    );
                }
            }
            comp.draw_ui_clipped(
                rx + 12,
                cy + 36 + (idx as i32) * 22,
                rx + half - 10,
                core::str::from_utf8(rw.as_bytes()).unwrap_or(""),
                pal.text_primary,
            );
        }
    }
}
