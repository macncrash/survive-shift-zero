//! Tests for the Beta 0.4 bot archetypes and facility events.

use super::enemies::{wave_composition, EMP_ALERT_QUIET, EMP_RANGE, FLANK_AISLE, MELT_DAMAGE, PACK_SIZE};
use super::factory::{CRYO_STUN, TURRET_MIN_CHARGE};
use super::hazards::*;
use super::tests::*;
use super::*;

const NORTH_GATES: [Vec3; 3] = [
    Vec3::new(-29.0, 0.0, -29.0),
    Vec3::new(29.0, 0.0, -29.0),
    Vec3::new(0.0, 0.0, -30.5),
];

fn far_away(s: &mut GameSim) {
    s.set_camera_pose([-30.0, 1.72, 30.0], 0.0, 0.0);
}

fn charge(s: &GameSim, id: u32) -> f32 {
    s.world.get(id).unwrap().built.as_ref().unwrap().charge
}

fn hud(s: &GameSim) -> HudSnapshot {
    s.build_hud_snapshot(60, false, "test")
}

fn flashlight(s: &mut GameSim) -> f32 {
    let lights = s.build_render_frame().lights;
    lights.iter().find(|l| l.spot_cos > 0.0).expect("flashlight is on").intensity
}

/// Take the message on screen, if there is one starting with `prefix`.
fn took_toast(s: &mut GameSim, prefix: &str) -> bool {
    s.toast_msg.take().is_some_and(|(msg, _)| msg.text.starts_with(prefix))
}

// ---- EMP Disruptor Drone ---------------------------------------------------------------------

#[test]
fn drone_hovers_at_eye_level_and_drops_when_frozen() {
    let mut s = sandbox();
    s.set_camera_pose([0.0, 1.72, 10.0], 0.0, 0.0);
    s.spawn_enemy(BotKind::EmpDrone, Vec3::new(0.0, 0.0, 5.0));
    run(&mut s, 1.0);
    let body = s.enemies[0].center().y;
    assert!((body - EYE_HEIGHT).abs() < 0.25, "drone body at {body}");
    s.enemies[0].stun = 2.0;
    run(&mut s, 1.0);
    assert!(s.enemies[0].pos.y < 0.05, "a frozen drone falls");
    run(&mut s, 2.0);
    assert!(s.enemies[0].pos.y > 1.4, "and climbs back");
}

#[test]
fn drone_reaches_the_nearest_turret_from_every_gate() {
    for from in [NORTH_GATES[0], NORTH_GATES[1], NORTH_GATES[2], Vec3::new(26.3, 0.0, 8.0)] {
        let mut s = sandbox();
        let id = build(&mut s, 7, [0.0, 1.72, 9.0], 0.0);
        let turret = s.world.get(id).unwrap().pos;
        far_away(&mut s);
        s.spawn_enemy(BotKind::EmpDrone, from);
        s.enemies[0].hp = 1e6;
        run(&mut s, 20.0);
        let left = flat_distance(s.enemies[0].pos, turret);
        assert!(left < 4.0, "drone from {from} stopped {left}m short");
    }
}

#[test]
fn drone_drains_turrets_in_range_until_it_is_gone() {
    let mut s = sandbox();
    let id = build(&mut s, 7, [0.0, 1.72, 9.0], 0.0);
    far_away(&mut s);
    let turret = s.world.get(id).unwrap().pos;
    run(&mut s, 0.5);
    assert_eq!(charge(&s, id), 1.0);

    s.spawn_enemy(BotKind::EmpDrone, turret + Vec3::new(4.0, 0.0, 0.0));
    s.enemies[0].hp = 1e6;
    let sounds = run(&mut s, 3.0);
    assert!(sounds.contains(&SoundEvent::EmpPulse));
    assert!(charge(&s, id) < TURRET_MIN_CHARGE);
    let hp = s.enemies[0].hp;
    let sounds = run(&mut s, 3.0);
    assert!(!sounds.contains(&SoundEvent::TurretZap), "a drained turret cannot fire");
    assert_eq!(s.enemies[0].hp, hp);

    // Freezing the drone shuts its emitter off, and the turret recovers.
    s.enemies[0].stun = 5.0;
    let sounds = run(&mut s, 5.0);
    assert!(charge(&s, id) > 0.9);
    assert!(sounds.contains(&SoundEvent::TurretZap));
}

