//! The Escape Protocol campaign: four stages from a dark plant to extraction.
//!
//! Nothing here runs against a clock until the player starts the extraction. Bots patrol
//! instead of attacking the generator before that, and supplies come back when they run out,
//! so a run can always be finished.

use super::enemies::flat_distance;
use super::world::{Entity, Sector};
use super::{GameSim, EYE_HEIGHT, PLAYER_RADIUS};
use crate::types::{
    BlockInstance, BotKind, BuildableType, EntityKind, GameMode, MissionStatus, ShiftPhase, SoundEvent,
};
use glam::Vec3;

pub const STAGES: u32 = 4;
const START_FUEL: f32 = 30.0;
/// The generator needs this much in the tank before its breaker holds.
pub const RESTART_FUEL: f32 = 60.0;
const LOW_FUEL: f32 = 20.0;

const RESTORE_SCRAP: i32 = 35;
const RESTORE_CIRCUITS: i32 = 15;
const AUTOMATE_BEACON: f32 = 20.0;
const INTERLOCK_BEACON: f32 = 15.0;
const INTERLOCK_SCRAP: i32 = 15;
const INTERLOCK_CIRCUITS: i32 = 6;
/// The beacon cannot charge past this before the extraction, however it is fed.
pub const BEACON_HOLD: f32 = 80.0;

/// Bots that come to see why the lights are on.
pub const SCOUTS: usize = 2;
const SCOUT_DELAY: f32 = 8.0;
pub const PATROL_CAP: usize = 4;
const PATROL_DELAY: f32 = 12.0;
const PATROL_PERIOD: f32 = 25.0;
/// Every so many patrols one is a Heavy Loader.
const HEAVY_EVERY: u32 = 4;

/// Seconds an unaided extraction takes.
pub const EXTRACTION: f32 = 45.0;
/// Added to the charge rate by each auxiliary generator and each battery.
const BOOST: f32 = 0.25;
const MAX_BOOST: f32 = 1.5;
/// Last one first.
pub const FINAL_WAVE: [BotKind; 6] = [
    BotKind::Heavy,
    BotKind::Scout,
    BotKind::Scout,
    BotKind::EmpDrone,
    BotKind::Scout,
    BotKind::Scout,
];
const FINAL_DELAY: f32 = 3.0;
const FINAL_PERIOD: f32 = 5.5;

/// Open floor around the generator, walked by patrols.
const HUB_ROUTE: [Vec3; 4] = [
    Vec3::new(0.0, 0.0, 7.0),
    Vec3::new(-7.5, 0.0, 0.0),
    Vec3::new(0.0, 0.0, -9.0),
    Vec3::new(7.5, 0.0, 0.0),
];

pub struct Mission {
    pub stage: u32,
    /// Seconds until another bot may enter.
    spawn_cd: f32,
    patrols: u32,
    /// The extraction sequence is running.
    pub extracting: bool,
    /// Beacon charge per second before boosts.
    rate: f32,
    /// Batteries patched into the running extraction.
    batteries: u32,
    /// Seconds left of the roof lights flaring up.
    pub flare: f32,
}

impl Mission {
    fn new() -> Self {
        Mission {
            stage: 1,
            spawn_cd: 0.0,
            patrols: 0,
            extracting: false,
            rate: 0.0,
            batteries: 0,
            flare: 0.0,
        }
    }

    pub fn free_explore(&self) -> bool {
        self.stage == 1
    }
}

/// A zone the way objectives spell it.
fn place(p: Vec3) -> &'static str {
    match super::world::zone_name(p.x, p.z) {
        "WEST LOADING DOCK" => "West Loading Dock",
        "NORTH RACKING AISLES" => "North Racking",
        "SOUTH GENERATOR & BREAKROOM" => "South Breakroom",
        "EAST ROBOTICS BAY" => "East Robotics Bay",
        "CENTRAL FABRICATION HUB" => "Central Hub",
        _ => "Conveyor Corridor",
    }
}

