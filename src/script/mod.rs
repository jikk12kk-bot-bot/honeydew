//! Python scripting (0.0.38): the piano roll's `Script...` panel runs a Python script over a clip's notes
//! ([`crate::ui::piano_roll::script`]). This is the engine: RustPython's VM alone (none of Python's standard library
//! modules: `math` and `random` are our stand-ins), on a worker thread, stopped by its `Stop` or after [`TIME_LIMIT`].
//!
//! The script's globals ([`prelude.py`](prelude.py)):
//! - `notes`: the notes it works on, a list of `Note(key, start, length, velocity, pan, slide)`, `start` and `length`
//!   in beats from the clip's start, `velocity` 0–1, `pan` −1–1. It may change them, or set `notes` to a new list
//!   (of notes, or of tuples `(key, start[, length, velocity, pan, slide])`); what `notes` holds at the end replaces
//!   them ([`epilogue.py`](epilogue.py) reads it back).
//! - `bpm`, `beats_per_bar`, `steps_per_beat`, `clip_length` (beats), `selection` (the notes are the selection).
//! - `print` (into the panel), `note_name`, `key_of`, `scale_keys`, `snap_to_scale`, `SCALES`, and stand-ins for
//!   `math` and `random`.
//!
//! Python is there where [`AVAILABLE`] (the desktop: `python` in build.rs); elsewhere [`Job`] fails at once.

use std::time::Duration;

use crate::song::{Event, PPQ};

/// Python scripting is built in (the desktop).
pub const AVAILABLE: bool = cfg!(python);

/// How long a script may run before it is stopped.
pub const TIME_LIMIT: Duration = Duration::from_secs(5);

/// The most notes a script may leave.
pub const MAX_NOTES: usize = 20_000;

/// What the script's globals get before it runs.
pub const PRELUDE: &str = include_str!("prelude.py");
/// What reads `notes` back after it.
pub const EPILOGUE: &str = include_str!("epilogue.py");

/// A note as a script sees it ([module docs](self)).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub key: u8,
    pub start: f64,
    pub length: f64,
    pub velocity: f64,
    pub pan: f64,
    pub slide: bool,
}

impl Note {
    /// A notes-lane event as a script's note; `None` for any other event.
    pub fn from_event(e: &Event) -> Option<Self> {
        match *e {
            Event::Note {
                pos,
                len_beats,
                key,
                velocity,
                pan,
                slide,
            } => Some(Self {
                key,
                start: f64::from(pos) / f64::from(PPQ),
                length: len_beats,
                velocity: f64::from(velocity) / 255.0,
                pan: pan_of(pan),
                slide,
            }),
            _ => None,
        }
    }

    /// The note as a notes-lane event: its start on a whole tick at 0 or later, at least a tick long, its velocity and
    /// pan kept to their ranges.
    pub fn to_event(self) -> Event {
        let ppq = f64::from(PPQ);
        let pos = (self.start * ppq).round().clamp(0.0, f64::from(u32::MAX)) as u32;
        Event::Note {
            pos,
            len_beats: self.length.max(1.0 / ppq),
            key: self.key.min(127),
            velocity: (self.velocity * 255.0).round().clamp(0.0, 255.0) as u8,
            pan: pan_byte(self.pan),
            slide: self.slide,
        }
    }
}

/// An event's pan byte (127 = centre) as −1 (left) … 1 (right).
fn pan_of(pan: u8) -> f64 {
    let d = f64::from(pan) - 127.0;
    if d >= 0.0 { d / 128.0 } else { d / 127.0 }
}

/// [`pan_of`]'s inverse, kept to the byte.
fn pan_byte(pan: f64) -> u8 {
    let p = pan.clamp(-1.0, 1.0);
    let d = if p >= 0.0 { p * 128.0 } else { p * 127.0 };
    (127.0 + d).round().clamp(0.0, 255.0) as u8
}

/// What a script runs on.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub notes: Vec<Note>,
    pub bpm: f64,
    pub beats_per_bar: u32,
    pub steps_per_beat: u32,
    /// The clip's loop length in beats.
    pub clip_length: f64,
    /// The notes are the selection, not the whole clip.
    pub selection: bool,
    /// `random`'s seed until the script sets one.
    pub seed: u64,
}

/// A finished script: the notes `notes` held, and what it printed.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub notes: Vec<Note>,
    pub log: String,
}

/// A script that failed: why (a Python traceback, or ours), and what it printed first.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub message: String,
    pub log: String,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            log: String::new(),
        }
    }
}

/// A float as Python source.
#[cfg(python)]
fn py_float(x: f64) -> String {
    if x.is_finite() {
        format!("{x:?}")
    } else {
        "0.0".into()
    }
}

/// The globals set before the prelude (which needs `_hd_entropy`).
#[cfg(python)]
fn header(input: &Input) -> String {
    format!(
        "_hd_entropy = {}\nbpm = {}\nbeats_per_bar = {}\nsteps_per_beat = {}\nclip_length = {}\nselection = {}\n",
        input.seed,
        py_float(input.bpm),
        input.beats_per_bar,
        input.steps_per_beat,
        py_float(input.clip_length),
        if input.selection { "True" } else { "False" },
    )
}

