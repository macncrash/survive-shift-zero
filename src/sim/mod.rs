//! Game simulation: player, interactions, game flow and presentation snapshots.
//!
//! `GameSim::step` advances the world; `build_render_frame` and `build_hud_snapshot` describe
//! it to the renderer and the web HUD. The floor lives in `world`, power and machines in
//! `factory`, bots plus the wave director in `enemies`, facility events in `hazards`, and the
//! Escape Protocol campaign in `mission`.

mod enemies;
mod factory;
mod hazards;
mod mission;
#[cfg(test)]
mod mission_tests;
mod parts;
#[cfg(test)]
mod threat_tests;
mod world;

use crate::types::*;
use anyhow::{ensure, Context, Result};
use enemies::{flat_distance, Director, Enemy, Navigation, MAX_SHIFTS};
use factory::{conveyor_cargo_pose, conveyor_progress, PowerGrid, MAX_FUEL, TURRET_MIN_CHARGE};
use glam::{Vec2, Vec3};
use hazards::{Hazards, Surge};
use mission::{Mission, BEACON_HOLD, RESTART_FUEL, STAGES};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use world::{ray_aabb, Entity, World};

const EYE_HEIGHT: f32 = 1.72;
const PLAYER_HEIGHT: f32 = 1.8;
pub(crate) const PLAYER_RADIUS: f32 = 0.38;
const PLAYER_MAX_HP: f32 = 100.0;
const PLAYER_MAX_STAMINA: f32 = 100.0;
const WALK_SPEED: f32 = 4.6;
const SPRINT_SPEED: f32 = 7.2;
const JUMP_SPEED: f32 = 5.4;
const GRAVITY: f32 = 15.0;
/// Radians per pixel of mouse travel.
const LOOK_SENSITIVITY: f32 = 0.0022;
/// Radians per second at full deflection of the look stick.
const STICK_YAW_RATE: f32 = 3.8;
const STICK_PITCH_RATE: f32 = 2.6;
/// Aim magnetism: the stick turns this much slower while the crosshair is over a bot or
/// something usable, out to the given distance.
const AIM_ASSIST_RATE: f32 = 0.58;
const AIM_ASSIST_RANGE: f32 = 16.0;
/// Rumble from events in the world is full up to the near distance and gone at the far one.
const RUMBLE_NEAR: f32 = 3.0;
const RUMBLE_FAR: f32 = 18.0;
const MAX_PITCH: f32 = 1.5;

const REACH: f32 = 3.4;
const SCAN_RANGE: f32 = 30.0;
const SLEDGE_DAMAGE: f32 = 45.0;
const SLEDGE_PERIOD: f32 = 0.55;
/// A sledge click this long before the cooldown ends still lands as the next swing.
const SWING_BUFFER: f32 = 0.15;
const DRILL_DAMAGE: f32 = 14.0;
const DRILL_REPAIR: f32 = 18.0;
const DRILL_PERIOD: f32 = 0.16;
const SIREN_DURATION: f32 = 11.0;
const SIREN_COOLDOWN: f32 = 35.0;
const VENDING_COOLDOWN: f32 = 20.0;
const BATTERY_BEACON: f32 = 8.0;
/// How quickly feet find their grip on coolant, per second.
const SLICK_GRIP: f32 = 1.3;

const MAX_STEP: f32 = 0.25;
const SUBSTEP: f32 = 1.0 / 60.0;
const MAX_LIGHTS: usize = 24;
/// Bounds effect queues when nobody is consuming render frames.
const MAX_PENDING_EFFECTS: usize = 256;

/// Player input for one step. Key states and stick axes are held; `*_pressed`, mouse deltas
/// and `select_slot` are consumed (reset) by `GameSim::step`.
#[derive(Default, Debug, Clone)]
pub struct InputState {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub sprint: bool,
    pub jump: bool,
    /// Analog movement in -1..=1, right and forward. Adds to the movement keys.
    pub move_x: f32,
    pub move_z: f32,
    /// Look rate in -1..=1, right and up.
    pub look_x: f32,
    pub look_y: f32,
    /// The player is on a controller rather than the keyboard and mouse.
    pub controller_active: bool,
    pub mouse_dx: f32,
    pub mouse_dy: f32,
    pub primary_pressed: bool,
    pub secondary_pressed: bool,
    pub interact_pressed: bool,
    pub rotate_pressed: bool,
    pub flashlight_pressed: bool,
    pub medkit_pressed: bool,
    pub select_slot: Option<u8>,
}

impl InputState {
    fn consume_edges(&mut self) {
        *self = InputState {
            forward: self.forward,
            back: self.back,
            left: self.left,
            right: self.right,
            sprint: self.sprint,
            jump: self.jump,
            move_x: self.move_x,
            move_z: self.move_z,
            look_x: self.look_x,
            look_y: self.look_y,
            controller_active: self.controller_active,
            ..Default::default()
        };
    }
}

struct Player {
    /// Eye position.
    pos: Vec3,
    yaw: f32,
    pitch: f32,
    vel_y: f32,
    /// Horizontal velocity, carried over from step to step only on a slick floor.
    slide: Vec2,
    hp: f32,
    stamina: f32,
    /// Sprinting stays locked out until stamina recovers.
    winded: bool,
    flashlight_on: bool,
    flashlight_battery: f32,
    bob_phase: f32,
    speed_norm: f32,
    stride: f32,
}

impl Player {
    fn new() -> Self {
        Player {
            pos: Vec3::new(0.0, EYE_HEIGHT, 4.5),
            yaw: 0.0,
            pitch: 0.0,
            vel_y: 0.0,
            slide: Vec2::ZERO,
            hp: PLAYER_MAX_HP,
            stamina: PLAYER_MAX_STAMINA,
            winded: false,
            flashlight_on: true,
            flashlight_battery: 100.0,
            bob_phase: 0.0,
            speed_norm: 0.0,
            stride: 0.0,
        }
    }

    fn feet(&self) -> f32 {
        self.pos.y - EYE_HEIGHT
    }
}

/// View direction: yaw 0 faces -Z, positive yaw turns left, positive pitch looks up.
fn view_dir(yaw: f32, pitch: f32) -> Vec3 {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    Vec3::new(-sy * cp, sp, -cy * cp)
}

fn rumble_strength(event: SoundEvent) -> f32 {
    match event {
        SoundEvent::Explosion => 1.0,
        SoundEvent::PlayerHurt => 0.8,
        SoundEvent::MetalHit { heavy: true } => 0.55,
        SoundEvent::PipeBurst | SoundEvent::GridSurge => 0.6,
        SoundEvent::Build => 0.4,
        SoundEvent::ArcWeld => 0.35,
        SoundEvent::TurretZap => 0.3,
        SoundEvent::MetalHit { heavy: false } => 0.25,
        _ => 0.0,
    }
}

/// Tests always play the same run.
fn new_seed() -> u64 {
    if cfg!(test) {
        7
    } else {
        rand::random()
    }
}

/// What the centre of the screen is pointing at.
#[derive(Debug, Clone, Copy)]
struct Aim {
    id: u32,
    dist: f32,
    enemy: bool,
}

pub struct GameSim {
    manifest: SimReadyManifest,
    mode: GameMode,
    play_mode: PlayMode,
    settings: ControllerSettings,
    /// Progress through the campaign; `None` in an endless run.
    mission: Option<Mission>,
    /// Every random outcome of the run follows from this and the input.
    seed: u64,
    rng: StdRng,
    time: f32,
    world: World,
    player: Player,
    enemies: Vec<Enemy>,
    nav: Navigation,
    director: Director,
    power: PowerGrid,
    hazards: Hazards,
    /// EMP interference at the player, 0..=1.
    emp: f32,
    /// Seconds clear of interference left before the EMP alert may play again.
    emp_quiet: f32,
    resources: Resources,
    beacon: f32,
    stats: GameStats,
    active_slot: u8,
    build_rot: f32,
    aim: Option<Aim>,
    /// Holds a posed camera in place until the player moves.
    pose_hold: bool,
    action_cd: f32,
    /// Seconds left in which a click made during the sledge cooldown stays queued.
    queued_swing: f32,
    swing_timer: f32,
    swing_duration: f32,
    swing_is_drill: bool,
    siren_timer: f32,
    damage_flash: f32,
    heal_flash: f32,
    shake: f32,
    /// Strongest controller rumble (0..=1) since `take_rumble`.
    rumble: f32,
    toast_msg: Option<(ToastMsg, f32)>,
    sounds: Vec<SoundEvent>,
    particles: Vec<ParticleEvent>,
    beams: Vec<BeamEvent>,
}

impl GameSim {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(assets_dir: &std::path::Path) -> Result<Self> {
        let path = assets_dir.join("manifest.json");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading asset manifest {}", path.display()))?;
        Self::from_manifest_json(&text)
            .with_context(|| format!("loading asset manifest {}", path.display()))
    }