#[test]
fn drone_flickers_the_flashlight_and_drains_its_battery() {
    let mut s = sandbox();
    s.set_camera_pose([0.0, 1.72, 10.0], 0.0, 0.0);
    let sample = |s: &mut GameSim| {
        let battery = s.player.flashlight_battery;
        let mut levels = Vec::new();
        for _ in 0..90 {
            run(s, DT);
            levels.push(flashlight(s));
        }
        (levels, battery - s.player.flashlight_battery)
    };
    let (steady, idle_use) = sample(&mut s);
    assert!(steady.iter().all(|l| *l == steady[0]) && !hud(&s).flashlight_jammed);

    s.spawn_enemy(BotKind::EmpDrone, Vec3::new(0.0, 0.0, 7.0));
    let (jammed, emp_use) = sample(&mut s);
    assert!(hud(&s).flashlight_jammed);
    let dark = jammed.iter().filter(|l| **l < steady[0] * 0.1).count();
    assert!(dark > 5 && dark < 85, "flickers rather than failing: {dark} of 90 frames dark");
    assert!(emp_use > idle_use * 2.0);

    s.enemies[0].pos = s.player.pos + Vec3::new(0.0, 0.0, -(EMP_RANGE + 6.0));
    run(&mut s, DT);
    assert!(!hud(&s).flashlight_jammed);
}

#[test]
fn hovering_at_the_edge_of_emp_range_does_not_repeat_the_alert() {
    let mut s = sandbox();
    s.set_camera_pose([0.0, 1.72, 10.0], 0.0, 0.0);
    s.spawn_enemy(BotKind::EmpDrone, Vec3::ZERO);
    // One step with the drone just inside or outside its range; true if the alert played.
    let step_at = |s: &mut GameSim, beyond: f32| {
        s.enemies[0].pos = s.player.pos - Vec3::Z * (EMP_RANGE + beyond);
        let pulse = run(s, DT).contains(&SoundEvent::EmpPulse);
        assert_eq!(pulse, took_toast(s, "EMP INTERFERENCE"), "sound and message go together");
        pulse
    };
    // Cross the edge every quarter second for ten seconds.
    let alerts = (0..600).filter(|i| step_at(&mut s, if i / 15 % 2 == 0 { -0.5 } else { 0.5 })).count();
    assert_eq!(alerts, 1);
    // Once the player has been clear for a while, a new approach is news again.
    let clear = (EMP_ALERT_QUIET / DT) as usize + 2;
    assert!(!(0..clear).any(|_| step_at(&mut s, 5.0)));
    assert!(step_at(&mut s, -0.5));
}

// ---- Arc Welder Stalker ----------------------------------------------------------------------

#[test]
fn stalker_flanks_through_the_racking_aisles_from_a_northern_gate() {
    for gate in NORTH_GATES {
        let mut s = sandbox();
        far_away(&mut s);
        s.spawn_enemy(BotKind::ArcStalker, gate);
        let mut closest = f32::MAX;
        for _ in 0..400 {
            run(&mut s, 0.1);
            closest = closest.min(flat_distance(s.enemies[0].pos, FLANK_AISLE));
            if !s.enemies[0].flanking {
                break;
            }
        }
        assert!(closest < 2.1, "stalker from {gate} only came within {closest}m of the aisle");
        // Then it goes for the generator like the rest.
        run(&mut s, 25.0);
        let gen = s.world.first(EntityKind::GeneratorMain).unwrap();
        assert!(gen.hp < gen.max_hp, "stalker from {gate} stuck at {}", s.enemies[0].pos);
    }

    let mut s = sandbox();
    for _ in 0..40 {
        s.director.shift = 3;
        s.spawn_from_queue(BotKind::ArcStalker);
        let bot = s.enemies.pop().expect("a stalker spawned");
        assert!(NORTH_GATES.contains(&bot.pos), "spawned at {}", bot.pos);
    }
}

