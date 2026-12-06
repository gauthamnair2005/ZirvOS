//! Additional Built-In **ZirvOS Games** powered by **ZirvFlux**:
//! 5. **Prism Blocks**: Classic falling tetromino puzzle with ghost preview, next-piece HUD & glossy crystal blocks.
//! 6. **Crystal 2048**: Luminous 4x4 sliding-tile merge puzzle with jewel color tiers.
//! 7. **Cyber Pong**: High-speed reflex paddle duel vs. reactive AI (mouse or keyboard).
//! 8. **Mine Sweeper**: Classic 12x9 logic puzzle with safe first-click, flood-fill & flag mode.

use core::fmt::Write;
use zirv_flux::{font_ui_15, font_ui_28, FluxCompositor};
use zirv_shell::BufWriter;
use zirvos_abi::{KeyCode, KeyEvent};

#[inline]
fn next_rng(state: &mut u32) -> u32 {
    let mut x = *state;
    if x == 0 {
        x = 0x7A2F_91B3;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

// =============================================================================
// 5. PRISM BLOCKS — Falling Tetromino Puzzle
// =============================================================================

const BLK_W: usize = 10;
const BLK_H: usize = 18;

const PIECE_COLORS: [u32; 7] = [
    0x38BDF8, // I - Cyan
    0xFACC15, // O - Gold
    0xA855F7, // T - Amethyst
    0x10B981, // S - Emerald
    0xF43F5E, // Z - Ruby
    0x3B82F6, // J - Sapphire
    0xF97316, // L - Amber
];

// 7 pieces x 4 rotations x 4 (dx, dy) offsets inside a 4x4 local box
const SHAPES: [[[(i32, i32); 4]; 4]; 7] = [
    // I
    [
        [(0, 1), (1, 1), (2, 1), (3, 1)],
        [(2, 0), (2, 1), (2, 2), (2, 3)],
        [(0, 2), (1, 2), (2, 2), (3, 2)],
        [(1, 0), (1, 1), (1, 2), (1, 3)],
    ],
    // O
    [
        [(1, 0), (2, 0), (1, 1), (2, 1)],
        [(1, 0), (2, 0), (1, 1), (2, 1)],
        [(1, 0), (2, 0), (1, 1), (2, 1)],
        [(1, 0), (2, 0), (1, 1), (2, 1)],
    ],
    // T
    [
        [(1, 0), (0, 1), (1, 1), (2, 1)],
        [(1, 0), (1, 1), (2, 1), (1, 2)],
        [(0, 1), (1, 1), (2, 1), (1, 2)],
        [(1, 0), (0, 1), (1, 1), (1, 2)],
    ],
    // S
    [
        [(1, 0), (2, 0), (0, 1), (1, 1)],
        [(1, 0), (1, 1), (2, 1), (2, 2)],
        [(1, 1), (2, 1), (0, 2), (1, 2)],
        [(0, 0), (0, 1), (1, 1), (1, 2)],
    ],
    // Z
    [
        [(0, 0), (1, 0), (1, 1), (2, 1)],
        [(2, 0), (1, 1), (2, 1), (1, 2)],
        [(0, 1), (1, 1), (1, 2), (2, 2)],
        [(1, 0), (0, 1), (1, 1), (0, 2)],
    ],
    // J
    [
        [(0, 0), (0, 1), (1, 1), (2, 1)],
        [(1, 0), (2, 0), (1, 1), (1, 2)],
        [(0, 1), (1, 1), (2, 1), (2, 2)],
        [(1, 0), (1, 1), (0, 2), (1, 2)],
    ],
    // L
    [
        [(2, 0), (0, 1), (1, 1), (2, 1)],
        [(1, 0), (1, 1), (1, 2), (2, 2)],
        [(0, 1), (1, 1), (2, 1), (0, 2)],
        [(0, 0), (1, 0), (1, 1), (1, 2)],
    ],
];

pub struct BlocksGame {
    board: [[u8; BLK_W]; BLK_H], // 0 = empty, 1..=7 = color index + 1
    kind: usize,
    next_kind: usize,
    rot: usize,
    px: i32,
    py: i32,
    score: u32,
    best: u32,
    lines: u32,
    level: u32,
    tick: u32,
    over: bool,
    paused: bool,
    rng: u32,
}

impl BlocksGame {
    pub const fn new() -> Self {
        Self {
            board: [[0; BLK_W]; BLK_H],
            kind: 2,
            next_kind: 0,
            rot: 0,
            px: 3,
            py: 0,
            score: 0,
            best: 0,
            lines: 0,
            level: 1,
            tick: 0,
            over: false,
            paused: false,
            rng: 0x4B1D_8291,
        }
    }

    pub fn reset(&mut self) {
        self.board = [[0; BLK_W]; BLK_H];
        self.score = 0;
        self.lines = 0;
        self.level = 1;
        self.tick = 0;
        self.over = false;
        self.paused = false;
        self.next_kind = (next_rng(&mut self.rng) as usize) % 7;
        self.spawn_next();
    }

    fn spawn_next(&mut self) {
        self.kind = self.next_kind;
        self.next_kind = (next_rng(&mut self.rng) as usize) % 7;
        self.rot = 0;
        self.px = 3;
        self.py = 0;
        if !self.fits(self.kind, self.rot, self.px, self.py) {
            self.over = true;
        }
    }

    fn fits(&self, kind: usize, rot: usize, px: i32, py: i32) -> bool {
        for &(dx, dy) in &SHAPES[kind][rot] {
            let x = px + dx;
            let y = py + dy;
            if x < 0 || x >= BLK_W as i32 || y >= BLK_H as i32 {
                return false;
            }
            if y >= 0 && self.board[y as usize][x as usize] != 0 {
                return false;
            }
        }
        true
    }

    fn lock_piece(&mut self) {
        for &(dx, dy) in &SHAPES[self.kind][self.rot] {
            let x = self.px + dx;
            let y = self.py + dy;
            if x >= 0 && x < BLK_W as i32 && y >= 0 && y < BLK_H as i32 {
                self.board[y as usize][x as usize] = (self.kind + 1) as u8;
            }
        }
        let mut cleared = 0u32;
        let mut r = BLK_H as i32 - 1;
        while r >= 0 {
            let full = self.board[r as usize].iter().all(|&c| c != 0);
            if full {
                cleared += 1;
                for shift in (1..=r as usize).rev() {
                    self.board[shift] = self.board[shift - 1];
                }
                self.board[0] = [0; BLK_W];
            } else {
                r -= 1;
            }
        }
        if cleared > 0 {
            let pts = match cleared {
                1 => 100,
                2 => 300,
                3 => 500,
                _ => 800,
            } * self.level;
            self.score += pts;
            self.lines += cleared;
            self.level = 1 + self.lines / 8;
            if self.score > self.best {
                self.best = self.score;
            }
        }
        self.spawn_next();
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if ev.code == KeyCode::Char && (ev.ascii == b'r' || ev.ascii == b'R') {
            self.reset();
            return true;
        }
        if ev.code == KeyCode::Char && (ev.ascii == b'p' || ev.ascii == b'P') && !self.over {
            self.paused = !self.paused;
            return true;
        }
        if self.over {
            if ev.code == KeyCode::Char && ev.ascii == b' ' {
                self.reset();
                return true;
            }
            return false;
        }
        if self.paused {
            return false;
        }
        match ev.code {
            KeyCode::Left => {
                if self.fits(self.kind, self.rot, self.px - 1, self.py) {
                    self.px -= 1;
                    return true;
                }
            }
            KeyCode::Right => {
                if self.fits(self.kind, self.rot, self.px + 1, self.py) {
                    self.px += 1;
                    return true;
                }
            }
            KeyCode::Down => {
                if self.fits(self.kind, self.rot, self.px, self.py + 1) {
                    self.py += 1;
                    self.score += 1;
                } else {
                    self.lock_piece();
                }
                return true;
            }
            KeyCode::Up => {
                let nr = (self.rot + 1) & 3;
                for kick in [0, -1, 1, -2, 2] {
                    if self.fits(self.kind, nr, self.px + kick, self.py) {
                        self.rot = nr;
                        self.px += kick;
                        return true;
                    }
                }
            }
            KeyCode::Char => match ev.ascii {
                b'a' | b'A' => {
                    if self.fits(self.kind, self.rot, self.px - 1, self.py) {
                        self.px -= 1;
                        return true;
                    }
                }
                b'd' | b'D' => {
                    if self.fits(self.kind, self.rot, self.px + 1, self.py) {
                        self.px += 1;
                        return true;
                    }
                }
                b's' | b'S' => {
                    if self.fits(self.kind, self.rot, self.px, self.py + 1) {
                        self.py += 1;
                        self.score += 1;
                    } else {
                        self.lock_piece();
                    }
                    return true;
                }
                b'w' | b'W' => {
                    let nr = (self.rot + 1) & 3;
                    for kick in [0, -1, 1, -2, 2] {
                        if self.fits(self.kind, nr, self.px + kick, self.py) {
                            self.rot = nr;
                            self.px += kick;
                            return true;
                        }
                    }
                }
                b' ' => {
                    while self.fits(self.kind, self.rot, self.px, self.py + 1) {
                        self.py += 1;
                        self.score += 2;
                    }
                    if self.score > self.best {
                        self.best = self.score;
                    }
                    self.lock_piece();
                    return true;
                }
                _ => {}
            },
            _ => {}
        }
        false
    }

    pub fn step(&mut self) {
        if self.over || self.paused {
            return;
        }
        self.tick = self.tick.wrapping_add(1);
        let interval = 14u32.saturating_sub(self.level.min(10)).max(3);
        if self.tick % interval == 0 {
            if self.fits(self.kind, self.rot, self.px, self.py + 1) {
                self.py += 1;
            } else {
                self.lock_piece();
            }
        }
    }

    fn draw_block(comp: &mut FluxCompositor, x: i32, y: i32, sz: i32, col: u32, alpha: u32) {
        comp.fill_rounded_rect(x + 1, y + 1, sz - 2, sz - 2, col, alpha);
        if alpha > 160 && sz >= 10 {
            comp.fill_rect_alpha(x + 2, y + 2, sz - 4, (sz / 3).max(2), 0xFFFFFF, 82);
            comp.stroke_rect_alpha(x + 1, y + 1, sz - 2, sz - 2, 0xFFFFFF, 110);
        }
    }

    pub fn render(&self, comp: &mut FluxCompositor, x: i32, y: i32, w: i32, h: i32) {
        let pal = comp.palette();
        let cell = ((h - 24) / BLK_H as i32).min((w - 230) / BLK_W as i32).clamp(14, 24);
        let gw = cell * BLK_W as i32;
        let gh = cell * BLK_H as i32;
        let gx = x + (w - gw - 200).max(16) / 2;
        let gy = y + (h - gh).max(8) / 2;

        // Board backdrop
        comp.fill_rounded_rect(gx - 2, gy - 2, gw + 4, gh + 4, 0x091020, 246);
        comp.stroke_rect_alpha(gx - 2, gy - 2, gw + 4, gh + 4, 0x38BDF8, 175);
        for c in 1..BLK_W {
            comp.fill_rect_alpha(gx + c as i32 * cell, gy, 1, gh, 0x334155, 45);
        }
        for r in 1..BLK_H {
            comp.fill_rect_alpha(gx, gy + r as i32 * cell, gw, 1, 0x334155, 45);
        }

        // Settled blocks
        for r in 0..BLK_H {
            for c in 0..BLK_W {
                let v = self.board[r][c];
                if v > 0 {
                    Self::draw_block(
                        comp,
                        gx + c as i32 * cell,
                        gy + r as i32 * cell,
                        cell,
                        PIECE_COLORS[(v - 1) as usize % 7],
                        255,
                    );
                }
            }
        }

        // Ghost drop preview + active piece
        if !self.over {
            let mut ghost_y = self.py;
            while self.fits(self.kind, self.rot, self.px, ghost_y + 1) {
                ghost_y += 1;
            }
            let col = PIECE_COLORS[self.kind];
            if ghost_y != self.py {
                for &(dx, dy) in &SHAPES[self.kind][self.rot] {
                    let cx = self.px + dx;
                    let cy = ghost_y + dy;
                    if cy >= 0 {
                        comp.fill_rounded_rect(
                            gx + cx * cell + 2,
                            gy + cy * cell + 2,
                            cell - 4,
                            cell - 4,
                            col,
                            55,
                        );
                        comp.stroke_rect_alpha(
                            gx + cx * cell + 2,
                            gy + cy * cell + 2,
                            cell - 4,
                            cell - 4,
                            col,
                            135,
                        );
                    }
                }
            }
            for &(dx, dy) in &SHAPES[self.kind][self.rot] {
                let cx = self.px + dx;
                let cy = self.py + dy;
                if cy >= 0 {
                    Self::draw_block(comp, gx + cx * cell, gy + cy * cell, cell, col, 255);
                }
            }
        }

        // Right-side Crystal HUD panel
        let sx = gx + gw + 18;
        let sw = (x + w - sx - 6).clamp(150, 210);
        comp.draw_glass_card(sx, gy, sw, 114, pal.card_bg, pal.card_border);
        comp.draw_ui(sx + 12, gy + 10, "Next Piece", pal.text_secondary);
        let pcell = 18;
        let pc = PIECE_COLORS[self.next_kind];
        for &(dx, dy) in &SHAPES[self.next_kind][0] {
            Self::draw_block(comp, sx + 34 + dx * pcell, gy + 36 + dy * pcell, pcell, pc, 255);
        }

        comp.draw_glass_card(sx, gy + 126, sw, 142, pal.card_bg, pal.card_border);
        let mut buf = [0u8; 48];
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "Score: {}", self.score);
        comp.draw_ui(sx + 12, gy + 138, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_primary);
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "Best:  {}", self.best);
        comp.draw_ui(sx + 12, gy + 166, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.accent);
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "Lines: {}", self.lines);
        comp.draw_ui(sx + 12, gy + 194, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_secondary);
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "Level: {}", self.level);
        comp.draw_ui(sx + 12, gy + 222, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_secondary);

        comp.draw_glass_card(sx, gy + 280, sw, 110, pal.card_bg, pal.card_border);
        comp.draw_ui(sx + 12, gy + 290, "A/D or Arrows: Move", pal.text_muted);
        comp.draw_ui(sx + 12, gy + 312, "W / Up: Rotate", pal.text_muted);
        comp.draw_ui(sx + 12, gy + 334, "Space: Hard Drop", pal.text_muted);
        comp.draw_ui(sx + 12, gy + 356, "P: Pause | R: Reset", pal.text_muted);

        if self.over || self.paused {
            let ow = 228;
            let oh = 92;
            let bx = gx + (gw - ow) / 2;
            let by = gy + (gh - oh) / 2;
            comp.draw_glass_panel(bx, by, ow, oh, 0x0F172A, 225, true, if self.over { 0xF43F5E } else { 0x38BDF8 });
            let title = if self.over { "Game Over" } else { "Paused" };
            let f28 = font_ui_28();
            comp.draw_heading(bx + (ow - f28.measure_str(title)) / 2, by + 12, title, if self.over { 0xFDA4AF } else { 0x7DD3FC });
            let sub = if self.over { "Space or R to retry" } else { "Press P to resume" };
            comp.draw_ui(bx + (ow - font_ui_15().measure_str(sub)) / 2, by + 56, sub, 0xF8FAFC);
        }
    }
}

