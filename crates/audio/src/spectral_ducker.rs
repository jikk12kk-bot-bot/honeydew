//! Spectral Ducker (module type [`SPECTRAL_DUCKER`]), Honeydew's own effect: frequency-selective sidechain ducking.
//! The sidechain (say the bass) is read as a spectrum, and the audio (say the piano) is turned down at each frequency
//! by how loud the key is at that same frequency at that moment: a low bass note ducks only the lows, a higher one
//! higher. Nothing is fixed; the cut follows the key's frequencies as they move.
//!
//! **Params**, normalized, in this order (the saved one): 0 Enable, [`AMOUNT`], [`OLD_ATTACK`], [`RELEASE`], [`LOW`],
//! [`HIGH`], [`ATTACK`], [`RESOLUTION`]. Post Gain, Mix and Wet Pan are the rack's (`CommonModule`). The laws from `v`:
//! - Amount `60v` dB, the most a frequency comes down: where the key reads [`FULL_DB`] or more there, it comes down by
//!   all of it; under [`QUIET_DB`] not at all; in between in proportion (dB for dB).
//! - Attack −20 to 100 ms ([`attack_ms`]), Release `10·100^v` ms (10–1000), each frequency's cut's ballistics. Below
//!   0 ms the cut is at once and the audio waits that long for the key: the cut lands as the key does, or before.
//! - Low and High `20·1000^v` Hz, the range it works in (by default the whole range); outside it nothing is touched.
//! - Resolution (0.0.37): `Default` (Settings `Spectral resolution`) or a fixed one ([`crate::spectral`]).
//!
//! **How (0.0.37).** The key's mid `(L + R)/2` and the audio go through the same short-time FFT
//! ([`crate::spectral::Stft`]); each bin of the audio comes down by the cut the key's same bin asks for. So only the
//! frequencies the key plays are ducked, as finely as the resolution reads them. The audio comes out one FFT late (and
//! a negative attack's wait on top), which the engine's delay compensation lines the rest of the song up with.
//! (0.0.29–0.0.36 cut 101 bells a tenth of an octave wide, with no latency.)
//!
//! **No sidechain, no change.** Without a key ([`SpectralDuckerState::process_frame`] with `None`), or with a silent
//! one, the audio passes exactly as it came, only that late.
//!
//! Nothing allocates while it runs: [`SpectralDuckerState::new`] makes every buffer.

use crate::biquad::flush;
use crate::spectral::{self, FLOOR_DB as FLOOR, Stft, band_bins, fft_size, resolution_param};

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
/// Resolution (0.0.37): `Default` or a fixed one ([`spectral::resolution_param`]).
pub const RESOLUTION: usize = 7;
/// Enable and the seven above.
pub const PARAMS: usize = 8;

/// A new module's params: Amount 15 dB, Attack 5 ms, Release 100 ms, Low 20 Hz, High 20 kHz, Resolution `Default`.
pub const DEFAULTS: [f32; PARAMS] = [1.0, 0.25, 0.349_485, 0.5, 0.0, 1.0, ATTACK_5_MS, 0.0];

/// Attack 5 ms in the 0.0.31 law: `¼ + ¾·ln 5/ln 100`.
pub const ATTACK_5_MS: f32 = 0.512_114;

/// A frequency's key level, dB, from which it is cut by all of Amount, and under which not at all.
pub const FULL_DB: f32 = -12.0;
pub const QUIET_DB: f32 = -60.0;

/// The display's bands: 1/10 octave apart from [`LOWEST_HZ`], up to 20.48 kHz.
pub const BANDS: usize = 101;
pub const LOWEST_HZ: f32 = 20.0;
pub const BANDS_PER_OCTAVE: f32 = 10.0;
/// The floor of a level, dB.
pub const FLOOR_DB: f32 = FLOOR;
/// The display's levels fall this fast, dB/s.
const FALL_DB_S: f32 = 40.0;

