//! `analyze_audio` (0.0.31): what the assistant cannot hear, measured. The song (or a part of it, one channel alone or
//! the mix), one note or pad hit of a channel, or a sample file is rendered offline (as an export renders it, in
//! float) and read back as numbers and, if asked, a spectrogram picture:
//! - loudness per bar (EBU R128 / ITU-R BS.1770 K-weighted LUFS, ungated a bar; the whole gated), RMS and peak;
//! - the low end: 30–80 Hz against 80–200 Hz;
//! - the tone: the spectrum's tilt, and the 200–500 Hz and 2–5 kHz bands against the whole;
//! - the gaps between hits: how loud what rings on between two onsets is, against the hits (echo, reverb, long tails);
//! - stereo correlation and width per section;
//! - onsets per bar;
//! - the spectrogram as a grid of dB values and/or a PNG picture.
//!
//! It changes nothing: the song is only copied for the render. The render goes a slice each frame (0.0.32,
//! [`Analysis`]), so the app draws on meanwhile; the answer comes once it is over.

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use super::super::super::HoneydewApp;
use super::{Answer, channel_index, parse};
use crate::render::{RangeRender, RenderError};
use crate::song::{DrumGrid, Event, Lane, LaneKind, PPQ, Song};
use crate::ui::views::sample_picker::sample_files;

/// The longest part of the song one call analyzes, in bars, and the longest sound, in seconds.
const MAX_BARS: f64 = 64.0;
const MAX_SECS: f64 = 120.0;
/// The render's rate.
const RATE: u32 = 44_100;
/// The spectrum's window and hop, in frames.
const N: usize = 2048;
const HOP: usize = 512;
/// The picture's frequency bands (20 Hz to 20 kHz, log spaced); the number grid sums each [`GROUP`] of them.
const BANDS: usize = 144;
const GROUP: usize = 6;
/// The number grid's most columns, and the picture's most.
const GRID_COLUMNS: usize = 32;
const PICTURE_W: usize = 512;
/// The floor every level is clamped to (dB).
const FLOOR: f64 = -90.0;
/// A full-scale sine reads 0 dB (AES): mean squares are raised by 3.01 dB.
const SINE: f64 = 3.0103;
/// The render's time a frame, and a call while no frame runs ([`HoneydewApp::analysis_step`]).
const FRAME_BUDGET: Duration = Duration::from_millis(8);
const BACKGROUND_BUDGET: Duration = Duration::from_millis(60);
/// The frames rendered between two looks at the clock.
const SLICE: usize = 2048;

/// What a render becomes once it is over: a note's sound in seconds, or bars of the song (the start, the bars, the
/// song's sections in it — name, start and end bars — and what it is).
enum Then {
    Seconds(String),
    Bars {
        start: f64,
        bars: f64,
        sections: Vec<(String, f64, f64)>,
        what: String,
    },
}

/// An `analyze_audio` render under way (0.0.32): its render, what it becomes, the readout asked for (numbers,
/// picture), who waits for the answer and the call's activity id.
pub(in crate::app) struct Analysis {
    render: Box<RangeRender>,
    then: Then,
    format: (bool, bool),
    reply: Sender<Value>,
    activity: u64,
}

impl Then {
    /// The rendered left and right samples as what they are.
    fn sound(self, [l, r]: [Vec<f32>; 2]) -> Sound {
        match self {
            Self::Seconds(what) => Sound::seconds(l, r, RATE, what),
            Self::Bars {
                start,
                bars,
                sections,
                what,
            } => Sound::bars(l, r, (start, bars), &sections, what),
        }
    }
}

/// How a call starts: answered at once (a sample), or a render to go ([`Then`]).
enum Begun {
    Now(Sound),
    Later(Box<RangeRender>, Then),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AnalyzeArgs {
    channel_id: Option<i32>,
    start_bar: Option<f64>,
    bars: Option<f64>,
    sample: Option<String>,
    note: Option<u8>,
    pad: Option<u8>,
    note_beats: Option<f64>,
    format: Option<String>,
}

/// What is measured: its left and right samples at `rate`, what it is, the units the per-unit lists split it into
/// (`unit` names them; each one's label, a zero-based bar or a second, and its frames) and the sections the stereo
/// readout covers (name, start and end labels, frames).
struct Sound {
    l: Vec<f32>,
    r: Vec<f32>,
    rate: u32,
    what: String,
    unit: &'static str,
    units: Vec<(f64, usize, usize)>,
    sections: Vec<(String, f64, f64, usize, usize)>,
}

impl Sound {
    /// Bars `start` … + `bars` of the song: a unit a bar; a section each of the song's (`sections`: name, start and
    /// end bars) in it, else one each 4 bars.
    fn bars(
        l: Vec<f32>,
        r: Vec<f32>,
        (start, bars): (f64, f64),
        song_sections: &[(String, f64, f64)],
        what: String,
    ) -> Self {
        let len = l.len();
        let per_bar = len as f64 / bars;
        let frame = |bar: f64| ((bar - start) * per_bar).round().clamp(0.0, len as f64) as usize;
        let units = (0..bars.ceil() as usize)
            .map(|i| {
                let bar = start + i as f64;
                (bar, frame(bar), frame((bar + 1.0).min(start + bars)))
            })
            .collect();
        let end = start + bars;
        let mut sections: Vec<(String, f64, f64, usize, usize)> = (song_sections.iter())
            .map(|(name, a, b)| {
                let (a, b) = (a.max(start), b.min(end));
                (name.clone(), a, b, frame(a), frame(b))
            })
            .collect();
        if sections.is_empty() {
            let mut bar = start;
            while bar < end {
                let next = (bar + 4.0).min(end);
                sections.push((
                    format!("bars {bar}–{next}"),
                    bar,
                    next,
                    frame(bar),
                    frame(next),
                ));
                bar = next;
            }
        }
        Self {
            l,
            r,
            rate: RATE,
            what,
            unit: "bar",
            units,
            sections,
        }
    }

