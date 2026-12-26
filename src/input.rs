//! Player input shared by the native window and the browser host.
//!
//! Both hosts feed `Controls` and turn the `Command`s and `UiMessage`s it does not handle into
//! changes of game mode, so the two builds behave the same.

use crate::sim::{GameSim, InputState};
use crate::types::{GameMode, BUILDABLE_RECIPES};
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
}

impl Command {
    /// Change the game mode. Muting belongs to the host's audio, so it is ignored here.
    pub fn apply(self, sim: &mut GameSim, controls: &mut Controls) {
        match (self, sim.mode()) {
            (Command::TogglePause, GameMode::Playing) => sim.pause_game(),
            (Command::TogglePause, GameMode::Paused) => sim.resume_game(),
            (Command::Confirm, GameMode::Title) => sim.start_game(),
            (Command::Confirm, GameMode::Victory | GameMode::Gameover) => {
                sim.restart_game();
                controls.release_all();
            }
            _ => {}
        }
    }
}

/// Folds native and web input into one `InputState`. A press reported by both sources counts
/// once because only the transition from released to held produces an edge.
#[derive(Default)]
pub struct Controls {
    pub input: InputState,
    keys: HashSet<Key>,
    primary_held: bool,
    secondary_held: bool,
    wheel: f32,
}

impl Controls {
    pub fn key(&mut self, key: Key, down: bool) -> Option<Command> {
        if matches!(key, Key::MetaLeft | Key::MetaRight) {
            // macOS sends no key-up for keys released while Cmd is held.
            self.release_all();
            return None;
        }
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
        self.input.sprint = held(&[Key::ShiftLeft, Key::ShiftRight]);
        self.input.jump = held(&[Key::Space]);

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

    pub fn primary(&mut self, down: bool) {
        self.input.primary_pressed |= down && !self.primary_held;
        self.primary_held = down;
    }

    pub fn secondary(&mut self, down: bool) {
        self.input.secondary_pressed |= down && !self.secondary_held;
        self.secondary_held = down;
    }

    pub fn look(&mut self, dx: f64, dy: f64) {
        self.input.mouse_dx += dx as f32;
        self.input.mouse_dy += dy as f32;
    }

    /// Scroll through the hotbar; positive `delta` (down) moves to the next slot.
    pub fn scroll(&mut self, delta: f32, active_slot: u8) {
        self.wheel += delta;
        if self.wheel.abs() >= WHEEL_STEP {
            let from = self.input.select_slot.unwrap_or(active_slot);
            self.input.select_slot = Some(match (self.wheel > 0.0, from) {
                (true, 8..) => 1,
                (true, slot) => slot + 1,
                (false, ..=1) => 8,
                (false, slot) => slot - 1,
            });
            self.wheel = 0.0;
        }
    }

    /// Input for the next step. The drill keeps firing for as long as the button is held.
    pub fn for_step(&mut self, active_slot: u8) -> &mut InputState {
        self.input.primary_pressed |= self.primary_held && active_slot == DRILL_SLOT;
        &mut self.input
    }

    pub fn release_all(&mut self) {
        *self = Self::default();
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
