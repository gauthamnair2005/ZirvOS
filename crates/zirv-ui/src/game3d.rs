//! **Neon Velocity 3D** — Real-Time 3D Highway Racer & Stunt Game powered by **Zirv3D**.
//!
//! Renders an endless 3D twilight neon skyline using Zirv3D's Z-buffered rasterizer:
//! - Multi-part 3D sports car with nitro thrusters, headlights, taillights & ground shadow
//! - 3D towering neon skyscrapers, glowing overhead highway arches & dashed 3D expressway
//! - 3D oncoming traffic, spinning 3D energy crystals, and 3D stunt launch ramps
//! - 3 live 3D camera views (`C`: Chase / Hood / Skyline) with dynamic corner banking & boost FOV

use core::fmt::Write;
use zirv_3d::mesh::{
    draw_building_3d, draw_car_3d, draw_crystal_3d, draw_highway_arch_3d, draw_mountain_range_3d,
    draw_ramp_3d,
};
use zirv_3d::{Camera, LightRig, Material, QualityPreset, TexId, Vec3, Zirv3D};
use zirv_flux::{font_ui_15, font_ui_28, FluxCompositor};
use zirv_shell::{sys, BufWriter};
use zirvos_abi::{KeyCode, KeyEvent};

const ROAD_HALF_W: f32 = 8.4;
const LANE_X: [f32; 3] = [-4.8, 0.0, 4.8];
const NUM_TRAFFIC: usize = 5;
const NUM_CRYSTALS: usize = 5;
const NUM_RAMPS: usize = 2;

