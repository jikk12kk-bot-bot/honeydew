//! Live keys: keyboard, MIDI and pad notes enter the channel's note path. On a notes lane they are routed exactly like
//! sequenced notes: the pads get them as played, each instrument through the note effects above it. Off one (drums,
//! automation, audio) they go once, after every note effect, to the pads and every instrument (there is no
//! second, per-instrument copy). The note effects run in real time ([`LiveNoteChain`]).

use honeydew_audio::fx_chain::FxEdge;
use honeydew_audio::instrument::InstrumentModule;
use honeydew_audio::note_effects::{LiveNoteChain, LiveNoteEvent, PADS};

use super::prepare::{KIT, note_effect, song_end_beat};
use super::{EngineError, SongAudioEngine};
use crate::song::{LaneKind, Song};

/// Live notes in flight at once on a channel with note effects (an echo makes many of one key), and without.
const CAPACITY: usize = 4096;
const PLAIN_CAPACITY: usize = 256;

/// A channel's live keys: its note effects in real time, and per instrument the note effects above it.
pub(super) struct Live {
    pub(super) chain: LiveNoteChain,
    stages: Vec<usize>,
    /// Per instrument: a Patcher's MIDI node that no MIDI wire from the Patcher's source reaches. It hears no live key.
    silent: Vec<bool>,
    /// Its note effects: a note past them all is what its MIDI sends forward.
    effects: usize,
    /// The channel's current lane is a notes lane; until the app says, its first lane.
    pub notes_lane: bool,
    /// The Patchers' live notes, each on its own wires.
    patchers: Vec<PatcherLive>,
    /// Per instrument: a Patcher owns it. Its notes come only along its wires, never from the channel's own path.
    routed: Vec<bool>,
    /// The instrument notes the Patchers sent in a pass, sounded in order (kept, so a pass allocates nothing).
    sounds: Vec<Sound>,
    /// Instrument notes a song edit left sounding (id and key), let go at the next pass.
    released: Vec<(i32, u8)>,
}

/// A Patcher's live notes: its MIDI wires run in real time. A key enters at the source, and along each wire its notes
/// go on: a note effect runs its own live chain of one and passes on what it makes, and an instrument sounds what
/// reaches it. As a song's notes do, they reach only along the wires.
struct PatcherLive {
    edges: Vec<FxEdge>,
    /// Each wire's strength, by its index in `edges`: a note-on's velocity scales with it.
    gains: Vec<f32>,
    /// The nodes the source reaches, breadth first: a note effect (its live chain) or an instrument (by its id).
    nodes: Vec<(i32, Node)>,
    /// The source's keys down: a note-off is sent only for one of them.
    held: u128,
    /// The instruments sounding a key from here: their id and key.
    sounding: Vec<(i32, u8)>,
    /// Scratch for a chain's due notes.
    scratch: Vec<LiveNoteEvent>,
}

enum Node {
    Effect(LiveNoteChain),
    Instrument,
}

/// An instrument's note on or off, from a Patcher's wires.
struct Sound {
    id: i32,
    on: bool,
    key: u8,
    velocity: f32,
}

impl PatcherLive {
    /// Key `key` goes down (`on`) or up at the source. A note-off is sent only for a key held.
    fn key(&mut self, now: u64, key: u8, velocity: f32, on: bool, sounds: &mut Vec<Sound>) {
        let bit = 1_u128.checked_shl(u32::from(key)).unwrap_or(0);
        if on {
            self.held |= bit;
        } else if self.held & bit != 0 {
            self.held &= !bit;
        } else {
            return;
        }
        self.deliver(now, 0, on, key, velocity, sounds);
    }

    /// Sends a note on or off from node `from` along each of its wires: an effect takes it, an instrument sounds it.
    fn deliver(
        &mut self,
        now: u64,
        from: i32,
        on: bool,
        key: u8,
        velocity: f32,
        sounds: &mut Vec<Sound>,
    ) {
        for at in 0..self.edges.len() {
            let (source, to) = (self.edges[at].from, self.edges[at].to);
            if source != from {
                continue;
            }
            // The wire's strength: a note-on's velocity scales with it, and a silent wire passes no note-on.
            let gain = self.gains.get(at).copied().unwrap_or(1.0);
            if on && gain <= 0.0 {
                continue;
            }
            let velocity = (velocity * gain).clamp(0.0, 1.0);
            let Some((_, node)) = self.nodes.iter_mut().find(|(id, _)| *id == to) else {
                continue;
            };
            match node {
                Node::Effect(chain) => {
                    if on {
                        chain.note_on(now, key, velocity, true);
                    } else {
                        chain.note_off(now, key);
                    }
                }
                Node::Instrument => {
                    let pair = (to, key);
                    if !on {
                        self.sounding.retain(|held| *held != pair);
                    } else if !self.sounding.contains(&pair) {
                        self.sounding.push(pair);
                    }
                    sounds.push(Sound {
                        id: to,
                        on,
                        key,
                        velocity,
                    });
                }
            }
        }
    }

