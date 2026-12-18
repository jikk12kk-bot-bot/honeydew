//! Beat Gate (module type [`BEAT_GATE`]), Honeydew's own effect (0.0.38), in the spirit of Gross Beat: a pattern
//! of [`STEPS`] steps on the song's beat grid, each with a volume and a time move. Volume gates and pumps; time
//! moves stutter, repeat, slow down, reverse or stop the sound, all in time with the song.
//!
//! **Params**, normalized, in this order (the saved one): 0 Enable, [`LENGTH`], [`SMOOTH`], [`MIX`], then the
//! [`STEPS`] step volumes from [`VOLUME`], the [`STEPS`] step time moves from [`TIME`], and [`PATTERN`]. Post Gain,
//! Mix and Wet Pan are the rack's too (`CommonModule`). The laws from `v`:
//! - Length `round(3v)` of [`LENGTHS`]: the pattern's length, 1/2 bar to 4 bars (bars of four beats), so a step is a
//!   1/32 to a 1/4 note.
//! - Smooth `20v` ms: how fast the volume follows the steps, and the crossfade where the time moves jump.
//! - Mix `v`: `dry + v·(wet − dry)`.
//! - A step's volume `v` (0 silences it), its time move `round(7v)` of [`MOVES`].
//! - Pattern `round(10v)`: 0 plays the drawn steps, `k` > 0 preset `k − 1` of [`PRESETS`] instead, so automating it
//!   switches patterns bar by bar ([`pattern`]).
//!
//! **Time moves.** Steps in a row with the same move make one run, from the run's first frame `S`:
//! - Play: the sound as it comes.
//! - Repeat step: the step before, again (a stutter at the step's rate).
//! - Repeat 1/2, 1/4, 1/8: the run's first half, quarter or eighth of a step, over and over.
//! - Half speed: the run plays from `S` at half speed, an octave down.
//! - Reverse: what came before `S`, backwards.
//! - Tape stop: from `S`, slowing to a stop at the run's end.
//!
//! While the transport plays the pattern lies on the song's beat grid; stopped, it runs on from where it was. Nothing
//! allocates while it runs: the ring of past input is sized off the audio thread ([`BeatGateState::prepare`]).

use std::f32::consts::FRAC_PI_2;

use crate::ProcessContext;

/// The module type: Honeydew's own id, which a song file keeps apart from FL Studio Mobile's modules.
pub const BEAT_GATE: u16 = 1012;

pub const LENGTH: usize = 1;
pub const SMOOTH: usize = 2;
pub const MIX: usize = 3;
/// The steps a pattern has.
pub const STEPS: usize = 16;
/// Step `k`'s volume is param `VOLUME + k`.
pub const VOLUME: usize = 4;
/// Step `k`'s time move is param `TIME + k`.
pub const TIME: usize = VOLUME + STEPS;
/// Which pattern plays: the drawn steps or a preset.
pub const PATTERN: usize = TIME + STEPS;
/// Enable, the three above, two params a step and Pattern.
pub const PARAMS: usize = PATTERN + 1;

/// The pattern lengths, beats, with their names.
pub const LENGTHS: [(f64, &str); 4] = [
    (2.0, "1/2 bar"),
    (4.0, "1 bar"),
    (8.0, "2 bars"),
    (16.0, "4 bars"),
];

/// A step's time move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Play,
    RepeatStep,
    RepeatHalf,
    RepeatQuarter,
    RepeatEighth,
    HalfSpeed,
    Reverse,
    TapeStop,
}

/// The moves in param order, with their names and the short tags the step grid shows.
pub const MOVES: [(Move, &str, &str); 8] = [
    (Move::Play, "Play", ""),
    (Move::RepeatStep, "Repeat step", "R"),
    (Move::RepeatHalf, "Repeat 1/2", "/2"),
    (Move::RepeatQuarter, "Repeat 1/4", "/4"),
    (Move::RepeatEighth, "Repeat 1/8", "/8"),
    (Move::HalfSpeed, "Half speed", ".5x"),
    (Move::Reverse, "Reverse", "<<"),
    (Move::TapeStop, "Tape stop", "Stp"),
];

/// Smooth's longest time, s.
const SMOOTH_SECONDS: f32 = 0.02;
/// The most past audio the ring holds, s.
pub const MAX_SECONDS: f32 = 10.0;

