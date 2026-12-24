//! `Separate stems` (0.0.38), from an audio clip's `More...` in the playlist: the clip's sample split into its vocals,
//! drums, bass and the rest ([`honeydew_audio::stems`]), each kept as a WAV in `My Recordings` (`<name> (Vocals).wav`
//! …) and played from a new Audio channel right after the clip's channel. Each stem's clip is a copy of the clip (its
//! place, length, loop, offset, speed, stretch and warp) on its stem's file, and the clip itself is muted, so the song
//! sounds as it did until a stem is changed. One undo step, as a freeze is (`app/freeze.rs`).
//!
//! Only the part of the sample the clip plays is separated (0.0.39, [`cut`]), a second either side kept: a 5-second
//! clip of a 1-minute file separates in a twelfth of the time, and the stems' clips start their files at that part. A
//! clip that repeats its loop, plays reversed or warped, or is cut short by the slot's Length separates the whole
//! sample, as before.
//!
//! The model comes with the app: SCNet's, converted into `assets/models/stems-scnet.hdst` (about 20 MB) by
//! `.github/workflows/stems-model.yml` and built in ([`MODEL`]; a build without the file has no `Separate stems`). The
//! separation runs on a worker behind the busy screen, with its bar and its ✕, which drops it. Not on the web, which
//! has no worker threads for it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use eframe::egui;
use honeydew_audio::sample::SampleData;
use honeydew_audio::stems::{self, Model};
use honeydew_audio::wav_writer::float32_wav;

use super::HoneydewApp;
use super::file_drop::Importing;
use crate::sample_cache::SampleKey;
use crate::song::{Clip, LaneKind, PPQ, SamplerSlot, Song};
use crate::ui::clips::{ClipRef, find};
use crate::ui::views::{Nav, Overlay};

/// The stem model, built in when `assets/models/stems-scnet.hdst` is there (`build.rs`).
#[cfg(stem_model)]
static MODEL: &[u8] = include_bytes!("../../assets/models/stems-scnet.hdst");
#[cfg(not(stem_model))]
static MODEL: &[u8] = &[];

/// The busy screen's title.
pub(super) const SEPARATING: &str = "Separating stems...";
/// The failure message's tag.
const FAILED_TAG: &str = "stems_failed";
/// The longest sample separated, in seconds: the stems are held in memory, four times the sample.
const LONGEST_SECS: usize = 6 * 60;

/// What the worker is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Loading,
    /// (steps done, of steps).
    Separating(usize, usize),
}

/// The worker's end: the stems' names (the model's) and audio, or why it failed (empty when cancelled).
type Outcome = Result<(Vec<String>, Vec<SampleData>), String>;

/// The part of a clip's sample that is separated ([`cut`]): its frames `from..to` in the sample as loaded, and the clip
/// on the part's stems: the offset (beats) its content starts at and the part's source length (beats).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cut {
    from: usize,
    to: usize,
    offset_beats: f64,
    source_beats: f64,
}

/// The audio kept either side of what a clip plays, in seconds: a stem's onset and its decay are not cut off.
const PAD_SECS: f64 = 1.0;

/// The part of `slot`'s sample that `clip` plays, `None` to separate the whole: the clip repeats its loop, plays the
/// sample reversed or warped, or is cut by the slot's Length, or the part is most of the sample anyway. `raw` is the
/// sample as loaded (frames, rate), which is separated; `rendered` it with the slot's stretch and pitch, which the clip
/// plays at the slot's Speed (its offset is in those beats at `bpm`, after the slot's Sample Start).
fn cut(
    clip: &Clip,
    slot: &SamplerSlot,
    raw: (usize, u32),
    rendered: (usize, u32),
    bpm: f64,
) -> Option<Cut> {
    use honeydew_audio::drums::{LENGTH, SAMPLE_START, SPEED, sample_start_seconds};
    let file = &slot.file;
    if file.reverse || !file.warp.is_empty() || slot.params[LENGTH] > 0.0 {
        return None;
    }
    let (lp, visible) = (clip.loop_len_beats, clip.visible_ticks() / f64::from(PPQ));
    if !(lp > 0.0 && visible > 0.0 && bpm > 0.0 && raw.1 > 0 && rendered.1 > 0) {
        return None;
    }
    let offset = clip.offset_beats.rem_euclid(lp);
    // The content repeats: it plays the loop from its start again.
    if offset + visible > lp + 1e-9 {
        return None;
    }
    // Seconds of the rendered sample a beat of the clip plays.
    let spb = 60.0 * honeydew_audio::sample_edit::speed_ratio(slot.params[SPEED]) / bpm;
    let rendered_secs = rendered.0 as f64 / f64::from(rendered.1);
    let raw_secs = raw.0 as f64 / f64::from(raw.1);
    if !(spb.is_finite() && spb > 0.0 && rendered_secs > 0.0 && raw_secs > 0.0) {
        return None;
    }
    let plays = sample_start_seconds(slot.params[SAMPLE_START]) + offset * spb;
    if !(0.0..rendered_secs).contains(&plays) {
        return None;
    }
    let ends = (plays + visible * spb).min(rendered_secs);
    let (begin, end) = (
        (plays - PAD_SECS).max(0.0),
        (ends + PAD_SECS).min(rendered_secs),
    );
    if end - begin > 0.9 * rendered_secs {
        return None;
    }
    // Raw frames a rendered second holds.
    let q = raw_secs / rendered_secs * f64::from(raw.1);
    let (from, to) = (
        (begin * q).floor() as usize,
        ((end * q).ceil() as usize).min(raw.0),
    );
    if from >= to {
        return None;
    }
    Some(Cut {
        from,
        to,
        offset_beats: (plays - from as f64 / q).max(0.0) / spb,
        source_beats: (to - from) as f64 / q / spb,
    })
}

