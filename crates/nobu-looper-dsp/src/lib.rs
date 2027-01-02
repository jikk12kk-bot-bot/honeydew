//! Nobu Looper's sound: a one-bar, 16-step multi-effect sequencer in the spirit of Effectrix and
//! Looperator (Honeydew's own, issue #4). Six effects — stutter, reverse, tape stop, half-time,
//! gate and a low-pass filter — each turned on or off per step; a step with several on plays them
//! top to bottom, in this order, each reading the one before it.
//!
//! The engine never allocates and never locks: everything it needs is made in [`NobuLooper::set_rate`]
//! (the host's initialize, off the audio thread), pattern changes are a `Copy` swap at the next step
//! boundary, and [`NobuLooper::process`] is straight-line arithmetic on two slices.
//!
//! Time is the host's: the transport's beats place the bar, the tempo sets the step length, and
//! stopping or jumping repositions to the bar the transport is at. Effects that need the past read
//! ring buffers of the signal as it left each earlier stage, so the chain order holds: reverse
//! reverses the stuttered signal, the tape stop slows the reversed one, and so on. Reverse replays
//! the previous step backwards (a one-step reverse echo): the step it plays over is the one it
//! replaces, never a blend of both. Every join — step boundaries where the active effects change,
//! the tape's freeze, half-time's half-rate — is held and crossed over a couple of milliseconds, so
//! nothing clicks.

/// Steps to the bar: a step is a 16th note.
pub const STEPS: usize = 16;
/// The effect rows, top to bottom: the order they are applied in within a step.
pub const ROWS: usize = 6;
pub const ROW_NAMES: [&str; ROWS] =
    ["Stutter", "Reverse", "Tape stop", "Half-time", "Gate", "Low-pass"];

pub const STUTTER: usize = 0;
pub const REVERSE: usize = 1;
pub const TAPE: usize = 2;
pub const HALF: usize = 3;
pub const GATE: usize = 4;
pub const LOWPASS: usize = 5;

/// The longest step the ring buffers hold, in seconds: the tempo is accurate above 15 bpm
/// (`MAX_STEP` = 15 s / bpm); below that a step clamps here and the pattern runs slower than the
/// grid rather than the buffers growing without bound (the host allows down to 1 bpm).
const MAX_STEP: f64 = 1.0;
/// The shortest step: a 16th at the host's fastest tempo is still tens of samples; this only keeps
/// the maths well away from empty steps.
const MIN_STEP: f64 = 8.0;
/// How long the joins cross over, and a grain's edge, in seconds.
const JOIN: f64 = 0.002;
const EDGE: f64 = 0.001;
/// How long a dry / wet change takes to glide.
const MIX_GLIDE: f64 = 0.01;
/// The tape stop's playback rate at `t` of the step: 1 at the start, 0 at the end, eased.
const fn tape_rate(t: f64) -> f64 {
    let s = 1.0 - t;
    s * s
}
/// The low-pass sweep: from 8 kHz down to 250 Hz over the step.
const LP_HI: f64 = 8000.0;
const LP_LO: f64 = 250.0;

/// One bar of the sequencer: which effects play at which step, and the mix.
///
/// `Copy`, so a pattern change is a swap with nothing to free on the audio thread.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pattern {
    /// `rows[r]`'s bit `s`: effect `r` is on at step `s`.
    pub rows: [u16; ROWS],
    /// Dry / wet: 0 all dry, 1 all wet.
    pub mix: f32,
}

impl Pattern {
    /// Whether effect `row` is on at `step`.
    pub fn on(&self, row: usize, step: usize) -> bool {
        row < ROWS && step < STEPS && self.rows[row] & (1 << step) != 0
    }

    /// Turns effect `row` at `step` on or off.
    pub fn set(&mut self, row: usize, step: usize, on: bool) {
        if row < ROWS && step < STEPS {
            self.rows[row] = (self.rows[row] & !(1 << step)) | ((on as u16) << step);
        }
    }

    /// Turns effect `row` at `step` on or off, whichever it is not.
    pub fn toggle(&mut self, row: usize, step: usize) {
        if row < ROWS && step < STEPS {
            self.rows[row] ^= 1 << step;
        }
    }

    /// The whole grid off (the mix stays).
    pub fn clear(&mut self) {
        self.rows = [0; ROWS];
    }

    /// Whether any cell is on.
    pub fn any_on(&self) -> bool {
        self.rows.iter().any(|&r| r != 0)
    }