impl GameSim {
    /// Turn a fresh run into an Escape Protocol one.
    pub(super) fn begin_mission(&mut self) {
        self.mission = Some(Mission::new());
        self.power.trip();
        self.power.fuel = START_FUEL;
        self.resources.fuel_cans = 0;
        self.world.build_interlocks(&self.manifest);
        // The can beside the generator would skip the walk to the loading dock. It is back
        // with the first resupply.
        let generator = self.world.first(EntityKind::GeneratorMain).map_or(Vec3::ZERO, |e| e.pos);
        for e in &mut self.world.entities {
            if e.kind == EntityKind::PickupFuel && flat_distance(e.pos, generator) < 6.0 {
                e.alive = false;
            }
        }
    }

    pub(super) fn exploring(&self) -> bool {
        self.mission.as_ref().is_some_and(Mission::free_explore)
    }

    /// The beacon may charge to 100%: always, but for a campaign before its extraction.
    pub(super) fn beacon_armed(&self) -> bool {
        self.mission.as_ref().is_none_or(|m| m.extracting)
    }

    pub(super) fn update_mission(&mut self, dt: f32) {
        let online = self.power.online();
        let Some(m) = &mut self.mission else {
            return;
        };
        m.flare = (m.flare - dt).max(0.0);
        m.spawn_cd = (m.spawn_cd - dt).max(0.0);
        let (stage, extracting) = (m.stage, m.extracting);
        self.resupply();
        match stage {
            1 if online => self.power_restored(),
            2 if self.world.alive().any(|e| e.built.is_some()) => {
                self.add_beacon(AUTOMATE_BEACON);
                self.enter_stage(3, "BAY AUTOMATED: +20% beacon. Release the 3 sector interlocks");
                if let Some(m) = &mut self.mission {
                    m.spawn_cd = m.spawn_cd.max(PATROL_DELAY);
                }
            }
            3 if self.locked_interlocks().next().is_none() => {
                self.enter_stage(4, "ALL INTERLOCKS RELEASED: start the extraction at the breaker panel");
                self.director.queue.clear();
            }
            4 if extracting && online => {
                self.add_beacon(self.extraction_rate() * dt);
            }
            _ => {}
        }
        if self.mode == GameMode::Playing {
            self.send_bots();
        }
    }

    fn enter_stage(&mut self, stage: u32, text: &str) {
        if let Some(m) = &mut self.mission {
            m.stage = stage;
        }
        self.restock_where(|_| true);
        self.sound(SoundEvent::Chime);
        self.toast(text, "good");
    }

    fn power_restored(&mut self) {
        self.resources.scrap += RESTORE_SCRAP;
        self.resources.circuits += RESTORE_CIRCUITS;
        self.enter_stage(2, "PLANT POWER RESTORED: +35 scrap, +15 circuits");
        self.sound(SoundEvent::GridSurge);
        self.director.queue = vec![BotKind::Scout; SCOUTS];
        if let Some(m) = &mut self.mission {
            m.flare = 2.5;
            m.spawn_cd = SCOUT_DELAY;
        }
    }

    /// Bring back consumed supplies that satisfy `wanted`, though never on top of anyone.
    fn restock_where(&mut self, wanted: impl Fn(&Entity) -> bool) {
        let player = self.player.pos;
        let enemies = &self.enemies;
        self.world.restock(|e| {
            !wanted(e)
                || e.footprint_distance(player) < PLAYER_RADIUS + 0.1
                || enemies.iter().any(|b| e.footprint_distance(b.pos) < b.radius())
        });
    }

    /// Running out of fuel or scrap must never end a campaign.
    fn resupply(&mut self) {
        let none_left = |kind| self.world.first(kind).is_none();
        let fuel = self.resources.fuel_cans == 0 && none_left(EntityKind::PickupFuel);
        let crates = none_left(EntityKind::LootCrate);
        if fuel {
            self.restock_where(|e| e.kind == EntityKind::PickupFuel);
        }
        if crates {
            self.restock_where(|e| e.kind == EntityKind::LootCrate);
        }
    }

