//! **Theft Run 3D** — Open-City 3D Action, Driving & Police Pursuit Game powered by **Zirv3D**.
//!
//! Features:
//! - Full 3D open-city grid with asphalt avenues, dashed lane lines, sidewalks, 3D city parks
//!   with trees, and illuminated 3D skyscrapers with glowing procedural window facades.
//! - Smooth 360-degree 3D vehicle physics (`W/S` gas/brake, `A/D` steer, `Space` Nitro Boost)
//!   and on-foot car-jacking (`E` to exit or steal any passing 3D car or patrol cruiser!).
//! - 2 live 3D camera views (`C`: Dynamic 3D Chase Cam / High-Angle 3D City Overview).
//! - Flashing red/blue 3D patrol cruisers pursuing based on Wanted level (1-5 stars),
//!   glowing 3D spinning Cash Stashes & Medkits with sky beacons, 3D spark bursts,
//!   and a live bottom-right city radar minimap.

use core::fmt::Write;
use zirv_3d::mesh::{
    draw_building_3d, draw_car_3d, draw_crystal_3d, draw_person_3d, draw_police_siren_3d,
    draw_tree_3d,
};
use zirv_3d::{cos_f32, sin_f32, Camera, LightRig, LodLevel, Material, QualityPreset, TexId, Vec3, Zirv3D, PI, TAU};
use zirv_flux::{font_ui_15, font_ui_28, FluxCompositor};
use zirv_shell::{sys, BufWriter};
use zirvos_abi::{KeyCode, KeyEvent};

const CITY_W: usize = 16;
const CITY_H: usize = 16;
const TILE: f32 = 13.0;
const WORLD_W: f32 = (CITY_W as f32) * TILE;
const WORLD_H: f32 = (CITY_H as f32) * TILE;
const NUM_CARS: usize = 7;
const NUM_LOOT: usize = 6;

// Tile kinds:
// 0 = Road (asphalt avenue), 2 = 3D City Park with tree, 3..6 = Illuminated 3D Skyscrapers on raised sidewalks
const CITY_MAP: [[u8; CITY_W]; CITY_H] = [
    [3, 4, 0, 5, 6, 3, 0, 4, 5, 6, 0, 3, 4, 5, 0, 6],
    [4, 5, 0, 6, 3, 4, 0, 5, 2, 3, 0, 6, 4, 3, 0, 5],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [5, 3, 0, 4, 5, 6, 0, 3, 4, 5, 0, 2, 6, 4, 0, 3],
    [6, 4, 0, 3, 2, 5, 0, 6, 3, 4, 0, 5, 3, 6, 0, 4],
    [3, 5, 0, 6, 2, 4, 0, 5, 6, 3, 0, 4, 5, 3, 0, 6],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [4, 6, 0, 5, 3, 6, 0, 2, 4, 5, 0, 3, 6, 4, 0, 5],
    [5, 3, 0, 4, 6, 3, 0, 2, 5, 6, 0, 4, 3, 5, 0, 3],
    [6, 4, 0, 3, 5, 4, 0, 6, 3, 4, 0, 5, 6, 3, 0, 4],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [3, 5, 0, 2, 4, 5, 0, 3, 6, 4, 0, 6, 3, 5, 0, 6],
    [4, 6, 0, 5, 3, 6, 0, 4, 5, 3, 0, 2, 4, 6, 0, 3],
    [5, 3, 0, 6, 4, 3, 0, 5, 3, 6, 0, 4, 5, 3, 0, 4],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [6, 4, 0, 3, 5, 4, 0, 6, 4, 5, 0, 3, 6, 4, 0, 5],
];

const ROAD_INDICES: [usize; 4] = [2, 6, 10, 14];