/// Frames `from..to` of `sample`.
fn part(sample: &SampleData, from: usize, to: usize) -> SampleData {
    let to = to.min(sample.left.len());
    let from = from.min(to);
    SampleData {
        sample_rate: sample.sample_rate,
        left: Arc::from(&sample.left[from..to]),
        right: (sample.right.as_ref()).map(|r| Arc::from(&r[from.min(r.len())..to.min(r.len())])),
        meta: Default::default(),
    }
}

/// A separation under way.
pub(super) struct Separating {
    /// The clip's channel's id and the clip, by its place when it was picked.
    channel_id: i32,
    clip: ClipRef,
    /// The part of the sample separated, `None` for the whole.
    cut: Option<Cut>,
    /// The sample's name, which the stems' files are named after.
    name: String,
    phase: Arc<Mutex<Phase>>,
    cancel: Arc<AtomicBool>,
    /// The stems' names (the model's) and audio, or why it failed (empty when cancelled).
    done: Receiver<Outcome>,
}

/// Where the stems' files go once placed: the separated clip, the source channel's id and the files, in stem order.
pub(super) struct StemsFrom {
    channel_id: i32,
    clip: ClipRef,
    cut: Option<Cut>,
    files: Vec<(String, PathBuf)>,
}

impl HoneydewApp {
    /// Before the screens, each frame: a `Separate stems` pick starts, and a separation under way shows its progress;
    /// once done its files are written and placed (`app/file_drop.rs`, [`stems_placed`]).
    pub(super) fn stems(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.main_screen.clips.stems.take()
            && self.separating.is_none()
            && self.importing.is_none()
        {
            self.separate(r);
        }
        let Some(job) = &self.separating else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        crate::ui::views::busy_abortable(ctx);
        if crate::ui::views::take_busy_aborted(ctx) {
            job.cancel.store(true, Relaxed);
            self.separating = None;
            self.close_stems_screen();
            return;
        }
        let phase = *job.phase.lock().unwrap_or_else(|e| e.into_inner());
        let progress = match phase {
            Phase::Loading => Some(0.0),
            Phase::Separating(done, total) => Some(done as f32 / total.max(1) as f32),
        };
        crate::ui::views::busy_progress(ctx, progress);
        let result = match job.done.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(String::new()),
            Ok(result) => result,
        };
        let job = self.separating.take().expect("separating");
        let (names, audio) = match result {
            Ok(done) => done,
            Err(why) => {
                self.close_stems_screen();
                if !why.is_empty() {
                    self.stems_failed(why);
                }
                return;
            }
        };
        let mut files = Vec::new();
        for (name, sample) in names.iter().zip(&audio) {
            let channels: Vec<&[f32]> = (std::iter::once(&sample.left).chain(&sample.right))
                .map(|c| &c[..])
                .collect();
            let label = stem_label(name);
            let bytes = float32_wav(sample.sample_rate, &channels);
            match self.files.keep_stem(&job.name, &label, bytes) {
                Some(path) => files.push((label, path)),
                None => break,
            }
        }
        drop(audio);
        let at = (self.song.channels.iter()).position(|c| c.id == job.channel_id);
        match at.filter(|_| files.len() == names.len()) {
            Some(at) => {
                let paths = files.iter().map(|(_, p)| p.clone()).collect();
                let from = StemsFrom {
                    channel_id: job.channel_id,
                    clip: job.clip,
                    cut: job.cut,
                    files,
                };
                // The busy screen stays up until the files have decoded and are placed.
                let r = ClipRef {
                    channel: at,
                    ..job.clip
                };
                let tick = find(&self.song, r).map_or(0, |c| c.start_tick);
                let after = Box::new(move |song: &mut Song| stems_placed(song, &from));
                self.importing = Some(Importing::rendered(
                    self,
                    paths,
                    (at + 1, tick),
                    after,
                    SEPARATING,
                ));
            }
            None => {
                self.close_stems_screen();
                self.stems_failed("The stems could not be saved.".into());
            }
        }
    }

    /// Starts separating clip `r`'s sample on a worker.
    fn separate(&mut self, r: ClipRef) {
        let Some(clip) = find(&self.song, r) else {
            return;
        };
        let slot = clip.file.sample.as_deref();
        let sample = (slot.and_then(SampleKey::of_slot)).and_then(|k| self.audio.samples.get(&k));
        let (Some(slot), Some(sample)) = (slot, sample) else {
            return self.stems_failed("The sample is not loaded.".into());
        };
        let rendered = self.audio.samples.slot(slot);
        let cut = rendered.and_then(|rendered| {
            cut(
                clip,
                slot,
                (sample.frames(), sample.sample_rate),
                (rendered.frames(), rendered.sample_rate),
                self.song.tempo_bpm,
            )
        });
        let frames = cut.map_or(sample.frames(), |c| c.to - c.from);
        if frames > LONGEST_SECS * sample.sample_rate as usize {
            return self.stems_failed(format!(
                "The clip plays too much of its sample: stems are separated from {} minutes at most.",
                LONGEST_SECS / 60
            ));
        }
        let name = match slot.name.trim() {
            "" => "Sample".to_owned(),
            name => name.to_owned(),
        };
        let channel_id = self.song.channels[r.channel].id;
        let phase = Arc::new(Mutex::new(Phase::Loading));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, done) = mpsc::channel();
        let (worker_phase, worker_cancel) = (phase.clone(), cancel.clone());
        std::thread::spawn(move || {
            let part = cut.map(|c| part(&sample, c.from, c.to));
            let _ = tx.send(run(
                part.as_ref().unwrap_or(&*sample),
                &worker_phase,
                &worker_cancel,
            ));
        });
        self.stop_edit_sounds();
        self.navigate(Nav::Open(Overlay::Busy {
            title: SEPARATING.into(),
        }));
        self.separating = Some(Separating {
            channel_id,
            clip: r,
            cut,
            name,
            phase,
            cancel,
            done,
        });
    }

    fn stems_failed(&mut self, why: String) {
        self.navigate(Nav::Open(Overlay::Message {
            tag: FAILED_TAG,
            lines: vec!["The stems could not be separated.".into(), why],
            confirm: None,
            extra: None,
        }));
    }

    pub(super) fn close_stems_screen(&mut self) {
        let screen = |o: &Overlay| matches!(o, Overlay::Busy { title } if title == SEPARATING);
        self.nav.overlays.retain(|o| !screen(o));
    }
}