/// A new module's params: 1 bar, Smooth 3 ms, Mix 100 %, every step at full volume, playing.
pub const DEFAULTS: [f32; PARAMS] = {
    let mut p = [0.0; PARAMS];
    p[0] = 1.0;
    p[LENGTH] = 1.0 / 3.0;
    p[SMOOTH] = 0.15;
    p[MIX] = 1.0;
    let mut k = 0;
    while k < STEPS {
        p[VOLUME + k] = 1.0;
        k += 1;
    }
    p
};

/// Pattern's index for `v`: 0 the drawn steps, `k` > 0 preset `k − 1`.
pub fn pattern_index(v: f32) -> usize {
    ((v.clamp(0.0, 1.0) * PRESETS.len() as f32).round() as usize).min(PRESETS.len())
}

/// The param value of Pattern index `k`.
pub fn pattern_value(k: usize) -> f32 {
    k.min(PRESETS.len()) as f32 / PRESETS.len() as f32
}

/// The step volumes and move indices (of [`MOVES`]) that `params` play: the drawn steps, or the preset Pattern picks.
pub fn pattern(params: &[f32]) -> ([f32; STEPS], [usize; STEPS]) {
    let v = |i: usize| {
        let x = params.get(i).copied().unwrap_or(DEFAULTS[i]);
        if x.is_finite() {
            x.clamp(0.0, 1.0)
        } else {
            DEFAULTS[i]
        }
    };
    match pattern_index(v(PATTERN)).checked_sub(1) {
        Some(k) => (
            PRESETS[k].volumes,
            PRESETS[k]
                .moves
                .map(|m| usize::from(m).min(MOVES.len() - 1)),
        ),
        None => (
            std::array::from_fn(|k| v(VOLUME + k)),
            std::array::from_fn(|k| move_index(v(TIME + k))),
        ),
    }
}

/// Before a step is edited while a preset plays: writes the preset into the steps and sets Pattern to the drawn ones,
/// so the edit starts from what is heard. Returns the params it changed.
pub fn unfold(params: &mut [f32]) -> Vec<usize> {
    let Some(k) = params
        .get(PATTERN)
        .and_then(|&v| pattern_index(v).checked_sub(1))
    else {
        return Vec::new();
    };
    let mut changed = apply_preset(params, k);
    params[PATTERN] = 0.0;
    changed.push(PATTERN);
    changed
}

/// Length's index for `v`.
pub fn length_index(v: f32) -> usize {
    ((v.clamp(0.0, 1.0) * 3.0).round() as usize).min(3)
}

/// A time move's index for `v`.
pub fn move_index(v: f32) -> usize {
    ((v.clamp(0.0, 1.0) * 7.0).round() as usize).min(7)
}

/// The param value of move index `k`.
pub fn move_value(k: usize) -> f32 {
    k.min(7) as f32 / 7.0
}

/// A ready-made pattern: its name, the step volumes and the step moves (indices of [`MOVES`]).
pub struct Preset {
    pub name: &'static str,
    pub volumes: [f32; STEPS],
    pub moves: [u8; STEPS],
}

const FULL: [f32; STEPS] = [1.0; STEPS];
const PLAY: [u8; STEPS] = [0; STEPS];

/// The patterns the panel's `Preset` writes.
pub const PRESETS: [Preset; 10] = [
    Preset {
        name: "Init",
        volumes: FULL,
        moves: PLAY,
    },
    Preset {
        name: "Gate 1/8",
        volumes: [
            1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0,
        ],
        moves: PLAY,
    },
    Preset {
        name: "Off-beat",
        volumes: [
            0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0,
        ],
        moves: PLAY,
    },
    Preset {
        name: "Pump",
        volumes: [
            0.1, 0.45, 0.8, 1.0, 0.1, 0.45, 0.8, 1.0, 0.1, 0.45, 0.8, 1.0, 0.1, 0.45, 0.8, 1.0,
        ],
        moves: PLAY,
    },
    Preset {
        name: "Trance gate",
        volumes: [
            1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0, 0.0,
        ],
        moves: PLAY,
    },
    Preset {
        name: "Half time",
        volumes: FULL,
        moves: [5; STEPS],
    },
    Preset {
        name: "Stutter end",
        volumes: FULL,
        moves: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 3, 4, 4],
    },
    Preset {
        name: "Repeat beats",
        volumes: FULL,
        moves: [0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 0, 0, 2, 2, 2, 2],
    },
    Preset {
        name: "Reverse end",
        volumes: FULL,
        moves: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, 6, 6, 6],
    },
    Preset {
        name: "Tape stop",
        volumes: FULL,
        moves: [0, 0, 0, 0, 0, 0, 0, 0, 7, 7, 7, 7, 7, 7, 7, 7],
    },
];