/// Damage done to a barricade in two seconds of contact.
fn barricade_damage(kind: BotKind, stun: f32) -> f32 {
    let mut s = sandbox();
    let id = build(&mut s, 3, [0.0, 1.72, 12.0], 0.0);
    far_away(&mut s);
    let e = s.world.get_mut(id).unwrap();
    (e.hp, e.max_hp) = (1e5, 1e5);
    let at = e.pos + Vec3::new(0.0, 0.0, e.half.y + 0.7);
    s.spawn_enemy(kind, at);
    s.enemies[0].flanking = false;
    s.enemies[0].stun = stun;
    run(&mut s, 2.0);
    1e5 - s.world.get(id).unwrap().hp
}

#[test]
fn stalker_melts_barricades_fast_unless_frozen() {
    let melted = barricade_damage(BotKind::ArcStalker, 0.0);
    assert!(melted >= 3.0 * MELT_DAMAGE, "melted {melted}");
    let heavy = barricade_damage(BotKind::Heavy, 0.0);
    assert!(melted > 2.0 * heavy, "{melted} against a heavy's {heavy}");
    assert_eq!(barricade_damage(BotKind::ArcStalker, 5.0), 0.0);
}

#[test]
fn cryo_blast_stops_a_stalker_mid_melt() {
    let mut s = sandbox();
    let id = build(&mut s, 3, [0.0, 1.72, 12.0], 0.0);
    far_away(&mut s);
    let e = s.world.get(id).unwrap();
    let at = e.pos + Vec3::new(0.0, 0.0, e.half.y + 0.7);
    s.spawn_enemy(BotKind::ArcStalker, at);
    s.enemies[0].flanking = false;
    let sounds = run(&mut s, 0.7);
    assert!(sounds.contains(&SoundEvent::ArcWeld));
    let m = s.manifest.clone();
    let co2 = s
        .world
        .spawn(&m, EntityKind::Extinguisher, AssetKey::Extinguisher, at + Vec3::X * 3.0, 0.0, 0.62)
        .id;
    s.cryo_blast(co2);
    let hp = s.world.get(id).unwrap().hp;
    assert!(hp < 220.0);
    run(&mut s, CRYO_STUN - 0.2);
    assert_eq!(s.world.get(id).unwrap().hp, hp, "no melting while frozen");
    run(&mut s, 4.0);
    assert!(s.world.get(id).is_none(), "it finishes the job once thawed");
}

// ---- Swarm Micro-Rover -----------------------------------------------------------------------

#[test]
fn rovers_arrive_as_a_pack() {
    let mut s = sandbox();
    far_away(&mut s);
    s.director.phase = ShiftPhase::Wave;
    s.director.queue = vec![BotKind::MicroRover; PACK_SIZE];
    run(&mut s, 1.0);
    assert_eq!(s.enemies.len(), PACK_SIZE);
    for a in &s.enemies {
        assert_eq!(a.kind, BotKind::MicroRover);
        assert!(flat_distance(a.pos, s.enemies[0].pos) < 6.0);
    }
}

#[test]
fn rovers_rush_the_generator_only_during_blackouts() {
    // The player stands right beside the pack, well away from the generator.
    let play = |tripped: bool| {
        let mut s = sandbox();
        s.set_camera_pose([10.0, 1.72, 12.0], 0.0, 0.0);
        s.power.tripped = tripped;
        s.spawn_enemy(BotKind::MicroRover, Vec3::new(6.0, 0.0, 11.0));
        run(&mut s, 5.0);
        s
    };
    let lit = play(false);
    assert!(lit.player.hp < PLAYER_MAX_HP, "with power on they hunt the player");
    let gen = |s: &GameSim| s.world.first(EntityKind::GeneratorMain).unwrap().hp;
    assert_eq!(gen(&lit), 500.0);
    let dark = play(true);
    assert_eq!(dark.player.hp, PLAYER_MAX_HP, "in the dark they ignore the player");
    assert!(gen(&dark) < 500.0);
}

