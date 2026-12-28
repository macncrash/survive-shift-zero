//! Rogue bots: navigation, combat, loot and the five-shift wave director.

use super::world::{facing, World, HALF_SIZE, STEP_HEIGHT};
use super::{GameSim, PLAYER_RADIUS};
use crate::types::{
    AssetKey, BeamEvent, BotKind, BuildableType, EntityKind, GameMode, ParticleEventKind, ShiftPhase,
    SoundEvent,
};
use glam::{Vec2, Vec3};
use rand::Rng;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

pub const MAX_SHIFTS: u32 = 5;
const FIRST_PREP: f32 = 40.0;
const PREP: f32 = 30.0;
const MAX_ACTIVE_BOTS: usize = 18;
/// Campaign bots enter at least this far from the player.
const FAIR_DISTANCE: f32 = 12.0;
/// A patrolling bot this close to a stop goes on to the next.
const PATROL_STOP: f32 = 3.0;
const AGGRO_RANGE: f32 = 13.0;
pub const FLOODLIGHT_RANGE: f32 = 7.5;
const FLOODLIGHT_SPEED: f32 = 0.55;
/// Drawn and simulated height of a scout, tall enough to spot on the open floor.
pub const SCOUT_HEIGHT: f32 = 0.36;
/// How far above its own height a bot can strike.
const STRIKE_LIFT: f32 = 0.6;
/// A player standing on something taller than this is not worth chasing: bots cannot climb.
const PERCH_HEIGHT: f32 = 0.75;

/// Underside of a hovering drone, which puts its body level with the player's eyes.
const HOVER_HEIGHT: f32 = 1.5;
/// Climb and fall speed of a drone. A frozen one drops to the floor.
const HOVER_RATE: f32 = 2.5;
/// Drones drain turrets and jam the flashlight within this range...
pub const EMP_RANGE: f32 = 9.0;
/// ...and settle this close to the turret they are after.
const EMP_STANDOFF: f32 = 3.0;
/// Extra flashlight battery used per second right beside a drone.
const EMP_BATTERY_DRAIN: f32 = 3.0;
/// Seconds clear of interference before the player is warned about it again.
pub const EMP_ALERT_QUIET: f32 = 8.0;
const EMP_COLOR: [f32; 3] = [0.75, 0.35, 1.0];
/// Stalkers slip between the two rows of racks before they attack.
pub const FLANK_AISLE: Vec3 = Vec3::new(0.0, 0.0, -19.5);
/// Stalker torch damage per strike against barricades.
pub const MELT_DAMAGE: f32 = 44.0;
const WELD_COLOR: [f32; 3] = [0.6, 0.85, 1.0];
pub const PACK_SIZE: usize = 4;
/// Rovers run this much faster while the grid is down.
const BLACKOUT_RUSH: f32 = 1.35;
/// Coolant takes the grip out of tracks and wheels.
const SLICK_SPEED: f32 = 0.6;

/// Fixed numbers of an archetype.
struct BotSpec {
    asset: AssetKey,
    name: &'static str,
    height: f32,
    radius: f32,
    /// Half width of the hit box. Low, wide bots are padded to cover the whole chassis.
    reach: f32,
    hp: f32,
    speed: f32,
    damage: f32,
    attack_interval: f32,
    /// Distance at which the player becomes the target.
    aggro: f32,
    /// Response to being knocked back.
    knock: f32,
    points: u32,
    scrap: (i32, i32),
    loot_chance: f64,
}