    /// Like `new`, set to the endless wave mode.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new_endless(assets_dir: &std::path::Path) -> Result<Self> {
        let mut sim = Self::new(assets_dir)?;
        sim.set_play_mode(PlayMode::Endless);
        Ok(sim)
    }

    pub fn from_manifest_json(json: &str) -> Result<Self> {
        let manifest: SimReadyManifest =
            serde_json::from_str(json).context("parsing asset manifest")?;
        for key in AssetKey::ALL {
            let meta = manifest
                .assets
                .get(&key)
                .with_context(|| format!("manifest is missing asset '{}'", key.as_str()))?;
            ensure!(
                meta.dimensions.iter().all(|d| d.is_finite() && *d > 0.0),
                "asset '{}' has invalid dimensions {:?}",
                key.as_str(),
                meta.dimensions
            );
        }
        Ok(Self::fresh(manifest, GameMode::Title, new_seed(), PlayMode::default()))
    }

    fn fresh(manifest: SimReadyManifest, mode: GameMode, seed: u64, play_mode: PlayMode) -> Self {
        let mut sim = GameSim {
            world: World::new(&manifest),
            manifest,
            mode,
            play_mode,
            settings: ControllerSettings::default(),
            mission: None,
            seed,
            rng: StdRng::seed_from_u64(seed),
            time: 0.0,
            player: Player::new(),
            enemies: Vec::new(),
            nav: Navigation::default(),
            director: Director::new(),
            power: PowerGrid::new(),
            hazards: Hazards::new(),
            emp: 0.0,
            emp_quiet: 0.0,
            resources: Resources {
                scrap: 60,
                circuits: 20,
                fuel_cans: 1,
                batteries: 0,
                medkits: 1,
            },
            beacon: 0.0,
            stats: GameStats {
                bots_destroyed: 0,
                bot_points: 0,
                structures_built: 0,
                items_salvaged: 0,
                time_survived_sec: 0.0,
                score: 0,
            },
            active_slot: 1,
            build_rot: 0.0,
            aim: None,
            pose_hold: false,
            action_cd: 0.0,
            queued_swing: 0.0,
            swing_timer: 0.0,
            swing_duration: SLEDGE_PERIOD,
            swing_is_drill: false,
            siren_timer: 0.0,
            damage_flash: 0.0,
            heal_flash: 0.0,
            shake: 0.0,
            rumble: 0.0,
            toast_msg: None,
            sounds: Vec::new(),
            particles: Vec::new(),
            beams: Vec::new(),
        };
        if play_mode == PlayMode::Escape {
            sim.begin_mission();
        }
        sim
    }

    /// Replace the run with a new one, keeping the player's choices.
    fn renew(&mut self, mode: GameMode, seed: u64) {
        let settings = self.settings;
        *self = Self::fresh(self.manifest.clone(), mode, seed, self.play_mode);
        self.settings = settings;
    }

    pub fn play_mode(&self) -> PlayMode {
        self.play_mode
    }

    /// Choose the kind of run to start. Only the title screen offers the choice.
    pub fn set_play_mode(&mut self, play_mode: PlayMode) {
        if self.mode == GameMode::Title && play_mode != self.play_mode {
            self.play_mode = play_mode;
            let time = self.time;
            self.renew(GameMode::Title, new_seed());
            self.time = time; // the title camera carries on
        }
    }

    pub fn controller_settings(&self) -> ControllerSettings {
        self.settings
    }

    pub fn set_controller_settings(&mut self, settings: ControllerSettings) {
        self.settings = settings.sanitized();
    }

    pub fn mode(&self) -> GameMode {
        self.mode
    }

    /// Leave the title screen, or begin a new run after one has ended.
    pub fn start_game(&mut self) {
        match self.mode {
            GameMode::Title => self.mode = GameMode::Playing,
            GameMode::Victory | GameMode::Gameover => self.restart_game(),
            GameMode::Paused => self.resume_game(),
            GameMode::Playing => return,
        }
        self.welcome();
    }

    pub fn pause_game(&mut self) {
        if self.mode == GameMode::Playing {
            self.mode = GameMode::Paused;
            self.queued_swing = 0.0;
        }
    }

    pub fn resume_game(&mut self) {
        if self.mode == GameMode::Paused {
            self.mode = GameMode::Playing;
        }
    }

    pub fn restart_game(&mut self) {
        self.renew(GameMode::Playing, new_seed());
        self.welcome();
    }

    /// Leave a paused or finished run for the title screen.
    pub fn return_to_title(&mut self) {
        if self.mode != GameMode::Playing {
            self.renew(GameMode::Title, new_seed());
        }
    }

    fn welcome(&mut self) {
        let text = match self.play_mode {
            PlayMode::Escape => "Explore freely: no hostiles until the power is back",
            PlayMode::Endless => "Fuel the generator and build defenses before lockdown",
        };
        self.toast(text, "info");
    }

    /// Start over in the current mode with a chosen seed. The same seed, input and step
    /// lengths always play out the same way.
    pub fn reseed(&mut self, seed: u64) {
        self.renew(self.mode, seed);
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Choose a tool (1 sledge, 2 drill) or buildable (3..=8). Other slots are ignored.
    pub fn select_slot(&mut self, slot: u8) {
        if (1..=8).contains(&slot) && slot != self.active_slot {
            self.active_slot = slot;
            self.swing_timer = 0.0;
            self.queued_swing = 0.0;
            self.sound(SoundEvent::Click);
        }
    }

    /// Drop a bot at a clear spot roughly 6m in front of the player.
    #[allow(dead_code)] // capture and test helper
    pub fn spawn_test_bot(&mut self, heavy: bool) {
        self.spawn_test_kind(if heavy { BotKind::Heavy } else { BotKind::Scout });
    }

    /// Like `spawn_test_bot`, for any archetype. Stalkers skip their detour.
    pub fn spawn_test_kind(&mut self, kind: BotKind) {
        let forward = view_dir(self.player.yaw, 0.0);
        let side = Vec3::new(-forward.z, 0.0, forward.x);
        let base = Vec3::new(self.player.pos.x, 0.0, self.player.pos.z);
        let spot = [6.0, 5.0, 7.0, 8.0, 4.0, 10.0]
            .into_iter()
            .flat_map(|d| [0.0, 2.0, -2.0, 3.5, -3.5].map(|s| base + forward * d + side * s))
            .find(|p| {
                self.world.circle_free(*p, 0.8)
                    && self.enemies.iter().all(|e| flat_distance(e.pos, *p) > 1.5)
            })
            .unwrap_or(base + forward * 3.0);
        self.spawn_enemy(kind, spot);
        if let Some(e) = self.enemies.last_mut() {
            e.flanking = false;
        }
    }

    /// Demo/capture helper: burst the coolant pipe nearest to the player.
    pub fn trigger_demo_rupture(&mut self) {
        let player = self.player.pos;
        let nearest = hazards::PIPES
            .into_iter()
            .min_by(|a, b| flat_distance(*a, player).total_cmp(&flat_distance(*b, player)));
        if let Some(at) = nearest {
            self.start_rupture(at);
        }
    }

    /// Demo/capture helper: send a surge into the grid.
    pub fn trigger_demo_surge(&mut self) {
        self.start_surge();
    }

    /// Place the player camera. The pose is held until movement input arrives. Only visible
    /// once the game has left the title screen.
    #[allow(dead_code)] // capture and test helper
    pub fn set_camera_pose(&mut self, pos: [f32; 3], yaw: f32, pitch: f32) {
        self.player.pos = Vec3::from(pos);
        self.player.yaw = yaw;
        self.player.pitch = pitch.clamp(-MAX_PITCH, MAX_PITCH);
        self.player.vel_y = 0.0;
        self.pose_hold = true;
        self.aim = self.find_aim();
    }

    /// Build the active slot's structure at the hologram; true on success.
    #[allow(dead_code)] // capture and test helper
    pub fn try_build_at_preview(&mut self) -> bool {
        self.place_structure()
    }

    /// Demo/capture helper: simulate a breaker trip or reset with toast & alarm feedback.
    pub fn set_demo_breaker(&mut self, tripped: bool) {
        self.power.tripped = tripped;
        if tripped {
            self.sound(SoundEvent::Alarm);
            self.toast("GRID BLACKOUT — RESET BREAKER PANEL!", "danger");
        } else {
            self.sound(SoundEvent::Build);
            self.add_beacon(24.0);
            self.toast("BREAKER RESTORED — EXTRACTION BEACON CHARGING!", "good");
        }
    }

    /// Demo/capture helper: top up resources for staged showcase builds.
    pub fn grant_demo_resources(&mut self, scrap: i32, circuits: i32) {
        self.resources.scrap += scrap;
        self.resources.circuits += circuits;
    }

    /// Demo/capture helper: emit an alarm sound + wave banner toast.
    pub fn trigger_demo_wave_alert(&mut self) {
        self.sound(SoundEvent::Alarm);
        self.toast("LOCKDOWN WAVE — DEFEND THE GENERATOR!", "danger");
    }

    // ---- Simulation ----------------------------------------------------------------------

    pub fn step(&mut self, dt: f32, input: &mut InputState) -> Vec<SoundEvent> {
        let dt = if dt.is_finite() { dt.clamp(0.0, MAX_STEP) } else { 0.0 };
        if self.mode != GameMode::Paused {
            self.time += dt;
            self.decay_feedback(dt);
        }
        if self.mode == GameMode::Playing {
            self.apply_actions(dt, input);
            let mut left = dt;
            while left > 1e-6 && self.mode == GameMode::Playing {
                let h = left.min(SUBSTEP);
                left -= h;
                self.substep(h, input);
            }
            self.aim = self.find_aim();
        }
        input.consume_edges();
        std::mem::take(&mut self.sounds)
    }

    fn substep(&mut self, dt: f32, input: &InputState) {
        self.stats.time_survived_sec += dt;
        self.siren_timer = (self.siren_timer - dt).max(0.0);
        self.action_cd = (self.action_cd - dt).max(0.0);
        self.queued_swing = (self.queued_swing - dt).max(0.0);
        self.update_emp(dt);
        self.move_player(dt, input);
        self.collect_pickups();
        self.update_power(dt);
        self.update_machines(dt);
        self.update_hazards(dt);
        self.update_events(dt);
        if self.mode == GameMode::Playing {
            self.update_enemies(dt);
        }
        if self.mode == GameMode::Playing {
            if self.mission.is_some() {
                self.update_mission(dt);
            } else {
                self.update_director(dt);
            }
        }
    }

    fn decay_feedback(&mut self, dt: f32) {
        self.swing_timer = (self.swing_timer - dt).max(0.0);
        self.damage_flash = (self.damage_flash - dt).max(0.0);
        self.heal_flash = (self.heal_flash - dt).max(0.0);
        self.shake = (self.shake - 1.6 * dt).max(0.0);
        if let Some((_, ttl)) = &mut self.toast_msg {
            *ttl -= dt;
            if *ttl <= 0.0 {
                self.toast_msg = None;
            }
        }
    }

    fn apply_actions(&mut self, dt: f32, input: &InputState) {
        let magnetic = input.controller_active && self.settings.aim_assist && self.aim_is_sticky();
        let stick = self.settings.sensitivity * if magnetic { AIM_ASSIST_RATE } else { 1.0 } * dt;
        let look_y = if self.settings.invert_y { -input.look_y } else { input.look_y };
        let p = &mut self.player;
        p.yaw -= input.mouse_dx * LOOK_SENSITIVITY + input.look_x * STICK_YAW_RATE * stick;
        let pitch_up = look_y * STICK_PITCH_RATE * stick - input.mouse_dy * LOOK_SENSITIVITY;
        p.pitch = (p.pitch + pitch_up).clamp(-MAX_PITCH, MAX_PITCH);
        if let Some(slot) = input.select_slot {
            self.select_slot(slot);
        }
        self.aim = self.find_aim();

        if input.flashlight_pressed {
            self.toggle_flashlight();
        }
        if input.medkit_pressed {
            self.use_medkit();
        }
        let building = buildable_for_slot(self.active_slot).is_some();
        if building && (input.rotate_pressed || input.secondary_pressed) {
            self.build_rot = (self.build_rot + std::f32::consts::FRAC_PI_2) % std::f32::consts::TAU;
            self.sound(SoundEvent::Click);
        }
        if input.interact_pressed {
            self.interact();
            self.aim = self.find_aim();
        }
        if !building && input.secondary_pressed {
            self.secondary_interact();
            self.aim = self.find_aim();
        }
        if self.action_cd > 0.0 {
            // Held tools repeat by themselves; only the sledge needs its early clicks kept.
            if input.primary_pressed && self.active_slot == 1 {
                self.queued_swing = SWING_BUFFER;
            }
        } else if input.primary_pressed || self.queued_swing > 0.0 {
            self.queued_swing = 0.0;
            if building {
                self.action_cd = 0.25;
                self.place_structure();
            } else {
                self.use_tool();
            }
        }
    }

    fn move_player(&mut self, dt: f32, input: &InputState) {
        let axis = |pos: bool, neg: bool| f32::from(u8::from(pos)) - f32::from(u8::from(neg));
        // Keys and stick add up, but never to more than full speed.
        let tilt = Vec2::new(
            axis(input.right, input.left) + input.move_x,
            axis(input.forward, input.back) + input.move_z,
        )
        .clamp_length_max(1.0);
        let (strafe, fwd) = (tilt.x, tilt.y);
        let moving = tilt != Vec2::ZERO;
        if moving || input.jump {
            self.pose_hold = false;
        }

        let grid_online = self.power.online();
        // Exploring the dark plant must not run into a dead flashlight.
        let exploring = self.exploring();
        let p = &mut self.player;
        if p.flashlight_on && exploring {
            // No drain.
        } else if p.flashlight_on {
            p.flashlight_battery = (p.flashlight_battery - 0.8 * dt).max(0.0);
            p.flashlight_on = p.flashlight_battery > 0.0;
        } else if grid_online {
            p.flashlight_battery = (p.flashlight_battery + 1.5 * dt).min(100.0);
        }

        if p.stamina <= 0.0 {
            p.winded = true;
        } else if p.stamina > 20.0 {
            p.winded = false;
        }
        let sprinting = input.sprint && moving && fwd >= -0.1 && !p.winded;
        let drain = if sprinting { -18.0 } else { 14.0 };
        p.stamina = (p.stamina + drain * dt).clamp(0.0, PLAYER_MAX_STAMINA);

        if self.pose_hold {
            p.speed_norm = 0.0;
            return;
        }

        let (s, c) = p.yaw.sin_cos();
        let wish = Vec2::new(-s, -c) * fwd + Vec2::new(c, -s) * strafe;
        let speed = if sprinting { SPRINT_SPEED } else { WALK_SPEED };
        let before = Vec2::new(p.pos.x, p.pos.z);
        let feet = p.feet();
        let slick = feet < 0.1 && self.hazards.slick_at(p.pos);
        let velocity = if slick {
            p.slide.lerp(wish * speed, 1.0 - (-SLICK_GRIP * dt).exp())
        } else {
            wish * speed
        };
        let after = self
            .world
            .resolve_circle(before + velocity * dt, PLAYER_RADIUS, feet, PLAYER_HEIGHT);
        // Sliding into something takes the speed out of the slide.
        p.slide = ((after - before) / dt).clamp_length_max(velocity.length());
        p.pos.x = after.x;
        p.pos.z = after.y;

        let floor = self.world.floor_height(after.x, after.y, feet);
        let grounded = feet <= floor + 0.02 && p.vel_y <= 0.0;
        if grounded {
            // Ease up small steps so the camera does not pop.
            let rise = (floor - feet).max(0.0);
            p.pos.y = floor + EYE_HEIGHT - (rise - 4.0 * dt).max(0.0);
            p.vel_y = if input.jump { JUMP_SPEED } else { 0.0 };
        }
        if !grounded || p.vel_y > 0.0 {
            p.vel_y -= GRAVITY * dt;
            p.pos.y = (p.pos.y + p.vel_y * dt).max(floor.min(feet) + EYE_HEIGHT);
        }

        let travelled = after.distance(before);
        let norm = (travelled / dt / SPRINT_SPEED).min(1.0);
        p.speed_norm += (norm - p.speed_norm) * (12.0 * dt).min(1.0);
        if grounded && moving {
            p.bob_phase = (p.bob_phase + travelled * 1.9) % (std::f32::consts::TAU * 64.0);
            p.stride += travelled;
            if p.stride > if sprinting { 2.5 } else { 1.9 } {
                p.stride = 0.0;
                self.sound(SoundEvent::Footstep { sprinting });
            }
        }
    }

    // ---- Tools and interactions ----------------------------------------------------------

    fn find_aim(&self) -> Option<Aim> {
        let origin = self.player.pos;
        let dir = view_dir(self.player.yaw, self.player.pitch);
        let prop = self.world.raycast(origin, dir, SCAN_RANGE).map(|(id, dist)| Aim {
            id,
            dist,
            enemy: false,
        });
        let bot = self.enemies.iter().filter_map(|e| {
            let (min, max) = e.hit_box();
            let (dist, _) = ray_aabb(origin, dir, min, max)?;
            (dist <= SCAN_RANGE).then_some(Aim {
                id: e.id,
                dist,
                enemy: true,
            })
        });
        bot.chain(prop).min_by(|a, b| a.dist.total_cmp(&b.dist))
    }

    /// The crosshair is on a bot or something usable, near enough to matter.
    fn aim_is_sticky(&self) -> bool {
        self.aim.filter(|a| a.dist <= AIM_ASSIST_RANGE).is_some_and(|a| {
            a.enemy || self.world.get(a.id).is_some_and(|e| e.kind != EntityKind::Decor)
        })
    }

    /// Entity under the crosshair and close enough to touch.
    fn reachable(&self) -> Option<&Entity> {
        let aim = self.aim.filter(|a| !a.enemy && a.dist <= REACH)?;
        self.world.get(aim.id)
    }

    fn use_tool(&mut self) {
        let drill = self.active_slot == 2;
        let period = if drill { DRILL_PERIOD } else { SLEDGE_PERIOD };
        self.action_cd = period;
        self.swing_duration = period;
        self.swing_timer = period;
        self.swing_is_drill = drill;
        self.sound(if drill { SoundEvent::DrillPulse } else { SoundEvent::Swing });
        let damage = if drill { DRILL_DAMAGE } else { SLEDGE_DAMAGE };

        // Aimed targets win; otherwise swing at whichever bot is in front.
        let aimed = self.aim.filter(|a| a.dist <= REACH);
        let struck_prop = aimed.filter(|a| !a.enemy).and_then(|a| self.world.get(a.id));
        if let Some(e) = struck_prop {
            let (id, kind) = (e.id, e.kind);
            let repairable = matches!(kind, EntityKind::GeneratorMain | EntityKind::BuiltStructure);
            if drill && repairable && e.hp < e.max_hp {
                let at = self.aim_point();
                if let Some(e) = self.world.get_mut(id) {
                    e.hp = (e.hp + DRILL_REPAIR).min(e.max_hp);
                }
                self.particle(at, ParticleEventKind::Sparks, [0.5, 0.9, 1.0]);
                return;
            }
            match kind {
                EntityKind::Extinguisher => return self.cryo_blast(id),
                EntityKind::Drum | EntityKind::ChargerDock => {
                    let at = self.aim_point();
                    self.particle(at, ParticleEventKind::Hit, [1.0, 0.7, 0.3]);
                    self.sound(SoundEvent::MetalHit { heavy: !drill });
                    return self.damage_entity(id, damage);
                }
                _ => {}
            }
        }

        let forward = view_dir(self.player.yaw, 0.0);
        let target = aimed.filter(|a| a.enemy).map(|a| a.id).or_else(|| {
            self.enemies
                .iter()
                .map(|e| (flat_distance(e.pos, self.player.pos) - e.radius(), e))
                .filter(|(d, e)| {
                    let to = Vec2::new(e.pos.x - self.player.pos.x, e.pos.z - self.player.pos.z);
                    *d < 2.4 && to.normalize_or_zero().dot(Vec2::new(forward.x, forward.z)) > 0.65
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, e)| e.id)
        });
        if let Some(e) = target.and_then(|id| self.enemies.iter().find(|e| e.id == id)) {
            let (id, at) = (e.id, e.center());
            self.particle(at, ParticleEventKind::Hit, [1.0, 0.75, 0.35]);
            self.sound(SoundEvent::MetalHit { heavy: !drill });
            let knock = if drill { 0.5 } else { 6.0 };
            self.damage_enemy(id, damage, Vec2::new(forward.x, forward.z) * knock);
        } else if aimed.is_some() {
            // Connected with scenery.
            let at = self.aim_point();
            self.particle(at, ParticleEventKind::Sparks, [1.0, 0.8, 0.4]);
            self.sound(SoundEvent::MetalHit { heavy: false });
        }
    }

    fn aim_point(&self) -> Vec3 {
        let dist = self.aim.map_or(REACH, |a| a.dist);
        self.player.pos + view_dir(self.player.yaw, self.player.pitch) * dist
    }

    fn interact(&mut self) {
        let Some(e) = self.reachable() else {
            return;
        };
        let (id, kind, cooldown) = (e.id, e.kind, e.cooldown);
        match kind {
            EntityKind::GeneratorMain => self.service_generator(),
            EntityKind::Breaker if self.hazards.on_fire() => self.smother_fire(),
            EntityKind::Breaker if self.exploring() && self.power.fuel < RESTART_FUEL => {
                self.toast("Breaker will not hold: refuel the generator first", "warn");
            }
            EntityKind::Breaker if self.extraction_ready() => self.start_extraction(),
            EntityKind::Breaker => self.reset_breaker(),
            EntityKind::Interlock => self.release_interlock(id),
            EntityKind::Siren if cooldown > 0.0 => {
                self.toast(format!("Siren recharging: {cooldown:.0}s"), "warn");
            }
            EntityKind::Siren => {
                self.siren_timer = SIREN_DURATION;
                self.set_cooldown(id, SIREN_COOLDOWN);
                self.sound(SoundEvent::Alarm);
                self.toast("Lockdown siren active: bots lured", "good");
            }
            EntityKind::Vending if !self.power.online() => {
                self.toast("Vending machine has no power", "warn");
            }
            EntityKind::Vending if cooldown > 0.0 => {
                self.toast(format!("Brewing: {cooldown:.0}s"), "info");
            }
            EntityKind::Vending => {
                self.heal(18.0);
                self.player.stamina = (self.player.stamina + 60.0).min(PLAYER_MAX_STAMINA);
                self.set_cooldown(id, VENDING_COOLDOWN);
                self.sound(SoundEvent::Pickup);
                self.toast("Night-shift espresso: +18 HP, +60 stamina", "good");
            }
            EntityKind::Workbench if self.resources.scrap < 18 => {
                self.toast("Workbench needs 18 scrap", "warn");
            }
            EntityKind::Workbench => {
                self.resources.scrap -= 18;
                self.resources.circuits += 8;
                self.sound(SoundEvent::Build);
                self.toast("Refined 18 scrap into 8 circuits", "good");
            }
            EntityKind::LootCrate => self.salvage_crate(id),
            EntityKind::PickupMedkit
            | EntityKind::PickupBattery
            | EntityKind::PickupFuel
            | EntityKind::PickupScrap => self.take_pickup(id),
            EntityKind::Drum => {
                if let Some(e) = self.world.get_mut(id) {
                    e.fuse.get_or_insert(2.5);
                }
                self.sound(SoundEvent::Click);
                self.toast("Drum valve opened: 2.5s to detonation", "danger");
            }
            EntityKind::Extinguisher => self.cryo_blast(id),
            EntityKind::ChargerDock => self.toast("Smash the dock with your tools", "info"),
            EntityKind::BuiltStructure => {
                let toggled = self.world.get_mut(id).and_then(|e| {
                    let b = e.built.as_mut()?;
                    if recipe_for(b.kind).power_delta == 0 {
                        return None;
                    }
                    b.enabled = !b.enabled;
                    Some((recipe_for(b.kind).name, b.enabled))
                });
                if let Some((name, on)) = toggled {
                    self.sound(SoundEvent::Click);
                    self.toast(format!("{name} switched {}", if on { "on" } else { "off" }), "info");
                }
            }
            EntityKind::Decor => {}
        }
    }

    /// RMB with a tool in hand: feed batteries to the beacon, or recycle a structure.
    fn secondary_interact(&mut self) {
        match self.reachable().map(|e| (e.id, e.kind)) {
            Some((_, EntityKind::GeneratorMain)) => self.inject_battery(),
            Some((id, EntityKind::BuiltStructure)) => self.dismantle(id),
            _ => {}
        }
    }

    fn service_generator(&mut self) {
        if self.resources.fuel_cans > 0 && self.power.fuel < MAX_FUEL - 5.0 {
            self.resources.fuel_cans -= 1;
            self.power.fuel = (self.power.fuel + 35.0).min(MAX_FUEL);
            self.sound(SoundEvent::Pickup);
            self.toast("Generator refueled: +35%", "good");
        } else if self.resources.batteries > 0 {
            self.inject_battery();
        } else if self.power.fuel < MAX_FUEL - 5.0 {
            self.toast("No fuel cans: search the loading dock", "warn");
        } else {
            self.toast("Tank full. Bring 12V batteries to charge the beacon", "info");
        }
    }

    fn inject_battery(&mut self) {
        if self.resources.batteries <= 0 {
            self.toast("No batteries to inject", "warn");
            return;
        }
        if self.mission.is_some() {
            if self.boost_extraction() {
                self.resources.batteries -= 1;
                self.sound(SoundEvent::Build);
                self.toast("Battery patched in: beacon charges 25% faster", "good");
            } else if self.beacon_armed() {
                self.toast("Beacon is charging as fast as it can", "info");
            } else {
                self.toast("Save batteries: they speed up the extraction", "info");
            }
            return;
        }
        self.resources.batteries -= 1;
        self.sound(SoundEvent::Build);
        self.toast(format!("Battery injected: +{BATTERY_BEACON:.0}% beacon"), "good");
        self.add_beacon(BATTERY_BEACON);
    }

    fn salvage_crate(&mut self, id: u32) {
        let Some(e) = self.world.get_mut(id) else {
            return;
        };
        e.alive = false;
        let at = e.center();
        let scrap = self.rng.gen_range(9..=16);
        let circuits = self.rng.gen_range(2..=5);
        self.resources.scrap += scrap;
        self.resources.circuits += circuits;
        let mut text = format!("Salvaged +{scrap} scrap, +{circuits} circuits");
        match self.rng.gen_range(0..10) {
            0 | 1 => {
                self.resources.batteries += 1;
                text += ", +1 battery";
            }
            2 | 3 => {
                self.resources.fuel_cans += 1;
                text += ", +1 fuel";
            }
            4 => {
                self.resources.medkits += 1;
                text += ", +1 medkit";
            }
            _ => {}
        }
        self.stats.items_salvaged += 1;
        self.sound(SoundEvent::Pickup);
        self.particle(at, ParticleEventKind::Hit, [0.9, 0.8, 0.5]);
        self.toast(text, "good");
    }

    fn collect_pickups(&mut self) {
        let p = self.player.pos;
        let feet = self.player.feet();
        let near: Vec<u32> = self
            .world
            .alive()
            .filter(|e| {
                matches!(
                    e.kind,
                    EntityKind::PickupMedkit
                        | EntityKind::PickupBattery
                        | EntityKind::PickupFuel
                        | EntityKind::PickupScrap
                ) && flat_distance(e.pos, p) < 1.0
                    && (e.pos.y - feet).abs() < 1.0
            })
            .map(|e| e.id)
            .collect();
        for id in near {
            self.take_pickup(id);
        }
    }

    fn take_pickup(&mut self, id: u32) {
        let Some(e) = self.world.get_mut(id) else {
            return;
        };
        e.alive = false;
        let amount = e.amount;
        let text = match e.kind {
            EntityKind::PickupMedkit => {
                self.resources.medkits += 1;
                "+1 medkit".to_string()
            }
            EntityKind::PickupBattery => {
                self.resources.batteries += 1;
                "+1 battery".to_string()
            }
            EntityKind::PickupFuel => {
                self.resources.fuel_cans += 1;
                "+1 fuel can".to_string()
            }
            _ => {
                self.resources.scrap += amount;
                format!("+{amount} scrap")
            }
        };
        self.stats.items_salvaged += 1;
        self.sound(SoundEvent::Pickup);
        self.toast(text, "good");
    }

    fn toggle_flashlight(&mut self) {
        self.sound(SoundEvent::Click);
        if self.player.flashlight_on {
            self.player.flashlight_on = false;
        } else if self.player.flashlight_battery > 1.0 {
            self.player.flashlight_on = true;
        } else if self.resources.batteries > 0 {
            self.resources.batteries -= 1;
            self.player.flashlight_battery = 100.0;
            self.player.flashlight_on = true;
            self.toast("Flashlight battery replaced", "info");
        } else {
            self.toast("Flashlight battery is dead", "warn");
        }
    }

    fn use_medkit(&mut self) {
        if self.resources.medkits <= 0 {
            self.toast("No medkits", "warn");
        } else if self.player.hp >= PLAYER_MAX_HP {
            self.toast("Already at full health", "info");
        } else {
            self.resources.medkits -= 1;
            self.heal(45.0);
            self.sound(SoundEvent::Pickup);
            self.toast("Medkit used: +45 HP", "good");
        }
    }

    // ---- Shared state changes ------------------------------------------------------------

    fn heal(&mut self, amount: f32) {
        self.player.hp = (self.player.hp + amount).min(PLAYER_MAX_HP);
        self.heal_flash = 0.3;
    }

    fn damage_player(&mut self, amount: f32) {
        if self.mode != GameMode::Playing {
            return;
        }
        self.player.hp = (self.player.hp - amount).max(0.0);
        self.damage_flash = 0.3;
        self.shake = self.shake.max(0.35);
        self.sound(SoundEvent::PlayerHurt);
        if self.player.hp <= 0.0 {
            self.lose("You were overrun on the factory floor");
        }
    }

    fn add_beacon(&mut self, amount: f32) {
        let limit = if self.beacon_armed() { 100.0 } else { BEACON_HOLD };
        self.beacon = (self.beacon + amount).min(limit);
        if self.beacon >= 100.0 {
            self.win(match self.play_mode {
                PlayMode::Escape => "VICTORY: PLANT ESCAPED!",
                PlayMode::Endless => "Extraction beacon fully charged!",
            });
        }
    }

    fn win(&mut self, text: &str) {
        if self.mode == GameMode::Playing {
            self.mode = GameMode::Victory;
            self.director.phase = ShiftPhase::Victory;
            self.toast(text, "good");
        }
    }

    fn lose(&mut self, text: &str) {
        if self.mode == GameMode::Playing {
            self.mode = GameMode::Gameover;
            self.director.phase = ShiftPhase::Gameover;
            self.toast(text, "danger");
        }
    }

    fn set_cooldown(&mut self, id: u32, seconds: f32) {
        if let Some(e) = self.world.get_mut(id) {
            e.cooldown = seconds;
        }
    }

    fn toast(&mut self, text: impl Into<String>, kind: &str) {
        let msg = ToastMsg {
            text: text.into(),
            kind: kind.to_string(),
        };
        self.toast_msg = Some((msg, 3.2));
    }

    /// Emit a sound the player feels at full strength.
    fn sound(&mut self, event: SoundEvent) {
        self.rumble = self.rumble.max(rumble_strength(event));
        self.push_sound(event);
    }

    /// Emit a sound from somewhere in the world; its rumble fades with distance.
    fn sound_at(&mut self, event: SoundEvent, at: Vec3) {
        let distance = flat_distance(at, self.player.pos);
        let near = ((RUMBLE_FAR - distance) / (RUMBLE_FAR - RUMBLE_NEAR)).clamp(0.0, 1.0);
        self.rumble = self.rumble.max(rumble_strength(event) * near);
        self.push_sound(event);
    }

    /// The strongest rumble (0..=1) since the last call.
    pub fn take_rumble(&mut self) -> f32 {
        std::mem::take(&mut self.rumble)
    }

    fn push_sound(&mut self, event: SoundEvent) {
        if self.sounds.len() < MAX_PENDING_EFFECTS {
            self.sounds.push(event);
        }
    }

    fn particle(&mut self, pos: Vec3, kind: ParticleEventKind, color: [f32; 3]) {
        if self.particles.len() < MAX_PENDING_EFFECTS {
            self.particles.push(ParticleEvent {
                pos: pos.to_array(),
                kind,
                color,
            });
        }
    }

    fn beam(&mut self, beam: BeamEvent) {
        if self.beams.len() < MAX_PENDING_EFFECTS {
            self.beams.push(beam);
        }
    }

    // ---- Presentation --------------------------------------------------------------------

    /// Describe the current frame. Queued particles and beams are handed over once.
    pub fn build_render_frame(&mut self) -> RenderFrame {
        let lit = self.lit();
        let is_title = self.mode == GameMode::Title;
        let look_at = Vec3::new(0.0, 1.0, -2.5);
        let (camera, yaw, pitch) = if is_title {
            let angle = self.time * 0.12 + 0.6;
            let pos = look_at + Vec3::new(angle.sin() * 8.5, 2.6, angle.cos() * 8.5);
            let dir = (look_at - pos).normalize();
            (pos, (-dir.x).atan2(-dir.z), dir.y.asin())
        } else {
            (self.player.pos, self.player.yaw, self.player.pitch)
        };

        let ghost = (self.mode == GameMode::Playing)
            .then(|| self.build_preview())
            .flatten()
            .map(|p| BuildGhostDesc {
                asset: p.recipe.asset_key,
                pos: p.pos.to_array(),
                rot_y: self.build_rot,
                target_height: p.recipe.target_height,
                valid: p.clear && p.affordable,
            });

        RenderFrame {
            camera_pos: camera.to_array(),
            camera_yaw: yaw,
            camera_pitch: pitch,
            is_title,
            title_look_at: look_at.to_array(),
            screen_shake: self.shake,
            active_slot: self.active_slot,
            swing_progress: if self.swing_timer > 0.0 {
                1.0 - self.swing_timer / self.swing_duration
            } else {
                0.0
            },
            swing_is_drill: self.swing_is_drill,
            walk_bob_phase: self.player.bob_phase,
            walk_speed_norm: self.player.speed_norm,
            grid_online: lit,
            power_efficiency: if self.power.online() == lit { self.power.efficiency() } else { 1.0 },
            wave_active: self.director.phase == ShiftPhase::Wave,
            siren_active: self.siren_timer > 0.0,
            instances: self.render_instances(),
            blocks: self.render_blocks(),
            puddle: self
                .hazards
                .rupture
                .filter(|r| r.radius() > 0.0)
                .map(|r| (r.at.to_array(), r.radius())),
            lights: self.render_lights(camera, yaw, pitch),
            ghost,
            hp_bars: self.render_hp_bars(),
            new_particles: std::mem::take(&mut self.particles),
            new_beams: std::mem::take(&mut self.beams),
        }
    }

    /// The plant looks powered. The title screen always shows it at its best.
    fn lit(&self) -> bool {
        self.power.online() || self.mode == GameMode::Title
    }

    fn render_instances(&self) -> Vec<RenderInstance> {
        let online = self.lit();
        let pulse = 0.5 + 0.5 * (self.time * 4.0).sin();
        let mut out = Vec::with_capacity(self.world.entities.len() + self.enemies.len() + 8);
        for e in self.world.alive() {
            let running = online && e.built.as_ref().is_none_or(|b| b.enabled);
            let mut emissive = match e.kind {
                EntityKind::ChargerDock => [0.55 + 0.35 * pulse, 0.04, 0.03],
                EntityKind::Siren if self.siren_timer > 0.0 => [1.2 * pulse, 0.08, 0.04],
                EntityKind::Breaker if self.hazards.on_fire() => [2.0 + 1.5 * pulse, 0.6, 0.05],
                EntityKind::Interlock => {
                    let glow = if e.interlock.is_some_and(|i| i.released) { 0.35 } else { 0.35 * pulse };
                    e.interlock.map_or([0.0; 3], |i| i.color().map(|v| v * glow))
                }
                EntityKind::Breaker if self.extraction_ready() => [0.9 * pulse, 0.65 * pulse, 0.1],
                EntityKind::Breaker if self.power.tripped && !online => [0.8 * pulse, 0.1, 0.0],
                EntityKind::Breaker | EntityKind::GeneratorMain if online => [0.03, 0.08, 0.05],
                EntityKind::Vending if online => [0.10, 0.09, 0.07],
                EntityKind::Drum if e.fuse.is_some() => [1.4 * pulse, 0.35 * pulse, 0.0],
                EntityKind::PickupMedkit | EntityKind::PickupBattery | EntityKind::PickupFuel => {
                    [0.05 * pulse, 0.12 * pulse, 0.10 * pulse]
                }
                EntityKind::PickupScrap => [0.14 * pulse, 0.10 * pulse, 0.02],
                EntityKind::BuiltStructure if running => match e.asset {
                    AssetKey::Floodlight => [0.9, 0.75, 0.45],
                    AssetKey::Turret if e.built.as_ref().is_some_and(|b| b.charge < TURRET_MIN_CHARGE) => {
                        [0.5 * pulse, 0.12 * pulse, 0.7 * pulse]
                    }
                    AssetKey::Turret => [0.05, 0.16, 0.28],
                    AssetKey::Fabricator => [0.16, 0.09, 0.02],
                    _ => [0.0; 3],
                },
                _ => [0.0; 3],
            };
            let mut tint = if e.dormant { [0.5, 0.52, 0.56, 1.0] } else { [1.0; 4] };
            if e.flash > 0.0 {
                tint = [1.6, 0.8, 0.7, 1.0];
                emissive[0] += 0.4;
            }
            out.push(RenderInstance {
                asset: e.asset,
                pos: e.pos.to_array(),
                rot_y: e.rot_y,
                target_height: e.height,
                tint,
                emissive,
            });
            if e.asset == AssetKey::Conveyor {
                let native = self.manifest.assets[&AssetKey::Conveyor].dimensions;
                let (pos, rot_y) = conveyor_cargo_pose(e, native, conveyor_progress(e));
                out.push(RenderInstance {
                    asset: AssetKey::Box,
                    pos: pos.to_array(),
                    rot_y,
                    target_height: 0.36,
                    tint: [1.0; 4],
                    emissive: [0.0; 3],
                });
            }
        }
        for e in &self.enemies {
            let (tint, emissive) = if e.flash > 0.0 {
                ([1.8, 1.1, 0.9, 1.0], [0.7, 0.3, 0.2])
            } else if e.stun > 0.0 {
                ([0.6, 0.85, 1.2, 1.0], [0.05, 0.18, 0.3])
            } else {
                (parts::bot_tint(e.kind), [0.16 + 0.1 * pulse, 0.01, 0.01])
            };
            let bob = parts::hover_bob(e, self.time);
            for (asset, lift, height) in parts::bot_models(e) {
                out.push(RenderInstance {
                    asset,
                    pos: (e.pos + Vec3::Y * (lift + bob)).to_array(),
                    rot_y: e.rot_y,
                    target_height: height,
                    tint,
                    emissive,
                });
            }
        }
        out
    }

    fn render_blocks(&self) -> Vec<BlockInstance> {
        let mut out = Vec::new();
        parts::push_pipe_blocks(&mut out, &self.hazards, self.time);
        for e in &self.enemies {
            parts::push_bot_blocks(&mut out, e, self.time);
        }
        self.push_mission_blocks(&mut out);
        out
    }

    /// Flashlight brightness in 0..=1: cuts out more often the closer an EMP drone is.
    fn flashlight_output(&self) -> f32 {
        let t = self.time;
        let noise = (t * 37.0).sin() + (t * 61.7 + 1.0).sin() + (t * 13.1).sin();
        if self.emp > 0.0 && noise > 1.2 - 2.2 * self.emp {
            0.06
        } else {
            1.0
        }
    }

    /// Lights in priority order, capped at `MAX_LIGHTS`.
    fn render_lights(&self, camera: Vec3, yaw: f32, pitch: f32) -> Vec<PointLightDesc> {
        let point = |pos: Vec3, color: [f32; 3], intensity: f32, radius: f32| PointLightDesc {
            pos: pos.to_array(),
            color,
            intensity,
            radius,
            dir: [0.0; 3],
            spot_cos: -1.0,
        };
        let online = self.lit();
        // Power coming back on makes the roof lights flare and settle.
        let flare = self.mission.as_ref().map_or(1.0, |m| {
            1.0 + 0.5 * m.flare * (0.6 + 0.4 * (self.time * 31.0).sin())
        });
        let mut lights = Vec::with_capacity(MAX_LIGHTS + 8);

        if self.player.flashlight_on && self.mode != GameMode::Title {
            let dir = view_dir(yaw, pitch);
            // Fades over the last 15% of the battery.
            let charge = (self.player.flashlight_battery / 15.0).clamp(0.25, 1.0);
            lights.push(PointLightDesc {
                pos: camera.to_array(),
                color: [1.0, 0.96, 0.86],
                intensity: 26.0 * charge * self.flashlight_output(),
                radius: 26.0,
                dir: dir.to_array(),
                spot_cos: 24f32.to_radians().cos(),
            });
        }

        for i in 0..9 {
            let pos = Vec3::new((i % 3 - 1) as f32 * 19.0, 7.5, (i / 3 - 1) as f32 * 19.0);
            let phase = self.time * (7.0 + i as f32 * 1.3) + i as f32 * 2.1;
            // A surge shows in the roof lights before it arrives, and while it lasts.
            let surge = match self.hazards.surge {
                Some(Surge::Warning(_)) => 0.7 + 0.5 * (self.time * 23.0 + i as f32).sin(),
                Some(Surge::Overdrive(_)) => 1.35,
                _ => 1.0,
            };
            lights.push(if online {
                let sag = if self.power.online() { self.power.efficiency() } else { 1.0 };
                // Steady at full supply, increasingly unstable as the grid browns out.
                let flicker = 1.0 - (0.03 + 0.5 * (1.0 - sag)) * (0.5 + 0.5 * phase.sin());
                point(pos, [1.0, 0.93, 0.8], 24.0 * sag * flicker * surge * flare, 24.0)
            } else {
                let glow = 0.75 + 0.25 * (self.time * 2.0 + i as f32).sin();
                point(pos, [1.0, 0.16, 0.1], 4.0 * glow, 18.0)
            });
        }

        let throb = 0.75 + 0.25 * (self.time * 3.0).sin();
        for e in self.world.alive().filter(|e| e.kind == EntityKind::ChargerDock) {
            let pos = e.pos + Vec3::new(-e.half.x - 0.4, 1.5, 0.0);
            lights.push(point(pos, [1.0, 0.1, 0.06], 12.0 * throb, 10.0));
        }
        if self.siren_timer > 0.0 {
            if let Some(e) = self.world.first(EntityKind::Siren) {
                let strobe = 0.5 + 0.5 * (self.time * 12.0).sin();
                let pos = e.pos + Vec3::Y * (e.height + 0.2);
                lights.push(point(pos, [1.0, 0.2, 0.08], 22.0 * strobe, 16.0));
            }
        }

        if let Some(r) = self.hazards.rupture.filter(|r| r.jet()) {
            lights.push(point(r.at + Vec3::Y * 1.2, [0.35, 0.8, 1.0], 12.0, 9.0));
        }
        if self.hazards.on_fire() {
            if let Some(e) = self.world.first(EntityKind::Breaker) {
                let lick = 0.75 + 0.25 * (self.time * 17.0).sin() * (self.time * 7.3).cos();
                lights.push(point(e.center() + Vec3::Y * 0.6, [1.0, 0.42, 0.1], 20.0 * lick, 11.0));
            }
        }

        let nearest_first = |mut v: Vec<Vec3>| {
            v.sort_by(|a, b| flat_distance(*a, camera).total_cmp(&flat_distance(*b, camera)));
            v
        };
        for p in nearest_first(self.powered_floodlights().collect()) {
            lights.push(point(p + Vec3::Y * 1.85, [1.0, 0.86, 0.6], 18.0, 13.0));
        }
        let mut bots: Vec<&Enemy> = self.enemies.iter().collect();
        bots.sort_by(|a, b| flat_distance(a.pos, camera).total_cmp(&flat_distance(b.pos, camera)));
        for e in bots {
            let (color, intensity) = parts::bot_light(e.kind);
            let ahead = Vec3::new(e.rot_y.cos(), 0.35, -e.rot_y.sin()) * 0.7;
            lights.push(point(e.center() + ahead, color, intensity, 4.5));
        }
        lights.truncate(MAX_LIGHTS);
        lights
    }

    fn render_hp_bars(&self) -> Vec<HpBarDesc> {
        let structures = self
            .world
            .alive()
            .filter(|e| e.kind != EntityKind::Drum && e.max_hp > 0.0 && e.hp < e.max_hp)
            .map(|e| HpBarDesc {
                pos: (e.pos + Vec3::Y * (e.height + 0.3)).to_array(),
                ratio: e.hp / e.max_hp,
                color: if e.kind == EntityKind::ChargerDock {
                    [1.0, 0.3, 0.2]
                } else {
                    [0.3, 0.85, 1.0]
                },
            });
        let bots = self.enemies.iter().map(|e| HpBarDesc {
            pos: (e.pos + Vec3::Y * (e.hit_box().1.y - e.pos.y).max(e.height() + 0.35)).to_array(),
            ratio: (e.hp / e.max_hp).clamp(0.0, 1.0),
            color: if e.stun > 0.0 {
                [0.5, 0.85, 1.0]
            } else {
                match e.kind {
                    BotKind::Scout => [1.0, 0.2, 0.15],
                    BotKind::Heavy => [1.0, 0.45, 0.1],
                    BotKind::EmpDrone => [0.75, 0.35, 1.0],
                    BotKind::ArcStalker => [0.55, 0.85, 1.0],
                    BotKind::MicroRover => [1.0, 0.8, 0.15],
                }
            },
        });
        structures.chain(bots).collect()
    }

    /// Run statistics with the live score.
    pub fn stats(&self) -> GameStats {
        let victory = self.mode == GameMode::Victory;
        GameStats {
            score: self.stats.shift_score(self.shift_number(), self.beacon, victory),
            ..self.stats.clone()
        }
    }

    /// The shift, or the stage of a campaign.
    pub fn shift_number(&self) -> u32 {
        self.mission.as_ref().map_or(self.director.shift, |m| m.stage)
    }

    /// The controller and leaderboard belong to the host, which fills in those fields.
    pub fn build_hud_snapshot(&self, fps: u32, muted: bool, backend: &str) -> HudSnapshot {
        let p = &self.player;
        HudSnapshot {
            mode: self.mode,
            play_mode: self.play_mode,
            mission: self.mission_status(),
            hp: p.hp.ceil() as i32,
            max_hp: PLAYER_MAX_HP as i32,
            stamina: p.stamina.round() as i32,
            max_stamina: PLAYER_MAX_STAMINA as i32,
            flashlight_on: p.flashlight_on,
            flashlight_battery: p.flashlight_battery.ceil() as i32,
            active_slot: self.active_slot,
            resources: self.resources.clone(),
            power: PowerState {
                generated_kw: self.power.generated_kw,
                consumed_kw: self.power.consumed_kw,
                fuel: self.power.fuel,
                max_fuel: MAX_FUEL,
                breaker_tripped: self.power.tripped,
                grid_online: self.power.online(),
                efficiency: self.power.efficiency(),
            },
            shift: ShiftState {
                shift_number: self.shift_number(),
                max_shifts: if self.mission.is_some() { STAGES } else { MAX_SHIFTS },
                phase: self.director.phase,
                // A campaign has no clock but the extraction's.
                phase_timer: match &self.mission {
                    Some(_) => self.extraction_left(),
                    None => self.director.timer.max(0.0),
                },
                enemies_remaining: self.enemies.len(),
                enemies_to_spawn: self.director.queue.len(),
                beacon_charge: self.beacon,
            },
            zone_name: world::zone_name(p.pos.x, p.pos.z).to_string(),
            scanned: self.scanned_target(),
            player_x: p.pos.x,
            player_z: p.pos.z,
            player_yaw: p.yaw,
            radar_blips: self.radar_blips(),
            siren_active_timer: self.siren_timer,
            hazards: self.hazard_status(),
            flashlight_jammed: p.flashlight_on && self.emp > 0.0,
            stats: self.stats(),
            toast: self.toast_msg.as_ref().map(|(msg, _)| msg.clone()),
            fps,
            muted,
            damage_flash: self.damage_flash > 0.0,
            heal_flash: self.heal_flash > 0.0,
            backend: backend.to_string(),
            controller_kind: ControllerKind::None,
            controller_name: None,
            controller_active: false,
            controller_settings: self.settings,
            pad_debug: None,
            top_scores: Vec::new(),
            is_new_high_score: false,
        }
    }

    fn radar_blips(&self) -> Vec<RadarBlip> {
        let blip = |pos: Vec3, kind: &str| RadarBlip {
            x: pos.x,
            z: pos.z,
            kind: kind.to_string(),
        };
        let props = self.world.alive().filter_map(|e| {
            let kind = match e.kind {
                EntityKind::GeneratorMain => "generator",
                EntityKind::ChargerDock => "dock",
                EntityKind::LootCrate => "loot",
                EntityKind::Interlock if e.interlock.is_some_and(|i| i.released) => "interlock_open",
                EntityKind::Interlock => "interlock",
                EntityKind::BuiltStructure if e.is_built(BuildableType::Turret) => "turret",
                EntityKind::BuiltStructure if e.is_built(BuildableType::AuxGenerator) => "generator",
                _ => return None,
            };
            Some(blip(e.pos, kind))
        });
        let bots = self
            .enemies
            .iter()
            .map(|e| {
                let kind = match e.kind {
                    BotKind::Scout => "enemy",
                    BotKind::Heavy => "heavy",
                    BotKind::EmpDrone => "drone",
                    BotKind::ArcStalker => "stalker",
                    BotKind::MicroRover => "rover",
                };
                blip(e.pos, kind)
            });
        let leak = self.hazards.rupture.map(|r| blip(r.at, "hazard"));
        let objective = self.mission_status().and_then(|m| m.waypoint);
        let objective = objective.map(|p| blip(Vec3::from(p), "objective"));
        leak.into_iter().chain(props).chain(bots).chain(objective).collect()
    }

    fn scanned_target(&self) -> Option<ScannedTarget> {
        let aim = self.aim?;
        let describe = |asset: AssetKey, label: Option<&str>, prompt, secondary_prompt, hp: Option<(f32, f32)>| {
            let meta = &self.manifest.assets[&asset];
            ScannedTarget {
                entity_id: aim.id,
                label: label.unwrap_or(&meta.label).to_string(),
                prompt,
                secondary_prompt,
                simready_id: meta.simready_id.clone(),
                material: meta.material.clone(),
                mass_kg: meta.mass_kg,
                dimensions: meta.dimensions,
                hp: hp.map(|(hp, _)| hp.ceil() as i32),
                max_hp: hp.map(|(_, max)| max.ceil() as i32),
            }
        };
        if aim.enemy {
            let e = self.enemies.iter().find(|e| e.id == aim.id)?;
            let status = if e.stun > 0.0 {
                "FROZEN"
            } else if e.slowed {
                "HOSTILE, blinded by floodlight"
            } else {
                match e.kind {
                    BotKind::Scout | BotKind::Heavy => "HOSTILE",
                    BotKind::EmpDrone => "HOSTILE, drains turrets and jams lights",
                    BotKind::ArcStalker => "HOSTILE, melts barricades: freeze it with CO2",
                    BotKind::MicroRover => "HOSTILE, rushes the generator in a blackout",
                }
            };
            let hp = Some((e.hp, e.max_hp));
            return Some(describe(e.asset(), Some(e.name()), status.to_string(), None, hp));
        }
        let e = self.world.get(aim.id)?;
        let (prompt, secondary) = if aim.dist <= REACH {
            self.prompts(e)
        } else {
            (format!("{:.0}m away", aim.dist), None)
        };
        let hp = (e.max_hp > 0.0).then_some((e.hp, e.max_hp));
        Some(describe(e.asset, e.label, prompt, secondary, hp))
    }

    fn prompts(&self, e: &Entity) -> (String, Option<String>) {
        let tool = self.active_slot <= 2;
        let prompt = match e.kind {
            EntityKind::GeneratorMain => {
                let inject = tool && self.resources.batteries > 0 && self.beacon_armed();
                let gain = match self.mission {
                    Some(_) => "[RMB] Inject battery (beacon +25% faster)".to_string(),
                    None => format!("[RMB] Inject battery (+{BATTERY_BEACON:.0}% beacon)"),
                };
                return (
                    format!("[E] Refuel ({} cans)", self.resources.fuel_cans),
                    inject.then_some(gain),
                );
            }
            EntityKind::Breaker if self.hazards.on_fire() => "[E] SMOTHER FIRE".to_string(),
            EntityKind::Breaker if self.exploring() && self.power.fuel < RESTART_FUEL => {
                "Refuel the generator first".to_string()
            }
            EntityKind::Breaker if self.extraction_ready() => "[E] START EXTRACTION".to_string(),
            EntityKind::Breaker if self.power.tripped => "[E] RESET BREAKER".to_string(),
            EntityKind::Breaker => "Breaker nominal".to_string(),
            EntityKind::Siren | EntityKind::Vending if e.cooldown > 0.0 => {
                format!("Recharging: {:.0}s", e.cooldown.ceil())
            }
            EntityKind::Siren => "[E] Sound siren (lures bots 11s)".to_string(),
            EntityKind::Vending if !self.power.online() => "No power".to_string(),
            EntityKind::Vending => "[E] Espresso (+18 HP, +60 stamina)".to_string(),
            EntityKind::Workbench => "[E] Refine 18 scrap into 8 circuits".to_string(),
            EntityKind::LootCrate => "[E] Salvage".to_string(),
            EntityKind::PickupMedkit
            | EntityKind::PickupBattery
            | EntityKind::PickupFuel
            | EntityKind::PickupScrap => "[E] Pick up".to_string(),
            EntityKind::Drum if e.fuse.is_some() => "ABOUT TO BLOW".to_string(),
            EntityKind::Drum => {
                return (
                    "[E] Open valve (2.5s fuse)".to_string(),
                    tool.then(|| "[LMB] Detonate now".to_string()),
                )
            }
            EntityKind::Extinguisher => "[E] Release CO2 (freezes bots)".to_string(),
            EntityKind::ChargerDock => "[LMB] Smash (+24 circuits, +12% beacon)".to_string(),
            EntityKind::BuiltStructure => {
                let powered = e.built.as_ref().filter(|b| recipe_for(b.kind).power_delta != 0);
                let main = match powered {
                    Some(b) if b.enabled => "[E] Switch off",
                    Some(_) => "[E] Switch on",
                    None => "[LMB] Repair with drill",
                };
                let main = match &e.built {
                    Some(b) if b.charge < 1.0 => format!("{main} (charge {:.0}%)", b.charge * 100.0),
                    _ => main.to_string(),
                };
                return (main, tool.then(|| "[RMB] Recycle (50% refund)".to_string()));
            }
            EntityKind::Interlock => match (&self.mission, e.interlock) {
                (_, Some(lock)) if lock.released => "Interlock released",
                (Some(m), _) if m.stage < 3 => "Interlock on standby (Stage 3)",
                _ if !self.power.online() => "Interlock needs grid power",
                _ => "[E] RELEASE INTERLOCK",
            }
            .to_string(),
            EntityKind::Decor => "SimReady asset".to_string(),
        };
        (prompt, None)
    }
}