    /// A sound split into seconds (a sample, a note): units of at least a quarter second, at most 64 of them, one
    /// section.
    fn seconds(l: Vec<f32>, r: Vec<f32>, rate: u32, what: String) -> Self {
        let len = l.len();
        let secs = len as f64 / f64::from(rate);
        let unit = (secs / 64.0).max(0.25);
        let step = ((unit * f64::from(rate)) as usize).max(1);
        let units = (0..len.div_ceil(step))
            .map(|i| (i as f64 * unit, i * step, ((i + 1) * step).min(len)))
            .collect();
        let sections = vec![("all".to_owned(), 0.0, secs, 0, len)];
        Self {
            l,
            r,
            rate,
            what,
            unit: "second",
            units,
            sections,
        }
    }
}

impl HoneydewApp {
    /// An `analyze_audio` call ([module docs](self)) that `reply` waits for: answered at once if it needs no render or
    /// fails, else started, a slice rendered each frame ([`Self::analysis_step`]). One at a time.
    pub(super) fn analysis_start(&mut self, value: &Value, reply: Sender<Value>) {
        let none = serde_json::json!({});
        let args = value.get("args").unwrap_or(&none);
        let activity = self.control_state.activity.start("analyze_audio", args);
        if self.control_state.analysis.is_some() {
            let busy =
                "another analyze_audio is still rendering: wait for its answer, then call again";
            self.analysis_answer(activity, &reply, Err(busy.into()));
            return;
        }
        match self.control_analyze(args) {
            Err(e) => self.analysis_answer(activity, &reply, Err(e)),
            Ok((format, Begun::Now(sound))) => {
                let answer = measure(&sound, format);
                self.analysis_answer(activity, &reply, answer);
            }
            Ok((format, Begun::Later(render, then))) => {
                self.control_state.analysis = Some(Analysis {
                    render,
                    then,
                    format,
                    reply,
                    activity,
                });
                self.analysis_step(false);
            }
        }
    }

    /// The render under way goes on for a frame's time (longer with no frame: `background`); once it is over, it is
    /// measured and answered. While it renders the frames keep coming.
    pub(super) fn analysis_step(&mut self, background: bool) {
        let Some(job) = self.control_state.analysis.as_mut() else {
            return;
        };
        let until = Instant::now()
            + if background {
                BACKGROUND_BUDGET
            } else {
                FRAME_BUDGET
            };
        let over = loop {
            if job.render.step(SLICE) {
                break true;
            }
            if Instant::now() >= until {
                break false;
            }
        };
        if !over {
            if let Some(bridge) = self.control.as_ref() {
                bridge.ctx.request_repaint();
            }
            return;
        }
        let Some(job) = self.control_state.analysis.take() else {
            return;
        };
        let sound = job.then.sound(job.render.finish());
        let answer = measure(&sound, job.format);
        self.analysis_answer(job.activity, &job.reply, answer);
    }

    /// Call `activity` ends with `answer`, sent to `reply` and logged.
    fn analysis_answer(&mut self, activity: u64, reply: &Sender<Value>, answer: Answer) {
        let outcome = match &answer {
            Ok(_) => Ok(String::new()),
            Err(e) => Err(e.clone()),
        };
        let user = self.files.disk_user_dir().map(std::path::Path::to_path_buf);
        (self.control_state.activity).end(activity, outcome, user.as_deref());
        let _ = reply.send(match answer {
            Ok(result) => serde_json::json!({"result": result}),
            Err(error) => serde_json::json!({"error": error}),
        });
    }

    /// `analyze_audio` in one go, rendered at once.
    pub(super) fn control_analyze_now(&mut self, args: &Value) -> Answer {
        let (format, begun) = self.control_analyze(args)?;
        let sound = match begun {
            Begun::Now(sound) => sound,
            Begun::Later(render, then) => then.sound(render.finish()),
        };
        measure(&sound, format)
    }

    /// `analyze_audio`'s arguments read: the readout asked for (numbers, picture) and how it starts.
    fn control_analyze(&mut self, args: &Value) -> Result<((bool, bool), Begun), String> {
        let a: AnalyzeArgs = parse(args)?;
        let (numbers, picture) = match a.format.as_deref().unwrap_or("both") {
            "both" => (true, true),
            "numbers" => (true, false),
            "image" => (false, true),
            other => {
                return Err(format!(
                    "format must be numbers, image or both, not {other:?}"
                ));
            }
        };
        let begun = match (&a.sample, a.note.is_some() || a.pad.is_some()) {
            (Some(_), true) => {
                return Err("give sample, or note/pad with channel_id, not both".into());
            }
            (Some(name), false) => Begun::Now(self.analyze_sample(name)?),
            (None, true) => self.analyze_note(&a)?,
            (None, false) => self.analyze_song(&a)?,
        };
        Ok(((numbers, picture), begun))
    }

