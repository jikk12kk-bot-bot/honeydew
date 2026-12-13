//! Spectral Ducker (module type [`SPECTRAL_DUCKER`]), Honeydew's own effect: frequency-selective sidechain ducking.
//! The sidechain (say the bass) is read as a spectrum, and the audio (say the piano) is turned down in each narrow band
//! by how loud the key is in that same band at that moment: a low bass note ducks only the lows, a higher one higher,
//! low and mid content both. No band is fixed; the cut follows the key's frequencies as they move.
//!
//! **Params**, normalized, in this order (the saved one): 0 Enable, [`AMOUNT`], [`OLD_ATTACK`], [`RELEASE`], [`LOW`],
//! [`HIGH`], [`ATTACK`]. Post Gain, Mix and Wet Pan are the rack's (`CommonModule`). The laws from `v`:
//! - Amount `60v` dB, the most a band comes down: where the key reads [`FULL_DB`] or more in a band, that band comes
//!   down by all of it; under [`QUIET_DB`] not at all; in between in proportion (dB for dB).
//! - Attack −20 to 100 ms ([`attack_ms`]), Release `10·100^v` ms (10–1000), each band's cut's ballistics. Below 0 ms
//!   the cut is at once and the audio waits that long for the key (lookahead, which the engine's delay compensation
//!   lines the rest of the song up with): the cut lands as the key does, or before.
//! - Low and High `20·1000^v` Hz, the range it works in (by default the whole range); outside it nothing is touched.
//!
//! **No sidechain, no change.** Without a key ([`SpectralDuckerState::process_frame`] with `None`) the audio passes
//! exactly as it came, whatever the params.
//!
//! **Detection.** The key's mid `(L + R)/2` through a periodic-Hann [`FRAME`]-point FFT every [`HOP`] samples,
//! normalised as the Analyzer's (`2/Σw`, a full-scale sine reads 0 dB). Each of [`BANDS`] bands, 1/10 octave apart
//! from 20 Hz, takes the loudest bin under it.
//!
//! **No latency.** The audio itself never goes through the FFT: it runs through a cascade of minimum-phase peaking
//! filters, one per band (RBJ bells 1/10 octave wide), each at minus its band's cut, a band's cut giving back half of
//! what its neighbours' bells already cut there (as Spectral Ceiling's). A band at 0 dB is the identity, exactly, and
//! skipped; so the output is not delayed, live or rendered, unless Attack is negative (above).
//!
//! Nothing allocates while it runs: [`SpectralDuckerState::new`] makes every buffer.

use crate::biquad::flush;
use crate::slicer::fft;

/// The module type: Honeydew's own id, which a song file keeps apart from the song format's modules.
pub const SPECTRAL_DUCKER: u16 = 1010;

pub const AMOUNT: usize = 1;
/// Attack before 0.0.31 (`100^v` ms, 0 at the bottom): only an older save's upgrade reads it ([`upgrade_attack`]).
pub const OLD_ATTACK: usize = 2;
pub const RELEASE: usize = 3;
pub const LOW: usize = 4;
pub const HIGH: usize = 5;
/// Attack since 0.0.31, down to −20 ms ([`attack_ms`]).
pub const ATTACK: usize = 6;
/// Enable and the six above.
pub const PARAMS: usize = 7;

/// A new module's params: Amount 15 dB, Attack 5 ms, Release 100 ms, Low 20 Hz, High 20 kHz.
pub const DEFAULTS: [f32; PARAMS] = [1.0, 0.25, 0.349_485, 0.5, 0.0, 1.0, ATTACK_5_MS];

/// Attack 5 ms in the 0.0.31 law: `¼ + ¾·ln 5/ln 100`.
pub const ATTACK_5_MS: f32 = 0.512_114;

/// A band's key level, dB, from which it is cut by all of Amount, and under which not at all.
pub const FULL_DB: f32 = -12.0;
pub const QUIET_DB: f32 = -60.0;

