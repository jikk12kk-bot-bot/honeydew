//! Spectral Ceiling (module type [`SPECTRAL_CEILING`]), Honeydew's own effect: a resonance suppressor. Whatever pokes
//! above a tilted threshold line, as the Analyzer draws the spectrum, is turned down; everything under the line is
//! left exactly as it was.
//!
//! **Params**, normalized, in this order (the saved one): 0 Enable, [`THRESHOLD`], [`TILT`], [`RATIO`], [`CLIP`],
//! [`DEPTH`], [`OLD_ATTACK`], [`RELEASE`], [`LOW`], [`HIGH`], [`DELTA`], [`ATTACK`], [`RESOLUTION`]. Post Gain, Mix
//! and Wet Pan are the rack's (`CommonModule`). The laws from `v`:
//! - Threshold `−60 + 60v` dB, the line.
//! - Tilt `−12 + 24v` dB/octave around 1 kHz, the Analyzer's convention: a bin reads `level + tilt·log2(f/1000)`, so
//!   the Analyzer's `Default` display is +4.5 (white noise reads flat at 0, pink at +3, brown at +6).
//! - Ratio `20^v`:1, how far what is over the line comes down: an excess `e` dB leaves `e/ratio`.
//! - Clip `24v` dB over the line, a ceiling per frequency; `Off` at 1. Every point of the spectrum over the line plus
//!   Clip is brought down to it at once, on its own: not Depth, Attack or Release, nor the ratio (a frequency's cut is
//!   the larger of the two). So the peaks sit on the ceiling as the Analyzer reads them, at the same resolution.
//! - Depth `30v` dB, the most the ratio lowers a frequency.
//! - Attack −20 to 100 ms ([`crate::spectral_ducker::attack_ms`]), Release `10·100^v` ms (10–1000), the ratio's
//!   reduction's ballistics. Below 0 ms the reduction is at once and the audio waits that much longer for it.
//! - Low and High `20·1000^v` Hz, the range it works in; outside it nothing is touched.
//! - Delta: on from 0.5, the output is what is taken away (input − output), to hear what it removes.
//! - Resolution (0.0.37): `Default` (Settings `Spectral resolution`) or a fixed one ([`crate::spectral`]).
//!
//! **How (0.0.37).** The audio goes through a short-time FFT ([`crate::spectral::Stft`]) whose bins read as the
//! Analyzer's do (a periodic Hann, `2/Σw`: a full-scale sine reads 0 dB), the mid `(L + R)/2` against the line at
//! the tilt. Each bin of the audio comes down by its own cut; a bin's excess is the most of its own and its two
//! neighbours' (a tone between two bins, or one leaking into the next, is held down as a whole), and the Clip's the
//! most of three frames, the one heard and the ones either side (so a hit is down from its first frame). Nothing under
//! the line is touched: a frame whose bins are all under it comes out exactly as it went in. The audio waits one FFT
//! and a hop (53 ms at 23 Hz, 427 ms at 2.9 Hz), and a negative attack's lookahead on top, which the engine's delay
//! compensation lines the rest of the song up with. (0.0.29–0.0.36 ran 101 bells a tenth of an octave wide, which
//! could cut only one peak a band and left the peaks between them over the line.)
//!
//! Nothing allocates while it runs: [`SpectralCeilingState::new`] makes every buffer.

use crate::biquad::flush;
use crate::spectral::{self, FLOOR_DB as FLOOR, Stft, band_bins, fft_size, resolution_param};
use crate::spectral_ducker::{LOOK_FRAMES, Lookahead, attack_ms, glide};

/// The module type: Honeydew's own id, which a song file keeps apart from the song format's modules.
pub const SPECTRAL_CEILING: u16 = 1009;

pub const THRESHOLD: usize = 1;
pub const TILT: usize = 2;
pub const RATIO: usize = 3;
pub const CLIP: usize = 4;
pub const DEPTH: usize = 5;
/// Attack before 0.0.31: only an older save's upgrade reads it ([`crate::spectral_ducker::upgrade`]).
pub const OLD_ATTACK: usize = 6;
pub const RELEASE: usize = 7;
pub const LOW: usize = 8;
pub const HIGH: usize = 9;
pub const DELTA: usize = 10;
/// Attack since 0.0.31, down to −20 ms.
pub const ATTACK: usize = 11;
/// Resolution (0.0.37): `Default` or a fixed one ([`spectral::resolution_param`]).
pub const RESOLUTION: usize = 12;
/// Enable and the twelve above.
pub const PARAMS: usize = 13;