/// Writes preset `k` into `params` (a module's), each step's volume and move. Returns the params it changed.
pub fn apply_preset(params: &mut [f32], k: usize) -> Vec<usize> {
    let Some(preset) = PRESETS.get(k) else {
        return Vec::new();
    };
    let mut changed = Vec::new();
    for (step, (&volume, &kind)) in preset.volumes.iter().zip(&preset.moves).enumerate() {
        for (p, v) in [
            (VOLUME + step, volume),
            (TIME + step, move_value(usize::from(kind))),
        ] {
            if let Some(x) = params.get_mut(p)
                && *x != v
            {
                *x = v;
                changed.push(p);
            }
        }
    }
    changed
}

/// A run of steps with the same move: its move, first frame and length (frames), and its step's length (frames).
#[derive(Clone, Copy, Debug)]
struct Run {
    kind: Move,
    start: f64,
    len: f64,
    step: f64,
}

impl Run {
    /// Where frame `n` of the run reads the ring.
    fn head(&self, n: f64) -> f64 {
        let t = (n - self.start).max(0.0);
        match self.kind {
            Move::Play => n,
            Move::RepeatStep => n - self.step,
            Move::RepeatHalf => self.start + t % (self.step / 2.0).max(1.0),
            Move::RepeatQuarter => self.start + t % (self.step / 4.0).max(1.0),
            Move::RepeatEighth => self.start + t % (self.step / 8.0).max(1.0),
            Move::HalfSpeed => self.start + 0.5 * t,
            Move::Reverse => self.start - t,
            Move::TapeStop => {
                let t = t.min(self.len);
                self.start + t - t * t / (2.0 * self.len.max(1.0))
            }
        }
    }

    /// The declick of a repeat's segment edges at frame `n`, ramping over `ramp` frames.
    fn edge_gain(&self, n: f64, ramp: f64) -> f32 {
        let segment = match self.kind {
            Move::RepeatHalf => self.step / 2.0,
            Move::RepeatQuarter => self.step / 4.0,
            Move::RepeatEighth => self.step / 8.0,
            _ => return 1.0,
        };
        if segment < 2.0 || ramp < 1.0 {
            return 1.0;
        }
        let t = (n - self.start).max(0.0) % segment;
        let ramp = ramp.min(segment / 4.0);
        ((t / ramp).min((segment - t) / ramp)).min(1.0) as f32
    }
}

pub struct BeatGateState {
    sample_rate: f32,
    /// The tempo the ring is sized for.
    tempo_bpm: f32,
    beats: f64,
    mix: f32,
    volumes: [f32; STEPS],
    moves: [Move; STEPS],
    /// The volume's one-pole coefficient per frame, and the volume now.
    glide: f32,
    gain: f32,
    /// The input, a power of two long, frame `n` at `n & (len − 1)`.
    left: Vec<f32>,
    right: Vec<f32>,
    /// Frames written.
    frame: u64,
    /// The next frame's place in the pattern, beats, and the beats per frame.
    beat: f64,
    beat_step: f64,
    /// The step playing, `None` before the first frame or after a jump.
    step: Option<usize>,
    run: Run,
    /// The run a crossfade leaves, the fade frames left of `fade_len`.
    old: Run,
    fade: usize,
    fade_len: usize,
}

impl BeatGateState {
    /// The ring is sized for 120 BPM until [`Self::prepare`].
    pub fn new(params: &[f32], sample_rate: f32) -> Self {
        let size = capacity(sample_rate, 120.0);
        let play = Run {
            kind: Move::Play,
            start: 0.0,
            len: 1.0,
            step: 1.0,
        };
        let mut state = Self {
            sample_rate,
            tempo_bpm: 120.0,
            beats: 4.0,
            mix: 1.0,
            volumes: [1.0; STEPS],
            moves: [Move::Play; STEPS],
            glide: 1.0,
            gain: 1.0,
            left: vec![0.0; size],
            right: vec![0.0; size],
            frame: 0,
            beat: 0.0,
            beat_step: 2.0 / f64::from(sample_rate),
            step: None,
            run: play,
            old: play,
            fade: 0,
            fade_len: 0,
        };
        state.refresh(params, sample_rate);
        state
    }