impl BotKind {
    fn spec(self) -> &'static BotSpec {
        match self {
            BotKind::Scout => &BotSpec {
                asset: AssetKey::ScoutBot,
                name: "Autonomous Scout Bot",
                height: SCOUT_HEIGHT,
                radius: 0.55,
                reach: 0.68,
                hp: 55.0,
                speed: 3.1,
                damage: 8.0,
                attack_interval: 0.9,
                aggro: AGGRO_RANGE,
                knock: 1.0,
                points: 150,
                scrap: (5, 9),
                loot_chance: 0.22,
            },
            BotKind::Heavy => &BotSpec {
                asset: AssetKey::HeavyBot,
                name: "Heavy Loader Bot",
                height: 2.2,
                radius: 0.65,
                reach: 0.75,
                hp: 240.0,
                speed: 1.8,
                damage: 24.0,
                attack_interval: 1.6,
                aggro: AGGRO_RANGE,
                knock: 0.3,
                points: 150,
                scrap: (16, 24),
                loot_chance: 0.9,
            },
            BotKind::EmpDrone => &BotSpec {
                asset: AssetKey::ScoutBot,
                name: "EMP Disruptor Drone",
                height: 0.2,
                radius: 0.5,
                reach: 0.6,
                hp: 80.0,
                speed: 3.4,
                damage: 6.0,
                attack_interval: 1.2,
                aggro: f32::INFINITY,
                knock: 1.0,
                points: 250,
                scrap: (8, 14),
                loot_chance: 0.6,
            },
            BotKind::ArcStalker => &BotSpec {
                asset: AssetKey::Welder,
                name: "Arc Welder Stalker",
                height: 0.95,
                radius: 0.6,
                reach: 0.7,
                hp: 130.0,
                speed: 2.7,
                damage: 9.0,
                attack_interval: 0.5,
                aggro: 6.0,
                knock: 0.6,
                points: 350,
                scrap: (12, 20),
                loot_chance: 0.6,
            },
            BotKind::MicroRover => &BotSpec {
                asset: AssetKey::ScoutBot,
                name: "Swarm Micro-Rover",
                height: 0.15,
                radius: 0.32,
                reach: 0.42,
                hp: 22.0,
                speed: 4.2,
                damage: 4.0,
                attack_interval: 0.7,
                aggro: AGGRO_RANGE,
                knock: 1.4,
                points: 60,
                scrap: (2, 4),
                loot_chance: 0.05,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct Enemy {
    pub id: u32,
    pub kind: BotKind,
    pub pos: Vec3,
    pub rot_y: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub stun: f32,
    pub flash: f32,
    pub slowed: bool,
    /// A stalker still on its way to the aisles.
    pub flanking: bool,
    /// Leg of the patrol route a bot is on, in a campaign.
    patrol: usize,
    knock: Vec2,
    attack_cd: f32,
}

impl Enemy {
    pub fn asset(&self) -> AssetKey {
        self.kind.spec().asset
    }

    pub fn name(&self) -> &'static str {
        self.kind.spec().name
    }

    pub fn radius(&self) -> f32 {
        self.kind.spec().radius
    }

    pub fn height(&self) -> f32 {
        self.kind.spec().height
    }

    pub fn flying(&self) -> bool {
        self.kind == BotKind::EmpDrone
    }

    /// Share of a turret's arc that gets through. Drones are hardened against it.
    pub fn arc_damage(&self) -> f32 {
        if self.flying() {
            0.5
        } else {
            1.0
        }
    }

    pub fn center(&self) -> Vec3 {
        self.pos + Vec3::Y * (self.height() * 0.5)
    }

    /// Hit box used by the scanner and tools.
    pub fn hit_box(&self) -> (Vec3, Vec3) {
        let r = self.kind.spec().reach;
        // A drone's box also covers the rotors above and the emitter below it.
        let (below, above) = if self.flying() { (0.2, 0.5) } else { (0.0, self.height().max(0.6)) };
        (
            self.pos - Vec3::new(r, below, r),
            self.pos + Vec3::new(r, above, r),
        )
    }
}

// ---- Navigation ------------------------------------------------------------------------------

const CELLS: usize = (HALF_SIZE as usize) * 2;
const NAV_RADIUS: f32 = 0.6;

fn cell_of(p: Vec3) -> (usize, usize) {
    let f = |v: f32| ((v + HALF_SIZE).max(0.0) as usize).min(CELLS - 1);
    (f(p.x), f(p.z))
}

fn cell_center(x: usize, z: usize) -> Vec2 {
    Vec2::new(x as f32 + 0.5 - HALF_SIZE, z as f32 + 0.5 - HALF_SIZE)
}

/// Eight neighbours of a cell as (x, z, diagonal).
fn neighbours(x: usize, z: usize) -> impl Iterator<Item = (usize, usize, bool)> {
    (-1i32..=1).flat_map(move |dz| {
        (-1i32..=1).filter_map(move |dx| {
            let (nx, nz) = (x as i32 + dx, z as i32 + dz);
            let inside = (0..CELLS as i32).contains(&nx) && (0..CELLS as i32).contains(&nz);
            ((dx, dz) != (0, 0) && inside).then_some((nx as usize, nz as usize, dx != 0 && dz != 0))
        })
    })
}

/// Travel cost to the nearest target from every cell on a 1m grid.
pub struct FlowField {
    cost: Vec<u32>,
}

impl FlowField {
    pub fn new(world: &World, target: Vec3) -> Self {
        Self::to_any(world, &[target], 0.0)
    }

    /// Field toward the nearest of `targets` for a bot travelling at `altitude`.
    fn to_any(world: &World, targets: &[Vec3], altitude: f32) -> Self {
        let flying = altitude > 0.0;
        // Built structures can be smashed, so they are expensive rather than impassable.
        // Fixed obstacles cost far more but stay finite, so a field always has a gradient.
        let mut enter = vec![10u32; CELLS * CELLS];
        for e in world.alive().filter(|e| e.solid && e.top() > altitude + STEP_HEIGHT && e.pos.y < altitude + 1.0) {
            let extra = if e.built.is_some() && !flying { 120 } else { 3000 };
            let (x0, z0) = cell_of(e.min() - Vec3::splat(1.0));
            let (x1, z1) = cell_of(e.max() + Vec3::splat(1.0));
            for z in z0..=z1 {
                for x in x0..=x1 {
                    let c = cell_center(x, z);
                    if e.footprint_distance(Vec3::new(c.x, 0.0, c.y)) < NAV_RADIUS {
                        let slot = &mut enter[z * CELLS + x];
                        *slot = (*slot).max(10 + extra);
                    }
                }
            }
        }

        let mut cost = vec![u32::MAX; CELLS * CELLS];
        let mut heap = BinaryHeap::new();
        for target in targets {
            let (tx, tz) = cell_of(*target);
            heap.push(Reverse((0u32, tx, tz)));
            cost[tz * CELLS + tx] = 0;
        }
        while let Some(Reverse((c, x, z))) = heap.pop() {
            if c > cost[z * CELLS + x] {
                continue;
            }
            for (nx, nz, diagonal) in neighbours(x, z) {
                let mut step = enter[nz * CELLS + nx];
                if diagonal {
                    // Cutting a corner is as costly as its worst side.
                    step = step.max(enter[z * CELLS + nx]).max(enter[nz * CELLS + x]);
                    step = step * 14 / 10;
                }
                let next = c + step;
                if next < cost[nz * CELLS + nx] {
                    cost[nz * CELLS + nx] = next;
                    heap.push(Reverse((next, nx, nz)));
                }
            }
        }
        FlowField { cost }
    }

    /// Unit direction toward the cheapest neighbouring cell; zero at the target.
    pub fn direction(&self, p: Vec3) -> Vec2 {
        let (x, z) = cell_of(p);
        let mut best = (self.cost[z * CELLS + x], x, z);
        for (nx, nz, _) in neighbours(x, z) {
            best = best.min((self.cost[nz * CELLS + nx], nx, nz));
        }
        if (best.1, best.2) == (x, z) {
            return Vec2::ZERO;
        }
        (cell_center(best.1, best.2) - Vec2::new(p.x, p.z)).normalize_or_zero()
    }
}

/// Navigation fields, refreshed a few times per second.
#[derive(Default)]
pub struct Navigation {
    timer: f32,
    player: Option<FlowField>,
    generator: Option<FlowField>,
    siren: Option<FlowField>,
    /// Through the air to the nearest turret, or to the player without one.
    drone: Option<FlowField>,
    aisle: Option<FlowField>,
    barricade: Option<FlowField>,
    /// One per stop of the patrol route, set while a bot is heading there.
    patrol: Vec<Option<FlowField>>,
}

// ---- Wave director ---------------------------------------------------------------------------

pub struct Director {
    pub shift: u32,
    pub phase: ShiftPhase,
    /// Seconds left while in prep, seconds elapsed during a wave.
    pub timer: f32,
    /// Bots still to spawn this wave, last one first.
    pub queue: Vec<BotKind>,
    spawn_cd: f32,
    /// Where the current rover pack is entering, and how many are still to come.
    pack: (Vec3, usize),
}

impl Director {
    pub fn new() -> Self {
        Director {
            shift: 1,
            phase: ShiftPhase::Prep,
            timer: FIRST_PREP,
            queue: Vec::new(),
            spawn_cd: 0.0,
            pack: (Vec3::ZERO, 0),
        }
    }
}

/// How many of each archetype a shift fields. Every shift is larger than the one before.
pub fn wave_composition(shift: u32) -> [(BotKind, usize); 5] {
    let s = shift as usize;
    let from = |first: usize, n: usize| if s >= first { n } else { 0 };
    [
        (BotKind::Scout, 4 + s),
        (BotKind::Heavy, s.saturating_sub(1) + usize::from(shift == MAX_SHIFTS)),
        (BotKind::EmpDrone, from(2, 1) + from(4, 1)),
        (BotKind::ArcStalker, from(3, 1) + from(5, 1)),
        (BotKind::MicroRover, PACK_SIZE * (from(2, 1) + from(4, 1))),
    ]
}

/// Spawn order for a shift, last one first: scouts with the others spread evenly among them.
fn wave_queue(shift: u32) -> Vec<BotKind> {
    let mut queue = Vec::new();
    for (kind, count) in wave_composition(shift) {
        if kind == BotKind::Scout {
            queue = vec![kind; count];
            continue;
        }
        // Packs stay together.
        let size = if kind == BotKind::MicroRover { PACK_SIZE } else { 1 };
        let groups = count / size;
        for i in 0..groups {
            let at = (i + 1) * queue.len() / (groups + 1);
            queue.splice(at..at, vec![kind; size]);
        }
    }
    queue
}

impl GameSim {
    pub(super) fn update_director(&mut self, dt: f32) {
        match self.director.phase {
            ShiftPhase::Prep => {
                self.director.timer -= dt;
                if self.director.timer <= 0.0 {
                    self.start_wave();
                }
            }
            ShiftPhase::Wave => {
                self.director.timer += dt;
                self.director.spawn_cd -= dt;
                if self.director.spawn_cd <= 0.0 && self.enemies.len() < MAX_ACTIVE_BOTS {
                    if let Some(kind) = self.director.queue.pop() {
                        self.spawn_from_queue(kind);
                    }
                }
                if self.director.queue.is_empty() && self.enemies.is_empty() {
                    self.finish_shift();
                }
            }
            ShiftPhase::Victory | ShiftPhase::Gameover => {}
        }
    }

    pub(super) fn start_wave(&mut self) {
        self.director.queue = wave_queue(self.director.shift);
        self.director.phase = ShiftPhase::Wave;
        self.director.timer = 0.0;
        self.director.spawn_cd = 0.5;
        self.sound(SoundEvent::Alarm);
        let text = format!("SHIFT {} LOCKDOWN: rogue bots inbound", self.director.shift);
        self.toast(text, "danger");
    }

    fn finish_shift(&mut self) {
        if self.director.shift >= MAX_SHIFTS {
            self.win("All shifts survived. Extraction is here!");
            return;
        }
        self.director.shift += 1;
        self.director.phase = ShiftPhase::Prep;
        self.director.timer = PREP;
        let player = self.player.pos;
        let enemies = &self.enemies;
        self.world.restock(|e| {
            e.footprint_distance(player) < PLAYER_RADIUS + 0.1
                || enemies.iter().any(|b| e.footprint_distance(b.pos) < b.radius())
        });
        self.toast("Shift cleared. Supplies restocked, prepare defenses", "good");
    }

    pub(super) fn spawn_from_queue(&mut self, kind: BotKind) {
        self.director.spawn_cd = 2.4 - 0.25 * self.director.shift as f32;
        let pos = match kind {
            BotKind::MicroRover => {
                if self.director.pack.1 == 0 {
                    self.director.pack = (self.pick_spawn_point(kind), PACK_SIZE);
                }
                self.director.pack.1 -= 1;
                if self.director.pack.1 > 0 {
                    self.director.spawn_cd = 0.2;
                }
                self.director.pack.0
            }
            _ => self.pick_spawn_point(kind),
        };
        self.spawn_enemy(kind, pos);
    }

    fn pick_spawn_point(&mut self, kind: BotKind) -> Vec3 {
        let player = self.player.pos;
        // A campaign never drops a bot on top of the player.
        let fair = self.mission.is_some();
        let mut docks: Vec<Vec3> = self
            .world
            .alive()
            .filter(|e| e.kind == EntityKind::ChargerDock)
            .map(|e| Vec3::new(e.pos.x - e.half.x - 1.2, 0.0, e.pos.z))
            .collect();
        if fair {
            docks.retain(|p| flat_distance(*p, player) > FAIR_DISTANCE);
        }
        const GATES: [Vec3; 5] = [
            Vec3::new(-29.0, 0.0, -29.0),
            Vec3::new(29.0, 0.0, -29.0),
            Vec3::new(-29.0, 0.0, 29.0),
            Vec3::new(29.0, 0.0, 29.0),
            Vec3::new(0.0, 0.0, -30.5),
        ];
        if kind == BotKind::ArcStalker {
            // The northern gates open onto the racking aisles.
            return [GATES[0], GATES[1], GATES[4]][self.rng.gen_range(0..3)];
        }
        let from_gate = docks.is_empty() || (self.director.shift > 1 && self.rng.gen_bool(0.35));
        if from_gate && fair {
            let far = |g: &Vec3| flat_distance(*g, player);
            GATES.into_iter().max_by(|a, b| far(a).total_cmp(&far(b))).unwrap_or(GATES[0])
        } else if from_gate {
            GATES[self.rng.gen_range(0..GATES.len())]
        } else {
            docks[self.rng.gen_range(0..docks.len())]
        }
    }

    pub(super) fn spawn_enemy(&mut self, kind: BotKind, pos: Vec3) -> u32 {
        // Later shifts field tougher bots.
        let scale = 1.0 + 0.08 * (self.director.shift.saturating_sub(1)) as f32;
        let hp = kind.spec().hp * scale;
        let altitude = if kind == BotKind::EmpDrone { HOVER_HEIGHT } else { 0.0 };
        let id = self.world.alloc_id();
        self.enemies.push(Enemy {
            id,
            kind,
            pos: pos + Vec3::Y * altitude,
            rot_y: facing(-pos.x, -pos.z),
            hp,
            max_hp: hp,
            stun: 0.0,
            flash: 0.0,
            slowed: false,
            flanking: kind == BotKind::ArcStalker,
            patrol: id as usize,
            knock: Vec2::ZERO,
            attack_cd: 0.4,
        });
        id
    }

    /// Damage a bot, destroying it at zero HP. Unknown ids are ignored.
    pub(super) fn damage_enemy(&mut self, id: u32, damage: f32, knock: Vec2) {
        let Some(i) = self.enemies.iter().position(|e| e.id == id) else {
            return;
        };
        let e = &mut self.enemies[i];
        e.hp -= damage;
        e.flash = 0.15;
        e.knock += knock * e.kind.spec().knock;
        if e.hp > 0.0 {
            return;
        }
        let dead = self.enemies.swap_remove(i);
        self.stats.bots_destroyed += 1;
        self.stats.bot_points += dead.kind.spec().points;
        self.sound(SoundEvent::BotDestroy);
        self.particle(dead.center(), ParticleEventKind::Explosion, [1.0, 0.45, 0.15]);
        self.particle(dead.center(), ParticleEventKind::Sparks, [1.0, 0.8, 0.4]);
        self.drop_loot(&dead);
    }

    fn drop_loot(&mut self, dead: &Enemy) {
        let spec = dead.kind.spec();
        let ground = if dead.flying() {
            // It may have been over a machine; drop beside it.
            let p = self.world.resolve_circle(Vec2::new(dead.pos.x, dead.pos.z), 0.3, 0.0, 0.5);
            Vec3::new(p.x, self.world.floor_height(p.x, p.y, 0.0), p.y)
        } else {
            dead.pos
        };
        let scrap = self.rng.gen_range(spec.scrap.0..=spec.scrap.1);
        self.world
            .pickup(&self.manifest, EntityKind::PickupScrap, ground)
            .amount = scrap;

        if self.rng.gen_bool(spec.loot_chance) {
            let kind = match self.rng.gen_range(0..3) {
                0 => EntityKind::PickupBattery,
                1 => EntityKind::PickupFuel,
                _ => EntityKind::PickupMedkit,
            };
            let side = ground + Vec3::new(0.7, 0.0, 0.3);
            // Do not strand loot inside a machine.
            let pos = if self.world.circle_free(side, 0.3) { side } else { ground };
            self.world.pickup(&self.manifest, kind, pos);
        }
    }

    /// Positions of drones that are running their emitters.
    pub(super) fn active_drones(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.enemies
            .iter()
            .filter(|e| e.flying() && e.stun <= 0.0)
            .map(|e| e.pos)
    }

    /// Track EMP interference at the player: 0 out of range, 1 beside a drone.
    pub(super) fn update_emp(&mut self, dt: f32) {
        let player = self.player.pos;
        self.emp = self
            .active_drones()
            .map(|p| (1.0 - flat_distance(p, player) / EMP_RANGE).max(0.0))
            .fold(0.0, f32::max);
        if self.emp > 0.0 {
            if self.emp_quiet <= 0.0 {
                self.sound(SoundEvent::EmpPulse);
                self.toast("EMP INTERFERENCE: disruptor drone nearby", "warn");
            }
            self.emp_quiet = EMP_ALERT_QUIET;
        } else {
            self.emp_quiet -= dt;
        }
        if self.player.flashlight_on {
            let drain = EMP_BATTERY_DRAIN * self.emp * dt;
            self.player.flashlight_battery = (self.player.flashlight_battery - drain).max(0.0);
        }
    }

    pub(super) fn update_enemies(&mut self, dt: f32) {
        if self.enemies.is_empty() {
            return;
        }
        let siren_pos = (self.siren_timer > 0.0)
            .then(|| self.world.first(EntityKind::Siren).map(|e| e.pos))
            .flatten();
        let generator = self.world.first(EntityKind::GeneratorMain).map(|e| (e.id, e.pos));
        let turrets: Vec<Vec3> = self
            .world
            .alive()
            .filter(|e| e.is_built(BuildableType::Turret) && e.built.as_ref().is_some_and(|b| b.enabled))
            .map(|e| e.pos)
            .collect();
        let barricades: Vec<(u32, Vec3)> = self
            .world
            .alive()
            .filter(|e| e.is_built(BuildableType::Barricade))
            .map(|e| (e.id, e.pos))
            .collect();
        let route = self.patrol_route();
        self.refresh_navigation(dt, siren_pos, generator.map(|g| g.1), &turrets, &barricades, &route);

        let blackout = !self.power.online();
        let lights: Vec<Vec3> = self.powered_floodlights().collect();
        let bodies: Vec<(Vec3, f32, bool)> =
            self.enemies.iter().map(|e| (e.pos, e.radius(), e.flying())).collect();
        let player = self.player.pos;
        let feet = self.player.feet();
        // Measured at the supporting surface, so merely jumping does not shake off a pursuer.
        let perch = self.world.floor_height(player.x, player.z, feet);
        let mut hits_on_player = 0.0;
        let mut hits_on_world: Vec<(u32, f32, Vec3)> = Vec::new();
        // Arcs from drones and stalkers, as (from, to, stalker).
        let mut arcs: Vec<(Vec3, Vec3, bool)> = Vec::new();

        for (i, e) in self.enemies.iter_mut().enumerate() {
            let spec = e.kind.spec();
            let flying = e.flying();
            let slick = !flying && self.hazards.slick_at(e.pos);
            e.flash = (e.flash - dt).max(0.0);
            e.attack_cd = (e.attack_cd - dt).max(0.0);
            e.slowed = lights.iter().any(|l| flat_distance(*l, e.pos) < FLOODLIGHT_RANGE);

            let mut velocity = e.knock;
            // A shove carries much further on coolant.
            let friction = if slick { 1.5 } else { 6.0 };
            e.knock *= (1.0 - friction * dt).max(0.0);

            let mut altitude = 0.0;
            if e.stun > 0.0 {
                e.stun -= dt;
            } else {
                altitude = if flying { HOVER_HEIGHT } else { 0.0 };
                let radius = spec.radius;
                let to_player = flat_distance(player, e.pos);
                let in_reach = to_player < radius + PLAYER_RADIUS + 0.7;
                let strike_top = e.pos.y + spec.height + STRIKE_LIFT;
                let can_strike = in_reach && feet < strike_top;
                // Bots ignore a player they cannot get at and go for the generator instead.
                let unreachable = !flying && perch > PERCH_HEIGHT && !can_strike;
                let rushing = e.kind == BotKind::MicroRover && blackout;
                let chasing = to_player < spec.aggro && !unreachable && !rushing;
                let mut heading = Vec2::ZERO;
                let mut victim: Option<u32> = None;
                let mut strike_player = false;

                let turret = turrets.iter().copied().filter(|_| flying).min_by(|a, b| {
                    flat_distance(*a, e.pos).total_cmp(&flat_distance(*b, e.pos))
                });
                let barricade = barricades
                    .iter()
                    .filter(|_| e.kind == BotKind::ArcStalker)
                    .min_by(|a, b| flat_distance(a.1, e.pos).total_cmp(&flat_distance(b.1, e.pos)));
                let touching = |id: u32| {
                    self.world
                        .get(id)
                        .is_some_and(|s| s.footprint_distance(e.pos) < radius + 0.45)
                };

                if let Some(siren) = siren_pos {
                    if flat_distance(siren, e.pos) > 2.5 {
                        heading = steer(&self.nav.siren, e.pos, siren);
                    }
                } else if let Some(turret) = turret {
                    let distance = flat_distance(turret, e.pos);
                    if distance > EMP_STANDOFF {
                        heading = steer(&self.nav.drone, e.pos, turret);
                    } else {
                        e.rot_y = facing(turret.x - e.pos.x, turret.z - e.pos.z);
                    }
                    if distance < EMP_RANGE && e.attack_cd <= 0.0 {
                        e.attack_cd = spec.attack_interval;
                        arcs.push((e.center(), turret + Vec3::Y, false));
                    }
                } else if chasing {
                    if in_reach {
                        strike_player = can_strike;
                        e.rot_y = facing(player.x - e.pos.x, player.z - e.pos.z);
                    } else {
                        let field = if flying { &self.nav.drone } else { &self.nav.player };
                        heading = steer(field, e.pos, player);
                    }
                } else if e.flanking {
                    heading = steer(&self.nav.aisle, e.pos, FLANK_AISLE);
                    e.flanking = flat_distance(e.pos, FLANK_AISLE) > 2.0;
                } else if let Some(&(id, pos)) = barricade {
                    if touching(id) {
                        victim = Some(id);
                        e.rot_y = facing(pos.x - e.pos.x, pos.z - e.pos.z);
                    } else {
                        heading = steer(&self.nav.barricade, e.pos, pos);
                    }
                } else if !route.is_empty() {
                    let mut leg = e.patrol % route.len();
                    if flat_distance(route[leg], e.pos) < PATROL_STOP {
                        leg = (leg + 1) % route.len();
                    }
                    e.patrol = leg;
                    heading = steer(self.nav.patrol.get(leg).unwrap_or(&None), e.pos, route[leg]);
                } else if let Some((id, pos)) = generator {
                    if touching(id) {
                        victim = Some(id);
                        e.rot_y = facing(pos.x - e.pos.x, pos.z - e.pos.z);
                    } else {
                        heading = steer(&self.nav.generator, e.pos, pos);
                    }
                }

                // A built structure in the way gets smashed; drones pass overhead.
                if heading != Vec2::ZERO && !flying {
                    victim = self
                        .world
                        .alive()
                        .filter(|b| b.built.is_some() && b.footprint_distance(e.pos) < radius + 0.3)
                        .find(|b| {
                            let nearest = Vec2::new(
                                e.pos.x.clamp(b.pos.x - b.half.x, b.pos.x + b.half.x) - e.pos.x,
                                e.pos.z.clamp(b.pos.z - b.half.y, b.pos.z + b.half.y) - e.pos.z,
                            );
                            nearest.normalize_or_zero().dot(heading) > 0.4
                        })
                        .map(|b| b.id);
                }

                if (strike_player || victim.is_some()) && e.attack_cd <= 0.0 {
                    e.attack_cd = spec.attack_interval;
                    let welder = e.kind == BotKind::ArcStalker;
                    let target = if strike_player {
                        hits_on_player += spec.damage;
                        Some(player - Vec3::Y * 0.5)
                    } else {
                        victim.and_then(|id| self.world.get(id)).map(|s| {
                            let melts = welder && s.is_built(BuildableType::Barricade);
                            let damage = if melts { MELT_DAMAGE } else { spec.damage };
                            hits_on_world.push((s.id, damage, e.center()));
                            s.center()
                        })
                    };
                    if let Some(target) = target.filter(|_| welder || flying) {
                        arcs.push((e.center(), target, welder));
                    }
                }

                // Separation keeps the pack from stacking up.
                let mut push = Vec2::ZERO;
                for (j, (other, other_r, other_flying)) in bodies.iter().enumerate() {
                    let d = Vec2::new(e.pos.x - other.x, e.pos.z - other.z);
                    let gap = radius + other_r + 0.35;
                    if i != j && flying == *other_flying && d.length_squared() < gap * gap {
                        let len = d.length();
                        // Coincident bots separate along an index-dependent direction.
                        let away = if len > 1e-3 { d / len } else { Vec2::from_angle(i as f32 * 2.4) };
                        push += away * (1.0 - len / gap);
                    }
                }
                let desired = (heading + push * 1.4).clamp_length_max(1.0);
                let mut speed = spec.speed;
                if e.slowed {
                    speed *= FLOODLIGHT_SPEED;
                }
                if slick {
                    speed *= SLICK_SPEED;
                }
                if rushing {
                    speed *= BLACKOUT_RUSH;
                }
                velocity += desired * speed;
                if heading != Vec2::ZERO {
                    e.rot_y = turn_toward(e.rot_y, facing(heading.x, heading.y), 7.0 * dt);
                }
            }

            let moved = Vec2::new(e.pos.x, e.pos.z) + velocity * dt;
            // Ground bots collide from floor level even while on top of a low step.
            let base = if flying { e.pos.y } else { 0.0 };
            let p = self.world.resolve_circle(moved, spec.radius, base, spec.height.max(0.5));
            let floor = self.world.floor_height(p.x, p.y, base);
            let y = if flying {
                (e.pos.y + (altitude - e.pos.y).clamp(-HOVER_RATE * dt, HOVER_RATE * dt)).max(floor)
            } else {
                floor
            };
            e.pos = Vec3::new(p.x, y, p.y);
        }

        for (from, to, welder) in arcs {
            let (color, sound) = if welder {
                (WELD_COLOR, SoundEvent::ArcWeld)
            } else {
                (EMP_COLOR, SoundEvent::EmpPulse)
            };
            self.beam(BeamEvent {
                from: from.to_array(),
                to: to.to_array(),
                color,
            });
            self.particle(to, ParticleEventKind::Hit, color);
            self.sound_at(sound, from);
        }
        if hits_on_player > 0.0 {
            self.damage_player(hits_on_player);
        }
        for (id, damage, from) in hits_on_world {
            self.sound_at(SoundEvent::MetalHit { heavy: damage > 20.0 }, from);
            self.particle(from, ParticleEventKind::Hit, [1.0, 0.7, 0.3]);
            self.damage_entity(id, damage);
            if self.mode != GameMode::Playing {
                return;
            }
        }
    }

    fn refresh_navigation(
        &mut self,
        dt: f32,
        siren: Option<Vec3>,
        generator: Option<Vec3>,
        turrets: &[Vec3],
        barricades: &[(u32, Vec3)],
        route: &[Vec3],
    ) {
        self.nav.timer -= dt;
        let siren_changed = siren.is_some() != self.nav.siren.is_some();
        let route_changed = route.len() != self.nav.patrol.len();
        if self.nav.timer > 0.0 && !siren_changed && !route_changed {
            return;
        }
        self.nav.timer = 0.35;
        let world = &self.world;
        let player = self.player.pos;
        self.nav.siren = siren.map(|p| FlowField::new(world, p));
        self.nav.player = Some(FlowField::new(world, player));
        self.nav.generator = generator.map(|p| FlowField::new(world, p));

        // A bot that has just changed legs walks straight until the next refresh.
        let mut legs = vec![false; route.len()];
        if !route.is_empty() {
            self.enemies.iter().for_each(|e| legs[e.patrol % route.len()] = true);
        }
        self.nav.patrol = route
            .iter()
            .zip(legs)
            .map(|(stop, walked)| walked.then(|| FlowField::new(world, *stop)))
            .collect();

        // Archetype fields are only worth their cost while someone follows them.
        let any = |f: fn(&Enemy) -> bool| self.enemies.iter().any(f);
        self.nav.drone = any(Enemy::flying).then(|| {
            let targets = if turrets.is_empty() { &[player][..] } else { turrets };
            FlowField::to_any(world, targets, HOVER_HEIGHT)
        });
        self.nav.aisle = any(|e| e.flanking).then(|| FlowField::new(world, FLANK_AISLE));
        let hunting = !barricades.is_empty() && any(|e| e.kind == BotKind::ArcStalker);
        self.nav.barricade = hunting.then(|| {
            let targets: Vec<Vec3> = barricades.iter().map(|b| b.1).collect();
            FlowField::to_any(world, &targets, 0.0)
        });
    }
}

fn steer(field: &Option<FlowField>, from: Vec3, target: Vec3) -> Vec2 {
    let direct = Vec2::new(target.x - from.x, target.z - from.z);
    if direct.length_squared() < 2.0 {
        return direct.normalize_or_zero();
    }
    let dir = field.as_ref().map_or(Vec2::ZERO, |f| f.direction(from));
    if dir == Vec2::ZERO {
        direct.normalize_or_zero()
    } else {
        dir
    }
}

pub fn flat_distance(a: Vec3, b: Vec3) -> f32 {
    (a.x - b.x).hypot(a.z - b.z)
}

/// Rotate `from` toward `to` by at most `max_step`, taking the short way round.
pub fn turn_toward(from: f32, to: f32, max_step: f32) -> f32 {
    from + angle_delta(from, to).clamp(-max_step, max_step)
}

/// Signed shortest rotation from one angle to another.
pub fn angle_delta(from: f32, to: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (to - from + PI).rem_euclid(TAU) - PI
}