/// The detector's FFT size and hop, samples (the Analyzer's size).
pub const FRAME: usize = 2048;
pub const HOP: usize = 256;
const BINS: usize = FRAME / 2 + 1;
/// The bands: 1/10 octave apart from [`LOWEST_HZ`], up to 20.48 kHz.
pub const BANDS: usize = 101;
pub const LOWEST_HZ: f32 = 20.0;
pub const BANDS_PER_OCTAVE: f32 = 10.0;
/// The cuts glide toward the detector's every this many samples, and the filters follow.
const TICK: usize = 32;
/// The floor of a level, dB.
pub const FLOOR_DB: f32 = -120.0;
/// A band's filter state under this is silence: the band rests.
const QUIET: f64 = 1e-18;
/// The display's levels fall this fast, dB/s.
const FALL_DB_S: f32 = 40.0;
/// A bell's cut 1, 2 and 3 bands away, as a share of its cut at its centre (dB), and how much of the neighbours' share
/// a band's cut gives back.
const SPREAD: [f64; 3] = [0.2277, 0.0743, 0.0349];
const GIVE_BACK: f64 = 0.5;

/// Band `k`'s centre, Hz.
pub fn band_hz(k: usize) -> f32 {
    LOWEST_HZ * 2f32.powf(k as f32 / BANDS_PER_OCTAVE)
}

/// One band: its bins, its filter and its cut.
#[derive(Clone, Copy)]
struct Band {
    /// The detector bins it reads, inclusive.
    lo: usize,
    hi: usize,
    /// Below Nyquist's margin and inside Low…High.
    live: bool,
    cos: f64,
    alpha: f64,
    /// The cut the detector asks for, and the one now (both dB, positive).
    target: f64,
    env: f64,
    /// The bell's normalized coefficients (`b1 = a1`).
    b0: f64,
    b1: f64,
    b2: f64,
    a2: f64,
    /// The transposed direct form II states, per channel.
    s: [[f64; 2]; 2],
}

impl Band {
    const REST: Self = Self {
        lo: 1,
        hi: 1,
        live: false,
        cos: 1.0,
        alpha: 0.0,
        target: 0.0,
        env: 0.0,
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a2: 0.0,
        s: [[0.0; 2]; 2],
    };

    /// The bell at minus the cut now: identity at 0 dB, exactly.
    fn set_gain(&mut self) {
        let a = 10f64.powf(-self.env / 40.0);
        let a0 = 1.0 + self.alpha / a;
        self.b0 = (1.0 + self.alpha * a) / a0;
        self.b1 = -2.0 * self.cos / a0;
        self.b2 = (1.0 - self.alpha * a) / a0;
        self.a2 = (1.0 - self.alpha / a) / a0;
    }

    fn quiet(&self) -> bool {
        self.s.iter().flatten().all(|s| s.abs() < QUIET)
    }

    #[inline]
    fn run(&mut self, c: usize, x: f64) -> f64 {
        let s = &mut self.s[c];
        let y = self.b0.mul_add(x, s[0]);
        s[0] = self.b1.mul_add(x - y, s[1]);
        s[1] = self.b2 * x - self.a2 * y;
        y
    }
}

/// Spectral Ducker's state.
pub struct SpectralDuckerState {
    rate: f32,
    /// The last [`FRAME`] key mids, a ring whose oldest is at `at`.
    input: Box<[f32]>,
    at: usize,
    /// Samples since the last detector frame, and since the last tick.
    hop_count: usize,
    tick_count: usize,
    window: Box<[f64]>,
    re: Box<[f64]>,
    im: Box<[f64]>,
    bands: Box<[Band]>,
    /// Each band's cut as the detector asks for it, before the neighbours' share comes off.
    asked: Box<[f64]>,
    /// The bands that run this tick, in order, and how many.
    active: Box<[usize]>,
    active_len: usize,
    /// Each band's key level for the display, dB, falling at [`FALL_DB_S`].
    shown: Box<[f32]>,
    norm: f64,
    amount: f32,
    attack: f64,
    release: f64,
    low: f32,
    high: f32,
    /// Whether the last frame had a key: without one it rests, cleared.
    keyed: bool,
    /// The audio's wait at a negative attack.
    look: Lookahead,
}

