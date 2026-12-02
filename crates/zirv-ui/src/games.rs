//! Built-in **ZirvOS Games Library** powered by **ZirvFlux** & **Zirv3D**:
//! 1. **Neon Velocity 3D**: Real-time 3D skyline highway racer & stunt game powered by **Zirv3D**.
//! 2. **Theft Run 3D**: Open-city 3D driving, car-jacking & police pursuit game powered by **Zirv3D**.
//! 3. **Neon Snake**: Smooth modern arcade snake with glowing segments & high score tracking.
//! 4. **Brick Breaker**: Glossy multi-tier arcade paddle & ball game (mouse or keyboard).

use crate::game3d::NeonVelocity3D;
use crate::theft3d::TheftRun3D;
use core::fmt::Write;
use zirv_flux::{font_ui_15, font_ui_28, FluxCompositor};
use zirv_shell::BufWriter;
use zirvos_abi::{KeyCode, KeyEvent};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GameTab {
    Velocity3D = 0,
    TheftRun = 1,
    Snake = 2,
    Breaker = 3,
}

/// Metadata for each title displayed in the Gaming Console Hub.
pub struct GameCatalogEntry {
    pub tab: GameTab,
    pub title: &'static str,
    pub short_title: &'static str,
    pub genre: &'static str,
    pub badge: &'static str,
    pub desc_line1: &'static str,
    pub desc_line2: &'static str,
    pub controls: &'static str,
    pub accent: u32,
}

pub const GAME_CATALOG: [GameCatalogEntry; 4] = [
    GameCatalogEntry {
        tab: GameTab::Velocity3D,
        title: "Neon Velocity 3D",
        short_title: "Velocity 3D",
        genre: "3D Racing",
        badge: "ZIRV3D v2",
        desc_line1: "AAA PBR wet-asphalt skyline racer with HDR Bloom.",
        desc_line2: "Dynamic headlights, stunt ramps, Nitro & Auto-DRS.",
        controls: "A/D: Lane | Space: Nitro | C: Cam | Q: DRS | B: Bloom",
        accent: 0x38BDF8,
    },
    GameCatalogEntry {
        tab: GameTab::TheftRun,
        title: "Theft Run 3D",
        short_title: "Theft Run 3D",
        genre: "3D Open-City Action",
        badge: "ZIRV3D v2",
        desc_line1: "Open-city PBR night metropolis with dynamic sirens.",
        desc_line2: "Hijack 3D rides, grab cash beacons & evade patrol.",
        controls: "WASD: Drive | E: Car | Space: Nitro | C: Cam | Q: DRS",
        accent: 0xF59E0B,
    },
    GameCatalogEntry {
        tab: GameTab::Snake,
        title: "Neon Snake",
        short_title: "Neon Snake",
        genre: "Classic Arcade",
        badge: "ARCADE",
        desc_line1: "Guide a glowing neon snake across the grid.",
        desc_line2: "Eat ruby fruit, grow longer, and beat your best.",
        controls: "WASD/Arrows: Turn | Space: Pause | R: Restart",
        accent: 0x10B981,
    },
    GameCatalogEntry {
        tab: GameTab::Breaker,
        title: "Brick Breaker",
        short_title: "Brick Breaker",
        genre: "Neon Reflex",
        badge: "REFLEX",
        desc_line1: "Shatter glowing neon brick walls with precision.",
        desc_line2: "Steer the energy paddle with your mouse or keys.",
        controls: "Mouse or A/D/Arrows: Paddle | Space/R: Restart",
        accent: 0xEC4899,
    },
];

