//! `Separate stems` (0.0.38), from an audio clip's `More...` in the playlist: the clip's sample split into its vocals,
//! drums, bass and the rest ([`honeydew_audio::stems`]), each kept as a WAV in `My Recordings` (`<name> (Vocals).wav`
//! …) and played from a new Audio channel right after the clip's channel. Each stem's clip is a copy of the clip (its
//! place, length, loop, offset, speed, stretch and warp) on its stem's file, and the clip itself is muted, so the song
//! sounds as it did until a stem is changed. One undo step, as a freeze is (`app/freeze.rs`).
//!
//! The model is not part of the app: the first separation asks, then downloads it (about 80 MB) from its own release
//! into the app data folder (`update::download_stems_model`). The download and the separation run on a worker behind
//! the busy screen, with its bar and its ✕, which drops the separation; a download cut short goes on from where it was
//! the next time. Not on the web, which has no worker threads for it.

use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use eframe::egui;
use honeydew_audio::sample::SampleData;
use honeydew_audio::stems::{self, Extension, Model};
use honeydew_audio::wav_writer::float32_wav;

use super::HoneydewApp;
use super::file_drop::Importing;
use crate::sample_cache::SampleKey;
use crate::song::{LaneKind, Song};
use crate::ui::clips::{ClipRef, find};
use crate::ui::views::{Answer, Nav, Overlay};
use crate::update;

/// The busy screen's titles: the model's download, then the separation.
pub(super) const DOWNLOADING: &str = "Downloading the stem model...";
pub(super) const SEPARATING: &str = "Separating stems...";
/// The download question's and the failure message's tags.
const ASK_TAG: &str = "stems_download";
const FAILED_TAG: &str = "stems_failed";
/// The longest sample separated, in seconds: the stems are held in memory, four times the sample.
const LONGEST_SECS: usize = 6 * 60;

/// What the worker is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// The model's download: (bytes, of bytes; 0 while unknown).
    Downloading(u64, u64),
    Loading,
    /// (segments done, of segments).
    Separating(usize, usize),
}

/// The worker's end: the stems' names (the model's) and audio, or why it failed (empty when cancelled).
type Outcome = Result<(Vec<String>, Vec<SampleData>), String>;

/// A separation under way.
pub(super) struct Separating {
    /// The clip's channel's id and the clip, by its place when it was picked.
    channel_id: i32,
    clip: ClipRef,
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
    files: Vec<(String, PathBuf)>,
}

impl HoneydewApp {
    /// Before the screens, each frame: a `Separate stems` pick starts (or first asks to download the model), the
    /// question's answer starts it, and a separation under way shows its progress; once done its files are written and
    /// placed (`app/file_drop.rs`, [`stems_placed`]).
    pub(super) fn stems(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.main_screen.clips.stems.take()
            && self.separating.is_none()
            && self.importing.is_none()
        {
            let have = update::stems_model_path().is_some_and(|p| p.is_file());
            if have {
                self.separate(r);
            } else {
                self.stems_ask = Some(r);
                self.navigate(Nav::Open(Overlay::Message {
                    tag: ASK_TAG,
                    lines: vec![
                        "Separating stems needs the stem model, an 80 MB download.".into(),
                        "It is kept for next time.".into(),
                    ],
                    confirm: Some(("Download".into(), "Cancel".into())),
                    extra: None,
                }));
            }
        }
        if self.nav.answer().is_some_and(|(tag, _)| tag == ASK_TAG) {
            let r = self.stems_ask.take();
            if let (Some(Answer::Yes), Some(r)) = (self.nav.take_choice(ASK_TAG), r) {
                self.separate(r);
            }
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
        let (title, progress) = match phase {
            Phase::Downloading(done, total) => (
                DOWNLOADING,
                (total > 0).then(|| (done as f64 / total as f64) as f32),
            ),
            Phase::Loading => (SEPARATING, Some(0.0)),
            Phase::Separating(done, total) => (SEPARATING, Some(done as f32 / total.max(1) as f32)),
        };
        for overlay in &mut self.nav.overlays {
            if let Overlay::Busy { title: t } = overlay
                && (t == DOWNLOADING || t == SEPARATING)
                && t != title
            {
                *t = title.into();
            }
        }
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

    /// Starts separating clip `r`'s sample on a worker, the model downloaded first when it is not there.
    fn separate(&mut self, r: ClipRef) {
        let Some(clip) = find(&self.song, r) else {
            return;
        };
        let slot = clip.file.sample.as_deref();
        let sample = (slot.and_then(SampleKey::of_slot)).and_then(|k| self.audio.samples.get(&k));
        let (Some(slot), Some(sample), Some(path)) = (slot, sample, update::stems_model_path())
        else {
            return self.stems_failed("The sample is not loaded.".into());
        };
        if sample.frames() > LONGEST_SECS * sample.sample_rate as usize {
            return self.stems_failed(format!(
                "The sample is too long: stems are separated from {} minutes at most.",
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
            let _ = tx.send(run(&path, &sample, &worker_phase, &worker_cancel));
        });
        self.stop_edit_sounds();
        let title = match update::stems_model_path().is_some_and(|p| p.is_file()) {
            true => SEPARATING,
            false => DOWNLOADING,
        };
        self.navigate(Nav::Open(Overlay::Busy {
            title: title.into(),
        }));
        self.separating = Some(Separating {
            channel_id,
            clip: r,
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
        let screen = |o: &Overlay| matches!(o, Overlay::Busy { title } if title == DOWNLOADING || title == SEPARATING);
        self.nav.overlays.retain(|o| !screen(o));
    }
}

/// The worker: the model downloaded into `path` when it is not there, read, and `sample` separated by it, `phase`
/// told as it goes. `Err` with why it failed, empty once `cancel` is set.
fn run(
    path: &std::path::Path,
    sample: &SampleData,
    phase: &Mutex<Phase>,
    cancel: &AtomicBool,
) -> Outcome {
    let tell = |p: Phase| *phase.lock().unwrap_or_else(|e| e.into_inner()) = p;
    if !path.is_file() {
        tell(Phase::Downloading(0, 0));
        update::download_stems_model(path, &|done, total| {
            tell(Phase::Downloading(done, total));
        })
        .map_err(|e| format!("The stem model could not be downloaded: {e}"))?;
    }
    if cancel.load(Relaxed) {
        return Err(String::new());
    }
    tell(Phase::Loading);
    let read = File::open(path).and_then(|f| Model::read(BufReader::new(f)));
    let model = read.map_err(|e| {
        // A model this build cannot read is fetched again the next time.
        let _ = std::fs::remove_file(path);
        format!("The stem model could not be read: {e}")
    })?;
    let progress = |done: usize, total: usize| tell(Phase::Separating(done, total));
    let stems = stems::separate(&model, sample, Extension::Average, &progress, cancel);
    Ok((model.stems.clone(), stems.ok_or_else(String::new)?))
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
