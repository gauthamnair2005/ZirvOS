//! Built-in **ZirvOS Games Library** powered by **ZirvFlux** & **Zirv3D**:
//! 1. **Neon Velocity 3D**: Real-time 3D skyline highway racer & stunt game powered by **Zirv3D**.
//! 2. **Theft Run 3D**: Open-city 3D driving, car-jacking & police pursuit game powered by **Zirv3D**.
//! 3. **Neon Snake**: Smooth modern arcade snake with glowing segments & high score tracking.
//! 4. **Brick Breaker**: Glossy multi-tier arcade paddle & ball game (mouse or keyboard).
//! 5. **Prism Blocks**: Classic falling tetromino puzzle with ghost preview & next-piece HUD.
//! 6. **Crystal 2048**: Luminous 4x4 sliding tile puzzle with jewel color tiers.
//! 7. **Cyber Pong**: High-speed reflex paddle duel vs. reactive AI (mouse or keyboard).
//! 8. **Mine Sweeper**: Classic 12x9 logic puzzle with safe first-click & flag mode.

use crate::extra_games::{BlocksGame, Game2048, MinesGame, PongGame};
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
    Blocks = 4,
    Tile2048 = 5,
    Pong = 6,
    Mines = 7,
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

pub const GAME_CATALOG: [GameCatalogEntry; 8] = [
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
    GameCatalogEntry {
        tab: GameTab::Blocks,
        title: "Prism Blocks",
        short_title: "Prism Blocks",
        genre: "Falling Puzzle",
        badge: "PUZZLE",
        desc_line1: "Stack glossy crystal tetrominoes and clear lines.",
        desc_line2: "Includes landing ghost guide, wall kicks & levels.",
        controls: "A/D/Arrows: Move | W/Up: Rotate | Space: Hard Drop",
        accent: 0xA855F7,
    },
    GameCatalogEntry {
        tab: GameTab::Tile2048,
        title: "Crystal 2048",
        short_title: "Crystal 2048",
        genre: "Tile Strategy",
        badge: "STRATEGY",
        desc_line1: "Slide luminous glass tiles to combine matching powers.",
        desc_line2: "Climb from 2 to 2048 and chase your highest score.",
        controls: "WASD or Arrows: Slide Board | R: New Game",
        accent: 0x3B82F6,
    },
    GameCatalogEntry {
        tab: GameTab::Pong,
        title: "Cyber Pong",
        short_title: "Cyber Pong",
        genre: "Arcade Duel",
        badge: "VS AI",
        desc_line1: "Fast-paced neon rally duel against a reactive AI.",
        desc_line2: "Angle shots off the paddle edge; first to 7 wins.",
        controls: "Mouse Y or W/S/Up/Down: Paddle | R: Rematch",
        accent: 0x06B6D4,
    },
    GameCatalogEntry {
        tab: GameTab::Mines,
        title: "Mine Sweeper",
        short_title: "Mine Sweeper",
        genre: "Logic Grid",
        badge: "CLASSIC",
        desc_line1: "Uncover safe crystal tiles and flag all 16 mines.",
        desc_line2: "Safe first-click guarantee with auto zero-cascade.",
        controls: "Left-Click: Dig | Right-Click or F: Flag | R: Reset",
        accent: 0xF43F5E,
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

/// Unified Gaming Console Hub & 8-Title Arcade Container.
pub struct GamesSuite {
    pub in_hub: bool,
    pub category: usize, // 0 = All, 1 = 3D Action, 2 = Arcade, 3 = Puzzle
    pub selected: usize,
    pub active: GameTab,
    pub hub_tick: u32,
    pub velocity3d: NeonVelocity3D,
    pub theft_run: TheftRun3D,
    pub snake: SnakeGame,
    pub breaker: BreakerGame,
    pub blocks: BlocksGame,
    pub tile2048: Game2048,
    pub pong: PongGame,
    pub mines: MinesGame,
}

/// Interactive hit-test button codes inside the Games window (both Console Hub & In-Game bar).
pub const HUB_BTN_PLAY: usize = 10;
pub const HUB_BTN_RANDOM: usize = 11;
pub const PLAY_BTN_LIBRARY: usize = 20;
pub const PLAY_BTN_RESTART: usize = 21;
pub const HUB_CAT_BASE: usize = 30; // 30..=33

const HUB_CATS: [&str; 4] = ["All Games", "3D Action", "Arcade", "Puzzle"];

impl GamesSuite {
    pub const fn new() -> Self {
        Self {
            in_hub: true,
            category: 0,
            selected: 0,
            active: GameTab::Velocity3D,
            hub_tick: 0,
            velocity3d: NeonVelocity3D::new(),
            theft_run: TheftRun3D::new(),
            snake: SnakeGame::new(),
            breaker: BreakerGame::new(),
            blocks: BlocksGame::new(),
            tile2048: Game2048::new(),
            pong: PongGame::new(),
            mines: MinesGame::new(),
        }
    }

    pub fn init(&mut self) {
        self.in_hub = true;
        self.category = 0;
        self.selected = 0;
        self.velocity3d.reset();
        self.theft_run.reset();
        self.snake.reset();
        self.breaker.reset();
        self.blocks.reset();
        self.tile2048.reset();
        self.pong.reset();
        self.mines.reset();
    }

    fn matches_category(cat: usize, idx: usize) -> bool {
        match cat {
            1 => matches!(idx, 0 | 1),          // 3D Action (Velocity 3D, Theft Run 3D)
            2 => matches!(idx, 2 | 3 | 6),      // Arcade (Snake, Breaker, Cyber Pong)
            3 => matches!(idx, 4 | 5 | 7),      // Puzzle (Prism Blocks, Crystal 2048, Mines)
            _ => true,
        }
    }

    fn visible_indices(&self) -> ([usize; 8], usize) {
        let mut out = [0usize; 8];
        let mut n = 0usize;
        for i in 0..GAME_CATALOG.len() {
            if Self::matches_category(self.category, i) {
                out[n] = i;
                n += 1;
            }
        }
        (out, n)
    }

    fn best_score_for(&self, idx: usize) -> u32 {
        match idx {
            2 => self.snake.best,
            3 => self.breaker.score,
            _ => 0,
        }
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
            GameTab::Blocks => "Games - Prism Blocks",
            GameTab::Tile2048 => "Games - Crystal 2048",
            GameTab::Pong => "Games - Cyber Pong",
            GameTab::Mines => "Games - Mine Sweeper",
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
            GameTab::Blocks => self.blocks.reset(),
            GameTab::Tile2048 => self.tile2048.reset(),
            GameTab::Pong => self.pong.reset(),
            GameTab::Mines => self.mines.reset(),
        }
    }

    /// Handle keyboard navigation in the Console Hub (`Arrows`/`WASD` browse, `Enter`/`Space`/`1..8` play)
    /// or route input to the active game when playing (`Backspace` returns to Console Hub).
    pub fn handle_key_event(&mut self, ev: KeyEvent, area_w: i32, area_h: i32) -> (bool, Option<(&'static str, u32)>) {
        if self.in_hub {
            let n = GAME_CATALOG.len();
            match ev.code {
                KeyCode::Left => {
                    self.selected = if self.selected == 0 { n - 1 } else { self.selected - 1 };
                    return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
                }
                KeyCode::Right => {
                    self.selected = (self.selected + 1) % n;
                    return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
                }
                KeyCode::Up | KeyCode::Down => {
                    self.selected = (self.selected + 4) % n;
                    return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
                }
                KeyCode::Enter => {
                    let meta = self.launch_index(self.selected);
                    return (true, Some(meta));
                }
                KeyCode::Char => match ev.ascii {
                    b'a' | b'A' => {
                        self.selected = if self.selected == 0 { n - 1 } else { self.selected - 1 };
                        return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
                    }
                    b'd' | b'D' => {
                        self.selected = (self.selected + 1) % n;
                        return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
                    }
                    b'w' | b'W' | b's' | b'S' => {
                        self.selected = (self.selected + 4) % n;
                        return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
                    }
                    b' ' => {
                        let meta = self.launch_index(self.selected);
                        return (true, Some(meta));
                    }
                    b'1'..=b'8' => {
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
            GameTab::Blocks => self.blocks.handle_key(ev),
            GameTab::Tile2048 => self.tile2048.handle_key(ev),
            GameTab::Pong => self.pong.handle_key(ev, area_h - 68),
            GameTab::Mines => self.mines.handle_key(ev),
        };
        (handled, None)
    }

    pub fn needs_realtime_tick(&self) -> bool {
        !self.in_hub
            && matches!(
                self.active,
                GameTab::Velocity3D
                    | GameTab::TheftRun
                    | GameTab::Snake
                    | GameTab::Breaker
                    | GameTab::Blocks
                    | GameTab::Pong
            )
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
            GameTab::Blocks => self.blocks.step(),
            GameTab::Pong => self.pong.step(area_w, area_h - 70),
            GameTab::Tile2048 | GameTab::Mines => {}
        }
    }

    /// Hit-test buttons/cards/category tabs inside the Games window content region `(bx, by, bw, bh)`.
    pub fn hit_test(&self, px: i32, py: i32, bx: i32, by: i32, bw: i32, bh: i32) -> Option<usize> {
        if self.in_hub {
            // Category filter tabs in top bar
            let f = font_ui_15();
            let mut tx = bx + 188;
            for (ci, &lbl) in HUB_CATS.iter().enumerate() {
                let tw = (f.measure_str(lbl) + 22).clamp(68, 118);
                if px >= tx && px < tx + tw && py >= by + 2 && py < by + 32 {
                    return Some(HUB_CAT_BASE + ci);
                }
                tx += tw + 4;
            }

            // Hero "Play Now" and "Random" buttons
            let hero_y = by + 40;
            let art_w = ((bw * 36) / 100).clamp(210, 272);
            let play_x = bx + 14 + art_w + 18;
            let play_y = hero_y + 130;
            if px >= play_x && px < play_x + 150 && py >= play_y && py < play_y + 34 {
                return Some(HUB_BTN_PLAY);
            }
            if px >= play_x + 160 && px < play_x + 286 && py >= play_y && py < play_y + 34 {
                return Some(HUB_BTN_RANDOM);
            }

            // Filtered Console Game Cards Grid
            let (vis, vis_n) = self.visible_indices();
            let cols = if vis_n <= 3 { vis_n.max(1) as i32 } else { 4 };
            let gap = 10;
            let card_w = (bw - gap * (cols - 1)) / cols;
            let shelf_y = hero_y + 178 + 24;
            let avail_h = (by + bh - shelf_y).max(180);
            let rows = if vis_n <= 4 { 1 } else { 2 };
            let card_h = ((avail_h - gap * (rows - 1)) / rows).clamp(96, 134);
            for slot in 0..vis_n {
                let idx = vis[slot];
                let col = (slot as i32) % cols;
                let row = (slot as i32) / cols;
                let cx = bx + col * (card_w + gap);
                let cy = shelf_y + row * (card_h + gap);
                if px >= cx && px < cx + card_w && py >= cy - 4 && py < cy + card_h {
                    return Some(idx);
                }
            }
            None
        } else {
            // In-Game Top Bar: `< Library` button (left) and `Restart` button (right)
            if py >= by && py < by + 34 {
                if px >= bx + 6 && px < bx + 120 {
                    return Some(PLAY_BTN_LIBRARY);
                }
                if px >= bx + bw - 104 && px < bx + bw - 6 {
                    return Some(PLAY_BTN_RESTART);
                }
            }
            None
        }
    }

    /// Handle left or right click inside the Games window content area.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_click_ext(
        &mut self,
        px: i32,
        py: i32,
        bx: i32,
        by: i32,
        bw: i32,
        bh: i32,
        right_click: bool,
    ) -> (bool, Option<(&'static str, u32)>) {
        if !self.in_hub && self.active == GameTab::Mines && py >= by + 40 {
            let changed = self.mines.handle_click(px, py, bx, by + 42, bw, (bh - 42).max(200), right_click);
            return (changed, None);
        }
        if right_click {
            return (false, None);
        }
        let Some(hit) = self.hit_test(px, py, bx, by, bw, bh) else {
            return (false, None);
        };
        if self.in_hub {
            if (HUB_CAT_BASE..HUB_CAT_BASE + HUB_CATS.len()).contains(&hit) {
                self.category = hit - HUB_CAT_BASE;
                let (vis, n) = self.visible_indices();
                if n > 0 && !Self::matches_category(self.category, self.selected) {
                    self.selected = vis[0];
                }
                return (true, Some(("Games", GAME_CATALOG[self.selected].accent)));
            }
            if hit == HUB_BTN_PLAY {
                return (true, Some(self.launch_index(self.selected)));
            }
            if hit == HUB_BTN_RANDOM {
                self.hub_tick = self.hub_tick.wrapping_add(3);
                let (vis, n) = self.visible_indices();
                if n > 0 {
                    let pick = vis[(self.hub_tick as usize + self.selected + 1) % n];
                    return (true, Some(self.launch_index(pick)));
                }
            }
            if hit < GAME_CATALOG.len() {
                if self.selected == hit {
                    return (true, Some(self.launch_index(hit)));
                } else {
                    self.selected = hit;
                    return (true, Some(("Games", GAME_CATALOG[hit].accent)));
                }
            }
            (false, None)
        } else {
            if hit == PLAY_BTN_LIBRARY {
                return (true, Some(self.return_to_hub()));
            }
            if hit == PLAY_BTN_RESTART {
                self.reset_active();
                return (true, None);
            }
            (false, None)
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
            GameTab::Blocks => self.blocks.render(comp, x, gy, w, gh),
            GameTab::Tile2048 => self.tile2048.render(comp, x, gy, w, gh),
            GameTab::Pong => self.pong.render(comp, x, gy, w, gh),
            GameTab::Mines => self.mines.render(comp, x, gy, w, gh),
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
            3 => {
                // Brick Breaker cover: multi-tier glowing neon bricks + cyan paddle + pink orb
                comp.fill_rect(ax, ay, aw, ah, 0x110B22);
                let cols = [0xF43F5E, 0xF59E0B, 0x10B981, 0x38BDF8];
                let bw = ((aw - 16) / 5).max(12);
                let bh = ((ah * 11) / 100).clamp(6, 12);
                for (r, &col) in cols.iter().enumerate() {
                    for c in 0..5 {
                        if (r + c) % 4 == 3 { continue; }
                        let bx = ax + 8 + (c as i32) * bw;
                        let by = ay + 8 + (r as i32) * (bh + 4);
                        comp.fill_rounded_rect(bx, by, bw - 3, bh, col, 240);
                    }
                }
                let pw = (aw * 36) / 100;
                comp.fill_rounded_rect(ax + (aw - pw) / 2, ay + ah - 14, pw, 7, 0x38BDF8, 255);
                comp.fill_circle_aa(ax + (aw * 58) / 100, ay + (ah * 68) / 100, 7, 0xEC4899, 110);
                comp.fill_circle_aa(ax + (aw * 58) / 100, ay + (ah * 68) / 100, 4, 0xFFFFFF, 255);
            }
            4 => {
                // Prism Blocks cover: falling glowing T & L crystal tetrominoes
                comp.fill_rect(ax, ay, aw, ah, 0x0B1022);
                let cell = (ah / 6).clamp(8, 18);
                let cx = ax + aw / 2 - cell * 2;
                let cy = ay + ah / 2 - cell;
                // Purple T-piece
                for &(dx, dy) in &[(1, 0), (0, 1), (1, 1), (2, 1)] {
                    comp.fill_rounded_rect(cx + dx * cell, cy + dy * cell, cell - 2, cell - 2, 0xA855F7, 250);
                    comp.fill_rect_alpha(cx + dx * cell + 1, cy + dy * cell + 1, cell - 4, (cell / 3).max(2), 0xFFFFFF, 80);
                }
                // Cyan I-bar & Gold O-block at bottom
                for i in 0..4 {
                    comp.fill_rounded_rect(ax + 10 + i * cell, ay + ah - cell - 6, cell - 2, cell - 2, 0x38BDF8, 235);
                }
                for &(dx, dy) in &[(0, 0), (1, 0), (0, 1), (1, 1)] {
                    comp.fill_rounded_rect(ax + aw - cell * 2 - 10 + dx * cell, ay + ah - cell * 2 - 6 + dy * cell, cell - 2, cell - 2, 0xFACC15, 240);
                }
            }
            5 => {
                // Crystal 2048 cover: 2x2 glowing jewel tile cluster
                comp.fill_rect(ax, ay, aw, ah, 0x0E172A);
                let sz = (ah / 2 - 10).clamp(16, 44);
                let gx = ax + (aw - sz * 2 - 8) / 2;
                let gy = ay + (ah - sz * 2 - 8) / 2;
                let tiles = [(0, 0, 0x38BDF8), (1, 0, 0x6366F1), (0, 1, 0xEC4899), (1, 1, 0xF59E0B)];
                for &(c, r, col) in &tiles {
                    let tx = gx + c * (sz + 8);
                    let ty = gy + r * (sz + 8);
                    comp.fill_rounded_rect(tx, ty, sz, sz, col, 245);
                    comp.fill_rect_alpha(tx + 2, ty + 2, sz - 4, sz / 3, 0xFFFFFF, 75);
                }
            }
            6 => {
                // Cyber Pong cover: cyan vs magenta neon paddles + glowing rally streak
                comp.fill_rect(ax, ay, aw, ah, 0x061020);
                for dy in (6..ah - 6).step_by(12) {
                    comp.fill_rect_alpha(ax + aw / 2 - 1, ay + dy, 2, 6, 0x38BDF8, 120);
                }
                let ph = (ah * 44) / 100;
                comp.fill_rounded_rect(ax + 12, ay + (ah - ph) / 2 - 6, 8, ph, 0x38BDF8, 255);
                comp.fill_rounded_rect(ax + aw - 20, ay + (ah - ph) / 2 + 8, 8, ph, 0xEC4899, 255);
                comp.fill_circle_aa(ax + (aw * 58) / 100, ay + (ah * 46) / 100, 9, 0x38BDF8, 95);
                comp.fill_circle_aa(ax + (aw * 58) / 100, ay + (ah * 46) / 100, 5, 0xFFFFFF, 255);
            }
            _ => {
                // Mine Sweeper cover: crystal tile grid + ruby flag + radar mine
                comp.fill_rect(ax, ay, aw, ah, 0x101828);
                let cell = (ah / 3 - 4).clamp(12, 28);
                let cols_n = ((aw - 16) / (cell + 3)).clamp(3, 5);
                let ox = ax + (aw - cols_n * (cell + 3)) / 2;
                let oy = ay + (ah - 3 * (cell + 3)) / 2;
                for r in 0..3 {
                    for c in 0..cols_n {
                        let tx = ox + c * (cell + 3);
                        let ty = oy + r * (cell + 3);
                        let is_mine = r == 1 && c == 1;
                        let is_flag = r == 0 && c == cols_n - 1;
                        let bg = if is_mine { 0xDC2626 } else if (r + c) % 2 == 0 { 0x334155 } else { 0x1E293B };
                        comp.fill_rounded_rect(tx, ty, cell, cell, bg, 240);
                        comp.fill_rect_alpha(tx + 1, ty + 1, cell - 2, cell / 3, 0xFFFFFF, 45);
                        if is_mine {
                            comp.fill_circle_aa(tx + cell / 2, ty + cell / 2, (cell / 4).max(3), 0x0F172A, 255);
                        } else if is_flag {
                            comp.fill_rect(tx + cell / 2 - 2, ty + 3, 2, cell - 6, 0xF8FAFC);
                            comp.fill_rect(tx + cell / 2, ty + 3, (cell / 3).max(4), (cell / 3).max(4), 0xF43F5E);
                        }
                    }
                }
            }
        }
        comp.stroke_rounded_rect_r(ax, ay, aw, ah, 7, GAME_CATALOG[idx].accent, 190);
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
        let style = *comp.style();
        let sel = &GAME_CATALOG[self.selected];

        // 1. Modern Console Header Bar + Category Filter Tabs
        comp.draw_heading(x + 2, y - 2, "Game Hub", pal.text_primary);
        let f = font_ui_15();
        let mut tx_tab = x + 188;
        comp.fill_rect_alpha(x + 188, y + 31, (w - 188).max(60), 1, pal.divider, 155);
        for (ci, &lbl) in HUB_CATS.iter().enumerate() {
            let tw = (f.measure_str(lbl) + 22).clamp(68, 118);
            let active = self.category == ci;
            let hov = hovered_btn == Some(HUB_CAT_BASE + ci);
            comp.draw_nav_tab(tx_tab, y + 2, tw, 30, sel.accent, active, hov);
            let lw = f.measure_str(lbl);
            let fg = if active {
                if pal.is_light { sel.accent } else { 0xFFFFFF }
            } else if hov {
                pal.text_primary
            } else {
                pal.text_secondary
            };
            comp.draw_ui(tx_tab + (tw - lw) / 2, y + 8, lbl, fg);
            tx_tab += tw + 4;
        }

        // Right-aligned title count badge
        let (vis, vis_n) = self.visible_indices();
        let mut cb = [0u8; 24];
        let mut cw = BufWriter::new(&mut cb);
        let _ = write!(cw, "{} Titles", vis_n);
        let c_str = core::str::from_utf8(cw.as_bytes()).unwrap_or("8 Titles");
        let c_px = f.measure_str(c_str) + 16;
        if tx_tab + c_px + 8 < x + w {
            comp.fill_rounded_rect_r(x + w - c_px, y + 6, c_px, 22, 11, sel.accent, if pal.is_light { 26 } else { 48 });
            comp.stroke_rounded_rect_r(x + w - c_px, y + 6, c_px, 22, 11, sel.accent, 175);
            comp.draw_ui(x + w - c_px + 8, y + 8, c_str, if pal.is_light { sel.accent } else { 0xFFFFFF });
        }

        // 2. Atmospheric Featured Hero Showcase Card
        let hero_y = y + 40;
        let hero_h = 178;
        comp.draw_glass_card(x, hero_y, w, hero_h, pal.card_bg, sel.accent);
        // Subtle atmospheric ambient glow matching the selected title's signature hue
        let prev_clip = comp.clip_rect();
        comp.set_clip(prev_clip.intersect(zirv_flux::DirtyRect::new(x + 1, hero_y + 1, w - 2, hero_h - 2)));
        comp.draw_radial_glow(x + w - 90, hero_y + 42, 150, sel.accent, if pal.is_light { 28 } else { 46 });
        comp.fill_rounded_rect_r(x + 2, hero_y + 12, 4, hero_h - 24, 2, sel.accent, 250);
        comp.set_clip(prev_clip);

        // Hero Cover Artwork (Left)
        let pad = 14;
        let art_x = x + pad;
        let art_y = hero_y + pad;
        let art_w = ((w * 36) / 100).clamp(210, 272);
        let art_h = hero_h - pad * 2;
        Self::draw_cover_art(comp, self.selected, art_x, art_y, art_w, art_h);
        let bw_tag = f.measure_str(sel.badge) + 16;
        comp.fill_rounded_rect_r(art_x + 8, art_y + 8, bw_tag, 21, 10, 0x070D1A, 218);
        comp.stroke_rounded_rect_r(art_x + 8, art_y + 8, bw_tag, 21, 10, sel.accent, 210);
        comp.draw_ui(art_x + 16, art_y + 10, sel.badge, 0xFFFFFF);

        // Hero Game Metadata + Primary "Play Now" & "Surprise Me" CTAs (Right)
        let tx = art_x + art_w + 18;
        let max_tx = x + w - pad;

        // Genre pill + Live Best Score pill
        let gw_pill = f.measure_str(sel.genre) + 16;
        comp.fill_rounded_rect_r(tx, hero_y + 12, gw_pill, 20, 10, sel.accent, if pal.is_light { 28 } else { 52 });
        comp.draw_ui(tx + 8, hero_y + 13, sel.genre, if pal.is_light { sel.accent } else { 0xFFFFFF });

        let best = self.best_score_for(self.selected);
        let mut bb = [0u8; 32];
        let mut bbw = BufWriter::new(&mut bb);
        if best > 0 {
            let _ = write!(bbw, "Best: {}", best);
        } else {
            let _ = write!(bbw, "60 FPS Ready");
        }
        let best_s = core::str::from_utf8(bbw.as_bytes()).unwrap_or("Ready");
        let b_px = f.measure_str(best_s) + 16;
        if tx + gw_pill + 8 + b_px < max_tx {
            comp.fill_rounded_rect_r(tx + gw_pill + 8, hero_y + 12, b_px, 20, 10, pal.positive, if pal.is_light { 26 } else { 48 });
            comp.draw_ui(tx + gw_pill + 16, hero_y + 13, best_s, pal.positive);
        }

        comp.draw_heading(tx, hero_y + 36, sel.title, pal.text_primary);
        comp.draw_ui_clipped(tx, hero_y + 72, max_tx, sel.desc_line1, pal.text_secondary);
        comp.draw_ui_clipped(tx, hero_y + 90, max_tx, sel.desc_line2, pal.text_secondary);
        comp.draw_ui_clipped(tx, hero_y + 110, max_tx, sel.controls, pal.text_muted);

        let play_hov = hovered_btn == Some(HUB_BTN_PLAY);
        let play_h = (style.button_h + 2).clamp(32, 36);
        let play_col = zirv_flux::blend_rgb_fast(sel.accent, 0x091124, 52);
        comp.draw_action_button(tx, hero_y + 130, 150, play_h, play_col, play_col, 0, play_hov);
        let ptxt = "Play Now";
        let pw = f.measure_str(ptxt);
        comp.draw_ui(tx + (150 - pw) / 2, hero_y + 130 + (play_h - 16) / 2, ptxt, 0xFFFFFF);

        let rand_hov = hovered_btn == Some(HUB_BTN_RANDOM);
        if tx + 286 <= max_tx {
            comp.draw_action_button(tx + 160, hero_y + 130, 126, play_h, pal.btn_base, sel.accent, 1, rand_hov);
            let rtxt = "Quick Play";
            let rw = f.measure_str(rtxt);
            comp.draw_ui(tx + 160 + (126 - rw) / 2, hero_y + 130 + (play_h - 16) / 2, rtxt, pal.text_primary);
        }

        // 3. Smooth Rounded Console Game Showcase Grid
        let label_y = hero_y + hero_h + 8;
        comp.draw_ui(x + 4, label_y, HUB_CATS[self.category], pal.text_secondary);
        let khint = "Arrows / WASD: Browse  |  Enter or 1-8: Launch";
        let khw = f.measure_str(khint);
        comp.draw_ui(x + w - khw - 4, label_y, khint, pal.text_muted);

        let shelf_y = label_y + 20;
        let cols = if vis_n <= 3 { vis_n.max(1) as i32 } else { 4 };
        let gap = 10;
        let card_w = (w - gap * (cols - 1)) / cols;
        let avail_h = (y + h - shelf_y).max(180);
        let rows = if vis_n <= 4 { 1 } else { 2 };
        let card_h = ((avail_h - gap * (rows - 1)) / rows).clamp(96, 134);

        for slot in 0..vis_n {
            let i = vis[slot];
            let entry = &GAME_CATALOG[i];
            let col = (slot as i32) % cols;
            let row = (slot as i32) / cols;
            let cx = x + col * (card_w + gap);
            let is_sel = self.selected == i;
            let is_hov = hovered_btn == Some(i);
            let lift = if is_sel { -3 } else if is_hov { -2 } else { 0 };
            let cy = shelf_y + row * (card_h + gap) + lift;

            let card_bg = if is_sel { pal.btn_base } else { pal.card_bg };
            let border = if is_sel { entry.accent } else if is_hov { pal.accent } else { pal.card_border };
            comp.draw_glass_card(cx, cy, card_w, card_h, card_bg, border);
            if is_sel {
                comp.stroke_rounded_rect_r(cx, cy, card_w, card_h, 8, entry.accent, 240);
                comp.fill_rounded_rect_r(cx + 8, cy + card_h - 3, (card_w - 16).max(8), 3, 2, entry.accent, 255);
            }

            // Miniature Cover Art Thumbnail
            let thumb_h = (card_h - 48).clamp(44, 78);
            Self::draw_cover_art(comp, i, cx + 8, cy + 7, card_w - 16, thumb_h);

            // Top-left hotkey badge pill (`1`..`8`)
            let num_b = [b'1' + (i as u8)];
            let num_s = core::str::from_utf8(&num_b).unwrap_or("1");
            comp.fill_rounded_rect_r(cx + 12, cy + 11, 18, 17, 6, 0x070D1A, 200);
            comp.draw_ui(cx + 17, cy + 11, num_s, 0xE2E8F0);

            // Title & Genre
            let ty = cy + 11 + thumb_h;
            comp.draw_ui_clipped(cx + 10, ty, cx + card_w - 8, entry.short_title, pal.text_primary);
            comp.draw_ui_clipped(
                cx + 10,
                ty + 17,
                cx + card_w - 8,
                if is_sel { "Enter to Play" } else { entry.genre },
                if is_sel { entry.accent } else { pal.text_muted },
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

        // Floating rounded Mica/Glass in-game HUD bar
        comp.draw_glass_card(x, y, w, 34, pal.card_bg, pal.card_border);

        comp.draw_action_button(
            x + 6,
            y + 3,
            114,
            28,
            pal.btn_base,
            cur.accent,
            1,
            hovered_btn == Some(PLAY_BTN_LIBRARY),
        );
        let lw = font_ui_15().measure_str("< Library");
        comp.draw_ui(x + 6 + (114 - lw) / 2, y + 8, "< Library", pal.text_primary);

        let tw = font_ui_15().measure_str(cur.title);
        comp.draw_ui(x + (w - tw) / 2, y + 8, cur.title, cur.accent);

        let rx = x + w - 104;
        comp.draw_action_button(
            rx,
            y + 3,
            98,
            28,
            pal.btn_base,
            pal.caution,
            1,
            hovered_btn == Some(PLAY_BTN_RESTART),
        );
        let rw = font_ui_15().measure_str("Restart");
        comp.draw_ui(rx + (98 - rw) / 2, y + 8, "Restart", pal.text_primary);

        let gy = y + 40;
        let gh = (h - 40).max(200);
        match self.active {
            GameTab::Velocity3D => self.velocity3d.render(comp, x, gy, w, gh),
            GameTab::TheftRun => self.theft_run.render(comp, x, gy, w, gh),
            GameTab::Snake => self.snake.render(comp, x, gy, w, gh),
            GameTab::Breaker => self.breaker.render(comp, x, gy, w, gh),
            GameTab::Blocks => self.blocks.render(comp, x, gy, w, gh),
            GameTab::Tile2048 => self.tile2048.render(comp, x, gy, w, gh),
            GameTab::Pong => self.pong.render(comp, x, gy, w, gh),
            GameTab::Mines => self.mines.render(comp, x, gy, w, gh),
        }
    }
}
