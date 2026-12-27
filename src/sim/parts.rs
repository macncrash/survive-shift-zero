//! Procedural detail drawn over the SimReady models: rotors, torches, coolant pipes.
//!
//! Presentation only. Nothing here may feed back into the simulation.

use super::enemies::Enemy;
use super::hazards::{Hazards, PIPES};
use super::world::rotate_y;
use crate::types::{AssetKey, BlockInstance, BotKind};
use glam::Vec3;

const STEEL: [f32; 4] = [0.16, 0.17, 0.2, 1.0];
/// Lower end of the coolant risers, clear of a jumping player's head.
const NOZZLE_HEIGHT: f32 = 3.2;
const ROOF: f32 = 8.6;

/// Places blocks relative to a bot, whose front is local +X.
struct Rig<'a> {
    origin: Vec3,
    rot_y: f32,
    out: &'a mut Vec<BlockInstance>,
}

impl Rig<'_> {
    fn block(&mut self, at: [f32; 3], size: [f32; 3], turn: f32, color: [f32; 4], emissive: [f32; 3]) {
        let offset = rotate_y(at[0], at[2], self.rot_y);
        self.out.push(BlockInstance {
            center: (self.origin + Vec3::new(offset.x, at[1], offset.y)).to_array(),
            size,
            rot_y: self.rot_y + turn,
            color,
            emissive,
        });
    }
}

/// Visual lift of a drone as it rides its rotors.
pub fn hover_bob(e: &Enemy, time: f32) -> f32 {
    if e.flying() && e.stun <= 0.0 {
        0.05 * (time * 2.4 + e.id as f32).sin()
    } else {
        0.0
    }
}

/// Models that make up a bot, as (asset, lift, height).
pub fn bot_models(e: &Enemy) -> Vec<(AssetKey, f32, f32)> {
    match e.kind {
        BotKind::ArcStalker => vec![(AssetKey::ScoutBot, 0.0, 0.3), (AssetKey::Welder, 0.28, 0.5)],
        _ => vec![(e.asset(), 0.0, e.height())],
    }
}

pub fn bot_tint(kind: BotKind) -> [f32; 4] {
    match kind {
        BotKind::Scout | BotKind::Heavy => [1.0, 0.86, 0.84, 1.0],
        BotKind::EmpDrone => [0.8, 0.62, 1.15, 1.0],
        BotKind::ArcStalker => [1.25, 0.75, 0.4, 1.0],
        BotKind::MicroRover => [1.35, 1.15, 0.35, 1.0],
    }
}

/// Colour and intensity of the light a bot casts ahead of itself.
pub fn bot_light(kind: BotKind) -> ([f32; 3], f32) {
    match kind {
        BotKind::Scout | BotKind::Heavy => ([1.0, 0.12, 0.08], 3.5),
        BotKind::EmpDrone => ([0.7, 0.25, 1.0], 6.0),
        BotKind::ArcStalker => ([0.5, 0.8, 1.0], 6.0),
        BotKind::MicroRover => ([1.0, 0.55, 0.05], 2.0),
    }
}