impl SpectralDuckerState {
    pub fn new(params: &[f32], sample_rate: f32) -> Self {
        let n = FRAME as f64;
        let window: Box<[f64]> = (0..FRAME)
            .map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n).cos())
            .collect();
        let norm = 2.0 / window.iter().sum::<f64>();
        let mut state = Self {
            rate: 0.0,
            input: vec![0.0; FRAME].into(),
            at: 0,
            hop_count: 0,
            tick_count: 0,
            window,
            re: vec![0.0; FRAME].into(),
            im: vec![0.0; FRAME].into(),
            bands: vec![Band::REST; BANDS].into(),
            asked: vec![0.0; BANDS].into(),
            active: vec![0; BANDS].into(),
            active_len: 0,
            shown: vec![FLOOR_DB; BANDS].into(),
            norm,
            amount: 15.0,
            attack: 1.0,
            release: 1.0,
            low: 20.0,
            high: 20_000.0,
            keyed: false,
            look: Lookahead::new(),
        };
        state.refresh(params, sample_rate);
        state
    }

    /// Takes the params (and, when it changed, the rate). Running cuts and filters carry on.
    pub fn refresh(&mut self, params: &[f32], sample_rate: f32) {
        let v = |i: usize| {
            let x = params.get(i).copied().unwrap_or(DEFAULTS[i]);
            if x.is_finite() {
                x.clamp(0.0, 1.0)
            } else {
                DEFAULTS[i]
            }
        };
        self.amount = 60.0 * v(AMOUNT);
        let ms = |ms: f32| f64::from(ms) * 1e-3 * f64::from(sample_rate);
        let coefficient = |samples: f64| 1.0 - (-(TICK as f64) / samples.max(1.0)).exp();
        let attack = attack_ms(v(ATTACK));
        self.attack = coefficient(ms(attack));
        self.look.set(ms(-attack));
        self.release = coefficient(ms(10.0 * 100f32.powf(v(RELEASE))));
        self.low = 20.0 * 1000f32.powf(v(LOW));
        self.high = 20.0 * 1000f32.powf(v(HIGH));
        if sample_rate != self.rate {
            self.rate = sample_rate;
            self.place_bands();
        }
        let (low, high) = (self.low.min(self.high), self.low.max(self.high));
        let top = 0.45 * sample_rate;
        let edge = 2f32.powf(0.5 / BANDS_PER_OCTAVE);
        for (k, band) in self.bands.iter_mut().enumerate() {
            let hz = band_hz(k);
            band.live = hz * edge < top && (low * 0.999..=high * 1.001).contains(&hz);
            if !band.live {
                band.target = 0.0;
            }
        }
    }

    /// The bands' bins and filter constants at [`Self::rate`].
    fn place_bands(&mut self) {
        let rate = f64::from(self.rate);
        let bin_hz = rate / FRAME as f64;
        let half = 2f64.powf(0.5 / f64::from(BANDS_PER_OCTAVE));
        let width = 1.0 / f64::from(BANDS_PER_OCTAVE);
        for (k, band) in self.bands.iter_mut().enumerate() {
            let hz = f64::from(band_hz(k));
            let nearest = ((hz / bin_hz).round() as usize).clamp(1, BINS - 1);
            let lo = ((hz / half / bin_hz).ceil() as usize).clamp(1, BINS - 1);
            let hi = ((hz * half / bin_hz).floor() as usize).clamp(1, BINS - 1);
            (band.lo, band.hi) = if lo <= hi {
                (lo, hi)
            } else {
                (nearest, nearest)
            };
            let w0 = (std::f64::consts::TAU * hz / rate).min(0.99 * std::f64::consts::PI);
            let sin = w0.sin();
            band.cos = w0.cos();
            band.alpha = sin * (std::f64::consts::LN_2 / 2.0 * width * w0 / sin).sinh();
            band.set_gain();
        }
    }

    /// Silence: no cut, no filter memory, no audio waiting.
    pub fn reset(&mut self) {
        self.rest();
        self.look.clear();
    }

    /// No cut and no filter memory; the audio waiting for a negative attack plays on.
    fn rest(&mut self) {
        self.input.fill(0.0);
        (self.at, self.hop_count, self.tick_count) = (0, 0, 0);
        for band in self.bands.iter_mut() {
            (band.target, band.env, band.s) = (0.0, 0.0, [[0.0; 2]; 2]);
            band.set_gain();
        }
        self.asked.fill(0.0);
        self.active_len = 0;
        self.shown.fill(FLOOR_DB);
    }

    /// How late the audio comes out, frames: the lookahead of a negative attack.
    pub fn latency(&self) -> usize {
        self.look.delay
    }

    /// The deepest band's cut now, dB (positive), for the meter.
    pub fn reduction_db(&self) -> f32 {
        self.bands.iter().fold(0.0f64, |a, b| a.max(b.env)) as f32
    }

    /// For the display: each band's key level (dB), then each band's cut now (dB, positive). `out` holds `2·BANDS`.
    pub fn view(&self, out: &mut [f32]) {
        let (levels, cuts) = out.split_at_mut(BANDS);
        levels.copy_from_slice(&self.shown);
        for (c, band) in cuts.iter_mut().zip(self.bands.iter()) {
            *c = band.env as f32;
        }
    }

    /// One frame of `l` and `r` in, ducked where `key` (left, right) is loud; without a key, the frame unchanged.
    pub fn process_frame(&mut self, l: f32, r: f32, key: Option<(f32, f32)>) -> (f32, f32) {
        let (l, r) = self.look.run(l, r);
        let Some((key_l, key_r)) = key else {
            if self.keyed {
                self.keyed = false;
                self.rest();
            }
            return (l, r);
        };
        self.keyed = true;
        self.input[self.at] = 0.5 * (key_l + key_r);
        self.at = (self.at + 1) % FRAME;
        self.hop_count += 1;
        if self.hop_count == HOP {
            self.hop_count = 0;
            self.detect();
        }
        if self.tick_count == 0 {
            self.tick();
        }
        self.tick_count = (self.tick_count + 1) % TICK;
        if self.active_len == 0 {
            return (l, r);
        }
        let (mut y_l, mut y_r) = (f64::from(l), f64::from(r));
        for &k in &self.active[..self.active_len] {
            let band = &mut self.bands[k];
            y_l = band.run(0, y_l);
            y_r = band.run(1, y_r);
        }
        (flush(y_l as f32), flush(y_r as f32))
    }

    /// The cuts glide toward the detector's; the bands that cut, or still ring, run.
    fn tick(&mut self) {
        self.active_len = 0;
        for (k, band) in self.bands.iter_mut().enumerate() {
            let before = band.env;
            let speed = if band.target > band.env {
                self.attack
            } else {
                self.release
            };
            band.env += (band.target - band.env) * speed;
            if band.target == 0.0 && band.env < 1e-4 {
                band.env = 0.0;
            }
            if band.env != before {
                band.set_gain();
            }
            if band.env > 0.0 || !band.quiet() {
                self.active[self.active_len] = k;
                self.active_len += 1;
            } else {
                band.s = [[0.0; 2]; 2];
            }
        }
    }

    /// The last [`FRAME`] key mids through the FFT: each band's key level, and the cut it asks for.
    fn detect(&mut self) {
        for i in 0..FRAME {
            self.re[i] = f64::from(self.input[(self.at + i) % FRAME]) * self.window[i];
        }
        self.im.fill(0.0);
        fft(&mut self.re, &mut self.im);
        // Each bin's level, dB, kept in `re`.
        for (re, im) in self.re[1..BINS].iter_mut().zip(&self.im[1..BINS]) {
            let magnitude = (re.hypot(*im) * self.norm).max(1e-6);
            *re = (20.0 * magnitude.log10()).max(f64::from(FLOOR_DB));
        }
        let fall = FALL_DB_S * HOP as f32 / self.rate;
        let span = FULL_DB - QUIET_DB;
        let bands = self.bands.iter().zip(self.shown.iter_mut());
        for ((band, shown), asked) in bands.zip(self.asked.iter_mut()) {
            let level = self.re[band.lo..=band.hi]
                .iter()
                .fold(f64::NEG_INFINITY, |a, &b| a.max(b)) as f32;
            *shown = level.max(*shown - fall).max(FLOOR_DB);
            let share = ((level - QUIET_DB) / span).clamp(0.0, 1.0);
            *asked = if band.live {
                f64::from(self.amount * share)
            } else {
                0.0
            };
        }
        for (k, band) in self.bands.iter_mut().enumerate() {
            let mut shared = 0.0;
            for (d, &share) in SPREAD.iter().enumerate() {
                let d = d + 1;
                let below = k.checked_sub(d).map_or(0.0, |j| self.asked[j]);
                let above = self.asked.get(k + d).copied().unwrap_or(0.0);
                shared += share * (below + above);
            }
            band.target = GIVE_BACK.mul_add(-shared, self.asked[k]).max(0.0);
        }
    }
}