    /// A pattern of one row's bits and a mix: tests' and the presets' shorthand.
    pub const fn bits(rows: [u16; ROWS], mix: f32) -> Pattern {
        Pattern { rows, mix }
    }

    /// Serialize pattern to bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(ROWS * 2 + 4);
        for row in self.rows {
            bytes.extend_from_slice(&row.to_le_bytes());
        }
        bytes.extend_from_slice(&self.mix.to_le_bytes());
        bytes
    }

    /// Deserialize pattern from bytes.
    pub fn from_bytes(bytes: &[u8]) -> Option<Pattern> {
        if bytes.len() < ROWS * 2 + 4 {
            return None;
        }
        let mut rows = [0u16; ROWS];
        for (i, row) in rows.iter_mut().enumerate() {
            let start = i * 2;
            *row = u16::from_le_bytes([bytes[start], bytes[start + 1]]);
        }
        let mix_start = ROWS * 2;
        let mix = f32::from_le_bytes([bytes[mix_start], bytes[mix_start + 1], bytes[mix_start + 2], bytes[mix_start + 3]]);
        Some(Pattern { rows, mix })
    }
}

/// The engine. One instance per plugin; see the crate docs for how it behaves.
pub struct NobuLooper {
    rate: f64,
    bpm: f64,
    /// Samples per step, kept between [`MIN_STEP`] and [`MAX_STEP`] times the rate.
    step_len: f64,
    playing: bool,
    /// The pattern in effect; `pending` takes its place at the next step boundary.
    pattern: Pattern,
    pending: Option<Pattern>,
    /// The step the transport is at, and the position within it in samples.
    step: usize,
    pos: f64,
    /// The ring buffers: what left each stage that reads the past — 0 stutter's source, 1 reverse's,
    /// 2 the tape's, 3 half-time's. Each a power of two long, addressed by the low bits of a sample
    /// counter that never resets.
    hist: Vec<[f32; 2]>,
    off: [usize; 4],
    mask: [u64; 4],
    /// The counter of the sample about to be written.
    n: u64,
    /// Where the current step began, and the step before it: reverse reads it.
    step_start: u64,
    prev_start: u64,
    prev_len: u64,
    /// Which effects the current step has on.
    on: [bool; ROWS],
    /// The tape's and half-time's read counters (samples behind `n`, fractional).
    ts_read: f64,
    ht_read: f64,
    /// The low-pass's two poles, their coefficient and when it is next computed.
    lp1: [f32; 2],
    lp2: [f32; 2],
    lp_a: f32,
    lp_k: i32,
    /// Dry / wet, gliding to the pattern's.
    mix: f32,
    mix_target: f32,
    mix_a: f32,
    /// The join being crossed: `hold` is what the wet path last played, `fade` samples left.
    hold: [f32; 2],
    fade: usize,
    fade_len: usize,
    last_wet: [f32; 2],
    /// A stutter grain's length and edge, of the current step.
    grain: f64,
    edge: f64,
    /// The join and edge lengths in samples, of the rate.
    join: f64,
}

impl NobuLooper {
    /// A silent engine at `rate` (use [`set_rate`] when the rate is known better later).
    pub fn new(rate: f64) -> NobuLooper {
        let mut dsp = NobuLooper {
            rate: 44_100.0,
            bpm: 120.0,
            step_len: 5512.5,
            playing: false,
            pattern: Pattern::default(),
            pending: None,
            step: 0,
            pos: 0.0,
            hist: Vec::new(),
            off: [0; 4],
            mask: [0; 4],
            n: 0,
            step_start: 0,
            prev_start: 0,
            prev_len: 1,
            on: [false; ROWS],
            ts_read: 0.0,
            ht_read: 0.0,
            lp1: [0.0; 2],
            lp2: [0.0; 2],
            lp_a: 0.0,
            lp_k: 0,
            mix: 0.0,
            mix_target: 0.0,
            mix_a: 0.001,
            hold: [0.0; 2],
            fade: 0,
            fade_len: 96,
            last_wet: [0.0; 2],
            grain: 1378.0,
            edge: 46.0,
            join: 96.0,
        };
        dsp.set_rate(rate);
        dsp
    }

