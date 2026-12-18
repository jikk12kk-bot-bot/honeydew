//! Convolution Reverb (module type [`CONVOLUTION`]), Honeydew's own effect (0.0.38): the sound played through an
//! impulse response, a recording of a space's echo, here one of [`SPACES`], made on the device.
//!
//! **Params**, normalized, in this order (the saved one): 0 Enable, [`SPACE`], [`DECAY`], [`PRE_DELAY`], [`LOW_CUT`],
//! [`HIGH_CUT`], [`WIDTH`], [`MIX`]. Post Gain, Mix and Wet Pan are the rack's too (`CommonModule`). The laws from `v`:
//! - Space `round(5v)` of [`SPACES`].
//! - Decay `10 + 90v` % of the space's decay time (a shorter echo is quieter too, as in a smaller room).
//! - Pre-delay `200v` ms before the echo starts (beyond the [`HEAD`] frames it always waits).
//! - Low cut `20·50^v` Hz and High cut `1000·20^v` Hz, on the echo only; off at 20 Hz and 20 kHz.
//! - Width `v`: the echo's side signal times `v` (0 mono).
//! - Mix `v`: `dry + v·(wet − dry)`.
//!
//! **How.** Uniformly partitioned convolution in two stages: the first `N` frames of the response in blocks of
//! [`HEAD`] (so the echo waits only [`HEAD`] frames, 2.7 ms at 48 kHz), the rest in blocks of [`TAIL`], whose
//! multiply-adds are spread over the [`TAIL`]/[`HEAD`] head blocks before they are due, so no block carries them all.
//! Both channels share each FFT (left real, right imaginary). A changed Space or Decay builds the response again a
//! piece per head block, from its start, so nothing heavy lands on one block; the echo already sounding finishes on
//! what it was. Nothing allocates while it runs: every buffer is sized for [`MAX_SECONDS`] at [`ConvolutionState::new`].

use std::f32::consts::{PI, TAU};
use std::ops::Range;

use crate::biquad::{Biquad, Response, flush};

/// The module type: Honeydew's own id, which a song file keeps apart from FL Studio Mobile's modules.
pub const CONVOLUTION: u16 = 1013;

pub const SPACE: usize = 1;
pub const DECAY: usize = 2;
pub const PRE_DELAY: usize = 3;
pub const LOW_CUT: usize = 4;
pub const HIGH_CUT: usize = 5;
pub const WIDTH: usize = 6;
pub const MIX: usize = 7;
/// Enable and the seven above.
pub const PARAMS: usize = 8;

/// A new module's params: Hall, its full decay, no pre-delay, no cuts, full width, Mix 30 %.
pub const DEFAULTS: [f32; PARAMS] = [1.0, 0.4, 1.0, 0.0, 0.0, 1.0, 1.0, 0.3];

/// The head stage's block, frames: the echo's wait.
pub const HEAD: usize = 128;
/// The tail stage's block, frames.
pub const TAIL: usize = 2048;
const HEAD_PARTS: usize = TAIL / HEAD;
/// The longest response, s.
pub const MAX_SECONDS: f32 = 4.0;
/// The longest pre-delay, s.
const MAX_PRE_DELAY: f32 = 0.2;
/// A response's energy (the sum of its squares, each side) at the space's full decay: −6 dB of a white input.
const ENERGY: f32 = 0.25;

/// A space: its name, its decay time to −60 dB (s), how much faster the highs die (×), its onset (s), whether it
/// has early reflections, and a flutter period (s, 0 for none).
pub struct Space {
    pub name: &'static str,
    rt60: f32,
    damping: f32,
    onset: f32,
    early: bool,
    flutter: f32,
}