/// The longest lookahead, ms: Attack's bottom.
pub const LOOKAHEAD_MS: f32 = 20.0;

/// Attack in ms from its normalized value (0.0.31; Spectral Ceiling's too): −20 ms at the bottom up to 0 ms at a fifth
/// (a negative attack: the cut is at once, the audio waits that long), 0 ms up to a quarter, then `100^((v − ¼)/¾)` (1
/// to 100 ms).
pub fn attack_ms(v: f32) -> f32 {
    if v < 0.2 {
        -LOOKAHEAD_MS * (1.0 - v / 0.2)
    } else if v <= 0.25 {
        0.0
    } else {
        100f32.powf((v - 0.25) / 0.75)
    }
}

/// [`attack_ms`]'s text: "−12.5 ms", "0 ms", "5.0 ms".
pub fn attack_text(v: f32) -> String {
    let ms = attack_ms(v.clamp(0.0, 1.0));
    if ms == 0.0 {
        "0 ms".to_owned()
    } else if ms < 0.0 {
        format!("\u{2212}{:.1} ms", -ms)
    } else {
        format!("{ms:.1} ms")
    }
}

/// An Attack saved before 0.0.31 (`100^v` ms, 0 ms at the bottom) in the 0.0.31 law, the same time.
pub fn upgrade_attack(old: f32) -> f32 {
    let old = if old.is_finite() {
        old.clamp(0.0, 1.0)
    } else {
        0.349_485
    };
    if old <= 0.0 {
        0.225
    } else {
        0.75f32.mul_add(old, 0.25)
    }
}

