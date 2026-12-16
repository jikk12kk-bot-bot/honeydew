//! A channel's pad sampler: the kit built from the channel's `DrumKit`, and its drum lanes' hits as prepared actions,
//! through the rack's note effects when it has any (issue #40). The engine renders a kit before the
//! channel's instruments, so the rack's modules run on the pads' audio.

use std::collections::VecDeque;

use honeydew_audio::ProcessContext;
use honeydew_audio::drums::{DEFAULTS, Pad, PadSampler, hit_pitch};
use honeydew_audio::mixer::{OwnedStereoBuffer, SendDelay, level_gain, send_param};
use honeydew_audio::note_effects::{NoteEffectModule, NoteEffectTrace, humanizer};
use honeydew_audio::playback::PlaybackChannel;
use honeydew_audio::sequencer::{InputNoteEvent, NoteKind, sort_note_events};

use super::EngineError;
use super::prepare::{Action, ScheduledAction, add_traces, beat_frame, note_effect, note_rack};
use crate::audio_bridge::playing_clips;
use crate::sample_cache::SampleCache;
use crate::song::{DrumGrid, DrumKit, Event, LaneKind, PPQ, Song};

/// A channel's pads as the engine plays them.
pub(super) struct Kit {
    pub sampler: PadSampler,
    /// Its channel is out of the mix (Mute, Solo): the pads that play into another channel are silent too.
    pub out: bool,
    /// Its channel.
    channel: usize,
    /// Per pad, its slot's `LINk` id, which a negative instance names.
    ids: Vec<u32>,
    /// Per pad, the channel whose buffer it plays into: its send target, else its own channel.
    outputs: Vec<usize>,
    /// Per pad, its output's peak (L, R) over the last block: the drum strips' meters.
    peaks: Vec<[f32; 2]>,
    /// One block of one pad, before it is added into its output.
    scratch: OwnedStereoBuffer,
    /// Per pad, the positions of its own rack's effects among its channel's ([`Self::set_pad_effects`]).
    pad_effects: Vec<std::ops::Range<usize>>,
    /// Per pad, its sends (`HDPs`), past its own rack, beside its output.
    sends: Vec<Vec<PadSend>>,
    /// The pad sidechains on its pads ([`Self::key_pad`]): (the pad, the keyed channel, its key slot).
    pad_keys: Vec<(usize, usize, usize)>,
    /// Per pad with a rack of its own, its delay compensation: every such pad waits for the latest of them
    /// ([`Self::plan`]), so the pads keep together whatever their racks look ahead.
    delays: Vec<Option<SendDelay>>,
}

/// Pad `pad`'s block (`sound`, left and right) into the key slots of the channels it keys alone (`keys`, a kit's
/// [`Kit::key_pad`]s).
fn tap_pad_keys(
    keys: &[(usize, usize, usize)],
    pad: usize,
    processors: &mut [PlaybackChannel],
    sound: [&[f32]; 2],
) {
    for &(_, keyed, slot) in keys.iter().filter(|key| key.0 == pad) {
        if let Some(channel) = processors.get_mut(keyed) {
            channel.take_key(slot, sound[0], sound[1]);
        }
    }
}

/// The key slot a pad sidechain fills in its keyed channel ([`PlaybackChannel::take_key`]), apart from every channel
/// index: drum channel `source`'s pad `pad`.
pub(super) fn pad_key_slot(source: usize, pad: usize) -> usize {
    (1 << 24) + (source << 12) + pad
}

/// One send of a pad: into channel `target`'s buffer (its id `id`), at `level` by the channel Level law, while
/// `enabled` > 0.5. Slot params 0x1000 / 0x2000 + `id` set them, as a channel's send params do.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PadSend {
    target: usize,
    id: i32,
    enabled: f32,
    level: f32,
}

impl Kit {
    /// Slot param `index` of the slot with id `id`; an unknown slot or index is ignored.
    pub fn set_slot_param(&mut self, id: u32, index: i32, value: f32) {
        let pad = self.ids.iter().position(|&slot| slot == id);
        if let (Some(pad), Some((target, level))) = (pad, send_param(index)) {
            let sends = self.sends.get_mut(pad).into_iter().flatten();
            for send in sends.filter(|send| send.id == target) {
                match level {
                    true => send.level = value,
                    false => send.enabled = value,
                }
            }
            return;
        }
        if let (Some(pad), Ok(index)) = (pad, usize::try_from(index)) {
            self.sampler.set_param(pad, index, value);
        }
    }