#[test]
fn rovers_outrun_scouts_and_speed_up_in_the_dark() {
    let travel = |kind: BotKind, tripped: bool| {
        let mut s = sandbox();
        far_away(&mut s);
        s.power.tripped = tripped;
        let from = Vec3::new(26.3, 0.0, 0.0);
        s.spawn_enemy(kind, from);
        run(&mut s, 1.5);
        flat_distance(s.enemies[0].pos, from)
    };
    let scout = travel(BotKind::Scout, false);
    let rover = travel(BotKind::MicroRover, false);
    let rush = travel(BotKind::MicroRover, true);
    assert!(rover > scout * 1.25 && rush > rover * 1.25, "{scout} {rover} {rush}");
}

// ---- Progression and scoring -----------------------------------------------------------------

#[test]
fn archetypes_phase_in_after_the_first_shift() {
    let count = |shift, kind| wave_composition(shift).iter().find(|w| w.0 == kind).unwrap().1;
    for kind in [BotKind::EmpDrone, BotKind::ArcStalker, BotKind::MicroRover] {
        assert_eq!(count(1, kind), 0);
        assert!(count(3, kind) > 0 && count(5, kind) > count(3, kind));
    }
    assert_eq!(count(2, BotKind::ArcStalker), 0);
}

#[test]
fn each_archetype_pays_its_bounty_and_leaves_loot_on_the_floor() {
    for (kind, points) in [
        (BotKind::Scout, 150),
        (BotKind::Heavy, 150),
        (BotKind::EmpDrone, 250),
        (BotKind::ArcStalker, 350),
        (BotKind::MicroRover, 60),
    ] {
        let mut s = sandbox();
        let id = s.spawn_enemy(kind, Vec3::new(6.0, 0.0, 10.0));
        s.damage_enemy(id, 1e6, Vec2::ZERO);
        assert_eq!((s.stats().score, s.stats().bots_destroyed), (points, 1), "{kind:?}");
        let scrap = s.world.first(EntityKind::PickupScrap).unwrap();
        assert_eq!(scrap.pos.y, 0.0, "{kind:?} loot is within reach");
    }
}

#[test]
fn tools_scanner_and_radar_know_the_new_bots() {
    for (kind, name, blip) in [
        (BotKind::EmpDrone, "EMP Disruptor Drone", "drone"),
        (BotKind::ArcStalker, "Arc Welder Stalker", "stalker"),
        (BotKind::MicroRover, "Swarm Micro-Rover", "rover"),
    ] {
        let mut s = sandbox();
        s.spawn_enemy(kind, Vec3::new(6.0, 0.0, 10.0));
        s.enemies[0].stun = 0.01;
        let target = s.enemies[0].center();
        look_at(&mut s, Vec3::new(6.0, EYE_HEIGHT, 12.0), target);
        let snapshot = hud(&s);
        assert_eq!(snapshot.scanned.unwrap().label, name);
        assert!(snapshot.radar_blips.iter().any(|b| b.kind == blip));
        let hp = s.enemies[0].hp;
        s.step(DT, &mut InputState { primary_pressed: true, ..Default::default() });
        assert!(s.enemies.first().is_none_or(|e| e.hp < hp), "the sledge connects with {name}");
    }
}

#[test]
fn procedural_parts_stay_on_their_bots() {
    for kind in [BotKind::EmpDrone, BotKind::ArcStalker, BotKind::MicroRover] {
        let mut s = sandbox();
        let pipes = s.build_render_frame().blocks.len();
        s.spawn_enemy(kind, Vec3::new(6.0, 0.0, 10.0));
        run(&mut s, 0.5);
        let (min, max) = s.enemies[0].hit_box();
        let pad = Vec3::new(0.45, 0.2, 0.45);
        let frame = s.build_render_frame();
        assert!(frame.blocks.len() > pipes, "{kind:?} has parts");
        for b in &frame.blocks[pipes..] {
            let c = Vec3::from(b.center);
            assert!(c.cmpge(min - pad).all() && c.cmple(max + pad).all(), "{kind:?} part at {c}");
            assert!(b.size.iter().all(|v| *v > 0.0));
        }
    }
}

