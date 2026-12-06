//! **ZirvUI** — Default Ring-3 Desktop Environment & Window Manager powered by **ZirvFlux**.
//!
//! Features:
//! - Unified categorized **Settings** app (**Personalize** Light/Dark & Accent Colors,
//!   **Display**, **Network**, **Devices**, and **About**).
//! - Clean everyday consumer apps: **Notes**, **Calculator**, **Clock**, **Files**,
//!   **Activity**, **Settings**, and **Terminal**.
//! - Live **Dark Mode / Light Mode / 6 Accent Color** theme engine with **Transparent Theme**
//!   frosted glass and high-FPS dirty-rectangle partial blitting.

#![no_std]
#![no_main]

mod apps;
mod files_app;
mod game3d;
mod games;
mod taskmgr;
mod theft3d;

use apps::{CalcApp, ClockApp, NetUiApp, NotesApp};
use files_app::FilesApp;
use games::{GameTab, GamesSuite};
use taskmgr::{AppSummary, TaskManagerApp, TaskMgrAction};
use core::fmt::Write;
use core::panic::PanicInfo;
use zirv_flux::{
    font_mono_14, font_ui_15, DirtyRect, FluxCompositor, IconId, ThemeMode, ACCENT_PRESETS,
};
use zirv_shell::{cstr_trim, execute_pipeline, sys, BufWriter, ExecOutcome, History, MAX_LINE};
use zirvos_abi::{
    AudioInfo, DeviceRecord, DiskRecord, DisplayMode, DriverRecord, GpuAccelFlags, GpuInfo,
    KeyCode, KeyEvent, MouseState, NetInfo, PowerAction, RtcTime, StoreEntryInfo, SysInfo,
    TaskRecord,
};

const TASKBAR_H: i32 = 50;
const TITLEBAR_H: i32 = 34;
const TERM_ROWS: usize = 64;
const TERM_COLS: usize = 104;
const NUM_APPS: usize = 8;
const SETTINGS_SIDEBAR_W: i32 = 166;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppKind {
    Terminal = 0,
    Activity = 1,
    Files = 2,
    Settings = 3,
    Notes = 4,
    Calculator = 5,
    Clock = 6,
    Games = 7,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Personalize = 0,
    Display = 1,
    Sound = 2,
    Network = 3,
    Devices = 4,
    About = 5,
}