    /// The sample `wanted` (a path or name from `list_samples`), decoded at its own rate, its first [`MAX_SECS`].
    fn analyze_sample(&mut self, wanted: &str) -> Result<Sound, String> {
        let known = sample_files(&mut self.files, 20_000);
        let path: PathBuf =
            super::reach::pick(&known, wanted, "sample", "list_samples")?.to_owned();
        let unreadable = || format!("the sample {wanted:?} cannot be read");
        let content = self.files.shorthand(&path).ok_or_else(unreadable)?;
        let bytes = crate::sample_cache::reader(&self.files)(&content).ok_or_else(unreadable)?;
        let data = honeydew_audio::sample::decode(&bytes).map_err(|_| unreadable())?;
        let rate = data.sample_rate.max(1);
        let most = (MAX_SECS * f64::from(rate)) as usize;
        let l: Vec<f32> = data.left.iter().take(most).copied().collect();
        let r: Vec<f32> = match &data.right {
            Some(right) => right.iter().take(most).copied().collect(),
            None => l.clone(),
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        Ok(Sound::seconds(l, r, rate, format!("the sample {name}")))
    }

    /// One note (`note`, a MIDI key) of a channel's instrument, or one hit of a Drums channel's pad (`pad`), held
    /// `note_beats` (2 by default) and then 4 beats of its release and effects, the channel alone with its rack.
    fn analyze_note(&mut self, a: &AnalyzeArgs) -> Result<Begun, String> {
        let id = a.channel_id.ok_or("note and pad need channel_id")?;
        let index = channel_index(&self.song, id)?;
        if index == 0 {
            return Err("the master plays no notes: pick a synth or Drums channel".into());
        }
        let beats = a.note_beats.unwrap_or(2.0);
        if !(beats.is_finite() && (0.05..=16.0).contains(&beats)) {
            return Err("note_beats must be 0.05–16".into());
        }
        let mut song = self.song.clone();
        let ch = &mut song.channels[index];
        let (kind, event, what) = match (a.pad, a.note) {
            (Some(_), Some(_)) => return Err("give note or pad, not both".into()),
            (Some(pad), None) => {
                let pads = ch.drum_kit.as_ref().map_or(0, |k| k.slots.len());
                if usize::from(pad) >= pads {
                    return Err(format!(
                        "channel {id} has no drum pad {pad}: see get_drum_pads"
                    ));
                }
                let hit = Event::Drum {
                    pos: 0,
                    len_beats: beats,
                    pad,
                    velocity: Event::DEFAULT_VELOCITY,
                    pan: Event::DEFAULT_PAN,
                    value: Event::DEFAULT_PITCH,
                    repeat: 0,
                };
                (
                    LaneKind::Drums,
                    hit,
                    format!("a hit of pad {pad} on channel {id}"),
                )
            }
            (None, Some(key)) => {
                if ch.drum_kit.is_some() {
                    return Err("a Drums channel plays pads: give pad instead of note".into());
                }
                if key > 127 {
                    return Err("note must be a MIDI key, 0–127 (60 is middle C)".into());
                }
                let note = Event::Note {
                    pos: 0,
                    len_beats: beats,
                    key,
                    velocity: Event::DEFAULT_VELOCITY,
                    pan: Event::DEFAULT_PAN,
                    slide: false,
                };
                (LaneKind::Notes, note, format!("note {key} on channel {id}"))
            }
            (None, None) => return Err("give note or pad".into()),
        };
        for lane in &mut ch.lanes {
            if matches!(
                lane.kind,
                LaneKind::Notes | LaneKind::Drums | LaneKind::Audio
            ) {
                lane.clips.clear();
            }
        }
        let at = match ch.lanes.iter().position(|l| l.kind == kind) {
            Some(at) => at,
            None => {
                ch.lanes.push(Lane::new(kind));
                ch.lanes.len() - 1
            }
        };
        // A step lane would end the hit after its step.
        ch.lanes[at].grid = DrumGrid::Notes;
        let total = beats + 4.0;
        let clip = ch.lanes[at].add_clip(0, total);
        clip.visible_len_beats = total;
        clip.events.push(event);
        // Heard even while muted in the mixer.
        ch.params.0[2] = 0.0;
        song.play_loop = None;
        let render = self.analysis_render(&song, (0.0, total * f64::from(PPQ)), Some(index))?;
        Ok(Begun::Later(Box::new(render), Then::Seconds(what)))
    }

    /// Bars `start_bar` … + `bars` of the song (the play loop, else the whole song, without them; at most
    /// [`MAX_BARS`]), the mix or one channel alone with what it sends to.
    fn analyze_song(&mut self, a: &AnalyzeArgs) -> Result<Begun, String> {
        let solo = match a.channel_id {
            None => None,
            Some(id) => Some(channel_index(&self.song, id)?).filter(|&i| i != 0),
        };
        let bar_beats = f64::from(self.song.time_sig.bar_beats());
        let bar_ticks = bar_beats * f64::from(PPQ);
        let song_bars = crate::render::song_length_beats(&self.song) / bar_beats;
        let mut cut = false;
        let (start, bars) = match (a.start_bar, a.bars, self.song.play_loop) {
            (Some(s), Some(b), _) => (s, b),
            (Some(s), None, _) => (s, (song_bars - s).clamp(1.0, 8.0)),
            (None, Some(b), _) => (0.0, b),
            (None, None, Some((x, y))) => (f64::from(x) / bar_ticks, f64::from(y - x) / bar_ticks),
            (None, None, None) => {
                cut = song_bars > MAX_BARS;
                (0.0, song_bars.clamp(1.0, MAX_BARS))
            }
        };
        if !(start.is_finite() && (0.0..=4095.0).contains(&start)) {
            return Err("start_bar must be 0–4095".into());
        }
        if !(bars.is_finite() && bars > 0.0 && bars <= MAX_BARS) {
            return Err(format!(
                "bars must be over 0 and at most {MAX_BARS}: analyze a long song in parts"
            ));
        }
        let range = (start * bar_ticks, (start + bars) * bar_ticks);
        let song = self.song.clone();
        let render = self.analysis_render(&song, range, solo)?;
        let end = start + bars;
        let sections = (song.sections.iter())
            .map(|s| {
                (
                    s.name.clone(),
                    f64::from(s.start) / bar_ticks,
                    f64::from(s.end) / bar_ticks,
                )
            })
            .filter(|&(_, a, b)| a < end && b > start)
            .collect();
        let who = match (a.channel_id, solo) {
            (Some(id), Some(_)) => format!("channel {id} alone"),
            _ => "the mix".to_owned(),
        };
        let mut what = format!("{who}, bars {start}–{end} (zero-based, end exclusive)");
        if cut {
            what.push_str(&format!(
                "; the song is longer: only its first {MAX_BARS} bars"
            ));
        }
        let then = Then::Bars {
            start,
            bars,
            sections,
            what,
        };
        Ok(Begun::Later(Box::new(render), then))
    }

    /// `song`'s render from tick `range.0` to `range.1` at [`RATE`], `solo` alone, its samples loaded first.
    fn analysis_render(
        &mut self,
        song: &Song,
        range: (f64, f64),
        solo: Option<usize>,
    ) -> Result<RangeRender, String> {
        // What the live song plays stays loaded: the copy may play less (a note alone).
        let read = crate::sample_cache::reader(&self.files);
        self.audio.samples.load_keeping(song, &self.song, &read);
        let samples = &self.audio.samples;
        RangeRender::new(song, samples, RATE, range, solo, MAX_SECS).map_err(|e| match e {
            RenderError::TooLong => format!("too long to analyze: at most {MAX_SECS} s at a time"),
            e => format!("the render failed: {e:?}"),
        })
    }
}

/// The readout of `sound` (numbers, picture: `format`); too short a sound is an error.
fn measure(sound: &Sound, (numbers, picture): (bool, bool)) -> Answer {
    if sound.l.len() < N {
        return Err("the sound is too short to analyze (under 50 ms)".into());
    }
    Ok(report(sound, numbers, picture))
}

/// One-decimal rounding for the readout.
fn r1(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10.0).round() / 10.0
    } else {
        FLOOR
    }
}

