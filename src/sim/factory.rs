//! Power grid, construction, automated production, turrets and hazards.

use super::enemies::{angle_delta, flat_distance, turn_toward, EMP_RANGE};
use super::world::{facing, half_extents, rotate_y, Built, Entity, HALF_SIZE};
use super::{GameSim, PLAYER_RADIUS};
use crate::types::{
    buildable_for_slot, recipe_for, AssetKey, BeamEvent, BuildableRecipe, BuildableType, EntityKind,
    ParticleEventKind, SoundEvent,
};
use glam::{Vec2, Vec3};
use std::f32::consts::FRAC_PI_2;

pub const MAIN_GEN_KW: i32 = 50;
pub const BASE_LOAD_KW: i32 = 10;
pub const MAX_FUEL: f32 = 100.0;
/// Seconds of sustained overload before the breaker trips.
const OVERLOAD_GRACE: f32 = 2.5;

const BUILD_DISTANCE: f32 = 3.8;
const CONVEYOR_PERIOD: f32 = 9.5;
const FABRICATOR_PERIOD: f32 = 16.0;
pub const TURRET_RANGE: f32 = 18.0;
pub const TURRET_DAMAGE: f32 = 26.0;
const TURRET_PERIOD: f32 = 0.62;
/// Turret charge lost per second to each EMP drone in range, and regained without one.
const EMP_DRAIN: f32 = 0.35;
const TURRET_RECHARGE: f32 = 0.25;
/// A turret with less charge than this cannot fire.
pub const TURRET_MIN_CHARGE: f32 = 0.2;

pub const DRUM_RADIUS: f32 = 7.8;
pub const DRUM_DAMAGE: f32 = 160.0;
const CRYO_RADIUS: f32 = 6.5;
pub const CRYO_STUN: f32 = 4.5;

pub struct PowerGrid {
    pub fuel: f32,
    pub tripped: bool,
    pub generated_kw: i32,
    pub consumed_kw: i32,
    pub overload: f32,
}

impl PowerGrid {
    pub fn new() -> Self {
        PowerGrid {
            fuel: 80.0,
            tripped: false,
            generated_kw: MAIN_GEN_KW,
            consumed_kw: BASE_LOAD_KW,
            overload: 0.0,
        }
    }

    pub fn online(&self) -> bool {
        self.generated_kw > 0
    }

    pub fn trip(&mut self) {
        self.tripped = true;
        self.generated_kw = 0;
        self.overload = 0.0;
    }

    /// Fraction of demand being met; machines run at this speed.
    pub fn efficiency(&self) -> f32 {
        (self.generated_kw as f32 / self.consumed_kw.max(1) as f32).clamp(0.0, 1.0)
    }
}

/// Resolved placement for the active build slot.
pub struct BuildPreview {
    pub recipe: &'static BuildableRecipe,
    pub pos: Vec3,
    pub half: Vec2,
    pub clear: bool,
    pub affordable: bool,
}

/// Cargo pose (position, rot_y) at `t` in 0..=1 along a conveyor's curved roller bed.
pub fn conveyor_cargo_pose(belt: &Entity, native: [f32; 3], t: f32) -> (Vec3, f32) {
    // Native geometry: a quarter circle around the local (+X, +Z) corner, 1.6m to the
    // centreline, with rollers 0.8m above the floor.
    const RADIUS: f32 = 1.6;
    const DECK: f32 = 0.8;
    let scale = belt.height / native[1];
    let (s, c) = (t.clamp(0.0, 1.0) * FRAC_PI_2).sin_cos();
    let x = (native[0] * 0.5 - RADIUS * c) * scale;
    let z = (native[2] * 0.5 - RADIUS * s) * scale;
    let offset = rotate_y(x, z, belt.rot_y);
    let heading = rotate_y(s, -c, belt.rot_y);
    (
        belt.pos + Vec3::new(offset.x, DECK * scale, offset.y),
        facing(heading.x, heading.y),
    )
}

/// Conveyor progress in 0..=1 for drawing its cargo.
pub fn conveyor_progress(belt: &Entity) -> f32 {
    match &belt.built {
        Some(b) => b.timer / CONVEYOR_PERIOD,
        None => belt.cooldown.fract(),
    }
}

