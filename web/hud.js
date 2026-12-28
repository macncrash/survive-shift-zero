'use strict';
(() => {
  const $ = (id) => document.getElementById(id);
  // The host is either the native webview (wry) or the page running the WebAssembly build.
  const post = (msg) => {
    if (window.ipc) window.ipc.postMessage(JSON.stringify(msg));
    else if (window.__WEB_IPC__) window.__WEB_IPC__(msg);
  };

  // ---- DOM helpers: only touch the page when a value actually changes ----

  const cache = new Map();
  const changed = (key, value) => {
    if (cache.get(key) === value) return false;
    cache.set(key, value);
    return true;
  };
  const text = (id, value) => {
    if (changed(id, String(value))) $(id).textContent = value;
  };
  const toggle = (id, cls, on) => {
    if (changed(`${id}.${cls}`, Boolean(on))) $(id).classList.toggle(cls, Boolean(on));
  };
  const variant = (id, cls, options) => options.forEach((o) => toggle(id, o, o === cls));
  const fill = (id, ratio) => {
    const r = Math.max(0, Math.min(1, ratio || 0)).toFixed(3);
    if (changed(id, r)) $(id).style.transform = `scaleX(${r})`;
  };
  const hide = (id, hidden) => {
    if (changed(`${id}.hidden`, hidden)) $(id).hidden = hidden;
  };
  const el = (parent, tag, props) => parent.appendChild(Object.assign(document.createElement(tag), props));
  const clock = (sec) => {
    const s = Math.max(0, Math.ceil(sec));
    return `${String(Math.floor(s / 60)).padStart(2, '0')}:${String(s % 60).padStart(2, '0')}`;
  };

  // ---- Controllers: prompts are written for the keyboard and mouse, and translated here ----

  const glyphs = (confirm, interact, medkit, light, l1, r1, l2, r2, l3, pause) => ({
    // Thin spaces: in the display font the cross would touch the brackets.
    ENTER: `\u2009${confirm}\u2009`, SPACE: confirm, E: interact, Q: medkit, F: light,
    LMB: r2, RMB: l2, R: l2, SHIFT: l3, ESC: pause, SLOTS: `${l1} ${r1}`,
  });
  const XBOX = glyphs('A', 'X', 'B', 'Y', 'LB', 'RB', 'LT', 'RT', 'LS', 'MENU');
  const PADS = {
    playstation: {
      badge: (name) => (name === 'DualSense' ? 'PS DUALSENSE' : 'PLAYSTATION CONTROLLER'),
      title: 'PLAYSTATION CONTROLLER',
      glyphs: glyphs('\u2715', '\u25a1', '\u25cb', '\u25b3', 'L1', 'R1', 'L2', 'R2', 'L3', 'OPTIONS'),
    },
    xbox: { badge: () => 'XBOX CONTROLLER', title: 'XBOX CONTROLLER', glyphs: XBOX },
    generic: { badge: () => 'GAMEPAD', title: 'CONTROLLER', glyphs: XBOX },
  };
  let pad = null; // the PADS entry whose glyphs are on screen, or null for keyboard and mouse
  const prompt = (s) => (pad ? s.replace(/\[([A-Z]+)\]/g, (all, key) => (pad.glyphs[key] ? `[${pad.glyphs[key]}]` : all)) : s);

  function drawLegends() {
    const g = pad.glyphs;
    const rows = [
      ['L STICK', 'Move'], [g.LMB, 'Strike / place'],
      [g.SHIFT, 'Sprint'], [g.RMB, 'Rotate / recycle'],
      ['R STICK', 'Look'], [g.SLOTS, 'Tools & machines'],
      [g.SPACE, 'Jump'], [g.E, 'Interact'],
      [g.F, 'Flashlight'], [g.Q, 'Use medkit'],
      ['D-PAD \u2190\u2192', 'Sledge / turret'], [g.ESC, 'Pause'],
    ];
    for (const legend of document.querySelectorAll('.pad-legend')) {
      legend.replaceChildren();
      for (const [key, action] of rows) {
        el(legend, 'dt', { textContent: key });
        el(legend, 'dd', { textContent: action });
      }
    }
    for (const span of document.querySelectorAll('.confirm')) span.textContent = `[${g.ENTER}] `;
  }

  let connected = null; // title of the connected controller
  let toastTimer = 0;
  function updateController({ controllerKind, controllerName, controllerActive }) {
    const known = PADS[controllerKind] || null;
    const title = known && known.title;
    if (title !== connected) {
      text('pad-toast', title ? `${title} CONNECTED` : 'CONTROLLER DISCONNECTED');
      toggle('pad-toast', 'on', true);
      clearTimeout(toastTimer);
      toastTimer = setTimeout(() => toggle('pad-toast', 'on', false), 3500);
      connected = title;
    }
    hide('pad-badge', !known);
    if (known) text('pad-badge', known.badge(controllerName));

    const next = controllerActive ? known : null;
    if (next === pad) return;
    pad = next;
    document.body.classList.toggle('pad-active', Boolean(pad));
    if (pad) drawLegends();
  }

  // ---- Leaderboard: the browser build keeps it in localStorage, the desktop build in a file ----

  const SCORES_KEY = 'survive-shift-zero.scores';
  const inBrowser = !window.ipc && Boolean(window.__WEB_IPC__);
  const points = (n) => n.toLocaleString('en-US');

  function loadScores() {
    if (!inBrowser) return;
    try {
      const json = localStorage.getItem(SCORES_KEY);
      if (json) post({ type: 'scores', json });
    } catch {} // storage may be blocked; scores then last until the page closes
  }

  function updateScores(scores) {
    const json = JSON.stringify(scores);
    if (!changed('scores', json)) return;
    if (inBrowser && scores.length) {
      try {
        localStorage.setItem(SCORES_KEY, json);
      } catch {}
    }
    const list = $('score-list');
    list.replaceChildren();
    if (!scores.length) el(list, 'li', { className: 'empty', textContent: 'No shifts on record yet' });
    scores.forEach((entry, i) => {
      const row = el(list, 'li', { className: entry.victory ? 'won' : '' });
      el(row, 'span', { textContent: i + 1 });
      el(row, 'span', { textContent: entry.callsign });
      el(row, 'span', { textContent: entry.victory ? 'ESCAPED' : `${entry.playMode === 'escape' ? 'STAGE' : 'SHIFT'} ${entry.shift}` });
      el(row, 'b', { textContent: points(entry.score) });
    });
  }

  // ---- Play mode ----

  const MODE_TEXT = {
    escape: 'Explore at your own pace, automate power, unlock 3 sector interlocks & extract.',
    endless: 'Classic 5-shift escalating rogue-bot defense for high scores.',
  };

  function updatePlayMode(playMode) {
    if (!changed('playMode', playMode)) return;
    for (const name of Object.keys(MODE_TEXT)) {
      toggle(`mode-${name}`, 'on', name === playMode);
      $(`mode-${name}`).setAttribute('aria-pressed', name === playMode);
    }
    text('mode-text', MODE_TEXT[playMode]);
  }

  // ---- Look settings: the simulation applies them, the browser build remembers them ----

  const SETTINGS_KEY = 'survive-shift-zero.settings';
  let settings = { sensitivity: 1, invertY: false, aimAssist: true };
  let dragging = false; // do not move the slider under the player's hand
  const slider = $('set-sensitivity');

  function showSettings() {
    slider.value = settings.sensitivity;
    text('sensitivity-value', `${settings.sensitivity.toFixed(1)}\u00d7`);
    for (const name of ['invertY', 'aimAssist']) {
      text(`set-${name}`, settings[name] ? 'ON' : 'OFF');
      toggle(`set-${name}`, 'on', settings[name]);
      $(`set-${name}`).setAttribute('aria-checked', settings[name]);
    }
  }

  function changeSettings(change) {
    settings = { ...settings, ...change };
    showSettings();
    post({ type: 'settings', ...settings });
    if (!inBrowser) return;
    try {
      localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
    } catch {}
  }

  function loadSettings() {
    showSettings();
    if (!inBrowser) return;
    try {
      const { sensitivity, invertY, aimAssist } = JSON.parse(localStorage.getItem(SETTINGS_KEY)) || {};
      if (Number.isFinite(sensitivity)) changeSettings({ sensitivity, invertY: invertY === true, aimAssist: aimAssist !== false });
    } catch {} // blocked or damaged storage leaves the defaults
  }

  slider.addEventListener('input', () => changeSettings({ sensitivity: Number(slider.value) }));
  slider.addEventListener('pointerdown', () => (dragging = true));
  window.addEventListener('pointerup', () => (dragging = false));

  function updateSettings({ controllerSettings, padDebug }) {
    if (!dragging && changed('settings', JSON.stringify(controllerSettings))) {
      settings = { ...controllerSettings };
      showSettings();
    }
    hide('sticks', !padDebug);
    text('pad-mapping', padDebug ? padDebug.mapping.toUpperCase() : 'NO CONTROLLER');
    toggle('pad-mapping', 'none', !padDebug);
    if (!padDebug) return;
    const dot = (id, x, y) => {
      const at = `translate(${(x * 17).toFixed(1)}px, ${(-y * 17).toFixed(1)}px)`;
      if (changed(id, at)) $(id).style.transform = at;
    };
    dot('pad-left', padDebug.lx, padDebug.ly);
    dot('pad-right', padDebug.rx, padDebug.ry);
    fill('pad-l2', padDebug.l2);
    fill('pad-r2', padDebug.r2);
  }

  // ---- Generated widgets ----

  const METERS = [
    ['hp', 'HEALTH', '--red'],
    ['stamina', 'STAMINA', '--green'],
    ['fuel', 'GEN FUEL', '--amber'],
    ['light', 'LIGHT [F]', '--cyan'],
  ];
  for (const [key, label, color] of METERS) {
    const row = el($('meters'), 'div', { id: `m-${key}`, className: 'meter' });
    row.style.setProperty('--c', `var(${color})`);
    el(row, 'span', { id: `m-${key}-label`, textContent: label });
    el(el(row, 'div', { className: 'bar' }), 'i', { id: `m-${key}-fill` });
    el(row, 'b', { id: `m-${key}-value`, className: 'mono' });
  }
  const meter = (key, value, max, lowAt = 0.25) => {
    fill(`m-${key}-fill`, value / max);
    text(`m-${key}-value`, Math.round(value));
    toggle(`m-${key}`, 'low', value / max <= lowAt);
  };

  const COUNTERS = [
    ['scrap', 'SCRAP'],
    ['circuits', 'CIRCUIT'],
    ['fuelCans', 'FUEL'],
    ['batteries', 'BATT'],
    ['medkits', 'MED [Q]'],
  ];
  for (const [key, label] of COUNTERS) {
    const cell = el($('counters'), 'div', {});
    el(cell, 'b', { id: `c-${key}`, textContent: '0' });
    el(cell, 'span', { id: `c-${key}-label`, textContent: label });
  }

  // Build costs are injected by the Rust host from BUILDABLE_RECIPES.
  const SLOTS = [
    { slot: 1, name: 'SLEDGE', scrap: 0, circuits: 0, kw: 0 },
    { slot: 2, name: 'DRILL', scrap: 0, circuits: 0, kw: 0 },
    ...(window.__RECIPES__ || []),
  ];
  for (const s of SLOTS) {
    const button = el($('hotbar'), 'button', { id: `slot-${s.slot}`, className: 'panel slot', tabIndex: -1 });
    button.dataset.slot = s.slot;
    el(button, 'kbd', { textContent: `[${s.slot}]` });
    el(button, 'b', { textContent: s.name });
    const tool = s.slot <= 2;
    el(button, 'span', { className: 'cost', textContent: tool ? 'TOOL' : `${s.scrap}S ${s.circuits}C` });
    el(button, 'span', {
      className: s.kw > 0 ? 'gain' : s.kw < 0 ? 'draw' : '',
      textContent: s.kw ? `${s.kw > 0 ? '+' : '\u2212'}${Math.abs(s.kw)} kW` : tool ? 'MELEE' : '0 kW',
    });
  }

  // ---- Radar: player centred, heading up. Yaw 0 faces -Z and positive yaw turns left. ----

  const RADAR = { size: 140, radius: 66, range: 24, wall: 32 };
  const BLIPS = {
    enemy: ['#ef4444', 2.5],
    heavy: ['#ef4444', 4.5],
    drone: ['#c084fc', 3.5],
    stalker: ['#e0f2fe', 3.5],
    rover: ['#facc15', 2],
    hazard: ['#22d3ee', 6],
    turret: ['#38bdf8', 3],
    generator: ['#4ade80', 3.5],
    dock: ['#fb923c', 3],
    loot: ['#a3a08f', 1.5],
    interlock: ['#f59e0b', 5],
    interlock_open: ['#10b981', 5],
    objective: ['#fde047', 7],
  };
  const DIAMONDS = new Set(['interlock', 'interlock_open', 'objective']);
  const canvas = $('radar');
  const ctx = canvas.getContext('2d');

  /** Arrowhead inside the rim, for an objective beyond the radar's range. */
  function drawPointer(angle, color) {
    ctx.save();
    ctx.rotate(angle);
    ctx.fillStyle = color;
    ctx.beginPath();
    ctx.moveTo(RADAR.radius - 12, 0);
    ctx.lineTo(RADAR.radius - 21, -5);
    ctx.lineTo(RADAR.radius - 21, 5);
    ctx.fill();
    ctx.restore();
  }

  function drawRadar(s) {
    const { size, radius, range, wall } = RADAR;
    const px = Math.round(size * (window.devicePixelRatio || 1));
    if (canvas.width !== px) canvas.width = canvas.height = px;
    ctx.setTransform(px / size, 0, 0, px / size, px / 2, px / 2);
    ctx.clearRect(-size / 2, -size / 2, size, size);

    const sin = Math.sin(s.playerYaw);
    const cos = Math.cos(s.playerYaw);
    const scale = radius / range;
    // World offset to canvas: x along the player's right, y against the player's forward.
    const project = (dx, dz) => [(dx * cos - dz * sin) * scale, (dx * sin + dz * cos) * scale];

    ctx.save();
    ctx.beginPath();
    ctx.arc(0, 0, radius, 0, Math.PI * 2);
    ctx.fillStyle = 'rgba(56, 189, 248, 0.06)';
    ctx.fill();
    ctx.clip();

    ctx.lineWidth = 1;
    ctx.strokeStyle = 'rgba(56, 189, 248, 0.22)';
    ctx.beginPath();
    for (const r of [radius / 3, (radius * 2) / 3]) {
      ctx.moveTo(r, 0);
      ctx.arc(0, 0, r, 0, Math.PI * 2);
    }
    ctx.moveTo(-radius, 0);
    ctx.lineTo(radius, 0);
    ctx.moveTo(0, -radius);
    ctx.lineTo(0, radius);
    ctx.stroke();

    ctx.strokeStyle = 'rgba(245, 158, 11, 0.7)';
    ctx.beginPath();
    for (const [x, z] of [[-wall, -wall], [wall, -wall], [wall, wall], [-wall, wall]]) {
      ctx.lineTo(...project(x - s.playerX, z - s.playerZ));
    }
    ctx.closePath();
    ctx.stroke();

    const angle = (performance.now() / 1000) * 2.2;
    ctx.strokeStyle = 'rgba(56, 189, 248, 0.5)';
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.lineTo(Math.cos(angle) * radius, Math.sin(angle) * radius);
    ctx.stroke();
    ctx.restore();

    for (const blip of s.radarBlips) {
      const [color, base] = BLIPS[blip.type] || BLIPS.loot;
      const objective = blip.type === 'objective';
      const r = objective ? base + 1.5 * Math.sin(performance.now() / 180) : base;
      let [x, y] = project(blip.x - s.playerX, blip.z - s.playerZ);
      const dist = Math.hypot(x, y);
      if (dist > radius - 3) {
        if (blip.type === 'loot') continue;
        x *= (radius - 3) / dist; // hold important contacts on the rim
        y *= (radius - 3) / dist;
        if (objective) drawPointer(Math.atan2(y, x), color);
      }
      ctx.fillStyle = ctx.strokeStyle = color;
      ctx.beginPath();
      if (DIAMONDS.has(blip.type)) {
        for (const [dx, dy] of [[0, -r], [r, 0], [0, r], [-r, 0]]) ctx.lineTo(x + dx, y + dy);
        ctx.closePath();
      } else {
        ctx.arc(x, y, r, 0, Math.PI * 2);
      }
      // The objective is an outline, so that whatever it marks shows inside it.
      if (objective) {
        ctx.lineWidth = 2;
        ctx.stroke();
      } else {
        ctx.fill();
      }
    }

    const [nx, ny] = project(0, -range);
    ctx.fillStyle = '#f59e0b';
    ctx.font = 'bold 10px Menlo, monospace';
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    ctx.fillText('N', nx * 0.9, ny * 0.9);

    ctx.fillStyle = '#fff';
    ctx.beginPath();
    ctx.moveTo(0, -6);
    ctx.lineTo(4, 5);
    ctx.lineTo(0, 2);
    ctx.lineTo(-4, 5);
    ctx.fill();
  }

  // ---- Snapshot rendering ----

  const MODALS = {
    paused: ['SHIFT PAUSED', 'The factory floor is holding.'],
    victory: ['EXTRACTED', 'You made it out of Assembly Plant #9.'],
    gameover: ['SHIFT TERMINATED', 'The machines own the floor now.'],
  };
  const ESCAPE_MODALS = {
    paused: ['PROTOCOL PAUSED', 'The plant can wait. Take your time.'],
    victory: ['PLANT ESCAPED', 'All interlocks released, beacon at 100%. You made it out of Assembly Plant #9.'],
    gameover: ['PROTOCOL FAILED', 'The machines own the floor now.'],
  };
  let mode = 'title';

  function setMode(next, playMode) {
    if (next === mode) return;
    mode = next;
    document.body.dataset.mode = mode;
    // A focused, hidden button must not react to Space or Enter.
    if (document.activeElement) document.activeElement.blur();
    if (MODALS[mode]) {
      const [title, body] = (playMode === 'escape' ? ESCAPE_MODALS : MODALS)[mode];
      text('modal-title', title);
      text('modal-text', body);
      text('stat-shift-label', playMode === 'escape' ? 'STAGE REACHED' : 'SHIFT REACHED');
      $('resume').hidden = mode !== 'paused';
      $('restart').classList.toggle('primary', mode !== 'paused');
    }
  }

  function updatePhase({ shift, mission, zoneName, sirenActiveTimer }) {
    const wave = shift.phase === 'wave';
    toggle('phase', 'wave', wave);
    toggle('phase', 'calm', mission && !wave);
    text('zone', zoneName);
    if (mission) {
      const bots = shift.enemiesRemaining + shift.enemiesToSpawn;
      const siren = sirenActiveTimer > 0 ? ` \u00b7 SIREN ${Math.ceil(sirenActiveTimer)}s` : '';
      text('shift-label', `STAGE ${mission.stage}/${mission.totalStages}`);
      // Only the extraction runs against a clock.
      text('phase-clock', wave ? 'FULL IN' : '');
      text('phase-timer', wave ? clock(shift.phaseTimer) : '');
      const state = wave ? 'EXTRACTION' : bots ? 'PATROLS' : mission.freeExplore ? 'EXPLORATION' : 'ALL CLEAR';
      text('phase-label', (mission.freeExplore ? `${state} \u00b7 SAFE` : bots ? `${state} \u00b7 ${bots} BOTS` : state) + siren);
      return;
    }
    text('shift-label', `SHIFT ${shift.shiftNumber}/${shift.maxShifts}`);
    // The same clock counts down to a lockdown and up during one.
    text('phase-clock', wave ? 'ELAPSED' : 'PREP');
    text('phase-timer', clock(shift.phaseTimer));
    const hostiles = shift.enemiesRemaining + shift.enemiesToSpawn;
    const siren = sirenActiveTimer > 0 ? ` \u2022 SIREN ${Math.ceil(sirenActiveTimer)}s` : '';
    text('phase-label', (wave ? `LOCKDOWN \u2022 ${hostiles} BOTS` : 'LOCKDOWN INCOMING') + siren);
  }

  function updateMission({ mission, playerX, playerZ }) {
    hide('mission', !mission);
    if (!mission) return;
    text('mission-title', mission.title);
    text('mission-progress', mission.progress);
    text('mission-objective', mission.objective);
    text('mission-hint', mission.hint);
    const at = mission.waypoint;
    text('mission-distance', at ? `${Math.round(Math.hypot(at[0] - playerX, at[2] - playerZ))}m` : '');
  }

  function updatePower({ power, shift }) {
    text('beacon-value', `${shift.beaconCharge.toFixed(1)}%`);
    fill('beacon-fill', shift.beaconCharge / 100);
    const overload = power.consumedKw > power.generatedKw;
    const [state, cls] = power.breakerTripped
      ? ['BREAKER TRIPPED', 'danger']
      : !power.gridOnline
        ? ['GRID OFFLINE', 'danger']
        : overload
          ? ['GRID OVERLOAD', 'warn']
          : ['GRID ONLINE', ''];
    text('grid-state', state);
    text('grid-kw', `${power.consumedKw} / ${power.generatedKw} kW`);
    variant('grid-pill', cls, ['warn', 'danger']);
  }

  function updateHazards(hazards) {
    for (const i of [0, 1]) {
      const h = hazards[i];
      hide(`hazard-${i}`, !h);
      if (!h) continue;
      text(`hazard-${i}-label`, h.label);
      text(`hazard-${i}-time`, `${Math.ceil(h.seconds)}s`);
      variant(`hazard-${i}`, h.type, ['warn', 'danger', 'good']);
    }
  }

  function updateScanner(t) {
    toggle('scanner', 'on', t);
    text('prompt-main', t ? prompt(t.prompt) : '');
    text('prompt-alt', prompt((t && t.secondaryPrompt) || ''));
    if (!t) return;
    text('scan-entity', `#${t.entityId}`);
    text('scan-label', t.label);
    text('scan-id', t.simreadyId);
    text('scan-material', t.material);
    text('scan-mass', `${t.massKg.toFixed(t.massKg < 10 ? 2 : 1)} kg`);
    text('scan-dims', `${t.dimensions.map((d) => d.toFixed(2)).join(' \u00d7 ')} m`);
    const hasHp = t.hp != null && t.maxHp > 0;
    hide('scan-hp', !hasHp);
    if (hasHp) {
      text('scan-hp-value', `${t.hp} / ${t.maxHp}`);
      fill('scan-hp-fill', t.hp / t.maxHp);
      toggle('scan-hp', 'low', t.hp / t.maxHp < 0.35);
    }
  }

  function updateStats({ stats, shift, isNewHighScore }) {
    text('score', points(stats.score));
    text('final-score', points(stats.score));
    hide('high-score', !isNewHighScore);
    text('stat-shift', `${shift.shiftNumber} / ${shift.maxShifts}`);
    text('stat-time', clock(stats.timeSurvivedSec));
    text('stat-bots', stats.botsDestroyed);
    text('stat-built', stats.structuresBuilt);
    text('stat-salvaged', stats.itemsSalvaged);
  }

  // `cursorCaptured` is false when the host could not lock the cursor and left it visible.
  window.__HUD_UPDATE__ = (s, cursorCaptured = true) => {
    setMode(s.mode, s.playMode);
    updatePlayMode(s.playMode);
    updateSettings(s);
    if (changed('cursor', cursorCaptured)) document.body.classList.toggle('cursor-free', !cursorCaptured);
    const backend = s.backend.split('\u00b7')[0].trim().toUpperCase(); // drop the GPU name
    text('perf', `${s.fps || '--'} FPS \u2022 ${backend.includes('WEBGPU') ? backend : `WEBGPU ${backend}`}`);
    text('mute', s.muted ? '[M] MUTED' : '[M] SOUND ON');
    toggle('mute', 'off', s.muted);
    toggle('flash', 'damage', s.damageFlash);
    toggle('flash', 'heal', s.healFlash && !s.damageFlash);
    updateController(s);
    updateScores(s.topScores);
    text('restart', mode === 'paused' ? 'RESTART' : prompt('[ENTER] RESTART'));
    if (mode === 'title') return;

    updatePhase(s);
    updateMission(s);
    updatePower(s);
    updateHazards(s.hazards);
    updateScanner(s.scanned);
    updateStats(s);

    toggle('toast', 'on', s.toast);
    if (s.toast) {
      text('toast', s.toast.text);
      variant('toast', s.toast.kind, ['warn', 'good', 'danger']);
    }

    meter('hp', s.hp, s.maxHp, 0.3);
    meter('stamina', s.stamina, s.maxStamina, 0.15);
    meter('fuel', s.power.fuel, s.power.maxFuel);
    meter('light', s.flashlightBattery, 100, 0.15);
    text('m-light-label', s.flashlightJammed ? 'EMP JAM' : s.flashlightOn ? prompt('LIGHT [F]') : 'LIGHT OFF');
    toggle('m-light', 'jammed', s.flashlightJammed);
    toggle('m-light', 'off', !s.flashlightOn);
    for (const [key, label] of COUNTERS) {
      text(`c-${key}`, s.resources[key]);
      text(`c-${key}-label`, prompt(label));
    }

    for (const { slot, scrap, circuits } of SLOTS) {
      toggle(`slot-${slot}`, 'active', slot === s.activeSlot);
      toggle(`slot-${slot}`, 'poor', s.resources.scrap < scrap || s.resources.circuits < circuits);
    }
    drawRadar(s);
  };

  // ---- UI actions ----

  document.addEventListener('click', (e) => {
    const button = e.target.closest('button');
    if (!button) return;
    if (button.dataset.slot) post({ type: 'slot', slot: Number(button.dataset.slot) });
    else if (button.dataset.setting) changeSettings({ [button.dataset.setting]: !settings[button.dataset.setting] });
    else if (button.dataset.playmode) {
      post({ type: 'playmode', mode: button.dataset.playmode });
      button.blur(); // so that Enter starts the run
    } else post({ type: button.dataset.action });
  });

  // ---- Input bridge: WKWebView may own focus, so the host needs its events ----

  window.addEventListener('keydown', (e) => {
    if (e.metaKey && !e.code.startsWith('Meta')) return; // leave system shortcuts alone
    if (mode === 'playing') e.preventDefault(); // also stops WebKit re-sending the key to the host view
    // Outside play only the menu keys matter; Enter on a focused button already clicks it.
    const menuKey = e.code === 'Escape' || e.code === 'KeyM' || (e.code === 'Enter' && !e.target.closest('button'));
    if (!e.repeat && (mode === 'playing' || menuKey)) {
      e.preventDefault();
      post({ type: 'keydown', code: e.code });
    }
  });
  // Releases are always sent so a key can never stick across a mode change.
  window.addEventListener('keyup', (e) => post({ type: 'keyup', code: e.code }));

  window.addEventListener('mousedown', (e) => {
    if (mode !== 'playing' || e.target.closest('button')) return;
    e.preventDefault();
    post({ type: 'mousedown', button: e.button });
  });
  window.addEventListener('mouseup', (e) => post({ type: 'mouseup', button: e.button }));
  window.addEventListener(
    'wheel',
    (e) => {
      e.preventDefault();
      if (mode === 'playing') post({ type: 'wheel', deltaY: e.deltaY });
    },
    { passive: false },
  );
  window.addEventListener('contextmenu', (e) => e.preventDefault());

  loadScores();
  loadSettings();
  post({ type: 'ready' });
})();
