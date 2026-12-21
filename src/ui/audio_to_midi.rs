//! `Audio to MIDI` (0.0.38), in an audio clip's `More...`: the clip's melody as notes. The sample's pitch is read
//! every [`HOP`] frames ([`honeydew_audio::analysis::pitch_track`]); readings that round to the same key make a note,
//! a transient inside one starts another (a repeated note), a lone odd reading is smoothed away, and a note shorter
//! than [`MIN_SECONDS`] is dropped. Each note is as loud as its loudest reading ([`velocity`]).
//!
//! The notes go to a new MiniSynth channel at the end of the list, in a clip that starts, loops and shows the same part
//! of the sample as the audio clip does, so every note plays where its sound played.

use honeydew_audio::analysis::{PitchReading, pitch_track};
use honeydew_audio::sample::SampleData;
use honeydew_audio::sample_edit::pitch_shift;
use std::ops::Range;

use crate::song::{ChannelKind, Event, PPQ, Song, SynthKind};
use crate::ui::audio_editor::Wave;
use crate::ui::clips::ClipRef;
use crate::ui::piano_roll::notes::snap_key;

/// Frames between two readings.
pub const HOP: usize = 256;
/// The shortest note kept, s.
pub const MIN_SECONDS: f64 = 0.06;
/// The quietest note kept, dBFS of its loudest reading's RMS; it plays at the lowest velocity, 0 dBFS at the highest.
const FLOOR_DB: f32 = -50.0;
/// The transient detector's sensitivity: `Chop...`'s default.
const ONSETS: f32 = 0.25;
/// The lowest velocity of a note (/255).
const MIN_VELOCITY: f32 = 40.0;

/// The MIDI key of `hz`, if any (0: none).
fn key(hz: f32) -> Option<u8> {
    (hz > 0.0).then(|| {
        (69.0 + 12.0 * (hz / 440.0).log2())
            .round()
            .clamp(0.0, 127.0) as u8
    })
}

/// A note's velocity (/255) from its loudest reading's RMS.
fn velocity(rms: f32) -> u8 {
    let db = 20.0 * rms.max(1e-9).log10();
    let t = ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0);
    (MIN_VELOCITY + t * (255.0 - MIN_VELOCITY)).round() as u8
}

/// The notes of `readings` (frame order), as (first frame, end frame, key, loudest RMS): see the module docs.
/// `onsets`: the sample's transients, frames, ascending; `min_frames`: the shortest note.
pub fn segments(
    readings: &[PitchReading],
    onsets: &[usize],
    min_frames: usize,
) -> Vec<(usize, usize, u8, f32)> {
    let keys: Vec<Option<u8>> = readings.iter().map(|r| key(r.hz)).collect();
    // A lone reading unlike both neighbours (which agree) takes theirs.
    let smooth: Vec<Option<u8>> = (0..keys.len())
        .map(
            |i| match (i.checked_sub(1).map(|j| keys[j]), keys.get(i + 1)) {
                (Some(before), Some(&after)) if before == after && keys[i] != before => before,
                _ => keys[i],
            },
        )
        .collect();
    let mut notes: Vec<(usize, usize, u8, f32)> = Vec::new();
    let mut open: Option<(usize, u8, f32)> = None;
    let step = |i: usize| match readings.get(i + 1) {
        Some(next) => next.frame,
        None => readings[i].frame + HOP,
    };
    for (i, (reading, &key)) in readings.iter().zip(&smooth).enumerate() {
        // A transient since the last reading starts a new note, even on the same key.
        let hit = i > 0
            && onsets
                .iter()
                .any(|&o| o > readings[i - 1].frame && o <= reading.frame);
        open = match (open, key) {
            (Some((start, k, loud)), Some(now)) if now == k && !hit => {
                Some((start, k, loud.max(reading.rms)))
            }
            (before, now) => {
                if let Some((start, k, loud)) = before {
                    notes.push((start, reading.frame, k, loud));
                }
                now.map(|k| (reading.frame, k, reading.rms))
            }
        };
        if i + 1 == readings.len()
            && let Some((start, k, loud)) = open.take()
        {
            notes.push((start, step(i), k, loud));
        }
    }
    let floor = 10f32.powf(FLOOR_DB / 20.0);
    notes.retain(|&(start, end, _, loud)| end - start >= min_frames && loud >= floor);
    notes
}

