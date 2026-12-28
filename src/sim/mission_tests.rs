//! Tests for the Escape Protocol campaign, the stick's look settings and aim magnetism.

use super::enemies::FlowField;
use super::mission::{BEACON_HOLD, EXTRACTION, FINAL_WAVE, PATROL_CAP, SCOUTS};
use super::tests::{approach, build, id_of, look_at, press_interact, run, run_with, sandbox, DT};
use super::*;
use std::path::Path;

fn escape() -> GameSim {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let mut sim = GameSim::new(&assets).expect("manifest loads");
    sim.start_game();
    sim
}

fn hud(s: &GameSim) -> HudSnapshot {
    s.build_hud_snapshot(60, false, "test")
}

fn mission(s: &GameSim) -> MissionStatus {
    s.mission_status().expect("a campaign is running")
}

fn waypoint(s: &GameSim) -> Vec3 {
    Vec3::from(mission(s).waypoint.expect("the objective has a place"))
}

/// Skip to a stage by the shortest legal route.
fn at_stage(stage: u32) -> GameSim {
    let mut s = escape();
    if stage >= 2 {
        s.power.fuel = 100.0;
        s.reset_breaker();
        run(&mut s, DT);
    }
    if stage >= 3 {
        build(&mut s, 3, [0.0, 1.72, 9.0], 0.0);
        run(&mut s, DT);
    }
    if stage >= 4 {
        let ids: Vec<u32> = s.locked_interlocks().map(|e| e.id).collect();
        ids.into_iter().for_each(|id| s.release_interlock(id));
        run(&mut s, DT);
    }
    assert_eq!(mission(&s).stage, stage);
    s
}

// ---- A scripted player that only uses the controls ---------------------------------------------

struct Pilot {
    s: GameSim,
}

impl Pilot {
    /// Face a point, as a player does with the right stick.
    fn face(&mut self, at: Vec3) {
        let d = (at - self.s.player.pos).normalize();
        self.s.player.yaw = (-d.x).atan2(-d.z);
        self.s.player.pitch = d.y.asin();
    }

    fn step(&mut self, mut input: InputState) {
        assert_eq!(self.s.mode(), GameMode::Playing, "still alive in {:?}", mission(&self.s));
        input.medkit_pressed = self.s.player.hp < 50.0 && self.s.resources.medkits > 0;
        self.s.step(DT, &mut input);
    }

    /// Hit a bot that comes close. True if there was one.
    fn defend(&mut self) -> bool {
        let me = self.s.player.pos;
        let near = self
            .s
            .enemies
            .iter()
            .map(|e| (flat_distance(e.pos, me), e.center()))
            .filter(|(d, _)| *d < 3.2)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, at)) = near else {
            return false;
        };
        self.s.select_slot(1);
        self.face(at);
        self.step(InputState { primary_pressed: true, ..Default::default() });
        true
    }

    /// Walk until `done`, steering with the left stick along the way a person would take.
    fn walk(&mut self, to: Vec3, done: impl Fn(&GameSim) -> bool) {
        let field = FlowField::new(&self.s.world, to);
        for _ in 0..(120.0 / DT) as usize {
            if done(&self.s) {
                return;
            }
            if self.defend() {
                continue;
            }
            let way = field.direction(self.s.player.pos);
            // Yaw 0 faces -Z, so the stick maps straight onto the floor.
            (self.s.player.yaw, self.s.player.pitch) = (0.0, 0.0);
            self.step(InputState { move_x: way.x, move_z: -way.y, ..Default::default() });
        }
        panic!("never got to {to} from {}", self.s.player.pos);
    }

    fn use_entity(&mut self, id: u32) {
        let at = self.s.world.get(id).unwrap().center();
        self.walk(at, |s| s.world.get(id).unwrap().footprint_distance(s.player.pos) < 1.6);
        while self.defend() {}
        self.face(at);
        self.step(InputState::default());
        assert_eq!(self.s.aim.map(|a| a.id), Some(id), "the crosshair is on the objective");
        self.step(InputState { interact_pressed: true, ..Default::default() });
    }

    fn entity_at_waypoint(&self) -> u32 {
        let at = waypoint(&self.s);
        self.s.world.alive().find(|e| e.pos == at).expect("something stands there").id
    }
}

