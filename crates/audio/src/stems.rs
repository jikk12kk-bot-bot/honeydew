//! Stem separation (0.0.38): a mix split into its drums, bass, vocals and the rest, offline, on a worker.
//!
//! **The model** is SCNet (Tong et al., "SCNet: Sparse Compression Network for Music Source Separation", 2024; MIT
//! License, <https://github.com/starrytong/SCNet>), its MUSDB18-HQ checkpoint run here in plain Rust from the app's
//! own copy of it ([`Model::read`], the `.hdst` format below). It works on the complex STFT (4096 samples, hop 1024,
//! no window, both channels' real and imaginary parts as four channels, normalized): three sparse down-sampling
//! blocks split the frequencies into three bands each and shrink the higher ones more ([`SdBlock`]), six dual-path
//! LSTM layers alternate along frequency and time, every other one in the time axis' Fourier domain ([`DualPath`]),
//! and three up-sampling blocks fuse the skips back in and give every stem's spectrum, which goes back to sound.
//!
//! **Separation** ([`separate`]) follows SCNet's own inference: the mix normalized by its mono mean and deviation,
//! segments of 20 s overlapping by a quarter, crossfaded by triangular weights, and the stems scaled back. A sample at
//! another rate is resampled to 44.1 kHz and back; a mono one is read as both channels and its stems are mono.
//!
//! **`.hdst`** (little-endian): `HDST`, version `u32` (2), the stem count `u32` and each stem's name (`u8` length,
//! UTF-8), the tensor count `u32`, then each tensor: its name (`u16` length, UTF-8; PyTorch's state-dict key), `u8`
//! type (1 = f16, 2 = f32), `u8` rank, each dimension `u32`, then the values in PyTorch's layout. The converter is
//! `tools/stems/convert.py`; `.github/workflows/stems-model.yml` checks this module against SCNet itself.

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::sample::SampleData;

pub const MAGIC: [u8; 4] = *b"HDST";
pub const VERSION: u32 = 2;
/// The rate the model was trained at.
pub const RATE: u32 = 44_100;
const NFFT: usize = 4096;
const HOP: usize = 1024;
const BINS: usize = NFFT / 2 + 1;
/// The channels before and after each down-sampling block.
const DIMS: [usize; 4] = [4, 32, 64, 128];
/// The low and mid bands' shares of the frequencies (the high band has the rest), and each band's stride and kernel.
const BAND_SHARE: [f64; 2] = [0.175, 0.392];
const BAND_STRIDE: [usize; 3] = [1, 4, 16];
const BAND_KERNEL: [usize; 3] = [3, 4, 16];
/// The convolution modules' depths in the low, mid and high band.
const CONV_DEPTHS: [usize; 3] = [3, 2, 1];
const DUAL_PATH_LAYERS: usize = 6;
/// The segments, samples (as SCNet's inference reads them, though it was trained on 11 s), and the share of one the
/// next overlaps (the default of SCNet's `apply_model`; its inference script asks for half, at twice the time).
pub const SEGMENT: usize = 20 * RATE as usize;
pub const OVERLAP: f64 = 0.25;
/// A segment shorter than this is read with silence after it (the STFT reflects half a window at each end).
const SHORTEST: usize = 2 * NFFT;
const NORM_EPS: f32 = 1e-5;
/// The most stems a model holds.
const MOST_STEMS: usize = 8;
/// The progress steps of a segment: the way down, the six dual-path layers, the way up.
const STEPS: usize = DUAL_PATH_LAYERS + 2;

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

// ---- threads and matrices ----

/// The threads a separation uses.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
}

/// Runs `f(first row, rows)` over `out`'s rows of `width` values, in contiguous runs on up to [`threads`] threads.
fn par_rows(out: &mut [f32], width: usize, f: impl Fn(usize, &mut [f32]) + Sync) {
    let rows = out.len() / width.max(1);
    let n = threads().min(rows);
    if n <= 1 {
        f(0, out);
        return;
    }
    let per = rows.div_ceil(n);
    std::thread::scope(|s| {
        for (i, chunk) in out.chunks_mut(per * width).enumerate() {
            let f = &f;
            s.spawn(move || f(i * per, chunk));
        }
    });
}

/// `c += a·b`, all row-major: `a` is `[m][k]` (from its first row), `b` `[k][n]`, `c` `[m][n]`; on one thread. On an
/// x86-64 with AVX2 and FMA, by [`gemm_avx2`].
fn gemm_serial(a: &[f32], b: &[f32], c: &mut [f32], k: usize, n: usize) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        // SAFETY: the CPU has both features.
        unsafe { gemm_avx2(a, b, c, k, n) };
        return;
    }
    gemm_kernel::<false>(a, b, c, k, n);
}

/// [`gemm_kernel`] compiled for AVX2, its multiply-adds fused.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
fn gemm_avx2(a: &[f32], b: &[f32], c: &mut [f32], k: usize, n: usize) {
    gemm_kernel::<true>(a, b, c, k, n);
}

/// `x + a·b`, fused when `FUSED` (only where the CPU has it: otherwise it is a library call).
#[inline(always)]
fn mul_add<const FUSED: bool>(x: f32, a: f32, b: f32) -> f32 {
    if FUSED { a.mul_add(b, x) } else { x + a * b }
}

/// [`gemm_serial`]'s product, in blocks that stay in the cache.
#[inline(always)]
fn gemm_kernel<const FUSED: bool>(a: &[f32], b: &[f32], c: &mut [f32], k: usize, n: usize) {
    const KB: usize = 128;
    const NB: usize = 512;
    let m = c.len() / n;
    for n0 in (0..n).step_by(NB) {
        let n1 = (n0 + NB).min(n);
        for k0 in (0..k).step_by(KB) {
            let k1 = (k0 + KB).min(k);
            let mut i = 0;
            // Four rows at once, each `b` row read once for them.
            while i + 4 <= m {
                let (c0, rest) = c[i * n..(i + 4) * n].split_at_mut(n);
                let (c1, rest) = rest.split_at_mut(n);
                let (c2, c3) = rest.split_at_mut(n);
                let (c0, c1, c2, c3) = (
                    &mut c0[n0..n1],
                    &mut c1[n0..n1],
                    &mut c2[n0..n1],
                    &mut c3[n0..n1],
                );
                for p in k0..k1 {
                    let (a0, a1, a2, a3) = (
                        a[i * k + p],
                        a[(i + 1) * k + p],
                        a[(i + 2) * k + p],
                        a[(i + 3) * k + p],
                    );
                    let brow = &b[p * n + n0..p * n + n1];
                    let rows = c0
                        .iter_mut()
                        .zip(c1.iter_mut())
                        .zip(c2.iter_mut())
                        .zip(c3.iter_mut());
                    for ((((x0, x1), x2), x3), &bv) in rows.zip(brow) {
                        *x0 = mul_add::<FUSED>(*x0, a0, bv);
                        *x1 = mul_add::<FUSED>(*x1, a1, bv);
                        *x2 = mul_add::<FUSED>(*x2, a2, bv);
                        *x3 = mul_add::<FUSED>(*x3, a3, bv);
                    }
                }
                i += 4;
            }
            for i in i..m {
                let crow = &mut c[i * n + n0..i * n + n1];
                for p in k0..k1 {
                    let av = a[i * k + p];
                    if av == 0.0 {
                        continue;
                    }
                    let brow = &b[p * n + n0..p * n + n1];
                    for (x, &bv) in crow.iter_mut().zip(brow) {
                        *x = mul_add::<FUSED>(*x, av, bv);
                    }
                }
            }
        }
    }
}