/// Fast deterministic PRNG (xorshift32) for `#![no_std]` games.
#[inline]
fn next_rng(state: &mut u32) -> u32 {
    let mut x = *state;
    if x == 0 {
        x = 0x5A56_1337;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

// =============================================================================
// 2. NEON SNAKE â€” Smooth Arcade Snake
// =============================================================================

const SNAKE_W: i32 = 28;
const SNAKE_H: i32 = 18;
const SNAKE_MAX: usize = 256;

pub struct SnakeGame {
    body: [(i32, i32); SNAKE_MAX],
    len: usize,
    dir: (i32, i32),
    food: (i32, i32),
    score: u32,
    best: u32,
    dead: bool,
    paused: bool,
    tick: u32,
    rng: u32,
}

impl SnakeGame {
    pub const fn new() -> Self {
        Self {
            body: [(10, 9); SNAKE_MAX],
            len: 4,
            dir: (1, 0),
            food: (18, 9),
            score: 0,
            best: 0,
            dead: false,
            paused: false,
            tick: 0,
            rng: 0x3391_CAFE,
        }
    }

    pub fn reset(&mut self) {
        self.len = 4;
        for i in 0..4 {
            self.body[i] = (12 - i as i32, 9);
        }
        self.dir = (1, 0);
        self.score = 0;
        self.dead = false;
        self.paused = false;
        self.spawn_food();
    }

    fn spawn_food(&mut self) {
        let r = next_rng(&mut self.rng);
        self.food = ((r as i32).abs() % SNAKE_W, ((r >> 8) as i32).abs() % SNAKE_H);
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if ev.code == KeyCode::Char && (ev.ascii == b'r' || ev.ascii == b'R') {
            self.reset();
            return true;
        }
        if ev.code == KeyCode::Char && ev.ascii == b' ' {
            if self.dead {
                self.reset();
            } else {
                self.paused = !self.paused;
            }
            return true;
        }
        let next = match ev.code {
            KeyCode::Up => Some((0, -1)),
            KeyCode::Down => Some((0, 1)),
            KeyCode::Left => Some((-1, 0)),
            KeyCode::Right => Some((1, 0)),
            KeyCode::Char => match ev.ascii {
                b'w' | b'W' => Some((0, -1)),
                b's' | b'S' => Some((0, 1)),
                b'a' | b'A' => Some((-1, 0)),
                b'd' | b'D' => Some((1, 0)),
                _ => None,
            },
            _ => None,
        };
        if let Some((dx, dy)) = next {
            if dx + self.dir.0 != 0 || dy + self.dir.1 != 0 {
                self.dir = (dx, dy);
                return true;
            }
        }
        false
    }

    pub fn step(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        if self.dead || self.paused || self.tick % 3 != 0 {
            return;
        }
        let head = (self.body[0].0 + self.dir.0, self.body[0].1 + self.dir.1);
        if head.0 < 0 || head.1 < 0 || head.0 >= SNAKE_W || head.1 >= SNAKE_H {
            self.dead = true;
            return;
        }
        for i in 0..self.len {
            if self.body[i] == head {
                self.dead = true;
                return;
            }
        }
        let ate = head == self.food;
        if ate && self.len < SNAKE_MAX {
            self.len += 1;
            self.score += 10;
            if self.score > self.best {
                self.best = self.score;
            }
            self.spawn_food();
        }
        for i in (1..self.len).rev() {
            self.body[i] = self.body[i - 1];
        }
        self.body[0] = head;
    }

    pub fn render(&self, comp: &mut FluxCompositor, x: i32, y: i32, w: i32, h: i32) {
        let cell = ((w - 20) / SNAKE_W).min((h - 52) / SNAKE_H).max(12);
        let gw = cell * SNAKE_W;
        let gh = cell * SNAKE_H;
        let gx = x + (w - gw) / 2;
        let gy = y + 34;

        let mut buf = [0u8; 64];
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "Score: {}   |   Best: {}   |   WASD/Arrows to move, R to restart", self.score, self.best);
        comp.draw_ui(gx, y + 6, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), comp.palette().text_primary);

        comp.fill_rounded_rect(gx, gy, gw, gh, 0x070E1C, 245);
        comp.stroke_rect_alpha(gx, gy, gw, gh, 0x10B981, 180);

        // Energy Apple
        let fx = gx + self.food.0 * cell + cell / 2;
        let fy = gy + self.food.1 * cell + cell / 2;
        comp.fill_circle_aa(fx, fy, cell / 2, 0xF43F5E, 95);
        comp.fill_circle_aa(fx, fy, (cell / 3).max(4), 0xFB7185, 255);

        // Glowing Neon Snake
        for i in (0..self.len).rev() {
            let (sx, sy) = self.body[i];
            let col = if i == 0 { 0x6EE7B7 } else { 0x10B981 };
            comp.fill_rounded_rect(
                gx + sx * cell + 2,
                gy + sy * cell + 2,
                cell - 4,
                cell - 4,
                col,
                255,
            );
        }

        if self.dead {
            let cw = 260;
            let ch = 96;
            let bx = gx + (gw - cw) / 2;
            let by = gy + (gh - ch) / 2;
            comp.draw_glass_panel(bx, by, cw, ch, 0x0F172A, 225, true, 0xF43F5E);
            let f28 = font_ui_28();
            let t = "Game Over";
            comp.draw_heading(bx + (cw - f28.measure_str(t)) / 2, by + 14, t, 0xFDA4AF);
            let s = "Press Space or R to play again";
            comp.draw_ui(bx + (cw - font_ui_15().measure_str(s)) / 2, by + 58, s, 0xF8FAFC);
        }
    }
}

// =============================================================================
// 3. BRICK BREAKER â€” Fast Glossy Arcade Paddle & Ball
// =============================================================================

const BR_COLS: usize = 10;
const BR_ROWS: usize = 5;

pub struct BreakerGame {
    bricks: [[bool; BR_COLS]; BR_ROWS],
    paddle_x: i32,
    ball_x: i32,
    ball_y: i32,
    vx: i32,
    vy: i32,
    score: u32,
    lives: i32,
    over: bool,
}