/// The spaces Space picks, in param order.
pub const SPACES: [Space; 6] = [
    Space {
        name: "Room",
        rt60: 0.7,
        damping: 2.5,
        onset: 0.003,
        early: true,
        flutter: 0.0,
    },
    Space {
        name: "Chamber",
        rt60: 1.3,
        damping: 2.0,
        onset: 0.006,
        early: true,
        flutter: 0.0,
    },
    Space {
        name: "Hall",
        rt60: 2.4,
        damping: 1.8,
        onset: 0.012,
        early: true,
        flutter: 0.0,
    },
    Space {
        name: "Plate",
        rt60: 1.8,
        damping: 1.3,
        onset: 0.0005,
        early: false,
        flutter: 0.0,
    },
    Space {
        name: "Cathedral",
        rt60: 4.5,
        damping: 2.2,
        onset: 0.025,
        early: true,
        flutter: 0.0,
    },
    Space {
        name: "Spring",
        rt60: 1.2,
        damping: 1.5,
        onset: 0.001,
        early: false,
        flutter: 0.031,
    },
];

/// Space's index for `v`.
pub fn space_index(v: f32) -> usize {
    ((v.clamp(0.0, 1.0) * (SPACES.len() - 1) as f32).round() as usize).min(SPACES.len() - 1)
}

/// The early reflections: when (s) and how loud, left and right apart.
const EARLY: [(f32, f32, f32); 8] = [
    (0.0071, 0.21, 0.17),
    (0.0113, 0.15, 0.19),
    (0.0167, 0.16, 0.12),
    (0.0219, 0.11, 0.14),
    (0.0297, 0.10, 0.08),
    (0.0381, 0.07, 0.09),
    (0.0463, 0.06, 0.05),
    (0.0587, 0.04, 0.05),
];

/// An in-place radix-2 FFT of a fixed size, its tables made once.
struct Fft {
    rev: Vec<u32>,
    cos: Vec<f32>,
    sin: Vec<f32>,
}

impl Fft {
    fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        Self {
            rev: (0..n as u32)
                .map(|i| i.reverse_bits() >> (32 - bits))
                .collect(),
            cos: (0..n / 2)
                .map(|j| (TAU * j as f32 / n as f32).cos())
                .collect(),
            sin: (0..n / 2)
                .map(|j| -(TAU * j as f32 / n as f32).sin())
                .collect(),
        }
    }

    /// `re` + i·`im` to its spectrum, both as long as the tables were made for.
    fn forward(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.rev.len();
        for (i, &j) in self.rev.iter().enumerate() {
            let j = j as usize;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let (half, step) = (len / 2, n / len);
            for start in (0..n).step_by(len) {
                for k in 0..half {
                    let (wr, wi) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + half);
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len <<= 1;
        }
    }
}