// ---- Coolant pipe rupture --------------------------------------------------------------------

#[test]
fn pipes_hang_over_open_floor_inside_the_plant() {
    let s = sim();
    for p in PIPES {
        assert!(s.world.circle_free(p, 0.6), "pipe at {p} is over an obstacle");
    }
}

#[test]
fn rupture_warns_spreads_drains_and_ends() {
    let mut s = sandbox();
    far_away(&mut s);
    let at = PIPES[0];
    s.start_rupture(at);
    let toast = hud(&s).toast.unwrap();
    assert_eq!(toast.kind, "warn");
    run(&mut s, RUPTURE_WARNING - 0.2);
    assert_eq!(hud(&s).hazards[0].kind, "warn");
    assert!(!s.hazards.slick_at(at), "the floor is dry during the warning");
    assert!(s.build_render_frame().puddle.is_none());

    let sounds = run(&mut s, 0.4);
    assert!(sounds.contains(&SoundEvent::PipeBurst));
    assert_eq!(hud(&s).hazards[0].kind, "cryo");
    let early = s.hazards.rupture.unwrap().radius();
    run(&mut s, 5.0);
    let full = s.build_render_frame().puddle.unwrap().1;
    assert!(early < 1.0 && full == PUDDLE_RADIUS);

    run(&mut s, LEAK - 5.0);
    let r = s.hazards.rupture.unwrap();
    assert!(!r.jet() && r.radius() < PUDDLE_RADIUS, "drains after the leak stops");
    run(&mut s, DRAIN);
    assert!(s.hazards.rupture.is_none() && !s.hazards.slick_at(at));
    assert!(hud(&s).hazards.is_empty() && s.build_render_frame().puddle.is_none());
}

#[test]
fn coolant_takes_away_the_players_grip() {
    // Distance coasted after letting go of the stick at a run.
    let coast = |wet: bool| {
        let mut s = sandbox();
        let at = PIPES[0];
        s.set_camera_pose([at.x + 3.0, EYE_HEIGHT, at.z + 3.0], 0.0, 0.0);
        if wet {
            s.hazards.rupture = Some(Rupture { at, age: RUPTURE_WARNING + 5.0 });
        }
        run_with(&mut s, 0.5, &InputState { forward: true, ..Default::default() });
        let from = s.player.pos;
        run(&mut s, 0.5);
        flat_distance(from, s.player.pos)
    };
    assert_eq!(coast(false), 0.0);
    let slid = coast(true);
    assert!(slid > 0.3, "slid {slid}m");
}

#[test]
fn slick_floor_is_announced_once_per_rupture() {
    let mut s = sandbox();
    let at = PIPES[0];
    let hop = InputState { jump: true, ..Default::default() };
    for rupture in 1..=2 {
        s.set_camera_pose([at.x + 3.0, EYE_HEIGHT, at.z + 3.0], 0.0, 0.0);
        s.start_rupture(at);
        s.hazards.rupture = Some(Rupture { at, age: RUPTURE_WARNING + 5.0 });
        let (mut notices, mut landings, mut airborne) = (0, 0, false);
        for _ in 0..(6.0 / DT) as usize {
            run_with(&mut s, DT, &hop);
            notices += took_toast(&mut s, "SLICK FLOOR") as u32;
            let up = s.player.feet() > 0.1;
            landings += (airborne && !up) as u32;
            airborne = up;
        }
        assert!(s.hazards.slick_at(s.player.pos), "still on the spill");
        assert!(landings >= 3, "landed {landings} times");
        assert_eq!(notices, 1, "rupture {rupture}, {landings} landings");
    }
}