    fn send_bots(&mut self) {
        let Some(m) = &self.mission else {
            return;
        };
        let cap = match m.stage {
            2 => SCOUTS,
            3 => PATROL_CAP,
            _ if m.extracting => FINAL_WAVE.len(),
            _ => 0,
        };
        if m.spawn_cd > 0.0 || self.enemies.len() >= cap {
            return;
        }
        let patrolling = m.stage == 3;
        let queued = self.director.queue.pop();
        let Some(kind) = queued.or(patrolling.then(|| {
            if (m.patrols + 1) % HEAVY_EVERY == 0 { BotKind::Heavy } else { BotKind::Scout }
        })) else {
            return;
        };
        self.spawn_from_queue(kind);
        if let Some(m) = &mut self.mission {
            m.spawn_cd = match (patrolling, m.extracting) {
                (true, _) => PATROL_PERIOD,
                (_, true) => FINAL_PERIOD,
                _ => 2.0,
            };
            m.patrols += u32::from(patrolling && queued.is_none());
        }
    }

    /// Where idle bots walk. Empty when they are after the generator instead.
    pub(super) fn patrol_route(&self) -> Vec<Vec3> {
        match &self.mission {
            Some(m) if m.extracting => Vec::new(),
            Some(m) if m.stage >= 3 => {
                self.locked_interlocks().map(|e| e.pos).chain([HUB_ROUTE[0], HUB_ROUTE[2]]).collect()
            }
            Some(_) => HUB_ROUTE.to_vec(),
            None => Vec::new(),
        }
    }

    // ---- Interlocks and extraction -------------------------------------------------------

    pub(super) fn locked_interlocks(&self) -> impl Iterator<Item = &Entity> {
        self.world.alive().filter(|e| e.interlock.is_some_and(|i| !i.released))
    }

    pub(super) fn release_interlock(&mut self, id: u32) {
        let stage = self.mission.as_ref().map_or(0, |m| m.stage);
        let online = self.power.online();
        let Some((e, lock)) = self.world.get_mut(id).and_then(|e| Some((e.center(), e.interlock.as_mut()?))) else {
            return;
        };
        if lock.released {
            return self.toast("Interlock already released", "info");
        }
        if stage < 3 {
            return self.toast("Interlock on standby: restore power and build a machine first", "warn");
        }
        if !online {
            return self.toast("Interlock has no power: bring the grid back online", "warn");
        }
        lock.released = true;
        let name = lock.sector.name();
        self.resources.scrap += INTERLOCK_SCRAP;
        self.resources.circuits += INTERLOCK_CIRCUITS;
        self.particle(e, crate::types::ParticleEventKind::Build, [0.2, 1.0, 0.5]);
        self.sound(SoundEvent::Chime);
        self.toast(format!("{name} INTERLOCK RELEASED: +15% beacon, +15 scrap, +6 circuits"), "good");
        self.add_beacon(INTERLOCK_BEACON);
    }

    /// The breaker panel would start the extraction if used now.
    pub(super) fn extraction_ready(&self) -> bool {
        self.power.online() && self.mission.as_ref().is_some_and(|m| m.stage == STAGES && !m.extracting)
    }

    pub(super) fn start_extraction(&mut self) {
        let Some(m) = &mut self.mission else {
            return;
        };
        m.extracting = true;
        m.rate = (100.0 - self.beacon) / EXTRACTION;
        m.spawn_cd = FINAL_DELAY;
        self.director.phase = ShiftPhase::Wave;
        self.director.queue = FINAL_WAVE.to_vec();
        self.sound(SoundEvent::Alarm);
        self.toast("EXTRACTION STARTED: hold the bay until the beacon is full", "danger");
    }

    /// Beacon charge per second while the extraction runs.
    fn extraction_rate(&self) -> f32 {
        let Some(m) = &self.mission else {
            return 0.0;
        };
        let aux = self
            .world
            .alive()
            .filter(|e| e.is_built(BuildableType::AuxGenerator) && e.built.as_ref().is_some_and(|b| b.enabled))
            .count();
        m.rate * (1.0 + (BOOST * (aux as f32 + m.batteries as f32)).min(MAX_BOOST))
    }