    /// Setting `key` of the slot with id `id` ([`super::settings::SLOT_REVERSE`], [`super::settings::SLOT_OVERLAP`]:
    /// on above 0; [`super::settings::SLOT_CUT_GROUP`]: the group). An unknown slot or key is ignored.
    pub fn set_slot_setting(&mut self, id: u32, key: u32, value: f32) {
        let Some(pad) = self.ids.iter().position(|&slot| slot == id) else {
            return;
        };
        match key {
            super::settings::SLOT_REVERSE => self.sampler.set_reverse(pad, value > 0.0),
            super::settings::SLOT_OVERLAP => self.sampler.set_overlap(pad, value > 0.0),
            super::settings::SLOT_CUT_GROUP => self
                .sampler
                .set_cut_group(pad, value.clamp(0.0, 255.0) as u8),
            _ => {}
        }
    }

    /// Per pad, the positions of its own rack's effects among its channel's, after the channel's own rack's
    /// ([`PlaybackChannel::chain`]): the pad runs them on its sound alone; its delay compensation up to `capacity`
    /// − 1 frames (`SendDelay::with_capacity`).
    pub fn set_pad_effects(&mut self, runs: Vec<std::ops::Range<usize>>, capacity: usize) {
        self.delays = (runs.iter())
            .map(|run| (!run.is_empty()).then(|| SendDelay::with_capacity(capacity)))
            .collect();
        self.pad_effects = runs;
    }

    /// Works the pads' delay compensation out now, from their racks' latencies (in `processors`, its channel's): each
    /// pad delayed up to the latest. Returns that latency, frames, which the channels the pads play into wait for.
    /// Allocates nothing.
    pub fn plan(&mut self, processors: &[PlaybackChannel]) -> usize {
        let Some(channel) = processors.get(self.channel) else {
            return 0;
        };
        let latency = |run: &std::ops::Range<usize>| channel.effects_latency(run.clone());
        let latest = self.pad_effects.iter().map(latency).max().unwrap_or(0);
        for (run, delay) in self.pad_effects.iter().zip(&mut self.delays) {
            if let Some(delay) = delay {
                delay.set(latest - latency(run));
            }
        }
        latest
    }

    /// The channels its pads play into, sends included: those that wait for [`Self::plan`]'s latency.
    pub fn targets(&self) -> impl Iterator<Item = usize> + '_ {
        let sends = self.sends.iter().flatten().map(|send| send.target);
        self.outputs.iter().copied().chain(sends)
    }

    /// The pad of the slot with id `id`.
    pub fn pad_of(&self, id: u32) -> Option<usize> {
        self.ids.iter().position(|&other| other == id)
    }

    /// Keys channel `keyed`'s key slot `slot` from pad `pad` alone, past its own rack.
    pub fn key_pad(&mut self, pad: usize, keyed: usize, slot: usize) {
        self.pad_keys.push((pad, keyed, slot));
    }

    /// Adds one block of every pad, through its own rack's effects (in `processors`, its channel's), into its output
    /// channel's buffer, before that channel's rack runs, and keeps its peak. A pad with a send target (`LINk`@10 ≥ 0)
    /// skips its own channel entirely (rack, strip and sends) but for its channel being out of the mix ([`Self::out`]).
    /// Its own sends (`HDPs`) add it, past its rack, into their targets' buffers too, while its channel is in the mix.
    pub fn render(
        &mut self,
        buffers: &mut [OwnedStereoBuffer],
        processors: &mut [PlaybackChannel],
        context: ProcessContext,
    ) {
        for (pad, &output) in self.outputs.iter().enumerate() {
            let frames = buffers[output].left.len().min(self.scratch.left.len());
            let (left, right) = (
                &mut self.scratch.left[..frames],
                &mut self.scratch.right[..frames],
            );
            left.fill(0.0);
            right.fill(0.0);
            self.sampler.process(pad, left, right);
            if self.out && output != self.channel {
                self.peaks[pad] = [0.0; 2];
                // A sidechain hears its source whatever the source's strip does.
                tap_pad_keys(&self.pad_keys, pad, processors, [&*left, &*right]);
                continue;
            }
            // Its own rack: a failed effect leaves the sound as it is, as a missing one does.
            if let (Some(run), Some(effects)) = (
                self.pad_effects.get(pad).filter(|run| !run.is_empty()),
                processors.get_mut(self.channel),
            ) {
                let _ = effects.process_effects(run.clone(), left, right, context);
            }
            if let Some(Some(delay)) = self.delays.get_mut(pad) {
                delay.delay_in_place(left, right);
            }
            tap_pad_keys(&self.pad_keys, pad, processors, [&*left, &*right]);
            let mut peak = [0.0_f32; 2];
            let buffer = &mut buffers[output];
            let out = buffer.left.iter_mut().zip(buffer.right.iter_mut());
            for ((l, r), (pl, pr)) in out.zip(left.iter().zip(right.iter())) {
                (*l, *r) = (*l + pl, *r + pr);
                peak = [peak[0].max(pl.abs()), peak[1].max(pr.abs())];
            }
            self.peaks[pad] = peak;
            if self.out {
                continue;
            }
            let sends = self.sends.get(pad).into_iter().flatten();
            for send in sends.filter(|send| send.enabled > 0.5) {
                let gain = level_gain(send.level);
                let Some(target) = buffers.get_mut(send.target).filter(|_| gain > 0.0) else {
                    continue;
                };
                let out = target.left.iter_mut().zip(target.right.iter_mut());
                for ((l, r), (pl, pr)) in out.zip(left.iter().zip(right.iter())) {
                    (*l, *r) = (*l + gain * pl, *r + gain * pr);
                }
            }
        }
    }

    /// Takes over `old`, the kit of the same channel in the engine this one replaces (an edit while playing): each pad
    /// gets the voices of `old`'s pad with its slot id, and in `held` what the sequencer held of it (`old_held`), so a
    /// sounding voice plays on from its frame with the pad's sample and send target as they are now. A slot `old` has
    /// and this kit has not is destroyed: its voices stop at once. Allocates nothing.
    pub fn adopt(&mut self, old: &Kit, held: &mut [u8], old_held: &[u8]) {
        let from = |pad: usize| old.ids.iter().position(|&id| id == self.ids[pad]);
        self.sampler.adopt(&old.sampler, from);
        for (pad, held) in held.iter_mut().enumerate() {
            if let Some(count) = from(pad).and_then(|from| old_held.get(from)) {
                *held = *count;
            }
        }
    }

    /// The last block's peak (L, R) of the slot with id `id`, 0 for an unknown slot.
    pub fn peak(&self, id: u32) -> [f32; 2] {
        let pad = self.ids.iter().position(|&slot| slot == id);
        pad.map_or([0.0; 2], |pad| self.peaks[pad])
    }
}