// =============================================================================
// 6. CRYSTAL 2048 — Luminous 4x4 Sliding Tile Puzzle
// =============================================================================

pub struct Game2048 {
    grid: [[u32; 4]; 4],
    score: u32,
    best: u32,
    won: bool,
    over: bool,
    rng: u32,
}

impl Game2048 {
    pub const fn new() -> Self {
        Self {
            grid: [[0; 4]; 4],
            score: 0,
            best: 0,
            won: false,
            over: false,
            rng: 0x2048_ABCD,
        }
    }

    pub fn reset(&mut self) {
        self.grid = [[0; 4]; 4];
        self.score = 0;
        self.won = false;
        self.over = false;
        self.spawn_tile();
        self.spawn_tile();
    }

    fn spawn_tile(&mut self) {
        let mut empties = [(0usize, 0usize); 16];
        let mut n = 0usize;
        for r in 0..4 {
            for c in 0..4 {
                if self.grid[r][c] == 0 {
                    empties[n] = (r, c);
                    n += 1;
                }
            }
        }
        if n == 0 {
            return;
        }
        let pick = (next_rng(&mut self.rng) as usize) % n;
        let val = if (next_rng(&mut self.rng) % 10) == 0 { 4 } else { 2 };
        let (r, c) = empties[pick];
        self.grid[r][c] = val;
    }

