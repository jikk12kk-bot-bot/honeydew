//! Wavetable (module type [`WAVETABLE`]), Honeydew's own instrument (0.0.38): two wavetable oscillators that morph
//! through a table's frames, a sub oscillator and noise, a state-variable filter, an amp and a mod envelope and an
//! LFO.
//!
//! **Params**, normalized, in this order (the saved one): 0 Enable, then oscillator A's eight ([`A_TABLE`] …
//! [`A_DETUNE`]), oscillator B's eight (A's + [`OSC_B`]), then [`SPREAD`] … [`BEND`]. The laws from `v`:
//! - Table `round(7v)` of [`TABLES`]; Position `v` through its frames (between two frames, a crossfade).
//! - Octave `round(6v) − 3`, Semi `round(24v) − 12`, Fine `±100·(2v − 1)` cents; Level `v²`.
//! - Unison `1 + round(7v)` voices, Detune `50v` cents from the middle one out to the outer ones.
//! - Spread `v`: how far apart the unison voices sit, left to right. Sub `v²` (a sine an octave below A), Noise `v²`.
//! - Filter `round(3v)`: Off, Low pass, Band pass, High pass. Cutoff `20·1000^v` Hz, Resonance Q `0.5·40^v`,
//!   Key track `v` (the cutoff follows the key from C4 by that share), Filter env `±6·(2v − 1)` octaves.
//! - Envelope Attack, Decay and Release `10^(4v − 3)` s (1 ms to 10 s), Sustain `v`.
//! - Env > Pos `2v − 1` and LFO > Pos `2v − 1` move both positions; LFO > Cutoff `±4·(2v − 1)` octaves; LFO > Pitch
//!   `2v` semitones (the mod wheel adds up to 1 more).
//! - LFO shape `round(4v)` of Sine, Triangle, Saw, Square, Random; Rate `0.05·400^v` Hz, or with Sync on Beat
//!   `round(6v)` of [`SYNC_RATES`], locked to the song while it plays.
//! - Velocity `v`: how much the key's velocity sets the loudness. Mode `round(2v)`: Poly, Mono, Legato. Glide `v²`
//!   s. Level `v²·2`. Bend `1 + round(11v)` semitones.
//!
//! **Tables.** Each of the [`FRAMES`] frames of a table is a single cycle drawn on the device at [`TABLE_LEN`]
//! samples, then kept in [`LEVELS`] band-limited copies, each with half the harmonics of the one before, so a high
//! note plays a copy with nothing above the Nyquist frequency (no aliasing). All tables are built once, on the app
//! thread; nothing allocates while it plays.

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::OnceLock;

use crate::ProcessContext;
use crate::instrument::Instrument;

/// The module type: Honeydew's own id, which a song file keeps apart from FL Studio Mobile's modules.
pub const WAVETABLE: u16 = 1014;

pub const A_TABLE: usize = 1;
pub const A_POS: usize = 2;
pub const A_OCT: usize = 3;
pub const A_SEMI: usize = 4;
pub const A_FINE: usize = 5;
pub const A_LEVEL: usize = 6;
pub const A_UNISON: usize = 7;
pub const A_DETUNE: usize = 8;
/// Oscillator B's params are A's plus this.
pub const OSC_B: usize = 8;
pub const SPREAD: usize = 17;
pub const SUB: usize = 18;
pub const NOISE: usize = 19;
pub const FILTER: usize = 20;
pub const CUTOFF: usize = 21;
pub const RESONANCE: usize = 22;
pub const KEY_TRACK: usize = 23;
pub const FILTER_ENV: usize = 24;
/// Amp envelope Attack, Decay, Sustain, Release.
pub const AMP_ENV: usize = 25;
/// Mod envelope Attack, Decay, Sustain, Release.
pub const MOD_ENV: usize = 29;
pub const ENV_POS: usize = 33;
pub const LFO_SHAPE: usize = 34;
pub const LFO_RATE: usize = 35;
pub const LFO_SYNC: usize = 36;
pub const LFO_POS: usize = 37;
pub const LFO_CUTOFF: usize = 38;
pub const LFO_PITCH: usize = 39;
pub const VELOCITY: usize = 40;
pub const MODE: usize = 41;
pub const GLIDE: usize = 42;
pub const LEVEL: usize = 43;
pub const BEND: usize = 44;
pub const LFO_BEAT: usize = 45;
/// Enable and the 45 above.
pub const PARAMS: usize = 46;