    /// Makes the buffers for `rate`. Not the audio thread: the host calls it at initialize.
    /// A rate it already has keeps everything as it is.
    pub fn set_rate(&mut self, rate: f64) {
        if !rate.is_finite() || rate <= 0.0 {
            return;
        }
        self.rate = rate;
        self.fade_len = (JOIN * rate) as usize + 8;
        self.join = self.fade_len as f64;
        self.mix_a = (1.0 - (-1.0 / (MIX_GLIDE * rate)).exp()) as f32;
        let step = (MAX_STEP * rate) as u64;
        // Each stage reads no further back than it needs: stutter a step, reverse the step before
        // the current one too, the tape a step behind its slowing read, half-time half of one.
        let want = [
            step + 2 * self.fade_len as u64 + 64,
            2 * step + 2 * self.fade_len as u64 + 64,
            step + 2 * self.fade_len as u64 + 64,
            step / 2 + 2 * self.fade_len as u64 + 64,
        ];
        let mut off = 0;
        for (s, &w) in want.iter().enumerate() {
            self.off[s] = off;
            self.mask[s] = w.next_power_of_two().saturating_sub(1);
            off += self.mask[s] as usize + 1;
        }
        self.hist = vec![[0.0; 2]; off];
    }

    /// The tempo in beats per minute; the step length follows at the next boundary.
    pub fn set_tempo(&mut self, bpm: f64) {
        if bpm.is_finite() && bpm > 0.0 {
            self.bpm = bpm;
        }
    }

    /// The pattern the sound plays. It takes its cells at the next step boundary (a step sequencer
    /// changes at the beat, not mid-step, which keeps the joins clean); its mix glides at once.
    pub fn set_pattern(&mut self, p: Pattern) {
        self.pending = Some(p);
        self.mix_target = p.mix.clamp(0.0, 1.0);
    }

    /// The pattern in effect (the pending one not yet swapped in is the editor's to know, not the
    /// sound's).
    pub fn pattern(&self) -> Pattern {
        self.pattern
    }

    /// The transport: `beats` is where the song is. A stop parks the effects (the sound passes
    /// through dry); a start or a jump lands on the bar `beats` is at, with the buffers emptied so
    /// nothing of the old position plays. The host calls this when the transport changes, as it
    /// does for Pulp Filter.
    pub fn set_transport(&mut self, playing: bool, beats: f64) {
        self.playing = playing;
        // The step length of the new position.
        self.step_len = self.clamped_step_len();
        if playing {
            let sixteenths = (beats * 4.0).rem_euclid(STEPS as f64);
            self.step = (sixteenths.floor() as usize).min(STEPS - 1);
            self.pos = (sixteenths - sixteenths.floor()) * self.step_len;
            self.step_start = self.n.saturating_sub(self.pos as u64);
        } else {
            self.step = 0;
            self.pos = 0.0;
            self.step_start = self.n;
        }
        // Nothing of where the sound was: the old position's audio must not play at the new one.
        self.hist.fill([0.0; 2]);
        self.prev_start = self.step_start;
        self.prev_len = 1;
        self.apply_step();
        // The dry path and the effects' onset join over a couple of milliseconds.
        self.hold = self.last_wet;
        self.fade = self.fade_len;
    }