    fn slide_line(line: [u32; 4]) -> ([u32; 4], u32, bool) {
        let mut compact = [0u32; 4];
        let mut ci = 0usize;
        for &v in &line {
            if v != 0 {
                compact[ci] = v;
                ci += 1;
            }
        }
        let mut out = [0u32; 4];
        let mut oi = 0usize;
        let mut gained = 0u32;
        let mut i = 0usize;
        while i < ci {
            if i + 1 < ci && compact[i] == compact[i + 1] {
                let merged = compact[i] * 2;
                out[oi] = merged;
                gained += merged;
                oi += 1;
                i += 2;
            } else {
                out[oi] = compact[i];
                oi += 1;
                i += 1;
            }
        }
        (out, gained, out != line)
    }

    fn check_over(&mut self) {
        for r in 0..4 {
            for c in 0..4 {
                let v = self.grid[r][c];
                if v == 0 {
                    return;
                }
                if r + 1 < 4 && self.grid[r + 1][c] == v {
                    return;
                }
                if c + 1 < 4 && self.grid[r][c + 1] == v {
                    return;
                }
            }
        }
        self.over = true;
    }

    fn move_dir(&mut self, dir: u8) -> bool {
        // 0=Left, 1=Right, 2=Up, 3=Down
        let mut moved = false;
        let mut total_gain = 0u32;
        for idx in 0..4 {
            let mut line = [0u32; 4];
            for k in 0..4 {
                line[k] = match dir {
                    0 => self.grid[idx][k],
                    1 => self.grid[idx][3 - k],
                    2 => self.grid[k][idx],
                    _ => self.grid[3 - k][idx],
                };
            }
            let (out, gain, ch) = Self::slide_line(line);
            if ch {
                moved = true;
                total_gain += gain;
                for k in 0..4 {
                    if out[k] >= 2048 {
                        self.won = true;
                    }
                    match dir {
                        0 => self.grid[idx][k] = out[k],
                        1 => self.grid[idx][3 - k] = out[k],
                        2 => self.grid[k][idx] = out[k],
                        _ => self.grid[3 - k][idx] = out[k],
                    }
                }
            }
        }
        if moved {
            self.score += total_gain;
            if self.score > self.best {
                self.best = self.score;
            }
            self.spawn_tile();
            self.check_over();
        }
        moved
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if ev.code == KeyCode::Char && (ev.ascii == b'r' || ev.ascii == b'R') {
            self.reset();
            return true;
        }
        if self.over {
            if ev.code == KeyCode::Char && ev.ascii == b' ' {
                self.reset();
                return true;
            }
            return false;
        }
        match ev.code {
            KeyCode::Left => self.move_dir(0),
            KeyCode::Right => self.move_dir(1),
            KeyCode::Up => self.move_dir(2),
            KeyCode::Down => self.move_dir(3),
            KeyCode::Char => match ev.ascii {
                b'a' | b'A' => self.move_dir(0),
                b'd' | b'D' => self.move_dir(1),
                b'w' | b'W' => self.move_dir(2),
                b's' | b'S' => self.move_dir(3),
                _ => false,
            },
            _ => false,
        }
    }

