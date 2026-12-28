use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKey {
    Generator,
    Fabricator,
    Welder,
    Turret,
    Conveyor,
    Breaker,
    Siren,
    Workbench,
    Rack,
    Forklift,
    Pallet,
    Crate,
    Box,
    Drum,
    Barricade,
    Floodlight,
    ScoutBot,
    HeavyBot,
    Charger,
    Sledge,
    Drill,
    Medkit,
    Battery,
    Fuel,
    Extinguisher,
    Vending,
}

impl AssetKey {
    pub const ALL: [AssetKey; 26] = [
        AssetKey::Generator,
        AssetKey::Fabricator,
        AssetKey::Welder,
        AssetKey::Turret,
        AssetKey::Conveyor,
        AssetKey::Breaker,
        AssetKey::Siren,
        AssetKey::Workbench,
        AssetKey::Rack,
        AssetKey::Forklift,
        AssetKey::Pallet,
        AssetKey::Crate,
        AssetKey::Box,
        AssetKey::Drum,
        AssetKey::Barricade,
        AssetKey::Floodlight,
        AssetKey::ScoutBot,
        AssetKey::HeavyBot,
        AssetKey::Charger,
        AssetKey::Sledge,
        AssetKey::Drill,
        AssetKey::Medkit,
        AssetKey::Battery,
        AssetKey::Fuel,
        AssetKey::Extinguisher,
        AssetKey::Vending,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            AssetKey::Generator => "generator",
            AssetKey::Fabricator => "fabricator",
            AssetKey::Welder => "welder",
            AssetKey::Turret => "turret",
            AssetKey::Conveyor => "conveyor",
            AssetKey::Breaker => "breaker",
            AssetKey::Siren => "siren",
            AssetKey::Workbench => "workbench",
            AssetKey::Rack => "rack",
            AssetKey::Forklift => "forklift",
            AssetKey::Pallet => "pallet",
            AssetKey::Crate => "crate",
            AssetKey::Box => "box",
            AssetKey::Drum => "drum",
            AssetKey::Barricade => "barricade",
            AssetKey::Floodlight => "floodlight",
            AssetKey::ScoutBot => "scout_bot",
            AssetKey::HeavyBot => "heavy_bot",
            AssetKey::Charger => "charger",
            AssetKey::Sledge => "sledge",
            AssetKey::Drill => "drill",
            AssetKey::Medkit => "medkit",
            AssetKey::Battery => "battery",
            AssetKey::Fuel => "fuel",
            AssetKey::Extinguisher => "extinguisher",
            AssetKey::Vending => "vending",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimReadyAssetMeta {
    pub key: AssetKey,
    pub simready_id: String,
    pub label: String,
    pub role: String,
    pub model_url: String,
    pub thumb_url: Option<String>,
    pub dimensions: [f32; 3],
    pub mass_kg: f32,
    pub material: String,
    pub density: f32,
    pub friction: f32,
    pub glb_bytes: u64,
    pub license: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimReadyManifest {
    pub dataset: String,
    pub license: String,
    pub count: usize,
    pub assets: HashMap<AssetKey, SimReadyAssetMeta>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildableType {
    Barricade,
    Floodlight,
    Conveyor,
    Fabricator,
    Turret,
    AuxGenerator,
}

#[derive(Debug, Clone, Copy)]
pub struct BuildableRecipe {
    pub kind: BuildableType,
    pub slot: u8, // 3..=8
    pub name: &'static str,
    pub short_name: &'static str,
    pub asset_key: AssetKey,
    pub scrap_cost: i32,
    pub circuit_cost: i32,
    pub power_delta: i32,
    pub max_hp: f32,
    pub target_height: f32,
}

pub const BUILDABLE_RECIPES: [BuildableRecipe; 6] = [
    BuildableRecipe {
        kind: BuildableType::Barricade,
        slot: 3,
        name: "Steel Barricade",
        short_name: "BARRICADE",
        asset_key: AssetKey::Barricade,
        scrap_cost: 15,
        circuit_cost: 0,
        power_delta: 0,
        max_hp: 220.0,
        target_height: 1.35,
    },
    BuildableRecipe {
        kind: BuildableType::Floodlight,
        slot: 4,
        name: "Tripod Floodlight",
        short_name: "FLOODLIGHT",
        asset_key: AssetKey::Floodlight,
        scrap_cost: 12,
        circuit_cost: 3,
        power_delta: -6,
        max_hp: 90.0,
        target_height: 1.95,
    },
    BuildableRecipe {
        kind: BuildableType::Conveyor,
        slot: 5,
        name: "Conveyor Belt",
        short_name: "CONVEYOR",
        asset_key: AssetKey::Conveyor,
        scrap_cost: 14,
        circuit_cost: 3,
        power_delta: -4,
        max_hp: 130.0,
        target_height: 1.0,
    },
    BuildableRecipe {
        kind: BuildableType::Fabricator,
        slot: 6,
        name: "Auto-Fabricator",
        short_name: "FABRICATOR",
        asset_key: AssetKey::Fabricator,
        scrap_cost: 24,
        circuit_cost: 8,
        power_delta: -12,
        max_hp: 140.0,
        target_height: 1.45,
    },
    BuildableRecipe {
        kind: BuildableType::Turret,
        slot: 7,
        name: "Pressurized Arc Turret",
        short_name: "ARC TURRET",
        asset_key: AssetKey::Turret,
        scrap_cost: 28,
        circuit_cost: 10,
        power_delta: -14,
        max_hp: 150.0,
        target_height: 1.45,
    },
    BuildableRecipe {
        kind: BuildableType::AuxGenerator,
        slot: 8,
        name: "Aux Diesel Generator",
        short_name: "AUX GEN",
        asset_key: AssetKey::Generator,
        scrap_cost: 32,
        circuit_cost: 8,
        power_delta: 40,
        max_hp: 200.0,
        target_height: 1.15,
    },
];

pub fn recipe_for(kind: BuildableType) -> &'static BuildableRecipe {
    BUILDABLE_RECIPES
        .iter()
        .find(|r| r.kind == kind)
        .expect("recipe exists")
}

pub fn buildable_for_slot(slot: u8) -> Option<BuildableType> {
    BUILDABLE_RECIPES.iter().find(|r| r.slot == slot).map(|r| r.kind)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameMode {
    Title,
    Playing,
    Paused,
    Victory,
    Gameover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShiftPhase {
    Prep,
    Wave,
    Victory,
    Gameover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Decor,
    GeneratorMain,
    Breaker,
    Siren,
    Vending,
    Workbench,
    LootCrate,
    PickupMedkit,
    PickupBattery,
    PickupFuel,
    PickupScrap,
    Drum,
    Extinguisher,
    ChargerDock,
    BuiltStructure,
    /// A sector console of the Escape Protocol campaign.
    Interlock,
}

/// What a run is about, chosen on the title screen.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayMode {
    /// Four-stage campaign: restore power, automate, release the interlocks, extract.
    #[default]
    Escape,
    /// Five escalating lockdown waves.
    Endless,
}

/// Rogue bot archetypes. Their numbers live in `sim::enemies`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotKind {
    Scout,
    Heavy,
    /// Hovers at eye level, drains turrets and jams the flashlight.
    EmpDrone,
    /// Flanks through the racking aisles and melts barricades.
    ArcStalker,
    /// Hunts in packs and rushes the generator during blackouts.
    MicroRover,
}

/// Serialized for web/web_audio.js as `{"type": "metal_hit", "heavy": true}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SoundEvent {
    Footstep { sprinting: bool },
    Swing,
    MetalHit { heavy: bool },
    DrillPulse,
    TurretZap,
    Build,
    Pickup,
    Explosion,
    BotDestroy,
    Alarm,
    PlayerHurt,
    CryoBlast,
    Click,
    EmpPulse,
    ArcWeld,
    PipeBurst,
    GridSurge,
    /// An objective was completed.
    Chime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParticleEventKind {
    Sparks,
    Explosion,
    Cryo,
    Build,
    Hit,
    /// One small puff; continuous sources emit many.
    Steam,
    Fire,
}

#[derive(Debug, Clone, Copy)]
pub struct ParticleEvent {
    pub pos: [f32; 3],
    pub kind: ParticleEventKind,
    pub color: [f32; 3],
}

#[derive(Debug, Clone, Copy)]
pub struct BeamEvent {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub color: [f32; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resources {
    pub scrap: i32,
    pub circuits: i32,
    pub fuel_cans: i32,
    pub batteries: i32,
    pub medkits: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerState {
    pub generated_kw: i32,
    pub consumed_kw: i32,
    pub fuel: f32,
    pub max_fuel: f32,
    pub breaker_tripped: bool,
    pub grid_online: bool,
    pub efficiency: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShiftState {
    pub shift_number: u32,
    pub max_shifts: u32,
    pub phase: ShiftPhase,
    pub phase_timer: f32,
    pub enemies_remaining: usize,
    pub enemies_to_spawn: usize,
    pub beacon_charge: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedTarget {
    pub entity_id: u32,
    pub label: String,
    pub prompt: String,
    pub secondary_prompt: Option<String>,
    pub simready_id: String,
    pub material: String,
    pub mass_kg: f32,
    pub dimensions: [f32; 3],
    pub hp: Option<i32>,
    pub max_hp: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RadarBlip {
    pub x: f32,
    pub z: f32,
    #[serde(rename = "type")]
    /// "enemy" | "heavy" | "drone" | "stalker" | "rover" | "turret" | "generator" | "dock" |
    /// "loot" | "hazard" | "interlock" | "interlock_open" | "objective"
    pub kind: String,
}

/// A facility event in progress, for the HUD.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HazardStatus {
    pub label: String,
    #[serde(rename = "type")]
    pub kind: String, // "warn" | "danger" | "good" | "cryo"
    /// Until the current stage ends.
    pub seconds: f32,
    pub x: f32,
    pub z: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameStats {
    pub bots_destroyed: u32,
    /// Points earned for those bots; each archetype has its own bounty.
    pub bot_points: u32,
    pub structures_built: u32,
    pub items_salvaged: u32,
    pub time_survived_sec: f32,
    /// Filled in by `GameSim::stats`; see `shift_score`.
    pub score: u32,
}

impl GameStats {
    /// Points for a run. Depends only on its arguments, so equal runs always score the same.
    pub fn shift_score(&self, shift_number: u32, beacon_charge: f32, victory: bool) -> u32 {
        [
            self.bot_points,
            self.structures_built.saturating_mul(75),
            self.items_salvaged.saturating_mul(35),
            shift_number.saturating_sub(1).saturating_mul(500),
            (beacon_charge as u32).saturating_mul(20),
            if victory { 2500 } else { 0 },
        ]
        .into_iter()
        .fold(0, u32::saturating_add)
    }
}

/// Where the player stands in the Escape Protocol campaign.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionStatus {
    /// 1..=4
    pub stage: u32,
    pub total_stages: u32,
    pub title: String,
    pub objective: String,
    pub hint: String,
    pub progress: String,
    /// Where the objective is, for the radar, the beam and the distance readout.
    pub waypoint: Option<[f32; 3]>,
    /// No clock and no hostiles.
    pub free_explore: bool,
}

/// Look settings from the pause screen. They apply to the controller's right stick.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControllerSettings {
    /// Multiplies the look rate, within `SENSITIVITY`.
    pub sensitivity: f32,
    pub invert_y: bool,
    /// Slow the stick down while the crosshair is over something worth aiming at.
    pub aim_assist: bool,
}

impl ControllerSettings {
    pub const SENSITIVITY: std::ops::RangeInclusive<f32> = 0.5..=2.5;

    /// The same settings with the sensitivity forced into range.
    pub fn sanitized(self) -> Self {
        let (min, max) = Self::SENSITIVITY.into_inner();
        let sensitivity = if self.sensitivity.is_finite() {
            self.sensitivity.clamp(min, max)
        } else {
            Self::default().sensitivity
        };
        ControllerSettings { sensitivity, ..self }
    }
}

impl Default for ControllerSettings {
    fn default() -> Self {
        ControllerSettings {
            sensitivity: 1.0,
            invert_y: false,
            aim_assist: true,
        }
    }
}

/// Live controller readings before deadzones, for the pause screen. Right and up are positive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PadDebug {
    pub lx: f32,
    pub ly: f32,
    pub rx: f32,
    pub ry: f32,
    pub l2: f32,
    pub r2: f32,
    /// How the hardware is being read, such as "standard" or "sony-hid".
    pub mapping: String,
}

/// Runs saved before there was a choice were all endless ones.
fn endless() -> PlayMode {
    PlayMode::Endless
}

/// One finished run on the leaderboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScoreEntry {
    pub callsign: String,
    pub score: u32,
    /// Shift reached, or stage in the Escape Protocol.
    pub shift: u32,
    #[serde(default = "endless")]
    pub play_mode: PlayMode,
    pub bots: u32,
    pub victory: bool,
    pub timestamp_sec: u64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ControllerKind {
    #[default]
    None,
    // "playstation", which `snake_case` would spell "play_station".
    PlayStation,
    Xbox,
    Generic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToastMsg {
    pub text: String,
    pub kind: String, // "info" | "warn" | "good" | "danger"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HudSnapshot {
    pub mode: GameMode,
    pub play_mode: PlayMode,
    /// Set in the Escape Protocol only.
    pub mission: Option<MissionStatus>,
    pub hp: i32,
    pub max_hp: i32,
    pub stamina: i32,
    pub max_stamina: i32,
    pub flashlight_on: bool,
    pub flashlight_battery: i32,
    pub active_slot: u8,
    pub resources: Resources,
    pub power: PowerState,
    pub shift: ShiftState,
    pub zone_name: String,
    pub scanned: Option<ScannedTarget>,
    pub player_x: f32,
    pub player_z: f32,
    pub player_yaw: f32,
    pub radar_blips: Vec<RadarBlip>,
    pub siren_active_timer: f32,
    pub hazards: Vec<HazardStatus>,
    /// An EMP drone is close enough to disrupt the flashlight.
    pub flashlight_jammed: bool,
    pub stats: GameStats,
    pub toast: Option<ToastMsg>,
    pub fps: u32,
    pub muted: bool,
    pub damage_flash: bool,
    pub heal_flash: bool,
    pub backend: String,
    /// The connected controller, whether or not it is in use.
    pub controller_kind: ControllerKind,
    pub controller_name: Option<String>,
    /// The controller was used more recently than the keyboard and mouse.
    pub controller_active: bool,
    pub controller_settings: ControllerSettings,
    /// Set while a controller is connected.
    pub pad_debug: Option<PadDebug>,
    /// Best runs, highest first.
    pub top_scores: Vec<ScoreEntry>,
    /// The run that just ended beat every earlier one.
    pub is_new_high_score: bool,
}

#[derive(Debug, Clone)]
pub struct RenderInstance {
    pub asset: AssetKey,
    pub pos: [f32; 3],
    pub rot_y: f32,
    pub target_height: f32,
    pub tint: [f32; 4], // rgba multiplier; a < 1.0 or tint used for hit flash / hologram
    pub emissive: [f32; 3],
}

/// A solid-coloured box: procedural detail on bots, pipes and hazards.
#[derive(Debug, Clone)]
pub struct BlockInstance {
    pub center: [f32; 3],
    pub size: [f32; 3],
    pub rot_y: f32,
    pub color: [f32; 4],
    pub emissive: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct PointLightDesc {
    pub pos: [f32; 3],
    pub color: [f32; 3],
    pub intensity: f32,
    pub radius: f32,
    pub dir: [f32; 3],       // zero for omni point light, unit vec for spot light
    pub spot_cos: f32,       // -1.0 for point light, cos(half_angle) for spot light
}

#[derive(Debug, Clone)]
pub struct BuildGhostDesc {
    pub asset: AssetKey,
    pub pos: [f32; 3],
    pub rot_y: f32,
    pub target_height: f32,
    pub valid: bool,
}

#[derive(Debug, Clone)]
pub struct HpBarDesc {
    pub pos: [f32; 3],
    pub ratio: f32,
    pub color: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct RenderFrame {
    pub camera_pos: [f32; 3],
    pub camera_yaw: f32,
    pub camera_pitch: f32,
    pub is_title: bool,
    pub title_look_at: [f32; 3],
    pub screen_shake: f32,
    pub active_slot: u8,
    pub swing_progress: f32,
    pub swing_is_drill: bool,
    pub walk_bob_phase: f32,
    pub walk_speed_norm: f32,
    pub grid_online: bool,
    pub power_efficiency: f32,
    pub wave_active: bool,
    pub siren_active: bool,
    pub instances: Vec<RenderInstance>,
    pub blocks: Vec<BlockInstance>,
    /// Coolant on the floor, as (centre, radius).
    pub puddle: Option<([f32; 3], f32)>,
    pub lights: Vec<PointLightDesc>,
    pub ghost: Option<BuildGhostDesc>,
    pub hp_bars: Vec<HpBarDesc>,
    pub new_particles: Vec<ParticleEvent>,
    pub new_beams: Vec<BeamEvent>,
}