/// `notes = [...]`, after the prelude (which defines `Note`).
#[cfg(python)]
fn notes_source(notes: &[Note]) -> String {
    let mut s = String::from("notes = [\n");
    for n in notes {
        s += &format!(
            "    Note({}, {}, {}, {}, {}, {}),\n",
            n.key,
            py_float(n.start),
            py_float(n.length),
            py_float(n.velocity),
            py_float(n.pan),
            if n.slide { "True" } else { "False" },
        );
    }
    s += "]\n";
    s
}

/// The epilogue's `_hd_out`: a note a line, `key start length velocity pan slide`.
#[cfg(python)]
fn parse(out: &str) -> Result<Vec<Note>, String> {
    let mut notes = Vec::new();
    for (i, line) in out.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        if i == MAX_NOTES {
            return Err(format!("The script left more than {MAX_NOTES} notes."));
        }
        let bad = || format!("Could not read note {i} back: {line:?}");
        let f: Vec<&str> = line.split_whitespace().collect();
        let [key, start, length, velocity, pan, slide] = f[..] else {
            return Err(bad());
        };
        let num = |s: &str| s.parse::<f64>().ok().filter(|x| x.is_finite());
        notes.push(Note {
            key: key
                .parse::<u8>()
                .ok()
                .filter(|&k| k <= 127)
                .ok_or_else(bad)?,
            start: num(start).ok_or_else(bad)?,
            length: num(length).ok_or_else(bad)?,
            velocity: num(velocity).ok_or_else(bad)?,
            pan: num(pan).ok_or_else(bad)?,
            slide: slide == "1",
        });
    }
    Ok(notes)
}

#[cfg(python)]
mod python;
#[cfg(python)]
pub use python::{Job, run};

/// Where Python is not built in: a job that fails at once.
#[cfg(not(python))]
pub struct Job(Option<Failure>);

#[cfg(not(python))]
impl Job {
    pub fn spawn(_code: String, _input: Input) -> Self {
        Self(Some(Failure::new(
            "Python scripting is not available on this platform.",
        )))
    }

    pub fn poll(&mut self) -> Option<Result<Output, Failure>> {
        self.0.take().map(Err)
    }

    pub fn stop(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_goes_to_a_script_and_back_unchanged() {
        for (pos, velocity, pan) in [(0, 204, 127), (96, 0, 0), (1000, 255, 255), (7, 1, 200)] {
            let e = Event::Note {
                pos,
                len_beats: 0.75,
                key: 61,
                velocity,
                pan,
                slide: pos == 96,
            };
            assert_eq!(Note::from_event(&e).unwrap().to_event(), e);
        }
        let n = Note::from_event(&Event::Note {
            pos: 256,
            len_beats: 1.0,
            key: 60,
            velocity: 255,
            pan: 127,
            slide: false,
        })
        .unwrap();
        assert_eq!((n.start, n.velocity, n.pan), (2.0, 1.0, 0.0));
        // Out of range: kept in.
        let wild = Note {
            key: 60,
            start: -3.0,
            length: 0.0,
            velocity: 7.0,
            pan: -9.0,
            slide: false,
        };
        let Event::Note {
            pos,
            len_beats,
            velocity,
            pan,
            ..
        } = wild.to_event()
        else {
            unreachable!()
        };
        assert_eq!((pos, velocity, pan), (0, 255, 0));
        assert!(len_beats > 0.0);
    }

    #[cfg(python)]
    #[test]
    fn the_output_reads_back_and_a_bad_line_is_an_error() {
        let notes = parse("60 0.0 1.0 0.8 0.0 0\n72 1e-05 0.5 1.0 -1.0 1\n").unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[1].key, 72);
        assert!(notes[1].slide && !notes[0].slide);
        assert_eq!(notes[1].start, 1e-5);
        assert!(parse("128 0 1 1 0 0").is_err());
        assert!(parse("60 0 1").is_err());
        assert!(parse("60 nan 1 1 0 0").is_err());
        assert_eq!(parse("").unwrap(), vec![]);
    }

    #[cfg(python)]
    #[test]
    fn the_source_given_to_python_is_plain_literals() {
        let input = Input {
            notes: vec![Note {
                key: 60,
                start: 0.5,
                length: 1.0,
                velocity: 0.8,
                pan: 0.0,
                slide: true,
            }],
            bpm: 120.0,
            beats_per_bar: 4,
            steps_per_beat: 4,
            clip_length: 16.0,
            selection: false,
            seed: 7,
        };
        let h = header(&input);
        assert!(h.contains("bpm = 120.0\n") && h.contains("selection = False\n"));
        assert!(h.contains("_hd_entropy = 7\n"));
        let n = notes_source(&input.notes);
        assert!(n.contains("Note(60, 0.5, 1.0, 0.8, 0.0, True)"), "{n}");
        assert_eq!(py_float(f64::NAN), "0.0");
    }
}