/// The notes of `sample` as a clip plays it (`wave`): positions in content ticks, mirrored for a reversed sample.
pub fn notes(sample: &SampleData, wave: Wave) -> Vec<Event> {
    let mono: Vec<f32> = match &sample.right {
        Some(right) => (sample.left.iter().zip(right.iter()))
            .map(|(l, r)| 0.5 * (l + r))
            .collect(),
        None => sample.left.to_vec(),
    };
    let rate = sample.sample_rate as f32;
    let readings = pitch_track(&mono, rate, HOP);
    let onsets = honeydew_audio::slicer::detect(sample, ONSETS);
    let min_frames = (MIN_SECONDS * f64::from(rate)).round() as usize;
    let per_tick = wave.per_beat / f64::from(PPQ);
    let mut events: Vec<Event> = segments(&readings, &onsets, min_frames)
        .into_iter()
        .map(|(start, end, key, loud)| {
            let (start, end) = match wave.reversed {
                true => (
                    wave.frames.saturating_sub(end),
                    wave.frames.saturating_sub(start),
                ),
                false => (start, end),
            };
            Event::Note {
                pos: (start as f64 / per_tick).round() as u32,
                len_beats: (end - start) as f64 / wave.per_beat,
                key,
                velocity: velocity(loud),
                pan: Event::DEFAULT_PAN,
                slide: false,
            }
        })
        .collect();
    events.sort_by_key(Event::pos);
    events
}

/// The audio editor's `Tune to scale` (0.0.38): each note of the frames `r` of `ch` (sampled at `rate` Hz), found as
/// `Audio to MIDI` finds them ([`segments`]), moved by whole semitones to the nearest tone of the scale `mask` on `root`
/// ([`snap_key`]); what lies between notes, and a note already on the scale, stays as it was. Whether anything moved.
pub fn tune(ch: &mut [Vec<f32>], r: Range<usize>, rate: u32, root: u8, mask: u16) -> bool {
    let n = ch.first().map_or(0, Vec::len);
    let r = r.start.min(n)..r.end.min(n);
    if r.is_empty() || rate == 0 {
        return false;
    }
    let part = |c: &Vec<f32>| -> std::sync::Arc<[f32]> { c[r.clone()].into() };
    let range = SampleData {
        sample_rate: rate,
        left: part(&ch[0]),
        right: ch.get(1).map(part),
        meta: Default::default(),
    };
    let mono: Vec<f32> = match &range.right {
        Some(right) => (range.left.iter().zip(right.iter()))
            .map(|(l, r)| 0.5 * (l + r))
            .collect(),
        None => range.left.to_vec(),
    };
    let readings = pitch_track(&mono, rate as f32, HOP);
    let onsets = honeydew_audio::slicer::detect(&range, ONSETS);
    let min_frames = (MIN_SECONDS * f64::from(rate)).round() as usize;
    let mut moved = false;
    for (start, end, key, _) in segments(&readings, &onsets, min_frames) {
        let by = i32::from(snap_key(key, root, mask)) - i32::from(key);
        if by != 0 {
            let at = r.start + start..(r.start + end).min(r.end);
            pitch_shift(ch, at, f64::from(by), rate);
            moved = true;
        }
    }
    moved
}