/// The worker: the built-in model read, and `sample` separated by it, `phase` told as it goes. `Err` with why it failed,
/// empty once `cancel` is set.
fn run(sample: &SampleData, phase: &Mutex<Phase>, cancel: &AtomicBool) -> Outcome {
    let tell = |p: Phase| *phase.lock().unwrap_or_else(|e| e.into_inner()) = p;
    tell(Phase::Loading);
    let model = Model::read(MODEL).map_err(|e| format!("The stem model could not be read: {e}"))?;
    let progress = |done: usize, total: usize| tell(Phase::Separating(done, total));
    let stems = stems::separate(&model, sample, &progress, cancel).ok_or_else(String::new)?;
    let mut both: Vec<(String, SampleData)> = model.stems.iter().cloned().zip(stems).collect();
    both.sort_by_key(|(name, _)| stem_rank(name));
    Ok(both.into_iter().unzip())
}

/// Where a stem's channel goes among the others: vocals, drums, bass, then the rest in the model's order.
fn stem_rank(name: &str) -> usize {
    const FIRST: [&str; 3] = ["vocals", "drums", "bass"];
    (FIRST.iter().position(|f| name.eq_ignore_ascii_case(f))).unwrap_or(FIRST.len())
}

/// A stem's name as its file and channel show it: `vocals` → `Vocals`.
fn stem_label(name: &str) -> String {
    let mut chars = name.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Stem".into(),
    }
}