/// One stage of the partitioned convolution: blocks of `block` frames, FFTs of twice that.
struct Stage {
    block: usize,
    fft: Fft,
    /// The partitions it has room for.
    parts: usize,
    /// The response's spectra, partition `k` at `k·bins`: left re, left im, right re, right im.
    h: [Vec<f32>; 4],
    /// The input's spectra, newest at `newest`, a ring of `parts`.
    x: [Vec<f32>; 4],
    newest: usize,
    /// The last two blocks of input, each side.
    input: [Vec<f32>; 2],
    /// The output block being summed, as `h`.
    acc: [Vec<f32>; 4],
    /// The output block playing, each side.
    out: [Vec<f32>; 2],
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Stage {
    fn new(block: usize, parts: usize) -> Self {
        let (m, bins) = (2 * block, block + 1);
        let spectra = || std::array::from_fn(|_| vec![0.0; parts * bins]);
        Self {
            block,
            fft: Fft::new(m),
            parts,
            h: spectra(),
            x: spectra(),
            newest: 0,
            input: std::array::from_fn(|_| vec![0.0; m]),
            acc: std::array::from_fn(|_| vec![0.0; bins]),
            out: std::array::from_fn(|_| vec![0.0; block]),
            re: vec![0.0; m],
            im: vec![0.0; m],
        }
    }

    fn bins(&self) -> usize {
        self.block + 1
    }

    /// Silence in, out and in the history; the response stays.
    fn clear(&mut self) {
        let buffers = (self.x.iter_mut().chain(&mut self.input))
            .chain(&mut self.acc)
            .chain(&mut self.out);
        for buffer in buffers {
            buffer.fill(0.0);
        }
    }

    /// The spectrum in `re`, `im` (of a left + i·right pair of real signals) into the four arrays at `at`.
    #[allow(clippy::needless_range_loop)] // b reads two mirrored bins and writes four arrays
    fn split(re: &[f32], im: &[f32], into: &mut [Vec<f32>; 4], at: usize, bins: usize) {
        let m = re.len();
        let [lr, li, rr, ri] = into;
        for b in 0..bins {
            let (zr, zi) = (re[b], im[b]);
            let nb = (m - b) % m;
            let (cr, ci) = (re[nb], -im[nb]);
            lr[at + b] = 0.5 * (zr + cr);
            li[at + b] = 0.5 * (zi + ci);
            rr[at + b] = 0.5 * (zi - ci);
            ri[at + b] = -0.5 * (zr - cr);
        }
    }

    /// The input's newest block into the history.
    fn push_block(&mut self) {
        self.newest = (self.newest + 1) % self.parts;
        self.re.copy_from_slice(&self.input[0]);
        self.im.copy_from_slice(&self.input[1]);
        self.fft.forward(&mut self.re, &mut self.im);
        let (at, bins) = (self.newest * self.bins(), self.bins());
        Self::split(&self.re, &self.im, &mut self.x, at, bins);
        let block = self.block;
        for input in &mut self.input {
            input.copy_within(block.., 0);
        }
    }

    /// Partition `k` of the response: `left` and `right`, at most a block each.
    fn set_partition(&mut self, k: usize, left: &[f32], right: &[f32]) {
        self.re.fill(0.0);
        self.im.fill(0.0);
        self.re[..left.len()].copy_from_slice(left);
        self.im[..right.len()].copy_from_slice(right);
        self.fft.forward(&mut self.re, &mut self.im);
        let (at, bins) = (k * self.bins(), self.bins());
        Self::split(&self.re, &self.im, &mut self.h, at, bins);
    }

    fn zero_partition(&mut self, k: usize) {
        let bins = self.bins();
        for h in &mut self.h {
            h[k * bins..(k + 1) * bins].fill(0.0);
        }
    }

    /// Adds partitions `ks` times the input `k − ahead` blocks before the newest: `ahead` 1 sums the next block's
    /// output a block early.
    fn mac(&mut self, ks: Range<usize>, ahead: usize) {
        let bins = self.bins();
        let [hlr, hli, hrr, hri] = &self.h;
        let [xlr, xli, xrr, xri] = &self.x;
        let [alr, ali, arr, ari] = &mut self.acc;
        for k in ks {
            let slot = (self.newest + self.parts - (k - ahead)) % self.parts;
            let (h, x) = (k * bins..(k + 1) * bins, slot * bins..(slot + 1) * bins);
            let left = (hlr[h.clone()].iter().zip(&hli[h.clone()]))
                .zip(xlr[x.clone()].iter().zip(&xli[x.clone()]));
            for ((((hr, hi), (xr, xi)), ar), ai) in left.zip(alr.iter_mut()).zip(ali.iter_mut()) {
                *ar += hr * xr - hi * xi;
                *ai += hr * xi + hi * xr;
            }
            let right =
                (hrr[h.clone()].iter().zip(&hri[h])).zip(xrr[x.clone()].iter().zip(&xri[x]));
            for ((((hr, hi), (xr, xi)), ar), ai) in right.zip(arr.iter_mut()).zip(ari.iter_mut()) {
                *ar += hr * xr - hi * xi;
                *ai += hr * xi + hi * xr;
            }
        }
    }

    /// The summed spectra back to the output block (left real, right imaginary), and a fresh sum.
    #[allow(clippy::needless_range_loop)] // b fills one bin and its mirror from four arrays
    fn finish(&mut self) {
        let (m, bins, block) = (2 * self.block, self.bins(), self.block);
        let [lr, li, rr, ri] = &self.acc;
        for b in 0..bins {
            self.re[b] = lr[b] - ri[b];
            self.im[b] = li[b] + rr[b];
        }
        for b in bins..m {
            let j = m - b;
            self.re[b] = lr[j] + ri[j];
            self.im[b] = rr[j] - li[j];
        }
        // The inverse: swap real and imaginary, transform, swap back.
        self.fft.forward(&mut self.im, &mut self.re);
        let scale = 1.0 / m as f32;
        let [left, right] = &mut self.out;
        for ((l, r), (re, im)) in left
            .iter_mut()
            .zip(right.iter_mut())
            .zip(self.re[block..].iter().zip(&self.im[block..]))
        {
            *l = flush(re * scale);
            *r = flush(im * scale);
        }
        for acc in &mut self.acc {
            acc.fill(0.0);
        }
    }
}

/// Makes a space's response, a piece at a time from its start: diffuse noise whose highs die faster, early
/// reflections, a short onset, and a fade at the end.
#[derive(Clone, Copy)]
struct Generator {
    rng: u64,
    /// Frames made.
    n: usize,
    /// The response's length, frames.
    len: usize,
    sample_rate: f32,
    space: usize,
    /// The noise's scale, the per-frame decays of the lows and highs, and the envelopes now.
    sigma: f32,
    decay_low: f32,
    decay_high: f32,
    env: [f32; 2],
    /// The noise's low-pass coefficient, and its state each side.
    pole: f32,
    low: [f32; 2],
}

impl Generator {
    fn new(space: usize, decay: f32, sample_rate: f32, max_len: usize) -> Self {
        let s = &SPACES[space.min(SPACES.len() - 1)];
        let rt = s.rt60 * decay.clamp(0.1, 1.0);
        let len = (((rt * 1.1 + s.onset) * sample_rate).ceil() as usize).clamp(1, max_len);
        // The full decay's energy: σ²/3 (uniform noise) · rate/(2a) for an envelope e^(−a·t).
        let a_full = 6.9 / s.rt60;
        let sigma = (ENERGY * 3.0 * 2.0 * a_full / sample_rate).sqrt();
        let a = 6.9 / rt / sample_rate;
        Self {
            rng: 0x9e37_79b9_7f4a_7c15 ^ space as u64,
            n: 0,
            len,
            sample_rate,
            space,
            sigma,
            decay_low: (-a).exp(),
            decay_high: (-a * s.damping).exp(),
            env: [1.0; 2],
            pole: 1.0 - (-TAU * 2500.0 / sample_rate).exp(),
            low: [0.0; 2],
        }
    }