    fn tile_colors(v: u32) -> (u32, u32) {
        match v {
            0 => (0x1B2538, 0x64748B),
            2 => (0xE2E8F0, 0x0F172A),
            4 => (0xBAE6FD, 0x0C4A6E),
            8 => (0x38BDF8, 0xFFFFFF),
            16 => (0x2563EB, 0xFFFFFF),
            32 => (0x6366F1, 0xFFFFFF),
            64 => (0x9333EA, 0xFFFFFF),
            128 => (0xEC4899, 0xFFFFFF),
            256 => (0xF43F5E, 0xFFFFFF),
            512 => (0xF97316, 0xFFFFFF),
            1024 => (0xEAB308, 0x0F172A),
            _ => (0x10B981, 0xFFFFFF),
        }
    }

    pub fn render(&self, comp: &mut FluxCompositor, x: i32, y: i32, w: i32, h: i32) {
        let pal = comp.palette();
        let board_sz = (h - 54).min(w - 40).clamp(240, 380);
        let bx = x + (w - board_sz) / 2;
        let by = y + 40;

        let mut buf = [0u8; 72];
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(
            bw,
            "Score: {}   |   Best: {}   |   WASD/Arrows: Slide   R: Reset",
            self.score, self.best
        );
        comp.draw_ui(bx, y + 8, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_primary);

        comp.fill_rounded_rect(bx, by, board_sz, board_sz, 0x0D1526, 244);
        comp.stroke_rect_alpha(bx, by, board_sz, board_sz, 0x38BDF8, 175);

        let gap = 10;
        let cell = (board_sz - gap * 5) / 4;
        for r in 0..4 {
            for c in 0..4 {
                let v = self.grid[r][c];
                let tx = bx + gap + (c as i32) * (cell + gap);
                let ty = by + gap + (r as i32) * (cell + gap);
                let (bg, fg) = Self::tile_colors(v);
                comp.fill_rounded_rect(tx, ty, cell, cell, bg, if v == 0 { 165 } else { 250 });
                if v > 0 {
                    comp.fill_rect_alpha(tx + 2, ty + 2, cell - 4, (cell * 42) / 100, 0xFFFFFF, 68);
                    comp.stroke_rect_alpha(tx, ty, cell, cell, 0xFFFFFF, 115);
                    let mut tb = [0u8; 16];
                    let mut tw_buf = BufWriter::new(&mut tb);
                    let _ = write!(tw_buf, "{}", v);
                    let s = core::str::from_utf8(tw_buf.as_bytes()).unwrap_or("");
                    if v < 100 {
                        let f = font_ui_28();
                        comp.draw_heading(tx + (cell - f.measure_str(s)) / 2, ty + (cell - 28) / 2, s, fg);
                    } else {
                        let f = font_ui_15();
                        comp.draw_ui(tx + (cell - f.measure_str(s)) / 2, ty + (cell - 16) / 2, s, fg);
                    }
                }
            }
        }

        if self.over {
            let ow = 248;
            let oh = 94;
            let ox = bx + (board_sz - ow) / 2;
            let oy = by + (board_sz - oh) / 2;
            comp.draw_glass_panel(ox, oy, ow, oh, 0x0F172A, 228, true, 0xF43F5E);
            let t = "No Moves Left";
            comp.draw_heading(ox + (ow - font_ui_28().measure_str(t)) / 2, oy + 12, t, 0xFDA4AF);
            let s = "Press Space or R to try again";
            comp.draw_ui(ox + (ow - font_ui_15().measure_str(s)) / 2, oy + 58, s, 0xF8FAFC);
        } else if self.won {
            comp.fill_rounded_rect(bx + board_sz - 122, y + 4, 122, 24, 0x10B981, 225);
            comp.draw_ui(bx + board_sz - 110, y + 7, "2048 Reached!", 0xFFFFFF);
        }
    }
}

