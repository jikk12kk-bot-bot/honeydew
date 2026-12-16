//! What Spectral Ceiling, Spectral Ducker and the Analyzer share (0.0.37): the spectral resolution, and the short-time
//! Fourier transform the two effects work in.
//!
//! **Resolution.** How many Hz one point of a spectrum spans: [`RESOLUTION_TEXT`], from 94 Hz down to 2.9 Hz at
//! 48 kHz (an FFT of 512 up to 16384 points; at 44.1 kHz each is about 8 % finer, at 96 kHz and 192 kHz the FFT doubles
//! and quadruples so the Hz stay). Settings `Spectral resolution` sets every Analyzer's and every effect's that is left
//! at `Default` ([`set_resolution`]); finer reads closer tones apart, and takes longer: an effect's audio waits one FFT
//! (43 ms at 23 Hz, 341 ms at 2.9 Hz), which the engine's delay compensation lines the rest of the song up with.
//!
//! **The transform ([`Stft`]).** Both channels go through one periodic-Hann FFT per hop (a quarter of the FFT), left
//! as the real part and right as the imaginary, and each bin gets a gain (both channels the same). What it takes away
//! is overlap-added back through the same window; the output is the input one FFT late less that, so a frame whose
//! gains are all 1 takes nothing away and the audio comes out bit for bit as it went in, only later. A `late` one
//! takes each frame's gains a hop later, once the next frame has been read, so they can look a hop ahead too
//! (Spectral Ceiling's); its audio waits a hop more.
//!
//! Nothing allocates while it runs: [`Stft::new`] makes every buffer for the finest resolution at its rate.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::slicer::fft;

/// The resolutions, coarsest first.
pub const RESOLUTIONS: usize = 6;
/// Their names: Hz per point at 48 kHz.
pub const RESOLUTION_TEXT: [&str; RESOLUTIONS] =
    ["94 Hz", "47 Hz", "23 Hz", "12 Hz", "5.9 Hz", "2.9 Hz"];
/// The default: 23 Hz, a 2048-point FFT at 48 kHz (the Analyzer's before 0.0.37).
pub const DEFAULT_RESOLUTION: usize = 2;

/// Settings `Spectral resolution`, as [`set_resolution`] last set it.
static RESOLUTION: AtomicUsize = AtomicUsize::new(DEFAULT_RESOLUTION);

/// Sets Settings `Spectral resolution` (an index into [`RESOLUTION_TEXT`]): every Analyzer, and every Spectral Ceiling
/// and Ducker at `Default`, takes it within a hop.
pub fn set_resolution(choice: usize) {
    RESOLUTION.store(choice.min(RESOLUTIONS - 1), Ordering::Relaxed);
}

/// Settings `Spectral resolution` as last set.
pub fn resolution() -> usize {
    RESOLUTION.load(Ordering::Relaxed).min(RESOLUTIONS - 1)
}

/// The FFT size of resolution `choice` at `rate`: 512·2^choice at 44.1 and 48 kHz, doubled per octave of rate above
/// (halved below), so the Hz per point stay.
pub fn fft_size(choice: usize, rate: f32) -> usize {
    let octaves = if rate.is_finite() && rate > 0.0 {
        (rate / 48_000.0).log2().round().clamp(-2.0, 2.0) as i32
    } else {
        0
    };
    let base = 512usize << choice.min(RESOLUTIONS - 1);
    if octaves >= 0 {
        base << octaves
    } else {
        base >> -octaves
    }
}

/// The largest FFT at `rate`: the finest resolution's.
pub fn largest_fft(rate: f32) -> usize {
    fft_size(RESOLUTIONS - 1, rate)
}

/// An effect's `Resolution` menu: `Default` (Settings'), then each resolution.
pub const RESOLUTION_ITEMS: [&str; RESOLUTIONS + 1] = [
    "Default", "94 Hz", "47 Hz", "23 Hz", "12 Hz", "5.9 Hz", "2.9 Hz",
];

/// An effect's `Resolution` param `v` (normalized, [`RESOLUTION_ITEMS`]' item round(6v)): `None` for `Default`, else the
/// resolution.
pub fn resolution_param(v: f32) -> Option<usize> {
    let v = if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let item = (v * RESOLUTIONS as f32).round() as usize;
    item.checked_sub(1)
        .map(|choice| choice.min(RESOLUTIONS - 1))
}

/// The floor of a level, dB.
pub const FLOOR_DB: f32 = -120.0;

