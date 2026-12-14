//! **ZirvUI** — Default Ring-3 Desktop Environment & Window Manager powered by **ZirvFlux** & **ZirvSDK**.
//!
//! Features:
//! - Centralized **Crystal Glass** (`ZirvGlass`) visual engine governed by `/etc/ui/theme.conf`
//!   (`UiStyleSpec`), with 60 FPS eased popup/window transitions and live Light/Dark themes.
//! - Declarative **ZirvSDK** content framework: apps describe only content & semantic intent while
//!   ZirvOS governs layout tokens, glass surfaces, themes, and pointer hit-testing uniformly.
//! - 12 built-in pure-Rust desktop apps designed for everyday clarity, plus an 8-title **Games** hub.

#![no_std]
#![no_main]

mod apps;
mod browser_app;
mod clipboard;
mod extra_apps;
mod extra_games;
mod files_app;
mod game3d;
mod games;
mod installer;
mod login;
mod office_app;
mod run_dialog;
mod screensaver;
mod settings_app;
mod store_updater;
mod taskmgr;
mod theft3d;

use apps::{CalcApp, ClockApp, NetUiApp, NotesApp};
use browser_app::BrowserApp;
use clipboard::{ClipboardManager, CLIP_MAX_BYTES};
use extra_apps::{CalendarApp, ConverterApp, PaintApp, SecurityApp};
use files_app::FilesApp;
use games::{GameTab, GamesSuite};
use installer::InstallerApp;
use login::{LoginEvent, LoginOverlay};
use office_app::OfficeApp;
use run_dialog::{eval_simple_math, RunAction, RunDialog};
use screensaver::{ScreensaverEngine, ScreensaverMode};
use settings_app::{SettingsTab, SettingsViewData, WirelessUiState};
use store_updater::{StoreApp, StoreOutcome, UpdaterApp};
use taskmgr::{AppSummary, TaskManagerApp, TaskMgrAction, TaskMgrViewData};
use core::fmt::Write;
use core::panic::PanicInfo;
use zirv_flux::{
    font_mono_14, font_ui_15, CursorShape, CursorTheme, DirtyRect, FluxCompositor, FontStyle,
    IconId, ThemeMode, ThemePalette, UiStyleSpec, VisualStyle, ACCENT_PRESETS, WALLPAPER_PRESETS,
};
use zirv_sdk::{AppEffect, Rect, Tone, Ui, WidgetId};
use zirv_shell::{cstr_trim, execute_pipeline, sys, BufWriter, ExecOutcome, History, MAX_LINE};
use zirvos_abi::{
    AudioInfo, BtInfo, CpuCaps, DeviceRecord, DiskRecord, DisplayMode, DriverRecord, GpuInfo,
    KeyCode, KeyEvent, MouseState, NetInfo, PowerAction, PowerInfo, RtcTime, SessionInfo,
    StoreEntryInfo, SysInfo, TaskRecord, WifiInfo,
};

const TASKBAR_H: i32 = 50;
const TITLEBAR_H: i32 = 34;
const TERM_ROWS: usize = 64;
const TERM_COLS: usize = 104;
const NUM_APPS: usize = 17;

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
    Paint = 8,
    Security = 9,
    Calendar = 10,
    Converter = 11,
    Browser = 12,
    Office = 13,
    Store = 14,
    Updater = 15,
    Installer = 16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ResizeEdge {
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
}

impl ResizeEdge {
    const NONE: Self = Self {
        left: false,
        right: false,
        top: false,
        bottom: false,
    };

    #[inline]
    fn any(&self) -> bool {
        self.left || self.right || self.top || self.bottom
    }