// =============================================================================
// 7. CYBER PONG — High-Speed Reflex Paddle Duel
// =============================================================================

pub struct PongGame {
    player_y: i32,
    ai_y: i32,
    ball_x: i32,
    ball_y: i32,
    vx: i32,
    vy: i32,
    trail: [(i32, i32); 6],
    p_score: u32,
    ai_score: u32,
    rally: u32,
    best_rally: u32,
    winner: u8, // 0 = playing, 1 = player, 2 = AI
}

impl PongGame {
    pub const fn new() -> Self {
        Self {
            player_y: 160,
            ai_y: 160,
            ball_x: 320,
            ball_y: 180,
            vx: 6,
            vy: 3,
            trail: [(320, 180); 6],
            p_score: 0,
            ai_score: 0,
            rally: 0,
            best_rally: 0,
            winner: 0,
        }
    }

    pub fn reset(&mut self) {
        self.player_y = 160;
        self.ai_y = 160;
        self.p_score = 0;
        self.ai_score = 0;
        self.rally = 0;
        self.winner = 0;
        self.serve(true);
    }

    fn serve(&mut self, to_right: bool) {
        self.ball_x = 320;
        self.ball_y = 170;
        self.vx = if to_right { 6 } else { -6 };
        self.vy = if (self.p_score + self.ai_score) % 2 == 0 { 3 } else { -3 };
        self.rally = 0;
        self.trail = [(self.ball_x, self.ball_y); 6];
    }

    pub fn set_mouse_y(&mut self, rel_y: i32, area_h: i32) {
        let ph = 74;
        self.player_y = (rel_y - ph / 2).clamp(6, (area_h - ph - 6).max(6));
    }

    pub fn handle_key(&mut self, ev: KeyEvent, area_h: i32) -> bool {
        if ev.code == KeyCode::Char && (ev.ascii == b'r' || ev.ascii == b'R' || (ev.ascii == b' ' && self.winner != 0)) {
            self.reset();
            return true;
        }
        let max_y = (area_h - 80).max(12);
        match ev.code {
            KeyCode::Up => {
                self.player_y = (self.player_y - 26).clamp(6, max_y);
                true
            }
            KeyCode::Down => {
                self.player_y = (self.player_y + 26).clamp(6, max_y);
                true
            }
            KeyCode::Char if matches!(ev.ascii, b'w' | b'W') => {
                self.player_y = (self.player_y - 26).clamp(6, max_y);
                true
            }
            KeyCode::Char if matches!(ev.ascii, b's' | b'S') => {
                self.player_y = (self.player_y + 26).clamp(6, max_y);
                true
            }
            _ => false,
        }
    }