#[cfg(test)]
mod tests {
    use super::factory::{CRYO_STUN, DRUM_RADIUS, TURRET_DAMAGE};
    use super::world::{facing, HALF_SIZE, STEP_HEIGHT};
    use super::*;
    use std::path::Path;

    pub(super) const DT: f32 = 1.0 / 60.0;

    pub(super) fn sim() -> GameSim {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let mut sim = GameSim::new_endless(&assets).expect("manifest loads");
        sim.start_game();
        sim
    }

    /// Sim with ample resources and the wave clock pushed out of the way.
    pub(super) fn sandbox() -> GameSim {
        let mut s = sim();
        s.resources.scrap = 1000;
        s.resources.circuits = 1000;
        s.director.timer = 1e6;
        s
    }

    pub(super) fn run(sim: &mut GameSim, seconds: f32) -> Vec<SoundEvent> {
        run_with(sim, seconds, &InputState::default())
    }

    pub(super) fn run_with(sim: &mut GameSim, seconds: f32, held: &InputState) -> Vec<SoundEvent> {
        let mut sounds = Vec::new();
        for _ in 0..(seconds / DT).round() as usize {
            sounds.extend(sim.step(DT, &mut held.clone()));
        }
        sounds
    }

    /// Stand in the open and build a slot; returns the new entity's id.
    pub(super) fn build(sim: &mut GameSim, slot: u8, pos: [f32; 3], yaw: f32) -> u32 {
        sim.set_camera_pose(pos, yaw, 0.0);
        sim.select_slot(slot);
        assert!(sim.try_build_at_preview(), "slot {slot} builds at {pos:?}");
        sim.world.entities.last().unwrap().id
    }