/// A new module's params: Basic morphing from sine, B a fifth up and off, a low pass half open, a short pluck on the
/// mod envelope, the LFO slow and idle.
pub const DEFAULTS: [f32; PARAMS] = {
    let mut p = [0.0; PARAMS];
    p[0] = 1.0;
    // A: Basic, between triangle and saw, at pitch, full.
    p[A_TABLE] = 0.0;
    p[A_POS] = 0.4;
    p[A_OCT] = 0.5;
    p[A_SEMI] = 0.5;
    p[A_FINE] = 0.5;
    p[A_LEVEL] = 0.8;
    p[A_UNISON] = 0.0;
    p[A_DETUNE] = 0.3;
    // B: Harmonics, a fifth up, silent.
    p[A_TABLE + OSC_B] = 2.0 / 7.0;
    p[A_POS + OSC_B] = 0.5;
    p[A_OCT + OSC_B] = 0.5;
    p[A_SEMI + OSC_B] = 19.0 / 24.0;
    p[A_FINE + OSC_B] = 0.5;
    p[A_LEVEL + OSC_B] = 0.0;
    p[A_UNISON + OSC_B] = 0.0;
    p[A_DETUNE + OSC_B] = 0.3;
    p[SPREAD] = 0.6;
    p[FILTER] = 1.0 / 3.0;
    p[CUTOFF] = 0.75;
    p[RESONANCE] = 0.2;
    p[KEY_TRACK] = 0.5;
    p[FILTER_ENV] = 0.5;
    // Amp: 2 ms, 1 s, full, 0.25 s.
    p[AMP_ENV] = 0.075;
    p[AMP_ENV + 1] = 0.75;
    p[AMP_ENV + 2] = 1.0;
    p[AMP_ENV + 3] = 0.6;
    // Mod: 1 ms, 0.4 s, none, 0.3 s.
    p[MOD_ENV] = 0.0;
    p[MOD_ENV + 1] = 0.65;
    p[MOD_ENV + 2] = 0.0;
    p[MOD_ENV + 3] = 0.62;
    p[ENV_POS] = 0.5;
    p[LFO_RATE] = 0.5;
    p[LFO_POS] = 0.5;
    p[LFO_CUTOFF] = 0.5;
    p[VELOCITY] = 0.5;
    p[LEVEL] = 0.6;
    p[BEND] = 1.0 / 11.0;
    p[LFO_BEAT] = 2.0 / 6.0;
    p
};

/// The tables' names, by Table index.
pub const TABLES: [&str; 8] = [
    "Basic",
    "Pulse",
    "Harmonics",
    "Sync",
    "Formant",
    "Fold",
    "Comb",
    "Digital",
];
pub const FILTERS: [&str; 4] = ["Off", "Low pass", "Band pass", "High pass"];
pub const LFO_SHAPES: [&str; 5] = ["Sine", "Triangle", "Saw", "Square", "Random"];
pub const MODES: [&str; 3] = ["Poly", "Mono", "Legato"];
/// The synced LFO's cycle, in beats, and its name.
pub const SYNC_RATES: [(f64, &str); 7] = [
    (4.0, "1 bar"),
    (2.0, "1/2"),
    (1.0, "1/4"),
    (0.5, "1/8"),
    (0.25, "1/16"),
    (1.0 / 3.0, "1/4 T"),
    (1.0 / 6.0, "1/8 T"),
];

/// Frames a table morphs through.
pub const FRAMES: usize = 8;
/// The samples of a frame's fullest copy.
pub const TABLE_LEN: usize = 2048;
/// Band-limited copies of each frame: copy `k` keeps harmonics up to `512 >> k`.
pub const LEVELS: usize = 10;
/// The fullest copy's harmonics.
const TOP_HARMONICS: usize = 512;
/// A copy's samples: four per harmonic at least, and never fewer than 64.
const fn level_len(k: usize) -> usize {
    let len = TABLE_LEN >> k;
    if len < 64 { 64 } else { len }
}
/// The samples of a frame's copies together.
const FRAME_SPAN: usize = {
    let mut sum = 0;
    let mut k = 0;
    while k < LEVELS {
        sum += level_len(k);
        k += 1;
    }
    sum
};
/// Where copy `k` starts within its frame.
const fn level_offset(k: usize) -> usize {
    let mut sum = 0;
    let mut i = 0;
    while i < k {
        sum += level_len(i);
        i += 1;
    }
    sum
}

const MAX_VOICES: usize = 16;
const MAX_UNISON: usize = 8;
/// Frames per control tick: pitch, positions and the filter's coefficients update once a tick.
const TICK: usize = 32;
/// The channel params read: Pitch Bend, and MIDI CC #1, the mod wheel.
const PITCH_BEND: usize = 4;
const MOD_WHEEL: usize = 7 + 1;
/// An envelope this close to silence in its release is done.
const SILENT: f32 = 1e-4;

/// Every table's frames' copies, one after another: table, frame, copy.
fn tables() -> &'static [f32] {
    static TABLES_DATA: OnceLock<Vec<f32>> = OnceLock::new();
    TABLES_DATA.get_or_init(build_tables)
}