    /// Feed a battery to the running extraction. False if this is not the time for it, in which
    /// case the battery is kept.
    pub(super) fn boost_extraction(&mut self) -> bool {
        let Some(m) = self.mission.as_mut().filter(|m| m.extracting) else {
            return false;
        };
        if BOOST * (m.batteries + 1) as f32 > MAX_BOOST {
            return false;
        }
        m.batteries += 1;
        true
    }

    /// Seconds the extraction still needs at the current rate.
    pub(super) fn extraction_left(&self) -> f32 {
        match self.extraction_rate() {
            rate if rate > 0.0 => (100.0 - self.beacon) / rate,
            _ => 0.0,
        }
    }

    // ---- HUD and visuals -----------------------------------------------------------------

    /// The nearest fuel can, preferring the loading dock while learning the ropes.
    fn fuel_target(&self) -> Option<&Entity> {
        let away = |e: &Entity| {
            let elsewhere = self.exploring() && place(e.pos) != "West Loading Dock";
            flat_distance(e.pos, self.player.pos) + if elsewhere { 1000.0 } else { 0.0 }
        };
        self.world
            .alive()
            .filter(|e| e.kind == EntityKind::PickupFuel)
            .min_by(|a, b| away(a).total_cmp(&away(b)))
    }

    pub(super) fn mission_status(&self) -> Option<MissionStatus> {
        let m = self.mission.as_ref()?;
        let at = |kind| self.world.first(kind).map(|e| e.pos.to_array());
        let has_fuel = self.resources.fuel_cans > 0;
        let refuel = || {
            if has_fuel {
                return ("Refuel Main Diesel Generator".to_string(), at(EntityKind::GeneratorMain));
            }
            let can = self.fuel_target();
            let zone = can.map_or("West Loading Dock", |e| place(e.pos));
            (format!("Collect Propane Fuel Tank in {zone}"), can.map(|e| e.pos.to_array()))
        };

        let (name, progress) = match m.stage {
            1 => {
                let step = if self.power.fuel >= RESTART_FUEL { 2 } else { u32::from(has_fuel) };
                ("RESTORE PLANT POWER", format!("{step} / 3 STEPS"))
            }
            2 => ("AUTOMATE THE BAY", "0 / 1 MACHINES".to_string()),
            3 => {
                let locked = self.locked_interlocks().count();
                ("UNLOCK SECTOR INTERLOCKS", format!("{} / 3 INTERLOCKS", 3 - locked.min(3)))
            }
            _ => ("EXTRACTION SEQUENCE", format!("BEACON {:.0}%", self.beacon.floor())),
        };

        let hint;
        let (objective, waypoint) = if m.stage == 1 && self.power.fuel < RESTART_FUEL {
            hint = if has_fuel {
                "Aim at the generator in the hub and interact to pour the fuel in."
            } else {
                "No clock, no hostiles. Look for the orange forklift; walk over a tank to take it."
            };
            refuel()
        } else if m.stage == 1 {
            hint = "The panel stands just left of the generator.";
            ("Flip Sector Breaker Panel to restore plant power".to_string(), at(EntityKind::Breaker))
        } else if self.power.tripped {
            hint = "Overloads trip the breaker: switch off or recycle a machine.";
            ("Reset Sector Breaker Panel: the grid is down".to_string(), at(EntityKind::Breaker))
        } else if !self.power.online() {
            hint = "The tank is empty. Fuel tanks are restocked when they run out.";
            refuel()
        } else if m.stage == 2 {
            hint = "Two scouts are coming to investigate. An Arc Turret deals with them for you.";
            let text = "Build any defense or factory machine (Keys 3\u{2013}8 / L1-R1 + R2)";
            (text.to_string(), None)
        } else if m.stage == 3 {
            hint = if self.power.fuel < LOW_FUEL {
                "Generator fuel is low: interlocks only release while the grid is online."
            } else {
                "Tip: Sound the South Alarm Siren to lure patrols away from Interlocks!"
            };
            let near = |e: &&Entity| flat_distance(e.pos, self.player.pos);
            let next = self.locked_interlocks().min_by(|a, b| near(a).total_cmp(&near(b)));
            let left: Vec<_> = self
                .locked_interlocks()
                .filter_map(|e| e.interlock.map(|i| i.sector.short_name()))
                .collect();
            let text = format!("Power & activate all 3 Sector Interlocks ({} left)", left.join(", "));
            (text, next.map(|e| e.pos.to_array()))
        } else if !m.extracting {
            hint = "Take your time: fuel up and fortify first. The final wave starts with the beacon.";
            let text = "Activate Extraction Beacon at Sector Breaker Panel, then hold for 45s";
            (text.to_string(), at(EntityKind::Breaker))
        } else {
            hint = "Feed batteries to the generator to charge faster. Keep the grid online!";
            ("Defend the generator until the beacon is full".to_string(), at(EntityKind::GeneratorMain))
        };
        Some(MissionStatus {
            stage: m.stage,
            total_stages: STAGES,
            title: format!("STAGE {}/{STAGES} \u{b7} {name}", m.stage),
            objective,
            hint: hint.to_string(),
            progress,
            waypoint,
            free_explore: m.free_explore(),
        })
    }