    pub(super) fn look_at(sim: &mut GameSim, from: Vec3, target: Vec3) {
        let d = (target - from).normalize();
        sim.set_camera_pose(from.to_array(), (-d.x).atan2(-d.z), d.y.asin());
    }

    /// Aim at an entity from 1.5m beyond its footprint, along +Z.
    pub(super) fn approach(sim: &mut GameSim, id: u32) {
        let e = sim.world.get(id).unwrap();
        let (target, half) = (e.center(), e.half);
        let from = Vec3::new(target.x, EYE_HEIGHT, target.z + half.y + 1.5);
        look_at(sim, from, target);
        assert_eq!(sim.aim.map(|a| a.id), Some(id), "aim lands on the intended entity");
    }

    pub(super) fn press_interact(sim: &mut GameSim) -> Vec<SoundEvent> {
        let mut input = InputState {
            interact_pressed: true,
            ..Default::default()
        };
        let sounds = sim.step(DT, &mut input);
        assert!(!input.interact_pressed, "edges are consumed");
        sounds
    }

    pub(super) fn id_of(sim: &GameSim, kind: EntityKind) -> u32 {
        sim.world.first(kind).unwrap().id
    }

    #[test]
    fn manifest_has_every_asset_and_missing_file_is_an_error() {
        let s = sim();
        assert_eq!(s.manifest.assets.len(), 26);
        for key in AssetKey::ALL {
            assert_eq!(s.manifest.assets[&key].key, key);
        }
        assert!(GameSim::new(Path::new("/nonexistent")).is_err());
    }