    /// One pass at frame `now`: the notes each effect has due, that it passed on (level 1 and up), go on along its wires.
    fn run(&mut self, now: u64, song_beat: f64, sounds: &mut Vec<Sound>) {
        let mut out = std::mem::take(&mut self.scratch);
        for at in 0..self.nodes.len() {
            let id = self.nodes[at].0;
            let Node::Effect(chain) = &mut self.nodes[at].1 else {
                continue;
            };
            out.clear();
            chain.due(now, song_beat, &mut out);
            for event in out.iter().copied().filter(|event| event.level > 0) {
                self.deliver(now, id, event.on, event.key, event.velocity, sounds);
            }
        }
        self.scratch = out;
    }

    /// The frame of the next note any of this Patcher's effects has due.
    fn next_due(&self) -> Option<u64> {
        self.nodes
            .iter()
            .filter_map(|(_, node)| match node {
                Node::Effect(chain) => chain.next_due(),
                Node::Instrument => None,
            })
            .min()
    }
}

/// The live path of `channel`, whose `instruments` the engine plays; `None` when nothing on it plays a note and it
/// `forwards` none (it has no MIDI send).
pub(super) fn build(
    song: &Song,
    channel: usize,
    instruments: &[(i32, InstrumentModule)],
    forwards: bool,
    sample_rate: f32,
    tempo_bpm: f32,
) -> Result<Option<Live>, EngineError> {
    let kit = song.channels[channel].drum_kit.as_ref();
    if instruments.is_empty() && kit.is_none_or(|kit| kit.slots.is_empty()) && !forwards {
        return Ok(None);
    }
    let end_beat = song_end_beat(song)?;
    let mut effects = Vec::new();
    let mut stages = vec![0; instruments.len()];
    let owned = crate::song::fx_chains::owned_midi_nodes(&song.channels[channel].rack);
    let silent: Vec<bool> = instruments
        .iter()
        .map(|(id, _)| unwired(song, channel, *id))
        .collect();
    for module in song.channels[channel].rack.chain(None) {
        if owned.contains(&module.instance_id) {
            continue;
        }
        if (47..=51).contains(&module.type_id) {
            effects.push(note_effect(song, channel, module, end_beat)?);
        } else if let Some(at) = instruments
            .iter()
            .position(|(id, _)| *id == module.instance_id)
        {
            stages[at] = effects.len();
        }
    }
    let capacity = if effects.is_empty() {
        PLAIN_CAPACITY
    } else {
        CAPACITY
    };
    let count = effects.len();
    let chain = LiveNoteChain::new(
        effects,
        f64::from(song.time_sig.bar_beats()),
        f64::from(sample_rate),
        f64::from(tempo_bpm),
        capacity,
    )
    .map_err(EngineError::Notes)?;
    // Each Patcher's live notes: its MIDI wires, run here in real time.
    let rack = &song.channels[channel].rack;
    let routed: Vec<bool> = instruments
        .iter()
        .map(|(id, _)| owned.contains(id))
        .collect();
    let mut patchers = Vec::new();
    for (host, _) in rack.chains_held() {
        let Some(module) = rack.get(host) else {
            continue;
        };
        let edges = crate::song::fx_chains::midi_graph(module.file.custom_data.as_deref());
        if edges.is_empty() {
            continue;
        }
        let gains = crate::song::fx_chains::gains_for(module.file.custom_data.as_deref(), &edges);
        // The nodes the source reaches, breadth first.
        let mut reached = vec![0];
        let mut at = 0;
        while at < reached.len() {
            let from = reached[at];
            at += 1;
            for edge in edges.iter().filter(|edge| edge.from == from) {
                if edge.to > 0 && !reached.contains(&edge.to) {
                    reached.push(edge.to);
                }
            }
        }
        let mut nodes = Vec::new();
        for &id in &reached[1..] {
            let node = match rack.get(id) {
                Some(effect) if (47..=51).contains(&effect.type_id) => {
                    let module = note_effect(song, channel, effect, end_beat)?;
                    let chain = LiveNoteChain::new(
                        vec![module],
                        f64::from(song.time_sig.bar_beats()),
                        f64::from(sample_rate),
                        f64::from(tempo_bpm),
                        CAPACITY,
                    )
                    .map_err(EngineError::Notes)?;
                    Node::Effect(chain)
                }
                _ if instruments.iter().any(|(row, _)| *row == id) => Node::Instrument,
                _ => continue,
            };
            nodes.push((id, node));
        }
        patchers.push(PatcherLive {
            edges,
            gains,
            nodes,
            held: 0,
            sounding: Vec::new(),
            scratch: Vec::with_capacity(256),
        });
    }
    let lanes = &song.channels[channel].lanes;
    Ok(Some(Live {
        chain,
        stages,
        silent,
        effects: count,
        patchers,
        routed,
        sounds: Vec::with_capacity(64),
        released: Vec::new(),
        notes_lane: lanes
            .first()
            .is_some_and(|lane| lane.kind == LaneKind::Notes),
    }))
}

