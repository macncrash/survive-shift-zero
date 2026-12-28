//! Procedural audio: every sound is synthesized, there are no samples on disk.
//!
//! `AudioEngine` owns a cpal output stream whose callback mixes a pool of short parametric
//! voices over a continuous generator hum. Without an audio device it is a silent no-op.

use crate::types::SoundEvent;
use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::f32::consts::{FRAC_PI_4, PI, TAU};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const MAX_VOICES: usize = 48;
const MASTER_GAIN: f32 = 0.7;
/// Samples between filter coefficient updates.
const CONTROL_PERIOD: u32 = 16;

pub struct AudioEngine {
    synth: Arc<Mutex<Synth>>,
    /// Keeps the output running; `None` when silent.
    stream: Option<cpal::Stream>,
}

impl AudioEngine {
    pub fn new(enabled: bool) -> Self {
        let synth = Arc::new(Mutex::new(Synth::new(48_000.0)));
        let stream = if enabled {
            open_stream(&synth)
                .inspect_err(|e| log::warn!("audio disabled: {e:#}"))
                .ok()
        } else {
            None
        };
        AudioEngine { synth, stream }
    }

    pub fn play(&self, ev: SoundEvent) {
        if self.stream.is_some() {
            self.synth().play(ev);
        }
    }

    /// Match the generator hum to the state of the power grid.
    pub fn set_ambient(&self, grid_online: bool, efficiency: f32) {
        let mut synth = self.synth();
        synth.hum.target_level = if grid_online { 1.0 } else { 0.0 };
        synth.hum.target_strain = 1.0 - efficiency.clamp(0.0, 1.0);
    }

    /// Flip mute and return the new state.
    pub fn toggle_mute(&self) -> bool {
        let mut synth = self.synth();
        synth.muted = !synth.muted;
        synth.muted
    }

    pub fn is_muted(&self) -> bool {
        self.synth().muted
    }

    fn synth(&self) -> MutexGuard<'_, Synth> {
        lock(&self.synth)
    }
}

/// Offline stereo 48 kHz procedural synthesizer for demo video rendering.
pub struct OfflineAudio {
    synth: Synth,
    samples: Vec<i16>,
}

impl OfflineAudio {
    pub fn new() -> Self {
        Self {
            synth: Synth::new(48_000.0),
            samples: Vec::new(),
        }
    }

    pub fn play(&mut self, ev: SoundEvent) {
        self.synth.play(ev);
    }

    pub fn set_ambient(&mut self, grid_online: bool, efficiency: f32) {
        self.synth.hum.target_level = if grid_online { 1.0 } else { 0.0 };
        self.synth.hum.target_strain = 1.0 - efficiency.clamp(0.0, 1.0);
    }