    #[test]
    fn world_places_every_asset() {
        let s = sim();
        for key in AssetKey::ALL {
            assert!(s.world.alive().any(|e| e.asset == key), "{key:?} is placed");
        }
        assert_eq!(s.world.alive().filter(|e| e.asset == AssetKey::Rack).count(), 6);
        assert_eq!(s.world.alive().filter(|e| e.kind == EntityKind::ChargerDock).count(), 3);
    }

    #[test]
    fn world_solids_never_overlap() {
        let s = sim();
        let solids: Vec<_> = s.world.alive().filter(|e| e.solid).collect();
        for (i, a) in solids.iter().enumerate() {
            assert!(a.max().x <= HALF_SIZE && a.min().x >= -HALF_SIZE, "{:?} in bounds", a.asset);
            assert!(a.max().z <= HALF_SIZE && a.min().z >= -HALF_SIZE, "{:?} in bounds", a.asset);
            for b in &solids[i + 1..] {
                assert!(
                    !a.overlaps(b.min(), b.max()),
                    "{:?} at {} overlaps {:?} at {}",
                    a.asset, a.pos, b.asset, b.pos
                );
            }
        }
        // Loose items must be reachable, i.e. not buried in a machine (racks are open).
        for item in s.world.alive().filter(|e| !e.solid) {
            for b in solids.iter().filter(|b| b.asset != AssetKey::Rack) {
                assert!(
                    !item.overlaps(b.min(), b.max()),
                    "{:?} at {} is inside {:?}",
                    item.asset, item.pos, b.asset
                );
            }
        }
    }

