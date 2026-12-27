//! Controller support shared by the native window and the browser host.
//!
//! The hosts only read hardware: `native::Pads` through gilrs, and web/play.html through
//! `navigator.getGamepads()`. Both hand a `PadFrame` to `Gamepad`, which does everything else,
//! so a controller behaves the same in the two builds.

use crate::input::{Command, Controls, PadHeld};
use crate::types::{ControllerKind, GameMode, HudSnapshot};

const SONY_VENDOR: u16 = 0x054c;
const MICROSOFT_VENDOR: u16 = 0x045e;

const MOVE_DEADZONE: f32 = 0.15;
const LOOK_DEADZONE: f32 = 0.14;
/// Above 1 this softens small deflections, for fine aim, and keeps full deflection at 1.
const STICK_CURVE: f32 = 1.8;
/// A trigger counts as pressed above the first value, then as released below the second, so
/// that a finger resting at the threshold does not stutter.
const TRIGGER_PRESS: f32 = 0.35;
const TRIGGER_RELEASE: f32 = 0.25;
/// Stick output that marks the controller as the device in use.
const ACTIVE_DEFLECTION: f32 = 0.05;
/// Time after a run ends before the confirm button restarts it: jumping uses the same button.
const END_CONFIRM_DELAY: f32 = 0.8;

const SLEDGE_SLOT: u8 = 1;
const TURRET_SLOT: u8 = 7;

/// Button bits, numbered like the W3C standard gamepad. Names follow the PlayStation layout.
pub mod button {
    pub const CROSS: u32 = 1 << 0;
    pub const CIRCLE: u32 = 1 << 1;
    pub const SQUARE: u32 = 1 << 2;
    pub const TRIANGLE: u32 = 1 << 3;
    pub const L1: u32 = 1 << 4;
    pub const R1: u32 = 1 << 5;
    pub const L2: u32 = 1 << 6;
    pub const R2: u32 = 1 << 7;
    pub const OPTIONS: u32 = 1 << 9;
    pub const L3: u32 = 1 << 10;
    pub const DPAD_LEFT: u32 = 1 << 14;
    pub const DPAD_RIGHT: u32 = 1 << 15;
}

impl ControllerKind {
    /// Identify a controller from the name its driver or browser reports and its USB vendor.
    pub fn detect(name: &str, vendor: Option<u16>) -> Self {
        let name = name.to_lowercase();
        let has = |marks: &[&str]| marks.iter().any(|mark| name.contains(mark));
        const SONY: [&str; 6] = ["054c", "dualsense", "dualshock", "playstation", "ps5", "ps4"];
        if vendor == Some(SONY_VENDOR) || has(&SONY) {
            ControllerKind::PlayStation
        } else if vendor == Some(MICROSOFT_VENDOR) || has(&["xbox", "045e", "xinput"]) {
            // Checked before the next one because of the "Xbox Wireless Controller".
            ControllerKind::Xbox
        } else if has(&["wireless controller"]) {
            // All that a DualShock 4 or DualSense calls itself on some systems.
            ControllerKind::PlayStation
        } else {
            ControllerKind::Generic
        }
    }
}

/// A short name for the HUD.
fn display_name(id: &str, kind: ControllerKind, product: Option<u16>) -> String {
    let lower = id.to_lowercase();
    let is = |marks: &[&str], products: &[u16]| {
        marks.iter().any(|mark| lower.contains(mark)) || product.is_some_and(|p| products.contains(&p))
    };
    if kind == ControllerKind::PlayStation {
        if is(&["dualsense", "ps5", "0ce6", "0df2"], &[0x0ce6, 0x0df2]) {
            return "DualSense".to_string();
        }
        if is(&["dualshock", "ps4", "05c4", "09cc"], &[0x05c4, 0x09cc]) {
            return "DualShock 4".to_string();
        }
    }
    // Chrome appends the layout and USB ids in parentheses.
    let name = id.split(" (").next().unwrap_or(id).trim();
    if name.is_empty() {
        "Controller".to_string()
    } else {
        name.chars().take(40).collect()
    }
}

/// Apply a radial deadzone and the response curve. Direction is kept, and the magnitude runs
/// smoothly from 0 at the edge of the deadzone to 1 at full deflection.
pub fn shape_stick(x: f32, y: f32, deadzone: f32) -> (f32, f32) {
    let mag = x.hypot(y);
    if !mag.is_finite() || mag <= deadzone {
        return (0.0, 0.0);
    }
    let tilt = ((mag - deadzone) / (1.0 - deadzone)).min(1.0);
    let scale = tilt.powf(STICK_CURVE) / mag;
    (x * scale, y * scale)
}