    fn uniform(&mut self) -> f32 {
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        let bits = self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40;
        bits as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    }

    /// The next frames into `left` and `right` (silence past the end).
    fn fill(&mut self, left: &mut [f32], right: &mut [f32]) {
        let s = &SPACES[self.space];
        let (onset, fade) = (s.onset * self.sample_rate, 0.1 * self.len as f32);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let n = self.n;
            self.n += 1;
            if n >= self.len {
                (*l, *r) = (0.0, 0.0);
                continue;
            }
            let t = n as f32;
            let mut shape = (t / onset.max(1.0)).min(1.0);
            let left_end = (self.len - n) as f32;
            if left_end < fade {
                shape *= 0.5 - 0.5 * (PI * left_end / fade).cos();
            }
            if s.flutter > 0.0 {
                shape *= 1.0 + 0.6 * (TAU * t / (s.flutter * self.sample_rate)).cos();
            }
            let mut side = [0.0; 2];
            for (c, out) in side.iter_mut().enumerate() {
                let noise = self.uniform() * self.sigma;
                self.low[c] += self.pole * (noise - self.low[c]);
                let high = noise - self.low[c];
                *out = shape * (self.low[c] * self.env[0] + high * self.env[1]);
            }
            self.env[0] *= self.decay_low;
            self.env[1] *= self.decay_high;
            if s.early {
                for &(at, gl, gr) in &EARLY {
                    if (at * self.sample_rate) as usize == n {
                        side[0] += gl;
                        side[1] += gr;
                    }
                }
            }
            (*l, *r) = (side[0], side[1]);
        }
    }
}

/// A rebuild of the response under way: the generator and the next step.
#[derive(Clone, Copy)]
struct Rebuild {
    generator: Generator,
    step: usize,
    /// Steps to run: the new response's tail partitions, or the old one's if it had more (they are cleared).
    steps: usize,
    /// The new response's tail partitions.
    parts: usize,
}