/// Puts `events`, the notes of audio clip `r`, on a new MiniSynth channel at the end, in a clip placed as `r` is.
/// Returns the new clip, or `None` (nothing changed) with no notes or no clip.
pub fn add_channel(song: &mut Song, r: ClipRef, events: Vec<Event>) -> Option<ClipRef> {
    if events.is_empty() {
        return None;
    }
    let audio = crate::ui::clips::find(song, r)?.clone();
    let visible = audio.visible_ticks() / f64::from(PPQ);
    // The audio's loop, else (none set) the sample's length, else what shows.
    let loop_beats = match audio.loop_ticks() {
        Some(_) => audio.loop_len_beats,
        None if audio.file.source_len_beats > 0.0 => audio.file.source_len_beats,
        None => visible,
    };
    // Only what the loop holds plays.
    let end = loop_beats * f64::from(PPQ);
    let events: Vec<Event> = (events.into_iter())
        .filter(|e| f64::from(e.pos()) < end)
        .collect();
    if events.is_empty() || end < 1.0 {
        return None;
    }
    let at = song.channels.len();
    song.add_channel(ChannelKind::Synth(SynthKind::MiniSynth));
    let channel = song.channels.get_mut(at)?;
    let lane = channel.lanes.first_mut()?;
    let clip = lane.add_clip(audio.start_tick, loop_beats);
    clip.visible_len_beats = visible;
    clip.offset_beats = audio.offset_beats;
    clip.events = events;
    let id = clip.id;
    Some(ClipRef {
        channel: at,
        lane: 0,
        id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(frame: usize, hz: f32) -> PitchReading {
        PitchReading {
            frame,
            hz,
            rms: 0.3,
        }
    }

    #[test]
    fn readings_make_notes_a_blip_is_smoothed_and_a_transient_splits() {
        // A4 for 10 readings (one odd one inside), silence, then E5 for 10 with a transient in the middle.
        let mut readings: Vec<PitchReading> = (0..10).map(|i| reading(i * HOP, 440.0)).collect();
        readings[4].hz = 466.0;
        readings.extend((10..14).map(|i| reading(i * HOP, 0.0)));
        readings.extend((14..24).map(|i| reading(i * HOP, 659.3)));
        let notes = segments(&readings, &[19 * HOP], 2 * HOP);
        let keys: Vec<(usize, usize, u8)> = notes.iter().map(|n| (n.0, n.1, n.2)).collect();
        assert_eq!(
            keys,
            [
                (0, 10 * HOP, 69),
                (14 * HOP, 19 * HOP, 76),
                (19 * HOP, 24 * HOP, 76)
            ]
        );
        // Too short, or too quiet: none.
        assert!(segments(&readings[..2], &[], 3 * HOP).is_empty());
        let quiet: Vec<_> = (0..10)
            .map(|i| PitchReading {
                rms: 1e-4,
                ..reading(i * HOP, 440.0)
            })
            .collect();
        assert!(segments(&quiet, &[], HOP).is_empty());
    }

    #[test]
    fn louder_is_faster_and_a_note_lands_where_it_sounds() {
        assert!(velocity(0.9) > velocity(0.1));
        assert_eq!(velocity(1.0), 255);
        assert_eq!(velocity(1e-6), MIN_VELOCITY as u8);
        assert_eq!(key(440.0), Some(69));
        assert_eq!(key(0.0), None);
        // A tone from 0.5 s to 1.5 s at 120 BPM (24000 frames a beat): a note from beat 1, 2 beats long.
        let rate = 48_000u32;
        let left: Vec<f32> = (0..96_000)
            .map(|i| match i {
                24_000..72_000 => 0.5 * (std::f32::consts::TAU * 220.0 * i as f32 / 48_000.0).sin(),
                _ => 0.0,
            })
            .collect();
        let sample = SampleData {
            sample_rate: rate,
            left: left.into(),
            right: None,
            meta: Default::default(),
        };
        let wave = Wave {
            frames: 96_000,
            per_beat: 24_000.0,
            reversed: false,
        };
        let events = notes(&sample, wave);
        let [
            Event::Note {
                pos,
                len_beats,
                key,
                ..
            },
        ] = events[..]
        else {
            panic!("one note: {events:?}");
        };
        assert_eq!(key, 57);
        assert!((i64::from(pos) - i64::from(PPQ)).abs() <= 16, "{pos}");
        assert!((len_beats - 2.0).abs() < 0.15, "{len_beats}");
    }

    #[test]
    fn tune_to_scale_moves_an_off_scale_note_to_the_nearest_tone_and_keeps_the_rest() {
        let rate = 48_000u32;
        let tone = |hz: f32, n: usize| -> Vec<f32> {
            (0..n)
                .map(|i| 0.5 * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin())
                .collect()
        };
        let median = |x: &[f32]| {
            let mut hz: Vec<f32> = (pitch_track(x, rate as f32, HOP).into_iter())
                .map(|r| r.hz)
                .filter(|&h| h > 0.0)
                .collect();
            hz.sort_by(f32::total_cmp);
            hz[hz.len() / 2]
        };
        let major = crate::song::scales::SCALE_MASKS[0];
        // A#4 (key 70) in C major: A4 and B4 are as near; the lower wins.
        let mut ch = vec![tone(466.16, rate as usize)];
        assert!(tune(&mut ch, 0..rate as usize, rate, 0, major));
        let hz = median(&ch[0][4_800..43_200]);
        assert!((hz - 440.0).abs() < 440.0 * 0.02, "{hz}");
        // A4 is in the scale: nothing moves.
        let a4 = vec![tone(440.0, rate as usize)];
        let mut same = a4.clone();
        assert!(!tune(&mut same, 0..rate as usize, rate, 0, major));
        assert_eq!(same, a4);
    }
}