/// [`gemm_serial`] over [`threads`], by rows of `c`.
fn gemm(a: &[f32], b: &[f32], c: &mut [f32], k: usize, n: usize) {
    par_rows(c, n, |r0, c| gemm_serial(&a[r0 * k..], b, c, k, n));
}

/// `m` `[rows][cols]` transposed.
fn transpose(m: &[f32], rows: usize, cols: usize) -> Vec<f32> {
    let mut t = vec![0.0; m.len()];
    for r in 0..rows {
        for c in 0..cols {
            t[c * rows + r] = m[r * cols + c];
        }
    }
    t
}

/// e^x within a few parts in 10⁷, without branches or calls, so that loops of it vectorize: 2^n by the exponent's
/// bits times a polynomial for the rest (Cephes' split of ln 2).
#[inline(always)]
fn exp(x: f32) -> f32 {
    // 1.5·2²³: added and taken away, it rounds to the nearest integer.
    const ROUND: f32 = 12_582_912.0;
    let x = x.clamp(-87.0, 88.0);
    let n = (x * std::f32::consts::LOG2_E + ROUND) - ROUND;
    let r = x - n * 0.693_359_4 + n * 2.121_944_4e-4;
    let p = 1.0
        + r * (1.0
            + r * (0.5
                + r * (1.0 / 6.0 + r * (1.0 / 24.0 + r * (1.0 / 120.0 + r * (1.0 / 720.0))))));
    p * f32::from_bits(((n as i32 + 127) as u32) << 23)
}

#[inline(always)]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + exp(-x))
}

#[inline(always)]
fn tanh(x: f32) -> f32 {
    2.0 * sigmoid(2.0 * x) - 1.0
}

/// The error function, within 1.5·10⁻⁷ (Abramowitz and Stegun 7.1.26).
#[inline(always)]
fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let poly = t
        * (0.254_829_6
            + t * (-0.284_496_74 + t * (1.421_413_8 + t * (-1.453_152_1 + t * 1.061_405_4))));
    (1.0 - poly * exp(-x * x)).copysign(x)
}

/// GELU, exact (by [`erf`]), as PyTorch's default.
#[inline(always)]
fn gelu(x: f32) -> f32 {
    0.5 * x * (1.0 + erf(x * std::f32::consts::FRAC_1_SQRT_2))
}

// ---- the model's file ----

/// A tensor as read: its shape and values.
struct Tensor {
    shape: Vec<usize>,
    data: Vec<f32>,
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

fn bytes_of<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn u32_of(r: &mut impl Read) -> io::Result<u32> {
    Ok(u32::from_le_bytes(bytes_of(r)?))
}

/// The tensors by name, for the parts to take theirs.
struct Tensors(HashMap<String, Tensor>);

impl Tensors {
    /// The tensor `name`, which must be of `shape`.
    fn take(&mut self, name: &str, shape: &[usize]) -> io::Result<Vec<f32>> {
        let t = self
            .0
            .remove(name)
            .ok_or_else(|| bad(&format!("the stem model lacks {name}")))?;
        if t.shape != shape {
            return Err(bad(&format!("{name} is {:?}, not {shape:?}", t.shape)));
        }
        Ok(t.data)
    }
}

/// A group norm over all of a tensor's values (one group), then each channel's scale and shift.
struct GroupNorm {
    weight: Vec<f32>,
    bias: Vec<f32>,
}

impl GroupNorm {
    fn read(t: &mut Tensors, name: &str, c: usize) -> io::Result<Self> {
        Ok(Self {
            weight: t.take(&format!("{name}.weight"), &[c])?,
            bias: t.take(&format!("{name}.bias"), &[c])?,
        })
    }

    /// `x`, `[c][per]`, normalized in place.
    fn apply(&self, x: &mut [f32]) {
        let n = x.len() as f64;
        let mean = x.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
        let var = x
            .iter()
            .map(|&v| (f64::from(v) - mean).powi(2))
            .sum::<f64>()
            / n;
        let inv = 1.0 / (var + f64::from(NORM_EPS)).sqrt();
        let per = x.len() / self.weight.len();
        for (c, row) in x.chunks_exact_mut(per).enumerate() {
            let (s, b) = ((inv as f32) * self.weight[c], self.bias[c]);
            let m = mean as f32;
            for v in row {
                *v = (*v - m) * s + b;
            }
        }
    }
}

/// A convolution's weights, PyTorch's `[out][in][kh][kw]` (a transposed one's `[in][out][kh][kw]`), and bias.
struct Conv {
    weight: Vec<f32>,
    bias: Vec<f32>,
}

impl Conv {
    fn read(t: &mut Tensors, name: &str, shape: [usize; 4], bias: usize) -> io::Result<Self> {
        Ok(Self {
            weight: t.take(&format!("{name}.weight"), &shape)?,
            bias: t.take(&format!("{name}.bias"), &[bias])?,
        })
    }

    fn read1(t: &mut Tensors, name: &str, shape: [usize; 3]) -> io::Result<Self> {
        Ok(Self {
            weight: t.take(&format!("{name}.weight"), &shape)?,
            bias: t.take(&format!("{name}.bias"), &[shape[0]])?,
        })
    }
}

/// One layer of a band's convolution module: norm, conv to twice the hidden channels, GLU, depthwise conv, norm,
/// swish, conv back; added to its input.
struct ConvLayer {
    norm1: GroupNorm,
    conv1: Conv,
    depthwise: Conv,
    norm2: GroupNorm,
    conv2: Conv,
}

/// A sparse down-sampling block: a convolution along frequency for each band, each band's convolution module, then
/// a 3×3 convolution over the whole.
struct SdBlock {
    bands: Vec<Conv>,
    modules: Vec<Vec<ConvLayer>>,
    global: Conv,
    cin: usize,
    cout: usize,
}

/// A decoder level: the fusion's 3×3 convolution (its doubled input folded into its weights) and each band's
/// transposed convolution.
struct Decoder {
    fusion: Conv,
    bands: Vec<Conv>,
    c: usize,
    cout: usize,
}

/// One LSTM direction: the input and recurrent weights transposed (`[in][4h]`, `[h][4h]`; gates i, f, g, o) and the
/// summed biases.
struct Lstm {
    input: Vec<f32>,
    recurrent: Vec<f32>,
    bias: Vec<f32>,
    h: usize,
}

/// A bidirectional LSTM and the linear layer after it.
struct BiLstm {
    forward: Lstm,
    backward: Lstm,
    linear: Vec<f32>,
    linear_bias: Vec<f32>,
}

/// A dual-path layer: along frequency, then along time, each a norm, a bidirectional LSTM and a linear layer added
/// to its input.
struct DualPath {
    norms: [GroupNorm; 2],
    paths: [BiLstm; 2],
    d: usize,
}

/// A stem separation model: its stems' names and SCNet's parts.
pub struct Model {
    pub stems: Vec<String>,
    encoder: Vec<SdBlock>,
    dual_paths: Vec<DualPath>,
    decoder: Vec<Decoder>,
}

impl Lstm {
    fn read(t: &mut Tensors, name: &str, suffix: &str, d: usize) -> io::Result<Self> {
        let h = d;
        let w_ih = t.take(&format!("{name}.weight_ih_l0{suffix}"), &[4 * h, d])?;
        let w_hh = t.take(&format!("{name}.weight_hh_l0{suffix}"), &[4 * h, h])?;
        let b_ih = t.take(&format!("{name}.bias_ih_l0{suffix}"), &[4 * h])?;
        let b_hh = t.take(&format!("{name}.bias_hh_l0{suffix}"), &[4 * h])?;
        Ok(Self {
            input: transpose(&w_ih, 4 * h, d),
            recurrent: transpose(&w_hh, 4 * h, h),
            bias: b_ih.iter().zip(&b_hh).map(|(a, b)| a + b).collect(),
            h,
        })
    }

