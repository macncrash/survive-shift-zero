// Procedural audio for the browser build: the sound design and synthesis of src/audio.rs.
//
// One-shot sounds are rendered into buffers once, then played with a little random detune and
// pan. The generator hum runs continuously on WebAudio nodes.

const MASTER_GAIN = 0.7;
const MAX_SOUNDS = 24;
const RATE = 48000;
const CONTROL_PERIOD = 16; // samples between filter coefficient updates
const TAU = Math.PI * 2;

// ---- Sound design: keep in step with `patches` in src/audio.rs ----

const patch = (props) => ({
  wave: 'sine', pitch: [440, 440], filter: 'open', cutoff: [1000, 1000],
  delay: 0, attack: 0.002, duration: 0.2, decay: 12, gain: 0.3, ...props,
});
const tone = (wave, pitch, duration, decay, gain, more) => patch({ wave, pitch, duration, decay, gain, ...more });
const fm = (ratio, index, ...rest) => ({ ...tone('fm', ...rest), ratio, index });
const noise = (filter, cutoff, duration, decay, gain, more) =>
  patch({ wave: 'noise', filter, cutoff, duration, decay, gain, ...more });

const SOUNDS = {
  footstep: ({ sprinting }) => {
    const g = sprinting ? 1.4 : 1;
    return [
      noise('low', [700, 180], 0.09, 45, 0.22 * g),
      tone('sine', [95, 55], 0.09, 35, 0.2 * g),
      noise('band', [2600, 1800], 0.03, 90, 0.05 * g),
    ];
  },
  swing: () => [noise('band', [350, 1500], 0.24, 9, 0.38, { attack: 0.07 })],
  metal_hit: ({ heavy }) => {
    const [f, g, len] = heavy ? [190, 0.42, 0.7] : [430, 0.24, 0.35];
    return [
      fm(2.76, 3.5, [f, f * 0.98], len, 5 / len, g),
      fm(1.41, 1.8, [f * 3.1, f * 3.1], len * 0.6, 9 / len, g * 0.4),
      noise('band', [3200, 1200], 0.05, 60, g),
      tone('sine', [f * 0.6, f * 0.3], 0.12, 25, g),
    ];
  },
  drill_pulse: () => [
    tone('saw', [118, 132], 0.2, 4, 0.16, { filter: 'low', cutoff: [2400, 1700], attack: 0.02 }),
    fm(7.1, 1.2, [236, 262], 0.2, 4, 0.06, { attack: 0.02 }),
    noise('band', [2900, 3300], 0.18, 6, 0.07, { attack: 0.02 }),
  ],
  turret_zap: () => [
    tone('saw', [1900, 140], 0.2, 14, 0.22, { filter: 'low', cutoff: [6000, 900] }),
    fm(0.51, 6, [900, 210], 0.26, 13, 0.16),
    noise('band', [5200, 2400], 0.16, 20, 0.2),
  ],
  build: () => [
    fm(2.4, 2.2, [260, 255], 0.3, 13, 0.26),
    fm(2.4, 2.2, [390, 385], 0.35, 11, 0.24, { delay: 0.11 }),
    noise('band', [900, 3600], 0.24, 11, 0.14, { delay: 0.02, attack: 0.03 }),
  ],
  pickup: () =>
    [[660, 0], [990, 0.07], [1320, 0.14]].map(([f, delay]) => tone('sine', [f, f], 0.18, 18, 0.15, { delay })),
  explosion: () => [
    noise('low', [3200, 90], 1.6, 3.2, 0.85, { attack: 0.004 }),
    tone('sine', [110, 26], 1.1, 3.6, 0.8),
    noise('band', [700, 160], 1.5, 3, 0.4, { delay: 0.08, attack: 0.05 }),
  ],
  bot_destroy: () => [
    tone('square', [620, 48], 0.55, 5.5, 0.18, { filter: 'low', cutoff: [3000, 300] }),
    fm(3.3, 5, [240, 70], 0.6, 6, 0.26),
    noise('low', [4200, 250], 0.45, 8, 0.36),
  ],
  alarm: () =>
    [520, 390, 520, 390].map((f, i) =>
      tone('saw', [f, f], 0.34, 1, 0.17, { delay: i * 0.36, attack: 0.02, filter: 'low', cutoff: [1700, 1400] })),
  player_hurt: () => [
    tone('sine', [170, 62], 0.28, 11, 0.5),
    tone('saw', [145, 88], 0.26, 10, 0.2, { filter: 'low', cutoff: [900, 350] }),
    noise('low', [1300, 300], 0.12, 28, 0.3),
  ],
  cryo_blast: () => [
    noise('band', [6500, 2100], 1.2, 3, 0.42, { attack: 0.03 }),
    noise('low', [1500, 260], 0.7, 5, 0.28, { attack: 0.02 }),
  ],
  click: () => [
    tone('square', [1500, 900], 0.025, 110, 0.09),
    noise('band', [3600, 3600], 0.02, 150, 0.12),
  ],
  emp_pulse: () => [
    fm(1.5, 7, [1250, 160], 0.45, 6, 0.2, { attack: 0.03 }),
    tone('sine', [72, 44], 0.4, 7, 0.3),
  ],
  arc_weld: () => [
    tone('square', [120, 116], 0.42, 3, 0.22, { filter: 'band', cutoff: [3400, 2600], attack: 0.01 }),
    noise('band', [6800, 4800], 0.42, 4, 0.2, { attack: 0.01 }),
  ],
  pipe_burst: () => [
    fm(2.76, 4, [150, 95], 0.8, 5, 0.4),
    noise('band', [4800, 1500], 1.6, 1.8, 0.4, { delay: 0.05, attack: 0.05 }),
  ],
  chime: () =>
    [523.3, 659.3, 784, 1046.5].map((f, i) => tone('sine', [f, f], 0.6, 5.5, 0.2, { delay: i * 0.11, attack: 0.006 })),
  grid_surge: () => [
    tone('saw', [58, 232], 1.1, 0.8, 0.26, { filter: 'low', cutoff: [500, 3800], attack: 0.25 }),
    noise('band', [5200, 1800], 0.35, 9, 0.35, { delay: 0.9 }),
  ],
};
const VARIANTS = { footstep: [{ sprinting: false }, { sprinting: true }], metal_hit: [{ heavy: false }, { heavy: true }] };
const soundKey = (ev) => ev.type + (ev.sprinting || ev.heavy ? '+' : '');