/// The kit of channel `channel`, `None` without slots. Slot `i` is pad `i`. A slot plays what `samples` holds for it
/// (its file, a built-in one-shot, or nothing), with its `STR1` stretch and pitch already rendered by the cache, or
/// streaming in. The pads start at the default params: the engine's initial table sets the slot's own, through the
/// same check as every other write, so a hostile value never reaches a voice. A send target that names no channel
/// plays into the kit's own channel.
pub(super) fn build(
    song: &Song,
    channel: usize,
    sample_rate: f32,
    samples: &SampleCache,
) -> Option<Kit> {
    let kit = (song.channels[channel].drum_kit.as_ref()).filter(|kit| !kit.slots.is_empty())?;
    let pads = (kit.slots.iter().enumerate())
        .map(|(index, slot)| Pad {
            sample: samples.pad_sample(slot),
            params: DEFAULTS,
            note: kit.pad_note(index),
            reverse: slot.file.reverse,
            cut_group: slot.cut_group,
            overlap: slot.file.overlapping_voices,
        })
        .collect();
    let output = |target: i32| {
        let targets = song.channels.iter().position(|other| other.id == target);
        targets.filter(|_| target >= 0).unwrap_or(channel)
    };
    let count = kit.slots.len();
    // A send to no channel, its own channel or one named already is left out.
    let sends = (kit.slots.iter())
        .map(|slot| {
            let mut sends: Vec<PadSend> = Vec::new();
            for send in &slot.file.sends {
                let id = send.target_channel_id;
                let target = song.channels.iter().position(|other| other.id == id);
                if let Some(target) = target.filter(|&t| t != channel)
                    && !sends.iter().any(|s| s.target == target)
                {
                    sends.push(PadSend {
                        target,
                        id,
                        enabled: send.enabled,
                        level: send.level,
                    });
                }
            }
            sends
        })
        .collect();
    Some(Kit {
        sampler: PadSampler::new(pads, sample_rate),
        out: false,
        channel,
        ids: kit.slots.iter().map(|slot| slot.file.id).collect(),
        outputs: (kit.slots.iter())
            .map(|slot| output(slot.file.send_target))
            .collect(),
        peaks: vec![[0.0; 2]; count],
        scratch: OwnedStereoBuffer {
            left: vec![0.0; super::BLOCK_FRAMES],
            right: vec![0.0; super::BLOCK_FRAMES],
        },
        pad_effects: Vec::new(),
        sends,
        pad_keys: Vec::new(),
        delays: Vec::new(),
    })
}