/// A mean square as dB (a full-scale sine 0 dB), at least [`FLOOR`].
fn db(mean_square: f64) -> f64 {
    (10.0 * mean_square.max(1e-12).log10() + SINE).max(FLOOR)
}

/// A second-order filter section (direct form I, f64).
#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn new(b: [f64; 3], a0: f64, a: [f64; 2]) -> Self {
        Self {
            b: b.map(|v| v / a0),
            a: a.map(|v| v / a0),
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }

    fn high_pass(f: f64, q: f64, rate: f64) -> Self {
        let w = std::f64::consts::TAU * f / rate;
        let (cos, alpha) = (w.cos(), w.sin() / (2.0 * q));
        let b = [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0];
        Self::new(b, 1.0 + alpha, [-2.0 * cos, 1.0 - alpha])
    }

    fn low_pass(f: f64, q: f64, rate: f64) -> Self {
        let w = std::f64::consts::TAU * f / rate;
        let (cos, alpha) = (w.cos(), w.sin() / (2.0 * q));
        let b = [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0];
        Self::new(b, 1.0 + alpha, [-2.0 * cos, 1.0 - alpha])
    }

    fn high_shelf(f: f64, q: f64, gain_db: f64, rate: f64) -> Self {
        let a = 10f64.powf(gain_db / 40.0);
        let w = std::f64::consts::TAU * f / rate;
        let (cos, alpha) = (w.cos(), w.sin() / (2.0 * q));
        let s = 2.0 * a.sqrt() * alpha;
        let b = [
            a * ((a + 1.0) + (a - 1.0) * cos + s),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
            a * ((a + 1.0) + (a - 1.0) * cos - s),
        ];
        let a0 = (a + 1.0) - (a - 1.0) * cos + s;
        Self::new(
            b,
            a0,
            [
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - s,
            ],
        )
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

/// A band of the signal (`lo`–`hi` Hz): 4th-order Butterworth high and low passes.
fn band(lo: f64, hi: f64, rate: f64) -> [Biquad; 4] {
    let q = std::f64::consts::FRAC_1_SQRT_2;
    let hi = hi.min(rate * 0.45);
    [
        Biquad::high_pass(lo, q, rate),
        Biquad::high_pass(lo, q, rate),
        Biquad::low_pass(hi, q, rate),
        Biquad::low_pass(hi, q, rate),
    ]
}

/// In-place radix-2 FFT of `re` + i·`im` (power-of-two length).
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -std::f64::consts::TAU / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (angle * k as f64).sin_cos();
                let (wr, wi) = (c as f32, s as f32);
                let (a, b) = (start + k, start + k + len / 2);
                let (xr, xi) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                re[b] = re[a] - xr;
                im[b] = im[a] - xi;
                re[a] += xr;
                im[a] += xi;
            }
        }
        len <<= 1;
    }
}

/// The spectrum over time: each frame's power in each of [`BANDS`] log bands (mean squares), and its spectral flux
/// (for the onsets). Frame `i` is centred on sample `i·HOP`.
struct Spectrum {
    bands: Vec<[f32; BANDS]>,
    flux: Vec<f32>,
    /// Each band's edges (Hz).
    edges: Vec<f64>,
}

