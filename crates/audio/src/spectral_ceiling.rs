//! Spectral Ceiling (module type [`SPECTRAL_CEILING`]), Honeydew's own effect: a resonance suppressor. Whatever pokes
//! above a tilted threshold line, as the Analyzer draws the spectrum, is turned down; everything under the line is
//! left exactly as it was.
//!
//! **Params**, normalized, in this order (the saved one): 0 Enable, [`THRESHOLD`], [`TILT`], [`RATIO`], [`CLIP`],
//! [`DEPTH`], [`OLD_ATTACK`], [`RELEASE`], [`LOW`], [`HIGH`], [`DELTA`], [`ATTACK`]. Post Gain, Mix and Wet Pan are the rack's
//! (`CommonModule`). The laws from `v`:
//! - Threshold `−60 + 60v` dB, the line.
//! - Tilt `−12 + 24v` dB/octave around 1 kHz, the Analyzer's convention: a bin reads `level + tilt·log2(f/1000)`, so
//!   the Analyzer's `Default` display is +4.5 (white noise reads flat at 0, pink at +3, brown at +6).
//! - Ratio `20^v`:1, how far what is over the line comes down: an excess `e` dB leaves `e/ratio`.
//! - Clip `24v` dB over the line, a ceiling per frequency; `Off` at 1. Each peak of the spectrum over the line plus
//!   Clip is held at it, by the same bells, on its own: not Depth, Attack or Release, nor the ratio (a band's cut is
//!   the larger of the ratio's and the Clip's). Where a peak is and how loud are read between the bins (a parabola
//!   through the loudest bin and its neighbours), and the two bells either side of it share its cut, solved over the
//!   bells' real shapes ([`CLIP_PASSES`] Gauss–Seidel passes), so it lands on the ceiling within about a dB wherever it
//!   falls. The audio waits [`LOOK`] frames, so the detector's window is centred on what is heard and the cut
//!   is in place when a hit arrives. It never clips the waveform: what is under the ceiling is left
//!   as it is (0.0.34; 0.0.31–0.0.33 clipped the samples of eight wide bands, which a broad sound such as a hi-hat
//!   hit far under the line).
//! - Depth `30v` dB, the most the ratio lowers a band.
//! - Attack −20 to 100 ms ([`crate::spectral_ducker::attack_ms`]), Release `10·100^v` ms (10–1000), the ratio's
//!   reduction's ballistics. Below 0 ms the reduction is at once and the audio waits that much longer; at 0 ms and below a second, fast detector
//!   ([`FAST`]-point, every [`TICK`] samples) watches the high bands, so a sudden high resonance is caught within a few
//!   ms. Its bins are eight times as wide as the main detector's, so a broad sound reads [`FAST_WIDE_DB`] hotter in
//!   them: that much comes off what it reads.
//! - Low and High `20·1000^v` Hz, the range it works in; outside it nothing is touched.
//! - Delta: on from 0.5, the output is what is taken away (input − output), to hear what it removes.
//!
//! **Detection.** The mid `(L + R)/2` (the Analyzer's `L + R`) through a periodic-Hann [`FRAME`]-point FFT every
//! [`HOP`] samples, normalised as the Analyzer's (`2/Σw`, a full-scale sine reads 0 dB), so the threshold is the line
//! the user reads off the Analyzer at the same tilt. Each of [`BANDS`] bands, 1/10 octave apart from 20 Hz, takes the
//! loudest tilted bin under it.
//!
//! **Lookahead, no other latency.** The audio itself never goes through the FFT: it runs through a cascade of minimum-phase peaking
//! filters, one per band (RBJ bells 1/10 octave wide, so neighbours meet at half their cut and sum to about the cut
//! between them), each at minus its band's reduction. Neighbouring bells add up where they overlap, so each band's cut
//! gives back half of what its neighbours already cut there ([`SPREAD`]): a lone resonance gets its whole cut, a broad
//! region about what was asked, not half again as much. A band at 0 dB is the identity, exactly, and skipped; so the
//! output is only delayed by the lookahead, live or rendered (the engine's delay compensation lines the rest of the
//! song up with it), and frequencies under the line are untouched. The detector looks back (its window is centred
//! [`FRAME`]/2 samples ago), so the audio always waits [`LOOK`] (27 ms at 48 kHz) and a negative attack's on top: the
//! ratio's reduction is heard as at the Attack alone and the Clip's on its window's centre. (0.0.31–0.0.34 waited
//! only with the Clip on or a negative attack, so the ratio turned a hi-hat's hit down a few tens of ms late: its
//! start through, its tail lowered.)
//!
//! Nothing allocates while it runs: [`SpectralCeilingState::new`] makes every buffer.

