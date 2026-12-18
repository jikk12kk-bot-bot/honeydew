//! Frequency Shifter (module type [`FREQ_SHIFTER`]), Honeydew's own effect (0.0.38): every frequency of the sound
//! moves by the same number of Hz, up or down. Unlike a pitch shift, the harmonics stop lining up, so a small shift
//! makes a slow phasing swirl, a larger one metallic, bell-like or detuned tones.
//!
//! **Params**, normalized, in this order (the saved one): 0 Enable, [`SHIFT`], [`MIX`], [`FEEDBACK`], [`STEREO`].
//! Post Gain, Mix and Wet Pan are the rack's too (`CommonModule`). The laws from `v`:
//! - Shift [`shift_hz`]: `±`[`MAX_HZ`]`·|2v − 1|³`, 0 Hz in the middle, fine near it.
//! - Mix `v`: `dry + v·(wet − dry)`.
//! - Feedback `0.9·v`: the shifted sound goes round again, each pass shifted once more (a barber-pole climb).
//! - Stereo `v`: the right side's shifting oscillator runs `180°·v` ahead of the left's, which widens the sound.
//!
//! **How.** Each side goes through a pair of allpass chains whose outputs are 90° apart over the audible range
//! (Olli Niemitalo's Hilbert pair), the analytic signal; turned by the shift's phase, its real part is the input
//! moved by the shift, the mirror image some 40 dB down. Nothing allocates while it runs.

use std::f64::consts::{PI, TAU};

use crate::biquad::flush;

/// The module type: Honeydew's own id, which a song file keeps apart from FL Studio Mobile's modules.
pub const FREQ_SHIFTER: u16 = 1011;

pub const SHIFT: usize = 1;
pub const MIX: usize = 2;
pub const FEEDBACK: usize = 3;
pub const STEREO: usize = 4;
/// Enable and the four above.
pub const PARAMS: usize = 5;

/// A new module's params: no shift, Mix 100 %, no feedback, no stereo offset.
pub const DEFAULTS: [f32; PARAMS] = [1.0, 0.5, 1.0, 0.0, 0.0];

/// The largest shift either way, Hz.
pub const MAX_HZ: f32 = 5000.0;
/// Feedback at its top.
const MAX_FEEDBACK: f32 = 0.9;

/// Shift's Hz for `v`: `±MAX_HZ·|2v − 1|³`.
pub fn shift_hz(v: f32) -> f32 {
    let x = 2.0 * v.clamp(0.0, 1.0) - 1.0;
    MAX_HZ * x * x * x
}

/// Shift's text: `+12.5 Hz`, `-440 Hz`, `0 Hz`.
pub fn shift_text(v: f32) -> String {
    let hz = shift_hz(v);
    let digits = match hz.abs() {
        a if a < 0.005 => return "0 Hz".to_string(),
        a if a < 10.0 => 2,
        a if a < 100.0 => 1,
        _ => 0,
    };
    format!("{hz:+.digits$} Hz")
}

/// The allpass coefficients of the two chains (squared as they run), 90° apart from about 15 Hz to 22 kHz at 48 kHz.
const REAL: [f64; 4] = [
    0.692_387_8,
    0.936_065_432_295_9,
    0.988_229_522_686,
    0.998_748_845_273_7,
];
const IMAG: [f64; 4] = [
    0.402_192_116_242_6,
    0.856_171_088_242,
    0.972_290_954_565_1,
    0.995_288_479_127_8,
];

/// Four second-order allpass sections in series.
#[derive(Clone, Copy, Default)]
struct Chain {
    /// Per section: the input one and two frames back, the output one and two frames back.
    x1: [f64; 4],
    x2: [f64; 4],
    y1: [f64; 4],
    y2: [f64; 4],
}

impl Chain {
    #[inline]
    fn run(&mut self, coefficients: &[f64; 4], mut x: f64) -> f64 {
        for (i, a) in coefficients.iter().enumerate() {
            let y = a * a * (x + self.y2[i]) - self.x2[i];
            // A silent tail is stored as 0, not left to decay into subnormals.
            let y = if y.abs() < 1e-30 { 0.0 } else { y };
            self.x2[i] = self.x1[i];
            self.x1[i] = x;
            self.y2[i] = self.y1[i];
            self.y1[i] = y;
            x = y;
        }
        x
    }
}

/// One side's analytic signal: the real chain one frame late, against the imaginary one.
#[derive(Clone, Copy, Default)]
struct Hilbert {
    real: Chain,
    imag: Chain,
    late: f64,
    /// The last output, for the feedback.
    out: f32,
}

impl Hilbert {
    #[inline]
    fn run(&mut self, x: f64) -> (f64, f64) {
        let real = self.late;
        self.late = self.real.run(&REAL, x);
        (real, self.imag.run(&IMAG, x))
    }
}

