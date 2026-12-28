//! Factory floor: entity storage, zone layout, collision and ray queries.
//!
//! Placement convention: `Entity::pos` is the centre of the asset's footprint at its lowest
//! point, and the asset is scaled uniformly so that its height equals `Entity::height`.
//! At `rot_y = 0` nearly every machine in the SimReady set faces local +X.

use super::enemies::SCOUT_HEIGHT;
use crate::types::{AssetKey, BuildableType, EntityKind, SimReadyManifest};
use glam::{Vec2, Vec3};
use std::f32::consts::{FRAC_PI_2, PI};

pub const HALF_SIZE: f32 = 32.0;
/// Solids whose top is within this distance of the feet can be stepped onto.
pub const STEP_HEIGHT: f32 = 0.32;
/// Native height of the 3m rack's two shelf decks.
const RACK_SHELVES: [f32; 2] = [1.19, 2.59];
const PALLET_H: f32 = 0.1478;

/// Runtime state of a player-built machine.
#[derive(Debug, Clone)]
pub struct Built {
    pub kind: BuildableType,
    /// Player-controlled switch, used to shed load.
    pub enabled: bool,
    /// Production or weapon timer, in seconds.
    pub timer: f32,
    /// Completed production cycles.
    pub cycles: u32,
    /// Turret capacitor in 0..=1; EMP drones drain it.
    pub charge: f32,
}

/// Zone guarded by an interlock of the Escape Protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sector {
    North,
    West,
    South,
}

#[derive(Debug, Clone, Copy)]
pub struct Lock {
    pub sector: Sector,
    pub released: bool,
}

#[derive(Debug, Clone)]
pub struct Entity {
    pub id: u32,
    pub kind: EntityKind,
    pub asset: AssetKey,
    pub label: Option<&'static str>,
    pub pos: Vec3,
    pub rot_y: f32,
    pub height: f32,
    /// World-space AABB half extents in X and Z.
    pub half: Vec2,
    pub solid: bool,
    pub alive: bool,
    pub hp: f32,
    /// Zero means indestructible.
    pub max_hp: f32,
    /// Scrap carried by a `PickupScrap`.
    pub amount: i32,
    pub cooldown: f32,
    pub flash: f32,
    pub fuse: Option<f32>,
    /// Replenished at the start of each shift once consumed.
    pub restock: bool,
    /// Prop that is powered down for good; drawn darker.
    pub dormant: bool,
    pub built: Option<Built>,
    pub interlock: Option<Lock>,
}

impl Entity {
    pub fn min(&self) -> Vec3 {
        Vec3::new(self.pos.x - self.half.x, self.pos.y, self.pos.z - self.half.y)
    }

    pub fn max(&self) -> Vec3 {
        Vec3::new(self.pos.x + self.half.x, self.top(), self.pos.z + self.half.y)
    }

    pub fn top(&self) -> f32 {
        self.pos.y + self.height
    }

    pub fn center(&self) -> Vec3 {
        self.pos + Vec3::Y * (self.height * 0.5)
    }

    /// Horizontal distance from a point to the footprint (zero when inside).
    pub fn footprint_distance(&self, p: Vec3) -> f32 {
        let dx = ((p.x - self.pos.x).abs() - self.half.x).max(0.0);
        let dz = ((p.z - self.pos.z).abs() - self.half.y).max(0.0);
        dx.hypot(dz)
    }

    pub fn is_built(&self, kind: BuildableType) -> bool {
        self.alive && self.built.as_ref().is_some_and(|b| b.kind == kind)
    }

    pub fn overlaps(&self, min: Vec3, max: Vec3) -> bool {
        const EPS: f32 = 1e-3;
        let (a, b) = (self.min(), self.max());
        a.x < max.x - EPS
            && b.x > min.x + EPS
            && a.y < max.y - EPS
            && b.y > min.y + EPS
            && a.z < max.z - EPS
            && b.z > min.z + EPS
    }
}

/// Rotate a local XZ offset by `rot_y` (right-handed, Y up).
pub fn rotate_y(x: f32, z: f32, rot_y: f32) -> Vec2 {
    let (s, c) = rot_y.sin_cos();
    Vec2::new(x * c + z * s, -x * s + z * c)
}

/// `rot_y` that points an asset's local +X along a horizontal direction.
pub fn facing(dx: f32, dz: f32) -> f32 {
    (-dz).atan2(dx)
}