/// Display band `k`'s centre, Hz.
pub fn band_hz(k: usize) -> f32 {
    LOWEST_HZ * 2f32.powf(k as f32 / BANDS_PER_OCTAVE)
}

/// Half a display band, as a ratio.
fn band_edge() -> f32 {
    2f32.powf(0.5 / BANDS_PER_OCTAVE)
}

/// A param in 0…1 from `params`, its default when missing or not a number.
fn param(params: &[f32], defaults: &[f32], i: usize) -> f32 {
    let x = params.get(i).copied().unwrap_or(defaults[i]);
    if x.is_finite() {
        x.clamp(0.0, 1.0)
    } else {
        defaults[i]
    }
}

/// How much of the way to its target a cut moves in one hop of `hop` frames at `rate`, for a time of `ms` (at once
/// for 0 and below).
pub(crate) fn glide(ms: f32, hop: usize, rate: f32) -> f64 {
    if ms <= 0.0 {
        return 1.0;
    }
    let samples = f64::from(ms) * 1e-3 * f64::from(rate);
    1.0 - (-(hop as f64) / samples.max(1.0)).exp()
}

/// Spectral Ducker's state.
pub struct SpectralDuckerState {
    rate: f32,
    stft: Stft,
    /// Its own resolution, or `None` for Settings'.
    choice: Option<usize>,
    /// Each bin's cut now, dB, positive.
    cut: Box<[f64]>,
    /// The deepest of them.
    deepest: f64,
    /// Each display band's key level, dB, falling at [`FALL_DB_S`].
    shown: Box<[f32]>,
    amount: f32,
    attack_ms: f32,
    release_ms: f32,
    low: f32,
    high: f32,
    /// Whether the last frame had a key: without one it rests, cleared.
    keyed: bool,
    /// The audio's wait at a negative attack.
    look: Lookahead,
}

impl SpectralDuckerState {
    pub fn new(params: &[f32], sample_rate: f32) -> Self {
        let stft = Stft::new(sample_rate, spectral::DEFAULT_RESOLUTION, false);
        let bins = stft.largest() / 2 + 1;
        let mut state = Self {
            rate: sample_rate,
            stft,
            choice: None,
            cut: vec![0.0; bins].into(),
            deepest: 0.0,
            shown: vec![FLOOR_DB; BANDS].into(),
            amount: 15.0,
            attack_ms: 5.0,
            release_ms: 100.0,
            low: 20.0,
            high: 20_000.0,
            keyed: false,
            look: Lookahead::new(),
        };
        state.refresh(params, sample_rate);
        state
    }

    /// Takes the params. Running cuts carry on; a new resolution starts from silence.
    pub fn refresh(&mut self, params: &[f32], sample_rate: f32) {
        let v = |i: usize| param(params, &DEFAULTS, i);
        self.amount = 60.0 * v(AMOUNT);
        self.attack_ms = attack_ms(v(ATTACK));
        self.release_ms = 10.0 * 100f32.powf(v(RELEASE));
        self.look
            .set(f64::from(-self.attack_ms) * 1e-3 * f64::from(sample_rate));
        let (a, b) = (
            20.0 * 1000f32.powf(v(LOW)),
            20.0 * 1000f32.powf(v(HIGH)),
        );
        (self.low, self.high) = (a.min(b), a.max(b));
        self.choice = resolution_param(v(RESOLUTION));
        if sample_rate != self.rate && sample_rate > 0.0 {
            // Another rate (never while it plays): buffers for its finest resolution.
            self.rate = sample_rate;
            self.stft = Stft::new(sample_rate, spectral::DEFAULT_RESOLUTION, false);
            self.cut = vec![0.0; self.stft.largest() / 2 + 1].into();
        }
        self.follow();
    }

    /// The resolution its param or Settings asks for now; a new one starts from silence.
    fn follow(&mut self) {
        let choice = self.choice.unwrap_or_else(spectral::resolution);
        if self.stft.set_size(fft_size(choice, self.rate)) {
            self.cut.fill(0.0);
            self.deepest = 0.0;
            self.shown.fill(FLOOR_DB);
        }
    }

