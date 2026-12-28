//! Facility events: coolant pipe ruptures and grid surges.
//!
//! Events are drawn from the simulation's own seeded generator and advance only inside
//! `GameSim::substep`, so a seed and an input sequence always replay to the same outcome.

use super::enemies::flat_distance;
use super::world::zone_name;
use super::GameSim;
use crate::types::{
    EntityKind, HazardStatus, ParticleEventKind, ShiftPhase, SoundEvent,
};
use glam::Vec3;
use rand::Rng;

/// First shift in which events can strike; the opening shift teaches the basics.
const FIRST_SHIFT: u32 = 2;
/// Seconds of lockdown before the first event, and the range between later ones.
const FIRST_DELAY: f32 = 14.0;
const DELAY: std::ops::Range<f32> = 22.0..38.0;

/// Coolant risers hang from the roof above open floor, one or more per zone.
pub const PIPES: [Vec3; 6] = [
    Vec3::new(0.0, 0.0, 6.5),
    Vec3::new(0.0, 0.0, -11.5),
    Vec3::new(-13.0, 0.0, 1.5),
    Vec3::new(13.0, 0.0, -1.5),
    Vec3::new(-6.0, 0.0, 17.5),
    Vec3::new(20.0, 0.0, 1.5),
];
pub const RUPTURE_WARNING: f32 = 3.0;
pub const LEAK: f32 = 14.0;
pub const DRAIN: f32 = 5.0;
pub const PUDDLE_RADIUS: f32 = 5.0;
/// Seconds for the puddle to reach its full size.
const SPREAD: f32 = 4.0;
/// Inside this distance of a live jet the coolant freezes whatever it touches.
pub const JET_RADIUS: f32 = 2.2;
/// Bots leaving the jet stay frozen this long.
const JET_STUN: f32 = 0.6;
const JET_DAMAGE: f32 = 3.0;
/// Seconds between damage ticks for coolant and fire.
const HURT_PERIOD: f32 = 0.5;

pub const SURGE_WARNING: f32 = 5.0;
pub const OVERDRIVE: f32 = 12.0;
/// Machine speed during an overdrive.
pub const OVERDRIVE_RATE: f32 = 1.75;
/// A surge meeting at least this share of capacity in use sets the breaker alight.
pub const SURGE_LOAD_LIMIT: f32 = 0.7;
pub const FIRE: f32 = 20.0;
/// A fire left burning this long trips the breaker.
pub const FIRE_TRIP: f32 = 6.0;
/// Seconds of fire put out by one press of the interact key.
pub const SMOTHER: f32 = 4.0;
const FIRE_REACH: f32 = 1.1;
const FIRE_DAMAGE: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rupture {
    pub at: Vec3,
    pub age: f32,
}

impl Rupture {
    /// Coolant is spraying from the pipe.
    pub fn jet(&self) -> bool {
        (RUPTURE_WARNING..RUPTURE_WARNING + LEAK).contains(&self.age)
    }

    /// Current radius of the slippery floor.
    pub fn radius(&self) -> f32 {
        let leak = self.age - RUPTURE_WARNING;
        let spread = (leak / SPREAD).clamp(0.0, 1.0);
        let drained = ((leak - LEAK) / DRAIN).clamp(0.0, 1.0);
        PUDDLE_RADIUS * spread * (1.0 - drained)
    }