/// A new module's params: Threshold −30 dB, Tilt +4.5 dB/oct (the Analyzer's default), Ratio 4:1 (`ln 4/ln 20`), Clip
/// off, Depth 12 dB, Attack 5 ms, Release 100 ms, Low 20 Hz, High 20 kHz, Delta off, Resolution `Default`.
pub const DEFAULTS: [f32; PARAMS] = [
    1.0,
    0.5,
    0.6875,
    0.462_756,
    1.0,
    0.4,
    0.349_485,
    0.5,
    0.0,
    1.0,
    0.0,
    crate::spectral_ducker::ATTACK_5_MS,
    0.0,
];

/// The display's bands: 1/10 octave apart from [`LOWEST_HZ`], up to 20.48 kHz.
pub const BANDS: usize = 101;
pub const LOWEST_HZ: f32 = 20.0;
pub const BANDS_PER_OCTAVE: f32 = 10.0;
/// The floor of a level, dB.
pub const FLOOR_DB: f32 = FLOOR;
/// The most the Clip lowers a frequency, dB.
const CLIP_MOST_DB: f32 = 60.0;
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

/// Spectral Ceiling's state.
pub struct SpectralCeilingState {
    rate: f32,
    /// The transform, its gains a hop late: a frame's cut knows the next frame's levels.
    stft: Stft,
    /// Its own resolution, or `None` for Settings'.
    choice: Option<usize>,
    /// Each bin's `log2(f/1000)` at the size now.
    octaves: Box<[f32]>,
    /// The audio's own levels, dB, when the levels the ratio reads are ahead of it (a negative attack).
    own: Box<[f32]>,
    /// Each bin's excess over the line (dB, the most of it and its neighbours), from the Clip's reading: two frames
    /// ago, the last frame and this one; and from the ratio's: the last frame and this one.
    clip_before: Box<[f32]>,
    clip_last: Box<[f32]>,
    clip_new: Box<[f32]>,
    ratio_last: Box<[f32]>,
    ratio_new: Box<[f32]>,
    /// Each bin's ratio reduction now, and its whole cut now (dB, positive).
    ratio_env: Box<[f64]>,
    cut: Box<[f32]>,
    /// The deepest cut now.
    deepest: f32,
    /// Each display band's tilted level, dB, falling at [`FALL_DB_S`].
    shown: Box<[f32]>,
    threshold: f32,
    tilt: f32,
    ratio: f32,
    clip: Option<f32>,
    depth: f32,
    attack_ms: f32,
    release_ms: f32,
    low: f32,
    high: f32,
    delta: bool,
    /// The audio's wait at a negative attack: what the ratio reads is that far ahead of it.
    look: Lookahead,
}

impl SpectralCeilingState {
    pub fn new(params: &[f32], sample_rate: f32) -> Self {
        let stft = Stft::new(sample_rate, spectral::DEFAULT_RESOLUTION, true);
        let bins = stft.largest() / 2 + 1;
        let mut state = Self {
            rate: sample_rate,
            stft,
            choice: None,
            octaves: vec![0.0; bins].into(),
            own: vec![FLOOR_DB; bins].into(),
            clip_before: vec![f32::NEG_INFINITY; bins].into(),
            clip_last: vec![f32::NEG_INFINITY; bins].into(),
            clip_new: vec![f32::NEG_INFINITY; bins].into(),
            ratio_last: vec![f32::NEG_INFINITY; bins].into(),
            ratio_new: vec![f32::NEG_INFINITY; bins].into(),
            ratio_env: vec![0.0; bins].into(),
            cut: vec![0.0; bins].into(),
            deepest: 0.0,
            shown: vec![FLOOR_DB; BANDS].into(),
            threshold: -30.0,
            tilt: 4.5,
            ratio: 4.0,
            clip: None,
            depth: 12.0,
            attack_ms: 5.0,
            release_ms: 100.0,
            low: 20.0,
            high: 20_000.0,
            delta: false,
            look: Lookahead::new(),
        };
        state.place();
        state.refresh(params, sample_rate);
        state
    }