#[test]
fn coolant_jet_hurts_the_player_and_freezes_bots() {
    let mut s = sandbox();
    let at = PIPES[0];
    s.hazards.rupture = Some(Rupture { at, age: RUPTURE_WARNING + 5.0 });
    // At the rim it is only slippery.
    s.set_camera_pose([at.x + JET_RADIUS + 1.0, EYE_HEIGHT, at.z], 0.0, 0.0);
    run(&mut s, 1.0);
    assert_eq!(s.player.hp, PLAYER_MAX_HP);
    s.set_camera_pose([at.x + 1.0, EYE_HEIGHT, at.z], 0.0, 0.0);
    run(&mut s, 1.1);
    assert!(s.player.hp < PLAYER_MAX_HP && s.player.hp > 80.0, "hp {}", s.player.hp);

    far_away(&mut s);
    s.spawn_enemy(BotKind::ArcStalker, at + Vec3::X);
    run(&mut s, 0.1);
    let frozen_at = s.enemies[0].pos;
    run(&mut s, 2.0);
    assert!(s.enemies[0].stun > 0.0);
    assert!(flat_distance(s.enemies[0].pos, frozen_at) < 1e-3);
}

// ---- Grid surge ------------------------------------------------------------------------------

#[test]
fn surge_overdrives_a_lightly_loaded_grid_for_a_while() {
    let mut s = sandbox();
    build(&mut s, 5, [0.0, 1.72, 12.0], 0.0);
    far_away(&mut s);
    s.start_surge();
    assert_eq!(hud(&s).hazards[0].kind, "warn");
    run(&mut s, SURGE_WARNING - 0.1);
    assert_eq!(s.hazards.machine_rate(), 1.0);
    let sounds = run(&mut s, 0.2);
    assert!(sounds.contains(&SoundEvent::GridSurge));
    assert_eq!((s.hazards.machine_rate(), hud(&s).hazards[0].kind.as_str()), (OVERDRIVE_RATE, "good"));

    let belt = |s: &GameSim| s.world.entities.last().unwrap().built.as_ref().unwrap().timer;
    s.world.entities.last_mut().unwrap().built.as_mut().unwrap().timer = 0.0;
    run(&mut s, 2.0);
    assert!((belt(&s) - 2.0 * OVERDRIVE_RATE).abs() < 0.05);

    run(&mut s, OVERDRIVE - 1.8);
    assert!(s.hazards.surge.is_none() && s.hazards.machine_rate() == 1.0);
    assert!(s.power.online() && hud(&s).hazards.is_empty());
}

/// Sim whose surge has just set the breaker on fire, with the player out of the way.
fn burning() -> GameSim {
    let mut s = sandbox();
    // 10 + 2 * 14 = 38 of 50 kW, past the 70% limit.
    for x in [-3.0, 3.0] {
        build(&mut s, 7, [x, 1.72, 12.0], 0.0);
    }
    far_away(&mut s);
    s.start_surge();
    run(&mut s, SURGE_WARNING + 0.1);
    assert!(s.hazards.on_fire());
    s
}

#[test]
fn surge_on_a_busy_grid_burns_the_breaker_until_it_trips_and_dies_out() {
    let mut s = burning();
    assert!(s.power.online(), "there is time to respond");
    assert_eq!(hud(&s).hazards[0].kind, "danger");
    run(&mut s, FIRE_TRIP);
    assert!(s.power.tripped && s.hazards.on_fire());
    // The panel cannot be reset while it burns: the key fights the fire instead.
    let breaker = id_of(&s, EntityKind::Breaker);
    approach(&mut s, breaker);
    press_interact(&mut s);
    assert!(s.power.tripped);
    run(&mut s, FIRE - FIRE_TRIP - SMOTHER + 0.1);
    assert!(!s.hazards.on_fire() && hud(&s).hazards.is_empty());
    press_interact(&mut s);
    assert!(!s.power.tripped && s.power.online(), "resets once the fire is out");
}

#[test]
fn smothering_the_breaker_fire_in_time_saves_the_grid() {
    let mut s = burning();
    let breaker = id_of(&s, EntityKind::Breaker);
    approach(&mut s, breaker);
    for _ in 0..(FIRE / SMOTHER) as usize {
        press_interact(&mut s);
    }
    assert!(!s.hazards.on_fire());
    run(&mut s, FIRE_TRIP + 1.0);
    assert!(!s.power.tripped && s.power.online());
}