    #[test]
    fn player_spawns_clear_and_facing_the_generator() {
        let mut s = sim();
        assert_eq!(s.player.pos, Vec3::new(0.0, 1.72, 4.5));
        assert!(s.world.circle_free(s.player.pos, PLAYER_RADIUS));
        run(&mut s, 0.5);
        assert!((s.player.pos - Vec3::new(0.0, 1.72, 4.5)).length() < 1e-3);
        // Tilt down slightly: the generator is shorter than eye level.
        s.set_camera_pose([0.0, 1.72, 4.5], 0.0, -0.15);
        let scanned = s.build_hud_snapshot(60, false, "test").scanned.unwrap();
        let meta = &s.manifest.assets[&AssetKey::Generator];
        assert_eq!(scanned.simready_id, meta.simready_id);
        assert_eq!(scanned.mass_kg, meta.mass_kg);
        assert_eq!(scanned.dimensions, meta.dimensions);
        assert_eq!(scanned.max_hp, Some(500));
    }

    #[test]
    fn view_and_movement_conventions() {
        let mut s = sandbox();
        s.set_camera_pose([10.0, 1.72, 0.0], 0.0, 0.0);
        run_with(&mut s, 0.3, &InputState { forward: true, ..Default::default() });
        assert!(s.player.pos.z < -1.0 && (s.player.pos.x - 10.0).abs() < 1e-3);
        s.set_camera_pose([10.0, 1.72, 0.0], 0.0, 0.0);
        run_with(&mut s, 0.3, &InputState { right: true, ..Default::default() });
        assert!(s.player.pos.x > 11.0);
        // Positive yaw turns left; moving the mouse right turns right.
        assert!(view_dir(0.5, 0.0).x < 0.0);
        let yaw = s.player.yaw;
        s.step(DT, &mut InputState { mouse_dx: 50.0, ..Default::default() });
        assert!(s.player.yaw < yaw);
    }

    #[test]
    fn left_stick_moves_in_proportion_and_blends_with_keys() {
        let travel = |held: InputState| {
            let mut s = sandbox();
            s.set_camera_pose([10.0, 1.72, 0.0], 0.0, 0.0);
            run_with(&mut s, 0.3, &held);
            Vec2::new(s.player.pos.x - 10.0, s.player.pos.z)
        };
        let forward = InputState { forward: true, ..Default::default() };
        let keys = travel(forward.clone());
        let full = travel(InputState { move_z: 1.0, ..Default::default() });
        assert!((keys - full).length() < 1e-4, "full tilt matches W");
        let half = travel(InputState { move_z: 0.5, ..Default::default() });
        assert!((half.y - full.y * 0.5).abs() < 1e-3);
        assert!(travel(InputState { move_x: 1.0, ..Default::default() }).x > 1.0);
        let both = travel(InputState { move_z: 1.0, ..forward.clone() });
        assert!((both - full).length() < 1e-4, "stick and key together are no faster");
        let opposed = travel(InputState { move_z: -1.0, ..forward });
        assert!(opposed.length() < 1e-4);
        assert_eq!(travel(InputState::default()), Vec2::ZERO);
    }

    #[test]
    fn right_stick_looks_at_a_rate_independent_of_frame_time() {
        let turn = |dt: f32, steps: usize| {
            let mut s = sandbox();
            let mut held = InputState { look_x: 1.0, look_y: 0.5, ..Default::default() };
            for _ in 0..steps {
                s.step(dt, &mut held); // axes stay held across steps
            }
            (s.player.yaw, s.player.pitch)
        };
        let (yaw, pitch) = turn(1.0 / 60.0, 30);
        assert!((yaw + STICK_YAW_RATE * 0.5).abs() < 1e-3, "right turns right");
        assert!((pitch - STICK_PITCH_RATE * 0.25).abs() < 1e-3, "up looks up");
        let (slow_yaw, slow_pitch) = turn(0.1, 5);
        assert!((yaw - slow_yaw).abs() < 1e-3 && (pitch - slow_pitch).abs() < 1e-3);
        assert_eq!(turn(0.1, 50).1, MAX_PITCH);
    }