    fn done(&self) -> bool {
        self.age >= RUPTURE_WARNING + LEAK + DRAIN
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Surge {
    /// Seconds until the spike arrives.
    Warning(f32),
    /// Seconds of fast machines left.
    Overdrive(f32),
    /// Seconds of fire left, and until it trips the breaker (`None` once it has).
    Fire { left: f32, trip: Option<f32> },
}

pub struct Hazards {
    countdown: f32,
    pub rupture: Option<Rupture>,
    pub surge: Option<Surge>,
    /// The player has been told about the current spill underfoot.
    pub slick_told: bool,
    hurt_cd: f32,
    puff_cd: f32,
}

impl Hazards {
    pub fn new() -> Self {
        Hazards {
            countdown: FIRST_DELAY,
            rupture: None,
            surge: None,
            slick_told: false,
            hurt_cd: 0.0,
            puff_cd: 0.0,
        }
    }

    pub fn slick_at(&self, p: Vec3) -> bool {
        self.rupture
            .is_some_and(|r| flat_distance(r.at, p) < r.radius())
    }

    pub fn jet_at(&self, p: Vec3) -> bool {
        self.rupture
            .is_some_and(|r| r.jet() && flat_distance(r.at, p) < JET_RADIUS)
    }

    pub fn on_fire(&self) -> bool {
        matches!(self.surge, Some(Surge::Fire { .. }))
    }

    /// Speed multiplier for powered machines.
    pub fn machine_rate(&self) -> f32 {
        match self.surge {
            Some(Surge::Overdrive(_)) => OVERDRIVE_RATE,
            _ => 1.0,
        }
    }
}

impl GameSim {
    pub(super) fn update_events(&mut self, dt: f32) {
        self.schedule_event(dt);
        self.hazards.hurt_cd = (self.hazards.hurt_cd - dt).max(0.0);
        self.hazards.puff_cd -= dt;
        let puff = self.hazards.puff_cd <= 0.0;
        if puff {
            self.hazards.puff_cd = 0.12;
        }
        self.update_rupture(dt, puff);
        self.update_surge(dt, puff);
    }

    /// Count down to the next event. One runs at a time, and only lockdowns bring new ones.
    fn schedule_event(&mut self, dt: f32) {
        let idle = self.hazards.rupture.is_none() && self.hazards.surge.is_none();
        let live = match &self.mission {
            // Coolant is a weapon against the patrols; the campaign has no surges.
            Some(m) => m.stage == 3,
            None => self.director.phase == ShiftPhase::Wave && self.director.shift >= FIRST_SHIFT,
        };
        if !idle || !live {
            return;
        }
        self.hazards.countdown -= dt;
        if self.hazards.countdown > 0.0 {
            return;
        }
        self.hazards.countdown = self.rng.gen_range(DELAY);
        // Always draw both, so the sequence does not depend on the state of the grid.
        let surge = self.rng.gen_bool(0.5);
        let pipe = PIPES[self.rng.gen_range(0..PIPES.len())];
        if surge && self.power.online() && self.mission.is_none() {
            self.start_surge();
        } else {
            self.start_rupture(pipe);
        }
    }

    // ---- Coolant pipe rupture ------------------------------------------------------------

    pub(super) fn start_rupture(&mut self, at: Vec3) {
        self.hazards.rupture = Some(Rupture { at, age: 0.0 });
        self.hazards.slick_told = false;
        self.sound_at(SoundEvent::PipeBurst, at);
        self.toast(format!("COOLANT PIPE FAILING: {}", zone_name(at.x, at.z)), "warn");
    }

    fn update_rupture(&mut self, dt: f32, puff: bool) {
        let Some(mut r) = self.hazards.rupture else {
            return;
        };
        let was = r.jet();
        r.age += dt;
        self.hazards.rupture = (!r.done()).then_some(r);

        if r.jet() && !was {
            self.sound_at(SoundEvent::PipeBurst, r.at);
            self.particle(r.at + Vec3::Y, ParticleEventKind::Cryo, [0.55, 0.9, 1.0]);
            self.toast("COOLANT RUPTURE: slick floor, freezing at the jet", "danger");
        }
        if puff && (r.jet() || r.age < RUPTURE_WARNING) {
            let height = if r.jet() { 0.25 } else { 3.1 };
            self.particle(r.at + Vec3::Y * height, ParticleEventKind::Steam, [0.6, 0.85, 1.0]);
        }

        // Only feet on the floor slip; jumping or standing on a crate is safe.
        let p = self.player.pos;
        let slick = self.hazards.slick_at(p) && self.player.feet() < 0.1;
        if slick && !self.hazards.slick_told {
            self.hazards.slick_told = true;
            self.toast("SLICK FLOOR: no grip on coolant", "warn");
        }

        for bot in &mut self.enemies {
            if self.hazards.jet_at(bot.pos) {
                bot.stun = bot.stun.max(JET_STUN);
            }
        }
        if self.hazards.jet_at(p) && self.hazards.hurt_cd <= 0.0 {
            self.hazards.hurt_cd = HURT_PERIOD;
            self.damage_player(JET_DAMAGE);
        }
    }

    // ---- Grid surge ----------------------------------------------------------------------

    pub(super) fn start_surge(&mut self) {
        self.hazards.surge = Some(Surge::Warning(SURGE_WARNING));
        self.sound(SoundEvent::GridSurge);
        let limit = SURGE_LOAD_LIMIT * 100.0;
        self.toast(format!("GRID SURGE INBOUND: cut load below {limit:.0}%"), "warn");
    }

    fn update_surge(&mut self, dt: f32, puff: bool) {
        let Some(surge) = self.hazards.surge else {
            return;
        };
        self.hazards.surge = match surge {
            Surge::Warning(left) if left > dt => Some(Surge::Warning(left - dt)),
            Surge::Warning(_) => self.surge_arrives(),
            Surge::Overdrive(_) if !self.power.online() => {
                self.toast("Blackout: overdrive lost", "warn");
                None
            }
            Surge::Overdrive(left) if left > dt => Some(Surge::Overdrive(left - dt)),
            Surge::Overdrive(_) => {
                self.toast("Overdrive spent: grid back to normal", "info");
                None
            }
            Surge::Fire { left, trip } => self.burn(left - dt, trip.map(|t| t - dt), puff),
        };
    }

    /// The spike hits: a lightly loaded grid rides it, a busy one burns its breaker.
    fn surge_arrives(&mut self) -> Option<Surge> {
        if !self.power.online() {
            self.toast("Surge dissipated: the grid was down", "info");
            return None;
        }
        self.sound(SoundEvent::GridSurge);
        let load = self.power.consumed_kw as f32 / self.power.generated_kw as f32;
        if load < SURGE_LOAD_LIMIT {
            self.toast("OVERDRIVE: machines run 75% faster", "good");
            return Some(Surge::Overdrive(OVERDRIVE));
        }
        if let Some(at) = self.world.first(EntityKind::Breaker).map(|e| e.center()) {
            self.particle(at, ParticleEventKind::Sparks, [1.0, 0.8, 0.35]);
        }
        self.toast("BREAKER FIRE: smother it before it trips the grid", "danger");
        Some(Surge::Fire {
            left: FIRE,
            trip: Some(FIRE_TRIP),
        })
    }

    fn burn(&mut self, left: f32, mut trip: Option<f32>, puff: bool) -> Option<Surge> {
        if left <= 0.0 {
            self.toast("Breaker fire burned out", "info");
            return None;
        }
        if trip.is_some_and(|t| t <= 0.0) {
            trip = None;
            if !self.power.tripped {
                self.power.trip();
                self.sound(SoundEvent::Alarm);
                self.toast("BREAKER BURNED OUT: put out the fire, then reset", "danger");
            }
        }
        if let Some(e) = self.world.first(EntityKind::Breaker) {
            let (at, distance) = (e.center(), e.footprint_distance(self.player.pos));
            if puff {
                self.particle(at, ParticleEventKind::Fire, [1.0, 0.45, 0.1]);
            }
            if distance < FIRE_REACH && self.hazards.hurt_cd <= 0.0 {
                self.hazards.hurt_cd = HURT_PERIOD;
                self.damage_player(FIRE_DAMAGE);
            }
        }
        Some(Surge::Fire { left, trip })
    }

    /// Beat back a breaker fire by hand.
    pub(super) fn smother_fire(&mut self) {
        if let Some(Surge::Fire { left, .. }) = &mut self.hazards.surge {
            *left -= SMOTHER;
            if *left <= 0.0 {
                self.put_out_fire();
            } else {
                self.sound(SoundEvent::Swing);
            }
        }
    }

    pub(super) fn put_out_fire(&mut self) {
        if !self.hazards.on_fire() {
            return;
        }
        self.hazards.surge = None;
        self.sound(SoundEvent::CryoBlast);
        if let Some(at) = self.world.first(EntityKind::Breaker).map(|e| e.center()) {
            self.particle(at, ParticleEventKind::Steam, [0.8, 0.8, 0.8]);
        }
        let text = if self.power.tripped {
            "Breaker fire out: reset the panel"
        } else {
            "Breaker fire out: grid saved"
        };
        self.toast(text, "good");
    }

    // ---- HUD -----------------------------------------------------------------------------

    pub(super) fn hazard_status(&self) -> Vec<HazardStatus> {
        let status = |at: Vec3, label: String, kind: &str, seconds: f32| HazardStatus {
            label,
            kind: kind.to_string(),
            seconds: seconds.max(0.0),
            x: at.x,
            z: at.z,
        };
        let mut out = Vec::new();
        if let Some(r) = self.hazards.rupture {
            let zone = zone_name(r.at.x, r.at.z);
            let leak_end = RUPTURE_WARNING + LEAK;
            out.push(if r.age < RUPTURE_WARNING {
                status(r.at, format!("PIPE FAILING \u{2022} {zone}"), "warn", RUPTURE_WARNING - r.age)
            } else if r.jet() {
                status(r.at, format!("COOLANT LEAK \u{2022} {zone}"), "cryo", leak_end - r.age)
            } else {
                status(r.at, format!("COOLANT DRAINING \u{2022} {zone}"), "cryo", leak_end + DRAIN - r.age)
            });
        }
        if let Some(surge) = self.hazards.surge {
            let at = self.world.first(EntityKind::Breaker).map_or(Vec3::ZERO, |e| e.pos);
            out.push(match surge {
                Surge::Warning(left) => status(at, "GRID SURGE \u{2022} CUT LOAD".into(), "warn", left),
                Surge::Overdrive(left) => status(at, "OVERDRIVE \u{2022} MACHINES +75%".into(), "good", left),
                Surge::Fire { trip: Some(trip), .. } => {
                    status(at, "BREAKER FIRE \u{2022} GRID TRIPS IN".into(), "danger", trip)
                }
                Surge::Fire { left, .. } => status(at, "BREAKER FIRE \u{2022} RESET BLOCKED".into(), "danger", left),
            });
        }
        out
    }
}
