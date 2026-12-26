//! The background media notification as plain values: what it shows (playing, the playhead, the song's length), what
//! its buttons ask for, and each project's playhead kept from its last Stop, so the Android side only moves them
//! across the JNI boundary and the rest is testable on every platform.

use std::collections::BTreeMap;
use std::path::Path;

use crate::song::PPQ;

/// What the notification shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub playing: bool,
    /// The playhead, in milliseconds from the song's start.
    pub position_ms: u64,
    /// The song's length, in milliseconds.
    pub duration_ms: u64,
    pub title: String,
}

/// A request from the notification: its Play or Pause button, or a seek on its slider (a position in milliseconds).
/// Its Stop is the service's own, which saves the playhead ([`Resume`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Play,
    Pause,
    SeekTo(u64),
}

impl Command {
    /// The command a notification sends as `code` with `value`: 0 Play, 1 Pause, 2 seek to `value` milliseconds. `None`
    /// for another code, or a seek to a negative position.
    pub fn from_code(code: i32, value: i64) -> Option<Self> {
        Some(match code {
            0 => Self::Play,
            1 => Self::Pause,
            2 => Self::SeekTo(u64::try_from(value).ok()?),
            _ => return None,
        })
    }
}

/// The time at `tick` in milliseconds, at `bpm`. A tempo that is not a positive number gives 0.
pub fn position_ms(tick: u64, bpm: f64) -> u64 {
    if !(bpm.is_finite() && bpm > 0.0) {
        return 0;
    }
    (tick as f64 * 60_000.0 / (f64::from(PPQ) * bpm)).round() as u64
}

/// The tick at `ms` milliseconds, at `bpm`, held to at most `end`. A tempo that is not a positive number gives 0.
pub fn tick_at(ms: u64, bpm: f64, end: u64) -> u64 {
    if !(bpm.is_finite() && bpm > 0.0) {
        return 0;
    }
    let tick = (ms as f64 * f64::from(PPQ) * bpm / 60_000.0).round() as u64;
    tick.min(end)
}

/// Each project's playhead when its notification was stopped (keyed by the project's path), restored on its next
/// open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resume(BTreeMap<String, u64>);

impl Resume {
    /// The saved points in `path`; a missing or unreadable file gives none.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<BTreeMap<String, u64>>(&text).ok())
            .map_or_else(Self::default, Self)
    }

    /// Writes the points to `path`, creating its folder.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string(&self.0).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }

    /// Keeps `tick` as `project`'s resume point, replacing an earlier one.
    pub fn set(&mut self, project: &str, tick: u64) {
        self.0.insert(project.to_owned(), tick);
    }

    /// `project`'s resume point: restored each time the project opens, until its next Stop.
    pub fn get(&self, project: &str) -> Option<u64> {
        self.0.get(project).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_code_is_its_command_and_nothing_else() {
        assert_eq!(Command::from_code(0, 0), Some(Command::Play));
        assert_eq!(Command::from_code(1, 0), Some(Command::Pause));
        assert_eq!(Command::from_code(2, 1500), Some(Command::SeekTo(1500)));
        assert_eq!(Command::from_code(2, -1), None);
        assert_eq!(Command::from_code(9, 0), None);
    }

    #[test]
    fn a_tick_and_a_time_convert_both_ways_at_the_tempo() {
        // 120 BPM: a beat is half a second, PPQ ticks a beat.
        assert_eq!(position_ms(u64::from(PPQ) * 4, 120.0), 2_000);
        assert_eq!(tick_at(2_000, 120.0, 10_000), u64::from(PPQ) * 4);
        // A seek past the end lands on the end.
        assert_eq!(tick_at(60_000, 120.0, 100), 100);
        // A tempo that is not positive gives no movement at all.
        assert_eq!(position_ms(500, 0.0), 0);
        assert_eq!(tick_at(500, f64::NAN, 100), 0);
    }

    #[test]
    fn a_stopped_project_resumes_at_its_playhead_until_it_is_stopped_again() {
        let mut resume = Resume::default();
        resume.set("/songs/a.flm", 4_096);
        resume.set("/songs/b.flm", 128);
        assert_eq!(resume.get("/songs/a.flm"), Some(4_096));
        assert_eq!(resume.get("/songs/a.flm"), Some(4_096));
        resume.set("/songs/a.flm", 512);
        assert_eq!(resume.get("/songs/a.flm"), Some(512));
        assert_eq!(resume.get("/songs/c.flm"), None);
    }

    #[test]
    fn resume_points_survive_a_save_and_a_load() {
        let dir = std::env::temp_dir().join(format!("honeydew-resume-{}", std::process::id()));
        let path = dir.join("resume.json");
        let mut resume = Resume::default();
        resume.set("/songs/a.flm", 640);
        resume.save(&path).unwrap();
        assert_eq!(Resume::load(&path), resume);
        // A missing file gives no points, not an error.
        assert_eq!(Resume::load(&dir.join("missing.json")), Resume::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