    #[test]
    fn rumble_fades_with_distance_and_is_taken_once() {
        let mut s = sandbox();
        s.set_camera_pose([0.0, 1.72, 10.0], 0.0, 0.0);
        s.take_rumble();
        s.sound_at(SoundEvent::Explosion, Vec3::new(0.0, 0.0, 9.0));
        assert_eq!(s.take_rumble(), 1.0);
        assert_eq!(s.take_rumble(), 0.0);
        s.sound_at(SoundEvent::Explosion, Vec3::new(0.0, 0.0, -2.0));
        let mid = s.take_rumble();
        assert!(mid > 0.0 && mid < 1.0);
        s.sound_at(SoundEvent::TurretZap, Vec3::new(0.0, 0.0, -30.0));
        assert_eq!(s.take_rumble(), 0.0);
        s.sound(SoundEvent::Footstep { sprinting: true });
        assert_eq!(s.take_rumble(), 0.0);
    }

    #[test]
    fn score_follows_the_run() {
        let mut s = sandbox();
        assert_eq!(s.stats().score, 0);
        s.stats.bots_destroyed = 4;
        s.stats.bot_points = 4 * 150;
        s.stats.structures_built = 3;
        s.stats.items_salvaged = 2;
        s.director.shift = 3;
        s.beacon = 41.9;
        let playing = 4 * 150 + 3 * 75 + 2 * 35 + 2 * 500 + 41 * 20;
        assert_eq!(s.build_hud_snapshot(60, false, "t").stats.score, playing);
        s.win("done");
        assert_eq!(s.stats().score, playing + 2500);
    }