pub struct ConvolutionState {
    sample_rate: f32,
    space: usize,
    decay: f32,
    mix: f32,
    width: f32,
    /// Pre-delay: its ring (a power of two), frames written and the delay now.
    ring: [Vec<f32>; 2],
    written: usize,
    delay: usize,
    cuts: [[Biquad; 2]; 2],
    /// Low cut and High cut are on (off at their ends, so the echo is untouched there).
    cutting: [bool; 2],
    head: Stage,
    tail: Stage,
    /// Where the head and tail blocks are, and the tail's multiply-add piece due.
    head_pos: usize,
    tail_pos: usize,
    chunk: usize,
    /// The tail partitions summed: past them the response is silence.
    active: usize,
    rebuild: Option<Rebuild>,
    /// A step's frames, each side.
    scratch: [Vec<f32>; 2],
}

impl ConvolutionState {
    /// Sizes everything for [`MAX_SECONDS`] at `sample_rate` and builds the response whole.
    pub fn new(params: &[f32], sample_rate: f32) -> Self {
        let rate = sample_rate.max(1.0);
        let max_len = (MAX_SECONDS * rate).ceil() as usize;
        let parts = tail_parts(max_len);
        let ring = ((MAX_PRE_DELAY * rate).ceil() as usize + 1).next_power_of_two();
        let mut state = Self {
            sample_rate: rate,
            space: usize::MAX,
            decay: -1.0,
            mix: 0.0,
            width: 1.0,
            ring: std::array::from_fn(|_| vec![0.0; ring]),
            written: 0,
            delay: 0,
            cuts: [[Biquad::default(); 2]; 2],
            cutting: [false; 2],
            head: Stage::new(HEAD, HEAD_PARTS),
            tail: Stage::new(TAIL, parts),
            head_pos: 0,
            tail_pos: 0,
            chunk: 0,
            active: 0,
            rebuild: None,
            scratch: std::array::from_fn(|_| vec![0.0; 2 * TAIL]),
        };
        state.refresh(params, rate);
        while state.rebuild.is_some() {
            state.rebuild_step();
        }
        state
    }

    fn max_len(&self) -> usize {
        (MAX_SECONDS * self.sample_rate).ceil() as usize
    }