// ---- Synthesis: `Voice::next` from src/audio.rs ----

function renderPatch(p, out) {
  const dt = 1 / RATE;
  const start = Math.round(p.delay * RATE);
  const count = Math.floor(p.duration * RATE);
  let [phase, mod, low, band, g] = [0, 0, 0, 0, 0];
  for (let i = 0; i < count; i++) {
    const t = i * dt;
    const progress = t / p.duration;
    const freq = p.pitch[0] * (p.pitch[1] / p.pitch[0]) ** progress;
    phase = (phase + freq * dt) % 1;
    let x;
    if (p.wave === 'sine') x = Math.sin(phase * TAU);
    else if (p.wave === 'saw') x = 2 * phase - 1;
    else if (p.wave === 'square') x = phase <= 0.5 ? 1 : -1;
    else if (p.wave === 'noise') x = Math.random() * 2 - 1;
    else {
      mod = (mod + freq * p.ratio * dt) % 1;
      x = Math.sin(phase * TAU + p.index * (1 - progress) * Math.sin(mod * TAU));
    }
    if (p.filter !== 'open') {
      // Topology-preserving state-variable filter.
      if (i % CONTROL_PERIOD === 0) {
        const cutoff = p.cutoff[0] * (p.cutoff[1] / p.cutoff[0]) ** progress;
        g = Math.tan(Math.PI * Math.min(cutoff, RATE * 0.45) * dt);
      }
      const damping = 1.1;
      const high = (x - (damping + g) * band - low) / (1 + g * (g + damping));
      const b = g * high + band;
      const l = g * b + low;
      band = g * high + b;
      low = g * b + l;
      x = p.filter === 'band' ? b : l;
    }
    const release = Math.min((p.duration - t) / 0.006, 1);
    out[start + i] += x * Math.min(t / p.attack, 1) * Math.exp(-p.decay * t) * release * p.gain;
  }
}

function renderSound(patches) {
  const seconds = Math.max(...patches.map((p) => p.delay + p.duration));
  const buffer = new AudioBuffer({ length: Math.ceil(seconds * RATE) + 1, sampleRate: RATE });
  for (const p of patches) renderPatch(p, buffer.getChannelData(0));
  return buffer;
}

/** Seamless stereo loop of the ventilation noise: white noise through a 320 Hz one-pole. */
function renderAir() {
  const buffer = new AudioBuffer({ length: RATE * 4, numberOfChannels: 2, sampleRate: RATE });
  const k = (TAU * 320) / RATE;
  for (const channel of [0, 1]) {
    const data = buffer.getChannelData(channel);
    const white = Float32Array.from(data, () => Math.random() * 2 - 1);
    let a = 0;
    // The first lap only settles the filter, so the end of the loop runs into its start.
    for (let lap = 0; lap < 2; lap++) {
      for (let i = 0; i < white.length; i++) data[i] = a += (white[i] - a) * k;
    }
  }
  return buffer;
}