    /// Runs over `input`, `[seqs][len][d]`, (backward from each sequence's end when `reverse`), writing each step's
    /// hidden state into `out`, `[seqs][len][2h]`, at column `col`.
    fn run(&self, input: &[f32], len: usize, d: usize, reverse: bool, out: &mut [f32], col: usize) {
        let (h, g4) = (self.h, 4 * self.h);
        let rows = input.len() / d;
        let mut gates_in = Vec::with_capacity(rows * g4);
        for _ in 0..rows {
            gates_in.extend_from_slice(&self.bias);
        }
        gemm(input, &self.input, &mut gates_in, d, g4);
        let width = len * 2 * h;
        par_rows(out, width, |seq0, out| {
            let seqs = out.len() / width;
            let (mut hs, mut cs) = (vec![0.0f32; seqs * h], vec![0.0f32; seqs * h]);
            let mut gates = vec![0.0f32; seqs * g4];
            for step in 0..len {
                let s = if reverse { len - 1 - step } else { step };
                for (q, g) in gates.chunks_exact_mut(g4).enumerate() {
                    let row = (seq0 + q) * len + s;
                    g.copy_from_slice(&gates_in[row * g4..(row + 1) * g4]);
                }
                gemm_serial(&hs, &self.recurrent, &mut gates, h, g4);
                let state = (gates.chunks_exact_mut(g4))
                    .zip(hs.chunks_exact_mut(h))
                    .zip(cs.chunks_exact_mut(h));
                for (q, ((g, hs), cs)) in state.enumerate() {
                    // The gates in place, each a run the compiler vectorizes: i, f, (g), o.
                    let (ifg, o_gate) = g.split_at_mut(3 * h);
                    let (i_f, c_gate) = ifg.split_at_mut(2 * h);
                    i_f.iter_mut().for_each(|v| *v = sigmoid(*v));
                    o_gate.iter_mut().for_each(|v| *v = sigmoid(*v));
                    c_gate.iter_mut().for_each(|v| *v = tanh(*v));
                    let (i_gate, f_gate) = i_f.split_at(h);
                    let each = (i_gate.iter().zip(f_gate)).zip(c_gate.iter().zip(o_gate.iter()));
                    for (((&i, &f), (&c, &og)), (hv, cell)) in
                        each.zip(hs.iter_mut().zip(cs.iter_mut()))
                    {
                        *cell = f * *cell + i * c;
                        *hv = og * tanh(*cell);
                    }
                    out[(q * len + s) * 2 * h + col..][..h].copy_from_slice(hs);
                }
            }
        });
    }
}

impl BiLstm {
    fn read(t: &mut Tensors, name: &str, p: usize, d: usize) -> io::Result<Self> {
        let lstm = format!("{name}.lstm_layers.{p}");
        let linear = format!("{name}.linear_layers.{p}");
        let w = t.take(&format!("{linear}.weight"), &[d, 2 * d])?;
        Ok(Self {
            forward: Lstm::read(t, &lstm, "", d)?,
            backward: Lstm::read(t, &lstm, "_reverse", d)?,
            linear: transpose(&w, d, 2 * d),
            linear_bias: t.take(&format!("{linear}.bias"), &[d])?,
        })
    }

    /// `input`, `[seqs][len][d]`, through both directions and the linear layer: `[seqs][len][d]`.
    fn run(&self, input: &[f32], len: usize, d: usize) -> Vec<f32> {
        let rows = input.len() / d;
        let mut both = vec![0.0f32; rows * 2 * d];
        self.forward.run(input, len, d, false, &mut both, 0);
        self.backward.run(input, len, d, true, &mut both, d);
        let mut out = Vec::with_capacity(rows * d);
        for _ in 0..rows {
            out.extend_from_slice(&self.linear_bias);
        }
        gemm(&both, &self.linear, &mut out, 2 * d, d);
        out
    }
}

/// A feature map: `[c][f][t]`.
#[derive(Clone)]
struct Map {
    data: Vec<f32>,
    c: usize,
    f: usize,
    t: usize,
}

impl Map {
    fn zeros(c: usize, f: usize, t: usize) -> Self {
        Self {
            data: vec![0.0; c * f * t],
            c,
            f,
            t,
        }
    }

    fn at(&self, c: usize, f: usize) -> &[f32] {
        &self.data[(c * self.f + f) * self.t..][..self.t]
    }

    /// Rows `from..to` of every channel.
    fn rows(&self, from: usize, to: usize) -> Self {
        let mut out = Self::zeros(self.c, to - from, self.t);
        for c in 0..self.c {
            let src = &self.data[(c * self.f + from) * self.t..(c * self.f + to) * self.t];
            out.data[c * out.f * out.t..(c + 1) * out.f * out.t].copy_from_slice(src);
        }
        out
    }

