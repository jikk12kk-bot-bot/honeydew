//! Stem separation (0.0.38): a mix split into its parts (vocals, drums, bass and the rest), offline, on a worker.
//!
//! **The model** is Deezer's Spleeter (MIT License): one U-Net per stem over the magnitude spectrogram, run here in
//! plain Rust from a file the app downloads on first use ([`Model::read`], the `.hdst` format below), so nothing of it
//! ships with the app. Each U-Net reads 512 STFT frames (4096-sample Hann windows, hop 1024) of the lowest 1024 bins of
//! both channels and estimates its stem's magnitudes there ([`Net::run`]).
//!
//! **Separation** ([`separate`]) runs the U-Nets segment by segment (512 frames, about 12 s at 44.1 kHz) and turns
//! their estimates into soft masks, each stem's squared estimate over all of theirs, so that the masks share each bin
//! out and the stems add up to the mix. Above the model's bins (about 11 kHz at 44.1 kHz) a stem's mask is its average
//! below there ([`Extension::Average`]), where Spleeter itself leaves them silent ([`Extension::Zeros`], kept to check
//! against it). The masked spectra go back to sound by overlap-add. A sample at another rate is read as it is; the
//! model was trained at 44.1 kHz.
//!
//! **`.hdst`** (little-endian): `HDST`, version `u32` (1), the stem count `u32` and each stem's name (`u8` length,
//! UTF-8), the activation after the down convolutions' batch norms and the one before the up ones' (`u8` each:
//! [`Activation`]; Spleeter's 4-stems model has ELU for both), then each stem's U-Net: its six down convolutions (5×5, stride 2), six up (transposed 5×5, stride 2), each
//! a kernel then its bias and its batch norm's folded scale and shift, and the last convolution (4×4, dilation 2) with
//! its bias. Each tensor is `u8` type (1 = f16, 2 = f32), `u8` rank, each dimension `u32`, then the values; a kernel is
//! `[ky][kx][in][out]`, a transposed one's as well (the converter, `tools/stems/convert.py`, swaps TensorFlow's).

use std::io::{self, Read};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use crate::sample::SampleData;

pub const MAGIC: [u8; 4] = *b"HDST";
pub const VERSION: u32 = 1;
/// The STFT window, samples.
pub const FRAME: usize = 4096;
/// The STFT hop, samples.
pub const HOP: usize = 1024;
/// Frames a U-Net reads at once.
pub const T: usize = 512;
/// Bins a U-Net reads, from 0.
pub const F: usize = 1024;
const BINS: usize = FRAME / 2 + 1;
/// The down convolutions' outputs; the up ones mirror them.
const FILTERS: [usize; 6] = [16, 32, 64, 128, 256, 512];
/// The up convolutions' inputs (each after the first: the skip's channels and the last up's) and outputs.
const UPS: [(usize, usize); 6] = [
    (512, 256),
    (512, 128),
    (256, 64),
    (128, 32),
    (64, 16),
    (32, 1),
];
const EPSILON: f32 = 1e-10;
/// Hann windows at a quarter hop, applied twice, add up to 1.5.
const WINDOW_COMPENSATION: f32 = 2.0 / 3.0;
/// The most stems a model holds.
const MOST_STEMS: usize = 8;
/// Output pixels a convolution works on at once, so each kernel row is read once for all of them.
const BLOCK: usize = 16;

/// What a stem's mask is above the model's bins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extension {
    /// Its average over the model's bins, frame by frame: the stems still add up to the mix.
    Average,
    /// Silence, as Spleeter has it.
    Zeros,
}

/// A U-Net's activation, as `.hdst` numbers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activation {
    /// 0: x, and 0.2·x below 0.
    LeakyRelu,
    /// 1: max(x, 0).
    Relu,
    /// 2: x, and eˣ − 1 below 0.
    Elu,
}

impl Activation {
    fn of(n: u8) -> Option<Self> {
        Some(match n {
            0 => Self::LeakyRelu,
            1 => Self::Relu,
            2 => Self::Elu,
            _ => return None,
        })
    }