/// Raw controller state. Stick axes run -1..=1 with right and up positive.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct PadFrame {
    pub left: (f32, f32),
    pub right: (f32, f32),
    /// L2 and R2, 0..=1.
    pub triggers: (f32, f32),
    /// `button` bits. L2 and R2 are taken from `triggers` instead.
    pub buttons: u32,
}

/// One effect for a controller's two motors, with magnitudes in 0..=1.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rumble {
    pub strong: f32,
    pub weak: f32,
    pub duration_ms: u32,
}

/// Turns controller state into game input.
pub struct Gamepad {
    kind: ControllerKind,
    name: Option<String>,
    frame: PadFrame,
    /// Physically pressed as of the last update, triggers included.
    down: u32,
    /// Pressed before the last mode change; ignored until released.
    stale: u32,
    mode: GameMode,
    mode_age: f32,
    sprint: bool,
    connected: bool,
    disconnected: bool,
    /// Strength and seconds left of the playing effect.
    rumble: (f32, f32),
}

impl Default for Gamepad {
    fn default() -> Self {
        Gamepad {
            kind: ControllerKind::None,
            name: None,
            frame: PadFrame::default(),
            down: 0,
            stale: 0,
            mode: GameMode::Title,
            mode_age: 0.0,
            sprint: false,
            connected: false,
            disconnected: false,
            rumble: (0.0, 0.0),
        }
    }
}

impl Gamepad {
    pub fn connect(&mut self, id: &str, vendor: Option<u16>, product: Option<u16>) {
        self.kind = ControllerKind::detect(id, vendor);
        self.name = Some(display_name(id, self.kind, product));
        self.connected = true;
    }

    pub fn disconnect(&mut self) {
        if self.kind != ControllerKind::None {
            self.kind = ControllerKind::None;
            self.name = None;
            self.frame = PadFrame::default();
            self.disconnected = true;
        }
    }

    pub fn set_frame(&mut self, frame: PadFrame) {
        self.frame = frame;
    }

    /// Feed the latest frame into `controls`. Call once per frame, before the hosts look for
    /// mode changes.
    pub fn update(
        &mut self,
        dt: f32,
        mode: GameMode,
        active_slot: u8,
        controls: &mut Controls,
    ) -> Option<Command> {
        use button::*;

        let was_down = self.down;
        let trigger = |value: f32, bit: u32| {
            let threshold = if was_down & bit != 0 { TRIGGER_RELEASE } else { TRIGGER_PRESS };
            if value > threshold { bit } else { 0 }
        };
        self.down = (self.frame.buttons & !(L2 | R2))
            | trigger(self.frame.triggers.0, L2)
            | trigger(self.frame.triggers.1, R2);

        self.mode_age += dt;
        if mode != self.mode {
            self.mode = mode;
            self.mode_age = 0.0;
            self.stale = self.down;
            self.sprint = false;
        }
        self.stale &= self.down;
        let held = |bit: u32| self.down & !self.stale & bit != 0;
        let pressed = |bit: u32| held(bit) && was_down & bit == 0;

        let move_axes = shape_stick(self.frame.left.0, self.frame.left.1, MOVE_DEADZONE);
        let look_axes = shape_stick(self.frame.right.0, self.frame.right.1, LOOK_DEADZONE);
        let deflection = move_axes.0.hypot(move_axes.1).max(look_axes.0.hypot(look_axes.1));
        let any_press = self.down & !was_down != 0;
        if std::mem::take(&mut self.connected) || any_press || deflection > ACTIVE_DEFLECTION {
            controls.pad_active = true;
        }
        if std::mem::take(&mut self.disconnected) {
            controls.set_pad(PadHeld::default());
            let in_use = std::mem::take(&mut controls.pad_active);
            // Do not leave the player defenceless.
            return (in_use && mode == GameMode::Playing).then_some(Command::TogglePause);
        }

        if mode != GameMode::Playing {
            controls.set_pad(PadHeld::default());
            let confirm = pressed(CROSS);
            return match mode {
                GameMode::Paused if confirm || pressed(OPTIONS) => Some(Command::TogglePause),
                GameMode::Title if confirm => Some(Command::Confirm),
                GameMode::Victory | GameMode::Gameover
                    if confirm && self.mode_age >= END_CONFIRM_DELAY =>
                {
                    Some(Command::Confirm)
                }
                _ => None,
            };
        }

        // Click to sprint until the stick is let go, or click again to stop.
        let sprint = (self.sprint != pressed(L3)) && move_axes != (0.0, 0.0);
        let next = PadHeld {
            move_axes,
            look_axes,
            sprint,
            jump: held(CROSS),
            primary: held(R2),
        };
        controls.set_pad(next);
        let input = &mut controls.input;
        input.interact_pressed |= pressed(SQUARE);
        input.flashlight_pressed |= pressed(TRIANGLE);
        input.medkit_pressed |= pressed(CIRCLE);
        // Rotates a hologram, or recycles with a tool in hand.
        input.secondary_pressed |= pressed(L2);
        if pressed(DPAD_LEFT) {
            input.select_slot = Some(SLEDGE_SLOT);
        }
        if pressed(DPAD_RIGHT) {
            input.select_slot = Some(TURRET_SLOT);
        }
        if pressed(L1) {
            controls.step_slot(false, active_slot);
        }
        if pressed(R1) {
            controls.step_slot(true, active_slot);
        }
        let pause = pressed(OPTIONS);
        self.sprint = sprint;
        pause.then_some(Command::TogglePause)
    }