    /// `parts` stacked along frequency.
    fn stack(parts: &[Self]) -> Self {
        let (c, t) = (parts[0].c, parts[0].t);
        let f = parts.iter().map(|p| p.f).sum();
        let mut out = Self::zeros(c, f, t);
        for ch in 0..c {
            let mut at = ch * f * t;
            for p in parts {
                let n = p.f * t;
                out.data[at..at + n].copy_from_slice(&p.data[ch * n..(ch + 1) * n]);
                at += n;
            }
        }
        out
    }
}

/// The 3×3 convolution with padding 1 of `x` by `conv` (`[out][in][3][3]`), its input channels `x.c`.
fn conv3x3(x: &Map, conv: &Conv) -> Map {
    let (cin, f, t) = (x.c, x.f, x.t);
    let cout = conv.bias.len();
    let mut out = Map::zeros(cout, f, t);
    let k = cin * 9;
    // Rows of frequency at once: their columns (im2col), then one product.
    let block = ((1 << 20) / (k * t)).clamp(1, f);
    let mut col = vec![0.0f32; k * block * t];
    let mut tmp = vec![0.0f32; cout * block * t];
    for f0 in (0..f).step_by(block) {
        let rows = block.min(f - f0);
        let px = rows * t;
        for ci in 0..cin {
            for ky in 0..3 {
                for kx in 0..3 {
                    let dst = &mut col[(ci * 9 + ky * 3 + kx) * px..][..px];
                    for r in 0..rows {
                        let row = &mut dst[r * t..(r + 1) * t];
                        let Some(fy) = (f0 + r + ky).checked_sub(1).filter(|&y| y < f) else {
                            row.fill(0.0);
                            continue;
                        };
                        let src = x.at(ci, fy);
                        for (tt, v) in row.iter_mut().enumerate() {
                            *v = (tt + kx)
                                .checked_sub(1)
                                .and_then(|s| src.get(s))
                                .copied()
                                .unwrap_or(0.0);
                        }
                    }
                }
            }
        }
        let tmp = &mut tmp[..cout * px];
        for (co, row) in tmp.chunks_exact_mut(px).enumerate() {
            row.fill(conv.bias[co]);
        }
        gemm(&conv.weight, &col[..k * px], tmp, k, px);
        for co in 0..cout {
            let dst = (co * f + f0) * t;
            out.data[dst..dst + px].copy_from_slice(&tmp[co * px..(co + 1) * px]);
        }
    }
    out
}

/// A band's rows `[from, to)` of `x` padded as SCNet pads them and convolved along frequency by `conv`
/// (`[out][in][k][1]`, stride `s`).
fn band_conv(x: &Map, (from, to): (usize, usize), conv: &Conv, k: usize, s: usize) -> Map {
    let len = to - from;
    let pad = if s == 1 { k - s } else { (s - len % s) % s };
    let left = pad / 2;
    let out_len = (len + pad - k) / s + 1;
    let (cin, cout, t) = (x.c, conv.bias.len(), x.t);
    let mut out = Map::zeros(cout, out_len, t);
    par_rows(&mut out.data, out_len * t, |co0, chunk| {
        for (j, plane) in chunk.chunks_exact_mut(out_len * t).enumerate() {
            let co = co0 + j;
            for (o, row) in plane.chunks_exact_mut(t).enumerate() {
                row.fill(conv.bias[co]);
                for kk in 0..k {
                    let Some(i) = (o * s + kk).checked_sub(left).filter(|&i| i < len) else {
                        continue;
                    };
                    for ci in 0..cin {
                        let w = conv.weight[(co * cin + ci) * k + kk];
                        for (v, &xv) in row.iter_mut().zip(x.at(ci, from + i)) {
                            *v += w * xv;
                        }
                    }
                }
            }
        }
    });
    out
}

/// A band of `cin`-channel rows `x` through its transposed convolution along frequency (`[in][out][k][1]`, stride
/// `s`), trimmed about its middle to `len` rows.
fn band_up(x: &Map, conv: &Conv, k: usize, s: usize, len: usize) -> Map {
    let (cin, cout, t, lb) = (x.c, conv.bias.len(), x.t, x.f);
    let full = (lb - 1) * s + k;
    let dist = full.abs_diff(len) / 2;
    let mut out = Map::zeros(cout, len, t);
    par_rows(&mut out.data, len * t, |co0, chunk| {
        for (j, plane) in chunk.chunks_exact_mut(len * t).enumerate() {
            let co = co0 + j;
            for (r, row) in plane.chunks_exact_mut(t).enumerate() {
                row.fill(conv.bias[co]);
                let p = r + dist;
                for kk in 0..k {
                    let Some(q) = p.checked_sub(kk).filter(|q| q.is_multiple_of(s)) else {
                        continue;
                    };
                    let i = q / s;
                    if i >= lb {
                        continue;
                    }
                    for ci in 0..cin {
                        let w = conv.weight[(ci * cout + co) * k + kk];
                        for (v, &xv) in row.iter_mut().zip(x.at(ci, i)) {
                            *v += w * xv;
                        }
                    }
                }
            }
        }
    });
    out
}

/// The three bands' rows of `f` frequencies, as SCNet splits them.
fn bands(f: usize) -> [(usize, usize); 3] {
    let low = (f as f64 * BAND_SHARE[0]).ceil() as usize;
    let mid = (f as f64 * (BAND_SHARE[0] + BAND_SHARE[1])).ceil() as usize;
    [(0, low), (low, mid), (mid, f)]
}

impl ConvLayer {
    /// One sequence, `[c][t]`, through the layer, in place.
    fn apply(&self, x: &mut [f32], c: usize, t: usize) {
        let hidden = c / 4;
        let mut y = x.to_vec();
        self.norm1.apply(&mut y);
        // Conv to 2·hidden, kernel 3, padding 1, as a product with the columns.
        let mut col = vec![0.0f32; c * 3 * t];
        for ci in 0..c {
            let src = &y[ci * t..(ci + 1) * t];
            for kk in 0..3 {
                let dst = &mut col[(ci * 3 + kk) * t..][..t];
                for (tt, v) in dst.iter_mut().enumerate() {
                    *v = (tt + kk)
                        .checked_sub(1)
                        .and_then(|s| src.get(s))
                        .copied()
                        .unwrap_or(0.0);
                }
            }
        }
        let mut a = Vec::with_capacity(2 * hidden * t);
        for &b in &self.conv1.bias {
            a.extend(std::iter::repeat_n(b, t));
        }
        gemm_serial(&self.conv1.weight, &col, &mut a, c * 3, t);
        // GLU, then the depthwise conv.
        let (first, gate) = a.split_at(hidden * t);
        let g: Vec<f32> = first
            .iter()
            .zip(gate)
            .map(|(&v, &s)| v * sigmoid(s))
            .collect();
        let mut d = vec![0.0f32; hidden * t];
        let per_channel = (self.depthwise.weight.chunks_exact(3)).zip(&self.depthwise.bias);
        for (ch, (w, &bias)) in per_channel.enumerate().take(hidden) {
            let src = &g[ch * t..(ch + 1) * t];
            for (tt, v) in d[ch * t..(ch + 1) * t].iter_mut().enumerate() {
                let mut sum = bias;
                for (kk, &wv) in w.iter().enumerate() {
                    if let Some(&s) = (tt + kk).checked_sub(1).and_then(|s| src.get(s)) {
                        sum += wv * s;
                    }
                }
                *v = sum;
            }
        }
        self.norm2.apply(&mut d);
        d.iter_mut().for_each(|v| *v *= sigmoid(*v));
        // Back to c channels, added to the input.
        let mut back = Vec::with_capacity(c * t);
        for &b in &self.conv2.bias {
            back.extend(std::iter::repeat_n(b, t));
        }
        gemm_serial(&self.conv2.weight, &d, &mut back, hidden, t);
        x.iter_mut().zip(&back).for_each(|(v, b)| *v += b);
    }
}

impl SdBlock {
    fn read(t: &mut Tensors, i: usize, cin: usize, cout: usize) -> io::Result<Self> {
        let name = format!("encoder.{i}");
        let mut bands = Vec::new();
        let mut modules = Vec::new();
        let hidden = cout / 4;
        for (b, (&k, &depth)) in BAND_KERNEL.iter().zip(&CONV_DEPTHS).enumerate() {
            bands.push(Conv::read(
                t,
                &format!("{name}.SDlayer.convs.{b}"),
                [cout, cin, k, 1],
                cout,
            )?);
            let layers = (0..depth)
                .map(|d| {
                    let l = format!("{name}.conv_modules.{b}.layers.{d}");
                    Ok(ConvLayer {
                        norm1: GroupNorm::read(t, &format!("{l}.0"), cout)?,
                        conv1: Conv::read1(t, &format!("{l}.1"), [2 * hidden, cout, 3])?,
                        depthwise: Conv::read1(t, &format!("{l}.3"), [hidden, 1, 3])?,
                        norm2: GroupNorm::read(t, &format!("{l}.4"), hidden)?,
                        conv2: Conv::read1(t, &format!("{l}.6"), [cout, hidden, 1])?,
                    })
                })
                .collect::<io::Result<Vec<_>>>()?;
            modules.push(layers);
        }
        let global = Conv::read(t, &format!("{name}.globalconv"), [cout, cout, 3, 3], cout)?;
        Ok(Self {
            bands,
            modules,
            global,
            cin,
            cout,
        })
    }

