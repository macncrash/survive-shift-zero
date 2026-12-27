//! Rogue bots: navigation, combat, loot and the five-shift wave director.

use super::world::{facing, World, HALF_SIZE, STEP_HEIGHT};
use super::{GameSim, PLAYER_RADIUS};
use crate::types::{AssetKey, EntityKind, GameMode, ParticleEventKind, ShiftPhase, SoundEvent};
use glam::{Vec2, Vec3};
use rand::Rng;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

pub const MAX_SHIFTS: u32 = 5;
const FIRST_PREP: f32 = 40.0;
const PREP: f32 = 30.0;
const MAX_ACTIVE_BOTS: usize = 18;
const AGGRO_RANGE: f32 = 13.0;
pub const FLOODLIGHT_RANGE: f32 = 7.5;
const FLOODLIGHT_SPEED: f32 = 0.55;
/// Drawn and simulated height of a scout, tall enough to spot on the open floor.
pub const SCOUT_HEIGHT: f32 = 0.36;
/// How far above its own height a bot can strike.
const STRIKE_LIFT: f32 = 0.6;
/// A player standing on something taller than this is not worth chasing: bots cannot climb.
const PERCH_HEIGHT: f32 = 0.75;

#[derive(Debug, Clone)]
pub struct Enemy {
    pub id: u32,
    pub heavy: bool,
    pub pos: Vec3,
    pub rot_y: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub stun: f32,
    pub flash: f32,
    pub slowed: bool,
    knock: Vec2,
    attack_cd: f32,
}

impl Enemy {
    pub fn asset(&self) -> AssetKey {
        if self.heavy {
            AssetKey::HeavyBot
        } else {
            AssetKey::ScoutBot
        }
    }

    pub fn radius(&self) -> f32 {
        if self.heavy {
            0.65
        } else {
            0.55
        }
    }

    pub fn height(&self) -> f32 {
        if self.heavy {
            2.2
        } else {
            SCOUT_HEIGHT
        }
    }

    pub fn center(&self) -> Vec3 {
        self.pos + Vec3::Y * (self.height() * 0.5)
    }

    /// Hit box used by the scanner and tools. Scouts are low and wide, so theirs is padded to
    /// cover the whole chassis.
    pub fn hit_box(&self) -> (Vec3, Vec3) {
        let r = if self.heavy { 0.75 } else { 0.68 };
        (
            self.pos - Vec3::new(r, 0.0, r),
            self.pos + Vec3::new(r, self.height().max(0.6), r),
        )
    }

    fn speed(&self) -> f32 {
        if self.heavy {
            1.8
        } else {
            3.1
        }
    }

    fn damage(&self) -> f32 {
        if self.heavy {
            24.0
        } else {
            8.0
        }
    }