    #[test]
    fn player_cannot_enter_solids_or_leave_the_floor() {
        let mut s = sandbox();
        for step in 0..16 {
            s.set_camera_pose([0.0, 1.72, 4.5], step as f32 * 0.39, 0.0);
            let held = InputState { forward: true, sprint: true, ..Default::default() };
            for _ in 0..60 {
                run_with(&mut s, 0.1, &held);
                let p = s.player.pos;
                assert!(p.x.abs() <= HALF_SIZE - PLAYER_RADIUS + 1e-3);
                assert!(p.z.abs() <= HALF_SIZE - PLAYER_RADIUS + 1e-3);
                for e in s.world.alive().filter(|e| e.solid && e.top() > s.player.feet() + STEP_HEIGHT) {
                    if e.pos.y < s.player.feet() + PLAYER_HEIGHT {
                        assert!(
                            e.footprint_distance(p) > PLAYER_RADIUS - 0.02,
                            "player at {p} is inside {:?}",
                            e.asset
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn collision_ejects_a_circle_from_inside_a_solid() {
        let s = sim();
        let gen = s.world.first(EntityKind::GeneratorMain).unwrap();
        let out = s.world.resolve_circle(Vec2::new(0.1, -2.4), PLAYER_RADIUS, 0.0, PLAYER_HEIGHT);
        assert!(gen.footprint_distance(Vec3::new(out.x, 0.0, out.y)) >= PLAYER_RADIUS - 1e-3);
    }

    #[test]
    fn jump_leaves_the_ground_and_lands() {
        let mut s = sandbox();
        s.step(DT, &mut InputState { jump: true, ..Default::default() });
        run(&mut s, 0.2);
        assert!(s.player.feet() > 0.5);
        run(&mut s, 1.0);
        assert!(s.player.feet().abs() < 1e-3);
    }

    #[test]
    fn overload_trips_breaker_until_reset_at_panel() {
        let mut s = sandbox();
        // 10 base + 3 * 14 = 52kW against 50kW.
        let turrets: Vec<u32> = [-3.0, 0.0, 3.0]
            .map(|x| build(&mut s, 7, [x, 1.72, 9.0], 0.0))
            .to_vec();
        run(&mut s, 1.0);
        assert_eq!((s.power.generated_kw, s.power.consumed_kw), (50, 52));
        assert!(s.power.online() && !s.power.tripped, "grace period before the trip");
        run(&mut s, 2.0);
        assert!(s.power.tripped && !s.power.online());

        // Shed one turret, then reset at the panel.
        s.world.get_mut(turrets[0]).unwrap().built.as_mut().unwrap().enabled = false;
        run(&mut s, 1.0);
        assert!(s.power.tripped, "shedding load alone does not restore power");
        let breaker = id_of(&s, EntityKind::Breaker);
        approach(&mut s, breaker);
        press_interact(&mut s);
        run(&mut s, 5.0);
        assert!(!s.power.tripped && s.power.online());
        assert_eq!(s.power.consumed_kw, 38);
    }

    #[test]
    fn aux_generator_adds_capacity_and_empty_tank_blacks_out() {
        let mut s = sandbox();
        build(&mut s, 8, [0.0, 1.72, 9.0], 0.0);
        let fuel = s.power.fuel;
        run(&mut s, 1.0);
        assert_eq!(s.power.generated_kw, 90);
        assert!(s.power.fuel < fuel);
        s.power.fuel = 0.001;
        run(&mut s, 0.5);
        assert!(!s.power.online() && !s.power.tripped);
        // Refuelling brings it straight back.
        let gen = id_of(&s, EntityKind::GeneratorMain);
        approach(&mut s, gen);
        press_interact(&mut s);
        run(&mut s, 0.1);
        assert!(s.power.online());
        assert_eq!(s.resources.fuel_cans, 0);
    }

    #[test]
    fn building_checks_cost_and_collision_and_snaps_to_grid() {
        let mut s = sim();
        s.set_camera_pose([0.3, 1.72, 9.4], 0.0, 0.0);
        s.select_slot(3);
        let ghost = s.build_render_frame().ghost.unwrap();
        assert!(ghost.valid);
        assert_eq!(ghost.pos, [0.0, 0.0, 6.0]);
        assert!(s.try_build_at_preview());
        assert_eq!(s.resources.scrap, 45);
        assert_eq!(s.stats.structures_built, 1);
        assert!(!s.try_build_at_preview(), "spot is now occupied");
        assert_eq!(s.resources.scrap, 45);

        s.set_camera_pose([5.0, 1.72, 9.4], 0.0, 0.0);
        s.resources.scrap = 14;
        assert!(!s.try_build_at_preview(), "cannot afford it");
        s.resources.scrap = 500;
        s.set_camera_pose([0.0, 1.72, 1.2], 0.0, 0.0);
        assert!(!s.try_build_at_preview(), "generator is in the way");
        s.select_slot(1);
        assert!(!s.try_build_at_preview() && s.build_render_frame().ghost.is_none());
    }

    #[test]
    fn rotate_turns_the_hologram_a_quarter() {
        let mut s = sandbox();
        s.select_slot(3);
        s.step(DT, &mut InputState { rotate_pressed: true, ..Default::default() });
        let ghost = s.build_render_frame().ghost.unwrap();
        assert!((ghost.rot_y - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    }

    #[test]
    fn turret_turns_to_the_nearest_bot_and_fires() {
        let mut s = sandbox();
        let turret = build(&mut s, 7, [0.0, 1.72, 9.0], 0.0);
        let near = s.spawn_enemy(BotKind::Heavy, Vec3::new(-8.0, 0.0, 9.0));
        let far = s.spawn_enemy(BotKind::Heavy, Vec3::new(14.0, 0.0, 12.0));
        for e in &mut s.enemies {
            e.stun = 100.0;
        }
        let full = s.enemies[0].hp;
        let sounds = run(&mut s, 1.0);
        assert!(sounds.contains(&SoundEvent::TurretZap));
        let hp = |s: &GameSim, id| s.enemies.iter().find(|e| e.id == id).unwrap().hp;
        let shots = (full - hp(&s, near)) / TURRET_DAMAGE;
        assert!(shots >= 1.0 && shots.fract() < 1e-3);
        assert_eq!(hp(&s, far), full);
        let t = s.world.get(turret).unwrap();
        let want = facing(-8.0 - t.pos.x, 9.0 - t.pos.z);
        assert!(enemies::angle_delta(t.rot_y, want).abs() < 0.12);
        assert!(!s.build_render_frame().new_beams.is_empty());
        assert!(s.build_render_frame().new_beams.is_empty(), "beams are delivered once");

        // No power, no shots.
        s.power.tripped = true;
        run(&mut s, 0.1);
        let before = hp(&s, near);
        run(&mut s, 2.0);
        assert_eq!(hp(&s, near), before);
    }

    #[test]
    fn conveyor_and_fabricator_produce_on_schedule() {
        let mut s = sandbox();
        build(&mut s, 5, [0.0, 1.72, 9.0], 0.0);
        let (scrap, circuits) = (s.resources.scrap, s.resources.circuits);
        run(&mut s, 9.3);
        assert_eq!(s.resources.scrap, scrap);
        run(&mut s, 0.4);
        assert_eq!((s.resources.scrap, s.resources.circuits), (scrap + 6, circuits + 2));

        let mut s = sandbox();
        build(&mut s, 6, [0.0, 1.72, 9.0], 0.0);
        let r = s.resources.clone();
        run(&mut s, 16.2);
        assert_eq!(s.resources.medkits, r.medkits + 1);
        run(&mut s, 16.0);
        assert_eq!(s.resources.batteries, r.batteries + 1);
        run(&mut s, 16.0);
        assert_eq!((s.resources.scrap, s.resources.circuits), (r.scrap + 16, r.circuits + 6));
    }

    #[test]
    fn conveyor_cargo_stays_on_the_belt_and_moves() {
        let mut s = sandbox();
        let id = build(&mut s, 5, [0.0, 1.72, 9.0], 0.0);
        let belt = s.world.get(id).unwrap();
        let native = s.manifest.assets[&AssetKey::Conveyor].dimensions;
        for i in 0..=10 {
            let (p, _) = conveyor_cargo_pose(belt, native, i as f32 / 10.0);
            assert!(belt.footprint_distance(p) < 1e-3, "cargo at {p}");
            assert!(p.y > 0.5 && p.y < belt.top());
        }
        let travel = conveyor_cargo_pose(belt, native, 0.0).0 - conveyor_cargo_pose(belt, native, 1.0).0;
        assert!(travel.length() > 1.5);
    }

    #[test]
    fn floodlight_slows_bots_by_45_percent_and_emits_light() {
        let mut s = sandbox();
        let speed = |s: &mut GameSim| {
            s.enemies.clear();
            s.spawn_enemy(BotKind::Scout, Vec3::new(-6.0, 0.0, 9.0));
            let start = s.enemies[0].pos;
            run(s, 0.5);
            flat_distance(s.enemies[0].pos, start)
        };
        s.set_camera_pose([4.0, 1.72, 9.0], 0.0, 0.0);
        let normal = speed(&mut s);
        build(&mut s, 4, [-4.0, 1.72, 9.5], 0.0);
        s.set_camera_pose([4.0, 1.72, 9.0], 0.0, 0.0);
        let slowed = speed(&mut s);
        assert!((slowed / normal - 0.55).abs() < 0.05, "{slowed} vs {normal}");
        let lights = s.build_render_frame().lights;
        assert!(lights.iter().any(|l| l.intensity == 18.0 && l.spot_cos == -1.0));
    }

    #[test]
    fn drums_chain_detonate_and_kill_bots() {
        let mut s = sandbox();
        s.set_camera_pose([0.0, 1.72, 20.0], 0.0, 0.0);
        // Two drums beyond each other's reach from the bot, linked by a chain.
        let drum = |s: &mut GameSim, x: f32| {
            let m = s.manifest.clone();
            s.world
                .spawn(&m, EntityKind::Drum, AssetKey::Drum, Vec3::new(x, 0.0, 2.0), 0.0, 0.95)
                .id
        };
        let first = drum(&mut s, -8.0);
        let second = drum(&mut s, -2.0);
        let bot = s.spawn_enemy(BotKind::Scout, Vec3::new(2.0, 0.0, 2.0));
        s.enemies[0].stun = 100.0;
        assert!(flat_distance(Vec3::new(-8.0, 0.0, 2.0), s.enemies[0].pos) > DRUM_RADIUS + 1.0);
        s.damage_entity(first, 100.0);
        let sounds = run(&mut s, 1.0);
        assert!(sounds.iter().filter(|e| **e == SoundEvent::Explosion).count() >= 2);
        assert!(s.world.get(first).is_none() && s.world.get(second).is_none());
        assert!(s.enemies.iter().all(|e| e.id != bot));
        assert_eq!(s.stats.bots_destroyed, 1);
        let frame = s.build_render_frame();
        assert!(frame.new_particles.iter().any(|p| p.kind == ParticleEventKind::Explosion));
    }

    #[test]
    fn extinguisher_freezes_bots() {
        let mut s = sandbox();
        let id = id_of(&s, EntityKind::Extinguisher);
        let at = s.world.get(id).unwrap().pos;
        s.spawn_enemy(BotKind::Scout, at + Vec3::new(2.0, 0.0, -2.0));
        approach(&mut s, id);
        let sounds = press_interact(&mut s);
        assert!(sounds.contains(&SoundEvent::CryoBlast));
        let frozen_at = s.enemies[0].pos;
        assert!((s.enemies[0].stun - CRYO_STUN).abs() < 0.05);
        run(&mut s, CRYO_STUN - 0.2);
        assert!(flat_distance(s.enemies[0].pos, frozen_at) < 1e-3);
        run(&mut s, 1.0);
        assert!(flat_distance(s.enemies[0].pos, frozen_at) > 0.1);
    }

    #[test]
    fn siren_lures_bots_away_from_the_player() {
        let mut s = sandbox();
        let siren = id_of(&s, EntityKind::Siren);
        approach(&mut s, siren);
        press_interact(&mut s);
        assert!(s.siren_timer > 10.9);
        // Player next to the bot; the bot still leaves for the siren.
        s.set_camera_pose([-10.0, 1.72, 13.0], 0.0, 0.0);
        s.spawn_enemy(BotKind::Scout, Vec3::new(-8.0, 0.0, 13.0));
        run(&mut s, 4.0);
        assert!(flat_distance(s.enemies[0].pos, Vec3::new(0.0, 0.0, 12.0)) < 3.5);
        assert_eq!(s.player.hp, PLAYER_MAX_HP);
    }

    #[test]
    fn vending_workbench_and_dock_rewards() {
        let mut s = sandbox();
        s.player.hp = 50.0;
        s.player.stamina = 10.0;
        // The vending machine and workbench are easiest to reach along their open sides.
        let vending = s.world.first(EntityKind::Vending).unwrap().center();
        look_at(&mut s, vending + Vec3::new(0.0, 0.7, -2.2), vending);
        press_interact(&mut s);
        assert_eq!(s.player.hp, 68.0);
        assert!(s.player.stamina >= 70.0);
        press_interact(&mut s);
        assert_eq!(s.player.hp, 68.0, "cooldown applies");

        let bench = s.world.first(EntityKind::Workbench).unwrap().center();
        look_at(&mut s, bench + Vec3::new(-2.2, 0.6, 0.0), bench);
        let r = s.resources.clone();
        press_interact(&mut s);
        assert_eq!((s.resources.scrap, s.resources.circuits), (r.scrap - 18, r.circuits + 8));

        let dock = s.world.first(EntityKind::ChargerDock).unwrap();
        let (id, at) = (dock.id, dock.center());
        look_at(&mut s, at + Vec3::new(-2.6, 0.8, 0.0), at);
        let (circuits, beacon) = (s.resources.circuits, s.beacon);
        for _ in 0..200 {
            s.step(DT, &mut InputState { primary_pressed: true, ..Default::default() });
        }
        assert!(s.world.get(id).is_none());
        assert_eq!(s.resources.circuits, circuits + 24);
        assert!(s.beacon >= beacon + 12.0);
    }

    #[test]
    fn bots_path_from_every_spawn_to_the_generator_and_can_win() {
        for (x, z) in [(26.3, 8.0), (26.3, 0.0), (26.3, -8.0), (-29.0, -29.0), (0.0, -30.5), (29.0, 29.0)] {
            let mut s = sandbox();
            s.set_camera_pose([-30.0, 1.72, 30.0], 0.0, 0.0);
            assert!(s.world.circle_free(Vec3::new(x, 0.0, z), 0.65), "spawn ({x}, {z}) is clear");
            s.spawn_enemy(BotKind::Heavy, Vec3::new(x, 0.0, z));
            run(&mut s, 45.0);
            let gen = s.world.first(EntityKind::GeneratorMain).unwrap();
            assert!(gen.hp < gen.max_hp, "bot from ({x}, {z}) stuck at {}", s.enemies[0].pos);
        }
        let mut s = sandbox();
        let gen = id_of(&s, EntityKind::GeneratorMain);
        s.damage_entity(gen, 1000.0);
        assert_eq!(s.mode(), GameMode::Gameover);
    }

    #[test]
    fn bots_hurt_the_player_and_separate_from_each_other() {
        let mut s = sandbox();
        for _ in 0..4 {
            s.spawn_enemy(BotKind::Scout, Vec3::new(0.0, 0.0, 9.0));
        }
        run(&mut s, 3.0);
        assert!(s.player.hp < PLAYER_MAX_HP);
        for (i, a) in s.enemies.iter().enumerate() {
            for b in &s.enemies[i + 1..] {
                assert!(flat_distance(a.pos, b.pos) > 0.6);
            }
        }
        run(&mut s, 30.0);
        assert_eq!(s.mode(), GameMode::Gameover);
        s.restart_game();
        assert_eq!(s.mode(), GameMode::Playing);
        assert!(s.enemies.is_empty() && s.player.hp == PLAYER_MAX_HP);
    }

    #[test]
    fn bots_break_through_a_barricade_that_seals_the_route() {
        let mut s = sandbox();
        let id = build(&mut s, 3, [0.0, 1.72, 9.0], 0.0);
        let hp = s.world.get(id).unwrap().hp;
        // Ring the player in so the barricade line is the only way through.
        let m = s.manifest.clone();
        for (x, z, rot) in [
            (-1.6, 5.0, 0.0), (1.6, 5.0, 0.0), (-3.0, 6.0, 1.0), (3.0, 6.0, 1.0),
            (-3.0, 7.6, 1.0), (3.0, 7.6, 1.0), (-3.0, 9.2, 1.0), (3.0, 9.2, 1.0),
            (-1.6, 10.4, 0.0), (0.0, 10.4, 0.0), (1.6, 10.4, 0.0),
        ] {
            let e = s.world.spawn(
                &m, EntityKind::BuiltStructure, AssetKey::Barricade,
                Vec3::new(x, 0.0, z), rot * std::f32::consts::FRAC_PI_2, 1.35,
            );
            (e.hp, e.max_hp) = (220.0, 220.0);
            e.built = Some(world::Built { kind: BuildableType::Barricade, enabled: true, timer: 0.0, cycles: 0, charge: 1.0 });
        }
        s.set_camera_pose([0.0, 1.72, 8.0], 0.0, 0.0);
        s.spawn_enemy(BotKind::Heavy, Vec3::new(0.0, 0.0, 2.0));
        run(&mut s, 6.0);
        let damaged = s.world.get(id).is_none_or(|e| e.hp < hp)
            || s.world.alive().any(|e| e.is_built(BuildableType::Barricade) && e.hp < e.max_hp);
        assert!(damaged, "bot at {} attacks the barricades", s.enemies[0].pos);
    }

    #[test]
    fn bots_leave_a_perched_player_for_the_generator() {
        for kind in [BotKind::Scout, BotKind::Heavy, BotKind::MicroRover] {
            let mut s = sandbox();
            // Middle of one roller bed of the sorting carousel, which bots cannot climb.
            let top = s.world.floor_height(10.92, 7.32, 1.0);
            assert!(top > 0.9, "carousel is under the player");
            s.set_camera_pose([10.92, top + EYE_HEIGHT, 7.32], 0.0, 0.0);
            s.spawn_enemy(kind, Vec3::new(10.0, 0.0, 2.0));
            run(&mut s, 30.0);
            let gen = s.world.first(EntityKind::GeneratorMain).unwrap();
            assert!(gen.hp < gen.max_hp, "{kind:?} idles at {}", s.enemies[0].pos);
        }
    }

    #[test]
    fn jumping_does_not_shake_off_a_bot() {
        let mut s = sandbox();
        s.set_camera_pose([0.0, 1.72, 9.0], 0.0, 0.0);
        s.spawn_enemy(BotKind::Scout, Vec3::new(5.0, 0.0, 9.0));
        run_with(&mut s, 4.0, &InputState { jump: true, ..Default::default() });
        assert!(s.player.hp < PLAYER_MAX_HP);
    }

    #[test]
    fn early_sledge_clicks_are_buffered_briefly() {
        let click = InputState { primary_pressed: true, ..Default::default() };
        // (idle seconds between the two clicks, whether the second one lands)
        for (gap, lands) in [(0.45, true), (0.2, false)] {
            let mut s = sandbox();
            assert!(s.step(DT, &mut click.clone()).contains(&SoundEvent::Swing));
            run(&mut s, gap);
            assert!(!s.step(DT, &mut click.clone()).contains(&SoundEvent::Swing), "still cooling down");
            let swings = run(&mut s, 1.0).iter().filter(|e| **e == SoundEvent::Swing).count();
            assert_eq!(swings, usize::from(lands), "clicked {gap}s after the first swing");
        }
    }

    #[test]
    fn five_shifts_spawn_escalating_waves_then_victory() {
        let mut s = sim();
        s.set_camera_pose([-30.0, 1.72, 30.0], 0.0, 0.0);
        let mut previous = 0;
        for shift in 1..=MAX_SHIFTS {
            assert_eq!((s.director.shift, s.director.phase), (shift, ShiftPhase::Prep));
            s.director.timer = 0.01;
            run(&mut s, 0.05);
            assert_eq!(s.director.phase, ShiftPhase::Wave);
            let wave = enemies::wave_composition(shift);
            let total: usize = wave.iter().map(|w| w.1).sum();
            assert!(total > previous);
            previous = total;

            let mut seen = Vec::new();
            for _ in 0..2000 {
                run(&mut s, 0.1);
                seen.extend(std::mem::take(&mut s.enemies).iter().map(|e| e.kind));
                if s.director.phase != ShiftPhase::Wave {
                    break;
                }
            }
            for (kind, count) in wave {
                assert_eq!(seen.iter().filter(|k| **k == kind).count(), count, "{kind:?} in shift {shift}");
            }
        }
        assert_eq!(s.mode(), GameMode::Victory);
        assert_eq!(s.build_hud_snapshot(60, false, "t").shift.phase, ShiftPhase::Victory);
    }

    #[test]
    fn salvaged_crates_restock_next_shift() {
        let mut s = sandbox();
        let id = id_of(&s, EntityKind::LootCrate);
        let before = s.world.alive().filter(|e| e.kind == EntityKind::LootCrate).count();
        s.salvage_crate(id);
        assert!(s.world.get(id).is_none());
        s.world.restock(|_| false);
        assert!(s.world.get(id).is_some());
        assert_eq!(s.world.alive().filter(|e| e.kind == EntityKind::LootCrate).count(), before);
    }

    #[test]
    fn beacon_reaches_victory_with_batteries() {
        let mut s = sandbox();
        s.resources.batteries = 13;
        for _ in 0..13 {
            s.inject_battery();
        }
        assert_eq!(s.mode(), GameMode::Victory);
    }

    #[test]
    fn frame_is_finite_and_light_budget_holds() {
        let mut s = sandbox();
        for i in 0..20 {
            s.spawn_test_bot(i % 3 == 0);
        }
        s.siren_timer = 5.0;
        run(&mut s, 0.5);
        let frame = s.build_render_frame();
        assert!(frame.lights.len() <= MAX_LIGHTS);
        assert_eq!(frame.lights.iter().filter(|l| l.spot_cos > 0.0).count(), 1);
        assert!(frame.instances.iter().all(|i| i.pos.iter().all(|v| v.is_finite()) && i.target_height > 0.0));
        assert!(frame.hp_bars.len() >= 20);
    }

    #[test]
    fn pause_freezes_and_title_orbits() {
        let mut s = sim();
        s.pause_game();
        let t = s.director.timer;
        run(&mut s, 1.0);
        assert_eq!(s.director.timer, t);
        s.resume_game();
        run(&mut s, 1.0);
        assert!(s.director.timer < t);

        s.mode = GameMode::Title;
        let a = s.build_render_frame();
        run(&mut s, 1.0);
        let b = s.build_render_frame();
        assert!(a.is_title && a.camera_pos != b.camera_pos);
        // The title camera's yaw and pitch agree with its look-at point.
        let to = (Vec3::from(b.title_look_at) - Vec3::from(b.camera_pos)).normalize();
        assert!((view_dir(b.camera_yaw, b.camera_pitch) - to).length() < 1e-3);
    }
}