    /// `x` down: the block's output, its skip, each band's rows after it and before.
    fn apply(&self, x: &Map) -> (Map, Map, [usize; 3], [usize; 3]) {
        debug_assert_eq!(x.c, self.cin);
        let split = bands(x.f);
        let mut outs = Vec::with_capacity(3);
        for (b, &(from, to)) in split.iter().enumerate() {
            let mut band = band_conv(
                x,
                (from, to),
                &self.bands[b],
                BAND_KERNEL[b],
                BAND_STRIDE[b],
            );
            // Each frequency row is a sequence along time through the band's module, then GELU.
            let (c, f, t) = (band.c, band.f, band.t);
            let layers = &self.modules[b];
            let mut rows: Vec<Vec<f32>> = (0..f)
                .map(|r| (0..c).flat_map(|ch| band.at(ch, r).to_vec()).collect())
                .collect();
            let per = f.div_ceil(threads()).max(1);
            std::thread::scope(|s| {
                for chunk in rows.chunks_mut(per) {
                    s.spawn(move || {
                        for row in chunk {
                            for layer in layers {
                                layer.apply(row, c, t);
                            }
                            row.iter_mut().for_each(|v| *v = gelu(*v));
                        }
                    });
                }
            });
            for (r, row) in rows.iter().enumerate() {
                for ch in 0..c {
                    let dst = (ch * f + r) * t;
                    band.data[dst..dst + t].copy_from_slice(&row[ch * t..(ch + 1) * t]);
                }
            }
            outs.push(band);
        }
        let lengths = [outs[0].f, outs[1].f, outs[2].f];
        let original = split.map(|(from, to)| to - from);
        let full = Map::stack(&outs);
        let out = conv3x3(&full, &self.global);
        debug_assert_eq!(out.c, self.cout);
        (out, full, lengths, original)
    }
}

impl Decoder {
    fn read(t: &mut Tensors, j: usize, c: usize, cout: usize) -> io::Result<Self> {
        let name = format!("decoder.{j}");
        let fusion = Conv::read(t, &format!("{name}.0.conv"), [2 * c, 2 * c, 3, 3], 2 * c)?;
        // Its input is x twice over: the two halves of each kernel act as one.
        let mut weight = vec![0.0f32; 2 * c * c * 9];
        for co in 0..2 * c {
            for ci in 0..c {
                for k in 0..9 {
                    weight[(co * c + ci) * 9 + k] = fusion.weight[(co * 2 * c + ci) * 9 + k]
                        + fusion.weight[(co * 2 * c + c + ci) * 9 + k];
                }
            }
        }
        let bands = (0..3)
            .map(|b| {
                let k = BAND_KERNEL[b];
                Conv::read(t, &format!("{name}.1.convtrs.{b}"), [c, cout, k, 1], cout)
            })
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Self {
            fusion: Conv {
                weight,
                bias: fusion.bias,
            },
            bands,
            c,
            cout,
        })
    }

    /// `x` and its skip fused, then up to the rows the block took (`lengths` after it, `original` before).
    fn apply(&self, mut x: Map, skip: &Map, lengths: [usize; 3], original: [usize; 3]) -> Map {
        x.data.iter_mut().zip(&skip.data).for_each(|(v, s)| *v += s);
        let y = conv3x3(&x, &self.fusion);
        let c = self.c;
        let per = y.f * y.t;
        let mut fused = Map::zeros(c, y.f, y.t);
        let (first, gate) = y.data.split_at(c * per);
        for ((v, &a), &g) in fused.data.iter_mut().zip(first).zip(gate) {
            *v = a * sigmoid(g);
        }
        let mut from = 0;
        let parts: Vec<Map> = (0..3)
            .map(|b| {
                let to = if b == 2 { fused.f } else { from + lengths[b] };
                let band = fused.rows(from, to);
                from = to;
                band_up(
                    &band,
                    &self.bands[b],
                    BAND_KERNEL[b],
                    BAND_STRIDE[b],
                    original[b],
                )
            })
            .collect();
        let out = Map::stack(&parts);
        debug_assert_eq!(out.c, self.cout);
        out
    }
}

impl DualPath {
    fn read(t: &mut Tensors, i: usize, d: usize) -> io::Result<Self> {
        let name = format!("separation_net.dp_modules.{i}");
        Ok(Self {
            norms: [
                GroupNorm::read(t, &format!("{name}.norm_layers.0"), d)?,
                GroupNorm::read(t, &format!("{name}.norm_layers.1"), d)?,
            ],
            paths: [BiLstm::read(t, &name, 0, d)?, BiLstm::read(t, &name, 1, d)?],
            d,
        })
    }

    /// `x` through the frequency path, then the time path, in place.
    fn apply(&self, x: &mut Map) {
        let (c, f, t) = (x.c, x.f, x.t);
        debug_assert_eq!(c, self.d);
        for (path, along_frequency) in [(0, true), (1, false)] {
            let mut y = x.data.clone();
            self.norms[path].apply(&mut y);
            // The sequences: one per time step along frequency, or one per frequency along time.
            let (seqs, len) = if along_frequency { (t, f) } else { (f, t) };
            let row = |s: usize, step: usize| {
                if along_frequency {
                    (step, s)
                } else {
                    (s, step)
                }
            };
            let mut input = vec![0.0f32; seqs * len * c];
            for s in 0..seqs {
                for step in 0..len {
                    let (ff, tt) = row(s, step);
                    let dst = &mut input[(s * len + step) * c..][..c];
                    for (ch, v) in dst.iter_mut().enumerate() {
                        *v = y[(ch * f + ff) * t + tt];
                    }
                }
            }
            let out = self.paths[path].run(&input, len, c);
            for s in 0..seqs {
                for step in 0..len {
                    let (ff, tt) = row(s, step);
                    let src = &out[(s * len + step) * c..][..c];
                    for (ch, &v) in src.iter().enumerate() {
                        x.data[(ch * f + ff) * t + tt] += v;
                    }
                }
            }
        }
    }
}

/// The real DFT along time (orthonormal) of each row of `x`: its real parts then its imaginary parts as channels,
/// `t / 2 + 1` bins.
fn rfft_time(x: &Map) -> Map {
    let (c, f, t) = (x.c, x.f, x.t);
    let k = t / 2 + 1;
    let scale = 1.0 / (t as f64).sqrt();
    let mut m = vec![0.0f32; t * 2 * k];
    for n in 0..t {
        for b in 0..k {
            let a = std::f64::consts::TAU * ((b * n) % t) as f64 / t as f64;
            m[n * 2 * k + b] = (a.cos() * scale) as f32;
            m[n * 2 * k + k + b] = (-a.sin() * scale) as f32;
        }
    }
    let mut out = vec![0.0f32; c * f * 2 * k];
    gemm(&x.data, &m, &mut out, t, 2 * k);
    let mut y = Map::zeros(2 * c, f, k);
    for ch in 0..c {
        for ff in 0..f {
            let src = &out[(ch * f + ff) * 2 * k..][..2 * k];
            let re = (ch * f + ff) * k;
            let im = ((c + ch) * f + ff) * k;
            y.data[re..re + k].copy_from_slice(&src[..k]);
            y.data[im..im + k].copy_from_slice(&src[k..]);
        }
    }
    y
}