#[test]
fn campaign_can_be_finished_on_foot_from_start_to_victory() {
    let mut p = Pilot { s: escape() };

    // Stage 1. Nothing happens for as long as the player likes to look around.
    for _ in 0..(120.0 / DT) as usize {
        p.step(InputState { look_x: 0.3, ..Default::default() });
        assert!(p.s.enemies.is_empty() && p.s.director.queue.is_empty());
    }
    let status = mission(&p.s);
    assert!(status.stage == 1 && status.free_explore && !p.s.power.online());
    assert_eq!(status.objective, "Collect Propane Fuel Tank in West Loading Dock");
    assert_eq!(world::zone_name(waypoint(&p.s).x, waypoint(&p.s).z), "WEST LOADING DOCK");

    p.walk(waypoint(&p.s), |s| s.resources.fuel_cans > 0);
    assert_eq!(mission(&p.s).objective, "Refuel Main Diesel Generator");
    p.use_entity(p.entity_at_waypoint());
    assert!(p.s.power.fuel >= RESTART_FUEL);
    assert_eq!(mission(&p.s).objective, "Flip Sector Breaker Panel to restore plant power");
    assert!(p.s.enemies.is_empty());
    let (scrap, circuits) = (p.s.resources.scrap, p.s.resources.circuits);
    p.use_entity(p.entity_at_waypoint());

    // Stage 2.
    assert_eq!(mission(&p.s).stage, 2);
    assert!(p.s.power.online() && !mission(&p.s).free_explore);
    assert_eq!((p.s.resources.scrap, p.s.resources.circuits), (scrap + 35, circuits + 15));
    p.walk(Vec3::new(0.0, 0.0, 9.0), |s| flat_distance(s.player.pos, Vec3::new(0.0, 0.0, 9.0)) < 1.0);
    p.s.select_slot(7);
    p.face(p.s.player.pos + Vec3::NEG_Z);
    p.step(InputState { primary_pressed: true, ..Default::default() });
    assert_eq!(p.s.stats.structures_built, 1);
    assert_eq!((mission(&p.s).stage, p.s.beacon), (3, 20.0));

    // Stage 3.
    for released in 1..=3 {
        p.use_entity(p.entity_at_waypoint());
        assert_eq!(p.s.locked_interlocks().count(), 3 - released);
    }
    assert_eq!((mission(&p.s).stage, p.s.beacon), (4, 65.0));

    // Stage 4.
    p.use_entity(p.entity_at_waypoint());
    assert!(p.s.mission.as_ref().unwrap().extracting);
    let started = p.s.time;
    while p.s.mode() == GameMode::Playing {
        if !p.defend() {
            p.step(InputState::default());
        }
        assert!(p.s.time - started < EXTRACTION + 30.0, "the extraction takes too long");
    }
    assert_eq!(p.s.mode(), GameMode::Victory);
    assert!(p.s.time - started > EXTRACTION * 0.9);
    assert_eq!(hud(&p.s).toast.unwrap().text, "VICTORY: PLANT ESCAPED!");
    assert!(p.s.stats().score > 2500);
    assert_eq!(p.s.shift_number(), 4);
}

// ---- Stages ------------------------------------------------------------------------------------

#[test]
fn escape_is_the_default_and_the_title_screen_offers_both() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let mut s = GameSim::new(&assets).unwrap();
    assert_eq!(s.play_mode(), PlayMode::Escape);
    assert!(s.build_render_frame().grid_online, "the title shows a lit plant");
    let settings = ControllerSettings { sensitivity: 2.0, invert_y: true, aim_assist: false };
    s.set_controller_settings(settings);

    s.set_play_mode(PlayMode::Endless);
    s.start_game();
    assert!(s.mission_status().is_none() && s.power.online());
    assert!(s.world.first(EntityKind::Interlock).is_none());
    s.set_play_mode(PlayMode::Escape);
    assert_eq!(s.play_mode(), PlayMode::Endless, "not in the middle of a run");
    s.return_to_title();
    assert_eq!(s.mode(), GameMode::Playing, "nor can it be left without pausing");
    s.restart_game();
    assert_eq!((s.play_mode(), s.controller_settings()), (PlayMode::Endless, settings));

    s.pause_game();
    s.return_to_title();
    s.set_play_mode(PlayMode::Escape);
    s.start_game();
    assert!(mission(&s).free_explore && !s.power.online() && s.power.fuel == 30.0);
    assert_eq!((s.resources.fuel_cans, s.controller_settings()), (0, settings));
}

#[test]
fn exploring_costs_nothing_and_the_breaker_waits_for_fuel() {
    let mut s = escape();
    run(&mut s, 200.0);
    assert!(s.player.flashlight_on && s.player.flashlight_battery == 100.0);
    assert_eq!((s.power.fuel, s.player.hp), (30.0, PLAYER_MAX_HP));
    let breaker = id_of(&s, EntityKind::Breaker);
    approach(&mut s, breaker);
    press_interact(&mut s);
    assert!(s.power.tripped && mission(&s).stage == 1);
}