#[inline]
fn next_rng(state: &mut u32) -> u32 {
    let mut x = *state;
    if x == 0 {
        x = 0x7A3D_5519;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

#[derive(Clone, Copy)]
struct Car3D {
    x: f32,
    z: f32,
    yaw: f32,   // radians (`0` = facing `-Z`, `+PI/2` = facing `-X` because rot_y rotates `(0,0,-1)` -> `(-sin,0,-cos)`)
    speed: f32, // units / sec
    color: u32,
    neon: u32,
    is_police: bool,
    ai_dir: usize, // 0=N(-Z), 1=E(+X), 2=S(+Z), 3=W(-X)
    ai_timer: u32,
}

impl Car3D {
    #[inline]
    fn forward(&self) -> (f32, f32) {
        // Matches `Vec3::new(0, 0, -1).rot_y(yaw)` = `(-sin(yaw), 0, -cos(yaw))`
        (-sin_f32(self.yaw), -cos_f32(self.yaw))
    }
}

#[derive(Clone, Copy)]
struct Loot3D {
    x: f32,
    z: f32,
    is_medkit: bool,
    active: bool,
}

#[derive(Clone, Copy)]
struct Spark3D {
    pos: Vec3,
    vel: Vec3,
    color: u32,
    life: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TheftCamMode {
    Chase = 0,
    Overhead = 1,
}

impl TheftCamMode {
    fn label(self) -> &'static str {
        match self {
            Self::Chase => "3D Chase",
            Self::Overhead => "3D City",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Chase => Self::Overhead,
            Self::Overhead => Self::Chase,
        }
    }
}

pub struct TheftRun3D {
    renderer: Zirv3D,
    px: f32,
    pz: f32,
    pyaw: f32,
    cam_yaw: f32,
    cam_mode: TheftCamMode,
    in_car: Option<usize>,
    cars: [Car3D; NUM_CARS],
    loot: [Loot3D; NUM_LOOT],
    sparks: [Spark3D; 14],
    gas_hold: u8,
    brake_hold: u8,
    steer_dir: f32,
    steer_hold: u8,
    boost_ticks: u8,
    nitro: f32,
    cash: u32,
    combo: u8,
    combo_ticks: u16,
    wanted: u8,
    health: i32,
    tick: u32,
    busted: bool,
    rng: u32,
    banner_ticks: u16,
    banner_msg: &'static str,
    fps_window_ns: u64,
    fps_frames: u32,
    live_fps: u32,
}

#[inline]
fn tile_center(t: usize) -> f32 {
    (t as f32) * TILE + TILE * 0.5
}

#[inline]
fn dir4_yaw(d: usize) -> f32 {
    // 0 = N (-Z): forward (0, -1) -> yaw = 0
    // 1 = E (+X): forward (+1, 0) -> -sin(yaw)=+1 -> yaw = -PI/2
    // 2 = S (+Z): forward (0, +1) -> yaw = PI
    // 3 = W (-X): forward (-1, 0) -> -sin(yaw)=-1 -> yaw = +PI/2
    match d % 4 {
        0 => 0.0,
        1 => -PI * 0.5,
        2 => PI,
        _ => PI * 0.5,
    }
}

#[inline]
fn dir4_vec(d: usize) -> (f32, f32) {
    match d % 4 {
        0 => (0.0, -1.0),
        1 => (1.0, 0.0),
        2 => (0.0, 1.0),
        _ => (-1.0, 0.0),
    }
}

impl TheftRun3D {
    pub const fn new() -> Self {
        Self {
            renderer: Zirv3D::new(),
            px: 35.0,
            pz: 35.0,
            pyaw: -PI * 0.5,
            cam_yaw: -PI * 0.5,
            cam_mode: TheftCamMode::Chase,
            in_car: Some(0),
            cars: [Car3D {
                x: 35.0,
                z: 35.0,
                yaw: 0.0,
                speed: 0.0,
                color: 0xEF4444,
                neon: 0x38BDF8,
                is_police: false,
                ai_dir: 1,
                ai_timer: 0,
            }; NUM_CARS],
            loot: [Loot3D {
                x: 0.0,
                z: 0.0,
                is_medkit: false,
                active: false,
            }; NUM_LOOT],
            sparks: [Spark3D {
                pos: Vec3::ZERO,
                vel: Vec3::ZERO,
                color: 0xFACC15,
                life: 0,
            }; 14],
            gas_hold: 0,
            brake_hold: 0,
            steer_dir: 0.0,
            steer_hold: 0,
            boost_ticks: 0,
            nitro: 100.0,
            cash: 0,
            combo: 1,
            combo_ticks: 0,
            wanted: 1,
            health: 100,
            tick: 0,
            busted: false,
            rng: 0x7712_99AF,
            banner_ticks: 0,
            banner_msg: "",
            fps_window_ns: 0,
            fps_frames: 0,
            live_fps: 0,
        }
    }

    pub fn reset(&mut self) {
        let sx = tile_center(2);
        let sz = tile_center(6);
        self.px = sx;
        self.pz = sz;
        self.pyaw = dir4_yaw(1); // Facing East down the illuminated downtown boulevard!
        self.cam_yaw = self.pyaw;
        self.in_car = Some(0);
        self.gas_hold = 0;
        self.brake_hold = 0;
        self.steer_dir = 0.0;
        self.steer_hold = 0;
        self.boost_ticks = 0;
        self.nitro = 100.0;
        self.cash = 0;
        self.combo = 1;
        self.combo_ticks = 0;
        self.wanted = 1;
        self.health = 100;
        self.tick = 0;
        self.busted = false;
        self.banner_ticks = 90;
        self.banner_msg = "W/S: Drive | A/D: Steer | E: Car Jack | Space: Nitro | C: Cam";
        for sp in &mut self.sparks {
            sp.life = 0;
        }

        let spawns: [(usize, usize, usize, u32, u32, bool); NUM_CARS] = [
            (2, 6, 1, 0xEF4444, 0x38BDF8, false),  // Player Red Sports Coupe
            (6, 2, 2, 0xFACC15, 0xF59E0B, false),  // Yellow City Taxi
            (10, 6, 3, 0x38BDF8, 0x7DD3FC, false), // Cyan Street Racer
            (2, 10, 1, 0xA855F7, 0xEC4899, false), // Purple Muscle Car
            (6, 10, 0, 0x10B981, 0x34D399, false), // Emerald GT
            (6, 6, 3, 0x1E293B, 0x3B82F6, true),   // Police Cruiser #1 (approaching East boulevard!)
            (10, 2, 2, 0x1E293B, 0xEF4444, true),  // Police Cruiser #2
        ];
        for (i, &(tx, tz, dir, col, neon, pol)) in spawns.iter().enumerate() {
            self.cars[i] = Car3D {
                x: tile_center(tx),
                z: tile_center(tz),
                yaw: dir4_yaw(dir),
                speed: if i == 0 { 0.0 } else { 10.0 },
                color: col,
                neon,
                is_police: pol,
                ai_dir: dir,
                ai_timer: (i as u32) * 19,
            };
        }

        let loot_spots: [(usize, usize, bool); NUM_LOOT] = [
            (4, 6, false),  // Right ahead down the downtown boulevard!
            (6, 4, false),
            (10, 6, false),
            (2, 10, false),
            (6, 10, false),
            (10, 10, true), // Medkit
        ];
        for (i, &(tx, tz, med)) in loot_spots.iter().enumerate() {
            self.loot[i] = Loot3D {
                x: tile_center(tx),
                z: tile_center(tz),
                is_medkit: med,
                active: true,
            };
        }
    }

    #[inline]
    fn is_solid_world(wx: f32, wz: f32) -> bool {
        if wx < 3.0 || wz < 3.0 || wx >= WORLD_W - 3.0 || wz >= WORLD_H - 3.0 {
            return true;
        }
        let tx = (wx / TILE) as usize;
        let tz = (wz / TILE) as usize;
        if tx >= CITY_W || tz >= CITY_H {
            return true;
        }
        CITY_MAP[tz][tx] >= 3
    }

    fn emit_sparks(&mut self, origin: Vec3, color: u32, count: usize) {
        let mut n = 0;
        for sp in &mut self.sparks {
            if sp.life == 0 {
                let r = next_rng(&mut self.rng);
                sp.pos = origin;
                sp.vel = Vec3::new(
                    (((r & 31) as f32) - 15.5) * 0.28,
                    2.5 + (((r >> 5) & 15) as f32) * 0.35,
                    (((r >> 9) & 31) as f32 - 15.5) * 0.28,
                );
                sp.color = color;
                sp.life = 14 + ((r >> 15) % 8) as u8;
                n += 1;
                if n >= count {
                    break;
                }
            }
        }
    }

    fn respawn_loot(&mut self, idx: usize) {
        let r = next_rng(&mut self.rng) as usize;
        let on_horiz = (r & 1) == 0;
        let (tx, tz) = if on_horiz {
            (1 + ((r >> 2) % (CITY_W - 2)), ROAD_INDICES[(r >> 6) % ROAD_INDICES.len()])
        } else {
            (ROAD_INDICES[(r >> 6) % ROAD_INDICES.len()], 1 + ((r >> 2) % (CITY_H - 2)))
        };
        self.loot[idx] = Loot3D {
            x: tile_center(tx),
            z: tile_center(tz),
            is_medkit: idx == NUM_LOOT - 1,
            active: true,
        };
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if ev.code == KeyCode::Char && (ev.ascii == b'r' || ev.ascii == b'R') {
            self.reset();
            return true;
        }
        if ev.code == KeyCode::Char && (ev.ascii == b'c' || ev.ascii == b'C') {
            self.cam_mode = self.cam_mode.next();
            self.banner_msg = match self.cam_mode {
                TheftCamMode::Chase => "Camera: 3D Behind-Car Chase",
                TheftCamMode::Overhead => "Camera: 3D Angled City View",
            };
            self.banner_ticks = 45;
            return true;
        }
        if ev.code == KeyCode::Char && (ev.ascii == b'q' || ev.ascii == b'Q') {
            let next_q = self.renderer.quality().next();
            self.renderer.set_quality(next_q);
            self.banner_msg = match next_q {
                QualityPreset::AutoDrs => "Zirv3D v2: Auto-DRS (Adaptive 60 FPS)",
                QualityPreset::Ultra => "Zirv3D v2: Ultra Native (100% + PBR)",
                QualityPreset::High => "Zirv3D v2: High (75% + ZirvUpscale CAS)",
                QualityPreset::Performance => "Zirv3D v2: Performance (50% + ZirvUpscale)",
            };
            self.banner_ticks = 50;
            return true;
        }
        if ev.code == KeyCode::Char && (ev.ascii == b'b' || ev.ascii == b'B') {
            let next_b = !self.renderer.bloom_enabled();
            self.renderer.set_bloom(next_b);
            self.banner_msg = if next_b {
                "Zirv3D v2: Selective HDR Bloom ON"
            } else {
                "Zirv3D v2: Selective HDR Bloom OFF"
            };
            self.banner_ticks = 45;
            return true;
        }
        if self.busted {
            if ev.code == KeyCode::Enter || (ev.code == KeyCode::Char && ev.ascii == b' ') {
                self.reset();
                return true;
            }
            return false;
        }

        // Enter / Exit nearest 3D Vehicle (`E` or `F`)
        if ev.code == KeyCode::Char
            && (ev.ascii == b'e' || ev.ascii == b'E' || ev.ascii == b'f' || ev.ascii == b'F')
        {
            if let Some(cidx) = self.in_car {
                self.cars[cidx].speed = 0.0;
                self.in_car = None;
                let nx = self.px + cos_f32(self.pyaw) * 3.0;
                let nz = self.pz - sin_f32(self.pyaw) * 3.0;
                if !Self::is_solid_world(nx, nz) {
                    self.px = nx;
                    self.pz = nz;
                }
                self.banner_msg = "On Foot - Walk near any 3D car & press E!";
                self.banner_ticks = 60;
            } else {
                let mut best: Option<(usize, f32)> = None;
                for i in 0..NUM_CARS {
                    let dx = self.cars[i].x - self.px;
                    let dz = self.cars[i].z - self.pz;
                    let d2 = dx * dx + dz * dz;
                    if d2 < 8.5 * 8.5 && (best.is_none() || d2 < best.unwrap().1) {
                        best = Some((i, d2));
                    }
                }
                if let Some((idx, _)) = best {
                    self.in_car = Some(idx);
                    self.pyaw = self.cars[idx].yaw;
                    if self.cars[idx].is_police {
                        self.wanted = (self.wanted + 1).min(5);
                        self.banner_msg = "Patrol Cruiser Hijacked! Wanted Up!";
                    } else {
                        self.banner_msg = "Vehicle Acquired! Watch for Patrol!";
                    }
                    self.banner_ticks = 60;
                }
            }
            return true;
        }

        match ev.code {
            KeyCode::Up => {
                self.gas_hold = 10;
                true
            }
            KeyCode::Down => {
                self.brake_hold = 10;
                true
            }
            KeyCode::Left => {
                self.steer_dir = 1.0; // Turn left (+yaw CCW)
                self.steer_hold = 7;
                true
            }
            KeyCode::Right => {
                self.steer_dir = -1.0; // Turn right (-yaw CW)
                self.steer_hold = 7;
                true
            }
            KeyCode::Char => match ev.ascii {
                b'w' | b'W' => {
                    self.gas_hold = 10;
                    true
                }
                b's' | b'S' => {
                    self.brake_hold = 10;
                    true
                }
                b'a' | b'A' => {
                    self.steer_dir = 1.0;
                    self.steer_hold = 7;
                    true
                }
                b'd' | b'D' => {
                    self.steer_dir = -1.0;
                    self.steer_hold = 7;
                    true
                }
                b' ' => {
                    if self.in_car.is_some() && self.nitro >= 10.0 {
                        self.boost_ticks = 14;
                        self.gas_hold = 12;
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            },
            _ => false,
        }
    }

    pub fn step(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        if self.banner_ticks > 0 {
            self.banner_ticks -= 1;
        }
        if self.combo_ticks > 0 {
            self.combo_ticks -= 1;
            if self.combo_ticks == 0 {
                self.combo = 1;
            }
        }
        let dt = 0.032f32;
        for sp in &mut self.sparks {
            if sp.life > 0 {
                sp.pos = sp.pos.add(sp.vel.scale(dt));
                sp.vel.y -= 10.0 * dt;
                sp.life -= 1;
            }
        }
        if self.busted {
            return;
        }

        // 1. Player Driving or On-Foot Movement
        let boosting = self.boost_ticks > 0 && self.nitro > 2.0;
        if self.boost_ticks > 0 {
            self.boost_ticks -= 1;
            self.nitro = (self.nitro - 1.4).max(0.0);
        } else {
            self.nitro = (self.nitro + 0.35).min(100.0);
        }

        if let Some(cidx) = self.in_car {
            let mut hit_wall = false;
            let (hx, hz) = {
                let c = &mut self.cars[cidx];
                if self.steer_hold > 0 {
                    self.steer_hold -= 1;
                    let turn_rate = if c.speed.abs() > 2.0 { 2.35 } else { 1.45 };
                    let rev = if c.speed < -0.5 { -1.0 } else { 1.0 };
                    c.yaw += self.steer_dir * turn_rate * rev * dt;
                }
                if boosting {
                    c.speed = (c.speed + 26.0 * dt).min(36.0);
                } else if self.gas_hold > 0 {
                    self.gas_hold -= 1;
                    c.speed = (c.speed + 18.0 * dt).min(24.0);
                } else if self.brake_hold > 0 {
                    self.brake_hold -= 1;
                    c.speed = (c.speed - 22.0 * dt).max(-11.0);
                } else {
                    c.speed *= 0.94;
                    if c.speed.abs() < 0.25 {
                        c.speed = 0.0;
                    }
                }

                let (fx, fz) = c.forward();
                let nx = c.x + fx * c.speed * dt;
                let nz = c.z + fz * c.speed * dt;
                let rad = 1.6f32;
                let blocked_x = Self::is_solid_world(nx + rad, c.z) || Self::is_solid_world(nx - rad, c.z);
                let blocked_z = Self::is_solid_world(c.x, nz + rad) || Self::is_solid_world(c.x, nz - rad);
                if !blocked_x {
                    c.x = nx;
                } else {
                    if c.speed.abs() > 8.0 {
                        hit_wall = true;
                    }
                    c.speed = -c.speed * 0.35;
                }
                if !blocked_z {
                    c.z = nz;
                } else {
                    if c.speed.abs() > 8.0 {
                        hit_wall = true;
                    }
                    c.speed = -c.speed * 0.35;
                }
                self.px = c.x;
                self.pz = c.z;
                self.pyaw = c.yaw;
                (c.x, c.z)
            };
            if hit_wall {
                self.emit_sparks(Vec3::new(hx, 0.8, hz), 0xFACC15, 6);
            }
            if boosting && self.tick % 2 == 0 {
                let (fx, fz) = (-sin_f32(self.pyaw), -cos_f32(self.pyaw));
                self.emit_sparks(Vec3::new(hx - fx * 2.2, 0.45, hz - fz * 2.2), 0x38BDF8, 1);
            }
        } else {
            // Smooth 3D On-Foot Control
            if self.steer_hold > 0 {
                self.steer_hold -= 1;
                self.pyaw += self.steer_dir * 2.6 * dt;
            }
            let move_spd = if self.gas_hold > 0 {
                self.gas_hold -= 1;
                9.5
            } else if self.brake_hold > 0 {
                self.brake_hold -= 1;
                -6.5
            } else {
                0.0
            };
            if move_spd != 0.0 {
                let nx = self.px - sin_f32(self.pyaw) * move_spd * dt;
                let nz = self.pz - cos_f32(self.pyaw) * move_spd * dt;
                if !Self::is_solid_world(nx, self.pz) {
                    self.px = nx;
                }
                if !Self::is_solid_world(self.px, nz) {
                    self.pz = nz;
                }
            }
        }

        // Smooth camera yaw follow (shortest-angle interpolation!)
        let mut dyaw = self.pyaw - self.cam_yaw;
        while dyaw > PI {
            dyaw -= TAU;
        }
        while dyaw < -PI {
            dyaw += TAU;
        }
        self.cam_yaw += dyaw * 0.14;

        // 2. Update AI Traffic & Chasing 3D Police Cruisers
        let mut impact_pos: Option<Vec3> = None;
        for i in 0..NUM_CARS {
            if self.in_car == Some(i) {
                continue;
            }
            let c = &mut self.cars[i];
            c.ai_timer = c.ai_timer.wrapping_add(1);

            if c.is_police && self.wanted > 0 {
                c.speed = 9.0 + (self.wanted as f32) * 2.1;
                if c.ai_timer % 18 == 0 {
                    let dx = self.px - c.x;
                    let dz = self.pz - c.z;
                    let want = if dx.abs() > dz.abs() {
                        if dx > 0.0 { 1 } else { 3 }
                    } else if dz > 0.0 {
                        2
                    } else {
                        0
                    };
                    let (vx, vz) = dir4_vec(want);
                    if !Self::is_solid_world(c.x + vx * 5.0, c.z + vz * 5.0) {
                        c.ai_dir = want;
                    }
                }
            } else {
                c.speed = 9.5;
                if c.ai_timer % 55 == 0 {
                    let r = (next_rng(&mut self.rng) % 4) as usize;
                    let (vx, vz) = dir4_vec(r);
                    if !Self::is_solid_world(c.x + vx * 5.0, c.z + vz * 5.0) {
                        c.ai_dir = r;
                    }
                }
            }

            c.yaw = dir4_yaw(c.ai_dir);
            let (vx, vz) = dir4_vec(c.ai_dir);
            let nx = c.x + vx * c.speed * dt;
            let nz = c.z + vz * c.speed * dt;
            if !Self::is_solid_world(nx + vx * 1.8, nz + vz * 1.8) {
                c.x = nx;
                c.z = nz;
            } else {
                c.ai_dir = (c.ai_dir + 1) % 4;
                c.yaw = dir4_yaw(c.ai_dir);
            }

            // Police cruiser ramming check
            if c.is_police {
                let dx = c.x - self.px;
                let dz = c.z - self.pz;
                if dx * dx + dz * dz < 4.2 * 4.2 && self.tick % 10 == 0 {
                    self.health -= 12;
                    impact_pos = Some(Vec3::new(self.px, 0.9, self.pz));
                    self.banner_msg = "Patrol Impact! Shake Them Off!";
                    self.banner_ticks = 38;
                    if self.health <= 0 {
                        self.health = 0;
                        self.busted = true;
                    }
                }
            }
        }
        if let Some(ip) = impact_pos {
            self.emit_sparks(ip, 0xEF4444, 6);
        }

        // 3. Collect Glowing 3D Cash Stashes & Medkits
        let mut pickup_burst: Option<(Vec3, u32)> = None;
        for i in 0..NUM_LOOT {
            if !self.loot[i].active {
                continue;
            }
            let dx = self.loot[i].x - self.px;
            let dz = self.loot[i].z - self.pz;
            if dx * dx + dz * dz < 4.8 * 4.8 {
                if self.loot[i].is_medkit {
                    self.health = (self.health + 35).min(100);
                    self.banner_msg = "+35 Health Restored!";
                    pickup_burst = Some((Vec3::new(self.loot[i].x, 1.4, self.loot[i].z), 0x22C55E));
                } else {
                    self.combo = (self.combo + 1).min(5);
                    self.combo_ticks = 160;
                    self.cash += 250 * (self.combo as u32);
                    self.nitro = (self.nitro + 28.0).min(100.0);
                    self.wanted = ((self.cash / 750) as u8 + 1).min(5);
                    self.banner_msg = if self.combo >= 3 {
                        "HEIST STREAK! Bonus Cash + Nitro!"
                    } else {
                        "+$250 Cash Collected!"
                    };
                    pickup_burst = Some((Vec3::new(self.loot[i].x, 1.4, self.loot[i].z), 0xFACC15));
                }
                self.banner_ticks = 45;
                self.respawn_loot(i);
            }
        }
        if let Some((pos, col)) = pickup_burst {
            self.emit_sparks(pos, col, 6);
        }
    }

    pub fn render(&mut self, comp: &mut FluxCompositor, x: i32, y: i32, w: i32, h: i32) {
        let vw = w;
        let vh = (h - 30).max(160);
        let vy = y + 30;
        let boosting = self.boost_ticks > 0 && self.nitro > 2.0;

        // 1. Configure 3D City Camera (Dynamic Behind-Car Chase OR Angled 3D City Overview)
        let fx = -sin_f32(self.cam_yaw);
        let fz = -cos_f32(self.cam_yaw);
        let camera = match self.cam_mode {
            TheftCamMode::Chase => Camera {
                pos: Vec3::new(self.px - fx * 10.5, 4.6, self.pz - fz * 10.5),
                target: Vec3::new(self.px + fx * 18.0, 1.3, self.pz + fz * 18.0),
                up: Vec3::UP,
                fov_y: if boosting { 1.12 } else { 0.98 },
                near: 0.5,
                far: 110.0,
                roll: 0.0,
            },
            TheftCamMode::Overhead => Camera {
                pos: Vec3::new(self.px - fx * 16.0, 22.0, self.pz - fz * 16.0),
                target: Vec3::new(self.px + fx * 6.0, 0.5, self.pz + fz * 6.0),
                up: Vec3::UP,
                fov_y: 0.94,
                near: 1.0,
                far: 130.0,
                roll: 0.0,
            },
        };

        let mut lights = LightRig::synth_sunset();
        lights.fog_start = 34.0;
        lights.fog_end = 105.0;
        lights.sky_top = 0x060A18;
        lights.sky_horizon = 0x1D1E3B;
        lights.fog_color = 0x13192C;

        // Dynamic 3D Point Lights: Player Headlights, Nitro Glow, Flashing Police Sirens & Cash Beacons!
        let pfx = -sin_f32(self.pyaw);
        let pfz = -cos_f32(self.pyaw);
        if self.in_car.is_some() {
            lights.push_point_light(
                Vec3::new(self.px + pfx * 6.5, 1.2, self.pz + pfz * 6.5),
                0xFEF08A,
                19.0,
                1.40,
            );
            if boosting {
                lights.push_point_light(
                    Vec3::new(self.px - pfx * 2.5, 0.9, self.pz - pfz * 2.5),
                    0x38BDF8,
                    15.0,
                    1.65,
                );
            }
        }
        let mut police_lights = 0;
        for c in &self.cars {
            if c.is_police && police_lights < 3 {
                let dx = c.x - self.px;
                let dz = c.z - self.pz;
                if dx * dx + dz * dz < 62.0 * 62.0 {
                    let siren_col = if ((self.tick / 5) + police_lights) % 2 == 0 {
                        0xEF4444
                    } else {
                        0x3B82F6
                    };
                    lights.push_point_light(Vec3::new(c.x, 2.2, c.z), siren_col, 21.0, 1.55);
                    police_lights += 1;
                }
            }
        }
        for l in &self.loot {
            if l.active {
                let dx = l.x - self.px;
                let dz = l.z - self.pz;
                if dx * dx + dz * dz < 48.0 * 48.0 {
                    let col = if l.is_medkit { 0x22C55E } else { 0xFACC15 };
                    lights.push_point_light(Vec3::new(l.x, 2.0, l.z), col, 14.0, 1.15);
                    break;
                }
            }
        }

        if self.renderer.begin_frame(comp, x, vy, vw, vh, camera, lights) {
            // 2. Night City Sky Dome (Chase) OR Fast Solid Fill (Overhead — sky is off-screen)
            match self.cam_mode {
                TheftCamMode::Chase => {
                    self.renderer
                        .draw_sky_and_sun(-14, -self.cam_yaw * 40.0, self.tick);
                }
                TheftCamMode::Overhead => {
                    self.renderer.clear_solid(0x161E2E);
                }
            }

            // 3. Render Visible Local 3D City Neighborhood (tight frustum culling + Distance LOD!)
            let ptx = ((self.px / TILE) as i32).clamp(0, CITY_W as i32 - 1);
            let ptz = ((self.pz / TILE) as i32).clamp(0, CITY_H as i32 - 1);
            let rad = match self.cam_mode {
                TheftCamMode::Chase => 4i32,
                TheftCamMode::Overhead => 3i32,
            };
            let tx0 = (ptx - rad).max(0) as usize;
            let tx1 = (ptx + rad).min(CITY_W as i32 - 1) as usize;
            let tz0 = (ptz - rad).max(0) as usize;
            let tz1 = (ptz + rad).min(CITY_H as i32 - 1) as usize;

            let road_mat_pbr = Material::pbr(0x36425A, 50, 82, TexId::Asphalt);
            let road_mat_flat = Material::pbr(0x21293A, 42, 96, TexId::None);
            let walk_mat_pbr = Material::pbr(0x526176, 12, 188, TexId::Concrete);
            let walk_mat_flat = Material::matte(0x3B4758);
            let park_mat_pbr = Material::pbr(0x1E7B42, 0, 195, TexId::Foliage);
            let park_mat_flat = Material::matte(0x165E33);
            let dash_mat = Material::neon(0xFACC15);
            let bldg_palettes = [
                (0x1B253B, 0x2D3B56, 0x4C8BF5), // Steel Blue Tower
                (0x2B1D42, 0x432C66, 0xA78BFA), // Dusk Indigo Tower
                (0x122A3A, 0x1E4257, 0x38BDF8), // Harbor Cyan Tower
                (0x362024, 0x523137, 0xF59E0B), // Warm Amber Plaza
            ];

            // Camera right vector (`fx, fz` is forward; right = `(-fz, fx)`) for fast lateral frustum culling
            let rx = -fz;
            let rz = fx;

            for tz in tz0..=tz1 {
                for tx in tx0..=tx1 {
                    let cx = tile_center(tx);
                    let cz = tile_center(tz);
                    let to_x = cx - camera.pos.x;
                    let to_z = cz - camera.pos.z;
                    let fwd = to_x * fx + to_z * fz;
                    let side = (to_x * rx + to_z * rz).abs();
                    if self.cam_mode == TheftCamMode::Chase {
                        if fwd < -TILE * 0.6 || side > fwd * 1.15 + TILE * 1.25 {
                            continue;
                        }
                    } else if fwd < -TILE * 1.1 || side > fwd * 1.35 + TILE * 1.6 {
                        continue;
                    }

                    let x0 = (tx as f32) * TILE;
                    let x1 = x0 + TILE;
                    let z0 = (tz as f32) * TILE;
                    let z1 = z0 + TILE;
                    let kind = CITY_MAP[tz][tx];
                    let tile_lod = self.renderer.lod_for(Vec3::new(cx, 0.0, cz));

                    match kind {
                        0 => {
                            // 3D Urban PBR Wet Asphalt Road (textured up close, fast SSE2 flat far)
                            let p0 = Vec3::new(x0, 0.0, z1);
                            let p1 = Vec3::new(x1, 0.0, z1);
                            let p2 = Vec3::new(x1, 0.0, z0);
                            let p3 = Vec3::new(x0, 0.0, z0);
                            if tile_lod == LodLevel::Lod0High {
                                self.renderer.draw_quad_textured(
                                    p0, p1, p2, p3,
                                    road_mat_pbr,
                                    TexId::Asphalt,
                                    2.0,
                                    2.0,
                                    true,
                                );
                            } else {
                                self.renderer.draw_quad(p0, p1, p2, p3, road_mat_flat, true);
                            }
                            // Dashed Yellow Avenue Markings
                            let is_v = tx == 2 || tx == 6 || tx == 10 || tx == 14;
                            let is_h = tz == 2 || tz == 6 || tz == 10 || tz == 14;
                            if is_h && !is_v {
                                self.renderer.draw_quad(
                                    Vec3::new(x0 + 2.8, 0.05, cz + 0.25),
                                    Vec3::new(x1 - 2.8, 0.05, cz + 0.25),
                                    Vec3::new(x1 - 2.8, 0.05, cz - 0.25),
                                    Vec3::new(x0 + 2.8, 0.05, cz - 0.25),
                                    dash_mat,
                                    true,
                                );
                            } else if is_v && !is_h {
                                self.renderer.draw_quad(
                                    Vec3::new(cx - 0.25, 0.05, z1 - 2.8),
                                    Vec3::new(cx + 0.25, 0.05, z1 - 2.8),
                                    Vec3::new(cx + 0.25, 0.05, z0 + 2.8),
                                    Vec3::new(cx - 0.25, 0.05, z0 + 2.8),
                                    dash_mat,
                                    true,
                                );
                            }
                        }
                        2 => {
                            // 3D City Park with Lush Textured Turf + 3D Tree
                            let p0 = Vec3::new(x0, 0.12, z1);
                            let p1 = Vec3::new(x1, 0.12, z1);
                            let p2 = Vec3::new(x1, 0.12, z0);
                            let p3 = Vec3::new(x0, 0.12, z0);
                            if tile_lod == LodLevel::Lod0High {
                                self.renderer.draw_quad_textured(
                                    p0, p1, p2, p3,
                                    park_mat_pbr,
                                    TexId::Foliage,
                                    2.0,
                                    2.0,
                                    true,
                                );
                            } else {
                                self.renderer.draw_quad(p0, p1, p2, p3, park_mat_flat, true);
                            }
                            draw_tree_3d(&mut self.renderer, cx, cz);
                        }
                        b => {
                            // Raised concrete sidewalk curb apron + Illuminated 3D Skyscraper
                            let p0 = Vec3::new(x0, 0.12, z1);
                            let p1 = Vec3::new(x1, 0.12, z1);
                            let p2 = Vec3::new(x1, 0.12, z0);
                            let p3 = Vec3::new(x0, 0.12, z0);
                            if tile_lod == LodLevel::Lod0High {
                                self.renderer.draw_quad_textured(
                                    p0, p1, p2, p3,
                                    walk_mat_pbr,
                                    TexId::Concrete,
                                    2.0,
                                    2.0,
                                    true,
                                );
                            } else {
                                self.renderer.draw_quad(p0, p1, p2, p3, walk_mat_flat, true);
                            }
                            let p = bldg_palettes[(b.saturating_sub(3) as usize) % bldg_palettes.len()];
                            let seed = ((tx as u32) * 37) ^ ((tz as u32) * 91);
                            let height = 14.0 + ((seed % 16) as f32);
                            draw_building_3d(
                                &mut self.renderer,
                                cx,
                                cz,
                                TILE * 0.39,
                                height,
                                TILE * 0.39,
                                p.0,
                                p.1,
                                p.2,
                                seed,
                            );
                        }
                    }
                }
            }

            // 4. Render Glowing 3D Cash Stashes & Medkits with Tall Sky Beacons
            let spin = (self.tick as f32) * 0.12;
            for l in &self.loot {
                if !l.active {
                    continue;
                }
                let dx = l.x - self.px;
                let dz = l.z - self.pz;
                if dx * dx + dz * dz > 95.0 * 95.0 {
                    continue;
                }
                let col = if l.is_medkit { 0x22C55E } else { 0xFACC15 };
                let bob = 1.45 + sin_f32(spin + l.x * 0.2) * 0.25;
                draw_crystal_3d(&mut self.renderer, Vec3::new(l.x, bob, l.z), 0.78, spin, col);
                // Vertical objective sky beacon so cash is easy to spot down 3D avenues!
                self.renderer
                    .draw_line_3d(Vec3::new(l.x, 2.2, l.z), Vec3::new(l.x, 12.0, l.z), col);
            }

            // 5. Render All 7 Dynamic 3D Vehicles + Flashing 3D Police Sirens
            for (i, c) in self.cars.iter().enumerate() {
                let dx = c.x - self.px;
                let dz = c.z - self.pz;
                if dx * dx + dz * dz > 95.0 * 95.0 {
                    continue;
                }
                let is_pl = self.in_car == Some(i);
                draw_car_3d(
                    &mut self.renderer,
                    Vec3::new(c.x, 0.0, c.z),
                    c.yaw,
                    0.0,
                    c.color,
                    c.neon,
                    is_pl,
                    is_pl && boosting,
                );
                if c.is_police {
                    draw_police_siren_3d(&mut self.renderer, Vec3::new(c.x, 0.0, c.z), c.yaw, self.tick);
                }
            }

            // 6. Render On-Foot 3D Player Character when outside a car
            if self.in_car.is_none() {
                draw_person_3d(&mut self.renderer, Vec3::new(self.px, 0.0, self.pz), self.pyaw, 0x38BDF8);
            }

            // 7. Render 3D Collision / Pickup / Nitro Sparks
            for sp in &self.sparks {
                if sp.life > 0 {
                    let a = ((sp.life as u32) * 14).min(220);
                    self.renderer.draw_billboard_glow(sp.pos, 0.52, sp.color, a);
                }
            }

            // 8. Fused AAA Post-FX (Selective HDR Bloom + ACES + ZirvUpscale CAS + Auto-DRS)
            self.renderer.end_frame();
        }

        // 8. Live FPS Telemetry
        self.fps_frames += 1;
        let now_ns = sys::clock_monotonic();
        if self.fps_window_ns == 0 {
            self.fps_window_ns = now_ns;
        } else {
            let dt_ns = now_ns.saturating_sub(self.fps_window_ns);
            if dt_ns >= 500_000_000 {
                self.live_fps = ((self.fps_frames as u64) * 1_000_000_000 / dt_ns.max(1)) as u32;
                self.fps_frames = 0;
                self.fps_window_ns = now_ns;
            }
        }

        // 9. Sleek Top HUD Strip (Cash, Health, Mode, Wanted Stars)
        comp.fill_rounded_rect(x, y, w, 26, 0x0B1220, 236);
        let mut hbuf = [0u8; 112];
        let mut hw = BufWriter::new(&mut hbuf);
        let mode = if self.in_car.is_some() { "Driving" } else { "On Foot" };
        let _ = write!(
            hw,
            "Cash: ${:<5} | HP: {:>3}% | {} | x{} | {}",
            self.cash,
            self.health,
            mode,
            self.combo,
            self.cam_mode.label()
        );
        comp.draw_ui(
            x + 10,
            y + 4,
            core::str::from_utf8(hw.as_bytes()).unwrap_or(""),
            0xF8FAFC,
        );

        let sx = x + w - 114;
        comp.draw_ui(sx - 62, y + 4, "Wanted:", 0x94A3B8);
        for s in 0..5u8 {
            let col = if s < self.wanted {
                if self.wanted >= 3 && (self.tick / 6) % 2 == 0 { 0xEF4444 } else { 0xFACC15 }
            } else {
                0x334155
            };
            comp.fill_rounded_rect(sx + (s as i32) * 20, y + 6, 14, 14, col, 255);
        }

        // 10. Live 2D City Radar Minimap (bottom-right above Zirv3D badge)
        let mm_w = 104;
        let mm_h = 104;
        let mm_x = x + vw - mm_w - 10;
        let mm_y = vy + vh - mm_h - 34;
        comp.fill_rounded_rect(mm_x, mm_y, mm_w, mm_h, 0x080D18, 215);
        comp.stroke_rect_alpha(mm_x, mm_y, mm_w, mm_h, 0x4C8BF5, 175);
        // Subtle road grid lines on radar
        for &ri in &ROAD_INDICES {
            let rx = mm_x + 4 + ((tile_center(ri) / WORLD_W) * ((mm_w - 8) as f32)) as i32;
            let ry = mm_y + 4 + ((tile_center(ri) / WORLD_H) * ((mm_h - 8) as f32)) as i32;
            comp.fill_rect_alpha(rx, mm_y + 3, 2, mm_h - 6, 0x334155, 170);
            comp.fill_rect_alpha(mm_x + 3, ry, mm_w - 6, 2, 0x334155, 170);
        }
        for l in &self.loot {
            if l.active {
                let dx = mm_x + 4 + ((l.x / WORLD_W) * ((mm_w - 8) as f32)) as i32;
                let dy = mm_y + 4 + ((l.z / WORLD_H) * ((mm_h - 8) as f32)) as i32;
                comp.fill_rect(dx - 1, dy - 1, 3, 3, if l.is_medkit { 0x22C55E } else { 0xFACC15 });
            }
        }
        for c in &self.cars {
            if c.is_police {
                let dx = mm_x + 4 + ((c.x / WORLD_W) * ((mm_w - 8) as f32)) as i32;
                let dy = mm_y + 4 + ((c.z / WORLD_H) * ((mm_h - 8) as f32)) as i32;
                let pcol = if (self.tick / 4) % 2 == 0 { 0xEF4444 } else { 0x3B82F6 };
                comp.fill_rect(dx - 1, dy - 1, 4, 4, pcol);
            }
        }
        let pmx = mm_x + 4 + ((self.px / WORLD_W) * ((mm_w - 8) as f32)) as i32;
        let pmy = mm_y + 4 + ((self.pz / WORLD_H) * ((mm_h - 8) as f32)) as i32;
        comp.fill_rect(pmx - 2, pmy - 2, 5, 5, 0xFFFFFF);

        // 11. Bottom Controls Hint + Zirv3D v2.0 Hardware Telemetry Badge
        let mut tbuf = [0u8; 80];
        let mut tw = BufWriter::new(&mut tbuf);
        let _ = write!(
            tw,
            "Z3D v2 [{}] | {} FPS | {}t | {}%",
            self.renderer.backend_short_tag(),
            self.live_fps.max(1),
            self.renderer.stats.triangles_drawn,
            self.renderer.stats.render_scale_pct
        );
        let ts = core::str::from_utf8(tw.as_bytes()).unwrap_or("Z3D v2");
        let tsw = font_ui_15().measure_str(ts) + 16;
        comp.fill_rounded_rect(x + vw - tsw - 8, vy + vh - 26, tsw, 20, 0x070D1A, 195);
        comp.stroke_rect_alpha(x + vw - tsw - 8, vy + vh - 26, tsw, 20, 0x4C8BF5, 140);
        comp.draw_ui(x + vw - tsw, vy + vh - 25, ts, 0x93C5FD);

        let hint = "WASD: Drive | E: Car | Space: Nitro | C/Q/B";
        let hint_w = font_ui_15().measure_str(hint) + 14;
        comp.fill_rounded_rect(x + 8, vy + vh - 26, hint_w, 20, 0x070D1A, 195);
        comp.draw_ui(x + 15, vy + vh - 25, hint, 0xCBD5E1);

        // Floating Event Banner
        if self.banner_ticks > 0 && !self.busted {
            let bw = font_ui_15().measure_str(self.banner_msg) + 24;
            let bx = x + (vw - bw) / 2;
            comp.fill_rounded_rect(bx, vy + 10, bw, 26, 0x0B1528, 220);
            comp.stroke_rect_alpha(bx, vy + 10, bw, 26, 0xF59E0B, 190);
            comp.draw_ui(bx + 12, vy + 14, self.banner_msg, 0xFDE68A);
        }

        // Busted Overlay
        if self.busted {
            let cw = 290;
            let ch = 122;
            let bx = x + (vw - cw) / 2;
            let by = vy + (vh - ch) / 2;
            comp.draw_glass_panel(bx, by, cw, ch, 0x450A0A, 220, true, 0xEF4444);
            let f28 = font_ui_28();
            let t = "BUSTED!";
            comp.draw_heading(bx + (cw - f28.measure_str(t)) / 2, by + 18, t, 0xFCA5A5);
            let mut sb = [0u8; 48];
            let mut sw = BufWriter::new(&mut sb);
            let _ = write!(sw, "Final Cash: ${}  |  Press R to retry", self.cash);
            let ss = core::str::from_utf8(sw.as_bytes()).unwrap_or("");
            comp.draw_ui(bx + (cw - font_ui_15().measure_str(ss)) / 2, by + 72, ss, 0xF8FAFC);
        }
    }
}