/// The hits of `channel`'s drum lanes as actions for its kit: velocity a/255, pan b/255, pitch from the value, at the
/// hit's tick plus its slot's beat offset (clamped at 0, truncated to a tick); its Repeat hits; on a notes lane, the
/// note-off its length ends at (a step lane's hit holds for its step instead, `hold`); on a step lane, each pad's cover from its first hit in the clip to the clip's end, for
/// A re-sync. Playback adds no swing: it already moved the stored ticks; only Repeat spacing reads it. Anything past
/// `end_beat` (a hostile beat offset) is dropped. With note effects in the rack the hits pass them first
/// ([`through`]), each note effect that ran leaving its trace in `traces`; without, the actions are as they always were.
pub(super) fn hits(
    song: &Song,
    channel: usize,
    end_beat: f64,
    sample_rate: f32,
    tempo_bpm: f32,
    actions: &mut Vec<ScheduledAction>,
    traces: &mut Vec<(usize, NoteEffectTrace)>,
) -> Result<(), EngineError> {
    let played = played(song, channel, end_beat, sample_rate, tempo_bpm, traces)?;
    let mut prepared = Vec::with_capacity(played.len());
    for (beat, action) in played {
        if beat > end_beat {
            continue;
        }
        let frame = beat_frame(beat, sample_rate, tempo_bpm)?;
        prepared.push(ScheduledAction {
            frame,
            channel,
            action,
        });
    }
    // A note-off before a hit at the same frame, so a hit right after a note-off still sounds.
    prepared.sort_by_key(|action| (action.frame, matches!(action.action, Action::Hit { .. })));
    actions.extend(prepared);
    Ok(())
}

/// A drum hit on its way through the note effects: a note of its pad's key, with the hit's pan byte, Pitch value and,
/// on a notes lane, the beat of its note-off.
#[derive(Clone, Copy)]
struct Strike {
    beat: f64,
    key: u8,
    velocity: u8,
    pan: u8,
    value: u16,
    off: Option<f64>,
    /// A step hit's length in beats, after which its voice releases by itself; 0 for none.
    hold: f64,
    /// The pad's own key when a note effect in the pad's own rack made this note: it then plays its pad alone,
    /// pitched by its key's distance from this in semitones, as a piano roll's note plays an instrument.
    base: Option<u8>,
    /// The pad it was hit on.
    pad: usize,
}