/// The short-time Fourier transform both spectral effects work in (see the module's doc).
pub(crate) struct Stft {
    /// The FFT size now, and its hop.
    n: usize,
    hop: usize,
    /// Whether a frame's gains come a hop late, and the rings' length now: `n`, or `n` + `hop` when late.
    late: bool,
    len: usize,
    /// The largest it can be: every FFT buffer's size.
    largest: usize,
    /// The last `len` frames in, rings whose oldest is at `at`: the audio, and what is listened to (the mid, or a key).
    left: Box<[f32]>,
    right: Box<[f32]>,
    side: Box<[f32]>,
    /// What is taken away, overlap-added: slot `at` comes out next.
    out_left: Box<[f32]>,
    out_right: Box<[f32]>,
    at: usize,
    /// Frames since the last hop.
    count: usize,
    window: Box<[f64]>,
    re: Box<[f64]>,
    im: Box<[f64]>,
    /// When late: the frame before, waiting for its gains.
    kept_re: Box<[f64]>,
    kept_im: Box<[f64]>,
    side_re: Box<[f64]>,
    side_im: Box<[f64]>,
    /// Each bin's level in the last frame, dB, as the Analyzer reads it (a full-scale sine reads 0 dB): what is
    /// listened to. Bins 0 ..= n/2.
    pub level: Box<[f32]>,
    /// Each bin's gain for the frame, which the effect sets between [`Self::analyze`] and [`Self::synthesize`]
    /// (1: untouched). Bins 0 ..= n/2.
    pub gain: Box<[f64]>,
    /// The Analyzer's normalisation, `2/Σw`.
    norm: f64,
    /// How much of what is overlap-added each frame comes back: 1 over Σ w² across the hops.
    back: f64,
}

impl Stft {
    /// For `rate`, at resolution `choice`; `late`: each frame's gains a hop late ([`Self::synthesize`]).
    pub(crate) fn new(rate: f32, choice: usize, late: bool) -> Self {
        let largest = largest_fft(rate);
        let bins = largest / 2 + 1;
        let ring = largest + if late { largest / 4 } else { 0 };
        let kept = if late { largest } else { 0 };
        let mut stft = Self {
            n: 0,
            hop: 1,
            late,
            len: 1,
            largest,
            left: vec![0.0; ring].into(),
            right: vec![0.0; ring].into(),
            side: vec![0.0; ring].into(),
            out_left: vec![0.0; ring].into(),
            out_right: vec![0.0; ring].into(),
            at: 0,
            count: 0,
            window: vec![0.0; largest].into(),
            re: vec![0.0; largest].into(),
            im: vec![0.0; largest].into(),
            kept_re: vec![0.0; kept].into(),
            kept_im: vec![0.0; kept].into(),
            side_re: vec![0.0; largest].into(),
            side_im: vec![0.0; largest].into(),
            level: vec![FLOOR_DB; bins].into(),
            gain: vec![1.0; bins].into(),
            norm: 1.0,
            back: 1.0,
        };
        stft.set_size(fft_size(choice, rate));
        stft
    }

    /// The FFT size now.
    pub(crate) fn size(&self) -> usize {
        self.n
    }

    /// How late the audio comes out, frames: one FFT, and a hop more when late.
    pub(crate) fn latency(&self) -> usize {
        self.len
    }

    /// The frames between two FFTs.
    pub(crate) fn hop(&self) -> usize {
        self.hop
    }

    /// The largest FFT this one can take.
    pub(crate) fn largest(&self) -> usize {
        self.largest
    }

