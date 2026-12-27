# SURVIVE // SHIFT ZERO — Pre-1.0 Beta Roadmap

Goal: evolve **SURVIVE // SHIFT ZERO** from a live playable Rust + WebGPU factory survival vertical slice into a polished, replayable, multi-sector **co-op team escape room** with PlayStation controller support, verified online high scores, diverse robotic threats, and automated daily PRs & beta releases.

## Milestones

### Beta 0.3 — PlayStation Controller Support & High Scores *(PR #1)*
- Native desktop (`gilrs`) + Browser WebGPU (`navigator.getGamepads()`) support for **PlayStation 5 DualSense**, **PlayStation 4 DualShock**, Xbox, and standard W3C gamepads.
- Smooth analog stick movement (Left Stick), curved right-stick FPS look, trigger actions (`R2` attack/build, `L2` rotate/recycle), shoulder hotbar cycling (`L1`/`R1`), face-button bindings (`✕` Jump/Confirm, `□` Interact, `△` Flashlight, `○` Medkit, `OPTIONS` Pause).
- Dynamic PlayStation glyphs (`✕`, `○`, `□`, `△`, `L1/R1`, `L2/R2`) on the HUD + controller connection toast + dual-motor haptic rumble on hits, explosions, and damage.
- Deterministic Shift Score calculation & persistent Top-10 High Score leaderboard (`~/.local/share/survive/scores.json` on native, `localStorage` on WebGPU browser) with `NEW HIGH SCORE` callouts.

### Beta 0.4 — New Threats, Factory Hazards & Combat Depth
- **3 New Rogue Bot Archetypes** built from the existing SimReady assets plus procedural parts *(done)*:
  - *EMP Disruptor Drone*: hovers at eye level, drains nearby turrets & flickers player flashlight.
  - *Arc Welder Stalker*: flanks through racking aisles and melts barricades fast unless stunned with cryo-CO2.
  - *Swarm Micro-Rover*: fast pack hunters that rush the generator during blackouts.
- **Dynamic Facility Events** *(done)*: Coolant Pipe Rupture (slippery floor + cryo hazard), Grid Surge (temporary overdrive or breaker fire).
- **Supply Air-Drop** crates in random sectors *(remaining)*.
- **DualSense Adaptive/Haptic Profiles & Aim Assist**: subtle aim magnetism for controller users on rogue bots & small pickups *(remaining)*.

### Beta 0.5 — Multi-Sector Escape Progression (3 Levels)
- **Sector 9 — Assembly Floor** (classic 64×64 warehouse, 5 shifts, Extraction Beacon).
- **Sector 12 — Cryo-Logistics Vault** (tight vertical racking maze, freezing ambient hazard requiring powered space heaters/generators, locked bulkhead keycards).
- **Sector 15 — Automated Reactor Core** (concentric catwalks, dual synchronized breaker overrides, final Boss Loader assembly).
- Sector selector on Title Screen + per-sector high score boards & daily seeded run mode.

### Beta 0.6 — Verified Online Leaderboard & Telemetry (`s3-scores` Pattern)
- Opt-in anonymous player registration (`UUID` + 12-char callsign), HMAC-SHA256 signed run submissions, single-use run tickets, and deterministic server-side fixed-timestep replay verification (adapted from `s3rally/server`).
- Daily Challenge Seed board + live global Top-10 directly inside the Title & End-of-Shift Captured Web UI.

### Beta 0.7 — Co-op Team Escape Room Multiplayer (2–4 Players)
- Lightweight Rust WebSocket/WebRTC room relay (`survive-relay`) with 4-letter room codes so browser WebGPU + native desktop players can squad up together!
- Shared facility power grid, co-op revive (`[□]` / `[E]` with medkit), synchronized dual-breaker escape puzzles (two engineers must flip opposite sector breakers within 5 seconds during blackout!), shared conveyor logistics, and synced remote engineer avatars + laser flashlight beams.

### 1.0 Release — Polish, Steam/Itch/Pages Launch
- Full accessibility & controller remapping menu, audio mix & spatial 3D WebAudio/cpal pass, performance LODs for 60 FPS on integrated GPUs, and automated signed macOS/Linux/Windows + GitHub Pages release pipeline.
