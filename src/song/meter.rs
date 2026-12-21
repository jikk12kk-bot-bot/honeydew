//! Time-signature changes during the song (0.0.38, Honeydew's own). The song's `TDIV` ([`TimeSig`]) is its meter
//! from bar 1; each [`MeterChange`] gives the beats per bar from a later bar on. The subdivision stays the song's. A
//! change sits at a bar index, so it stays on a bar line whatever the meters before it do. A file keeps each change in
//! an `HDMt` (`flm::write`), which FL Studio Mobile skips: there the whole song plays in the `TDIV` meter.
//!
//! The playlist's grid, ruler and bar numbers, the metronome's accent and the MIDI export follow the changes. A clip
//! editor shows its clip's own bars in the song's `TDIV` meter (a clip can play anywhere, in any meter).

use super::{PPQ, Song, TimeSig};

/// The most beats a bar a change can have (as `Time signature:`'s menu).
pub const MAX_BEATS: u8 = 16;

/// From bar `bar` (0-based; bar 0 is the song's `TDIV`, so a change is at 1 or later) on, `beats_per_bar` beats a bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MeterChange {
    pub bar: u32,
    pub beats_per_bar: u8,
}

/// A run of bars in one meter: from bar `bar`, at beat `beat`, until beat `end` (`None`: to the end of time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub bar: u32,
    pub beat: u64,
    pub sig: TimeSig,
    pub end: Option<u64>,
}

impl Segment {
    /// Its bar length in beats.
    pub fn bar_beats(self) -> u64 {
        u64::from(self.sig.bar_beats())
    }

    /// Its first tick.
    pub fn tick(self) -> f64 {
        self.beat as f64 * f64::from(PPQ)
    }

    /// Its end tick, infinite for the last.
    pub fn end_tick(self) -> f64 {
        self.end
            .map_or(f64::INFINITY, |e| e as f64 * f64::from(PPQ))
    }
}

/// The song's meter: its `TDIV` and its changes, in bar order, each at bar 1 or later and each a different meter
/// from the one before it ([`normalize`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meter {
    pub sig: TimeSig,
    pub changes: Vec<MeterChange>,
}

impl From<TimeSig> for Meter {
    fn from(sig: TimeSig) -> Self {
        Self::uniform(sig)
    }
}

impl Meter {
    /// `sig` throughout.
    pub fn uniform(sig: TimeSig) -> Self {
        Self {
            sig,
            changes: Vec::new(),
        }
    }

    /// No changes.
    pub fn is_uniform(&self) -> bool {
        self.changes.is_empty()
    }