pub fn push_bot_blocks(out: &mut Vec<BlockInstance>, e: &Enemy, time: f32) {
    let live = e.stun <= 0.0;
    let pulse = if live { 0.6 + 0.4 * (time * 9.0 + e.id as f32).sin() } else { 0.05 };
    let glow = |c: [f32; 3], k: f32| c.map(|v| v * k * pulse);
    let mut rig = Rig {
        origin: e.pos + Vec3::Y * hover_bob(e, time),
        rot_y: e.rot_y,
        out,
    };
    match e.kind {
        BotKind::Scout | BotKind::Heavy => {}
        BotKind::EmpDrone => {
            const VIOLET: [f32; 3] = [0.75, 0.3, 1.0];
            let spin = if live { time * 27.0 } else { 0.0 };
            for (i, (x, z)) in [(0.4, 0.38), (0.4, -0.38), (-0.4, 0.38), (-0.4, -0.38)].into_iter().enumerate() {
                rig.block([x, 0.2, z], [0.05, 0.16, 0.05], 0.0, STEEL, [0.0; 3]);
                let turn = if i % 2 == 0 { spin } else { -spin };
                rig.block([x, 0.29, z], [0.52, 0.015, 0.05], turn, STEEL, [0.0; 3]);
            }
            // The emitter hangs below the chassis.
            rig.block([0.0, -0.02, 0.0], [0.34, 0.06, 0.34], 0.0, STEEL, [0.0; 3]);
            rig.block([0.0, -0.1, 0.0], [0.2, 0.12, 0.2], time * 2.0, [0.4, 0.15, 0.6, 1.0], glow(VIOLET, 5.0));
            rig.block([0.36, 0.1, 0.0], [0.03, 0.05, 0.3], 0.0, [0.4, 0.15, 0.6, 1.0], glow(VIOLET, 4.0));
        }
        BotKind::ArcStalker => {
            const ARC: [f32; 3] = [0.55, 0.85, 1.0];
            const PLATE: [f32; 4] = [0.75, 0.24, 0.03, 1.0];
            for z in [-0.5, 0.5] {
                rig.block([0.0, 0.5, z], [0.75, 0.34, 0.04], 0.0, PLATE, [0.0; 3]);
            }
            // Torch boom, reaching out over the front of the chassis.
            rig.block([-0.1, 0.84, 0.0], [0.1, 0.22, 0.1], 0.0, STEEL, [0.0; 3]);
            rig.block([0.35, 0.92, 0.0], [1.0, 0.07, 0.07], 0.0, STEEL, [0.0; 3]);
            rig.block([0.84, 0.8, 0.0], [0.06, 0.2, 0.06], 0.0, PLATE, [0.0; 3]);
            rig.block([0.84, 0.66, 0.0], [0.09, 0.09, 0.09], time * 5.0, [0.6, 0.9, 1.0, 1.0], glow(ARC, 9.0));
        }
        BotKind::MicroRover => {
            rig.block([-0.18, 0.2, 0.0], [0.015, 0.2, 0.015], 0.0, STEEL, [0.0; 3]);
            rig.block([-0.18, 0.31, 0.0], [0.05, 0.05, 0.05], 0.0, [1.0, 0.4, 0.05, 1.0], glow([1.0, 0.4, 0.05], 5.0));
        }
    }
}

/// The coolant risers, and the jet from a burst one.
pub fn push_pipe_blocks(out: &mut Vec<BlockInstance>, hazards: &Hazards, time: f32) {
    let mut rig = Rig {
        origin: Vec3::ZERO,
        rot_y: 0.0,
        out,
    };
    for p in PIPES {
        let failing = hazards.rupture.filter(|r| r.at == p);
        // A failing pipe rattles on its hangers.
        let shake = if failing.is_some_and(|r| r.radius() == 0.0) { 0.03 * (time * 60.0).sin() } else { 0.0 };
        let (x, z) = (p.x + shake, p.z);
        let length = ROOF - NOZZLE_HEIGHT;
        rig.block([x, NOZZLE_HEIGHT + length * 0.5, z], [0.2, length, 0.2], 0.0, [0.05, 0.3, 0.36, 1.0], [0.0; 3]);
        for y in [NOZZLE_HEIGHT, NOZZLE_HEIGHT + 1.6] {
            rig.block([x, y, z], [0.34, 0.12, 0.34], 0.0, [0.7, 0.3, 0.03, 1.0], [0.0; 3]);
        }
        if failing.is_some_and(|r| r.jet()) {
            let width = 0.13 + 0.03 * (time * 41.0).sin();
            let size = [width, NOZZLE_HEIGHT, width];
            rig.block([x, NOZZLE_HEIGHT * 0.5, z], size, time * 9.0, [0.6, 0.9, 1.0, 0.55], [0.5, 1.1, 1.4]);
        }
    }
}