    pub fn refresh(&mut self, params: &[f32], sample_rate: f32) {
        if sample_rate != self.sample_rate && sample_rate > 0.0 {
            let tempo = self.tempo_bpm;
            *self = Self::new(params, sample_rate);
            self.prepare(tempo);
            return;
        }
        let v = |i: usize| {
            let x = params.get(i).copied().unwrap_or(DEFAULTS[i]);
            if x.is_finite() {
                x.clamp(0.0, 1.0)
            } else {
                DEFAULTS[i]
            }
        };
        let beats = LENGTHS[length_index(v(LENGTH))].0;
        if beats != self.beats {
            self.beats = beats;
            self.beat %= beats;
            self.step = None;
        }
        self.mix = v(MIX);
        let smooth = SMOOTH_SECONDS * v(SMOOTH) * self.sample_rate;
        self.glide = if smooth < 1.0 {
            1.0
        } else {
            1.0 - (-1.0 / smooth).exp()
        };
        self.fade_len = smooth as usize;
        self.fade = self.fade.min(self.fade_len);
        let (volumes, kinds) = pattern(params);
        self.volumes = volumes;
        let moves = kinds.map(|k| MOVES[k].0);
        if moves != self.moves {
            self.moves = moves;
            // The step playing starts its run again under its new move.
            self.step = None;
        }
    }

    /// Sizes the ring for `tempo_bpm`, keeping what it holds. It allocates, so the host calls it off the audio thread.
    pub fn prepare(&mut self, tempo_bpm: f32) {
        self.tempo_bpm = tempo_bpm;
        let needed = capacity(self.sample_rate, tempo_bpm);
        if needed > self.left.len() {
            self.regrow(&mut vec![0.0; needed], &mut vec![0.0; needed]);
        }
    }

    /// Takes the ring of `built`, this module built again for an edit's engine and sized off the audio thread, when that
    /// ring is longer; `built` keeps the shorter one. Allocates nothing.
    pub fn take_ring(&mut self, built: &mut Self) {
        if built.left.len() > self.left.len() && built.sample_rate == self.sample_rate {
            self.regrow(&mut built.left, &mut built.right);
        }
    }

    fn regrow(&mut self, left: &mut Vec<f32>, right: &mut Vec<f32>) {
        std::mem::swap(&mut self.left, left);
        std::mem::swap(&mut self.right, right);
        let (old, new) = (left.len() as u64 - 1, self.left.len() as u64 - 1);
        for n in self.frame.saturating_sub(old + 1)..self.frame {
            self.left[(n & new) as usize] = left[(n & old) as usize];
            self.right[(n & new) as usize] = right[(n & old) as usize];
        }
    }

    /// The block's tempo, and while the transport plays (`start_beat` ≥ 0) its place on the beat grid: a jump starts
    /// the step there again.
    pub fn prepare_block(&mut self, context: ProcessContext) {
        self.beat_step = f64::from(context.tempo_bpm) / (60.0 * f64::from(context.sample_rate));
        if context.start_beat < 0.0 {
            return;
        }
        let at = context.start_beat.rem_euclid(self.beats);
        let off = (at - self.beat).rem_euclid(self.beats);
        if off.min(self.beats - off) > 1.5 * self.beat_step {
            self.step = None;
        }
        self.beat = at;
    }

