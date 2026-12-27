//! Browser host: the same simulation and renderer as `app`, drawing to a canvas.
//!
//! web/play.html owns the page: it forwards input here, calls `WebGame::tick` once per
//! animation frame, and hands the result to web/hud.js and web/web_audio.js.

use crate::gamepad::{Gamepad, PadFrame, Rumble};
use crate::input::{self, Command, Controls, Key, UiMessage};
use crate::render::Renderer;
use crate::scores::Leaderboard;
use crate::sim::GameSim;
use crate::types::{AssetKey, GameMode, HudSnapshot, SoundEvent};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::collections::HashMap;
use wasm_bindgen::prelude::*;

const MAX_FRAME_DT: f32 = 0.1;
/// Seconds between updates of the FPS counter.
const FPS_WINDOW: f32 = 0.5;
/// Consecutive failed frames tolerated before giving up.
const MAX_RENDER_FAILURES: u32 = 120;

#[wasm_bindgen(start)]
fn start() {
    console_error_panic_hook::set_once();
}

/// Build costs for the hotbar, as JSON for `window.__RECIPES__`.
#[wasm_bindgen]
pub fn hud_recipes() -> String {
    input::recipes_json()
}

/// The HUD elements of web/index.html, without its document shell and script.
#[wasm_bindgen]
pub fn hud_markup() -> String {
    let page = include_str!("../web/index.html");
    let body = page
        .split_once("<body data-mode=\"title\">")
        .and_then(|(_, rest)| rest.split_once("<script"))
        .map(|(body, _)| body);
    body.expect("web/index.html has a body ending in a script").to_owned()
}

/// What the page needs after each frame.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TickOutput {
    hud: HudSnapshot,
    sounds: Vec<SoundEvent>,
    rumble: Option<Rumble>,
    grid_online: bool,
    efficiency: f32,
    pointer_locked_wanted: bool,
}

#[wasm_bindgen]
pub struct WebGame {
    sim: GameSim,
    renderer: Renderer,
    controls: Controls,
    gamepad: Gamepad,
    /// web/hud.js keeps the saved copy.
    scores: Leaderboard,
    backend: String,
    muted: bool,
    /// Mode at the start of the last tick.
    mode: GameMode,
    active_slot: u8,
    fps: u32,
    fps_frames: u32,
    fps_elapsed: f32,
    render_failures: u32,
}

#[wasm_bindgen]
impl WebGame {
    /// `asset_keys[i]` names the `.glb` whose bytes are the `Uint8Array` at `asset_bytes[i]`.
    pub async fn create(
        canvas: web_sys::HtmlCanvasElement,
        width: u32,
        height: u32,
        manifest_json: String,
        asset_keys: Vec<String>,
        asset_bytes: js_sys::Array,
    ) -> Result<WebGame, JsValue> {
        Self::load(canvas, width, height, &manifest_json, asset_keys, asset_bytes)
            .await
            .map_err(js_error)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.renderer.resize(width, height);
    }

    /// `code` is a DOM `KeyboardEvent.code`; keys the game does not use are ignored.
    pub fn set_key(&mut self, code: &str, down: bool) {
        let command = Key::from_dom(code).and_then(|key| self.controls.key(key, down));
        if let Some(command) = command {
            self.command(command);
        }
    }

    /// `button` is a DOM `MouseEvent.button`.
    pub fn set_mouse_button(&mut self, button: u8, down: bool) {
        match button {
            0 => self.controls.primary(down),
            2 => self.controls.secondary(down),
            _ => {}
        }
    }

    pub fn mouse_move(&mut self, dx: f32, dy: f32) {
        if self.mode == GameMode::Playing && dx.is_finite() && dy.is_finite() {
            self.controls.look(dx.into(), dy.into());
        }
    }

    pub fn wheel(&mut self, delta_y: f32) {
        self.controls.scroll(delta_y, self.active_slot);
    }

    /// `id` is the browser's `Gamepad.id`, which includes the USB vendor in most browsers.
    pub fn gamepad_connected(&mut self, id: &str) {
        self.gamepad.connect(id, None, None);
    }

    pub fn gamepad_disconnected(&mut self) {
        self.gamepad.disconnect();
    }

    /// State of the connected gamepad in the W3C standard layout: the four stick axes, bit N
    /// of `buttons` for button N, and the values of L2 and R2.
    #[allow(clippy::too_many_arguments)]
    pub fn gamepad_frame(&mut self, lx: f32, ly: f32, rx: f32, ry: f32, buttons: u32, l2: f32, r2: f32) {
        // The browser's vertical axes point down.
        self.gamepad.set_frame(PadFrame {
            left: (lx, -ly),
            right: (rx, -ry),
            triggers: (l2, r2),
            buttons,
        });
    }

