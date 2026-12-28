//! Player input shared by the native window and the browser host.
//!
//! Both hosts feed `Controls` and turn the `Command`s and `UiMessage`s it does not handle into
//! changes of game mode, so the two builds behave the same.

use crate::sim::{GameSim, InputState};
use crate::types::{ControllerSettings, GameMode, PlayMode, BUILDABLE_RECIPES};
use serde::Deserialize;
use std::collections::HashSet;

pub const DRILL_SLOT: u8 = 2;
/// Scroll distance in pixels that moves the hotbar by one slot.
pub const WHEEL_STEP: f32 = 40.0;

/// Messages posted by web/hud.js.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum UiMessage {
    Ready,
    Play,
    Pause,
    Resume,
    Restart,
    Mute,
    /// Give up the run and go back to the title screen.
    Menu,
    /// Choose the kind of run on the title screen.
    PlayMode {
        mode: PlayMode,
    },
    Settings {
        sensitivity: f32,
        #[serde(rename = "invertY", alias = "invert_y")]
        invert_y: bool,
        #[serde(rename = "aimAssist", alias = "aim_assist")]
        aim_assist: bool,
    },
    /// The browser's saved leaderboard, as `scores::Leaderboard::to_json` wrote it.
    Scores {
        json: String,
    },
    Slot {
        slot: u8,
    },
    Keydown {
        code: String,
    },
    Keyup {
        code: String,
    },
    Mousedown {
        button: u8,
    },
    Mouseup {
        button: u8,
    },
    Wheel {
        #[serde(rename = "deltaY")]
        delta_y: f32,
    },
}

impl UiMessage {
    /// A HUD button was clicked.
    pub fn is_click(&self) -> bool {
        use UiMessage::*;
        matches!(self, Play | Resume | Restart | Mute | Menu | PlayMode { .. } | Slot { .. })
    }

    /// The player did something in the page, so it has their attention.
    pub fn is_interaction(&self) -> bool {
        use UiMessage::*;
        self.is_click() || matches!(self, Keydown { .. } | Mousedown { .. } | Settings { .. })
    }

    /// Carry out a message that only concerns the simulation; anything else is handed back.
    pub fn apply(self, sim: &mut GameSim, controls: &mut Controls) -> Option<Self> {
        match self {
            UiMessage::Play => sim.start_game(),
            UiMessage::Pause => sim.pause_game(),
            UiMessage::Resume => sim.resume_game(),
            UiMessage::Restart => {
                sim.restart_game();
                controls.release_all();
            }
            UiMessage::Menu => {
                sim.return_to_title();
                controls.release_all();
            }
            UiMessage::PlayMode { mode } => sim.set_play_mode(mode),
            UiMessage::Settings { sensitivity, invert_y, aim_assist } => {
                sim.set_controller_settings(ControllerSettings { sensitivity, invert_y, aim_assist });
            }
            UiMessage::Slot { slot } => controls.input.select_slot = Some(slot),
            other => return Some(other),
        }
        None
    }
}

/// Build costs for the hotbar, read by web/hud.js as `window.__RECIPES__`.
pub fn recipes_json() -> String {
    let recipes: Vec<_> = BUILDABLE_RECIPES
        .iter()
        .map(|r| {
            serde_json::json!({
                "slot": r.slot,
                "name": r.short_name,
                "scrap": r.scrap_cost,
                "circuits": r.circuit_cost,
                "kw": r.power_delta,
            })
        })
        .collect();
    serde_json::Value::from(recipes).to_string()
}

/// The keys the game uses, named after DOM `KeyboardEvent.code` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    KeyW,
    KeyA,
    KeyS,
    KeyD,
    KeyE,
    KeyF,
    KeyM,
    KeyQ,
    KeyR,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    ShiftLeft,
    ShiftRight,
    MetaLeft,
    MetaRight,
    Space,
    Enter,
    Escape,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
}

impl Key {
    pub fn from_dom(code: &str) -> Option<Self> {
        Some(match code {
            "KeyW" => Key::KeyW,
            "KeyA" => Key::KeyA,
            "KeyS" => Key::KeyS,
            "KeyD" => Key::KeyD,
            "KeyE" => Key::KeyE,
            "KeyF" => Key::KeyF,
            "KeyM" => Key::KeyM,
            "KeyQ" => Key::KeyQ,
            "KeyR" => Key::KeyR,
            "ArrowUp" => Key::ArrowUp,
            "ArrowDown" => Key::ArrowDown,
            "ArrowLeft" => Key::ArrowLeft,
            "ArrowRight" => Key::ArrowRight,
            "ShiftLeft" => Key::ShiftLeft,
            "ShiftRight" => Key::ShiftRight,
            "MetaLeft" => Key::MetaLeft,
            "MetaRight" => Key::MetaRight,
            "Space" => Key::Space,
            "Enter" => Key::Enter,
            "Escape" => Key::Escape,
            "Digit1" => Key::Digit1,
            "Digit2" => Key::Digit2,
            "Digit3" => Key::Digit3,
            "Digit4" => Key::Digit4,
            "Digit5" => Key::Digit5,
            "Digit6" => Key::Digit6,
            "Digit7" => Key::Digit7,
            "Digit8" => Key::Digit8,
            _ => return None,
        })
    }
}