/// A step hit's `hold` beats as output frames at `tempo_bpm`, 0 for none (and for anything that is no length).
fn hold_frames(hold: f64, sample_rate: f32, tempo_bpm: f32) -> u32 {
    let frames = (hold * 60.0 * f64::from(sample_rate) / f64::from(tempo_bpm)).round();
    if frames.is_finite() && frames >= 1.0 {
        frames.min(f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// [`hits`] by beat, in the order they were made, before `end_beat` drops what is past it.
pub(super) fn played(
    song: &Song,
    channel: usize,
    end_beat: f64,
    sample_rate: f32,
    tempo_bpm: f32,
    traces: &mut Vec<(usize, NoteEffectTrace)>,
) -> Result<Vec<(f64, Action)>, EngineError> {
    let Some(kit) = &song.channels[channel].drum_kit else {
        return Ok(Vec::new());
    };
    // The channel's own rack's note effects, and per pad its own rack's.
    let rack = &song.channels[channel].rack;
    let note_effects = |pad: Option<u32>| {
        (rack.chain(pad))
            .filter(|module| (47..=51).contains(&module.type_id))
            .map(|module| note_effect(song, channel, module, end_beat))
            .collect::<Result<Vec<_>, _>>()
    };
    let effects = note_effects(None)?;
    let own = (kit.slots.iter())
        .map(|slot| note_effects(Some(slot.file.id)))
        .collect::<Result<Vec<_>, _>>()?;
    let ppq = f64::from(PPQ);
    let mut prepared = Vec::new();
    let mut struck = Vec::new();
    let lanes = song.channels[channel].lanes.iter();
    for lane in lanes.filter(|lane| lane.kind == LaneKind::Drums) {
        let notes_lane = lane.grid == DrumGrid::Notes;
        let swing = if notes_lane { 0.0 } else { lane.swing };
        for clip in playing_clips(lane) {
            let clip_start = f64::from(clip.start_tick) / ppq;
            let clip_end = (f64::from(clip.start_tick) + clip.visible_ticks()) / ppq;
            // A step lane's pads with their first hit in the clip, which covers them to its end.
            let mut first: Vec<(usize, f64)> = Vec::new();
            for (tick, event) in clip.events_in_song_range(0, (end_beat * ppq).ceil() as u64) {
                let Event::Drum {
                    len_beats,
                    pad,
                    velocity,
                    pan,
                    value,
                    repeat,
                    ..
                } = *event
                else {
                    continue;
                };
                let Some(slot) = kit.slot_on_pad(usize::from(pad)) else {
                    continue;
                };
                let pad = usize::from(pad);
                let pos = tick as f64 / ppq;
                let offset = Some(slot.file.beat_offset).filter(|offset| offset.is_finite());
                let hit_tick = (tick as f64 + offset.unwrap_or(0.0) * ppq).max(0.0).trunc();
                let held = notes_lane && len_beats.is_finite() && len_beats > 0.0;
                let off = held.then(|| (pos + len_beats).min(clip_end));
                // @18 is signed: r ≥ 1 extra hits across the (swung) sixteenth, ignoring the beat offset.
                let r = f64::from((repeat as i8).max(0));
                let even = ((4.0 * pos) as u64).is_multiple_of(2);
                let sixteenth = 0.25 + if even { swing / 8.0 } else { -swing / 8.0 };
                // A step hit lasts its (swung) step, a Repeat hit to the next one, then its pad's Release.
                let step = sixteenth * 4.0 / f64::from(song.time_sig.steps_per_beat());
                let gap = if r > 0.0 { sixteenth / (r + 1.0) } else { step };
                let start = (hit_tick / ppq).max(clip_start);
                let repeats: Vec<f64> = (1..=r as u32)
                    .map(|k| (pos + sixteenth * f64::from(k) / (r + 1.0)).max(clip_start))
                    .collect();
                let hold = |beat: f64| match notes_lane || velocity == 0 {
                    true => 0.0,
                    false => (beat + gap).min(clip_end) - beat,
                };
                // A silent hit, or one on a pad with no key, is no note: it plays as it is.
                let rack = !effects.is_empty() || own.get(pad).is_some_and(|own| !own.is_empty());
                match kit.pad_note(pad).filter(|_| rack && velocity > 0) {
                    Some(key) => {
                        let strike = |beat, off| Strike {
                            beat,
                            key,
                            velocity,
                            pan,
                            value,
                            off,
                            hold: hold(beat),
                            base: None,
                            pad,
                        };
                        struck.push(strike(start, off));
                        struck.extend(repeats.iter().map(|&beat| strike(beat, None)));
                    }
                    None => {
                        let hit = |beat, held| Action::Hit {
                            pad,
                            velocity: f32::from(velocity) / 255.0,
                            pan: f32::from(pan) / 255.0,
                            pitch: hit_pitch(value),
                            held,
                            hold: hold_frames(hold(beat), sample_rate, tempo_bpm),
                        };
                        prepared.push((start, hit(start, held)));
                        prepared.extend(repeats.iter().map(|&beat| (beat, hit(beat, false))));
                        prepared.extend(off.map(|off| (off, Action::PadOff { pad })));
                    }
                }
                if !notes_lane && !first.iter().any(|&(p, _)| p == pad) {
                    first.push((pad, start));
                }
            }
            for (pad, beat) in first {
                prepared.push((beat, Action::StepCover { pad, on: true }));
                prepared.push((clip_end, Action::StepCover { pad, on: false }));
            }
        }
    }
    if !struck.is_empty() {
        let args = (song, channel, end_beat, sample_rate, tempo_bpm);
        let struck = own_racks(args, own, struck, traces)?;
        prepared.extend(through(args, kit, effects, struck, traces)?);
    }
    Ok(prepared)
}

/// Per channel, the notes the pads' MIDI sends (`HDPm`) send it over the song (to `end_beat`): each hit of a pad with
/// a key ([`DrumKit::pad_note`]) in its playing clips, and its Repeat hits, as a note of that key at the hit's beat
/// (plus its slot's beat offset) and velocity, lasting to its note-off on a notes lane, else a sixteenth. A silent hit
/// is none. A send to no channel, the master, its own channel or a target named already is left out.
pub(super) fn pad_notes(song: &Song, end_beat: f64) -> Vec<Vec<InputNoteEvent>> {
    let mut notes = vec![Vec::new(); song.channels.len()];
    let ppq = f64::from(PPQ);
    let tick = 1.0 / ppq;
    for (channel, ch) in song.channels.iter().enumerate() {
        let Some(kit) = &ch.drum_kit else {
            continue;
        };
        // Per pad, the channels its MIDI sends go to.
        let targets: Vec<Vec<usize>> = (kit.slots.iter())
            .map(|slot| {
                let mut targets = Vec::new();
                for send in slot.file.midi_sends.iter().filter(|s| s.enabled) {
                    let id = send.target_channel_id;
                    let target = song.channels.iter().position(|c| c.id == id);
                    if let Some(t) = target.filter(|&t| t != 0 && t != channel)
                        && !targets.contains(&t)
                    {
                        targets.push(t);
                    }
                }
                targets
            })
            .collect();
        if targets.iter().all(Vec::is_empty) {
            continue;
        }
        for lane in ch.lanes.iter().filter(|lane| lane.kind == LaneKind::Drums) {
            let notes_lane = lane.grid == DrumGrid::Notes;
            let swing = if notes_lane { 0.0 } else { lane.swing };
            for clip in playing_clips(lane) {
                let clip_end = (f64::from(clip.start_tick) + clip.visible_ticks()) / ppq;
                for (at, event) in clip.events_in_song_range(0, (end_beat * ppq).ceil() as u64) {
                    let Event::Drum {
                        len_beats,
                        pad,
                        velocity,
                        repeat,
                        ..
                    } = *event
                    else {
                        continue;
                    };
                    let pad = usize::from(pad);
                    let (Some(slot), Some(key), Some(to)) =
                        (kit.slot_on_pad(pad), kit.pad_note(pad), targets.get(pad))
                    else {
                        continue;
                    };
                    if to.is_empty() || velocity == 0 {
                        continue;
                    }
                    let pos = at as f64 / ppq;
                    let offset = Some(slot.file.beat_offset).filter(|offset| offset.is_finite());
                    let beat = (at as f64 + offset.unwrap_or(0.0) * ppq).max(0.0).trunc() / ppq;
                    let held = notes_lane && len_beats.is_finite() && len_beats > 0.0;
                    let off = held.then(|| (pos + len_beats).min(clip_end));
                    let r = f64::from((repeat as i8).max(0));
                    let even = ((4.0 * pos) as u64).is_multiple_of(2);
                    let sixteenth = 0.25 + if even { swing / 8.0 } else { -swing / 8.0 };
                    let repeat_at = |k: u32| pos + sixteenth * f64::from(k) / (r + 1.0);
                    let repeats = (1..=r as u32).map(|k| (repeat_at(k), None));
                    for (beat, off) in std::iter::once((beat, off)).chain(repeats) {
                        if beat > end_beat {
                            continue;
                        }
                        let off: f64 = off.unwrap_or(beat + 0.25).max(beat + tick);
                        for &t in to {
                            notes[t].push(InputNoteEvent::on(beat, i16::from(key), velocity));
                            notes[t].push(InputNoteEvent::off(off, i16::from(key)));
                        }
                    }
                }
            }
        }
    }
    for events in &mut notes {
        sort_note_events(events);
    }
    notes
}

/// `hits` as note events for note effects, each note tagged with its hit's place + 1 ([`InputNoteEvent::tag`]): a hit
/// lasts to its note-off on a notes lane, else a sixteenth.
fn tagged_input(hits: &[Strike], tick: f64) -> Vec<InputNoteEvent> {
    let mut input = Vec::with_capacity(2 * hits.len());
    for (s, tag) in hits.iter().zip(1..) {
        let off = s.beat + input_length(s, tick);
        let pan = f32::from(s.pan) / 255.0;
        let on = InputNoteEvent::on(s.beat, i16::from(s.key), s.velocity).with_pan(pan);
        input.push(on.with_tag(tag));
        input.push(InputNoteEvent::off(off, i16::from(s.key)).with_tag(tag));
    }
    sort_note_events(&mut input);
    input
}

/// How long hit `s` lasts as a note through note effects: to its note-off on a notes lane, else a sixteenth; a tick at
/// least.
fn input_length(s: &Strike, tick: f64) -> f64 {
    (s.off.unwrap_or(s.beat + 0.25) - s.beat).max(tick)
}

/// Whether a Humanizer of `effects` may change a note's length (0.0.25): then a step hit's hold follows its note's
/// length ([`stretches`]).
fn stretches_holds(effects: &[NoteEffectModule]) -> bool {
    let length = humanizer::LENGTH..=humanizer::BASE_LENGTH;
    effects.iter().any(|m| {
        m.type_id == 49
            && (humanizer::changes_length(&m.params)
                || m.changes.iter().any(|c| length.contains(&c.1)))
    })
}

/// Per event of `output`, for a note-on, how many times its hit's length (`input_length`) its note came out at (its
/// note-off found as [`close`] finds it), from the hit its tag names; 1 for anything else.
fn stretches(output: &[InputNoteEvent], hits: &[Strike], tick: f64) -> Vec<f64> {
    let mut open: Vec<VecDeque<(u32, usize)>> = vec![VecDeque::new(); 128];
    let mut factors = vec![1.0; output.len()];
    for (i, event) in output.iter().enumerate() {
        let Some(key) = usize::try_from(event.pitch).ok().filter(|&k| k < 128) else {
            continue;
        };
        if event.kind == NoteKind::Off {
            let Some((tag, at)) = close(&mut open[key], event.tag) else {
                continue;
            };
            if let Some(hit) = tagged_from(hits, tag) {
                factors[at] = (event.beat - output[at].beat) / input_length(&hit, tick);
            }
        } else {
            open[key].push_back((event.tag, i));
        }
    }
    factors
}

/// The note a note-off tagged `tag` ends, of those open on its key (`open`, oldest first, with their tags): the
/// oldest with its tag, else (untagged, or none with its tag) the oldest. A hit the Randomizer moved past the next one
/// on its key still ends with its own note-off.
fn close<T>(open: &mut VecDeque<(u32, T)>, tag: u32) -> Option<(u32, T)> {
    let tagged = open.iter().position(|(t, _)| tag != 0 && *t == tag);
    let at = tagged.unwrap_or(0);
    open.remove(at)
}

/// The hit of [`tagged_input`]'s `hits` that a note tagged `tag` was made of; `None` for an untagged note.
fn tagged_from(hits: &[Strike], tag: u32) -> Option<Strike> {
    let index = usize::try_from(tag).ok()?.checked_sub(1)?;
    hits.get(index).copied()
}

/// The hits of each pad with note effects in its own rack (`racks`, per pad) through them, as [`through`] passes hits
/// through the channel's: each pad's alone, as notes of its key, a hit lasting to its note-off on a notes lane, else a
/// sixteenth. What comes out are the hits the channel's note effects then take, of the same pad: each at its note's
/// beat, key, velocity and pan (its pad pitched by the key's distance from the pad's own, [`Strike::base`]), with the Pitch value of the hit it passed as (one on its key and beat, in turn), else
/// of the latest hit on its key before it, and on a notes lane its note's note-off. The other hits pass as they are.
fn own_racks(
    (song, channel, end_beat, sample_rate, tempo_bpm): (&Song, usize, f64, f32, f32),
    racks: Vec<Vec<NoteEffectModule>>,
    struck: Vec<Strike>,
    traces: &mut Vec<(usize, NoteEffectTrace)>,
) -> Result<Vec<Strike>, EngineError> {
    let tick = 1.0 / f64::from(PPQ);
    let mut out = Vec::with_capacity(struck.len());
    let mut by_pad = vec![Vec::new(); racks.len()];
    for strike in struck {
        match by_pad.get_mut(strike.pad) {
            Some(hits) if !racks[strike.pad].is_empty() => hits.push(strike),
            _ => out.push(strike),
        }
    }
    for (effects, mut hits) in racks.into_iter().zip(by_pad) {
        let Some((pad, own_key)) = hits.first().map(|s| (s.pad, s.key)) else {
            continue;
        };
        hits.retain(|strike| strike.beat <= end_beat);
        // Each hit's notes carry its place here + 1 through the note effects (`InputNoteEvent::tag`).
        let tagged = hits.clone();
        let input = tagged_input(&tagged, tick);
        let mut traced = Vec::new();
        let stretch = stretches_holds(&effects);
        let output = (note_rack(song, effects, sample_rate)?)
            .process_events_traced(
                0.0,
                end_beat + 1.0,
                f64::from(tempo_bpm),
                &input,
                &mut traced,
            )
            .map_err(EngineError::Notes)?;
        add_traces(traces, channel, traced);
        let factors = match stretch {
            true => stretches(&output, &tagged, tick),
            false => vec![1.0; output.len()],
        };
        hits.sort_by(|a, b| a.key.cmp(&b.key).then(a.beat.total_cmp(&b.beat)));
        // Per key, the hits made whose note is still open, oldest first.
        let mut open = vec![VecDeque::new(); 128];
        let mut used = vec![false; hits.len()];
        for (event, factor) in output.into_iter().zip(factors) {
            let Some(key) = u8::try_from(event.pitch).ok().filter(|&k| k < 128) else {
                continue;
            };
            if event.kind == NoteKind::Off {
                if let Some((_, at)) = close(&mut open[usize::from(key)], event.tag) {
                    let made: &mut Strike = &mut out[at];
                    made.off = made.off.map(|_| event.beat);
                }
                continue;
            }
            // Every hit here is on the pad's own key: a note a note effect moved off it (Transpose, Chord, Arp,
            // the Randomizer's Pitch) still comes from the hit it passed as, and plays its pad, pitched. Its tag
            // names that hit, wherever a note effect moved it; an untagged note (the Arpeggiator's) is the hit's
            // on its beat, in turn, else the latest before it.
            let from = match tagged_from(&tagged, event.tag) {
                Some(hit) => Some(hit),
                None => {
                    let (at, latest) = (
                        hits.partition_point(|s| (s.key, s.beat) < (own_key, event.beat)),
                        hits.partition_point(|s| (s.key, s.beat) <= (own_key, event.beat)),
                    );
                    let turn = (at..latest).find(|&i| !used[i]);
                    if let Some(i) = turn {
                        used[i] = true;
                    }
                    turn.or(latest.checked_sub(1)).map(|i| hits[i])
                }
            };
            open[usize::from(key)].push_back((event.tag, out.len()));
            out.push(Strike {
                beat: event.beat,
                key,
                velocity: event.velocity,
                pan: (event.pan * 255.0).round().clamp(0.0, 255.0) as u8,
                value: from.map_or(Event::DEFAULT_PITCH, |s| s.value),
                off: from.and_then(|s| s.off),
                hold: from.map_or(0.0, |s| s.hold) * factor,
                base: Some(own_key),
                pad,
            });
        }
    }
    Ok(out)
}

/// Issue #40: `struck`, the hits of `channel` on pads with a key, pass the rack's
/// note effects (`effects`, every one in rack order, wherever it sits: the pads play before any module) as notes of
/// their pads' keys, as a live key does. A hit lasts to its note-off on a notes lane, else a sixteenth; notes on one key
/// that overlap pair their note-offs oldest first, as any notes through note effects do. What comes out plays every pad
/// on its key (a note on none is dropped), at its velocity and pan, taking the Pitch value and the note-off of the hit
/// it passed as (one on its key and beat, in turn), else of the latest hit on its key before it (none: centred, no
/// note-off). Transpose, Scale and the Randomizer's Pitch move a hit to another pad; a pad's own-rack note
/// ([`Strike::base`]) plays its own pad alone, pitched.
fn through(
    (song, channel, end_beat, sample_rate, tempo_bpm): (&Song, usize, f64, f32, f32),
    kit: &DrumKit,
    effects: Vec<NoteEffectModule>,
    mut struck: Vec<Strike>,
    traces: &mut Vec<(usize, NoteEffectTrace)>,
) -> Result<Vec<(f64, Action)>, EngineError> {
    let tick = 1.0 / f64::from(PPQ);
    // What is past the end is dropped anyway; the rest, note-offs included, ends before end + 1.
    struck.retain(|strike| strike.beat <= end_beat);
    let tagged = struck.clone();
    let input = tagged_input(&tagged, tick);
    let mut traced = Vec::new();
    let stretch = stretches_holds(&effects);
    let output = (note_rack(song, effects, sample_rate)?)
        .process_events_traced(
            0.0,
            end_beat + 1.0,
            f64::from(tempo_bpm),
            &input,
            &mut traced,
        )
        .map_err(EngineError::Notes)?;
    add_traces(traces, channel, traced);
    let factors = match stretch {
        true => stretches(&output, &tagged, tick),
        false => vec![1.0; output.len()],
    };
    struck.sort_by(|a, b| a.key.cmp(&b.key).then(a.beat.total_cmp(&b.beat)));
    let pads = |key| (0..kit.slots.len()).filter(move |&pad| kit.pad_note(pad) == Some(key));
    // The pads a note on `key` plays: a pad's own-rack note ([`Strike::base`]) its own pad alone, else every pad on
    // the key.
    let targets = |key, from: Option<Strike>| -> Vec<usize> {
        match from.filter(|s| s.base.is_some()) {
            Some(s) => vec![s.pad],
            None => pads(key).collect(),
        }
    };
    // Per key, the pads each note sounding there plays when its note-off releases them (none: it rings), oldest
    // first.
    let mut open: Vec<VecDeque<(u32, Vec<usize>)>> = vec![VecDeque::new(); 128];
    let mut used = vec![false; struck.len()];
    let mut played = Vec::new();
    for (event, factor) in output.into_iter().zip(factors) {
        let key = event.pitch as u8;
        if event.kind == NoteKind::Off {
            if let Some((_, released)) = close(&mut open[usize::from(key)], event.tag) {
                played.extend(
                    released
                        .into_iter()
                        .map(|pad| (event.beat, Action::PadOff { pad })),
                );
            }
            continue;
        }
        // The hit it passed as: the one its tag names, wherever a note effect moved it (the Randomizer's Time, a hair
        // early, found none before it and played the first hit with no step: ringing its whole sample). An untagged
        // note (the Arpeggiator's) is the hit's on its key and beat, in turn, else the latest before it there.
        let from = match tagged_from(&tagged, event.tag) {
            Some(hit) => Some(hit),
            None => {
                let (at, latest) = (
                    struck.partition_point(|s| (s.key, s.beat) < (key, event.beat)),
                    struck.partition_point(|s| (s.key, s.beat) <= (key, event.beat)),
                );
                let turn = (at..latest).find(|&i| !used[i]);
                if let Some(i) = turn {
                    used[i] = true;
                }
                let from = turn.or(latest.checked_sub(1)).map(|i| struck[i]);
                from.filter(|s| s.key == key)
            }
        };
        let held = from.is_some_and(|s| s.off.is_some());
        let to = targets(key, from);
        let releases = if held { to.clone() } else { Vec::new() };
        open[usize::from(key)].push_back((event.tag, releases));
        let mut pitch = hit_pitch(from.map_or(Event::DEFAULT_PITCH, |s| s.value));
        // A pad's own-rack note: its semitones from the pad's key, as far as the sampler goes (±4 octaves).
        if let Some(base) = from.and_then(|s| s.base) {
            let semitones = (f32::from(key) - f32::from(base)).clamp(-48.0, 48.0);
            pitch *= (semitones / 12.0).exp2();
        }
        let hold = hold_frames(
            from.map_or(0.0, |s| s.hold) * factor,
            sample_rate,
            tempo_bpm,
        );
        let hit = |pad| Action::Hit {
            pad,
            velocity: f32::from(event.velocity) / 255.0,
            pan: event.pan,
            pitch,
            held,
            hold,
        };
        played.extend(to.into_iter().map(|pad| (event.beat, hit(pad))));
    }
    Ok(played)
}