const SETTINGS_TABS: [(SettingsTab, IconId, &str); 6] = [
    (SettingsTab::Personalize, IconId::Launcher, "Personalize"),
    (SettingsTab::Display, IconId::Display, "Display"),
    (SettingsTab::Sound, IconId::SysMon, "Sound"),
    (SettingsTab::Network, IconId::Network, "Network"),
    (SettingsTab::Devices, IconId::Hardware, "Devices"),
    (SettingsTab::About, IconId::Clock, "About"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    None,
    DesktopTile(usize),
    TaskbarStart,
    TaskbarTab(usize),
    TaskbarAudio,
    TaskbarNet,
    TaskbarClock,
    TaskbarPower,
    StartCat(usize),
    StartApp(usize),
    StartQuick(usize),
    StartReboot,
    StartShutdown,
    ContextItem(usize),
    AudioFlyoutBtn(usize),
    WinTitle(usize),
    WinMin(usize),
    WinClose(usize),
    TaskMgrBtn(usize),
    FilesBtn(usize),
    SettingsNav(usize),
    ThemeModeBtn(usize),
    ThemeAccent(usize),
    ThemeTransparent,
    DisplayMode(usize),
    DisplayHz(usize),
    DisplayBright(usize),
    DisplayVsync,
    SoundBtn(usize),
    NetBtn(usize),
    NotesBtn(usize),
    CalcKey(usize),
    ClockBtn(usize),
    GamesBtn(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragState {
    None,
    Window {
        idx: usize,
        ox: i32,
        oy: i32,
    },
    DesktopIcon {
        slot: usize,
        ox: i32,
        oy: i32,
        start_x: i32,
        start_y: i32,
        moved: bool,
    },
    TaskbarTab {
        win_idx: usize,
        start_x: i32,
        cur_x: i32,
        grab_dx: i32,
        moved: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextAction {
    None,
    OpenApp(usize),
    TogglePin(usize),
    MinimizeApp(usize),
    CloseApp(usize),
    OpenSettingsTab(SettingsTab),
    SortIcons,
    ResetIcons,
    ToggleThemeMode,
    ShowDesktop,
    RefreshDesktop,
}

#[derive(Clone, Copy)]
struct ContextEntry {
    label: &'static str,
    action: ContextAction,
    sep_before: bool,
}

impl ContextEntry {
    const EMPTY: Self = Self {
        label: "",
        action: ContextAction::None,
        sep_before: false,
    };
}

struct ContextMenu {
    open: bool,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    items: [ContextEntry; 8],
    count: usize,
}

impl ContextMenu {
    const fn closed() -> Self {
        Self {
            open: false,
            x: 0,
            y: 0,
            w: 198,
            h: 0,
            items: [ContextEntry::EMPTY; 8],
            count: 0,
        }
    }

    fn open_at(&mut self, px: i32, py: i32, sw: i32, sh: i32, entries: &[ContextEntry]) {
        self.count = entries.len().min(8);
        for i in 0..self.count {
            self.items[i] = entries[i];
        }
        self.w = 206;
        let mut total_h = 12;
        for i in 0..self.count {
            if self.items[i].sep_before {
                total_h += 7;
            }
            total_h += 28;
        }
        self.h = total_h;
        self.x = px.clamp(8, (sw - self.w - 8).max(8));
        self.y = py.clamp(8, (sh - TASKBAR_H - self.h - 6).max(8));
        self.open = true;
    }

    fn rect(&self) -> DirtyRect {
        if !self.open {
            DirtyRect::EMPTY
        } else {
            DirtyRect::new(self.x - 6, self.y - 4, self.w + 14, self.h + 14)
        }
    }

    fn item_y(&self, idx: usize) -> i32 {
        let mut cy = self.y + 6;
        for i in 0..idx {
            if self.items[i].sep_before {
                cy += 7;
            }
            cy += 28;
        }
        if idx < self.count && self.items[idx].sep_before {
            cy += 7;
        }
        cy
    }

    fn hit_test(&self, px: i32, py: i32) -> Option<usize> {
        if !self.open || px < self.x || px >= self.x + self.w || py < self.y || py >= self.y + self.h {
            return None;
        }
        for i in 0..self.count {
            let iy = self.item_y(i);
            if py >= iy && py < iy + 26 {
                return Some(i);
            }
        }
        None
    }
}

#[derive(Clone, Copy)]
enum MouseAction {
    None,
    CursorOnly,
    Damage(DirtyRect),
    Power(PowerAction),
}

#[derive(Clone, Copy)]
struct Window {
    kind: AppKind,
    icon: IconId,
    title: &'static str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    open: bool,
    minimized: bool,
    accent: u32,
}

impl Window {
    #[inline]
    fn is_visible(&self) -> bool {
        self.open && !self.minimized
    }

    #[inline]
    fn bounds_with_shadow(&self) -> DirtyRect {
        DirtyRect::new(self.x - 8, self.y - 4, self.w + 18, self.h + 18)
    }

    #[inline]
    fn contains(&self, px: i32, py: i32) -> bool {
        self.is_visible() && px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    #[inline]
    fn titlebar_contains(&self, px: i32, py: i32) -> bool {
        self.is_visible()
            && px >= self.x
            && px < self.x + self.w - 72
            && py >= self.y
            && py < self.y + TITLEBAR_H
    }

    #[inline]
    fn min_btn_contains(&self, px: i32, py: i32) -> bool {
        self.is_visible()
            && px >= self.x + self.w - 68
            && px < self.x + self.w - 40
            && py >= self.y + 5
            && py < self.y + 27
    }

    #[inline]
    fn close_btn_contains(&self, px: i32, py: i32) -> bool {
        self.is_visible()
            && px >= self.x + self.w - 36
            && px < self.x + self.w - 8
            && py >= self.y + 5
            && py < self.y + 27
    }
}

struct TerminalApp {
    lines: [[u8; TERM_COLS]; TERM_ROWS],
    lens: [usize; TERM_ROWS],
    count: usize,
    scroll_back: usize,
    input: [u8; MAX_LINE],
    input_len: usize,
    history: History,
    hist_pos: Option<usize>,
}

impl TerminalApp {
    const fn new() -> Self {
        Self {
            lines: [[0; TERM_COLS]; TERM_ROWS],
            lens: [0; TERM_ROWS],
            count: 0,
            scroll_back: 0,
            input: [0; MAX_LINE],
            input_len: 0,
            history: History::new(),
            hist_pos: None,
        }
    }

    fn clear(&mut self) {
        self.count = 0;
        self.scroll_back = 0;
        self.lens = [0; TERM_ROWS];
    }

    fn scroll(&mut self, delta: i32) {
        if delta > 0 {
            self.scroll_back =
                (self.scroll_back + (delta as usize) * 2).min(self.count.saturating_sub(4));
        } else if delta < 0 {
            self.scroll_back = self.scroll_back.saturating_sub(((-delta) as usize) * 2);
        }
    }

    fn push_line(&mut self, text: &str) {
        self.scroll_back = 0;
        let bytes = text.as_bytes();
        if self.count >= TERM_ROWS {
            for i in 1..TERM_ROWS {
                self.lines[i - 1] = self.lines[i];
                self.lens[i - 1] = self.lens[i];
            }
            self.count = TERM_ROWS - 1;
        }
        let slot = self.count;
        let n = bytes.len().min(TERM_COLS);
        self.lines[slot][..n].copy_from_slice(&bytes[..n]);
        self.lens[slot] = n;
        self.count += 1;
    }

    fn push_output(&mut self, s: &str) {
        for raw_line in s.split('\n') {
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() && s.ends_with('\n') && raw_line.is_empty() {
                continue;
            }
            let mut rest = line;
            if rest.is_empty() {
                self.push_line("");
            } else {
                while !rest.is_empty() {
                    let take = rest.len().min(TERM_COLS);
                    self.push_line(&rest[..take]);
                    rest = &rest[take..];
                }
            }
        }
    }

    fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if (ev.modifiers & KeyEvent::MOD_CTRL) != 0 && ev.code == KeyCode::Char {
            if ev.ascii == b'c' || ev.ascii == b'C' {
                self.input_len = 0;
                self.push_line("^C");
                sys::write_str("^C\nzirv> ");
                return true;
            }
            if ev.ascii == b'l' || ev.ascii == b'L' {
                self.clear();
                return true;
            }
        }

        match ev.code {
            KeyCode::Enter => {
                let mut cmd_copy = [0u8; MAX_LINE];
                let len = self.input_len;
                cmd_copy[..len].copy_from_slice(&self.input[..len]);
                self.input_len = 0;
                self.hist_pos = None;

                let cmd = core::str::from_utf8(&cmd_copy[..len]).unwrap_or("").trim();
                let mut prompt_line = [0u8; TERM_COLS];
                let mut pw = BufWriter::new(&mut prompt_line);
                let _ = write!(pw, "zirv> {}", cmd);
                if let Ok(pl) = core::str::from_utf8(pw.as_bytes()) {
                    self.push_line(pl);
                }
                sys::write_str("\n");

                if !cmd.is_empty() {
                    self.history.push(cmd);
                    let mut out_accum = [0u8; 8192];
                    let mut out_len = 0usize;
                    let outcome = execute_pipeline(cmd, &self.history, |chunk| {
                        sys::write_str(chunk);
                        let b = chunk.as_bytes();
                        let avail = out_accum.len().saturating_sub(out_len);
                        let n = b.len().min(avail);
                        out_accum[out_len..out_len + n].copy_from_slice(&b[..n]);
                        out_len += n;
                    });
                    if outcome == ExecOutcome::ClearScreen {
                        self.clear();
                    } else if let Ok(text) = core::str::from_utf8(&out_accum[..out_len]) {
                        self.push_output(text);
                    }
                }
                sys::write_str("zirv> ");
                true
            }
            KeyCode::Backspace => {
                if self.input_len > 0 {
                    self.input_len -= 1;
                    sys::write_str("\x08 \x08");
                    true
                } else {
                    false
                }
            }
            KeyCode::Up => {
                let total = self.history.len();
                if total > 0 {
                    let next = match self.hist_pos {
                        None => total - 1,
                        Some(p) => p.saturating_sub(1),
                    };
                    self.hist_pos = Some(next);
                    let entry = self.history.get(next).as_bytes();
                    let n = entry.len().min(MAX_LINE);
                    self.input[..n].copy_from_slice(&entry[..n]);
                    self.input_len = n;
                    true
                } else {
                    false
                }
            }
            KeyCode::Down => {
                let total = self.history.len();
                if let Some(p) = self.hist_pos {
                    if p + 1 < total {
                        let next = p + 1;
                        self.hist_pos = Some(next);
                        let entry = self.history.get(next).as_bytes();
                        let n = entry.len().min(MAX_LINE);
                        self.input[..n].copy_from_slice(&entry[..n]);
                        self.input_len = n;
                    } else {
                        self.hist_pos = None;
                        self.input_len = 0;
                    }
                    true
                } else {
                    false
                }
            }
            KeyCode::Char => {
                if self.input_len + 1 < MAX_LINE && (0x20..=0x7E).contains(&ev.ascii) {
                    self.input[self.input_len] = ev.ascii;
                    self.input_len += 1;
                    let ch = [ev.ascii];
                    if let Ok(s) = core::str::from_utf8(&ch) {
                        sys::write_str(s);
                    }
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

struct CachedTelemetry {
    sys: SysInfo,
    gpu: GpuInfo,
    net: NetInfo,
    audio: AudioInfo,
    rtc: RtcTime,
    modes: [DisplayMode; 12],
    mode_count: usize,
    tasks: [TaskRecord; 16],
    task_count: usize,
    drivers: [DriverRecord; 16],
    driver_count: usize,
    devices: [DeviceRecord; 24],
    device_count: usize,
    disks: [DiskRecord; 8],
    disk_count: usize,
    store_entries: [StoreEntryInfo; 16],
    store_count: usize,
}

impl CachedTelemetry {
    fn refresh(&mut self) {
        if let Ok(s) = sys::sys_info() {
            self.sys = s;
        }
        if let Ok(g) = sys::gpu_info() {
            self.gpu = g;
        }
        if let Ok(n) = sys::net_info() {
            self.net = n;
        }
        if let Ok(a) = sys::audio_info() {
            self.audio = a;
        }
        if let Ok(r) = sys::rtc_read() {
            self.rtc = r;
        }
        self.mode_count = sys::display_list_modes(&mut self.modes).unwrap_or(0);
        self.task_count = sys::list_tasks(&mut self.tasks).unwrap_or(0);
        self.driver_count = sys::list_drivers(&mut self.drivers).unwrap_or(0);
        self.device_count = sys::list_devices(&mut self.devices).unwrap_or(0);
        self.disk_count = sys::list_disks(&mut self.disks).unwrap_or(0);
        self.store_count = sys::store_list(&mut self.store_entries).unwrap_or(0);
        files_app().refresh();
    }
}

static mut TERMINAL: TerminalApp = TerminalApp::new();
static mut NOTES: NotesApp = NotesApp::new();
static mut CALC: CalcApp = CalcApp::new();
static mut NET_UI: NetUiApp = NetUiApp::new();
static mut CLOCK: ClockApp = ClockApp::new();
static mut GAMES: GamesSuite = GamesSuite::new();
static mut TASKMGR: TaskManagerApp = TaskManagerApp::new();
static mut FILES_APP: FilesApp = FilesApp::new();

#[inline]
fn files_app() -> &'static mut FilesApp {
    unsafe { &mut *core::ptr::addr_of_mut!(FILES_APP) }
}

static mut TELEMETRY: CachedTelemetry = CachedTelemetry {
    sys: SysInfo {
        os_name: [0; 16],
        kernel_name: [0; 16],
        kernel_version: [0; 16],
        cpu_vendor: [0; 16],
        cpu_brand: [0; 48],
        cpus_detected: 1,
        cpus_online: 1,
        phys_addr_bits: 46,
        _pad_arch: 0,
        arch_max_ram_bytes: 0,
        total_ram_bytes: 0,
        free_ram_bytes: 0,
        max_phys_addr: 0,
        heap_used_bytes: 0,
        heap_total_bytes: 0,
        uptime_ns: 0,
        tick_hz: 250,
        fb_width: 0,
        fb_height: 0,
        driver_count: 0,
        device_count: 0,
        disk_count: 0,
        live_media_mode: 1,
        active_tasks: 0,
        active_threads: 0,
    },
    gpu: GpuInfo {
        adapter_name: [0; 32],
        driver_name: [0; 16],
        vendor_id: 0,
        device_id: 0,
        width: 0,
        height: 0,
        stride: 0,
        bpp: 32,
        refresh_hz: 60,
        mode_count: 0,
        vram_phys: 0,
        vram_size: 0,
        double_buffered: 0,
        modeset_supported: 0,
        vsync_enabled: 0,
        brightness_pct: 100,
        transparency_supported: 0,
        transparency_enabled: 0,
        gpu_class: 0,
        pat_wc_enabled: 0,
        accel_flags: 0,
        compute_units: 0,
        shared_mem_mb: 0,
        api_version: 0x0002_0000,
    },
    net: NetInfo {
        present: 0,
        link_up: 0,
        dhcp_ok: 0,
        static_cfg: 0,
        speed_mbps: 0,
        mac: [0; 6],
        mtu: 1500,
        ip: [0; 4],
        mask: [0; 4],
        gateway: [0; 4],
        dns: [0; 4],
        dns_secondary: [0; 4],
        dhcp_server: [0; 4],
        lease_secs: 0,
        lease_remaining_secs: 0,
        arp_entries: 0,
        dns_cache_entries: 0,
        route_count: 0,
        _pad2: 0,
        rx_packets: 0,
        tx_packets: 0,
        rx_bytes: 0,
        tx_bytes: 0,
        rx_errors: 0,
        tx_errors: 0,
        icmp_rx: 0,
        icmp_tx: 0,
        udp_tx: 0,
        tcp_tx: 0,
        adapter_name: [0; 32],
        driver_name: [0; 16],
        stack_name: [0; 16],
    },
    audio: AudioInfo {
        present: 0,
        muted: 0,
        volume_pct: 75,
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 16,
        controller_kind: 0,
        streams_played: 0,
        device_name: [0; 32],
        driver_name: [0; 16],
    },
    rtc: RtcTime {
        year: 2026,
        month: 1,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
        _pad: 0,
    },
    modes: [DisplayMode {
        width: 0,
        height: 0,
        bpp: 32,
        refresh_hz: 60,
    }; 12],
    mode_count: 0,
    tasks: [TaskRecord {
        task_id: 0,
        thread_count: 0,
        handle_count: 0,
        name: [0; 24],
        state: [0; 16],
    }; 16],
    task_count: 0,
    drivers: [DriverRecord {
        name: [0; 24],
        category: [0; 16],
        domain: [0; 12],
        active: 0,
        _pad: [0; 3],
    }; 16],
    driver_count: 0,
    devices: [DeviceRecord {
        bus: 0,
        slot: 0,
        func: 0,
        irq: 0,
        vendor_id: 0,
        device_id: 0,
        class_code: 0,
        subclass: 0,
        prog_if: 0,
        _pad: 0,
        bar0: 0,
        class_name: [0; 24],
        vendor_name: [0; 16],
        driver_name: [0; 16],
    }; 24],
    device_count: 0,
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
    store_entries: [StoreEntryInfo {
        name: [0; 32],
        kind: [0; 12],
        size_bytes: 0,
    }; 16],
    store_count: 0,
};

/// Ordered desktop shortcuts & executive Start menu catalog:
/// `(window_idx, icon, label, subtitle, category [0=Work, 1=System, 2=Media], accent)`.
const DESKTOP_APPS: [(usize, IconId, &str, &str, u8, u32); NUM_APPS] = [
    (4, IconId::Notes, "Notes", "Documents & memos", 0, 0xB45309),
    (2, IconId::Storage, "Files", "ZirvFS explorer & VCS", 0, 0x1D4ED8),
    (5, IconId::Calculator, "Calculator", "Finance & math", 0, 0x0F766E),
    (6, IconId::Clock, "Clock", "World time & timer", 0, 0x334155),
    (1, IconId::SysMon, "Task Manager", "Processes & metrics", 1, 0x047857),
    (3, IconId::Display, "Settings", "Theme, display & sound", 1, 0x1D4ED8),
    (0, IconId::Terminal, "Terminal", "ZirvShell command line", 1, 0x334155),
    (7, IconId::Games, "Games", "Interactive 3D suite", 2, 0x475569),
];

/// Short taskbar label per `window_idx` (shown dynamically when open or user-pinned).
fn taskbar_short_label(win_idx: usize) -> &'static str {
    match win_idx {
        0 => "Terminal",
        1 => "Task Mgr",
        2 => "Files",
        3 => "Settings",
        4 => "Notes",
        5 => "Calculator",
        6 => "Clock",
        7 => "Games",
        _ => "App",
    }
}

struct Desktop {
    windows: [Window; NUM_APPS],
    z_order: [usize; NUM_APPS],
    /// Desktop icon grid coordinates `(col, row)` indexed by `slot` in `DESKTOP_APPS`.
    icon_grid: [(i32, i32); NUM_APPS],
    /// User-pinned apps (ALL `false` by default — taskbar shows only open apps!).
    pinned_apps: [bool; NUM_APPS],
    /// User-rearrangeable taskbar ordering of `window_idx`.
    taskbar_order: [usize; NUM_APPS],
    focused: usize,
    settings_tab: SettingsTab,
    theme_mode: ThemeMode,
    accent_idx: usize,
    start_open: bool,
    start_cat: usize, // 0 = All, 1 = Work, 2 = System
    audio_flyout: bool,
    ctx_menu: ContextMenu,
    drag: DragState,
    prev_buttons: u8,
    hover: HoverTarget,
    mouse: MouseState,
}

// ---- Shell layout metrics ----
const TB_TAB_X0: i32 = 122;
const TB_TAB_W: i32 = 148;
const TB_TAB_STRIDE: i32 = 154;
const TB_TRAY_W: i32 = 282;
const ICON_W: i32 = 94;
const ICON_H: i32 = 80;
const ICON_COL_W: i32 = 106;
const ICON_ROW_H: i32 = 92;
const ICON_X0: i32 = 20;
const ICON_Y0: i32 = 24;
const START_W: i32 = 580;
const START_H: i32 = 470;
const START_SIDEBAR_W: i32 = 160;
const START_ROW_H: i32 = 44;
const FLYOUT_W: i32 = 304;
const FLYOUT_H: i32 = 176;
const LAYOUT_KEY: &str = "desktop.layout";
const TASKBAR_KEY: &str = "taskbar.cfg";
const START_CATS: [&str; 4] = ["All apps", "Work", "System", "Media"];
const START_QUICK: [(&str, SettingsTab); 3] = [
    ("Personalize", SettingsTab::Personalize),
    ("Sound", SettingsTab::Sound),
    ("Display", SettingsTab::Display),
];
const SOUND_PRESETS: [u8; 4] = [25, 50, 75, 100];

#[inline]
fn pt_in(px: i32, py: i32, x: i32, y: i32, w: i32, h: i32) -> bool {
    px >= x && px < x + w && py >= y && py < y + h
}

#[inline]
fn ce(label: &'static str, action: ContextAction, sep_before: bool) -> ContextEntry {
    ContextEntry { label, action, sep_before }
}

// ---- Audio helpers (shared by taskbar flyout & Settings > Sound) ----
fn refresh_audio(tel: &mut CachedTelemetry) {
    if let Ok(a) = sys::audio_info() {
        tel.audio = a;
    }
}

fn audio_nudge_volume(tel: &mut CachedTelemetry, delta: i32) {
    let v = (tel.audio.volume_pct as i32 + delta).clamp(0, 100) as u8;
    let _ = sys::audio_set_volume(v);
    if delta > 0 && tel.audio.muted != 0 {
        let _ = sys::audio_set_mute(false);
    }
    refresh_audio(tel);
    if tel.audio.muted == 0 && v > 0 {
        let _ = sys::audio_play_tone(660, 40);
    }
}

fn audio_set_level(tel: &mut CachedTelemetry, v: u8) {
    let _ = sys::audio_set_volume(v);
    if v > 0 && tel.audio.muted != 0 {
        let _ = sys::audio_set_mute(false);
    }
    refresh_audio(tel);
    if tel.audio.muted == 0 && v > 0 {
        let _ = sys::audio_play_tone(660, 40);
    }
}

fn audio_toggle_mute(tel: &mut CachedTelemetry) {
    let _ = sys::audio_set_mute(tel.audio.muted == 0);
    refresh_audio(tel);
}

fn audio_test_chime(tel: &mut CachedTelemetry) {
    let _ = sys::audio_play_chime();
    refresh_audio(tel);
}

/// Minimal 20x18 speaker glyph (no dedicated icon in the atlas).
fn draw_speaker_glyph(comp: &mut FluxCompositor, x: i32, y: i32, rgb: u32, muted: bool, level: u8) {
    comp.fill_rect(x + 1, y + 6, 4, 6, rgb);
    for i in 0..5 {
        comp.fill_rect(x + 5 + i, y + 6 - i, 1, 6 + i * 2, rgb);
    }
    if muted {
        for i in 0..6 {
            comp.fill_rect(x + 12 + i, y + 6 + i, 1, 1, rgb);
            comp.fill_rect(x + 17 - i, y + 6 + i, 1, 1, rgb);
        }
    } else {
        if level > 0 {
            comp.fill_rect(x + 12, y + 7, 2, 4, rgb);
        }
        if level > 33 {
            comp.fill_rect(x + 15, y + 5, 2, 8, rgb);
        }
        if level > 66 {
            comp.fill_rect(x + 18, y + 3, 2, 12, rgb);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_desktop_icon(
    comp: &mut FluxCompositor,
    ix: i32,
    iy: i32,
    icon: IconId,
    label: &str,
    col: u32,
    hovered: bool,
    lifted: bool,
) {
    let pal = comp.palette();
    if lifted {
        comp.fill_rounded_rect(ix + 3, iy + 6, ICON_W, ICON_H, 0x000000, 60);
    }
    if hovered || lifted {
        comp.fill_rounded_rect(ix, iy, ICON_W, ICON_H, pal.tile_base, if pal.is_light { 200 } else { 170 });
        comp.stroke_rect_alpha(ix, iy, ICON_W, ICON_H, if lifted { pal.accent } else { pal.divider }, 190);
    }
    let badge_bg = if pal.is_light { 0xFFFFFF } else { 0x1A2130 };
    let icon_col = if pal.is_light { col } else { zirv_flux::blend_rgb_fast(col, 0xE2E8F0, 100) };
    comp.fill_rounded_rect(ix + 25, iy + 8, 44, 42, badge_bg, if hovered || lifted { 235 } else { 195 });
    comp.stroke_rect_alpha(ix + 25, iy + 8, 44, 42, if hovered || lifted { icon_col } else { pal.divider }, 165);
    comp.draw_icon_28(icon, ix + 33, iy + 15, icon_col);
    let lw = font_ui_15().measure_str(label);
    let tx = ix + (ICON_W - lw) / 2;
    if !pal.is_light {
        comp.draw_ui(tx + 1, iy + 56, label, 0x05080F);
    }
    comp.draw_ui(tx, iy + 55, label, pal.text_primary);
}

impl Desktop {
    fn new(sw: i32, sh: i32) -> Self {
        let term_w = (sw - 640).clamp(560, 800);
        let term_h = (sh - 240).clamp(390, 520);
        let games_w = 740.min(sw - 120);
        let games_h = 544.min(sh - TASKBAR_H - 48);
        let games_x = ((sw - games_w) / 2).max(120);
        let games_y = ((sh - TASKBAR_H - games_h) / 2).max(32);
        let set_w = 760.min(sw - 180);
        let set_h = 496;
        let set_x = ((sw - set_w) / 2).max(120);
        let set_y = ((sh - TASKBAR_H - set_h) / 2).max(40);
        let tm_w = 620.min(sw - 120);
        let tm_h = 480.min(sh - TASKBAR_H - 48);

        let mut icon_grid = [(0i32, 0i32); NUM_APPS];
        for (s, cell) in icon_grid.iter_mut().enumerate() {
            *cell = Self::default_cell(s);
        }
        let mut taskbar_order = [0usize; NUM_APPS];
        for (i, o) in taskbar_order.iter_mut().enumerate() {
            *o = i;
        }

        Self {
            windows: [
                Window {
                    kind: AppKind::Terminal,
                    icon: IconId::Terminal,
                    title: "Terminal",
                    x: 180,
                    y: 72,
                    w: term_w,
                    h: term_h,
                    open: false,
                    minimized: false,
                    accent: 0x334155,
                },
                Window {
                    kind: AppKind::Activity,
                    icon: IconId::SysMon,
                    title: "Task Manager",
                    x: 220,
                    y: 70,
                    w: tm_w,
                    h: tm_h,
                    open: false,
                    minimized: false,
                    accent: 0x047857,
                },
                Window {
                    kind: AppKind::Files,
                    icon: IconId::Storage,
                    title: "Files - ZirvFS",
                    x: 200,
                    y: 90,
                    w: 720,
                    h: 460,
                    open: false,
                    minimized: false,
                    accent: 0x1D4ED8,
                },
                Window {
                    kind: AppKind::Settings,
                    icon: IconId::Display,
                    title: "Settings",
                    x: set_x,
                    y: set_y,
                    w: set_w,
                    h: set_h,
                    open: false,
                    minimized: false,
                    accent: 0x1D4ED8,
                },
                Window {
                    kind: AppKind::Notes,
                    icon: IconId::Notes,
                    title: "Notes",
                    x: 240,
                    y: 110,
                    w: 456,
                    h: 396,
                    open: false,
                    minimized: false,
                    accent: 0xB45309,
                },
                Window {
                    kind: AppKind::Calculator,
                    icon: IconId::Calculator,
                    title: "Calculator",
                    x: 280,
                    y: 110,
                    w: 316,
                    h: 444,
                    open: false,
                    minimized: false,
                    accent: 0x0F766E,
                },
                Window {
                    kind: AppKind::Clock,
                    icon: IconId::Clock,
                    title: "Clock & Stopwatch",
                    x: ((sw - 380) / 2).max(200),
                    y: 200,
                    w: 380,
                    h: 356,
                    open: false,
                    minimized: false,
                    accent: 0x334155,
                },
                Window {
                    kind: AppKind::Games,
                    icon: IconId::Games,
                    title: "Games",
                    x: games_x,
                    y: games_y,
                    w: games_w,
                    h: games_h,
                    open: false,
                    minimized: false,
                    accent: 0x475569,
                },
            ],
            z_order: [0, 1, 2, 4, 5, 6, 3, 7],
            icon_grid,
            pinned_apps: [false; NUM_APPS],
            taskbar_order,
            focused: 7,
            settings_tab: SettingsTab::Personalize,
            theme_mode: ThemeMode::Light,
            accent_idx: 0,
            start_open: false,
            start_cat: 0,
            audio_flyout: false,
            ctx_menu: ContextMenu::closed(),
            drag: DragState::None,
            prev_buttons: 0,
            hover: HoverTarget::None,
            mouse: MouseState {
                x: sw / 2,
                y: sh / 2,
                dx: 0,
                dy: 0,
                scroll: 0,
                buttons: 0,
                moved: 0,
                is_absolute: 0,
                has_wheel: 0,
            },
        }
    }

    fn clamp_to_viewport(&mut self, sw: i32, sh: i32) {
        let max_y = (sh - TASKBAR_H - TITLEBAR_H).max(0);
        for w in &mut self.windows {
            w.w = w.w.min((sw - 24).max(300));
            w.h = w.h.min((sh - TASKBAR_H - 24).max(260));
            w.x = w.x.clamp(0, (sw - w.w).max(0));
            w.y = w.y.clamp(0, max_y);
        }
        self.mouse.x = self.mouse.x.clamp(0, (sw - 1).max(0));
        self.mouse.y = self.mouse.y.clamp(0, (sh - 1).max(0));
        self.ctx_menu.open = false;
    }

    // ------------------------------------------------------------------
    // Window management
    // ------------------------------------------------------------------

    fn top_visible_window(&self) -> Option<usize> {
        self.z_order.iter().rev().copied().find(|&i| self.windows[i].is_visible())
    }

    fn refocus(&mut self) {
        if let Some(i) = self.top_visible_window() {
            self.focused = i;
        }
    }

    fn raise_window(&mut self, win_idx: usize) {
        self.windows[win_idx].open = true;
        self.windows[win_idx].minimized = false;
        self.focused = win_idx;
        if let Some(pos) = self.z_order.iter().position(|&i| i == win_idx) {
            for k in pos..(NUM_APPS - 1) {
                self.z_order[k] = self.z_order[k + 1];
            }
            self.z_order[NUM_APPS - 1] = win_idx;
        }
    }

    fn minimize_window(&mut self, win_idx: usize) {
        if self.windows[win_idx].open {
            self.windows[win_idx].minimized = true;
        }
        if self.focused == win_idx {
            self.refocus();
        }
    }

    fn close_window(&mut self, win_idx: usize, games: &mut GamesSuite) {
        self.windows[win_idx].open = false;
        self.windows[win_idx].minimized = false;
        if win_idx == 7 {
            let (t, a) = games.return_to_hub();
            self.windows[7].title = t;
            self.windows[7].accent = a;
        }
        if self.focused == win_idx {
            self.refocus();
        }
    }

    /// Taskbar click semantics: open -> restore -> minimize-if-focused -> bring to front.
    fn taskbar_activate(&mut self, win_idx: usize) {
        let w = self.windows[win_idx];
        if !w.open || w.minimized {
            self.raise_window(win_idx);
        } else if self.focused == win_idx {
            self.minimize_window(win_idx);
        } else {
            self.raise_window(win_idx);
        }
    }

    fn app_summaries(&self) -> [AppSummary; NUM_APPS] {
        let mut out = [AppSummary {
            win_idx: 0,
            name: "",
            open: false,
            minimized: false,
            focused: false,
        }; NUM_APPS];
        for (i, s) in out.iter_mut().enumerate() {
            let w = &self.windows[i];
            *s = AppSummary {
                win_idx: i,
                name: w.title,
                open: w.open,
                minimized: w.minimized,
                focused: self.focused == i && w.is_visible(),
            };
        }
        out
    }

    // ------------------------------------------------------------------
    // Taskbar (open + user-pinned apps only, drag-reorderable)
    // ------------------------------------------------------------------

    fn taskbar_capacity(sw: i32) -> usize {
        ((sw - TB_TRAY_W - TB_TAB_X0) / TB_TAB_STRIDE).max(1) as usize
    }

    fn taskbar_items(&self, sw: i32) -> ([usize; NUM_APPS], usize) {
        let mut out = [0usize; NUM_APPS];
        let mut n = 0usize;
        let cap = Self::taskbar_capacity(sw).min(NUM_APPS);
        for &w in &self.taskbar_order {
            if n >= cap {
                break;
            }
            if self.windows[w].open || self.pinned_apps[w] {
                out[n] = w;
                n += 1;
            }
        }
        (out, n)
    }

    #[inline]
    fn taskbar_tab_x(i: usize) -> i32 {
        TB_TAB_X0 + (i as i32) * TB_TAB_STRIDE
    }

    fn move_in_taskbar_order(&mut self, win_idx: usize, target_win: usize) {
        let pa = self.taskbar_order.iter().position(|&w| w == win_idx);
        let pb = self.taskbar_order.iter().position(|&w| w == target_win);
        if let (Some(pa), Some(pb)) = (pa, pb) {
            if pa == pb {
                return;
            }
            let v = self.taskbar_order[pa];
            if pa < pb {
                for k in pa..pb {
                    self.taskbar_order[k] = self.taskbar_order[k + 1];
                }
            } else {
                for k in ((pb + 1)..=pa).rev() {
                    self.taskbar_order[k] = self.taskbar_order[k - 1];
                }
            }
            self.taskbar_order[pb] = v;
        }
    }

    // ------------------------------------------------------------------
    // Desktop icon grid (drag-rearrangeable, persisted)
    // ------------------------------------------------------------------

    #[inline]
    fn default_cell(slot: usize) -> (i32, i32) {
        ((slot / 5) as i32, (slot % 5) as i32)
    }

    #[inline]
    fn cell_pos(cell: (i32, i32)) -> (i32, i32) {
        (ICON_X0 + cell.0 * ICON_COL_W, ICON_Y0 + cell.1 * ICON_ROW_H)
    }

    #[inline]
    fn desktop_tile_pos(&self, slot: usize) -> (i32, i32) {
        Self::cell_pos(self.icon_grid[slot])
    }

    #[inline]
    fn icon_visible(&self, slot: usize, sh: i32) -> bool {
        let (_, iy) = self.desktop_tile_pos(slot);
        iy + ICON_H < sh - TASKBAR_H
    }

    fn icon_grid_dims(sw: i32, sh: i32) -> (i32, i32) {
        let cols = ((sw - ICON_X0 - ICON_W) / ICON_COL_W + 1).max(1);
        let rows = ((sh - TASKBAR_H - ICON_Y0 - ICON_H - 1) / ICON_ROW_H + 1).max(1);
        (cols, rows)
    }

    fn icon_drop_cell(x: i32, y: i32, sw: i32, sh: i32) -> (i32, i32) {
        let (cols, rows) = Self::icon_grid_dims(sw, sh);
        let c = ((x - ICON_X0 + ICON_COL_W / 2).max(0) / ICON_COL_W).min(cols - 1);
        let r = ((y - ICON_Y0 + ICON_ROW_H / 2).max(0) / ICON_ROW_H).min(rows - 1);
        (c, r)
    }

    #[inline]
    fn ghost_rect(x: i32, y: i32) -> DirtyRect {
        DirtyRect::new(x - 6, y - 6, ICON_W + 14, ICON_H + 16)
    }

    #[inline]
    fn cell_rect(cell: (i32, i32)) -> DirtyRect {
        let (x, y) = Self::cell_pos(cell);
        Self::ghost_rect(x, y)
    }

    fn place_icon(&mut self, slot: usize, cell: (i32, i32)) {
        for o in 0..NUM_APPS {
            if o != slot && self.icon_grid[o] == cell {
                self.icon_grid[o] = self.icon_grid[slot];
                break;
            }
        }
        self.icon_grid[slot] = cell;
    }

    fn reset_icons(&mut self) {
        for s in 0..NUM_APPS {
            self.icon_grid[s] = Self::default_cell(s);
        }
    }

    fn sort_icons(&mut self, sw: i32, sh: i32) {
        let mut order = [0usize; NUM_APPS];
        for (i, o) in order.iter_mut().enumerate() {
            *o = i;
        }
        for i in 1..NUM_APPS {
            let mut j = i;
            while j > 0 && DESKTOP_APPS[order[j]].2 < DESKTOP_APPS[order[j - 1]].2 {
                order.swap(j, j - 1);
                j -= 1;
            }
        }
        let (_, rows) = Self::icon_grid_dims(sw, sh);
        for (k, &s) in order.iter().enumerate() {
            self.icon_grid[s] = ((k as i32) / rows, (k as i32) % rows);
        }
    }

    fn save_layout(&self) {
        let mut b = [0u8; NUM_APPS * 2];
        for s in 0..NUM_APPS {
            b[s * 2] = self.icon_grid[s].0.clamp(0, 255) as u8;
            b[s * 2 + 1] = self.icon_grid[s].1.clamp(0, 255) as u8;
        }
        let _ = sys::store_write(LAYOUT_KEY, &b);
    }

    fn save_taskbar(&self) {
        let mut b = [0u8; NUM_APPS * 2];
        for i in 0..NUM_APPS {
            b[i] = self.taskbar_order[i] as u8;
            b[NUM_APPS + i] = self.pinned_apps[i] as u8;
        }
        let _ = sys::store_write(TASKBAR_KEY, &b);
    }

    fn load_persisted(&mut self) {
        let mut b = [0u8; NUM_APPS * 2];
        if let Ok(n) = sys::store_read(LAYOUT_KEY, &mut b) {
            if n >= NUM_APPS * 2 {
                let mut ok = true;
                for s in 0..NUM_APPS {
                    if b[s * 2] > 40 || b[s * 2 + 1] > 40 {
                        ok = false;
                    }
                    for t in 0..s {
                        if b[s * 2] == b[t * 2] && b[s * 2 + 1] == b[t * 2 + 1] {
                            ok = false;
                        }
                    }
                }
                if ok {
                    for s in 0..NUM_APPS {
                        self.icon_grid[s] = (b[s * 2] as i32, b[s * 2 + 1] as i32);
                    }
                }
            }
        }

        let mut t = [0u8; NUM_APPS * 2];
        if let Ok(n) = sys::store_read(TASKBAR_KEY, &mut t) {
            if n >= NUM_APPS * 2 {
                let mut seen = [false; NUM_APPS];
                let mut ok = true;
                for &v in t.iter().take(NUM_APPS) {
                    let v = v as usize;
                    if v >= NUM_APPS || seen[v] {
                        ok = false;
                        break;
                    }
                    seen[v] = true;
                }
                if ok {
                    for i in 0..NUM_APPS {
                        self.taskbar_order[i] = t[i] as usize;
                        self.pinned_apps[i] = t[NUM_APPS + i] != 0;
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Popup geometry
    // ------------------------------------------------------------------

    fn start_menu_rect(&self, sh: i32) -> DirtyRect {
        let tb_y = sh - TASKBAR_H;
        DirtyRect::new(12, tb_y - START_H - 10, START_W, START_H)
    }

    fn audio_flyout_rect(&self, sw: i32, sh: i32) -> DirtyRect {
        DirtyRect::new(sw - FLYOUT_W - 12, sh - TASKBAR_H - FLYOUT_H - 10, FLYOUT_W, FLYOUT_H)
    }

    fn start_filtered(&self) -> ([usize; NUM_APPS], usize) {
        let mut out = [0usize; NUM_APPS];
        let mut n = 0usize;
        for (slot, app) in DESKTOP_APPS.iter().enumerate() {
            if self.start_cat == 0 || app.4 as usize + 1 == self.start_cat {
                out[n] = slot;
                n += 1;
            }
        }
        (out, n)
    }

    fn start_hit(&self, px: i32, py: i32, sh: i32) -> HoverTarget {
        let sm = self.start_menu_rect(sh);
        for i in 0..START_CATS.len() {
            if pt_in(px, py, sm.x0 + 12, sm.y0 + 60 + (i as i32) * 40, START_SIDEBAR_W - 24, 34) {
                return HoverTarget::StartCat(i);
            }
        }
        for i in 0..START_QUICK.len() {
            if pt_in(px, py, sm.x0 + 12, sm.y0 + 258 + (i as i32) * 36, START_SIDEBAR_W - 24, 30) {
                return HoverTarget::StartQuick(i);
            }
        }
        let (_, n) = self.start_filtered();
        let lx = sm.x0 + START_SIDEBAR_W + 12;
        let lw = START_W - START_SIDEBAR_W - 24;
        for r in 0..n {
            let ry = sm.y0 + 60 + (r as i32) * START_ROW_H;
            if pt_in(px, py, lx, ry, lw, START_ROW_H - 4) {
                return HoverTarget::StartApp(r);
            }
        }
        let fy = sm.y1 - 50;
        if pt_in(px, py, sm.x1 - 280, fy, 128, 34) {
            return HoverTarget::StartReboot;
        }
        if pt_in(px, py, sm.x1 - 142, fy, 128, 34) {
            return HoverTarget::StartShutdown;
        }
        HoverTarget::None
    }

    fn flyout_hit(&self, px: i32, py: i32, sw: i32, sh: i32) -> HoverTarget {
        let fr = self.audio_flyout_rect(sw, sh);
        let bw4 = (FLYOUT_W - 56) / 4;
        for i in 0..4 {
            let bx = fr.x0 + 16 + (i as i32) * (bw4 + 8);
            if pt_in(px, py, bx, fr.y0 + 92, bw4, 32) {
                return HoverTarget::AudioFlyoutBtn(i);
            }
        }
        if pt_in(px, py, fr.x0 + 16, fr.y0 + 134, FLYOUT_W - 32, 28) {
            return HoverTarget::AudioFlyoutBtn(4);
        }
        HoverTarget::None
    }

    #[inline]
    fn settings_content_origin(&self) -> (i32, i32, i32) {
        let w = &self.windows[3];
        let cx = w.x + 14 + SETTINGS_SIDEBAR_W + 14;
        let cy = w.y + TITLEBAR_H + 14;
        let cw = w.w - 28 - SETTINGS_SIDEBAR_W - 14;
        (cx, cy, cw)
    }

    // ------------------------------------------------------------------
    // Hit testing
    // ------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn hit_test_hover(
        &self,
        px: i32,
        py: i32,
        sw: i32,
        sh: i32,
        games: &GamesSuite,
        taskmgr: &TaskManagerApp,
        tel: &CachedTelemetry,
    ) -> HoverTarget {
        let tb_y = sh - TASKBAR_H;

        // 0. Context menu (always top-most)
        if self.ctx_menu.open {
            if let Some(i) = self.ctx_menu.hit_test(px, py) {
                return HoverTarget::ContextItem(i);
            }
            let m = &self.ctx_menu;
            if pt_in(px, py, m.x, m.y, m.w, m.h) {
                return HoverTarget::None;
            }
        }

        // 1. Audio flyout
        if self.audio_flyout {
            let fr = self.audio_flyout_rect(sw, sh);
            if pt_in(px, py, fr.x0, fr.y0, fr.width(), fr.height()) {
                return self.flyout_hit(px, py, sw, sh);
            }
        }

        // 2. Start menu
        if self.start_open {
            let sm = self.start_menu_rect(sh);
            if pt_in(px, py, sm.x0, sm.y0, sm.width(), sm.height()) {
                return self.start_hit(px, py, sh);
            }
        }

        // 3. Taskbar
        if py >= tb_y {
            let in_row = py >= tb_y + 7 && py < tb_y + 43;
            if !in_row {
                return HoverTarget::None;
            }
            if px >= 12 && px < 114 {
                return HoverTarget::TaskbarStart;
            }
            let (_, n) = self.taskbar_items(sw);
            for i in 0..n {
                let bx = Self::taskbar_tab_x(i);
                if px >= bx && px < bx + TB_TAB_W {
                    return HoverTarget::TaskbarTab(i);
                }
            }
            if px >= sw - 294 && px < sw - 254 {
                return HoverTarget::TaskbarAudio;
            }
            if px >= sw - 248 && px < sw - 208 {
                return HoverTarget::TaskbarNet;
            }
            if px >= sw - 202 && px < sw - 50 {
                return HoverTarget::TaskbarClock;
            }
            if px >= sw - 44 && px < sw - 10 {
                return HoverTarget::TaskbarPower;
            }
            return HoverTarget::None;
        }

        // 4. Windows top-to-bottom
        for &idx in self.z_order.iter().rev() {
            let win = &self.windows[idx];
            if !win.contains(px, py) {
                continue;
            }
            if win.close_btn_contains(px, py) {
                return HoverTarget::WinClose(idx);
            }
            if win.min_btn_contains(px, py) {
                return HoverTarget::WinMin(idx);
            }
            if win.titlebar_contains(px, py) {
                return HoverTarget::WinTitle(idx);
            }
            let bx = win.x + 14;
            let by = win.y + TITLEBAR_H + 10;
            let bw = win.w - 28;
            let bh = win.h - TITLEBAR_H - 20;
            match win.kind {
                AppKind::Activity => {
                    let apps = self.app_summaries();
                    if let Some(id) = taskmgr.hit_test(px, py, bx, by, bw, bh, &apps, tel.task_count) {
                        return HoverTarget::TaskMgrBtn(id);
                    }
                }
                AppKind::Files => {
                    if let Some(id) = files_app().hit_test(px, py, bx, by, bw, bh) {
                        return HoverTarget::FilesBtn(id);
                    }
                }
                AppKind::Settings => {
                    let sx = win.x + 14;
                    let sy = win.y + TITLEBAR_H + 14;
                    for i in 0..SETTINGS_TABS.len() {
                        let ty = sy + 8 + (i as i32) * 44;
                        if px >= sx + 8 && px < sx + SETTINGS_SIDEBAR_W - 8 && py >= ty && py < ty + 36 {
                            return HoverTarget::SettingsNav(i);
                        }
                    }
                    let (cx, cy, cw) = self.settings_content_origin();
                    match self.settings_tab {
                        SettingsTab::Personalize => {
                            let mw = (cw - 14) / 2;
                            if py >= cy + 56 && py < cy + 94 {
                                if px >= cx && px < cx + mw {
                                    return HoverTarget::ThemeModeBtn(0);
                                }
                                if px >= cx + mw + 14 && px < cx + cw {
                                    return HoverTarget::ThemeModeBtn(1);
                                }
                            }
                            let aw = (cw - 20) / 3;
                            for i in 0..ACCENT_PRESETS.len() {
                                let ax = cx + ((i % 3) as i32) * (aw + 10);
                                let ay = cy + 132 + ((i / 3) as i32) * 44;
                                if pt_in(px, py, ax, ay, aw, 36) {
                                    return HoverTarget::ThemeAccent(i);
                                }
                            }
                            if pt_in(px, py, cx, cy + 252, 290, 36) {
                                return HoverTarget::ThemeTransparent;
                            }
                        }
                        SettingsTab::Display => {
                            for i in 0..tel.mode_count.min(8) {
                                let rx = cx + ((i % 2) as i32) * 190;
                                let ry = cy + 62 + ((i / 2) as i32) * 34;
                                if pt_in(px, py, rx, ry, 180, 28) {
                                    return HoverTarget::DisplayMode(i);
                                }
                            }
                            for i in 0..5 {
                                if pt_in(px, py, cx + (i as i32) * 92, cy + 224, 84, 28) {
                                    return HoverTarget::DisplayHz(i);
                                }
                            }
                            for i in 0..4 {
                                if pt_in(px, py, cx + (i as i32) * 92, cy + 282, 84, 28) {
                                    return HoverTarget::DisplayBright(i);
                                }
                            }
                            if pt_in(px, py, cx, cy + 328, 210, 32) {
                                return HoverTarget::DisplayVsync;
                            }
                        }
                        SettingsTab::Sound => {
                            for i in 0..8 {
                                let (rx, ry, rw, rh) = sound_btn_rect(i, cx, cy, cw);
                                if pt_in(px, py, rx, ry, rw, rh) {
                                    return HoverTarget::SoundBtn(i);
                                }
                            }
                        }
                        SettingsTab::Network => {
                            let gap = 8;
                            let btn_w = (cw - gap * 3) / 4;
                            let ry = cy + 28 + 276;
                            for i in 0..4 {
                                let rx = cx + (i as i32) * (btn_w + gap);
                                if pt_in(px, py, rx, ry, btn_w, 34) {
                                    return HoverTarget::NetBtn(i);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                AppKind::Notes => {
                    for i in 0..3 {
                        if pt_in(px, py, bx + (i as i32) * 86, by, 78, 28) {
                            return HoverTarget::NotesBtn(i);
                        }
                    }
                }
                AppKind::Calculator => {
                    let gap = 8;
                    let btn_w = (bw - gap * 3) / 4;
                    let btn_h = 52;
                    for i in 0..20 {
                        let rx = bx + ((i % 4) as i32) * (btn_w + gap);
                        let ry = by + 88 + ((i / 4) as i32) * (btn_h + gap);
                        if pt_in(px, py, rx, ry, btn_w, btn_h) {
                            return HoverTarget::CalcKey(i);
                        }
                    }
                }
                AppKind::Clock => {
                    let btn_w = (bw - 44) / 2;
                    let ry = by + 236;
                    if pt_in(px, py, bx + 16, ry, btn_w, 34) {
                        return HoverTarget::ClockBtn(0);
                    }
                    if pt_in(px, py, bx + 28 + btn_w, ry, btn_w, 34) {
                        return HoverTarget::ClockBtn(1);
                    }
                }
                AppKind::Games => {
                    if let Some(id) = games.hit_test(px, py, bx, by, bw) {
                        return HoverTarget::GamesBtn(id);
                    }
                }
                _ => {}
            }
            return HoverTarget::None;
        }

        // 5. Desktop icons
        for slot in 0..NUM_APPS {
            if !self.icon_visible(slot, sh) {
                continue;
            }
            let (ix, iy) = self.desktop_tile_pos(slot);
            if pt_in(px, py, ix, iy, ICON_W, ICON_H) {
                return HoverTarget::DesktopTile(slot);
            }
        }

        HoverTarget::None
    }

    fn hover_target_rect(&self, target: HoverTarget, sw: i32, sh: i32) -> DirtyRect {
        let tb_y = sh - TASKBAR_H;
        match target {
            HoverTarget::None => DirtyRect::EMPTY,
            HoverTarget::DesktopTile(slot) => {
                let (ix, iy) = self.desktop_tile_pos(slot);
                DirtyRect::new(ix - 4, iy - 4, ICON_W + 8, ICON_H + 8)
            }
            HoverTarget::TaskbarStart
            | HoverTarget::TaskbarTab(_)
            | HoverTarget::TaskbarAudio
            | HoverTarget::TaskbarNet
            | HoverTarget::TaskbarClock
            | HoverTarget::TaskbarPower => DirtyRect::new(0, tb_y, sw, TASKBAR_H),
            HoverTarget::StartCat(_)
            | HoverTarget::StartApp(_)
            | HoverTarget::StartQuick(_)
            | HoverTarget::StartReboot
            | HoverTarget::StartShutdown => self.start_menu_rect(sh).expand(6),
            HoverTarget::ContextItem(_) => self.ctx_menu.rect(),
            HoverTarget::AudioFlyoutBtn(_) => self.audio_flyout_rect(sw, sh).expand(6),
            HoverTarget::WinTitle(idx) | HoverTarget::WinMin(idx) | HoverTarget::WinClose(idx) => {
                let w = &self.windows[idx];
                DirtyRect::new(w.x - 4, w.y - 4, w.w + 8, TITLEBAR_H + 8)
            }
            HoverTarget::TaskMgrBtn(_) => self.windows[1].bounds_with_shadow(),
            HoverTarget::FilesBtn(_) => self.windows[2].bounds_with_shadow(),
            HoverTarget::SettingsNav(_)
            | HoverTarget::ThemeModeBtn(_)
            | HoverTarget::ThemeAccent(_)
            | HoverTarget::ThemeTransparent
            | HoverTarget::DisplayMode(_)
            | HoverTarget::DisplayHz(_)
            | HoverTarget::DisplayBright(_)
            | HoverTarget::DisplayVsync
            | HoverTarget::SoundBtn(_)
            | HoverTarget::NetBtn(_) => self.windows[3].bounds_with_shadow(),
            HoverTarget::NotesBtn(_) => self.windows[4].bounds_with_shadow(),
            HoverTarget::CalcKey(_) => self.windows[5].bounds_with_shadow(),
            HoverTarget::ClockBtn(_) => self.windows[6].bounds_with_shadow(),
            HoverTarget::GamesBtn(_) => self.windows[7].bounds_with_shadow(),
        }
    }

    // ------------------------------------------------------------------
    // Context menus
    // ------------------------------------------------------------------

    fn pin_entry(&self, win_idx: usize, sep: bool) -> ContextEntry {
        let label = if self.pinned_apps[win_idx] { "Unpin from taskbar" } else { "Pin to taskbar" };
        ce(label, ContextAction::TogglePin(win_idx), sep)
    }

    /// Build & open a context menu for `target`. Returns `true` if a menu was opened.
    fn open_context_menu(&mut self, target: HoverTarget, px: i32, py: i32, sw: i32, sh: i32) -> bool {
        let tb_y = sh - TASKBAR_H;
        let mut buf = [ContextEntry::EMPTY; 8];
        let mut n = 0usize;
        match target {
            HoverTarget::DesktopTile(slot) => {
                let w = DESKTOP_APPS[slot].0;
                buf[n] = ce("Open", ContextAction::OpenApp(w), false);
                n += 1;
                buf[n] = self.pin_entry(w, false);
                n += 1;
                if self.windows[w].open {
                    buf[n] = ce("Close window", ContextAction::CloseApp(w), true);
                    n += 1;
                }
            }
            HoverTarget::TaskbarTab(i) => {
                let (vis, cnt) = self.taskbar_items(sw);
                if i >= cnt {
                    return false;
                }
                let w = vis[i];
                let win = self.windows[w];
                let open_label = if !win.open {
                    "Open"
                } else if win.minimized {
                    "Restore"
                } else {
                    "Bring to front"
                };
                buf[n] = ce(open_label, ContextAction::OpenApp(w), false);
                n += 1;
                if win.open && !win.minimized {
                    buf[n] = ce("Minimize", ContextAction::MinimizeApp(w), false);
                    n += 1;
                }
                buf[n] = self.pin_entry(w, true);
                n += 1;
                if win.open {
                    buf[n] = ce("Close window", ContextAction::CloseApp(w), true);
                    n += 1;
                }
            }
            HoverTarget::StartApp(r) => {
                let (list, cnt) = self.start_filtered();
                if r >= cnt {
                    return false;
                }
                let w = DESKTOP_APPS[list[r]].0;
                buf[n] = ce("Open", ContextAction::OpenApp(w), false);
                n += 1;
                buf[n] = self.pin_entry(w, false);
                n += 1;
            }
            HoverTarget::TaskbarAudio => {
                buf[n] = ce("Sound settings", ContextAction::OpenSettingsTab(SettingsTab::Sound), false);
                n += 1;
            }
            HoverTarget::None if py >= tb_y => {
                buf[n] = ce("Task Manager", ContextAction::OpenApp(1), false);
                n += 1;
                buf[n] = ce("Show desktop", ContextAction::ShowDesktop, false);
                n += 1;
                buf[n] = ce(
                    "Taskbar & theme settings",
                    ContextAction::OpenSettingsTab(SettingsTab::Personalize),
                    true,
                );
                n += 1;
            }
            HoverTarget::None => {
                // Only on the bare desktop (not inside a window body)
                if self.windows.iter().any(|w| w.contains(px, py)) {
                    return false;
                }
                buf[n] = ce("Refresh", ContextAction::RefreshDesktop, false);
                n += 1;
                buf[n] = ce("Sort icons by name", ContextAction::SortIcons, false);
                n += 1;
                buf[n] = ce("Reset icon layout", ContextAction::ResetIcons, false);
                n += 1;
                buf[n] = ce("Show desktop", ContextAction::ShowDesktop, true);
                n += 1;
                buf[n] = ce("Switch light / dark mode", ContextAction::ToggleThemeMode, false);
                n += 1;
                buf[n] = ce("Display settings", ContextAction::OpenSettingsTab(SettingsTab::Display), true);
                n += 1;
                buf[n] = ce("Personalize", ContextAction::OpenSettingsTab(SettingsTab::Personalize), false);
                n += 1;
            }
            _ => return false,
        }
        if n == 0 {
            return false;
        }
        self.ctx_menu.open_at(px, py, sw, sh, &buf[..n]);
        true
    }

    fn run_context_action(&mut self, action: ContextAction, sw: i32, sh: i32, games: &mut GamesSuite) -> DirtyRect {
        let full = DirtyRect::full(sw, sh);
        let tb = DirtyRect::new(0, sh - TASKBAR_H, sw, TASKBAR_H);
        match action {
            ContextAction::None => DirtyRect::EMPTY,
            ContextAction::OpenApp(w) => {
                self.raise_window(w);
                full
            }
            ContextAction::TogglePin(w) => {
                self.pinned_apps[w] = !self.pinned_apps[w];
                self.save_taskbar();
                tb
            }
            ContextAction::MinimizeApp(w) => {
                self.minimize_window(w);
                full
            }
            ContextAction::CloseApp(w) => {
                self.close_window(w, games);
                full
            }
            ContextAction::OpenSettingsTab(t) => {
                self.settings_tab = t;
                self.raise_window(3);
                full
            }
            ContextAction::SortIcons => {
                self.sort_icons(sw, sh);
                self.save_layout();
                full
            }
            ContextAction::ResetIcons => {
                self.reset_icons();
                self.save_layout();
                full
            }
            ContextAction::ToggleThemeMode => {
                self.theme_mode = match self.theme_mode {
                    ThemeMode::Dark => ThemeMode::Light,
                    ThemeMode::Light => ThemeMode::Dark,
                };
                full
            }
            ContextAction::ShowDesktop => {
                for w in self.windows.iter_mut() {
                    if w.open {
                        w.minimized = true;
                    }
                }
                full
            }
            ContextAction::RefreshDesktop => full,
        }
    }

    // ------------------------------------------------------------------
    // Input handling
    // ------------------------------------------------------------------

    fn handle_settings_click(
        &mut self,
        px: i32,
        py: i32,
        net_ui: &mut NetUiApp,
        tel: &mut CachedTelemetry,
    ) -> bool {
        let win = self.windows[3];
        let sx = win.x + 14;
        let sy = win.y + TITLEBAR_H + 14;
        for (i, &(tab, _, _)) in SETTINGS_TABS.iter().enumerate() {
            let ty = sy + 8 + (i as i32) * 44;
            if px >= sx + 8 && px < sx + SETTINGS_SIDEBAR_W - 8 && py >= ty && py < ty + 36 {
                self.settings_tab = tab;
                if tab == SettingsTab::Sound {
                    refresh_audio(tel);
                }
                return false;
            }
        }

        let (cx, cy, cw) = self.settings_content_origin();
        match self.settings_tab {
            SettingsTab::Personalize => {
                let mw = (cw - 14) / 2;
                if py >= cy + 56 && py < cy + 94 {
                    if px >= cx && px < cx + mw {
                        self.theme_mode = ThemeMode::Dark;
                        return true;
                    }
                    if px >= cx + mw + 14 && px < cx + cw {
                        self.theme_mode = ThemeMode::Light;
                        return true;
                    }
                }
                let aw = (cw - 20) / 3;
                for i in 0..ACCENT_PRESETS.len() {
                    let ax = cx + ((i % 3) as i32) * (aw + 10);
                    let ay = cy + 132 + ((i / 3) as i32) * 44;
                    if pt_in(px, py, ax, ay, aw, 36) {
                        self.accent_idx = i;
                        return true;
                    }
                }
                if pt_in(px, py, cx, cy + 252, 290, 36) && tel.gpu.transparency_supported != 0 {
                    let next = if tel.gpu.transparency_enabled != 0 { 1u32 } else { 2u32 };
                    let _ = sys::display_set_mode(0, 0, 0, next << 8, 0);
                    tel.refresh();
                    return true;
                }
            }
            SettingsTab::Display => {
                for i in 0..tel.mode_count.min(8) {
                    let rx = cx + ((i % 2) as i32) * 190;
                    let ry = cy + 62 + ((i / 2) as i32) * 34;
                    if pt_in(px, py, rx, ry, 180, 28) {
                        let m = tel.modes[i];
                        let _ = sys::display_set_mode(m.width, m.height, 0, 0, 0);
                        tel.refresh();
                        return true;
                    }
                }
                let hz_opts: [u32; 5] = [30, 60, 75, 120, 144];
                for (i, &hz) in hz_opts.iter().enumerate() {
                    if pt_in(px, py, cx + (i as i32) * 92, cy + 224, 84, 28) {
                        let _ = sys::display_set_mode(0, 0, hz, 0, 0);
                        tel.refresh();
                        return false;
                    }
                }
                let br_opts: [u32; 4] = [40, 60, 80, 100];
                for (i, &pct) in br_opts.iter().enumerate() {
                    if pt_in(px, py, cx + (i as i32) * 92, cy + 282, 84, 28) {
                        let _ = sys::display_set_mode(0, 0, 0, 0, pct);
                        tel.refresh();
                        return true;
                    }
                }
                if pt_in(px, py, cx, cy + 328, 210, 32) {
                    let next = if tel.gpu.vsync_enabled != 0 { 1 } else { 2 };
                    let _ = sys::display_set_mode(0, 0, 0, next, 0);
                    tel.refresh();
                    return false;
                }
            }
            SettingsTab::Sound => {
                for i in 0..8 {
                    let (rx, ry, rw, rh) = sound_btn_rect(i, cx, cy, cw);
                    if pt_in(px, py, rx, ry, rw, rh) {
                        match i {
                            0 => audio_nudge_volume(tel, -10),
                            1 => audio_nudge_volume(tel, 10),
                            2 => audio_toggle_mute(tel),
                            3 => audio_test_chime(tel),
                            _ => audio_set_level(tel, SOUND_PRESETS[i - 4]),
                        }
                        return false;
                    }
                }
            }
            SettingsTab::Network => {
                let gap = 8;
                let btn_w = (cw - gap * 3) / 4;
                let ry = cy + 28 + 276;
                for i in 0..4 {
                    let rx = cx + (i as i32) * (btn_w + gap);
                    if pt_in(px, py, rx, ry, btn_w, 34) {
                        net_ui.click_action(i, &mut tel.net);
                        return false;
                    }
                }
            }
            _ => {}
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_mouse(
        &mut self,
        ms: MouseState,
        sw: i32,
        sh: i32,
        term: &mut TerminalApp,
        notes: &mut NotesApp,
        calc: &mut CalcApp,
        net_ui: &mut NetUiApp,
        clock: &mut ClockApp,
        games: &mut GamesSuite,
        taskmgr: &mut TaskManagerApp,
        tel: &mut CachedTelemetry,
    ) -> MouseAction {
        let prev = self.mouse;
        let moved = ms.moved != 0 || ms.x != prev.x || ms.y != prev.y;
        let left_now = (ms.buttons & 1) != 0;
        let left_prev = (self.prev_buttons & 1) != 0;
        let right_now = (ms.buttons & 2) != 0;
        let right_prev = (self.prev_buttons & 2) != 0;
        let left_down = left_now && !left_prev;
        let right_down = right_now && !right_prev;

        self.mouse = ms;
        self.prev_buttons = ms.buttons;

        let tb_y = sh - TASKBAR_H;
        let tb_rect = DirtyRect::new(0, tb_y, sw, TASKBAR_H);
        let mut damage = DirtyRect::EMPTY;

        if ms.scroll != 0 && self.windows[0].contains(ms.x, ms.y) {
            term.scroll(ms.scroll);
            damage = damage.union(self.windows[0].bounds_with_shadow());
        }

        // Smooth mouse steering for Brick Breaker & Neon Velocity 3D while playing
        if moved
            && self.windows[7].is_visible()
            && !games.in_hub
            && self.windows[7].contains(ms.x, ms.y)
            && ms.y > self.windows[7].y + TITLEBAR_H + 46
        {
            let local_x = ms.x - (self.windows[7].x + 14);
            let gw = self.windows[7].w - 28;
            match games.active {
                GameTab::Breaker => {
                    games.breaker.set_paddle_from_mouse(local_x, gw);
                    damage = damage.union(self.windows[7].bounds_with_shadow());
                }
                GameTab::Velocity3D => {
                    games.velocity3d.steer_with_mouse(local_x, gw);
                }
                _ => {}
            }
        }

        // ---------------- Active drag gestures ----------------
        let drag = self.drag;
        match drag {
            DragState::Window { idx, ox, oy } => {
                if left_now {
                    if moved {
                        let old_bounds = self.windows[idx].bounds_with_shadow();
                        let win = &mut self.windows[idx];
                        win.x = (ms.x - ox).clamp(0, (sw - 120).max(0));
                        win.y = (ms.y - oy).clamp(0, (sh - TASKBAR_H - TITLEBAR_H).max(0));
                        let new_bounds = win.bounds_with_shadow();
                        return MouseAction::Damage(old_bounds.union(new_bounds));
                    }
                    return MouseAction::None;
                }
                self.drag = DragState::None;
            }
            DragState::DesktopIcon { slot, ox, oy, start_x, start_y, moved: was_moved } => {
                if left_now {
                    let now_moved =
                        was_moved || (ms.x - start_x).abs() > 5 || (ms.y - start_y).abs() > 5;
                    if now_moved && moved {
                        let old_cell = Self::icon_drop_cell(prev.x - ox, prev.y - oy, sw, sh);
                        let new_cell = Self::icon_drop_cell(ms.x - ox, ms.y - oy, sw, sh);
                        let mut d = Self::ghost_rect(prev.x - ox, prev.y - oy)
                            .union(Self::ghost_rect(ms.x - ox, ms.y - oy))
                            .union(Self::cell_rect(old_cell))
                            .union(Self::cell_rect(new_cell));
                        if !was_moved {
                            d = d.union(Self::cell_rect(self.icon_grid[slot]));
                        }
                        self.drag = DragState::DesktopIcon { slot, ox, oy, start_x, start_y, moved: true };
                        return MouseAction::Damage(d);
                    }
                    return if moved { MouseAction::CursorOnly } else { MouseAction::None };
                }
                self.drag = DragState::None;
                if was_moved {
                    let cell = Self::icon_drop_cell(ms.x - ox, ms.y - oy, sw, sh);
                    self.place_icon(slot, cell);
                    self.save_layout();
                    self.hover = self.hit_test_hover(ms.x, ms.y, sw, sh, games, taskmgr, tel);
                    return MouseAction::Damage(DirtyRect::new(0, 0, sw, tb_y));
                }
                // Plain click on an icon -> open the app
                let w = DESKTOP_APPS[slot].0;
                let pf = self.focused;
                self.raise_window(w);
                self.hover = self.hit_test_hover(ms.x, ms.y, sw, sh, games, taskmgr, tel);
                return MouseAction::Damage(
                    self.windows[w]
                        .bounds_with_shadow()
                        .union(self.windows[pf].bounds_with_shadow())
                        .union(Self::cell_rect(self.icon_grid[slot]))
                        .union(tb_rect),
                );
            }
            DragState::TaskbarTab { win_idx, start_x, cur_x: _, grab_dx, moved: was_moved } => {
                if left_now {
                    let now_moved = was_moved || (ms.x - start_x).abs() > 6;
                    if now_moved && moved {
                        let (vis, n) = self.taskbar_items(sw);
                        if n > 0 {
                            let left = ms.x - grab_dx;
                            let t = ((left - TB_TAB_X0 + TB_TAB_STRIDE / 2).max(0) / TB_TAB_STRIDE) as usize;
                            let t = t.min(n - 1);
                            if vis[t] != win_idx {
                                self.move_in_taskbar_order(win_idx, vis[t]);
                            }
                        }
                        self.drag = DragState::TaskbarTab { win_idx, start_x, cur_x: ms.x, grab_dx, moved: true };
                        return MouseAction::Damage(tb_rect);
                    }
                    return if moved { MouseAction::CursorOnly } else { MouseAction::None };
                }
                self.drag = DragState::None;
                if was_moved {
                    self.save_taskbar();
                    self.hover = self.hit_test_hover(ms.x, ms.y, sw, sh, games, taskmgr, tel);
                    return MouseAction::Damage(tb_rect);
                }
                let pf = self.focused;
                let before = self.windows[win_idx].bounds_with_shadow();
                self.taskbar_activate(win_idx);
                self.hover = self.hit_test_hover(ms.x, ms.y, sw, sh, games, taskmgr, tel);
                return MouseAction::Damage(
                    before
                        .union(self.windows[win_idx].bounds_with_shadow())
                        .union(self.windows[pf].bounds_with_shadow())
                        .union(self.windows[self.focused].bounds_with_shadow())
                        .union(tb_rect),
                );
            }
            DragState::None => {}
        }

        // ---------------- Right click -> context menus ----------------
        if right_down {
            let px = ms.x;
            let py = ms.y;
            let target = self.hit_test_hover(px, py, sw, sh, games, taskmgr, tel);
            let mut d = self.ctx_menu.rect();
            let was_menu_open = self.ctx_menu.open;
            self.ctx_menu.open = false;
            if was_menu_open && matches!(target, HoverTarget::ContextItem(_)) {
                self.hover = HoverTarget::None;
                return MouseAction::Damage(d);
            }
            let in_start = self.start_open && {
                let sm = self.start_menu_rect(sh);
                pt_in(px, py, sm.x0, sm.y0, sm.width(), sm.height())
            };
            let in_flyout = self.audio_flyout && {
                let fr = self.audio_flyout_rect(sw, sh);
                pt_in(px, py, fr.x0, fr.y0, fr.width(), fr.height())
            };
            let keep_start = matches!(target, HoverTarget::StartApp(_));
            if self.start_open && !keep_start {
                d = d.union(self.start_menu_rect(sh).expand(8));
                self.start_open = false;
            }
            if self.audio_flyout {
                d = d.union(self.audio_flyout_rect(sw, sh).expand(8));
                self.audio_flyout = false;
            }
            let over_popup = (in_start && !keep_start) || in_flyout;
            if !over_popup && self.open_context_menu(target, px, py, sw, sh) {
                d = d.union(self.ctx_menu.rect());
            }
            self.hover = self.hit_test_hover(px, py, sw, sh, games, taskmgr, tel);
            return MouseAction::Damage(d.union(tb_rect));
        }

        // ---------------- Left click ----------------
        if left_down {
            let px = ms.x;
            let py = ms.y;
            let full = DirtyRect::full(sw, sh);

            // Context menu: run the clicked item, or dismiss on outside click
            if self.ctx_menu.open {
                let mut d = self.ctx_menu.rect();
                let hit = self.ctx_menu.hit_test(px, py);
                self.ctx_menu.open = false;
                if let Some(i) = hit {
                    let action = self.ctx_menu.items[i].action;
                    if self.start_open {
                        d = d.union(self.start_menu_rect(sh).expand(8));
                        self.start_open = false;
                    }
                    d = d.union(self.run_context_action(action, sw, sh, games));
                }
                self.hover = self.hit_test_hover(px, py, sw, sh, games, taskmgr, tel);
                return MouseAction::Damage(d.union(tb_rect));
            }

            // Audio flyout
            if self.audio_flyout {
                let fr = self.audio_flyout_rect(sw, sh);
                if pt_in(px, py, fr.x0, fr.y0, fr.width(), fr.height()) {
                    if let HoverTarget::AudioFlyoutBtn(i) = self.flyout_hit(px, py, sw, sh) {
                        match i {
                            0 => audio_nudge_volume(tel, -10),
                            1 => audio_nudge_volume(tel, 10),
                            2 => audio_toggle_mute(tel),
                            3 => audio_test_chime(tel),
                            _ => {
                                self.audio_flyout = false;
                                self.settings_tab = SettingsTab::Sound;
                                self.raise_window(3);
                                self.hover = self.hit_test_hover(px, py, sw, sh, games, taskmgr, tel);
                                return MouseAction::Damage(full);
                            }
                        }
                    }
                    return MouseAction::Damage(fr.expand(8).union(tb_rect));
                }
                self.audio_flyout = false;
                damage = damage.union(fr.expand(8));
                if py >= tb_y + 7 && py < tb_y + 43 && px >= sw - 294 && px < sw - 254 {
                    return MouseAction::Damage(damage.union(tb_rect));
                }
            }

            // Start menu
            if self.start_open {
                let sm = self.start_menu_rect(sh);
                if pt_in(px, py, sm.x0, sm.y0, sm.width(), sm.height()) {
                    match self.start_hit(px, py, sh) {
                        HoverTarget::StartCat(i) => {
                            self.start_cat = i;
                            return MouseAction::Damage(sm.expand(8));
                        }
                        HoverTarget::StartApp(r) => {
                            let (list, n) = self.start_filtered();
                            if r < n {
                                let w = DESKTOP_APPS[list[r]].0;
                                self.raise_window(w);
                                self.start_open = false;
                                self.hover = self.hit_test_hover(px, py, sw, sh, games, taskmgr, tel);
                                return MouseAction::Damage(full);
                            }
                        }
                        HoverTarget::StartQuick(i) => {
                            self.settings_tab = START_QUICK[i].1;
                            self.raise_window(3);
                            self.start_open = false;
                            self.hover = self.hit_test_hover(px, py, sw, sh, games, taskmgr, tel);
                            return MouseAction::Damage(full);
                        }
                        HoverTarget::StartReboot => return MouseAction::Power(PowerAction::Reboot),
                        HoverTarget::StartShutdown => return MouseAction::Power(PowerAction::Shutdown),
                        _ => {}
                    }
                    return MouseAction::None;
                }
                self.start_open = false;
                damage = damage.union(sm.expand(8));
                if py >= tb_y + 7 && py < tb_y + 43 && px >= 12 && px < 110 {
                    return MouseAction::Damage(damage.union(tb_rect));
                }
            }

            // Taskbar
            if py >= tb_y {
                match self.hit_test_hover(px, py, sw, sh, games, taskmgr, tel) {
                    HoverTarget::TaskbarStart => {
                        self.start_open = true;
                        return MouseAction::Damage(
                            damage.union(self.start_menu_rect(sh).expand(8)).union(tb_rect),
                        );
                    }
                    HoverTarget::TaskbarTab(i) => {
                        let (vis, n) = self.taskbar_items(sw);
                        if i < n {
                            self.drag = DragState::TaskbarTab {
                                win_idx: vis[i],
                                start_x: px,
                                cur_x: px,
                                grab_dx: px - Self::taskbar_tab_x(i),
                                moved: false,
                            };
                        }
                        return MouseAction::Damage(damage.union(tb_rect));
                    }
                    HoverTarget::TaskbarAudio => {
                        self.audio_flyout = true;
                        refresh_audio(tel);
                        return MouseAction::Damage(
                            damage.union(self.audio_flyout_rect(sw, sh).expand(8)).union(tb_rect),
                        );
                    }
                    HoverTarget::TaskbarNet => {
                        self.settings_tab = SettingsTab::Network;
                        self.raise_window(3);
                        return MouseAction::Damage(full);
                    }
                    HoverTarget::TaskbarClock => {
                        let pf = self.focused;
                        let before = self.windows[6].bounds_with_shadow();
                        self.taskbar_activate(6);
                        return MouseAction::Damage(
                            damage
                                .union(before)
                                .union(self.windows[pf].bounds_with_shadow())
                                .union(self.windows[self.focused].bounds_with_shadow())
                                .union(tb_rect),
                        );
                    }
                    HoverTarget::TaskbarPower => return MouseAction::Power(PowerAction::Shutdown),
                    _ => {}
                }
                return MouseAction::Damage(damage.union(tb_rect));
            }

            // Windows (top-most first)
            let zo = self.z_order;
            for &idx in zo.iter().rev() {
                if !self.windows[idx].contains(px, py) {
                    continue;
                }
                if self.windows[idx].close_btn_contains(px, py) || self.windows[idx].min_btn_contains(px, py) {
                    let wb = self.windows[idx].bounds_with_shadow();
                    if self.windows[idx].close_btn_contains(px, py) {
                        self.close_window(idx, games);
                    } else {
                        self.minimize_window(idx);
                    }
                    self.hover = self.hit_test_hover(px, py, sw, sh, games, taskmgr, tel);
                    return MouseAction::Damage(
                        damage
                            .union(wb)
                            .union(self.windows[self.focused].bounds_with_shadow())
                            .union(tb_rect),
                    );
                }
                let prev_focus = self.focused;
                self.raise_window(idx);

                if self.windows[idx].titlebar_contains(px, py) {
                    self.drag = DragState::Window {
                        idx,
                        ox: px - self.windows[idx].x,
                        oy: py - self.windows[idx].y,
                    };
                } else {
                    let win = self.windows[idx];
                    let bx = win.x + 14;
                    let by = win.y + TITLEBAR_H + 10;
                    let bw = win.w - 28;
                    let bh = win.h - TITLEBAR_H - 20;
                    match win.kind {
                        AppKind::Activity => {
                            let apps = self.app_summaries();
                            if let Some(id) = taskmgr.hit_test(px, py, bx, by, bw, bh, &apps, tel.task_count) {
                                if let TaskMgrAction::EndApp(w) = taskmgr.handle_click(id, &apps) {
                                    let wb = self.windows[w].bounds_with_shadow();
                                    self.close_window(w, games);
                                    return MouseAction::Damage(
                                        damage
                                            .union(wb)
                                            .union(self.windows[1].bounds_with_shadow())
                                            .union(tb_rect),
                                    );
                                }
                            }
                        }
                        AppKind::Files => {
                            if let Some(id) = files_app().hit_test(px, py, bx, by, bw, bh) {
                                files_app().handle_click(id);
                                return MouseAction::Damage(
                                    damage.union(self.windows[2].bounds_with_shadow()),
                                );
                            }
                        }
                        AppKind::Settings => {
                            if self.handle_settings_click(px, py, net_ui, tel) {
                                return MouseAction::Damage(full);
                            }
                        }
                        AppKind::Notes => {
                            for i in 0..3 {
                                if pt_in(px, py, bx + (i as i32) * 86, by, 78, 28) {
                                    notes.click_button(i);
                                    tel.refresh();
                                }
                            }
                        }
                        AppKind::Calculator => {
                            let gap = 8;
                            let btn_w = (bw - gap * 3) / 4;
                            let btn_h = 52;
                            for i in 0..20 {
                                let rx = bx + ((i % 4) as i32) * (btn_w + gap);
                                let ry = by + 88 + ((i / 4) as i32) * (btn_h + gap);
                                if pt_in(px, py, rx, ry, btn_w, btn_h) {
                                    calc.press_key(i);
                                }
                            }
                        }
                        AppKind::Clock => {
                            let btn_w = (bw - 44) / 2;
                            let ry = by + 236;
                            if pt_in(px, py, bx + 16, ry, btn_w, 34) {
                                clock.click_action(0);
                            } else if pt_in(px, py, bx + 28 + btn_w, ry, btn_w, 34) {
                                clock.click_action(1);
                            }
                        }
                        AppKind::Games => {
                            if let Some((title, accent)) = games.handle_click(px, py, bx, by, bw) {
                                self.windows[7].title = title;
                                self.windows[7].accent = accent;
                            }
                        }
                        _ => {}
                    }
                }

                let mut d = damage
                    .union(self.windows[idx].bounds_with_shadow())
                    .union(tb_rect);
                if prev_focus != idx {
                    d = d.union(self.windows[prev_focus].bounds_with_shadow());
                }
                return MouseAction::Damage(d);
            }

            // Desktop icons: arm a drag (click-to-open happens on release without movement)
            for slot in 0..NUM_APPS {
                if !self.icon_visible(slot, sh) {
                    continue;
                }
                let (ix, iy) = self.desktop_tile_pos(slot);
                if pt_in(px, py, ix, iy, ICON_W, ICON_H) {
                    self.drag = DragState::DesktopIcon {
                        slot,
                        ox: px - ix,
                        oy: py - iy,
                        start_x: px,
                        start_y: py,
                        moved: false,
                    };
                    return if damage.is_empty() { MouseAction::None } else { MouseAction::Damage(damage) };
                }
            }

            if !damage.is_empty() {
                return MouseAction::Damage(damage.union(tb_rect));
            }
        }

        if moved {
            let new_hover = self.hit_test_hover(ms.x, ms.y, sw, sh, games, taskmgr, tel);
            if new_hover != self.hover {
                let old_rect = self.hover_target_rect(self.hover, sw, sh);
                let new_rect = self.hover_target_rect(new_hover, sw, sh);
                self.hover = new_hover;
                damage = damage.union(old_rect).union(new_rect);
            }
        }

        if !damage.is_empty() {
            MouseAction::Damage(damage)
        } else if moved {
            MouseAction::CursorOnly
        } else {
            MouseAction::None
        }
    }

    // ------------------------------------------------------------------
    // Rendering
    // ------------------------------------------------------------------

    /// Ultra-fast direct viewport repaint for the active game canvas when the Games window is
    /// unoccluded on top of Z-order (bypasses wallpaper, blur, shadows and chrome).
    fn render_games_viewport_fast(&self, comp: &mut FluxCompositor, games: &mut GamesSuite) -> bool {
        if !self.windows[7].is_visible()
            || games.in_hub
            || self.start_open
            || self.audio_flyout
            || self.ctx_menu.open
            || self.z_order[NUM_APPS - 1] != 7
        {
            return false;
        }
        let win = &self.windows[7];
        let bx = win.x + 14;
        let by = win.y + TITLEBAR_H + 10;
        let bw = win.w - 28;
        let bh = win.h - TITLEBAR_H - 20;
        let canvas = DirtyRect::new(bx, by + 38, bw, (bh - 38).max(200));
        let clip = comp.begin_direct_viewport(canvas);
        if clip.is_empty() {
            return false;
        }
        games.render_active_only(comp, bx, by, bw, bh);
        comp.commit_frame(clip, self.mouse.x, self.mouse.y);
        true
    }

    fn draw_taskbar_tab(&self, comp: &mut FluxCompositor, w: usize, bx: i32, tb_y: i32, hovered: bool, lifted: bool) {
        let pal = comp.palette();
        let win = &self.windows[w];
        let active = win.is_visible() && self.focused == w;
        if lifted {
            comp.fill_rounded_rect(bx + 2, tb_y + 10, TB_TAB_W, 36, 0x000000, 70);
        }
        if active || hovered || lifted || win.open {
            comp.fill_rounded_rect(
                bx,
                tb_y + 7,
                TB_TAB_W,
                36,
                pal.btn_base,
                if active || lifted {
                    225
                } else if hovered {
                    165
                } else {
                    105
                },
            );
            comp.stroke_rect_alpha(
                bx,
                tb_y + 7,
                TB_TAB_W,
                36,
                if lifted {
                    pal.accent
                } else if active {
                    pal.btn_border
                } else {
                    pal.divider
                },
                if active || lifted || hovered { 170 } else { 110 },
            );
        }
        let icol = if active {
            pal.accent
        } else if win.open {
            pal.text_primary
        } else {
            pal.text_secondary
        };
        comp.draw_icon_18(win.icon, bx + 10, tb_y + 16, icol);
        comp.draw_ui_clipped(
            bx + 34,
            tb_y + 16,
            bx + TB_TAB_W - 8,
            taskbar_short_label(w),
            if active { pal.text_primary } else { pal.text_secondary },
        );
        if win.open {
            if win.minimized {
                comp.fill_rect_alpha(bx + TB_TAB_W / 2 - 3, tb_y + 42, 6, 2, pal.text_muted, 210);
            } else {
                let iw = if active { 36 } else { 16 };
                comp.fill_rect_alpha(
                    bx + (TB_TAB_W - iw) / 2,
                    tb_y + 42,
                    iw,
                    2,
                    pal.accent,
                    if active { 245 } else { 170 },
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_region(
        &self,
        comp: &mut FluxCompositor,
        dirty: DirtyRect,
        term: &TerminalApp,
        notes: &NotesApp,
        calc: &CalcApp,
        net_ui: &NetUiApp,
        clock: &ClockApp,
        games: &mut GamesSuite,
        taskmgr: &TaskManagerApp,
        tel: &CachedTelemetry,
    ) {
        let clip = comp.begin_frame(dirty);
        if clip.is_empty() {
            return;
        }
        let sw = comp.width;
        let sh = comp.height;
        let tb_y = sh - TASKBAR_H;
        let pal = comp.palette();

        let (drag_slot, ghost) = match self.drag {
            DragState::DesktopIcon { slot, ox, oy, moved: true, .. } => {
                (slot, Some((self.mouse.x - ox, self.mouse.y - oy)))
            }
            _ => (usize::MAX, None),
        };

        // 1. Desktop shortcuts
        for (slot, &(_w, icon, label, _sub, _cat, col)) in DESKTOP_APPS.iter().enumerate() {
            if slot == drag_slot || !self.icon_visible(slot, sh) {
                continue;
            }
            let (ix, iy) = self.desktop_tile_pos(slot);
            if clip.intersects(ix - 6, iy - 6, ICON_W + 14, ICON_H + 16) {
                draw_desktop_icon(comp, ix, iy, icon, label, col, self.hover == HoverTarget::DesktopTile(slot), false);
            }
        }
        // Drop-target cell highlight
        if let Some((gx, gy)) = ghost {
            let cell = Self::icon_drop_cell(gx, gy, sw, sh);
            let (cx, cy) = Self::cell_pos(cell);
            if clip.intersects(cx - 6, cy - 6, ICON_W + 14, ICON_H + 16) {
                comp.fill_rounded_rect(cx, cy, ICON_W, ICON_H, pal.accent, 36);
                comp.stroke_rect_alpha(cx, cy, ICON_W, ICON_H, pal.accent, 190);
            }
        }

        // 2. Windows in Z-order
        for &idx in &self.z_order {
            let win = &self.windows[idx];
            if !win.is_visible() {
                continue;
            }
            let wb = win.bounds_with_shadow();
            if !clip.intersects(wb.x0, wb.y0, wb.width(), wb.height()) {
                continue;
            }
            let is_focused = idx == self.focused;
            let win_accent = if idx == 3 { pal.accent } else { win.accent };
            comp.draw_glass_window_chrome(
                win.x,
                win.y,
                win.w,
                win.h,
                TITLEBAR_H,
                win_accent,
                is_focused,
                self.hover == HoverTarget::WinTitle(idx),
                self.hover == HoverTarget::WinMin(idx),
                self.hover == HoverTarget::WinClose(idx),
                win.icon,
                win.title,
            );

            let bx = win.x + 14;
            let by = win.y + TITLEBAR_H + 10;
            let bw = win.w - 28;
            let bh = win.h - TITLEBAR_H - 20;
            match win.kind {
                AppKind::Terminal => render_terminal(comp, term, bx, by, bw, bh, is_focused),
                AppKind::Activity => {
                    let apps = self.app_summaries();
                    let hb = match self.hover {
                        HoverTarget::TaskMgrBtn(i) => Some(i),
                        _ => None,
                    };
                    taskmgr.render(
                        comp,
                        bx,
                        by,
                        bw,
                        bh,
                        hb,
                        &apps,
                        &tel.sys,
                        &tel.gpu,
                        &tel.net,
                        &tel.audio,
                        &tel.tasks,
                        tel.task_count,
                        &tel.drivers,
                        tel.driver_count,
                        &tel.devices,
                        tel.device_count,
                    );
                }
                AppKind::Files => {
                    let hb = match self.hover {
                        HoverTarget::FilesBtn(i) => Some(i),
                        _ => None,
                    };
                    files_app().render(comp, bx, by, bw, bh, hb);
                }
                AppKind::Settings => {
                    render_settings(comp, self.settings_tab, self.hover, net_ui, tel, bx, by, bw, bh)
                }
                AppKind::Notes => {
                    let hb = match self.hover {
                        HoverTarget::NotesBtn(i) => Some(i),
                        _ => None,
                    };
                    notes.render(comp, bx, by, bw, bh, is_focused, hb);
                }
                AppKind::Calculator => {
                    let hk = match self.hover {
                        HoverTarget::CalcKey(i) => Some(i),
                        _ => None,
                    };
                    calc.render(comp, bx, by, bw, hk);
                }
                AppKind::Clock => {
                    let hb = match self.hover {
                        HoverTarget::ClockBtn(i) => Some(i),
                        _ => None,
                    };
                    clock.render(comp, &tel.rtc, bx, by, bw, hb);
                }
                AppKind::Games => {
                    let hb = match self.hover {
                        HoverTarget::GamesBtn(i) => Some(i),
                        _ => None,
                    };
                    games.render(comp, bx, by, bw, bh, hb);
                }
            }
        }

        // 3. Dragged desktop icon floats above windows
        if let Some((gx, gy)) = ghost {
            let (_, icon, label, _, _, col) = DESKTOP_APPS[drag_slot];
            if clip.intersects(gx - 6, gy - 6, ICON_W + 14, ICON_H + 16) {
                draw_desktop_icon(comp, gx, gy, icon, label, col, false, true);
            }
        }

        // 4. Start menu
        if self.start_open {
            self.render_start_menu(comp, clip, sh);
        }

        // 5. Audio flyout
        if self.audio_flyout {
            self.render_audio_flyout(comp, clip, sw, sh, tel);
        }

        // 6. Taskbar
        if clip.intersects(0, tb_y, sw, TASKBAR_H) {
            self.render_taskbar(comp, sw, tb_y, tel);
        }

        // 7. Context menu (top-most)
        if self.ctx_menu.open {
            let m = &self.ctx_menu;
            if clip.intersects(m.x - 6, m.y - 4, m.w + 14, m.h + 14) {
                comp.fill_rounded_rect(m.x - 3, m.y + 4, m.w + 6, m.h + 6, 0x000000, if pal.is_light { 30 } else { 72 });
                comp.draw_glass_panel(m.x, m.y, m.w, m.h, pal.menu_tint, if pal.is_light { 236 } else { 216 }, true, pal.divider);
                for i in 0..m.count {
                    let it = m.items[i];
                    let iy = m.item_y(i);
                    if it.sep_before {
                        comp.fill_rect_alpha(m.x + 10, iy - 4, m.w - 20, 1, pal.divider, 160);
                    }
                    let hov = self.hover == HoverTarget::ContextItem(i);
                    if hov {
                        comp.fill_rounded_rect(m.x + 5, iy, m.w - 10, 26, pal.accent, 225);
                    }
                    comp.draw_ui_clipped(
                        m.x + 16,
                        iy + 4,
                        m.x + m.w - 10,
                        it.label,
                        if hov { 0xFFFFFF } else { pal.text_primary },
                    );
                }
            }
        }

        comp.commit_frame(clip, self.mouse.x, self.mouse.y);
    }

    fn render_start_menu(&self, comp: &mut FluxCompositor, clip: DirtyRect, sh: i32) {
        let pal = comp.palette();
        let sm = self.start_menu_rect(sh);
        if !clip.intersects(sm.x0 - 8, sm.y0 - 8, sm.width() + 16, sm.height() + 16) {
            return;
        }
        comp.fill_rounded_rect(sm.x0 - 4, sm.y0 + 4, sm.width() + 8, sm.height() + 8, 0x000000, if pal.is_light { 34 } else { 78 });
        comp.draw_glass_panel(sm.x0, sm.y0, sm.width(), sm.height(), pal.menu_tint, if pal.is_light { 228 } else { 206 }, true, pal.divider);

        // Header (Revamped ZirvOS Architectural Monogram)
        comp.draw_zirvos_mark(sm.x0 + 16, sm.y0 + 13, 22, pal.accent, false);
        comp.draw_ui(sm.x0 + 46, sm.y0 + 16, "ZirvOS", pal.text_primary);
        let open_n = self.windows.iter().filter(|w| w.open).count();
        let mut hb = [0u8; 32];
        let mut hw = BufWriter::new(&mut hb);
        let _ = write!(hw, "{} app(s) running", open_n);
        if let Ok(s) = core::str::from_utf8(hw.as_bytes()) {
            let tw = font_ui_15().measure_str(s);
            comp.draw_ui(sm.x1 - 18 - tw, sm.y0 + 16, s, pal.text_muted);
        }
        comp.fill_rect_alpha(sm.x0 + 1, sm.y0 + 48, sm.width() - 2, 1, pal.divider, 150);

        // Sidebar
        let side_h = sm.height() - 49 - 58;
        comp.fill_rect_alpha(sm.x0 + 1, sm.y0 + 49, START_SIDEBAR_W, side_h, pal.sidebar_bg, 110);
        comp.fill_rect_alpha(sm.x0 + START_SIDEBAR_W, sm.y0 + 49, 1, side_h, pal.divider, 140);
        for (i, &label) in START_CATS.iter().enumerate() {
            let (x, y, w) = (sm.x0 + 12, sm.y0 + 60 + (i as i32) * 40, START_SIDEBAR_W - 24);
            let active = self.start_cat == i;
            let hov = self.hover == HoverTarget::StartCat(i);
            if active || hov {
                comp.draw_glass_button(x, y, w, 34, pal.btn_base, pal.accent, active, hov);
            }
            comp.draw_ui(x + 14, y + 8, label, if active { 0xFFFFFF } else { pal.text_primary });
        }
        comp.draw_ui(sm.x0 + 20, sm.y0 + 234, "Settings", pal.text_muted);
        for (i, &(label, _)) in START_QUICK.iter().enumerate() {
            let (x, y, w) = (sm.x0 + 12, sm.y0 + 258 + (i as i32) * 36, START_SIDEBAR_W - 24);
            let hov = self.hover == HoverTarget::StartQuick(i);
            if hov {
                comp.fill_rounded_rect(x, y, w, 30, pal.btn_base, 200);
                comp.stroke_rect_alpha(x, y, w, 30, pal.btn_border, 140);
            }
            comp.draw_ui(x + 14, y + 6, label, if hov { pal.text_primary } else { pal.text_secondary });
        }

        // App list
        let (list, n) = self.start_filtered();
        let lx = sm.x0 + START_SIDEBAR_W + 12;
        let lw = START_W - START_SIDEBAR_W - 24;
        for (r, &slot) in list.iter().take(n).enumerate() {
            let (w_idx, icon, label, sub, _cat, col) = DESKTOP_APPS[slot];
            let ry = sm.y0 + 60 + (r as i32) * START_ROW_H;
            let hov = self.hover == HoverTarget::StartApp(r);
            if hov {
                comp.fill_rounded_rect(lx, ry, lw, START_ROW_H - 4, pal.btn_base, 215);
                comp.stroke_rect_alpha(lx, ry, lw, START_ROW_H - 4, pal.btn_border, 150);
            }
            let ibg = if pal.is_light { 0xFFFFFF } else { 0x1E2534 };
            let icol = if pal.is_light { col } else { zirv_flux::blend_rgb_fast(col, 0xE2E8F0, 100) };
            comp.fill_rounded_rect(lx + 8, ry + 5, 30, 30, ibg, 230);
            comp.stroke_rect_alpha(lx + 8, ry + 5, 30, 30, pal.divider, 140);
            comp.draw_icon_18(icon, lx + 14, ry + 11, icol);
            comp.draw_ui(lx + 50, ry + 3, label, pal.text_primary);
            comp.draw_ui_clipped(lx + 50, ry + 21, lx + lw - 84, sub, pal.text_muted);
            if self.windows[w_idx].open {
                comp.draw_ui(lx + lw - 74, ry + 12, "Running", pal.accent);
            } else if self.pinned_apps[w_idx] {
                comp.draw_ui(lx + lw - 70, ry + 12, "Pinned", pal.text_muted);
            }
        }

        // Footer
        let fy = sm.y1 - 50;
        comp.fill_rect_alpha(sm.x0 + 1, sm.y1 - 58, sm.width() - 2, 1, pal.divider, 150);
        comp.draw_ui_clipped(sm.x0 + 18, fy + 8, sm.x1 - 292, "Right-click for more options", pal.text_muted);
        let r_hov = self.hover == HoverTarget::StartReboot;
        comp.draw_glass_button(sm.x1 - 280, fy, 128, 34, pal.btn_base, pal.accent, false, r_hov);
        comp.draw_icon_18(IconId::Reboot, sm.x1 - 268, fy + 8, pal.text_secondary);
        comp.draw_ui(sm.x1 - 242, fy + 8, "Restart", pal.text_primary);
        let s_hov = self.hover == HoverTarget::StartShutdown;
        comp.draw_glass_button(sm.x1 - 142, fy, 128, 34, pal.btn_base, 0xB91C1C, s_hov, s_hov);
        comp.draw_icon_18(IconId::Power, sm.x1 - 130, fy + 8, if s_hov { 0xFFFFFF } else { 0xB91C1C });
        comp.draw_ui(sm.x1 - 104, fy + 8, "Shut down", if s_hov { 0xFFFFFF } else { pal.text_primary });
    }

    fn render_audio_flyout(&self, comp: &mut FluxCompositor, clip: DirtyRect, sw: i32, sh: i32, tel: &CachedTelemetry) {
        let pal = comp.palette();
        let fr = self.audio_flyout_rect(sw, sh);
        if !clip.intersects(fr.x0 - 8, fr.y0 - 8, fr.width() + 16, fr.height() + 16) {
            return;
        }
        let a = &tel.audio;
        let muted = a.muted != 0;
        comp.fill_rounded_rect(fr.x0 - 4, fr.y0 + 4, fr.width() + 8, fr.height() + 8, 0x000000, if pal.is_light { 30 } else { 72 });
        comp.draw_glass_panel(fr.x0, fr.y0, fr.width(), fr.height(), pal.menu_tint, if pal.is_light { 230 } else { 210 }, true, pal.divider);

        draw_speaker_glyph(comp, fr.x0 + 16, fr.y0 + 14, pal.accent, muted, a.volume_pct);
        comp.draw_ui(fr.x0 + 44, fr.y0 + 14, "Sound", pal.text_primary);
        let dev = if a.present != 0 { cstr_trim(&a.device_name) } else { "No audio device" };
        comp.draw_ui_clipped(fr.x0 + 16, fr.y0 + 38, fr.x1 - 14, dev, pal.text_muted);

        comp.draw_progress_bar(
            fr.x0 + 16,
            fr.y0 + 68,
            FLYOUT_W - 32 - 56,
            10,
            (a.volume_pct as u32).max(1),
            if muted { pal.text_muted } else { pal.accent },
        );
        let mut vb = [0u8; 16];
        let mut vw = BufWriter::new(&mut vb);
        if muted {
            let _ = write!(vw, "Muted");
        } else {
            let _ = write!(vw, "{}%", a.volume_pct);
        }
        comp.draw_ui(fr.x1 - 62, fr.y0 + 62, core::str::from_utf8(vw.as_bytes()).unwrap_or(""), pal.text_primary);

        let bw4 = (FLYOUT_W - 56) / 4;
        let labels = ["-10", "+10", if muted { "Unmute" } else { "Mute" }, "Test"];
        for (i, &lbl) in labels.iter().enumerate() {
            let bx = fr.x0 + 16 + (i as i32) * (bw4 + 8);
            let by = fr.y0 + 92;
            let active = i == 2 && muted;
            let hov = self.hover == HoverTarget::AudioFlyoutBtn(i);
            comp.draw_glass_button(bx, by, bw4, 32, pal.btn_base, pal.accent, active, hov);
            let lw = font_ui_15().measure_str(lbl);
            comp.draw_ui(bx + (bw4 - lw) / 2, by + 7, lbl, if active { 0xFFFFFF } else { pal.text_primary });
        }
        let hov4 = self.hover == HoverTarget::AudioFlyoutBtn(4);
        comp.draw_glass_button(fr.x0 + 16, fr.y0 + 134, FLYOUT_W - 32, 28, pal.btn_base, pal.accent, false, hov4);
        let sl = "Sound settings";
        let slw = font_ui_15().measure_str(sl);
        comp.draw_ui(fr.x0 + 16 + (FLYOUT_W - 32 - slw) / 2, fr.y0 + 139, sl, pal.text_primary);
    }

    fn render_taskbar(&self, comp: &mut FluxCompositor, sw: i32, tb_y: i32, tel: &CachedTelemetry) {
        let pal = comp.palette();
        comp.draw_glass_taskbar(tb_y, TASKBAR_H);

        // Start button (Revamped ZirvOS Architectural Monogram)
        let start_hover = self.hover == HoverTarget::TaskbarStart;
        if self.start_open || start_hover {
            comp.draw_glass_button(12, tb_y + 8, 102, 34, pal.btn_base, pal.accent, self.start_open, start_hover);
        }
        comp.draw_zirvos_mark(19, tb_y + 15, 20, pal.accent, self.start_open);
        comp.draw_ui(46, tb_y + 16, "ZirvOS", if self.start_open { 0xFFFFFF } else { pal.text_primary });

        // Open / pinned app tabs (drag to reorder)
        let (vis, n) = self.taskbar_items(sw);
        let (drag_win, drag_left) = match self.drag {
            DragState::TaskbarTab { win_idx, cur_x, grab_dx, moved: true, .. } => {
                let max_left = Self::taskbar_tab_x(n.saturating_sub(1)).max(TB_TAB_X0);
                (win_idx, (cur_x - grab_dx).clamp(TB_TAB_X0, max_left))
            }
            _ => (usize::MAX, 0),
        };
        for (i, &w) in vis.iter().take(n).enumerate() {
            let bx = Self::taskbar_tab_x(i);
            if w == drag_win {
                comp.stroke_rect_alpha(bx, tb_y + 7, TB_TAB_W, 36, pal.divider, 150);
                continue;
            }
            self.draw_taskbar_tab(comp, w, bx, tb_y, self.hover == HoverTarget::TaskbarTab(i), false);
        }
        if drag_win != usize::MAX {
            self.draw_taskbar_tab(comp, drag_win, drag_left, tb_y, false, true);
        }

        // System tray: Audio + Network + Live Clock (with seconds heartbeat) + Power
        let au_hov = self.hover == HoverTarget::TaskbarAudio;
        if au_hov || self.audio_flyout {
            comp.fill_rounded_rect(sw - 294, tb_y + 8, 40, 34, pal.btn_base, 185);
        }
        let muted = tel.audio.muted != 0 || tel.audio.present == 0;
        draw_speaker_glyph(
            comp,
            sw - 285,
            tb_y + 16,
            if muted { pal.text_muted } else { pal.text_primary },
            muted,
            tel.audio.volume_pct,
        );

        let net_online = tel.net.present != 0 && tel.net.link_up != 0 && tel.net.ip != [0; 4];
        let net_hov = self.hover == HoverTarget::TaskbarNet;
        if net_hov || (self.windows[3].is_visible() && self.settings_tab == SettingsTab::Network) {
            comp.fill_rounded_rect(sw - 248, tb_y + 8, 40, 34, pal.btn_base, 185);
        }
        comp.draw_icon_18(IconId::Network, sw - 237, tb_y + 16, if net_online { pal.text_primary } else { pal.text_muted });

        let clk_hov = self.hover == HoverTarget::TaskbarClock;
        if clk_hov || self.windows[6].is_visible() {
            comp.fill_rounded_rect(sw - 202, tb_y + 8, 152, 34, pal.btn_base, 185);
        }
        let mut tray = [0u8; 32];
        let mut tw = BufWriter::new(&mut tray);
        let _ = write!(
            tw,
            "{:02}:{:02}:{:02} | {:02}/{:02}",
            tel.rtc.hour, tel.rtc.minute, tel.rtc.second, tel.rtc.month, tel.rtc.day
        );
        if let Ok(ts) = core::str::from_utf8(tw.as_bytes()) {
            let text_w = font_ui_15().measure_str(ts);
            comp.draw_ui(sw - 202 + (152 - text_w) / 2, tb_y + 16, ts, pal.text_primary);
        }

        let pwr_hover = self.hover == HoverTarget::TaskbarPower;
        if pwr_hover {
            comp.fill_rounded_rect(sw - 44, tb_y + 9, 34, 32, 0xB91C1C, 225);
        }
        comp.draw_icon_18(IconId::Power, sw - 36, tb_y + 16, if pwr_hover { 0xFFFFFF } else { pal.text_secondary });
    }
}

// =============================================================================
// Unified Categorized Settings App Renderer
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn render_settings(
    comp: &mut FluxCompositor,
    active_tab: SettingsTab,
    hover: HoverTarget,
    net_ui: &NetUiApp,
    tel: &CachedTelemetry,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    let pal = comp.palette();

    // Left glass category sidebar
    comp.draw_glass_card(x, y + 4, SETTINGS_SIDEBAR_W, h - 8, pal.sidebar_bg, pal.card_border);
    for (i, &(tab, icon, label)) in SETTINGS_TABS.iter().enumerate() {
        let ty = y + 12 + (i as i32) * 44;
        let active = tab == active_tab;
        let hov = hover == HoverTarget::SettingsNav(i);
        comp.draw_glass_button(
            x + 8,
            ty,
            SETTINGS_SIDEBAR_W - 16,
            36,
            pal.btn_base,
            pal.accent,
            active,
            hov,
        );
        comp.draw_icon_18(icon, x + 18, ty + 9, if active { 0xFFFFFF } else { pal.accent });
        comp.draw_ui(
            x + 42,
            ty + 9,
            label,
            if active { 0xFFFFFF } else { pal.text_primary },
        );
    }

    // Right category content panel
    let cx = x + SETTINGS_SIDEBAR_W + 14;
    let cy = y + 4;
    let cw = w - SETTINGS_SIDEBAR_W - 14;

    match active_tab {
        SettingsTab::Personalize => render_settings_personalize(comp, tel, hover, cx, cy, cw),
        SettingsTab::Display => render_settings_display(comp, tel, hover, cx, cy, cw),
        SettingsTab::Sound => render_settings_sound(comp, tel, hover, cx, cy, cw),
        SettingsTab::Network => {
            comp.draw_ui(cx, cy + 4, "Network & Internet", pal.text_primary);
            let hb = match hover {
                HoverTarget::NetBtn(i) => Some(i),
                _ => None,
            };
            net_ui.render(comp, &tel.net, cx, cy + 28, cw, hb);
        }
        SettingsTab::Devices => render_settings_devices(comp, tel, cx, cy, cw),
        SettingsTab::About => render_settings_about(comp, tel, cx, cy, cw),
    }
}

fn render_settings_personalize(
    comp: &mut FluxCompositor,
    tel: &CachedTelemetry,
    hover: HoverTarget,
    x: i32,
    y: i32,
    w: i32,
) {
    let pal = comp.palette();
    comp.draw_ui(x, y + 4, "Personalize Appearance", pal.text_primary);
    comp.draw_ui_clipped(
        x,
        y + 26,
        x + w,
        "Choose a Light or Dark theme, accent color, and glass transparency.",
        pal.text_muted,
    );

    // 1. Light / Dark Mode Switcher
    let mw = (w - 14) / 2;
    let is_dark = !pal.is_light;
    comp.draw_glass_button(
        x,
        y + 56,
        mw,
        38,
        pal.btn_base,
        pal.accent,
        is_dark,
        hover == HoverTarget::ThemeModeBtn(0),
    );
    let d_lbl = "Dark Mode";
    let dw = font_ui_15().measure_str(d_lbl);
    comp.draw_ui(x + (mw - dw) / 2, y + 66, d_lbl, if is_dark { 0xFFFFFF } else { pal.text_primary });

    comp.draw_glass_button(
        x + mw + 14,
        y + 56,
        mw,
        38,
        pal.btn_base,
        pal.accent,
        pal.is_light,
        hover == HoverTarget::ThemeModeBtn(1),
    );
    let l_lbl = "Light Mode";
    let lw = font_ui_15().measure_str(l_lbl);
    comp.draw_ui(
        x + mw + 14 + (mw - lw) / 2,
        y + 66,
        l_lbl,
        if pal.is_light { 0xFFFFFF } else { pal.text_primary },
    );

    // 2. Accent Color Swatches (3 x 2 grid)
    comp.draw_ui(x, y + 108, "Accent Color:", pal.text_secondary);
    let aw = (w - 20) / 3;
    let cur_idx = comp.accent_index();
    for (i, preset) in ACCENT_PRESETS.iter().enumerate() {
        let ax = x + ((i % 3) as i32) * (aw + 10);
        let ay = y + 132 + ((i / 3) as i32) * 44;
        let col = if pal.is_light { preset.light_accent } else { preset.dark_accent };
        let active = i == cur_idx;
        let hov = hover == HoverTarget::ThemeAccent(i);
        comp.draw_glass_button(ax, ay, aw, 36, pal.btn_base, col, active, hov);
        // Color swatch dot
        comp.fill_rounded_rect(ax + 12, ay + 10, 16, 16, col, 255);
        comp.stroke_rect_alpha(ax + 12, ay + 10, 16, 16, 0xFFFFFF, 180);
        comp.draw_ui(ax + 38, ay + 9, preset.name, if active { 0xFFFFFF } else { pal.text_primary });
    }

    // 3. Transparent Theme toggle
    comp.draw_ui(x, y + 228, "Window & Taskbar Effects:", pal.text_secondary);
    let hw_ok = tel.gpu.transparency_supported != 0;
    let tr_on = hw_ok && tel.gpu.transparency_enabled != 0;
    comp.draw_glass_button(
        x,
        y + 252,
        290,
        36,
        pal.btn_base,
        if hw_ok { pal.accent } else { 0x64748B },
        tr_on,
        hw_ok && hover == HoverTarget::ThemeTransparent,
    );
    let tr_label = if !hw_ok {
        "Transparent Theme: Unavailable"
    } else if tr_on {
        "Transparent Theme: On"
    } else {
        "Transparent Theme: Off"
    };
    let tw = font_ui_15().measure_str(tr_label);
    comp.draw_ui(x + (290 - tw) / 2, y + 261, tr_label, if tr_on { 0xFFFFFF } else { pal.text_primary });

    // 4. Live Preview Card
    comp.draw_glass_card(x, y + 306, w, 92, pal.card_bg, pal.accent);
    comp.draw_ui(x + 16, y + 318, "Current Style Preview", pal.accent);
    let mut buf = [0u8; 96];
    let mut bw = BufWriter::new(&mut buf);
    let _ = write!(
        bw,
        "{}  |  {} Accent  |  {}",
        if pal.is_light { "Light Mode" } else { "Dark Mode" },
        ACCENT_PRESETS[cur_idx].name,
        if tr_on { "Transparent Glass" } else { "Solid Surfaces" }
    );
    comp.draw_ui_clipped(
        x + 16,
        y + 344,
        x + w - 12,
        core::str::from_utf8(bw.as_bytes()).unwrap_or(""),
        pal.text_primary,
    );
    comp.draw_ui_clipped(
        x + 16,
        y + 368,
        x + w - 12,
        "Tip: Press Alt+L anytime to quickly toggle Light & Dark Mode.",
        pal.text_muted,
    );
}

fn render_settings_display(
    comp: &mut FluxCompositor,
    tel: &CachedTelemetry,
    hover: HoverTarget,
    x: i32,
    y: i32,
    w: i32,
) {
    let pal = comp.palette();
    let mut buf = [0u8; 96];
    let g = &tel.gpu;

    comp.draw_ui(x, y + 4, "Display & Brightness", pal.text_primary);
    let mut bw = BufWriter::new(&mut buf);
    let _ = write!(
        bw,
        "Current: {} x {}   |   {} Hz   |   Brightness {}%",
        g.width, g.height, g.refresh_hz, g.brightness_pct
    );
    comp.draw_ui_clipped(x, y + 26, x + w, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.accent);

    comp.draw_ui(x, y + 46, "Screen Resolution:", pal.text_secondary);
    for i in 0..tel.mode_count.min(8) {
        let m = tel.modes[i];
        let rx = x + ((i % 2) as i32) * 190;
        let ry = y + 62 + ((i / 2) as i32) * 34;
        let active = m.width == g.width && m.height == g.height;
        comp.draw_glass_button(rx, ry, 180, 28, pal.btn_base, pal.accent, active, hover == HoverTarget::DisplayMode(i));
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "{} x {}", m.width, m.height);
        let lbl = core::str::from_utf8(bw.as_bytes()).unwrap_or("");
        let tw = font_ui_15().measure_str(lbl);
        comp.draw_ui(rx + (180 - tw) / 2, ry + 5, lbl, if active { 0xFFFFFF } else { pal.text_primary });
    }

    comp.draw_ui(x, y + 202, "Refresh Rate (Smoothness):", pal.text_secondary);
    let hz_opts: [u32; 5] = [30, 60, 75, 120, 144];
    for (i, &hz) in hz_opts.iter().enumerate() {
        let rx = x + (i as i32) * 92;
        let ry = y + 224;
        let active = g.refresh_hz == hz;
        comp.draw_glass_button(rx, ry, 84, 28, pal.btn_base, pal.accent, active, hover == HoverTarget::DisplayHz(i));
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "{} Hz", hz);
        comp.draw_ui(rx + 18, ry + 5, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), if active { 0xFFFFFF } else { pal.text_primary });
    }

    comp.draw_ui(x, y + 260, "Screen Brightness:", pal.text_secondary);
    let br_opts: [u32; 4] = [40, 60, 80, 100];
    for (i, &pct) in br_opts.iter().enumerate() {
        let rx = x + (i as i32) * 92;
        let ry = y + 282;
        let active = g.brightness_pct as u32 == pct;
        comp.draw_glass_button(rx, ry, 84, 28, pal.btn_base, 0x047857, active, hover == HoverTarget::DisplayBright(i));
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "{}%", pct);
        comp.draw_ui(rx + 24, ry + 5, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), if active { 0xFFFFFF } else { pal.text_primary });
    }

    let vs_on = g.vsync_enabled != 0;
    comp.draw_glass_button(x, y + 328, 210, 32, pal.btn_base, 0x047857, vs_on, hover == HoverTarget::DisplayVsync);
    comp.draw_ui(
        x + 28,
        y + 335,
        if vs_on { "Smooth Sync: On" } else { "Smooth Sync: Off" },
        if vs_on { 0xFFFFFF } else { pal.text_primary },
    );

    // Zirv3D v2.0 Hardware Acceleration & iGPU Capability Card
    comp.draw_glass_card(x, y + 370, w, 64, pal.card_bg, pal.card_border);
    let mut abuf = [0u8; 96];
    let mut aw = BufWriter::new(&mut abuf);
    let class_str = match g.gpu_class {
        1 => "VBE / Virtual GPU",
        2 => "VirtIO-GPU DMA",
        3 => "VirtIO VirGL 3D",
        4 => "Intel iGPU (UMA)",
        5 => "AMD iGPU (UMA)",
        6 => "NVIDIA dGPU",
        _ => "UEFI Framebuffer",
    };
    let _ = write!(
        aw,
        "Zirv3D v2.0  |  {}  [{}]",
        cstr_trim(&g.adapter_name),
        class_str
    );
    comp.draw_ui_clipped(
        x + 12,
        y + 378,
        x + w - 10,
        core::str::from_utf8(aw.as_bytes()).unwrap_or("Zirv3D v2.0"),
        pal.accent,
    );
    let mut fbuf = [0u8; 96];
    let mut fw = BufWriter::new(&mut fbuf);
    let f = g.accel_flags;
    let _ = write!(
        fw,
        "Accel: {}{}{}{} | PBR + Hi-Z + ZirvUpscale Auto-DRS",
        if (f & GpuAccelFlags::SSE2_SIMD) != 0 { "SSE2 " } else { "" },
        if g.pat_wc_enabled != 0 { "PAT-WC " } else { "" },
        if (f & GpuAccelFlags::VIRGL_3D_HW) != 0 {
            "VirGL-3D "
        } else if (f & GpuAccelFlags::VIRTIO_2D_DMA) != 0 {
            "VirtIO-DMA "
        } else {
            ""
        },
        if (f & GpuAccelFlags::IGPU_UMA) != 0 { "UMA" } else { "" },
    );
    comp.draw_ui_clipped(
        x + 12,
        y + 402,
        x + w - 10,
        core::str::from_utf8(fw.as_bytes()).unwrap_or("SSE2 + PAT-WC"),
        pal.text_secondary,
    );
}

fn render_settings_devices(comp: &mut FluxCompositor, tel: &CachedTelemetry, x: i32, y: i32, w: i32) {
    let pal = comp.palette();
    let mut buf = [0u8; 96];

    comp.draw_ui(x, y + 4, "Connected Devices & Drives", pal.text_primary);

    comp.draw_glass_card(x, y + 32, w, 134, pal.card_bg, pal.card_border);
    comp.draw_ui(x + 14, y + 42, "Drives & Storage", if pal.is_light { 0xB45309 } else { 0xD97706 });
    let mut cy = y + 66;
    for i in 0..tel.disk_count.min(4) {
        let d = &tel.disks[i];
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(
            bw,
            "Drive {}  -  {}  ({} MB)",
            d.index + 1,
            cstr_trim(&d.model),
            d.capacity_bytes / (1024 * 1024)
        );
        comp.draw_ui_clipped(x + 14, cy, x + w - 12, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_primary);
        cy += 22;
    }

    comp.draw_glass_card(x, y + 180, w, 218, pal.card_bg, pal.card_border);
    comp.draw_ui(x + 14, y + 190, "Input & System Components", pal.accent);
    comp.draw_ui(x + 14, y + 216, "Mouse & Keyboard  -  Ready", if pal.is_light { 0x047857 } else { 0x34D399 });
    let mut cy = y + 240;
    for i in 0..tel.device_count.min(6) {
        let d = &tel.devices[i];
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "{}  ({})", cstr_trim(&d.class_name), cstr_trim(&d.vendor_name));
        comp.draw_ui_clipped(x + 14, cy, x + w - 12, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_secondary);
        cy += 22;
    }
}

fn render_settings_about(comp: &mut FluxCompositor, tel: &CachedTelemetry, x: i32, y: i32, w: i32) {
    let pal = comp.palette();
    let mut buf = [0u8; 96];
    let total_mb = (tel.sys.total_ram_bytes / (1024 * 1024)).max(1);
    let total_gb_t = (total_mb * 10) / 1024;
    let connected = tel.net.present != 0 && tel.net.link_up != 0 && tel.net.ip != [0; 4];

    comp.draw_ui(x, y + 4, "About This Computer", pal.text_primary);
    comp.draw_glass_card(x, y + 34, w, 286, pal.card_bg, pal.card_border);
    comp.draw_zirvos_mark(x + 18, y + 48, 44, pal.accent, false);
    comp.draw_ui(x + 74, y + 52, "ZirvOS Workstation", pal.text_primary);
    comp.draw_ui_clipped(x + 74, y + 72, x + w - 14, "Pure-Rust Capability Operating System", pal.text_muted);
    comp.fill_rect_alpha(x + 18, y + 104, w - 36, 1, pal.divider, 180);

    let mut row = |ry: i32, label: &str, val: &str| {
        comp.draw_ui(x + 18, ry, label, pal.text_muted);
        comp.draw_ui_clipped(x + 168, ry, x + w - 14, val, pal.text_primary);
    };

    row(y + 118, "Edition:", "ZirvOS 0.4 (ZirvFS + ZirvNet)");

    let mut b1 = [0u8; 48];
    let mut w1 = BufWriter::new(&mut b1);
    let _ = write!(w1, "{} cores active", tel.sys.cpus_online);
    row(y + 146, "Processor:", core::str::from_utf8(w1.as_bytes()).unwrap_or("-"));

    let mut b2 = [0u8; 48];
    let mut w2 = BufWriter::new(&mut b2);
    let _ = write!(w2, "{}.{} GB", total_gb_t / 10, total_gb_t % 10);
    row(y + 174, "Memory:", core::str::from_utf8(w2.as_bytes()).unwrap_or("-"));

    let mut b3 = [0u8; 48];
    let mut w3 = BufWriter::new(&mut b3);
    let _ = write!(w3, "{} x {} ({} Hz)", tel.gpu.width, tel.gpu.height, tel.gpu.refresh_hz);
    row(y + 202, "Display:", core::str::from_utf8(w3.as_bytes()).unwrap_or("-"));

    let mut b4 = [0u8; 48];
    let mut w4 = BufWriter::new(&mut b4);
    let _ = write!(w4, "{} drive(s) connected", tel.sys.disk_count);
    row(y + 230, "Storage:", core::str::from_utf8(w4.as_bytes()).unwrap_or("-"));

    let mut b5 = [0u8; 48];
    let mut w5 = BufWriter::new(&mut b5);
    if connected {
        let _ = write!(
            w5,
            "Connected ({}.{}.{}.{})",
            tel.net.ip[0], tel.net.ip[1], tel.net.ip[2], tel.net.ip[3]
        );
    } else {
        let _ = write!(w5, "Not Connected");
    }
    row(y + 258, "Network:", core::str::from_utf8(w5.as_bytes()).unwrap_or("-"));

    let _ = write!(BufWriter::new(&mut buf), "");
}

// =============================================================================
// Other Built-in Apps (Terminal, Activity Monitor, Files)
// =============================================================================

fn render_terminal(
    comp: &mut FluxCompositor,
    term: &TerminalApp,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    focused: bool,
) {
    comp.fill_rect_alpha(x, y, w, h, 0x0F172A, if comp.is_transparent() { 244 } else { 255 });
    comp.stroke_rect_alpha(x, y, w, h, 0x334155, 190);

    let mono = font_mono_14();
    let char_w = mono.advance(b'M').max(7);
    let line_h = (mono.cell_h as i32).max(16);
    let visible_rows = ((h - 28) / line_h).max(1) as usize;
    let max_cols = ((w - 20) / char_w).max(10) as usize;
    let end = term.count.saturating_sub(term.scroll_back);
    let start = end.saturating_sub(visible_rows);

    let mut cy = y + 8;
    for i in start..end {
        let len = term.lens[i].min(max_cols);
        if let Ok(s) = core::str::from_utf8(&term.lines[i][..len]) {
            let col = if s.starts_with("zirv>") {
                0x60A5FA
            } else if s.starts_with('[') || s.contains("Reply #") {
                0x34D399
            } else {
                0xE2E8F0
            };
            comp.draw_mono(x + 10, cy, x + w - 8, s, col);
        }
        cy += line_h;
    }

    let mut prompt = [0u8; MAX_LINE + 8];
    let mut pw = BufWriter::new(&mut prompt);
    let typed = core::str::from_utf8(&term.input[..term.input_len]).unwrap_or("");
    let _ = write!(pw, "zirv> {}", typed);
    let ps = core::str::from_utf8(pw.as_bytes()).unwrap_or("zirv> ");
    let show = if ps.len() > max_cols { &ps[ps.len() - max_cols..] } else { ps };
    comp.draw_mono(x + 10, cy, x + w - 8, show, 0x93C5FD);
    if focused {
        let cursor_x = x + 10 + (show.len() as i32) * char_w;
        if cursor_x + char_w < x + w {
            comp.fill_rect(cursor_x, cy + 2, 2, line_h - 4, 0x60A5FA);
        }
    }
}

fn run_welcome_splash(comp: &mut FluxCompositor) {
    for step in 0..12usize {
        let (pct, status) = match step {
            0..=6 => (86 + (step as u32) * 2, "Preparing your desktop..."),
            _ => (100, "Welcome"),
        };
        comp.render_loading_screen(step, pct, "ZirvOS", status, "", 0x1D4ED8, step == 0);
        sys::thread_sleep(55_000_000);
    }
}

fn run_power_transition(comp: &mut Option<FluxCompositor>, action: PowerAction) -> ! {
    let is_reboot = matches!(action, PowerAction::Reboot);
    if let Some(ref mut c) = comp {
        for step in 0..6usize {
            c.render_power_screen(is_reboot, step, step == 0);
            sys::thread_sleep(55_000_000);
        }
    }
    sys::power_control(action);
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    let _ = sys::fb_takeover(false);
    sys::write_str("\n[zirv-ui] PANIC!\n");
    sys::thread_exit(-1);
}

// =============================================================================
// Settings > Sound
// =============================================================================

/// Button geometry for Settings > Sound: `0..=3` controls row, `4..=7` quick-level presets.
fn sound_btn_rect(i: usize, cx: i32, cy: i32, cw: i32) -> (i32, i32, i32, i32) {
    let bw = (cw - 30) / 4;
    let col = (i % 4) as i32;
    if i < 4 {
        (cx + col * (bw + 10), cy + 212, bw, 34)
    } else {
        (cx + col * (bw + 10), cy + 284, bw, 30)
    }
}

fn render_settings_sound(
    comp: &mut FluxCompositor,
    tel: &CachedTelemetry,
    hover: HoverTarget,
    x: i32,
    y: i32,
    w: i32,
) {
    let pal = comp.palette();
    let a = &tel.audio;
    let present = a.present != 0;
    let muted = a.muted != 0;
    let mut buf = [0u8; 96];

    comp.draw_ui(x, y + 4, "Sound", pal.text_primary);
    comp.draw_ui_clipped(x, y + 26, x + w, "Output device, master volume and system sounds.", pal.text_muted);

    comp.draw_glass_card(x, y + 52, w, 96, pal.card_bg, pal.card_border);
    draw_speaker_glyph(comp, x + 16, y + 66, pal.accent, muted, a.volume_pct);
    let name = if present { cstr_trim(&a.device_name) } else { "No audio output device" };
    comp.draw_ui_clipped(x + 46, y + 66, x + w - 14, name, pal.text_primary);
    let kind = match a.controller_kind {
        1 => "Intel High Definition Audio",
        2 => "Intel AC'97",
        3 => "PC Speaker (fallback)",
        _ => "Not available",
    };
    let mut bw = BufWriter::new(&mut buf);
    let _ = write!(bw, "Controller: {}", kind);
    comp.draw_ui_clipped(x + 16, y + 92, x + w - 14, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_secondary);
    let mut bw = BufWriter::new(&mut buf);
    let _ = write!(
        bw,
        "{} Hz  |  {}-bit  |  {} ch  |  Driver: {}",
        a.sample_rate,
        a.bits_per_sample,
        a.channels,
        cstr_trim(&a.driver_name)
    );
    comp.draw_ui_clipped(x + 16, y + 116, x + w - 14, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_muted);

    comp.draw_ui(x, y + 162, "Master volume", pal.text_secondary);
    comp.draw_progress_bar(
        x,
        y + 188,
        w - 70,
        10,
        (a.volume_pct as u32).max(1),
        if muted { pal.text_muted } else { pal.accent },
    );
    let mut bw = BufWriter::new(&mut buf);
    if muted {
        let _ = write!(bw, "Muted");
    } else {
        let _ = write!(bw, "{}%", a.volume_pct);
    }
    comp.draw_ui(x + w - 58, y + 182, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_primary);

    let labels = ["Volume -", "Volume +", if muted { "Unmute" } else { "Mute" }, "Test sound"];
    for (i, &lbl) in labels.iter().enumerate() {
        let (rx, ry, rw, rh) = sound_btn_rect(i, x, y, w);
        let active = i == 2 && muted;
        comp.draw_glass_button(rx, ry, rw, rh, pal.btn_base, pal.accent, active, hover == HoverTarget::SoundBtn(i));
        let lw = font_ui_15().measure_str(lbl);
        comp.draw_ui(rx + (rw - lw) / 2, ry + 8, lbl, if active { 0xFFFFFF } else { pal.text_primary });
    }

    comp.draw_ui(x, y + 262, "Quick levels", pal.text_secondary);
    for (k, &p) in SOUND_PRESETS.iter().enumerate() {
        let i = 4 + k;
        let (rx, ry, rw, rh) = sound_btn_rect(i, x, y, w);
        let active = !muted && a.volume_pct == p;
        comp.draw_glass_button(rx, ry, rw, rh, pal.btn_base, pal.accent, active, hover == HoverTarget::SoundBtn(i));
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "{}%", p);
        let lbl = core::str::from_utf8(bw.as_bytes()).unwrap_or("");
        let lw = font_ui_15().measure_str(lbl);
        comp.draw_ui(rx + (rw - lw) / 2, ry + 6, lbl, if active { 0xFFFFFF } else { pal.text_primary });
    }

    if !present {
        comp.draw_ui_clipped(
            x,
            y + 332,
            x + w,
            "Tip: start QEMU with -device intel-hda -device hda-duplex to enable audio.",
            pal.text_muted,
        );
    }
}

// =============================================================================
// Entry point & main loop
// =============================================================================

#[no_mangle]
#[link_section = ".text.boot"]
pub extern "sysv64" fn _start(_arg: u64) -> ! {
    sys::thread_sleep(160_000_000);

    let tel = unsafe { &mut *core::ptr::addr_of_mut!(TELEMETRY) };
    tel.refresh();

    let term = unsafe { &mut *core::ptr::addr_of_mut!(TERMINAL) };
    term.push_line("ZirvOS Terminal");
    term.push_line("Type 'help' or 'ping 10.0.2.2' to get started.");

    let notes = unsafe { &mut *core::ptr::addr_of_mut!(NOTES) };
    notes.init_welcome();
    let calc = unsafe { &mut *core::ptr::addr_of_mut!(CALC) };
    let net_ui = unsafe { &mut *core::ptr::addr_of_mut!(NET_UI) };
    let clock = unsafe { &mut *core::ptr::addr_of_mut!(CLOCK) };
    let games = unsafe { &mut *core::ptr::addr_of_mut!(GAMES) };
    games.init();
    let taskmgr = unsafe { &mut *core::ptr::addr_of_mut!(TASKMGR) };
    files_app().refresh();

    let mut comp = if tel.gpu.width > 0 && tel.gpu.height > 0 {
        let _ = sys::fb_takeover(true);
        FluxCompositor::create(&tel.gpu)
    } else {
        None
    };

    let mut sw = tel.gpu.width.max(800) as i32;
    let mut sh = tel.gpu.height.max(600) as i32;
    let mut desktop = Desktop::new(sw, sh);
    desktop.load_persisted();

    sys::write_str("\n==================================================================\n");
    sys::write_str("  ZirvUI v0.6 + ZirvFlux Userspace Graphics Driver Online\n");
    if tel.gpu.transparency_supported != 0 {
        sys::write_str("  Transparent Theme: ACTIVE (Hardware Supported, Low-Resource Blur)\n");
    } else {
        sys::write_str("  Transparent Theme: DISABLED (Hardware Unsupported -> Opaque Mode)\n");
    }
    sys::write_str("==================================================================\n");
    sys::write_str("zirv> ");

    if let Some(ref mut c) = comp {
        run_welcome_splash(c);
        desktop.render_region(c, DirtyRect::full(sw, sh), term, notes, calc, net_ui, clock, games, taskmgr, tel);
    }

    let mut last_refresh_ns = sys::clock_monotonic();
    let mut last_sw_ns = last_refresh_ns;
    let mut last_game_ns = last_refresh_ns;
    let mut damage = DirtyRect::EMPTY;

    loop {
        let mut active_input = false;

        if let Ok(ms) = sys::input_read_mouse() {
            match desktop.handle_mouse(ms, sw, sh, term, notes, calc, net_ui, clock, games, taskmgr, tel) {
                MouseAction::None => {}
                MouseAction::CursorOnly => {
                    active_input = true;
                    if damage.is_empty() {
                        if let Some(ref mut c) = comp {
                            c.move_cursor_fast(desktop.mouse.x, desktop.mouse.y);
                        }
                    }
                }
                MouseAction::Damage(d) => {
                    active_input = true;
                    damage = damage.union(d);
                }
                MouseAction::Power(action) => {
                    run_power_transition(&mut comp, action);
                }
            }
        }

        while let Ok(ev) = sys::console_read_key(false) {
            active_input = true;
            let tb_rect = DirtyRect::new(0, sh - TASKBAR_H, sw, TASKBAR_H);
            if ev.code == KeyCode::Escape {
                if desktop.ctx_menu.open {
                    damage = damage.union(desktop.ctx_menu.rect());
                    desktop.ctx_menu.open = false;
                } else if desktop.audio_flyout {
                    damage = damage.union(desktop.audio_flyout_rect(sw, sh).expand(8)).union(tb_rect);
                    desktop.audio_flyout = false;
                } else {
                    desktop.start_open = !desktop.start_open;
                    damage = damage.union(desktop.start_menu_rect(sh).expand(8)).union(tb_rect);
                }
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'l' || ev.ascii == b'L')
            {
                desktop.theme_mode = match desktop.theme_mode {
                    ThemeMode::Dark => ThemeMode::Light,
                    ThemeMode::Light => ThemeMode::Dark,
                };
                damage = DirtyRect::full(sw, sh);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b't' || ev.ascii == b'T')
            {
                let pf = desktop.focused;
                desktop.raise_window(0);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[0].bounds_with_shadow())
                    .union(tb_rect);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'g' || ev.ascii == b'G')
            {
                let pf = desktop.focused;
                desktop.raise_window(7);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[7].bounds_with_shadow())
                    .union(tb_rect);
            } else if ev.code == KeyCode::Tab && (ev.modifiers & KeyEvent::MOD_ALT) != 0 {
                // Cycle through open windows only (restores minimized ones)
                let prev = desktop.focused;
                let mut next = prev;
                for k in 1..=NUM_APPS {
                    let cand = (prev + k) % NUM_APPS;
                    if desktop.windows[cand].open {
                        next = cand;
                        break;
                    }
                }
                if desktop.windows[next].open {
                    desktop.raise_window(next);
                    damage = damage
                        .union(desktop.windows[prev].bounds_with_shadow())
                        .union(desktop.windows[next].bounds_with_shadow())
                        .union(tb_rect);
                }
            } else if desktop.focused == 4 && desktop.windows[4].is_visible() {
                if notes.handle_key(ev) {
                    damage = damage.union(desktop.windows[4].bounds_with_shadow());
                }
            } else if desktop.focused == 5 && desktop.windows[5].is_visible() {
                if calc.handle_key(ev) {
                    damage = damage.union(desktop.windows[5].bounds_with_shadow());
                }
            } else if desktop.focused == 7 && desktop.windows[7].is_visible() {
                let gw = desktop.windows[7].w - 28;
                let (changed, meta) = games.handle_key_event(ev, gw);
                if let Some((title, accent)) = meta {
                    desktop.windows[7].title = title;
                    desktop.windows[7].accent = accent;
                }
                if changed {
                    damage = damage.union(desktop.windows[7].bounds_with_shadow());
                }
            } else if desktop.focused == 0 && desktop.windows[0].is_visible() && term.handle_key(ev) {
                tel.refresh();
                damage = damage.union(desktop.windows[0].bounds_with_shadow());
            }
        }

        if tel.gpu.width > 0
            && tel.gpu.height > 0
            && (tel.gpu.width as i32 != sw || tel.gpu.height as i32 != sh)
        {
            if let Some(old_c) = comp.take() {
                old_c.close();
            }
            sw = tel.gpu.width as i32;
            sh = tel.gpu.height as i32;
            comp = FluxCompositor::create(&tel.gpu);
            desktop.clamp_to_viewport(sw, sh);
            damage = DirtyRect::full(sw, sh);
        }

        // Sync live theme mode, accent color and transparency state
        if let Some(ref mut c) = comp {
            if c.set_theme(desktop.theme_mode, desktop.accent_idx) {
                damage = DirtyRect::full(sw, sh);
            }
            if c.sync_gpu_state(&tel.gpu) {
                damage = DirtyRect::full(sw, sh);
            }
        }

        let now = sys::clock_monotonic();
        // Game loop only runs while a game is launched and its window is visible
        let mut game_only_dirty = false;
        let game_playing = desktop.windows[7].is_visible() && !games.in_hub;
        let hz = (tel.gpu.refresh_hz as u64).clamp(60, 144);
        let game_interval_ns = if matches!(games.active, GameTab::Velocity3D | GameTab::TheftRun) {
            1_000_000_000 / hz // Sync Zirv3D v2 AAA pacing to display refresh (60..144 Hz)
        } else {
            35_000_000 // ~28 FPS target for 2D games
        };
        if game_playing && now.saturating_sub(last_game_ns) >= game_interval_ns {
            last_game_ns = now;
            let gw = desktop.windows[7].w - 28;
            let gh = desktop.windows[7].h - TITLEBAR_H - 20;
            games.step(gw, gh);
            if damage.is_empty() {
                game_only_dirty = true;
            } else {
                damage = damage.union(desktop.windows[7].bounds_with_shadow());
            }
        }

        if clock.running && desktop.windows[6].is_visible() && now.saturating_sub(last_sw_ns) >= 100_000_000 {
            last_sw_ns = now;
            damage = damage.union(desktop.windows[6].bounds_with_shadow());
        }

        if now.saturating_sub(last_refresh_ns) >= 1_000_000_000 {
            last_refresh_ns = now;
            tel.refresh();
            let open_n = desktop.windows.iter().filter(|w| w.open).count();
            taskmgr.record_sample(&tel.sys, &tel.net, open_n, game_playing);
            if let Some(ref mut c) = comp {
                if c.sync_gpu_state(&tel.gpu) {
                    damage = DirtyRect::full(sw, sh);
                }
            }
            damage = damage.union(DirtyRect::new(0, sh - TASKBAR_H, sw, TASKBAR_H));
            for &idx in &[1usize, 3, 6] {
                if desktop.windows[idx].is_visible() {
                    damage = damage.union(desktop.windows[idx].bounds_with_shadow());
                }
            }
            if desktop.audio_flyout {
                damage = damage.union(desktop.audio_flyout_rect(sw, sh).expand(8));
            }
        }

        if !damage.is_empty() {
            if let Some(ref mut c) = comp {
                desktop.render_region(c, damage, term, notes, calc, net_ui, clock, games, taskmgr, tel);
            }
            damage = DirtyRect::EMPTY;
        } else if game_only_dirty {
            if let Some(ref mut c) = comp {
                if !desktop.render_games_viewport_fast(c, games) {
                    desktop.render_region(
                        c,
                        desktop.windows[7].bounds_with_shadow(),
                        term,
                        notes,
                        calc,
                        net_ui,
                        clock,
                        games,
                        taskmgr,
                        tel,
                    );
                }
            }
        }

        if game_playing {
            sys::thread_sleep(2_000_000);
        } else if active_input || desktop.drag != DragState::None {
            sys::thread_sleep(8_000_000);
        } else {
            let hz = (tel.gpu.refresh_hz as u64).clamp(60, 144);
            sys::thread_sleep(1_000_000_000 / hz);
        }
    }
}