pub struct FreqShifterState {
    sample_rate: f32,
    /// The shift's phase step per frame, radians (negative shifts down).
    step: f64,
    /// The left oscillator's phase, radians in [0, 2π).
    phase: f64,
    /// The right one's lead, radians.
    lead: f64,
    mix: f32,
    feedback: f32,
    sides: [Hilbert; 2],
}

impl FreqShifterState {
    pub fn new(params: &[f32], sample_rate: f32) -> Self {
        let mut state = Self {
            sample_rate,
            step: 0.0,
            phase: 0.0,
            lead: 0.0,
            mix: 1.0,
            feedback: 0.0,
            sides: [Hilbert::default(); 2],
        };
        state.refresh(params, sample_rate);
        state
    }

    pub fn refresh(&mut self, params: &[f32], sample_rate: f32) {
        let v = |i: usize| {
            let x = params.get(i).copied().unwrap_or(DEFAULTS[i]);
            if x.is_finite() {
                x.clamp(0.0, 1.0)
            } else {
                DEFAULTS[i]
            }
        };
        if sample_rate > 0.0 {
            self.sample_rate = sample_rate;
        }
        self.step = TAU * f64::from(shift_hz(v(SHIFT))) / f64::from(self.sample_rate);
        self.mix = v(MIX);
        self.feedback = MAX_FEEDBACK * v(FEEDBACK);
        self.lead = PI * f64::from(v(STEREO));
    }

    pub fn reset(&mut self) {
        self.sides = [Hilbert::default(); 2];
        self.phase = 0.0;
    }

    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (sin_l, cos_l) = self.phase.sin_cos();
        let (sin_r, cos_r) = (self.phase + self.lead).sin_cos();
        let shift = |side: &mut Hilbert, x: f32, sin: f64, cos: f64| {
            let input = f64::from(x + self.feedback * side.out);
            let (real, imag) = side.run(input);
            let wet = flush((real * cos + imag * sin) as f32);
            side.out = wet;
            x + self.mix * (wet - x)
        };
        let [left, right] = &mut self.sides;
        let out = (shift(left, l, sin_l, cos_l), shift(right, r, sin_r, cos_r));
        self.phase = (self.phase + self.step).rem_euclid(TAU);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    /// `x`'s level at `hz` over its second half, by correlation (a full-scale sine reads 1).
    fn level_at(x: &[f32], hz: f64) -> f64 {
        let from = x.len() / 2;
        let (mut c, mut s) = (0.0f64, 0.0f64);
        for (i, &v) in x[from..].iter().enumerate() {
            let t = TAU * hz * (from + i) as f64 / f64::from(RATE);
            c += f64::from(v) * t.cos();
            s += f64::from(v) * t.sin();
        }
        2.0 * c.hypot(s) / (x.len() - from) as f64
    }

    /// Shift at `hz` Hz: the `v` whose law gives it.
    fn shift_v(hz: f32) -> f32 {
        let x = (hz / MAX_HZ).abs().cbrt() * hz.signum();
        0.5 + 0.5 * x
    }

    fn run(params: &[f32], hz: f64) -> Vec<f32> {
        let mut state = FreqShifterState::new(params, RATE);
        (0..RATE as usize / 2)
            .map(|i| {
                let x = (TAU * hz * i as f64 / f64::from(RATE)).sin() as f32;
                state.process_frame(x, x).0
            })
            .collect()
    }

    #[test]
    fn the_law_is_zero_in_the_middle_and_the_most_at_the_ends() {
        assert_eq!(shift_hz(0.5), 0.0);
        assert_eq!(shift_hz(1.0), MAX_HZ);
        assert_eq!(shift_hz(0.0), -MAX_HZ);
        assert_eq!(shift_text(0.5), "0 Hz");
        assert!((shift_hz(shift_v(200.0)) - 200.0).abs() < 0.01);
    }

    #[test]
    fn a_tone_moves_by_the_shift_with_its_mirror_far_down() {
        for (tone, hz) in [(1000.0, 200.0f32), (5000.0, -300.0), (100.0, 50.0)] {
            let mut params = DEFAULTS;
            params[SHIFT] = shift_v(hz);
            let out = run(&params, tone);
            let moved = level_at(&out, tone + f64::from(hz));
            let mirror = level_at(&out, (tone - f64::from(hz)).abs());
            assert!(moved > 0.95 && moved < 1.05, "{tone} by {hz}: {moved}");
            assert!(mirror < 0.03, "{tone} by {hz}: mirror {mirror}");
        }
    }

    #[test]
    fn mix_zero_and_no_shift_leave_the_sound_alone() {
        let mut params = DEFAULTS;
        params[SHIFT] = shift_v(300.0);
        params[MIX] = 0.0;
        let out = run(&params, 1000.0);
        assert!((level_at(&out, 1000.0) - 1.0).abs() < 1e-3);
        let out = run(&DEFAULTS, 1000.0);
        assert!((level_at(&out, 1000.0) - 1.0).abs() < 0.02);
    }
}
