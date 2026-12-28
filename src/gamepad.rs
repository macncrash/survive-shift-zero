//! Controller support shared by the native window and the browser host.
//!
//! The hosts only read hardware: `native::Pads` through gilrs, and web/play.html through
//! `navigator.getGamepads()`. Both hand a `PadFrame` to `Gamepad`, which does everything else,
//! so a controller behaves the same in the two builds.

use crate::input::{Command, Controls, PadHeld};
use crate::types::{ControllerKind, GameMode, HudSnapshot, PadDebug};

const SONY_VENDOR: u16 = 0x054c;
const MICROSOFT_VENDOR: u16 = 0x045e;

const MOVE_DEADZONE: f32 = 0.12;
const LOOK_DEADZONE: f32 = 0.10;
/// Above 1 this softens small deflections and keeps full deflection at 1.
const MOVE_CURVE: f32 = 1.8;
/// Tilt at which looking changes from precise aim to brisk turning, and the rate reached there.
const LOOK_KNEE: f32 = 0.78;
const LOOK_KNEE_RATE: f32 = 0.62;
const LOOK_INNER_CURVE: f32 = 1.5;
const LOOK_OUTER_CURVE: f32 = 1.3;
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
    pub const SHARE: u32 = 1 << 8;
    pub const OPTIONS: u32 = 1 << 9;
    pub const L3: u32 = 1 << 10;
    pub const R3: u32 = 1 << 11;
    pub const DPAD_UP: u32 = 1 << 12;
    pub const DPAD_DOWN: u32 = 1 << 13;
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

/// Apply a radial deadzone and a response curve over 0..=1. Direction is kept, and the
/// magnitude runs smoothly from 0 at the edge of the deadzone to 1 at full deflection.
fn shape_stick(x: f32, y: f32, deadzone: f32, curve: impl Fn(f32) -> f32) -> (f32, f32) {
    let mag = x.hypot(y);
    if !mag.is_finite() || mag <= deadzone {
        return (0.0, 0.0);
    }
    let tilt = ((mag - deadzone) / (1.0 - deadzone)).min(1.0);
    let scale = curve(tilt) / mag;
    (x * scale, y * scale)
}

pub fn shape_move(x: f32, y: f32) -> (f32, f32) {
    shape_stick(x, y, MOVE_DEADZONE, |tilt| tilt.powf(MOVE_CURVE))
}