fn spectrum(mono: &[f32], rate: u32) -> Spectrum {
    let rate_f = f64::from(rate);
    let top = (rate_f * 0.49).min(20_000.0);
    let edges: Vec<f64> = (0..=BANDS)
        .map(|k| 20.0 * (top / 20.0).powf(k as f64 / BANDS as f64))
        .collect();
    let bin_hz = rate_f / N as f64;
    // Each band: its bins, or the bin nearest its centre weighted by how much of a bin the band is.
    let picks: Vec<(usize, usize, f32)> = (0..BANDS)
        .map(|k| {
            let (lo, hi) = (edges[k], edges[k + 1]);
            let (a, b) = ((lo / bin_hz).ceil() as usize, (hi / bin_hz).ceil() as usize);
            if b > a {
                (a, b.min(N / 2 + 1), 1.0)
            } else {
                let centre = ((lo * hi).sqrt() / bin_hz).round() as usize;
                (centre, centre + 1, ((hi - lo) / bin_hz) as f32)
            }
        })
        .collect();
    let window: Vec<f32> = (0..N)
        .map(|n| 0.5 - 0.5 * (std::f32::consts::TAU * n as f32 / N as f32).cos())
        .collect();
    let w2: f32 = window.iter().map(|w| w * w).sum();
    // One side, doubled, over N·Σw²: the bins sum to the signal's mean square.
    let scale = 2.0 / (N as f32 * w2);
    let flux_top = (16_000.0f64.min(top) / bin_hz) as usize;
    let frames = mono.len().div_ceil(HOP) + 1;
    let (mut re, mut im) = (vec![0.0f32; N], vec![0.0f32; N]);
    let mut previous = vec![0.0f32; N / 2 + 1];
    let mut bands = Vec::with_capacity(frames);
    let mut flux = Vec::with_capacity(frames);
    for i in 0..frames {
        let first = (i * HOP) as isize - (N / 2) as isize;
        for (n, (r, i)) in re.iter_mut().zip(im.iter_mut()).enumerate() {
            let at = first + n as isize;
            let x = match at >= 0 {
                true => mono.get(at as usize).copied().unwrap_or(0.0),
                false => 0.0,
            };
            *r = x * window[n];
            *i = 0.0;
        }
        fft(&mut re, &mut im);
        let power: Vec<f32> = (0..=N / 2)
            .map(|k| (re[k] * re[k] + im[k] * im[k]) * scale)
            .collect();
        let mut frame = [0.0f32; BANDS];
        for (b, &(a, z, weight)) in picks.iter().enumerate() {
            let sum: f32 = power.get(a..z).map_or(0.0, |p| p.iter().sum());
            frame[b] = sum * weight;
        }
        bands.push(frame);
        let mut f = 0.0;
        let top = flux_top.clamp(1, N / 2);
        for (p, was) in power[1..top].iter().zip(&mut previous[1..top]) {
            let level = (1.0 + 1000.0 * p.sqrt()).ln();
            f += (level - *was).max(0.0);
            *was = level;
        }
        flux.push(f);
    }
    Spectrum { bands, flux, edges }
}

/// The onsets in `flux` (frames [`HOP`] apart): peaks over a local median, 45 ms apart at least; as sample positions.
fn onsets(flux: &[f32], rate: u32) -> Vec<usize> {
    let gap = ((0.045 * f64::from(rate)) / HOP as f64).ceil() as usize;
    let max = flux.iter().copied().fold(0.0f32, f32::max);
    if max <= 0.0 {
        return Vec::new();
    }
    let mut out: Vec<usize> = Vec::new();
    let mut window = Vec::with_capacity(21);
    for i in 1..flux.len().saturating_sub(1) {
        let (a, b) = (i.saturating_sub(10), (i + 11).min(flux.len()));
        window.clear();
        window.extend_from_slice(&flux[a..b]);
        window.sort_by(f32::total_cmp);
        let median = window[window.len() / 2];
        let threshold = median * 1.5 + 0.05 * max;
        let peak = flux[i] > threshold && flux[i] >= flux[i - 1] && flux[i] >= flux[i + 1];
        if peak && out.last().is_none_or(|&last| i - last >= gap) {
            out.push(i);
        }
    }
    out.into_iter().map(|i| i * HOP).collect()
}

/// The slope of `levels` (dB) against log2 of their frequencies (Hz): dB an octave.
fn tilt(levels: &[(f64, f64)]) -> f64 {
    let n = levels.len() as f64;
    if n < 2.0 {
        return 0.0;
    }
    let xs: Vec<f64> = levels.iter().map(|(f, _)| f.log2()).collect();
    let (mx, my) = (
        xs.iter().sum::<f64>() / n,
        levels.iter().map(|l| l.1).sum::<f64>() / n,
    );
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for (x, (_, y)) in xs.iter().zip(levels) {
        sxy += (x - mx) * (y - my);
        sxx += (x - mx) * (x - mx);
    }
    if sxx > 0.0 { sxy / sxx } else { 0.0 }
}