    /// Where the pattern is: the step (0..16) and its fraction, as the editor's playhead shows it.
    pub fn position(&self) -> u32 {
        let frac = if self.playing {
            (self.pos / self.step_len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        ((self.step as u32) << 16) | (frac * 65535.0) as u32
    }

    /// Plays a block: `l` and `r` in place, planar. No allocation, no lock, one `f32` pass.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(r.len());
        for i in 0..n {
            let out = self.sample([l[i], r[i]]);
            l[i] = out[0];
            r[i] = out[1];
        }
    }

    fn clamped_step_len(&self) -> f64 {
        (60.0 / self.bpm / 4.0 * self.rate).clamp(MIN_STEP, MAX_STEP * self.rate)
    }

    fn sample(&mut self, x: [f32; 2]) -> [f32; 2] {
        let n = self.n;
        self.n = n.wrapping_add(1);
        self.write(0, n, x);
        let mut y = x;
        if self.playing {
            if self.pos >= self.step_len {
                self.boundary(n);
            }
            let p = self.pos;
            self.pos += 1.0;
            // Stutter: the step's first slice replayed, four to a step, windowed so the replay
            // fades in and out of the live signal at each grain's edge.
            if self.on[STUTTER] {
                let g0 = p % self.grain;
                let src = (self.step_start as f64 + g0) as u64;
                let s = self.read(0, src);
                let win = ((g0 / self.edge).min(1.0) * ((self.grain - g0) / self.edge).min(1.0)) as f32;
                y = [x[0] * (1.0 - win) + s[0] * win, x[1] * (1.0 - win) + s[1] * win];
            }
            self.write(1, n, y);
            // Reverse: the previous step, backwards.
            if self.on[REVERSE] {
                let q = self.prev_len - 1 - (p as u64).min(self.prev_len - 1);
                y = self.read(1, self.prev_start + q);
            }
            self.write(2, n, y);
            // Tape stop: the read slows to a stop over the step and the sound freezes with it.
            if self.on[TAPE] {
                self.ts_read += tape_rate((p / self.step_len).min(1.0));
                y = self.read_frac(2, self.ts_read);
            }
            self.write(3, n, y);
            // Half-time: the read at half speed, an octave down.
            if self.on[HALF] {
                self.ht_read += 0.5;
                y = self.read_frac(3, self.ht_read);
            }
            // Gate: two pulses to a step, 60% on, their edges crossed over.
            if self.on[GATE] {
                let pulse = (self.step_len / 2.0).max(8.0);
                let q = p % pulse;
                let on_len = pulse * 0.6;
                let edge = self.join.min(on_len / 4.0).max(1.0);
                let env = if q < on_len {
                    (q / edge).min((on_len - q) / edge).min(1.0) as f32
                } else {
                    0.0
                };
                y = [y[0] * env, y[1] * env];
            }
            // Low-pass: the sweep's coefficient every few samples; the poles always run, so they
            // are warm when the filter comes on.
            if self.on[LOWPASS] {
                if self.lp_k <= 0 {
                    let t = (p / self.step_len).min(1.0);
                    let f = (LP_HI * (LP_LO / LP_HI).powf(t)).clamp(30.0, 0.45 * self.rate);
                    self.lp_a = (1.0 - (-std::f64::consts::TAU * f / self.rate).exp()) as f32;
                    self.lp_k = 32;
                }
                self.lp_k -= 1;
                self.lp1 = [
                    self.lp1[0] + self.lp_a * (y[0] - self.lp1[0]),
                    self.lp1[1] + self.lp_a * (y[1] - self.lp1[1]),
                ];
                self.lp2 = [
                    self.lp2[0] + self.lp_a * (self.lp1[0] - self.lp2[0]),
                    self.lp2[1] + self.lp_a * (self.lp1[1] - self.lp2[1]),
                ];
                y = self.lp2;
            }
        }
        // The join: what the wet path plays is held and crossed over to what it now plays.
        if self.fade > 0 {
            let t = 1.0 - self.fade as f32 / self.fade_len as f32;
            self.fade -= 1;
            y = [
                self.hold[0] + (y[0] - self.hold[0]) * t,
                self.hold[1] + (y[1] - self.hold[1]) * t,
            ];
        }
        self.last_wet = y;
        // Dry / wet, gliding.
        self.mix += (self.mix_target - self.mix) * self.mix_a;
        [
            x[0] * (1.0 - self.mix) + y[0] * self.mix,
            x[1] * (1.0 - self.mix) + y[1] * self.mix,
        ]
    }

    /// The step boundary at `n`, the first sample of the new step.
    fn boundary(&mut self, n: u64) {
        let old = self.mask_of_step(self.step);
        if let Some(p) = self.pending.take() {
            self.pattern = p;
        }
        // The step that just ended, for reverse to read.
        self.prev_start = self.step_start;
        self.prev_len = n - self.step_start;
        self.pos -= self.step_len;
        self.step = (self.step + 1) % STEPS;
        self.step_start = n;
        self.step_len = self.clamped_step_len();
        self.apply_step();
        let new = self.mask_of_step(self.step);
        // A join wherever the wet path jumps: the effects changing, or one that replays the past
        // starting over. Stutter needs none — its replay is windowed in and out — but it changes
        // with the grid anyway.
        let timed = (1 << REVERSE) | (1 << TAPE) | (1 << HALF);
        if old != new || (old | new) & timed != 0 {
            self.hold = self.last_wet;
            self.fade = self.fade_len;
        }
    }

    /// Sets up the current step's effects and their starting points.
    fn apply_step(&mut self) {
        for (r, on) in self.on.iter_mut().enumerate() {
            *on = self.playing && self.pattern.on(r, self.step);
        }
        let step = self.step_start as f64;
        self.ts_read = step - 1.0;
        self.ht_read = step - 1.0;
        self.lp_k = 0;
        self.grain = (self.step_len / 4.0).max(4.0);
        self.edge = (EDGE * self.rate).min(self.grain / 4.0).max(1.0);
    }

    /// The effects on at `step`, as a bit per row.
    fn mask_of_step(&self, step: usize) -> u32 {
        let mut m = 0;
        for r in 0..ROWS {
            m |= (self.pattern.on(r, step) as u32) << r;
        }
        m
    }

    /// Writes `v` at counter `n` of stage `s`'s ring buffer.
    fn write(&mut self, s: usize, n: u64, v: [f32; 2]) {
        self.hist[self.off[s] + (n & self.mask[s]) as usize] = v;
    }

    /// Reads stage `s`'s ring buffer at counter `n`.
    fn read(&self, s: usize, n: u64) -> [f32; 2] {
        self.hist[self.off[s] + (n & self.mask[s]) as usize]
    }

    /// Reads stage `s`'s ring buffer at the fractional counter `n`, straight between the two
    /// samples it falls on.
    fn read_frac(&self, s: usize, n: f64) -> [f32; 2] {
        let i = n.floor();
        let t = (n - i) as f32;
        let a = self.read(s, i as u64);
        let b = self.read(s, i as u64 + 1);
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempo_scaling() {
        let mut dsp = NobuLooper::new(44100.0);
        dsp.set_tempo(120.0);
        let step_len = dsp.clamped_step_len();
        // At 120 BPM, 16th note = 60/120/4 = 0.125s = 5512.5 samples at 44.1kHz
        assert!((step_len - 5512.5).abs() < 1.0);

        dsp.set_tempo(60.0);
        let step_len = dsp.clamped_step_len();
        // At 60 BPM, 16th note = 60/60/4 = 0.25s = 11025 samples at 44.1kHz
        assert!((step_len - 11025.0).abs() < 1.0);

        dsp.set_tempo(240.0);
        let step_len = dsp.clamped_step_len();
        // At 240 BPM, 16th note = 60/240/4 = 0.0625s = 2756.25 samples at 44.1kHz
        assert!((step_len - 2756.25).abs() < 1.0);
    }

    #[test]
    fn step_advancement() {
        let mut dsp = NobuLooper::new(44100.0);
        dsp.set_tempo(120.0);
        dsp.set_pattern(Pattern::bits([0xFFFF; ROWS], 1.0)); // all effects on
        dsp.set_transport(true, 0.0);

        // Process one step worth of samples + 1 to trigger boundary
        let step_len = dsp.clamped_step_len().ceil() as usize + 1;
        let mut l = vec![0.0; step_len];
        let mut r = vec![0.0; step_len];
        l[0] = 1.0; // impulse at start
        dsp.process(&mut l, &mut r);

        // After processing one step, we should be at step 1
        assert_eq!(dsp.step, 1);
        assert!(dsp.pos < dsp.step_len);

        // Process another step
        l[0] = 1.0;
        dsp.process(&mut l, &mut r);
        assert_eq!(dsp.step, 2);
    }

    #[test]
    fn pattern_swap_at_boundary() {
        let mut dsp = NobuLooper::new(44100.0);
        dsp.set_tempo(120.0);
        let mut pat1 = Pattern::default();
        pat1.set(STUTTER, 0, true);
        pat1.mix = 1.0;
        dsp.set_pattern(pat1);
        dsp.set_transport(true, 0.0);

        // Process one step + 1 to trigger boundary
        let step_len = dsp.clamped_step_len().ceil() as usize + 1;
        let mut l = vec![0.0; step_len];
        let mut r = vec![0.0; step_len];
        l[0] = 1.0;
        dsp.process(&mut l, &mut r);

        // Queue a new pattern
        let mut pat2 = Pattern::default();
        pat2.set(REVERSE, 1, true);
        pat2.mix = 0.5;
        dsp.set_pattern(pat2);

        // Process the next step - should swap pattern at boundary
        l[0] = 1.0;
        dsp.process(&mut l, &mut r);

        assert_eq!(dsp.step, 2);
        assert!(dsp.pattern.on(REVERSE, 1));
        assert!(!dsp.pattern.on(STUTTER, 1));
    }

    #[test]
    fn clamped_step_len_bounds() {
        let mut dsp = NobuLooper::new(44100.0);
        // Very slow tempo - should clamp to MAX_STEP (1 second)
        dsp.set_tempo(1.0);
        let step_len = dsp.clamped_step_len();
        assert!((step_len - MAX_STEP * 44100.0).abs() < 1.0);

        // Very fast tempo - should clamp to MIN_STEP (8 samples)
        dsp.set_tempo(100000.0);
        let step_len = dsp.clamped_step_len();
        assert!((step_len - MIN_STEP).abs() < 1.0);
    }
}