    pub fn refresh(&mut self, params: &[f32], sample_rate: f32) {
        if sample_rate != self.sample_rate && sample_rate > 0.0 {
            *self = Self::new(params, sample_rate);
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
        let (space, decay) = (space_index(v(SPACE)), 0.1 + 0.9 * v(DECAY));
        if space != self.space || decay != self.decay {
            (self.space, self.decay) = (space, decay);
            let generator = Generator::new(space, decay, self.sample_rate, self.max_len());
            let parts = tail_parts(generator.len);
            self.rebuild = Some(Rebuild {
                generator,
                step: 0,
                steps: parts.max(self.active),
                parts,
            });
            self.active = self.active.max(parts);
        }
        let ring = self.ring[0].len();
        self.delay =
            ((MAX_PRE_DELAY * v(PRE_DELAY) * self.sample_rate).round() as usize).min(ring - 1);
        let low = 20.0 * 50f32.powf(v(LOW_CUT));
        let high = 1000.0 * 20f32.powf(v(HIGH_CUT));
        let nyquist = 0.45 * self.sample_rate;
        self.cutting = [v(LOW_CUT) > 0.0, v(HIGH_CUT) < 1.0];
        for side in &mut self.cuts {
            side[0].set_filter_response(
                Response::HighPass,
                low.min(nyquist),
                std::f32::consts::FRAC_1_SQRT_2,
                self.sample_rate,
            );
            side[1].set_filter_response(
                Response::LowPass,
                high.min(nyquist),
                std::f32::consts::FRAC_1_SQRT_2,
                self.sample_rate,
            );
        }
        self.width = v(WIDTH);
        self.mix = v(MIX);
    }

    /// One piece of a rebuild: step 0 the head's partitions and the tail's first, each later step the next tail
    /// partition (or a cleared one past the new response's end).
    fn rebuild_step(&mut self) {
        let Some(mut rebuild) = self.rebuild else {
            return;
        };
        let [left, right] = &mut self.scratch;
        if rebuild.step == 0 {
            // The head's TAIL frames, then the tail's first partition: HEAD silent frames (the head has them) and
            // TAIL − HEAD more.
            let (l, r) = (&mut left[..2 * TAIL - HEAD], &mut right[..2 * TAIL - HEAD]);
            rebuild.generator.fill(l, r);
            for p in 0..HEAD_PARTS {
                let at = p * HEAD..(p + 1) * HEAD;
                self.head.set_partition(p, &left[at.clone()], &right[at]);
            }
            left.copy_within(TAIL..2 * TAIL - HEAD, HEAD);
            right.copy_within(TAIL..2 * TAIL - HEAD, HEAD);
            left[..HEAD].fill(0.0);
            right[..HEAD].fill(0.0);
            self.tail.set_partition(0, &left[..TAIL], &right[..TAIL]);
        } else if rebuild.step < rebuild.parts {
            rebuild
                .generator
                .fill(&mut left[..TAIL], &mut right[..TAIL]);
            self.tail
                .set_partition(rebuild.step, &left[..TAIL], &right[..TAIL]);
        } else {
            self.tail.zero_partition(rebuild.step);
        }
        rebuild.step += 1;
        if rebuild.step >= rebuild.steps.max(1) {
            self.active = rebuild.parts;
            self.rebuild = None;
        } else {
            self.rebuild = Some(rebuild);
        }
    }

    pub fn reset(&mut self) {
        self.head.clear();
        self.tail.clear();
        for ring in &mut self.ring {
            ring.fill(0.0);
        }
        for side in &mut self.cuts {
            side.iter_mut().for_each(Biquad::reset);
        }
        (self.written, self.head_pos, self.tail_pos, self.chunk) = (0, 0, 0, 0);
    }

    /// The work due at a head block's end: the head's block, the tail's when it ends too, a piece of the tail's next
    /// block and a piece of a rebuild.
    fn block_end(&mut self) {
        self.head.push_block();
        self.head.mac(0..HEAD_PARTS, 0);
        self.head.finish();
        if self.tail_pos == TAIL {
            self.tail_pos = 0;
            self.tail.push_block();
            if self.active > 0 {
                self.tail.mac(0..1, 0);
            }
            self.tail.finish();
            self.chunk = 0;
        }
        if self.active > 1 && self.chunk < HEAD_PARTS {
            let total = self.active - 1;
            let from = 1 + total * self.chunk / HEAD_PARTS;
            let to = 1 + total * (self.chunk + 1) / HEAD_PARTS;
            self.tail.mac(from..to, 1);
        }
        self.chunk += 1;
        self.rebuild_step();
    }

    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        let mask = self.ring[0].len() - 1;
        let at = self.written & mask;
        self.ring[0][at] = l;
        self.ring[1][at] = r;
        let from = self.written.wrapping_sub(self.delay) & mask;
        let (xl, xr) = (self.ring[0][from], self.ring[1][from]);
        self.written = self.written.wrapping_add(1);
        let (h, t) = (self.head_pos, self.tail_pos);
        self.head.input[0][HEAD + h] = xl;
        self.head.input[1][HEAD + h] = xr;
        self.tail.input[0][TAIL + t] = xl;
        self.tail.input[1][TAIL + t] = xr;
        let mut wet = [
            self.head.out[0][h] + self.tail.out[0][t],
            self.head.out[1][h] + self.tail.out[1][t],
        ];
        self.head_pos += 1;
        self.tail_pos += 1;
        if self.head_pos == HEAD {
            self.head_pos = 0;
            self.block_end();
        }
        let [low_on, high_on] = self.cutting;
        for (w, [low, high]) in wet.iter_mut().zip(&mut self.cuts) {
            if low_on {
                *w = low.process(*w);
            }
            if high_on {
                *w = high.process(*w);
            }
        }
        let mid = 0.5 * (wet[0] + wet[1]);
        let side = 0.5 * (wet[0] - wet[1]) * self.width;
        let (wl, wr) = (mid + side, mid - side);
        (l + self.mix * (wl - l), r + self.mix * (wr - r))
    }
}