    /// Starts step `k`'s run at frame `n`, `into` beats into the step: a new run where the move changes (or after a
    /// jump), crossfaded from the old one where the playback would jump.
    fn enter(&mut self, k: usize, n: f64, into: f64, fresh: bool) {
        let step_beats = self.beats / STEPS as f64;
        let step = step_beats / self.beat_step;
        let kind = self.moves[k];
        if !fresh && kind == self.run.kind {
            self.run.step = step;
            return;
        }
        let mut steps = 1;
        while k + steps < STEPS && self.moves[k + steps] == kind {
            steps += 1;
        }
        let run = Run {
            kind,
            start: n - into / self.beat_step,
            len: steps as f64 * step,
            step,
        };
        if !(run.kind == Move::Play && self.run.kind == Move::Play) {
            self.old = self.run;
            self.fade = self.fade_len;
        }
        self.run = run;
    }

    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        let mask = self.left.len() as u64 - 1;
        let n = self.frame;
        self.left[(n & mask) as usize] = l;
        self.right[(n & mask) as usize] = r;
        let step_beats = self.beats / STEPS as f64;
        // A hair over, so a step's first frame never reads as the last of the one before.
        let k = ((self.beat / step_beats + 1e-9) as usize).min(STEPS - 1);
        if self.step != Some(k) {
            let fresh = self.step.is_none_or(|j| k != (j + 1) % STEPS || k == 0);
            self.enter(k, n as f64, self.beat - k as f64 * step_beats, fresh);
            self.step = Some(k);
        }
        let now = n as f64;
        // The oldest frame the ring still holds, and the newest: a head is kept between them.
        let (oldest, newest) = ((now - (mask - 1) as f64).max(0.0), now);
        let clamp = |head: f64| head.clamp(oldest.min(newest), newest);
        let ramp = self.fade_len as f64;
        let mut wet = self.tap(clamp(self.run.head(now)), n);
        let edge = self.run.edge_gain(now, ramp);
        wet = (wet.0 * edge, wet.1 * edge);
        if self.fade > 0 {
            let x = FRAC_PI_2 * (1.0 - self.fade as f32 / self.fade_len.max(1) as f32);
            let (new_gain, old_gain) = x.sin_cos();
            let old = self.tap(clamp(self.old.head(now)), n);
            let old_edge = self.old.edge_gain(now, ramp);
            wet.0 = new_gain * wet.0 + old_gain * old.0 * old_edge;
            wet.1 = new_gain * wet.1 + old_gain * old.1 * old_edge;
            self.fade -= 1;
        }
        // Flushed: a long silent step would glide into subnormals.
        self.gain = crate::biquad::flush(self.gain + (self.volumes[k] - self.gain) * self.glide);
        let (wl, wr) = (wet.0 * self.gain, wet.1 * self.gain);
        self.beat += self.beat_step;
        if self.beat >= self.beats {
            self.beat -= self.beats;
        }
        self.frame += 1;
        (l + self.mix * (wl - l), r + self.mix * (wr - r))
    }

    /// The ring at `head`, linearly interpolated (`n` is the frame just written: a head on it reads it exactly).
    fn tap(&self, head: f64, n: u64) -> (f32, f32) {
        if head >= n as f64 {
            let mask = self.left.len() as u64 - 1;
            let i = (n & mask) as usize;
            return (self.left[i], self.right[i]);
        }
        (read(&self.left, head), read(&self.right, head))
    }

    /// Where the next frame is in the pattern, 0…1.
    pub fn position(&self) -> f32 {
        (self.beat / self.beats) as f32
    }

    /// Frames before 0 read as silence ([`read`]), so the ring is not cleared: a reset costs nothing on the audio thread.
    pub fn reset(&mut self) {
        self.frame = 0;
        self.beat = 0.0;
        self.step = None;
        self.fade = 0;
        self.gain = self.volumes[0];
    }
}

/// Two of the longest steps (4 bars' sixteenths are beats) and a reverse run of a whole 1-bar pattern at `tempo_bpm`,
/// with the longest fade, at most [`MAX_SECONDS`], as a power of two.
fn capacity(sample_rate: f32, tempo_bpm: f32) -> usize {
    let beat = 60.0 / tempo_bpm.max(1.0);
    let seconds = (8.0 * beat + SMOOTH_SECONDS).min(MAX_SECONDS);
    ((seconds * sample_rate).ceil() as usize + 2).next_power_of_two()
}