    /// The runs of bars in one meter, in order; one for a uniform meter.
    pub fn segments(&self) -> impl Iterator<Item = Segment> + '_ {
        let mut at = Segment {
            bar: 0,
            beat: 0,
            sig: self.sig,
            end: None,
        };
        let mut next = self.changes.iter();
        let mut done = false;
        std::iter::from_fn(move || {
            if done {
                return None;
            }
            let mut seg = at;
            match next.next() {
                Some(change) => {
                    let bars = u64::from(change.bar.saturating_sub(seg.bar));
                    let end = seg.beat + bars * seg.bar_beats();
                    seg.end = Some(end);
                    at = Segment {
                        bar: change.bar.max(seg.bar),
                        beat: end,
                        sig: TimeSig {
                            beats_per_bar: change.beats_per_bar,
                            ..self.sig
                        },
                        end: None,
                    };
                }
                None => done = true,
            }
            Some(seg)
        })
    }

    /// The segment beat `beat` lies in (the first for one before 0).
    pub fn segment_at(&self, beat: f64) -> Segment {
        let mut found = None;
        for seg in self.segments() {
            if found.is_some() && (seg.beat as f64) > beat {
                break;
            }
            found = Some(seg);
        }
        found.unwrap_or(Segment {
            bar: 0,
            beat: 0,
            sig: self.sig,
            end: None,
        })
    }

    /// The segment bar `bar` is in.
    pub fn segment_of_bar(&self, bar: u32) -> Segment {
        let mut found = None;
        for seg in self.segments() {
            if found.is_some() && seg.bar > bar {
                break;
            }
            found = Some(seg);
        }
        found.unwrap_or_else(|| Meter::uniform(self.sig).segment_at(0.0))
    }

    /// The beat bar `bar` starts at.
    pub fn bar_start(&self, bar: u32) -> u64 {
        let seg = self.segment_of_bar(bar);
        seg.beat + u64::from(bar - seg.bar) * seg.bar_beats()
    }

    /// The bar beat `beat` lies in (0 for one before 0).
    pub fn bar_at(&self, beat: f64) -> u32 {
        let seg = self.segment_at(beat);
        let into = ((beat - seg.beat as f64).max(0.0) / seg.bar_beats() as f64).floor();
        seg.bar.saturating_add(into.min(f64::from(u32::MAX)) as u32)
    }

    /// The bar whose start is nearest beat `beat`.
    pub fn nearest_bar(&self, beat: f64) -> u32 {
        let bar = self.bar_at(beat);
        let next_bar = bar.saturating_add(1);
        let (start, next) = (self.bar_start(bar) as f64, self.bar_start(next_bar) as f64);
        if beat - start <= next - beat {
            bar
        } else {
            next_bar
        }
    }

    /// Bar `bar`'s beats.
    pub fn bar_beats_at(&self, bar: u32) -> u32 {
        self.segment_of_bar(bar).sig.bar_beats()
    }

    /// Whether whole beat `beat` starts a bar (the metronome's accent).
    pub fn is_bar_start(&self, beat: u64) -> bool {
        let seg = self.segment_at(beat as f64);
        beat >= seg.beat && (beat - seg.beat).is_multiple_of(seg.bar_beats())
    }

    /// `beats` rounded up to the end of the bar it is in (a bar line stays), at least bar 1's end.
    pub fn ceil_to_bar(&self, beats: f64) -> f64 {
        let bar = self.bar_at(beats);
        let start = self.bar_start(bar) as f64;
        let end = if beats <= start {
            start
        } else {
            self.bar_start(bar.saturating_add(1)) as f64
        };
        end.max(self.bar_start(1) as f64)
    }

    /// The beats per bar from bar `bar` on set to `beats` (bar 0: the song's own), or that bar's change removed
    /// (`None`), normalized.
    pub fn set(&mut self, bar: u32, beats: Option<u8>) {
        if bar == 0 {
            if let Some(b) = beats {
                self.sig.beats_per_bar = b.clamp(1, MAX_BEATS);
            }
        } else {
            self.changes.retain(|c| c.bar != bar);
            if let Some(b) = beats {
                self.changes.push(MeterChange {
                    bar,
                    beats_per_bar: b.clamp(1, MAX_BEATS),
                });
            }
        }
        normalize(self.sig, &mut self.changes);
    }

    /// The changes moved as time from tick `at` on moves by `by` ticks (an insert, or a delete of `at..at−by`, whose
    /// changes go): each keeps its beat, moved, rounded to the nearest bar line of the meter before it.
    pub fn shift(&mut self, at: f64, by: f64) {
        let ppq = f64::from(PPQ);
        let beats: Vec<(f64, u8)> = (self.segments().skip(1))
            .map(|seg| (seg.tick(), seg.sig.beats_per_bar))
            .collect();
        let mut out = Meter::uniform(self.sig);
        for (tick, b) in beats {
            let moved = if tick < at {
                tick
            } else if by < 0.0 && tick < at - by {
                // Inside a deleted range: gone.
                continue;
            } else {
                tick + by
            };
            let bar = out.nearest_bar(moved / ppq).max(1);
            out.set(bar, Some(b));
        }
        *self = out;
    }
}

/// `changes` sorted by bar, each at bar 1 or later with 1 … [`MAX_BEATS`] beats, one a bar (the last given wins), none
/// the meter before it already is.
pub fn normalize(sig: TimeSig, changes: &mut Vec<MeterChange>) {
    for c in changes.iter_mut() {
        c.beats_per_bar = c.beats_per_bar.clamp(1, MAX_BEATS);
    }
    changes.retain(|c| c.bar >= 1);
    // Stable: the last of a bar's is kept.
    changes.sort_by_key(|c| c.bar);
    let mut out: Vec<MeterChange> = Vec::with_capacity(changes.len());
    for c in changes.drain(..) {
        match out.last_mut() {
            Some(last) if last.bar == c.bar => *last = c,
            _ => out.push(c),
        }
    }
    let mut before = sig.bar_beats();
    out.retain(|c| {
        let keep = u32::from(c.beats_per_bar) != before;
        before = u32::from(c.beats_per_bar);
        keep
    });
    *changes = out;
}