    fn apply(self, x: &mut [f32]) {
        match self {
            Self::LeakyRelu => x
                .iter_mut()
                .for_each(|v| *v = if *v < 0.0 { 0.2 * *v } else { *v }),
            Self::Relu => x.iter_mut().for_each(|v| *v = v.max(0.0)),
            Self::Elu => x
                .iter_mut()
                .for_each(|v| *v = if *v < 0.0 { v.exp_m1() } else { *v }),
        }
    }
}

/// One convolution and what follows it: its kernel (f16 bits, `[ky][kx][in][out]`), bias, and batch norm as a scale
/// and a shift (none for the last).
struct Layer {
    weights: Vec<u16>,
    bias: Vec<f32>,
    scale: Vec<f32>,
    shift: Vec<f32>,
    k: usize,
}

impl Layer {
    fn weights(&self) -> Vec<f32> {
        self.weights.iter().map(|&h| f16_to_f32(h)).collect()
    }

    fn norm(&self, x: &mut [f32]) {
        let c = self.scale.len();
        for px in x.chunks_exact_mut(c) {
            for ((v, s), b) in px.iter_mut().zip(&self.scale).zip(&self.shift) {
                *v = *v * s + b;
            }
        }
    }
}

/// One stem's U-Net and its activations, down and up.
struct Net {
    down: Vec<Layer>,
    up: Vec<Layer>,
    last: Layer,
    act: (Activation, Activation),
}