impl Live {
    /// Takes over `old`, the live path of the same channel in the engine this one replaces, at frame `now` (an edit
    /// while playing): its notes in flight, each note effect's state and its current lane go on here
    /// ([`LiveNoteChain::take_over`]), with this song's note effects, params, automation and tempo; `old` keeps the
    /// chain built here. Nothing is released: a note sent before the edit ends on the instrument rows its note-on
    /// reached (`old_rows`, by instance id among `rows`, this channel's), whatever note effect was added, removed or
    /// moved, or instrument moved; a row whose instrument is gone stays in `old`'s engine. Allocates nothing.
    pub(super) fn adopt(
        &mut self,
        old: &mut Live,
        rows: &[(i32, InstrumentModule)],
        old_rows: &[(i32, InstrumentModule)],
        now: u64,
    ) {
        // A note a Patcher sent before the edit is let go at the next pass, on the instrument it sounds.
        self.released.extend(
            old.patchers
                .iter()
                .flat_map(|patcher| patcher.sounding.iter().copied()),
        );
        self.released.append(&mut old.released);
        let stages = &old.stages;
        self.chain
            .take_over(&mut old.chain, now, |route, level, notes_lane| {
                // Its rows in `old`'s engine: an earlier edit's route, else its level there, as `send_live` routes.
                let before = route.unwrap_or_else(|| {
                    let pads = u128::from(!notes_lane || level == 0) << PADS;
                    let reached = |&row: &usize| !notes_lane || stages[row] == level;
                    (0..stages.len().min(PADS))
                        .filter(reached)
                        .fold(pads, |rows, row| rows | 1 << row)
                });
                let here = |row: usize| {
                    let id = old_rows.get(row)?.0;
                    rows.iter()
                        .position(|(other, _)| *other == id)
                        .filter(|&at| at < PADS)
                };
                let (mut moved, mut left) = (before & 1 << PADS, before & !(1 << PADS));
                while left != 0 {
                    let row = left.trailing_zeros() as usize;
                    left &= left - 1;
                    moved |= here(row).map_or(0, |at| 1 << at);
                }
                moved
            });
        self.notes_lane = old.notes_lane;
    }

    /// Forgets its notes in flight: all notes off on its channel alone.
    pub(super) fn clear(&mut self) {
        self.chain.clear();
    }
}

impl SongAudioEngine {
    /// The live frame now: frames rendered, `cursor` into this render call.
    fn live_frame(&self, cursor: usize) -> u64 {
        self.rendered + cursor as u64
    }

    /// A live tempo (a drag, `AudioRenderer::set_tempo`) reaches the live keys' note effects from the next frame.
    pub(super) fn set_live_tempo(&mut self, bpm: f32) {
        let now = self.live_frame(0);
        for live in self.live.iter_mut().flatten() {
            live.chain.set_tempo(now, f64::from(bpm));
        }
    }

    /// Key `key` goes down on `channel`.
    pub(super) fn live_key_down(&mut self, channel: usize, key: u8, velocity: f32) {
        let now = self.live_frame(0);
        if let Some(Some(live)) = self.live.get_mut(channel) {
            live.chain.note_on(now, key, velocity, live.notes_lane);
            super::set_key(&mut self.sounding[channel], key, true);
        }
        self.patchers_key(channel, now, key, velocity, true);
    }