    /// Silence: no cut, nothing waiting.
    pub fn reset(&mut self) {
        self.stft.clear();
        self.cut.fill(0.0);
        self.deepest = 0.0;
        self.shown.fill(FLOOR_DB);
        self.look.clear();
    }

    /// No cut, and nothing more taken away; the audio waiting plays on.
    fn rest(&mut self) {
        self.stft.drop_taken();
        self.cut.fill(0.0);
        self.deepest = 0.0;
        self.shown.fill(FLOOR_DB);
    }

    /// How late the audio comes out, frames: one FFT, and a negative attack's lookahead.
    pub fn latency(&self) -> usize {
        self.stft.latency() + self.look.delay
    }

    /// The deepest cut now, dB (positive), for the meter.
    pub fn reduction_db(&self) -> f32 {
        self.deepest as f32
    }

    /// For the display: each band's key level (dB), then each band's deepest cut now (dB, positive). `out` holds
    /// `2·BANDS`.
    pub fn view(&self, out: &mut [f32]) {
        let (levels, cuts) = out.split_at_mut(BANDS);
        levels.copy_from_slice(&self.shown);
        let (n, edge) = (self.stft.size(), band_edge());
        for (k, c) in cuts.iter_mut().enumerate() {
            let (lo, hi) = band_bins(band_hz(k), edge, n, self.rate);
            *c = self.cut[lo..=hi].iter().fold(0.0f64, |a, &b| a.max(b)) as f32;
        }
    }

    /// One frame of `l` and `r` in, ducked where `key` (left, right) is loud; without a key, the frame as it came
    /// (its latency later).
    pub fn process_frame(&mut self, l: f32, r: f32, key: Option<(f32, f32)>) -> (f32, f32) {
        let (l, r) = self.look.run(l, r);
        let side = match key {
            Some((key_l, key_r)) => {
                self.keyed = true;
                0.5 * (key_l + key_r)
            }
            None => {
                if self.keyed {
                    self.keyed = false;
                    self.rest();
                }
                0.0
            }
        };
        let (dry, taken, due) = self.stft.push(l, r, side);
        if due {
            if self.keyed {
                self.frame();
            } else {
                self.follow();
            }
        }
        (flush(dry.0 - taken.0), flush(dry.1 - taken.1))
    }

    /// A hop: the key's spectrum, each bin's cut, and the audio's frame at those cuts.
    fn frame(&mut self) {
        self.follow();
        self.stft.analyze(true);
        let (n, hop, rate) = (self.stft.size(), self.stft.hop(), self.rate);
        let (attack, release) = (
            glide(self.attack_ms, hop, rate),
            glide(self.release_ms, hop, rate),
        );
        let span = FULL_DB - QUIET_DB;
        let bin_hz = rate / n as f32;
        let mut deepest = 0.0f64;
        for k in 0..=n / 2 {
            let hz = k as f32 * bin_hz;
            let live = k > 0 && hz >= self.low * 0.999 && hz <= self.high * 1.001;
            let target = if live {
                let share = ((self.stft.level[k] - QUIET_DB) / span).clamp(0.0, 1.0);
                f64::from(self.amount * share)
            } else {
                0.0
            };
            let cut = &mut self.cut[k];
            let speed = if target > *cut { attack } else { release };
            *cut += (target - *cut) * speed;
            if target == 0.0 && *cut < 1e-4 {
                *cut = 0.0;
            }
            self.stft.gain[k] = if *cut > 0.0 {
                10f64.powf(-*cut / 20.0)
            } else {
                1.0
            };
            deepest = deepest.max(*cut);
        }
        self.deepest = deepest;
        self.stft.synthesize();
        let fall = FALL_DB_S * hop as f32 / rate;
        let edge = band_edge();
        for (k, shown) in self.shown.iter_mut().enumerate() {
            let (lo, hi) = band_bins(band_hz(k), edge, n, rate);
            let level = self.stft.level[lo..=hi]
                .iter()
                .fold(FLOOR_DB, |a, &b| a.max(b));
            *shown = level.max(*shown - fall).max(FLOOR_DB);
        }
    }
}