/// The tail partitions a response of `len` frames needs: what is past the head, behind [`HEAD`] silent frames.
fn tail_parts(len: usize) -> usize {
    let past = len.saturating_sub(TAIL - HEAD);
    (past + HEAD).div_ceil(TAIL).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    /// A space's whole response, as the rebuild makes it.
    fn response(space: usize, decay: f32) -> (Vec<f32>, Vec<f32>) {
        let max_len = (MAX_SECONDS * RATE) as usize;
        let mut g = Generator::new(space, decay, RATE, max_len);
        let (mut l, mut r) = (vec![0.0; g.len], vec![0.0; g.len]);
        g.fill(&mut l, &mut r);
        (l, r)
    }

    #[test]
    fn the_fft_matches_a_plain_dft() {
        let n = 16;
        let fft = Fft::new(n);
        let x: Vec<f32> = (0..n).map(|i| ((i * 7) % 5) as f32 - 2.0).collect();
        let (mut re, mut im) = (x.clone(), vec![0.0; n]);
        fft.forward(&mut re, &mut im);
        for (k, (&got_re, &got_im)) in re.iter().zip(&im).enumerate() {
            let (mut sr, mut si) = (0.0f32, 0.0f32);
            for (i, &v) in x.iter().enumerate() {
                let a = -TAU * (k * i) as f32 / n as f32;
                sr += v * a.cos();
                si += v * a.sin();
            }
            assert!(
                (got_re - sr).abs() < 1e-4 && (got_im - si).abs() < 1e-4,
                "{k}"
            );
        }
    }

    #[test]
    fn an_impulse_comes_back_as_the_response_after_the_head_block() {
        for space in [0, 3] {
            let mut params = DEFAULTS;
            params[SPACE] = space as f32 / 5.0;
            params[MIX] = 1.0;
            let mut state = ConvolutionState::new(&params, RATE);
            let (hl, hr) = response(space, 1.0);
            let frames = HEAD + hl.len().min(3 * TAIL + 500);
            let out: Vec<(f32, f32)> = (0..frames)
                .map(|i| {
                    let x = if i == 0 { 1.0 } else { 0.0 };
                    state.process_frame(x, x)
                })
                .collect();
            assert!(
                out[..HEAD]
                    .iter()
                    .all(|&(l, r)| l.abs() < 1e-6 && r.abs() < 1e-6)
            );
            let mut worst = 0.0f32;
            for (i, &(l, r)) in out[HEAD..].iter().enumerate() {
                // The cuts are off at their ends: only the FFTs' rounding.
                worst = worst.max((l - hl[i]).abs()).max((r - hr[i]).abs());
            }
            assert!(worst < 1e-3, "space {space}: {worst}");
        }
    }

    #[test]
    fn a_shorter_decay_is_shorter_and_quieter() {
        let energy = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>();
        let (full, _) = response(2, 1.0);
        let (short, _) = response(2, 0.3);
        assert!(short.len() < full.len() / 2);
        assert!(energy(&short) < energy(&full));
        // About ENERGY at the full decay (the early reflections add a little).
        let e = energy(&full);
        assert!(e > 0.5 * ENERGY && e < 2.0 * ENERGY, "{e}");
    }

    #[test]
    fn a_new_space_is_built_piece_by_piece_and_mix_zero_is_dry() {
        let mut state = ConvolutionState::new(&DEFAULTS, RATE);
        let mut params = DEFAULTS;
        params[SPACE] = 1.0;
        state.refresh(&params, RATE);
        assert!(state.rebuild.is_some());
        for _ in 0..200 * HEAD {
            state.process_frame(0.0, 0.0);
        }
        assert!(state.rebuild.is_none());
        assert_eq!(
            state.active,
            tail_parts(Generator::new(5, 1.0, RATE, 192_000).len)
        );
        params[MIX] = 0.0;
        state.refresh(&params, RATE);
        assert_eq!(state.process_frame(0.25, -0.5), (0.25, -0.5));
    }
}