#[inline]
fn next_rng(state: &mut u32) -> u32 {
    let mut x = *state;
    if x == 0 {
        x = 0x3D51_90AF;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

#[derive(Clone, Copy)]
struct TrafficCar3D {
    lane: usize,
    x: f32,
    z: f32, // relative to player (`negative` = ahead of player)
    speed: f32,
    color: u32,
    neon: u32,
}

#[derive(Clone, Copy)]
struct Crystal3D {
    x: f32,
    z: f32,
    color: u32,
    active: bool,
}

#[derive(Clone, Copy)]
struct Ramp3D {
    x: f32,
    z: f32,
}

#[derive(Clone, Copy)]
struct Particle3D {
    pos: Vec3,
    vel: Vec3,
    color: u32,
    radius: f32,
    life: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CameraMode3D {
    Chase = 0,
    Hood = 1,
    Skyline = 2,
}

impl CameraMode3D {
    fn label(self) -> &'static str {
        match self {
            Self::Chase => "Chase",
            Self::Hood => "Hood",
            Self::Skyline => "Skyline",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Chase => Self::Hood,
            Self::Hood => Self::Skyline,
            Self::Skyline => Self::Chase,
        }
    }
}

pub struct NeonVelocity3D {
    renderer: Zirv3D,
    target_lane: usize, // 0 = Left (-4.8), 1 = Center (0.0), 2 = Right (+4.8)
    lane_cd: u8,        // short anti-bounce cooldown so 1 tap = 1 clean lane shift
    player_x: f32,
    player_vx: f32,
    player_y: f32,
    player_vy: f32,
    boost_ticks: u8,
    brake_ticks: u8,
    speed: f32,       // comfortable world units / sec (15..44)
    world_dist: f32,  // scrolling distance
    nitro: f32,       // 0..100
    shields: i32,     // 0..3
    invuln_ticks: u16,
    score: u32,
    best_score: u32,
    combo: u8,
    combo_ticks: u16,
    cam_mode: CameraMode3D,
    tick: u32,
    game_over: bool,
    rng: u32,
    banner_ticks: u16,
    banner_msg: &'static str,
    fps_window_ns: u64,
    fps_frames: u32,
    live_fps: u32,
    traffic: [TrafficCar3D; NUM_TRAFFIC],
    crystals: [Crystal3D; NUM_CRYSTALS],
    ramps: [Ramp3D; NUM_RAMPS],
    particles: [Particle3D; 16],
}

impl NeonVelocity3D {
    pub const fn new() -> Self {
        Self {
            renderer: Zirv3D::new(),
            target_lane: 1,
            lane_cd: 0,
            player_x: 0.0,
            player_vx: 0.0,
            player_y: 0.0,
            player_vy: 0.0,
            boost_ticks: 0,
            brake_ticks: 0,
            speed: 24.0,
            world_dist: 0.0,
            nitro: 80.0,
            shields: 3,
            invuln_ticks: 0,
            score: 0,
            best_score: 0,
            combo: 1,
            combo_ticks: 0,
            cam_mode: CameraMode3D::Chase,
            tick: 0,
            game_over: false,
            rng: 0x3D90_7711,
            banner_ticks: 0,
            banner_msg: "",
            fps_window_ns: 0,
            fps_frames: 0,
            live_fps: 0,
            traffic: [TrafficCar3D {
                lane: 1,
                x: 0.0,
                z: -60.0,
                speed: 12.0,
                color: 0xFACC15,
                neon: 0x38BDF8,
            }; NUM_TRAFFIC],
            crystals: [Crystal3D {
                x: 0.0,
                z: -40.0,
                color: 0xFACC15,
                active: true,
            }; NUM_CRYSTALS],
            ramps: [Ramp3D { x: 0.0, z: -80.0 }; NUM_RAMPS],
            particles: [Particle3D {
                pos: Vec3::ZERO,
                vel: Vec3::ZERO,
                color: 0x38BDF8,
                radius: 0.4,
                life: 0,
            }; 16],
        }
    }

    fn emit_particles(&mut self, origin: Vec3, color: u32, count: usize) {
        let mut spawned = 0;
        for p in &mut self.particles {
            if p.life == 0 {
                let r = next_rng(&mut self.rng);
                let vx = (((r & 31) as f32) - 15.5) * 0.25;
                let vy = 1.5 + (((r >> 5) & 15) as f32) * 0.35;
                let vz = (((r >> 9) & 31) as f32) * 0.35;
                p.pos = origin;
                p.vel = Vec3::new(vx, vy, vz);
                p.color = color;
                p.radius = 0.48;
                p.life = 14 + ((r >> 15) % 8) as u8;
                spawned += 1;
                if spawned >= count {
                    break;
                }
            }
        }
    }

    pub fn reset(&mut self) {
        self.target_lane = 1;
        self.lane_cd = 0;
        self.player_x = LANE_X[1];
        self.player_vx = 0.0;
        self.player_y = 0.0;
        self.player_vy = 0.0;
        self.boost_ticks = 0;
        self.brake_ticks = 0;
        self.speed = 24.0;
        self.world_dist = 0.0;
        self.nitro = 80.0;
        self.shields = 3;
        self.invuln_ticks = 0;
        self.score = 0;
        self.combo = 1;
        self.combo_ticks = 0;
        self.tick = 0;
        self.game_over = false;
        self.banner_ticks = 85;
        self.banner_msg = "A/D or Arrows: Switch Lane | Space: Nitro | C: Cam";

        let colors = [
            (0xFACC15, 0xF59E0B), // Cyber Taxi
            (0xA855F7, 0xEC4899), // Neon Muscle
            (0x10B981, 0x34D399), // Emerald GT
            (0x3B82F6, 0x38BDF8), // Interceptor
            (0xF97316, 0xFDE047), // Solar Coupe
        ];
        for i in 0..NUM_TRAFFIC {
            let lane = (i * 2) % 3;
            self.traffic[i] = TrafficCar3D {
                lane,
                x: LANE_X[lane],
                z: -56.0 - (i as f32) * 34.0,
                speed: 10.0 + ((i % 3) as f32) * 2.5,
                color: colors[i % colors.len()].0,
                neon: colors[i % colors.len()].1,
            };
        }

        for i in 0..NUM_CRYSTALS {
            let lane = (i + 1) % 3;
            self.crystals[i] = Crystal3D {
                x: LANE_X[lane],
                z: -34.0 - (i as f32) * 28.0,
                color: if i % 2 == 0 { 0xFACC15 } else { 0x38BDF8 },
                active: true,
            };
        }

        self.ramps[0] = Ramp3D { x: LANE_X[1], z: -64.0 };
        self.ramps[1] = Ramp3D { x: LANE_X[0], z: -132.0 };
        for p in &mut self.particles {
            p.life = 0;
        }
    }

    #[inline]
    fn shift_lane(&mut self, delta: i32) {
        if self.lane_cd > 0 {
            return;
        }
        let next = ((self.target_lane as i32) + delta).clamp(0, 2) as usize;
        if next != self.target_lane {
            self.target_lane = next;
            self.lane_cd = 4;
        }
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if ev.code == KeyCode::Char && (ev.ascii == b'r' || ev.ascii == b'R') {
            self.reset();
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
        if ev.code == KeyCode::Char && (ev.ascii == b'c' || ev.ascii == b'C') {
            self.cam_mode = self.cam_mode.next();
            self.banner_msg = match self.cam_mode {
                CameraMode3D::Chase => "Camera: Dynamic 3D Chase",
                CameraMode3D::Hood => "Camera: First-Person Hood",
                CameraMode3D::Skyline => "Camera: Panoramic Skyline",
            };
            self.banner_ticks = 45;
            return true;
        }
        if self.game_over {
            if ev.code == KeyCode::Enter || (ev.code == KeyCode::Char && ev.ascii == b' ') {
                self.reset();
                return true;
            }
            return false;
        }

        match ev.code {
            KeyCode::Left => {
                self.shift_lane(-1);
                true
            }
            KeyCode::Right => {
                self.shift_lane(1);
                true
            }
            KeyCode::Up => {
                self.boost_ticks = 16;
                true
            }
            KeyCode::Down => {
                self.brake_ticks = 12;
                true
            }
            KeyCode::Char => match ev.ascii {
                b'a' | b'A' => {
                    self.shift_lane(-1);
                    true
                }
                b'd' | b'D' => {
                    self.shift_lane(1);
                    true
                }
                b'w' | b'W' | b' ' => {
                    self.boost_ticks = 18;
                    true
                }
                b's' | b'S' => {
                    self.brake_ticks = 12;
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// Optional intuitive 3-lane mouse selection (Left / Center / Right third snaps cleanly to lane center).
    pub fn steer_with_mouse(&mut self, rel_x: i32, vw: i32) {
        if self.game_over || vw <= 60 || self.lane_cd > 0 {
            return;
        }
        let third = vw / 3;
        self.target_lane = if rel_x < third {
            0
        } else if rel_x < third * 2 {
            1
        } else {
            2
        };
    }

    pub fn step(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        if self.lane_cd > 0 {
            self.lane_cd -= 1;
        }
        if self.banner_ticks > 0 {
            self.banner_ticks -= 1;
        }
        if self.invuln_ticks > 0 {
            self.invuln_ticks -= 1;
        }
        if self.combo_ticks > 0 {
            self.combo_ticks -= 1;
            if self.combo_ticks == 0 {
                self.combo = 1;
            }
        }
        if self.game_over {
            return;
        }

        let dt = 0.024f32; // Smooth, easy-to-control timestep

        // 1. Crisp Arcade Lane-Snapping: glides smoothly straight to the exact center of `target_lane`!
        let target_x = LANE_X[self.target_lane];
        let diff = target_x - self.player_x;
        if diff.abs() < 0.04 {
            self.player_x = target_x;
            self.player_vx *= 0.5;
        } else {
            let step_x = diff * 0.28;
            self.player_x += step_x;
            self.player_vx = (diff * 1.15).clamp(-4.2, 4.2);
        }

        // 2. Comfortable Cruising Speed & Controllable Nitro Boost
        let boosting = self.boost_ticks > 0 && self.nitro > 2.0;
        if self.boost_ticks > 0 {
            self.boost_ticks -= 1;
        }
        let target_speed = if boosting {
            self.nitro = (self.nitro - 1.35).max(0.0);
            42.0
        } else if self.brake_ticks > 0 {
            self.brake_ticks -= 1;
            self.nitro = (self.nitro + 0.40).min(100.0);
            15.0
        } else {
            self.nitro = (self.nitro + 0.30).min(100.0);
            24.0 + ((self.score / 2500).min(8) as f32)
        };
        self.speed += (target_speed - self.speed) * 0.12;

        let dz = self.speed * dt;
        self.world_dist += dz;
        self.score = self.score.saturating_add(if boosting { 3 } else { 1 });
        if self.score > self.best_score {
            self.best_score = self.score;
        }

        // 3. Airborne Jump Arc Physics & 3D Particle Updates
        for p in &mut self.particles {
            if p.life > 0 {
                p.pos = p.pos.add(p.vel.scale(dt));
                p.vel.y -= 9.5 * dt;
                p.life -= 1;
            }
        }
        if boosting && self.tick % 2 == 0 {
            self.emit_particles(Vec3::new(self.player_x, self.player_y + 0.42, 2.2), 0x38BDF8, 1);
        }

        if self.player_y > 0.0 || self.player_vy > 0.0 {
            self.player_y += self.player_vy * dt;
            self.player_vy -= 22.0 * dt;
            if self.player_y <= 0.0 {
                self.player_y = 0.0;
                self.player_vy = 0.0;
                self.emit_particles(Vec3::new(self.player_x, 0.25, 0.0), 0xFACC15, 5);
            }
        }

        // 4. Advance & check 3D Stunt Ramps
        let mut ramp_launched = false;
        for ramp in &mut self.ramps {
            ramp.z += dz;
            if self.player_y < 0.4
                && ramp.z > -3.5
                && ramp.z < 2.5
                && (self.player_x - ramp.x).abs() < 2.2
            {
                self.player_vy = 10.6;
                self.player_y = 0.35;
                self.score = self.score.saturating_add(400);
                self.nitro = (self.nitro + 22.0).min(100.0);
                self.banner_msg = "+400 AIR STUNT LAUNCH!";
                self.banner_ticks = 50;
                ramp_launched = true;
            }
            if ramp.z > 14.0 {
                let r = next_rng(&mut self.rng);
                ramp.z = -124.0 - ((r % 36) as f32);
                ramp.x = LANE_X[(r as usize / 5) % 3];
            }
        }
        if ramp_launched {
            self.emit_particles(Vec3::new(self.player_x, 0.6, 0.0), 0xFDE047, 6);
        }

        // 5. Advance & check 3D Spinning Energy Crystals
        let mut crystal_burst: Option<(Vec3, u32)> = None;
        for c in &mut self.crystals {
            c.z += dz;
            if c.active
                && c.z > -2.4
                && c.z < 2.4
                && (self.player_x - c.x).abs() < 2.1
                && self.player_y < 3.6
            {
                c.active = false;
                crystal_burst = Some((Vec3::new(c.x, 1.3, 0.0), c.color));
                self.combo = (self.combo + 1).min(5);
                self.combo_ticks = 110;
                let pts = 250 * (self.combo as u32);
                self.score = self.score.saturating_add(pts);
                if self.score > self.best_score {
                    self.best_score = self.score;
                }
                self.nitro = (self.nitro + 26.0).min(100.0);
                self.banner_msg = if self.combo >= 3 {
                    "HYPER COMBO! +NITRO!"
                } else {
                    "Energy Crystal Collected! +Nitro"
                };
                self.banner_ticks = 40;
            }
            if c.z > 12.0 {
                let r = next_rng(&mut self.rng);
                c.z = -118.0 - ((r % 28) as f32);
                c.x = LANE_X[(r as usize) % 3];
                c.color = if (r & 1) == 0 { 0xFACC15 } else { 0x38BDF8 };
                c.active = true;
            }
        }
        if let Some((pos, col)) = crystal_burst {
            self.emit_particles(pos, col, 6);
        }

        // 6. Advance & collide 3D Traffic Vehicles
        for i in 0..NUM_TRAFFIC {
            let rel_dz = (self.speed - self.traffic[i].speed) * dt;
            self.traffic[i].z += rel_dz;

            // Jump right over traffic when airborne (`player_y >= 1.55`)!
            if self.invuln_ticks == 0
                && self.player_y < 1.55
                && self.traffic[i].z > -3.6
                && self.traffic[i].z < 3.5
                && (self.player_x - self.traffic[i].x).abs() < 1.92
            {
                self.shields -= 1;
                self.invuln_ticks = 45;
                self.speed = (self.speed * 0.60).max(15.0);
                self.combo = 1;
                // Push traffic car ahead cleanly so it doesn't double-hit
                self.traffic[i].z = -125.0;
                if self.shields <= 0 {
                    self.shields = 0;
                    self.game_over = true;
                    self.banner_msg = "CRASHED! Press R or Space to Race Again";
                    self.banner_ticks = 200;
                } else {
                    self.banner_msg = "SHIELD HIT! Watch Oncoming Traffic!";
                    self.banner_ticks = 50;
                }
            }

            if self.traffic[i].z > 14.0 {
                let r = next_rng(&mut self.rng);
                let lane = (r as usize) % 3;
                self.traffic[i].lane = lane;
                self.traffic[i].x = LANE_X[lane];
                self.traffic[i].z = -132.0 - ((r % 42) as f32);
                self.traffic[i].speed = 9.0 + ((r % 8) as f32);
            }
        }
    }

    pub fn render(&mut self, comp: &mut FluxCompositor, x: i32, y: i32, w: i32, h: i32) {
        let vw = w;
        let vh = (h - 30).max(160);
        let vy = y + 30;
        let boosting = self.boost_ticks > 0 && self.nitro > 2.0;

        // 1. Configure Dynamic 3D Camera (with corner banking roll & nitro FOV warp)
        let bank_roll = (-self.player_vx * 0.022).clamp(-0.14, 0.14);
        let fov = if boosting { 1.18 } else { 1.00 };
        let camera = match self.cam_mode {
            CameraMode3D::Chase => Camera {
                pos: Vec3::new(self.player_x * 0.72, 2.85 + self.player_y * 0.55, 6.8),
                target: Vec3::new(self.player_x * 0.45, 1.15 + self.player_y * 0.35, -24.0),
                up: Vec3::UP,
                fov_y: fov,
                near: 0.45,
                far: 155.0,
                roll: bank_roll,
            },
            CameraMode3D::Hood => Camera {
                pos: Vec3::new(self.player_x, 1.48 + self.player_y, -1.3),
                target: Vec3::new(self.player_x * 0.85, 1.25 + self.player_y * 0.7, -36.0),
                up: Vec3::UP,
                fov_y: fov + 0.10,
                near: 0.35,
                far: 155.0,
                roll: bank_roll * 1.2,
            },
            CameraMode3D::Skyline => Camera {
                pos: Vec3::new(self.player_x * 0.48, 8.8 + self.player_y * 0.4, 15.0),
                target: Vec3::new(self.player_x * 0.30, 1.0, -28.0),
                up: Vec3::UP,
                fov_y: 0.96,
                near: 0.6,
                far: 165.0,
                roll: bank_roll * 0.5,
            },
        };

        let mut lights = LightRig::synth_sunset();
        // Dynamic 3D Point Lights: Player Headlights, Nitro Thruster Glow, Crystals & Nearby Traffic
        lights.push_point_light(
            Vec3::new(self.player_x, self.player_y + 1.1, -6.5),
            0xFEF08A,
            20.0,
            1.45,
        );
        if boosting {
            lights.push_point_light(
                Vec3::new(self.player_x, self.player_y + 0.9, 2.4),
                0x38BDF8,
                16.0,
                1.75,
            );
        }
        let mut crystal_lights = 0;
        for c in &self.crystals {
            if c.active && c.z < 4.0 && c.z > -48.0 && crystal_lights < 2 {
                lights.push_point_light(Vec3::new(c.x, 1.5, c.z), c.color, 13.0, 1.15);
                crystal_lights += 1;
            }
        }
        for tc in &self.traffic {
            if tc.z < 4.0 && tc.z > -44.0 {
                lights.push_point_light(Vec3::new(tc.x, 1.0, tc.z + 2.2), 0xEF4444, 11.0, 0.85);
                break;
            }
        }

        if self.renderer.begin_frame(comp, x, vy, vw, vh, camera, lights) {
            // 2. Procedural 3D Twilight Sky Dome, Stars, Synth Sun & Distant 3D Mountain Range
            let horizon_shift = match self.cam_mode {
                CameraMode3D::Skyline => -22,
                CameraMode3D::Hood => 6,
                CameraMode3D::Chase => (-self.player_y * 3.0) as i32,
            };
            self.renderer
                .draw_sky_and_sun(horizon_shift, -self.player_x * 5.0, self.tick);
            draw_mountain_range_3d(&mut self.renderer, -138.0);

            // 3. Render 3D Multi-Lane Neon Expressway with PBR Wet Asphalt (near) & Gouraud fog (far)
            let seg_len = 16.0f32;
            let scroll = self.world_dist % seg_len;
            let stripe_mat = Material::neon(0xFACC15);

            for s in 0..9 {
                let z_far = -((s as f32) * seg_len) + scroll - seg_len;
                let z_near = z_far + seg_len;
                let alt = (s + (self.world_dist / seg_len) as i32) % 2 == 0;
                let road_col = if alt { 0x151D33 } else { 0x1B2540 };
                let curb_col = if alt { 0xEC4899 } else { 0xF472B6 };

                if s < 4 {
                    // Near/mid wet PBR textured asphalt catching headlights & dynamic point lights!
                    let pbr_road = Material::pbr(
                        if alt { 0x33415C } else { 0x3C4B68 },
                        52,
                        78,
                        TexId::Asphalt,
                    );
                    self.renderer.draw_quad_textured(
                        Vec3::new(-ROAD_HALF_W, 0.0, z_near),
                        Vec3::new(ROAD_HALF_W, 0.0, z_near),
                        Vec3::new(ROAD_HALF_W, 0.0, z_far),
                        Vec3::new(-ROAD_HALF_W, 0.0, z_far),
                        pbr_road,
                        TexId::Asphalt,
                        2.0,
                        2.0,
                        true,
                    );
                } else {
                    // Distant Gouraud road surface quad melting smoothly into horizon fog
                    self.renderer.draw_quad_gouraud(
                        Vec3::new(-ROAD_HALF_W, 0.0, z_near), road_col,
                        Vec3::new(ROAD_HALF_W, 0.0, z_near), road_col,
                        Vec3::new(ROAD_HALF_W, 0.0, z_far), road_col,
                        Vec3::new(-ROAD_HALF_W, 0.0, z_far), road_col,
                        true,
                    );
                }

                // Subtle neon cyber ground grid lines stretching outward from the highway
                self.renderer.draw_line_3d(
                    Vec3::new(-ROAD_HALF_W - 22.0, 0.03, z_near),
                    Vec3::new(-ROAD_HALF_W, 0.03, z_near),
                    0x4C1D95,
                );
                self.renderer.draw_line_3d(
                    Vec3::new(ROAD_HALF_W, 0.03, z_near),
                    Vec3::new(ROAD_HALF_W + 22.0, 0.03, z_near),
                    0x4C1D95,
                );

                // Glowing edge neon strips along left & right curb
                for &edge_x in &[-ROAD_HALF_W, ROAD_HALF_W] {
                    self.renderer.draw_quad_gouraud(
                        Vec3::new(edge_x - 0.28, 0.05, z_near), curb_col,
                        Vec3::new(edge_x + 0.28, 0.05, z_near), curb_col,
                        Vec3::new(edge_x + 0.28, 0.05, z_far), curb_col,
                        Vec3::new(edge_x - 0.28, 0.05, z_far), curb_col,
                        true,
                    );
                }

                // Dashed lane dividers between the 3 lanes (`x = -2.4` and `x = +2.4`)
                let dz_dash0 = z_near - 3.5;
                let dz_dash1 = z_far + 4.5;
                if dz_dash0 > dz_dash1 {
                    for &lx in &[-2.4f32, 2.4f32] {
                        self.renderer.draw_quad(
                            Vec3::new(lx - 0.14, 0.04, dz_dash0),
                            Vec3::new(lx + 0.14, 0.04, dz_dash0),
                            Vec3::new(lx + 0.14, 0.04, dz_dash1),
                            Vec3::new(lx - 0.14, 0.04, dz_dash1),
                            stripe_mat,
                            true,
                        );
                    }
                }
            }

            // 4. Render Illuminated 3D Neon Skyscrapers on Both Sides of Highway
            let b_step = 24.0f32;
            let b_base = (self.world_dist / b_step) as i32;
            let b_off = self.world_dist % b_step;
            let palettes = [
                (0x1E1B4B, 0x312E81, 0x38BDF8), // Electric Cyan Tower
                (0x3B0764, 0x581C87, 0xEC4899), // Magenta Synth Tower
                (0x0F2942, 0x1E3A5F, 0x2DD4BF), // Teal Spire
                (0x2E1A47, 0x4C1D95, 0xF59E0B), // Amber Plaza
            ];

            for i in 0..6 {
                let idx = b_base + i;
                let bz = -((i as f32) * b_step) + b_off - 12.0;
                if bz > 14.0 || bz < -144.0 {
                    continue;
                }
                let uidx = idx.unsigned_abs();
                let p_left = palettes[(uidx as usize) % palettes.len()];
                let p_right = palettes[((uidx as usize) + 2) % palettes.len()];
                let h_left = 14.0 + ((idx.wrapping_mul(7).unsigned_abs() % 18) as f32);
                let h_right = 13.0 + ((idx.wrapping_mul(11).unsigned_abs() % 20) as f32);

                draw_building_3d(
                    &mut self.renderer,
                    -(ROAD_HALF_W + 7.2),
                    bz,
                    4.8,
                    h_left,
                    6.8,
                    p_left.0,
                    p_left.1,
                    p_left.2,
                    uidx.wrapping_mul(17),
                );
                draw_building_3d(
                    &mut self.renderer,
                    ROAD_HALF_W + 7.2,
                    bz,
                    4.8,
                    h_right,
                    6.8,
                    p_right.0,
                    p_right.1,
                    p_right.2,
                    uidx.wrapping_mul(31) ^ 0xA5,
                );

                // Every 2nd block, add a dramatic glowing 3D overhead highway arch!
                if idx % 2 == 0 {
                    draw_highway_arch_3d(
                        &mut self.renderer,
                        bz + 4.0,
                        ROAD_HALF_W + 0.4,
                        9.2,
                        0x1E293B,
                        if (idx & 2) == 0 { 0x38BDF8 } else { 0xEC4899 },
                    );
                }
            }

            // 5. Render 3D Stunt Launch Ramps
            for ramp in &self.ramps {
                if ramp.z < 10.0 && ramp.z > -140.0 {
                    draw_ramp_3d(&mut self.renderer, ramp.x, ramp.z, 2.0, 9.5, 2.1);
                }
            }

            // 6. Render Spinning 3D Energy Crystals
            let spin = (self.tick as f32) * 0.12;
            for c in &self.crystals {
                if c.active && c.z < 10.0 && c.z > -140.0 {
                    let bob = 1.35 + zirv_3d::sin_f32(spin + c.z * 0.1) * 0.28;
                    draw_crystal_3d(
                        &mut self.renderer,
                        Vec3::new(c.x, bob, c.z),
                        0.72,
                        spin,
                        c.color,
                    );
                }
            }

            // 7. Render 3D Traffic Vehicles
            for tc in &self.traffic {
                if tc.z < 10.0 && tc.z > -142.0 {
                    draw_car_3d(
                        &mut self.renderer,
                        Vec3::new(tc.x, 0.0, tc.z),
                        0.0,
                        0.0,
                        tc.color,
                        tc.neon,
                        false,
                        false,
                    );
                }
            }

            // 8. Render Player's 3D Cyber Sports Car (visible in Chase & Skyline cameras!)
            if self.cam_mode != CameraMode3D::Hood {
                let blink_hide = self.invuln_ticks > 0 && (self.tick / 3) % 2 == 0;
                if !blink_hide {
                    let yaw = (-self.player_vx * 0.055).clamp(-0.28, 0.28);
                    let pitch = (self.player_vy * 0.025).clamp(-0.22, 0.26);
                    draw_car_3d(
                        &mut self.renderer,
                        Vec3::new(self.player_x, self.player_y, 0.0),
                        yaw,
                        pitch,
                        0xEF4444,
                        0x38BDF8,
                        true,
                        boosting,
                    );
                }
            }

            // 9. Render 3D Luminous Particles (nitro sparks, pickup bursts, landing dust)
            for p in &self.particles {
                if p.life > 0 {
                    let a = ((p.life as u32) * 14).min(220);
                    self.renderer.draw_billboard_glow(p.pos, p.radius, p.color, a);
                }
            }

            // 10. Nitro 3D Speed Lines rushing past camera
            if boosting {
                for i in 0..6u32 {
                    let side = if (i & 1) == 0 { -1.0f32 } else { 1.0f32 };
                    let lx = self.player_x + side * (2.6 + ((i % 3) as f32) * 1.4);
                    let ly = 1.4 + ((i % 3) as f32) * 1.1;
                    let lz = -(((self.tick * 7 + i * 19) % 36) as f32) - 4.0;
                    self.renderer.draw_line_3d(
                        Vec3::new(lx, ly, lz),
                        Vec3::new(lx, ly, lz + 4.5),
                        0x7DD3FC,
                    );
                }
            }

            // 11. Fused AAA Post-FX (Selective HDR Bloom + ACES + ZirvUpscale CAS + Auto-DRS)
            self.renderer.end_frame();
        }

        // 10. Crisp Top Translucent HUD + Lane Indicator + Nitro Gauge + Shield Indicators
        comp.fill_rounded_rect(x, y, w, 26, 0x0B1528, 238);
        let kmh = (self.speed * 5.2) as u32;
        let mut hbuf = [0u8; 112];
        let mut hw = BufWriter::new(&mut hbuf);
        let lane_tag = match self.target_lane {
            0 => "[L] .  .",
            1 => " . [C] .",
            _ => " .  . [R]",
        };
        let _ = write!(
            hw,
            "{:>3} km/h | Score: {:<5} | x{} | Lane {} | {}",
            kmh,
            self.score,
            self.combo,
            lane_tag,
            self.cam_mode.label()
        );
        comp.draw_ui(
            x + 10,
            y + 4,
            core::str::from_utf8(hw.as_bytes()).unwrap_or(""),
            0xF8FAFC,
        );

        // Nitro bar + 3 Shield pips on right of top HUD
        let nx = x + w - 196;
        comp.draw_ui(nx - 42, y + 4, "Nitro:", 0x38BDF8);
        comp.fill_rounded_rect(nx, y + 7, 78, 12, 0x1E293B, 255);
        let nw = (((self.nitro as i32) * 76) / 100).clamp(0, 76);
        if nw > 0 {
            comp.fill_rounded_rect(nx + 1, y + 8, nw, 10, if boosting { 0x7DD3FC } else { 0x0EA5E9 }, 255);
        }
        for s in 0..3 {
            let col = if s < self.shields { 0x10B981 } else { 0x334155 };
            comp.fill_rounded_rect(x + w - 66 + s * 19, y + 6, 14, 14, col, 255);
        }

        // Live FPS measurement via kernel monotonic clock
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

        // Subtle Zirv3D v2.0 engine & hardware telemetry badge (bottom-right)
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
        comp.stroke_rect_alpha(x + vw - tsw - 8, vy + vh - 26, tsw, 20, 0x38BDF8, 140);
        comp.draw_ui(x + vw - tsw, vy + vh - 25, ts, 0x7DD3FC);

        // Controls hint (bottom-left — crisp separation from telemetry pill)
        let hint = "A/D: Steer | Space: Nitro | C: Cam | Q/B";
        let hint_w = font_ui_15().measure_str(hint) + 14;
        comp.fill_rounded_rect(x + 8, vy + vh - 26, hint_w, 20, 0x070D1A, 195);
        comp.draw_ui(x + 15, vy + vh - 25, hint, 0xCBD5E1);

        // Floating Event Banner
        if self.banner_ticks > 0 && !self.game_over {
            let bw = font_ui_15().measure_str(self.banner_msg) + 24;
            let bx = x + (vw - bw) / 2;
            comp.fill_rounded_rect(bx, vy + 10, bw, 26, 0x0B1528, 215);
            comp.stroke_rect_alpha(bx, vy + 10, bw, 26, 0x38BDF8, 200);
            comp.draw_ui(bx + 12, vy + 14, self.banner_msg, 0xE0F2FE);
        }

        // Crash / Game Over Overlay
        if self.game_over {
            let cw = 300;
            let ch = 122;
            let bx = x + (vw - cw) / 2;
            let by = vy + (vh - ch) / 2;
            comp.draw_glass_panel(bx, by, cw, ch, 0x1E1B4B, 225, true, 0xEC4899);
            let f28 = font_ui_28();
            let title = "RACE OVER";
            let tw = f28.measure_str(title);
            comp.draw_heading(bx + (cw - tw) / 2, by + 18, title, 0xF9A8D4);
            let mut sb = [0u8; 64];
            let mut sw = BufWriter::new(&mut sb);
            let _ = write!(sw, "Score: {}  |  Best: {}  |  R: Retry", self.score, self.best_score);
            let ss = core::str::from_utf8(sw.as_bytes()).unwrap_or("");
            let w15 = font_ui_15().measure_str(ss);
            comp.draw_ui(bx + (cw - w15) / 2, by + 72, ss, 0xF8FAFC);
        }
    }
}