/// A stem separation model: its stems' names and their U-Nets.
pub struct Model {
    pub stems: Vec<String>,
    nets: Vec<Net>,
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

fn u8_of(r: &mut impl Read) -> io::Result<u8> {
    let mut b = [0; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}

fn u32_of(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

/// A tensor's header, which must be of type `kind` and shape `dims`; then its values' bytes.
fn tensor(r: &mut impl Read, kind: u8, dims: &[usize]) -> io::Result<Vec<u8>> {
    if u8_of(r)? != kind || usize::from(u8_of(r)?) != dims.len() {
        return Err(bad("unexpected tensor in the stem model"));
    }
    for &d in dims {
        if u32_of(r)? as usize != d {
            return Err(bad("unexpected tensor shape in the stem model"));
        }
    }
    let size = if kind == 1 { 2 } else { 4 };
    let mut bytes = vec![0; dims.iter().product::<usize>() * size];
    r.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn f32s(r: &mut impl Read, n: usize) -> io::Result<Vec<f32>> {
    let bytes = tensor(r, 2, &[n])?;
    Ok((bytes.chunks_exact(4))
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect())
}

fn layer(r: &mut impl Read, k: usize, cin: usize, cout: usize, norm: bool) -> io::Result<Layer> {
    let bytes = tensor(r, 1, &[k, k, cin, cout])?;
    let weights = (bytes.chunks_exact(2))
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    let bias = f32s(r, cout)?;
    let (scale, shift) = match norm {
        true => (f32s(r, cout)?, f32s(r, cout)?),
        false => (Vec::new(), Vec::new()),
    };
    Ok(Layer {
        weights,
        bias,
        scale,
        shift,
        k,
    })
}

impl Model {
    /// Reads a `.hdst` model (see the module doc). Fails on anything else, or a model cut short.
    pub fn read(mut r: impl Read) -> io::Result<Self> {
        let mut magic = [0; 4];
        r.read_exact(&mut magic)?;
        if magic != MAGIC {
            return Err(bad("not a stem separation model"));
        }
        if u32_of(&mut r)? != VERSION {
            return Err(bad("a stem separation model of another version"));
        }
        let n = u32_of(&mut r)? as usize;
        if n == 0 || n > MOST_STEMS {
            return Err(bad("a stem separation model without stems"));
        }
        let mut stems = Vec::with_capacity(n);
        for _ in 0..n {
            let mut name = vec![0; usize::from(u8_of(&mut r)?)];
            r.read_exact(&mut name)?;
            stems.push(String::from_utf8(name).map_err(|_| bad("a stem name that is not text"))?);
        }
        let act = |n: u8| Activation::of(n).ok_or_else(|| bad("an unknown activation"));
        let act = (act(u8_of(&mut r)?)?, act(u8_of(&mut r)?)?);
        let mut nets = Vec::with_capacity(n);
        for _ in 0..n {
            let mut down = Vec::with_capacity(FILTERS.len());
            let mut cin = 2;
            for &cout in &FILTERS {
                down.push(layer(&mut r, 5, cin, cout, true)?);
                cin = cout;
            }
            let up = (UPS.iter())
                .map(|&(cin, cout)| layer(&mut r, 5, cin, cout, true))
                .collect::<io::Result<Vec<_>>>()?;
            let last = layer(&mut r, 4, 1, 2, false)?;
            nets.push(Net {
                down,
                up,
                last,
                act,
            });
        }
        if r.read(&mut [0; 1])? != 0 {
            return Err(bad("more than a stem separation model"));
        }
        Ok(Self { stems, nets })
    }
}

/// An IEEE half's bits as an `f32`.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h & 0x8000) << 16;
    let exp = u32::from((h >> 10) & 0x1f);
    let man = u32::from(h & 0x3ff);
    let bits = match exp {
        0 if man == 0 => sign,
        0 => {
            // Subnormal: normalized into the f32's range.
            let (mut e, mut m) = (127 - 15 + 1, man);
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((m & 0x3ff) << 13)
        }
        0x1f => sign | 0x7f80_0000 | (man << 13),
        _ => sign | ((exp + 127 - 15) << 23) | (man << 13),
    };
    f32::from_bits(bits)
}

/// A feature map's height (frames), width (bins) and channels; values `[h][w][c]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
    h: usize,
    w: usize,
    c: usize,
}

/// A 5×5 stride-2 "same" convolution's input index for output `o` and tap `k` over an input of `len`.
fn at_down(o: usize, k: usize, len: usize) -> Option<usize> {
    let out = len.div_ceil(2);
    let pad = ((out.saturating_sub(1)) * 2 + 5).saturating_sub(len) / 2;
    (2 * o + k).checked_sub(pad).filter(|&i| i < len)
}

/// A transposed 5×5 stride-2 "same" convolution's (the gradient of [`at_down`] onto twice the input) input index
/// for output `o` and tap `k` over an input of `len`.
fn at_up(o: usize, k: usize, len: usize) -> Option<usize> {
    let pad = ((len.saturating_sub(1)) * 2 + 5).saturating_sub(2 * len) / 2;
    let t = (o + pad).checked_sub(k)?;
    t.is_multiple_of(2).then_some(t / 2).filter(|&i| i < len)
}

/// The last 4×4 "same" convolution's, dilated by 2, input index for output `o` and tap `k`.
fn at_last(o: usize, k: usize, len: usize) -> Option<usize> {
    (o + 2 * k).checked_sub(3).filter(|&i| i < len)
}

/// `out[oy][ox][co] = bias[co] + Σ x[iy][ix][ci]·w[ky][kx][ci][co]` over the taps whose `(iy, ix) = (at(oy, ky, h),
/// at(ox, kx, w))` lie in the input.
fn conv(
    x: &[f32],
    s: Shape,
    w: &[f32],
    bias: &[f32],
    k: usize,
    (oh, ow): (usize, usize),
    at: fn(usize, usize, usize) -> Option<usize>,
) -> Vec<f32> {
    let (cin, cout) = (s.c, bias.len());
    let pixels = oh * ow;
    let mut y: Vec<f32> = Vec::with_capacity(pixels * cout);
    for _ in 0..pixels {
        y.extend_from_slice(bias);
    }
    let mut offsets = [usize::MAX; BLOCK];
    for first in (0..pixels).step_by(BLOCK) {
        let n = BLOCK.min(pixels - first);
        for ky in 0..k {
            for kx in 0..k {
                let mut any = false;
                for (j, off) in offsets.iter_mut().enumerate().take(n) {
                    let (oy, ox) = ((first + j) / ow, (first + j) % ow);
                    *off = match (at(oy, ky, s.h), at(ox, kx, s.w)) {
                        (Some(iy), Some(ix)) => {
                            any = true;
                            (iy * s.w + ix) * cin
                        }
                        _ => usize::MAX,
                    };
                }
                if !any {
                    continue;
                }
                let tap = &w[(ky * k + kx) * cin * cout..][..cin * cout];
                for (ci, row) in tap.chunks_exact(cout).enumerate() {
                    for (j, &off) in offsets.iter().enumerate().take(n) {
                        if off == usize::MAX {
                            continue;
                        }
                        let v = x[off + ci];
                        if v == 0.0 {
                            continue;
                        }
                        let out = &mut y[(first + j) * cout..][..cout];
                        for (o, &wv) in out.iter_mut().zip(row) {
                            *o += v * wv;
                        }
                    }
                }
            }
        }
    }
    y
}

/// `a` then `b`, pixel by pixel.
fn concat(a: &[f32], ca: usize, b: &[f32], cb: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    for (pa, pb) in a.chunks_exact(ca).zip(b.chunks_exact(cb)) {
        out.extend_from_slice(pa);
        out.extend_from_slice(pb);
    }
    out
}

impl Net {
    /// The stem's estimated magnitudes for `input`, `[T][F][2]` magnitudes, in the same shape.
    fn run(&self, input: &[f32]) -> Vec<f32> {
        let mut skips: Vec<(Vec<f32>, Shape)> = Vec::new();
        let mut s = Shape { h: T, w: F, c: 2 };
        let mut x = input.to_vec();
        for layer in &self.down {
            let out = Shape {
                h: s.h.div_ceil(2),
                w: s.w.div_ceil(2),
                c: layer.bias.len(),
            };
            let c = conv(
                &x,
                s,
                &layer.weights(),
                &layer.bias,
                5,
                (out.h, out.w),
                at_down,
            );
            // The skips and the way up take the convolution's output, before its batch norm.
            x = c.clone();
            layer.norm(&mut x);
            self.act.0.apply(&mut x);
            skips.push((c, out));
            s = out;
        }
        let Some((mut x, mut s)) = skips.pop() else {
            return vec![0.0; input.len()];
        };
        for layer in &self.up {
            let out = Shape {
                h: s.h * 2,
                w: s.w * 2,
                c: layer.bias.len(),
            };
            let mut u = conv(
                &x,
                s,
                &layer.weights(),
                &layer.bias,
                5,
                (out.h, out.w),
                at_up,
            );
            self.act.1.apply(&mut u);
            layer.norm(&mut u);
            (x, s) = match skips.pop() {
                Some((skip, ss)) => (
                    concat(&skip, ss.c, &u, out.c),
                    Shape {
                        c: ss.c + out.c,
                        ..out
                    },
                ),
                None => (u, out),
            };
        }
        let mask = conv(
            &x,
            s,
            &self.last.weights(),
            &self.last.bias,
            self.last.k,
            (s.h, s.w),
            at_last,
        );
        (mask.iter().zip(input))
            .map(|(&l, &v)| v / (1.0 + (-l).exp()))
            .collect()
    }
}

/// Every stem's estimate for `mag`, on up to as many threads as stems.
fn estimate(model: &Model, mag: &[f32]) -> Vec<Vec<f32>> {
    let n = model.nets.len();
    let available = match cfg!(target_arch = "wasm32") {
        true => 1,
        false => std::thread::available_parallelism().map_or(1, |t| t.get()),
    };
    let threads = available.clamp(1, n);
    if threads == 1 {
        return model.nets.iter().map(|net| net.run(mag)).collect();
    }
    let next = AtomicUsize::new(0);
    let results: Vec<Mutex<Vec<f32>>> = (0..n).map(|_| Mutex::new(Vec::new())).collect();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Relaxed);
                    let Some(net) = model.nets.get(i) else { break };
                    let out = net.run(mag);
                    *results[i].lock().unwrap_or_else(|e| e.into_inner()) = out;
                }
            });
        }
    });
    (results.into_iter())
        .map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()))
        .collect()
}