/// The longest lookahead, ms: Attack's bottom.
pub const LOOKAHEAD_MS: f32 = 20.0;

/// Attack in ms from its normalized value (Spectral Ceiling's too): −20 ms at the bottom up to 0 ms at a fifth (a
/// negative attack: the cut is at once, the audio waits that long), 0 ms up to [`ZERO_TOP`], then 0.1 ms up to 1 ms at a
/// quarter (0.0.37; before, 0 ms reached a quarter and the knob jumped from 0 to 1 ms), then `100^((v − ¼)/¾)` (1 to
/// 100 ms, as since 0.0.31).
pub fn attack_ms(v: f32) -> f32 {
    if v < 0.2 {
        -LOOKAHEAD_MS * (1.0 - v / 0.2)
    } else if v <= ZERO_TOP {
        0.0
    } else if v < 0.25 {
        0.1 * 10f32.powf((v - ZERO_TOP) / (0.25 - ZERO_TOP))
    } else {
        100f32.powf((v - 0.25) / 0.75)
    }
}

/// The top of Attack's 0 ms stretch.
pub const ZERO_TOP: f32 = 0.21;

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
        0.205
    } else {
        0.75f32.mul_add(old, 0.25)
    }
}

/// Brings `params` read from a save that held `saved` of them up to date: one from before 0.0.31 had its Attack at
/// `old` in the old law; one from before 0.0.37 (no Resolution, at `resolution`, saved) read 0 ms all the way up to a
/// quarter, where 0.1 to 1 ms are now: what was 0 ms there stays 0 ms.
pub fn upgrade(params: &mut [f32], saved: usize, old: usize, new: usize, resolution: usize) {
    if saved <= new && params.len() > new.max(old) {
        params[new] = upgrade_attack(params[old]);
    }
    if saved <= resolution
        && let Some(attack) = params.get_mut(new)
        && *attack > ZERO_TOP
        && *attack < 0.25
    {
        *attack = 0.205;
    }
}

/// The most lookahead frames: 20 ms at 192 kHz.
pub(crate) const LOOK_FRAMES: usize = 4096;