impl BreakerGame {
    pub const fn new() -> Self {
        Self {
            bricks: [[true; BR_COLS]; BR_ROWS],
            paddle_x: 260,
            ball_x: 310,
            ball_y: 280,
            vx: 5,
            vy: -6,
            score: 0,
            lives: 3,
            over: false,
        }
    }

    pub fn reset(&mut self) {
        self.bricks = [[true; BR_COLS]; BR_ROWS];
        self.paddle_x = 260;
        self.ball_x = 310;
        self.ball_y = 280;
        self.vx = 5;
        self.vy = -6;
        self.score = 0;
        self.lives = 3;
        self.over = false;
    }

    pub fn set_paddle_from_mouse(&mut self, local_x: i32, area_w: i32) {
        self.paddle_x = (local_x - 48).clamp(8, (area_w - 104).max(8));
    }

    pub fn handle_key(&mut self, ev: KeyEvent, area_w: i32) -> bool {
        if ev.code == KeyCode::Char && (ev.ascii == b'r' || ev.ascii == b'R' || (ev.ascii == b' ' && self.over)) {
            self.reset();
            return true;
        }
        match ev.code {
            KeyCode::Left => {
                self.paddle_x = (self.paddle_x - 30).max(8);
                true
            }
            KeyCode::Right => {
                self.paddle_x = (self.paddle_x + 30).min((area_w - 104).max(8));
                true
            }
            KeyCode::Char if ev.ascii == b'a' || ev.ascii == b'A' => {
                self.paddle_x = (self.paddle_x - 30).max(8);
                true
            }
            KeyCode::Char if ev.ascii == b'd' || ev.ascii == b'D' => {
                self.paddle_x = (self.paddle_x + 30).min((area_w - 104).max(8));
                true
            }
            _ => false,
        }
    }

    pub fn step(&mut self, area_w: i32, area_h: i32) {
        if self.over || area_w < 120 || area_h < 120 {
            return;
        }
        self.ball_x += self.vx;
        self.ball_y += self.vy;

        if self.ball_x <= 10 {
            self.ball_x = 10;
            self.vx = self.vx.abs();
        } else if self.ball_x >= area_w - 10 {
            self.ball_x = area_w - 10;
            self.vx = -self.vx.abs();
        }
        if self.ball_y <= 10 {
            self.ball_y = 10;
            self.vy = self.vy.abs();
        }

        // Paddle bounce
        let py = area_h - 28;
        if self.vy > 0
            && self.ball_y >= py - 8
            && self.ball_y <= py + 12
            && self.ball_x >= self.paddle_x - 6
            && self.ball_x <= self.paddle_x + 102
        {
            self.vy = -self.vy.abs();
            let hit = (self.ball_x - (self.paddle_x + 48)) / 12;
            self.vx = (hit * 2).clamp(-8, 8);
            if self.vx == 0 {
                self.vx = 3;
            }
        }

        // Brick collisions
        let bw = (area_w - 28) / (BR_COLS as i32);
        let bh = 22;
        let mut any_left = false;
        'rows: for r in 0..BR_ROWS {
            for c in 0..BR_COLS {
                if !self.bricks[r][c] {
                    continue;
                }
                any_left = true;
                let bx = 14 + (c as i32) * bw;
                let by = 22 + (r as i32) * (bh + 6);
                if self.ball_x >= bx - 6
                    && self.ball_x <= bx + bw + 2
                    && self.ball_y >= by - 6
                    && self.ball_y <= by + bh + 6
                {
                    self.bricks[r][c] = false;
                    self.vy = -self.vy;
                    self.score += 25;
                    break 'rows;
                }
            }
        }
        if !any_left {
            self.bricks = [[true; BR_COLS]; BR_ROWS];
            self.score += 200;
        }