    pub fn step(&mut self, w: i32, h: i32) {
        if self.winner != 0 || w < 200 || h < 160 {
            return;
        }
        let ph = 74;
        for i in (1..self.trail.len()).rev() {
            self.trail[i] = self.trail[i - 1];
        }
        self.trail[0] = (self.ball_x, self.ball_y);

        self.ball_x += self.vx;
        self.ball_y += self.vy;

        if self.ball_y <= 10 {
            self.ball_y = 10;
            self.vy = self.vy.abs();
        } else if self.ball_y >= h - 10 {
            self.ball_y = h - 10;
            self.vy = -self.vy.abs();
        }

        // Reactive AI tracking with fair speed ceiling
        let ai_center = self.ai_y + ph / 2;
        let diff = self.ball_y - ai_center;
        let ai_step = diff.clamp(-5, 5);
        self.ai_y = (self.ai_y + ai_step).clamp(6, (h - ph - 6).max(6));

        // Left (Player) paddle collision
        if self.vx < 0 && self.ball_x <= 32 && self.ball_x >= 16 && self.ball_y >= self.player_y - 6 && self.ball_y <= self.player_y + ph + 6 {
            let speed = (self.vx.abs() + 1).min(12);
            self.vx = speed;
            let hit = (self.ball_y - (self.player_y + ph / 2)) / 8;
            self.vy = hit.clamp(-7, 7);
            if self.vy == 0 {
                self.vy = 2;
            }
            self.rally += 1;
            if self.rally > self.best_rally {
                self.best_rally = self.rally;
            }
        }

        // Right (AI) paddle collision
        if self.vx > 0 && self.ball_x >= w - 32 && self.ball_x <= w - 16 && self.ball_y >= self.ai_y - 6 && self.ball_y <= self.ai_y + ph + 6 {
            let speed = (self.vx.abs() + 1).min(12);
            self.vx = -speed;
            let hit = (self.ball_y - (self.ai_y + ph / 2)) / 8;
            self.vy = hit.clamp(-7, 7);
            if self.vy == 0 {
                self.vy = -2;
            }
            self.rally += 1;
            if self.rally > self.best_rally {
                self.best_rally = self.rally;
            }
        }

        if self.ball_x < 0 {
            self.ai_score += 1;
            if self.ai_score >= 7 {
                self.winner = 2;
            } else {
                self.serve(true);
            }
        } else if self.ball_x > w {
            self.p_score += 1;
            if self.p_score >= 7 {
                self.winner = 1;
            } else {
                self.serve(false);
            }
        }
    }

    pub fn render(&self, comp: &mut FluxCompositor, x: i32, y: i32, w: i32, h: i32) {
        let pal = comp.palette();
        let mut buf = [0u8; 80];
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(
            bw,
            "You: {}   vs   AI: {}   |   Rally: {} (Best {})   |   First to 7",
            self.p_score, self.ai_score, self.rally, self.best_rally
        );
        comp.draw_ui(x + 4, y + 4, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_primary);

        let ay = y + 32;
        let ah = (h - 36).max(160);
        comp.fill_rounded_rect(x, ay, w, ah, 0x071022, 248);
        comp.stroke_rect_alpha(x, ay, w, ah, 0x06B6D4, 185);

        // Center neon net
        for dy in (10..ah - 10).step_by(18) {
            comp.fill_rect_alpha(x + w / 2 - 1, ay + dy, 2, 10, 0x38BDF8, 110);
        }

        // Player paddle (Cyan) & AI paddle (Magenta)
        comp.fill_rounded_rect(x + 16, ay + self.player_y, 12, 74, 0x38BDF8, 255);
        comp.fill_rect_alpha(x + 18, ay + self.player_y + 2, 4, 70, 0xFFFFFF, 90);
        comp.fill_rounded_rect(x + w - 28, ay + self.ai_y, 12, 74, 0xEC4899, 255);
        comp.fill_rect_alpha(x + w - 26, ay + self.ai_y + 2, 4, 70, 0xFFFFFF, 90);

        // Luminous ball motion trail
        for (i, &(tx, ty)) in self.trail.iter().enumerate().rev() {
            let alpha = (130u32).saturating_sub(i as u32 * 20);
            let rad = (6 - i as i32 / 2).max(2);
            comp.fill_circle_aa(x + tx, ay + ty, rad, 0x38BDF8, alpha);
        }
        comp.fill_circle_aa(x + self.ball_x, ay + self.ball_y, 10, 0x38BDF8, 95);
        comp.fill_circle_aa(x + self.ball_x, ay + self.ball_y, 6, 0xFFFFFF, 255);

        if self.winner != 0 {
            let ow = 264;
            let oh = 96;
            let bx = x + (w - ow) / 2;
            let by = ay + (ah - oh) / 2;
            let col = if self.winner == 1 { 0x10B981 } else { 0xF43F5E };
            comp.draw_glass_panel(bx, by, ow, oh, 0x0F172A, 230, true, col);
            let msg = if self.winner == 1 { "You Win!" } else { "AI Wins!" };
            comp.draw_heading(bx + (ow - font_ui_28().measure_str(msg)) / 2, by + 12, msg, col);
            let sub = "Press Space or R for rematch";
            comp.draw_ui(bx + (ow - font_ui_15().measure_str(sub)) / 2, by + 58, sub, 0xF8FAFC);
        }
    }
}

// =============================================================================
// 8. MINE SWEEPER — Classic 12x9 Crystal Logic Puzzle
// =============================================================================

const MINE_COLS: usize = 12;
const MINE_ROWS: usize = 9;
const MINE_TOTAL: usize = 16;

pub struct MinesGame {
    mines: [[bool; MINE_COLS]; MINE_ROWS],
    revealed: [[bool; MINE_COLS]; MINE_ROWS],
    flagged: [[bool; MINE_COLS]; MINE_ROWS],
    adj: [[u8; MINE_COLS]; MINE_ROWS],
    generated: bool,
    flag_mode: bool,
    won: bool,
    lost: bool,
    rng: u32,
}