/// The stems' files placed on new Audio channels: each new channel whose clip plays one of `from`'s files takes its
/// stem's name and the separated channel's colour, and its clip becomes a copy of the separated clip on that file (not
/// linked to it); the separated clip is muted. Nothing when the clip is gone.
pub(super) fn stems_placed(song: &mut Song, from: &StemsFrom) {
    let Some(source_at) = song.channels.iter().position(|c| c.id == from.channel_id) else {
        return;
    };
    let r = ClipRef {
        channel: source_at,
        ..from.clip
    };
    let Some(source) = find(song, r).cloned() else {
        return;
    };
    let Some(source_slot) = source.file.sample.as_deref() else {
        return;
    };
    let hue = song.channels[source_at].hue;
    let bar = song.time_sig.bar_beats();
    let plays = |path: &PathBuf, preset: &str| {
        let ours = path.to_string_lossy().replace('\\', "/");
        !preset.is_empty() && ours == preset
    };
    let mut placed = false;
    for (label, path) in &from.files {
        let found = (song.channels.iter_mut().enumerate()).find_map(|(i, c)| {
            let lane = c.lanes.first_mut().filter(|l| l.kind == LaneKind::Audio)?;
            let clip = lane.clips.first_mut()?;
            let slot = clip.file.sample.as_deref()?;
            if !plays(path, &slot.file.preset_path) {
                return None;
            }
            Some((i, clip))
        });
        let Some((at, clip)) = found else {
            continue;
        };
        let new = *clip.file.sample.take().expect("a sample");
        let mut slot = source_slot.clone();
        slot.name = new.name;
        slot.folder = new.folder;
        slot.file.path = new.file.path;
        slot.file.preset_path = new.file.preset_path;
        slot.file.provenance = new.file.provenance;
        let id = clip.id;
        *clip = source.clone();
        clip.id = id;
        clip.muted = false;
        clip.file.link = 0;
        clip.file.shown_on = None;
        // The stem's file starts at the part separated: the clip's content starts in it where it played, and its
        // loop holds the part (the content does not repeat, or it would be the whole).
        if let Some(cut) = from.cut {
            slot.params[honeydew_audio::drums::SAMPLE_START] = 0.5;
            clip.offset_beats = cut.offset_beats;
            clip.file.source_len_beats = cut.source_beats;
            clip.fit_loop(bar);
        }
        clip.file.sample = Some(Box::new(slot));
        let channel = &mut song.channels[at];
        channel.name.clone_from(label);
        channel.hue = hue;
        placed = true;
    }
    if placed && let Some(clip) = crate::ui::clips::find_mut(song, r) {
        clip.muted = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stems_label_is_capitalised() {
        assert_eq!(stem_label("vocals"), "Vocals");
        assert_eq!(stem_label(" bass "), "Bass");
        assert_eq!(stem_label(""), "Stem");
    }

    #[test]
    fn stems_go_vocals_drums_bass_then_the_rest() {
        let mut names = vec!["drums", "bass", "other", "Vocals", "piano"];
        names.sort_by_key(|n| stem_rank(n));
        assert_eq!(names, ["Vocals", "drums", "bass", "other", "piano"]);
    }

    #[test]
    fn only_the_part_a_clip_plays_is_separated_a_second_either_side() {
        use crate::song::ChannelKind;
        let mut song = Song::default();
        let ch = song.insert_channel(1, ChannelKind::AudioClip).unwrap();
        let clip = song.channels[ch].lanes[0].add_clip(0, 128.0);
        // 10 s into a 60 s sample at 120 BPM (a beat is half a second), 5 s of it.
        (
            clip.offset_beats,
            clip.visible_len_beats,
            clip.loop_len_beats,
        ) = (20.0, 10.0, 128.0);
        let clip = clip.clone();
        let mut slot = SamplerSlot::default();
        let at = |secs: f64| (secs * 48_000.0) as usize;
        let c = cut(&clip, &slot, (at(60.0), 48_000), (at(60.0), 48_000), 120.0).unwrap();
        assert_eq!((c.from, c.to), (at(9.0), at(16.0)));
        assert!((c.offset_beats - 2.0).abs() < 1e-6, "{c:?}");
        assert!((c.source_beats - 14.0).abs() < 1e-6, "{c:?}");
        // A sample loaded at 24 kHz and rendered at 48 kHz: the same seconds, in its own frames.
        let half = cut(&clip, &slot, (at(30.0), 24_000), (at(60.0), 48_000), 120.0).unwrap();
        assert_eq!((half.from, half.to), (at(4.5), at(8.0)));
        // A clip near the sample's start keeps what there is before it.
        let mut early = clip.clone();
        early.offset_beats = 1.0;
        let e = cut(&early, &slot, (at(60.0), 48_000), (at(60.0), 48_000), 120.0).unwrap();
        assert_eq!(e.from, 0);
        assert!((e.offset_beats - 1.0).abs() < 1e-6, "{e:?}");
        // The whole sample: the content repeats, it plays reversed, or it plays most of the sample.
        let mut repeats = clip.clone();
        repeats.loop_len_beats = 24.0;
        assert_eq!(
            cut(
                &repeats,
                &slot,
                (at(60.0), 48_000),
                (at(60.0), 48_000),
                120.0
            ),
            None
        );
        let mut most = clip.clone();
        (most.offset_beats, most.visible_len_beats) = (0.0, 116.0);
        assert_eq!(
            cut(&most, &slot, (at(60.0), 48_000), (at(60.0), 48_000), 120.0),
            None
        );
        slot.file.reverse = true;
        assert_eq!(
            cut(&clip, &slot, (at(60.0), 48_000), (at(60.0), 48_000), 120.0),
            None
        );
    }

    #[test]
    fn a_part_is_its_frames() {
        let sample = SampleData {
            sample_rate: 8,
            left: Arc::from(&[0.0, 1.0, 2.0, 3.0][..]),
            right: Some(Arc::from(&[4.0, 5.0, 6.0, 7.0][..])),
            meta: Default::default(),
        };
        let p = part(&sample, 1, 3);
        assert_eq!(
            (&p.left[..], p.right.as_deref()),
            (&[1.0, 2.0][..], Some(&[5.0, 6.0][..]))
        );
    }

    #[test]
    fn each_stem_copies_the_clip_on_its_file_and_the_clip_is_muted() {
        use crate::song::{ChannelKind, SamplerSlot};
        let mut song = Song::default();
        let src = song.insert_channel(1, ChannelKind::AudioClip).unwrap();
        let mut slot = SamplerSlot {
            name: "Song".into(),
            ..SamplerSlot::default()
        };
        slot.file.preset_path = "/u/Song.wav".into();
        slot.file.reverse = true;
        let lane = &mut song.channels[src].lanes[0];
        let clip = lane.add_clip(384, 8.0);
        (clip.visible_len_beats, clip.offset_beats, clip.file.link) = (6.0, 1.5, 7);
        clip.file.sample = Some(Box::new(slot));
        let r = ClipRef {
            channel: src,
            lane: 0,
            id: clip.id,
        };
        // The stem's file as a drop places it: a new channel, its clip at the start, the file's own slot.
        let new = song.insert_channel(2, ChannelKind::AudioClip).unwrap();
        let lane = &mut song.channels[new].lanes[0];
        // Its id is the lane's second.
        lane.add_clip(0, 4.0);
        lane.add_clip(0, 4.0);
        lane.clips.remove(0);
        let mut placed = SamplerSlot {
            name: "Song (Vocals)".into(),
            ..SamplerSlot::default()
        };
        placed.file.preset_path = "/u/My Recordings/Song (Vocals).wav".into();
        lane.clips[0].file.sample = Some(Box::new(placed));
        let from = StemsFrom {
            channel_id: song.channels[src].id,
            clip: r,
            cut: None,
            files: vec![(
                "Vocals".into(),
                PathBuf::from("/u/My Recordings/Song (Vocals).wav"),
            )],
        };
        stems_placed(&mut song, &from);
        assert!(find(&song, r).unwrap().muted);
        let ch = &song.channels[new];
        assert_eq!(ch.name, "Vocals");
        let stem = &ch.lanes[0].clips[0];
        assert_eq!(stem.id, 2, "the id its lane gave it");
        assert_eq!(
            (
                stem.start_tick,
                stem.visible_len_beats,
                stem.offset_beats,
                stem.loop_len_beats
            ),
            (384, 6.0, 1.5, 8.0)
        );
        assert!(!stem.muted);
        assert_eq!(stem.file.link, 0, "not linked to the clip");
        let slot = stem.file.sample.as_deref().unwrap();
        assert_eq!(slot.name, "Song (Vocals)");
        assert_eq!(slot.file.preset_path, "/u/My Recordings/Song (Vocals).wav");
        assert!(slot.file.reverse, "the clip's own settings");
    }
}