/// Two zones: most of the travel aims precisely, and the rim turns fast.
pub fn shape_look(x: f32, y: f32) -> (f32, f32) {
    shape_stick(x, y, LOOK_DEADZONE, |tilt| {
        if tilt <= LOOK_KNEE {
            LOOK_KNEE_RATE * (tilt / LOOK_KNEE).powf(LOOK_INNER_CURVE)
        } else {
            let rim = (tilt - LOOK_KNEE) / (1.0 - LOOK_KNEE);
            LOOK_KNEE_RATE + (1.0 - LOOK_KNEE_RATE) * rim.powf(LOOK_OUTER_CURVE)
        }
    })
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

/// The report of a Sony controller that neither the system nor the browser has mapped.
///
/// DualShock 4 and DualSense share this layout over USB and Bluetooth. Axes are numbered by HID
/// usage and buttons from 1, as in the report descriptor.
pub mod sony_hid {
    use super::{button::*, PadFrame};

    pub const LEFT_X: u16 = 0x30;
    pub const LEFT_Y: u16 = 0x31;
    pub const RIGHT_X: u16 = 0x32;
    pub const L2_AXIS: u16 = 0x33;
    pub const R2_AXIS: u16 = 0x34;
    pub const RIGHT_Y: u16 = 0x35;

    /// Bits for HID buttons 1, 2, 3 and so on.
    const BUTTONS: [u32; 13] = [
        SQUARE, CROSS, CIRCLE, TRIANGLE, L1, R1, L2, R2, SHARE, OPTIONS, L3, R3, 1 << 16,
    ];

    /// Translate a mask with bit N set for HID button N + 1.
    pub fn buttons(raw: u32) -> u32 {
        (0..BUTTONS.len())
            .filter(|i| raw & (1 << i) != 0)
            .fold(0, |bits, i| bits | BUTTONS[i])
    }

    /// `axis` reads a usage in -1..=1 the way the hardware counts: down is positive, and a
    /// trigger at rest is -1. It gives `None` for an axis that has not reported yet.
    pub fn frame(axis: impl Fn(u16) -> Option<f32>, buttons: u32) -> PadFrame {
        let stick = |usage| axis(usage).unwrap_or(0.0);
        // Without this an axis yet to report would look like a half-pulled trigger.
        let trigger = |usage| axis(usage).map_or(0.0, |v| ((v + 1.0) * 0.5).clamp(0.0, 1.0));
        PadFrame {
            left: (stick(LEFT_X), -stick(LEFT_Y)),
            right: (stick(RIGHT_X), -stick(RIGHT_Y)),
            triggers: (trigger(L2_AXIS), trigger(R2_AXIS)),
            buttons,
        }
    }
}

/// Mapping labels passed by web/play.html.
pub const BROWSER_SONY_HID: &str = "sony-hid";

/// State read through `navigator.getGamepads()`: the axes, bit N of `buttons` for button N, and
/// the values of buttons 6 and 7.
pub fn browser_frame(mapping: &str, axes: &[f32], buttons: u32, triggers: (f32, f32)) -> PadFrame {
    let axis = |i: usize| axes.get(i).copied().unwrap_or(0.0);
    if mapping != BROWSER_SONY_HID {
        // The W3C standard layout, whose vertical axes point down.
        return PadFrame {
            left: (axis(0), -axis(1)),
            right: (axis(2), -axis(3)),
            triggers,
            buttons,
        };
    }
    let buttons = sony_hid::buttons(buttons) | axes.get(9).map_or(0, |v| hat_buttons(*v));
    if axes.len() < 6 {
        return PadFrame {
            left: (axis(0), -axis(1)),
            right: (axis(2), -axis(3)),
            triggers,
            buttons,
        };
    }
    // The browser lists axes 0x30..=0x35 in order. It reports exactly 0 until the first event,
    // a value that an 8-bit axis cannot otherwise produce.
    let raw = |usage: u16| {
        let value = axis(usize::from(usage - sony_hid::LEFT_X));
        (value != 0.0).then_some(value)
    };
    let mut frame = sony_hid::frame(raw, buttons);
    frame.triggers.0 = frame.triggers.0.max(if raw(sony_hid::L2_AXIS).is_none() { triggers.0 } else { 0.0 });
    frame.triggers.1 = frame.triggers.1.max(if raw(sony_hid::R2_AXIS).is_none() { triggers.1 } else { 0.0 });
    frame
}

/// D-pad bits of a hat reported as one axis: -1 is up, then clockwise in steps of 2/7. At rest
/// it lies outside -1..=1.
fn hat_buttons(value: f32) -> u32 {
    use button::*;
    const DIRECTIONS: [u32; 8] = [
        DPAD_UP,
        DPAD_UP | DPAD_RIGHT,
        DPAD_RIGHT,
        DPAD_DOWN | DPAD_RIGHT,
        DPAD_DOWN,
        DPAD_DOWN | DPAD_LEFT,
        DPAD_LEFT,
        DPAD_UP | DPAD_LEFT,
    ];
    let step = (value + 1.0) * 3.5;
    // Between two directions, as 0 is, there is nothing pressed.
    if !(-0.1..=7.1).contains(&step) || (step - step.round()).abs() > 0.1 {
        return 0;
    }
    DIRECTIONS[step.round() as usize]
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
    /// How the host reads the hardware.
    mapping: String,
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
            mapping: String::new(),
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
    /// `mapping` names the way the host reads this controller, for the pause screen.
    pub fn connect(&mut self, id: &str, vendor: Option<u16>, product: Option<u16>, mapping: &str) {
        self.mapping = mapping.to_string();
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

    pub fn mapping(&self) -> &str {
        &self.mapping
    }

    pub fn frame(&self) -> PadFrame {
        self.frame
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

        let move_axes = shape_move(self.frame.left.0, self.frame.left.1);
        let look_axes = shape_look(self.frame.right.0, self.frame.right.1);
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
                GameMode::Title if pressed(DPAD_LEFT) || pressed(DPAD_RIGHT) => Some(Command::SwitchPlayMode),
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
        hud.pad_debug = (self.kind != ControllerKind::None).then(|| PadDebug {
            lx: self.frame.left.0,
            ly: self.frame.left.1,
            rx: self.frame.right.0,
            ry: self.frame.right.1,
            l2: self.frame.triggers.0,
            r2: self.frame.triggers.1,
            mapping: self.mapping.clone(),
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod native {
    //! Controllers of the desktop build.

    use super::{button, sony_hid, Gamepad, PadFrame, Rumble};
    use crate::types::ControllerKind;
    use gilrs::ev::filter::{axis_dpad_to_button, Filter};
    use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Replay, Ticks};
    use gilrs::ev::AxisOrBtn;
    use gilrs::{Axis, Button, EventType, GamepadId, Gilrs, GilrsBuilder, MappingSource};

    /// One line of SDL's controller database per product id and device version.
    macro_rules! sony_mappings {
        ($($name:literal $product:literal)*) => {
            concat!($(
                sony_mappings!(@line $name $product "00000000"),
                sony_mappings!(@line $name $product "00010000"),
                sony_mappings!(@line $name $product "01000000"),
            )*)
        };
        (@line $name:literal $product:literal $version:literal) => {
            concat!(
                "030000004c050000", $product, "0000", $version, ",", $name, ",",
                "a:b1,b:b2,x:b0,y:b3,back:b8,start:b9,guide:b12,touchpad:b13,",
                "leftshoulder:b4,rightshoulder:b5,leftstick:b10,rightstick:b11,",
                "leftx:a0,lefty:a1,rightx:a2,righty:a5,lefttrigger:a3,righttrigger:a4,",
                "dpup:h0.1,dpright:h0.2,dpdown:h0.4,dpleft:h0.8,platform:Mac OS X,\n",
            )
        };
    }

    /// Sony controllers as macOS presents them. gilrs identifies Bluetooth devices as USB ones
    /// and sorts axes by HID usage, so one layout serves both. Its built-in database covers only
    /// some of these versions; where both have an entry they agree on everything used here.
    pub(super) const MACOS_SONY_MAPPINGS: &str = sony_mappings!(
        "DualSense Wireless Controller" "e60c"
        "DualSense Edge Wireless Controller" "f20d"
        "DualShock 4 Wireless Controller" "c405"
        "DualShock 4 Wireless Controller" "cc09"
    );

    const HID_GENERIC_DESKTOP: u32 = 0x01;
    const HID_BUTTONS: u32 = 0x09;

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
            let gilrs = GilrsBuilder::new()
                .with_default_filters(false)
                .add_mappings(MACOS_SONY_MAPPINGS)
                .build();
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
                let mapping = Reading::of(&source).label();
                log::info!("controller: {name}, read as {mapping}");
                pad.connect(&name, source.vendor_id(), source.product_id(), mapping);
            }
            if !focused {
                return pad.set_frame(PadFrame::default());
            }
            pad.set_frame(Reading::of(&source).frame(&source));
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

    /// Where a controller's state is read from.
    #[derive(Clone, Copy, PartialEq)]
    enum Reading {
        /// gilrs has a database entry for it.
        Database,
        /// gilrs trusts the driver to follow the common layout.
        Driver,
        /// A Sony controller on macOS without a (complete) entry. There is no driver layout to
        /// trust: gilrs would take Square for Cross and miss the triggers.
        RawSony,
    }

    impl Reading {
        fn of(source: &gilrs::Gamepad) -> Self {
            let name = format!("{} ({})", source.os_name(), source.name());
            let sony = ControllerKind::detect(&name, source.vendor_id()) == ControllerKind::PlayStation;
            // gilrs 0.11 reports `Driver` even where `MappingSource::None` would be right.
            let mapped = source.mapping_source() == MappingSource::SdlMappings;
            if cfg!(target_os = "macos") && sony && !(mapped && has_right_stick(source)) {
                Reading::RawSony
            } else if mapped {
                Reading::Database
            } else {
                Reading::Driver
            }
        }

        fn label(self) -> &'static str {
            match self {
                Reading::Database => "sdl",
                Reading::Driver => "driver",
                Reading::RawSony => super::BROWSER_SONY_HID,
            }
        }

        fn frame(self, source: &gilrs::Gamepad) -> PadFrame {
            if self == Reading::RawSony {
                raw_sony_frame(source)
            } else {
                mapped_frame(source)
            }
        }
    }

    fn has_right_stick(source: &gilrs::Gamepad) -> bool {
        [Axis::RightStickX, Axis::RightStickY]
            .iter()
            .all(|axis| source.axis_code(*axis).is_some())
    }

    fn mapped_frame(source: &gilrs::Gamepad) -> PadFrame {
        // Without a right stick, the Z axes may well be one under another name.
        let z_is_trigger = has_right_stick(source);
        let trigger = |button: Button, axis: Axis| {
            let button = source.button_data(button).map(|data| data.value());
            let axis = source.axis_data(axis).filter(|_| z_is_trigger).map(|data| data.value());
            trigger_value(button, axis)
        };
        PadFrame {
            // gilrs has already turned the vertical axes to point up.
            left: (source.value(Axis::LeftStickX), source.value(Axis::LeftStickY)),
            right: (source.value(Axis::RightStickX), source.value(Axis::RightStickY)),
            triggers: (
                trigger(Button::LeftTrigger2, Axis::LeftZ),
                trigger(Button::RightTrigger2, Axis::RightZ),
            ),
            buttons: BUTTONS
                .iter()
                .filter(|(b, _)| source.is_pressed(*b))
                .fold(0, |bits, (_, bit)| bits | bit),
        }
    }

    /// Triggers arrive as a button in 0..=1, an axis in -1..=1, or both. Either may be missing,
    /// and is until it first reports.
    pub(super) fn trigger_value(button: Option<f32>, axis: Option<f32>) -> f32 {
        let axis = axis.map_or(0.0, |v| (v + 1.0) * 0.5);
        button.unwrap_or(0.0).max(axis).clamp(0.0, 1.0)
    }

    /// Undo the flip gilrs applies to axes it takes for the vertical one of a stick.
    pub(super) fn hardware_value(value: f32, taken_for: Option<AxisOrBtn>) -> f32 {
        match taken_for {
            Some(AxisOrBtn::Axis(Axis::LeftStickY | Axis::RightStickY)) => -value,
            _ => value,
        }
    }

    fn raw_sony_frame(source: &gilrs::Gamepad) -> PadFrame {
        // On macOS a code is the HID usage page and usage.
        let axis = |usage: u16| {
            let wanted = HID_GENERIC_DESKTOP << 16 | u32::from(usage);
            // A partial database entry can turn an axis into a button, in 0..=1.
            let as_button = source.state().buttons().find(|(code, _)| code.into_u32() == wanted);
            source
                .state()
                .axes()
                .find(|(code, _)| code.into_u32() == wanted)
                .map(|(code, data)| hardware_value(data.value(), source.axis_or_btn_name(code)))
                .or(as_button.map(|(_, data)| data.value() * 2.0 - 1.0))
        };
        let pressed = source
            .state()
            .buttons()
            .filter(|(code, data)| code.into_u32() >> 16 == HID_BUTTONS && data.is_pressed())
            .map(|(code, _)| code.into_u32() & 0xffff)
            .filter(|usage| (1..=32).contains(usage))
            .fold(0, |bits, usage| bits | 1 << (usage - 1));
        // Sony controllers have 15 buttons at most; gilrs numbers the D-pad's after those.
        let dpad = [(Button::DPadLeft, button::DPAD_LEFT), (Button::DPadRight, button::DPAD_RIGHT)]
            .iter()
            .filter(|(b, _)| source.is_pressed(*b))
            .fold(0, |bits, (_, bit)| bits | bit);
        sony_hid::frame(axis, sony_hid::buttons(pressed) | dpad)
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
        pad.connect("DualSense Wireless Controller", Some(SONY_VENDOR), Some(0x0ce6), "test");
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
        type Shape = fn(f32, f32) -> (f32, f32);
        for (deadzone, shape) in [(MOVE_DEADZONE, shape_move as Shape), (LOOK_DEADZONE, shape_look)] {
            let mag = |m: f32| shape(m, 0.0).0;
            for angle in 0..16 {
                let (y, x) = (angle as f32 * 0.4).sin_cos();
                let near = deadzone * 0.99;
                assert_eq!(shape(x * near, y * near), (0.0, 0.0));
                // Full deflection is exactly full speed in every direction, which is kept.
                let (fx, fy) = shape(x, y);
                assert!((fx - x).abs() < 1e-5 && (fy - y).abs() < 1e-5);
            }
            assert!(mag(deadzone + 0.01) < 0.002, "no jump at the edge of the deadzone");
            let mut last = 0.0;
            for i in 1..=200 {
                let m = mag(i as f32 / 200.0);
                assert!(m >= last && m - last < 0.02, "monotonic and continuous");
                last = m;
            }
            assert!(mag(0.5) < 0.5, "fine control near the centre");
            // Square-gated sticks reach past 1 in the corners.
            let (x, y) = shape(1.0, 1.0);
            assert!((x.hypot(y) - 1.0).abs() < 1e-5);
            assert_eq!(shape(f32::NAN, 0.0), (0.0, 0.0));
        }
    }

    #[test]
    fn looking_is_precise_inside_and_brisk_at_the_rim() {
        // Speed at a tilt measured from the edge of the deadzone.
        let speed = |tilt: f32| shape_look(LOOK_DEADZONE + tilt * (1.0 - LOOK_DEADZONE), 0.0).0;
        assert_eq!(shape_look(0.099, 0.0), (0.0, 0.0));
        assert!(shape_look(0.12, 0.0).0 > 0.0, "a tight deadzone");
        assert!((speed(0.39) - 0.62 * 0.5f32.powf(1.5)).abs() < 1e-4);
        assert!((speed(0.78) - 0.62).abs() < 1e-4);
        assert!((speed(0.89) - (0.62 + 0.38 * 0.5f32.powf(1.3))).abs() < 1e-4);
        assert!((speed(1.0) - 1.0).abs() < 1e-5);
        let slope = |a: f32, b: f32| (speed(b) - speed(a)) / (b - a);
        assert!(slope(0.9, 1.0) > 1.5 * slope(0.6, 0.7), "the rim accelerates");
    }

    #[test]
    fn sticks_are_independent() {
        let (mut p, mut c) = pad(GameMode::Playing);
        let mut axes = |left, right| {
            p.set_frame(PadFrame { left, right, ..Default::default() });
            p.update(DT, GameMode::Playing, 1, &mut c);
            ((c.input.move_x, c.input.move_z), (c.input.look_x, c.input.look_y))
        };
        assert_eq!(axes((0.0, 1.0), (0.0, 0.0)), ((0.0, 1.0), (0.0, 0.0)));
        assert_eq!(axes((0.0, 0.0), (1.0, 0.0)), ((0.0, 0.0), (1.0, 0.0)));
        assert_eq!(axes((-1.0, 0.0), (0.0, 1.0)), ((-1.0, 0.0), (0.0, 1.0)));
    }

    /// Raw report of a Sony controller, by HID usage.
    fn report(values: &[(u16, f32)]) -> impl Fn(u16) -> Option<f32> + '_ {
        |usage| values.iter().find(|(u, _)| *u == usage).map(|(_, v)| *v)
    }

    #[test]
    fn raw_sony_reports_keep_the_sticks_and_triggers_apart() {
        // Left stick forward and right, right stick up and left, L2 released, R2 pulled.
        let values = [(0x30, 1.0), (0x31, -1.0), (0x32, -0.5), (0x35, -0.75), (0x33, -1.0), (0x34, 1.0)];
        let frame = sony_hid::frame(report(&values), 0);
        assert_eq!(frame.left, (1.0, 1.0));
        assert_eq!(frame.right, (-0.5, 0.75));
        assert_eq!(frame.triggers, (0.0, 1.0));
        // Before the first report nothing is pressed or tilted.
        assert_eq!(sony_hid::frame(|_| None, 0), PadFrame::default());
        let raw = |n: u32| sony_hid::buttons(1 << (n - 1));
        assert_eq!([raw(1), raw(2), raw(3), raw(4)], [SQUARE, CROSS, CIRCLE, TRIANGLE]);
        assert_eq!([raw(5), raw(6), raw(9), raw(10)], [L1, R1, SHARE, OPTIONS]);
        assert_eq!([raw(11), raw(12), raw(15)], [L3, R3, 0]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn raw_fallback_gets_the_vertical_axes_the_right_way_up() {
        use gilrs::ev::AxisOrBtn;
        use gilrs::Axis;
        use native::hardware_value;
        // gilrs flips an axis it knows to be vertical, and leaves an unknown one alone. The
        // hardware says -1 for a stick pushed forward either way.
        let known = hardware_value(1.0, Some(AxisOrBtn::Axis(Axis::LeftStickY)));
        let unknown = hardware_value(-1.0, None);
        for value in [known, unknown] {
            assert_eq!(sony_hid::frame(report(&[(0x31, value), (0x35, value)]), 0).left.1, 1.0);
            assert_eq!(sony_hid::frame(report(&[(0x31, value), (0x35, value)]), 0).right.1, 1.0);
        }
        assert_eq!(hardware_value(0.5, Some(AxisOrBtn::Axis(Axis::RightStickX))), 0.5);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn triggers_read_from_a_button_or_an_axis() {
        use native::trigger_value;
        assert_eq!(trigger_value(None, None), 0.0);
        assert_eq!(trigger_value(Some(0.6), None), 0.6);
        assert_eq!(trigger_value(None, Some(-1.0)), 0.0);
        assert_eq!(trigger_value(None, Some(0.0)), 0.5);
        assert_eq!(trigger_value(Some(0.0), Some(1.0)), 1.0);
        assert_eq!(trigger_value(Some(0.7), Some(-1.0)), 0.7);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn macos_mappings_cover_every_sony_model_and_version() {
        let lines: Vec<_> = native::MACOS_SONY_MAPPINGS.lines().collect();
        assert_eq!(lines.len(), 12);
        for product in ["e60c", "f20d", "c405", "cc09"] {
            for version in ["00000000", "00010000", "01000000"] {
                let guid = format!("030000004c050000{product}0000{version},");
                assert_eq!(guid.len(), 33);
                let line = lines.iter().find(|l| l.starts_with(&guid)).expect(&guid);
                for field in ["leftx:a0", "lefty:a1", "rightx:a2", "righty:a5", "lefttrigger:a3", "righttrigger:a4"] {
                    assert!(line.contains(&format!(",{field},")), "{line} lacks {field}");
                }
                assert!(line.ends_with(",platform:Mac OS X,"));
            }
        }
    }

    #[test]
    fn browser_layouts_are_told_apart() {
        let standard = browser_frame("standard", &[0.1, -0.2, 0.3, -0.4], CROSS | OPTIONS, (0.5, 0.6));
        let expected = PadFrame {
            left: (0.1, 0.2),
            right: (0.3, 0.4),
            triggers: (0.5, 0.6),
            buttons: CROSS | OPTIONS,
        };
        assert_eq!(standard, expected);

        // Unmapped: axes 3 and 4 are the triggers, 5 is the right stick's vertical.
        let mut axes = [0.1, -0.2, 0.3, -1.0, 1.0, -0.4, 0.0, 0.0, 0.0, 9.0 / 7.0];
        let raw = browser_frame(BROWSER_SONY_HID, &axes, 1 << 1 | 1 << 9, (0.0, 1.0));
        assert_eq!(raw, PadFrame { triggers: (0.0, 1.0), ..expected });

        // Nothing has been reported yet: all zero, which must not pull triggers or the D-pad.
        assert_eq!(browser_frame(BROWSER_SONY_HID, &[0.0; 10], 0, (0.0, 0.0)), PadFrame::default());
        assert_eq!(browser_frame(BROWSER_SONY_HID, &[], 0, (0.0, 0.0)), PadFrame::default());
        // Without separate trigger axes the second pair is the right stick.
        let short = browser_frame(BROWSER_SONY_HID, &[0.1, -0.2, 0.3, -0.4], 1 << 1 | 1 << 9, (0.5, 0.6));
        assert_eq!(short, expected);

        for (i, bits) in [(0, DPAD_UP), (2, DPAD_RIGHT), (4, DPAD_DOWN), (6, DPAD_LEFT), (7, DPAD_UP | DPAD_LEFT)] {
            axes[9] = -1.0 + i as f32 * 2.0 / 7.0;
            assert_eq!(browser_frame(BROWSER_SONY_HID, &axes, 0, (0.0, 0.0)).buttons, bits);
        }
    }

    #[test]
    fn the_page_offers_unmapped_sony_controllers() {
        let page = include_str!("../web/play.html");
        assert!(page.contains(&format!("'{BROWSER_SONY_HID}'")) && page.contains("'standard'"));
    }

    #[test]
    fn title_dpad_switches_the_play_mode() {
        let (mut p, mut c) = pad(GameMode::Title);
        assert_eq!(press(&mut p, &mut c, GameMode::Title, DPAD_RIGHT), Some(Command::SwitchPlayMode));
        assert_eq!(press(&mut p, &mut c, GameMode::Title, DPAD_RIGHT), None, "once per press");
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