/// Brings `params` read from a save that held `saved` of them up to date: one from before 0.0.31 had its Attack at
/// `old` in the old law.
pub fn upgrade(params: &mut [f32], saved: usize, old: usize, new: usize) {
    if saved <= new && params.len() > new.max(old) {
        params[new] = upgrade_attack(params[old]);
    }
}

/// The most lookahead frames: 20 ms at 192 kHz.
pub(crate) const LOOK_FRAMES: usize = 4096;

/// A negative attack's wait: the audio `delay` frames late (Spectral Ceiling's too).
pub(crate) struct Lookahead {
    left: Box<[f32]>,
    right: Box<[f32]>,
    at: usize,
    pub(crate) delay: usize,
}

impl Lookahead {
    pub(crate) fn new() -> Self {
        Self {
            left: vec![0.0; LOOK_FRAMES].into(),
            right: vec![0.0; LOOK_FRAMES].into(),
            at: 0,
            delay: 0,
        }
    }

    /// `frames` of wait (rounded; none for 0 or less).
    pub(crate) fn set(&mut self, frames: f64) {
        self.delay = if frames > 0.0 {
            (frames.round() as usize).min(LOOK_FRAMES - 1)
        } else {
            0
        };
    }

    pub(crate) fn clear(&mut self) {
        self.left.fill(0.0);
        self.right.fill(0.0);
    }