#[test]
fn power_restoration_brings_two_scouts_that_leave_the_generator_alone() {
    let mut s = at_stage(2);
    s.set_camera_pose([-30.0, 1.72, 30.0], 0.0, 0.0);
    let mut most = 0;
    for _ in 0..90 {
        run(&mut s, 1.0);
        most = most.max(s.enemies.len());
        assert!(s.enemies.iter().all(|e| e.kind == BotKind::Scout));
    }
    assert_eq!((most, s.enemies.len()), (SCOUTS, SCOUTS));
    let gen = s.world.first(EntityKind::GeneratorMain).unwrap();
    assert_eq!(gen.hp, gen.max_hp);
    let near = s.enemies.iter().filter(|e| flat_distance(e.pos, gen.pos) < 14.0).count();
    assert_eq!(near, SCOUTS, "they look around the hub");
}

#[test]
fn any_machine_completes_the_second_stage() {
    for slot in 3..=8 {
        let mut s = at_stage(2);
        build(&mut s, slot, [0.0, 1.72, 9.0], 0.0);
        run(&mut s, DT);
        assert_eq!((mission(&s).stage, s.beacon), (3, 20.0), "slot {slot}");
    }
}

#[test]
fn interlocks_need_the_third_stage_and_power() {
    let mut s = at_stage(2);
    let id = id_of(&s, EntityKind::Interlock);
    let released = |s: &GameSim| 3 - s.locked_interlocks().count();
    s.release_interlock(id);
    assert_eq!(released(&s), 0);

    let mut s = at_stage(3);
    s.power.trip();
    s.release_interlock(id);
    assert_eq!(released(&s), 0);
    assert_eq!(mission(&s).waypoint, Some(s.world.first(EntityKind::Breaker).unwrap().pos.to_array()));
    s.reset_breaker();

    let kinds = |s: &GameSim, kind: &str| hud(s).radar_blips.iter().filter(|b| b.kind == kind).count();
    assert_eq!((kinds(&s, "interlock"), kinds(&s, "interlock_open"), kinds(&s, "objective")), (3, 0, 1));
    let r = s.resources.clone();
    let beacon = s.beacon;
    for _ in 0..2 {
        s.release_interlock(id); // the second press gives nothing
    }
    assert_eq!((s.resources.scrap, s.resources.circuits), (r.scrap + 15, r.circuits + 6));
    assert_eq!((released(&s), s.beacon), (1, beacon + 15.0));
    assert_eq!((kinds(&s, "interlock"), kinds(&s, "interlock_open")), (2, 1));
    assert_eq!(mission(&s).progress, "1 / 3 INTERLOCKS");
}

#[test]
fn interlocks_stand_clear_and_each_can_be_reached_and_used() {
    let mut s = at_stage(3);
    let ids: Vec<u32> = s.locked_interlocks().map(|e| e.id).collect();
    let zones: Vec<_> = s.locked_interlocks().map(|e| world::zone_name(e.pos.x, e.pos.z)).collect();
    assert_eq!(zones, ["NORTH RACKING AISLES", "WEST LOADING DOCK", "SOUTH GENERATOR & BREAKROOM"]);
    for e in s.locked_interlocks() {
        for b in s.world.alive().filter(|b| b.id != e.id) {
            assert!(!e.overlaps(b.min(), b.max()), "{:?} overlaps {:?}", e.label, b.asset);
        }
    }
    for id in ids {
        approach(&mut s, id);
        press_interact(&mut s);
        assert!(s.world.get(id).unwrap().interlock.unwrap().released);
    }
}

#[test]
fn patrols_stay_few_and_never_attack_the_generator() {
    let mut s = at_stage(3);
    s.set_camera_pose([-30.0, 1.72, 30.0], 0.0, 0.0);
    let mut stops = [false; 3];
    let interlocks: Vec<Vec3> = s.locked_interlocks().map(|e| e.pos).collect();
    for _ in 0..240 {
        run(&mut s, 1.0);
        // Keep the player out of it and the lights on.
        s.player.hp = PLAYER_MAX_HP;
        s.power.fuel = 100.0;
        assert!(s.enemies.len() <= PATROL_CAP);
        for (seen, at) in stops.iter_mut().zip(&interlocks) {
            *seen |= s.enemies.iter().any(|e| flat_distance(e.pos, *at) < 5.0);
        }
    }
    assert_eq!(s.enemies.len(), PATROL_CAP);
    assert_eq!(stops, [true; 3], "patrols visit every interlock");
    let gen = s.world.first(EntityKind::GeneratorMain).unwrap();
    assert_eq!(gen.hp, gen.max_hp);
    assert!(s.hazards.surge.is_none(), "surges belong to the endless mode");
}