    /// The effect to start now, given the `strength` (0..=1) of this frame's events. A weaker
    /// event never cuts a stronger effect short.
    pub fn rumble(&mut self, dt: f32, strength: f32, controls: &Controls) -> Option<Rumble> {
        let (playing, left) = &mut self.rumble;
        *left -= dt;
        if *left <= 0.0 {
            *playing = 0.0;
        }
        let strength = strength.clamp(0.0, 1.0);
        let usable = self.kind != ControllerKind::None && controls.pad_active;
        if !usable || strength < 0.02 || strength < *playing {
            return None;
        }
        let duration_ms = (70.0 + 230.0 * strength) as u32;
        self.rumble = (strength, duration_ms as f32 / 1000.0);
        Some(Rumble {
            // The heavy motor is for impacts; light events only buzz.
            strong: strength * strength,
            weak: strength,
            duration_ms,
        })
    }

    pub fn describe(&self, controls: &Controls, hud: &mut HudSnapshot) {
        hud.controller_kind = self.kind;
        hud.controller_name = self.name.clone();
        hud.controller_active = self.kind != ControllerKind::None && controls.pad_active;
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod native {
    //! Controllers of the desktop build.

    use super::{button, Gamepad, PadFrame, Rumble};
    use gilrs::ev::filter::{axis_dpad_to_button, Filter};
    use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Replay, Ticks};
    use gilrs::{Axis, Button, EventType, GamepadId, Gilrs, GilrsBuilder};

    const BUTTONS: [(Button, u32); 10] = [
        (Button::South, button::CROSS),
        (Button::East, button::CIRCLE),
        (Button::West, button::SQUARE),
        (Button::North, button::TRIANGLE),
        (Button::LeftTrigger, button::L1),
        (Button::RightTrigger, button::R1),
        (Button::Start, button::OPTIONS),
        (Button::LeftThumb, button::L3),
        (Button::DPadLeft, button::DPAD_LEFT),
        (Button::DPadRight, button::DPAD_RIGHT),
    ];

    /// Every attached controller; the one that last had a button pressed drives the game.
    pub struct Pads {
        /// `None` where the system offers no controller support.
        gilrs: Option<Gilrs>,
        current: Option<GamepadId>,
        /// Dropping an effect stops it.
        effect: Option<Effect>,
    }

    impl Pads {
        pub fn new() -> Self {
            // `Gamepad` applies its own deadzone, which needs unfiltered axes.
            let gilrs = GilrsBuilder::new().with_default_filters(false).build();
            Pads {
                gilrs: gilrs.map_err(|e| log::warn!("no controller support: {e}")).ok(),
                current: None,
                effect: None,
            }
        }

        /// Read the hardware. Without `focused` the controls read as released, so that a
        /// controller in use by another application does not play the game.
        pub fn poll(&mut self, pad: &mut Gamepad, focused: bool) {
            let Some(gilrs) = &mut self.gilrs else {
                return;
            };
            let mut chosen = self.current;
            while let Some(event) = gilrs.next_event().filter_ev(&axis_dpad_to_button, gilrs) {
                gilrs.update(&event);
                match event.event {
                    EventType::ButtonPressed(..) => chosen = Some(event.id),
                    // It may come back as another model under the same id.
                    EventType::Disconnected if self.current == Some(event.id) => self.current = None,
                    _ => {}
                }
            }
            let chosen = chosen
                .filter(|id| gilrs.connected_gamepad(*id).is_some())
                .or_else(|| gilrs.gamepads().next().map(|(id, _)| id));

            let Some(id) = chosen else {
                self.current = None;
                self.effect = None;
                return pad.disconnect();
            };
            let source = gilrs.gamepad(id);
            if self.current != chosen {
                self.current = chosen;
                self.effect = None;
                // The system's name and the mapping database's can differ; either may tell.
                let name = format!("{} ({})", source.os_name(), source.name());
                log::info!("controller: {name}");
                pad.connect(&name, source.vendor_id(), source.product_id());
            }
            if !focused {
                return pad.set_frame(PadFrame::default());
            }
            let trigger = |b: Button| source.button_data(b).map_or(0.0, |data| data.value());
            pad.set_frame(PadFrame {
                left: (source.value(Axis::LeftStickX), source.value(Axis::LeftStickY)),
                right: (source.value(Axis::RightStickX), source.value(Axis::RightStickY)),
                triggers: (trigger(Button::LeftTrigger2), trigger(Button::RightTrigger2)),
                buttons: BUTTONS
                    .iter()
                    .filter(|(b, _)| source.is_pressed(*b))
                    .fold(0, |bits, (_, bit)| bits | bit),
            });
        }

        /// Play an effect if the controller can; gilrs has no force feedback on macOS.
        pub fn play(&mut self, rumble: Rumble) {
            let (Some(gilrs), Some(id)) = (&mut self.gilrs, self.current) else {
                return;
            };
            if !gilrs.connected_gamepad(id).is_some_and(|g| g.is_ff_supported()) {
                return;
            }
            let magnitude = |m: f32| (m.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
            let base = |kind| BaseEffect {
                kind,
                scheduling: Replay {
                    play_for: Ticks::from_ms(rumble.duration_ms),
                    ..Default::default()
                },
                ..Default::default()
            };
            let effect = EffectBuilder::new()
                .add_effect(base(BaseEffectType::Strong { magnitude: magnitude(rumble.strong) }))
                .add_effect(base(BaseEffectType::Weak { magnitude: magnitude(rumble.weak) }))
                .repeat(gilrs::ff::Repeat::For(Ticks::from_ms(rumble.duration_ms)))
                .gamepads(&[id])
                .finish(gilrs);
            match effect.and_then(|effect| effect.play().map(|()| effect)) {
                Ok(effect) => self.effect = Some(effect),
                Err(e) => log::debug!("rumble: {e}"),
            }
        }
    }

    impl Default for Pads {
        fn default() -> Self {
            Self::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::button::*;
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    /// A connected controller with the player already in `mode`.
    fn pad(mode: GameMode) -> (Gamepad, Controls) {
        let (mut pad, mut controls) = (Gamepad::default(), Controls::default());
        pad.connect("DualSense Wireless Controller", Some(SONY_VENDOR), Some(0x0ce6));
        pad.update(DT, mode, 1, &mut controls);
        (pad, controls)
    }

    fn press(pad: &mut Gamepad, controls: &mut Controls, mode: GameMode, buttons: u32) -> Option<Command> {
        pad.set_frame(PadFrame { buttons, ..Default::default() });
        pad.update(DT, mode, 1, controls)
    }

    #[test]
    fn controllers_are_identified_by_name_or_vendor() {
        use ControllerKind::{Generic, PlayStation, Xbox};
        for (name, vendor, kind) in [
            ("Unknown", Some(0x054c), PlayStation),
            ("Wireless Controller", None, PlayStation),
            ("DualSense Wireless Controller", None, PlayStation),
            ("PS4 Controller", None, PlayStation),
            ("PS5 Controller", None, PlayStation),
            ("Sony DUALSHOCK 4", None, PlayStation),
            ("PLAYSTATION(R)3 Controller", None, PlayStation),
            ("Wireless Controller (STANDARD GAMEPAD Vendor: 054c Product: 0ce6)", None, PlayStation),
            ("054c-09cc-Wireless Controller", None, PlayStation),
            ("Xbox 360 Controller (XInput STANDARD GAMEPAD)", None, Xbox),
            ("Xbox Wireless Controller (STANDARD GAMEPAD Vendor: 045e Product: 0b13)", None, Xbox),
            ("Wireless Controller", Some(0x045e), Xbox),
            ("Pro Controller (STANDARD GAMEPAD Vendor: 057e Product: 2009)", None, Generic),
            ("Pro Controller", Some(0x057e), Generic),
            ("", None, Generic),
        ] {
            assert_eq!(ControllerKind::detect(name, vendor), kind, "{name:?} {vendor:?}");
        }
        for (kind, json) in [
            (ControllerKind::None, "none"),
            (PlayStation, "playstation"),
            (Xbox, "xbox"),
            (Generic, "generic"),
        ] {
            assert_eq!(serde_json::json!(kind), json);
        }
    }

    #[test]
    fn display_names_are_short() {
        let name = |id: &str, product| display_name(id, ControllerKind::detect(id, None), product);
        assert_eq!(name("Wireless Controller (STANDARD GAMEPAD Vendor: 054c Product: 0ce6)", None), "DualSense");
        assert_eq!(name("Wireless Controller", Some(0x09cc)), "DualShock 4");
        assert_eq!(name("Xbox 360 Controller (XInput STANDARD GAMEPAD)", None), "Xbox 360 Controller");
        assert_eq!(name("", None), "Controller");
    }

    #[test]
    fn sticks_have_no_drift_full_range_and_a_smooth_curve() {
        for deadzone in [MOVE_DEADZONE, LOOK_DEADZONE] {
            let mag = |m: f32| shape_stick(m, 0.0, deadzone).0;
            for angle in 0..16 {
                let (y, x) = (angle as f32 * 0.4).sin_cos();
                let near = deadzone * 0.99;
                assert_eq!(shape_stick(x * near, y * near, deadzone), (0.0, 0.0));
                // Full deflection is exactly full speed in every direction, which is kept.
                let (fx, fy) = shape_stick(x, y, deadzone);
                assert!((fx - x).abs() < 1e-5 && (fy - y).abs() < 1e-5);
            }
            assert!(mag(deadzone + 0.01) < 0.001, "no jump at the edge of the deadzone");
            let mut last = 0.0;
            for i in 1..=200 {
                let m = mag(i as f32 / 200.0);
                assert!(m >= last && m - last < 0.02, "monotonic and continuous");
                last = m;
            }
            assert!(mag(0.5) < 0.5, "fine control near the centre");
            // Square-gated sticks reach past 1 in the corners.
            let (x, y) = shape_stick(1.0, 1.0, deadzone);
            assert!((x.hypot(y) - 1.0).abs() < 1e-5);
            assert_eq!(shape_stick(f32::NAN, 0.0, deadzone), (0.0, 0.0));
        }
    }

    #[test]
    fn playing_buttons_map_to_actions_once_per_press() {
        let (mut p, mut c) = pad(GameMode::Playing);
        let all = SQUARE | TRIANGLE | CIRCLE | CROSS | R1;
        assert_eq!(press(&mut p, &mut c, GameMode::Playing, all), None);
        let input = &c.input;
        assert!(input.interact_pressed && input.flashlight_pressed && input.medkit_pressed && input.jump);
        assert_eq!(input.select_slot, Some(2));
        c.input = Default::default();
        press(&mut p, &mut c, GameMode::Playing, all);
        assert!(!c.input.interact_pressed && c.input.select_slot.is_none(), "held is not pressed again");
        assert!(c.input.jump, "jump is a held state");

        press(&mut p, &mut c, GameMode::Playing, L1);
        assert_eq!(c.input.select_slot, Some(8), "wraps");
        press(&mut p, &mut c, GameMode::Playing, DPAD_RIGHT);
        assert_eq!(c.input.select_slot, Some(7));
        press(&mut p, &mut c, GameMode::Playing, DPAD_LEFT);
        assert_eq!(c.input.select_slot, Some(1));
        assert_eq!(press(&mut p, &mut c, GameMode::Playing, OPTIONS), Some(Command::TogglePause));
    }

    #[test]
    fn triggers_act_past_their_threshold() {
        let (mut p, mut c) = pad(GameMode::Playing);
        let mut pull = |c: &mut Controls, l2, r2| {
            p.set_frame(PadFrame { triggers: (l2, r2), ..Default::default() });
            p.update(DT, GameMode::Playing, 2, c);
            let acted = (c.input.secondary_pressed, c.for_step(2).primary_pressed);
            c.input.secondary_pressed = false;
            c.input.primary_pressed = false;
            acted
        };
        assert_eq!(pull(&mut c, 0.3, 0.3), (false, false));
        assert_eq!(pull(&mut c, 0.4, 0.4), (true, true));
        assert_eq!(pull(&mut c, 0.3, 0.3), (false, true), "the drill repeats while held");
        assert_eq!(pull(&mut c, 0.0, 0.0), (false, false));
    }

    #[test]
    fn menu_buttons_do_not_leak_into_the_next_mode() {
        let (mut p, mut c) = pad(GameMode::Title);
        assert_eq!(press(&mut p, &mut c, GameMode::Title, CROSS), Some(Command::Confirm));
        press(&mut p, &mut c, GameMode::Playing, CROSS);
        assert!(!c.input.jump, "the press that started the game does not jump");
        press(&mut p, &mut c, GameMode::Playing, 0);
        press(&mut p, &mut c, GameMode::Playing, CROSS);
        assert!(c.input.jump);

        press(&mut p, &mut c, GameMode::Paused, 0);
        assert_eq!(press(&mut p, &mut c, GameMode::Paused, CROSS), Some(Command::TogglePause));

        // Jumping as the run ends must not skip the report.
        press(&mut p, &mut c, GameMode::Gameover, 0);
        assert_eq!(press(&mut p, &mut c, GameMode::Gameover, CROSS), None);
        press(&mut p, &mut c, GameMode::Gameover, 0);
        p.update(END_CONFIRM_DELAY, GameMode::Gameover, 1, &mut c);
        assert_eq!(press(&mut p, &mut c, GameMode::Gameover, CROSS), Some(Command::Confirm));
    }

    #[test]
    fn sprint_latches_until_the_stick_is_released() {
        let (mut p, mut c) = pad(GameMode::Playing);
        let mut run = |c: &mut Controls, y, buttons| {
            p.set_frame(PadFrame { left: (0.0, y), buttons, ..Default::default() });
            p.update(DT, GameMode::Playing, 1, c);
            c.input.sprint
        };
        assert!(!run(&mut c, 1.0, 0));
        assert!(run(&mut c, 1.0, L3));
        assert!(run(&mut c, 1.0, L3));
        assert!(run(&mut c, 1.0, 0));
        assert!(!run(&mut c, 1.0, L3), "a second click stops");
        run(&mut c, 1.0, 0);
        assert!(run(&mut c, 1.0, L3));
        assert!(!run(&mut c, 0.0, 0));
        assert!(!run(&mut c, 1.0, 0));
    }

    #[test]
    fn prompts_follow_the_device_in_use() {
        use crate::input::Key;
        let (mut p, mut c) = pad(GameMode::Playing);
        assert!(c.pad_active, "a new controller takes over");
        c.key(Key::KeyW, true);
        assert!(!c.pad_active);
        p.update(DT, GameMode::Playing, 1, &mut c);
        assert!(!c.pad_active && c.input.forward, "an idle controller changes nothing");
        press(&mut p, &mut c, GameMode::Playing, SQUARE);
        assert!(c.pad_active && c.input.forward);
        c.look(1.0, 0.0);
        assert!(c.pad_active, "a nudge of the mouse is ignored");
        c.look(9.0, 0.0);
        assert!(!c.pad_active);
        p.set_frame(PadFrame { right: (0.8, 0.0), ..Default::default() });
        p.update(DT, GameMode::Playing, 1, &mut c);
        assert!(c.pad_active);
        c.release_all();
        assert!(c.pad_active, "survives mode changes");
    }

    #[test]
    fn losing_the_controller_in_use_pauses() {
        let (mut p, mut c) = pad(GameMode::Playing);
        p.set_frame(PadFrame { left: (0.0, 1.0), ..Default::default() });
        p.update(DT, GameMode::Playing, 1, &mut c);
        assert_eq!(c.input.move_z, 1.0);
        p.disconnect();
        assert_eq!(p.update(DT, GameMode::Playing, 1, &mut c), Some(Command::TogglePause));
        assert_eq!(c.input.move_z, 0.0);
        assert_eq!(p.update(DT, GameMode::Playing, 1, &mut c), None);
    }

    #[test]
    fn weak_rumble_does_not_cut_off_a_strong_one() {
        let (mut p, mut c) = pad(GameMode::Playing);
        assert_eq!(p.rumble(DT, 0.0, &c), None);
        let blast = p.rumble(DT, 1.0, &c).unwrap();
        assert_eq!((blast.strong, blast.weak, blast.duration_ms), (1.0, 1.0, 300));
        assert_eq!(p.rumble(DT, 0.3, &c), None);
        assert!(p.rumble(1.0, 0.3, &c).is_some());
        c.pad_active = false;
        assert_eq!(p.rumble(1.0, 1.0, &c), None, "not for a player on the keyboard");
    }
}