/// `sample`'s stems by `model` (in its [`Model::stems`] order), each as long as the sample, at its rate, mono when it
/// is. `progress` hears (segments done, segments) after each segment; `None` once `cancel` is set.
pub fn separate(
    model: &Model,
    sample: &SampleData,
    extension: Extension,
    progress: &dyn Fn(usize, usize),
    cancel: &AtomicBool,
) -> Option<Vec<SampleData>> {
    separate_with(
        sample,
        model.stems.len(),
        extension,
        &|mag| estimate(model, mag),
        progress,
        cancel,
    )
}

/// [`separate`] with the estimates of `estimate` (`stems` of them for each `[T][F][2]` input).
fn separate_with(
    sample: &SampleData,
    stems: usize,
    extension: Extension,
    estimate: &dyn Fn(&[f32]) -> Vec<Vec<f32>>,
    progress: &dyn Fn(usize, usize),
    cancel: &AtomicBool,
) -> Option<Vec<SampleData>> {
    let n = sample.frames();
    let channels: Vec<&[f32]> = std::iter::once(&sample.left)
        .chain(&sample.right)
        .map(|c| &c[..])
        .collect();
    let nch = channels.len();
    // The signal after a window of silence, as Spleeter reads it; frames run past the end into silence.
    let at = |c: usize, i: usize| -> f64 {
        (i.checked_sub(FRAME).and_then(|j| channels[c].get(j))).map_or(0.0, |&v| f64::from(v))
    };
    let frames = (n + FRAME).div_ceil(HOP);
    let segments = frames.div_ceil(T);
    let window: Vec<f64> = (0..FRAME)
        .map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / FRAME as f64).cos())
        .collect();
    let mut outs = vec![vec![0.0f32; n]; stems * nch];
    let (mut re, mut im) = (vec![0.0f64; FRAME], vec![0.0f64; FRAME]);
    for seg in 0..segments {
        if cancel.load(Relaxed) {
            return None;
        }
        let f0 = seg * T;
        let nf = T.min(frames - f0);
        // Each frame's spectrum, [t][bin][channel], and the model's input, [t][bin < F][2] (mono read twice).
        let mut spec = vec![(0.0f32, 0.0f32); nf * BINS * nch];
        let mut mag = vec![0.0f32; T * F * 2];
        for t in 0..nf {
            let start = (f0 + t) * HOP;
            for c in 0..nch {
                for (i, (r, w)) in re.iter_mut().zip(&window).enumerate() {
                    *r = at(c, start + i) * w;
                }
                im.fill(0.0);
                crate::slicer::fft(&mut re, &mut im);
                for (b, (r, i)) in re.iter().zip(&im).take(BINS).enumerate() {
                    spec[(t * BINS + b) * nch + c] = (*r as f32, *i as f32);
                    if b < F {
                        let m = r.hypot(*i) as f32;
                        mag[(t * F + b) * 2 + c] = m;
                        if nch == 1 {
                            mag[(t * F + b) * 2 + 1] = m;
                        }
                    }
                }
            }
        }
        let est = estimate(&mag);
        if est.len() != stems || est.iter().any(|e| e.len() != mag.len()) {
            return None;
        }
        for (s, own) in est.iter().enumerate() {
            for c in 0..nch {
                let out = &mut outs[s * nch + c];
                for t in 0..nf {
                    // The masks below F, then above it.
                    let mut mask = [0.0f32; BINS];
                    for (b, m) in mask.iter_mut().enumerate().take(F) {
                        let i = (t * F + b) * 2 + c;
                        let sum: f32 = est.iter().map(|e| e[i] * e[i]).sum::<f32>() + EPSILON;
                        *m = (own[i] * own[i] + EPSILON / stems as f32) / sum;
                    }
                    let fill = match extension {
                        Extension::Average => mask[..F].iter().sum::<f32>() / F as f32,
                        Extension::Zeros => 0.0,
                    };
                    mask[F..].fill(fill);
                    // The inverse FFT of the masked spectrum, its Hermitian half filled in: conj(FFT(conj X)) / N.
                    let half = (re.iter_mut()).zip(im.iter_mut()).zip(&mask).enumerate();
                    for (b, ((r, i), m)) in half {
                        let (sr, si) = spec[(t * BINS + b) * nch + c];
                        *r = f64::from(sr * m);
                        *i = -f64::from(si * m);
                    }
                    // Bin b above the half is bin FRAME − b's conjugate (here, conjugated already).
                    for k in 0..FRAME - BINS {
                        re[BINS + k] = re[FRAME - BINS - k];
                        im[BINS + k] = -im[FRAME - BINS - k];
                    }
                    crate::slicer::fft(&mut re, &mut im);
                    let start = (f0 + t) * HOP;
                    for (i, (r, w)) in re.iter().zip(&window).enumerate() {
                        let Some(j) = (start + i).checked_sub(FRAME).filter(|&j| j < n) else {
                            continue;
                        };
                        out[j] += (r / FRAME as f64 * w) as f32 * WINDOW_COMPENSATION;
                    }
                }
            }
        }
        progress(seg + 1, segments);
    }
    let mut outs = outs.into_iter();
    let stems = (0..stems)
        .map(|_| {
            let left: Arc<[f32]> = outs.next().unwrap_or_default().into();
            let right = (nch == 2).then(|| Arc::from(outs.next().unwrap_or_default()));
            SampleData {
                sample_rate: sample.sample_rate,
                left,
                right,
                meta: Default::default(),
            }
        })
        .collect();
    Some(stems)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_read_as_their_values() {
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x3555), 0.333_251_95);
        assert_eq!(f16_to_f32(0x7bff), 65504.0);
        assert_eq!(f16_to_f32(0x0001), 2f32.powi(-24));
        assert_eq!(f16_to_f32(0x03ff), 1023.0 * 2f32.powi(-24));
        assert!(f16_to_f32(0x7c00).is_infinite());
    }

    #[test]
    fn the_convolutions_pad_as_tensorflow_does() {
        // 5×5 stride 2 on even lengths: one before, two after; tap 1 reads 2·o.
        assert_eq!(at_down(0, 0, 8), None);
        assert_eq!(at_down(0, 1, 8), Some(0));
        assert_eq!(at_down(3, 3, 8), None);
        assert_eq!(at_down(3, 2, 8), Some(7));
        // Its transpose onto twice the length: tap 1 lands each input on 2·i.
        assert_eq!(at_up(4, 1, 4), Some(2));
        assert_eq!(at_up(5, 1, 4), None, "odd outputs take the even taps");
        assert_eq!(at_up(5, 2, 4), Some(2));
        assert_eq!(at_up(0, 3, 4), None);
        // The last: taps at −3, −1, +1, +3.
        assert_eq!(at_last(5, 0, 8), Some(2));
        assert_eq!(at_last(5, 3, 8), None);
        assert_eq!(at_last(4, 3, 8), Some(7));
    }

    #[test]
    fn a_convolution_sums_its_taps_with_the_bias() {
        // 1 channel 4×4 in, 2 out: tap (1, 1) to channel 0 times 1, every tap to channel 1 times 0.5.
        let x: Vec<f32> = (0..16).map(|i| i as f32).collect();
        let s = Shape { h: 4, w: 4, c: 1 };
        let mut w = vec![0.0; 25 * 2];
        w.iter_mut().skip(1).step_by(2).for_each(|v| *v = 0.5);
        w[(5 + 1) * 2] = 1.0;
        let y = conv(&x, s, &w, &[10.0, 0.0], 5, (2, 2), at_down);
        // Channel 0 is x[2oy][2ox] + 10.
        let picked: Vec<f32> = y.chunks(2).map(|p| p[0]).collect();
        assert_eq!(picked, [10.0, 12.0, 18.0, 20.0]);
        // Channel 1 at (0, 0): half the 4×4 window from (−1, −1), rows and columns 0..=3 inside: all of x.
        assert_eq!(y[1], 0.5 * (0..16).sum::<i32>() as f32);
    }

    fn tone(n: usize, stereo: bool) -> SampleData {
        let wave = |k: f32| -> Arc<[f32]> {
            (0..n)
                .map(|i| {
                    let t = i as f32 / 44_100.0;
                    0.3 * (std::f32::consts::TAU * 220.0 * k * t).sin()
                        + 0.1 * (std::f32::consts::TAU * 13_000.0 * t).sin()
                })
                .collect()
        };
        SampleData {
            sample_rate: 44_100,
            left: wave(1.0),
            right: stereo.then(|| wave(1.5)),
            meta: Default::default(),
        }
    }

    fn worst(a: &[f32], b: &[f32]) -> f32 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn the_masks_share_the_mix_out_and_the_stems_add_back_up_to_it() {
        let cancel = AtomicBool::new(false);
        for stereo in [false, true] {
            // Stereo past one segment's frames, so two segments meet.
            let sample = tone(if stereo { T * HOP + 3_000 } else { 20_000 }, stereo);
            let seen = Mutex::new(Vec::new());
            let progress = |done: usize, of: usize| seen.lock().unwrap().push((done, of));
            // One stem has it all (its estimate far above the other's everywhere): it comes back whole, the bins
            // above F too, and the other silent.
            let all =
                |mag: &[f32]| vec![mag.iter().map(|m| m + 1.0).collect(), vec![0.0; mag.len()]];
            let stems =
                separate_with(&sample, 2, Extension::Average, &all, &progress, &cancel).unwrap();
            let segments = if stereo { 2 } else { 1 };
            let want: Vec<(usize, usize)> = (1..=segments).map(|d| (d, segments)).collect();
            assert_eq!(*seen.lock().unwrap(), want);
            assert_eq!(stems[0].frames(), sample.frames());
            assert_eq!(stems[0].right.is_some(), stereo);
            assert!(worst(&stems[0].left, &sample.left) < 1e-4);
            assert!(stems[1].left.iter().all(|v| v.abs() < 1e-4));
            // Any split adds back up to the mix.
            let split = |mag: &[f32]| {
                let low: Vec<f32> = (mag.iter().enumerate())
                    .map(|(i, &m)| if i / 2 % F < 40 { m } else { 0.0 })
                    .collect();
                vec![low, mag.iter().map(|m| m * 0.3).collect()]
            };
            let stems =
                separate_with(&sample, 2, Extension::Average, &split, &|_, _| (), &cancel).unwrap();
            let sum: Vec<f32> = (stems[0].left.iter().zip(stems[1].left.iter()))
                .map(|(a, b)| a + b)
                .collect();
            assert!(worst(&sum, &sample.left) < 1e-4);
            // Spleeter's own extension drops what lies above F: the 13 kHz tone.
            let stems =
                separate_with(&sample, 2, Extension::Zeros, &all, &|_, _| (), &cancel).unwrap();
            let dropped: Vec<f32> = (sample.left.iter().zip(stems[0].left.iter()))
                .map(|(a, b)| a - b)
                .collect();
            let peak = dropped[FRAME..dropped.len() - FRAME]
                .iter()
                .fold(0.0f32, |m, v| m.max(v.abs()));
            assert!((peak - 0.1).abs() < 0.01, "{peak}");
        }
        cancel.store(true, Relaxed);
        let all = |mag: &[f32]| vec![mag.to_vec()];
        assert!(
            separate_with(
                &tone(100, false),
                1,
                Extension::Average,
                &all,
                &|_, _| (),
                &cancel
            )
            .is_none()
        );
    }

    #[test]
    fn activations_bend_below_zero() {
        let mut x = [-1.0f32, 0.0, 2.0];
        Activation::LeakyRelu.apply(&mut x);
        assert_eq!(x, [-0.2, 0.0, 2.0]);
        let mut x = [-1.0f32, 0.0, 2.0];
        Activation::Relu.apply(&mut x);
        assert_eq!(x, [0.0, 0.0, 2.0]);
        let mut x = [-1.0f32, 0.0, 2.0];
        Activation::Elu.apply(&mut x);
        assert_eq!(x, [(-1.0f32).exp_m1(), 0.0, 2.0]);
        assert_eq!(Activation::of(3), None);
    }

    #[test]
    fn anything_but_a_model_is_refused() {
        assert!(Model::read(&b"RIFF0000"[..]).is_err());
        let mut head = MAGIC.to_vec();
        head.extend(2u32.to_le_bytes());
        assert!(Model::read(&head[..]).is_err(), "another version");
        let mut cut = MAGIC.to_vec();
        cut.extend(VERSION.to_le_bytes());
        cut.extend(1u32.to_le_bytes());
        cut.extend([6]);
        cut.extend(b"vocals");
        assert!(Model::read(&cut[..]).is_err(), "cut short");
    }
}