/// The readout of `sound` ([module docs](self)): `numbers` adds the spectrogram's dB grid, `picture` its PNG
/// (`_image`, which the MCP answer hands over as an image).
fn report(sound: &Sound, numbers: bool, picture: bool) -> Value {
    let (l, r, rate) = (&sound.l, &sound.r, sound.rate);
    let rate_f = f64::from(rate);
    let len = l.len().min(r.len());
    let mono: Vec<f32> = (0..len).map(|i| 0.5 * (l[i] + r[i])).collect();

    // Loudness: K-weighted power a frame (left² + right²), its running sum for the gated whole.
    let k_filters = || {
        [
            Biquad::high_shelf(
                1681.974450955533,
                0.7071752369554196,
                3.999843853973347,
                rate_f,
            ),
            Biquad::high_pass(38.13547087602444, 0.5003270373238773, rate_f),
        ]
    };
    let (mut kl, mut kr) = (k_filters(), k_filters());
    let mut k_sum = Vec::with_capacity(len + 1);
    k_sum.push(0.0f64);
    // The bands, on the mono sum.
    let ranges = [
        (30.0, 80.0),
        (80.0, 200.0),
        (200.0, 500.0),
        (2000.0, 5000.0),
    ];
    let mut filters: Vec<[Biquad; 4]> = ranges.iter().map(|&(a, b)| band(a, b, rate_f)).collect();
    let units = &sound.units;
    let mut unit_k = vec![0.0f64; units.len()];
    let mut unit_ms = vec![0.0f64; units.len()];
    let mut unit_peak = vec![0.0f32; units.len()];
    let mut unit_bands = vec![[0.0f64; 4]; units.len()];
    let mut unit_mono = vec![0.0f64; units.len()];
    let mut u = 0;
    for (i, (&lv, &rv)) in l.iter().zip(r.iter()).take(len).enumerate() {
        while u + 1 < units.len() && i >= units[u].2 {
            u += 1;
        }
        let (x, y) = (f64::from(lv), f64::from(rv));
        let zl = kl.iter_mut().fold(x, |v, f| f.run(v));
        let zr = kr.iter_mut().fold(y, |v, f| f.run(v));
        let k = zl * zl + zr * zr;
        k_sum.push(k_sum[i] + k);
        let m = (x + y) / 2.0;
        if let Some(slot) = unit_k.get_mut(u) {
            *slot += k;
            unit_ms[u] += (x * x + y * y) / 2.0;
            unit_peak[u] = unit_peak[u].max(lv.abs()).max(rv.abs());
            unit_mono[u] += m * m;
            for (b, f) in filters.iter_mut().enumerate() {
                let v = f.iter_mut().fold(m, |v, s| s.run(v));
                unit_bands[u][b] += v * v;
            }
        }
    }
    let frames_of = |u: usize| (units[u].2 - units[u].1).max(1) as f64;
    let lufs = |power: f64| (-0.691 + 10.0 * power.max(1e-12).log10()).max(FLOOR);
    // BS.1770 gating: 400 ms blocks a 100 ms step, −70 LUFS absolute, then 10 LU under their mean.
    let block = (0.4 * rate_f) as usize;
    let step = (0.1 * rate_f) as usize;
    let mut blocks = Vec::new();
    let mut at = 0;
    while at + block <= len {
        blocks.push((k_sum[at + block] - k_sum[at]) / block as f64);
        at += step.max(1);
    }
    if blocks.is_empty() {
        blocks.push(k_sum[len] / len.max(1) as f64);
    }
    let loud: Vec<f64> = blocks
        .iter()
        .copied()
        .filter(|&p| lufs(p) > -70.0)
        .collect();
    let integrated = match loud.is_empty() {
        true => FLOOR,
        false => {
            let mean = loud.iter().sum::<f64>() / loud.len() as f64;
            let gate = lufs(mean) - 10.0;
            let kept: Vec<f64> = loud.into_iter().filter(|&p| lufs(p) > gate).collect();
            lufs(kept.iter().sum::<f64>() / kept.len().max(1) as f64)
        }
    };
    let peak = unit_peak.iter().copied().fold(0.0f32, f32::max);
    let peak_db = |p: f32| (20.0 * f64::from(p).max(1e-9).log10()).max(FLOOR);

    // The spectrum and the onsets.
    let spec = spectrum(&mono, rate);
    let hits = onsets(&spec.flux, rate);
    let centre = |b: usize| (spec.edges[b] * spec.edges[b + 1]).sqrt();
    let unit_of = |frame: usize| units.iter().position(|u| frame >= u.1 && frame < u.2);
    let mut unit_onsets = vec![0usize; units.len()];
    for &h in &hits {
        if let Some(u) = unit_of(h) {
            unit_onsets[u] += 1;
        }
    }
    // The gaps: from 60 % of the way to the next onset up to 5 ms before it, against the hit's first 30 ms.
    let power = |a: usize, b: usize| {
        let (a, b) = (a.min(len), b.min(len));
        if b <= a {
            return None;
        }
        let sum: f64 = (a..b)
            .map(|i| (f64::from(l[i]).powi(2) + f64::from(r[i]).powi(2)) / 2.0)
            .sum();
        Some(sum / (b - a) as f64)
    };
    let mut unit_gaps = vec![(0.0f64, 0.0f64, 0usize); units.len()];
    let ms = |v: f64| (v * rate_f / 1000.0) as usize;
    for pair in hits.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b - a < ms(80.0) {
            continue;
        }
        let hit = power(a.saturating_sub(ms(10.0)), a + ms(30.0));
        let tail = power(a + (b - a) * 6 / 10, b.saturating_sub(ms(5.0)));
        if let (Some(hit), Some(tail), Some(u)) = (hit, tail, unit_of(a)) {
            unit_gaps[u].0 += hit;
            unit_gaps[u].1 += tail;
            unit_gaps[u].2 += 1;
        }
    }
    // The bands a unit, from the spectrum's frames in it.
    let frame_unit = |f: usize| unit_of((f * HOP).min(len.saturating_sub(1)));
    let mut unit_spec = vec![[0.0f64; BANDS]; units.len()];
    let mut unit_count = vec![0usize; units.len()];
    let mut whole = [0.0f64; BANDS];
    for (f, frame) in spec.bands.iter().enumerate() {
        for (b, &p) in frame.iter().enumerate() {
            whole[b] += f64::from(p);
        }
        if let Some(u) = frame_unit(f) {
            unit_count[u] += 1;
            for (b, &p) in frame.iter().enumerate() {
                unit_spec[u][b] += f64::from(p);
            }
        }
    }
    let grouped = |levels: &[f64; BANDS], count: usize| -> Vec<(f64, f64)> {
        (0..BANDS / GROUP)
            .map(|g| {
                let sum: f64 = levels[g * GROUP..(g + 1) * GROUP].iter().sum();
                let f = (spec.edges[g * GROUP] * spec.edges[(g + 1) * GROUP]).sqrt();
                (f, db(sum / count.max(1) as f64))
            })
            .collect()
    };
    let tilt_of = |levels: &[(f64, f64)]| {
        let inside: Vec<(f64, f64)> = (levels.iter())
            .copied()
            .filter(|&(f, _)| (50.0..=16_000.0).contains(&f))
            .collect();
        r1(tilt(&inside))
    };
    let whole_levels = grouped(&whole, spec.bands.len());

    let per = |f: &dyn Fn(usize) -> f64| (0..units.len()).map(|u| r1(f(u))).collect::<Vec<f64>>();
    let rel =
        |u: usize, b: usize| db(unit_bands[u][b] / frames_of(u)) - db(unit_mono[u] / frames_of(u));
    let band_total = |b: usize| unit_bands.iter().map(|x| x[b]).sum::<f64>() / len.max(1) as f64;
    let mono_total = unit_mono.iter().sum::<f64>() / len.max(1) as f64;
    let labels: Vec<f64> = units.iter().map(|u| r1(u.0 * 100.0) / 100.0).collect();
    let seconds = len as f64 / rate_f;

    let stereo: Vec<Value> = (sound.sections.iter())
        .map(|(name, a, b, from, to)| {
            let (mut lr, mut ll, mut rr, mut mid, mut side) = (0.0, 0.0, 0.0, 0.0, 0.0);
            let (from, to) = ((*from).min(len), (*to).min(len));
            let (left, right) = (&l[from..to.max(from)], &r[from..to.max(from)]);
            for (&x, &y) in left.iter().zip(right) {
                let (x, y) = (f64::from(x), f64::from(y));
                lr += x * y;
                ll += x * x;
                rr += y * y;
                mid += (x + y).powi(2);
                side += (x - y).powi(2);
            }
            let correlation = match ll * rr > 0.0 {
                true => lr / (ll * rr).sqrt(),
                false => 1.0,
            };
            let width = 10.0 * (side.max(1e-12) / mid.max(1e-12)).log10();
            json!({
                "section": name,
                "from": r1(*a * 100.0) / 100.0,
                "to": r1(*b * 100.0) / 100.0,
                "correlation": (correlation * 100.0).round() / 100.0,
                "side_vs_mid_db": r1(width.max(FLOOR)),
            })
        })
        .collect();

    let mut answer = json!({
        "what": sound.what,
        "seconds": r1(seconds * 100.0) / 100.0,
        "sample_rate": rate,
        "unit": sound.unit,
        "unit_starts": labels,
        "loudness": {
            "integrated_lufs": r1(integrated),
            "peak_dbfs": r1(peak_db(peak)),
            "lufs": per(&|u| lufs(unit_k[u] / frames_of(u))),
            "rms_dbfs": per(&|u| db(unit_ms[u] / frames_of(u))),
            "peak_dbfs_per_unit": per(&|u| peak_db(unit_peak[u])),
        },
        "low_end": {
            "sub_30_80_db": r1(db(band_total(0))),
            "bass_80_200_db": r1(db(band_total(1))),
            "sub_minus_bass_db": r1(db(band_total(0)) - db(band_total(1))),
            "sub_30_80_db_per_unit": per(&|u| db(unit_bands[u][0] / frames_of(u))),
            "bass_80_200_db_per_unit": per(&|u| db(unit_bands[u][1] / frames_of(u))),
        },
        "tone": {
            "tilt_db_per_octave": tilt_of(&whole_levels),
            "tilt_db_per_octave_per_unit": (0..units.len())
                .map(|u| tilt_of(&grouped(&unit_spec[u], unit_count[u])))
                .collect::<Vec<f64>>(),
            "low_mids_200_500_vs_all_db": r1(db(band_total(2)) - db(mono_total)),
            "presence_2k_5k_vs_all_db": r1(db(band_total(3)) - db(mono_total)),
            "low_mids_200_500_vs_all_db_per_unit": per(&|u| rel(u, 2)),
            "presence_2k_5k_vs_all_db_per_unit": per(&|u| rel(u, 3)),
        },
        "gaps": {
            "gap_vs_hit_db_per_unit": per(&|u| match unit_gaps[u].2 {
                0 => FLOOR,
                _ => db(unit_gaps[u].1) - db(unit_gaps[u].0),
            }),
            "gap_dbfs_per_unit": per(&|u| match unit_gaps[u].2 {
                0 => FLOOR,
                n => db(unit_gaps[u].1 / n as f64),
            }),
        },
        "stereo": stereo,
        "onsets": {
            "count": hits.len(),
            "per_second": r1(hits.len() as f64 / seconds.max(1e-3)),
            "per_unit": unit_onsets,
            "first_seconds": hits.iter().take(64).map(|&h| (h as f64 / rate_f * 1000.0).round() / 1000.0)
                .collect::<Vec<f64>>(),
        },
        "how_to_read": "Levels are dB with a full-scale sine at 0 (RMS), floor -90. lufs is K-weighted loudness a \
    unit (ungated), integrated_lufs the whole, gated (EBU R128; streaming targets about -14, loud club masters -9 to -6). \
    low_end: the 30-80 Hz (sub) and 80-200 Hz (bass) band levels; sub_minus_bass near 0 means the sub is as strong as \
    the bass, well under -6 a thin low end. tone: tilt is the slope of the band levels over 50 Hz-16 kHz in dB an octave \
    (pink noise 0; under 0 more lows, around -3 or less dark, above 0 bright); the bands against the whole show mud \
    (200-500 Hz high) and harshness or presence (2-5 kHz). gaps: what rings on in the last 40 % of each gap between two \
    onsets against the hit itself: -30 dB or less is dry and tight, -12 dB or more washy (long reverb, echo, tails). \
    stereo: correlation 1 mono, 0 very wide, under 0 phase trouble (vanishes in mono); side_vs_mid_db how wide. \
    onsets: detected hits/notes a unit. The spectrogram: bands from low to high, a column a unit of time.",
    });
    let grid_columns = match sound.unit == "bar" && units.len() <= GRID_COLUMNS {
        true => units.len(),
        false => GRID_COLUMNS.min(spec.bands.len()),
    };
    let column_frames = |c: usize, columns: usize| -> (usize, usize) {
        let n = spec.bands.len();
        if sound.unit == "bar" && columns == units.len() {
            let (a, b) = (units[c].1 / HOP, units[c].2 / HOP);
            return (a.min(n), b.max(a + 1).min(n));
        }
        let (a, b) = (
            c * n / columns,
            ((c + 1) * n / columns).max(c * n / columns + 1),
        );
        (a.min(n), b.min(n))
    };
    let level_at = |c: usize, columns: usize, from: usize, to: usize| -> f64 {
        let (a, b) = column_frames(c, columns);
        let mut sum = 0.0;
        for frame in &spec.bands[a..b] {
            sum += frame[from..to].iter().map(|&p| f64::from(p)).sum::<f64>();
        }
        db(sum / (b - a).max(1) as f64)
    };
    if numbers {
        let rows: Vec<Value> = (0..BANDS / GROUP)
            .map(|g| {
                let (from, to) = (g * GROUP, (g + 1) * GROUP);
                let levels: Vec<i32> = (0..grid_columns)
                    .map(|c| level_at(c, grid_columns, from, to).round() as i32)
                    .collect();
                let hz = (spec.edges[from] * spec.edges[to]).sqrt();
                json!({"hz": hz.round(), "db": levels})
            })
            .collect();
        let column = match grid_columns == units.len() && sound.unit == "bar" {
            true => "a bar".to_owned(),
            false => format!("{:.3} s", seconds / grid_columns.max(1) as f64),
        };
        answer["spectrogram"] = json!({
            "rows_low_to_high": rows,
            "columns": grid_columns,
            "a_column_is": column,
        });
    }
    if picture {
        let columns = PICTURE_W.min(spec.bands.len()).max(1);
        let boundaries: Vec<usize> = match units.len() <= 64 {
            true => units
                .iter()
                .skip(1)
                .map(|u| u.1 * columns / len.max(1))
                .collect(),
            false => Vec::new(),
        };
        let guides: Vec<usize> = [100.0, 1000.0, 10_000.0]
            .iter()
            .filter_map(|&hz| (0..BANDS).find(|&b| centre(b) >= hz))
            .collect();
        let png = picture_png(
            columns,
            &|c, b| level_at(c, columns, b, b + 1),
            &boundaries,
            &guides,
        );
        if let Some(png) = png {
            answer["image"] = json!({
                "x": format!("time, left to right: {}", sound.what),
                "y": "frequency, log scale: 20 Hz at the bottom to 20 kHz at the top; faint lines at 100 Hz, 1 kHz \
            and 10 kHz",
                "colour": "level, -90 dB black, then purple, red, orange, to 0 dB pale yellow",
                "lines": "faint vertical lines: unit (bar) boundaries",
            });
            answer["_image"] = json!({"mime": "image/png", "data": base64(&png)});
        }
    }
    answer
}