#[test]
fn siren_draws_patrols_away() {
    let mut s = at_stage(3);
    s.set_camera_pose([-30.0, 1.72, -30.0], 0.0, 0.0);
    s.spawn_enemy(BotKind::Scout, Vec3::new(0.0, 0.0, -20.0));
    s.siren_timer = 11.0;
    run(&mut s, 10.5);
    let siren = s.world.first(EntityKind::Siren).unwrap().pos;
    assert!(flat_distance(s.enemies[0].pos, siren) < 8.0, "bot at {}", s.enemies[0].pos);
}

#[test]
fn bots_never_enter_next_to_the_player() {
    let mut s = at_stage(3);
    for (x, z) in [(26.0, 0.0), (26.0, 8.0), (26.0, -8.0), (-28.0, -28.0), (0.0, 9.0)] {
        s.set_camera_pose([x, 1.72, z], 0.0, 0.0);
        for _ in 0..30 {
            s.spawn_from_queue(BotKind::Scout);
            let d = flat_distance(s.enemies.pop().unwrap().pos, s.player.pos);
            assert!(d >= 12.0, "{d}m from a player at ({x}, {z})");
        }
    }
}

#[test]
fn the_beacon_waits_for_the_extraction() {
    let mut s = at_stage(4);
    s.resources.batteries = 3;
    s.add_beacon(90.0);
    assert_eq!((s.beacon, s.mode()), (BEACON_HOLD, GameMode::Playing));
    s.inject_battery();
    assert_eq!(s.resources.batteries, 3, "batteries are not wasted early");
    s.enemies.clear();
    run(&mut s, 60.0);
    assert!(s.enemies.is_empty() && s.beacon == BEACON_HOLD, "time to prepare");

    s.beacon = 65.0;
    let breaker = id_of(&s, EntityKind::Breaker);
    approach(&mut s, breaker);
    press_interact(&mut s);
    assert_eq!(s.director.phase, ShiftPhase::Wave);
    assert_eq!(s.director.queue.len(), FINAL_WAVE.len());
    let left = hud(&s).shift.phase_timer;
    assert!((left - EXTRACTION).abs() < 0.1);
    let charge = |s: &mut GameSim| {
        let before = s.beacon;
        run(s, 1.0);
        s.beacon - before
    };
    let plain = charge(&mut s);
    assert!((plain - 35.0 / EXTRACTION).abs() < 0.01);
    s.inject_battery();
    assert_eq!(s.resources.batteries, 2);
    assert!((charge(&mut s) / plain - 1.25).abs() < 0.02);
    s.power.trip();
    assert_eq!(charge(&mut s), 0.0, "no charge in a blackout");
}

#[test]
fn final_wave_is_six_bots_with_one_heavy_and_one_drone() {
    let count = |kind| FINAL_WAVE.iter().filter(|k| **k == kind).count();
    assert_eq!((FINAL_WAVE.len(), count(BotKind::Heavy), count(BotKind::EmpDrone)), (6, 1, 1));
    let mut s = at_stage(4);
    s.enemies.clear();
    s.start_extraction();
    let mut seen = Vec::new();
    while s.mode() == GameMode::Playing {
        run(&mut s, 0.1);
        seen.extend(std::mem::take(&mut s.enemies).iter().map(|e| e.kind));
    }
    assert_eq!((seen.len(), s.mode()), (6, GameMode::Victory));
}

#[test]
fn supplies_never_run_out_for_good() {
    let mut s = at_stage(3);
    s.set_camera_pose([-30.0, 1.72, -20.0], 0.0, 0.0);
    for e in &mut s.world.entities {
        e.alive &= !matches!(e.kind, EntityKind::PickupFuel | EntityKind::LootCrate);
    }
    (s.resources.fuel_cans, s.power.fuel) = (0, 0.0);
    run(&mut s, 0.1);
    assert!(!s.power.online());
    let status = mission(&s);
    assert!(status.objective.starts_with("Collect Propane Fuel Tank") && status.waypoint.is_some());
    assert!(s.world.first(EntityKind::LootCrate).is_some());
}