/// The cycle of table `table` at morph `x` (0..=1) at phase `p` (0..1), before band-limiting.
fn raw(table: usize, x: f32, p: f32) -> f32 {
    let sine = (TAU * p).sin();
    let saw = 1.0 - 2.0 * p;
    let tri = 1.0 - 4.0 * (p - 0.5).abs();
    let square = if p < 0.5 { 1.0 } else { -1.0 };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let harmonics = |n: usize, amp: &dyn Fn(f32) -> f32| {
        (1..=n)
            .map(|h| amp(h as f32) * (TAU * h as f32 * p).sin())
            .sum::<f32>()
    };
    match table {
        // Sine, triangle, saw, square.
        0 => match 3.0 * x {
            t if t < 1.0 => lerp(sine, tri, t),
            t if t < 2.0 => lerp(tri, saw, t - 1.0),
            t => lerp(saw, square, t - 2.0),
        },
        // A pulse from 50 % down to 5 %.
        1 => {
            let duty = 0.5 - 0.45 * x;
            if p < duty { 1.0 } else { -1.0 }
        }
        // 1 to 32 harmonics at 1/h.
        2 => {
            let n = 1 + (31.0 * x).round() as usize;
            harmonics(n, &|h| 1.0 / h)
        }
        // A saw synced to the cycle, its own rate 1 to 8 times the note's.
        3 => {
            let ratio = 1.0 + 7.0 * x;
            1.0 - 2.0 * (p * ratio).fract()
        }
        // A vowel-like peak of harmonics sweeping from the 2nd to the 24th.
        4 => {
            let centre = 2.0 + 22.0 * x;
            0.5 * sine + harmonics(64, &|h| (-((h - centre) / 3.0).powi(2)).exp())
        }
        // A sine folded over itself, more and more.
        5 => ((1.0 + 8.0 * x) * FRAC_PI_2 * sine).sin(),
        // Harmonics at 1/h through a comb whose notches move.
        6 => {
            let spacing = 0.05 + 0.2 * x;
            harmonics(64, &|h| (PI * h * spacing).cos().abs() / h)
        }
        // A sine in fewer and fewer steps: 32 down to 2.
        _ => {
            let steps = (32.0 * (1.0 - x) + 2.0 * x).round();
            (sine * steps * 0.5).round() / (steps * 0.5)
        }
    }
}

/// Every table, frame and band-limited copy ([`tables`]): each frame drawn, its spectrum taken, and each copy made
/// back from the harmonics it keeps, every copy of a frame scaled alike so its fullest peaks at 1.
// The harmonic and sample indices pair up several arrays at once.
#[allow(clippy::needless_range_loop)]
fn build_tables() -> Vec<f32> {
    let mut data = vec![0.0; TABLES.len() * FRAMES * FRAME_SPAN];
    let mut re = vec![0.0; TABLE_LEN];
    let mut im = vec![0.0; TABLE_LEN];
    let (mut lre, mut lim) = (vec![0.0; TABLE_LEN], vec![0.0; TABLE_LEN]);
    for table in 0..TABLES.len() {
        for frame in 0..FRAMES {
            let x = frame as f32 / (FRAMES - 1) as f32;
            for (i, (r, m)) in re.iter_mut().zip(&mut im).enumerate() {
                *r = f64::from(raw(table, x, i as f32 / TABLE_LEN as f32));
                *m = 0.0;
            }
            crate::slicer::fft(&mut re, &mut im);
            let base = (table * FRAMES + frame) * FRAME_SPAN;
            let mut scale = 0.0_f32;
            for k in 0..LEVELS {
                let len = level_len(k);
                let keep = TOP_HARMONICS >> k;
                // Harmonic h of the full spectrum (bin h, and its mirror) to bin h of a `len`-point one, scaled to its
                // length; DC dropped.
                lre[..len].fill(0.0);
                lim[..len].fill(0.0);
                let ratio = len as f64 / TABLE_LEN as f64;
                for h in 1..=keep.min(len / 2 - 1) {
                    (lre[h], lim[h]) = (re[h] * ratio, im[h] * ratio);
                    (lre[len - h], lim[len - h]) =
                        (re[TABLE_LEN - h] * ratio, im[TABLE_LEN - h] * ratio);
                }
                // The inverse transform: conjugate, forward, conjugate, over the length.
                for m in &mut lim[..len] {
                    *m = -*m;
                }
                crate::slicer::fft(&mut lre[..len], &mut lim[..len]);
                let at = base + level_offset(k);
                for (out, r) in data[at..at + len].iter_mut().zip(&lre[..len]) {
                    *out = (*r / len as f64) as f32;
                }
                if k == 0 {
                    scale = data[at..at + len]
                        .iter()
                        .fold(0.0_f32, |m, s| m.max(s.abs()));
                }
            }
            let gain = if scale > 1e-6 { 1.0 / scale } else { 0.0 };
            for s in &mut data[base..base + FRAME_SPAN] {
                *s *= gain;
            }
        }
    }
    data
}

/// The copy a note `hz` plays at `sample_rate`: the fullest whose harmonics all stay below 0.45 of the rate.
pub fn level_for(hz: f32, sample_rate: f32) -> usize {
    let most = (0.45 * sample_rate / hz.max(1e-3)).floor();
    let mut k = 0;
    while k < LEVELS - 1 && (TOP_HARMONICS >> k) as f32 > most {
        k += 1;
    }
    k
}