    /// Takes the params (and, when it changed, the rate). Running reductions carry on; a new resolution starts from
    /// silence.
    pub fn refresh(&mut self, params: &[f32], sample_rate: f32) {
        let v = |i: usize| {
            let x = params.get(i).copied().unwrap_or(DEFAULTS[i]);
            if x.is_finite() {
                x.clamp(0.0, 1.0)
            } else {
                DEFAULTS[i]
            }
        };
        self.threshold = 60.0f32.mul_add(v(THRESHOLD), -60.0);
        self.tilt = 24.0f32.mul_add(v(TILT), -12.0);
        self.ratio = 20f32.powf(v(RATIO));
        self.clip = (v(CLIP) < 1.0).then(|| 24.0 * v(CLIP));
        self.depth = 30.0 * v(DEPTH);
        self.attack_ms = attack_ms(v(ATTACK));
        self.release_ms = 10.0 * 100f32.powf(v(RELEASE));
        let ahead = f64::from(-self.attack_ms) * 1e-3 * f64::from(sample_rate);
        self.look.set(ahead.min((LOOK_FRAMES - 1) as f64));
        self.low = 20.0 * 1000f32.powf(v(LOW));
        self.high = 20.0 * 1000f32.powf(v(HIGH));
        self.delta = v(DELTA) >= 0.5;
        self.choice = resolution_param(v(RESOLUTION));
        if sample_rate != self.rate && sample_rate > 0.0 {
            // Another rate (never while it plays): buffers for its finest resolution.
            self.rate = sample_rate;
            self.stft = Stft::new(sample_rate, spectral::DEFAULT_RESOLUTION, true);
            let bins = self.stft.largest() / 2 + 1;
            for buffer in [
                &mut self.octaves,
                &mut self.own,
                &mut self.clip_before,
                &mut self.clip_last,
                &mut self.clip_new,
                &mut self.ratio_last,
                &mut self.ratio_new,
                &mut self.cut,
            ] {
                *buffer = vec![0.0; bins].into();
            }
            self.ratio_env = vec![0.0; bins].into();
            self.place();
        }
        self.follow();
    }

    /// The resolution its param or Settings asks for now; a new one starts from silence.
    fn follow(&mut self) {
        let choice = self.choice.unwrap_or_else(spectral::resolution);
        if self.stft.set_size(fft_size(choice, self.rate)) {
            self.place();
        }
    }

    /// Each bin's octave at the size now, and no cut yet.
    fn place(&mut self) {
        let bin_hz = f64::from(self.rate) / self.stft.size() as f64;
        for (k, octave) in self.octaves.iter_mut().enumerate() {
            *octave = if k == 0 {
                0.0
            } else {
                ((k as f64 * bin_hz) / 1000.0).log2() as f32
            };
        }
        self.clear_cuts();
    }

    fn clear_cuts(&mut self) {
        for excess in [
            &mut self.clip_before,
            &mut self.clip_last,
            &mut self.clip_new,
            &mut self.ratio_last,
            &mut self.ratio_new,
        ] {
            excess.fill(f32::NEG_INFINITY);
        }
        self.own.fill(FLOOR_DB);
        self.ratio_env.fill(0.0);
        self.cut.fill(0.0);
        self.deepest = 0.0;
        self.shown.fill(FLOOR_DB);
    }

    /// Silence: no reduction, nothing waiting.
    pub fn reset(&mut self) {
        self.stft.clear();
        self.clear_cuts();
        self.look.clear();
    }

    /// How late the audio comes out, frames: an FFT and a hop, and a negative attack's lookahead on top.
    pub fn latency(&self) -> usize {
        self.stft.latency() + self.look.delay
    }

    /// The deepest cut now, dB (positive), for the meter.
    pub fn reduction_db(&self) -> f32 {
        self.deepest
    }

    /// For the display: each band's tilted level (dB, what the threshold is compared with), then each band's deepest
    /// cut now (dB, positive). `out` holds `2·BANDS`.
    pub fn view(&self, out: &mut [f32]) {
        let (levels, cuts) = out.split_at_mut(BANDS);
        levels.copy_from_slice(&self.shown);
        let (n, edge) = (self.stft.size(), band_edge());
        for (k, c) in cuts.iter_mut().enumerate() {
            let (lo, hi) = band_bins(band_hz(k), edge, n, self.rate);
            *c = self.cut[lo..=hi].iter().fold(0.0f32, |a, &b| a.max(b));
        }
    }