impl GameSim {
    // ---- Power ---------------------------------------------------------------------------

    pub(super) fn update_power(&mut self, dt: f32) {
        let mut capacity = 0;
        let mut demand = BASE_LOAD_KW;
        for e in self.world.alive() {
            if e.kind == EntityKind::GeneratorMain {
                capacity += MAIN_GEN_KW;
            } else if let Some(b) = e.built.as_ref().filter(|b| b.enabled) {
                let delta = recipe_for(b.kind).power_delta;
                capacity += delta.max(0);
                demand += (-delta).max(0);
            }
        }

        let had_fuel = self.power.fuel > 0.0;
        if !self.power.tripped && capacity > 0 {
            let burn = 0.08 + 0.0055 * demand.min(capacity) as f32;
            self.power.fuel = (self.power.fuel - burn * dt).max(0.0);
            if had_fuel && self.power.fuel <= 0.0 {
                self.toast("Generator out of fuel: grid offline", "danger");
                self.sound(SoundEvent::Alarm);
            }
        }

        let running = !self.power.tripped && self.power.fuel > 0.0;
        self.power.consumed_kw = demand;
        self.power.generated_kw = if running { capacity } else { 0 };

        if running && demand > capacity {
            if self.power.overload == 0.0 {
                self.toast("GRID OVERLOAD: shed load or add generation", "warn");
            }
            self.power.overload += dt;
            if self.power.overload >= OVERLOAD_GRACE {
                self.power.trip();
                self.toast("BREAKER TRIPPED: reset it at the Breaker Panel", "danger");
                self.sound(SoundEvent::Alarm);
            }
        } else {
            self.power.overload = 0.0;
        }

        // A campaign's beacon only charges through objectives, so waiting around is free.
        if self.power.online() && self.mission.is_none() {
            let aux = self
                .world
                .alive()
                .filter(|e| e.is_built(BuildableType::AuxGenerator))
                .filter(|e| e.built.as_ref().is_some_and(|b| b.enabled))
                .count();
            self.add_beacon((0.06 + 0.04 * aux as f32) * dt);
        }
    }

    pub(super) fn reset_breaker(&mut self) {
        if self.power.tripped {
            self.power.tripped = false;
            self.power.overload = 0.0;
            // Refresh immediately so the grid does not read as offline for a frame.
            self.update_power(0.0);
            self.toast("Breaker reset: grid restored", "good");
        } else {
            self.toast("Breaker nominal", "info");
        }
        self.sound(SoundEvent::Click);
    }

    // ---- Construction --------------------------------------------------------------------

    pub(super) fn build_preview(&self) -> Option<BuildPreview> {
        let recipe = recipe_for(buildable_for_slot(self.active_slot)?);
        let yaw = self.player.yaw;
        let ahead = self.player.pos + Vec3::new(-yaw.sin(), 0.0, -yaw.cos()) * BUILD_DISTANCE;
        let pos = Vec3::new(ahead.x.round(), 0.0, ahead.z.round());
        let mut half =
            half_extents(&self.manifest, recipe.asset_key, recipe.target_height, self.build_rot);
        if recipe.kind == BuildableType::Turret {
            // Turrets swivel, so they reserve a square as wide as their longest side.
            half = Vec2::splat(half.max_element());
        }
        let extent = Vec3::new(half.x, 0.0, half.y);
        let (min, max) = (pos - extent, pos + extent + Vec3::Y * recipe.target_height);

        let gap = |p: Vec3| {
            let dx = ((p.x - pos.x).abs() - half.x).max(0.0);
            let dz = ((p.z - pos.z).abs() - half.y).max(0.0);
            dx.hypot(dz)
        };
        let clear = max.x < HALF_SIZE
            && max.z < HALF_SIZE
            && min.x > -HALF_SIZE
            && min.z > -HALF_SIZE
            && self.world.box_free(min, max)
            && gap(self.player.pos) > PLAYER_RADIUS
            && self.enemies.iter().all(|e| gap(e.pos) > e.radius());
        Some(BuildPreview {
            recipe,
            pos,
            half,
            clear,
            affordable: self.resources.scrap >= recipe.scrap_cost
                && self.resources.circuits >= recipe.circuit_cost,
        })
    }