/// Key presses handled by the shell rather than the simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    TogglePause,
    ToggleMute,
    Confirm,
    /// Pick the other kind of run on the title screen.
    SwitchPlayMode,
}

impl Command {
    /// Change the game mode. Muting belongs to the host's audio, so it is ignored here.
    pub fn apply(self, sim: &mut GameSim, controls: &mut Controls) {
        match (self, sim.mode()) {
            (Command::TogglePause, GameMode::Playing) => sim.pause_game(),
            (Command::TogglePause, GameMode::Paused) => sim.resume_game(),
            (Command::Confirm, GameMode::Title) => sim.start_game(),
            (Command::SwitchPlayMode, GameMode::Title) => sim.set_play_mode(match sim.play_mode() {
                PlayMode::Escape => PlayMode::Endless,
                PlayMode::Endless => PlayMode::Escape,
            }),
            (Command::Confirm, GameMode::Victory | GameMode::Gameover) => {
                sim.restart_game();
                controls.release_all();
            }
            _ => {}
        }
    }
}

/// Held controller state. Presses arrive through `Controls`' other methods.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct PadHeld {
    /// Movement, right and forward.
    pub move_axes: (f32, f32),
    /// Look rate, right and up.
    pub look_axes: (f32, f32),
    pub sprint: bool,
    pub jump: bool,
    pub primary: bool,
}

/// Folds native, web and controller input into one `InputState`. A press reported by both
/// sources counts once because only the transition from released to held produces an edge.
#[derive(Default)]
pub struct Controls {
    pub input: InputState,
    keys: HashSet<Key>,
    primary_held: bool,
    secondary_held: bool,
    wheel: f32,
    pad: PadHeld,
    /// The controller was used more recently than the keyboard and mouse.
    pub pad_active: bool,
}

impl Controls {
    pub fn key(&mut self, key: Key, down: bool) -> Option<Command> {
        if matches!(key, Key::MetaLeft | Key::MetaRight) {
            // macOS sends no key-up for keys released while Cmd is held.
            self.release_all();
            return None;
        }
        self.pad_active &= !down;
        let pressed = if down {
            self.keys.insert(key)
        } else {
            self.keys.remove(&key);
            false
        };

        let held = |options: &[Key]| options.iter().any(|k| self.keys.contains(k));
        self.input.forward = held(&[Key::KeyW, Key::ArrowUp]);
        self.input.back = held(&[Key::KeyS, Key::ArrowDown]);
        self.input.left = held(&[Key::KeyA, Key::ArrowLeft]);
        self.input.right = held(&[Key::KeyD, Key::ArrowRight]);
        self.input.sprint = self.pad.sprint || held(&[Key::ShiftLeft, Key::ShiftRight]);
        self.input.jump = self.pad.jump || held(&[Key::Space]);

        if !pressed {
            return None;
        }
        match key {
            Key::KeyE => self.input.interact_pressed = true,
            Key::KeyR => self.input.rotate_pressed = true,
            Key::KeyF => self.input.flashlight_pressed = true,
            Key::KeyQ => self.input.medkit_pressed = true,
            Key::Digit1 => self.input.select_slot = Some(1),
            Key::Digit2 => self.input.select_slot = Some(2),
            Key::Digit3 => self.input.select_slot = Some(3),
            Key::Digit4 => self.input.select_slot = Some(4),
            Key::Digit5 => self.input.select_slot = Some(5),
            Key::Digit6 => self.input.select_slot = Some(6),
            Key::Digit7 => self.input.select_slot = Some(7),
            Key::Digit8 => self.input.select_slot = Some(8),
            Key::Escape => return Some(Command::TogglePause),
            Key::KeyM => return Some(Command::ToggleMute),
            Key::Enter => return Some(Command::Confirm),
            _ => {}
        }
        None
    }

    /// Set the controller's held state; the keyboard and mouse keep theirs.
    pub fn set_pad(&mut self, pad: PadHeld) {
        self.input.primary_pressed |= pad.primary && !self.pad.primary;
        self.pad = pad;
        (self.input.move_x, self.input.move_z) = pad.move_axes;
        (self.input.look_x, self.input.look_y) = pad.look_axes;
        let held = |options: &[Key]| options.iter().any(|k| self.keys.contains(k));
        self.input.sprint = pad.sprint || held(&[Key::ShiftLeft, Key::ShiftRight]);
        self.input.jump = pad.jump || held(&[Key::Space]);
    }