    #[inline]
    pub(crate) fn run(&mut self, l: f32, r: f32) -> (f32, f32) {
        if self.delay == 0 {
            return (l, r);
        }
        self.left[self.at] = l;
        self.right[self.at] = r;
        let from = (self.at + LOOK_FRAMES - self.delay) % LOOK_FRAMES;
        self.at = (self.at + 1) % LOOK_FRAMES;
        (self.left[from], self.right[from])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn sine(hz: f32, amplitude: f32, i: usize) -> f32 {
        amplitude * (std::f32::consts::TAU * hz * i as f32 / RATE).sin()
    }

    /// Runs `input` keyed by `key` (none: no sidechain) through a module at `params`; the output.
    fn run(params: &[f32], input: &[f32], key: Option<&[f32]>) -> Vec<f32> {
        let mut state = SpectralDuckerState::new(params, RATE);
        (input.iter().enumerate())
            .map(|(i, &x)| state.process_frame(x, x, key.map(|k| (k[i], k[i]))).0)
            .collect()
    }

    /// `x`'s level at `hz` over its last half second, by correlation.
    fn level_at(x: &[f32], hz: f64) -> f64 {
        let at = x.len() - RATE as usize / 2;
        let (mut c, mut s) = (0.0f64, 0.0f64);
        for (i, &v) in x[at..].iter().enumerate() {
            let t = std::f64::consts::TAU * hz * (at + i) as f64 / f64::from(RATE);
            c += f64::from(v) * t.cos();
            s += f64::from(v) * t.sin();
        }
        c.hypot(s)
    }

    /// A piano stand-in: a quiet 100 Hz and a quiet 1600 Hz tone.
    fn piano() -> Vec<f32> {
        (0..2 * RATE as usize)
            .map(|i| sine(100.0, 0.1, i) + sine(1600.0, 0.1, i))
            .collect()
    }

    fn change_db(output: &[f32], input: &[f32], hz: f64) -> f64 {
        20.0 * (level_at(output, hz) / level_at(input, hz)).log10()
    }

    #[test]
    fn without_a_key_nothing_changes_at_all() {
        let input = piano();
        assert_eq!(run(&DEFAULTS, &input, None), input);
    }

    #[test]
    fn a_silent_key_changes_nothing_either() {
        let input = piano();
        let silence = vec![0.0; input.len()];
        assert_eq!(run(&DEFAULTS, &input, Some(&silence)), input);
    }

    #[test]
    fn a_low_key_ducks_only_the_lows() {
        let input = piano();
        let bass: Vec<f32> = (0..input.len()).map(|i| sine(100.0, 0.5, i)).collect();
        let output = run(&DEFAULTS, &input, Some(&bass));
        let low = change_db(&output, &input, 100.0);
        let high = change_db(&output, &input, 1600.0);
        assert!(low < -6.0, "100 Hz only came down {low} dB");
        assert!(high.abs() < 0.3, "1600 Hz changed by {high} dB");
    }

    #[test]
    fn a_higher_key_ducks_higher() {
        let input = piano();
        let lead: Vec<f32> = (0..input.len()).map(|i| sine(1600.0, 0.5, i)).collect();
        let output = run(&DEFAULTS, &input, Some(&lead));
        let low = change_db(&output, &input, 100.0);
        let high = change_db(&output, &input, 1600.0);
        assert!(high < -6.0, "1600 Hz only came down {high} dB");
        assert!(low.abs() < 0.3, "100 Hz changed by {low} dB");
    }

    #[test]
    fn outside_low_to_high_nothing_is_ducked() {
        let input = piano();
        let bass: Vec<f32> = (0..input.len()).map(|i| sine(100.0, 0.5, i)).collect();
        let mut params = DEFAULTS;
        params[LOW] = (1000f32 / 20.0).log10() / 3.0;
        let output = run(&params, &input, Some(&bass));
        let low = change_db(&output, &input, 100.0);
        assert!(low.abs() < 0.3, "100 Hz changed by {low} dB");
    }

    #[test]
    fn the_module_ducks_by_its_key_and_passes_without_one() {
        use crate::{AudioEffect, ProcessContext};
        assert!(crate::takes_key(SPECTRAL_DUCKER));
        let context = ProcessContext {
            sample_rate: RATE,
            tempo_bpm: 120.0,
            start_beat: 0.0,
            playing: true,
        };
        let input = piano();
        let bass: Vec<f32> = (0..input.len()).map(|i| sine(100.0, 0.5, i)).collect();
        let run = |key: Option<&[f32]>| {
            let mut effect = AudioEffect::new(SPECTRAL_DUCKER, RATE).unwrap();
            assert_eq!(effect.latency_samples(), 0);
            let (mut left, mut right) = (input.clone(), input.clone());
            for start in (0..input.len()).step_by(480) {
                let block = start..(start + 480).min(input.len());
                let key = key.map(|k| (&k[block.clone()], &k[block.clone()]));
                let (l, r) = (&mut left[block.clone()], &mut right[block]);
                effect.process_keyed(l, r, key, context).unwrap();
            }
            left
        };
        let plain = run(None);
        for (a, b) in plain.iter().zip(&input) {
            assert!((a - b).abs() < 1e-6);
        }
        let ducked = run(Some(&bass));
        assert!(change_db(&ducked, &input, 100.0) < -6.0);
    }

    #[test]
    fn the_attack_law_reaches_twenty_ms_ahead() {
        assert_eq!(attack_ms(0.0), -20.0);
        assert!((attack_ms(0.1) + 10.0).abs() < 1e-4);
        assert_eq!(attack_ms(0.22), 0.0);
        assert!((attack_ms(1.0) - 100.0).abs() < 1e-3);
        assert!((attack_ms(ATTACK_5_MS) - 5.0).abs() < 1e-3);
        assert!((attack_ms(DEFAULTS[ATTACK]) - 5.0).abs() < 1e-3);
        assert_eq!(attack_text(0.22), "0 ms");
    }

    #[test]
    fn an_old_attack_keeps_its_time() {
        assert_eq!(attack_ms(upgrade_attack(0.0)), 0.0);
        for old in [0.1f32, 0.349_485, 0.8, 1.0] {
            let was = 100f32.powf(old);
            let now = attack_ms(upgrade_attack(old));
            assert!(
                (now - was).abs() < 1e-3 * was,
                "{old}: {was} ms became {now} ms"
            );
        }
        let mut params = DEFAULTS;
        params[OLD_ATTACK] = 0.0;
        upgrade(&mut params, OLD_ATTACK + 4, OLD_ATTACK, ATTACK);
        assert_eq!(attack_ms(params[ATTACK]), 0.0);
        // A save from 0.0.31 on keeps its own.
        let mut params = DEFAULTS;
        upgrade(&mut params, PARAMS, OLD_ATTACK, ATTACK);
        assert_eq!(params, DEFAULTS);
    }

    #[test]
    fn a_negative_attack_looks_ahead_and_says_how_far() {
        let mut params = DEFAULTS;
        params[ATTACK] = 0.0;
        let state = SpectralDuckerState::new(&params, RATE);
        assert_eq!(state.latency(), 960);
        let input = piano();
        let output = run(&params, &input, None);
        assert!(output[..960].iter().all(|&x| x == 0.0));
        assert_eq!(output[960..], input[..input.len() - 960]);
        let mut effect = crate::AudioEffect::new(SPECTRAL_DUCKER, RATE).unwrap();
        effect.set_parameter(ATTACK, 0.0).unwrap();
        assert_eq!(effect.running_latency(), 960);
    }
}