use crate::biquad::flush;
use crate::slicer::fft;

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
/// Enable and the eleven above.
pub const PARAMS: usize = 12;

/// A new module's params: Threshold −30 dB, Tilt +4.5 dB/oct (the Analyzer's default), Ratio 4:1 (`ln 4/ln 20`), Clip
/// off, Depth 12 dB, Attack 5 ms, Release 100 ms, Low 20 Hz, High 20 kHz, Delta off.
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
];

/// The fast detector's FFT size (0 ms and negative attacks).
pub const FAST: usize = 256;
const FAST_BINS: usize = FAST / 2 + 1;
/// How much hotter a broad sound reads in the fast detector's bins than in the main one's (`10·log10(FRAME/FAST)`).
pub const FAST_WIDE_DB: f32 = 9.031;
/// The lookahead, frames: the main detector's window centred on what is heard, a hop early at most. The audio always
/// waits it (0.0.35; before, only with the Clip on, and the ratio's reduction came half a window late).
pub const LOOK: usize = FRAME / 2 + HOP;
/// The most the Clip lowers a band, dB.
const CLIP_MOST_DB: f64 = 60.0;
/// How fast the Clip's cut lets go, per tick (it comes in at once).
const CLIP_FALL: f64 = 0.5;
/// The Clip's solve: passes, and how much of what is short each takes.
pub const CLIP_PASSES: usize = 6;
const CLIP_RELAX: f64 = 0.8;
/// The bells a peak's cut is summed over: from two below the nearest one under it to three above.
const CLIP_TERMS: usize = 6;
/// The parts' delays' history, ticks: the longest lookahead and a little.
const RING: usize = crate::spectral_ducker::LOOK_FRAMES / TICK + 2;

/// A peak over the Clip's ceiling, for its solve.
#[derive(Clone, Copy)]
struct Peak {
    /// What it is over the ceiling, and the cut the solve has given it so far (dB).
    over: f64,
    cut: f64,
    /// The bells either side of it and their shares of its cut.
    shares: [(usize, f64); 2],
    /// The first bell its cut is summed over, how many, and each one's terms there (`(1 − Ω²)²` and `(Ω/Q)²`).
    first: usize,
    terms: usize,
    u: [f64; CLIP_TERMS],
    v: [f64; CLIP_TERMS],
}

impl Peak {
    const NONE: Self = Self {
        over: 0.0,
        cut: 0.0,
        shares: [(0, 0.0); 2],
        first: 0,
        terms: 0,
        u: [0.0; CLIP_TERMS],
        v: [0.0; CLIP_TERMS],
    };
}

/// The detector's FFT size and hop, samples (the Analyzer's size).
pub const FRAME: usize = 2048;
pub const HOP: usize = 256;
const BINS: usize = FRAME / 2 + 1;
/// The bands: 1/10 octave apart from [`LOWEST_HZ`], up to 20.48 kHz.
pub const BANDS: usize = 101;
pub const LOWEST_HZ: f32 = 20.0;
pub const BANDS_PER_OCTAVE: f32 = 10.0;
/// The reductions glide toward the detector's every this many samples, and the filters follow.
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

/// One band: its bins, its filter and its reduction.
#[derive(Clone, Copy)]
struct Band {
    /// The detector bins it reads, inclusive.
    lo: usize,
    hi: usize,
    /// The fast detector's bins, inclusive, and whether the fast detector reads it at all (a band a bin wide or more).
    fast_lo: usize,
    fast_hi: usize,
    fast: bool,
    /// Below Nyquist's margin and inside Low…High.
    live: bool,
    cos: f64,
    alpha: f64,
    /// `tan(w0/2)` and `1/Q`: the bell's shape, for the Clip's solve.
    tan_half: f64,
    q_inv: f64,
    /// The ratio's reduction the detectors ask for, the ratio's now, the Clip's now and the band's now (the larger),
    /// all dB, positive.
    target: f64,
    ratio_env: f64,
    clip_env: f64,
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
        fast_lo: 1,
        fast_hi: 1,
        fast: false,
        live: false,
        cos: 1.0,
        alpha: 0.0,
        tan_half: 1.0,
        q_inv: 1.0,
        target: 0.0,
        ratio_env: 0.0,
        clip_env: 0.0,
        env: 0.0,
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a2: 0.0,
        s: [[0.0; 2]; 2],
    };

    /// The bell at minus the reduction now: identity at 0 dB, exactly.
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