    pub(super) fn place_structure(&mut self) -> bool {
        let Some(preview) = self.build_preview() else {
            return false;
        };
        let recipe = preview.recipe;
        if !preview.affordable {
            let text = format!(
                "{} needs {} scrap, {} circuits",
                recipe.name, recipe.scrap_cost, recipe.circuit_cost
            );
            self.toast(text, "warn");
            self.sound(SoundEvent::Click);
            return false;
        }
        if !preview.clear {
            self.toast("Cannot build here: space obstructed", "warn");
            self.sound(SoundEvent::Click);
            return false;
        }

        self.resources.scrap -= recipe.scrap_cost;
        self.resources.circuits -= recipe.circuit_cost;
        self.stats.structures_built += 1;
        let e = self.world.spawn(
            &self.manifest,
            EntityKind::BuiltStructure,
            recipe.asset_key,
            preview.pos,
            self.build_rot,
            recipe.target_height,
        );
        e.label = Some(recipe.name);
        e.half = preview.half;
        e.hp = recipe.max_hp;
        e.max_hp = recipe.max_hp;
        e.built = Some(Built {
            kind: recipe.kind,
            enabled: true,
            timer: 0.0,
            cycles: 0,
            charge: 1.0,
        });
        self.sound(SoundEvent::Build);
        let spark_at = preview.pos + Vec3::Y * (recipe.target_height * 0.5);
        self.particle(spark_at, ParticleEventKind::Build, [0.3, 0.9, 1.0]);
        self.particle(spark_at, ParticleEventKind::Sparks, [1.0, 0.8, 0.35]);
        self.toast(format!("{} online", recipe.name), "good");
        true
    }

    /// Remove a structure and refund half its cost.
    pub(super) fn dismantle(&mut self, id: u32) {
        let Some(e) = self.world.get_mut(id) else {
            return;
        };
        let Some(kind) = e.built.as_ref().map(|b| b.kind) else {
            return;
        };
        e.alive = false;
        let at = e.center();
        let recipe = recipe_for(kind);
        self.resources.scrap += recipe.scrap_cost / 2;
        self.resources.circuits += recipe.circuit_cost / 2;
        self.particle(at, ParticleEventKind::Sparks, [1.0, 0.8, 0.35]);
        self.sound(SoundEvent::Pickup);
        self.toast(format!("{} recycled", recipe.name), "info");
    }

    // ---- Automation ----------------------------------------------------------------------