impl MinesGame {
    pub const fn new() -> Self {
        Self {
            mines: [[false; MINE_COLS]; MINE_ROWS],
            revealed: [[false; MINE_COLS]; MINE_ROWS],
            flagged: [[false; MINE_COLS]; MINE_ROWS],
            adj: [[0; MINE_COLS]; MINE_ROWS],
            generated: false,
            flag_mode: false,
            won: false,
            lost: false,
            rng: 0x9912_4021,
        }
    }

    pub fn reset(&mut self) {
        self.mines = [[false; MINE_COLS]; MINE_ROWS];
        self.revealed = [[false; MINE_COLS]; MINE_ROWS];
        self.flagged = [[false; MINE_COLS]; MINE_ROWS];
        self.adj = [[0; MINE_COLS]; MINE_ROWS];
        self.generated = false;
        self.flag_mode = false;
        self.won = false;
        self.lost = false;
    }

    fn generate_safe(&mut self, safe_r: usize, safe_c: usize) {
        let mut placed = 0usize;
        let mut tries = 0usize;
        while placed < MINE_TOTAL && tries < 2000 {
            tries += 1;
            let r = (next_rng(&mut self.rng) as usize) % MINE_ROWS;
            let c = (next_rng(&mut self.rng) as usize) % MINE_COLS;
            let dr = (r as i32 - safe_r as i32).abs();
            let dc = (c as i32 - safe_c as i32).abs();
            if (dr <= 1 && dc <= 1) || self.mines[r][c] {
                continue;
            }
            self.mines[r][c] = true;
            placed += 1;
        }
        for r in 0..MINE_ROWS {
            for c in 0..MINE_COLS {
                let mut cnt = 0u8;
                for dr in -1..=1 {
                    for dc in -1..=1 {
                        if dr == 0 && dc == 0 {
                            continue;
                        }
                        let nr = r as i32 + dr;
                        let nc = c as i32 + dc;
                        if nr >= 0 && nr < MINE_ROWS as i32 && nc >= 0 && nc < MINE_COLS as i32 {
                            if self.mines[nr as usize][nc as usize] {
                                cnt += 1;
                            }
                        }
                    }
                }
                self.adj[r][c] = cnt;
            }
        }
        self.generated = true;
    }

    fn reveal_cell(&mut self, sr: usize, sc: usize) {
        if self.won || self.lost || self.flagged[sr][sc] || self.revealed[sr][sc] {
            return;
        }
        if !self.generated {
            self.generate_safe(sr, sc);
        }
        if self.mines[sr][sc] {
            self.lost = true;
            for r in 0..MINE_ROWS {
                for c in 0..MINE_COLS {
                    if self.mines[r][c] {
                        self.revealed[r][c] = true;
                    }
                }
            }
            return;
        }

        // Iterative flood-fill BFS (zero stack recursion)
        let mut queue = [(0usize, 0usize); MINE_COLS * MINE_ROWS];
        let mut head = 0usize;
        let mut tail = 0usize;
        self.revealed[sr][sc] = true;
        queue[tail] = (sr, sc);
        tail += 1;

        while head < tail {
            let (r, c) = queue[head];
            head += 1;
            if self.adj[r][c] != 0 {
                continue;
            }
            for dr in -1..=1 {
                for dc in -1..=1 {
                    let nr = r as i32 + dr;
                    let nc = c as i32 + dc;
                    if nr >= 0 && nr < MINE_ROWS as i32 && nc >= 0 && nc < MINE_COLS as i32 {
                        let ur = nr as usize;
                        let uc = nc as usize;
                        if !self.revealed[ur][uc] && !self.flagged[ur][uc] && !self.mines[ur][uc] {
                            self.revealed[ur][uc] = true;
                            if tail < queue.len() {
                                queue[tail] = (ur, uc);
                                tail += 1;
                            }
                        }
                    }
                }
            }
        }

        // Check victory
        let mut safe_left = 0usize;
        for r in 0..MINE_ROWS {
            for c in 0..MINE_COLS {
                if !self.mines[r][c] && !self.revealed[r][c] {
                    safe_left += 1;
                }
            }
        }
        if safe_left == 0 {
            self.won = true;
        }
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        match ev.code {
            KeyCode::Char if matches!(ev.ascii, b'r' | b'R') => {
                self.reset();
                true
            }
            KeyCode::Char if matches!(ev.ascii, b'f' | b'F') => {
                self.flag_mode = !self.flag_mode;
                true
            }
            _ => false,
        }
    }

    pub fn handle_click(&mut self, px: i32, py: i32, x: i32, y: i32, w: i32, h: i32, right_click: bool) -> bool {
        // Flag Mode toggle button in top bar
        let fb_x = x + w - 134;
        if !right_click && px >= fb_x && px < fb_x + 130 && py >= y + 2 && py < y + 30 {
            self.flag_mode = !self.flag_mode;
            return true;
        }

        let cell = ((w - 24) / MINE_COLS as i32).min((h - 52) / MINE_ROWS as i32).clamp(24, 38);
        let gw = cell * MINE_COLS as i32;
        let gx = x + (w - gw) / 2;
        let gy = y + 40;
        if px < gx || py < gy {
            return false;
        }
        let c = ((px - gx) / cell) as usize;
        let r = ((py - gy) / cell) as usize;
        if r >= MINE_ROWS || c >= MINE_COLS {
            return false;
        }
        if self.won || self.lost {
            self.reset();
            return true;
        }
        if right_click || self.flag_mode {
            if !self.revealed[r][c] {
                self.flagged[r][c] = !self.flagged[r][c];
                return true;
            }
            return false;
        }
        self.reveal_cell(r, c);
        true
    }