    /// One frame of `l` and `r` in; the frame of [`Self::latency`] ago out, with what pokes over the line turned down.
    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        // What the ratio reads hears it now; the audio comes a negative attack's lookahead later.
        let mid = 0.5 * (l + r);
        let (l, r) = self.look.run(l, r);
        let (dry, taken, due) = self.stft.push(l, r, mid);
        if due {
            self.frame();
        }
        let (l, r) = if self.delta {
            taken
        } else {
            (dry.0 - taken.0, dry.1 - taken.1)
        };
        (flush(l), flush(r))
    }

    /// A hop: the new frame's levels against the line, and the frame before it at its cuts.
    fn frame(&mut self) {
        self.follow();
        let ahead = self.look.delay > 0;
        self.stft.analyze(ahead);
        if ahead {
            self.stft.audio_levels(&mut self.own);
        }
        let (n, hop, rate) = (self.stft.size(), self.stft.hop(), self.rate);
        let bins = n / 2 + 1;
        let (tilt, line) = (self.tilt, self.threshold);
        let octaves = &self.octaves[..bins];
        let own: &[f32] = if ahead {
            &self.own[..bins]
        } else {
            &self.stft.level[..bins]
        };
        excess(own, octaves, tilt, line, &mut self.clip_new[..bins]);
        excess(
            &self.stft.level[..bins],
            octaves,
            tilt,
            line,
            &mut self.ratio_new[..bins],
        );
        let fall = FALL_DB_S * hop as f32 / rate;
        let edge = band_edge();
        for (k, shown) in self.shown.iter_mut().enumerate() {
            let (lo, hi) = band_bins(band_hz(k), edge, n, rate);
            let level = (lo..=hi)
                .map(|i| tilt.mul_add(octaves[i], own[i]))
                .fold(FLOOR_DB, f32::max);
            *shown = level.max(*shown - fall).max(FLOOR_DB);
        }

        let (attack, release) = (
            glide(self.attack_ms, hop, rate),
            glide(self.release_ms, hop, rate),
        );
        let bin_hz = rate / n as f32;
        let (low, high) = (
            self.low.min(self.high) * 0.999,
            self.low.max(self.high) * 1.001,
        );
        let mut deepest = 0.0f32;
        for k in 0..bins {
            let hz = k as f32 * bin_hz;
            let live = k > 0 && hz >= low && hz <= high;
            let (target, clip) = if live {
                let over = self.ratio_last[k].max(self.ratio_new[k]);
                let clip = self.clip.map_or(0.0, |ceiling| {
                    let over = self.clip_before[k]
                        .max(self.clip_last[k])
                        .max(self.clip_new[k]);
                    (over - ceiling).clamp(0.0, CLIP_MOST_DB)
                });
                (ask(over, self.ratio, self.depth), clip)
            } else {
                (0.0, 0.0)
            };
            let env = &mut self.ratio_env[k];
            let speed = if target > *env { attack } else { release };
            *env += (target - *env) * speed;
            if target == 0.0 && *env < 1e-4 {
                *env = 0.0;
            }
            let cut = (*env as f32).max(clip);
            self.cut[k] = cut;
            self.stft.gain[k] = if cut > 0.0 {
                10f64.powf(f64::from(-cut) / 20.0)
            } else {
                1.0
            };
            deepest = deepest.max(cut);
        }
        self.deepest = deepest;
        self.stft.synthesize();
        // This frame's excesses become the last's, and the last's the one before.
        std::mem::swap(&mut self.clip_before, &mut self.clip_last);
        std::mem::swap(&mut self.clip_last, &mut self.clip_new);
        std::mem::swap(&mut self.ratio_last, &mut self.ratio_new);
    }
}