/// Native (width, depth) scaled so that the asset stands `height` metres tall.
fn scaled_footprint(manifest: &SimReadyManifest, asset: AssetKey, height: f32) -> Vec2 {
    let [w, h, d] = manifest.assets[&asset].dimensions;
    Vec2::new(w, d) * (height / h)
}

/// AABB half extents of an asset after scaling and rotation.
pub fn half_extents(manifest: &SimReadyManifest, asset: AssetKey, height: f32, rot_y: f32) -> Vec2 {
    let size = scaled_footprint(manifest, asset, height) * 0.5;
    let (s, c) = rot_y.sin_cos();
    Vec2::new(
        size.x * c.abs() + size.y * s.abs(),
        size.x * s.abs() + size.y * c.abs(),
    )
}

/// Entry and exit distances of a ray through an AABB.
pub fn ray_aabb(origin: Vec3, dir: Vec3, min: Vec3, max: Vec3) -> Option<(f32, f32)> {
    let (mut near, mut far) = (0.0f32, f32::INFINITY);
    for axis in 0..3 {
        if dir[axis].abs() < 1e-6 {
            if origin[axis] < min[axis] || origin[axis] > max[axis] {
                return None;
            }
            continue;
        }
        let a = (min[axis] - origin[axis]) / dir[axis];
        let b = (max[axis] - origin[axis]) / dir[axis];
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    (near <= far).then_some((near, far))
}

pub fn zone_name(x: f32, z: f32) -> &'static str {
    if x.hypot(z) < 9.0 {
        "CENTRAL FABRICATION HUB"
    } else if z < -10.0 {
        "NORTH RACKING AISLES"
    } else if z > 10.0 {
        "SOUTH GENERATOR & BREAKROOM"
    } else if x < -12.0 {
        "WEST LOADING DOCK"
    } else if x > 12.0 {
        "EAST ROBOTICS BAY"
    } else {
        "CONVEYOR CORRIDOR"
    }
}

pub struct World {
    pub entities: Vec<Entity>,
    next_id: u32,
}

impl World {
    pub fn new(manifest: &SimReadyManifest) -> Self {
        let mut world = World {
            entities: Vec::with_capacity(192),
            next_id: 1,
        };
        world.build_hub(manifest);
        world.build_north(manifest);
        world.build_west(manifest);
        world.build_east(manifest);
        world.build_south(manifest);
        world.build_corridor(manifest);
        world
    }

    pub fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn alive(&self) -> impl Iterator<Item = &Entity> {
        self.entities.iter().filter(|e| e.alive)
    }