#[test]
fn cryo_puts_out_the_breaker_fire_and_flames_hurt_up_close() {
    let mut s = burning();
    let at = s.world.first(EntityKind::Breaker).unwrap().pos;
    s.set_camera_pose([at.x, EYE_HEIGHT, at.z + 1.0], 0.0, 0.0);
    run(&mut s, 0.6);
    assert!(s.player.hp < PLAYER_MAX_HP);
    let m = s.manifest.clone();
    let co2 = Vec3::new(at.x, 0.0, at.z + 3.0);
    let id = s.world.spawn(&m, EntityKind::Extinguisher, AssetKey::Extinguisher, co2, 0.0, 0.62).id;
    s.cryo_blast(id);
    assert!(!s.hazards.on_fire());
}

#[test]
fn surge_passes_harmlessly_through_a_dead_grid() {
    let mut s = sandbox();
    s.power.tripped = true;
    s.start_surge();
    run(&mut s, SURGE_WARNING + 0.1);
    assert!(s.hazards.surge.is_none());
}

// ---- Scheduling and determinism --------------------------------------------------------------

#[test]
fn events_strike_only_in_lockdowns_after_the_first_shift() {
    let strikes = |shift: u32, phase: ShiftPhase| {
        let mut s = sandbox();
        far_away(&mut s);
        s.director.shift = shift;
        s.director.phase = phase;
        s.director.queue = vec![BotKind::Scout; 200];
        let mut seen = false;
        for _ in 0..200 {
            run(&mut s, 0.1);
            s.enemies.clear();
            seen |= s.hazards.rupture.is_some() || s.hazards.surge.is_some();
        }
        seen
    };
    assert!(!strikes(1, ShiftPhase::Wave));
    assert!(!strikes(2, ShiftPhase::Prep));
    assert!(strikes(2, ShiftPhase::Wave));
}

/// Play a scripted stretch of shift 4, returning a fingerprint of the state every half second.
fn replay(seed: u64) -> Vec<Vec<u32>> {
    let mut s = sim();
    s.reseed(seed);
    assert_eq!(s.seed(), seed);
    s.resources.scrap = 500;
    s.resources.circuits = 500;
    s.player.hp = 1e6;
    s.director.shift = 4;
    build(&mut s, 7, [0.0, 1.72, 9.0], 0.0);
    build(&mut s, 3, [4.0, 1.72, 9.0], 0.0);
    s.director.timer = 0.1;
    let mut trace = Vec::new();
    for step in 0..60 * 30u32 {
        let mut input = InputState {
            forward: step % 200 < 90,
            right: step % 310 < 60,
            mouse_dx: if step % 7 == 0 { 9.0 } else { 0.0 },
            primary_pressed: step % 40 == 0,
            interact_pressed: step % 90 == 0,
            select_slot: (step == 5).then_some(1),
            ..Default::default()
        };
        s.step(DT, &mut input);
        // Drawing must not disturb the outcome.
        if step % 3 == 0 {
            s.build_render_frame();
        }
        if step % 30 == 0 {
            let mut row = vec![s.stats().score, s.enemies.len() as u32, s.hazards.slick_told.into()];
            let p = s.player.pos;
            let mut floats = vec![p.x, p.y, p.z, s.power.fuel, s.player.flashlight_battery, s.beacon];
            for e in &s.enemies {
                floats.extend([e.pos.x, e.pos.y, e.pos.z, e.hp, e.stun]);
            }
            if let Some(r) = s.hazards.rupture {
                floats.extend([r.at.x, r.at.z, r.age]);
            }
            row.extend(floats.into_iter().map(f32::to_bits));
            trace.push(row);
        }
    }
    assert!(trace.last().unwrap()[1] > 0, "the run has bots in it");
    trace
}

#[test]
fn the_same_seed_and_input_replay_exactly() {
    let first = replay(42);
    assert_eq!(first, replay(42));
    assert_ne!(first, replay(43), "the seed matters");
}