/// [`rfft_time`] undone: `x`'s first half of channels the real parts, the second the imaginary, back to
/// `2·(bins − 1)` samples (the imaginary parts at 0 and at the top are ignored).
fn irfft_time(x: &Map) -> Map {
    let (c, f, k) = (x.c / 2, x.f, x.t);
    let t = 2 * (k - 1);
    let scale = 1.0 / (t as f64).sqrt();
    let mut m = vec![0.0f32; 2 * k * t];
    for b in 0..k {
        let w = if b == 0 || b == k - 1 { 1.0 } else { 2.0 };
        for n in 0..t {
            let a = std::f64::consts::TAU * ((b * n) % t) as f64 / t as f64;
            m[b * t + n] = (w * a.cos() * scale) as f32;
            m[(k + b) * t + n] = (-w * a.sin() * scale) as f32;
        }
    }
    let mut input = vec![0.0f32; c * f * 2 * k];
    for ch in 0..c {
        for ff in 0..f {
            let dst = &mut input[(ch * f + ff) * 2 * k..][..2 * k];
            dst[..k].copy_from_slice(x.at(ch, ff));
            dst[k..].copy_from_slice(x.at(c + ch, ff));
        }
    }
    let mut y = Map::zeros(c, f, t);
    gemm(&input, &m, &mut y.data, 2 * k, t);
    y
}

impl Model {
    /// Reads a `.hdst` model (see the module doc). Fails on anything else, a model cut short, or one whose tensors
    /// are not SCNet's.
    pub fn read(mut r: impl Read) -> io::Result<Self> {
        if bytes_of::<4>(&mut r)? != MAGIC {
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
            let mut name = vec![0; usize::from(bytes_of::<1>(&mut r)?[0])];
            r.read_exact(&mut name)?;
            stems.push(String::from_utf8(name).map_err(|_| bad("a stem name that is not text"))?);
        }
        let count = u32_of(&mut r)? as usize;
        let mut tensors = HashMap::new();
        for _ in 0..count {
            let mut name = vec![0; usize::from(u16::from_le_bytes(bytes_of(&mut r)?))];
            r.read_exact(&mut name)?;
            let name =
                String::from_utf8(name).map_err(|_| bad("a tensor name that is not text"))?;
            let [kind, rank] = bytes_of::<2>(&mut r)?;
            let shape = (0..rank)
                .map(|_| u32_of(&mut r).map(|d| d as usize))
                .collect::<io::Result<Vec<_>>>()?;
            let len: usize = shape.iter().product();
            if len > 1 << 26 {
                return Err(bad("a tensor too large for a stem model"));
            }
            let data = match kind {
                1 => {
                    let mut bytes = vec![0; len * 2];
                    r.read_exact(&mut bytes)?;
                    (bytes.chunks_exact(2))
                        .map(|b| f16_to_f32(u16::from_le_bytes([b[0], b[1]])))
                        .collect()
                }
                2 => {
                    let mut bytes = vec![0; len * 4];
                    r.read_exact(&mut bytes)?;
                    (bytes.chunks_exact(4))
                        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                        .collect()
                }
                _ => return Err(bad("a tensor of an unknown type")),
            };
            tensors.insert(name, Tensor { shape, data });
        }
        if r.read(&mut [0; 1])? != 0 {
            return Err(bad("more than a stem separation model"));
        }
        let t = &mut Tensors(tensors);
        let encoder = (0..3)
            .map(|i| SdBlock::read(t, i, DIMS[i], DIMS[i + 1]))
            .collect::<io::Result<Vec<_>>>()?;
        let dual_paths = (0..DUAL_PATH_LAYERS)
            .map(|i| DualPath::read(t, i, DIMS[3] * if i.is_multiple_of(2) { 1 } else { 2 }))
            .collect::<io::Result<Vec<_>>>()?;
        // The decoder runs from the deepest level; the first level's gives every stem's four channels.
        let decoder = (0..3)
            .map(|j| {
                let level = 2 - j;
                let cout = if level == 0 { DIMS[0] * n } else { DIMS[level] };
                Decoder::read(t, j, DIMS[level + 1], cout)
            })
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Self {
            stems,
            encoder,
            dual_paths,
            decoder,
        })
    }

    /// One segment, `[2][len]` normalized samples, through SCNet: each stem's `[2][len]`. `step` hears each of its
    /// [`STEPS`]; `None` once `cancel` is set.
    fn segment(
        &self,
        input: [&[f32]; 2],
        step: &dyn Fn(),
        cancel: &AtomicBool,
    ) -> Option<Vec<[Vec<f32>; 2]>> {
        let len = input[0].len();
        // Padded at the end to an odd number of hops, so that there is an even number of frames.
        let mut padding = HOP - len % HOP;
        if ((len + padding) / HOP).is_multiple_of(2) {
            padding += HOP;
        }
        let padded = len + padding;
        let frames = padded / HOP + 1;
        let mut x = stft(input, padded, frames);
        // Normalized over everything (PyTorch's unbiased deviation).
        let n = x.data.len() as f64;
        let mean = x.data.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
        let var = x
            .data
            .iter()
            .map(|&v| (f64::from(v) - mean).powi(2))
            .sum::<f64>()
            / (n - 1.0);
        let std = var.sqrt() as f32;
        let (mean, scale) = (mean as f32, 1.0 / (NORM_EPS + std));
        x.data.iter_mut().for_each(|v| *v = (*v - mean) * scale);
        let mut skips = Vec::with_capacity(3);
        for block in &self.encoder {
            let (out, skip, lengths, original) = block.apply(&x);
            skips.push((skip, lengths, original));
            x = out;
        }
        step();
        for (i, layer) in self.dual_paths.iter().enumerate() {
            if cancel.load(Relaxed) {
                return None;
            }
            layer.apply(&mut x);
            x = if i.is_multiple_of(2) {
                rfft_time(&x)
            } else {
                irfft_time(&x)
            };
            step();
        }
        for level in &self.decoder {
            let (skip, lengths, original) = skips.pop()?;
            x = level.apply(x, &skip, lengths, original);
        }
        x.data.iter_mut().for_each(|v| *v = *v * std + mean);
        step();
        let stems = (0..self.stems.len())
            .map(|s| [0, 1].map(|ch| istft(&x, s * 4 + ch * 2, padded, len)))
            .collect();
        Some(stems)
    }
}

/// The two channels' STFT (no window, centred by reflection, normalized): `[4][BINS][frames]`, channel 2·c the real
/// parts of channel c and 2·c + 1 the imaginary. The samples run on in silence to `padded`.
fn stft(input: [&[f32]; 2], padded: usize, frames: usize) -> Map {
    let mut x = Map::zeros(4, BINS, frames);
    let (mut re, mut im) = (vec![0.0f64; NFFT], vec![0.0f64; NFFT]);
    let scale = 1.0 / (NFFT as f64).sqrt();
    let half = NFFT / 2;
    for (c, samples) in input.iter().enumerate() {
        let at = |i: usize| samples.get(i).map_or(0.0, |&v| f64::from(v));
        for t in 0..frames {
            for (i, v) in re.iter_mut().enumerate() {
                // Reflected about the first and the last sample.
                let p = (t * HOP + i) as isize - half as isize;
                let j = if p < 0 {
                    (-p) as usize
                } else if p as usize >= padded {
                    2 * (padded - 1) - p as usize
                } else {
                    p as usize
                };
                *v = at(j);
            }
            im.fill(0.0);
            crate::slicer::fft(&mut re, &mut im);
            for (b, (r, i)) in re.iter().zip(&im).take(BINS).enumerate() {
                x.data[((2 * c) * BINS + b) * frames + t] = (r * scale) as f32;
                x.data[((2 * c + 1) * BINS + b) * frames + t] = (i * scale) as f32;
            }
        }
    }
    x
}