/// Spectral Ceiling's state.
pub struct SpectralCeilingState {
    rate: f32,
    /// The last [`FRAME`] mids, a ring whose oldest is at `at`.
    input: Box<[f32]>,
    at: usize,
    /// Samples since the last detector frame, and since the last tick.
    hop_count: usize,
    tick_count: usize,
    window: Box<[f64]>,
    re: Box<[f64]>,
    im: Box<[f64]>,
    /// Each bin's `log2(f/1000)`.
    octaves: Box<[f32]>,
    bands: Box<[Band]>,
    /// Each band's cut as the detector asks for it, before the neighbours' share comes off.
    asked: Box<[f64]>,
    /// The Clip's cut of each band from the last frame, and the peaks it was solved for (how many).
    clip_main: Box<[f64]>,
    peaks: Box<[Peak]>,
    peak_count: usize,
    /// The bands that run this tick, in order, and how many.
    active: Box<[usize]>,
    active_len: usize,
    /// Each band's tilted level for the display, dB, falling at [`FALL_DB_S`].
    shown: Box<[f32]>,
    norm: f64,
    threshold: f32,
    tilt: f32,
    ratio: f32,
    clip: Option<f32>,
    depth: f64,
    attack: f64,
    release: f64,
    low: f32,
    high: f32,
    delta: bool,
    /// The audio's wait at a negative attack or with the Clip on.
    look: crate::spectral_ducker::Lookahead,
    /// Each tick's ratio targets and Clip cuts, [`RING`] ticks of them, the newest at `ring_at`; and how many ticks
    /// ago each is heard.
    ratio_ring: Box<[f64]>,
    clip_ring: Box<[f32]>,
    ring_at: usize,
    ratio_ago: usize,
    clip_ago: usize,
    /// The fast detector: on at 0 ms and below; its window, buffers, each bin's octave and each band's ask.
    fast_on: bool,
    fast_window: Box<[f64]>,
    fast_norm: f64,
    fast_re: Box<[f64]>,
    fast_im: Box<[f64]>,
    fast_octaves: Box<[f32]>,
    fast_asked: Box<[f64]>,
}