/// A negative attack's wait: the audio `delay` frames late, before the FFT (Spectral Ceiling's too).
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
    /// The default resolution's FFT: the latency at Attack 0 ms and up.
    const N: usize = 2048;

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

    /// `output` is `input` exactly, `late` frames later.
    fn exactly_later(output: &[f32], input: &[f32], late: usize) {
        assert!(output[..late].iter().all(|&x| x == 0.0));
        assert_eq!(output[late..], input[..input.len() - late]);
    }

    #[test]
    fn without_a_key_nothing_changes_at_all() {
        let input = piano();
        exactly_later(&run(&DEFAULTS, &input, None), &input, N);
    }

    #[test]
    fn a_silent_key_changes_nothing_either() {
        let input = piano();
        let silence = vec![0.0; input.len()];
        exactly_later(&run(&DEFAULTS, &input, Some(&silence)), &input, N);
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
    fn only_the_keys_own_frequencies_come_down() {
        // A key at 1000 Hz; the audio at 1000 Hz and at 1250 Hz, a little over 10 points of 23 Hz away: only the
        // first comes down.
        let input: Vec<f32> = (0..2 * RATE as usize)
            .map(|i| sine(1000.0, 0.1, i) + sine(1250.0, 0.1, i))
            .collect();
        let key: Vec<f32> = (0..input.len()).map(|i| sine(1000.0, 0.5, i)).collect();
        let output = run(&DEFAULTS, &input, Some(&key));
        let on = change_db(&output, &input, 1000.0);
        let off = change_db(&output, &input, 1250.0);
        assert!(on < -10.0, "1000 Hz only came down {on} dB");
        assert!(off.abs() < 0.3, "1250 Hz changed by {off} dB");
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
            assert_eq!(effect.latency_samples(), N);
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
        for (a, b) in plain[N..].iter().zip(&input) {
            assert!((a - b).abs() < 1e-6);
        }
        let ducked = run(Some(&bass));
        assert!(change_db(&ducked, &input, 100.0) < -6.0);
    }

    #[test]
    fn the_resolution_sets_the_latency() {
        let mut params = DEFAULTS;
        assert_eq!(SpectralDuckerState::new(&params, RATE).latency(), N);
        params[RESOLUTION] = 1.0;
        assert_eq!(SpectralDuckerState::new(&params, RATE).latency(), 16384);
        params[RESOLUTION] = 1.0 / 6.0;
        assert_eq!(SpectralDuckerState::new(&params, RATE).latency(), 512);
    }

    #[test]
    fn the_attack_law_reaches_twenty_ms_ahead_and_a_tenth_of_a_ms() {
        assert_eq!(attack_ms(0.0), -20.0);
        assert!((attack_ms(0.1) + 10.0).abs() < 1e-4);
        assert_eq!(attack_ms(0.205), 0.0);
        assert_eq!(attack_ms(ZERO_TOP), 0.0);
        // Just over the 0 ms stretch, 0.1 ms; 0.5 ms on the way; 1 ms at a quarter, where 0.0.31's law goes on.
        assert!((attack_ms(ZERO_TOP + 1e-6) - 0.1).abs() < 1e-3);
        assert!((attack_ms(0.237) - 0.5).abs() < 0.05);
        assert!((attack_ms(0.25) - 1.0).abs() < 1e-4);
        assert!((attack_ms(1.0) - 100.0).abs() < 1e-3);
        assert!((attack_ms(ATTACK_5_MS) - 5.0).abs() < 1e-3);
        assert!((attack_ms(DEFAULTS[ATTACK]) - 5.0).abs() < 1e-3);
        assert_eq!(attack_text(0.205), "0 ms");
        assert_eq!(attack_text(0.237), "0.5 ms");
        // It climbs all the way: no step from 0 to 1 ms.
        let mut last = attack_ms(0.0);
        for i in 1..=1000 {
            let now = attack_ms(i as f32 / 1000.0);
            assert!(now >= last && now - last < 1.0, "{i}: {last} {now}");
            last = now;
        }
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
        upgrade(&mut params, OLD_ATTACK + 4, OLD_ATTACK, ATTACK, RESOLUTION);
        assert_eq!(attack_ms(params[ATTACK]), 0.0);
        // 0.0.31–0.0.36 read 0 ms up to a quarter: still 0 ms.
        let mut params = DEFAULTS;
        params[ATTACK] = 0.24;
        upgrade(&mut params, PARAMS - 1, OLD_ATTACK, ATTACK, RESOLUTION);
        assert_eq!(attack_ms(params[ATTACK]), 0.0);
        // A save from 0.0.37 on keeps its own.
        let mut params = DEFAULTS;
        params[ATTACK] = 0.237;
        upgrade(&mut params, PARAMS, OLD_ATTACK, ATTACK, RESOLUTION);
        assert_eq!(params[ATTACK], 0.237);
        let mut params = DEFAULTS;
        upgrade(&mut params, PARAMS - 1, OLD_ATTACK, ATTACK, RESOLUTION);
        assert_eq!(params, DEFAULTS);
    }

    #[test]
    fn a_negative_attack_looks_ahead_and_says_how_far() {
        let mut params = DEFAULTS;
        params[ATTACK] = 0.0;
        let state = SpectralDuckerState::new(&params, RATE);
        assert_eq!(state.latency(), N + 960);
        let input = piano();
        exactly_later(&run(&params, &input, None), &input, N + 960);
        let mut effect = crate::AudioEffect::new(SPECTRAL_DUCKER, RATE).unwrap();
        effect.set_parameter(ATTACK, 0.0).unwrap();
        assert_eq!(effect.running_latency(), N + 960);
    }
}