    pub fn render(&self, comp: &mut FluxCompositor, x: i32, y: i32, w: i32, h: i32) {
        let pal = comp.palette();
        let flags_used: usize = self
            .flagged
            .iter()
            .flat_map(|row| row.iter())
            .filter(|&&f| f)
            .count();
        let rem = (MINE_TOTAL as i32) - (flags_used as i32);

        let mut buf = [0u8; 72];
        let mut bw = BufWriter::new(&mut buf);
        let _ = write!(bw, "Mines Left: {}   |   Click: Dig   Right-Click / F: Flag", rem);
        comp.draw_ui(x + 6, y + 7, core::str::from_utf8(bw.as_bytes()).unwrap_or(""), pal.text_primary);

        let fb_x = x + w - 134;
        comp.draw_glass_button(fb_x, y + 2, 130, 26, pal.btn_base, 0xE11D48, self.flag_mode, false);
        let flbl = if self.flag_mode { "Mode: Flag [F]" } else { "Mode: Dig [F]" };
        let fw = font_ui_15().measure_str(flbl);
        comp.draw_ui(fb_x + (130 - fw) / 2, y + 6, flbl, if self.flag_mode { 0xFFFFFF } else { pal.text_primary });

        let cell = ((w - 24) / MINE_COLS as i32).min((h - 52) / MINE_ROWS as i32).clamp(24, 38);
        let gw = cell * MINE_COLS as i32;
        let gh = cell * MINE_ROWS as i32;
        let gx = x + (w - gw) / 2;
        let gy = y + 40;

        comp.fill_rounded_rect(gx - 4, gy - 4, gw + 8, gh + 8, 0x0B1220, 220);
        comp.stroke_rect_alpha(gx - 4, gy - 4, gw + 8, gh + 8, pal.accent, 165);

        let num_colors = [
            0x000000, 0x38BDF8, 0x10B981, 0xF43F5E, 0x6366F1, 0xF59E0B, 0x14B8A6, 0xE2E8F0, 0x94A3B8,
        ];

        for r in 0..MINE_ROWS {
            for c in 0..MINE_COLS {
                let cx = gx + c as i32 * cell;
                let cy = gy + r as i32 * cell;
                if self.revealed[r][c] {
                    if self.mines[r][c] {
                        comp.fill_rounded_rect(cx + 2, cy + 2, cell - 4, cell - 4, 0xDC2626, 240);
                        comp.fill_circle_aa(cx + cell / 2, cy + cell / 2, (cell / 4).max(5), 0x0F172A, 255);
                        comp.fill_circle_aa(cx + cell / 2 - 2, cy + cell / 2 - 2, 2, 0xFFFFFF, 220);
                    } else {
                        comp.fill_rounded_rect(cx + 1, cy + 1, cell - 2, cell - 2, if pal.is_light { 0xE2E8F0 } else { 0x162033 }, 235);
                        comp.stroke_rect_alpha(cx + 1, cy + 1, cell - 2, cell - 2, pal.divider, 120);
                        let n = self.adj[r][c];
                        if n > 0 {
                            let ch = [b'0' + n];
                            if let Ok(s) = core::str::from_utf8(&ch) {
                                let tw = font_ui_15().measure_str(s);
                                comp.draw_ui(cx + (cell - tw) / 2, cy + (cell - 16) / 2, s, num_colors[n as usize]);
                            }
                        }
                    }
                } else {
                    // Glossy bevelled unrevealed crystal tile
                    let tile_bg = if pal.is_light { 0xCBD5E1 } else { 0x28354D };
                    comp.fill_rounded_rect(cx + 2, cy + 2, cell - 4, cell - 4, tile_bg, 245);
                    comp.fill_rect_alpha(cx + 3, cy + 3, cell - 6, (cell - 6) / 2, 0xFFFFFF, if pal.is_light { 95 } else { 36 });
                    comp.stroke_rect_alpha(cx + 2, cy + 2, cell - 4, cell - 4, if pal.is_light { 0x94A3B8 } else { 0x475569 }, 195);
                    if self.flagged[r][c] {
                        // Crisp ruby flag glyph
                        let fx = cx + cell / 2;
                        let fy = cy + cell / 2;
                        comp.fill_rect(fx - 3, fy - 7, 2, 14, pal.text_primary);
                        comp.fill_rect(fx - 1, fy - 7, 8, 6, 0xF43F5E);
                    }
                }
            }
        }

        if self.won || self.lost {
            let ow = 250;
            let oh = 92;
            let ox = gx + (gw - ow) / 2;
            let oy = gy + (gh - oh) / 2;
            let col = if self.won { 0x10B981 } else { 0xF43F5E };
            comp.draw_glass_panel(ox, oy, ow, oh, 0x0F172A, 228, true, col);
            let title = if self.won { "Field Cleared!" } else { "Boom!" };
            comp.draw_heading(ox + (ow - font_ui_28().measure_str(title)) / 2, oy + 12, title, col);
            let sub = "Click board or press R to play again";
            comp.draw_ui(ox + (ow - font_ui_15().measure_str(sub)) / 2, oy + 56, sub, 0xF8FAFC);
        }
    }
}