    pub fn primary(&mut self, down: bool) {
        self.pad_active &= !down;
        self.input.primary_pressed |= down && !self.primary_held;
        self.primary_held = down;
    }

    pub fn secondary(&mut self, down: bool) {
        self.pad_active &= !down;
        self.input.secondary_pressed |= down && !self.secondary_held;
        self.secondary_held = down;
    }

    pub fn look(&mut self, dx: f64, dy: f64) {
        // A rumbling controller can nudge a mouse on the same desk by a pixel or two.
        if dx.abs() + dy.abs() >= 3.0 {
            self.pad_active = false;
        }
        self.input.mouse_dx += dx as f32;
        self.input.mouse_dy += dy as f32;
    }

    /// Scroll through the hotbar; positive `delta` (down) moves to the next slot.
    pub fn scroll(&mut self, delta: f32, active_slot: u8) {
        self.wheel += delta;
        if self.wheel.abs() >= WHEEL_STEP {
            self.pad_active = false;
            self.step_slot(self.wheel > 0.0, active_slot);
            self.wheel = 0.0;
        }
    }

    /// Select the next or previous hotbar slot, wrapping around.
    pub fn step_slot(&mut self, next: bool, active_slot: u8) {
        let from = self.input.select_slot.unwrap_or(active_slot);
        self.input.select_slot = Some(match (next, from) {
            (true, 8..) => 1,
            (true, slot) => slot + 1,
            (false, ..=1) => 8,
            (false, slot) => slot - 1,
        });
    }

    /// Input for the next step. The drill keeps firing for as long as the button is held.
    pub fn for_step(&mut self, active_slot: u8) -> &mut InputState {
        self.input.controller_active = self.pad_active;
        self.input.primary_pressed |= (self.primary_held || self.pad.primary) && active_slot == DRILL_SLOT;
        &mut self.input
    }

    pub fn release_all(&mut self) {
        *self = Self {
            pad_active: self.pad_active,
            ..Self::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_messages_parse() {
        for json in [
            r#"{"type":"ready"}"#,
            r#"{"type":"play"}"#,
            r#"{"type":"pause"}"#,
            r#"{"type":"resume"}"#,
            r#"{"type":"restart"}"#,
            r#"{"type":"mute"}"#,
            r#"{"type":"menu"}"#,
            r#"{"type":"playmode","mode":"escape"}"#,
            r#"{"type":"playmode","mode":"endless"}"#,
            r#"{"type":"settings","sensitivity":1.5,"invertY":true,"aimAssist":false}"#,
            r#"{"type":"settings","sensitivity":1,"invert_y":false,"aim_assist":true}"#,
            r#"{"type":"scores","json":"[]"}"#,
            r#"{"type":"slot","slot":7}"#,
            r#"{"type":"keydown","code":"KeyW"}"#,
            r#"{"type":"keyup","code":"KeyW"}"#,
            r#"{"type":"mousedown","button":0}"#,
            r#"{"type":"mouseup","button":2}"#,
            r#"{"type":"wheel","deltaY":-12.5}"#,
        ] {
            serde_json::from_str::<UiMessage>(json).unwrap_or_else(|e| panic!("{json}: {e}"));
        }
    }

    #[test]
    fn a_press_seen_by_both_sources_counts_once() {
        let mut c = Controls::default();
        assert_eq!(c.key(Key::Escape, true), Some(Command::TogglePause));
        assert_eq!(c.key(Key::Escape, true), None);
        c.key(Key::Escape, false);
        assert_eq!(c.key(Key::Escape, true), Some(Command::TogglePause));

        c.key(Key::KeyW, true);
        assert!(c.input.forward);
        c.key(Key::KeyW, false);
        assert!(!c.input.forward);
    }

    #[test]
    fn only_the_drill_repeats_while_held() {
        let mut c = Controls::default();
        c.primary(true);
        assert!(c.for_step(1).primary_pressed);
        c.input.primary_pressed = false; // consumed by the step
        assert!(!c.for_step(1).primary_pressed);
        assert!(c.for_step(DRILL_SLOT).primary_pressed);
        c.input.primary_pressed = false;
        c.primary(false);
        assert!(!c.for_step(DRILL_SLOT).primary_pressed);
    }

    #[test]
    fn scrolling_wraps_around_the_hotbar() {
        let mut c = Controls::default();
        c.scroll(WHEEL_STEP, 8);
        assert_eq!(c.input.select_slot, Some(1));
        c.scroll(-WHEEL_STEP, 8);
        assert_eq!(c.input.select_slot, Some(8));
    }
}