/// `ring` at frame `head`, linearly interpolated; before frame 0 it reads silence.
fn read(ring: &[f32], head: f64) -> f32 {
    let mask = ring.len() - 1;
    let whole = head.floor();
    let fraction = (head - whole) as f32;
    let at = |i: i64| if i < 0 { 0.0 } else { ring[i as usize & mask] };
    let (a, b) = (at(whole as i64), at(whole as i64 + 1));
    a + (b - a) * fraction
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    /// Runs `input` at 120 BPM through a module at `params`, playing from beat 0 in blocks of 64.
    fn run(params: &[f32], input: &[f32]) -> Vec<f32> {
        let mut state = BeatGateState::new(params, RATE);
        let mut out = Vec::with_capacity(input.len());
        for (b, block) in input.chunks(64).enumerate() {
            state.prepare_block(ProcessContext {
                sample_rate: RATE,
                tempo_bpm: 120.0,
                start_beat: (b * 64) as f64 * 2.0 / f64::from(RATE),
                playing: true,
            });
            out.extend(block.iter().map(|&x| state.process_frame(x, x).0));
        }
        out
    }

    /// A step at 120 BPM and 1 bar: a sixteenth, 6000 frames.
    const STEP: usize = 6000;

    #[test]
    fn the_defaults_pass_the_sound_exactly() {
        let input: Vec<f32> = (0..4 * STEP).map(|i| (i as f32 * 0.01).sin()).collect();
        assert_eq!(run(&DEFAULTS, &input), input);
    }

    #[test]
    fn a_silent_step_is_silent_and_its_neighbours_play() {
        let mut params = DEFAULTS;
        params[SMOOTH] = 0.0;
        params[VOLUME + 1] = 0.0;
        let input = vec![0.5f32; 3 * STEP];
        let out = run(&params, &input);
        assert!(out[..STEP].iter().all(|&x| x == 0.5));
        assert!(out[STEP..2 * STEP].iter().all(|&x| x == 0.0));
        assert!(out[2 * STEP..].iter().all(|&x| x == 0.5));
    }

    #[test]
    fn half_speed_plays_the_run_from_its_start_at_half_the_rate() {
        let mut params = DEFAULTS;
        params[SMOOTH] = 0.0;
        for k in 0..STEPS {
            params[TIME + k] = move_value(5);
        }
        // A ramp: frame i holds i.
        let input: Vec<f32> = (0..2 * STEP).map(|i| i as f32).collect();
        let out = run(&params, &input);
        for i in [10, 1000, 7000, 11_000] {
            assert!((out[i] - i as f32 / 2.0).abs() < 1e-2, "{i}: {}", out[i]);
        }
    }

    #[test]
    fn reverse_plays_what_came_before_backwards() {
        let mut params = DEFAULTS;
        params[SMOOTH] = 0.0;
        params[TIME + 2] = move_value(6);
        let input: Vec<f32> = (0..3 * STEP).map(|i| i as f32).collect();
        let out = run(&params, &input);
        let s = 2 * STEP;
        for t in [1, 100, 3000] {
            assert!(
                (out[s + t] - (s - t) as f32).abs() < 1e-2,
                "{t}: {}",
                out[s + t]
            );
        }
    }

    #[test]
    fn a_preset_writes_its_steps() {
        let mut params = DEFAULTS.to_vec();
        let changed = apply_preset(&mut params, 1);
        assert_eq!(params[VOLUME + 1], 0.0);
        assert!(changed.contains(&(VOLUME + 1)));
        assert!(apply_preset(&mut params, 1).is_empty());
        assert!(apply_preset(&mut params, 99).is_empty());
    }

    #[test]
    fn pattern_plays_a_preset_and_unfold_makes_it_the_drawn_steps() {
        let mut params = DEFAULTS.to_vec();
        params[PATTERN] = pattern_value(2);
        let (volumes, _) = pattern(&params);
        assert_eq!(volumes, PRESETS[1].volumes);
        // The drawn steps are still full.
        assert_eq!(params[VOLUME + 1], 1.0);
        let changed = unfold(&mut params);
        assert!(changed.contains(&PATTERN) && changed.contains(&(VOLUME + 1)));
        assert_eq!((params[PATTERN], params[VOLUME + 1]), (0.0, 0.0));
        assert_eq!(pattern(&params).0, PRESETS[1].volumes);
        assert!(unfold(&mut params).is_empty());
        for k in 0..=PRESETS.len() {
            assert_eq!(pattern_index(pattern_value(k)), k);
        }
    }

    #[test]
    fn a_preset_pattern_gates_the_sound() {
        let mut params = DEFAULTS;
        params[SMOOTH] = 0.0;
        // Gate 1/8: every other step silent.
        params[PATTERN] = pattern_value(2);
        let out = run(&params, &vec![0.5f32; 2 * STEP]);
        assert!(out[..STEP].iter().all(|&x| x == 0.5));
        assert!(out[STEP..].iter().all(|&x| x == 0.0));
    }
}