        // Missed ball
        if self.ball_y > area_h + 6 {
            self.lives -= 1;
            if self.lives <= 0 {
                self.over = true;
            } else {
                self.ball_x = self.paddle_x + 48;
                self.ball_y = py - 18;
                self.vy = -6;
            }
        }
    }

    pub fn render(&self, comp: &mut FluxCompositor, x: i32, y: i32, w: i32, h: i32) {
        let ay = y + 30;
        let ah = (h - 30).max(160);

        let mut buf = [0u8; 72];
        let mut bw_txt = BufWriter::new(&mut buf);
        let _ = write!(bw_txt, "Score: {}   |   Lives: {}   |   Move mouse or A/D to steer", self.score, self.lives);
        comp.draw_ui(x + 4, y + 4, core::str::from_utf8(bw_txt.as_bytes()).unwrap_or(""), comp.palette().text_primary);

        comp.fill_rounded_rect(x, ay, w, ah, 0x080F1E, 245);
        comp.stroke_rect_alpha(x, ay, w, ah, 0xEC4899, 175);

        let row_cols = [0xF43F5E, 0xF59E0B, 0x10B981, 0x38BDF8, 0xA78BFA];
        let bw = (w - 28) / (BR_COLS as i32);
        let bh = 22;
        for r in 0..BR_ROWS {
            for c in 0..BR_COLS {
                if !self.bricks[r][c] {
                    continue;
                }
                let bx = x + 14 + (c as i32) * bw;
                let by = ay + 22 + (r as i32) * (bh + 6);
                comp.fill_rounded_rect(bx, by, bw - 6, bh, row_cols[r], 240);
                comp.fill_rect_alpha(bx + 2, by + 1, (bw - 10).max(0), bh / 2, 0xFFFFFF, 55);
            }
        }

        // Glossy paddle
        let py = ay + ah - 28;
        comp.fill_rounded_rect(x + self.paddle_x, py, 96, 13, 0x38BDF8, 255);
        comp.fill_rect_alpha(x + self.paddle_x + 3, py + 1, 90, 5, 0xFFFFFF, 95);

        // Glowing neon ball
        comp.fill_circle_aa(x + self.ball_x, ay + self.ball_y, 9, 0xF472B6, 90);
        comp.fill_circle_aa(x + self.ball_x, ay + self.ball_y, 6, 0xFFFFFF, 255);

        if self.over {
            let cw = 260;
            let ch = 96;
            let bx = x + (w - cw) / 2;
            let by = ay + (ah - ch) / 2;
            comp.draw_glass_panel(bx, by, cw, ch, 0x0F172A, 225, true, 0xEC4899);
            let f28 = font_ui_28();
            let t = "Game Over";
            comp.draw_heading(bx + (cw - f28.measure_str(t)) / 2, by + 14, t, 0xF9A8D4);
            let s = "Press Space or R to play again";
            comp.draw_ui(bx + (cw - font_ui_15().measure_str(s)) / 2, by + 58, s, 0xF8FAFC);
        }
    }
}

// =============================================================================
// Unified Games Arcade Container
// =============================================================================

/// Unified Gaming Console Hub & 4-Title Arcade Container.
///
/// Opens cleanly to a console-style Game Library Hub (`in_hub == true`) where users browse
/// cover art cards and choose which game to launch, rather than auto-starting a game.
pub struct GamesSuite {
    pub in_hub: bool,
    pub selected: usize,
    pub active: GameTab,
    pub velocity3d: NeonVelocity3D,
    pub theft_run: TheftRun3D,
    pub snake: SnakeGame,
    pub breaker: BreakerGame,
}

/// Interactive hit-test button codes inside the Games window (both Console Hub & In-Game bar).
pub const HUB_BTN_PLAY: usize = 10;
pub const PLAY_BTN_LIBRARY: usize = 20;
pub const PLAY_BTN_RESTART: usize = 21;

impl GamesSuite {
    pub const fn new() -> Self {
        Self {
            in_hub: true,
            selected: 0,
            active: GameTab::Velocity3D,
            velocity3d: NeonVelocity3D::new(),
            theft_run: TheftRun3D::new(),
            snake: SnakeGame::new(),
            breaker: BreakerGame::new(),
        }
    }

    pub fn init(&mut self) {
        self.in_hub = true;
        self.selected = 0;
        self.velocity3d.reset();
        self.theft_run.reset();
        self.snake.reset();
        self.breaker.reset();
    }

    pub fn launch_index(&mut self, idx: usize) -> (&'static str, u32) {
        let i = idx.min(GAME_CATALOG.len() - 1);
        self.selected = i;
        let entry = &GAME_CATALOG[i];
        self.active = entry.tab;
        self.in_hub = false;
        self.reset_active();
        let title = match entry.tab {
            GameTab::Velocity3D => "Games - Neon Velocity 3D",
            GameTab::TheftRun => "Games - Theft Run 3D",
            GameTab::Snake => "Games - Neon Snake",
            GameTab::Breaker => "Games - Brick Breaker",
        };
        (title, entry.accent)
    }

    pub fn return_to_hub(&mut self) -> (&'static str, u32) {
        self.in_hub = true;
        ("Games", GAME_CATALOG[self.selected].accent)
    }

    pub fn reset_active(&mut self) {
        match self.active {
            GameTab::Velocity3D => self.velocity3d.reset(),
            GameTab::TheftRun => self.theft_run.reset(),
            GameTab::Snake => self.snake.reset(),
            GameTab::Breaker => self.breaker.reset(),
        }
    }