    /// Key `key` lifts on `channel`. One that is not down (Play cut it) changes nothing: its key stays as the song
    /// lights it (a second note-off, with no effect).
    pub(super) fn live_key_up(&mut self, channel: usize, key: u8) {
        let now = self.live_frame(0);
        let bit = 1_u128.checked_shl(u32::from(key)).unwrap_or(0);
        if let Some(Some(live)) = self.live.get_mut(channel)
            && live.chain.keys_down() & bit != 0
        {
            live.chain.note_off(now, key);
            super::set_key(&mut self.sounding[channel], key, false);
        }
        self.patchers_key(channel, now, key, 0.0, false);
    }

    /// The Patchers of `channel` take a key: along their wires, and what reaches an instrument sounds.
    fn patchers_key(&mut self, channel: usize, now: u64, key: u8, velocity: f32, on: bool) {
        let Some(Some(live)) = self.live.get_mut(channel) else {
            return;
        };
        if live.patchers.is_empty() {
            return;
        }
        let mut sounds = std::mem::take(&mut live.sounds);
        for patcher in &mut live.patchers {
            patcher.key(now, key, velocity, on, &mut sounds);
        }
        self.play(channel, &mut sounds);
        if let Some(Some(live)) = self.live.get_mut(channel) {
            live.sounds = sounds;
        }
    }

    /// The Patchers' live notes due by frame `now`, on every channel.
    fn patchers_due(&mut self, now: u64, song_beat: f64) {
        for channel in 0..self.live.len() {
            let Some(Some(live)) = self.live.get_mut(channel) else {
                continue;
            };
            if live.patchers.is_empty() && live.released.is_empty() {
                continue;
            }
            let mut sounds = std::mem::take(&mut live.sounds);
            for patcher in &mut live.patchers {
                patcher.run(now, song_beat, &mut sounds);
            }
            let released = std::mem::take(&mut live.released);
            self.play(channel, &mut sounds);
            for (id, key) in released {
                self.key_up(channel, Some(id), key);
            }
            if let Some(Some(live)) = self.live.get_mut(channel) {
                live.sounds = sounds;
            }
        }
    }

    /// Sounds `sounds` on the instruments of `channel`, in order, and empties it.
    fn play(&mut self, channel: usize, sounds: &mut Vec<Sound>) {
        for sound in sounds.drain(..) {
            if sound.on {
                let row = self
                    .instruments
                    .get_mut(channel)
                    .and_then(|modules| modules.iter_mut().find(|(id, _)| *id == sound.id));
                if let Some((_, module)) = row
                    && module.hears(sound.key)
                {
                    module.instrument.note_on(sound.key, sound.velocity, 0.5);
                }
            } else {
                self.key_up(channel, Some(sound.id), sound.key);
            }
        }
    }

    /// Sends every live note on and off due at `cursor` into the render call, each channel before the targets of its
    /// MIDI sends, which get the notes past all its note effects (and a note-off an edit took over) in the same pass.
    pub(super) fn live_due(&mut self, cursor: usize) {
        let now = self.live_frame(cursor);
        let song_beat = self.beat();
        self.patchers_due(now, song_beat);
        for at in 0..self.midi_sends.order.len() {
            let channel = self.midi_sends.order[at];
            let Some(live) = &mut self.live[channel] else {
                continue;
            };
            let past = live.effects;
            self.live_out.clear();
            live.chain.due(now, song_beat, &mut self.live_out);
            for index in 0..self.live_out.len() {
                let event = self.live_out[index];
                self.send_live(channel, event);
                if event.level == past || event.route.is_some() {
                    self.forward_live(channel, event, now);
                }
            }
        }
    }

    /// Frames from `cursor` into the render call to the next live note due, if any.
    pub(super) fn live_next(&self, cursor: usize) -> Option<u64> {
        let now = self.live_frame(cursor);
        let next = self
            .live
            .iter()
            .flatten()
            .flat_map(|live| {
                let patchers = live.patchers.iter().filter_map(PatcherLive::next_due);
                live.chain.next_due().into_iter().chain(patchers)
            })
            .min();
        next.map(|next| next.saturating_sub(now))
    }

    /// Every live note in flight is forgotten: all notes off (Stop, `AllNotesOff`). A position re-sync leaves live keys
    /// alone. `queued`: the keys pressed and not yet sent stay queued, and lit (Play start).
    pub(super) fn clear_live(&mut self, queued: bool) {
        for (live, lit) in self.live.iter_mut().zip(&mut self.sounding) {
            match live {
                Some(live) if queued => {
                    live.chain.clear_sent();
                    *lit |= live.chain.keys_down();
                }
                Some(live) => live.chain.clear(),
                None => {}
            }
        }
    }