    pub fn get(&self, id: u32) -> Option<&Entity> {
        self.alive().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Entity> {
        self.entities.iter_mut().find(|e| e.alive && e.id == id)
    }

    pub fn first(&self, kind: EntityKind) -> Option<&Entity> {
        self.alive().find(|e| e.kind == kind)
    }

    /// Add an entity with defaults derived from its kind and asset.
    pub fn spawn(
        &mut self,
        manifest: &SimReadyManifest,
        kind: EntityKind,
        asset: AssetKey,
        pos: Vec3,
        rot_y: f32,
        height: f32,
    ) -> &mut Entity {
        let max_hp = match kind {
            EntityKind::GeneratorMain => 500.0,
            EntityKind::ChargerDock => 160.0,
            EntityKind::Drum => 30.0,
            _ => 0.0,
        };
        let solid = !matches!(
            kind,
            EntityKind::PickupMedkit
                | EntityKind::PickupBattery
                | EntityKind::PickupFuel
                | EntityKind::PickupScrap
                | EntityKind::Extinguisher
        ) && !matches!(asset, AssetKey::Sledge | AssetKey::Drill);
        let id = self.alloc_id();
        self.entities.push(Entity {
            id,
            kind,
            asset,
            label: None,
            pos,
            rot_y,
            height,
            half: half_extents(manifest, asset, height, rot_y),
            solid,
            alive: true,
            hp: max_hp,
            max_hp,
            amount: 0,
            cooldown: 0.0,
            flash: 0.0,
            fuse: None,
            restock: false,
            dormant: false,
            built: None,
            interlock: None,
        });
        self.entities.last_mut().expect("entity was just pushed")
    }

    // ---- Queries -------------------------------------------------------------------------

    /// True when no solid intersects the box.
    pub fn box_free(&self, min: Vec3, max: Vec3) -> bool {
        !self.alive().any(|e| e.solid && e.overlaps(min, max))
    }

    /// True when a standing circle at floor level is clear of solids and walls.
    pub fn circle_free(&self, p: Vec3, radius: f32) -> bool {
        let limit = HALF_SIZE - radius;
        p.x.abs() <= limit
            && p.z.abs() <= limit
            && !self
                .alive()
                .any(|e| e.solid && e.top() > STEP_HEIGHT && e.footprint_distance(p) < radius)
    }

    /// Highest walkable surface under a point that is reachable from `feet`.
    pub fn floor_height(&self, x: f32, z: f32, feet: f32) -> f32 {
        let p = Vec3::new(x, 0.0, z);
        self.alive()
            .filter(|e| e.solid && e.top() <= feet + STEP_HEIGHT && e.footprint_distance(p) <= 0.0)
            .map(Entity::top)
            .fold(0.0, f32::max)
    }

    /// Push an upright cylinder out of solids and keep it inside the outer walls.
    pub fn resolve_circle(&self, mut p: Vec2, radius: f32, feet: f32, body_height: f32) -> Vec2 {
        let limit = HALF_SIZE - radius;
        for _ in 0..4 {
            let mut moved = false;
            for e in self.alive() {
                if !e.solid || e.top() <= feet + STEP_HEIGHT || e.pos.y >= feet + body_height {
                    continue;
                }
                let d = p - Vec2::new(e.pos.x, e.pos.z);
                let outside = d - d.clamp(-e.half, e.half);
                let dist_sq = outside.length_squared();
                if dist_sq >= radius * radius {
                    continue;
                }
                if dist_sq > 1e-10 {
                    let dist = dist_sq.sqrt();
                    p += outside / dist * (radius - dist + 1e-4);
                } else {
                    // Centre is inside the box: leave through the nearest face.
                    let pen = e.half - d.abs();
                    if pen.x < pen.y {
                        p.x += (pen.x + radius + 1e-4) * if d.x < 0.0 { -1.0 } else { 1.0 };
                    } else {
                        p.y += (pen.y + radius + 1e-4) * if d.y < 0.0 { -1.0 } else { 1.0 };
                    }
                }
                moved = true;
            }
            p = p.clamp(Vec2::splat(-limit), Vec2::splat(limit));
            if !moved {
                break;
            }
        }
        p
    }

    /// Nearest entity along a ray, as (id, distance).
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<(u32, f32)> {
        let mut best: Option<(u32, f32)> = None;
        for e in self.alive() {
            // Small props get a more forgiving hit box.
            let pad = Vec3::splat(if e.solid { 0.0 } else { 0.1 });
            let Some((near, far)) = ray_aabb(origin, dir, e.min() - pad, e.max() + pad) else {
                continue;
            };
            // Racks are open frames: anything stocked in front of the midline wins.
            let t = if e.asset == AssetKey::Rack {
                0.5 * (near + far)
            } else {
                near
            };
            if t <= max_dist && best.is_none_or(|(_, b)| t < b) {
                best = Some((e.id, t));
            }
        }
        best
    }

    /// Bring back consumed loot and drop dead entities. `blocked` rejects occupied spots.
    pub fn restock(&mut self, blocked: impl Fn(&Entity) -> bool) {
        self.entities.retain(|e| e.alive || e.restock);
        for i in 0..self.entities.len() {
            let e = &self.entities[i];
            if !e.alive && !blocked(e) && self.box_free(e.min(), e.max()) {
                self.entities[i].alive = true;
            }
        }
    }

    // ---- Layout --------------------------------------------------------------------------

    fn decor(&mut self, m: &SimReadyManifest, asset: AssetKey, p: [f32; 3], rot: f32, h: f32) -> &mut Entity {
        self.spawn(m, EntityKind::Decor, asset, Vec3::from(p), rot, h)
    }

    /// Prop stored inside a rack; the rack itself provides the collider.
    fn stock(&mut self, m: &SimReadyManifest, asset: AssetKey, p: [f32; 3], h: f32) {
        self.decor(m, asset, p, 0.0, h).solid = false;
    }

    fn loot(&mut self, m: &SimReadyManifest, asset: AssetKey, p: [f32; 3], rot: f32) {
        let h = if asset == AssetKey::Box { 0.55 } else { 0.42 };
        self.spawn(m, EntityKind::LootCrate, asset, Vec3::from(p), rot, h)
            .restock = true;
    }

    fn drum(&mut self, m: &SimReadyManifest, x: f32, z: f32) {
        self.spawn(m, EntityKind::Drum, AssetKey::Drum, Vec3::new(x, 0.0, z), 0.0, 0.95);
    }

    fn extinguisher(&mut self, m: &SimReadyManifest, x: f32, z: f32) {
        let p = Vec3::new(x, 0.0, z);
        self.spawn(m, EntityKind::Extinguisher, AssetKey::Extinguisher, p, 0.0, 0.62);
    }

    pub fn pickup(&mut self, m: &SimReadyManifest, kind: EntityKind, pos: Vec3) -> &mut Entity {
        let (asset, h) = match kind {
            EntityKind::PickupMedkit => (AssetKey::Medkit, 0.26),
            EntityKind::PickupBattery => (AssetKey::Battery, 0.28),
            EntityKind::PickupFuel => (AssetKey::Fuel, 0.24),
            _ => (AssetKey::Box, 0.24),
        };
        self.spawn(m, kind, asset, pos, 0.0, h)
    }

    fn fuel(&mut self, m: &SimReadyManifest, x: f32, z: f32) {
        self.pickup(m, EntityKind::PickupFuel, Vec3::new(x, 0.0, z)).restock = true;
    }

    fn battery(&mut self, m: &SimReadyManifest, x: f32, z: f32) {
        self.pickup(m, EntityKind::PickupBattery, Vec3::new(x, 0.0, z));
    }

    fn medkit(&mut self, m: &SimReadyManifest, x: f32, z: f32) {
        self.pickup(m, EntityKind::PickupMedkit, Vec3::new(x, 0.0, z));
    }

    /// `layers` stacked pallets, optionally topped with a pair of cargo boxes.
    fn pallet_stack(&mut self, m: &SimReadyManifest, x: f32, z: f32, layers: u32, cargo: bool) {
        for i in 0..layers {
            self.decor(m, AssetKey::Pallet, [x, i as f32 * PALLET_H, z], 0.0, PALLET_H);
        }
        if cargo {
            let y = layers as f32 * PALLET_H;
            self.decor(m, AssetKey::Box, [x - 0.3, y, z], 0.0, 0.42);
            self.decor(m, AssetKey::Box, [x + 0.3, y, z], 0.0, 0.5);
        }
    }

    fn build_hub(&mut self, m: &SimReadyManifest) {
        use AssetKey as A;
        self.spawn(m, EntityKind::GeneratorMain, A::Generator, Vec3::new(0.0, 0.0, -2.5), 0.0, 1.5)
            .label = Some("Main Diesel Generator");
        self.spawn(m, EntityKind::Breaker, A::Breaker, Vec3::new(-3.8, 0.0, -2.2), 0.0, 1.5);
        self.spawn(m, EntityKind::Workbench, A::Workbench, Vec3::new(3.8, 0.0, -2.2), PI, 2.05);
        self.decor(m, A::Welder, [3.8, 0.0, 0.4], PI, 0.9);

        let e = self.decor(m, A::Fabricator, [-3.8, 0.0, 0.6], 0.0, 1.45);
        e.label = Some("Auto-Fabricator (Demo Unit)");
        e.dormant = true;
        let e = self.decor(m, A::Turret, [-2.6, 0.0, -6.4], 0.0, 1.45);
        e.label = Some("Arc Turret (Decommissioned)");
        e.dormant = true;
        let e = self.decor(m, A::Floodlight, [2.8, 0.0, -6.0], FRAC_PI_2, 1.95);
        e.label = Some("Tripod Floodlight (Unwired)");
        e.dormant = true;

        self.pallet_stack(m, 5.6, 3.4, 1, false);
        self.loot(m, A::Box, [5.6, PALLET_H, 3.4], 0.0);
        self.loot(m, A::Crate, [-5.4, 0.0, 3.2], FRAC_PI_2);
        self.loot(m, A::Crate, [6.4, 0.0, -4.6], 0.0);

        self.pallet_stack(m, -6.0, -5.2, 1, false);
        self.decor(m, A::Sledge, [-6.0, PALLET_H, -5.4], 0.0, 0.09);
        self.decor(m, A::Drill, [-5.9, PALLET_H, -4.95], 0.0, 0.26);

        self.fuel(m, -1.8, -1.6);
        self.battery(m, 1.7, -1.7);
    }

    fn build_north(&mut self, m: &SimReadyManifest) {
        use AssetKey as A;
        let [low, high] = RACK_SHELVES;
        for z in [-16.0, -23.0] {
            for x in [-8.0, 0.0, 8.0] {
                self.decor(m, A::Rack, [x, 0.0, z], 0.0, 3.0);
                self.stock(m, A::Pallet, [x - 0.95, low, z], PALLET_H);
                self.stock(m, A::Box, [x - 1.2, low + PALLET_H, z], 0.42);
                self.stock(m, A::Box, [x - 0.65, low + PALLET_H, z], 0.5);
                self.stock(m, A::Box, [x + 1.1, low, z], 0.55);
                self.stock(m, A::Crate, [x - 0.9, high, z], 0.36);
                self.stock(m, A::Pallet, [x + 0.85, high, z], PALLET_H);
                self.stock(m, A::Box, [x + 0.85, high + PALLET_H, z], 0.4);
            }
        }
        // Batteries left on the lower shelves.
        for (x, z) in [(0.2, -16.0), (-7.8, -23.0)] {
            self.pickup(m, EntityKind::PickupBattery, Vec3::new(x, low, z + 0.3));
        }
        self.battery(m, 4.4, -26.5);

        self.loot(m, A::Crate, [-4.0, 0.0, -19.5], 0.0);
        self.loot(m, A::Crate, [4.0, 0.0, -19.5], FRAC_PI_2);
        self.loot(m, A::Box, [-12.5, 0.0, -15.0], 0.0);
        self.loot(m, A::Crate, [13.0, 0.0, -25.0], 0.0);
        self.loot(m, A::Box, [0.0, 0.0, -28.5], FRAC_PI_2);

        for (x, z) in [(-4.2, -13.0), (-3.4, -13.0), (12.4, -19.0), (13.2, -19.0), (-13.0, -22.5)] {
            self.drum(m, x, z);
        }
        self.pallet_stack(m, -5.0, -28.0, 3, true);
        self.pallet_stack(m, 7.0, -28.0, 1, true);
        self.pallet_stack(m, 4.0, -12.6, 4, false);
    }

    fn build_west(&mut self, m: &SimReadyManifest) {
        use AssetKey as A;
        // Forks run along local +Z, so a quarter turn aims them at the hub.
        self.decor(m, A::Forklift, [-19.5, 0.0, -1.0], FRAC_PI_2, 2.15);
        self.pallet_stack(m, -16.2, -1.0, 1, true);
        self.pallet_stack(m, -24.0, -6.5, 5, false);
        self.pallet_stack(m, -24.0, -4.5, 2, true);
        self.pallet_stack(m, -24.0, 5.5, 1, true);
        self.pallet_stack(m, -22.0, 5.5, 1, true);

        self.fuel(m, -19.5, 5.0);
        self.fuel(m, -20.4, 5.0);
        self.fuel(m, -28.5, -5.0);
        for (x, z) in [(-28.0, -9.0), (-28.0, -8.2), (-28.0, 8.8), (-15.5, 8.4), (-16.3, 8.4)] {
            self.drum(m, x, z);
        }
        self.extinguisher(m, -14.0, -5.0);
        self.extinguisher(m, -29.5, 2.0);
        self.loot(m, A::Box, [-21.0, 0.0, 8.8], 0.0);
        self.loot(m, A::Crate, [-28.5, 0.0, -1.0], FRAC_PI_2);
        self.loot(m, A::Crate, [-19.0, 0.0, -7.8], 0.0);
        self.battery(m, -25.5, 1.0);
    }

    fn build_east(&mut self, m: &SimReadyManifest) {
        use AssetKey as A;
        for z in [-8.0, 0.0, 8.0] {
            self.spawn(m, EntityKind::ChargerDock, A::Charger, Vec3::new(28.5, 0.0, z), PI, 1.62);
        }
        for z in [-6.0, -4.0, 4.0, 6.0] {
            self.decor(m, A::Barricade, [18.5, 0.0, z], FRAC_PI_2, 1.35);
        }
        let e = self.decor(m, A::HeavyBot, [21.5, 0.0, -8.4], PI, 2.2);
        e.label = Some("Heavy Loader Bot (Dormant)");
        e.dormant = true;
        let e = self.decor(m, A::ScoutBot, [21.5, 0.0, 8.2], PI, SCOUT_HEIGHT);
        e.label = Some("Scout Bot (Dormant)");
        e.dormant = true;

        self.loot(m, A::Crate, [15.5, 0.0, -8.0], 0.0);
        self.loot(m, A::Crate, [15.5, 0.0, 8.0], FRAC_PI_2);
        self.loot(m, A::Box, [23.5, 0.0, 4.0], 0.0);
        self.battery(m, 24.0, -4.2);
        self.battery(m, 30.8, 4.0);
        self.battery(m, 30.8, -4.0);
        self.extinguisher(m, 14.5, 2.5);
        self.drum(m, 22.5, -3.0);
    }

    fn build_south(&mut self, m: &SimReadyManifest) {
        use AssetKey as A;
        self.spawn(m, EntityKind::Siren, A::Siren, Vec3::new(0.0, 0.0, 12.0), FRAC_PI_2, 3.7);
        self.spawn(m, EntityKind::Vending, A::Vending, Vec3::new(5.0, 0.0, 18.0), FRAC_PI_2, 1.95);
        let e = self.decor(m, A::Generator, [-8.0, 0.0, 20.0], 0.0, 1.15);
        e.label = Some("Standby Generator (Seized)");
        e.dormant = true;

        self.medkit(m, 3.6, 17.6);
        self.medkit(m, -5.5, 14.5);
        self.medkit(m, 8.5, 25.0);
        self.extinguisher(m, 6.4, 17.8);
        self.extinguisher(m, -4.0, 23.0);
        self.fuel(m, -9.8, 17.0);
        self.fuel(m, -10.7, 17.0);
        self.fuel(m, 10.0, 25.0);
        self.battery(m, 2.0, 24.0);
        self.loot(m, A::Crate, [10.0, 0.0, 14.0], 0.0);
        self.loot(m, A::Box, [-13.0, 0.0, 25.0], 0.0);
        self.loot(m, A::Crate, [0.0, 0.0, 22.0], FRAC_PI_2);
        for (x, z) in [(-12.0, 20.0), (12.0, 20.0), (12.8, 20.0)] {
            self.drum(m, x, z);
        }
        self.pallet_stack(m, 14.0, 26.0, 3, true);
    }

    /// The three consoles of the Escape Protocol, each facing the hub.
    pub fn build_interlocks(&mut self, m: &SimReadyManifest) {
        for (sector, label, x, z, rot) in [
            (Sector::North, "North Sector Interlock", 0.0, -26.0, -FRAC_PI_2),
            (Sector::West, "West Sector Interlock", -27.0, 3.5, 0.0),
            (Sector::South, "South Sector Interlock", 0.0, 26.0, FRAC_PI_2),
        ] {
            let e = self.spawn(m, EntityKind::Interlock, AssetKey::Breaker, Vec3::new(x, 0.0, z), rot, 1.5);
            e.label = Some(label);
            e.interlock = Some(Lock { sector, released: false });
        }
    }

    fn build_corridor(&mut self, m: &SimReadyManifest) {
        use AssetKey as A;
        // Belts are quarter-circle rollers: four make a carousel, two make a U-turn.
        let quads = [(-1.0, -1.0, 0.0), (1.0, -1.0, -FRAC_PI_2), (1.0, 1.0, PI), (-1.0, 1.0, FRAC_PI_2)];
        for (cx, cz, count) in [(10.0, 6.4, 4), (-10.0, -6.4, 2)] {
            for (i, (sx, sz, rot)) in quads.into_iter().take(count).enumerate() {
                let e = self.decor(m, A::Conveyor, [cx + sx * 0.92, 0.0, cz + sz * 0.92], rot, 1.0);
                e.label = Some("Sorting Line Conveyor");
                e.cooldown = i as f32 * 0.5;
            }
        }
        self.drum(m, 10.0, -6.5);
        self.drum(m, 10.8, -6.5);
        self.drum(m, -10.4, 5.5);
        self.loot(m, A::Crate, [9.6, 0.0, -3.6], 0.0);
        self.loot(m, A::Crate, [-10.0, 0.0, 2.6], FRAC_PI_2);
        self.loot(m, A::Box, [-9.2, 0.0, 8.0], 0.0);
    }
}