    /// Status lights of the interlocks, and the beam that marks the objective.
    pub(super) fn push_mission_blocks(&self, out: &mut Vec<BlockInstance>) {
        const ROOF: f32 = 8.4;
        if self.mission.is_none() {
            return;
        }
        let pulse = 0.75 + 0.25 * (self.time * 2.6).sin();
        for (e, lock) in self.world.alive().filter_map(|e| Some((e, e.interlock?))) {
            // The ring on the floor names the sector, the pillar shows the state.
            let ring = lock.sector.color();
            for i in 0..12 {
                let angle = i as f32 * std::f32::consts::TAU / 12.0;
                let (s, c) = angle.sin_cos();
                out.push(BlockInstance {
                    center: [e.pos.x + c * 1.25, 0.03, e.pos.z + s * 1.25],
                    size: [0.09, 0.05, 0.5],
                    rot_y: -angle,
                    color: [ring[0], ring[1], ring[2], 1.0],
                    emissive: ring.map(|v| v * 2.2 * pulse),
                });
            }
            let state = lock.color();
            let level = if lock.released { 1.0 } else { pulse };
            let base = e.top() + 0.1;
            out.push(BlockInstance {
                center: [e.pos.x, (base + 6.6) * 0.5, e.pos.z],
                size: [0.14, 6.6 - base, 0.14],
                rot_y: 0.0,
                color: [state[0], state[1], state[2], 1.0],
                emissive: state.map(|v| v * 1.5 * level),
            });
        }
        if self.mode == GameMode::Title {
            return;
        }
        let Some(at) = self.mission_status().and_then(|m| m.waypoint).map(Vec3::from) else {
            return;
        };
        // Up close the beam would only be in the way.
        let fade = ((flat_distance(at, self.player.pos) - 2.5) / 3.0).clamp(0.0, 1.0);
        if fade > 0.0 {
            let base = EYE_HEIGHT;
            for (width, alpha) in [(0.3, 0.08), (0.1, 0.2)] {
                out.push(BlockInstance {
                    center: [at.x, (base + ROOF) * 0.5, at.z],
                    size: [width, ROOF - base, width],
                    rot_y: self.time * 0.5,
                    color: [1.0, 0.78, 0.2, alpha * fade * pulse],
                    emissive: [1.5, 0.85, 0.08],
                });
            }
        }
    }
}

impl Sector {
    pub fn name(self) -> &'static str {
        match self {
            Sector::North => "NORTH RACKING",
            Sector::West => "WEST LOADING DOCK",
            Sector::South => "SOUTH BREAKROOM",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Sector::North => "North",
            Sector::West => "West",
            Sector::South => "South",
        }
    }

    fn color(self) -> [f32; 3] {
        match self {
            Sector::North => [0.1, 0.8, 1.0],
            Sector::West => [1.0, 0.4, 0.02],
            Sector::South => [0.1, 0.9, 0.45],
        }
    }
}

impl super::world::Lock {
    /// Amber while locked, emerald once released.
    pub fn color(&self) -> [f32; 3] {
        if self.released {
            [0.08, 1.0, 0.4]
        } else {
            [1.0, 0.3, 0.0]
        }
    }
}