impl Song {
    /// The song's meter: its `TDIV` and its time-signature changes.
    pub fn meter(&self) -> Meter {
        Meter {
            sig: self.time_sig,
            changes: self.meter_changes.clone(),
        }
    }

    /// What inserting (`by` > 0) or deleting (`by` < 0: ticks `at..at−by` go) time moves besides the clips (0.0.38,
    /// the playlist's `Insert space` and `Delete space`): the sections (one across `at` grows by an insert; one is cut
    /// by a delete, and goes when nothing is left) and the time-signature changes ([`Meter::shift`]).
    pub fn move_time(&mut self, at: u32, by: i64) {
        let a = i64::from(at);
        let map = |t: u32| {
            let t = i64::from(t);
            let moved = if t < a {
                t
            } else if by < 0 && t < a - by {
                a
            } else {
                t + by
            };
            moved.clamp(0, u32::MAX.into()) as u32
        };
        for s in &mut self.sections {
            // An end at an insert's tick stays: what is inserted there is after it.
            let end = if by > 0 && s.end == at {
                s.end
            } else {
                map(s.end)
            };
            (s.start, s.end) = (map(s.start), end);
        }
        self.sections.retain(|s| s.start < s.end);
        let mut meter = self.meter();
        meter.shift(f64::from(at), by as f64);
        self.set_meter(meter);
    }