/// The inverse of [`stft`] for the real and imaginary parts in channels `ch` and `ch + 1` of `x`: overlap-added over
/// how many frames cover each sample, then the first `len` samples.
fn istft(x: &Map, ch: usize, padded: usize, len: usize) -> Vec<f32> {
    let frames = x.t;
    let total = NFFT + HOP * (frames - 1);
    let (mut sum, mut cover) = (vec![0.0f64; total], vec![0.0f64; total]);
    let (mut re, mut im) = (vec![0.0f64; NFFT], vec![0.0f64; NFFT]);
    let scale = (NFFT as f64).sqrt() / NFFT as f64;
    for t in 0..frames {
        // conj(FFT(conj X)) / N, the spectrum's Hermitian half filled in; the imaginary parts at 0 and N/2 dropped.
        for (b, (r, i)) in re.iter_mut().zip(im.iter_mut()).take(BINS).enumerate() {
            *r = f64::from(x.data[(ch * BINS + b) * frames + t]);
            *i = -f64::from(x.data[((ch + 1) * BINS + b) * frames + t]);
        }
        (im[0], im[BINS - 1]) = (0.0, 0.0);
        for k in 0..NFFT - BINS {
            re[BINS + k] = re[NFFT - BINS - k];
            im[BINS + k] = -im[NFFT - BINS - k];
        }
        crate::slicer::fft(&mut re, &mut im);
        for (i, &v) in re.iter().enumerate() {
            sum[t * HOP + i] += v * scale;
            cover[t * HOP + i] += 1.0;
        }
    }
    let half = NFFT / 2;
    (0..len.min(padded))
        .map(|n| (sum[n + half] / cover[n + half].max(1e-11)) as f32)
        .collect()
}

/// `x` at `from` Hz resampled to `to` Hz by a windowed sinc (32 zero crossings each side, cut below the lower
/// Nyquist).
fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    const ZEROS: usize = 32;
    const PHASES: usize = 1024;
    let ratio = f64::from(to) / f64::from(from);
    let cut = ratio.min(1.0) * 0.95;
    let reach = (ZEROS as f64 / cut).ceil() as usize;
    let taps = 2 * reach;
    // The kernel at each of PHASES fractional positions.
    let table: Vec<f32> = (0..=PHASES)
        .flat_map(|ph| {
            let frac = ph as f64 / PHASES as f64;
            (0..taps).map(move |j| {
                let d = j as f64 - reach as f64 + 1.0 - frac;
                let s = if d == 0.0 {
                    1.0
                } else {
                    (std::f64::consts::PI * cut * d).sin() / (std::f64::consts::PI * cut * d)
                };
                let w = 0.5 + 0.5 * (std::f64::consts::PI * d / reach as f64).cos();
                (cut * s * if d.abs() < reach as f64 { w } else { 0.0 }) as f32
            })
        })
        .collect();
    let out_len = ((x.len() as f64) * ratio).round() as usize;
    (0..out_len)
        .map(|j| {
            let pos = j as f64 / ratio;
            let base = pos.floor();
            let frac = pos - base;
            let kernel = &table[(frac * PHASES as f64).round() as usize * taps..][..taps];
            let first = base as isize - reach as isize + 1;
            (kernel.iter().enumerate())
                .filter_map(|(k, &w)| {
                    let i = usize::try_from(first + k as isize).ok()?;
                    x.get(i).map(|&v| w * v)
                })
                .sum()
        })
        .collect()
}