impl SpectralCeilingState {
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
            octaves: vec![0.0; BINS].into(),
            bands: vec![Band::REST; BANDS].into(),
            asked: vec![0.0; BANDS].into(),
            clip_main: vec![0.0; BANDS].into(),
            peaks: vec![Peak::NONE; BANDS].into(),
            peak_count: 0,
            active: vec![0; BANDS].into(),
            active_len: 0,
            shown: vec![FLOOR_DB; BANDS].into(),
            norm,
            threshold: -30.0,
            tilt: 4.5,
            ratio: 4.0,
            clip: None,
            depth: 12.0,
            attack: 1.0,
            release: 1.0,
            low: 20.0,
            high: 20_000.0,
            delta: false,
            look: crate::spectral_ducker::Lookahead::new(),
            ratio_ring: vec![0.0; RING * BANDS].into(),
            clip_ring: vec![0.0; RING * BANDS].into(),
            ring_at: 0,
            ratio_ago: 0,
            clip_ago: 0,
            fast_on: false,
            fast_window: (0..FAST)
                .map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / FAST as f64).cos())
                .collect(),
            fast_norm: 4.0 / FAST as f64,
            fast_re: vec![0.0; FAST].into(),
            fast_im: vec![0.0; FAST].into(),
            fast_octaves: vec![0.0; FAST_BINS].into(),
            fast_asked: vec![0.0; BANDS].into(),
        };
        state.refresh(params, sample_rate);
        state
    }

    /// Takes the params (and, when it changed, the rate). Running reductions and filters carry on.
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
        self.depth = f64::from(30.0 * v(DEPTH));
        let ms = |ms: f32| f64::from(ms) * 1e-3 * f64::from(sample_rate);
        let coefficient = |samples: f64| 1.0 - (-(TICK as f64) / samples.max(1.0)).exp();
        let attack = crate::spectral_ducker::attack_ms(v(ATTACK));
        self.attack = coefficient(ms(attack));
        // The audio waits for the detectors' windows to be centred on what is heard ([`LOOK`]), and a negative attack's
        // lookahead on top (0.0.35: the ratio's reduction read a window centred half a window back, so a hit's start
        // went through and its tail was turned down). The ratio's is heard as it is asked for, its attack's time
        // early; the Clip's, which comes in at once, that much later: on its window's centre.
        // (At 192 kHz the wait's room cuts −20 ms to about −14.6.)
        let room = (crate::spectral_ducker::LOOK_FRAMES - 1 - LOOK) as f64;
        let ahead = ms(-attack).clamp(0.0, room);
        self.look.set(LOOK as f64 + ahead);
        let look = self.look.delay;
        let ticks = |frames: usize| ((frames + TICK / 2) / TICK).min(RING - 1);
        self.ratio_ago = ticks(look.saturating_sub(LOOK + ahead.round() as usize));
        self.clip_ago = ticks(look.saturating_sub(LOOK));
        self.fast_on = attack <= 0.0;
        self.release = coefficient(ms(10.0 * 100f32.powf(v(RELEASE))));
        self.low = 20.0 * 1000f32.powf(v(LOW));
        self.high = 20.0 * 1000f32.powf(v(HIGH));
        self.delta = v(DELTA) >= 0.5;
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

    /// How late the audio comes out, frames: [`LOOK`], and a negative attack's lookahead on top.
    pub fn latency(&self) -> usize {
        self.look.delay
    }

    /// The bands' bins and filter constants at [`Self::rate`].
    fn place_bands(&mut self) {
        let rate = f64::from(self.rate);
        let bin_hz = rate / FRAME as f64;
        for (k, octave) in self.octaves.iter_mut().enumerate() {
            *octave = if k == 0 {
                0.0
            } else {
                ((k as f64 * bin_hz) / 1000.0).log2() as f32
            };
        }
        let fast_hz = rate / FAST as f64;
        for (k, octave) in self.fast_octaves.iter_mut().enumerate() {
            *octave = if k == 0 {
                0.0
            } else {
                ((k as f64 * fast_hz) / 1000.0).log2() as f32
            };
        }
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
            let fast_lo = ((hz / half / fast_hz).ceil() as usize).clamp(1, FAST_BINS - 1);
            let fast_hi = ((hz * half / fast_hz).floor() as usize).clamp(1, FAST_BINS - 1);
            (band.fast_lo, band.fast_hi, band.fast) = (fast_lo, fast_hi, fast_lo <= fast_hi);
            let w0 = (std::f64::consts::TAU * hz / rate).min(0.99 * std::f64::consts::PI);
            let sin = w0.sin();
            band.cos = w0.cos();
            band.alpha = sin * (std::f64::consts::LN_2 / 2.0 * width * w0 / sin).sinh();
            band.tan_half = (w0 / 2.0).tan();
            band.q_inv = 2.0 * band.alpha / sin;
            band.set_gain();
        }
    }

    /// Silence: no reduction, no filter memory.
    pub fn reset(&mut self) {
        self.input.fill(0.0);
        (self.at, self.hop_count, self.tick_count) = (0, 0, 0);
        for band in self.bands.iter_mut() {
            (band.target, band.ratio_env, band.clip_env) = (0.0, 0.0, 0.0);
            (band.env, band.s) = (0.0, [[0.0; 2]; 2]);
            band.set_gain();
        }
        self.active_len = 0;
        self.shown.fill(FLOOR_DB);
        self.fast_asked.fill(0.0);
        self.clip_main.fill(0.0);
        self.peak_count = 0;
        self.ratio_ring.fill(0.0);
        self.clip_ring.fill(0.0);
        self.look.clear();
    }

    /// The deepest band's reduction now, dB (positive), for the meter.
    pub fn reduction_db(&self) -> f32 {
        self.bands.iter().fold(0.0f64, |a, b| a.max(b.env)) as f32
    }

    /// For the display: each band's tilted level (dB, what the threshold is compared with), then each band's
    /// reduction now (dB, positive). `out` holds `2·BANDS`.
    pub fn view(&self, out: &mut [f32]) {
        let (levels, reductions) = out.split_at_mut(BANDS);
        levels.copy_from_slice(&self.shown);
        for (r, band) in reductions.iter_mut().zip(self.bands.iter()) {
            *r = band.env as f32;
        }
    }

    /// One frame of `l` and `r` in; the same frame out, with what pokes over the line turned down.
    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        // The detector hears it now; the audio comes its lookahead later.
        self.input[self.at] = 0.5 * (l + r);
        let (l, r) = self.look.run(l, r);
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
        let (mut y_l, mut y_r) = (f64::from(l), f64::from(r));
        for &k in &self.active[..self.active_len] {
            let band = &mut self.bands[k];
            y_l = band.run(0, y_l);
            y_r = band.run(1, y_r);
        }
        let (y_l, y_r) = (flush(y_l as f32), flush(y_r as f32));
        if self.delta {
            (l - y_l, r - y_r)
        } else {
            (y_l, y_r)
        }
    }

    /// The fast detector, every tick at 0 ms and below: [`FAST`] mids centred on what is heard [`LOOK`] from now (its
    /// attack's time early, as the audio waits that much more), each band it reads asking as the main detector's
    /// would (less [`FAST_WIDE_DB`]).
    fn detect_fast(&mut self) {
        for i in 0..FAST {
            let at = (self.at + FRAME - LOOK - FAST / 2 + i) % FRAME;
            self.fast_re[i] = f64::from(self.input[at]) * self.fast_window[i];
        }
        self.fast_im.fill(0.0);
        fft(&mut self.fast_re, &mut self.fast_im);
        let bins = self.fast_re[1..FAST_BINS]
            .iter_mut()
            .zip(&self.fast_im[1..FAST_BINS]);
        for ((re, im), &octave) in bins.zip(&self.fast_octaves[1..]) {
            let magnitude = (re.hypot(*im) * self.fast_norm).max(1e-6);
            let db = (20.0 * magnitude.log10()) as f32;
            *re = f64::from(db.max(FLOOR_DB) + self.tilt * octave - FAST_WIDE_DB);
        }
        for (band, asked) in self.bands.iter().zip(self.fast_asked.iter_mut()) {
            *asked = 0.0;
            if !(band.fast && band.live) {
                continue;
            }
            let level = self.fast_re[band.fast_lo..=band.fast_hi]
                .iter()
                .fold(f64::NEG_INFINITY, |a, &b| a.max(b)) as f32;
            *asked = ask(level - self.threshold, self.ratio, self.depth);
        }
        for k in 0..BANDS {
            let fast = take_share(&self.fast_asked, k);
            let band = &mut self.bands[k];
            band.target = band.target.max(fast);
        }
    }

    /// The reductions glide toward the detectors': the ratio's at the Attack and Release, the Clip's at once (letting
    /// go over a few ticks), each as late as the lookahead lines it up; the bands that cut, or still ring, run.
    fn tick(&mut self) {
        let clipping = self.clip.is_some();
        if self.fast_on {
            self.detect_fast();
        }
        // This tick's asks into the rings; then the rows each part is heard from.
        let now = self.ring_at * BANDS;
        for (k, band) in self.bands.iter().enumerate() {
            self.ratio_ring[now + k] = band.target;
            self.clip_ring[now + k] = self.clip_main[k] as f32;
        }
        let newest = self.ring_at;
        let row = move |ago: usize| ((newest + RING - ago) % RING) * BANDS;
        let ratio_row = row(self.ratio_ago);
        let clip_row = row(self.clip_ago);
        self.ring_at = (self.ring_at + 1) % RING;
        self.active_len = 0;
        for (k, band) in self.bands.iter_mut().enumerate() {
            let before = band.env;
            let target = self.ratio_ring[ratio_row + k];
            let speed = if target > band.ratio_env {
                self.attack
            } else {
                self.release
            };
            band.ratio_env += (target - band.ratio_env) * speed;
            if target == 0.0 && band.ratio_env < 1e-4 {
                band.ratio_env = 0.0;
            }
            let clip = if clipping {
                f64::from(self.clip_ring[clip_row + k])
            } else {
                0.0
            };
            if clip >= band.clip_env {
                band.clip_env = clip;
            } else {
                band.clip_env += (clip - band.clip_env) * CLIP_FALL;
                if clip == 0.0 && band.clip_env < 1e-4 {
                    band.clip_env = 0.0;
                }
            }
            band.env = band.ratio_env.max(band.clip_env);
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

    /// The last [`FRAME`] mids through the FFT: each band's level against the line, and the reductions it asks for.
    fn detect(&mut self) {
        for i in 0..FRAME {
            self.re[i] = f64::from(self.input[(self.at + i) % FRAME]) * self.window[i];
        }
        self.im.fill(0.0);
        fft(&mut self.re, &mut self.im);
        // Each bin's tilted level, dB, kept in `re`.
        let bins = self.re[1..BINS].iter_mut().zip(&self.im[1..BINS]);
        for ((re, im), &octave) in bins.zip(&self.octaves[1..]) {
            let magnitude = (re.hypot(*im) * self.norm).max(1e-6);
            let db = (20.0 * magnitude.log10()) as f32;
            *re = f64::from(db.max(FLOOR_DB) + self.tilt * octave);
        }
        let fall = FALL_DB_S * HOP as f32 / self.rate;
        self.peak_count = 0;
        let mut last_peak = 0;
        for k in 0..BANDS {
            let band = self.bands[k];
            let (mut loudest, mut level) = (band.lo, f64::NEG_INFINITY);
            for (i, &db) in self.re.iter().enumerate().take(band.hi + 1).skip(band.lo) {
                if db > level {
                    (loudest, level) = (i, db);
                }
            }
            self.shown[k] = (level as f32).max(self.shown[k] - fall).max(FLOOR_DB);
            self.asked[k] = match band.live {
                true => ask(level as f32 - self.threshold, self.ratio, self.depth),
                false => 0.0,
            };
            if band.live && self.clip.is_some() && loudest != last_peak {
                last_peak = loudest;
                self.add_peak(loudest);
            }
        }
        for (k, band) in self.bands.iter_mut().enumerate() {
            band.target = take_share(&self.asked, k);
        }
        if self.clip.is_some() {
            self.solve_clip();
        }
    }

    /// Bin `i` of the last frame (its tilted level in `re`), when it is a peak over the Clip's ceiling: where it is
    /// and how loud, read between the bins, and the bells that share its cut.
    fn add_peak(&mut self, i: usize) {
        let Some(clip) = self.clip else { return };
        if i < 2 || i + 1 >= BINS || self.re[i] < self.re[i - 1] || self.re[i] < self.re[i + 1] {
            return;
        }
        let (a, b, c) = (self.re[i - 1], self.re[i], self.re[i + 1]);
        let curve = a - 2.0 * b + c;
        let offset = if curve < 0.0 {
            (0.5 * (a - c) / curve).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let over = (b - 0.25 * (a - c) * offset) - f64::from(self.threshold + clip);
        if over <= 0.0 {
            return;
        }
        let rate = f64::from(self.rate);
        let hz = (i as f64 + offset) * rate / FRAME as f64;
        let at = f64::from(BANDS_PER_OCTAVE) * (hz / f64::from(LOWEST_HZ)).log2();
        let below = at.floor();
        let mut shares = [(0, 0.0); 2];
        let mut sum = 0.0;
        for (share, k) in shares.iter_mut().zip([below, below + 1.0]) {
            if (0.0..BANDS as f64).contains(&k) && self.bands[k as usize].live {
                let d = at - k;
                *share = (k as usize, 1.0 / (1.0 + 4.0 * d * d));
                sum += share.1 * share.1;
            }
        }
        if sum == 0.0 {
            return;
        }
        for share in shares.iter_mut() {
            share.1 /= sum;
        }
        let first = (below.max(2.0) as usize - 2).min(BANDS - 1);
        let terms = CLIP_TERMS.min(BANDS - first);
        let tan = (std::f64::consts::PI * hz / rate)
            .min(0.495 * std::f64::consts::PI)
            .tan();
        let peak = &mut self.peaks[self.peak_count];
        *peak = Peak {
            over: over.min(CLIP_MOST_DB),
            cut: 0.0,
            shares,
            first,
            terms,
            ..Peak::NONE
        };
        for (t, band) in self.bands[first..first + terms].iter().enumerate() {
            let omega = tan / band.tan_half;
            peak.u[t] = (1.0 - omega * omega).powi(2);
            peak.v[t] = (omega * band.q_inv).powi(2);
        }
        self.peak_count += 1;
    }

    /// The Clip's cuts: each peak's cut shared by the bells either side of it, until what all the bells take off
    /// where it is meets what it is over the ceiling (their real shapes, which widen as they deepen).
    fn solve_clip(&mut self) {
        self.clip_main.fill(0.0);
        for _ in 0..CLIP_PASSES {
            for peak in self.peaks[..self.peak_count].iter_mut() {
                let bells = &self.clip_main[peak.first..peak.first + peak.terms];
                let mut taken = 0.0;
                for ((&cut, &u), &v) in bells.iter().zip(&peak.u).zip(&peak.v) {
                    if cut > 0.0 {
                        taken += bell_cut(u, v, cut);
                    }
                }
                let cut = CLIP_RELAX
                    .mul_add(peak.over - taken, peak.cut)
                    .clamp(0.0, CLIP_MOST_DB);
                for &(k, share) in &peak.shares {
                    if share > 0.0 {
                        self.clip_main[k] =
                            (cut - peak.cut).mul_add(share, self.clip_main[k]).max(0.0);
                    }
                }
                peak.cut = cut;
            }
        }
        for cut in self.clip_main.iter_mut() {
            *cut = cut.min(CLIP_MOST_DB);
        }
    }
}

/// The ratio's reduction for a band `excess` dB over the line: down to `excess/ratio` over it, at most `depth`.
fn ask(excess: f32, ratio: f32, depth: f64) -> f64 {
    if excess <= 0.0 {
        return 0.0;
    }
    f64::from(excess - excess / ratio).min(depth)
}

/// What a bell `cut` dB deep takes off where its terms are `u = (1 − Ω²)²` and `v = (Ω/Q)²` (dB, positive): the
/// RBJ peaking filter's magnitude, Ω its prewarped frequency over the centre's.
#[inline]
fn bell_cut(u: f64, v: f64, cut: f64) -> f64 {
    let a2 = 10f64.powf(-cut / 20.0);
    10.0 * ((u + v / a2) / (u + a2 * v)).log10()
}

/// Band `k`'s cut of what each band asks, less half its neighbours' bells' share there.
fn take_share(asked: &[f64], k: usize) -> f64 {
    GIVE_BACK.mul_add(-shared(asked, k), asked[k]).max(0.0)
}

/// What band `k`'s neighbours' bells already cut there, of what each band asks.
fn shared(asked: &[f64], k: usize) -> f64 {
    let mut shared = 0.0;
    for (d, &share) in SPREAD.iter().enumerate() {
        let d = d + 1;
        let below = k.checked_sub(d).map_or(0.0, |j| asked[j]);
        let above = asked.get(k + d).copied().unwrap_or(0.0);
        shared += share * (below + above);
    }
    shared
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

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

    #[test]
    fn under_the_line_nothing_changes_at_all() {
        // −40 dB at 1 kHz under a −30 dB line (tilt 0 reads it as is): bit for bit the input, its lookahead later.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        let input: Vec<f32> = (0..RATE as usize).map(|i| sine(1000.0, 0.01, i)).collect();
        let output = run(&params, &input);
        assert!(output[..LOOK].iter().all(|&x| x == 0.0));
        assert_eq!(output[LOOK..], input[..input.len() - LOOK]);
    }

    #[test]
    fn a_tone_over_the_line_comes_down_to_it_with_the_clip() {
        // −10 dB at 1420 Hz, the line at −30 dB, Clip 0 dB, Depth 30 dB: 20 dB over it. 1420 Hz falls halfway between
        // two bands, where their bells meet; the Clip shares its cut between them, so it still comes down to the line.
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
        assert!((-22.0..-18.5).contains(&change), "{change} dB");
    }

    #[test]
    fn only_the_resonance_comes_down() {
        // A loud 4630 Hz resonance over the line and a quiet 300 Hz tone under it: the quiet tone keeps its level.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[CLIP] = 0.0;
        let low: Vec<f32> = (0..2 * RATE as usize)
            .map(|i| sine(300.0, 0.01, i))
            .collect();
        let loud: Vec<f32> = (0..2 * RATE as usize)
            .map(|i| sine(4630.0, 0.3, i))
            .collect();
        let input: Vec<f32> = low.iter().zip(&loud).map(|(a, b)| a + b).collect();
        let output = run(&params, &input);
        // Take the low tone back out with the same filters' view: a 300 Hz correlation.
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
    fn the_module_says_its_lookahead_and_cuts() {
        use crate::{AudioEffect, ProcessContext};
        let mut effect = AudioEffect::new(SPECTRAL_CEILING, RATE).unwrap();
        assert_eq!(effect.latency_samples(), LOOK);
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
        // The lookahead: the input as heard comes that much later.
        let heard = (0..input.len()).map(|i| i.checked_sub(LOOK).map_or(0.0, |j| input[j]));
        for ((x, w), d) in heard.zip(&wet).zip(&delta) {
            assert!((x - w - d).abs() < 1e-6);
        }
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
        // (−30 dB), but whose spectrum reads about −44 dB a bin, under the line. Clip on at 0 dB: bit for bit the
        // input, only later by the Clip's lookahead (0.0.31–0.0.33 clipped it).
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[CLIP] = 0.0;
        let input = noise(0.2, RATE as usize);
        let output = run(&params, &input);
        assert!(output[..LOOK].iter().all(|&x| x == 0.0));
        assert_eq!(output[LOOK..], input[..input.len() - LOOK]);
    }

    #[test]
    fn the_clip_holds_a_sudden_tone_down_from_the_start() {
        // 0 dB at 1 kHz out of nowhere, the line at −30 dB (0.032): the lookahead has the cut in place when it is
        // heard; a bell a tenth of an octave wide takes its first cycles to bite, then it is about at the ceiling.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[CLIP] = 0.0;
        let input: Vec<f32> = (0..RATE as usize / 10)
            .map(|i| sine(1000.0, 1.0, i))
            .collect();
        let output = run(&params, &input);
        let peak = output[LOOK + 480..]
            .iter()
            .fold(0.0f32, |a, &b| a.max(b.abs()));
        assert!(peak < 0.1, "the peak got through at {peak}");
    }

    #[test]
    fn the_clip_is_not_held_back_by_depth_ratio_or_attack() {
        // 0 dB at 1 kHz, 30 dB over the line, Clip 0 dB: Depth 0, Ratio 1:1 and a slow attack would leave it alone,
        // the Clip still brings it down to the line; and to it at 4630 Hz, halfway between two bands.
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[CLIP] = 0.0;
        params[DEPTH] = 0.0;
        params[RATIO] = 0.0;
        params[ATTACK] = 1.0;
        let input: Vec<f32> = (0..2 * RATE as usize)
            .map(|i| sine(1000.0, 1.0, i))
            .collect();
        let output = run(&params, &input);
        let change = 20.0 * (rms(&output) / rms(&input)).log10();
        assert!((-32.0..-28.0).contains(&change), "{change} dB");
        let between: Vec<f32> = (0..2 * RATE as usize)
            .map(|i| sine(4630.0, 1.0, i))
            .collect();
        let output = run(&params, &between);
        let change = 20.0 * (rms(&output) / rms(&between)).log10();
        assert!((-32.0..-28.0).contains(&change), "{change} dB");
        // Clip off, 1:1, Depth 0: the input as it was, its lookahead later.
        params[CLIP] = 1.0;
        let output = run(&params, &input);
        assert_eq!(output[LOOK..], input[..input.len() - LOOK]);
    }

    #[test]
    fn it_always_waits_its_lookahead_and_a_negative_attacks_on_top() {
        let latency = |params: &[f32], rate: f32| SpectralCeilingState::new(params, rate).latency();
        let mut params = DEFAULTS;
        assert_eq!(latency(&params[..], RATE), LOOK);
        params[CLIP] = 0.5;
        assert_eq!(latency(&params[..], RATE), LOOK);
        // −20 ms: 960 frames more at 48 kHz, 1920 at 96 kHz; at 192 kHz what room is left.
        params[ATTACK] = 0.0;
        assert_eq!(latency(&params[..], RATE), LOOK + 960);
        assert_eq!(latency(&params[..], 2.0 * RATE), LOOK + 1920);
        let most = crate::spectral_ducker::LOOK_FRAMES - 1;
        assert_eq!(latency(&params[..], 4.0 * RATE), most);
    }

    #[test]
    fn a_negative_attack_waits_and_says_how_long() {
        let mut params = DEFAULTS;
        params[TILT] = 0.5;
        params[ATTACK] = 0.0;
        let wait = LOOK + 960;
        assert_eq!(SpectralCeilingState::new(&params, RATE).latency(), wait);
        let input: Vec<f32> = (0..RATE as usize).map(|i| sine(1000.0, 0.01, i)).collect();
        let output = run(&params, &input);
        assert!(output[..wait].iter().all(|&x| x == 0.0));
        assert_eq!(output[wait..], input[..input.len() - wait]);
        let mut effect = crate::AudioEffect::new(SPECTRAL_CEILING, RATE).unwrap();
        effect.set_parameter(ATTACK, 0.0).unwrap();
        assert_eq!(effect.running_latency(), wait);
        effect.set_parameter(0, 0.0).unwrap();
        assert_eq!(effect.running_latency(), 0);
    }

    #[test]
    fn the_ratio_turns_a_hit_down_from_its_start_not_its_tail() {
        // A hi-hat's kind of hit: a 5120 Hz burst (a band's centre) out of silence, 24 dB over the line, Clip off,
        // the default 4:1 and 5 ms attack, Depth 30 dB: 18 dB off. 0.0.34 left its first ~15 ms alone and turned it
        // down 20–45 ms in, after the Analyzer had shown its peak; now its first 20 ms come down as much as the rest.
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
            let heard = level(&output, LOOK + onset + from, LOOK + onset + to);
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
        let mut params = DEFAULTS;
        params[OLD_ATTACK] = 0.0;
        crate::spectral_ducker::upgrade(&mut params, PARAMS - 1, OLD_ATTACK, ATTACK);
        assert_eq!(crate::spectral_ducker::attack_ms(params[ATTACK]), 0.0);
    }
}