    #[inline]
    fn cursor_shape(&self) -> CursorShape {
        if (self.left && self.top) || (self.right && self.bottom) {
            CursorShape::ResizeNWSE
        } else if (self.right && self.top) || (self.left && self.bottom) {
            CursorShape::ResizeNESW
        } else if self.left || self.right {
            CursorShape::ResizeEW
        } else if self.top || self.bottom {
            CursorShape::ResizeNS
        } else {
            CursorShape::Arrow
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    None,
    DesktopTile(usize),
    TaskbarStart,
    TaskbarTab(usize),
    TaskbarAudio,
    TaskbarBattery,
    TaskbarNet,
    TaskbarClock,
    TaskbarPower,
    StartCat(usize),
    StartApp(usize),
    StartQuick(usize),
    StartLock,
    StartReboot,
    StartShutdown,
    ContextItem(usize),
    AudioFlyoutSlider,
    AudioFlyoutBtn(usize),
    WinTitle(usize),
    WinMin(usize),
    WinMax(usize),
    WinClose(usize),
    WinResize(usize, ResizeEdge),
    TaskMgrWidget(WidgetId),
    FilesWidget(WidgetId),
    SettingsWidget(WidgetId),
    NotesWidget(WidgetId),
    CalcWidget(WidgetId),
    ClockWidget(WidgetId),
    GamesBtn(usize),
    PaintWidget(WidgetId),
    SecurityWidget(WidgetId),
    CalendarWidget(WidgetId),
    ConverterWidget(WidgetId),
    BrowserWidget(WidgetId),
    OfficeWidget(WidgetId),
    StoreWidget(WidgetId),
    UpdaterWidget(WidgetId),
    InstallerWidget(WidgetId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragState {
    None,
    Window {
        idx: usize,
        ox: i32,
        oy: i32,
        start_x: i32,
        start_y: i32,
    },
    ResizeWindow {
        idx: usize,
        edges: ResizeEdge,
        start_x: i32,
        start_y: i32,
        orig_x: i32,
        orig_y: i32,
        orig_w: i32,
        orig_h: i32,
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
    PaintCanvas,
    /// Active interactive slider drag (`kind`: `0` = Settings Volume, `1` = Settings Brightness, `2` = Flyout Volume).
    Slider {
        kind: u8,
        track: Rect,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextAction {
    None,
    OpenApp(usize),
    TogglePin(usize),
    MinimizeApp(usize),
    ToggleMaximize(usize),
    CloseApp(usize),
    OpenSettingsTab(SettingsTab),
    SortIcons,
    ResetIcons,
    ToggleThemeMode,
    NextWallpaper,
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
        if self.w <= 0 || self.h <= 0 {
            DirtyRect::EMPTY
        } else {
            DirtyRect::new(self.x - 8, self.y - 6, self.w + 18, self.h + 18)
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

// =============================================================================
// Smooth 60 FPS Eased Popup, Window & Toast Animation Engine (Pure Integer)
// =============================================================================

/// Integer cubic ease-out (`0..=dur_ns` -> `0..=255`): `1 - (1 - t)^3`.
#[inline]
fn ease_out_255(elapsed_ns: u64, dur_ns: u64) -> u32 {
    if dur_ns == 0 || elapsed_ns >= dur_ns {
        return 255;
    }
    let t = ((elapsed_ns * 255) / dur_ns).min(255) as u32;
    let inv = 255 - t;
    let inv3 = (inv * inv * inv) / (255 * 255);
    (255 - inv3).min(255)
}

#[derive(Clone, Copy)]
struct PopupAnim {
    active: bool,
    opening: bool,
    start_ns: u64,
    dur_ns: u64,
    from: u32,
    progress: u32, // 0 = hidden, 255 = fully shown
}

impl PopupAnim {
    const fn hidden() -> Self {
        Self {
            active: false,
            opening: false,
            start_ns: 0,
            dur_ns: 170_000_000,
            from: 0,
            progress: 0,
        }
    }

    fn start_open(&mut self, now: u64, dur_ns: u64) {
        self.from = self.progress;
        self.opening = true;
        self.start_ns = now;
        self.dur_ns = dur_ns;
        self.active = true;
        if self.progress == 0 {
            self.progress = 18;
        }
    }

    fn start_close(&mut self, now: u64, dur_ns: u64) {
        if self.progress == 0 {
            self.active = false;
            self.opening = false;
            return;
        }
        self.from = self.progress;
        self.opening = false;
        self.start_ns = now;
        self.dur_ns = dur_ns;
        self.active = true;
    }

    fn snap_closed(&mut self) {
        self.active = false;
        self.opening = false;
        self.from = 0;
        self.progress = 0;
    }

    #[inline]
    fn is_visible(&self) -> bool {
        self.progress > 0
    }

    fn tick(&mut self, now: u64) -> bool {
        if !self.active {
            return false;
        }
        let elapsed = now.saturating_sub(self.start_ns);
        let e = ease_out_255(elapsed, self.dur_ns);
        let target = if self.opening { 255 } else { 0 };
        self.progress = if target >= self.from {
            self.from + (((target - self.from) * e) / 255)
        } else {
            self.from - (((self.from - target) * e) / 255)
        };
        if elapsed >= self.dur_ns {
            self.progress = target;
            self.active = false;
        }
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WinAnimKind {
    None,
    Open,
    Minimize,
    Close,
}

#[derive(Clone, Copy)]
struct WinAnim {
    kind: WinAnimKind,
    start_ns: u64,
    dur_ns: u64,
    progress: u32, // 0..=255 (255 = resting visible, 0 = hidden)
}

impl WinAnim {
    const fn idle() -> Self {
        Self {
            kind: WinAnimKind::None,
            start_ns: 0,
            dur_ns: 170_000_000,
            progress: 255,
        }
    }

    fn start_open(&mut self, now: u64, dur_ns: u64) {
        self.kind = WinAnimKind::Open;
        self.start_ns = now;
        self.dur_ns = dur_ns.max(60_000_000);
        self.progress = 40;
    }

    fn start_exit(&mut self, now: u64, dur_ns: u64, kind: WinAnimKind) {
        self.kind = kind;
        self.start_ns = now;
        self.dur_ns = ((dur_ns * 3) / 4).max(50_000_000);
        self.progress = 230;
    }

    #[inline]
    fn is_active(&self) -> bool {
        self.kind != WinAnimKind::None
    }

    #[inline]
    fn is_exiting(&self) -> bool {
        matches!(self.kind, WinAnimKind::Minimize | WinAnimKind::Close) && self.progress > 0
    }

    fn tick(&mut self, now: u64) -> bool {
        if self.kind == WinAnimKind::None {
            return false;
        }
        let elapsed = now.saturating_sub(self.start_ns);
        let e = ease_out_255(elapsed, self.dur_ns);
        match self.kind {
            WinAnimKind::Open => {
                self.progress = 40 + ((215 * e) / 255);
                if elapsed >= self.dur_ns {
                    self.progress = 255;
                    self.kind = WinAnimKind::None;
                }
            }
            WinAnimKind::Minimize | WinAnimKind::Close => {
                self.progress = 230 - ((230 * e) / 255);
                if elapsed >= self.dur_ns {
                    self.progress = 0;
                    self.kind = WinAnimKind::None;
                }
            }
            WinAnimKind::None => return false,
        }
        true
    }
}

#[derive(Clone, Copy)]
struct ToastPopup {
    active: bool,
    text: &'static str,
    accent: u32,
    start_ns: u64,
    progress: u32, // 0..=255
}

impl ToastPopup {
    const fn hidden() -> Self {
        Self {
            active: false,
            text: "",
            accent: 0x38BDF8,
            start_ns: 0,
            progress: 0,
        }
    }

    fn show(&mut self, now: u64, text: &'static str, accent: u32) {
        self.active = true;
        self.text = text;
        self.accent = accent;
        self.start_ns = now;
        self.progress = 24;
    }

    #[inline]
    fn is_visible(&self) -> bool {
        self.active && self.progress > 0
    }

    /// True ONLY during the brief slide-in (`0..170ms`) and fade-out (`2050..2270ms`)
    /// motion phases — false during the static hold so cursor & FPS stay 100% full speed!
    #[inline]
    fn is_animating(&self, now: u64) -> bool {
        if !self.active {
            return false;
        }
        let elapsed = now.saturating_sub(self.start_ns);
        elapsed < 170_000_000 || elapsed >= 2_050_000_000
    }

    fn tick(&mut self, now: u64) -> bool {
        if !self.active {
            return false;
        }
        let elapsed = now.saturating_sub(self.start_ns);
        const IN_NS: u64 = 170_000_000;
        const HOLD_END_NS: u64 = 2_050_000_000;
        const TOTAL_NS: u64 = 2_270_000_000;
        let prev = self.progress;
        if elapsed < IN_NS {
            self.progress = ease_out_255(elapsed, IN_NS).max(16);
        } else if elapsed < HOLD_END_NS {
            self.progress = 255;
        } else if elapsed < TOTAL_NS {
            let e = ease_out_255(elapsed - HOLD_END_NS, TOTAL_NS - HOLD_END_NS);
            self.progress = 255 - e;
        } else {
            self.progress = 0;
            self.active = false;
            return true;
        }
        self.progress != prev
    }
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
    maximized: bool,
    restore_x: i32,
    restore_y: i32,
    restore_w: i32,
    restore_h: i32,
    min_w: i32,
    min_h: i32,
    accent: u32,
}

impl Window {
    const fn new(
        kind: AppKind,
        icon: IconId,
        title: &'static str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        min_w: i32,
        min_h: i32,
        accent: u32,
    ) -> Self {
        Self {
            kind,
            icon,
            title,
            x,
            y,
            w,
            h,
            open: false,
            minimized: false,
            maximized: false,
            restore_x: x,
            restore_y: y,
            restore_w: w,
            restore_h: h,
            min_w,
            min_h,
            accent,
        }
    }

    #[inline]
    fn is_visible(&self) -> bool {
        self.open && !self.minimized
    }

    #[inline]
    fn bounds_with_shadow(&self) -> DirtyRect {
        if self.maximized {
            DirtyRect::new(self.x, self.y, self.w, self.h)
        } else {
            DirtyRect::new(self.x - 10, self.y - 4, self.w + 20, self.h + 22)
        }
    }

    #[inline]
    fn contains(&self, px: i32, py: i32) -> bool {
        self.is_visible() && px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    #[inline]
    fn min_btn_contains(&self, px: i32, py: i32) -> bool {
        self.is_visible()
            && px >= self.x + self.w - 114
            && px < self.x + self.w - 83
            && py >= self.y + 1
            && py < self.y + 23
    }

    #[inline]
    fn max_btn_contains(&self, px: i32, py: i32) -> bool {
        self.is_visible()
            && px >= self.x + self.w - 82
            && px < self.x + self.w - 51
            && py >= self.y + 1
            && py < self.y + 23
    }

    #[inline]
    fn close_btn_contains(&self, px: i32, py: i32) -> bool {
        self.is_visible()
            && px >= self.x + self.w - 50
            && px < self.x + self.w - 8
            && py >= self.y + 1
            && py < self.y + 23
    }

    #[inline]
    fn titlebar_contains(&self, px: i32, py: i32) -> bool {
        if !self.is_visible()
            || self.min_btn_contains(px, py)
            || self.max_btn_contains(px, py)
            || self.close_btn_contains(px, py)
        {
            return false;
        }
        let top_pad = if self.maximized { 0 } else { 5 };
        let side_pad = if self.maximized { 0 } else { 6 };
        px >= self.x + side_pad
            && px < self.x + self.w - 116
            && py >= self.y + top_pad
            && py < self.y + TITLEBAR_H
    }

    /// Detect 8-way edge or corner resize handle around the Crystal Glass bezel (disabled when maximized).
    #[inline]
    fn resize_edges(&self, px: i32, py: i32) -> ResizeEdge {
        if !self.is_visible()
            || self.maximized
            || self.min_btn_contains(px, py)
            || self.max_btn_contains(px, py)
            || self.close_btn_contains(px, py)
        {
            return ResizeEdge::NONE;
        }
        let halo = 3;
        if px < self.x - halo
            || px >= self.x + self.w + halo
            || py < self.y - halo
            || py >= self.y + self.h + halo
        {
            return ResizeEdge::NONE;
        }
        const EDGE: i32 = 7;
        const CORNER: i32 = 16;

        // Dedicated bottom-right resize grip triangle
        if px >= self.x + self.w - CORNER && py >= self.y + self.h - CORNER {
            return ResizeEdge { left: false, right: true, top: false, bottom: true };
        }

        let on_left = px < self.x + EDGE;
        let on_right = px >= self.x + self.w - EDGE;
        let on_top = py < self.y + 5;
        let on_bottom = py >= self.y + self.h - EDGE;

        if !on_left && !on_right && !on_top && !on_bottom {
            return ResizeEdge::NONE;
        }

        let near_left = px < self.x + CORNER;
        let near_right = px >= self.x + self.w - CORNER;
        let near_top = py < self.y + CORNER;
        let near_bottom = py >= self.y + self.h - CORNER;

        ResizeEdge {
            left: on_left || ((on_top || on_bottom) && near_left),
            right: on_right || ((on_top || on_bottom) && near_right),
            top: on_top || ((on_left || on_right) && near_top),
            bottom: on_bottom || ((on_left || on_right) && near_bottom),
        }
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

    fn copy_text(&self) -> &str {
        if self.input_len > 0 {
            core::str::from_utf8(&self.input[..self.input_len]).unwrap_or("")
        } else if self.count > 0 {
            let last = self.count - 1;
            core::str::from_utf8(&self.lines[last][..self.lens[last]]).unwrap_or("")
        } else {
            ""
        }
    }

    fn cut_text(&mut self, out: &mut [u8]) -> usize {
        if self.input_len == 0 {
            return 0;
        }
        let n = self.input_len.min(out.len());
        out[..n].copy_from_slice(&self.input[..n]);
        self.input_len = 0;
        n
    }

    fn paste_text(&mut self, text: &str) -> bool {
        let mut added = false;
        for &b in text.as_bytes() {
            if b == b'\n' || b == b'\r' {
                break;
            }
            if self.input_len + 1 >= MAX_LINE {
                break;
            }
            if (0x20..=0x7E).contains(&b) {
                self.input[self.input_len] = b;
                self.input_len += 1;
                added = true;
            }
        }
        added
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
    caps: CpuCaps,
    net: NetInfo,
    wifi: WifiInfo,
    bt: BtInfo,
    power: PowerInfo,
    session: SessionInfo,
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
        if let Ok(c) = sys::hardware_caps() {
            self.caps = c;
        }
        if let Ok(n) = sys::net_info() {
            self.net = n;
        }
        if let Ok(w) = sys::wifi_status() {
            self.wifi = w;
        }
        if let Ok(b) = sys::bt_status() {
            self.bt = b;
        }
        if let Ok(p) = sys::power_info() {
            self.power = p;
        }
        if let Ok(sess) = sys::user_session() {
            self.session = sess;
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
static mut PAINT_APP: PaintApp = PaintApp::new();
static mut SECURITY_APP: SecurityApp = SecurityApp::new();
static mut CALENDAR_APP: CalendarApp = CalendarApp::new();
static mut CONVERTER_APP: ConverterApp = ConverterApp::new();
static mut BROWSER_APP: BrowserApp = BrowserApp::new();
static mut OFFICE_APP: OfficeApp = OfficeApp::new();
static mut STORE_APP: StoreApp = StoreApp::new();
static mut UPDATER_APP: UpdaterApp = UpdaterApp::new();
static mut INSTALLER_APP: InstallerApp = InstallerApp::new();
static mut LOGIN_OVERLAY: LoginOverlay = LoginOverlay::new();
static mut RUN_DIALOG: RunDialog = RunDialog::new();
static mut CLIPBOARD: ClipboardManager = ClipboardManager::new();
static mut WIRELESS_UI: WirelessUiState = WirelessUiState::new();
static mut SCREENSAVER: ScreensaverEngine = ScreensaverEngine::empty();

#[inline]
fn screensaver() -> &'static mut ScreensaverEngine {
    unsafe { &mut *core::ptr::addr_of_mut!(SCREENSAVER) }
}

#[inline]
fn wireless_ui() -> &'static mut WirelessUiState {
    unsafe { &mut *core::ptr::addr_of_mut!(WIRELESS_UI) }
}

#[inline]
fn clipboard_mgr() -> &'static mut ClipboardManager {
    unsafe { &mut *core::ptr::addr_of_mut!(CLIPBOARD) }
}

#[inline]
fn browser_app() -> &'static mut BrowserApp {
    unsafe { &mut *core::ptr::addr_of_mut!(BROWSER_APP) }
}

#[inline]
fn office_app() -> &'static mut OfficeApp {
    unsafe { &mut *core::ptr::addr_of_mut!(OFFICE_APP) }
}

#[inline]
fn store_app() -> &'static mut StoreApp {
    unsafe { &mut *core::ptr::addr_of_mut!(STORE_APP) }
}

#[inline]
fn updater_app() -> &'static mut UpdaterApp {
    unsafe { &mut *core::ptr::addr_of_mut!(UPDATER_APP) }
}

#[inline]
fn installer_app() -> &'static mut InstallerApp {
    unsafe { &mut *core::ptr::addr_of_mut!(INSTALLER_APP) }
}

#[inline]
fn login_overlay() -> &'static mut LoginOverlay {
    unsafe { &mut *core::ptr::addr_of_mut!(LOGIN_OVERLAY) }
}

#[inline]
fn run_dialog() -> &'static mut RunDialog {
    unsafe { &mut *core::ptr::addr_of_mut!(RUN_DIALOG) }
}

#[inline]
fn files_app() -> &'static mut FilesApp {
    unsafe { &mut *core::ptr::addr_of_mut!(FILES_APP) }
}

#[inline]
fn paint_app() -> &'static mut PaintApp {
    unsafe { &mut *core::ptr::addr_of_mut!(PAINT_APP) }
}

#[inline]
fn security_app() -> &'static mut SecurityApp {
    unsafe { &mut *core::ptr::addr_of_mut!(SECURITY_APP) }
}

#[inline]
fn calendar_app() -> &'static mut CalendarApp {
    unsafe { &mut *core::ptr::addr_of_mut!(CALENDAR_APP) }
}

#[inline]
fn converter_app() -> &'static mut ConverterApp {
    unsafe { &mut *core::ptr::addr_of_mut!(CONVERTER_APP) }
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
    caps: CpuCaps {
        features: zirvos_abi::CpuFeatFlags::SSE2,
        xcr0: 0,
        simd_tier: 0,
        xsave_active: 0,
        crc32_hw_active: 0,
        erms_active: 0,
        cache_line_bytes: 64,
        edid_max_hz: 60,
        edid_width_mm: 344,
        edid_height_mm: 194,
        edid_present: 0,
        wifi_present: 0,
        bt_present: 0,
        nvme_count: 0,
        touchpad_kind: 0,
        _pad0: 0,
        pointer_speed_pct: 100,
        l1d_kb: 32,
        l2_kb: 256,
        l3_kb: 2048,
        cpu_tier_name: [0; 32],
        gpu_tier_name: [0; 32],
        monitor_name: [0; 32],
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
    wifi: WifiInfo {
        present: 0,
        firmware_loaded: 0,
        associated: 0,
        signal_pct: 0,
        vendor_id: 0,
        device_id: 0,
        channel: 0,
        security: 0,
        radio_enabled: 0,
        bt_coex_active: 0,
        mac: [0; 6],
        dma_ready: 0,
        efuse_mac_ok: 0,
        chip_name: [0; 32],
        ssid: [0; 32],
        status_note: [0; 48],
    },
    bt: BtInfo {
        present: 0,
        powered: 0,
        hci_version: 0,
        paired_count: 0,
        vendor_id: 0,
        product_id: 0,
        bd_addr: [0; 6],
        scanning: 0,
        fw_loaded: 0,
        controller_name: [0; 32],
    },
    power: PowerInfo {
        form_factor: 1,
        acpi_rev: 0,
        pm_profile: 0,
        ec_present: 0,
        battery_present: 0,
        ac_online: 1,
        charging: 0,
        discharging: 0,
        critical_low: 0,
        percent: 100,
        s5_ready: 0,
        _pad: 0,
        voltage_mv: 0,
        rate_mw: 0,
        estimated_mins: 0,
        chassis_type: 0,
        remaining_mwh: 0,
        full_mwh: 0,
        design_mwh: 0,
        chassis_label: [0; 24],
        battery_model: [0; 24],
    },
    session: SessionInfo {
        uid: 0,
        role: 2,
        admin_elevated: 0,
        locked: 0,
        user_count: 3,
        elevation_remaining_secs: 0,
        pointer_speed_pct: 100,
        _pad: 0,
        username: [0; 24],
        display_name: [0; 32],
        home_path: [0; 40],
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
/// `(window_idx, icon, label, subtitle, category [0=Work, 1=System, 2=Create & Play], accent)`.
const DESKTOP_APPS: [(usize, IconId, &str, &str, u8, u32); NUM_APPS] = [
    (12, IconId::Network, "ZirvWeb", "HTML5/CSS/JS browser", 0, 0x2563EB),
    (13, IconId::Notes, "ZirvOffice", "Write, Sheets & Slides", 0, 0x059669),
    (2, IconId::Storage, "Files", "Browse & back up files", 0, 0x1D4ED8),
    (14, IconId::Launcher, "App Store", "GitHub .zapp packages", 1, 0x7C3AED),
    (16, IconId::Storage, "Install OS", "Install ZirvOS to disk", 1, 0x047857),
    (15, IconId::Reboot, "Updates", "OTA & live RAM updates", 1, 0x0284C7),
    (3, IconId::Display, "Settings", "Theme, display, audio", 1, 0x1D4ED8),
    (0, IconId::Terminal, "Terminal", "Command line shell", 1, 0x334155),
    (4, IconId::Notes, "Notes", "Documents & memos", 0, 0xB45309),
    (5, IconId::Calculator, "Calculator", "Finance & math", 0, 0x0F766E),
    (1, IconId::SysMon, "Task Manager", "Apps & performance", 1, 0x047857),
    (9, IconId::Hardware, "Security", "Device safety & privacy", 1, 0x059669),
    (7, IconId::Games, "Games", "8 built-in titles", 2, 0x475569),
    (8, IconId::Display, "Paint Studio", "Pixel sketch canvas", 2, 0xEC4899),
    (6, IconId::Clock, "Clock", "World time & timer", 0, 0x334155),
    (10, IconId::Clock, "Calendar", "Date & schedule", 0, 0x4F46E5),
    (11, IconId::Calculator, "Converter", "Data, temp & bases", 0, 0x0891B2),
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
        8 => "Paint",
        9 => "Security",
        10 => "Calendar",
        11 => "Converter",
        12 => "ZirvWeb",
        13 => "ZirvOffice",
        14 => "App Store",
        15 => "Updates",
        16 => "Installer",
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
    wallpaper_idx: usize,
    font_style: FontStyle,
    cursor_theme: CursorTheme,
    pointer_speed_pct: u16,
    style: UiStyleSpec,
    start_open: bool,
    start_cat: usize, // 0 = All, 1 = Work, 2 = System, 3 = Create & Play
    start_search: [u8; 32],
    start_search_len: usize,
    audio_flyout: bool,
    ctx_menu: ContextMenu,
    start_anim: PopupAnim,
    audio_anim: PopupAnim,
    ctx_anim: PopupAnim,
    win_anim: [WinAnim; NUM_APPS],
    toast: ToastPopup,
    drag: DragState,
    prev_buttons: u8,
    hover: HoverTarget,
    kbd_start_idx: Option<usize>,
    kbd_desktop_idx: Option<usize>,
    kbd_widget: [Option<WidgetId>; NUM_APPS],
    last_title_click_ns: u64,
    last_title_click_win: usize,
    is_installed: bool,
    mouse: MouseState,
}

// ---- Shell layout metrics ----
const START_ORB_CX: i32 = 31;
const START_ORB_R: i32 = 22;
const TB_TAB_X0: i32 = 66;
const TB_TAB_W: i32 = 136;
const TB_TAB_STRIDE: i32 = 142;
const TB_TRAY_W: i32 = 368;
const ICON_W: i32 = 112;
const ICON_H: i32 = 80;
const ICON_COL_W: i32 = 122;
const ICON_ROW_H: i32 = 92;
const ICON_X0: i32 = 20;
const ICON_Y0: i32 = 24;
const START_W: i32 = 696;
const START_H: i32 = 524;
const START_SIDEBAR_W: i32 = 158;
const START_ROW_H: i32 = 52;
const FLYOUT_W: i32 = 304;
const FLYOUT_H: i32 = 176;
const TOAST_W: i32 = 296;
const TOAST_H: i32 = 44;
const LAYOUT_KEY: &str = "desktop.layout.v3";
const TASKBAR_KEY: &str = "taskbar.cfg.v3";
const APPEARANCE_KEY: &str = "appearance.cfg.v2";

fn wallpaper_toast(idx: usize) -> &'static str {
    match idx % WALLPAPER_PRESETS.len() {
        0 => "Wallpaper: Crystal Prism",
        1 => "Wallpaper: Pine Forest",
        2 => "Wallpaper: River Valley",
        3 => "Wallpaper: Lush Meadow",
        4 => "Wallpaper: Alpine Lake",
        5 => "Wallpaper: Aurora Veil",
        6 => "Wallpaper: Sunset Horizon",
        7 => "Wallpaper: Amethyst Silk",
        _ => "Wallpaper: Obsidian Wave",
    }
}
const START_CATS: [&str; 4] = ["All apps", "Work", "System", "Create & Play"];
const START_QUICK: [(&str, SettingsTab); 3] = [
    ("Wi-Fi", SettingsTab::Wifi),
    ("Bluetooth", SettingsTab::Bluetooth),
    ("Personalize", SettingsTab::Personalize),
];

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

fn audio_toggle_mute(tel: &mut CachedTelemetry) {
    let _ = sys::audio_set_mute(tel.audio.muted == 0);
    refresh_audio(tel);
}

fn audio_test_chime(tel: &mut CachedTelemetry) {
    let _ = sys::audio_play_chime();
    refresh_audio(tel);
}

/// Crisp anti-aliased 20x18 speaker glyph (smooth rounded body, AA diagonals & wave bars).
fn draw_speaker_glyph(comp: &mut FluxCompositor, x: i32, y: i32, rgb: u32, muted: bool, level: u8) {
    let mut col = rgb;
    if comp.is_transparent() {
        let bg_luma = comp.sample_scene_luma(x, y, 20, 18);
        let r = (rgb >> 16) & 0xFF;
        let g = (rgb >> 8) & 0xFF;
        let b = rgb & 0xFF;
        let fg_luma = (r * 77 + g * 150 + b * 29) >> 8;
        if fg_luma.abs_diff(bg_luma) < 88 {
            col = if bg_luma < 132 { 0xF1F5F9 } else { 0x0F172A };
        }
    }
    comp.fill_rounded_rect_r(x + 1, y + 6, 5, 6, 2, col, 245);
    for i in 0..5 {
        comp.fill_rect_alpha(x + 5 + i, y + 6 - i, 1, 6 + i * 2, col, 245);
    }
    comp.draw_line_aa(x + 5, y + 6, x + 9, y + 2, col);
    comp.draw_line_aa(x + 5, y + 11, x + 9, y + 15, col);
    if muted {
        comp.draw_line_aa(x + 12, y + 6, x + 18, y + 12, col);
        comp.draw_line_aa(x + 18, y + 6, x + 12, y + 12, col);
    } else {
        if level > 0 {
            comp.fill_rounded_rect_r(x + 12, y + 7, 2, 4, 1, col, 240);
        }
        if level > 33 {
            comp.fill_rounded_rect_r(x + 15, y + 5, 2, 8, 1, col, 240);
        }
        if level > 66 {
            comp.fill_rounded_rect_r(x + 18, y + 3, 2, 12, 1, col, 240);
        }
    }
}

/// Crisp anti-aliased battery / AC power glyph for the Taskbar Tray.
/// On laptops with battery, renders shell + dynamic fill + charging bolt + pulsing RED low-battery
/// warning light (`<= 15%` unplugged). On Desktop PCs, renders a calm AC plug/power indicator.
fn draw_battery_glyph(comp: &mut FluxCompositor, x: i32, y: i32, p: &PowerInfo, pulse_on: bool, fg: u32) {
    let is_laptop = p.form_factor == 2 || p.battery_present != 0;
    if !is_laptop {
        // Sleek AC plug / Desktop power icon (16x14)
        comp.fill_rounded_rect_r(x + 2, y + 4, 10, 8, 3, fg, 235);
        comp.fill_rect_alpha(x + 4, y + 1, 2, 4, fg, 235);
        comp.fill_rect_alpha(x + 8, y + 1, 2, 4, fg, 235);
        comp.fill_rect_alpha(x + 6, y + 12, 2, 3, fg, 220);
        return;
    }

    // Battery body (22x12) + positive terminal nub (2x6)
    let bx = x;
    let by = y + 2;
    let bw = 22;
    let bh = 12;
    let fill_col = if p.critical_low != 0 {
        0xEF4444
    } else if p.charging != 0 {
        0x10B981
    } else if p.percent <= 25 {
        0xF59E0B
    } else {
        fg
    };
    let rim_col = if p.critical_low != 0 { 0xEF4444 } else { fg };
    comp.stroke_rounded_rect_r(bx, by, bw, bh, 3, rim_col, 235);
    comp.fill_rounded_rect_r(bx + bw, by + 3, 2, 6, 1, rim_col, 235);

    let max_fw = bw - 4;
    let fw = ((max_fw as u32 * p.percent.min(100) as u32 + 50) / 100).max(if p.percent > 0 { 2 } else { 0 }) as i32;
    if fw > 0 {
        comp.fill_rounded_rect_r(bx + 2, by + 2, fw.min(max_fw), bh - 4, 2, fill_col, 245);
    }

    // Charging bolt highlight
    if p.charging != 0 {
        comp.draw_line_aa(bx + 11, by + 1, bx + 8, by + 6, 0xFFFFFF);
        comp.draw_line_aa(bx + 8, by + 6, bx + 13, by + 6, 0xFFFFFF);
        comp.draw_line_aa(bx + 13, by + 6, bx + 10, by + 11, 0xFFFFFF);
    }

    // Pulsing vivid RED Low-Battery Warning Light!
    if p.critical_low != 0 {
        let led_x = bx + bw - 2;
        let led_y = by - 2;
        if pulse_on {
            comp.fill_circle_aa(led_x, led_y, 6, 0xEF4444, 110);
            comp.fill_circle_aa(led_x, led_y, 3, 0xFF2E2E, 255);
            comp.fill_circle_aa(led_x - 1, led_y - 1, 1, 0xFFFFFF, 220);
        } else {
            comp.fill_circle_aa(led_x, led_y, 3, 0x991B1B, 225);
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
    if comp.is_metro() {
        if lifted {
            comp.fill_rounded_rect_r(ix + 3, iy + 5, ICON_W, ICON_H, 10, 0x000000, 64);
        }
        if hovered || lifted {
            let hover_bg = if pal.is_light { 0xFFFFFF } else { 0x1E2534 };
            let ha = if comp.has_translucency() {
                if lifted { 215 } else { 155 }
            } else {
                230
            };
            comp.fill_rounded_rect_r(ix, iy, ICON_W, ICON_H, 10, hover_bg, ha);
            comp.stroke_rounded_rect_r(ix, iy, ICON_W, ICON_H, 10, if lifted { pal.accent } else { col }, 220);
        }
        // Smooth AA rounded Modern Metro icon tile with luminous top edge & pure white glyph!
        let tile_col = if hovered || lifted {
            zirv_flux::blend_rgb_fast(col, 0xFFFFFF, 22)
        } else {
            col
        };
        let tx0 = ix + (ICON_W - 44) / 2;
        comp.fill_rounded_rect_r(tx0, iy + 10, 44, 42, 10, 0x050A14, 52);
        comp.fill_rounded_rect_r(tx0, iy + 8, 44, 42, 10, tile_col, 245);
        comp.fill_rect_alpha(tx0 + 8, iy + 9, 28, 1, 0xFFFFFF, 90);
        comp.draw_icon_28(icon, tx0 + 8, iy + 15, 0xFFFFFF);
        let lw = font_ui_15().measure_str(label);
        let tx = ix + (ICON_W - lw) / 2;
        comp.draw_ui_fixed(tx.max(ix + 2), iy + 55, ix + ICON_W - 2, label, pal.text_primary);
        return;
    }
    if lifted {
        comp.fill_rounded_rect(ix + 3, iy + 6, ICON_W, ICON_H, 0x000000, 60);
    }
    if hovered || lifted {
        if comp.is_transparent() {
            comp.fill_rounded_rect_r(ix, iy, ICON_W, ICON_H, 8, 0x050A14, 26);
            comp.fill_rounded_rect_r(ix + 2, iy + 1, ICON_W - 4, 16, 6, 0xFFFFFF, 28);
            comp.fill_rect_alpha(ix + 8, iy + 1, ICON_W - 16, 1, 0xFFFFFF, 145);
            comp.stroke_rounded_rect_r(ix, iy, ICON_W, ICON_H, 8, if lifted { pal.accent } else { 0xFFFFFF }, 175);
        } else {
            comp.fill_rounded_rect_r(ix, iy, ICON_W, ICON_H, 8, pal.tile_base, 220);
            comp.stroke_rounded_rect_r(ix, iy, ICON_W, ICON_H, 8, if lifted { pal.accent } else { pal.divider }, 190);
        }
    }
    let icon_col = if pal.is_light { col } else { zirv_flux::blend_rgb_fast(col, 0xE2E8F0, 100) };
    let tx0 = ix + (ICON_W - 44) / 2;
    if comp.is_transparent() {
        // Pure clear crystal jewel icon badge (smooth rounded corners, zero opaque white square!)
        comp.fill_rounded_rect_r(
            tx0,
            iy + 8,
            44,
            42,
            10,
            0x050A14,
            if pal.is_light { 34 } else { 68 },
        );
        comp.fill_rounded_rect_r(tx0 + 2, iy + 9, 40, 15, 7, 0xFFFFFF, if hovered || lifted { 42 } else { 26 });
        comp.fill_rect_alpha(tx0 + 9, iy + 9, 26, 1, 0xFFFFFF, if hovered || lifted { 165 } else { 118 });
        comp.stroke_rounded_rect_r(
            tx0,
            iy + 8,
            44,
            42,
            10,
            if hovered || lifted { icon_col } else { 0xFFFFFF },
            if hovered || lifted { 205 } else { 115 },
        );
    } else {
        let badge_bg = if pal.is_light { 0xFFFFFF } else { 0x1A2130 };
        comp.fill_rounded_rect_r(tx0, iy + 8, 44, 42, 10, badge_bg, 235);
        comp.stroke_rounded_rect_r(tx0, iy + 8, 44, 42, 10, if hovered || lifted { icon_col } else { pal.divider }, 165);
    }
    comp.draw_icon_28(icon, tx0 + 8, iy + 15, icon_col);
    let lw = font_ui_15().measure_str(label);
    let tx = ix + (ICON_W - lw) / 2;
    comp.draw_ui_fixed(tx.max(ix + 2), iy + 55, ix + ICON_W - 2, label, pal.text_primary);
}

impl Desktop {
    fn new(sw: i32, sh: i32) -> Self {
        let term_w = (sw - 640).clamp(560, 800);
        let term_h = (sh - 240).clamp(390, 520);
        let games_w = 740.min(sw - 120);
        let games_h = 544.min(sh - TASKBAR_H - 48);
        let games_x = ((sw - games_w) / 2).max(120);
        let games_y = ((sh - TASKBAR_H - games_h) / 2).max(32);
        let set_w = 880.min(sw - 64);
        let set_h = 692.min(sh - TASKBAR_H - 24);
        let set_x = ((sw - set_w) / 2).max(120);
        let set_y = ((sh - TASKBAR_H - set_h) / 2).max(20);
        let tm_w = 620.min(sw - 120);
        let tm_h = 480.min(sh - TASKBAR_H - 48);

        let mut inst_probe = [0u8; 8];
        let is_installed = sys::fs_read("/mnt/zirvos/zirvos-installed.txt", &mut inst_probe).is_ok();

        let mut icon_grid = [(0i32, 0i32); NUM_APPS];
        let mut vis_idx = 0usize;
        for s in 0..NUM_APPS {
            if is_installed && DESKTOP_APPS[s].0 == 16 {
                icon_grid[s] = (99, 99);
            } else {
                icon_grid[s] = Self::default_cell(vis_idx);
                vis_idx += 1;
            }
        }
        let mut taskbar_order = [0usize; NUM_APPS];
        for (i, o) in taskbar_order.iter_mut().enumerate() {
            *o = i;
        }

        Self {
            windows: [
                Window::new(AppKind::Terminal, IconId::Terminal, "Terminal", 180, 72, term_w, term_h, 400, 260, 0x334155),
                Window::new(AppKind::Activity, IconId::SysMon, "Task Manager", 220, 70, tm_w, tm_h, 480, 360, 0x047857),
                Window::new(AppKind::Files, IconId::Storage, "Files", 140, 64, 880.min(sw - 100), 500.min(sh - TASKBAR_H - 48), 640, 380, 0x1D4ED8),
                Window::new(AppKind::Settings, IconId::Display, "Settings", set_x, set_y, set_w, set_h, 660, 510, 0x1D4ED8),
                Window::new(AppKind::Notes, IconId::Notes, "Notes", 240, 110, 456, 396, 340, 280, 0xB45309),
                Window::new(AppKind::Calculator, IconId::Calculator, "Calculator", 280, 110, 316, 444, 260, 360, 0x0F766E),
                Window::new(AppKind::Clock, IconId::Clock, "Clock & Stopwatch", ((sw - 380) / 2).max(200), 200, 380, 356, 320, 300, 0x334155),
                Window::new(AppKind::Games, IconId::Games, "Games", games_x, games_y, games_w, games_h, 620, 440, 0x475569),
                Window::new(AppKind::Paint, IconId::Display, "Paint Studio", ((sw - 540) / 2 - 90).max(150), 66, 540, 428, 420, 340, 0xEC4899),
                Window::new(AppKind::Security, IconId::Hardware, "Security", ((sw - 640) / 2).max(140), 72, 640.min(sw - 120), 468.min(sh - TASKBAR_H - 48), 500, 380, 0x059669),
                Window::new(AppKind::Calendar, IconId::Clock, "Calendar", ((sw - 432) / 2 + 110).max(180), 94, 432, 428, 360, 340, 0x4F46E5),
                Window::new(AppKind::Converter, IconId::Calculator, "Unit Converter", ((sw - 476) / 2 + 40).max(180), 136, 476, 342, 380, 290, 0x0891B2),
                Window::new(AppKind::Browser, IconId::Network, "ZirvWeb Browser", ((sw - 780) / 2).max(90), 54, 780.min(sw - 100), 530.min(sh - TASKBAR_H - 40), 560, 400, 0x2563EB),
                Window::new(AppKind::Office, IconId::Notes, "ZirvOffice Suite", ((sw - 760) / 2).max(100), 60, 760.min(sw - 100), 520.min(sh - TASKBAR_H - 44), 560, 400, 0x059669),
                Window::new(AppKind::Store, IconId::Launcher, "ZirvOS App Store", ((sw - 868) / 2).max(80), 44, 868.min(sw - 90), 568.min(sh - TASKBAR_H - 36), 660, 440, 0x7C3AED),
                Window::new(AppKind::Updater, IconId::Reboot, "System Updates", ((sw - 690) / 2).max(110), 64, 690.min(sw - 110), 494.min(sh - TASKBAR_H - 44), 540, 420, 0x0284C7),
                Window::new(AppKind::Installer, IconId::Storage, "Install ZirvOS", ((sw - 660) / 2).max(130), 76, 660.min(sw - 120), 480.min(sh - TASKBAR_H - 50), 520, 380, 0x047857),
            ],
            z_order: [0, 1, 2, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14, 15, 16, 3, 7],
            icon_grid,
            pinned_apps: [false; NUM_APPS],
            taskbar_order,
            focused: 7,
            settings_tab: SettingsTab::Personalize,
            theme_mode: ThemeMode::Light,
            accent_idx: 0,
            wallpaper_idx: 1,
            font_style: FontStyle::UiSans,
            cursor_theme: CursorTheme::CrystalLight,
            pointer_speed_pct: 100,
            style: UiStyleSpec::default_metro(),
            start_open: false,
            start_cat: 0,
            start_search: [0; 32],
            start_search_len: 0,
            audio_flyout: false,
            ctx_menu: ContextMenu::closed(),
            start_anim: PopupAnim::hidden(),
            audio_anim: PopupAnim::hidden(),
            ctx_anim: PopupAnim::hidden(),
            win_anim: [WinAnim::idle(); NUM_APPS],
            toast: ToastPopup::hidden(),
            drag: DragState::None,
            prev_buttons: 0,
            hover: HoverTarget::None,
            kbd_start_idx: None,
            kbd_desktop_idx: None,
            kbd_widget: [None; NUM_APPS],
            last_title_click_ns: 0,
            last_title_click_win: usize::MAX,
            is_installed,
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
        let work_h = (sh - TASKBAR_H).max(260);
        let max_y = (work_h - TITLEBAR_H).max(0);
        for w in &mut self.windows {
            if w.maximized {
                w.x = 0;
                w.y = 0;
                w.w = sw;
                w.h = work_h;
            } else {
                w.w = w.w.clamp(w.min_w.min(sw), (sw - 24).max(300));
                w.h = w.h.clamp(w.min_h.min(work_h), (work_h - 24).max(260));
                w.x = w.x.clamp(0, (sw - w.w).max(0));
                w.y = w.y.clamp(0, max_y);
            }
        }
        self.mouse.x = self.mouse.x.clamp(0, (sw - 1).max(0));
        self.mouse.y = self.mouse.y.clamp(0, (sh - 1).max(0));
        self.ctx_menu.open = false;
        self.ctx_anim.snap_closed();
    }

    fn toggle_maximize(&mut self, win_idx: usize, sw: i32, sh: i32) {
        let work_h = (sh - TASKBAR_H).max(260);
        let w = &mut self.windows[win_idx];
        if !w.open {
            return;
        }
        if w.maximized {
            w.maximized = false;
            w.w = w.restore_w.clamp(w.min_w.min(sw), sw);
            w.h = w.restore_h.clamp(w.min_h.min(work_h), work_h);
            w.x = w.restore_x.clamp(0, (sw - w.w).max(0));
            w.y = w.restore_y.clamp(0, (work_h - w.h).max(0));
        } else {
            w.restore_x = w.x;
            w.restore_y = w.y;
            w.restore_w = w.w;
            w.restore_h = w.h;
            w.maximized = true;
            w.x = 0;
            w.y = 0;
            w.w = sw;
            w.h = work_h;
        }
    }

    #[inline]
    fn cursor_shape(&self) -> CursorShape {
        match self.drag {
            DragState::ResizeWindow { edges, .. } => edges.cursor_shape(),
            DragState::None => match self.hover {
                HoverTarget::WinResize(_, edges) => edges.cursor_shape(),
                _ => CursorShape::Arrow,
            },
            _ => CursorShape::Arrow,
        }
    }

    // ------------------------------------------------------------------
    // Window & Popup Animations
    // ------------------------------------------------------------------

    fn set_start_open(&mut self, open: bool) {
        let now = sys::clock_monotonic();
        let dur = self.style.anim_popup_ms * 1_000_000;
        self.start_open = open;
        self.start_search_len = 0;
        if open {
            self.kbd_start_idx = Some(0);
            self.start_anim.start_open(now, dur);
        } else {
            self.kbd_start_idx = None;
            self.start_anim.start_close(now, (dur * 3) / 4);
        }
    }

    fn start_focus_count(&self) -> usize {
        let (_, n) = self.start_filtered();
        n.min(12) + START_CATS.len() + START_QUICK.len() + 3
    }

    fn start_focus_target(&self) -> Option<HoverTarget> {
        if !self.start_open {
            return None;
        }
        let idx = self.kbd_start_idx?;
        let (_, raw_n) = self.start_filtered();
        let n = raw_n.min(12);
        if idx < n {
            Some(HoverTarget::StartApp(idx))
        } else if idx < n + START_CATS.len() {
            Some(HoverTarget::StartCat(idx - n))
        } else if idx < n + START_CATS.len() + START_QUICK.len() {
            Some(HoverTarget::StartQuick(idx - n - START_CATS.len()))
        } else if idx == n + START_CATS.len() + START_QUICK.len() {
            Some(HoverTarget::StartLock)
        } else if idx == n + START_CATS.len() + START_QUICK.len() + 1 {
            Some(HoverTarget::StartReboot)
        } else {
            Some(HoverTarget::StartShutdown)
        }
    }

    fn step_start_focus(&mut self, delta: i32) {
        let total = self.start_focus_count();
        if total == 0 {
            self.kbd_start_idx = None;
            return;
        }
        let cur = self.kbd_start_idx.unwrap_or(0) as i32;
        let next = (cur + delta).rem_euclid(total as i32) as usize;
        self.kbd_start_idx = Some(next);
    }

    fn step_desktop_focus(&mut self, delta: i32, sh: i32) {
        let mut visible = [0usize; NUM_APPS];
        let mut cnt = 0usize;
        for slot in 0..NUM_APPS {
            if self.icon_visible(slot, sh) {
                visible[cnt] = slot;
                cnt += 1;
            }
        }
        if cnt == 0 {
            self.kbd_desktop_idx = None;
            return;
        }
        let next_pos = match self.kbd_desktop_idx {
            None => {
                if delta >= 0 { 0 } else { cnt - 1 }
            }
            Some(cur_slot) => {
                let pos = visible[..cnt].iter().position(|&s| s == cur_slot).unwrap_or(0) as i32;
                (pos + delta).rem_euclid(cnt as i32) as usize
            }
        };
        self.kbd_desktop_idx = Some(visible[next_pos]);
    }

    fn set_audio_flyout(&mut self, open: bool) {
        let now = sys::clock_monotonic();
        let dur = self.style.anim_popup_ms * 1_000_000;
        self.audio_flyout = open;
        if open {
            self.audio_anim.start_open(now, dur);
        } else {
            self.audio_anim.start_close(now, (dur * 3) / 4);
        }
    }

    fn close_ctx_menu(&mut self) {
        if self.ctx_menu.open {
            self.ctx_menu.open = false;
            self.ctx_anim.start_close(sys::clock_monotonic(), 95_000_000);
        }
    }

    fn show_toast(&mut self, text: &'static str, accent: u32) {
        self.toast.show(sys::clock_monotonic(), text, accent);
    }

    fn tone_color(&self, tone: Tone) -> u32 {
        let pal = ThemePalette::build_with_style(self.theme_mode, self.accent_idx, &self.style);
        match tone {
            Tone::Positive => pal.positive,
            Tone::Caution => pal.caution,
            Tone::Danger => pal.danger,
            Tone::Info => pal.info,
            _ => pal.accent,
        }
    }

    fn apply_app_effect(&mut self, eff: AppEffect, sw: i32, sh: i32) -> DirtyRect {
        match eff {
            AppEffect::None | AppEffect::Redraw => DirtyRect::EMPTY,
            AppEffect::FullRepaint => DirtyRect::full(sw, sh),
            AppEffect::Toast(msg, tone) => {
                let col = self.tone_color(tone);
                self.show_toast(msg, col);
                self.toast_dirty_rect(sw, sh)
            }
        }
    }

    fn reload_theme_file(&mut self, apply_defaults: bool) {
        let loaded = zirv_sdk::load_system_style();
        self.style = loaded;
        if apply_defaults {
            self.theme_mode = loaded.default_mode;
            self.accent_idx = loaded.default_accent % ACCENT_PRESETS.len();
            self.wallpaper_idx = loaded.default_wallpaper % WALLPAPER_PRESETS.len();
            self.font_style = loaded.default_font;
            self.cursor_theme = loaded.default_cursor;
        }
    }

    fn settings_data<'a>(&self, net_ui: &'a NetUiApp, tel: &'a CachedTelemetry) -> SettingsViewData<'a> {
        let sv = screensaver();
        SettingsViewData {
            tab: self.settings_tab,
            theme_mode: self.theme_mode,
            accent_idx: self.accent_idx,
            wallpaper_idx: self.wallpaper_idx,
            font_style: self.font_style,
            cursor_theme: self.cursor_theme,
            pointer_speed_pct: self.pointer_speed_pct,
            saver_mode: sv.mode as u8,
            saver_delay_sec: sv.saver_delay_sec,
            blank_delay_sec: sv.blank_delay_sec,
            style: self.style,
            sys: &tel.sys,
            gpu: &tel.gpu,
            caps: &tel.caps,
            audio: &tel.audio,
            net: &tel.net,
            wifi: &tel.wifi,
            bt: &tel.bt,
            power: &tel.power,
            session: &tel.session,
            net_ui,
            wireless: wireless_ui(),
            modes: &tel.modes,
            mode_count: tel.mode_count,
            disks: &tel.disks,
            disk_count: tel.disk_count,
            devices: &tel.devices,
            device_count: tel.device_count,
            is_installed: self.is_installed,
        }
    }

    fn toast_rect(&self, sw: i32, sh: i32) -> DirtyRect {
        DirtyRect::new(sw - TOAST_W - 14, sh - TASKBAR_H - TOAST_H - 14, TOAST_W, TOAST_H)
    }

    /// Tight damage rectangle for toast slide-in/out strictly clamped above the Taskbar
    /// so toast animations NEVER force full-width taskbar recompositing!
    fn toast_dirty_rect(&self, sw: i32, sh: i32) -> DirtyRect {
        let tr = self.toast_rect(sw, sh);
        let y0 = (tr.y0 - 8).max(0);
        let y1 = (sh - TASKBAR_H).max(y0);
        DirtyRect::new((tr.x0 - 10).max(0), y0, tr.width() + 20, y1 - y0)
    }

    fn has_active_animations(&self, now: u64) -> bool {
        self.start_anim.active
            || self.audio_anim.active
            || self.ctx_anim.active
            || self.toast.is_animating(now)
            || self.win_anim.iter().any(|a| a.is_active())
    }

    fn tick_animations(&mut self, now: u64, sw: i32, sh: i32) -> DirtyRect {
        let mut d = DirtyRect::EMPTY;
        if self.start_anim.tick(now) {
            d = d.union(self.start_menu_rect(sh).expand(28));
        }
        if self.audio_anim.tick(now) {
            d = d.union(self.audio_flyout_rect(sw, sh).expand(24));
        }
        if self.ctx_anim.tick(now) {
            d = d.union(self.ctx_menu.rect().expand(12));
        }
        if self.toast.tick(now) {
            d = d.union(self.toast_dirty_rect(sw, sh));
        }
        for i in 0..NUM_APPS {
            if self.win_anim[i].tick(now) {
                d = d.union(self.windows[i].bounds_with_shadow().expand(26));
            }
        }
        d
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
        let was_visible = self.windows[win_idx].is_visible();
        self.windows[win_idx].open = true;
        self.windows[win_idx].minimized = false;
        self.focused = win_idx;
        if let Some(pos) = self.z_order.iter().position(|&i| i == win_idx) {
            for k in pos..(NUM_APPS - 1) {
                self.z_order[k] = self.z_order[k + 1];
            }
            self.z_order[NUM_APPS - 1] = win_idx;
        }
        if !was_visible {
            let dur = self.style.anim_window_ms * 1_000_000;
            self.win_anim[win_idx].start_open(sys::clock_monotonic(), dur);
            if win_idx == 9 {
                security_app().refresh();
            } else if win_idx == 16 {
                installer_app().refresh();
            }
        }
    }

    fn minimize_window(&mut self, win_idx: usize) {
        if self.windows[win_idx].is_visible() {
            let dur = self.style.anim_window_ms * 1_000_000;
            self.windows[win_idx].minimized = true;
            self.win_anim[win_idx].start_exit(sys::clock_monotonic(), dur, WinAnimKind::Minimize);
        }
        if self.focused == win_idx {
            self.refocus();
        }
    }

    fn close_window(&mut self, win_idx: usize, games: &mut GamesSuite) {
        let was_visible = self.windows[win_idx].is_visible();
        self.windows[win_idx].open = false;
        self.windows[win_idx].minimized = false;
        if was_visible {
            let dur = self.style.anim_window_ms * 1_000_000;
            self.win_anim[win_idx].start_exit(sys::clock_monotonic(), dur, WinAnimKind::Close);
        }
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
        if self.is_installed && DESKTOP_APPS[slot].0 == 16 {
            return false;
        }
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
        let mut vis = 0usize;
        for s in 0..NUM_APPS {
            if self.is_installed && DESKTOP_APPS[s].0 == 16 {
                self.icon_grid[s] = (99, 99);
            } else {
                self.icon_grid[s] = Self::default_cell(vis);
                vis += 1;
            }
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
        let mut k = 0i32;
        for &s in &order {
            if self.is_installed && DESKTOP_APPS[s].0 == 16 {
                self.icon_grid[s] = (99, 99);
            } else {
                self.icon_grid[s] = (k / rows, k % rows);
                k += 1;
            }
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

    fn save_appearance(&self) {
        let b = [
            if self.theme_mode == ThemeMode::Light { 1u8 } else { 0u8 },
            (self.accent_idx % ACCENT_PRESETS.len()) as u8,
            (self.wallpaper_idx % WALLPAPER_PRESETS.len()) as u8,
            self.font_style as u8,
            self.cursor_theme as u8,
            self.style.visual_style as u8,
            self.style.ui_scale_pct.clamp(100, 140) as u8,
        ];
        let _ = sys::store_write(APPEARANCE_KEY, &b);
        if self.is_installed {
            let _ = sys::fs_mkdir("/mnt/zirvos/etc");
            let _ = sys::fs_write("/mnt/zirvos/etc/ui.prefs", &b);
            let _ = sys::fs_sync();
        }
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

        let mut ap = [0u8; 7];
        let ap_len = if self.is_installed {
            sys::fs_read("/mnt/zirvos/etc/ui.prefs", &mut ap)
                .or_else(|_| sys::store_read(APPEARANCE_KEY, &mut ap))
                .unwrap_or(0)
        } else {
            sys::store_read(APPEARANCE_KEY, &mut ap).unwrap_or(0)
        };
        if ap_len > 0 {
            if ap_len >= 3 {
                self.theme_mode = if ap[0] == 0 { ThemeMode::Dark } else { ThemeMode::Light };
                self.accent_idx = (ap[1] as usize) % ACCENT_PRESETS.len();
                self.wallpaper_idx = (ap[2] as usize) % WALLPAPER_PRESETS.len();
            }
            if ap_len >= 5 {
                self.font_style = FontStyle::from_index(ap[3] as usize);
                self.cursor_theme = CursorTheme::from_index(ap[4] as usize);
            }
            if ap_len >= 6 {
                self.style.visual_style = if ap[5] == 1 {
                    VisualStyle::CrystalGlass
                } else {
                    VisualStyle::ModernMetro
                };
            }
            if ap_len >= 7 && ap[6] >= 100 && ap[6] <= 140 {
                self.style.ui_scale_pct = ap[6] as u16;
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

    fn start_search_str(&self) -> &str {
        core::str::from_utf8(&self.start_search[..self.start_search_len]).unwrap_or("")
    }

    fn contains_ci(hay: &str, needle: &str) -> bool {
        let hb = hay.as_bytes();
        let nb = needle.as_bytes();
        if nb.is_empty() {
            return true;
        }
        if nb.len() > hb.len() {
            return false;
        }
        for i in 0..=(hb.len() - nb.len()) {
            let mut ok = true;
            for k in 0..nb.len() {
                if hb[i + k].to_ascii_lowercase() != nb[k].to_ascii_lowercase() {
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

    fn start_filtered(&self) -> ([usize; NUM_APPS], usize) {
        let mut out = [0usize; NUM_APPS];
        let mut n = 0usize;
        let q = self.start_search_str().trim();
        for (slot, app) in DESKTOP_APPS.iter().enumerate() {
            if self.is_installed && app.0 == 16 {
                continue;
            }
            let cat_ok = !q.is_empty() || self.start_cat == 0 || app.4 as usize + 1 == self.start_cat;
            let q_ok = q.is_empty() || Self::contains_ci(app.2, q) || Self::contains_ci(app.3, q);
            if cat_ok && q_ok {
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
        let (_, raw_n) = self.start_filtered();
        let n = raw_n.min(12);
        let lx = sm.x0 + START_SIDEBAR_W + 12;
        let lw = START_W - START_SIDEBAR_W - 24;
        let gap = 10;
        let col_w = (lw - gap) / 2;
        let grid_y0 = sm.y0 + 100;
        for r in 0..n {
            let col = (r % 2) as i32;
            let row = (r / 2) as i32;
            let rx = lx + col * (col_w + gap);
            let ry = grid_y0 + row * START_ROW_H;
            if pt_in(px, py, rx, ry, col_w, START_ROW_H - 6) {
                return HoverTarget::StartApp(r);
            }
        }
        let fy = sm.y1 - 50;
        if pt_in(px, py, sm.x1 - 384, fy, 96, 34) {
            return HoverTarget::StartLock;
        }
        if pt_in(px, py, sm.x1 - 280, fy, 128, 34) {
            return HoverTarget::StartReboot;
        }
        if pt_in(px, py, sm.x1 - 142, fy, 128, 34) {
            return HoverTarget::StartShutdown;
        }
        HoverTarget::None
    }

    fn flyout_slider_rect(&self, sw: i32, sh: i32) -> Rect {
        let fr = self.audio_flyout_rect(sw, sh);
        Rect::new(fr.x0 + 14, fr.y0 + 58, FLYOUT_W - 28 - 54, 26)
    }

    fn flyout_hit(&self, px: i32, py: i32, sw: i32, sh: i32) -> HoverTarget {
        let fr = self.audio_flyout_rect(sw, sh);
        let sl = self.flyout_slider_rect(sw, sh);
        if sl.contains(px, py) {
            return HoverTarget::AudioFlyoutSlider;
        }
        let bw2 = (FLYOUT_W - 40) / 2;
        if pt_in(px, py, fr.x0 + 16, fr.y0 + 94, bw2, 32) {
            return HoverTarget::AudioFlyoutBtn(0); // Mute / Unmute
        }
        if pt_in(px, py, fr.x0 + 24 + bw2, fr.y0 + 94, bw2, 32) {
            return HoverTarget::AudioFlyoutBtn(1); // Test Sound
        }
        if pt_in(px, py, fr.x0 + 16, fr.y0 + 134, FLYOUT_W - 32, 28) {
            return HoverTarget::AudioFlyoutBtn(2); // Sound settings
        }
        HoverTarget::None
    }

    // ------------------------------------------------------------------
    // Hit testing (Unified via ZirvSDK single-source layout)
    // ------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn hit_test_hover(
        &self,
        px: i32,
        py: i32,
        sw: i32,
        sh: i32,
        notes: &NotesApp,
        calc: &CalcApp,
        net_ui: &NetUiApp,
        clock: &ClockApp,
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

        // 3. Taskbar (circular Start Orb hit-tested across full orb disc)
        if py >= tb_y - 2 {
            let orb_dx = px - START_ORB_CX;
            let orb_dy = py - (tb_y + 24);
            if orb_dx * orb_dx + orb_dy * orb_dy <= (START_ORB_R + 2) * (START_ORB_R + 2) {
                return HoverTarget::TaskbarStart;
            }
            if py < tb_y {
                return HoverTarget::None;
            }
            let in_row = py >= tb_y + 7 && py < tb_y + 43;
            if !in_row {
                return HoverTarget::None;
            }
            let (_, n) = self.taskbar_items(sw);
            for i in 0..n {
                let bx = Self::taskbar_tab_x(i);
                if px >= bx && px < bx + TB_TAB_W {
                    return HoverTarget::TaskbarTab(i);
                }
            }
            if px >= sw - 364 && px < sw - 298 {
                return HoverTarget::TaskbarBattery;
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
            if !win.is_visible() {
                continue;
            }
            if win.close_btn_contains(px, py) {
                return HoverTarget::WinClose(idx);
            }
            if win.max_btn_contains(px, py) {
                return HoverTarget::WinMax(idx);
            }
            if win.min_btn_contains(px, py) {
                return HoverTarget::WinMin(idx);
            }
            let edges = win.resize_edges(px, py);
            if edges.any() {
                return HoverTarget::WinResize(idx, edges);
            }
            if !win.contains(px, py) {
                continue;
            }
            if win.titlebar_contains(px, py) {
                return HoverTarget::WinTitle(idx);
            }
            let bx = win.x + 14;
            let by = win.y + TITLEBAR_H + 10;
            let bw = win.w - 28;
            let bh = win.h - TITLEBAR_H - 20;
            let rect = Rect::new(bx, by, bw, bh);
            match win.kind {
                AppKind::Activity => {
                    let apps = self.app_summaries();
                    let data = TaskMgrViewData {
                        apps: &apps,
                        sys: &tel.sys,
                        gpu: &tel.gpu,
                        net: &tel.net,
                        audio: &tel.audio,
                        tasks: &tel.tasks,
                        task_count: tel.task_count,
                        drivers: &tel.drivers,
                        driver_count: tel.driver_count,
                        devices: &tel.devices,
                        device_count: tel.device_count,
                    };
                    if let Some(id) = taskmgr.hit_test(&self.style, &data, rect, px, py) {
                        return HoverTarget::TaskMgrWidget(id);
                    }
                }
                AppKind::Files => {
                    if let Some(id) = files_app().hit_test(&self.style, rect, px, py) {
                        return HoverTarget::FilesWidget(id);
                    }
                }
                AppKind::Settings => {
                    let data = self.settings_data(net_ui, tel);
                    if let Some(id) = settings_app::hit_test_settings(&data, rect, px, py) {
                        return HoverTarget::SettingsWidget(id);
                    }
                }
                AppKind::Notes => {
                    if let Some(id) = notes.hit_test(&self.style, rect, px, py) {
                        return HoverTarget::NotesWidget(id);
                    }
                }
                AppKind::Calculator => {
                    if let Some(id) = calc.hit_test(&self.style, rect, px, py) {
                        return HoverTarget::CalcWidget(id);
                    }
                }
                AppKind::Clock => {
                    if let Some(id) = clock.hit_test(&self.style, &tel.rtc, rect, px, py) {
                        return HoverTarget::ClockWidget(id);
                    }
                }
                AppKind::Games => {
                    if let Some(id) = games.hit_test(px, py, bx, by, bw, bh) {
                        return HoverTarget::GamesBtn(id);
                    }
                }
                AppKind::Paint => {
                    if let Some(id) = paint_app().hit_test(&self.style, rect, px, py) {
                        return HoverTarget::PaintWidget(id);
                    }
                }
                AppKind::Security => {
                    if let Some(id) = security_app().hit_test(&self.style, rect, px, py) {
                        return HoverTarget::SecurityWidget(id);
                    }
                }
                AppKind::Calendar => {
                    if let Some(id) = calendar_app().hit_test(&self.style, &tel.rtc, rect, px, py) {
                        return HoverTarget::CalendarWidget(id);
                    }
                }
                AppKind::Converter => {
                    if let Some(id) = converter_app().hit_test(&self.style, rect, px, py) {
                        return HoverTarget::ConverterWidget(id);
                    }
                }
                AppKind::Browser => {
                    if let Some(id) = browser_app().hit_test(&self.style, rect, px, py) {
                        return HoverTarget::BrowserWidget(id);
                    }
                }
                AppKind::Office => {
                    if let Some(id) = office_app().hit_test(&self.style, rect, px, py) {
                        return HoverTarget::OfficeWidget(id);
                    }
                }
                AppKind::Store => {
                    if let Some(id) = store_app().hit_test(&self.style, rect, px, py) {
                        return HoverTarget::StoreWidget(id);
                    }
                }
                AppKind::Updater => {
                    if let Some(id) = updater_app().hit_test(&self.style, rect, px, py) {
                        return HoverTarget::UpdaterWidget(id);
                    }
                }
                AppKind::Installer => {
                    if let Some(id) = installer_app().hit_test(&self.style, rect, px, py) {
                        return HoverTarget::InstallerWidget(id);
                    }
                }
                AppKind::Terminal => {}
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
            | HoverTarget::TaskbarBattery
            | HoverTarget::TaskbarAudio
            | HoverTarget::TaskbarNet
            | HoverTarget::TaskbarClock
            | HoverTarget::TaskbarPower => DirtyRect::new(0, tb_y - 8, sw, TASKBAR_H + 8),
            HoverTarget::StartCat(_)
            | HoverTarget::StartApp(_)
            | HoverTarget::StartQuick(_)
            | HoverTarget::StartLock
            | HoverTarget::StartReboot
            | HoverTarget::StartShutdown => self.start_menu_rect(sh).expand(12),
            HoverTarget::ContextItem(_) => self.ctx_menu.rect(),
            HoverTarget::AudioFlyoutSlider | HoverTarget::AudioFlyoutBtn(_) => {
                self.audio_flyout_rect(sw, sh).expand(12)
            }
            HoverTarget::WinTitle(idx)
            | HoverTarget::WinMin(idx)
            | HoverTarget::WinMax(idx)
            | HoverTarget::WinClose(idx) => {
                let w = &self.windows[idx];
                DirtyRect::new(w.x - 4, w.y - 4, w.w + 8, TITLEBAR_H + 8)
            }
            HoverTarget::WinResize(_, _) => DirtyRect::EMPTY,
            HoverTarget::TaskMgrWidget(_) => self.windows[1].bounds_with_shadow(),
            HoverTarget::FilesWidget(_) => self.windows[2].bounds_with_shadow(),
            HoverTarget::SettingsWidget(_) => self.windows[3].bounds_with_shadow(),
            HoverTarget::NotesWidget(_) => self.windows[4].bounds_with_shadow(),
            HoverTarget::CalcWidget(_) => self.windows[5].bounds_with_shadow(),
            HoverTarget::ClockWidget(_) => self.windows[6].bounds_with_shadow(),
            HoverTarget::GamesBtn(_) => self.windows[7].bounds_with_shadow(),
            HoverTarget::PaintWidget(_) => self.windows[8].bounds_with_shadow(),
            HoverTarget::SecurityWidget(_) => self.windows[9].bounds_with_shadow(),
            HoverTarget::CalendarWidget(_) => self.windows[10].bounds_with_shadow(),
            HoverTarget::ConverterWidget(_) => self.windows[11].bounds_with_shadow(),
            HoverTarget::BrowserWidget(_) => self.windows[12].bounds_with_shadow(),
            HoverTarget::OfficeWidget(_) => self.windows[13].bounds_with_shadow(),
            HoverTarget::StoreWidget(_) => self.windows[14].bounds_with_shadow(),
            HoverTarget::UpdaterWidget(_) => self.windows[15].bounds_with_shadow(),
            HoverTarget::InstallerWidget(_) => self.windows[16].bounds_with_shadow(),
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
                    buf[n] = ce(
                        if win.maximized { "Restore window" } else { "Maximize" },
                        ContextAction::ToggleMaximize(w),
                        false,
                    );
                    n += 1;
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
                buf[n] = ce("Next wallpaper", ContextAction::NextWallpaper, false);
                n += 1;
                buf[n] = ce("Personalize", ContextAction::OpenSettingsTab(SettingsTab::Personalize), true);
                n += 1;
            }
            _ => return false,
        }
        if n == 0 {
            return false;
        }
        self.ctx_menu.open_at(px, py, sw, sh, &buf[..n]);
        self.ctx_anim.snap_closed();
        self.ctx_anim.start_open(sys::clock_monotonic(), 135_000_000);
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
            ContextAction::ToggleMaximize(w) => {
                self.raise_window(w);
                self.toggle_maximize(w, sw, sh);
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
                self.show_toast("Desktop icons sorted A-Z", 0x38BDF8);
                full
            }
            ContextAction::ResetIcons => {
                self.reset_icons();
                self.save_layout();
                self.show_toast("Desktop icon layout reset", 0x38BDF8);
                full
            }
            ContextAction::ToggleThemeMode => {
                self.theme_mode = match self.theme_mode {
                    ThemeMode::Dark => {
                        self.show_toast("Switched to Light Mode", 0x38BDF8);
                        ThemeMode::Light
                    }
                    ThemeMode::Light => {
                        self.show_toast("Switched to Dark Mode", 0x6366F1);
                        ThemeMode::Dark
                    }
                };
                self.save_appearance();
                full
            }
            ContextAction::NextWallpaper => {
                self.wallpaper_idx = (self.wallpaper_idx + 1) % WALLPAPER_PRESETS.len();
                self.save_appearance();
                self.show_toast(wallpaper_toast(self.wallpaper_idx), self.tone_color(Tone::Accent));
                full
            }
            ContextAction::ShowDesktop => {
                let now = sys::clock_monotonic();
                let dur = self.style.anim_window_ms * 1_000_000;
                for i in 0..NUM_APPS {
                    if self.windows[i].is_visible() {
                        self.windows[i].minimized = true;
                        self.win_anim[i].start_exit(now, dur, WinAnimKind::Minimize);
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

    fn apply_slider_value(&mut self, kind: u8, pct: u32, tel: &mut CachedTelemetry) {
        match kind {
            0 | 2 => {
                // Settings Volume slider (0) or Audio Flyout Volume slider (2)
                let v = pct.min(100) as u8;
                let _ = sys::audio_set_volume(v);
                if v > 0 && tel.audio.muted != 0 {
                    let _ = sys::audio_set_mute(false);
                }
                refresh_audio(tel);
            }
            1 => {
                // Settings Display Brightness slider (10..=100%)
                let b = pct.clamp(10, 100);
                let _ = sys::display_set_mode(0, 0, 0, 0, b);
                if let Ok(g) = sys::gpu_info() {
                    tel.gpu = g;
                }
            }
            _ => {}
        }
    }

    fn handle_settings_click(
        &mut self,
        px: i32,
        py: i32,
        net_ui: &mut NetUiApp,
        tel: &mut CachedTelemetry,
    ) -> bool {
        let win = self.windows[3];
        let rect = Rect::new(win.x + 14, win.y + TITLEBAR_H + 10, win.w - 28, win.h - TITLEBAR_H - 20);
        let (id, track_opt) = {
            let data = self.settings_data(net_ui, tel);
            let hit = settings_app::hit_test_settings(&data, rect, px, py);
            let tr = match hit {
                Some(wid)
                    if wid == WidgetId(settings_app::ID_VOL_SLIDER)
                        || wid == WidgetId(settings_app::ID_BRIGHT_SLIDER)
                        || wid == WidgetId(settings_app::ID_WIFI_SCROLL_TRACK)
                        || wid == WidgetId(settings_app::ID_BT_SCROLL_TRACK) =>
                {
                    settings_app::find_settings_rect(&data, rect, wid)
                }
                _ => None,
            };
            (hit, tr)
        };
        let Some(id) = id else {
            return false;
        };
        if id == WidgetId(settings_app::ID_VOL_SLIDER) {
            if let Some(track) = track_opt {
                let pct = Ui::slider_pct_from_x(track, px);
                self.apply_slider_value(0, pct, tel);
                self.drag = DragState::Slider { kind: 0, track };
            }
            return false;
        }
        if id == WidgetId(settings_app::ID_BRIGHT_SLIDER) {
            if let Some(track) = track_opt {
                let pct = Ui::slider_pct_from_x(track, px).clamp(10, 100);
                self.apply_slider_value(1, pct, tel);
                self.drag = DragState::Slider { kind: 1, track };
            }
            return true;
        }
        if id == WidgetId(settings_app::ID_WIFI_SCROLL_TRACK) {
            if let Some(track) = track_opt {
                wireless_ui().jump_wifi(py - track.y, track.h);
            }
            return false;
        }
        if id == WidgetId(settings_app::ID_BT_SCROLL_TRACK) {
            if let Some(track) = track_opt {
                wireless_ui().jump_bt(py - track.y, track.h);
            }
            return false;
        }
        self.handle_settings_widget(id, net_ui, tel)
    }

    fn handle_settings_widget(
        &mut self,
        WidgetId(v): WidgetId,
        net_ui: &mut NetUiApp,
        tel: &mut CachedTelemetry,
    ) -> bool {
        match v {
            0..=9 => {
                self.settings_tab = match v {
                    0 => SettingsTab::Personalize,
                    1 => SettingsTab::Display,
                    2 => SettingsTab::Sound,
                    3 => SettingsTab::Power,
                    4 => SettingsTab::Wifi,
                    5 => SettingsTab::Bluetooth,
                    6 => SettingsTab::Network,
                    7 => SettingsTab::Devices,
                    8 => SettingsTab::Users,
                    _ => SettingsTab::About,
                };
                if self.settings_tab != SettingsTab::Wifi {
                    wireless_ui().active_field = 0;
                }
                if self.settings_tab == SettingsTab::Sound {
                    refresh_audio(tel);
                } else if self.settings_tab == SettingsTab::Power {
                    if let Ok(p) = sys::power_info() {
                        tel.power = p;
                    }
                } else if self.settings_tab == SettingsTab::Wifi {
                    if let Ok(w) = sys::wifi_status() {
                        tel.wifi = w;
                    }
                } else if self.settings_tab == SettingsTab::Bluetooth {
                    if let Ok(b) = sys::bt_status() {
                        tel.bt = b;
                    }
                }
                false
            }
            settings_app::ID_DARK_MODE => {
                self.theme_mode = ThemeMode::Dark;
                self.save_appearance();
                self.show_toast("Switched to Dark Mode", 0x6366F1);
                true
            }
            settings_app::ID_LIGHT_MODE => {
                self.theme_mode = ThemeMode::Light;
                self.save_appearance();
                self.show_toast("Switched to Light Mode", 0x38BDF8);
                true
            }
            settings_app::ID_STYLE_METRO => {
                self.style.visual_style = VisualStyle::ModernMetro;
                self.save_appearance();
                self.show_toast("Theme: Modern Metro (Mica)", self.tone_color(Tone::Accent));
                true
            }
            settings_app::ID_STYLE_GLASS => {
                self.style.visual_style = VisualStyle::CrystalGlass;
                if tel.gpu.transparency_supported != 0 && tel.gpu.transparency_enabled == 0 {
                    let _ = sys::display_set_mode(0, 0, 0, 2u32 << 8, 0);
                    tel.refresh();
                }
                self.save_appearance();
                self.show_toast("Theme: Crystal Glass", 0x38BDF8);
                true
            }
            32..=35 => {
                let pct = settings_app::UI_SCALE_OPTS[v - settings_app::ID_SCALE_BASE];
                self.style.ui_scale_pct = pct;
                self.save_appearance();
                let msg = match pct {
                    115 => "UI Scaling: 115%",
                    125 => "UI Scaling: 125%",
                    140 => "UI Scaling: 140%",
                    _ => "UI Scaling: 100%",
                };
                self.show_toast(msg, self.tone_color(Tone::Positive));
                true
            }
            20..=25 => {
                self.accent_idx = v - settings_app::ID_ACCENT_BASE;
                self.save_appearance();
                true
            }
            100..=108 => {
                self.wallpaper_idx = (v - settings_app::ID_WALLPAPER_BASE) % WALLPAPER_PRESETS.len();
                self.save_appearance();
                self.show_toast(wallpaper_toast(self.wallpaper_idx), self.tone_color(Tone::Accent));
                true
            }
            120..=123 => {
                self.font_style = FontStyle::from_index(v - settings_app::ID_FONT_BASE);
                self.save_appearance();
                self.show_toast("UI font updated", self.tone_color(Tone::Accent));
                true
            }
            130..=133 => {
                self.cursor_theme = CursorTheme::from_index(v - settings_app::ID_CURSOR_BASE);
                self.save_appearance();
                self.show_toast("Cursor theme updated", self.tone_color(Tone::Positive));
                true
            }
            140..=144 => {
                let pct = settings_app::PTR_SPEED_OPTS[v - settings_app::ID_PTR_SPEED_BASE];
                if let Ok(applied) = sys::set_pointer_speed(pct) {
                    self.pointer_speed_pct = applied;
                } else {
                    self.pointer_speed_pct = pct;
                }
                self.show_toast("Pointer speed updated", self.tone_color(Tone::Accent));
                false
            }
            settings_app::ID_USER_ADMIN_TOGGLE => {
                if tel.session.admin_elevated != 0 {
                    let _ = sys::user_drop_admin();
                    tel.refresh();
                    self.show_toast("Dropped admin elevation", self.tone_color(Tone::Caution));
                } else if sys::user_elevate_admin("zirv", 300).is_ok() {
                    tel.refresh();
                    self.show_toast("Scoped 'admin' elevation active (5 min)", self.tone_color(Tone::Positive));
                } else {
                    self.show_toast("Use 'admin auth <pw>' in Terminal", self.tone_color(Tone::Caution));
                }
                false
            }
            settings_app::ID_USER_LOCK => {
                login_overlay().lock();
                true
            }
            settings_app::ID_OPEN_INSTALLER => {
                installer_app().refresh();
                self.raise_window(16);
                true
            }
            settings_app::ID_OPEN_UPDATER => {
                self.raise_window(15);
                true
            }
            settings_app::ID_OPEN_STORE => {
                self.raise_window(14);
                true
            }
            settings_app::ID_RELOAD_THEME => {
                self.reload_theme_file(false);
                self.show_toast("Theme reloaded from config", self.tone_color(Tone::Positive));
                true
            }
            40..=47 => {
                let i = v - settings_app::ID_MODE_BASE;
                if i < tel.mode_count {
                    let m = tel.modes[i];
                    let _ = sys::display_set_mode(m.width, m.height, 0, 0, 0);
                    tel.refresh();
                    return true;
                }
                false
            }
            50..=53 => {
                let hz = settings_app::HZ_OPTS[v - settings_app::ID_HZ_BASE];
                let _ = sys::display_set_mode(0, 0, hz, 0, 0);
                tel.refresh();
                false
            }
            settings_app::ID_VSYNC_TOGGLE => {
                let next = if tel.gpu.vsync_enabled != 0 { 1 } else { 2 };
                let _ = sys::display_set_mode(0, 0, 0, next, 0);
                tel.refresh();
                false
            }
            80..=87 => {
                let k = v - settings_app::ID_SOUND_BASE;
                match k {
                    2 => audio_toggle_mute(tel),
                    3 => audio_test_chime(tel),
                    _ => {}
                }
                false
            }
            settings_app::ID_WIFI_SCROLL_UP => {
                wireless_ui().scroll_wifi(-1);
                false
            }
            settings_app::ID_WIFI_SCROLL_DN => {
                wireless_ui().scroll_wifi(1);
                false
            }
            settings_app::ID_BT_SCROLL_UP => {
                wireless_ui().scroll_bt(-1);
                false
            }
            settings_app::ID_BT_SCROLL_DN => {
                wireless_ui().scroll_bt(1);
                false
            }
            230..=234 => {
                let m = ScreensaverMode::from_u8((v - settings_app::ID_SAVER_MODE_BASE) as u8);
                screensaver().mode = m;
                self.show_toast(m.name(), self.tone_color(Tone::Accent));
                false
            }
            236..=239 => {
                screensaver().saver_delay_sec =
                    settings_app::SAVER_DELAY_OPTS[v - settings_app::ID_SAVER_DELAY_BASE];
                self.show_toast("Screensaver timer updated", self.tone_color(Tone::Accent));
                false
            }
            240..=243 => {
                screensaver().blank_delay_sec =
                    settings_app::BLANK_DELAY_OPTS[v - settings_app::ID_BLANK_DELAY_BASE];
                self.show_toast("Screen blank timer updated", self.tone_color(Tone::Positive));
                false
            }
            settings_app::ID_SAVER_PREVIEW => {
                screensaver().start_preview(sys::clock_monotonic());
                true
            }
            settings_app::ID_BLANK_NOW => {
                screensaver().blank_now(sys::clock_monotonic());
                true
            }
            90..=91 => {
                let k = v - settings_app::ID_NET_BASE;
                if let Some(msg) = net_ui.click_action(k, &mut tel.net) {
                    self.show_toast(msg, self.tone_color(Tone::Positive));
                }
                false
            }
            92 => {
                // Network Time Sync (SNTP UDP :123)
                let ok = sys::net_sntp_sync([216, 239, 35, 0])
                    .map(|r| r.ok != 0)
                    .unwrap_or(false)
                    || sys::net_sntp_sync([129, 6, 15, 28])
                        .map(|r| r.ok != 0)
                        .unwrap_or(false);
                tel.refresh();
                if ok {
                    self.show_toast("Clock synchronized via SNTP!", self.tone_color(Tone::Positive));
                } else {
                    self.show_toast("SNTP sync needs active internet", self.tone_color(Tone::Caution));
                }
                false
            }
            settings_app::ID_WIFI_POWER => {
                let (msg, tone) = wireless_ui().toggle_wifi_power(&mut tel.wifi);
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            settings_app::ID_WIFI_SCAN => {
                let (msg, tone) = wireless_ui().scan_wifi(&mut tel.wifi);
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            settings_app::ID_WIFI_DISCONNECT => {
                let (msg, tone) = wireless_ui().disconnect_wifi(&mut tel.wifi);
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            settings_app::ID_WIFI_FIELD_SSID => {
                wireless_ui().active_field = 1;
                false
            }
            settings_app::ID_WIFI_FIELD_PASS => {
                wireless_ui().active_field = 2;
                false
            }
            settings_app::ID_WIFI_TOGGLE_PASS => {
                let ws = wireless_ui();
                ws.show_password = !ws.show_password;
                false
            }
            settings_app::ID_WIFI_CONNECT => {
                let (msg, tone) = wireless_ui().connect_wifi(&mut tel.wifi, &mut tel.net);
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            300..=331 => {
                wireless_ui().select_ap(v - settings_app::ID_WIFI_AP_BASE);
                false
            }
            settings_app::ID_BT_POWER => {
                let (msg, tone) = wireless_ui().toggle_bt_power(&mut tel.bt);
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            settings_app::ID_BT_SCAN => {
                let (msg, tone) = wireless_ui().scan_bt(&mut tel.bt);
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            settings_app::ID_BT_REFRESH => {
                let (msg, tone) = wireless_ui().refresh_bt_status(&mut tel.bt);
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            settings_app::ID_BT_CONNECT => {
                let (msg, tone) = wireless_ui().connect_bt_selected(&mut tel.bt);
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            settings_app::ID_BT_DISCONNECT => {
                let (msg, tone) = wireless_ui().disconnect_bt_selected(&mut tel.bt);
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            settings_app::ID_BT_AUDIO_CONNECT => {
                let (msg, tone) = wireless_ui().connect_bt_audio_selected(&mut tel.bt);
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            settings_app::ID_BT_AUDIO_SHARE => {
                let (msg, tone) = wireless_ui().toggle_bt_audio_share();
                self.show_toast(msg, self.tone_color(tone));
                false
            }
            340..=371 => {
                let idx = v - settings_app::ID_BT_DEV_BASE;
                let ws = wireless_ui();
                if idx < ws.bt_count {
                    ws.selected_bt = Some(idx);
                }
                false
            }
            220..=223 => {
                let mode = (v - settings_app::ID_SOUND_SINK_BASE) as u8;
                let _ = sys::audio_set_sink(mode);
                let label = match mode {
                    1 => "Output: Bluetooth Audio",
                    2 => "Output: Bluetooth Audio Sharing",
                    3 => "Output: Speakers & Bluetooth",
                    _ => "Output: Built-in Speakers",
                };
                self.show_toast(label, self.tone_color(Tone::Positive));
                false
            }
            settings_app::ID_ANDROID_TETHER => {
                match sys::android_tether_enable() {
                    Ok(()) => {
                        tel.refresh();
                        self.show_toast("Phone USB Internet connected!", self.tone_color(Tone::Positive));
                    }
                    Err(_) => {
                        self.show_toast("Plug in your phone and turn on USB Tethering", self.tone_color(Tone::Caution));
                    }
                }
                false
            }
            _ => false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_window_widgets(
        &self,
        win_idx: usize,
        notes: &NotesApp,
        calc: &CalcApp,
        net_ui: &NetUiApp,
        clock: &ClockApp,
        taskmgr: &TaskManagerApp,
        tel: &CachedTelemetry,
    ) -> ([WidgetId; 64], usize) {
        let win = self.windows[win_idx];
        let rect = Rect::new(win.x + 14, win.y + TITLEBAR_H + 10, win.w - 28, win.h - TITLEBAR_H - 20);
        match win.kind {
            AppKind::Activity => {
                let apps = self.app_summaries();
                let data = TaskMgrViewData {
                    apps: &apps,
                    sys: &tel.sys,
                    gpu: &tel.gpu,
                    net: &tel.net,
                    audio: &tel.audio,
                    tasks: &tel.tasks,
                    task_count: tel.task_count,
                    drivers: &tel.drivers,
                    driver_count: tel.driver_count,
                    devices: &tel.devices,
                    device_count: tel.device_count,
                };
                Ui::collect_focusables(&self.style, rect, |ui| taskmgr.view(&data, ui))
            }
            AppKind::Files => Ui::collect_focusables(&self.style, rect, |ui| files_app().view(ui)),
            AppKind::Settings => {
                let data = self.settings_data(net_ui, tel);
                Ui::collect_focusables(&self.style, rect, |ui| settings_app::view_settings(&data, ui))
            }
            AppKind::Notes => Ui::collect_focusables(&self.style, rect, |ui| notes.view(ui, true)),
            AppKind::Calculator => Ui::collect_focusables(&self.style, rect, |ui| calc.view(ui)),
            AppKind::Clock => Ui::collect_focusables(&self.style, rect, |ui| clock.view(&tel.rtc, ui)),
            AppKind::Paint => Ui::collect_focusables(&self.style, rect, |ui| paint_app().view(ui)),
            AppKind::Security => Ui::collect_focusables(&self.style, rect, |ui| security_app().view(ui)),
            AppKind::Calendar => Ui::collect_focusables(&self.style, rect, |ui| calendar_app().view(&tel.rtc, ui)),
            AppKind::Converter => Ui::collect_focusables(&self.style, rect, |ui| converter_app().view(ui)),
            AppKind::Browser => Ui::collect_focusables(&self.style, rect, |ui| browser_app().view(ui)),
            AppKind::Office => Ui::collect_focusables(&self.style, rect, |ui| office_app().view(ui)),
            AppKind::Store => Ui::collect_focusables(&self.style, rect, |ui| store_app().view(ui)),
            AppKind::Updater => Ui::collect_focusables(&self.style, rect, |ui| updater_app().view_with_mode(ui, tel.sys.live_media_mode != 0)),
            AppKind::Installer => Ui::collect_focusables(&self.style, rect, |ui| installer_app().view(ui)),
            _ => ([WidgetId(0); 64], 0),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cycle_window_widget(
        &mut self,
        win_idx: usize,
        reverse: bool,
        notes: &NotesApp,
        calc: &CalcApp,
        net_ui: &NetUiApp,
        clock: &ClockApp,
        taskmgr: &TaskManagerApp,
        tel: &CachedTelemetry,
    ) -> bool {
        let (ids, cnt) = self.collect_window_widgets(win_idx, notes, calc, net_ui, clock, taskmgr, tel);
        if cnt == 0 {
            self.kbd_widget[win_idx] = None;
            return false;
        }
        let next = match self.kbd_widget[win_idx] {
            None => {
                if reverse { ids[cnt - 1] } else { ids[0] }
            }
            Some(cur) => {
                if let Some(pos) = ids[..cnt].iter().position(|&id| id == cur) {
                    let npos = if reverse {
                        if pos == 0 { cnt - 1 } else { pos - 1 }
                    } else {
                        (pos + 1) % cnt
                    };
                    ids[npos]
                } else if reverse {
                    ids[cnt - 1]
                } else {
                    ids[0]
                }
            }
        };
        self.kbd_widget[win_idx] = Some(next);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn activate_window_widget(
        &mut self,
        win_idx: usize,
        id: WidgetId,
        sw: i32,
        sh: i32,
        notes: &mut NotesApp,
        calc: &mut CalcApp,
        net_ui: &mut NetUiApp,
        clock: &mut ClockApp,
        games: &mut GamesSuite,
        taskmgr: &mut TaskManagerApp,
        tel: &mut CachedTelemetry,
    ) -> DirtyRect {
        let tb_rect = DirtyRect::new(0, sh - TASKBAR_H, sw, TASKBAR_H);
        let full = DirtyRect::full(sw, sh);
        let mut d = self.windows[win_idx].bounds_with_shadow();
        match self.windows[win_idx].kind {
            AppKind::Activity => {
                let apps = self.app_summaries();
                if let TaskMgrAction::EndApp(w) = taskmgr.handle_action(id, &apps) {
                    let wb = self.windows[w].bounds_with_shadow().expand(26);
                    self.close_window(w, games);
                    d = d.union(wb).union(tb_rect);
                }
            }
            AppKind::Files => {
                let eff = files_app().handle_action(id);
                d = d.union(self.apply_app_effect(eff, sw, sh));
            }
            AppKind::Settings => {
                if self.handle_settings_widget(id, net_ui, tel) {
                    return full;
                }
                d = d.union(tb_rect);
            }
            AppKind::Notes => {
                let eff = notes.handle_action(id);
                tel.refresh();
                d = d.union(self.apply_app_effect(eff, sw, sh));
            }
            AppKind::Calculator => {
                calc.press_key(id.0);
            }
            AppKind::Clock => {
                clock.click_action(id);
            }
            AppKind::Paint => {
                let eff = paint_app().handle_action(id);
                d = d.union(self.apply_app_effect(eff, sw, sh));
            }
            AppKind::Security => {
                let eff = security_app().handle_action(id);
                d = d.union(self.apply_app_effect(eff, sw, sh));
            }
            AppKind::Calendar => {
                calendar_app().handle_action(id, &tel.rtc);
            }
            AppKind::Converter => {
                converter_app().handle_action(id);
            }
            AppKind::Browser => {
                let eff = browser_app().handle_action(id);
                d = d.union(self.apply_app_effect(eff, sw, sh));
            }
            AppKind::Office => {
                let eff = office_app().handle_action(id);
                d = d.union(self.apply_app_effect(eff, sw, sh));
            }
            AppKind::Store => {
                match store_app().handle_action(id) {
                    StoreOutcome::Effect(eff) => {
                        d = d.union(self.apply_app_effect(eff, sw, sh));
                    }
                    StoreOutcome::LaunchWindow(w, eff) => {
                        self.raise_window(w);
                        d = d
                            .union(self.windows[w].bounds_with_shadow().expand(26))
                            .union(self.apply_app_effect(eff, sw, sh))
                            .union(tb_rect);
                    }
                }
            }
            AppKind::Updater => {
                let eff = updater_app().handle_action(id, tel.sys.live_media_mode != 0);
                d = d.union(self.apply_app_effect(eff, sw, sh));
            }
            AppKind::Installer => {
                let eff = installer_app().handle_action(id);
                tel.refresh();
                d = d.union(self.apply_app_effect(eff, sw, sh));
            }
            _ => {}
        }
        d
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

        // Top-priority full-screen Lock / Login Screen overlay
        if login_overlay().locked {
            match login_overlay().handle_mouse(ms.x, ms.y, left_down, sw, sh) {
                LoginEvent::Unlocked(msg) => {
                    tel.refresh();
                    self.show_toast(msg, self.tone_color(Tone::Positive));
                    return MouseAction::Damage(DirtyRect::full(sw, sh));
                }
                LoginEvent::BlankScreen => {
                    screensaver().blank_now(sys::clock_monotonic());
                    return MouseAction::Damage(DirtyRect::full(sw, sh));
                }
                LoginEvent::Power(act) => return MouseAction::Power(act),
                LoginEvent::Redraw => return MouseAction::Damage(DirtyRect::full(sw, sh)),
                LoginEvent::None => return if moved { MouseAction::CursorOnly } else { MouseAction::None },
            }
        }

        // Floating Run Dialog overlay (Super+R / Alt+F2)
        if run_dialog().open {
            let rr = run_dialog().rect(sw, sh, TASKBAR_H).expand(24);
            match run_dialog().handle_mouse(ms.x, ms.y, left_down, sw, sh, TASKBAR_H) {
                RunAction::Close => return MouseAction::Damage(rr),
                RunAction::Redraw => return MouseAction::Damage(rr),
                RunAction::LaunchApp(w) => {
                    self.raise_window(w);
                    return MouseAction::Damage(DirtyRect::full(sw, sh));
                }
                RunAction::OpenUrl(buf, n) => {
                    let s = core::str::from_utf8(&buf[..n]).unwrap_or("zirv://home");
                    browser_app().navigate(s, true);
                    self.raise_window(12);
                    return MouseAction::Damage(DirtyRect::full(sw, sh));
                }
                RunAction::RunShell(buf, n) => {
                    let s = core::str::from_utf8(&buf[..n]).unwrap_or("");
                    term.input_len = 0;
                    let _ = term.paste_text(s);
                    let _ = term.handle_key(KeyEvent { code: KeyCode::Enter, ascii: b'\n', modifiers: 0 });
                    self.raise_window(0);
                    tel.refresh();
                    return MouseAction::Damage(DirtyRect::full(sw, sh));
                }
                RunAction::None => return if moved { MouseAction::CursorOnly } else { MouseAction::None },
            }
        }

        let tb_y = sh - TASKBAR_H;
        let tb_rect = DirtyRect::new(0, tb_y, sw, TASKBAR_H);
        let mut damage = DirtyRect::EMPTY;

        if ms.scroll != 0 && self.windows[0].contains(ms.x, ms.y) {
            term.scroll(ms.scroll);
            damage = damage.union(self.windows[0].bounds_with_shadow());
        } else if ms.scroll != 0 && self.windows[3].is_visible() && self.windows[3].contains(ms.x, ms.y) {
            if self.settings_tab == SettingsTab::Wifi {
                wireless_ui().scroll_wifi(-ms.scroll);
                damage = damage.union(self.windows[3].bounds_with_shadow());
            } else if self.settings_tab == SettingsTab::Bluetooth {
                wireless_ui().scroll_bt(-ms.scroll);
                damage = damage.union(self.windows[3].bounds_with_shadow());
            }
        }

        // Smooth mouse steering for Brick Breaker, Neon Velocity 3D & Cyber Pong while playing
        if moved
            && self.windows[7].is_visible()
            && !games.in_hub
            && self.windows[7].contains(ms.x, ms.y)
            && ms.y > self.windows[7].y + TITLEBAR_H + 46
        {
            let local_x = ms.x - (self.windows[7].x + 14);
            let gw = self.windows[7].w - 28;
            let gh = self.windows[7].h - TITLEBAR_H - 20;
            match games.active {
                GameTab::Breaker => {
                    games.breaker.set_paddle_from_mouse(local_x, gw);
                    damage = damage.union(self.windows[7].bounds_with_shadow());
                }
                GameTab::Velocity3D => {
                    games.velocity3d.steer_with_mouse(local_x, gw);
                }
                GameTab::Pong => {
                    let by = self.windows[7].y + TITLEBAR_H + 10;
                    games.pong.set_mouse_y(ms.y - (by + 38), (gh - 38).max(160));
                    damage = damage.union(self.windows[7].bounds_with_shadow());
                }
                _ => {}
            }
        }

        // ---------------- Active drag gestures ----------------
        let drag = self.drag;
        match drag {
            DragState::Slider { kind, track } => {
                if left_now {
                    if moved {
                        let pct = Ui::slider_pct_from_x(track, ms.x);
                        self.apply_slider_value(kind, pct, tel);
                        return match kind {
                            1 => MouseAction::Damage(DirtyRect::full(sw, sh)),
                            2 => MouseAction::Damage(
                                self.audio_flyout_rect(sw, sh).expand(24).union(tb_rect),
                            ),
                            _ => MouseAction::Damage(
                                self.windows[3].bounds_with_shadow().union(tb_rect),
                            ),
                        };
                    }
                    return MouseAction::None;
                }
                self.drag = DragState::None;
                if kind == 0 || kind == 2 {
                    if tel.audio.muted == 0 && tel.audio.volume_pct > 0 {
                        let _ = sys::audio_play_tone(660, 35);
                    }
                }
            }
            DragState::PaintCanvas => {
                if left_now {
                    if moved && self.windows[8].is_visible() {
                        let win = self.windows[8];
                        let rect = Rect::new(win.x + 14, win.y + TITLEBAR_H + 10, win.w - 28, win.h - TITLEBAR_H - 20);
                        if paint_app().paint_at(&self.style, rect, ms.x, ms.y) {
                            return MouseAction::Damage(win.bounds_with_shadow());
                        }
                    }
                    return if moved { MouseAction::CursorOnly } else { MouseAction::None };
                }
                self.drag = DragState::None;
                paint_app().end_stroke();
            }
            DragState::Window { idx, ox, oy, start_x, start_y } => {
                if left_now {
                    if moved {
                        let old_bounds = self.windows[idx].bounds_with_shadow();
                        let win = &mut self.windows[idx];
                        if win.maximized {
                            if (ms.x - start_x).abs() > 8 || (ms.y - start_y).abs() > 8 {
                                let work_h = (sh - TASKBAR_H).max(260);
                                win.maximized = false;
                                win.w = win.restore_w.clamp(win.min_w.min(sw), sw);
                                win.h = win.restore_h.clamp(win.min_h.min(work_h), work_h);
                                let new_ox = (win.w / 2).clamp(40, (win.w - 120).max(40));
                                win.x = (ms.x - new_ox).clamp(0, (sw - win.w).max(0));
                                win.y = (ms.y - oy).clamp(0, (sh - TASKBAR_H - TITLEBAR_H).max(0));
                                let new_bounds = win.bounds_with_shadow();
                                self.drag = DragState::Window {
                                    idx,
                                    ox: new_ox,
                                    oy,
                                    start_x: ms.x,
                                    start_y: ms.y,
                                };
                                return MouseAction::Damage(old_bounds.union(new_bounds));
                            }
                            return MouseAction::CursorOnly;
                        }
                        win.x = (ms.x - ox).clamp(0, (sw - 120).max(0));
                        win.y = (ms.y - oy).clamp(0, (sh - TASKBAR_H - TITLEBAR_H).max(0));
                        let new_bounds = win.bounds_with_shadow();
                        return MouseAction::Damage(old_bounds.union(new_bounds));
                    }
                    return MouseAction::None;
                }
                self.drag = DragState::None;
            }
            DragState::ResizeWindow {
                idx,
                edges,
                start_x,
                start_y,
                orig_x,
                orig_y,
                orig_w,
                orig_h,
            } => {
                if left_now {
                    if moved {
                        let old_bounds = self.windows[idx].bounds_with_shadow();
                        let work_h = (sh - TASKBAR_H).max(260);
                        let dx = ms.x - start_x;
                        let dy = ms.y - start_y;
                        let win = &mut self.windows[idx];
                        let min_w = win.min_w.min(sw);
                        let min_h = win.min_h.min(work_h);

                        let mut nx = orig_x;
                        let mut ny = orig_y;
                        let mut nw = orig_w;
                        let mut nh = orig_h;

                        if edges.right {
                            nw = (orig_w + dx).clamp(min_w, (sw - orig_x).max(min_w));
                        }
                        if edges.left {
                            let right_edge = orig_x + orig_w;
                            nw = (orig_w - dx).clamp(min_w, right_edge.max(min_w));
                            nx = (right_edge - nw).max(0);
                            nw = right_edge - nx;
                        }
                        if edges.bottom {
                            nh = (orig_h + dy).clamp(min_h, (work_h - orig_y).max(min_h));
                        }
                        if edges.top {
                            let bot_edge = orig_y + orig_h;
                            nh = (orig_h - dy).clamp(min_h, bot_edge.max(min_h));
                            ny = (bot_edge - nh).max(0);
                            nh = bot_edge - ny;
                        }

                        if nx != win.x || ny != win.y || nw != win.w || nh != win.h {
                            win.x = nx;
                            win.y = ny;
                            win.w = nw;
                            win.h = nh;
                            let new_bounds = win.bounds_with_shadow();
                            return MouseAction::Damage(old_bounds.union(new_bounds));
                        }
                        return MouseAction::CursorOnly;
                    }
                    return MouseAction::None;
                }
                self.drag = DragState::None;
                self.hover = self.hit_test_hover(ms.x, ms.y, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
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
                    self.hover = self.hit_test_hover(ms.x, ms.y, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
                    return MouseAction::Damage(DirtyRect::new(0, 0, sw, tb_y));
                }
                // Plain click on an icon -> open the app
                let w = DESKTOP_APPS[slot].0;
                let pf = self.focused;
                self.raise_window(w);
                self.hover = self.hit_test_hover(ms.x, ms.y, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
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
                    self.hover = self.hit_test_hover(ms.x, ms.y, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
                    return MouseAction::Damage(tb_rect);
                }
                let pf = self.focused;
                let before = self.windows[win_idx].bounds_with_shadow();
                self.taskbar_activate(win_idx);
                self.hover = self.hit_test_hover(ms.x, ms.y, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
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

        // ---------------- Right click -> Mine Sweeper flag or context menus ----------------
        if right_down {
            let px = ms.x;
            let py = ms.y;

            // Direct right-click flag placement inside Mine Sweeper
            if self.windows[7].contains(px, py)
                && !self.start_open
                && !self.audio_flyout
                && !self.ctx_menu.open
                && !games.in_hub
                && games.active == GameTab::Mines
                && self.top_visible_window() == Some(7)
            {
                let win = self.windows[7];
                let bx = win.x + 14;
                let by = win.y + TITLEBAR_H + 10;
                let bw = win.w - 28;
                let bh = win.h - TITLEBAR_H - 20;
                let (changed, _) = games.handle_click_ext(px, py, bx, by, bw, bh, true);
                if changed {
                    return MouseAction::Damage(win.bounds_with_shadow());
                }
            }

            let target = self.hit_test_hover(px, py, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
            let mut d = self.ctx_menu.rect();
            let was_menu_open = self.ctx_menu.open;
            self.close_ctx_menu();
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
                d = d.union(self.start_menu_rect(sh).expand(28));
                self.set_start_open(false);
            }
            if self.audio_flyout {
                d = d.union(self.audio_flyout_rect(sw, sh).expand(24));
                self.set_audio_flyout(false);
            }
            let over_popup = (in_start && !keep_start) || in_flyout;
            if !over_popup && self.open_context_menu(target, px, py, sw, sh) {
                d = d.union(self.ctx_menu.rect());
            }
            self.hover = self.hit_test_hover(px, py, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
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
                self.close_ctx_menu();
                if let Some(i) = hit {
                    let action = self.ctx_menu.items[i].action;
                    if self.start_open {
                        d = d.union(self.start_menu_rect(sh).expand(28));
                        self.set_start_open(false);
                    }
                    d = d.union(self.run_context_action(action, sw, sh, games));
                }
                self.hover = self.hit_test_hover(px, py, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
                return MouseAction::Damage(d.union(tb_rect));
            }

            // Clipboard Manager popup mouse click
            if clipboard_mgr().open {
                let cr = clipboard_mgr().rect(sw, sh, TASKBAR_H);
                if pt_in(px, py, cr.x0, cr.y0, cr.width(), cr.height()) {
                    if let Some(hit) = clipboard_mgr().hit_test(px, py, sw, sh, TASKBAR_H) {
                        if hit == usize::MAX {
                            clipboard_mgr().clear();
                            self.show_toast("Clipboard cleared", self.tone_color(Tone::Neutral));
                            return MouseAction::Damage(cr.expand(24));
                        } else {
                            clipboard_mgr().promote(hit);
                            clipboard_mgr().open = false;
                            let clip_txt = clipboard_mgr().current();
                            let mut d = cr.expand(24);
                            if let Some(fi) = self.top_visible_window() {
                                let pasted = match fi {
                                    0 => term.paste_text(clip_txt),
                                    4 => notes.paste_text(clip_txt),
                                    5 => calc.paste_text(clip_txt),
                                    11 => converter_app().paste_text(clip_txt),
                                    _ => false,
                                };
                                if pasted {
                                    self.show_toast("Pasted from clipboard", self.tone_color(Tone::Accent));
                                    d = d.union(self.windows[fi].bounds_with_shadow());
                                }
                            }
                            return MouseAction::Damage(d);
                        }
                    }
                    return MouseAction::Damage(cr.expand(24));
                } else {
                    clipboard_mgr().open = false;
                    return MouseAction::Damage(cr.expand(24));
                }
            }

            // Audio flyout
            if self.audio_flyout {
                let fr = self.audio_flyout_rect(sw, sh);
                if pt_in(px, py, fr.x0, fr.y0, fr.width(), fr.height()) {
                    match self.flyout_hit(px, py, sw, sh) {
                        HoverTarget::AudioFlyoutSlider => {
                            let sl = self.flyout_slider_rect(sw, sh);
                            let pct = Ui::slider_pct_from_x(sl, px);
                            self.apply_slider_value(2, pct, tel);
                            self.drag = DragState::Slider { kind: 2, track: sl };
                        }
                        HoverTarget::AudioFlyoutBtn(0) => audio_toggle_mute(tel),
                        HoverTarget::AudioFlyoutBtn(1) => audio_test_chime(tel),
                        HoverTarget::AudioFlyoutBtn(2) => {
                            self.set_audio_flyout(false);
                            self.settings_tab = SettingsTab::Sound;
                            self.raise_window(3);
                            self.hover = self.hit_test_hover(px, py, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
                            return MouseAction::Damage(full);
                        }
                        _ => {}
                    }
                    return MouseAction::Damage(fr.expand(24).union(tb_rect));
                }
                self.set_audio_flyout(false);
                damage = damage.union(fr.expand(24));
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
                            return MouseAction::Damage(sm.expand(12));
                        }
                        HoverTarget::StartApp(r) => {
                            let (list, n) = self.start_filtered();
                            if r < n {
                                let w = DESKTOP_APPS[list[r]].0;
                                self.raise_window(w);
                                self.set_start_open(false);
                                self.hover = self.hit_test_hover(px, py, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
                                return MouseAction::Damage(full);
                            }
                        }
                        HoverTarget::StartQuick(i) => {
                            self.settings_tab = START_QUICK[i].1;
                            self.raise_window(3);
                            self.set_start_open(false);
                            self.hover = self.hit_test_hover(px, py, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
                            return MouseAction::Damage(full);
                        }
                        HoverTarget::StartLock => {
                            self.set_start_open(false);
                            login_overlay().lock();
                            return MouseAction::Damage(full);
                        }
                        HoverTarget::StartReboot => return MouseAction::Power(PowerAction::Reboot),
                        HoverTarget::StartShutdown => return MouseAction::Power(PowerAction::Shutdown),
                        _ => {}
                    }
                    return MouseAction::None;
                }
                self.set_start_open(false);
                damage = damage.union(sm.expand(28));
                if py >= tb_y + 7 && py < tb_y + 43 && px >= 12 && px < 114 {
                    return MouseAction::Damage(damage.union(tb_rect));
                }
            }

            // Taskbar
            if py >= tb_y {
                match self.hit_test_hover(px, py, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel) {
                    HoverTarget::TaskbarStart => {
                        self.set_start_open(true);
                        return MouseAction::Damage(
                            damage.union(self.start_menu_rect(sh).expand(28)).union(tb_rect),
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
                    HoverTarget::TaskbarBattery => {
                        if let Ok(p) = sys::power_info() {
                            tel.power = p;
                        }
                        self.settings_tab = SettingsTab::Power;
                        self.raise_window(3);
                        return MouseAction::Damage(full);
                    }
                    HoverTarget::TaskbarAudio => {
                        self.set_audio_flyout(true);
                        refresh_audio(tel);
                        return MouseAction::Damage(
                            damage.union(self.audio_flyout_rect(sw, sh).expand(24)).union(tb_rect),
                        );
                    }
                    HoverTarget::TaskbarNet => {
                        let eth_online = tel.net.present != 0 && tel.net.link_up != 0 && tel.net.ip != [0; 4];
                        self.settings_tab = if tel.wifi.present != 0 && !eth_online {
                            SettingsTab::Wifi
                        } else {
                            SettingsTab::Network
                        };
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

            // Windows (top-most first, including 3px outer resize bezel)
            let zo = self.z_order;
            for &idx in zo.iter().rev() {
                if !self.windows[idx].is_visible() {
                    continue;
                }
                let edges = self.windows[idx].resize_edges(px, py);
                if !edges.any() && !self.windows[idx].contains(px, py) {
                    continue;
                }
                if self.windows[idx].close_btn_contains(px, py)
                    || self.windows[idx].max_btn_contains(px, py)
                    || self.windows[idx].min_btn_contains(px, py)
                {
                    let wb = self.windows[idx].bounds_with_shadow().expand(26);
                    if self.windows[idx].close_btn_contains(px, py) {
                        self.close_window(idx, games);
                    } else if self.windows[idx].max_btn_contains(px, py) {
                        self.raise_window(idx);
                        self.toggle_maximize(idx, sw, sh);
                    } else {
                        self.minimize_window(idx);
                    }
                    let after = self.windows[idx].bounds_with_shadow();
                    self.hover = self.hit_test_hover(px, py, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
                    return MouseAction::Damage(
                        damage
                            .union(wb)
                            .union(after)
                            .union(self.windows[self.focused].bounds_with_shadow())
                            .union(tb_rect),
                    );
                }
                let prev_focus = self.focused;
                self.raise_window(idx);

                if edges.any() {
                    let w = self.windows[idx];
                    self.drag = DragState::ResizeWindow {
                        idx,
                        edges,
                        start_x: px,
                        start_y: py,
                        orig_x: w.x,
                        orig_y: w.y,
                        orig_w: w.w,
                        orig_h: w.h,
                    };
                } else if self.windows[idx].titlebar_contains(px, py) {
                    let now = sys::clock_monotonic();
                    if self.last_title_click_win == idx
                        && now.saturating_sub(self.last_title_click_ns) < 420_000_000
                    {
                        let old_b = self.windows[idx].bounds_with_shadow();
                        self.toggle_maximize(idx, sw, sh);
                        self.last_title_click_ns = 0;
                        self.last_title_click_win = usize::MAX;
                        let new_b = self.windows[idx].bounds_with_shadow();
                        return MouseAction::Damage(damage.union(old_b).union(new_b).union(tb_rect));
                    }
                    self.last_title_click_ns = now;
                    self.last_title_click_win = idx;
                    self.drag = DragState::Window {
                        idx,
                        ox: px - self.windows[idx].x,
                        oy: py - self.windows[idx].y,
                        start_x: px,
                        start_y: py,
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
                            let rect = Rect::new(bx, by, bw, bh);
                            let data = TaskMgrViewData {
                                apps: &apps,
                                sys: &tel.sys,
                                gpu: &tel.gpu,
                                net: &tel.net,
                                audio: &tel.audio,
                                tasks: &tel.tasks,
                                task_count: tel.task_count,
                                drivers: &tel.drivers,
                                driver_count: tel.driver_count,
                                devices: &tel.devices,
                                device_count: tel.device_count,
                            };
                            if let Some(id) = taskmgr.hit_test(&self.style, &data, rect, px, py) {
                                if let TaskMgrAction::EndApp(w) = taskmgr.handle_action(id, &apps) {
                                    let wb = self.windows[w].bounds_with_shadow().expand(26);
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
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = files_app().hit_test(&self.style, rect, px, py) {
                                let eff = files_app().handle_action(id);
                                damage = damage.union(self.apply_app_effect(eff, sw, sh));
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
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = notes.hit_test(&self.style, rect, px, py) {
                                let eff = notes.handle_action(id);
                                tel.refresh();
                                damage = damage.union(self.apply_app_effect(eff, sw, sh));
                            }
                        }
                        AppKind::Calculator => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(WidgetId(k)) = calc.hit_test(&self.style, rect, px, py) {
                                calc.press_key(k);
                            }
                        }
                        AppKind::Clock => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = clock.hit_test(&self.style, &tel.rtc, rect, px, py) {
                                clock.click_action(id);
                            }
                        }
                        AppKind::Games => {
                            let (_, meta) = games.handle_click_ext(px, py, bx, by, bw, bh, false);
                            if let Some((title, accent)) = meta {
                                self.windows[7].title = title;
                                self.windows[7].accent = accent;
                            }
                        }
                        AppKind::Paint => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if paint_app().canvas_contains(&self.style, rect, px, py) {
                                paint_app().end_stroke();
                                paint_app().paint_at(&self.style, rect, px, py);
                                self.drag = DragState::PaintCanvas;
                            } else if let Some(id) = paint_app().hit_test(&self.style, rect, px, py) {
                                let eff = paint_app().handle_action(id);
                                damage = damage.union(self.apply_app_effect(eff, sw, sh));
                            }
                        }
                        AppKind::Security => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = security_app().hit_test(&self.style, rect, px, py) {
                                let eff = security_app().handle_action(id);
                                damage = damage.union(self.apply_app_effect(eff, sw, sh));
                            }
                        }
                        AppKind::Calendar => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = calendar_app().hit_test(&self.style, &tel.rtc, rect, px, py) {
                                calendar_app().handle_action(id, &tel.rtc);
                            }
                        }
                        AppKind::Converter => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = converter_app().hit_test(&self.style, rect, px, py) {
                                converter_app().handle_action(id);
                            }
                        }
                        AppKind::Browser => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = browser_app().hit_test(&self.style, rect, px, py) {
                                let eff = browser_app().handle_action(id);
                                damage = damage.union(self.apply_app_effect(eff, sw, sh));
                            }
                        }
                        AppKind::Office => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = office_app().hit_test(&self.style, rect, px, py) {
                                let eff = office_app().handle_action(id);
                                damage = damage.union(self.apply_app_effect(eff, sw, sh));
                            }
                        }
                        AppKind::Store => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = store_app().hit_test(&self.style, rect, px, py) {
                                match store_app().handle_action(id) {
                                    StoreOutcome::Effect(eff) => {
                                        damage = damage.union(self.apply_app_effect(eff, sw, sh));
                                    }
                                    StoreOutcome::LaunchWindow(w, eff) => {
                                        self.raise_window(w);
                                        damage = damage
                                            .union(self.windows[w].bounds_with_shadow().expand(26))
                                            .union(self.apply_app_effect(eff, sw, sh));
                                    }
                                }
                            }
                        }
                        AppKind::Updater => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = updater_app().hit_test(&self.style, rect, px, py) {
                                let eff = updater_app().handle_action(id, tel.sys.live_media_mode != 0);
                                damage = damage.union(self.apply_app_effect(eff, sw, sh));
                            }
                        }
                        AppKind::Installer => {
                            let rect = Rect::new(bx, by, bw, bh);
                            if let Some(id) = installer_app().hit_test(&self.style, rect, px, py) {
                                let eff = installer_app().handle_action(id);
                                tel.refresh();
                                damage = damage.union(self.apply_app_effect(eff, sw, sh));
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
            let new_hover = self.hit_test_hover(ms.x, ms.y, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel);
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
            || self.start_anim.is_visible()
            || self.audio_anim.is_visible()
            || self.ctx_anim.is_visible()
            || self.win_anim.iter().any(|a| a.is_active())
            || self.z_order[NUM_APPS - 1] != 7
        {
            return false;
        }
        let win = &self.windows[7];
        if self.toast.is_visible() {
            let td = self.toast_dirty_rect(comp.width, comp.height);
            if td.intersects(win.x, win.y, win.w, win.h) {
                return false;
            }
        }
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
        let tab_acc = if w == 3 { pal.accent } else { win.accent };
        if comp.is_metro() {
            if lifted {
                comp.fill_rounded_rect_r(bx + 2, tb_y + 9, TB_TAB_W, 36, 7, 0x000000, 62);
            }
            if active || hovered || lifted || win.open {
                let bg = if active || lifted {
                    if pal.is_light { 0xFFFFFF } else { 0x242B3A }
                } else if hovered {
                    if pal.is_light { 0xFFFFFF } else { 0x1E2534 }
                } else if pal.is_light {
                    0xF1F5F9
                } else {
                    0x171D2B
                };
                let a = if comp.has_translucency() {
                    if active || lifted { 225 } else if hovered { 190 } else { 155 }
                } else {
                    255
                };
                comp.fill_rounded_rect_r(bx, tb_y + 7, TB_TAB_W, 36, 7, bg, a);
                if active || lifted || hovered {
                    comp.stroke_rounded_rect_r(
                        bx,
                        tb_y + 7,
                        TB_TAB_W,
                        36,
                        7,
                        if active || lifted { tab_acc } else { pal.divider },
                        if active || lifted { 225 } else { 190 },
                    );
                }
            }
            let icol = if active {
                tab_acc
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
                    comp.fill_rounded_rect_r(bx + TB_TAB_W / 2 - 7, tb_y + 40, 14, 3, 2, pal.text_muted, 220);
                } else if active {
                    let iw = 44;
                    comp.fill_rounded_rect_r(bx + (TB_TAB_W - iw) / 2, tb_y + 40, iw, 3, 2, tab_acc, 255);
                } else {
                    comp.fill_rounded_rect_r(bx + (TB_TAB_W - 18) / 2, tb_y + 40, 18, 3, 2, tab_acc, 200);
                }
            }
            return;
        }
        if lifted {
            comp.fill_rounded_rect(bx + 2, tb_y + 10, TB_TAB_W, 36, 0x000000, 75);
        }
        if active || hovered || lifted || win.open {
            if comp.is_transparent() {
                // Pure clear crystal glass taskbar pill (zero milky white fill!)
                let depth_a = if active || lifted {
                    if pal.is_light { 14u32 } else { 44u32 }
                } else if hovered {
                    if pal.is_light { 10u32 } else { 32u32 }
                } else if pal.is_light {
                    6u32
                } else {
                    20u32
                };
                comp.fill_rounded_rect_r(bx, tb_y + 7, TB_TAB_W, 36, 7, 0x050A14, depth_a);
                if active || hovered || lifted {
                    comp.draw_glass_pill_glow(
                        bx,
                        tb_y + 7,
                        TB_TAB_W,
                        36,
                        tab_acc,
                        if active || lifted { 96 } else { 64 },
                    );
                }
                // Minor Crystal Glass upper white shine + 1px bright specular bevel
                comp.fill_rounded_rect_r(
                    bx + 2,
                    tb_y + 8,
                    TB_TAB_W - 4,
                    12,
                    5,
                    0xFFFFFF,
                    if active || hovered { 34 } else { 18 },
                );
                comp.fill_rect_alpha(
                    bx + 7,
                    tb_y + 8,
                    TB_TAB_W - 14,
                    1,
                    0xFFFFFF,
                    if active || hovered { 155 } else { 98 },
                );
            } else {
                comp.fill_rounded_rect_r(bx, tb_y + 7, TB_TAB_W, 36, 7, pal.btn_base, 235);
            }
            comp.stroke_rounded_rect_r(
                bx,
                tb_y + 7,
                TB_TAB_W,
                36,
                7,
                if lifted || active {
                    tab_acc
                } else if hovered {
                    0xFFFFFF
                } else if pal.is_light {
                    0x334155
                } else {
                    0x475569
                },
                if active || lifted || hovered { 205 } else { 125 },
            );
        }
        let icol = if active {
            tab_acc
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
                comp.fill_rounded_rect_r(bx + TB_TAB_W / 2 - 6, tb_y + 41, 12, 2, 1, pal.text_muted, 210);
            } else {
                let iw = if active { 46 } else { 18 };
                let ix = bx + (TB_TAB_W - iw) / 2;
                comp.fill_rounded_rect_r(
                    ix,
                    tb_y + 40,
                    iw,
                    3,
                    1,
                    tab_acc,
                    if active { 255 } else { 185 },
                );
                if active {
                    comp.fill_rect_alpha(ix + 6, tb_y + 40, iw - 12, 1, 0xFFFFFF, 115);
                }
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

        // Full-screen Animated Screensaver or Hardware Screen Blank takes over cleanly
        if screensaver().is_engaged() {
            screensaver().render(comp, tel.rtc, &tel.power);
            comp.commit_frame(clip, -64, -64);
            return;
        }

        // Full-screen Lock / Login Screen overlay takes over rendering cleanly
        if login_overlay().locked {
            login_overlay().render(comp, &tel.rtc, &tel.power, &tel.wifi, &tel.net);
            comp.commit_frame(clip, self.mouse.x, self.mouse.y);
            return;
        }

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
                let kbd_sel = self.kbd_desktop_idx == Some(slot);
                draw_desktop_icon(
                    comp,
                    ix,
                    iy,
                    icon,
                    label,
                    col,
                    self.hover == HoverTarget::DesktopTile(slot) || kbd_sel,
                    false,
                );
                if kbd_sel {
                    comp.stroke_rounded_rect_r(ix - 2, iy - 2, ICON_W + 4, ICON_H + 4, 10, pal.accent, 245);
                    comp.stroke_rounded_rect_r(ix - 1, iy - 1, ICON_W + 2, ICON_H + 2, 9, 0xFFFFFF, 170);
                }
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

        // 2. Windows in Z-order (with smooth open / minimize / close animations)
        for &idx in &self.z_order {
            let win = &self.windows[idx];
            let anim = self.win_anim[idx];
            let visible = win.is_visible();
            let exiting = anim.is_exiting();
            if !visible && !exiting {
                continue;
            }
            let (y_off, opacity) = match anim.kind {
                WinAnimKind::Open if visible => {
                    let p = anim.progress.clamp(40, 255);
                    ((((255 - p) * 16) / 255) as i32, p)
                }
                WinAnimKind::Minimize => {
                    let p = anim.progress.min(230);
                    ((((230 - p) * 22) / 230) as i32, p)
                }
                WinAnimKind::Close => {
                    let p = anim.progress.min(230);
                    ((((230 - p) * 10) / 230) as i32, p)
                }
                _ => (0, 255),
            };
            if opacity == 0 {
                continue;
            }
            let wy = win.y + y_off;
            let wb = DirtyRect::new(win.x - 10, wy - 4, win.w + 20, win.h + 22);
            if !clip.intersects(wb.x0, wb.y0, wb.width(), wb.height()) {
                continue;
            }
            let is_focused = visible && idx == self.focused;
            let win_accent = if idx == 3 { pal.accent } else { win.accent };
            comp.draw_glass_window_chrome_alpha(
                win.x,
                wy,
                win.w,
                win.h,
                TITLEBAR_H,
                win_accent,
                is_focused,
                win.maximized,
                visible && self.hover == HoverTarget::WinTitle(idx),
                visible && self.hover == HoverTarget::WinMin(idx),
                visible && self.hover == HoverTarget::WinMax(idx),
                visible && self.hover == HoverTarget::WinClose(idx),
                win.icon,
                win.title,
                opacity,
            );

            if !visible || opacity < 115 {
                continue;
            }

            let bx = win.x + 14;
            let by = wy + TITLEBAR_H + 10;
            let bw = win.w - 28;
            let bh = win.h - TITLEBAR_H - 20;
            match win.kind {
                AppKind::Terminal => render_terminal(comp, term, bx, by, bw, bh, is_focused),
                AppKind::Activity => {
                    let apps = self.app_summaries();
                    let hb = match self.hover {
                        HoverTarget::TaskMgrWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let data = TaskMgrViewData {
                        apps: &apps,
                        sys: &tel.sys,
                        gpu: &tel.gpu,
                        net: &tel.net,
                        audio: &tel.audio,
                        tasks: &tel.tasks,
                        task_count: tel.task_count,
                        drivers: &tel.drivers,
                        driver_count: tel.driver_count,
                        devices: &tel.devices,
                        device_count: tel.device_count,
                    };
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| taskmgr.view(&data, ui));
                }
                AppKind::Files => {
                    let hb = match self.hover {
                        HoverTarget::FilesWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| files_app().view(ui));
                }
                AppKind::Settings => {
                    let hb = match self.hover {
                        HoverTarget::SettingsWidget(id) => Some(id),
                        _ => None,
                    };
                    let data = self.settings_data(net_ui, tel);
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| settings_app::view_settings(&data, ui));
                }
                AppKind::Notes => {
                    let hb = match self.hover {
                        HoverTarget::NotesWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| notes.view(ui, is_focused));
                }
                AppKind::Calculator => {
                    let hk = match self.hover {
                        HoverTarget::CalcWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hk, kf, |ui| calc.view(ui));
                }
                AppKind::Clock => {
                    let hb = match self.hover {
                        HoverTarget::ClockWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| clock.view(&tel.rtc, ui));
                }
                AppKind::Games => {
                    let hb = match self.hover {
                        HoverTarget::GamesBtn(i) => Some(i),
                        _ => None,
                    };
                    games.render(comp, bx, by, bw, bh, hb);
                }
                AppKind::Paint => {
                    let hb = match self.hover {
                        HoverTarget::PaintWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| paint_app().view(ui));
                }
                AppKind::Security => {
                    let hb = match self.hover {
                        HoverTarget::SecurityWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| security_app().view(ui));
                }
                AppKind::Calendar => {
                    let hb = match self.hover {
                        HoverTarget::CalendarWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| calendar_app().view(&tel.rtc, ui));
                }
                AppKind::Converter => {
                    let hb = match self.hover {
                        HoverTarget::ConverterWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| converter_app().view(ui));
                }
                AppKind::Browser => {
                    let hb = match self.hover {
                        HoverTarget::BrowserWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| browser_app().view(ui));
                }
                AppKind::Office => {
                    let hb = match self.hover {
                        HoverTarget::OfficeWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| office_app().view(ui));
                }
                AppKind::Store => {
                    let hb = match self.hover {
                        HoverTarget::StoreWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| store_app().view(ui));
                }
                AppKind::Updater => {
                    let hb = match self.hover {
                        HoverTarget::UpdaterWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| {
                        updater_app().view_with_mode(ui, tel.sys.live_media_mode != 0)
                    });
                }
                AppKind::Installer => {
                    let hb = match self.hover {
                        HoverTarget::InstallerWidget(id) => Some(id),
                        _ => None,
                    };
                    let rect = Rect::new(bx, by, bw, bh);
                    let kf = if is_focused { self.kbd_widget[idx] } else { None };
                    Ui::render_with_focus(comp, rect, hb, kf, |ui| installer_app().view(ui));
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

        // 4. Start menu (with cubic ease-out slide + fade)
        if self.start_anim.is_visible() {
            self.render_start_menu(comp, clip, sh);
        }

        // 5. Audio flyout (with cubic ease-out slide + fade)
        if self.audio_anim.is_visible() {
            self.render_audio_flyout(comp, clip, sw, sh, tel);
        }

        // 5B. Floating Crystal Glass Clipboard Manager popup (Alt+V)
        if clipboard_mgr().open {
            clipboard_mgr().render(comp, clip, sw, sh, TASKBAR_H);
        }

        // 5C. Floating Crystal Glass Run Dialog (Super+R / Alt+F2)
        if run_dialog().open {
            run_dialog().render(comp, clip, sw, sh, TASKBAR_H);
        }

        // 6. Floating Crystal Glass notification toast
        if self.toast.is_visible() {
            self.render_toast(comp, clip, sw, sh);
        }

        // 7. Taskbar (include 8px above tb_y for the circular Crystal Start Orb aura)
        if clip.intersects(0, tb_y - 8, sw, TASKBAR_H + 8) {
            self.render_taskbar(comp, sw, tb_y, tel);
        }

        // 8. Context menu (top-most, smooth height unfurl + fade)
        if self.ctx_anim.is_visible() && self.ctx_menu.count > 0 {
            let m = &self.ctx_menu;
            let p = self.ctx_anim.progress;
            let anim_h = ((m.h * (165 + ((p * 90) / 255) as i32)) / 255).max(16);
            if clip.intersects(m.x - 8, m.y - 6, m.w + 18, m.h + 18) {
                let sa = ((if pal.is_light { 34u32 } else { 78u32 }) * p) >> 8;
                comp.fill_rounded_rect_r(m.x - 4, m.y + 4, m.w + 8, anim_h + 7, 13, 0x040812, sa);
                let ctx_border = if pal.is_light { 0x334155 } else { pal.divider };
                comp.draw_glass_panel_opacity(
                    m.x,
                    m.y,
                    m.w,
                    anim_h,
                    pal.menu_tint,
                    0,
                    true,
                    ctx_border,
                    p,
                );
                if comp.is_transparent() {
                    comp.fill_rounded_rect_r(
                        m.x + 2,
                        m.y + 2,
                        (m.w - 4).max(0),
                        (anim_h - 4).max(0),
                        8,
                        0x050A14,
                        ((if pal.is_light { 6u32 } else { 30u32 }) * p) >> 8,
                    );
                }
                if p >= 96 {
                    for i in 0..m.count {
                        let it = m.items[i];
                        let iy = m.item_y(i);
                        if iy + 24 > m.y + anim_h {
                            break;
                        }
                        if it.sep_before {
                            comp.fill_rect_alpha(m.x + 10, iy - 4, m.w - 20, 1, pal.divider, 160);
                        }
                        let hov = self.ctx_menu.open && self.hover == HoverTarget::ContextItem(i);
                        if hov {
                            if comp.is_metro() {
                                comp.fill_rounded_rect_r(m.x + 5, iy, m.w - 10, 26, 6, pal.accent, 240);
                            } else {
                                comp.fill_rounded_rect(m.x + 5, iy, m.w - 10, 26, pal.accent, 230);
                                comp.fill_rect_alpha(m.x + 7, iy + 1, m.w - 14, 11, 0xFFFFFF, 58);
                            }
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
        }

        comp.commit_frame(clip, self.mouse.x, self.mouse.y);
    }

    fn render_start_menu(&self, comp: &mut FluxCompositor, clip: DirtyRect, sh: i32) {
        let pal = comp.palette();
        let p = self.start_anim.progress;
        if p == 0 {
            return;
        }
        let base = self.start_menu_rect(sh);
        let y_off = (((255 - p) * 24) / 255) as i32;
        let sm = DirtyRect::new(base.x0, base.y0 + y_off, base.width(), base.height());
        if !clip.intersects(sm.x0 - 10, sm.y0 - 8, sm.width() + 20, sm.height() + 20) {
            return;
        }
        let metro = comp.is_metro();
        let s1 = ((if pal.is_light { 20u32 } else { 42u32 }) * p) >> 8;
        let s2 = ((if pal.is_light { 38u32 } else { 82u32 }) * p) >> 8;
        if metro {
            comp.fill_rounded_rect_r(sm.x0 - 7, sm.y0 + 6, sm.width() + 14, sm.height() + 12, 16, 0x040812, s1);
            comp.fill_rounded_rect_r(sm.x0 - 3, sm.y0 + 3, sm.width() + 6, sm.height() + 6, 13, 0x000000, s2);
            comp.draw_acrylic_panel(sm.x0, sm.y0, sm.width(), sm.height(), 12, pal.menu_tint, pal.card_border, p);
            comp.fill_rounded_rect_r(sm.x0 + 12, sm.y0 + 1, sm.width() - 24, 3, 2, pal.accent, p);
        } else {
            comp.fill_rounded_rect_r(sm.x0 - 7, sm.y0 + 6, sm.width() + 14, sm.height() + 12, 15, 0x040812, s1);
            comp.fill_rounded_rect_r(sm.x0 - 3, sm.y0 + 3, sm.width() + 6, sm.height() + 6, 13, 0x000000, s2);
            let sm_border = if pal.is_light { 0x334155 } else { pal.divider };
            comp.draw_glass_panel_opacity(
                sm.x0,
                sm.y0,
                sm.width(),
                sm.height(),
                pal.menu_tint,
                0,
                true,
                sm_border,
                p,
            );
            if comp.is_transparent() {
                comp.fill_rounded_rect_r(
                    sm.x0 + 2,
                    sm.y0 + 2,
                    (sm.width() - 4).max(0),
                    (sm.height() - 4).max(0),
                    8,
                    0x050A14,
                    ((if pal.is_light { 6u32 } else { 30u32 }) * p) >> 8,
                );
            }
        }

        if p < 92 {
            return;
        }

        // Header (ZirvOS Faceted Prism Emblem + global version + orange BETA pill + live counter)
        let mut tb_v = [0u8; 28];
        let mut tw_v = BufWriter::new(&mut tb_v);
        let _ = write!(tw_v, "ZirvOS {}", zirvos_abi::ZIRVOS_VERSION_SHORT);
        let title_str = core::str::from_utf8(tw_v.as_bytes()).unwrap_or("ZirvOS");
        let zw = font_ui_15().measure_str(title_str);
        if comp.is_transparent() {
            let hdr_clip = DirtyRect::new(sm.x0 + 2, sm.y0 + 2, sm.width() - 4, 44);
            comp.draw_title_glow(sm.x0 + 48, sm.y0 + 16, zw, 16, hdr_clip, p, true);
        }
        comp.draw_zirvos_mark(sm.x0 + 16, sm.y0 + 12, 24, pal.accent, false);
        comp.draw_ui(
            sm.x0 + 48,
            sm.y0 + 16,
            title_str,
            if comp.is_transparent() { 0x0B1220 } else { pal.text_primary },
        );
        comp.draw_beta_badge(sm.x0 + 48 + zw + 8, sm.y0 + 14);
        let open_n = self.windows.iter().filter(|w| w.open).count();
        let mut hb = [0u8; 40];
        let mut hw = BufWriter::new(&mut hb);
        let _ = write!(hw, "{} running  |  {} apps", open_n, NUM_APPS);
        if let Ok(s) = core::str::from_utf8(hw.as_bytes()) {
            let tw = font_ui_15().measure_str(s);
            comp.draw_ui(sm.x1 - 18 - tw, sm.y0 + 16, s, pal.text_muted);
        }
        comp.fill_rect_alpha(
            sm.x0 + 1,
            sm.y0 + 48,
            sm.width() - 2,
            1,
            if metro { pal.divider } else { 0xFFFFFF },
            if metro { 255 } else { 62 },
        );

        // Sidebar (translucent Mica rail in Modern Metro vs clear glass depth in Crystal Glass)
        let side_h = sm.height() - 49 - 58;
        if metro {
            comp.fill_rect_alpha(
                sm.x0 + 1,
                sm.y0 + 49,
                START_SIDEBAR_W,
                side_h,
                pal.sidebar_bg,
                if comp.has_translucency() { if pal.is_light { 135 } else { 150 } } else { 255 },
            );
            comp.fill_rect_alpha(sm.x0 + START_SIDEBAR_W, sm.y0 + 49, 1, side_h, pal.divider, 185);
        } else if comp.is_transparent() {
            comp.fill_rect_alpha(
                sm.x0 + 1,
                sm.y0 + 49,
                START_SIDEBAR_W,
                side_h,
                0x050A14,
                if pal.is_light { 16 } else { 42 },
            );
            comp.fill_rect_alpha(sm.x0 + START_SIDEBAR_W, sm.y0 + 49, 1, side_h, 0xFFFFFF, 58);
        } else {
            comp.fill_rect_alpha(sm.x0 + 1, sm.y0 + 49, START_SIDEBAR_W, side_h, pal.sidebar_bg, 108);
            comp.fill_rect_alpha(sm.x0 + START_SIDEBAR_W, sm.y0 + 49, 1, side_h, 0xFFFFFF, 58);
        }
        let kbd_t = self.start_focus_target();
        for (i, &label) in START_CATS.iter().enumerate() {
            let (x, y, w) = (sm.x0 + 12, sm.y0 + 60 + (i as i32) * 40, START_SIDEBAR_W - 24);
            let active = self.start_cat == i;
            let kbd_f = kbd_t == Some(HoverTarget::StartCat(i));
            let hov = self.start_open && (self.hover == HoverTarget::StartCat(i) || kbd_f);
            comp.draw_nav_rail_item(x, y, w, 34, pal.accent, active, hov);
            if kbd_f {
                comp.stroke_rounded_rect_r(x - 2, y - 2, w + 4, 38, 8, pal.accent, 245);
            }
            let lbl_col = if active {
                if pal.is_light { pal.accent } else { 0xFFFFFF }
            } else if hov {
                pal.text_primary
            } else {
                pal.text_secondary
            };
            comp.draw_ui_clipped(x + 14, y + 8, x + w - 4, label, lbl_col);
        }
        comp.draw_ui(sm.x0 + 20, sm.y0 + 234, "Settings", pal.text_muted);
        for (i, &(label, _)) in START_QUICK.iter().enumerate() {
            let (x, y, w) = (sm.x0 + 12, sm.y0 + 258 + (i as i32) * 36, START_SIDEBAR_W - 24);
            let kbd_f = kbd_t == Some(HoverTarget::StartQuick(i));
            let hov = self.start_open && (self.hover == HoverTarget::StartQuick(i) || kbd_f);
            if hov {
                if metro {
                    comp.fill_rounded_rect_r(x, y, w, 30, 6, pal.accent, if pal.is_light { 24 } else { 44 });
                    comp.fill_rounded_rect_r(x + 2, y + 5, 3, 20, 2, pal.accent, 255);
                } else if comp.is_transparent() {
                    comp.fill_rounded_rect_r(x, y, w, 30, 6, 0x050A14, 24);
                    comp.fill_rounded_rect_r(x + 2, y + 1, w - 4, 12, 4, 0xFFFFFF, 28);
                    comp.fill_rect_alpha(x + 6, y + 1, w - 12, 1, 0xFFFFFF, 130);
                    comp.stroke_rounded_rect_r(x, y, w, 30, 6, pal.accent, 155);
                } else {
                    comp.fill_rounded_rect_r(x, y, w, 30, 6, pal.btn_base, 225);
                    comp.stroke_rounded_rect_r(x, y, w, 30, 6, pal.btn_border, 150);
                }
            }
            if kbd_f {
                comp.stroke_rounded_rect_r(x - 2, y - 2, w + 4, 34, 8, pal.accent, 245);
            }
            comp.draw_ui(x + 14, y + 6, label, if hov { pal.text_primary } else { pal.text_secondary });
        }

        // Instant Search Bar (#26) + live math evaluator above the 2-column App Grid
        let (list, raw_n) = self.start_filtered();
        let n = raw_n.min(12);
        let lx = sm.x0 + START_SIDEBAR_W + 12;
        let lw = START_W - START_SIDEBAR_W - 24;
        let sb_y = sm.y0 + 58;
        comp.draw_input_box(lx, sb_y, lw, 32, pal.accent, self.start_search_len > 0, false);
        let q = self.start_search_str();
        if q.is_empty() {
            comp.draw_ui_clipped(lx + 12, sb_y + 7, lx + lw - 12, "Type to search apps or calculate (e.g. 12*8)...", pal.text_muted);
        } else {
            let mut qb = [0u8; 40];
            let mut qw = BufWriter::new(&mut qb);
            let _ = write!(qw, "Search: {}_", q);
            comp.draw_ui_clipped(
                lx + 12,
                sb_y + 7,
                lx + lw - 92,
                core::str::from_utf8(qw.as_bytes()).unwrap_or(q),
                pal.text_primary,
            );
            if let Some(val) = eval_simple_math(q) {
                let mut mb = [0u8; 32];
                let mut mw = BufWriter::new(&mut mb);
                let _ = write!(mw, "= {}", val);
                let ms = core::str::from_utf8(mw.as_bytes()).unwrap_or("");
                let mw_px = font_ui_15().measure_str(ms);
                comp.draw_ui(lx + lw - mw_px - 10, sb_y + 7, ms, pal.positive);
            }
        }

        // Compact 2-column App Grid (Modern Metro vibrant square Live Tiles vs Crystal Glass pills!)
        let gap = 10;
        let col_w = (lw - gap) / 2;
        let grid_y0 = sm.y0 + 100;
        for (r, &slot) in list.iter().take(n).enumerate() {
            let (w_idx, icon, label, sub, _cat, col) = DESKTOP_APPS[slot];
            let c = (r % 2) as i32;
            let row = (r / 2) as i32;
            let rx = lx + c * (col_w + gap);
            let ry = grid_y0 + row * START_ROW_H;
            let kbd_f = kbd_t == Some(HoverTarget::StartApp(r));
            let hov = self.start_open && (self.hover == HoverTarget::StartApp(r) || kbd_f);
            let running = self.windows[w_idx].open;
            if metro {
                let tile_bg = if hov {
                    if pal.is_light { 0xFFFFFF } else { 0x262F40 }
                } else if running {
                    if pal.is_light { 0xFFFFFF } else { 0x1D2534 }
                } else if pal.is_light {
                    0xFFFFFF
                } else {
                    pal.card_bg
                };
                let ta = if comp.has_translucency() {
                    if hov { 228 } else { 188 }
                } else {
                    255
                };
                comp.fill_rounded_rect_r(rx, ry, col_w, START_ROW_H - 6, 8, tile_bg, ta);
                comp.stroke_rounded_rect_r(
                    rx,
                    ry,
                    col_w,
                    START_ROW_H - 6,
                    8,
                    if hov || kbd_f { col } else if running { pal.accent } else { pal.card_border },
                    if hov || kbd_f { 240 } else { 180 },
                );
                // Smooth rounded Modern Metro colored icon tile with pure white glyph!
                comp.fill_rounded_rect_r(rx + 8, ry + 7, 32, 32, 8, col, 245);
                comp.draw_icon_18(icon, rx + 15, ry + 14, 0xFFFFFF);
                comp.draw_ui_clipped(rx + 48, ry + 5, rx + col_w - 18, label, pal.text_primary);
                comp.draw_ui_clipped(rx + 48, ry + 23, rx + col_w - 10, sub, pal.text_muted);
                if running {
                    comp.fill_circle_aa(rx + col_w - 11, ry + 14, 4, col, 245);
                } else if self.pinned_apps[w_idx] {
                    comp.fill_circle_aa(rx + col_w - 11, ry + 14, 3, pal.text_muted, 200);
                }
                continue;
            }
            if hov || running {
                if comp.is_transparent() {
                    comp.fill_rounded_rect_r(
                        rx,
                        ry,
                        col_w,
                        START_ROW_H - 6,
                        8,
                        0x050A14,
                        if hov { 26 } else { 14 },
                    );
                    if hov {
                        comp.draw_glass_pill_glow(rx, ry, col_w, START_ROW_H - 6, col, 65);
                        comp.fill_rounded_rect_r(rx + 2, ry + 1, col_w - 4, 14, 5, 0xFFFFFF, 32);
                    }
                    comp.fill_rect_alpha(rx + 8, ry + 1, col_w - 16, 1, 0xFFFFFF, if hov { 145 } else { 80 });
                } else {
                    comp.fill_rounded_rect_r(rx, ry, col_w, START_ROW_H - 6, 8, pal.btn_base, if hov { 225 } else { 150 });
                }
                comp.stroke_rounded_rect_r(
                    rx,
                    ry,
                    col_w,
                    START_ROW_H - 6,
                    8,
                    if hov { col } else { 0xFFFFFF },
                    if hov { 195 } else { 90 },
                );
            }
            if kbd_f {
                comp.stroke_rounded_rect_r(rx - 2, ry - 2, col_w + 4, START_ROW_H - 2, 10, pal.accent, 245);
            }
            let icol = if pal.is_light { col } else { zirv_flux::blend_rgb_fast(col, 0xE2E8F0, 100) };
            if comp.is_transparent() {
                comp.fill_rounded_rect_r(rx + 8, ry + 7, 32, 32, 8, 0x050A14, if pal.is_light { 34 } else { 76 });
                comp.fill_rounded_rect_r(rx + 10, ry + 8, 28, 11, 5, 0xFFFFFF, 32);
                comp.fill_rect_alpha(rx + 14, ry + 8, 20, 1, 0xFFFFFF, 120);
                comp.stroke_rounded_rect_r(rx + 8, ry + 7, 32, 32, 8, if hov { icol } else { 0xFFFFFF }, if hov { 185 } else { 95 });
            } else {
                let ibg = if pal.is_light { 0xFFFFFF } else { 0x1E2534 };
                comp.fill_rounded_rect_r(rx + 8, ry + 7, 32, 32, 8, ibg, 235);
                comp.stroke_rounded_rect_r(rx + 8, ry + 7, 32, 32, 8, if hov { icol } else { pal.divider }, 165);
            }
            comp.draw_icon_18(icon, rx + 15, ry + 14, icol);
            comp.draw_ui_clipped(rx + 48, ry + 5, rx + col_w - 18, label, pal.text_primary);
            comp.draw_ui_clipped(rx + 48, ry + 23, rx + col_w - 10, sub, pal.text_muted);
            if running {
                comp.fill_circle_aa(rx + col_w - 11, ry + 14, 4, col, 245);
            } else if self.pinned_apps[w_idx] {
                comp.fill_circle_aa(rx + col_w - 11, ry + 14, 3, pal.text_muted, 200);
            }
        }
        if n == 0 {
            comp.draw_ui(lx + 12, grid_y0 + 18, "No matching apps found.", pal.text_muted);
        }

        // Footer (Shortcuts + Lock + Restart + Shut down)
        let fy = sm.y1 - 50;
        comp.fill_rect_alpha(
            sm.x0 + 1,
            sm.y1 - 58,
            sm.width() - 2,
            1,
            if metro { pal.divider } else { 0xFFFFFF },
            if metro { 255 } else { 62 },
        );
        comp.draw_ui_clipped(sm.x0 + 18, fy + 8, sm.x1 - 392, "Super+R Run  |  Super+L Lock", pal.text_muted);

        let l_kbd = kbd_t == Some(HoverTarget::StartLock);
        let l_hov = self.start_open && (self.hover == HoverTarget::StartLock || l_kbd);
        comp.draw_clear_glass_button(sm.x1 - 384, fy, 96, 34, pal.btn_base, pal.accent, false, l_hov);
        if l_kbd {
            comp.stroke_rounded_rect_r(sm.x1 - 386, fy - 2, 100, 38, 8, pal.accent, 245);
        }
        comp.draw_icon_18(IconId::Hardware, sm.x1 - 374, fy + 8, pal.text_secondary);
        comp.draw_ui(sm.x1 - 350, fy + 8, "Lock", pal.text_primary);

        let r_kbd = kbd_t == Some(HoverTarget::StartReboot);
        let r_hov = self.start_open && (self.hover == HoverTarget::StartReboot || r_kbd);
        comp.draw_clear_glass_button(sm.x1 - 280, fy, 128, 34, pal.btn_base, pal.accent, false, r_hov);
        if r_kbd {
            comp.stroke_rounded_rect_r(sm.x1 - 282, fy - 2, 132, 38, 8, pal.accent, 245);
        }
        comp.draw_icon_18(IconId::Reboot, sm.x1 - 268, fy + 8, pal.text_secondary);
        comp.draw_ui(sm.x1 - 242, fy + 8, "Restart", pal.text_primary);
        let s_kbd = kbd_t == Some(HoverTarget::StartShutdown);
        let s_hov = self.start_open && (self.hover == HoverTarget::StartShutdown || s_kbd);
        comp.draw_clear_glass_button(sm.x1 - 142, fy, 128, 34, pal.btn_base, 0xB91C1C, s_hov, s_hov);
        if s_kbd {
            comp.stroke_rounded_rect_r(sm.x1 - 144, fy - 2, 132, 38, 8, 0xEF4444, 245);
        }
        comp.draw_icon_18(IconId::Power, sm.x1 - 130, fy + 8, if s_hov { 0xFFFFFF } else { 0xB91C1C });
        comp.draw_ui(sm.x1 - 104, fy + 8, "Shut down", if s_hov { 0xFFFFFF } else { pal.text_primary });
    }

    fn render_audio_flyout(&self, comp: &mut FluxCompositor, clip: DirtyRect, sw: i32, sh: i32, tel: &CachedTelemetry) {
        let pal = comp.palette();
        let p = self.audio_anim.progress;
        if p == 0 {
            return;
        }
        let base = self.audio_flyout_rect(sw, sh);
        let y_off = (((255 - p) * 18) / 255) as i32;
        let fr = DirtyRect::new(base.x0, base.y0 + y_off, base.width(), base.height());
        if !clip.intersects(fr.x0 - 10, fr.y0 - 8, fr.width() + 20, fr.height() + 20) {
            return;
        }
        let a = &tel.audio;
        let muted = a.muted != 0;
        let sa = ((if pal.is_light { 34u32 } else { 78u32 }) * p) >> 8;
        if comp.is_metro() {
            comp.fill_rounded_rect_r(fr.x0 - 5, fr.y0 + 4, fr.width() + 10, fr.height() + 8, 13, 0x040812, sa);
            comp.draw_acrylic_panel(fr.x0, fr.y0, fr.width(), fr.height(), 10, pal.menu_tint, pal.card_border, p);
            comp.fill_rounded_rect_r(fr.x0 + 10, fr.y0 + 1, fr.width() - 20, 3, 2, pal.accent, p);
        } else {
            comp.fill_rounded_rect_r(fr.x0 - 5, fr.y0 + 4, fr.width() + 10, fr.height() + 8, 13, 0x040812, sa);
            let fr_border = if pal.is_light { 0x334155 } else { pal.divider };
            comp.draw_glass_panel_opacity(
                fr.x0,
                fr.y0,
                fr.width(),
                fr.height(),
                pal.menu_tint,
                0,
                true,
                fr_border,
                p,
            );
            if comp.is_transparent() {
                comp.fill_rounded_rect_r(
                    fr.x0 + 2,
                    fr.y0 + 2,
                    (fr.width() - 4).max(0),
                    (fr.height() - 4).max(0),
                    8,
                    0x050A14,
                    ((if pal.is_light { 6u32 } else { 30u32 }) * p) >> 8,
                );
            }
        }

        if p < 96 {
            return;
        }

        if comp.is_transparent() {
            let hdr_clip = DirtyRect::new(fr.x0 + 2, fr.y0 + 2, fr.width() - 4, 36);
            let sw_t = font_ui_15().measure_str("Sound");
            comp.draw_title_glow(fr.x0 + 44, fr.y0 + 14, sw_t, 16, hdr_clip, p, true);
        }
        draw_speaker_glyph(comp, fr.x0 + 16, fr.y0 + 14, pal.accent, muted, a.volume_pct);
        comp.draw_ui(
            fr.x0 + 44,
            fr.y0 + 14,
            "Sound",
            if comp.is_transparent() { 0x0B1220 } else { pal.text_primary },
        );
        let dev = if a.present != 0 { cstr_trim(&a.device_name) } else { "No audio device" };
        comp.draw_ui_clipped(fr.x0 + 16, fr.y0 + 36, fr.x1 - 14, dev, pal.text_muted);

        // Smooth interactive click+drag Volume Slider
        let sl_x = fr.x0 + 14;
        let sl_y = fr.y0 + 58;
        let sl_w = FLYOUT_W - 28 - 54;
        let sl_hov = self.audio_flyout
            && (self.hover == HoverTarget::AudioFlyoutSlider
                || matches!(self.drag, DragState::Slider { kind: 2, .. }));
        comp.draw_slider(
            sl_x,
            sl_y,
            sl_w,
            26,
            if muted { 0 } else { a.volume_pct as u32 },
            if muted { pal.text_muted } else { pal.accent },
            sl_hov,
        );
        let mut vb = [0u8; 16];
        let mut vw = BufWriter::new(&mut vb);
        if muted {
            let _ = write!(vw, "Muted");
        } else {
            let _ = write!(vw, "{}%", a.volume_pct);
        }
        comp.draw_ui(fr.x1 - 58, fr.y0 + 62, core::str::from_utf8(vw.as_bytes()).unwrap_or(""), pal.text_primary);

        let bw2 = (FLYOUT_W - 40) / 2;
        let mute_lbl = if muted { "Unmute" } else { "Mute" };
        let hov0 = self.audio_flyout && self.hover == HoverTarget::AudioFlyoutBtn(0);
        comp.draw_clear_glass_button(fr.x0 + 16, fr.y0 + 94, bw2, 32, pal.btn_base, pal.accent, muted, hov0);
        let lw0 = font_ui_15().measure_str(mute_lbl);
        comp.draw_ui(fr.x0 + 16 + (bw2 - lw0) / 2, fr.y0 + 101, mute_lbl, if muted { 0xFFFFFF } else { pal.text_primary });

        let hov1 = self.audio_flyout && self.hover == HoverTarget::AudioFlyoutBtn(1);
        comp.draw_clear_glass_button(fr.x0 + 24 + bw2, fr.y0 + 94, bw2, 32, pal.btn_base, pal.accent, false, hov1);
        let lw1 = font_ui_15().measure_str("Test Sound");
        comp.draw_ui(fr.x0 + 24 + bw2 + (bw2 - lw1) / 2, fr.y0 + 101, "Test Sound", pal.text_primary);

        let hov2 = self.audio_flyout && self.hover == HoverTarget::AudioFlyoutBtn(2);
        comp.draw_clear_glass_button(fr.x0 + 16, fr.y0 + 134, FLYOUT_W - 32, 28, pal.btn_base, pal.accent, false, hov2);
        let sl = "Sound settings";
        let slw = font_ui_15().measure_str(sl);
        comp.draw_ui(fr.x0 + 16 + (FLYOUT_W - 32 - slw) / 2, fr.y0 + 139, sl, pal.text_primary);
    }

    fn render_toast(&self, comp: &mut FluxCompositor, clip: DirtyRect, sw: i32, sh: i32) {
        let pal = comp.palette();
        let p = self.toast.progress;
        if p == 0 {
            return;
        }
        let base = self.toast_rect(sw, sh);
        let y_off = (((255 - p) * 10) / 255) as i32;
        let tr = DirtyRect::new(base.x0, base.y0 + y_off, base.width(), base.height());
        if !clip.intersects(tr.x0 - 8, tr.y0 - 8, tr.width() + 16, tr.height() + 14) {
            return;
        }
        let sa = ((if pal.is_light { 30u32 } else { 76u32 }) * p) >> 8;
        if comp.is_metro() {
            comp.fill_rounded_rect_r(tr.x0 - 4, tr.y0 + 4, tr.width() + 8, tr.height() + 6, 13, 0x040812, sa);
            comp.draw_acrylic_panel(tr.x0, tr.y0, tr.width(), tr.height(), 10, pal.menu_tint, pal.card_border, p);
            comp.fill_rounded_rect_r(tr.x0 + 6, tr.y0 + 8, 4, tr.height() - 16, 2, self.toast.accent, p);
        } else {
            comp.fill_rounded_rect_r(tr.x0 - 4, tr.y0 + 4, tr.width() + 8, tr.height() + 6, 13, 0x040812, sa);
            comp.draw_glass_panel_opacity(
                tr.x0,
                tr.y0,
                tr.width(),
                tr.height(),
                pal.menu_tint,
                0,
                true,
                self.toast.accent,
                p,
            );
            if comp.is_transparent() {
                comp.fill_rounded_rect_r(
                    tr.x0 + 2,
                    tr.y0 + 2,
                    (tr.width() - 4).max(0),
                    (tr.height() - 4).max(0),
                    8,
                    0x050A14,
                    ((if pal.is_light { 8u32 } else { 32u32 }) * p) >> 8,
                );
            }
            comp.fill_rounded_rect_r(tr.x0 + 8, tr.y0 + 8, 4, tr.height() - 16, 2, self.toast.accent, p);
        }
        if p >= 90 {
            comp.draw_ui_clipped(tr.x0 + 22, tr.y0 + 13, tr.x1 - 12, self.toast.text, pal.text_primary);
        }
    }

    fn render_taskbar(&self, comp: &mut FluxCompositor, sw: i32, tb_y: i32, tel: &CachedTelemetry) {
        let pal = comp.palette();
        comp.draw_glass_taskbar(tb_y, TASKBAR_H);

        // Round Circular Crystal Start Orb (centered geometric Tri-Facet Crystal Core emblem)
        let start_hover = self.hover == HoverTarget::TaskbarStart;
        comp.draw_start_orb(
            START_ORB_CX,
            tb_y + 24,
            START_ORB_R,
            pal.accent,
            start_hover,
            self.start_open,
        );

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
                comp.stroke_rounded_rect_r(bx, tb_y + 7, TB_TAB_W, 36, 7, pal.divider, 150);
                continue;
            }
            self.draw_taskbar_tab(comp, w, bx, tb_y, self.hover == HoverTarget::TaskbarTab(i), false);
        }
        if drag_win != usize::MAX {
            self.draw_taskbar_tab(comp, drag_win, drag_left, tb_y, false, true);
        }

        // Subtle frosted divider before system tray
        comp.fill_rect_alpha(sw - 372, tb_y + 11, 1, 28, pal.divider, 130);
        comp.fill_rect_alpha(sw - 371, tb_y + 11, 1, 28, 0xFFFFFF, if pal.is_light { 120 } else { 42 });

        // System tray: Battery/AC (+ pulsing Red Warning Light) + Audio + Network + Live Clock + Power
        let bat_hov = self.hover == HoverTarget::TaskbarBattery;
        let bat_act = self.windows[3].is_visible() && self.settings_tab == SettingsTab::Power;
        let p = &tel.power;
        let pulse_on = (tel.rtc.second & 1) == 0;
        let bat_acc = if p.critical_low != 0 { 0xEF4444 } else { pal.accent };
        if bat_hov || bat_act || p.critical_low != 0 {
            comp.draw_clear_glass_button(
                sw - 364,
                tb_y + 8,
                66,
                34,
                pal.btn_base,
                bat_acc,
                bat_act || (p.critical_low != 0 && pulse_on),
                bat_hov,
            );
        }
        let is_laptop = p.form_factor == 2 || p.battery_present != 0;
        let bat_fg = if bat_act || (p.critical_low != 0 && pulse_on) {
            0xFFFFFF
        } else if p.critical_low != 0 {
            0xEF4444
        } else {
            pal.text_primary
        };
        draw_battery_glyph(comp, sw - 357, tb_y + 17, p, pulse_on, bat_fg);
        let mut pbuf = [0u8; 8];
        let mut pwr = BufWriter::new(&mut pbuf);
        if is_laptop {
            let _ = write!(pwr, "{}%", p.percent);
        } else {
            let _ = write!(pwr, "AC");
        }
        let plbl = core::str::from_utf8(pwr.as_bytes()).unwrap_or("AC");
        comp.draw_ui_fixed(sw - 331, tb_y + 16, sw - 300, plbl, bat_fg);

        let au_hov = self.hover == HoverTarget::TaskbarAudio;
        if au_hov || self.audio_flyout {
            comp.draw_clear_glass_button(sw - 294, tb_y + 8, 40, 34, pal.btn_base, pal.accent, self.audio_flyout, au_hov);
        }
        let muted = tel.audio.muted != 0 || tel.audio.present == 0;
        draw_speaker_glyph(
            comp,
            sw - 285,
            tb_y + 16,
            if self.audio_flyout { 0xFFFFFF } else if muted { pal.text_muted } else { pal.text_primary },
            muted,
            tel.audio.volume_pct,
        );

        let net_online = (tel.net.present != 0 && tel.net.link_up != 0 && tel.net.ip != [0; 4])
            || (tel.wifi.present != 0 && tel.wifi.associated != 0);
        let net_hov = self.hover == HoverTarget::TaskbarNet;
        let net_act = self.windows[3].is_visible()
            && matches!(self.settings_tab, SettingsTab::Network | SettingsTab::Wifi | SettingsTab::Bluetooth);
        if net_hov || net_act {
            comp.draw_clear_glass_button(sw - 248, tb_y + 8, 40, 34, pal.btn_base, pal.accent, net_act, net_hov);
        }
        comp.draw_icon_18(
            IconId::Network,
            sw - 237,
            tb_y + 16,
            if net_act { 0xFFFFFF } else if net_online { pal.text_primary } else { pal.text_muted },
        );

        let clk_hov = self.hover == HoverTarget::TaskbarClock;
        let clk_act = self.windows[6].is_visible();
        if clk_hov || clk_act {
            comp.draw_clear_glass_button(sw - 202, tb_y + 8, 152, 34, pal.btn_base, pal.accent, clk_act, clk_hov);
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
            comp.draw_ui_fixed(
                sw - 202 + (152 - text_w) / 2,
                tb_y + 16,
                sw - 50,
                ts,
                if clk_act { 0xFFFFFF } else { pal.text_primary },
            );
        }

        let pwr_hover = self.hover == HoverTarget::TaskbarPower;
        if pwr_hover {
            comp.draw_clear_glass_button(sw - 44, tb_y + 8, 34, 34, pal.btn_base, 0xDC2626, true, true);
        }
        comp.draw_icon_18(IconId::Power, sw - 36, tb_y + 16, if pwr_hover { 0xFFFFFF } else { pal.text_secondary });
    }
}

// =============================================================================
// Terminal Renderer & System Transitions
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
    comp.fill_rounded_rect_r(x, y, w, h, 6, 0x09101D, if comp.has_translucency() { 218 } else { 255 });
    comp.stroke_rounded_rect_r(x, y, w, h, 6, 0x334155, 190);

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
    for step in 0..24usize {
        let pct = 76 + ((step as u32) * 24) / 23;
        comp.render_loading_screen(12 + step, pct, "", "", "", 0x38BDF8, step == 0);
        sys::thread_sleep(32_000_000);
    }
}

fn run_power_transition(comp: &mut Option<FluxCompositor>, action: PowerAction) -> ! {
    let is_reboot = matches!(action, PowerAction::Reboot);
    if let Some(ref mut c) = comp {
        for step in 0..12usize {
            c.render_power_screen(is_reboot, step, step == 0);
            sys::thread_sleep(36_000_000);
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
// Entry point & main loop
// =============================================================================

#[no_mangle]
#[link_section = ".text.boot"]
pub extern "sysv64" fn _start(_arg: u64) -> ! {
    sys::thread_sleep(160_000_000);

    let tel = unsafe { &mut *core::ptr::addr_of_mut!(TELEMETRY) };
    tel.refresh();

    let term = unsafe { &mut *core::ptr::addr_of_mut!(TERMINAL) };
    let mut tbuf = [0u8; 40];
    let mut tw = BufWriter::new(&mut tbuf);
    let _ = write!(tw, "ZirvOS {} Terminal", zirvos_abi::ZIRVOS_VERSION_FULL);
    term.push_line(core::str::from_utf8(tw.as_bytes()).unwrap_or("ZirvOS Terminal"));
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
    paint_app().init_canvas();
    security_app().refresh();
    calendar_app().sync_rtc(&tel.rtc);
    browser_app().init_home();
    office_app().init_defaults();
    installer_app().refresh();
    store_app().load_installed_db();
    updater_app().load_local_version();
    login_overlay().refresh_users();
    zirv_3d::set_cpu_caps_flags(tel.caps.features);

    let mut comp = if tel.gpu.width > 0 && tel.gpu.height > 0 {
        let _ = sys::fb_takeover(true);
        FluxCompositor::create(&tel.gpu)
    } else {
        None
    };

    let mut sw = tel.gpu.width.max(800) as i32;
    let mut sh = tel.gpu.height.max(600) as i32;
    let mut desktop = Desktop::new(sw, sh);
    desktop.reload_theme_file(true);
    desktop.load_persisted();
    desktop.pointer_speed_pct = tel.caps.pointer_speed_pct.clamp(25, 300);

    sys::write_str("\n==================================================================\n");
    sys::write_str("  ZirvOS ");
    sys::write_str(zirvos_abi::ZIRVOS_VERSION_FULL);
    sys::write_str(" | ZirvUI + ZirvFlux + ZirvSDK Engine Online\n");
    if desktop.style.loaded_from_file {
        sys::write_str("  UI Governance: /etc/ui/theme.conf LOADED (");
        sys::write_str(desktop.style.visual_style.name());
        sys::write_str(")\n");
    } else {
        sys::write_str("  UI Governance: Built-In ");
        sys::write_str(desktop.style.visual_style.name());
        sys::write_str(" Profile\n");
    }
    if desktop.is_installed {
        sys::write_str("  System Mode  : Installed System (/mnt/zirvos persistent ZirvFS v2.0)\n");
        desktop.toast.show(sys::clock_monotonic(), "Installed ZirvOS active (/mnt/zirvos)", 0x059669);
    } else {
        sys::write_str("  System Mode  : LiveCD Session (Install OS available on desktop)\n");
    }
    sys::write_str("==================================================================\n");
    sys::write_str("zirv> ");

    if let Some(ref mut c) = comp {
        c.set_style(desktop.style);
        let _ = c.set_theme(desktop.theme_mode, desktop.accent_idx);
        let _ = c.set_wallpaper(desktop.wallpaper_idx);
        let _ = c.set_font_style(desktop.font_style);
        let _ = c.set_cursor_theme(desktop.cursor_theme);
        run_welcome_splash(c);
        desktop.render_region(c, DirtyRect::full(sw, sh), term, notes, calc, net_ui, clock, games, taskmgr, tel);
    }

    let mut last_refresh_ns = sys::clock_monotonic();
    let mut last_sw_ns = last_refresh_ns;
    let mut last_game_ns = last_refresh_ns;
    let mut last_saver_ns = last_refresh_ns;
    screensaver().init(last_refresh_ns);
    let mut damage = DirtyRect::EMPTY;

    loop {
        let mut active_input = false;
        let mut cursor_moved = false;

        if let Ok(ms) = sys::input_read_mouse() {
            let mouse_changed = ms.x != desktop.mouse.x
                || ms.y != desktop.mouse.y
                || ms.buttons != desktop.prev_buttons
                || ms.scroll != 0;
            if mouse_changed && screensaver().on_input(sys::clock_monotonic()) {
                desktop.mouse = ms;
                desktop.prev_buttons = ms.buttons;
                damage = DirtyRect::full(sw, sh);
            } else {
                if mouse_changed {
                    screensaver().last_input_ns = sys::clock_monotonic();
                }
                match desktop.handle_mouse(ms, sw, sh, term, notes, calc, net_ui, clock, games, taskmgr, tel) {
                    MouseAction::None => {}
                    MouseAction::CursorOnly => {
                        active_input = true;
                        cursor_moved = true;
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
        }

        while let Ok(ev) = sys::console_read_key(false) {
            active_input = true;
            if screensaver().on_input(sys::clock_monotonic()) {
                damage = DirtyRect::full(sw, sh);
                continue;
            }
            let tb_rect = DirtyRect::new(0, sh - TASKBAR_H, sw, TASKBAR_H);

            // 0. Lock / Login Screen intercepts all keyboard input
            if login_overlay().locked {
                match login_overlay().handle_key(ev) {
                    LoginEvent::Unlocked(msg) => {
                        tel.refresh();
                        desktop.show_toast(msg, desktop.tone_color(Tone::Positive));
                        damage = DirtyRect::full(sw, sh);
                    }
                    LoginEvent::BlankScreen => {
                        screensaver().blank_now(sys::clock_monotonic());
                        damage = DirtyRect::full(sw, sh);
                    }
                    LoginEvent::Power(act) => run_power_transition(&mut comp, act),
                    LoginEvent::Redraw => damage = DirtyRect::full(sw, sh),
                    LoginEvent::None => {}
                }
                continue;
            }

            // 1. Floating Run Dialog intercepts keyboard input when open
            if run_dialog().open {
                let rr = run_dialog().rect(sw, sh, TASKBAR_H).expand(24);
                match run_dialog().handle_key(ev) {
                    RunAction::Close | RunAction::Redraw => damage = damage.union(rr),
                    RunAction::LaunchApp(w) => {
                        desktop.raise_window(w);
                        damage = DirtyRect::full(sw, sh);
                    }
                    RunAction::OpenUrl(buf, n) => {
                        let s = core::str::from_utf8(&buf[..n]).unwrap_or("zirv://home");
                        browser_app().navigate(s, true);
                        desktop.raise_window(12);
                        damage = DirtyRect::full(sw, sh);
                    }
                    RunAction::RunShell(buf, n) => {
                        let s = core::str::from_utf8(&buf[..n]).unwrap_or("");
                        term.input_len = 0;
                        let _ = term.paste_text(s);
                        let _ = term.handle_key(KeyEvent { code: KeyCode::Enter, ascii: b'\n', modifiers: 0 });
                        desktop.raise_window(0);
                        tel.refresh();
                        damage = DirtyRect::full(sw, sh);
                    }
                    RunAction::None => {}
                }
                continue;
            }

            // 2. OEM Laptop Function & Media Keys (plus Ctrl/Super+F2/F3/F6/F7/F8 fallbacks
            //    for laptops whose EC swallows native Fn scancodes or runs with Fn-Lock active).
            let fallback_fn_key = if (ev.modifiers & (KeyEvent::MOD_CTRL | KeyEvent::MOD_SUPER)) != 0 {
                match ev.code {
                    KeyCode::F2 => Some(KeyCode::BrightnessDown),
                    KeyCode::F3 => Some(KeyCode::BrightnessUp),
                    KeyCode::F6 => Some(KeyCode::VolumeMute),
                    KeyCode::F7 => Some(KeyCode::VolumeDown),
                    KeyCode::F8 => Some(KeyCode::VolumeUp),
                    _ => None,
                }
            } else {
                None
            };
            let effective_fn_code = fallback_fn_key.unwrap_or(ev.code);
            if matches!(
                effective_fn_code,
                KeyCode::VolumeUp
                    | KeyCode::VolumeDown
                    | KeyCode::VolumeMute
                    | KeyCode::BrightnessUp
                    | KeyCode::BrightnessDown
                    | KeyCode::KbdBacklight
            ) {
                match effective_fn_code {
                    KeyCode::VolumeUp => {
                        audio_nudge_volume(tel, 10);
                        let _ = sys::audio_play_tone(660, 35);
                        let msg = match tel.audio.volume_pct {
                            0 => "Volume 0%",
                            1..=15 => "Volume 10%",
                            16..=25 => "Volume 20%",
                            26..=35 => "Volume 30%",
                            36..=45 => "Volume 40%",
                            46..=55 => "Volume 50%",
                            56..=65 => "Volume 60%",
                            66..=75 => "Volume 70%",
                            76..=85 => "Volume 80%",
                            86..=95 => "Volume 90%",
                            _ => "Volume 100%",
                        };
                        desktop.show_toast(msg, desktop.tone_color(Tone::Accent));
                    }
                    KeyCode::VolumeDown => {
                        audio_nudge_volume(tel, -10);
                        let _ = sys::audio_play_tone(480, 35);
                        let msg = match tel.audio.volume_pct {
                            0 => "Volume 0%",
                            1..=15 => "Volume 10%",
                            16..=25 => "Volume 20%",
                            26..=35 => "Volume 30%",
                            36..=45 => "Volume 40%",
                            46..=55 => "Volume 50%",
                            56..=65 => "Volume 60%",
                            66..=75 => "Volume 70%",
                            76..=85 => "Volume 80%",
                            86..=95 => "Volume 90%",
                            _ => "Volume 100%",
                        };
                        desktop.show_toast(msg, desktop.tone_color(Tone::Accent));
                    }
                    KeyCode::VolumeMute => {
                        audio_toggle_mute(tel);
                        desktop.show_toast(
                            if tel.audio.muted != 0 { "Audio Muted" } else { "Audio Unmuted" },
                            desktop.tone_color(Tone::Accent),
                        );
                    }
                    KeyCode::BrightnessUp => {
                        let next = (tel.gpu.brightness_pct + 10).min(100);
                        let _ = sys::display_set_mode(0, 0, 0, 0, next as u32);
                        tel.refresh();
                        let msg = match tel.gpu.brightness_pct {
                            0..=25 => "Brightness 20%",
                            26..=35 => "Brightness 30%",
                            36..=45 => "Brightness 40%",
                            46..=55 => "Brightness 50%",
                            56..=65 => "Brightness 60%",
                            66..=75 => "Brightness 70%",
                            76..=85 => "Brightness 80%",
                            86..=95 => "Brightness 90%",
                            _ => "Brightness 100%",
                        };
                        desktop.show_toast(msg, desktop.tone_color(Tone::Positive));
                    }
                    KeyCode::BrightnessDown => {
                        let next = tel.gpu.brightness_pct.saturating_sub(10).max(15);
                        let _ = sys::display_set_mode(0, 0, 0, 0, next as u32);
                        tel.refresh();
                        let msg = match tel.gpu.brightness_pct {
                            0..=25 => "Brightness 20%",
                            26..=35 => "Brightness 30%",
                            36..=45 => "Brightness 40%",
                            46..=55 => "Brightness 50%",
                            56..=65 => "Brightness 60%",
                            66..=75 => "Brightness 70%",
                            76..=85 => "Brightness 80%",
                            86..=95 => "Brightness 90%",
                            _ => "Brightness 100%",
                        };
                        desktop.show_toast(msg, desktop.tone_color(Tone::Positive));
                    }
                    KeyCode::KbdBacklight => {
                        desktop.show_toast("Keyboard Backlight Toggled", desktop.tone_color(Tone::Info));
                    }
                    _ => {}
                }
                damage = damage.union(tb_rect).union(desktop.toast_dirty_rect(sw, sh));
                continue;
            }

            // 3. Global Super+L (Lock Screen) and Super+R / Alt+F2 (Run Dialog)
            if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_SUPER) != 0
                && (ev.ascii == b'l' || ev.ascii == b'L')
            {
                if desktop.start_open {
                    desktop.set_start_open(false);
                }
                login_overlay().lock();
                damage = DirtyRect::full(sw, sh);
                continue;
            }
            if (ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_SUPER) != 0
                && (ev.ascii == b'r' || ev.ascii == b'R'))
                || (ev.code == KeyCode::F2 && (ev.modifiers & KeyEvent::MOD_ALT) != 0)
            {
                if desktop.start_open {
                    desktop.set_start_open(false);
                }
                run_dialog().open_fresh();
                damage = DirtyRect::full(sw, sh);
                continue;
            }

            if ev.code == KeyCode::Super {
                if desktop.ctx_menu.open {
                    damage = damage.union(desktop.ctx_menu.rect());
                    desktop.close_ctx_menu();
                }
                if desktop.audio_flyout {
                    damage = damage.union(desktop.audio_flyout_rect(sw, sh).expand(24)).union(tb_rect);
                    desktop.set_audio_flyout(false);
                }
                if clipboard_mgr().open {
                    damage = damage.union(clipboard_mgr().rect(sw, sh, TASKBAR_H).expand(24));
                    clipboard_mgr().open = false;
                }
                let next = !desktop.start_open;
                desktop.set_start_open(next);
                damage = damage.union(desktop.start_menu_rect(sh).expand(28)).union(tb_rect);
            } else if ev.code == KeyCode::Escape {
                if clipboard_mgr().open {
                    damage = damage.union(clipboard_mgr().rect(sw, sh, TASKBAR_H).expand(24));
                    clipboard_mgr().open = false;
                } else if desktop.ctx_menu.open {
                    damage = damage.union(desktop.ctx_menu.rect());
                    desktop.close_ctx_menu();
                } else if desktop.audio_flyout {
                    damage = damage.union(desktop.audio_flyout_rect(sw, sh).expand(24)).union(tb_rect);
                    desktop.set_audio_flyout(false);
                } else {
                    let next = !desktop.start_open;
                    desktop.set_start_open(next);
                    damage = damage.union(desktop.start_menu_rect(sh).expand(28)).union(tb_rect);
                }
            } else if ev.code == KeyCode::Char
                && (((ev.modifiers & KeyEvent::MOD_ALT) != 0 && (ev.ascii == b'v' || ev.ascii == b'V'))
                    || ((ev.modifiers & (KeyEvent::MOD_CTRL | KeyEvent::MOD_SHIFT))
                        == (KeyEvent::MOD_CTRL | KeyEvent::MOD_SHIFT)
                        && (ev.ascii == b'v' || ev.ascii == b'V')))
            {
                // Toggle floating Crystal Glass Clipboard Manager (Alt+V or Ctrl+Shift+V)
                let was_open = clipboard_mgr().open;
                clipboard_mgr().open = !was_open;
                if desktop.start_open {
                    desktop.set_start_open(false);
                    damage = damage.union(desktop.start_menu_rect(sh).expand(28));
                }
                damage = damage.union(clipboard_mgr().rect(sw, sh, TASKBAR_H).expand(24)).union(tb_rect);
            } else if clipboard_mgr().open {
                // Full keyboard navigation inside Clipboard Manager popup
                let cr = clipboard_mgr().rect(sw, sh, TASKBAR_H).expand(24);
                let rev = (ev.modifiers & KeyEvent::MOD_SHIFT) != 0;
                match ev.code {
                    KeyCode::Down => {
                        clipboard_mgr().step_selection(1);
                        damage = damage.union(cr);
                    }
                    KeyCode::Up => {
                        clipboard_mgr().step_selection(-1);
                        damage = damage.union(cr);
                    }
                    KeyCode::Tab => {
                        clipboard_mgr().step_selection(if rev { -1 } else { 1 });
                        damage = damage.union(cr);
                    }
                    KeyCode::Delete | KeyCode::Backspace => {
                        let sel = clipboard_mgr().selected;
                        clipboard_mgr().remove(sel);
                        damage = damage.union(cr);
                    }
                    KeyCode::Enter => {
                        let sel = clipboard_mgr().selected;
                        clipboard_mgr().promote(sel);
                        clipboard_mgr().open = false;
                        damage = damage.union(cr);
                        let txt = clipboard_mgr().current();
                        if !txt.is_empty() {
                            if let Some(fi) = desktop.top_visible_window() {
                                let pasted = match fi {
                                    0 => term.paste_text(txt),
                                    3 if desktop.settings_tab == SettingsTab::Wifi => {
                                        wireless_ui().paste_text(txt)
                                    }
                                    4 => notes.paste_text(txt),
                                    5 => calc.paste_text(txt),
                                    11 => converter_app().paste_text(txt),
                                    13 => office_app().paste_text(txt),
                                    _ => false,
                                };
                                if pasted {
                                    desktop.show_toast("Pasted from clipboard", desktop.tone_color(Tone::Accent));
                                    damage = damage.union(desktop.windows[fi].bounds_with_shadow());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_CTRL) != 0
                && (ev.modifiers & KeyEvent::MOD_ALT) == 0
                && matches!(ev.ascii.to_ascii_lowercase(), b'c' | b'x' | b'v' | b'a')
            {
                // System-wide Clipboard shortcuts: Ctrl+C (Copy), Ctrl+X (Cut), Ctrl+V (Paste), Ctrl+A (Select All)
                let key = ev.ascii.to_ascii_lowercase();
                if let Some(fi) = desktop.top_visible_window() {
                    let mut tmp = [0u8; CLIP_MAX_BYTES];
                    match key {
                        b'a' => {
                            if fi == 4 && notes.select_all() {
                                damage = damage.union(desktop.windows[4].bounds_with_shadow());
                            }
                        }
                        b'c' => {
                            let copied = match fi {
                                0 => {
                                    let s = term.copy_text();
                                    clipboard_mgr().copy(s)
                                }
                                4 => {
                                    let s = notes.copy_text();
                                    clipboard_mgr().copy(s)
                                }
                                5 => {
                                    let n = calc.copy_value(&mut tmp);
                                    let s = core::str::from_utf8(&tmp[..n]).unwrap_or("");
                                    clipboard_mgr().copy(s)
                                }
                                11 => {
                                    let n = converter_app().copy_value(&mut tmp);
                                    let s = core::str::from_utf8(&tmp[..n]).unwrap_or("");
                                    clipboard_mgr().copy(s)
                                }
                                13 => clipboard_mgr().copy(office_app().copy_text()),
                                _ => false,
                            };
                            if copied {
                                desktop.show_toast("Copied to clipboard", desktop.tone_color(Tone::Positive));
                                damage = damage.union(desktop.windows[fi].bounds_with_shadow());
                            }
                        }
                        b'x' => {
                            let cut_n = match fi {
                                0 => term.cut_text(&mut tmp),
                                4 => notes.cut_text(&mut tmp),
                                5 => calc.cut_value(&mut tmp),
                                11 => converter_app().cut_value(&mut tmp),
                                _ => 0,
                            };
                            if cut_n > 0 {
                                let s = core::str::from_utf8(&tmp[..cut_n]).unwrap_or("");
                                clipboard_mgr().copy(s);
                                desktop.show_toast("Cut to clipboard", desktop.tone_color(Tone::Caution));
                                damage = damage.union(desktop.windows[fi].bounds_with_shadow());
                            }
                        }
                        b'v' => {
                            let txt = clipboard_mgr().current();
                            if !txt.is_empty() {
                                let pasted = match fi {
                                    0 => term.paste_text(txt),
                                    3 if desktop.settings_tab == SettingsTab::Wifi => {
                                        wireless_ui().paste_text(txt)
                                    }
                                    4 => notes.paste_text(txt),
                                    5 => calc.paste_text(txt),
                                    11 => converter_app().paste_text(txt),
                                    13 => office_app().paste_text(txt),
                                    _ => false,
                                };
                                if pasted {
                                    desktop.show_toast("Pasted from clipboard", desktop.tone_color(Tone::Accent));
                                    damage = damage.union(desktop.windows[fi].bounds_with_shadow());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'l' || ev.ascii == b'L')
            {
                desktop.theme_mode = match desktop.theme_mode {
                    ThemeMode::Dark => {
                        desktop.show_toast("Switched to Light Mode", 0x38BDF8);
                        ThemeMode::Light
                    }
                    ThemeMode::Light => {
                        desktop.show_toast("Switched to Dark Mode", 0x6366F1);
                        ThemeMode::Dark
                    }
                };
                desktop.save_appearance();
                damage = DirtyRect::full(sw, sh);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b't' || ev.ascii == b'T')
            {
                let pf = desktop.focused;
                desktop.raise_window(0);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[0].bounds_with_shadow().expand(26))
                    .union(tb_rect);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'g' || ev.ascii == b'G')
            {
                let pf = desktop.focused;
                desktop.raise_window(7);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[7].bounds_with_shadow().expand(26))
                    .union(tb_rect);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'p' || ev.ascii == b'P')
            {
                let pf = desktop.focused;
                desktop.raise_window(8);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[8].bounds_with_shadow().expand(26))
                    .union(tb_rect);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'f' || ev.ascii == b'F')
            {
                let pf = desktop.focused;
                files_app().refresh();
                desktop.raise_window(2);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[2].bounds_with_shadow().expand(26))
                    .union(tb_rect);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'e' || ev.ascii == b'E')
            {
                let pf = desktop.focused;
                desktop.raise_window(3);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[3].bounds_with_shadow().expand(26))
                    .union(tb_rect);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'r' || ev.ascii == b'R')
            {
                desktop.reload_theme_file(false);
                desktop.show_toast("Theme reloaded from config", desktop.tone_color(Tone::Positive));
                damage = DirtyRect::full(sw, sh);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'w' || ev.ascii == b'W')
            {
                desktop.wallpaper_idx = (desktop.wallpaper_idx + 1) % WALLPAPER_PRESETS.len();
                desktop.save_appearance();
                desktop.show_toast(
                    wallpaper_toast(desktop.wallpaper_idx),
                    desktop.tone_color(Tone::Accent),
                );
                damage = DirtyRect::full(sw, sh);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'm' || ev.ascii == b'M')
            {
                let pf = desktop.focused;
                desktop.raise_window(1);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[1].bounds_with_shadow().expand(26))
                    .union(tb_rect);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'x' || ev.ascii == b'X')
            {
                let fi = desktop.focused;
                if desktop.windows[fi].is_visible() {
                    let old_b = desktop.windows[fi].bounds_with_shadow();
                    desktop.toggle_maximize(fi, sw, sh);
                    let new_b = desktop.windows[fi].bounds_with_shadow();
                    damage = damage.union(old_b).union(new_b).union(tb_rect);
                }
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b's' || ev.ascii == b'S')
            {
                let pf = desktop.focused;
                desktop.raise_window(9);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[9].bounds_with_shadow().expand(26))
                    .union(tb_rect);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'c' || ev.ascii == b'C')
            {
                let pf = desktop.focused;
                desktop.raise_window(10);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[10].bounds_with_shadow().expand(26))
                    .union(tb_rect);
            } else if ev.code == KeyCode::Char
                && (ev.modifiers & KeyEvent::MOD_ALT) != 0
                && (ev.ascii == b'u' || ev.ascii == b'U')
            {
                let pf = desktop.focused;
                desktop.raise_window(11);
                damage = damage
                    .union(desktop.windows[pf].bounds_with_shadow())
                    .union(desktop.windows[11].bounds_with_shadow().expand(26))
                    .union(tb_rect);
            } else if ev.code == KeyCode::Char
                && ((ev.modifiers & KeyEvent::MOD_ALT) != 0 && (ev.ascii == b'q' || ev.ascii == b'Q')
                    || (ev.modifiers & KeyEvent::MOD_CTRL) != 0 && (ev.ascii == b'w' || ev.ascii == b'W'))
            {
                if let Some(fi) = desktop.top_visible_window() {
                    let wb = desktop.windows[fi].bounds_with_shadow().expand(26);
                    desktop.close_window(fi, games);
                    damage = damage.union(wb).union(tb_rect);
                }
            } else if ev.code == KeyCode::Tab && (ev.modifiers & KeyEvent::MOD_ALT) != 0 {
                // Cycle through open windows (Alt+Tab forward, Alt+Shift+Tab backward)
                let rev = (ev.modifiers & KeyEvent::MOD_SHIFT) != 0;
                let prev = desktop.focused;
                let mut next = prev;
                for k in 1..=NUM_APPS {
                    let cand = if rev {
                        (prev + NUM_APPS - k) % NUM_APPS
                    } else {
                        (prev + k) % NUM_APPS
                    };
                    if desktop.windows[cand].open {
                        next = cand;
                        break;
                    }
                }
                if desktop.windows[next].open {
                    desktop.raise_window(next);
                    damage = damage
                        .union(desktop.windows[prev].bounds_with_shadow())
                        .union(desktop.windows[next].bounds_with_shadow().expand(26))
                        .union(tb_rect);
                }
            } else if desktop.start_open {
                // Full keyboard navigation + Instant Search (#26) inside Start Menu
                let rev = (ev.modifiers & KeyEvent::MOD_SHIFT) != 0;
                let (_, raw_cnt) = desktop.start_filtered();
                let app_cnt = raw_cnt.min(12);
                let cur_idx = desktop.kbd_start_idx.unwrap_or(0);
                let sm_dmg = desktop.start_menu_rect(sh).expand(28).union(tb_rect);
                match ev.code {
                    KeyCode::Tab => {
                        desktop.step_start_focus(if rev { -1 } else { 1 });
                        damage = damage.union(sm_dmg);
                    }
                    KeyCode::Right => {
                        desktop.step_start_focus(1);
                        damage = damage.union(sm_dmg);
                    }
                    KeyCode::Left => {
                        desktop.step_start_focus(-1);
                        damage = damage.union(sm_dmg);
                    }
                    KeyCode::Down => {
                        let step = if cur_idx < app_cnt && cur_idx + 2 < app_cnt { 2 } else { 1 };
                        desktop.step_start_focus(step);
                        damage = damage.union(sm_dmg);
                    }
                    KeyCode::Up => {
                        let step = if cur_idx < app_cnt && cur_idx >= 2 { -2 } else { -1 };
                        desktop.step_start_focus(step);
                        damage = damage.union(sm_dmg);
                    }
                    KeyCode::Backspace => {
                        if desktop.start_search_len > 0 {
                            desktop.start_search_len -= 1;
                            desktop.kbd_start_idx = Some(0);
                            damage = damage.union(sm_dmg);
                        }
                    }
                    KeyCode::Enter => {
                        if let Some(target) = desktop.start_focus_target() {
                            match target {
                                HoverTarget::StartApp(r) => {
                                    let (list, n) = desktop.start_filtered();
                                    if r < n {
                                        let slot = list[r];
                                        let w_idx = DESKTOP_APPS[slot].0;
                                        desktop.set_start_open(false);
                                        if w_idx == 2 {
                                            files_app().refresh();
                                        } else if w_idx == 9 {
                                            security_app().refresh();
                                        } else if w_idx == 16 {
                                            installer_app().refresh();
                                        }
                                        desktop.raise_window(w_idx);
                                        damage = damage
                                            .union(sm_dmg)
                                            .union(desktop.windows[w_idx].bounds_with_shadow().expand(26));
                                    }
                                }
                                HoverTarget::StartCat(c) => {
                                    desktop.start_cat = c;
                                    desktop.kbd_start_idx = Some(0);
                                    damage = damage.union(sm_dmg);
                                }
                                HoverTarget::StartQuick(q) => {
                                    desktop.set_start_open(false);
                                    desktop.settings_tab = START_QUICK[q].1;
                                    if desktop.settings_tab == SettingsTab::Sound {
                                        refresh_audio(tel);
                                    }
                                    desktop.raise_window(3);
                                    damage = damage
                                        .union(sm_dmg)
                                        .union(desktop.windows[3].bounds_with_shadow().expand(26));
                                }
                                HoverTarget::StartLock => {
                                    desktop.set_start_open(false);
                                    login_overlay().lock();
                                    damage = DirtyRect::full(sw, sh);
                                }
                                HoverTarget::StartReboot => {
                                    run_power_transition(&mut comp, PowerAction::Reboot);
                                }
                                HoverTarget::StartShutdown => {
                                    run_power_transition(&mut comp, PowerAction::Shutdown);
                                }
                                _ => {}
                            }
                        }
                    }
                    KeyCode::Char if (ev.modifiers & (KeyEvent::MOD_CTRL | KeyEvent::MOD_ALT | KeyEvent::MOD_SUPER)) == 0 => {
                        if (0x20..=0x7E).contains(&ev.ascii) {
                            if ev.ascii == b' ' && desktop.start_search_len == 0 {
                                // Space on empty search activates focused Start Menu item
                                if let Some(HoverTarget::StartApp(r)) = desktop.start_focus_target() {
                                    let (list, n) = desktop.start_filtered();
                                    if r < n {
                                        let w_idx = DESKTOP_APPS[list[r]].0;
                                        desktop.set_start_open(false);
                                        desktop.raise_window(w_idx);
                                        damage = damage
                                            .union(sm_dmg)
                                            .union(desktop.windows[w_idx].bounds_with_shadow().expand(26));
                                    }
                                }
                            } else if desktop.start_search_len < desktop.start_search.len() {
                                desktop.start_search[desktop.start_search_len] = ev.ascii;
                                desktop.start_search_len += 1;
                                desktop.kbd_start_idx = Some(0);
                                damage = damage.union(sm_dmg);
                            }
                        }
                    }
                    _ => {}
                }
            } else if desktop.top_visible_window().is_none() {
                // Full keyboard navigation across Desktop Icons when no window is open
                let rev = (ev.modifiers & KeyEvent::MOD_SHIFT) != 0;
                match ev.code {
                    KeyCode::Tab => {
                        desktop.step_desktop_focus(if rev { -1 } else { 1 }, sh);
                        damage = DirtyRect::full(sw, sh);
                    }
                    KeyCode::Down | KeyCode::Right => {
                        desktop.step_desktop_focus(1, sh);
                        damage = DirtyRect::full(sw, sh);
                    }
                    KeyCode::Up | KeyCode::Left => {
                        desktop.step_desktop_focus(-1, sh);
                        damage = DirtyRect::full(sw, sh);
                    }
                    KeyCode::Enter | KeyCode::Char if ev.code == KeyCode::Enter || ev.ascii == b' ' => {
                        if let Some(slot) = desktop.kbd_desktop_idx {
                            let w_idx = DESKTOP_APPS[slot].0;
                            if w_idx == 2 {
                                files_app().refresh();
                            } else if w_idx == 9 {
                                security_app().refresh();
                            } else if w_idx == 16 {
                                installer_app().refresh();
                            }
                            desktop.raise_window(w_idx);
                            damage = damage
                                .union(desktop.windows[w_idx].bounds_with_shadow().expand(26))
                                .union(tb_rect);
                        }
                    }
                    _ => {}
                }
            } else if desktop.focused == 3
                && desktop.windows[3].is_visible()
                && desktop.settings_tab == SettingsTab::Wifi
                && wireless_ui().is_typing()
            {
                let (changed, toast) = wireless_ui().handle_key(ev, &mut tel.wifi, &mut tel.net);
                if let Some((msg, tone)) = toast {
                    desktop.show_toast(msg, desktop.tone_color(tone));
                    damage = damage.union(desktop.toast_dirty_rect(sw, sh));
                }
                if changed {
                    damage = damage.union(desktop.windows[3].bounds_with_shadow());
                }
            } else if ev.code == KeyCode::Tab
                && desktop.windows[desktop.focused].is_visible()
                && desktop.focused != 16
            {
                // Universal ZirvSDK Tab / Shift+Tab focus cycling inside ANY focused app window!
                let fi = desktop.focused;
                let rev = (ev.modifiers & KeyEvent::MOD_SHIFT) != 0;
                if desktop.cycle_window_widget(fi, rev, notes, calc, net_ui, clock, taskmgr, tel) {
                    damage = damage.union(desktop.windows[fi].bounds_with_shadow());
                }
            } else if (ev.code == KeyCode::Enter || (ev.code == KeyCode::Char && ev.ascii == b' '))
                && desktop.windows[desktop.focused].is_visible()
                && !matches!(desktop.focused, 0 | 4 | 7 | 12 | 13 | 16)
                && desktop.kbd_widget[desktop.focused].is_some()
            {
                // Activate keyboard-focused ZirvSDK widget
                let fi = desktop.focused;
                if let Some(wid) = desktop.kbd_widget[fi] {
                    let act_dmg = desktop.activate_window_widget(
                        fi, wid, sw, sh, notes, calc, net_ui, clock, games, taskmgr, tel,
                    );
                    damage = damage.union(act_dmg);
                }
            } else if desktop.focused == 2 && desktop.windows[2].is_visible() {
                if files_app().handle_key(ev) {
                    damage = damage.union(desktop.windows[2].bounds_with_shadow());
                }
            } else if desktop.focused == 4 && desktop.windows[4].is_visible() {
                if notes.handle_key(ev) {
                    damage = damage.union(desktop.windows[4].bounds_with_shadow());
                }
            } else if desktop.focused == 5 && desktop.windows[5].is_visible() {
                if calc.handle_key(ev) {
                    damage = damage.union(desktop.windows[5].bounds_with_shadow());
                }
            } else if desktop.focused == 11 && desktop.windows[11].is_visible() {
                if converter_app().handle_key(ev) {
                    damage = damage.union(desktop.windows[11].bounds_with_shadow());
                }
            } else if desktop.focused == 12 && desktop.windows[12].is_visible() {
                if browser_app().handle_key(ev) {
                    damage = damage.union(desktop.windows[12].bounds_with_shadow());
                }
            } else if desktop.focused == 13 && desktop.windows[13].is_visible() {
                if office_app().handle_key(ev) {
                    damage = damage.union(desktop.windows[13].bounds_with_shadow());
                }
            } else if desktop.focused == 14 && desktop.windows[14].is_visible() {
                if store_app().handle_key(ev) {
                    damage = damage.union(desktop.windows[14].bounds_with_shadow());
                }
            } else if desktop.focused == 16 && desktop.windows[16].is_visible() {
                if installer_app().handle_key(ev) {
                    damage = damage.union(desktop.windows[16].bounds_with_shadow());
                }
            } else if desktop.focused == 7 && desktop.windows[7].is_visible() {
                let gw = desktop.windows[7].w - 28;
                let gh = desktop.windows[7].h - TITLEBAR_H - 20;
                let (changed, meta) = games.handle_key_event(ev, gw, gh);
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

        // Sync live centralized UI style, theme mode, accent color, wallpaper, font, cursor & transparency
        if let Some(ref mut c) = comp {
            if *c.style() != desktop.style {
                c.set_style(desktop.style);
                damage = DirtyRect::full(sw, sh);
            }
            if c.set_theme(desktop.theme_mode, desktop.accent_idx) {
                damage = DirtyRect::full(sw, sh);
            }
            if c.set_wallpaper(desktop.wallpaper_idx) {
                damage = DirtyRect::full(sw, sh);
            }
            if c.set_font_style(desktop.font_style) {
                damage = DirtyRect::full(sw, sh);
            }
            if c.set_cursor_theme(desktop.cursor_theme) {
                damage = DirtyRect::full(sw, sh);
            }
            if c.set_cursor_shape(desktop.cursor_shape()) {
                cursor_moved = true;
            }
            if c.sync_gpu_state(&tel.gpu) {
                damage = DirtyRect::full(sw, sh);
            }
        }

        let now = sys::clock_monotonic();

        // Advance screensaver & screen-blank idle engine (~30 FPS while animated)
        if now.saturating_sub(last_saver_ns) >= 33_000_000 {
            last_saver_ns = now;
            if screensaver().update(now) {
                damage = DirtyRect::full(sw, sh);
            }
        }

        // Advance 60 FPS popup, window & toast animations
        let anim_dirty = desktop.tick_animations(now, sw, sh);
        if !anim_dirty.is_empty() {
            damage = damage.union(anim_dirty);
        }

        // Game loop only runs while an active realtime game is launched and its window is visible
        let mut game_only_dirty = false;
        let game_playing = desktop.windows[7].is_visible() && games.needs_realtime_tick();
        let hz = (tel.gpu.refresh_hz as u64).clamp(60, 144);
        let game_interval_ns = if matches!(games.active, GameTab::Velocity3D | GameTab::TheftRun) {
            1_000_000_000 / hz // Sync Zirv3D v2 AAA pacing to display refresh (60..144 Hz)
        } else {
            32_000_000 // ~30 FPS target for 2D arcade games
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

        // Live 30 FPS funky App Store & OTA Updater animations (zero CPU cost when closed/minimized)
        let store_anim = desktop.windows[14].is_visible();
        if store_anim && store_app().tick(now) {
            damage = damage.union(desktop.windows[14].bounds_with_shadow());
        }
        let upd_anim = desktop.windows[15].is_visible();
        if upd_anim && updater_app().tick(now) {
            damage = damage.union(desktop.windows[15].bounds_with_shadow());
        }

        if now.saturating_sub(last_refresh_ns) >= 1_000_000_000 {
            last_refresh_ns = now;
            tel.refresh();
            calendar_app().sync_rtc(&tel.rtc);
            if desktop.windows[9].is_visible() {
                security_app().refresh();
            }
            let open_n = desktop.windows.iter().filter(|w| w.open).count();
            taskmgr.record_sample(&tel.sys, &tel.net, open_n, game_playing);
            if let Some(ref mut c) = comp {
                if c.sync_gpu_state(&tel.gpu) {
                    damage = DirtyRect::full(sw, sh);
                }
            }
            damage = damage.union(DirtyRect::new(0, sh - TASKBAR_H, sw, TASKBAR_H));
            if login_overlay().locked {
                damage = DirtyRect::full(sw, sh);
            }
            for &idx in &[1usize, 3, 6, 9, 10] {
                if desktop.windows[idx].is_visible() {
                    damage = damage.union(desktop.windows[idx].bounds_with_shadow());
                }
            }
            if desktop.audio_flyout {
                damage = damage.union(desktop.audio_flyout_rect(sw, sh).expand(24));
            }
        }

        if !damage.is_empty() {
            if let Some(ref mut c) = comp {
                c.set_cursor_shape(desktop.cursor_shape());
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
        } else if cursor_moved && !screensaver().is_engaged() {
            if let Some(ref mut c) = comp {
                c.set_cursor_shape(desktop.cursor_shape());
                c.move_cursor_fast(desktop.mouse.x, desktop.mouse.y);
            }
        }

        if game_playing {
            sys::thread_sleep(2_000_000);
        } else if screensaver().active {
            sys::thread_sleep(28_000_000);
        } else if screensaver().blanked {
            sys::thread_sleep(90_000_000);
        } else if active_input || desktop.drag != DragState::None {
            sys::thread_sleep(4_000_000);
        } else if desktop.has_active_animations(now) {
            sys::thread_sleep(8_000_000);
        } else {
            let hz = (tel.gpu.refresh_hz as u64).clamp(60, 144);
            sys::thread_sleep(1_000_000_000 / hz);
        }
    }
}