    /// `event` to the pads and instruments of `channel` it is for.
    fn send_live(&mut self, channel: usize, event: LiveNoteEvent) {
        let LiveNoteEvent {
            level,
            notes_lane,
            on,
            key,
            velocity,
            pan,
            route,
        } = event;
        // A note-off of a note an edit took over: to the rows its note-on reached.
        if let Some(rows) = route {
            if rows >> PADS & 1 == 1 {
                self.key_up(channel, Some(KIT), key);
            }
            for row in (0..self.instruments[channel].len().min(PADS)).filter(|r| rows >> r & 1 == 1)
            {
                let id = self.instruments[channel][row].0;
                self.key_up(channel, Some(id), key);
            }
            return;
        }
        if !notes_lane || level == 0 {
            match on {
                true => {
                    if let Some(kit) = self.kit(channel) {
                        kit.note_on(key, velocity, pan);
                    }
                }
                false => self.key_up(channel, Some(KIT), key),
            }
        }
        // An instrument hears the key only inside its key range and while it is not learning one; the note-offs check
        // The same in `key_up`.
        for position in 0..self.instruments[channel].len() {
            let (stage, silent) = match self.live[channel].as_ref() {
                Some(live) => (Some(live.stages[position]), live.silent[position]),
                None => (None, false),
            };
            let routed = self.live[channel]
                .as_ref()
                .is_some_and(|live| live.routed[position]);
            if routed || (notes_lane && stage != Some(level)) {
                continue;
            }
            let (id, module) = &mut self.instruments[channel][position];
            match on {
                true if module.hears(key) && !silent => {
                    module.instrument.note_on(key, velocity, pan);
                }
                true => {}
                false => {
                    let id = *id;
                    self.key_up(channel, Some(id), key);
                }
            }
        }
    }
}

/// Whether instrument `id` is a Patcher's MIDI node that no MIDI wire from the Patcher's source reaches: such an
/// instrument plays only along its wires, so a live key does not reach it. Other instruments are not silent.
fn unwired(song: &Song, channel: usize, id: i32) -> bool {
    let rack = &song.channels[channel].rack;
    for (chain, _) in rack.chains_held() {
        if !crate::song::fx_chains::midi_nodes(rack, chain).contains(&id) {
            continue;
        }
        let Some(module) = rack.get(chain) else {
            return false;
        };
        let edges = crate::song::fx_chains::midi_graph(module.file.custom_data.as_deref());
        return !reaches(&edges, id);
    }
    false
}

/// Whether the source `0` reaches node `target` along `edges`.
fn reaches(edges: &[honeydew_audio::fx_chain::FxEdge], target: i32) -> bool {
    let mut seen = vec![0];
    let mut at = 0;
    while at < seen.len() {
        let node = seen[at];
        at += 1;
        for edge in edges.iter().filter(|edge| edge.from == node) {
            if edge.to == target {
                return true;
            }
            if !seen.contains(&edge.to) {
                seen.push(edge.to);
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use honeydew_audio::device::AudioRenderer;

    use super::*;
    use crate::song::{ChannelKind, SynthKind};

    /// A dragged tempo reaches the live keys' note effects from the next block. A key down at the drag's 240 BPM
    /// through a Note Echo of one repeat a beat later (Sync on) has it due 12 000 frames on, not the build's 24 000.
    #[test]
    fn a_dragged_tempo_times_the_live_note_echo() {
        let mut song = Song {
            tempo_bpm: 120.0,
            ..Song::default()
        };
        song.add_channel(ChannelKind::Synth(SynthKind::MiniSynth));
        let echo = song.channels[1].rack.insert(0, 47);
        let params = &mut song.channels[1].rack.get_mut(echo).unwrap().params;
        // One repeat; `Delay (sync)` at the item nearest b = 1 beat.
        (params[0], params[1], params[4]) = (1.0, 1.0 / 64.0, 1.0);
        params[3] = (0.96875_f32 / 7.96875).sqrt();
        let mut engine = SongAudioEngine::new(&song, 48_000.0).unwrap();
        let mut output = vec![0.0; 64 * 2];
        engine.render(&mut output, 2);
        engine.set_tempo(240.0);
        engine.note_on(1, 60, 0.8);
        engine.render(&mut output, 2);
        let live = engine.live[1].as_ref().unwrap();
        assert_eq!(live.chain.next_due(), Some(64 + 12_000));
    }
}