// ---- Engine ----

export class WebAudio {
  constructor() {
    this.ctx = null;
    this.muted = false;
    this.playing = new Set();
    this.buffers = new Map();
    for (const [type, layers] of Object.entries(SOUNDS)) {
      for (const variant of VARIANTS[type] || [{}]) {
        this.buffers.set(soundKey({ type, ...variant }), renderSound(layers(variant)));
      }
    }
    this.air = renderAir();
  }

  /** Browsers only allow sound after a user gesture, so call this from input handlers. */
  unlock() {
    if (!this.ctx) this.build();
    if (this.ctx.state !== 'running') this.ctx.resume().catch(() => {});
  }

  build() {
    const ctx = (this.ctx = new AudioContext());
    const gain = (value, to) => {
      const node = new GainNode(ctx, { gain: value });
      node.connect(to);
      return node;
    };
    // tanh limiter. A shaper only covers -1..1, so its input is scaled down to fit +-HEADROOM.
    const HEADROOM = 4;
    const curve = Float32Array.from({ length: 4097 }, (_, i) => Math.tanh((i / 2048 - 1) * HEADROOM));
    const limiter = new WaveShaperNode(ctx, { curve });
    limiter.connect(ctx.destination);
    this.master = gain(0, gain(1 / HEADROOM, limiter));

    const air = new AudioBufferSourceNode(ctx, { buffer: this.air, loop: true });
    air.connect(gain(0.05, this.master));
    air.start();

    // The drone's partials are 0.5, 1, 2 and 3 times its pitch: harmonics of half the pitch.
    const imag = new Float32Array([0, 0.3, 1, 0, 0.5, 0, 0.22]);
    const periodicWave = new PeriodicWave(ctx, { imag, disableNormalization: true });
    this.level = gain(0, this.master);
    const throb = gain(1, this.level);
    this.drone = new OscillatorNode(ctx, { type: 'custom', periodicWave, frequency: 29 * 0.72 });
    this.drone.connect(throb);
    this.drone.start();
    this.wobble = new OscillatorNode(ctx, { frequency: 5.5 });
    this.wobbleDepth = gain(0, throb.gain);
    this.wobble.connect(this.wobbleDepth);
    this.wobble.start();
    this.throb = throb;

    this.applied = {};
  }

  /** Glide a parameter to `value`, but only schedule when the target changes. */
  glide(name, param, value, tau) {
    if (this.applied[name] === value) return;
    this.applied[name] = value;
    param.setTargetAtTime(value, this.ctx.currentTime, tau);
  }

  play(ev) {
    const buffer = this.buffers.get(soundKey(ev));
    if (!buffer || this.muted || !this.ctx || this.ctx.state !== 'running') return;
    if (this.playing.size >= MAX_SOUNDS) {
      const [oldest] = this.playing;
      this.playing.delete(oldest);
      oldest.stop();
    }
    // Small per-hit variation keeps repeated sounds from feeling mechanical.
    const vary = (range) => range * (Math.random() * 2 - 1);
    const source = new AudioBufferSourceNode(this.ctx, { buffer, playbackRate: 1 + vary(0.05) });
    const pan = new StereoPannerNode(this.ctx, { pan: vary(0.3) });
    source.connect(pan).connect(this.master);
    source.onended = () => {
      this.playing.delete(source);
      pan.disconnect();
    };
    this.playing.add(source);
    source.start();
  }

  /** Match the generator hum to the state of the power grid. */
  setAmbient(gridOnline, efficiency) {
    if (!this.ctx) return;
    const level = gridOnline ? 1 : 0;
    const strain = 1 - Math.max(0, Math.min(1, efficiency));
    const depth = (0.06 + 0.45 * strain) * 0.5;
    this.glide('level', this.level.gain, level * 0.035, 0.4);
    this.glide('pitch', this.drone.frequency, 29 * (0.72 + 0.28 * level) * (1 - 0.18 * strain), 0.4);
    this.glide('wobble', this.wobble.frequency, 5.5 - 2.5 * strain, 0.4);
    this.glide('depth', this.wobbleDepth.gain, depth, 0.4);
    this.glide('throb', this.throb.gain, 1 - depth, 0.4);
  }

  setMuted(muted) {
    this.muted = muted;
    if (this.ctx) this.glide('master', this.master.gain, muted ? 0 : MASTER_GAIN, 1 / 60);
  }

  /** Silence everything while the page is hidden. */
  setSuspended(suspended) {
    if (this.ctx) (suspended ? this.ctx.suspend() : this.ctx.resume()).catch(() => {});
  }
}