    /// Handle a message posted by web/hud.js.
    pub fn ui_action(&mut self, json: &str) {
        let message: UiMessage = match serde_json::from_str(json) {
            Ok(message) => message,
            Err(e) => return warn(&format!("bad HUD message {json}: {e}")),
        };
        if message.is_click() {
            self.controls.pad_active = false;
        }
        match message {
            UiMessage::Ready => {}
            UiMessage::Play => self.sim.start_game(),
            UiMessage::Pause => self.sim.pause_game(),
            UiMessage::Resume => self.sim.resume_game(),
            UiMessage::Restart => {
                self.sim.restart_game();
                self.controls.release_all();
            }
            UiMessage::Mute => self.command(Command::ToggleMute),
            UiMessage::Scores { json } => {
                if self.scores.merge_json(&json).is_none() {
                    warn("ignoring damaged high scores");
                }
            }
            UiMessage::Slot { slot } => self.controls.input.select_slot = Some(slot),
            UiMessage::Keydown { code } => self.set_key(&code, true),
            UiMessage::Keyup { code } => self.set_key(&code, false),
            UiMessage::Mousedown { button } => self.set_mouse_button(button, true),
            UiMessage::Mouseup { button } => self.set_mouse_button(button, false),
            UiMessage::Wheel { delta_y } => self.wheel(delta_y),
        }
    }

    /// Advance by `dt` seconds, draw a frame, and return a `TickOutput` as JSON.
    pub fn tick(&mut self, dt: f32) -> Result<String, JsValue> {
        self.frame(dt).map_err(js_error)
    }
}

impl WebGame {
    async fn load(
        canvas: web_sys::HtmlCanvasElement,
        width: u32,
        height: u32,
        manifest_json: &str,
        asset_keys: Vec<String>,
        asset_bytes: js_sys::Array,
    ) -> Result<WebGame> {
        let sim = GameSim::from_manifest_json(manifest_json)?;
        ensure!(
            asset_keys.len() == asset_bytes.length() as usize,
            "{} asset keys for {} assets",
            asset_keys.len(),
            asset_bytes.length()
        );
        let mut assets = HashMap::new();
        for (name, bytes) in asset_keys.iter().zip(asset_bytes.iter()) {
            let key = AssetKey::ALL
                .into_iter()
                .find(|key| key.as_str() == name)
                .with_context(|| format!("unknown asset '{name}'"))?;
            assets.insert(key, js_sys::Uint8Array::new(&bytes).to_vec());
        }
        let renderer = Renderer::new_for_canvas(canvas, width, height, assets).await?;
        Ok(WebGame {
            sim,
            backend: renderer.backend_name(),
            renderer,
            controls: Controls::default(),
            gamepad: Gamepad::default(),
            scores: Leaderboard::default(),
            muted: false,
            mode: GameMode::Title,
            active_slot: 1,
            fps: 0,
            fps_frames: 0,
            fps_elapsed: 0.0,
            render_failures: 0,
        })
    }

    fn command(&mut self, command: Command) {
        if command == Command::ToggleMute {
            self.muted = !self.muted;
        } else {
            command.apply(&mut self.sim, &mut self.controls);
        }
    }

    fn frame(&mut self, dt: f32) -> Result<String> {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.count_frame(dt);
        let dt = dt.min(MAX_FRAME_DT);

        let pad_command =
            self.gamepad
                .update(dt, self.sim.mode(), self.active_slot, &mut self.controls);
        if let Some(command) = pad_command {
            self.command(command);
        }

        // Input from before a mode change must not leak into the new mode.
        let mode = self.sim.mode();
        if mode != self.mode {
            self.mode = mode;
            self.controls.release_all();
        }

        let sounds = self.sim.step(dt, self.controls.for_step(self.active_slot));
        let strength = self.sim.take_rumble();
        let rumble = self.gamepad.rumble(dt, strength, &self.controls);
        self.scores
            .observe(&self.sim, (js_sys::Date::now() / 1000.0) as u64);
        let frame = self.sim.build_render_frame();
        self.active_slot = frame.active_slot;
        match self.renderer.render_window(&frame, dt) {
            Ok(()) => self.render_failures = 0,
            Err(e) => {
                self.render_failures += 1;
                if self.render_failures >= MAX_RENDER_FAILURES {
                    return Err(e.context("rendering keeps failing"));
                }
                warn(&format!("frame skipped: {e:#}"));
            }
        }

        let mut hud = self
            .sim
            .build_hud_snapshot(self.fps, self.muted, &self.backend);
        self.gamepad.describe(&self.controls, &mut hud);
        hud.top_scores = self.scores.entries().to_vec();
        hud.is_new_high_score = self.scores.is_new_high_score();
        let output = TickOutput {
            hud,
            sounds,
            rumble,
            grid_online: frame.grid_online,
            efficiency: frame.power_efficiency,
            pointer_locked_wanted: self.sim.mode() == GameMode::Playing,
        };
        Ok(serde_json::to_string(&output)?)
    }

    fn count_frame(&mut self, dt: f32) {
        self.fps_frames += 1;
        self.fps_elapsed += dt;
        if self.fps_elapsed >= FPS_WINDOW {
            self.fps = (self.fps_frames as f32 / self.fps_elapsed).round() as u32;
            self.fps_frames = 0;
            self.fps_elapsed = 0.0;
        }
    }
}

fn js_error(e: anyhow::Error) -> JsValue {
    js_sys::Error::new(&format!("{e:#}")).into()
}

fn warn(message: &str) {
    web_sys::console::warn_1(&message.into());
}
