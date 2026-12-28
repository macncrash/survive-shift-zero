//! Application shell: the native window with its captured web HUD, and the headless capture run.
//!
//! The renderer draws straight into the winit window while a transparent child webview on top
//! shows the HUD. Either view may hold keyboard focus, so input arrives both as winit events
//! and as IPC messages from the page; `Controls` merges the two.

use crate::audio::AudioEngine;
use crate::gamepad::{native::Pads, Gamepad};
use crate::input::{recipes_json, Command, Controls, Key, UiMessage, WHEEL_STEP};
use crate::render::Renderer;
use crate::scores::{Leaderboard, ScoreFile};
use crate::sim::{GameSim, InputState};
use crate::types::{BotKind, GameMode, HudSnapshot, PlayMode, RenderFrame};
use anyhow::{ensure, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{
    DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};
use wry::{Rect, WebView, WebViewBuilder};

const WINDOW_TITLE: &str = "SURVIVE // SHIFT ZERO — Rust WebGPU";
const HUD_PERIOD: Duration = Duration::from_nanos(1_000_000_000 / 30);
const FPS_WINDOW: Duration = Duration::from_millis(500);
const PAUSED_PAD_POLL: Duration = Duration::from_millis(33);
/// Mouse motion right after a capture can include the jump to the window centre.
const CAPTURE_SETTLE: Duration = Duration::from_millis(60);
const MAX_FRAME_DT: f32 = 0.1;
/// Consecutive failed frames tolerated (a surface may be briefly unavailable) before giving up.
const MAX_RENDER_FAILURES: u32 = 120;

/// The HUD as one self-contained document.
fn hud_html() -> String {
    let recipes = recipes_json();
    let style = format!("<style>\n{}</style>", include_str!("../web/hud.css"));
    let script = format!(
        "<script>window.__RECIPES__ = {recipes};</script>\n<script>\n{}</script>",
        include_str!("../web/hud.js")
    );
    include_str!("../web/index.html")
        .replace(r#"<link rel="stylesheet" href="hud.css">"#, &style)
        .replace(r#"<script src="hud.js"></script>"#, &script)
}

/// Translate a physical key, for the keys the game uses.
fn key_from_winit(code: KeyCode) -> Option<Key> {
    Some(match code {
        KeyCode::KeyW => Key::KeyW,
        KeyCode::KeyA => Key::KeyA,
        KeyCode::KeyS => Key::KeyS,
        KeyCode::KeyD => Key::KeyD,
        KeyCode::KeyE => Key::KeyE,
        KeyCode::KeyF => Key::KeyF,
        KeyCode::KeyM => Key::KeyM,
        KeyCode::KeyQ => Key::KeyQ,
        KeyCode::KeyR => Key::KeyR,
        KeyCode::ArrowUp => Key::ArrowUp,
        KeyCode::ArrowDown => Key::ArrowDown,
        KeyCode::ArrowLeft => Key::ArrowLeft,
        KeyCode::ArrowRight => Key::ArrowRight,
        KeyCode::ShiftLeft => Key::ShiftLeft,
        KeyCode::ShiftRight => Key::ShiftRight,
        KeyCode::SuperLeft => Key::MetaLeft,
        KeyCode::SuperRight => Key::MetaRight,
        KeyCode::Space => Key::Space,
        KeyCode::Enter => Key::Enter,
        KeyCode::Escape => Key::Escape,
        KeyCode::Digit1 => Key::Digit1,
        KeyCode::Digit2 => Key::Digit2,
        KeyCode::Digit3 => Key::Digit3,
        KeyCode::Digit4 => Key::Digit4,
        KeyCode::Digit5 => Key::Digit5,
        KeyCode::Digit6 => Key::Digit6,
        KeyCode::Digit7 => Key::Digit7,
        KeyCode::Digit8 => Key::Digit8,
        _ => return None,
    })
}

// ---- Interactive app ---------------------------------------------------------------------

pub fn run(assets_dir: &Path) -> Result<()> {
    let sim = GameSim::new(assets_dir)?;
    let score_file = ScoreFile::in_home();
    let event_loop = EventLoop::<UiMessage>::with_user_event().build()?;
    let mut app = App {
        shell: None,
        sim,
        audio: AudioEngine::new(true),
        controls: Controls::default(),
        pads: Pads::new(),
        gamepad: Gamepad::default(),
        focused: true,
        scores: score_file.load(),
        score_file,
        assets_dir: assets_dir.to_path_buf(),
        proxy: event_loop.create_proxy(),
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

struct App {
    /// Created on the first `resumed`.
    shell: Option<Shell>,
    sim: GameSim,
    audio: AudioEngine,
    controls: Controls,
    pads: Pads,
    gamepad: Gamepad,
    /// The window or its HUD has the keyboard. Controllers report to every application, so
    /// they are only listened to while it does.
    focused: bool,
    scores: Leaderboard,
    score_file: ScoreFile,
    assets_dir: PathBuf,
    proxy: EventLoopProxy<UiMessage>,
    /// Fatal error to report once the event loop has exited.
    error: Option<anyhow::Error>,
}

/// Measure consecutive active frames only. After an idle interval the first
/// redraw establishes a new baseline for both simulation time and FPS.
#[derive(Default)]
struct FrameClock {
    last: Option<Instant>,
    elapsed: Duration,
    frames: u32,
    fps: u32,
}

impl FrameClock {
    fn tick(&mut self, now: Instant) -> f32 {
        let Some(last) = self.last.replace(now) else {
            return 0.0;
        };
        let dt = now - last;
        self.elapsed += dt;
        self.frames += 1;
        if self.elapsed >= FPS_WINDOW {
            self.fps = (self.frames as f32 / self.elapsed.as_secs_f32()).round() as u32;
            self.frames = 0;
            self.elapsed = Duration::ZERO;
        }
        dt.as_secs_f32().min(MAX_FRAME_DT)
    }

    fn suspend(&mut self) {
        *self = Self::default();
    }
}

/// Everything tied to the open window. Fields drop in order, so the window goes last.
struct Shell {
    webview: WebView,
    renderer: Renderer,
    window: Arc<Window>,
    backend: String,
    /// The page has loaded and can take snapshots.
    hud_ready: bool,
    /// Fully covered or minimised: there is no drawable to render into.
    occluded: bool,
    /// The cursor is locked and hidden for mouse look.
    cursor_captured: bool,
    /// The last HUD update failed; suppresses repeated warnings.
    hud_failing: bool,
    /// Mode the window was last configured for.
    mode: GameMode,
    active_slot: u8,
    captured_at: Instant,
    clock: FrameClock,
    last_hud: Option<Instant>,
    render_failures: u32,
}

impl Shell {
    fn new(
        event_loop: &ActiveEventLoop,
        assets_dir: &Path,
        proxy: EventLoopProxy<UiMessage>,
    ) -> Result<Self> {
        let attributes = Window::default_attributes()
            .with_title(WINDOW_TITLE)
            .with_inner_size(LogicalSize::new(1440.0, 900.0))
            .with_min_inner_size(LogicalSize::new(960.0, 540.0));
        let window = Arc::new(event_loop.create_window(attributes)?);
        let renderer = Renderer::new_for_window(window.clone(), assets_dir)?;

        let webview = WebViewBuilder::new()
            .with_transparent(true)
            .with_accept_first_mouse(true)
            .with_bounds(webview_bounds(&window))
            .with_html(hud_html())
            .with_ipc_handler(move |request| match serde_json::from_str(request.body()) {
                // Sending only fails once the event loop is gone.
                Ok(message) => drop(proxy.send_event(message)),
                Err(e) => log::warn!("bad HUD message {:?}: {e}", request.body()),
            })
            .build_as_child(&*window)
            .context("creating the HUD webview")?;

        let now = Instant::now();
        Ok(Shell {
            backend: renderer.backend_name(),
            webview,
            renderer,
            window,
            hud_ready: false,
            occluded: false,
            cursor_captured: false,
            hud_failing: false,
            mode: GameMode::Title,
            active_slot: 1,
            captured_at: now,
            clock: FrameClock::default(),
            last_hud: None,
            render_failures: 0,
        })
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.renderer.resize(size.width, size.height);
        if let Err(e) = self.webview.set_bounds(webview_bounds(&self.window)) {
            log::warn!("resizing the HUD: {e}");
        }
        self.window.request_redraw();
    }

    /// Lock and hide the cursor for mouse look, or give it back. If it cannot be locked it
    /// stays visible, so the player never loses track of it.
    fn capture_cursor(&mut self, capture: bool) {
        let window = &self.window;
        let grabbed = if capture {
            // Park the cursor mid-window, clear of the clickable HUD buttons.
            let size = window.inner_size();
            let centre = PhysicalPosition::new(size.width / 2, size.height / 2);
            if let Err(e) = window.set_cursor_position(centre) {
                log::debug!("centring the cursor: {e}");
            }
            self.captured_at = Instant::now();
            window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined))
        } else {
            window.set_cursor_grab(CursorGrabMode::None)
        };
        if let Err(e) = &grabbed {
            log::warn!("cursor grab: {e}");
        }
        self.cursor_captured = capture && grabbed.is_ok();
        window.set_cursor_visible(!self.cursor_captured);
    }

    /// Send a snapshot to the page. A failed update costs one HUD refresh, never the game.
    fn update_hud(&mut self, snapshot: &HudSnapshot) {
        let sent = serde_json::to_string(snapshot)
            .map_err(anyhow::Error::from)
            .and_then(|json| {
                let script = format!("__HUD_UPDATE__({json}, {})", self.cursor_captured);
                Ok(self.webview.evaluate_script(&script)?)
            });
        match sent {
            Ok(()) => self.hud_failing = false,
            Err(e) => {
                if !self.hud_failing {
                    log::warn!("HUD update failed: {e:#}");
                }
                self.hud_failing = true;
            }
        }
    }
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn webview_bounds(window: &Window) -> Rect {
    Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: window
            .inner_size()
            .to_logical::<f64>(window.scale_factor())
            .into(),
    }
}

impl App {
    fn command(&mut self, command: Command) {
        if command == Command::ToggleMute {
            self.audio.toggle_mute();
        } else {
            command.apply(&mut self.sim, &mut self.controls);
        }
        // Native keyboard commands (Escape, M) can arrive while drawing is idle.
        if let Some(shell) = &self.shell {
            shell.window.request_redraw();
        }
    }

    /// Refresh the HUD without drawing the scene.
    fn send_hud(&mut self) {
        let Some(shell) = self.shell.as_mut().filter(|s| s.hud_ready) else {
            return;
        };
        let mut snapshot = self
            .sim
            .build_hud_snapshot(shell.clock.fps, self.audio.is_muted(), &shell.backend);
        self.gamepad.describe(&self.controls, &mut snapshot);
        snapshot.top_scores = self.scores.entries().to_vec();
        snapshot.is_new_high_score = self.scores.is_new_high_score();
        shell.update_hud(&snapshot);
    }

    fn key(&mut self, key: Key, down: bool) {
        if let Some(command) = self.controls.key(key, down) {
            self.command(command);
        }
    }

    fn mouse_button(&mut self, button: MouseButton, down: bool) {
        match button {
            MouseButton::Left => self.controls.primary(down),
            MouseButton::Right => self.controls.secondary(down),
            _ => {}
        }
    }

    fn scroll(&mut self, delta: f32) {
        if let Some(shell) = &self.shell {
            self.controls.scroll(delta, shell.active_slot);
        }
    }

    /// Advance the game by the time since the last frame, draw it, and refresh the HUD.
    fn frame(&mut self) -> Result<()> {
        let Some(shell) = &mut self.shell else {
            return Ok(());
        };
        // Acquiring a drawable for a hidden window can block the main thread.
        if shell.occluded {
            return Ok(());
        }
        let now = Instant::now();

        self.pads.poll(&mut self.gamepad, self.focused);
        let pre_mode = self.sim.mode();
        let raw_dt = if pre_mode == GameMode::Paused {
            0.0
        } else {
            shell.clock.tick(now)
        };
        if let Some(command) =
            self.gamepad
                .update(raw_dt, pre_mode, shell.active_slot, &mut self.controls)
        {
            command.apply(&mut self.sim, &mut self.controls);
        }

        // Mode changes come from messages, keys and the simulation itself, so react to them
        // here, before stepping, where stale input can still be discarded.
        let mode = self.sim.mode();
        let dt = if mode == GameMode::Paused {
            shell.clock.suspend();
            0.0
        } else if pre_mode == GameMode::Paused {
            // Gamepad just resumed from pause: establish a clean clock baseline with dt = 0.
            shell.clock.tick(now)
        } else {
            raw_dt
        };
        let mode_changed = mode != shell.mode;
        if mode_changed {
            shell.mode = mode;
            self.controls.release_all();
            shell.capture_cursor(mode == GameMode::Playing);
        }

        for sound in self.sim.step(dt, self.controls.for_step(shell.active_slot)) {
            self.audio.play(sound);
        }
        let strength = self.sim.take_rumble();
        if let Some(rumble) = self.gamepad.rumble(dt, strength, &self.controls) {
            self.pads.play(rumble);
        }
        if self.scores.observe(&self.sim, unix_time()) {
            if let Err(e) = self.score_file.save(&self.scores) {
                log::warn!("saving the high scores: {e:#}");
            }
        }

        let frame = self.sim.build_render_frame();
        shell.active_slot = frame.active_slot;
        self.audio
            .set_ambient(frame.grid_online, frame.power_efficiency);

        let hud_due = shell.last_hud.is_none_or(|at| now - at >= HUD_PERIOD);
        if shell.hud_ready && (hud_due || mode_changed || mode == GameMode::Paused) {
            shell.last_hud = Some(now);
            self.send_hud();
        }

        let Some(shell) = &mut self.shell else {
            return Ok(());
        };
        match shell.renderer.try_render_window(&frame, dt) {
            Ok(presented) => {
                shell.render_failures = 0;
                // A paused scene needs just one successful draw. The OS, HUD and
                // keyboard can still request another frame when something changes.
                if mode != GameMode::Paused || !presented {
                    shell.window.request_redraw();
                }
            }
            Err(e) => {
                shell.render_failures += 1;
                if shell.render_failures >= MAX_RENDER_FAILURES {
                    return Err(e.context("rendering keeps failing"));
                }
                log::warn!("frame skipped: {e:#}");
                shell.resize(shell.window.inner_size());
            }
        }
        Ok(())
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: anyhow::Error) {
        self.error = Some(error);
        event_loop.exit();
    }
}

impl ApplicationHandler<UiMessage> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shell.is_some() {
            return;
        }
        match Shell::new(event_loop, &self.assets_dir, self.proxy.clone()) {
            Ok(shell) => {
                shell.window.request_redraw();
                self.shell = Some(shell);
            }
            Err(e) => self.fail(event_loop, e),
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, message: UiMessage) {
        if message.is_interaction() {
            // On some systems focusing the HUD counts as the window losing focus.
            self.focused = true;
        }
        if message.is_click() {
            self.controls.pad_active = false;
        }
        // The webview can become ready, resume or restart while the loop is idle.
        if let Some(shell) = self.shell.as_ref().filter(|s| s.mode == GameMode::Paused) {
            shell.window.request_redraw();
        }
        let Some(message) = message.apply(&mut self.sim, &mut self.controls) else {
            return;
        };
        match message {
            UiMessage::Ready => {
                if let Some(shell) = &mut self.shell {
                    shell.hud_ready = true;
                }
            }
            UiMessage::Mute => self.command(Command::ToggleMute),
            UiMessage::Keydown { code } => {
                if let Some(key) = Key::from_dom(&code) {
                    self.key(key, true);
                }
            }
            UiMessage::Keyup { code } => {
                if let Some(key) = Key::from_dom(&code) {
                    self.key(key, false);
                }
            }
            UiMessage::Mousedown { button } => self.mouse_button(dom_button(button), true),
            UiMessage::Mouseup { button } => self.mouse_button(dom_button(button), false),
            UiMessage::Wheel { delta_y } => self.scroll(delta_y),
            // Only the browser build keeps scores in the page, and `apply` took the rest.
            _ => {}
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(shell) = &mut self.shell {
                    shell.resize(size);
                }
            }
            WindowEvent::Focused(true) => self.focused = true,
            WindowEvent::Focused(false) => {
                self.focused = false;
                self.controls.release_all();
                self.sim.pause_game();
                // Do not wait for the next frame: an occluded window may not get one.
                if let Some(shell) = &mut self.shell {
                    shell.capture_cursor(false);
                }
            }
            WindowEvent::Occluded(occluded) => {
                if let Some(shell) = &mut self.shell {
                    shell.occluded = occluded;
                    if occluded {
                        shell.clock.suspend();
                    } else {
                        shell.last_hud = None;
                        shell.window.request_redraw();
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } if !event.repeat => {
                if let PhysicalKey::Code(key) = event.physical_key {
                    if let Some(key) = key_from_winit(key) {
                        self.key(key, event.state == ElementState::Pressed);
                    }
                }
            }
            WindowEvent::MouseInput { button, state, .. } => {
                self.mouse_button(button, state == ElementState::Pressed);
            }
            WindowEvent::MouseWheel { delta, .. } => self.scroll(match delta {
                MouseScrollDelta::LineDelta(_, y) => -y * WHEEL_STEP,
                MouseScrollDelta::PixelDelta(p) => -p.y as f32,
            }),
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.frame() {
                    self.fail(event_loop, e);
                }
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        let looking = self.shell.as_ref().is_some_and(|s| {
            s.mode == GameMode::Playing && s.captured_at.elapsed() >= CAPTURE_SETTLE
        });
        if let (true, DeviceEvent::MouseMotion { delta: (dx, dy) }) = (looking, event) {
            self.controls.look(dx, dy);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // While paused, avoid rendering idle GPU frames, but still poll gamepads lightly
        // so PlayStation Cross/Options can resume without touching mouse or keyboard.
        let paused_visible = self
            .shell
            .as_ref()
            .is_some_and(|s| s.mode == GameMode::Paused && !s.occluded && self.focused);
        if paused_visible {
            let before = self.gamepad.frame();
            self.pads.poll(&mut self.gamepad, self.focused);
            if self.gamepad.frame() != before {
                // The pause screen shows the sticks live.
                self.send_hud();
            }
            let slot = self.shell.as_ref().map_or(1, |s| s.active_slot);
            if let Some(cmd) = self
                .gamepad
                .update(0.0, GameMode::Paused, slot, &mut self.controls)
            {
                self.command(cmd);
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + PAUSED_PAD_POLL));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

fn dom_button(button: u8) -> MouseButton {
    match button {
        0 => MouseButton::Left,
        1 => MouseButton::Middle,
        2 => MouseButton::Right,
        other => MouseButton::Other(other.into()),
    }
}

// ---- Headless capture --------------------------------------------------------------------

const STEP: f32 = 1.0 / 60.0;

fn advance(sim: &mut GameSim, seconds: f32) {
    for _ in 0..(seconds / STEP).round() as u32 {
        sim.step(STEP, &mut InputState::default());
    }
}

const BOT_SCENES: [(BotKind, &str); 3] = [
    (BotKind::EmpDrone, "06_emp_drone.png"),
    (BotKind::ArcStalker, "07_arc_stalker.png"),
    (BotKind::MicroRover, "08_rover_blackout.png"),
];
/// (coolant rupture rather than breaker fire, file name)
const HAZARD_SCENES: [(bool, &str); 2] = [(true, "09_coolant_rupture.png"), (false, "10_breaker_fire.png")];
/// Long enough for either event to be past its warning and in full swing.
const HAZARD_SECONDS: f32 = 8.0;

/// Put an archetype in front of the player, in a fresh run so earlier scenes cannot interfere.
fn stage_bots(sim: &mut GameSim, kind: BotKind) {
    let swarm = kind == BotKind::MicroRover;
    sim.reseed(4);
    sim.set_camera_pose([8.0, 1.72, 17.0], 0.1, if kind == BotKind::EmpDrone { 0.0 } else { -0.22 });
    if swarm {
        sim.set_demo_breaker(true);
    }
    for _ in 0..if swarm { 4 } else { 1 } {
        sim.spawn_test_kind(kind);
    }
    advance(sim, 0.6);
}

/// Start a facility event with the player looking at it.
fn stage_hazard(sim: &mut GameSim, rupture: bool) -> Result<()> {
    sim.reseed(4);
    if rupture {
        sim.set_camera_pose([0.0, 1.72, 13.5], 0.0, -0.12);
        sim.trigger_demo_rupture();
        return Ok(());
    }
    // Two turrets load the grid past the surge limit.
    sim.grant_demo_resources(100, 100);
    sim.select_slot(7);
    for x in [-5.0, 5.0] {
        sim.set_camera_pose([x, 1.72, 13.0], 0.0, 0.0);
        ensure!(sim.try_build_at_preview(), "could not place an arc turret");
    }
    sim.select_slot(1);
    sim.set_camera_pose([-1.6, 1.72, 1.6], 0.55, -0.1);
    sim.trigger_demo_surge();
    Ok(())
}

/// Play through the staged scenes offscreen, writing a PNG of each plus a JSON report.
pub fn capture_test(assets_dir: &Path, out_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let mut sim = GameSim::new_endless(assets_dir)?;
    sim.reseed(4); // captures are reproducible
    let mut renderer = Renderer::new_headless(1280, 720, assets_dir)?;
    let loaded = renderer.loaded_asset_count();
    ensure!(loaded == 26, "expected 26 loaded assets, got {loaded}");

    let backend = renderer.backend_name();

    let mut shots = Vec::new();
    let mut shoot = |renderer: &mut Renderer, frame: &RenderFrame, name: &'static str| -> Result<()> {
        let path = out_dir.join(name);
        renderer
            .render_to_png(frame, STEP, &path)
            .with_context(|| format!("capturing {name}"))?;
        println!("captured {}", path.display());
        shots.push(name);
        Ok(())
    };

    advance(&mut sim, 2.0);
    shoot(&mut renderer, &sim.build_render_frame(), "01_title.png")?;

    // From spawn, turned slightly left so the generator and breaker share the frame.
    sim.start_game();
    sim.set_camera_pose([0.0, 1.72, 4.5], 0.24, -0.1);
    advance(&mut sim, 0.5);
    shoot(&mut renderer, &sim.build_render_frame(), "02_hub_play.png")?;

    // South of the hub, looking north across open floor.
    const DEFENSE: [f32; 3] = [0.0, 1.72, 10.0];
    sim.select_slot(7);
    sim.set_camera_pose(DEFENSE, 0.0, -0.18);
    advance(&mut sim, 0.1);
    shoot(&mut renderer, &sim.build_render_frame(), "03_build_turret.png")?;

    // Build to the left so the turret does not hide its targets.
    sim.set_camera_pose(DEFENSE, 0.6, -0.12);
    ensure!(sim.try_build_at_preview(), "could not place the arc turret");
    sim.select_slot(1);
    sim.set_camera_pose(DEFENSE, 0.12, -0.12);
    sim.spawn_test_bot(false);
    sim.spawn_test_bot(true);
    // Capture the last volley fired while both bots stand (one health bar each). Building every
    // frame also keeps effects from piling up into a single flash.
    let mut volley = None;
    for _ in 0..(1.6 / STEP) as u32 {
        advance(&mut sim, STEP);
        let frame = sim.build_render_frame();
        if !frame.new_beams.is_empty() && frame.hp_bars.len() == 2 {
            volley = Some(frame);
        }
    }
    shoot(
        &mut renderer,
        &volley.context("the arc turret never fired")?,
        "04_combat.png",
    )?;
    let hud_snapshot = sim.build_hud_snapshot(60, false, &backend);

    // Across the loading dock: forklift in front, pallets, boxes and drums behind it.
    sim.set_camera_pose([-14.6, 1.72, -4.4], 2.42, -0.08);
    advance(&mut sim, STEP);
    shoot(&mut renderer, &sim.build_render_frame(), "05_west_forklift.png")?;

    for (kind, name) in BOT_SCENES {
        stage_bots(&mut sim, kind);
        shoot(&mut renderer, &sim.build_render_frame(), name)?;
    }
    // The campaign's west interlock, seen from the edge of the loading dock.
    sim.pause_game();
    sim.return_to_title();
    sim.set_play_mode(PlayMode::Escape);
    sim.reseed(4);
    sim.start_game();
    sim.set_camera_pose([-15.0, 1.72, 4.5], 1.5, 0.0);
    advance(&mut sim, 0.5);
    shoot(&mut renderer, &sim.build_render_frame(), "11_escape_protocol.png")?;
    let escape_hud = sim.build_hud_snapshot(60, false, &backend);
    sim.pause_game();
    sim.return_to_title();
    sim.set_play_mode(PlayMode::Endless);
    sim.start_game();

    let mut hazard_huds = Vec::new();
    for (rupture, name) in HAZARD_SCENES {
        stage_hazard(&mut sim, rupture)?;
        // Draw nothing yet, but let mist and flames build up.
        for _ in 0..(HAZARD_SECONDS / STEP) as u32 {
            advance(&mut sim, STEP);
            renderer.advance(&sim.build_render_frame(), STEP);
        }
        shoot(&mut renderer, &sim.build_render_frame(), name)?;
        hazard_huds.push(sim.build_hud_snapshot(60, false, &backend).hazards);
    }

    let report = serde_json::json!({
        "backend": backend,
        "loaded_asset_count": loaded,
        "screenshots": shots,
        "hud_snapshot": hud_snapshot,
        "escape_hud_snapshot": escape_hud,
        "hazards": hazard_huds,
    });
    let path = out_dir.join("capture_report.json");
    std::fs::write(&path, serde_json::to_string_pretty(&report)?)
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Record a 40-second 1280x720 30fps native Metal WebGPU gameplay demo + procedural WAV audio
/// + per-frame HudSnapshot JSONL for crisp HUD compositing.
pub fn record_demo(assets_dir: &Path, out_dir: &Path) -> Result<()> {
    use std::io::{BufWriter, Write};
    use std::process::{Command, Stdio};

    std::fs::create_dir_all(out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let mut sim = GameSim::new_endless(assets_dir)?;
    let mut renderer = Renderer::new_headless(1280, 720, assets_dir)?;
    let backend = renderer.backend_name();
    let mut audio = crate::audio::OfflineAudio::new();

    const FPS: u32 = 30;
    const DT: f32 = 1.0 / FPS as f32;
    const TOTAL_FRAMES: u32 = 40 * FPS; // 40.0 seconds = 1200 frames
    const SAMPLES_PER_FRAME: usize = 48_000 / FPS as usize; // 1600 stereo frames

    let raw_mp4 = out_dir.join("raw_3d.mp4");
    let mut ff = Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            "1280x720",
            "-r",
            "30",
            "-i",
            "pipe:0",
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-crf",
            "16",
            "-pix_fmt",
            "yuv420p",
            raw_mp4.to_str().context("non-utf8 path")?,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("spawning ffmpeg to encode raw_3d.mp4")?;
    let mut ff_in = ff.stdin.take().context("ffmpeg stdin")?;

    let jsonl_path = out_dir.join("hud_frames.jsonl");
    let mut jsonl = BufWriter::new(std::fs::File::create(&jsonl_path)?);

    // Pre-step 0.5s so title camera starts at a great hero angle over the Central Hub
    advance(&mut sim, 0.5);

    for f in 0..TOTAL_FRAMES {
        let t = f as f32 * DT;
        let mut input = InputState::default();

        // Choreographed 40-second showcase across all core mechanics:
        // 0..4s:   Title orbit over the lit 64x64 factory
        // 4..10s:  Enter Factory Floor -> inspect Generator/Breaker/Fabricator -> swing sledge & scavenge crate
        // 10..16s: Tour West Loading Dock (Orange Forklift, pallets, drums) & North Racking Aisles
        // 16..23s: Build Mode (Slots 7 & 4): Cyan 3D Hologram -> rotate -> build Arc Turret + Tripod Floodlight
        // 23..32s: Lockdown Wave! Spawn Scout & Heavy Loader Bots -> Arc Turret lightning + Sledge + Drill combat!
        // 32..37s: Blackout Tension! Overhead lights cut to 6%, Flashlight & Floodlight illuminate -> restore Breaker!
        // 37..40s: Hero pull-up overview of the defended, humming factory floor
        let (chapter, caption, show_outro) = if f < 120 {
            (
                "RUST + WEBGPU",
                "Pure Rust wgpu (Metal) + 26 real NVIDIA SimReady 3D assets (CC-BY-4.0)",
                false,
            )
        } else if f < 300 {
            if f == 120 {
                sim.start_game();
                sim.grant_demo_resources(70, 30);
            }
            let u = smoothstep(4.0, 7.5, t);
            let u2 = smoothstep(7.5, 10.0, t);
            let px = lerp(0.0, 2.2, u2);
            let pz = lerp(4.6, 3.6, u2);
            let yaw = lerp(0.32, -0.35, u) + lerp(0.0, -0.35, u2);
            let pitch = lerp(-0.10, -0.14, u);
            sim.set_camera_pose([px, 1.72, pz], yaw, pitch);
            if f == 245 {
                input.primary_pressed = true;
            }
            if f == 268 {
                input.interact_pressed = true;
            }
            (
                "1 · INSPECT & SCAVENGE",
                "Aim at any machine for live SimReady telemetry · [E] scavenge crates & refuel generator",
                false,
            )
        } else if f < 480 {
            // Smooth tour of West Loading Dock (Orange Forklift) and sweeping view across Racking Aisles
            let u = smoothstep(10.0, 14.0, t);
            let u2 = smoothstep(14.0, 16.0, t);
            let px = lerp(-15.5, -12.8, u) + lerp(0.0, 4.0, u2);
            let pz = lerp(-5.0, -3.2, u) + lerp(0.0, -5.0, u2);
            let yaw = lerp(2.55, 2.05, u) + lerp(0.0, -1.65, u2);
            let pitch = lerp(-0.08, -0.06, u);
            sim.set_camera_pose([px, 1.72, pz], yaw, pitch);
            if f == 320 || f == 350 || f == 380 || f == 410 {
                audio.play(crate::types::SoundEvent::Footstep { sprinting: true });
            }
            (
                "2 · EXPLORE 6 FACTORY ZONES",
                "Loading Dock (Forklift), North Racking Aisles, Conveyor Corridor & Robotics Bay",
                false,
            )
        } else if f < 690 {
            // Build mode: show Arc Turret hologram, rotate, place Turret, then switch to Floodlight & place
            let u = smoothstep(16.0, 19.5, t);
            let u2 = smoothstep(20.0, 22.8, t);
            if f == 480 {
                sim.select_slot(7); // Arc Turret
            }
            if f == 535 {
                input.rotate_pressed = true;
            }
            if f < 605 {
                let yaw = lerp(-0.15, 0.58, u);
                sim.set_camera_pose([0.0, 1.72, 10.0], yaw, -0.16);
                if f == 595 {
                    let _ = sim.try_build_at_preview();
                }
            } else {
                if f == 605 {
                    sim.select_slot(4); // Tripod Floodlight
                }
                let yaw = lerp(0.55, -0.45, u2);
                sim.set_camera_pose([0.0, 1.72, 10.0], yaw, -0.15);
                if f == 670 {
                    let _ = sim.try_build_at_preview();
                }
            }
            (
                "3 · BUILD AUTOMATED DEFENSES",
                "Keys [3-8] select machines · [R] rotate hologram · [LMB] build Turrets, Floodlights & Conveyors",
                false,
            )
        } else if f < 960 {
            // Lockdown Wave Combat: Arc Turret lightning + Sledgehammer + Power Drill vs Scout & Heavy Bots
            if f == 690 {
                sim.select_slot(1); // Sledgehammer
                sim.set_camera_pose([0.0, 1.72, 10.0], 0.14, -0.12);
                sim.trigger_demo_wave_alert();
                sim.spawn_test_bot(false);
                sim.spawn_test_bot(true);
            }
            if f == 765 {
                sim.spawn_test_bot(false);
            }
            let u = smoothstep(23.0, 27.5, t);
            let u2 = smoothstep(27.5, 32.0, t);
            let yaw = lerp(0.14, 0.28, u) + lerp(0.0, -0.22, u2);
            let pz = lerp(10.0, 8.6, u) + lerp(0.0, 1.2, u2);
            sim.set_camera_pose([0.0, 1.72, pz], yaw, -0.14);

            if f == 750 || f == 785 {
                input.primary_pressed = true; // Sledgehammer swing
            }
            if f == 830 {
                sim.select_slot(2); // Cordless Power Drill
            }
            if (845..=910).contains(&f) && f % 4 == 0 {
                input.primary_pressed = true; // Continuous drill burst
            }
            if f == 880 {
                // Trigger explosive feedback near the bots
                audio.play(crate::types::SoundEvent::Explosion);
            }
            (
                "4 · SURVIVE LOCKDOWN WAVES",
                "Arc Turrets auto-zap rogue bots · [1] Sledgehammer & [2] Power Drill for close combat & repairs",
                false,
            )
        } else if f < 1110 {
            // Blackout Tension + Flashlight + Breaker Restoration
            if f == 960 {
                sim.select_slot(1);
                sim.set_demo_breaker(true);
            }
            let u = smoothstep(32.0, 35.0, t);
            let px = lerp(-0.5, -2.5, u);
            let pz = lerp(5.2, 0.6, u);
            let yaw = lerp(0.32, 0.45, u);
            sim.set_camera_pose([px, 1.72, pz], yaw, -0.10);
            if f == 1045 {
                sim.set_demo_breaker(false);
            }
            (
                "5 · POWER THE GRID & EXTRACT",
                "Blackouts cut factory lights · [F] Flashlight · Reset tripped Breaker & charge Extraction Beacon to 100%",
                false,
            )
        } else {
            // Hero pull-up overview of the lit factory floor
            let u = smoothstep(37.0, 40.0, t);
            let angle = lerp(0.55, 1.05, u);
            let radius = lerp(13.0, 16.5, u);
            let px = angle.sin() * radius;
            let pz = angle.cos() * radius;
            let yaw = angle;
            sim.set_camera_pose([px, lerp(3.4, 5.8, u), pz], yaw, lerp(-0.22, -0.34, u));
            (
                "SURVIVE // SHIFT ZERO",
                "Run natively with `cargo run --release` · Zero Node, Zero Vite · Built with Rust + WebGPU",
                true,
            )
        };

        // Step simulation at 60Hz (2 substeps per 30fps video frame)
        let mut sounds = sim.step(DT * 0.5, &mut input);
        sounds.extend(sim.step(DT * 0.5, &mut InputState::default()));
        for ev in sounds {
            audio.play(ev);
        }

        let mut frame = sim.build_render_frame();
        if show_outro {
            // Hide viewmodel on the cinematic pull-up outro
            frame.is_title = true;
            frame.title_look_at = [0.0, 1.0, -1.5];
        }
        audio.set_ambient(frame.grid_online, frame.power_efficiency);
        audio.render_frames(SAMPLES_PER_FRAME);

        let rgba = renderer.render_rgba(&frame, DT)?;
        ff_in.write_all(&rgba).context("writing RGBA frame to ffmpeg")?;

        let hud = sim.build_hud_snapshot(60, false, &backend);
        let meta = serde_json::json!({
            "frame": f,
            "t": t,
            "chapter": chapter,
            "caption": caption,
            "outro": show_outro,
            "hud": hud,
        });
        writeln!(jsonl, "{meta}")?;

        if f % 150 == 0 {
            println!("recorded frame {f}/{TOTAL_FRAMES} ({:.1}s)", t);
        }
    }

    drop(ff_in);
    let status = ff.wait().context("waiting for ffmpeg")?;
    ensure!(status.success(), "ffmpeg exited with {status}");
    jsonl.flush()?;

    let wav_path = out_dir.join("demo_audio.wav");
    audio.write_wav(&wav_path)?;
    println!(
        "demo capture complete: {} + {}",
        raw_mp4.display(),
        wav_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Angle in radians between the view direction and a point.
    fn off_centre(frame: &RenderFrame, at: [f32; 3]) -> f32 {
        let to = glam::Vec3::from(at) - glam::Vec3::from(frame.camera_pos);
        let (sy, cy) = frame.camera_yaw.sin_cos();
        let (sp, cp) = frame.camera_pitch.sin_cos();
        glam::Vec3::new(-sy * cp, sp, -cy * cp).angle_between(to)
    }

    #[test]
    fn capture_scenes_show_their_subject() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let mut sim = GameSim::new_endless(&assets).unwrap();
        sim.start_game();
        for (kind, name) in BOT_SCENES {
            stage_bots(&mut sim, kind);
            let frame = sim.build_render_frame();
            assert_eq!(frame.hp_bars.len(), if kind == BotKind::MicroRover { 4 } else { 1 });
            for bar in &frame.hp_bars {
                assert!(off_centre(&frame, bar.pos) < 0.6, "{name}: bot at {:?}", bar.pos);
            }
        }
        for (rupture, name) in HAZARD_SCENES {
            stage_hazard(&mut sim, rupture).unwrap();
            advance(&mut sim, HAZARD_SECONDS);
            let hazard = sim.build_hud_snapshot(60, false, "t").hazards[0].clone();
            assert_eq!(hazard.kind, if rupture { "cryo" } else { "danger" }, "{name}");
            let frame = sim.build_render_frame();
            assert_eq!(frame.puddle.is_some(), rupture);
            assert!(off_centre(&frame, [hazard.x, 1.0, hazard.z]) < 0.5, "{name}");
        }
    }

    #[test]
    fn resuming_discards_the_partial_fps_sample_and_idle_time() {
        let mut clock = FrameClock::default();
        let start = Instant::now();
        for i in 0..=70 {
            clock.tick(start + Duration::from_millis(i * 10));
        }
        assert_eq!(clock.fps, 100);

        // Including the 1.7 s gap in the partial sample would report 21 / 1.9 = 11 FPS.
        clock.suspend();
        let resumed = start + Duration::from_millis(2400);
        assert_eq!(clock.tick(resumed), 0.0);
        assert_eq!(clock.fps, 0);
        for i in 1..=25 {
            clock.tick(resumed + Duration::from_millis(i * 20));
        }
        assert_eq!(clock.fps, 50);
    }

    #[test]
    fn slow_active_frames_still_count_their_full_duration() {
        let mut clock = FrameClock::default();
        let start = Instant::now();
        clock.tick(start);
        assert_eq!(clock.tick(start + Duration::from_millis(500)), MAX_FRAME_DT);
        assert_eq!(clock.fps, 2);
    }

    #[test]
    fn hud_is_one_self_contained_document() {
        let html = hud_html();
        for external in ["href=", "src=", "http:", "https:", "@import", "url("] {
            assert!(!html.contains(external), "HUD refers to {external}");
        }
        assert!(html.contains("ARC TURRET") && html.contains("__HUD_UPDATE__"));
    }
}