    pub(super) fn powered_floodlights(&self) -> impl Iterator<Item = Vec3> + '_ {
        let online = self.power.online();
        self.world
            .alive()
            .filter(move |e| online && e.is_built(BuildableType::Floodlight))
            .filter(|e| e.built.as_ref().is_some_and(|b| b.enabled))
            .map(|e| e.pos)
    }

    pub(super) fn update_machines(&mut self, dt: f32) {
        let rate = self.hazards.machine_rate();
        for e in self.world.entities.iter_mut().filter(|e| e.alive) {
            e.flash = (e.flash - dt).max(0.0);
            if e.kind == EntityKind::Decor && e.asset == AssetKey::Conveyor {
                // Scenery belts reuse the cooldown field as their cargo phase.
                if self.power.online() {
                    e.cooldown = (e.cooldown + dt * 0.22 * self.power.efficiency() * rate).fract();
                }
            } else {
                e.cooldown = (e.cooldown - dt).max(0.0);
            }
        }
        if !self.power.online() {
            return;
        }

        let work = dt * self.power.efficiency() * rate;
        let drones: Vec<Vec3> = self.active_drones().collect();
        let mut drained = false;
        let mut finished: Vec<(BuildableType, u32, Vec3)> = Vec::new();
        let mut shots: Vec<(u32, Vec3, Vec3)> = Vec::new();
        for e in self.world.entities.iter_mut().filter(|e| e.alive) {
            let (pos, center, top) = (e.pos, e.center(), e.top());
            let Some(b) = e.built.as_mut().filter(|b| b.enabled) else {
                continue;
            };
            match b.kind {
                BuildableType::Conveyor | BuildableType::Fabricator => {
                    let period = if b.kind == BuildableType::Conveyor {
                        CONVEYOR_PERIOD
                    } else {
                        FABRICATOR_PERIOD
                    };
                    b.timer += work;
                    if b.timer >= period {
                        b.timer -= period;
                        finished.push((b.kind, b.cycles, center));
                        b.cycles += 1;
                    }
                }
                BuildableType::Turret => {
                    let emp = drones.iter().filter(|d| flat_distance(**d, pos) < EMP_RANGE).count();
                    let before = b.charge;
                    let flow = if emp > 0 { -EMP_DRAIN * emp as f32 } else { TURRET_RECHARGE };
                    b.charge = (b.charge + flow * dt).clamp(0.0, 1.0);
                    drained |= before >= TURRET_MIN_CHARGE && b.charge < TURRET_MIN_CHARGE;
                    b.timer = (b.timer - work * b.charge).max(0.0);
                    let nearest = self
                        .enemies
                        .iter()
                        .map(|t| (flat_distance(t.pos, pos), t))
                        .filter(|(d, _)| *d <= TURRET_RANGE)
                        .min_by(|a, b| a.0.total_cmp(&b.0));
                    if let Some((_, target)) = nearest {
                        let want = facing(target.pos.x - pos.x, target.pos.z - pos.z);
                        e.rot_y = turn_toward(e.rot_y, want, 6.0 * dt);
                        let ready = b.timer <= 0.0 && b.charge >= TURRET_MIN_CHARGE;
                        if ready && angle_delta(e.rot_y, want).abs() < 0.12 {
                            b.timer = TURRET_PERIOD;
                            let muzzle = rotate_y(e.half.x * 0.9, 0.0, e.rot_y);
                            let from = Vec3::new(pos.x + muzzle.x, top * 0.75, pos.z + muzzle.y);
                            shots.push((target.id, from, target.center()));
                        }
                    }
                }
                BuildableType::Barricade | BuildableType::Floodlight | BuildableType::AuxGenerator => {}
            }
        }

        if drained {
            self.toast("TURRET DRAINED: destroy the EMP drone", "danger");
        }
        for (kind, cycle, at) in finished {
            let text = match (kind, cycle % 3) {
                (BuildableType::Conveyor, _) => {
                    self.resources.scrap += 6;
                    self.resources.circuits += 2;
                    "Conveyor haul: +6 scrap, +2 circuits"
                }
                (_, 0) => {
                    self.resources.medkits += 1;
                    "Fabricator printed a medkit"
                }
                (_, 1) => {
                    self.resources.batteries += 1;
                    "Fabricator printed a battery"
                }
                _ => {
                    self.resources.scrap += 16;
                    self.resources.circuits += 6;
                    "Fabricator printed +16 scrap, +6 circuits"
                }
            };
            self.stats.items_salvaged += 1;
            self.toast(text, "good");
            self.sound(SoundEvent::Pickup);
            self.particle(at, ParticleEventKind::Build, [0.3, 1.0, 0.6]);
        }
        for (id, from, to) in shots {
            const ARC: [f32; 3] = [0.35, 0.75, 1.0];
            self.beam(BeamEvent {
                from: from.to_array(),
                to: to.to_array(),
                color: ARC,
            });
            self.particle(to, ParticleEventKind::Hit, ARC);
            self.sound_at(SoundEvent::TurretZap, from);
            let shielding = self.enemies.iter().find(|e| e.id == id).map_or(1.0, |e| e.arc_damage());
            self.damage_enemy(id, TURRET_DAMAGE * shielding, Vec2::ZERO);
        }
    }

    // ---- Hazards -------------------------------------------------------------------------

    /// Tick drum fuses and set off the expired ones.
    pub(super) fn update_hazards(&mut self, dt: f32) {
        let mut blasts = Vec::new();
        for e in self.world.entities.iter_mut().filter(|e| e.alive) {
            if let Some(fuse) = e.fuse.as_mut() {
                *fuse -= dt;
                if *fuse <= 0.0 {
                    e.alive = false;
                    blasts.push(e.center());
                }
            }
        }
        for at in blasts {
            self.explode(at);
        }
    }

    fn explode(&mut self, at: Vec3) {
        self.sound_at(SoundEvent::Explosion, at);
        self.particle(at, ParticleEventKind::Explosion, [1.0, 0.5, 0.12]);
        self.particle(at, ParticleEventKind::Sparks, [1.0, 0.75, 0.3]);
        self.shake = self.shake.max((1.4 - flat_distance(at, self.player.pos) / 24.0).clamp(0.0, 1.0));

        // Full damage at the centre, 40% at the rim.
        let damage_at = |d: f32| (d <= DRUM_RADIUS).then(|| DRUM_DAMAGE * (1.0 - 0.6 * d / DRUM_RADIUS));

        let hits: Vec<(u32, f32, Vec2)> = self
            .enemies
            .iter()
            .filter_map(|e| {
                let away = Vec2::new(e.pos.x - at.x, e.pos.z - at.z);
                let d = (away.length() - e.radius()).max(0.0);
                damage_at(d).map(|dmg| (e.id, dmg, away.normalize_or_zero() * 7.0))
            })
            .collect();
        for (id, dmg, knock) in hits {
            self.damage_enemy(id, dmg, knock);
        }

        let mut structures = Vec::new();
        for e in self.world.entities.iter_mut().filter(|e| e.alive) {
            let d = e.footprint_distance(at);
            let Some(dmg) = damage_at(d) else { continue };
            match e.kind {
                // Neighbouring drums cook off in a visible ripple.
                EntityKind::Drum => {
                    let delay = 0.12 + d * 0.04;
                    e.fuse = Some(e.fuse.map_or(delay, |f| f.min(delay)));
                }
                EntityKind::ChargerDock => structures.push((e.id, dmg)),
                EntityKind::BuiltStructure => structures.push((e.id, dmg * 0.4)),
                EntityKind::GeneratorMain => structures.push((e.id, dmg * 0.2)),
                _ => {}
            }
        }
        for (id, dmg) in structures {
            self.damage_entity(id, dmg);
        }
        if let Some(dmg) = damage_at((flat_distance(at, self.player.pos) - PLAYER_RADIUS).max(0.0)) {
            self.damage_player(dmg * 0.35);
        }
    }

    pub(super) fn cryo_blast(&mut self, id: u32) {
        let Some(e) = self.world.get_mut(id) else {
            return;
        };
        e.alive = false;
        let at = e.center();
        let mut stunned = 0;
        for bot in &mut self.enemies {
            if flat_distance(bot.pos, at) - bot.radius() <= CRYO_RADIUS {
                bot.stun = CRYO_STUN;
                stunned += 1;
            }
        }
        self.sound(SoundEvent::CryoBlast);
        self.particle(at, ParticleEventKind::Cryo, [0.7, 0.92, 1.0]);
        self.toast(format!("CO2 burst: {stunned} bots frozen"), "good");
        let breaker = self.world.first(EntityKind::Breaker);
        if breaker.is_some_and(|b| b.footprint_distance(at) <= CRYO_RADIUS) {
            self.put_out_fire();
        }
    }

    /// Apply damage to a destructible entity and handle its destruction.
    pub(super) fn damage_entity(&mut self, id: u32, damage: f32) {
        let Some(e) = self.world.get_mut(id) else {
            return;
        };
        if e.max_hp <= 0.0 {
            return;
        }
        e.hp = (e.hp - damage).max(0.0);
        e.flash = 0.15;
        if e.hp > 0.0 {
            return;
        }
        let (kind, at) = (e.kind, e.center());
        if kind == EntityKind::Drum {
            e.fuse = Some(0.0);
            return;
        }
        e.alive = false;
        let name = e.label.unwrap_or("Structure");
        self.sound_at(SoundEvent::Explosion, at);
        self.particle(at, ParticleEventKind::Explosion, [1.0, 0.5, 0.15]);
        match kind {
            EntityKind::GeneratorMain => self.lose("Main generator destroyed: the plant goes dark"),
            EntityKind::ChargerDock => {
                self.resources.circuits += 24;
                self.toast("Charging dock sabotaged: +24 circuits, +12% beacon", "good");
                self.add_beacon(12.0);
            }
            _ => self.toast(format!("{name} destroyed"), "danger"),
        }
    }
}