/// Seconds for an envelope time `v`: `10^(4v − 3)`.
pub fn env_seconds(v: f32) -> f32 {
    10f32.powf(4.0 * v - 3.0)
}

/// Cutoff Hz for `v`: `20·1000^v`.
pub fn cutoff_hz(v: f32) -> f32 {
    20.0 * 1000f32.powf(v)
}

/// Item `round((n − 1)·v)` of a menu of `n`.
pub fn item(v: f32, n: usize) -> usize {
    ((v.clamp(0.0, 1.0) * (n - 1) as f32).round() as usize).min(n - 1)
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Stage {
    #[default]
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

/// An ADSR: a straight attack, then decay and release falling exponentially (to −60 dB in their time).
#[derive(Clone, Copy, Default)]
struct Env {
    stage: Stage,
    level: f32,
}

/// An envelope's per-sample steps.
#[derive(Clone, Copy, Default)]
struct EnvRates {
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
}

impl EnvRates {
    fn new(p: &[f32], sample_rate: f32) -> Self {
        let fall = |v: f32| (-6.9 / (env_seconds(v) * sample_rate)).exp();
        Self {
            attack: 1.0 / (env_seconds(p[0]) * sample_rate),
            decay: fall(p[1]),
            sustain: p[2],
            release: fall(p[3]),
        }
    }
}

impl Env {
    fn start(&mut self) {
        self.stage = Stage::Attack;
    }

    fn release(&mut self) {
        if self.stage != Stage::Idle {
            self.stage = Stage::Release;
        }
    }

    fn held(&self) -> bool {
        matches!(self.stage, Stage::Attack | Stage::Decay | Stage::Sustain)
    }

    fn next(&mut self, r: &EnvRates) -> f32 {
        match self.stage {
            Stage::Idle => {}
            Stage::Attack => {
                self.level += r.attack;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                self.level = r.sustain + (self.level - r.sustain) * r.decay;
                if (self.level - r.sustain).abs() < SILENT {
                    self.level = r.sustain;
                    self.stage = Stage::Sustain;
                }
            }
            Stage::Sustain => self.level = r.sustain,
            Stage::Release => {
                self.level *= r.release;
                if self.level < SILENT {
                    (self.level, self.stage) = (0.0, Stage::Idle);
                }
            }
        }
        self.level
    }
}

/// One voice's oscillator: its unison voices' phases and this tick's steps and pans.
#[derive(Clone, Copy, Default)]
struct Osc {
    phase: [f32; MAX_UNISON],
    step: [f32; MAX_UNISON],
    left: [f32; MAX_UNISON],
    right: [f32; MAX_UNISON],
    voices: usize,
    /// This tick's two frames (offsets into the tables) and the second's weight.
    from: usize,
    to: usize,
    mix: f32,
    len: usize,
    gain: f32,
}

#[derive(Clone, Copy, Default)]
struct Voice {
    key: u8,
    velocity: f32,
    pan: f32,
    /// The pitch it plays, semitones (gliding to `key`).
    pitch: f32,
    age: u64,
    amp: Env,
    modulation: Env,
    osc: [Osc; 2],
    sub_phase: f32,
    sub_step: f32,
    /// The filter's state per side, and this tick's coefficients.
    ic: [[f32; 2]; 2],
    g: f32,
    k: f32,
}

/// The Wavetable instrument. Build it on the app thread with [`Wavetable::new`]; the [`Instrument`] methods never
/// allocate.
pub struct Wavetable {
    sample_rate: f32,
    params: [f32; PARAMS],
    tables: &'static [f32],
    voices: [Voice; MAX_VOICES],
    serial: u64,
    /// Held keys, oldest first (Mono and Legato go back to the last still held).
    held: [u8; MAX_VOICES],
    held_count: usize,
    last_pitch: Option<f32>,
    amp_rates: EnvRates,
    mod_rates: EnvRates,
    bend: f32,
    wheel: f32,
    slide: f32,
    tempo_bpm: f32,
    song_beat: f64,
    playing: bool,
    lfo_phase: f64,
    lfo_random: f32,
    lfo: f32,
    tick_pos: usize,
    rng: u32,
}

impl Wavetable {
    /// A Wavetable at `sample_rate` with every param at its default. Builds the shared tables on first use.
    pub fn new(sample_rate: f32) -> Self {
        let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            44_100.0
        };
        let mut synth = Self {
            sample_rate,
            params: DEFAULTS,
            tables: tables(),
            voices: [Voice::default(); MAX_VOICES],
            serial: 0,
            held: [0; MAX_VOICES],
            held_count: 0,
            last_pitch: None,
            amp_rates: EnvRates::default(),
            mod_rates: EnvRates::default(),
            bend: 0.5,
            wheel: 0.0,
            slide: 0.0,
            tempo_bpm: 120.0,
            song_beat: 0.0,
            playing: false,
            lfo_phase: 0.0,
            lfo_random: 0.0,
            lfo: 0.0,
            tick_pos: 0,
            rng: 0x1234_5678,
        };
        synth.update_rates();
        synth
    }

    fn update_rates(&mut self) {
        let p = &self.params;
        self.amp_rates = EnvRates::new(&p[AMP_ENV..AMP_ENV + 4], self.sample_rate);
        self.mod_rates = EnvRates::new(&p[MOD_ENV..MOD_ENV + 4], self.sample_rate);
    }

    fn mode(&self) -> usize {
        item(self.params[MODE], MODES.len())
    }

    fn noise(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    /// Starts `key` on a voice: Poly takes a free one or the oldest; Mono and Legato play on voice 0, Legato without a
    /// new attack while another key is held. Glide runs from the last pitch played.
    fn start(&mut self, key: u8, velocity: f32, pan: f32, retrigger: bool) {
        let index = if self.mode() == 0 {
            (self.voices.iter().position(|v| v.amp.stage == Stage::Idle))
                .or_else(|| {
                    (0..MAX_VOICES)
                        .filter(|&i| !self.voices[i].amp.held())
                        .min_by_key(|&i| self.voices[i].age)
                })
                .unwrap_or_else(|| {
                    (0..MAX_VOICES)
                        .min_by_key(|&i| self.voices[i].age)
                        .unwrap_or(0)
                })
        } else {
            0
        };
        let glide = self.params[GLIDE] > 0.0;
        let from = self.last_pitch.filter(|_| glide).unwrap_or(f32::from(key));
        self.serial += 1;
        let voice = &mut self.voices[index];
        let fresh = voice.amp.stage == Stage::Idle;
        voice.key = key;
        voice.velocity = velocity;
        voice.pan = pan;
        voice.age = self.serial;
        voice.pitch = from;
        if retrigger || fresh {
            voice.amp.start();
            voice.modulation.start();
            if fresh {
                voice.ic = [[0.0; 2]; 2];
                // The middle voice from the cycle's start, the others spread, so unison does not phase in.
                for osc in &mut voice.osc {
                    for (u, phase) in osc.phase.iter_mut().enumerate() {
                        *phase = (u as f32 * 0.618_034).fract();
                    }
                }
                voice.sub_phase = 0.0;
            }
        }
        self.last_pitch = Some(f32::from(key));
    }

    /// The tick's control for every sounding voice: pitch, unison steps and pans, frames, copy and filter.
    // The unison index pairs up several arrays at once.
    #[allow(clippy::needless_range_loop)]
    fn control(&mut self) {
        let p = self.params;
        let rate = self.sample_rate;
        // The LFO, once a tick.
        let tick_s = TICK as f64 / f64::from(rate);
        let synced = p[LFO_SYNC] >= 0.5;
        let beats = SYNC_RATES[item(p[LFO_BEAT], SYNC_RATES.len())].0;
        let before = self.lfo_phase;
        if synced && self.playing {
            self.lfo_phase = (self.song_beat / beats).rem_euclid(1.0);
        } else {
            let hz = if synced {
                f64::from(self.tempo_bpm) / 60.0 / beats
            } else {
                0.05 * 400f64.powf(f64::from(p[LFO_RATE]))
            };
            self.lfo_phase = (self.lfo_phase + hz * tick_s).rem_euclid(1.0);
        }
        if self.lfo_phase < before {
            self.lfo_random = self.noise();
        }
        let ph = self.lfo_phase as f32;
        self.lfo = match item(p[LFO_SHAPE], LFO_SHAPES.len()) {
            0 => (TAU * ph).sin(),
            1 => 1.0 - 4.0 * (ph - 0.5).abs(),
            2 => 1.0 - 2.0 * ph,
            3 => {
                if ph < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            _ => self.lfo_random,
        };
        let lfo = self.lfo;
        let bend = (2.0 * self.bend - 1.0) * (1.0 + (11.0 * p[BEND]).round());
        let vibrato = lfo * (2.0 * p[LFO_PITCH] + self.wheel);
        let glide_s = p[GLIDE] * p[GLIDE];
        let glide = if glide_s > 0.0 {
            1.0 - (-(TICK as f32) / (glide_s * rate / 5.0)).exp()
        } else {
            1.0
        };
        let spread = p[SPREAD];
        let filter = item(p[FILTER], FILTERS.len());
        let q = 0.5 * 40f32.powf(p[RESONANCE]);
        let slide = self.slide;
        for voice in &mut self.voices {
            if voice.amp.stage == Stage::Idle {
                continue;
            }
            voice.pitch += (f32::from(voice.key) - voice.pitch) * glide;
            let note = voice.pitch + bend + vibrato + slide;
            let env = voice.modulation.level;
            let moved = (2.0 * p[ENV_POS] - 1.0) * env + (2.0 * p[LFO_POS] - 1.0) * lfo;
            for (o, osc) in voice.osc.iter_mut().enumerate() {
                let q0 = o * OSC_B;
                let level = p[A_LEVEL + q0] * p[A_LEVEL + q0];
                osc.gain = level;
                if level <= 0.0 {
                    continue;
                }
                let tune = (6.0 * p[A_OCT + q0]).round() * 12.0 - 36.0
                    + (24.0 * p[A_SEMI + q0]).round()
                    - 12.0
                    + (2.0 * p[A_FINE + q0] - 1.0);
                let hz = 440.0 * 2f32.powf((note + tune - 69.0) / 12.0);
                let voices = 1 + (7.0 * p[A_UNISON + q0]).round() as usize;
                let detune = 0.5 * p[A_DETUNE + q0];
                osc.voices = voices.min(MAX_UNISON);
                osc.gain = level / (osc.voices as f32).sqrt();
                for u in 0..osc.voices {
                    let side = if osc.voices > 1 {
                        2.0 * u as f32 / (osc.voices - 1) as f32 - 1.0
                    } else {
                        0.0
                    };
                    osc.step[u] = (hz * 2f32.powf(side * detune / 12.0) / rate).min(0.5);
                    let angle = (side * spread + 1.0) * PI / 4.0;
                    osc.left[u] = angle.cos() * std::f32::consts::SQRT_2;
                    osc.right[u] = angle.sin() * std::f32::consts::SQRT_2;
                }
                let detuned = hz * 2f32.powf(detune / 12.0);
                let level_k = level_for(detuned, rate);
                let table = item(p[A_TABLE + q0], TABLES.len());
                let pos = (p[A_POS + q0] + moved).clamp(0.0, 1.0) * (FRAMES - 1) as f32;
                let first = (pos.floor() as usize).min(FRAMES - 2);
                osc.mix = pos - first as f32;
                let frame = |f: usize| (table * FRAMES + f) * FRAME_SPAN + level_offset(level_k);
                (osc.from, osc.to, osc.len) = (frame(first), frame(first + 1), level_len(level_k));
            }
            let sub_hz = 440.0 * 2f32.powf((note - 12.0 - 69.0) / 12.0);
            voice.sub_step = (sub_hz / rate).min(0.5);
            if filter > 0 {
                let octaves = (2.0 * p[FILTER_ENV] - 1.0) * 6.0 * env
                    + (2.0 * p[LFO_CUTOFF] - 1.0) * 4.0 * lfo
                    + p[KEY_TRACK] * (f32::from(voice.key) - 60.0) / 12.0;
                let hz = (cutoff_hz(p[CUTOFF]) * 2f32.powf(octaves)).clamp(20.0, 0.45 * rate);
                voice.g = (PI * hz / rate).tan();
                voice.k = 1.0 / q;
            }
        }
    }

    /// Renders every sounding voice into `left` and `right`, added.
    // The voice index lets the noise draw between the voice's borrows; the unison index pairs up arrays.
    #[allow(clippy::needless_range_loop)]
    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        let p = self.params;
        let tables = self.tables;
        let sub = p[SUB] * p[SUB];
        let noise = p[NOISE] * p[NOISE];
        let filter = item(p[FILTER], FILTERS.len());
        let sens = p[VELOCITY];
        let master = 2.0 * p[LEVEL] * p[LEVEL];
        let (amp_rates, mod_rates) = (self.amp_rates, self.mod_rates);
        for v in 0..MAX_VOICES {
            if self.voices[v].amp.stage == Stage::Idle {
                continue;
            }
            let velocity = self.voices[v].velocity;
            let gain = master * (1.0 - sens + sens * velocity * velocity);
            let pan = self.voices[v].pan;
            let (pan_l, pan_r) = ((2.0 * (1.0 - pan)).min(1.0), (2.0 * pan).min(1.0));
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let white = if noise > 0.0 {
                    self.noise() * noise
                } else {
                    0.0
                };
                let voice = &mut self.voices[v];
                let (mut sl, mut sr) = (0.0, 0.0);
                for osc in &mut voice.osc {
                    if osc.gain <= 0.0 {
                        continue;
                    }
                    let (a, b) = (
                        &tables[osc.from..osc.from + osc.len],
                        &tables[osc.to..osc.to + osc.len],
                    );
                    let len = osc.len as f32;
                    let mask = osc.len - 1;
                    for u in 0..osc.voices {
                        let x = osc.phase[u] * len;
                        let i = (x as usize) & mask;
                        let frac = x - x.floor();
                        let j = (i + 1) & mask;
                        let sa = a[i] + (a[j] - a[i]) * frac;
                        let sb = b[i] + (b[j] - b[i]) * frac;
                        let s = osc.gain * (sa + (sb - sa) * osc.mix);
                        sl += s * osc.left[u];
                        sr += s * osc.right[u];
                        osc.phase[u] += osc.step[u];
                        if osc.phase[u] >= 1.0 {
                            osc.phase[u] -= 1.0;
                        }
                    }
                }
                if sub > 0.0 {
                    let s = sub * (TAU * voice.sub_phase).sin();
                    sl += s;
                    sr += s;
                }
                voice.sub_phase += voice.sub_step;
                if voice.sub_phase >= 1.0 {
                    voice.sub_phase -= 1.0;
                }
                sl += white;
                sr += white;
                if filter > 0 {
                    let (g, k) = (voice.g, voice.k);
                    let a1 = 1.0 / (1.0 + g * (g + k));
                    let (a2, a3) = (g * a1, g * g * a1);
                    for (side, s) in [&mut sl, &mut sr].into_iter().enumerate() {
                        let [ic1, ic2] = &mut voice.ic[side];
                        let v3 = *s - *ic2;
                        let v1 = a1 * *ic1 + a2 * v3;
                        let v2 = *ic2 + a2 * *ic1 + a3 * v3;
                        *ic1 = 2.0 * v1 - *ic1;
                        *ic2 = 2.0 * v2 - *ic2;
                        *s = match filter {
                            1 => v2,
                            2 => v1,
                            _ => *s - k * v1 - v2,
                        };
                    }
                }
                let amp = voice.amp.next(&amp_rates) * gain;
                voice.modulation.next(&mod_rates);
                *l += sl * amp * pan_l;
                *r += sr * amp * pan_r;
                if voice.amp.stage == Stage::Idle {
                    break;
                }
            }
        }
    }

    /// Releases `key`'s voices (Poly), or in Mono and Legato goes back to the newest key still held.
    fn release_key(&mut self, key: u8) {
        if let Some(at) = self.held[..self.held_count].iter().position(|&k| k == key) {
            self.held.copy_within(at + 1..self.held_count, at);
            self.held_count -= 1;
        }
        if self.mode() == 0 {
            for voice in &mut self.voices {
                if voice.key == key && voice.amp.held() {
                    voice.amp.release();
                    voice.modulation.release();
                }
            }
            return;
        }
        if self.voices[0].key != key {
            return;
        }
        match self.held_count {
            0 => {
                self.voices[0].amp.release();
                self.voices[0].modulation.release();
            }
            n => {
                let (back, velocity, pan) = (
                    self.held[n - 1],
                    self.voices[0].velocity,
                    self.voices[0].pan,
                );
                let retrigger = self.mode() == 1;
                self.start(back, velocity, pan, retrigger);
            }
        }
    }
}

impl Instrument for Wavetable {
    fn set_parameter(&mut self, index: usize, value: f32) {
        if index >= PARAMS || !value.is_finite() {
            return;
        }
        let value = value.clamp(0.0, 1.0);
        let was_poly = self.mode() == 0;
        self.params[index] = value;
        if (AMP_ENV..AMP_ENV + 8).contains(&index) {
            self.update_rates();
        }
        if index == MODE && was_poly && self.mode() != 0 {
            // Mono from Poly: the other voices go quiet.
            for voice in &mut self.voices[1..] {
                voice.amp = Env::default();
            }
        }
    }

    fn note_on(&mut self, key: u8, velocity: f32, pan: f32) {
        let key = key.min(127);
        let legato = self.mode() == 2 && self.held_count > 0 && self.voices[0].amp.held();
        if let Some(at) = self.held[..self.held_count].iter().position(|&k| k == key) {
            self.held.copy_within(at + 1..self.held_count, at);
            self.held_count -= 1;
        }
        if self.held_count == MAX_VOICES {
            self.held.copy_within(1.., 0);
            self.held_count -= 1;
        }
        self.held[self.held_count] = key;
        self.held_count += 1;
        self.start(key, velocity, pan, !legato);
    }

    fn note_off(&mut self, key: u8) {
        self.release_key(key.min(127));
    }

    fn all_notes_off(&mut self) {
        self.held_count = 0;
        for voice in &mut self.voices {
            voice.amp.release();
            voice.modulation.release();
        }
    }

    fn reset(&mut self) {
        self.held_count = 0;
        self.voices = [Voice::default(); MAX_VOICES];
        self.last_pitch = None;
        self.lfo_phase = 0.0;
        self.tick_pos = 0;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], context: ProcessContext) {
        self.playing = context.playing;
        if context.playing {
            self.song_beat = context.start_beat;
        }
        if context.tempo_bpm.is_finite() && context.tempo_bpm > 0.0 {
            self.tempo_bpm = context.tempo_bpm;
        }
        let beats_per_frame = f64::from(self.tempo_bpm) / 60.0 / f64::from(self.sample_rate);
        let frames = left.len().min(right.len());
        let mut at = 0;
        while at < frames {
            if self.tick_pos == 0 {
                self.control();
            }
            let n = (TICK - self.tick_pos).min(frames - at);
            self.render(&mut left[at..at + n], &mut right[at..at + n]);
            self.tick_pos = (self.tick_pos + n) % TICK;
            self.song_beat += beats_per_frame * n as f64;
            at += n;
        }
    }

    fn set_tempo_bpm(&mut self, bpm: f32) {
        if bpm.is_finite() && bpm > 0.0 {
            self.tempo_bpm = bpm;
        }
    }

    fn set_controller(&mut self, index: usize, value: f32) {
        match index {
            PITCH_BEND => self.bend = value.clamp(0.0, 1.0),
            MOD_WHEEL => self.wheel = value.clamp(0.0, 1.0),
            _ => {}
        }
    }

    fn set_slide(&mut self, pitch: f32, _pan: f32, _velocity: f32) {
        if pitch.is_finite() {
            self.slide = pitch;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn context() -> ProcessContext {
        ProcessContext {
            sample_rate: RATE,
            tempo_bpm: 120.0,
            start_beat: 0.0,
            playing: false,
        }
    }

    fn render(synth: &mut Wavetable, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        for (cl, cr) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
            synth.process(cl, cr, context());
        }
        (l, r)
    }

    #[test]
    fn every_frame_peaks_at_one_and_its_copies_lose_harmonics() {
        let t = tables();
        assert_eq!(t.len(), TABLES.len() * FRAMES * FRAME_SPAN);
        for (table, name) in TABLES.iter().enumerate() {
            for frame in 0..FRAMES {
                let base = (table * FRAMES + frame) * FRAME_SPAN;
                let full = &t[base..base + TABLE_LEN];
                let peak = full.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
                assert!((peak - 1.0).abs() < 1e-3, "{name} frame {frame}: {peak}");
                assert!(t[base..base + FRAME_SPAN].iter().all(|s| s.is_finite()));
            }
        }
        // Basic's square end: its last copy is a sine, half a sample of the full cycle early (the drawn square's
        // first half starts on sample 0, so it centres half a sample before a quarter).
        let base = (FRAMES - 1) * FRAME_SPAN + level_offset(LEVELS - 1);
        let len = level_len(LEVELS - 1);
        let early = PI / TABLE_LEN as f32;
        let peak = t[base..base + len]
            .iter()
            .fold(0.0_f32, |m, s| m.max(s.abs()));
        for (i, s) in t[base..base + len].iter().enumerate() {
            let sine = (TAU * i as f32 / len as f32 + early).sin();
            assert!((s / peak - sine).abs() < 1e-3, "{i}: {s} {peak}");
        }
    }

    #[test]
    fn a_higher_note_plays_a_copy_with_fewer_harmonics() {
        assert_eq!(level_for(20.0, RATE), 0);
        // 21600 / 440 = 49 harmonics: 32 is the most that fit.
        assert_eq!(level_for(440.0, RATE), 4);
        assert_eq!(level_for(10_000.0, RATE), 8);
        assert_eq!(level_for(30_000.0, RATE), LEVELS - 1);
        for hz in [30.0, 100.0, 1000.0, 5000.0] {
            let k = level_for(hz, RATE);
            assert!((TOP_HARMONICS >> k) as f32 * hz <= 0.45 * RATE || k == LEVELS - 1);
        }
    }

    #[test]
    fn a_note_sounds_and_its_release_ends_in_silence() {
        let mut synth = Wavetable::new(RATE);
        synth.note_on(60, 0.8, 0.5);
        let (l, r) = render(&mut synth, 4800);
        let energy: f32 = l.iter().chain(&r).map(|s| s * s).sum();
        assert!(energy > 1.0, "{energy}");
        assert!(l.iter().chain(&r).all(|s| s.is_finite() && s.abs() < 4.0));
        synth.note_off(60);
        // Release 0.25 s: silent within a second.
        let (l, _) = render(&mut synth, 48_000);
        assert!(l[47_000..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn every_param_at_its_ends_stays_finite() {
        for index in 1..PARAMS {
            for value in [0.0, 1.0] {
                let mut synth = Wavetable::new(RATE);
                synth.set_parameter(index, value);
                synth.set_parameter(A_LEVEL + OSC_B, 1.0);
                synth.set_parameter(SUB, 0.5);
                synth.set_parameter(NOISE, 0.3);
                synth.note_on(96, 1.0, 0.5);
                synth.note_on(24, 1.0, 0.5);
                let (l, r) = render(&mut synth, 4096);
                assert!(
                    l.iter().chain(&r).all(|s| s.is_finite() && s.abs() < 50.0),
                    "param {index} at {value}"
                );
            }
        }
    }

    #[test]
    fn mono_goes_back_to_the_key_still_held() {
        let mut synth = Wavetable::new(RATE);
        synth.set_parameter(MODE, 0.5);
        synth.note_on(60, 1.0, 0.5);
        synth.note_on(64, 1.0, 0.5);
        assert_eq!(synth.voices[0].key, 64);
        synth.note_off(64);
        assert_eq!(synth.voices[0].key, 60);
        assert!(synth.voices[0].amp.held());
        synth.note_off(60);
        assert!(!synth.voices[0].amp.held());
        assert!(synth.voices[1..].iter().all(|v| v.amp.stage == Stage::Idle));
    }
}