    pub fn render_frames(&mut self, sample_frames: usize) {
        self.samples.reserve(sample_frames * 2);
        for _ in 0..sample_frames {
            let [l, r] = self.synth.next_frame();
            self.samples.push((l.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
            self.samples.push((r.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
        }
    }

    pub fn write_wav(&self, path: &std::path::Path) -> Result<()> {
        let data_bytes = (self.samples.len() * 2) as u32;
        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes()); // PCM
        buf.extend_from_slice(&1u16.to_le_bytes()); // format = PCM
        buf.extend_from_slice(&2u16.to_le_bytes()); // stereo
        buf.extend_from_slice(&48_000u32.to_le_bytes());
        buf.extend_from_slice(&(48_000u32 * 4).to_le_bytes()); // byte rate
        buf.extend_from_slice(&4u16.to_le_bytes()); // block align
        buf.extend_from_slice(&16u16.to_le_bytes()); // bits/sample
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        for &s in &self.samples {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(path, buf).with_context(|| format!("writing {}", path.display()))
    }
}

/// The synth has no invariants a panic could break, so a poisoned lock is still usable.
fn lock(synth: &Mutex<Synth>) -> MutexGuard<'_, Synth> {
    synth.lock().unwrap_or_else(PoisonError::into_inner)
}

fn open_stream(synth: &Arc<Mutex<Synth>>) -> Result<cpal::Stream> {
    let device = cpal::default_host()
        .default_output_device()
        .context("no audio output device")?;
    let config: cpal::StreamConfig = device.default_output_config()?.into();
    lock(synth).sample_rate = config.sample_rate.0 as f32;

    let channels = usize::from(config.channels);
    let synth = Arc::clone(synth);
    let stream = device.build_output_stream(
        &config,
        move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
            let mut synth = lock(&synth);
            for frame in out.chunks_mut(channels) {
                let [l, r] = synth.next_frame();
                match frame {
                    [mono] => *mono = 0.5 * (l + r),
                    [left, right, rest @ ..] => {
                        (*left, *right) = (l, r);
                        rest.fill(0.0);
                    }
                    [] => {}
                }
            }
        },
        |e| log::warn!("audio stream error: {e}"),
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

// ---- Synthesis ---------------------------------------------------------------------------

struct Rng(u32);

impl Rng {
    /// Uniform in -1..1 (xorshift).
    fn bipolar(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

#[derive(Clone, Copy)]
enum Wave {
    Sine,
    Saw,
    Square,
    Noise,
    /// Two-operator FM; inharmonic ratios ring like struck metal.
    Fm {
        ratio: f32,
        index: f32,
    },
}

#[derive(Clone, Copy)]
enum Filter {
    Open,
    Low,
    Band,
}

/// A one-shot sound layer. Pitch and cutoff glide exponentially from `.0` to `.1`.
#[derive(Clone, Copy)]
struct Patch {
    wave: Wave,
    pitch: (f32, f32),
    filter: Filter,
    cutoff: (f32, f32),
    delay: f32,
    attack: f32,
    duration: f32,
    /// Exponential decay rate per second.
    decay: f32,
    gain: f32,
}

const PATCH: Patch = Patch {
    wave: Wave::Sine,
    pitch: (440.0, 440.0),
    filter: Filter::Open,
    cutoff: (1000.0, 1000.0),
    delay: 0.0,
    attack: 0.002,
    duration: 0.2,
    decay: 12.0,
    gain: 0.3,
};

fn tone(wave: Wave, pitch: (f32, f32), duration: f32, decay: f32, gain: f32) -> Patch {
    Patch {
        wave,
        pitch,
        duration,
        decay,
        gain,
        ..PATCH
    }
}

fn noise(filter: Filter, cutoff: (f32, f32), duration: f32, decay: f32, gain: f32) -> Patch {
    Patch {
        wave: Wave::Noise,
        filter,
        cutoff,
        duration,
        decay,
        gain,
        ..PATCH
    }
}

/// Sound design: the layers that make up each event.
fn patches(ev: SoundEvent) -> Vec<Patch> {
    use Filter::{Band, Low};
    use Wave::{Fm, Saw, Sine, Square};
    match ev {
        SoundEvent::Footstep { sprinting } => {
            let g = if sprinting { 1.4 } else { 1.0 };
            vec![
                noise(Low, (700.0, 180.0), 0.09, 45.0, 0.22 * g),
                tone(Sine, (95.0, 55.0), 0.09, 35.0, 0.20 * g),
                noise(Band, (2600.0, 1800.0), 0.03, 90.0, 0.05 * g),
            ]
        }
        SoundEvent::Swing => vec![Patch {
            attack: 0.07,
            ..noise(Band, (350.0, 1500.0), 0.24, 9.0, 0.38)
        }],
        SoundEvent::MetalHit { heavy } => {
            let (f, g, len) = if heavy {
                (190.0, 0.42, 0.7)
            } else {
                (430.0, 0.24, 0.35)
            };
            vec![
                tone(
                    Fm {
                        ratio: 2.76,
                        index: 3.5,
                    },
                    (f, f * 0.98),
                    len,
                    5.0 / len,
                    g,
                ),
                tone(
                    Fm {
                        ratio: 1.41,
                        index: 1.8,
                    },
                    (f * 3.1, f * 3.1),
                    len * 0.6,
                    9.0 / len,
                    g * 0.4,
                ),
                noise(Band, (3200.0, 1200.0), 0.05, 60.0, g),
                tone(Sine, (f * 0.6, f * 0.3), 0.12, 25.0, g),
            ]
        }
        SoundEvent::DrillPulse => vec![
            Patch {
                filter: Low,
                cutoff: (2400.0, 1700.0),
                attack: 0.02,
                ..tone(Saw, (118.0, 132.0), 0.2, 4.0, 0.16)
            },
            Patch {
                attack: 0.02,
                ..tone(
                    Fm {
                        ratio: 7.1,
                        index: 1.2,
                    },
                    (236.0, 262.0),
                    0.2,
                    4.0,
                    0.06,
                )
            },
            Patch {
                attack: 0.02,
                ..noise(Band, (2900.0, 3300.0), 0.18, 6.0, 0.07)
            },
        ],
        SoundEvent::TurretZap => vec![
            Patch {
                filter: Low,
                cutoff: (6000.0, 900.0),
                ..tone(Saw, (1900.0, 140.0), 0.2, 14.0, 0.22)
            },
            tone(
                Fm {
                    ratio: 0.51,
                    index: 6.0,
                },
                (900.0, 210.0),
                0.26,
                13.0,
                0.16,
            ),
            noise(Band, (5200.0, 2400.0), 0.16, 20.0, 0.2),
        ],
        SoundEvent::Build => vec![
            tone(
                Fm {
                    ratio: 2.4,
                    index: 2.2,
                },
                (260.0, 255.0),
                0.3,
                13.0,
                0.26,
            ),
            Patch {
                delay: 0.11,
                ..tone(
                    Fm {
                        ratio: 2.4,
                        index: 2.2,
                    },
                    (390.0, 385.0),
                    0.35,
                    11.0,
                    0.24,
                )
            },
            Patch {
                delay: 0.02,
                attack: 0.03,
                ..noise(Band, (900.0, 3600.0), 0.24, 11.0, 0.14)
            },
        ],
        SoundEvent::Pickup => [(660.0, 0.0), (990.0, 0.07), (1320.0, 0.14)]
            .map(|(f, delay)| Patch {
                delay,
                ..tone(Sine, (f, f), 0.18, 18.0, 0.15)
            })
            .to_vec(),
        SoundEvent::Explosion => vec![
            Patch {
                attack: 0.004,
                ..noise(Low, (3200.0, 90.0), 1.6, 3.2, 0.85)
            },
            tone(Sine, (110.0, 26.0), 1.1, 3.6, 0.8),
            Patch {
                delay: 0.08,
                attack: 0.05,
                ..noise(Band, (700.0, 160.0), 1.5, 3.0, 0.4)
            },
        ],
        SoundEvent::BotDestroy => vec![
            Patch {
                filter: Low,
                cutoff: (3000.0, 300.0),
                ..tone(Square, (620.0, 48.0), 0.55, 5.5, 0.18)
            },
            tone(
                Fm {
                    ratio: 3.3,
                    index: 5.0,
                },
                (240.0, 70.0),
                0.6,
                6.0,
                0.26,
            ),
            noise(Low, (4200.0, 250.0), 0.45, 8.0, 0.36),
        ],
        SoundEvent::Alarm => (0..4)
            .map(|i| {
                let f = if i % 2 == 0 { 520.0 } else { 390.0 };
                let delay = i as f32 * 0.36;
                Patch {
                    delay,
                    attack: 0.02,
                    filter: Low,
                    cutoff: (1700.0, 1400.0),
                    ..tone(Saw, (f, f), 0.34, 1.0, 0.17)
                }
            })
            .collect(),
        SoundEvent::PlayerHurt => vec![
            tone(Sine, (170.0, 62.0), 0.28, 11.0, 0.5),
            Patch {
                filter: Low,
                cutoff: (900.0, 350.0),
                ..tone(Saw, (145.0, 88.0), 0.26, 10.0, 0.2)
            },
            noise(Low, (1300.0, 300.0), 0.12, 28.0, 0.3),
        ],
        SoundEvent::CryoBlast => vec![
            Patch {
                attack: 0.03,
                ..noise(Band, (6500.0, 2100.0), 1.2, 3.0, 0.42)
            },
            Patch {
                attack: 0.02,
                ..noise(Low, (1500.0, 260.0), 0.7, 5.0, 0.28)
            },
        ],
        SoundEvent::Click => vec![
            tone(Square, (1500.0, 900.0), 0.025, 110.0, 0.09),
            noise(Band, (3600.0, 3600.0), 0.02, 150.0, 0.12),
        ],
        SoundEvent::EmpPulse => vec![
            Patch {
                attack: 0.03,
                ..tone(Fm { ratio: 1.5, index: 7.0 }, (1250.0, 160.0), 0.45, 6.0, 0.2)
            },
            tone(Sine, (72.0, 44.0), 0.4, 7.0, 0.3),
        ],
        SoundEvent::ArcWeld => vec![
            Patch {
                filter: Band,
                cutoff: (3400.0, 2600.0),
                attack: 0.01,
                ..tone(Square, (120.0, 116.0), 0.42, 3.0, 0.22)
            },
            Patch {
                attack: 0.01,
                ..noise(Band, (6800.0, 4800.0), 0.42, 4.0, 0.2)
            },
        ],
        SoundEvent::PipeBurst => vec![
            tone(Fm { ratio: 2.76, index: 4.0 }, (150.0, 95.0), 0.8, 5.0, 0.4),
            Patch {
                delay: 0.05,
                attack: 0.05,
                ..noise(Band, (4800.0, 1500.0), 1.6, 1.8, 0.4)
            },
        ],
        SoundEvent::Chime => [(523.3, 0.0), (659.3, 0.11), (784.0, 0.22), (1046.5, 0.33)]
            .into_iter()
            .map(|(f, delay)| Patch {
                delay,
                attack: 0.006,
                ..tone(Sine, (f, f), 0.6, 5.5, 0.2)
            })
            .collect(),
        SoundEvent::GridSurge => vec![
            Patch {
                filter: Low,
                cutoff: (500.0, 3800.0),
                attack: 0.25,
                ..tone(Saw, (58.0, 232.0), 1.1, 0.8, 0.26)
            },
            Patch {
                delay: 0.9,
                ..noise(Band, (5200.0, 1800.0), 0.35, 9.0, 0.35)
            },
        ],
    }
}

struct Voice {
    patch: Patch,
    /// Seconds since onset; negative while delayed.
    t: f32,
    /// Carrier and modulator phases in cycles.
    phase: f32,
    mod_phase: f32,
    pan: [f32; 2],
    /// State-variable filter integrators and cutoff coefficient.
    svf: [f32; 2],
    g: f32,
    tick: u32,
}

impl Voice {
    fn new(patch: Patch, pan: f32) -> Self {
        let (right, left) = ((pan + 1.0) * FRAC_PI_4).sin_cos();
        Voice {
            t: -patch.delay,
            patch,
            phase: 0.0,
            mod_phase: 0.0,
            pan: [left, right],
            svf: [0.0; 2],
            g: 0.0,
            tick: 0,
        }
    }

    fn remaining(&self) -> f32 {
        self.patch.duration - self.t
    }

    fn next(&mut self, sample_rate: f32, rng: &mut Rng) -> f32 {
        let dt = 1.0 / sample_rate;
        let t = self.t;
        self.t += dt;
        if t < 0.0 {
            return 0.0;
        }
        let p = &self.patch;
        let progress = (t / p.duration).min(1.0);
        let glide = |(from, to): (f32, f32)| from * (to / from).powf(progress);

        let freq = glide(p.pitch);
        self.phase = (self.phase + freq * dt).fract();
        let raw = match p.wave {
            Wave::Sine => (self.phase * TAU).sin(),
            Wave::Saw => 2.0 * self.phase - 1.0,
            Wave::Square => (0.5 - self.phase).signum(),
            Wave::Noise => rng.bipolar(),
            Wave::Fm { ratio, index } => {
                self.mod_phase = (self.mod_phase + freq * ratio * dt).fract();
                // Brightness fades with the strike.
                let depth = index * (1.0 - progress);
                (self.phase * TAU + depth * (self.mod_phase * TAU).sin()).sin()
            }
        };

        if self.tick % CONTROL_PERIOD == 0 {
            let cutoff = glide(p.cutoff).min(sample_rate * 0.45);
            self.g = (PI * cutoff * dt).tan();
        }
        self.tick = self.tick.wrapping_add(1);

        // Fade the last few milliseconds so voices never end on a step.
        let release = ((p.duration - t) / 0.006).clamp(0.0, 1.0);
        let envelope = (t / p.attack).min(1.0) * (-p.decay * t).exp() * release;
        let gain = envelope * p.gain;
        self.filtered(p.filter, raw) * gain
    }

    /// Topology-preserving state-variable filter, stable across the audible range.
    fn filtered(&mut self, filter: Filter, x: f32) -> f32 {
        const DAMPING: f32 = 1.1;
        if matches!(filter, Filter::Open) {
            return x;
        }
        let g = self.g;
        let high = (x - (DAMPING + g) * self.svf[0] - self.svf[1]) / (1.0 + g * (g + DAMPING));
        let band = g * high + self.svf[0];
        let low = g * band + self.svf[1];
        self.svf = [g * high + band, g * band + low];
        if matches!(filter, Filter::Band) {
            band
        } else {
            low
        }
    }
}

/// Continuous generator drone, with a faint ventilation bed that survives a blackout.
#[derive(Default)]
struct Hum {
    target_level: f32,
    target_strain: f32,
    level: f32,
    /// 0 at full supply, 1 when starved: pitch sags and the note starts to labour.
    strain: f32,
    phase: f32,
    wobble: f32,
    air: [f32; 2],
}

impl Hum {
    fn next(&mut self, sample_rate: f32, rng: &mut Rng) -> [f32; 2] {
        let dt = 1.0 / sample_rate;
        let ease = 2.5 * dt;
        self.level += (self.target_level - self.level) * ease;
        self.strain += (self.target_strain - self.strain) * ease;

        // The phase spans two cycles of the fundamental so the half-harmonic stays continuous.
        let freq = 58.0 * (0.72 + 0.28 * self.level) * (1.0 - 0.18 * self.strain);
        self.phase = (self.phase + freq * 0.5 * dt).fract();
        self.wobble = (self.wobble + (5.5 - 2.5 * self.strain) * dt).fract();
        let harmonic = |n: f32| (self.phase * 2.0 * n * TAU).sin();
        let body = harmonic(1.0) + 0.5 * harmonic(2.0) + 0.22 * harmonic(3.0) + 0.3 * harmonic(0.5);
        let throb = 1.0 - (0.06 + 0.45 * self.strain) * (0.5 + 0.5 * (self.wobble * TAU).sin());
        let drone = body * throb * self.level * 0.035;

        for a in &mut self.air {
            *a += (rng.bipolar() - *a) * (TAU * 320.0 * dt).min(1.0);
        }
        self.air.map(|a| drone + a * 0.05)
    }
}

struct Synth {
    sample_rate: f32,
    rng: Rng,
    voices: Vec<Voice>,
    hum: Hum,
    muted: bool,
    /// Smoothed so that muting does not click.
    master: f32,
}

impl Synth {
    fn new(sample_rate: f32) -> Self {
        Synth {
            sample_rate,
            rng: Rng(0x9E37_79B9),
            voices: Vec::with_capacity(MAX_VOICES),
            hum: Hum::default(),
            muted: false,
            master: 0.0,
        }
    }

    fn play(&mut self, ev: SoundEvent) {
        if self.muted {
            return;
        }
        // Small per-hit variation keeps repeated sounds from feeling mechanical.
        let detune = 1.0 + 0.05 * self.rng.bipolar();
        let pan = 0.3 * self.rng.bipolar();
        for mut patch in patches(ev) {
            patch.pitch = (patch.pitch.0 * detune, patch.pitch.1 * detune);
            if self.voices.len() >= MAX_VOICES {
                let ending = (0..self.voices.len()).min_by(|&a, &b| {
                    self.voices[a]
                        .remaining()
                        .total_cmp(&self.voices[b].remaining())
                });
                if let Some(i) = ending {
                    self.voices.swap_remove(i);
                }
            }
            self.voices.push(Voice::new(patch, pan));
        }
    }

    fn next_frame(&mut self) -> [f32; 2] {
        let rate = self.sample_rate;
        let target = if self.muted { 0.0 } else { MASTER_GAIN };
        self.master += (target - self.master) * (60.0 / rate);

        let [mut l, mut r] = self.hum.next(rate, &mut self.rng);
        for v in &mut self.voices {
            let s = v.next(rate, &mut self.rng);
            l += s * v.pan[0];
            r += s * v.pan[1];
        }
        self.voices.retain(|v| v.remaining() > 0.0);
        // Soft clip limiter.
        [l, r].map(|s| (s * self.master).tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;
    const EVENTS: [SoundEvent; 20] = [
        SoundEvent::Footstep { sprinting: false },
        SoundEvent::Footstep { sprinting: true },
        SoundEvent::Swing,
        SoundEvent::MetalHit { heavy: false },
        SoundEvent::MetalHit { heavy: true },
        SoundEvent::DrillPulse,
        SoundEvent::TurretZap,
        SoundEvent::Build,
        SoundEvent::Pickup,
        SoundEvent::Explosion,
        SoundEvent::BotDestroy,
        SoundEvent::Alarm,
        SoundEvent::PlayerHurt,
        SoundEvent::CryoBlast,
        SoundEvent::Click,
        SoundEvent::EmpPulse,
        SoundEvent::ArcWeld,
        SoundEvent::PipeBurst,
        SoundEvent::GridSurge,
        SoundEvent::Chime,
    ];

    fn peak(synth: &mut Synth, seconds: f32) -> f32 {
        (0..(seconds * RATE) as usize)
            .flat_map(|_| synth.next_frame())
            .inspect(|s| assert!(s.is_finite() && s.abs() <= 1.0))
            .fold(0.0, |m, s| m.max(s.abs()))
    }

    #[test]
    fn every_event_is_audible_and_ends() {
        for ev in EVENTS {
            let mut synth = Synth::new(RATE);
            let bed = peak(&mut synth, 0.3);
            synth.play(ev);
            let loud = peak(&mut synth, 2.0);
            assert!(loud > bed * 1.5, "{ev:?} is inaudible: {loud} over {bed}");
            assert!(synth.voices.is_empty(), "{ev:?} never ends");
        }
    }

    #[test]
    fn browser_audio_knows_every_event() {
        let script = include_str!("../web/web_audio.js");
        for ev in EVENTS {
            let json = serde_json::to_value(ev).unwrap();
            let name = json["type"].as_str().unwrap();
            assert!(script.contains(&format!("\n  {name}: (")), "web_audio.js lacks {name}");
        }
    }

    #[test]
    fn voice_pool_is_bounded() {
        let mut synth = Synth::new(RATE);
        for _ in 0..100 {
            synth.play(SoundEvent::Explosion);
        }
        assert_eq!(synth.voices.len(), MAX_VOICES);
        peak(&mut synth, 0.2);
    }

    #[test]
    fn hum_follows_the_grid_and_mute_silences_it() {
        let mut synth = Synth::new(RATE);
        peak(&mut synth, 1.0);
        let blackout = peak(&mut synth, 0.5);
        synth.hum.target_level = 1.0;
        peak(&mut synth, 2.0);
        assert!(peak(&mut synth, 0.5) > blackout * 1.5);
        synth.muted = true;
        peak(&mut synth, 0.5);
        assert!(peak(&mut synth, 0.1) < 1e-4);
    }

    #[test]
    fn disabled_engine_is_silent_but_tracks_mute() {
        let engine = AudioEngine::new(false);
        engine.play(SoundEvent::Click);
        assert!(engine.synth().voices.is_empty());
        assert!(engine.toggle_mute() && engine.is_muted());
        assert!(!engine.toggle_mute());
    }
}