/// The spectrogram's PNG: `columns` wide, two pixels a band ([`BANDS`]) high, low frequencies at the bottom;
/// `level(column, band)` in dB through a magma-like map; faint lines at `boundaries` (columns) and `guides` (bands).
fn picture_png(
    columns: usize,
    level: &dyn Fn(usize, usize) -> f64,
    boundaries: &[usize],
    guides: &[usize],
) -> Option<Vec<u8>> {
    const STOPS: [(f64, [f64; 3]); 5] = [
        (0.0, [0.0, 0.0, 4.0]),
        (0.25, [59.0, 15.0, 112.0]),
        (0.5, [183.0, 55.0, 121.0]),
        (0.75, [251.0, 136.0, 97.0]),
        (1.0, [252.0, 253.0, 191.0]),
    ];
    let colour = |db: f64| -> [f64; 3] {
        let v = ((db - FLOOR) / -FLOOR).clamp(0.0, 1.0);
        let i = STOPS.iter().position(|s| s.0 >= v).unwrap_or(4).max(1);
        let ((a, ca), (b, cb)) = (STOPS[i - 1], STOPS[i]);
        let t = if b > a { (v - a) / (b - a) } else { 0.0 };
        [0, 1, 2].map(|k| ca[k] + (cb[k] - ca[k]) * t)
    };
    let (w, h) = (columns, BANDS * 2);
    let mut pixels = vec![0u8; w * h * 3];
    for c in 0..w {
        let edge = boundaries.contains(&c);
        for b in 0..BANDS {
            let mut rgb = colour(level(c, b));
            let lift = match (edge, guides.contains(&b)) {
                (true, true) => 0.4,
                (true, false) | (false, true) => 0.25,
                _ => 0.0,
            };
            if lift > 0.0 {
                rgb = rgb.map(|v| v + (255.0 - v) * lift);
            }
            for dy in 0..2 {
                let y = h - 1 - (b * 2 + dy);
                let at = (y * w + c) * 3;
                for (k, v) in rgb.iter().enumerate() {
                    pixels[at + k] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    let image = image::RgbImage::from_raw(w as u32, h as u32, pixels)?;
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// `bytes` in standard base64, padded.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        let digits = [18, 12, 6, 0].map(|s| char::from(ABC[(n >> s & 63) as usize]));
        out.push(digits[0]);
        out.push(digits[1]);
        out.push(if chunk.len() > 1 { digits[2] } else { '=' });
        out.push(if chunk.len() > 2 { digits[3] } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_pads_as_the_standard_does() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn a_full_scale_sine_reads_0_db_and_its_band() {
        let rate = 44_100;
        let tone: Vec<f32> = (0..rate)
            .map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / rate as f32).sin())
            .collect();
        let sound = Sound::seconds(tone.clone(), tone, rate as u32, "a sine".into());
        let answer = report(&sound, true, false);
        let rms = answer["loudness"]["rms_dbfs"][1].as_f64().unwrap();
        assert!((rms - 0.0).abs() < 0.2, "{rms}");
        assert_eq!(answer["stereo"][0]["correlation"].as_f64(), Some(1.0));
    }
}