#[test]
fn objective_is_marked_on_the_floor_and_the_radar() {
    let mut s = escape();
    let at = waypoint(&s);
    let beam = |s: &mut GameSim| {
        let blocks = s.build_render_frame().blocks;
        blocks.iter().filter(|b| b.color[3] < 0.5 && b.center[0] == at.x && b.center[2] == at.z).count()
    };
    assert_eq!(beam(&mut s), 2);
    let blips = hud(&s).radar_blips;
    let marks: Vec<_> = blips.iter().filter(|b| b.kind == "objective").collect();
    assert_eq!((marks.len(), marks[0].x, marks[0].z), (1, at.x, at.z));
    s.set_camera_pose([at.x + 2.0, 1.72, at.z], 0.0, 0.0);
    assert_eq!(beam(&mut s), 0, "out of the way up close");
}

#[test]
fn snapshot_uses_the_names_the_page_reads() {
    let s = escape();
    let json = serde_json::to_value(hud(&s)).unwrap();
    assert_eq!(json["playMode"], "escape");
    for key in ["stage", "totalStages", "title", "objective", "hint", "progress", "waypoint", "freeExplore"] {
        assert!(!json["mission"][key].is_null(), "mission.{key}");
    }
    assert_eq!(json["controllerSettings"]["aimAssist"], true);
    assert!(json["padDebug"].is_null(), "only with a controller");
}

// ---- Looking with the stick --------------------------------------------------------------------

/// Turn made in half a second with the stick held at (1, 0.5).
fn turn(s: &mut GameSim, controller_active: bool) -> (f32, f32) {
    let (yaw, pitch) = (s.player.yaw, s.player.pitch);
    let held = InputState { look_x: 1.0, look_y: 0.5, controller_active, ..Default::default() };
    run_with(s, 0.5, &held);
    (s.player.yaw - yaw, s.player.pitch - pitch)
}

#[test]
fn sensitivity_and_inversion_change_the_stick() {
    let mut s = sandbox();
    s.settings.aim_assist = false;
    let (yaw, pitch) = turn(&mut s, true);
    assert!(yaw < 0.0 && pitch > 0.0, "right turns right, up looks up");
    s.set_controller_settings(ControllerSettings { sensitivity: 2.0, invert_y: true, aim_assist: false });
    s.player.pitch = 0.0;
    let (fast_yaw, flipped) = turn(&mut s, true);
    assert!((fast_yaw - 2.0 * yaw).abs() < 1e-3);
    assert!((flipped + 2.0 * pitch).abs() < 1e-3);

    for (given, kept) in [(0.1, 0.5), (9.0, 2.5), (f32::NAN, 1.0)] {
        s.set_controller_settings(ControllerSettings { sensitivity: given, ..Default::default() });
        assert_eq!(s.controller_settings().sensitivity, kept);
    }
}

#[test]
fn aim_sticks_to_bots_and_usable_things_for_controllers_only() {
    // One step of turning, looking at `target` from `from`.
    let rate = |target: Vec3, from: Vec3, assist: bool, controller_active: bool| {
        let mut s = sandbox();
        s.settings.aim_assist = assist;
        if target.x == 0.0 {
            s.spawn_enemy(BotKind::Heavy, Vec3::new(target.x, 0.0, target.z));
        }
        look_at(&mut s, from, target);
        let yaw = s.player.yaw;
        s.step(DT, &mut InputState { look_x: 1.0, controller_active, ..Default::default() });
        (yaw - s.player.yaw) / (STICK_YAW_RATE * DT)
    };
    let is = |a: f32, b: f32| (a - b).abs() < 1e-2;
    let bot = Vec3::new(0.0, 1.1, 5.0);
    let near = Vec3::new(0.0, EYE_HEIGHT, 10.0);
    assert!(is(rate(bot, near, true, true), AIM_ASSIST_RATE));
    assert!(is(rate(bot, near, false, true), 1.0), "switched off");
    assert!(is(rate(bot, near, true, false), 1.0), "keyboard and mouse");
    assert!(is(rate(bot, Vec3::new(20.0, EYE_HEIGHT, 5.0), true, true), 1.0), "too far");

    let s = sandbox();
    let breaker = s.world.first(EntityKind::Breaker).unwrap().center();
    assert!(is(rate(breaker, breaker + Vec3::new(-4.5, 0.9, 0.0), true, true), AIM_ASSIST_RATE));
    let welder = s.world.alive().find(|e| e.asset == AssetKey::Welder).unwrap().center();
    assert!(is(rate(welder, welder + Vec3::new(0.0, 1.2, 4.0), true, true), 1.0), "scenery");
}