    fn attack_interval(&self) -> f32 {
        if self.heavy {
            1.6
        } else {
            0.9
        }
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

/// Travel cost to a single target from every cell on a 1m grid.
pub struct FlowField {
    cost: Vec<u32>,
}

impl FlowField {
    pub fn new(world: &World, target: Vec3) -> Self {
        // Built structures can be smashed, so they are expensive rather than impassable.
        // Fixed obstacles cost far more but stay finite, so a field always has a gradient.
        let mut enter = vec![10u32; CELLS * CELLS];
        for e in world.alive().filter(|e| e.solid && e.top() > STEP_HEIGHT && e.pos.y < 1.0) {
            let extra = if e.built.is_some() { 120 } else { 3000 };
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
        let (tx, tz) = cell_of(target);
        let mut heap = BinaryHeap::from([Reverse((0u32, tx, tz))]);
        cost[tz * CELLS + tx] = 0;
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
}

// ---- Wave director ---------------------------------------------------------------------------

pub struct Director {
    pub shift: u32,
    pub phase: ShiftPhase,
    /// Seconds left while in prep, seconds elapsed during a wave.
    pub timer: f32,
    /// Bots still to spawn this wave; `true` is a heavy.
    pub queue: Vec<bool>,
    spawn_cd: f32,
}

impl Director {
    pub fn new() -> Self {
        Director {
            shift: 1,
            phase: ShiftPhase::Prep,
            timer: FIRST_PREP,
            queue: Vec::new(),
            spawn_cd: 0.0,
        }
    }
}

/// (scouts, heavies) for a shift.
pub fn wave_composition(shift: u32) -> (usize, usize) {
    let s = shift as usize;
    (3 + 2 * s, s.saturating_sub(1) + usize::from(shift == MAX_SHIFTS))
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
                    if let Some(heavy) = self.director.queue.pop() {
                        self.director.spawn_cd = 2.4 - 0.25 * self.director.shift as f32;
                        let pos = self.pick_spawn_point();
                        self.spawn_enemy(heavy, pos);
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
        let (scouts, heavies) = wave_composition(self.director.shift);
        let mut queue = vec![false; scouts];
        // Spread heavies evenly through the wave.
        for i in 0..heavies {
            let at = (i + 1) * queue.len() / (heavies + 1);
            queue.insert(at, true);
        }
        self.director.queue = queue;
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

    fn pick_spawn_point(&mut self) -> Vec3 {
        let docks: Vec<Vec3> = self
            .world
            .alive()
            .filter(|e| e.kind == EntityKind::ChargerDock)
            .map(|e| Vec3::new(e.pos.x - e.half.x - 1.2, 0.0, e.pos.z))
            .collect();
        const GATES: [Vec3; 5] = [
            Vec3::new(-29.0, 0.0, -29.0),
            Vec3::new(29.0, 0.0, -29.0),
            Vec3::new(-29.0, 0.0, 29.0),
            Vec3::new(29.0, 0.0, 29.0),
            Vec3::new(0.0, 0.0, -30.5),
        ];
        let from_gate = docks.is_empty() || (self.director.shift > 1 && self.rng.gen_bool(0.35));
        if from_gate {
            GATES[self.rng.gen_range(0..GATES.len())]
        } else {
            docks[self.rng.gen_range(0..docks.len())]
        }
    }

    pub(super) fn spawn_enemy(&mut self, heavy: bool, pos: Vec3) -> u32 {
        // Later shifts field tougher bots.
        let scale = 1.0 + 0.08 * (self.director.shift.saturating_sub(1)) as f32;
        let hp = if heavy { 240.0 } else { 55.0 } * scale;
        let id = self.world.alloc_id();
        self.enemies.push(Enemy {
            id,
            heavy,
            pos,
            rot_y: facing(-pos.x, -pos.z),
            hp,
            max_hp: hp,
            stun: 0.0,
            flash: 0.0,
            slowed: false,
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
        e.knock += knock * if e.heavy { 0.3 } else { 1.0 };
        if e.hp > 0.0 {
            return;
        }
        let dead = self.enemies.swap_remove(i);
        self.stats.bots_destroyed += 1;
        self.sound(SoundEvent::BotDestroy);
        self.particle(dead.center(), ParticleEventKind::Explosion, [1.0, 0.45, 0.15]);
        self.particle(dead.center(), ParticleEventKind::Sparks, [1.0, 0.8, 0.4]);
        self.drop_loot(&dead);
    }

    fn drop_loot(&mut self, dead: &Enemy) {
        let ground = Vec3::new(dead.pos.x, dead.pos.y, dead.pos.z);
        let scrap = if dead.heavy {
            self.rng.gen_range(16..=24)
        } else {
            self.rng.gen_range(5..=9)
        };
        self.world
            .pickup(&self.manifest, EntityKind::PickupScrap, ground)
            .amount = scrap;

        let chance = if dead.heavy { 0.9 } else { 0.22 };
        if self.rng.gen_bool(chance) {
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

    pub(super) fn update_enemies(&mut self, dt: f32) {
        if self.enemies.is_empty() {
            return;
        }
        let siren_pos = (self.siren_timer > 0.0)
            .then(|| self.world.first(EntityKind::Siren).map(|e| e.pos))
            .flatten();
        let generator = self.world.first(EntityKind::GeneratorMain).map(|e| (e.id, e.pos));
        self.refresh_navigation(dt, siren_pos, generator.map(|g| g.1));

        let lights: Vec<Vec3> = self.powered_floodlights().collect();
        let bodies: Vec<(Vec3, f32)> = self.enemies.iter().map(|e| (e.pos, e.radius())).collect();
        let player = self.player.pos;
        let feet = self.player.feet();
        // Measured at the supporting surface, so merely jumping does not shake off a pursuer.
        let perch = self.world.floor_height(player.x, player.z, feet);
        let mut hits_on_player = 0.0;
        let mut hits_on_world: Vec<(u32, f32, Vec3)> = Vec::new();

        for (i, e) in self.enemies.iter_mut().enumerate() {
            e.flash = (e.flash - dt).max(0.0);
            e.attack_cd = (e.attack_cd - dt).max(0.0);
            e.slowed = lights.iter().any(|l| flat_distance(*l, e.pos) < FLOODLIGHT_RANGE);

            let mut velocity = e.knock;
            e.knock *= (1.0 - 6.0 * dt).max(0.0);

            if e.stun > 0.0 {
                e.stun -= dt;
            } else {
                let radius = e.radius();
                let to_player = flat_distance(player, e.pos);
                let in_reach = to_player < radius + PLAYER_RADIUS + 0.7;
                let strike_top = e.pos.y + e.height() + STRIKE_LIFT;
                let can_strike = in_reach && feet < strike_top;
                // Bots ignore a player they cannot get at and go for the generator instead.
                let unreachable = perch > PERCH_HEIGHT && !can_strike;
                let mut heading = Vec2::ZERO;
                let mut victim: Option<u32> = None;
                let mut strike_player = false;

                if let Some(siren) = siren_pos {
                    if flat_distance(siren, e.pos) > 2.5 {
                        heading = steer(&self.nav.siren, e.pos, siren);
                    }
                } else if to_player < AGGRO_RANGE && !unreachable {
                    if in_reach {
                        strike_player = can_strike;
                        e.rot_y = facing(player.x - e.pos.x, player.z - e.pos.z);
                    } else {
                        heading = steer(&self.nav.player, e.pos, player);
                    }
                } else if let Some((id, pos)) = generator {
                    let near = self
                        .world
                        .get(id)
                        .is_some_and(|g| g.footprint_distance(e.pos) < radius + 0.45);
                    if near {
                        victim = Some(id);
                        e.rot_y = facing(pos.x - e.pos.x, pos.z - e.pos.z);
                    } else {
                        heading = steer(&self.nav.generator, e.pos, pos);
                    }
                }

                // A built structure in the way gets smashed.
                if heading != Vec2::ZERO {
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
                    e.attack_cd = e.attack_interval();
                    if strike_player {
                        hits_on_player += e.damage();
                    } else if let Some(id) = victim {
                        hits_on_world.push((id, e.damage(), e.center()));
                    }
                }

                // Separation keeps the pack from stacking up.
                let mut push = Vec2::ZERO;
                for (j, (other, other_r)) in bodies.iter().enumerate() {
                    let d = Vec2::new(e.pos.x - other.x, e.pos.z - other.z);
                    let gap = radius + other_r + 0.35;
                    if i != j && d.length_squared() < gap * gap {
                        let len = d.length();
                        // Coincident bots separate along an index-dependent direction.
                        let away = if len > 1e-3 { d / len } else { Vec2::from_angle(i as f32 * 2.4) };
                        push += away * (1.0 - len / gap);
                    }
                }
                let desired = (heading + push * 1.4).clamp_length_max(1.0);
                let slow = if e.slowed { FLOODLIGHT_SPEED } else { 1.0 };
                velocity += desired * e.speed() * slow;
                if heading != Vec2::ZERO {
                    e.rot_y = turn_toward(e.rot_y, facing(heading.x, heading.y), 7.0 * dt);
                }
            }

            let moved = Vec2::new(e.pos.x, e.pos.z) + velocity * dt;
            let p = self.world.resolve_circle(moved, e.radius(), 0.0, e.height().max(0.5));
            e.pos = Vec3::new(p.x, self.world.floor_height(p.x, p.y, 0.0), p.y);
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

    fn refresh_navigation(&mut self, dt: f32, siren: Option<Vec3>, generator: Option<Vec3>) {
        self.nav.timer -= dt;
        let siren_changed = siren.is_some() != self.nav.siren.is_some();
        if self.nav.timer > 0.0 && !siren_changed {
            return;
        }
        self.nav.timer = 0.35;
        self.nav.siren = siren.map(|p| FlowField::new(&self.world, p));
        self.nav.player = Some(FlowField::new(&self.world, self.player.pos));
        self.nav.generator = generator.map(|p| FlowField::new(&self.world, p));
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