    /// Handle keyboard navigation in the Console Hub (`Left`/`Right`/`A`/`D` browse, `Enter`/`Space` play)
    /// or route input to the active game when playing (`Backspace` returns to Console Hub).
    /// Returns `(changed, optional_new_window_title_and_accent)`.
    pub fn handle_key_event(&mut self, ev: KeyEvent, area_w: i32) -> (bool, Option<(&'static str, u32)>) {
        if self.in_hub {
            match ev.code {
                KeyCode::Left => {
                    self.selected = if self.selected == 0 { GAME_CATALOG.len() - 1 } else { self.selected - 1 };
                    return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
                }
                KeyCode::Right => {
                    self.selected = (self.selected + 1) % GAME_CATALOG.len();
                    return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
                }
                KeyCode::Enter => {
                    let meta = self.launch_index(self.selected);
                    return (true, Some(meta));
                }
                KeyCode::Char => match ev.ascii {
                    b'a' | b'A' => {
                        self.selected = if self.selected == 0 { GAME_CATALOG.len() - 1 } else { self.selected - 1 };
                        return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
                    }
                    b'd' | b'D' => {
                        self.selected = (self.selected + 1) % GAME_CATALOG.len();
                        return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
                    }
                    b' ' => {
                        let meta = self.launch_index(self.selected);
                        return (true, Some(meta));
                    }
                    b'1'..=b'4' => {
                        let idx = (ev.ascii - b'1') as usize;
                        let meta = self.launch_index(idx);
                        return (true, Some(meta));
                    }
                    _ => return (false, None),
                },
                _ => return (false, None),
            }
        }

        // In-Game: Backspace returns cleanly to the Gaming Console Hub!
        if ev.code == KeyCode::Backspace {
            let meta = self.return_to_hub();
            return (true, Some(meta));
        }

        let handled = match self.active {
            GameTab::Velocity3D => self.velocity3d.handle_key(ev),
            GameTab::TheftRun => self.theft_run.handle_key(ev),
            GameTab::Snake => self.snake.handle_key(ev),
            GameTab::Breaker => self.breaker.handle_key(ev, area_w),
        };
        (handled, None)
    }

    pub fn step(&mut self, area_w: i32, area_h: i32) {
        if self.in_hub {
            return;
        }
        match self.active {
            GameTab::Velocity3D => self.velocity3d.step(),
            GameTab::TheftRun => self.theft_run.step(),
            GameTab::Snake => self.snake.step(),
            GameTab::Breaker => self.breaker.step(area_w, area_h - 68),
        }
    }

    /// Hit-test buttons/cards inside the Games window content region `(bx, by, bw, bh)`.
    pub fn hit_test(&self, px: i32, py: i32, bx: i32, by: i32, bw: i32) -> Option<usize> {
        if self.in_hub {
            // Hero "Play Now" button
            let play_x = bx + 302;
            let play_y = by + 188;
            if px >= play_x && px < play_x + 168 && py >= play_y && py < play_y + 38 {
                return Some(HUB_BTN_PLAY);
            }
            // 4 Horizontal Console Game Cards
            let gap = 12;
            let card_w = (bw - gap * 3) / 4;
            let shelf_y = by + 286;
            let card_h = 188;
            for i in 0..GAME_CATALOG.len() {
                let cx = bx + (i as i32) * (card_w + gap);
                if px >= cx && px < cx + card_w && py >= shelf_y - 8 && py < shelf_y + card_h {
                    return Some(i);
                }
            }
            None
        } else {
            // In-Game Top Bar: `< Library` button (left) and `Restart` button (right)
            if py >= by && py < by + 30 {
                if px >= bx && px < bx + 114 {
                    return Some(PLAY_BTN_LIBRARY);
                }
                if px >= bx + bw - 96 && px < bx + bw {
                    return Some(PLAY_BTN_RESTART);
                }
            }
            None
        }
    }

    /// Handle click inside the Games window content area.
    /// Returns optional `(new_window_title, new_window_accent)` when state changes.
    pub fn handle_click(&mut self, px: i32, py: i32, bx: i32, by: i32, bw: i32) -> Option<(&'static str, u32)> {
        let hit = self.hit_test(px, py, bx, by, bw)?;
        if self.in_hub {
            if hit == HUB_BTN_PLAY {
                return Some(self.launch_index(self.selected));
            }
            if hit < GAME_CATALOG.len() {
                if self.selected == hit {
                    // Clicking an already-highlighted console card launches it immediately!
                    return Some(self.launch_index(hit));
                } else {
                    self.selected = hit;
                    return Some(("Games", GAME_CATALOG[hit].accent));
                }
            }
            None
        } else {
            if hit == PLAY_BTN_LIBRARY {
                return Some(self.return_to_hub());
            }
            if hit == PLAY_BTN_RESTART {
                self.reset_active();
            }
            None
        }
    }

    /// Fast-path direct render of ONLY the active game canvas (skips top bar & window chrome).
    pub fn render_active_only(&mut self, comp: &mut FluxCompositor, x: i32, y: i32, w: i32, h: i32) {
        if self.in_hub {
            return;
        }
        let gy = y + 38;
        let gh = (h - 38).max(200);
        match self.active {
            GameTab::Velocity3D => self.velocity3d.render(comp, x, gy, w, gh),
            GameTab::TheftRun => self.theft_run.render(comp, x, gy, w, gh),
            GameTab::Snake => self.snake.render(comp, x, gy, w, gh),
            GameTab::Breaker => self.breaker.render(comp, x, gy, w, gh),
        }
    }

    /// Draw stylized custom cover art for game `idx` inside `(ax, ay, aw, ah)`.
    fn draw_cover_art(comp: &mut FluxCompositor, idx: usize, ax: i32, ay: i32, aw: i32, ah: i32) {
        match idx {
            0 => {
                // Neon Velocity 3D cover: synth sunset, glowing sun, perspective 3D highway & red sports car
                let hy = ay + (ah * 52) / 100;
                comp.fill_rect(ax, ay, aw, hy - ay, 0x090D24);
                comp.fill_rect_alpha(ax, ay + (hy - ay) / 2, aw, hy - ay - (hy - ay) / 2, 0x4C1D95, 165);
                comp.fill_rect(ax, hy, aw, ay + ah - hy, 0x141B30);
                // Glowing retro sunset sun
                let sun_r = (ah / 5).clamp(14, 30);
                comp.fill_circle_aa(ax + aw / 2, hy - sun_r / 2, sun_r + 6, 0xEC4899, 75);
                comp.fill_circle_aa(ax + aw / 2, hy - sun_r / 2, sun_r, 0xFDE047, 255);
                comp.fill_rect(ax + aw / 2 - sun_r, hy - 5, sun_r * 2, 2, 0x4C1D95);
                comp.fill_rect(ax + aw / 2 - sun_r, hy - 10, sun_r * 2, 2, 0x4C1D95);
                // Neon horizon seam & highway rails
                comp.fill_rect(ax, hy, aw, 2, 0xEC4899);
                let steps = (ay + ah - hy).max(1);
                for s in 0..steps {
                    let spread = (s * (aw / 2 - 8)) / steps;
                    let lx = (ax + aw / 2 - 12 - spread).max(ax);
                    let rx = (ax + aw / 2 + 12 + spread).min(ax + aw - 3);
                    comp.fill_rect(lx, hy + s, 3, 1, 0xEC4899);
                    comp.fill_rect(rx, hy + s, 3, 1, 0xEC4899);
                    if s % 10 < 5 {
                        comp.fill_rect(ax + aw / 2 - 1, hy + s, 2, 1, 0xFACC15);
                    }
                }
                // Stylized 3D sports car silhouette + cyan spoiler & twin nitro glow
                let cx = ax + aw / 2;
                let cy = ay + ah - (ah / 4).max(20);
                comp.fill_rounded_rect(cx - 22, cy - 8, 44, 16, 0xEF4444, 255);
                comp.fill_rect(cx - 24, cy - 11, 48, 4, 0x38BDF8);
                comp.fill_rect(cx - 18, cy - 2, 36, 4, 0x7DD3FC);
                comp.fill_circle_aa(cx - 10, cy + 9, 5, 0x38BDF8, 190);
                comp.fill_circle_aa(cx + 10, cy + 9, 5, 0x38BDF8, 190);
            }
            1 => {
                // Theft Run cover: night neon city streets, buildings, cash stash, red car & police lights
                comp.fill_rect(ax, ay, aw, ah, 0x1E2533);
                // Sidewalk + neon rooftop corners
                let bw = (aw * 30) / 100;
                let bh = (ah * 32) / 100;
                comp.fill_rect(ax + 4, ay + 4, bw, bh, 0x1E3A5F);
                comp.stroke_rect_alpha(ax + 4, ay + 4, bw, bh, 0x38BDF8, 210);
                comp.fill_rect(ax + aw - bw - 4, ay + 4, bw, bh, 0x4C1D95);
                comp.stroke_rect_alpha(ax + aw - bw - 4, ay + 4, bw, bh, 0xEC4899, 210);
                comp.fill_rect(ax + 4, ay + ah - bh - 4, bw, bh, 0x14532D);
                comp.fill_circle_aa(ax + 4 + bw / 2, ay + ah - bh / 2 - 4, (bh / 3).max(6), 0x22C55E, 240);
                comp.fill_rect(ax + aw - bw - 4, ay + ah - bh - 4, bw, bh, 0x5C2B29);
                comp.stroke_rect_alpha(ax + aw - bw - 4, ay + ah - bh - 4, bw, bh, 0xF59E0B, 210);
                // Dashed yellow avenue
                for d in 0..(aw / 18) {
                    comp.fill_rect(ax + 8 + d * 18, ay + ah / 2 - 1, 10, 2, 0xFACC15);
                }
                // Red player sports car + headlights
                let pcx = ax + (aw * 36) / 100;
                let pcy = ay + ah / 2;
                comp.fill_circle_aa(pcx + 18, pcy, 9, 0xFEF08A, 80);
                comp.fill_rounded_rect(pcx - 14, pcy - 8, 28, 16, 0xEF4444, 255);
                comp.fill_rect(pcx - 6, pcy - 5, 12, 10, 0x0F172A);
                // Police cruiser with red/blue siren
                let ccx = ax + (aw * 72) / 100;
                comp.fill_rounded_rect(ccx - 13, pcy - 7, 26, 14, 0x1E293B, 255);
                comp.fill_circle_aa(ccx - 3, pcy, 6, 0xEF4444, 180);
                comp.fill_circle_aa(ccx + 3, pcy, 6, 0x3B82F6, 180);
                // Glowing Cash `$`
                comp.fill_circle_aa(ax + aw / 2, ay + (ah * 24) / 100, 10, 0xFACC15, 240);
            }
            2 => {
                // Neon Snake cover: emerald grid + coiled luminous snake + ruby apple
                comp.fill_rect(ax, ay, aw, ah, 0x07131D);
                for gx in (ax + 16..ax + aw).step_by(16) {
                    comp.fill_rect_alpha(gx, ay, 1, ah, 0x10B981, 32);
                }
                for gy in (ay + 16..ay + ah).step_by(16) {
                    comp.fill_rect_alpha(ax, gy, aw, 1, 0x10B981, 32);
                }
                let cy = ay + ah / 2;
                let seg = (aw / 11).clamp(10, 18);
                for s in 0..6 {
                    let sx = ax + 18 + s * (seg + 2);
                    let sy = if s < 3 { cy + 8 } else { cy - 8 };
                    let col = if s == 5 { 0x6EE7B7 } else { 0x10B981 };
                    comp.fill_rounded_rect(sx, sy, seg, seg, col, 255);
                }
                comp.fill_rounded_rect(ax + 18 + 2 * (seg + 2), cy - 8, seg, seg + 16, 0x10B981, 255);
                // Glowing ruby fruit
                let fx = ax + (aw * 78) / 100;
                let fy = cy - 4;
                comp.fill_circle_aa(fx, fy, 11, 0xF43F5E, 95);
                comp.fill_circle_aa(fx, fy, 6, 0xFB7185, 255);
            }
            _ => {
                // Brick Breaker cover: multi-tier glowing neon bricks + cyan paddle + pink orb
                comp.fill_rect(ax, ay, aw, ah, 0x110B22);
                let cols = [0xF43F5E, 0xF59E0B, 0x10B981, 0x38BDF8];
                let bw = ((aw - 16) / 5).max(16);
                let bh = ((ah * 11) / 100).clamp(8, 14);
                for (r, &col) in cols.iter().enumerate() {
                    for c in 0..5 {
                        if (r + c) % 4 == 3 { continue; }
                        let bx = ax + 8 + (c as i32) * bw;
                        let by = ay + 12 + (r as i32) * (bh + 5);
                        comp.fill_rounded_rect(bx, by, bw - 4, bh, col, 240);
                    }
                }
                // Paddle + energy ball
                let pw = (aw * 36) / 100;
                comp.fill_rounded_rect(ax + (aw - pw) / 2, ay + ah - 18, pw, 9, 0x38BDF8, 255);
                comp.fill_circle_aa(ax + (aw * 58) / 100, ay + (ah * 68) / 100, 9, 0xEC4899, 110);
                comp.fill_circle_aa(ax + (aw * 58) / 100, ay + (ah * 68) / 100, 5, 0xFFFFFF, 255);
            }
        }
        comp.stroke_rect_alpha(ax, ay, aw, ah, GAME_CATALOG[idx].accent, 175);
    }

    fn render_console_hub(
        &self,
        comp: &mut FluxCompositor,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        hovered_btn: Option<usize>,
    ) {
        let pal = comp.palette();
        let sel = &GAME_CATALOG[self.selected];

        // 1. Sleek Gaming Console Header Bar
        comp.draw_heading(x + 4, y - 2, "Game Library", pal.text_primary);
        comp.fill_rounded_rect(x + 196, y + 6, 118, 22, sel.accent, 45);
        comp.stroke_rect_alpha(x + 196, y + 6, 118, 22, sel.accent, 165);
        comp.draw_ui(x + 206, y + 8, "4 Titles Ready", sel.accent);

        let hint = "Arrows: Browse  |  Enter: Play";
        let hw = font_ui_15().measure_str(hint);
        comp.draw_ui(x + w - hw - 4, y + 8, hint, pal.text_muted);

        // 2. Refined Console Hero Showcase Banner for Selected Game
        let hero_y = y + 38;
        let hero_h = 204;
        comp.draw_glass_card(x, hero_y, w, hero_h, pal.card_bg, pal.card_border);

        // Hero Cover Artwork (Left)
        let art_x = x + 14;
        let art_y = hero_y + 14;
        let art_w = 268;
        let art_h = hero_h - 28;
        Self::draw_cover_art(comp, self.selected, art_x, art_y, art_w, art_h);
        // Subtle corner tag on cover art
        let bw_tag = font_ui_15().measure_str(sel.badge) + 14;
        comp.fill_rounded_rect(art_x + 8, art_y + 8, bw_tag, 20, 0x0B101B, 215);
        comp.draw_ui(art_x + 15, art_y + 9, sel.badge, 0xE2E8F0);

        // Hero Game Info + Clean Primary "Play Now" Button (Right)
        let tx = x + 302;
        let max_tx = x + w - 16;
        comp.draw_ui(tx, hero_y + 16, sel.genre, pal.accent);
        comp.draw_heading(tx, hero_y + 36, sel.title, pal.text_primary);
        comp.draw_ui_clipped(tx, hero_y + 78, max_tx, sel.desc_line1, pal.text_secondary);
        comp.draw_ui_clipped(tx, hero_y + 98, max_tx, sel.desc_line2, pal.text_secondary);
        comp.draw_ui_clipped(tx, hero_y + 124, max_tx, sel.controls, pal.text_muted);

        let play_hov = hovered_btn == Some(HUB_BTN_PLAY);
        comp.draw_glass_button(tx, hero_y + 150, 168, 38, pal.accent, pal.accent, true, play_hov);
        let ptxt = "Play Now";
        let pw = font_ui_15().measure_str(ptxt);
        comp.draw_ui(tx + (168 - pw) / 2, hero_y + 160, ptxt, 0xFFFFFF);

        // 3. Clean Console Horizontal Game Shelf (4 Cards)
        let label_y = hero_y + hero_h + 14;
        comp.draw_ui(x + 4, label_y, "Choose a Game to Play", pal.text_secondary);

        let shelf_y = label_y + 28;
        let gap = 12;
        let card_w = (w - gap * 3) / 4;
        let card_h = (y + h - shelf_y).clamp(150, 192);

        for (i, entry) in GAME_CATALOG.iter().enumerate() {
            let cx = x + (i as i32) * (card_w + gap);
            let is_sel = self.selected == i;
            let is_hov = hovered_btn == Some(i);
            let lift = if is_sel { -4 } else if is_hov { -2 } else { 0 };
            let cy = shelf_y + lift;

            let card_bg = if is_sel { pal.btn_base } else { pal.card_bg };
            let border = if is_sel { pal.accent } else if is_hov { pal.btn_border } else { pal.card_border };
            comp.draw_glass_card(cx, cy, card_w, card_h, card_bg, border);
            if is_sel {
                comp.stroke_rect_alpha(cx, cy, card_w, card_h, pal.accent, 215);
            }

            // Miniature Cover Art Thumbnail
            let thumb_h = (card_h - 74).max(74);
            Self::draw_cover_art(comp, i, cx + 10, cy + 10, card_w - 20, thumb_h);

            // Title & Genre
            let ty = cy + 16 + thumb_h;
            comp.draw_ui_clipped(
                cx + 12,
                ty,
                cx + card_w - 10,
                entry.short_title,
                pal.text_primary,
            );
            comp.draw_ui_clipped(
                cx + 12,
                ty + 20,
                cx + card_w - 10,
                if is_sel { "Press Enter to Play" } else { entry.genre },
                if is_sel { pal.accent } else { pal.text_muted },
            );
        }
    }

    pub fn render(
        &mut self,
        comp: &mut FluxCompositor,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        hovered_btn: Option<usize>,
    ) {
        if self.in_hub {
            self.render_console_hub(comp, x, y, w, h, hovered_btn);
            return;
        }

        let pal = comp.palette();
        let cur = &GAME_CATALOG[self.selected];

        // Clean In-Game Console Top Bar: `< Library` + Game Title + `Restart`
        comp.draw_glass_button(
            x,
            y,
            114,
            30,
            pal.btn_base,
            cur.accent,
            false,
            hovered_btn == Some(PLAY_BTN_LIBRARY),
        );
        let lw = font_ui_15().measure_str("< Library");
        comp.draw_ui(x + (114 - lw) / 2, y + 6, "< Library", pal.text_primary);

        let tw = font_ui_15().measure_str(cur.title);
        comp.draw_ui(x + (w - tw) / 2, y + 6, cur.title, cur.accent);

        let rx = x + w - 96;
        comp.draw_glass_button(
            rx,
            y,
            96,
            30,
            pal.btn_base,
            0xF59E0B,
            false,
            hovered_btn == Some(PLAY_BTN_RESTART),
        );
        let rw = font_ui_15().measure_str("Restart");
        comp.draw_ui(rx + (96 - rw) / 2, y + 6, "Restart", pal.text_primary);

        let gy = y + 38;
        let gh = (h - 38).max(200);
        match self.active {
            GameTab::Velocity3D => self.velocity3d.render(comp, x, gy, w, gh),
            GameTab::TheftRun => self.theft_run.render(comp, x, gy, w, gh),
            GameTab::Snake => self.snake.render(comp, x, gy, w, gh),
            GameTab::Breaker => self.breaker.render(comp, x, gy, w, gh),
        }
    }
}