    /// The meter set to `meter` (its `TDIV`'s beats per bar and its changes).
    pub fn set_meter(&mut self, meter: Meter) {
        self.time_sig.beats_per_bar = meter.sig.beats_per_bar;
        self.meter_changes = meter.changes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(b: u8) -> TimeSig {
        TimeSig {
            subdivision: 4,
            beats_per_bar: b,
        }
    }

    fn meter(b: u8, changes: &[(u32, u8)]) -> Meter {
        let mut m = Meter::uniform(sig(b));
        for &(bar, b) in changes {
            m.set(bar, Some(b));
        }
        m
    }

    #[test]
    fn a_uniform_meter_is_one_endless_segment() {
        let m = Meter::uniform(sig(3));
        let segs: Vec<_> = m.segments().collect();
        assert_eq!(segs.len(), 1);
        assert_eq!((segs[0].bar, segs[0].beat, segs[0].end), (0, 0, None));
        assert_eq!(m.bar_start(5), 15);
        assert_eq!(m.bar_at(14.9), 4);
        assert!(m.is_bar_start(9) && !m.is_bar_start(10));
        assert_eq!(m.ceil_to_bar(7.5), 9.0);
        assert_eq!(m.ceil_to_bar(9.0), 9.0);
        assert_eq!(m.ceil_to_bar(0.0), 3.0, "at least a bar");
    }

    #[test]
    fn changes_split_the_song_into_runs_of_bars() {
        // 4/4 for bars 1–2, 3/4 for bars 3–5, 7/4 from bar 6.
        let m = meter(4, &[(2, 3), (5, 7)]);
        let segs: Vec<_> = m
            .segments()
            .map(|s| (s.bar, s.beat, s.end, s.sig.beats_per_bar))
            .collect();
        assert_eq!(
            segs,
            [(0, 0, Some(8), 4), (2, 8, Some(17), 3), (5, 17, None, 7)]
        );
        assert_eq!(
            (0..8).map(|b| m.bar_start(b)).collect::<Vec<_>>(),
            [0, 4, 8, 11, 14, 17, 24, 31]
        );
        assert_eq!(m.bar_at(10.9), 2);
        assert_eq!(m.bar_at(11.0), 3);
        assert_eq!(m.bar_at(23.0), 5);
        assert!(
            m.is_bar_start(8) && m.is_bar_start(11) && m.is_bar_start(17) && m.is_bar_start(24)
        );
        assert!(!m.is_bar_start(12) && !m.is_bar_start(18));
        assert_eq!(m.bar_beats_at(4), 3);
        assert_eq!(m.nearest_bar(12.4), 3);
        assert_eq!(m.nearest_bar(12.6), 4);
        assert_eq!(m.ceil_to_bar(12.0), 14.0);
    }

    #[test]
    fn normalizing_drops_what_changes_nothing_and_keeps_one_a_bar() {
        let mut changes = vec![
            MeterChange {
                bar: 4,
                beats_per_bar: 3,
            },
            MeterChange {
                bar: 0,
                beats_per_bar: 5,
            },
            MeterChange {
                bar: 2,
                beats_per_bar: 4,
            },
            MeterChange {
                bar: 4,
                beats_per_bar: 6,
            },
            MeterChange {
                bar: 6,
                beats_per_bar: 6,
            },
            MeterChange {
                bar: 8,
                beats_per_bar: 0,
            },
        ];
        normalize(sig(4), &mut changes);
        assert_eq!(
            changes,
            [
                MeterChange {
                    bar: 4,
                    beats_per_bar: 6
                },
                MeterChange {
                    bar: 8,
                    beats_per_bar: 1
                },
            ]
        );
    }

    #[test]
    fn setting_bar_0_sets_the_songs_own_and_none_removes_a_change() {
        let mut m = meter(4, &[(2, 3)]);
        m.set(0, Some(3));
        assert_eq!(m.sig.beats_per_bar, 3);
        assert!(m.is_uniform(), "3/4 from bar 3 is no change any more");
        m.set(2, Some(5));
        m.set(2, None);
        assert!(m.is_uniform());
    }

    #[test]
    fn inserted_and_deleted_time_moves_the_sections_too() {
        let mut song = Song::default();
        let bar = 4 * PPQ;
        song.section_at(0, 2 * bar);
        song.section_at(2 * bar, 4 * bar);
        song.section_at(4 * bar, 6 * bar);
        // A bar inserted at bar 3: the first stays, the second grows, the third moves.
        song.move_time(2 * bar + bar / 2, i64::from(bar));
        let ranges = |song: &Song| {
            song.sections
                .iter()
                .map(|s| (s.start, s.end))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ranges(&song),
            [(0, 2 * bar), (2 * bar, 5 * bar), (5 * bar, 7 * bar)]
        );
        // At a section's start: it moves whole, and the one ending there stays.
        song.move_time(5 * bar, i64::from(bar));
        assert_eq!(
            ranges(&song),
            [(0, 2 * bar), (2 * bar, 5 * bar), (6 * bar, 8 * bar)]
        );
        // Bars 2 … 6 deleted: the first is cut, the second goes, the third moves back.
        song.move_time(bar, -i64::from(5 * bar));
        assert_eq!(ranges(&song), [(0, bar), (bar, 3 * bar)]);
    }

    #[test]
    fn inserted_and_deleted_time_moves_the_changes_with_it() {
        // 4/4, 3/4 from bar 2 (beat 8), 5/4 from bar 4 (beat 14).
        let mut m = meter(4, &[(2, 3), (4, 5)]);
        // Two bars of 4/4 inserted at beat 4.
        m.shift(4.0 * f64::from(PPQ), 8.0 * f64::from(PPQ));
        assert_eq!(m.bar_start(4), 16);
        assert_eq!(
            m.changes,
            [
                MeterChange {
                    bar: 4,
                    beats_per_bar: 3
                },
                MeterChange {
                    bar: 6,
                    beats_per_bar: 5
                }
            ]
        );
        // The 3/4 run deleted (beats 16 … 22): the 5/4 follows bar 3.
        m.shift(16.0 * f64::from(PPQ), -6.0 * f64::from(PPQ));
        assert_eq!(
            m.changes,
            [MeterChange {
                bar: 4,
                beats_per_bar: 5
            }]
        );
        // Time before every change: nothing moves.
        let before = m.clone();
        m.shift(100.0 * f64::from(PPQ), 4.0 * f64::from(PPQ));
        assert_eq!(m, before);
    }
}