/// `sample`'s stems by `model` (in its [`Model::stems`] order), each as long as the sample, at its rate, mono when it
/// is. `progress` hears (steps done, steps) as it goes; `None` once `cancel` is set.
pub fn separate(
    model: &Model,
    sample: &SampleData,
    progress: &dyn Fn(usize, usize),
    cancel: &AtomicBool,
) -> Option<Vec<SampleData>> {
    let n = sample.frames();
    let rate = sample.sample_rate;
    let left = resample(&sample.left, rate, RATE);
    let right = (sample.right.as_deref()).map_or_else(|| left.clone(), |r| resample(r, rate, RATE));
    let len = left.len();
    // Normalized by the mono mix's mean and (unbiased) deviation.
    let mono: Vec<f64> = left
        .iter()
        .zip(&right)
        .map(|(&l, &r)| (f64::from(l) + f64::from(r)) / 2.0)
        .collect();
    let mean = mono.iter().sum::<f64>() / len.max(1) as f64;
    let var =
        mono.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / len.saturating_sub(1).max(1) as f64;
    let std = var.sqrt();
    let stems = model.stems.len();
    let mut out = vec![[vec![0.0f32; len], vec![0.0f32; len]]; stems];
    if std > 1e-9 {
        let norm = |c: &[f32]| -> Vec<f32> {
            c.iter()
                .map(|&v| ((f64::from(v) - mean) / std) as f32)
                .collect()
        };
        let input = [norm(&left), norm(&right)];
        let stride = ((1.0 - OVERLAP) * SEGMENT as f64) as usize;
        let half = SEGMENT / 2;
        let peak = half as f32;
        let weight = |i: usize| (if i < half { i + 1 } else { SEGMENT - i }) as f32 / peak;
        let mut weights = vec![0.0f32; len];
        let offsets: Vec<usize> = (0..len).step_by(stride).collect();
        let total = offsets.len() * STEPS;
        let done = std::sync::atomic::AtomicUsize::new(0);
        for &offset in &offsets {
            let end = (offset + SEGMENT).min(len);
            let piece = end - offset;
            let mut chunk = [
                input[0][offset..end].to_vec(),
                input[1][offset..end].to_vec(),
            ];
            for c in &mut chunk {
                c.resize(piece.max(SHORTEST), 0.0);
            }
            let step = || progress(done.fetch_add(1, Relaxed) + 1, total);
            let got = model.segment([&chunk[0], &chunk[1]], &step, cancel)?;
            for (s, channels) in got.iter().enumerate() {
                for (c, ch) in channels.iter().enumerate() {
                    let dst = &mut out[s][c][offset..end];
                    for (i, (v, &e)) in dst.iter_mut().zip(ch).enumerate() {
                        *v += weight(i) * e;
                    }
                }
            }
            for (i, w) in weights[offset..end].iter_mut().enumerate() {
                *w += weight(i);
            }
        }
        for stem in &mut out {
            for ch in stem.iter_mut() {
                for (v, &w) in ch.iter_mut().zip(&weights) {
                    *v = ((f64::from(*v / w.max(1e-9))) * std + mean) as f32;
                }
            }
        }
    } else {
        // Silence (or a constant) is all in the last stem.
        if let Some(last) = out.last_mut() {
            last[0].copy_from_slice(&left);
            last[1].copy_from_slice(&right);
        }
    }
    if cancel.load(Relaxed) {
        return None;
    }
    let back = |c: &[f32]| -> Arc<[f32]> {
        let mut v = resample(c, RATE, rate);
        v.resize(n, 0.0);
        v.into()
    };
    let stems = out
        .into_iter()
        .map(|[l, r]| match sample.right {
            Some(_) => SampleData {
                sample_rate: rate,
                left: back(&l),
                right: Some(back(&r)),
                meta: Default::default(),
            },
            None => {
                let mono: Vec<f32> = l.iter().zip(&r).map(|(a, b)| (a + b) / 2.0).collect();
                SampleData {
                    sample_rate: rate,
                    left: back(&mono),
                    right: None,
                    meta: Default::default(),
                }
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
        assert!(f16_to_f32(0x7c00).is_infinite());
    }

    #[test]
    fn the_product_is_the_matrix_product() {
        let (m, k, n) = (7, 13, 9);
        let a: Vec<f32> = (0..m * k).map(|i| (i % 5) as f32 - 2.0).collect();
        let b: Vec<f32> = (0..k * n).map(|i| (i % 7) as f32 * 0.5).collect();
        let mut c = vec![1.0f32; m * n];
        gemm(&a, &b, &mut c, k, n);
        for i in 0..m {
            for j in 0..n {
                let want: f32 = 1.0 + (0..k).map(|p| a[i * k + p] * b[p * n + j]).sum::<f32>();
                assert!((c[i * n + j] - want).abs() < 1e-4, "{i} {j}");
            }
        }
    }

    #[test]
    fn the_3x3_convolution_pads_with_zeros() {
        let x = Map {
            data: (0..2 * 3 * 4).map(|i| i as f32).collect(),
            c: 2,
            f: 3,
            t: 4,
        };
        let weight: Vec<f32> = (0..3 * 2 * 9)
            .map(|i| ((i * 7) % 11) as f32 - 5.0)
            .collect();
        let conv = Conv {
            weight: weight.clone(),
            bias: vec![1.0, -1.0, 0.5],
        };
        let y = conv3x3(&x, &conv);
        for co in 0..3 {
            for f in 0..3 {
                for t in 0..4 {
                    let mut want = conv.bias[co];
                    for ci in 0..2 {
                        for ky in 0..3 {
                            for kx in 0..3 {
                                let (fy, tx) =
                                    (f as isize + ky as isize - 1, t as isize + kx as isize - 1);
                                if (0..3).contains(&fy) && (0..4).contains(&tx) {
                                    want += weight[((co * 2 + ci) * 3 + ky) * 3 + kx]
                                        * x.data[(ci * 3 + fy as usize) * 4 + tx as usize];
                                }
                            }
                        }
                    }
                    assert!((y.data[(co * 3 + f) * 4 + t] - want).abs() < 1e-3);
                }
            }
        }
    }

    #[test]
    fn the_time_transform_comes_back() {
        let x = Map {
            data: (0..3 * 2 * 10)
                .map(|i| ((i * 37) % 17) as f32 - 8.0)
                .collect(),
            c: 3,
            f: 2,
            t: 10,
        };
        let y = rfft_time(&x);
        assert_eq!((y.c, y.f, y.t), (6, 2, 6));
        // Bin 0 is the sum over √t, with no imaginary part.
        let sum: f32 = x.at(0, 0).iter().sum();
        assert!((y.at(0, 0)[0] - sum / 10f32.sqrt()).abs() < 1e-4);
        assert!(y.at(3, 0)[0].abs() < 1e-5);
        let back = irfft_time(&y);
        for (a, b) in back.data.iter().zip(&x.data) {
            assert!((a - b).abs() < 1e-3, "{a} {b}");
        }
    }

    #[test]
    fn bands_split_as_scnet_does_and_come_back_to_their_rows() {
        assert_eq!(bands(2049), [(0, 359), (359, 1162), (1162, 2049)]);
        assert_eq!(bands(616), [(0, 108), (108, 350), (350, 616)]);
        // Stride 4 over 803 rows: 201 out; a transposed conv of 201 by 4 gives 804, trimmed back to 803.
        let x = Map::zeros(1, 803, 2);
        let conv = Conv {
            weight: vec![0.25; 4],
            bias: vec![0.0],
        };
        let down = band_conv(&x, (0, 803), &conv, 4, 4);
        assert_eq!(down.f, 201);
        assert_eq!(band_up(&down, &conv, 4, 4, 803).f, 803);
    }

    #[test]
    fn the_stft_comes_back() {
        let n = 3 * NFFT + 77;
        let wave: Vec<f32> = (0..n)
            .map(|i| (i as f32 * 0.01).sin() * 0.5 + ((i * 7) % 13) as f32 * 0.01)
            .collect();
        let frames = n / HOP + 1;
        let x = stft([&wave, &wave], n, frames);
        let back = istft(&x, 2, n, n);
        for (i, (a, b)) in back.iter().zip(&wave).enumerate() {
            assert!((a - b).abs() < 1e-4, "{i}: {a} {b}");
        }
    }

    #[test]
    fn resampling_keeps_a_tone() {
        let tone = |rate: u32, n: usize| -> Vec<f32> {
            (0..n)
                .map(|i| (std::f64::consts::TAU * 440.0 * i as f64 / f64::from(rate)).sin() as f32)
                .collect()
        };
        let x = tone(48_000, 48_000);
        let y = resample(&x, 48_000, 44_100);
        assert_eq!(y.len(), 44_100);
        let want = tone(44_100, 44_100);
        // Away from the ends.
        let err = (y[2000..42_000].iter().zip(&want[2000..42_000]))
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(err < 5e-3, "{err}");
        assert_eq!(resample(&x, 48_000, 48_000), x);
    }

    #[test]
    fn the_activations_are_as_the_library_s() {
        for i in -2000..=2000 {
            let x = i as f32 * 0.04;
            let want = f64::from(x).exp();
            assert!(((f64::from(exp(x)) - want) / want).abs() < 1e-6, "exp {x}");
            assert!((tanh(x) - x.tanh()).abs() < 1e-6, "tanh {x}");
            assert!(
                (sigmoid(x) - 1.0 / (1.0 + (-x).exp())).abs() < 1e-6,
                "sigmoid {x}"
            );
        }
        assert_eq!(exp(-200.0), exp(-87.0));
        assert!(exp(f32::NAN).is_nan());
    }

    #[test]
    fn gelu_and_erf_are_as_expected() {
        assert!((erf(0.5) - 0.520_499_9).abs() < 1e-6);
        assert!((erf(-1.0) + 0.842_700_8).abs() < 1e-6);
        assert!((gelu(1.0) - 0.841_344_7).abs() < 1e-5);
        assert_eq!(gelu(0.0), 0.0);
    }

    #[test]
    fn anything_but_a_model_is_refused() {
        assert!(Model::read(&b"RIFF0000"[..]).is_err());
        let mut head = MAGIC.to_vec();
        head.extend(1u32.to_le_bytes());
        assert!(Model::read(&head[..]).is_err(), "another version");
        let mut empty = MAGIC.to_vec();
        empty.extend(VERSION.to_le_bytes());
        empty.extend(1u32.to_le_bytes());
        empty.extend([6]);
        empty.extend(b"vocals");
        empty.extend(0u32.to_le_bytes());
        let err = Model::read(&empty[..]).err().expect("no tensors");
        assert!(err.to_string().contains("lacks"), "{err}");
    }
}
