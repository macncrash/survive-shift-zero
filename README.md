# SURVIVE // SHIFT ZERO

> **Automate. Power the grid. Outlast the rogue floor.**

A first-person 3D **factory survival** game written in **pure Rust + WebGPU (`wgpu`)** with a **Captured Web UI (`wry` on desktop / native DOM on WebAssembly)**, powered by **26 simulation-ready 3D industrial assets** from the [NVIDIA SimReady Assets](https://huggingface.co/datasets/nvidia/simready-assets) dataset (`CC-BY-4.0`).

**Zero Node.js. Zero npm. Zero Vite. Zero JavaScript bundler.**

[![CI & GitHub Pages](https://github.com/macncrash/survive-shift-zero/actions/workflows/ci-and-deploy.yml/badge.svg)](https://github.com/macncrash/survive-shift-zero/actions/workflows/ci-and-deploy.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-amber.svg)](LICENSE)
[![Assets: CC-BY-4.0](https://img.shields.io/badge/NVIDIA%20SimReady-CC--BY--4.0-76b900.svg)](https://huggingface.co/datasets/nvidia/simready-assets)

---

### Play Online (Rust WebAssembly + Browser WebGPU)

**[Play Live on GitHub Pages → https://macncrash.github.io/survive-shift-zero/](https://macncrash.github.io/survive-shift-zero/)**
*(Requires a WebGPU-capable browser such as Chrome 113+, Edge 113+, or Safari 26+. Automatically built & deployed from Rust via GitHub Actions on every push to `main`.)*

### 40-Second Gameplay Demo

Watch [`media/survive_demo.mp4`](media/survive_demo.mp4) (1280×720 @ 30fps, rendered natively on Apple Metal WebGPU with procedural Rust audio).

| Central Fabrication Hub & Live Telemetry | Automated Arc Turret vs. Rogue Bots | Grid Blackout & Flashlight Rescue |
| :---: | :---: | :---: |
| ![Central Fabrication Hub](media/screenshot_hub.png) | ![Arc Turret Combat](media/screenshot_combat.png) | ![Grid Blackout](media/screenshot_blackout.png) |

---

## Play Modes

Pick one on the title screen (click, or D-pad `←` / `→` on a controller).

- **ESCAPE PROTOCOL** (default): a four-stage campaign you can finish at your own pace. An objective card shows what to do next and how far away it is; a gold diamond marks the place on the radar.
  1. **Restore Plant Power**: find fuel, refill the generator, and reset the breaker. No clock and no hostiles.
  2. **Automate the Bay**: build your first machine. Two scouts come to investigate, so an Arc Turret is a good choice.
  3. **Sector Interlocks**: release the interlocks in the North, West and South sectors. Their radar diamonds turn from amber to emerald.
  4. **Extraction**: hold the hub until the beacon reaches 100%. Batteries and auxiliary generators charge it faster.
- **ENDLESS SHIFT**: the classic five escalating lockdown shifts, played for high scores. The shift numbers below refer to this mode.

---

## Gameplay Overview

You are the last night-shift engineer trapped inside **Automated Assembly Plant #9** after a grid cascade turns the facility's autonomous robots hostile.

1. **Inspect & Scavenge**: Aim at any machine, crate, pickup, or robot for live **NVIDIA SimReady Telemetry** (`simreadyId`, physical material, estimated mass in kg, and dimensions). Smash or open Supply Crates (`E` / `LMB`) for Scrap, Circuits, Fuel Tanks, 12V Batteries, and First-Aid Kits.
2. **Explore 6 Factory Zones**: Central Fabrication Hub, North Racking Aisles, West Loading Dock (Orange Forklift), East Robotics Bay (sabotageable Charging Docks), South Breakroom (Coffee Dispenser & Alarm Siren), and Conveyor Corridor.
3. **Build Automated Factory Defenses (`3`–`8`, `R` rotate, `LMB` place)**:
   - `[3]` **Steel Barricade** — blocks rogue bots; repairable with the Power Drill
   - `[4]` **Tripod Floodlight** (`-6 kW`) — lights up blackout aisles and blinds/slows bots by 45%
   - `[5]` **Conveyor Belt** (`-4 kW`) — automatically hauls cargo parcels to harvest Scrap & Circuits
   - `[6]` **Auto-Fabricator** (`-12 kW`) — 3D-prints Medkits, 12V Batteries, and Scrap on a timer
   - `[7]` **Pressurized Arc Turret** (`-14 kW`) — locks onto bots within 18 m with high-voltage arcs
   - `[8]` **Aux Diesel Generator** (`+40 kW`) — expands grid capacity and accelerates the Extraction Beacon
4. **Survive 5 Lockdown Shifts or Charge Extraction to 100%**: Keep the Main Diesel Generator fueled (`E`), reset tripped Sector Breakers during blackouts, trigger chain-detonating Fuel Drums and cryo-CO2 Fire Extinguishers, sound the Decoy Alarm Siren, and sabotage Robotics Charging Docks.

### Rogue Bots

| Bot | First seen | Behaviour | Counter | Points |
|---|---|---|---|---|
| Scout | Shift 1 | Chases you, otherwise attacks the generator | Anything | 150 |
| Heavy Loader | Shift 2 | Slow, hits hard | Turrets, fuel drums | 150 |
| **EMP Disruptor Drone** | Shift 2 | Hovers at eye level, drains turrets within 9 m until they cannot fire, and makes your flashlight cut out | Sledge it, or freeze it so it drops; turret arcs do half damage | 250 |
| **Swarm Micro-Rover** | Shift 2 | Packs of four; in a blackout they ignore you and rush the generator | One sledge hit each; keep the breaker reset | 60 |
| **Arc Welder Stalker** | Shift 3 | Enters from the north, slips through the racking aisles, then melts a barricade in about 2 s | CO2 or a coolant jet freezes it | 350 |

### Facility Events

From Shift 2, lockdowns also bring one event at a time, shown under the grid status with a countdown:

- **Coolant Pipe Rupture**: one of six ceiling pipes rattles for 3 s, then leaks for 14 s. The spill has no grip, for you or for wheels and tracks. The jet itself hurts you and freezes any bot under it.
- **Grid Surge**: 5 s of warning. Below 70% load the grid rides it and machines run 75% faster for 12 s. At 70% or more the breaker catches fire and trips the grid after 6 s. Press `E` repeatedly at the panel to smother it, or set off a CO2 extinguisher beside it.

---

## Controls

| Input | Action |
|---|---|
| `WASD` / `Shift` / `Space` | Move / Sprint / Jump |
| `Mouse` | Look (cursor locked while playing) |
| `LMB` | Swing Sledgehammer (`1`) / Hold Power Drill (`2`) / Place Machine (`3`–`8`) |
| `R` / `RMB` | Rotate Build Hologram 90° / Recycle Machine (when holding tool) |
| `E` | Interact (Refuel, Scavenge, Breaker, Siren, Espresso, Toggle Machine Power) |
| `F` | Toggle Tactical Flashlight |
| `Q` | Use First-Aid Kit |
| `1`–`8` / `Scroll` | Switch Tools & Buildables |
| `M` | Toggle Audio Mute |
| `ESC` | Pause / Release Cursor |

### Controllers

PlayStation (DualSense, DualShock 4), Xbox and other standard gamepads work on desktop and in the browser. On-screen prompts switch to match whichever device you touched last.

| PlayStation | Xbox | Action |
|---|---|---|
| Left Stick / `L3` | Left Stick / `LS` | Move / Sprint (click; stops when you let go of the stick) |
| Right Stick | Right Stick | Look |
| `R2` | `RT` | Swing / Hold Drill / Place Machine |
| `L2` | `LT` | Rotate Hologram / Recycle Machine |
| `L1` / `R1` | `LB` / `RB` | Previous / Next Slot |
| `✕` | `A` | Jump; Start / Resume / Restart in menus |
| `□` | `X` | Interact |
| `△` | `Y` | Flashlight |
| `○` | `B` | First-Aid Kit |
| D-Pad `←` / `→` | D-Pad `←` / `→` | Sledgehammer / Arc Turret; switch mode on the title screen |
| `OPTIONS` | `MENU` | Pause / Resume |

The sticks use a two-zone response: fine control near the centre, fast turns at the edge. Aim assist slows the view while a bot is under the crosshair. The pause screen has **Controller & Look Settings**: look sensitivity (0.5× to 2.5×), invert look Y, aim assist, and a live view of the sticks and triggers. The browser remembers these settings; the desktop build keeps them until you quit.

DualSense and DualShock 4 controllers that a browser or macOS reports without a mapping are decoded from Sony's raw layout. The pause screen shows which mapping is in use.

In the browser, press any button to wake the controller. Some browsers keep audio off until the first click or key press. Rumble works in browsers that support it and on native Linux and Windows builds, but not on native macOS.

---

## Scoring

`bot points + 75 × structures built + 35 × items salvaged + 500 × shifts completed + 20 × beacon %`, plus `2500` for escaping. Bot points are listed under [Rogue Bots](#rogue-bots). The ten best runs are kept on the title screen, stored in `~/.local/share/survive/scores.json` on desktop and in `localStorage` in the browser.

---

## Architecture

- **Native Desktop (`cargo run --release`)**: `winit 0.30` + `wgpu 24` (Metal / Vulkan / DX12) + transparent `wry 0.50` Captured Web UI overlay (embedded via `include_str!`) + `cpal 0.15` real-time procedural DSP audio synthesizer.
- **Browser WebGPU (`scripts/build_web.sh`)**: Exact same Rust `GameSim` + `wgpu 24` PBR renderer compiled to `wasm32-unknown-unknown` via `wasm-bindgen`, running natively on browser WebGPU (`navigator.gpu`) with the exact same `web/hud.css` / `web/hud.js` HUD and WebAudio synthesizer.
- **Rendering (`src/render/`)**: 4× MSAA, WGSL metallic-roughness PBR with normal mapping (`pbr.wgsl`), up to 24 dynamic point & spot lights, blackout emissive dimming, contact shadows, first-person SimReady viewmodels, wireframe build holograms, GPU particles, and electric arc beams (`fx.wgsl`).
- **Asset Pipeline (`scripts/ingest_simready.py`)**: Downloads curated USD assets from `nvidia/simready-assets` and converts them via Blender into normalized, decimated PBR `.glb` models + physics metadata in `assets/manifest.json`.

---

## Building & Running Locally

### Native Desktop (macOS / Linux / Windows)

```bash
cargo run --release
```

### Run Unit Tests

```bash
cargo test
```

### Headless GPU Capture & Demo Recording

```bash
# Capture 11 staged verification PNGs + JSON report
cargo run --release -- --capture-test /tmp/survive_captures

# Record 40s raw WebGPU video + procedural WAV audio + HUD telemetry
cargo run --release -- --record-demo /tmp/survive_demo
```

### Build Browser WebAssembly (WebGPU) Bundle Locally

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
bash scripts/build_web.sh
python3 -m http.server 8080 --directory dist_web
```

Then open `http://127.0.0.1:8080` in a WebGPU-enabled browser.

---

## Credits & Attribution

- **Project & Code**: Copyright © 2026 **macncrash** — released under the [MIT License](LICENSE).
- **3D Industrial Assets**: 26 simulation-ready 3D models, PBR textures, and physical metadata sourced from **NVIDIA SimReady Assets** ([`nvidia/simready-assets`](https://huggingface.co/datasets/nvidia/simready-assets) on Hugging Face), licensed under **[CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/)**.
- **Inspiration**: Inspired by [@monomyth](https://x.com/monomyth/status/2136715311802184094) ("I hope someone is building a factory survival game") and the open-source NVIDIA SimReady release.
- **Core Rust Ecosystem**: [`wgpu`](https://wgpu.rs/), [`winit`](https://github.com/rust-windowing/winit), [`wry`](https://github.com/tauri-apps/wry), [`gltf`](https://github.com/gltf-rs/gltf), [`glam`](https://github.com/bitshifter/glam-rs), [`cpal`](https://github.com/RustAudio/cpal), and [`wasm-bindgen`](https://github.com/rustwasm/wasm-bindgen).

---

## License

Code in this repository is licensed under the **MIT License** — see [LICENSE](LICENSE) for details.
Third-party 3D assets under `assets/` remain under **CC-BY-4.0 (NVIDIA SimReady Assets)**.