    /// The FFT size `n` (a power of two, at most [`Self::largest`]); a new size starts from silence. Returns whether it
    /// changed.
    pub(crate) fn set_size(&mut self, n: usize) -> bool {
        let n = n.clamp(16, self.largest);
        if n == self.n {
            return false;
        }
        self.n = n;
        self.hop = n / 4;
        self.len = n + if self.late { self.hop } else { 0 };
        let size = n as f64;
        for (i, w) in self.window[..n].iter_mut().enumerate() {
            *w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / size).cos();
        }
        let sum: f64 = self.window[..n].iter().sum();
        let squares: f64 = self.window[..n].iter().map(|w| w * w).sum();
        self.norm = 2.0 / sum;
        self.back = self.hop as f64 / squares;
        self.clear();
        true
    }

    /// Silence: nothing heard, nothing waiting, every gain 1.
    pub(crate) fn clear(&mut self) {
        for ring in [
            &mut self.left,
            &mut self.right,
            &mut self.side,
            &mut self.out_left,
            &mut self.out_right,
        ] {
            ring.fill(0.0);
        }
        self.kept_re.fill(0.0);
        self.kept_im.fill(0.0);
        (self.at, self.count) = (0, 0);
        self.level.fill(FLOOR_DB);
        self.gain.fill(1.0);
    }

    /// Nothing more taken away: what the frames so far would still take off is dropped, so the audio comes out as it
    /// went in from now on.
    pub(crate) fn drop_taken(&mut self) {
        self.out_left.fill(0.0);
        self.out_right.fill(0.0);
        self.side.fill(0.0);
        self.level.fill(FLOOR_DB);
        self.gain.fill(1.0);
    }

    /// One frame in: the audio `l`, `r` and what is listened to, `side`. Returns the audio of [`Self::latency`] frames
    /// ago, what is taken away from it, and whether a hop is due ([`Self::analyze`], then [`Self::synthesize`]).
    #[inline]
    pub(crate) fn push(&mut self, l: f32, r: f32, side: f32) -> ((f32, f32), (f32, f32), bool) {
        let i = self.at;
        let dry = (self.left[i], self.right[i]);
        let taken = (self.out_left[i], self.out_right[i]);
        (self.out_left[i], self.out_right[i]) = (0.0, 0.0);
        (self.left[i], self.right[i], self.side[i]) = (l, r, side);
        self.at = (i + 1) % self.len;
        self.count += 1;
        let due = self.count >= self.hop;
        if due {
            self.count = 0;
        }
        (dry, taken, due)
    }

    /// The last [`Self::size`] frames through the FFT: the audio's spectrum kept for [`Self::synthesize`], and each
    /// bin's [`Self::level`]: of the side signal pushed, or with `side` false of the audio's mid `(L + R)/2` (the
    /// same thing when the side is that mid, one FFT fewer).
    pub(crate) fn analyze(&mut self, side: bool) {
        let (n, len) = (self.n, self.len);
        // The newest `n` of the ring.
        let first = self.at + len - n;
        for i in 0..n {
            let at = (first + i) % len;
            let w = self.window[i];
            self.re[i] = f64::from(self.left[at]) * w;
            self.im[i] = f64::from(self.right[at]) * w;
        }
        fft(&mut self.re[..n], &mut self.im[..n]);
        if side {
            for i in 0..n {
                let at = (first + i) % len;
                self.side_re[i] = f64::from(self.side[at]) * self.window[i];
                self.side_im[i] = 0.0;
            }
            fft(&mut self.side_re[..n], &mut self.side_im[..n]);
            for k in 0..=n / 2 {
                self.level[k] = db(self.side_re[k], self.side_im[k], self.norm);
            }
        } else {
            mid_levels(
                &self.re[..n],
                &self.im[..n],
                self.norm,
                &mut self.level[..=n / 2],
            );
        }
    }

    /// Each bin's level, dB, of the audio's own mid `(L + R)/2` in the frame [`Self::analyze`] took (before
    /// [`Self::synthesize`]), into `out` (bins 0 ..= n/2).
    pub(crate) fn audio_levels(&self, out: &mut [f32]) {
        let n = self.n;
        mid_levels(&self.re[..n], &self.im[..n], self.norm, &mut out[..=n / 2]);
    }

    /// The frame [`Self::analyze`] took (when late, the one before it, and the new one is kept for the next hop), at
    /// [`Self::gain`]: what the gains take away is overlap-added to come out with it. Gains all 1 take nothing (and
    /// cost no inverse FFT).
    pub(crate) fn synthesize(&mut self) {
        if self.late {
            std::mem::swap(&mut self.re, &mut self.kept_re);
            std::mem::swap(&mut self.im, &mut self.kept_im);
        }
        let (n, len) = (self.n, self.len);
        let half = n / 2;
        if self.gain[..=half].iter().all(|&g| g >= 1.0) {
            return;
        }
        // The part taken away, both halves of the spectrum alike (so each channel stays real), conjugated for the
        // inverse through the forward FFT.
        for k in 0..=half {
            let away = 1.0 - self.gain[k].clamp(0.0, 1.0);
            self.re[k] *= away;
            self.im[k] = -self.im[k] * away;
            if k != 0 && k != half {
                let j = n - k;
                self.re[j] *= away;
                self.im[j] = -self.im[j] * away;
            }
        }
        fft(&mut self.re[..n], &mut self.im[..n]);
        let scale = self.back / n as f64;
        for i in 0..n {
            let at = (self.at + i) % len;
            let w = self.window[i] * scale;
            self.out_left[at] += (self.re[i] * w) as f32;
            self.out_right[at] -= (self.im[i] * w) as f32;
        }
    }
}

/// A magnitude in dB as the Analyzer reads it, at its normalisation `norm`; [`FLOOR_DB`] at the least.
fn db(re: f64, im: f64, norm: f64) -> f32 {
    let magnitude = re.hypot(im) * norm;
    if magnitude > 1e-6 {
        ((20.0 * magnitude.log10()) as f32).max(FLOOR_DB)
    } else {
        FLOOR_DB
    }
}

