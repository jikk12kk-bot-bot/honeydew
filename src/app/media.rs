//! Android's background media notification: the transport it shows and drives, and each project's playhead, kept
//! from its last Stop and restored on its next open ([`crate::media_notice`]).

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use honeydew_audio::device::AudioCommand;

use super::HoneydewApp;
use crate::android;
use crate::media_notice::{Command, Notice, Resume, position_ms, tick_at};
use crate::song::PPQ;

/// What the notification remembers between frames.
struct Memory {
    /// The playhead of the last frame, in ticks.
    tick: u64,
    /// The project open at the last frame, by path.
    project: Option<String>,
    /// What the notification last showed.
    shown: Option<Notice>,
}

static MEMORY: Mutex<Memory> = Mutex::new(Memory {
    tick: 0,
    project: None,
    shown: None,
});

fn memory() -> MutexGuard<'static, Memory> {
    MEMORY.lock().unwrap_or_else(|p| p.into_inner())
}

/// Where the resume points are kept: the app's data folder.
fn resume_file() -> Option<PathBuf> {
    android::data_dir().map(|dir| dir.join("media-resume.json"))
}

/// The playhead `project` stopped at, if it was stopped before.
fn saved_point(project: &str) -> Option<u64> {
    Resume::load(&resume_file()?).get(project)
}

/// Keeps `tick` as `project`'s playhead for its next open. A failure is only logged.
fn save_point(project: &str, tick: u64) {
    let Some(file) = resume_file() else { return };
    let mut resume = Resume::load(&file);
    resume.set(project, tick);
    if let Err(err) = resume.save(&file) {
        eprintln!("playhead not saved: {err}");
    }
}

impl HoneydewApp {
    /// The playhead of this frame, for the notification's Stop ([`Self::media_stop`]).
    pub(super) fn media_track(&self, tick: u64) {
        memory().tick = tick;
    }

    /// The notification's requests, and a project opened since the last frame at its saved playhead. Runs before the
    /// frame's transport, as the notification's Stop does.
    pub(super) fn media_start(&mut self) {
        let project = self
            .files
            .song_file()
            .map(|path| path.to_string_lossy().into_owned());
        let opened = {
            let mut memory = memory();
            let changed = memory.project != project;
            memory.project.clone_from(&project);
            changed
        };
        if opened {
            if let Some(tick) = project.as_deref().and_then(saved_point) {
                let tick = tick.min(self.end_tick());
                self.media_seek(tick);
            }
        }
        for command in android::take_media_commands() {
            self.media_command(command);
        }
    }

    fn media_command(&mut self, command: Command) {
        match command {
            Command::Play => {
                if !self.main_screen.playing {
                    let tick = memory().tick;
                    self.main_screen.play_start = tick;
                    self.main_screen.playing = true;
                    self.audio.send(AudioCommand::Play);
                }
            }
            Command::Pause => self.media_halt(),
            Command::SeekTo(ms) => {
                let tick = tick_at(ms, self.song.tempo_bpm, self.end_tick());
                self.media_seek(tick);
            }
        }
    }

    /// The transport stops where it is. Not a save: Pause and the playhead slider leave the project's point alone.
    fn media_halt(&mut self) {
        if self.main_screen.playing {
            self.main_screen.playing = false;
            self.audio.send(AudioCommand::Stop);
        }
    }

    /// The notification's Stop: the transport stops, and the project's playhead is kept for its next open.
    pub(super) fn media_stop(&mut self) {
        self.media_halt();
        let (tick, project) = {
            let memory = memory();
            (memory.tick, memory.project.clone())
        };
        if let Some(project) = project {
            save_point(&project, tick);
        }
    }

    /// Moves the playhead to `tick`, as a seek does.
    fn media_seek(&mut self, tick: u64) {
        self.audio.send(AudioCommand::Seek(tick));
        self.main_screen.play_start = tick;
        memory().tick = tick;
    }

    /// The song's end, in ticks.
    fn end_tick(&self) -> u64 {
        (crate::render::song_length_beats(&self.song) * f64::from(PPQ)).round() as u64
    }

    /// Shows the transport in the notification when what it shows changed. The playhead is shown a second at a time,
    /// so a playing song updates the notification once a second.
    pub(super) fn media_show(&self) {
        let (tick, title) = (memory().tick, self.song.title.trim());
        let bpm = self.song.tempo_bpm;
        let notice = Notice {
            playing: self.main_screen.playing,
            position_ms: position_ms(tick, bpm) / 1000 * 1000,
            duration_ms: position_ms(self.end_tick(), bpm),
            title: if title.is_empty() {
                "Honeydew".to_owned()
            } else {
                title.to_owned()
            },
        };
        {
            let mut memory = memory();
            if memory.shown.as_ref() == Some(&notice) {
                return;
            }
            memory.shown = Some(notice.clone());
        }
        android::show_notice(&notice);
    }
}