/// Each bin's excess over the `line` at `tilt` (dB), the most of its own and its neighbours', into `out`; nothing
/// (−∞) for the DC bin and a silent one.
fn excess(levels: &[f32], octaves: &[f32], tilt: f32, line: f32, out: &mut [f32]) {
    let over = |k: usize| {
        if k == 0 || levels[k] <= FLOOR_DB {
            f32::NEG_INFINITY
        } else {
            tilt.mul_add(octaves[k], levels[k]) - line
        }
    };
    let last = out.len() - 1;
    for (k, out) in out.iter_mut().enumerate() {
        let mut most = over(k);
        if k > 0 {
            most = most.max(over(k - 1));
        }
        if k < last {
            most = most.max(over(k + 1));
        }
        *out = most;
    }
}

/// The ratio's reduction for an `excess` dB over the line: down to `excess/ratio` over it, at most `depth`.
fn ask(excess: f32, ratio: f32, depth: f32) -> f64 {
    if excess <= 0.0 {
        return 0.0;
    }
    f64::from((excess - excess / ratio).min(depth))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;
    /// The default resolution's FFT, and the latency at it: an FFT and a hop.
    const N: usize = 2048;
    const LATE: usize = N + N / 4;

    fn sine(hz: f32, amplitude: f32, i: usize) -> f32 {
        amplitude * (std::f32::consts::TAU * hz * i as f32 / RATE).sin()
    }

    /// Runs `input` through a module at `params`; the output.
    fn run(params: &[f32], input: &[f32]) -> Vec<f32> {
        let mut state = SpectralCeilingState::new(params, RATE);
        input.iter().map(|&x| state.process_frame(x, x).0).collect()
    }

    /// `x`'s RMS over its last half second.
    fn rms(x: &[f32]) -> f32 {
        let tail = &x[x.len() - RATE as usize / 2..];
        (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt()
    }

    /// `output` is `input` exactly, `late` frames later.
    fn exactly_later(output: &[f32], input: &[f32], late: usize) {
        assert!(output[..late].iter().all(|&x| x == 0.0));
        assert_eq!(output[late..], input[..input.len() - late]);
    }

    /// The loudest point of `x` from `from` on, as the Analyzer reads it at `n` points and `tilt` dB/octave (a frame
    /// every quarter FFT, `offset` frames in).
    fn loudest(x: &[f32], from: usize, n: usize, tilt: f32, offset: usize) -> f32 {
        let mut reader = Stft::new(RATE, spectral::DEFAULT_RESOLUTION, false);
        reader.set_size(n);
        let mut most = FLOOR_DB;
        for &v in &x[from + offset..] {
            let (_, _, due) = reader.push(v, v, v);
            if due {
                reader.analyze(false);
                // What the Analyzer shows, and the module works on by default: 20 Hz to 20 kHz.
                for k in 1..=n / 2 {
                    let hz = k as f32 * RATE / n as f32;
                    if !(20.0..=20_000.0).contains(&hz) {
                        continue;
                    }
                    let octave = (hz / 1000.0).log2();
                    most = most.max(tilt.mul_add(octave, reader.level[k]));
                }
            }
        }
        most
    }

    #[test]
    fn under_the_line_nothing_changes_at_all() {
        // −40 dB at 1 kHz under a −30 dB line (tilt 0 reads it as is): bit for bit the input, its latency later.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        let input: Vec<f32> = (0..RATE as usize).map(|i| sine(1000.0, 0.01, i)).collect();
        exactly_later(&run(&params, &input), &input, LATE);
    }

    #[test]
    fn a_tone_over_the_line_comes_down_to_it_with_the_clip() {
        // −10 dB at 1420 Hz, between two bins, the line at −30 dB, Clip 0 dB, Depth 30 dB: 20 dB over it, and it comes
        // down to the line.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[CLIP] = 0.0;
        params[DEPTH] = 1.0;
        let amplitude = 10f32.powf(-10.0 / 20.0);
        let input: Vec<f32> = (0..2 * RATE as usize)
            .map(|i| sine(1420.0, amplitude, i))
            .collect();
        let output = run(&params, &input);
        let change = 20.0 * (rms(&output) / rms(&input)).log10();
        assert!((-22.0..-18.0).contains(&change), "{change} dB");
        let peak = loudest(&output, LATE + 4 * N, N, 0.0, 100);
        assert!((-31.0..=-29.5).contains(&peak), "it reads {peak} dB");
    }

    #[test]
    fn every_peak_sits_on_the_line_as_the_analyzer_reads_it() {
        // Tones at 1 kHz, 3333 Hz and 7 kHz, 24 dB over a −30 dB line, over noise under it (at 4.5 dB/octave too),
        // Clip 0 dB: the Analyzer
        // reads no point of the output over the line, at the default tilt or none, wherever its frames fall; with Clip
        // at +6 dB, none over −24 dB. (0.0.36's bells left the 7 kHz one well over.)
        let input: Vec<f32> = noise(0.02, 2 * RATE as usize)
            .iter()
            .enumerate()
            .map(|(i, &x)| x + sine(1000.0, 0.5, i) + sine(3333.0, 0.5, i) + sine(7000.0, 0.5, i))
            .collect();
        for tilt in [0.5, DEFAULTS[TILT]] {
            let mut params = DEFAULTS;
            params[TILT] = tilt;
            params[CLIP] = 0.0;
            let output = run(&params, &input);
            let tilt_db = 24.0f32.mul_add(tilt, -12.0);
            for offset in [0, 170, 333] {
                let peak = loudest(&output, LATE + 4 * N, N, tilt_db, offset);
                assert!((-30.6..=-29.5).contains(&peak), "tilt {tilt_db}: {peak} dB");
            }
            params[CLIP] = 0.25;
            let output = run(&params, &input);
            let peak = loudest(&output, LATE + 4 * N, N, tilt_db, 170);
            assert!(
                (-24.6..=-23.5).contains(&peak),
                "Clip +6, tilt {tilt_db}: {peak} dB"
            );
        }
    }

    #[test]
    fn a_finer_resolution_holds_the_line_too() {
        // 5.9 Hz (8192 points): its own reading and the default Analyzer's both at the line.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[CLIP] = 0.0;
        params[RESOLUTION] = 5.0 / 6.0;
        let input: Vec<f32> = noise(0.05, 2 * RATE as usize)
            .iter()
            .enumerate()
            .map(|(i, &x)| x + sine(1000.0, 0.5, i) + sine(7000.0, 0.5, i))
            .collect();
        let output = run(&params, &input);
        let late = 8192 + 2048;
        assert_eq!(SpectralCeilingState::new(&params, RATE).latency(), late);
        let fine = loudest(&output, late + 2 * 8192, 8192, 0.0, 1000);
        let default = loudest(&output, late + 2 * 8192, N, 0.0, 100);
        assert!((-30.6..=-29.5).contains(&fine), "{fine} dB");
        assert!(default < -28.5, "{default} dB");
    }

    #[test]
    fn only_the_resonance_comes_down() {
        // A loud 4630 Hz resonance over the line and a quiet 300 Hz tone under it: the quiet tone keeps its level.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[CLIP] = 0.0;
        let input: Vec<f32> = (0..2 * RATE as usize)
            .map(|i| sine(300.0, 0.01, i) + sine(4630.0, 0.3, i))
            .collect();
        let output = run(&params, &input);
        let at = output.len() - RATE as usize / 2;
        let corr = |x: &[f32]| {
            let (mut c, mut s) = (0.0f64, 0.0f64);
            for (i, &v) in x[at..].iter().enumerate() {
                let t = std::f64::consts::TAU * 300.0 * (at + i) as f64 / f64::from(RATE);
                c += f64::from(v) * t.cos();
                s += f64::from(v) * t.sin();
            }
            c.hypot(s)
        };
        let kept = 20.0 * (corr(&output) / corr(&input)).log10();
        assert!(kept.abs() < 0.2, "300 Hz changed by {kept} dB");
        let resonance = 20.0 * (rms(&output) / rms(&input)).log10();
        assert!(
            resonance < -6.0,
            "the resonance only came down {resonance} dB"
        );
    }

    #[test]
    fn the_module_says_its_latency_and_cuts() {
        use crate::{AudioEffect, ProcessContext};
        let mut effect = AudioEffect::new(SPECTRAL_CEILING, RATE).unwrap();
        assert_eq!(effect.latency_samples(), LATE);
        effect.set_parameter(CLIP, 0.0).unwrap();
        let context = ProcessContext {
            sample_rate: RATE,
            tempo_bpm: 120.0,
            start_beat: 0.0,
            playing: true,
        };
        let input: Vec<f32> = (0..RATE as usize).map(|i| sine(4630.0, 0.5, i)).collect();
        let (mut left, mut right) = (input.clone(), input.clone());
        for (l, r) in left.chunks_mut(480).zip(right.chunks_mut(480)) {
            effect.process(l, r, context).unwrap();
        }
        assert!(rms(&left) < 0.5 * rms(&input));
        assert!(effect.meter().gain_reduction_db > 6.0);
    }

    #[test]
    fn delta_is_what_was_taken_away() {
        let mut params = DEFAULTS;
        params[CLIP] = 0.0;
        let input: Vec<f32> = (0..RATE as usize).map(|i| sine(2000.0, 0.5, i)).collect();
        let wet = run(&params, &input);
        params[DELTA] = 1.0;
        let delta = run(&params, &input);
        let heard = (0..input.len()).map(|i| i.checked_sub(LATE).map_or(0.0, |j| input[j]));
        for ((x, w), d) in heard.zip(&wet).zip(&delta) {
            assert!((x - w - d).abs() < 1e-6);
        }
        assert!(rms(&delta) > 0.1);
    }

    /// White noise, `amplitude` at most, the same each run.
    fn noise(amplitude: f32, len: usize) -> Vec<f32> {
        let mut seed = 0x2545_f491_u32;
        (0..len)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                amplitude * ((seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0)
            })
            .collect()
    }

    #[test]
    fn the_clip_leaves_a_broad_sound_under_it_alone() {
        // A hi-hat's kind of sound: noise whose samples reach 0.2 (−14 dB), far over the ceiling as a waveform
        // (−30 dB), but whose spectrum reads under the line in every bin. Clip on at 0 dB: bit for bit the input.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[CLIP] = 0.0;
        let input = noise(0.2, RATE as usize);
        exactly_later(&run(&params, &input), &input, LATE);
    }

    #[test]
    fn the_clip_holds_a_sudden_tone_down_from_the_start() {
        // 0 dB at 1 kHz out of nowhere, the line at −30 dB (0.032): within 5 ms of its start it is at the line.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[CLIP] = 0.0;
        let input: Vec<f32> = (0..RATE as usize / 10)
            .map(|i| sine(1000.0, 1.0, i))
            .collect();
        let output = run(&params, &input);
        let peak = output[LATE + 240..]
            .iter()
            .fold(0.0f32, |a, &b| a.max(b.abs()));
        assert!(peak < 0.05, "the peak got through at {peak}");
    }

    #[test]
    fn the_clip_is_not_held_back_by_depth_ratio_or_attack() {
        // 0 dB, 30 dB over the line, Clip 0 dB: Depth 0, Ratio 1:1 and a slow attack would leave it alone, the Clip
        // still brings it down to the line, at 1 kHz and at 4630 Hz.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[CLIP] = 0.0;
        params[DEPTH] = 0.0;
        params[RATIO] = 0.0;
        params[ATTACK] = 1.0;
        for hz in [1000.0, 4630.0] {
            let input: Vec<f32> = (0..2 * RATE as usize).map(|i| sine(hz, 1.0, i)).collect();
            let output = run(&params, &input);
            let change = 20.0 * (rms(&output) / rms(&input)).log10();
            assert!((-32.0..-28.0).contains(&change), "{hz} Hz: {change} dB");
        }
        // Clip off, 1:1, Depth 0: the input as it was, its latency later.
        params[CLIP] = 1.0;
        let input: Vec<f32> = (0..RATE as usize).map(|i| sine(1000.0, 1.0, i)).collect();
        exactly_later(&run(&params, &input), &input, LATE);
    }

    #[test]
    fn the_latency_is_an_fft_and_a_hop_and_a_negative_attacks_on_top() {
        let latency = |params: &[f32], rate: f32| SpectralCeilingState::new(params, rate).latency();
        let mut params = DEFAULTS;
        assert_eq!(latency(&params[..], RATE), LATE);
        params[CLIP] = 0.5;
        assert_eq!(latency(&params[..], RATE), LATE);
        // −20 ms: 960 frames more at 48 kHz; at 96 and 192 kHz the FFT doubles and quadruples, and so does the wait.
        params[ATTACK] = 0.0;
        assert_eq!(latency(&params[..], RATE), LATE + 960);
        assert_eq!(latency(&params[..], 2.0 * RATE), 2 * LATE + 1920);
        assert_eq!(latency(&params[..], 4.0 * RATE), 4 * LATE + 3840);
        // 2.9 Hz: 16384 points and a hop.
        params[ATTACK] = DEFAULTS[ATTACK];
        params[RESOLUTION] = 1.0;
        assert_eq!(latency(&params[..], RATE), 16384 + 4096);
    }

    #[test]
    fn a_new_resolution_takes_over_at_once() {
        // Its own Resolution moved: the new FFT's latency straight away. (Settings' is never set here: it is global,
        // and the other tests run alongside.)
        let mut state = SpectralCeilingState::new(&DEFAULTS, RATE);
        let mut params = DEFAULTS;
        params[RESOLUTION] = 1.0 / 6.0;
        state.refresh(&params, RATE);
        assert_eq!(state.latency(), 512 + 128);
        state.refresh(&DEFAULTS, RATE);
        assert_eq!(state.latency(), LATE);
    }

    #[test]
    fn a_negative_attack_waits_and_says_how_long() {
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[ATTACK] = 0.0;
        let wait = LATE + 960;
        assert_eq!(SpectralCeilingState::new(&params, RATE).latency(), wait);
        let input: Vec<f32> = (0..RATE as usize).map(|i| sine(1000.0, 0.01, i)).collect();
        exactly_later(&run(&params, &input), &input, wait);
        let mut effect = crate::AudioEffect::new(SPECTRAL_CEILING, RATE).unwrap();
        effect.set_parameter(ATTACK, 0.0).unwrap();
        assert_eq!(effect.running_latency(), wait);
        effect.set_parameter(0, 0.0).unwrap();
        assert_eq!(effect.running_latency(), 0);
    }

    #[test]
    fn the_ratio_turns_a_hit_down_from_its_start_not_its_tail() {
        // A hi-hat's kind of hit: a 5120 Hz burst out of silence, 24 dB over the line, Clip off, the default 4:1 and
        // 5 ms attack, Depth 30 dB: 18 dB off, its first 20 ms as much as the rest.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[DEPTH] = 1.0;
        let onset = RATE as usize / 5;
        let burst = RATE as usize / 10;
        let input: Vec<f32> = (0..RATE as usize / 2)
            .map(|i| match i.checked_sub(onset) {
                Some(t) if t < burst => sine(5120.0, 0.5, t),
                _ => 0.0,
            })
            .collect();
        let output = run(&params, &input);
        let ms = |x: usize| x * RATE as usize / 1000;
        let level = |x: &[f32], from: usize, to: usize| {
            let part = &x[from..to];
            (part.iter().map(|v| v * v).sum::<f32>() / part.len() as f32).sqrt()
        };
        let change = |from: usize, to: usize| {
            let heard = level(&output, LATE + onset + from, LATE + onset + to);
            20.0 * (heard / level(&input, onset + from, onset + to)).log10()
        };
        let start = change(ms(2), ms(20));
        let rest = change(ms(40), ms(90));
        assert!(start < -8.0, "the start only came down {start} dB");
        assert!(
            start < rest + 3.0,
            "the start {start} dB, the rest {rest} dB"
        );
    }

    #[test]
    fn an_old_save_keeps_its_attack() {
        use crate::spectral_ducker::upgrade;
        let mut params = DEFAULTS;
        params[OLD_ATTACK] = 0.0;
        upgrade(&mut params, PARAMS - 2, OLD_ATTACK, ATTACK, RESOLUTION);
        assert_eq!(attack_ms(params[ATTACK]), 0.0);
        // 0.0.31–0.0.36 saved 0 ms anywhere up to a quarter; it stays 0 ms.
        let mut params = DEFAULTS;
        params[ATTACK] = 0.24;
        upgrade(&mut params, PARAMS - 1, OLD_ATTACK, ATTACK, RESOLUTION);
        assert_eq!(attack_ms(params[ATTACK]), 0.0);
        // A save from 0.0.37 on keeps its own (0.5 ms).
        let mut params = DEFAULTS;
        params[ATTACK] = 0.237;
        upgrade(&mut params, PARAMS, OLD_ATTACK, ATTACK, RESOLUTION);
        assert_eq!(params[ATTACK], 0.237);
    }
}