/// The mid's levels from `Z = L + iR`'s spectrum (`re`, `im`, n points) into `out` (bins 0 ..= n/2):
/// `L_k = (Z_k + conj Z_{n−k})/2`, `R_k = (Z_k − conj Z_{n−k})/2i`, and the mid is their mean.
fn mid_levels(re: &[f64], im: &[f64], norm: f64, out: &mut [f32]) {
    let n = re.len();
    for (k, level) in out.iter_mut().enumerate() {
        let j = (n - k) % n;
        let (ar, ai) = (re[k], im[k]);
        let (br, bi) = (re[j], -im[j]);
        let (dr, di) = (ar - br, ai - bi);
        let mid_re = 0.25 * (ar + br + di);
        let mid_im = 0.25 * (ai + bi - dr);
        *level = db(mid_re, mid_im, norm);
    }
}

/// A display band's bins at FFT size `n` and `rate`: those within half a band (`edge`, a ratio) of `hz`, or the
/// nearest one when none is; inclusive, inside 1 ..= n/2.
pub(crate) fn band_bins(hz: f32, edge: f32, n: usize, rate: f32) -> (usize, usize) {
    let bin_hz = rate / n as f32;
    let top = (n / 2).max(1);
    let nearest = ((hz / bin_hz).round() as usize).clamp(1, top);
    let lo = ((hz / edge / bin_hz).ceil() as usize).clamp(1, top);
    let hi = ((hz * edge / bin_hz).floor() as usize).clamp(1, top);
    if lo <= hi {
        (lo, hi)
    } else {
        (nearest, nearest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sizes_keep_their_hz_at_every_rate() {
        assert_eq!(fft_size(DEFAULT_RESOLUTION, 48_000.0), 2048);
        assert_eq!(fft_size(DEFAULT_RESOLUTION, 44_100.0), 2048);
        assert_eq!(fft_size(0, 48_000.0), 512);
        assert_eq!(fft_size(5, 48_000.0), 16384);
        assert_eq!(fft_size(5, 96_000.0), 32768);
        assert_eq!(fft_size(5, 192_000.0), 65536);
        assert_eq!(largest_fft(48_000.0), 16384);
        assert_eq!(resolution_param(0.0), None);
        assert_eq!(resolution_param(1.0), Some(5));
        assert_eq!(resolution_param(3.0 / 6.0), Some(2));
    }

    /// Runs `input` (both channels) through an STFT of size `n` whose gains `gains(k)` set every frame.
    fn run(n: usize, input: &[f32], gain: impl Fn(usize) -> f64) -> Vec<f32> {
        let mut stft = Stft::new(48_000.0, DEFAULT_RESOLUTION, false);
        stft.set_size(n);
        input
            .iter()
            .map(|&x| {
                let (dry, taken, due) = stft.push(x, x, x);
                if due {
                    stft.analyze(false);
                    for (k, g) in stft.gain[..=n / 2].iter_mut().enumerate() {
                        *g = gain(k);
                    }
                    stft.synthesize();
                }
                dry.0 - taken.0
            })
            .collect()
    }

    #[test]
    fn gains_of_one_give_the_input_back_bit_for_bit_one_fft_late() {
        let input: Vec<f32> = (0..10_000)
            .map(|i| (i as f32 * 0.013).sin() * 0.7)
            .collect();
        let output = run(1024, &input, |_| 1.0);
        assert!(output[..1024].iter().all(|&x| x == 0.0));
        assert_eq!(output[1024..], input[..input.len() - 1024]);
    }

    #[test]
    fn a_gain_of_zero_everywhere_takes_everything_and_half_halves() {
        let input: Vec<f32> = (0..20_000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let silent = run(512, &input, |_| 0.0);
        assert!(silent[2048..].iter().all(|x| x.abs() < 1e-5));
        let half = run(512, &input, |_| 0.5);
        for (y, x) in half[2048..].iter().zip(&input[2048 - 512..]) {
            assert!((y - 0.5 * x).abs() < 1e-5, "{y} {x}");
        }
    }

    #[test]
    fn the_mid_level_reads_a_full_scale_sine_at_0_db() {
        let mut stft = Stft::new(48_000.0, DEFAULT_RESOLUTION, false);
        let n = stft.size();
        // Bin 64 exactly: 1500 Hz at 2048 points.
        for i in 0..n {
            let x = (std::f32::consts::TAU * 1500.0 * i as f32 / 48_000.0).sin();
            stft.push(x, x, x);
        }
        stft.analyze(false);
        assert!(stft.level[64].abs() < 0.01, "{}", stft.level[64]);
        let mid = stft.level[64];
        stft.analyze(true);
        assert!((stft.level[64] - mid).abs() < 1e-3);
    }
}
