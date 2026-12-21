//! Saved playback (0.0.31, anti-crackle): what the transport plays is saved as it plays, in [`CHUNK`]-frame chunks of
//! the master's output (before the click), and with the transport bar's play-from-saved button on ([`set_play`]), a
//! part played again comes from what was saved: the racks rest meanwhile, so a song too heavy to render live plays its
//! saved parts without a crackle.
//!
//! - **Saving.** A chunk is saved while the transport rolls at the song's own tempo with nothing live going on (no key
//!   or knob for [`LIVE_HOLD_S`] seconds, no input monitor, REC not armed), from the first chunk boundary after a jump
//!   (Play, a seek, an edit's re-sync). A chunk saved in the first [`SETTLE_S`] seconds after the jump misses the tails
//!   from before it: it is *early* (yellow on the ruler) and never played, and the next pass that saves it settled
//!   replaces it. The start of the song needs no settling. A loop wrap is no jump (tails ring on into the loop's
//!   start): the seconds count on across it, so the second pass settles the chunks the first saved early (0.0.36).
//!   Saving goes on with the button off.
//! - **Playing.** From a chunk boundary with the next [`AHEAD`] chunks saved, the engine stops rendering and the
//!   chunks play. [`WARM`] chunks before the saved part ends, the engine jumps back in (a re-sync where it is) and
//!   renders unheard, so the chunk after the saved part plays on from a warm engine without a seam. While chunks play,
//!   the meters, the pads' glows and the Analyzers replay what was saved with them (0.0.32).
//! - **Edits** forget the parts they change ([`prepare`]): a clip's notes, hits or automation, the beats it spans and
//!   [`TAIL_BEATS`] after; the tempo everything. A change that makes no sound (a name, a colour, an Analyzer, a disabled
//!   module, a value set to what it was) forgets nothing. Any other module, mixer or routing change *holds* the parts
//!   it may change back ([`hold`]): they are not played, and the first [`SETTLE_S`] seconds rendered after it decide —
//!   the same as what was saved, they come back; else they go.
//! - **Memory** is the `Saved playback memory:` setting's ([`MEMORY`]), apart from the samples': `Auto` is a quarter
//!   of the memory free (with what is saved), looked at again while it saves. Full, the chunk farthest from the
//!   playhead goes. The memory is taken and given back off the audio thread ([`upkeep`]); the audio thread only fills
//!   chunks already there.
//!
//! The ruler shows the saved parts in the theme's `saved` colour, the early ones in `saved_early`, the held ones dim,
//! and the chunk being saved in `saving` ([`view`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use honeydew_audio::MeterSnapshot;
use honeydew_audio::device::AudioRenderer;

use super::SongAudioEngine;
use crate::song::{Channel, Lane, Song};

/// Frames per chunk: 0.17 s at 48 kHz.
pub const CHUNK: usize = 8192;
/// Bytes per chunk's sound: stereo f32.
const CHUNK_BYTES: usize = 2 * CHUNK * 4;
/// Chunks ahead that must be saved for the engine to rest, and the chunks it renders unheard before a saved part ends.
const AHEAD: u64 = 12;
const WARM: u64 = 6;
/// Seconds after a jump a chunk saved is early, and of quiet after a live key or knob.
const SETTLE_S: f32 = 2.0;
const LIVE_HOLD_S: f32 = 3.0;
/// Beats after a changed clip an edit forgets too: its notes' tails.
pub const TAIL_BEATS: f64 = 16.0;
/// Chunks kept free for the audio thread to fill while it saves, at most this many taken per [`upkeep`].
const SPARE: usize = 24;
const GROW: usize = 64;
/// `Auto` where the platform does not say how much memory is free.
const AUTO_FALLBACK: usize = 256 << 20;
/// The meters' steps per chunk (512 frames each), the floats a meter keeps per step, and the Analyzers whose input is
/// kept, at most.
const STEPS: usize = 16;
const METER_FLOATS: usize = 4;
const MAX_TAPS: usize = 4;
/// The most a held chunk may differ from what is rendered again and still count as the same: −60 dB.
const SAME: f32 = 0.001;
/// The Analyzer's module type.
const ANALYZER: u16 = 26;
/// The Modulator's: its targets may be on any channel.
const MODULATOR: u16 = 1005;

/// `Saved playback memory:`'s choices: `Auto`, `Off`, then fixed budgets (bytes).
pub const MEMORY: [(&str, usize); 6] = [
    ("Auto", 0),
    ("Off", 0),
    ("128 MB", 128 << 20),
    ("256 MB", 256 << 20),
    ("512 MB", 512 << 20),
    ("1 GB", 1 << 30),
];
/// [`MEMORY`]'s `Off`.
pub const OFF: u8 = 1;

/// No chunk.
const FREE: u64 = u64::MAX;

/// Where a saved chunk stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Played from.
    Ready,
    /// Saved within [`SETTLE_S`] of a jump: shown, not played, replaced by the next pass.
    Early,
    /// A change may have changed it ([`hold`]): not played until the change is found to make no difference.
    Held,
}

struct Slot {
    chunk: u64,
    kind: Kind,
    data: Box<[f32]>,
    /// The meters and the Analyzers' input saved with it, laid out as the engine of `layout` keeps them.
    side: Box<[f32]>,
    layout: u64,
}

/// Every saved chunk, shared by the audio thread (which only fills slots there) and the app.
struct Store {
    /// Bumped by each edit: an engine saves only into the store of its own generation.
    generation: u64,
    slots: Vec<Slot>,
    /// The chunks' beats per frame, as the song plays them.
    beats_per_frame: f64,
    /// The chunk being saved, and the one playing.
    saving: Option<u64>,
    playing: u64,
    /// Bumped by every change of what is saved, for [`view`].
    version: u64,
    /// Bumped by [`hold`]: a chunk begun before it is not saved.
    epoch: u64,
    /// The live engine's side floats per chunk ([`SongAudioEngine::save_playback`]): what new slots are made with.
    side: usize,
    /// Frames rendered again over held chunks and found the same, since the last [`hold`].
    matched: u64,
}

static STORE: Mutex<Store> = Mutex::new(Store {
    generation: 0,
    slots: Vec::new(),
    beats_per_frame: 0.0,
    saving: None,
    playing: 0,
    version: 0,
    epoch: 0,
    side: 0,
    matched: 0,
});

/// Saving on (the setting is not `Off`, and there is memory for it).
static ON: AtomicBool = AtomicBool::new(false);
/// The transport bar's play-from-saved button: the saved parts are played from.
static PLAY: AtomicBool = AtomicBool::new(false);
/// SOLO CLIP is on (0.0.33): nothing is saved or played from what was saved, and the ruler shows none of it; the song's
/// saved parts wait for it to go off.
static PAUSED: AtomicBool = AtomicBool::new(false);

/// The store, for the audio thread: a short spin, as the app holds it only for a few µs; `None` if it stays busy.
fn store_soon() -> Option<std::sync::MutexGuard<'static, Store>> {
    for _ in 0..4096 {
        if let Ok(store) = STORE.try_lock() {
            return Some(store);
        }
        std::hint::spin_loop();
    }
    None
}

fn store() -> std::sync::MutexGuard<'static, Store> {
    STORE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Store {
    /// The chunk is saved and may be played.
    fn ready(&self, chunk: u64) -> bool {
        (self.slots.iter()).any(|slot| slot.chunk == chunk && slot.kind == Kind::Ready)
    }

    fn ready_all(&self, chunks: std::ops::Range<u64>) -> bool {
        chunks.into_iter().all(|chunk| self.ready(chunk))
    }

    fn free(&self) -> usize {
        self.slots.iter().filter(|slot| slot.chunk == FREE).count()
    }

    /// The slot farthest from `near`: a free one first.
    fn farthest(&self, near: u64) -> Option<usize> {
        (self.slots.iter().enumerate())
            .max_by_key(|(_, slot)| match slot.chunk {
                FREE => u64::MAX,
                chunk => chunk.abs_diff(near),
            })
            .map(|(at, _)| at)
    }

    /// Every held chunk becomes `kind`'s ([`Kind::Ready`]: it comes back), or goes.
    fn settle_held(&mut self, back: bool) {
        for slot in self.slots.iter_mut().filter(|s| s.kind == Kind::Held) {
            match back {
                true => slot.kind = Kind::Ready,
                false => slot.chunk = FREE,
            }
        }
        self.matched = 0;
        self.version += 1;
    }
}

/// Saved playback's layout of a chunk's side floats ([`Slot::side`]): [`STEPS`] steps of each meter's
/// [`METER_FLOATS`], then each tapped Analyzer's input, interleaved stereo.
fn side_len(meters: usize, taps: usize) -> usize {
    STEPS * meters * METER_FLOATS + taps * 2 * CHUNK
}

/// The engine's side: where it stands with the saved chunks.
pub(super) struct Player {
    /// The store generation it saves into; `u64::MAX` (an export's, a test's engine): never.
    pub generation: u64,
    mode: Mode,
    /// Its instruments and effects stood still while chunks played: a re-sync must come before it renders again.
    stale: bool,
    /// The frame it has played on from since its last jump, and the frames it has played since, loop wraps
    /// included ([`settled`]).
    since: u64,
    played: u64,
    /// The rendered frame until which something live goes on.
    live_until: u64,
    /// The chunk being saved, how far, and its frames (interleaved stereo).
    saving: Option<(u64, usize)>,
    /// The store's [`Store::epoch`] when that chunk began.
    epoch: u64,
    keep: Box<[f32]>,
    /// The chunk playing, as read at its start (interleaved stereo).
    reading: Option<u64>,
    read: Box<[f32]>,
    /// Its meters' and tapped Analyzers' layout ([`side_len`]): an id, the meters, the Analyzers (channel, instance).
    layout: u64,
    meters: usize,
    taps: Vec<(usize, i32)>,
    /// The side floats of the chunk being saved, and of the one playing (`read_side_ok`: in this engine's layout).
    keep_side: Box<[f32]>,
    read_side: Box<[f32]>,
    read_side_ok: bool,
    /// The segment just heard from what was saved, its side floats good: its offset in the chunk and frames.
    replayed: Option<(usize, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// The engine renders what is heard.
    Render,
    /// The saved chunks are heard; the engine rests.
    Rest,
    /// The saved chunks are heard; the engine renders unheard, to take over where they end.
    Warm,
}

/// What a segment hears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Heard {
    Engine,
    /// The saved chunk, the engine resting.
    Saved,
    /// The saved chunk over what the engine renders.
    SavedOver,
}

impl Player {
    pub(super) fn new() -> Self {
        Self {
            generation: u64::MAX,
            mode: Mode::Render,
            stale: false,
            since: 0,
            played: 0,
            live_until: 0,
            saving: None,
            epoch: 0,
            keep: Box::default(),
            reading: None,
            read: Box::default(),
            layout: 0,
            meters: 0,
            taps: Vec::new(),
            keep_side: Box::default(),
            read_side: Box::default(),
            read_side_ok: false,
            replayed: None,
        }
    }

    /// The saved chunk's frames for a segment at transport frame `frame` into `left` and `right`.
    pub(super) fn read_into(&self, frame: u64, left: &mut [f32], right: &mut [f32]) {
        let offset = (frame % CHUNK as u64) as usize;
        let frames = left.len().min(right.len()).min(CHUNK - offset);
        let pairs = self.read[2 * offset..2 * (offset + frames)].chunks_exact(2);
        for ((pair, l), r) in pairs.zip(&mut left[..frames]).zip(&mut right[..frames]) {
            (*l, *r) = (pair[0], pair[1]);
        }
    }

    /// Takes over `old`'s place: an edit's engine, built for generation `self.generation` with its own layout. Runs on
    /// the audio thread: the chunk buffers it lacks it takes from `old`.
    pub(super) fn take_over(&mut self, old: &mut Self) {
        (self.mode, self.stale, self.since) = (old.mode, old.stale, old.since);
        self.played = old.played;
        (self.live_until, self.epoch) = (old.live_until, old.epoch);
        if self.keep.is_empty() {
            std::mem::swap(&mut self.keep, &mut old.keep);
            std::mem::swap(&mut self.read, &mut old.read);
        }
        // A chunk read stays good if the edit kept it, but its side floats are in the old layout; one being saved
        // holds the old song.
        (self.saving, self.reading, self.read_side_ok) = (None, None, false);
        if self.layout == old.layout && self.read_side.len() == old.read_side.len() {
            std::mem::swap(&mut self.read_side, &mut old.read_side);
            (self.reading, self.read_side_ok) = (old.reading, old.read_side_ok);
        }
    }

    /// The meter steps a segment at `offset`, `frames` long, covers.
    fn steps(offset: usize, frames: usize) -> std::ops::Range<usize> {
        let per = CHUNK / STEPS;
        offset / per..(offset + frames.max(1)).div_ceil(per).min(STEPS)
    }
}

/// Saved playback on now, for the render loop's chunk stops.
pub(super) fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The transport bar's play-from-saved button (0.0.32): on, the saved parts play from their saved copy; off,
/// everything plays live (saving goes on). Takes effect at once.
pub fn set_play(on: bool) {
    PLAY.store(on, Ordering::Relaxed);
}

/// SOLO CLIP on or off ([`PAUSED`]). Takes effect at once.
pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
}

fn paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
}

impl SongAudioEngine {
    /// The engine plays saved chunks and saves them: the live one, for the store's generation `generation`
    /// ([`prepare`]). Takes its chunk buffers now, and has its Analyzers keep their input. Off the audio thread.
    pub fn save_playback(&mut self, generation: u64) {
        self.saved.generation = generation;
        if self.saved.keep.is_empty() {
            self.saved.keep = vec![0.0; 2 * CHUNK].into_boxed_slice();
            self.saved.read = vec![0.0; 2 * CHUNK].into_boxed_slice();
        }
        let mut taps = Vec::new();
        let mut layout: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |v: u64| layout = (layout ^ v).wrapping_mul(0x0100_0000_01b3);
        for key in &self.meter_keys {
            mix(key.channel as u64);
            mix(key.instance_id as u64);
            if key.instance_id > 0
                && taps.len() < MAX_TAPS
                && let Some(effect) = self.audio.effect_mut(key.channel, key.instance_id)
                && effect.type_id() == ANALYZER
            {
                effect.set_tap(2 * super::BLOCK_FRAMES);
                taps.push((key.channel, key.instance_id));
                mix(u64::from(ANALYZER));
            }
        }
        let len = side_len(self.meter_keys.len(), taps.len());
        let saved = &mut self.saved;
        (saved.layout, saved.meters, saved.taps) = (layout, self.meter_keys.len(), taps);
        if saved.keep_side.len() != len {
            saved.keep_side = vec![0.0; len].into_boxed_slice();
            saved.read_side = vec![0.0; len].into_boxed_slice();
            saved.read_side_ok = false;
        }
        store().side = len;
    }

    /// A jump (Play, a seek, a count-in's end), before its re-sync: it plays on from here. An engine that rested
    /// while saved chunks played is silenced first: its voices and effects stood still.
    pub(super) fn saved_jump(&mut self) {
        if self.saved.stale {
            self.reset_sound();
        }
        let saved = &mut self.saved;
        (saved.since, saved.saving, saved.reading) = (self.frame, None, None);
        saved.played = 0;
        if saved.mode != Mode::Render {
            saved.mode = Mode::Render;
        }
        saved.stale = false;
    }

    /// The transport played on `frames` (a loop wrap is no jump: they count on, [`settled`]).
    pub(super) fn saved_played(&mut self, frames: u64) {
        self.saved.played = self.saved.played.saturating_add(frames);
    }

    /// Something live (a key, a knob): nothing is saved or played from what was saved for a while.
    pub(super) fn saved_live(&mut self) {
        let hold = (LIVE_HOLD_S * self.sample_rate) as u64;
        self.saved.live_until = self.rendered + hold;
        self.saved.saving = None;
    }

    /// Before a segment of `frames` (within one chunk) renders: what it hears. Moves between the modes at a chunk's
    /// start, and leaves the saved chunks (a re-sync first, when the engine rested) where they stop.
    pub(super) fn saved_begin(&mut self, frames: usize) -> Heard {
        self.saved.replayed = None;
        if self.saved.generation == u64::MAX || self.saved.read.is_empty() {
            return Heard::Engine;
        }
        let chunk = self.frame / CHUNK as u64;
        let offset = (self.frame % CHUNK as u64) as usize;
        let quiet = self.rendered >= self.saved.live_until
            && self.monitor.is_none()
            && !self.armed
            && !self.sends_midi
            && self.ping.is_none();
        let ok = on()
            && !paused()
            && PLAY.load(Ordering::Relaxed)
            && self.rolling()
            && self.tempo_bpm == self.built_bpm
            && quiet
            && offset + frames <= CHUNK;
        if offset == 0 || self.saved.reading != Some(chunk) {
            self.saved.reading = None;
        }
        let mut have = false;
        if ok && (self.saved.mode != Mode::Render || offset == 0) && self.saved.reading.is_none() {
            if let Some(mut store) = store_soon()
                && store.generation == self.saved.generation
            {
                store.playing = chunk;
                let found = (store.slots.iter())
                    .find(|slot| slot.chunk == chunk && slot.kind == Kind::Ready);
                if let Some(slot) = found {
                    self.saved.read.copy_from_slice(&slot.data);
                    let side = slot.layout == self.saved.layout
                        && slot.side.len() == self.saved.read_side.len();
                    if side {
                        self.saved.read_side.copy_from_slice(&slot.side);
                    }
                    self.saved.read_side_ok = side;
                    self.saved.reading = Some(chunk);
                    have = true;
                    let next = chunk + 1;
                    match self.saved.mode {
                        Mode::Render if offset == 0 && !self.saved.stale => {
                            if store.ready_all(next..next + AHEAD) {
                                self.saved.mode = Mode::Rest;
                            }
                        }
                        Mode::Rest if offset == 0 && !store.ready_all(next..next + WARM) => {
                            self.saved.mode = Mode::Warm;
                        }
                        _ => {}
                    }
                }
            }
        } else {
            have = ok && self.saved.reading == Some(chunk);
        }
        if !have && self.saved.mode != Mode::Render {
            self.saved.mode = Mode::Render;
        }
        match self.saved.mode {
            Mode::Render => {
                if self.saved.stale {
                    // The saved chunks stopped short (a live key, a knob, an edit, the button): the engine jumps back
                    // in here.
                    self.reset_sound();
                    self.resync();
                    self.saved.stale = false;
                    (self.saved.since, self.saved.played) = (self.frame, 0);
                }
                Heard::Engine
            }
            Mode::Rest => {
                self.saved.stale = true;
                self.saved_replay(offset, frames);
                Heard::Saved
            }
            Mode::Warm => {
                if self.saved.stale {
                    self.reset_sound();
                    self.resync();
                    self.saved.stale = false;
                }
                Heard::SavedOver
            }
        }
    }

    /// A segment heard from what was saved, the racks resting: its Analyzers take the input saved with it, and its
    /// meters read as saved ([`Self::saved_meter`]).
    fn saved_replay(&mut self, offset: usize, frames: usize) {
        if !self.saved.read_side_ok {
            return;
        }
        self.saved.replayed = Some((offset, frames));
        let playing = self.rolling();
        let base = STEPS * self.saved.meters * METER_FLOATS;
        let frames = frames.min(CHUNK - offset);
        for (i, &(channel, id)) in self.saved.taps.iter().enumerate() {
            let at = base + i * 2 * CHUNK + 2 * offset;
            let input = &self.saved.read_side[at..at + 2 * frames];
            if let Some(effect) = self.audio.effect_mut(channel, id) {
                // Split into its channels a block at a time, on the stack.
                let mut left = [0.0_f32; 256];
                let mut right = [0.0_f32; 256];
                for pairs in input.chunks(2 * 256) {
                    let n = pairs.len() / 2;
                    for (k, pair) in pairs.chunks_exact(2).enumerate() {
                        (left[k], right[k]) = (pair[0], pair[1]);
                    }
                    effect.replay(&left[..n], &right[..n], playing);
                }
                // The tap kept nothing: the effect did not run.
                effect.take_tap(|_| {});
            }
        }
    }

    /// The tapped Analyzers' input of the segment just rendered, `frames` long, emptied: kept at `offset` of the chunk
    /// being saved, or (`None`) let go.
    pub(super) fn saved_taps(&mut self, offset: Option<usize>, frames: usize) {
        let base = STEPS * self.saved.meters * METER_FLOATS;
        let (taps, side) = (&self.saved.taps, &mut self.saved.keep_side);
        for (i, &(channel, id)) in taps.iter().enumerate() {
            if let Some(effect) = self.audio.effect_mut(channel, id) {
                effect.take_tap(|input| {
                    let Some(offset) = offset else {
                        return;
                    };
                    let at = base + i * 2 * CHUNK + 2 * offset;
                    let n = input.len().min(2 * frames);
                    if let Some(to) = side.get_mut(at..at + n) {
                        to.copy_from_slice(&input[..n]);
                    }
                });
            }
        }
    }

    /// Meter `index` over the segment just heard from what was saved, as it was saved; `None` while the engine is
    /// heard.
    pub(super) fn saved_meter(&self, index: usize) -> Option<MeterSnapshot> {
        let (offset, frames) = self.saved.replayed?;
        let mut meter = MeterSnapshot::default();
        for step in Player::steps(offset, frames) {
            let at = (step * self.saved.meters + index) * METER_FLOATS;
            let v = self.saved.read_side.get(at..at + METER_FLOATS)?;
            meter.hold(MeterSnapshot {
                peak_left: v[0],
                peak_right: v[1],
                gain_reduction_db: v[2],
                input_peak: v[3],
            });
        }
        Some(meter)
    }

    /// After a segment of `frames` the engine rendered and was heard: the master's sound (before the click), the
    /// meters and the tapped Analyzers' input into the chunk being saved, which goes into the store once whole.
    pub(super) fn saved_keep(&mut self, frames: usize) {
        if self.saved.generation == u64::MAX || self.saved.keep.is_empty() {
            return;
        }
        let chunk = self.frame / CHUNK as u64;
        let offset = (self.frame % CHUNK as u64) as usize;
        let frames = (frames.min(self.buffers[0].left.len())).min(self.buffers[0].right.len());
        let window = (SETTLE_S * self.sample_rate) as u64;
        let settled = settled(
            self.saved.since,
            self.saved.played.saturating_sub(offset as u64),
            window,
        );
        let ok = on()
            && !paused()
            && self.rolling()
            && self.tempo_bpm == self.built_bpm
            && self.rendered >= self.saved.live_until
            && self.monitor.is_none()
            && !self.armed
            && !self.saved.stale
            && offset + frames <= CHUNK;
        // The Analyzers' input of the segment, read whether it is kept or not.
        let keeping = ok
            && (offset == 0 && self.saved.reading != Some(chunk)
                || self.saved.saving == Some((chunk, offset)));
        self.saved_taps(keeping.then_some(offset), frames);
        if !ok {
            self.saved.saving = None;
            return;
        }
        if offset == 0 && self.saved.reading != Some(chunk) {
            self.saved.saving = Some((chunk, 0));
            let meters = STEPS * self.saved.meters * METER_FLOATS;
            self.saved.keep_side[..meters].fill(0.0);
        }
        let Some((at_chunk, done)) = self.saved.saving else {
            return;
        };
        if at_chunk != chunk || done != offset {
            self.saved.saving = None;
            return;
        }
        let master = &self.buffers[0];
        let pairs = self.saved.keep[2 * offset..2 * (offset + frames)].chunks_exact_mut(2);
        for ((pair, &l), &r) in pairs
            .zip(&master.left[..frames])
            .zip(&master.right[..frames])
        {
            (pair[0], pair[1]) = (l, r);
        }
        for index in 0..self.saved.meters {
            let live = self.live_meter(index);
            for step in Player::steps(offset, frames) {
                let at = (step * self.saved.meters + index) * METER_FLOATS;
                let v = &mut self.saved.keep_side[at..at + METER_FLOATS];
                v[0] = v[0].max(live.peak_left);
                v[1] = v[1].max(live.peak_right);
                v[2] = v[2].max(live.gain_reduction_db);
                v[3] = v[3].max(live.input_peak);
            }
        }
        let done = offset + frames;
        self.saved.saving = Some((chunk, done));
        if done < CHUNK {
            if offset == 0 {
                match store_soon() {
                    Some(mut store) => {
                        store.saving = Some(chunk);
                        self.saved.epoch = store.epoch;
                    }
                    None => self.saved.saving = None,
                }
            }
            return;
        }
        self.saved.saving = None;
        let Some(mut store) = store_soon() else {
            return;
        };
        store.saving = None;
        let begun = offset > 0 && store.epoch == self.saved.epoch;
        if store.generation != self.saved.generation || !begun {
            return;
        }
        let kind = if settled { Kind::Ready } else { Kind::Early };
        let (keep, side, layout) = (&self.saved.keep, &self.saved.keep_side, self.saved.layout);
        let at = match store.slots.iter().position(|slot| slot.chunk == chunk) {
            Some(at) => match (store.slots[at].kind, settled) {
                (Kind::Ready, _) | (_, false) => return,
                (Kind::Early, true) => at,
                (Kind::Held, true) => {
                    let same = (store.slots[at].data.iter())
                        .zip(keep.iter())
                        .all(|(a, b)| (a - b).abs() <= SAME);
                    if !same {
                        // The change made a difference: what it held goes, and this chunk is saved anew.
                        store.settle_held(false);
                        match store.farthest(chunk) {
                            Some(at) => at,
                            None => return,
                        }
                    } else {
                        store.matched += CHUNK as u64;
                        if store.matched >= window {
                            store.settle_held(true);
                        }
                        at
                    }
                }
            },
            None => match store.farthest(chunk) {
                Some(at) => at,
                None => return,
            },
        };
        let slot = &mut store.slots[at];
        slot.data.copy_from_slice(keep);
        (slot.chunk, slot.kind) = (chunk, kind);
        if slot.side.len() == side.len() {
            slot.side.copy_from_slice(side);
            slot.layout = layout;
        } else {
            slot.layout = 0;
        }
        store.version += 1;
    }
}

/// A chunk is settled (no tails from before the last jump missing) when the jump was to the song's start (`since`
/// 0), or the transport had played `window` frames since it by the chunk's start (`played`), loop wraps included: a
/// chunk after a wrap hears the tails of the loop's end, as every later pass does. (Counting from the jump's frame, as
/// before 0.0.36, kept the loop's first seconds early, yellow on the ruler, at every pass.)
fn settled(since: u64, played: u64, window: u64) -> bool {
    since == 0 || played >= window
}

/// What an edit changes in what was saved ([`changes`]).
#[derive(Clone, Debug, Default, PartialEq)]
struct Changed {
    /// The beats it changes for sure: forgotten.
    forget: Vec<(f64, f64)>,
    /// The beats it may change: held ([`hold`]); `None`: everywhere.
    hold: Option<Option<Vec<(f64, f64)>>>,
}

/// Before the live engine for `song` is built: forgets what the edit from `last` (the song the playing engine plays;
/// `None`: a song opened) changes, holds what it may change, and returns the generation the new engine saves into.
/// `rate`: the output's. `preview`: SOLO CLIP went on, off or to another clip (0.0.33): the same song, played in part,
/// so nothing is forgotten (saving waits meanwhile, [`set_paused`]).
pub fn prepare(last: Option<&Song>, song: &Song, rate: u32, preview: bool) -> u64 {
    let beats_per_frame = song.tempo_bpm / (60.0 * f64::from(rate.max(1)));
    let changed = match last {
        Some(_) if preview => Some(Changed::default()),
        Some(last) => changes(last, song),
        None => None,
    };
    let mut store = store();
    store.generation += 1;
    store.saving = None;
    let same = store.beats_per_frame == beats_per_frame;
    store.beats_per_frame = beats_per_frame;
    let changed = changed.filter(|_| same);
    let mut moved = false;
    let mut held = false;
    for slot in store.slots.iter_mut().filter(|slot| slot.chunk != FREE) {
        let beats = span(slot.chunk, slot.chunk + 1, beats_per_frame);
        let within = |spans: &[(f64, f64)]| spans.iter().any(|&(a, b)| a < beats.1 && beats.0 < b);
        let Some(changed) = &changed else {
            slot.chunk = FREE;
            moved = true;
            continue;
        };
        if within(&changed.forget) {
            slot.chunk = FREE;
            moved = true;
            continue;
        }
        let holds = match &changed.hold {
            None => false,
            Some(None) => true,
            Some(Some(spans)) => within(spans),
        };
        if holds {
            match slot.kind {
                Kind::Early => slot.chunk = FREE,
                _ => slot.kind = Kind::Held,
            }
            (moved, held) = (true, true);
        }
    }
    if held {
        store.matched = 0;
    }
    if moved {
        store.version += 1;
    }
    store.generation
}

/// A knob or a setting may have changed the sound (the app's thread), in `scope`'s beats (`None`: everywhere): what was
/// saved there is held back until the sound after it shows whether it did ([`Kind::Held`]).
pub fn hold(beats: Option<&[(f64, f64)]>) {
    let mut store = store();
    let beats_per_frame = store.beats_per_frame;
    let mut held = false;
    for slot in store.slots.iter_mut().filter(|slot| slot.chunk != FREE) {
        let (from, to) = span(slot.chunk, slot.chunk + 1, beats_per_frame);
        if beats.is_some_and(|spans| !spans.iter().any(|&(a, b)| a < to && from < b)) {
            continue;
        }
        match slot.kind {
            Kind::Early => slot.chunk = FREE,
            _ => slot.kind = Kind::Held,
        }
        held = true;
    }
    store.saving = None;
    store.epoch += 1;
    if held {
        store.matched = 0;
        store.version += 1;
    }
}

/// The beats a change of channel `index` of `song` may change the sound in ([`hold`]): its clips' (with their tails),
/// or `None` for all of them — the master, a bus, a channel others play through, a rack with a Modulator.
pub fn scope(song: &Song, index: usize) -> Option<Vec<(f64, f64)>> {
    let channel = song.channels.get(index)?;
    let routes = song.channels.iter().any(|c| {
        c.id != channel.id
            && c.rack
                .modules
                .iter()
                .any(|m| m.sidechain == Some(channel.id))
    });
    if index == 0 || channel.bus_id >= 0 || routes || modulates(channel) {
        return None;
    }
    Some(channel.lanes.iter().flat_map(lane_spans).collect())
}

fn modulates(channel: &Channel) -> bool {
    channel.rack.modules.iter().any(|m| m.type_id == MODULATOR)
}

/// What an edit from `last` to `song` changes ([`Changed`]), or `None` for everything (the tempo).
fn changes(last: &Song, song: &Song) -> Option<Changed> {
    if last.tempo_bpm != song.tempo_bpm {
        return None;
    }
    let mut changed = Changed::default();
    let widen = |scope: Option<Vec<(f64, f64)>>, changed: &mut Changed| {
        changed.hold = match (changed.hold.take(), scope) {
            (Some(None), _) | (_, None) => Some(None),
            (Some(Some(mut a)), Some(b)) => {
                a.extend(b);
                Some(Some(a))
            }
            (None, Some(b)) => Some(Some(b)),
        };
    };
    // A channel added or deleted: its clips' beats, and everywhere if others play through it.
    for (one, other) in [(last, song), (song, last)] {
        for (index, channel) in one.channels.iter().enumerate() {
            if other.channels.iter().any(|c| c.id == channel.id) {
                continue;
            }
            changed
                .forget
                .extend(channel.lanes.iter().flat_map(lane_spans));
            if scope(one, index).is_none() {
                widen(None, &mut changed);
            }
        }
    }
    for (index, b) in song.channels.iter().enumerate() {
        let Some((at, a)) = (last.channels.iter().enumerate()).find(|(_, c)| c.id == b.id) else {
            continue;
        };
        if sound_of(a) != sound_of(b) {
            let both = scope(last, at).zip(scope(song, index)).map(|(mut x, y)| {
                x.extend(y);
                x
            });
            widen(both, &mut changed);
        }
        if a.lanes == b.lanes {
            continue;
        }
        if a.lanes.len() != b.lanes.len() {
            (changed.forget).extend(a.lanes.iter().chain(&b.lanes).flat_map(lane_spans));
            continue;
        }
        for (x, y) in a.lanes.iter().zip(&b.lanes) {
            if x == y {
                continue;
            }
            if x.kind != y.kind || x.target != y.target {
                changed.forget.extend(lane_spans(x).chain(lane_spans(y)));
                continue;
            }
            // The clips one has and the other has not, as they are.
            let gone = x.clips.iter().filter(|c| !y.clips.contains(c));
            let new = y.clips.iter().filter(|c| !x.clips.contains(c));
            changed.forget.extend(gone.chain(new).map(clip_span));
        }
    }
    Some(changed)
}

/// What of a channel makes its sound: all but its lanes, name, colour, hidden tracks and view, its Analyzers and its
/// disabled modules.
fn sound_of(channel: &Channel) -> Channel {
    let mut c = channel.clone();
    c.lanes.clear();
    c.name.clear();
    (c.hue, c.zipped) = (0.0, false);
    c.file.view = [0.0; 2];
    c.file.preset_name.clear();
    c.file.record_armed = false;
    let enabled = |m: &crate::song::ModuleInstance| m.params.first().is_none_or(|&on| on >= 0.5);
    (c.rack.modules).retain(|m| m.type_id != ANALYZER && enabled(m));
    for module in &mut c.rack.modules {
        module.minimized = false;
    }
    c.rack.last_instance_id = 0;
    c
}

fn lane_spans(lane: &Lane) -> impl Iterator<Item = (f64, f64)> + '_ {
    lane.clips.iter().map(clip_span)
}

/// A clip's beats as the playlist draws it, repeats included (a visible length of 0 is its loop length, 0.0.33), with
/// its tail.
fn clip_span(clip: &crate::song::Clip) -> (f64, f64) {
    let ppq = f64::from(crate::song::PPQ);
    let start = f64::from(clip.start_tick) / ppq;
    let end = start + (clip.visible_ticks() / ppq).max(0.0);
    (start, end + TAIL_BEATS)
}

/// A setting or param change that makes no sound, which saved playback keeps what it saved through: one on an
/// Analyzer (`type_id` 26), or on a disabled module (`enabled` false; its Enable itself excepted: `enable` true).
pub fn silent_module(type_id: u16, enabled: bool, enable: bool) -> bool {
    type_id == ANALYZER || !enabled && !enable
}

/// The memory saved playback may take now, bytes, for the setting `choice` ([`MEMORY`]), holding `held` already.
fn budget(choice: u8, held: usize) -> usize {
    match choice {
        0 => crate::ui::transport_extras::system_memory().map_or(AUTO_FALLBACK, |memory| {
            let free = memory.total.saturating_sub(memory.used) as usize;
            (free + held) / 4
        }),
        OFF => 0,
        choice => MEMORY
            .get(usize::from(choice))
            .map_or(0, |&(_, bytes)| bytes),
    }
}

/// The app's frame, for the setting `choice` ([`MEMORY`]): takes memory for chunks while there is room (a few at a
/// time, so the audio thread always has some free), and gives back what the budget no longer allows, the chunks
/// farthest from the playhead first. A free chunk made for another layout of side floats is made again. Looks at the
/// free memory every second at most.
pub fn upkeep(choice: u8) {
    // The web has no clock std reads, and its row is hidden: it stays off there.
    if cfg!(target_arch = "wasm32") {
        return;
    }
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = std::time::Instant::now();
        if last.is_some_and(|at| now.duration_since(at).as_secs_f32() < 1.0) {
            return;
        }
        *last = Some(now);
    }
    let (count, free, playing, side) = {
        let store = store();
        (store.slots.len(), store.free(), store.playing, store.side)
    };
    let bytes = CHUNK_BYTES + 4 * side;
    let room = budget(choice, count * bytes) / bytes;
    ON.store(room > 0, Ordering::Relaxed);
    if count > room {
        let gone: Vec<Slot> = {
            let mut store = store();
            let mut gone = Vec::new();
            while store.slots.len() > room {
                let Some(at) = store.farthest(playing) else {
                    break;
                };
                gone.push(store.slots.swap_remove(at));
            }
            store.version += 1;
            gone
        };
        drop(gone);
        return;
    }
    let slot = || Slot {
        chunk: FREE,
        kind: Kind::Ready,
        data: vec![0.0; 2 * CHUNK].into_boxed_slice(),
        side: vec![0.0; side].into_boxed_slice(),
        layout: 0,
    };
    // Free chunks of another layout, a few at a time.
    let stale = {
        let store = store();
        (store.slots.iter())
            .filter(|s| s.chunk == FREE && s.side.len() != side)
            .count()
            .min(GROW)
    };
    if stale > 0 {
        let mut new: Vec<Slot> = (0..stale).map(|_| slot()).collect();
        let mut old = Vec::new();
        {
            let mut store = store();
            for s in store.slots.iter_mut() {
                if s.chunk == FREE
                    && s.side.len() != side
                    && let Some(fresh) = new.pop()
                {
                    old.push(std::mem::replace(s, fresh));
                }
            }
        }
        drop(old);
    }
    let take = (room - count).min(GROW).min(SPARE.saturating_sub(free));
    if take == 0 {
        return;
    }
    let new: Vec<Slot> = (0..take).map(|_| slot()).collect();
    store().slots.extend(new);
}

/// What the ruler shows: the saved beats as spans, merged, the early ones, the held ones and the chunk being saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub saved: Vec<(f64, f64)>,
    pub early: Vec<(f64, f64)>,
    pub held: Vec<(f64, f64)>,
    pub saving: Option<(f64, f64)>,
}

/// [`View`] now (worked out again only after a change); none while SOLO CLIP is on ([`set_paused`]).
pub fn view() -> View {
    if paused() {
        return View::default();
    }
    static CACHE: Mutex<(u64, f64, View)> = Mutex::new((
        u64::MAX,
        0.0,
        View {
            saved: Vec::new(),
            early: Vec::new(),
            held: Vec::new(),
            saving: None,
        },
    ));
    let (version, beats_per_frame, chunks, saving) = {
        let store = store();
        let mut cache = CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.0 == store.version && cache.1 == store.beats_per_frame {
            let now = store.saving.map(|c| span(c, c + 1, store.beats_per_frame));
            cache.2.saving = now;
            return cache.2.clone();
        }
        let chunks: Vec<(u64, Kind)> = (store.slots.iter())
            .filter(|slot| slot.chunk != FREE)
            .map(|slot| (slot.chunk, slot.kind))
            .collect();
        (store.version, store.beats_per_frame, chunks, store.saving)
    };
    let spans = |kind: Kind| {
        let mut chunks: Vec<u64> = (chunks.iter())
            .filter(|c| c.1 == kind)
            .map(|c| c.0)
            .collect();
        chunks.sort_unstable();
        let mut out: Vec<(f64, f64)> = Vec::new();
        let mut run: Option<(u64, u64)> = None;
        for chunk in chunks {
            run = match run {
                Some((from, to)) if to == chunk => Some((from, chunk + 1)),
                Some((from, to)) => {
                    out.push(span(from, to, beats_per_frame));
                    Some((chunk, chunk + 1))
                }
                None => Some((chunk, chunk + 1)),
            };
        }
        if let Some((from, to)) = run {
            out.push(span(from, to, beats_per_frame));
        }
        out
    };
    let view = View {
        saved: spans(Kind::Ready),
        early: spans(Kind::Early),
        held: spans(Kind::Held),
        saving: saving.map(|c| span(c, c + 1, beats_per_frame)),
    };
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *cache = (version, beats_per_frame, view.clone());
    view
}

/// Chunks `from..to` in beats.
fn span(from: u64, to: u64, beats_per_frame: f64) -> (f64, f64) {
    let at = |chunk: u64| chunk as f64 * CHUNK as f64 * beats_per_frame;
    (at(from), at(to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_choices_are_auto_off_and_the_fixed_ones() {
        let labels: Vec<&str> = MEMORY.iter().map(|&(label, _)| label).collect();
        assert_eq!(
            labels,
            ["Auto", "Off", "128 MB", "256 MB", "512 MB", "1 GB"]
        );
        assert_eq!(budget(OFF, 0), 0);
        assert_eq!(budget(2, 0), 128 << 20);
        assert!(budget(0, 0) > 0);
    }

    #[test]
    fn a_full_store_gives_up_the_chunk_farthest_from_the_playhead() {
        let slot = |chunk, kind| Slot {
            chunk,
            kind,
            data: Box::default(),
            side: Box::default(),
            layout: 0,
        };
        let store = Store {
            generation: 0,
            slots: vec![
                slot(3, Kind::Ready),
                slot(40, Kind::Ready),
                slot(9, Kind::Ready),
                slot(4, Kind::Early),
            ],
            beats_per_frame: 0.0,
            saving: None,
            playing: 0,
            version: 0,
            epoch: 0,
            side: 0,
            matched: 0,
        };
        assert_eq!(store.farthest(10), Some(1));
        assert_eq!(store.farthest(38), Some(0));
        assert!(store.ready_all(9..10));
        // An early chunk is not played.
        assert!(!store.ready_all(3..5));
    }

    #[test]
    fn a_clip_edit_forgets_its_beats_a_name_nothing_and_a_module_edit_holds() {
        let mut song = Song::default();
        song.add_channel(crate::song::ChannelKind::Synth(
            crate::song::SynthKind::MiniSynth,
        ));
        let last = song.clone();
        assert_eq!(changes(&last, &song), Some(Changed::default()));
        let mut tempo = song.clone();
        tempo.tempo_bpm += 1.0;
        assert_eq!(changes(&last, &tempo), None);
        // A name, a colour and an Analyzer make no sound.
        let mut named = song.clone();
        named.channels[1].name = "Lead".into();
        named.channels[1].hue += 0.3;
        named.channels[1].rack.add(ANALYZER);
        assert_eq!(changes(&last, &named), Some(Changed::default()));
        // A module change holds the channel's beats (none: it has no clips); the master's everything.
        let mut module = song.clone();
        module.channels[1].rack.add(4);
        assert_eq!(
            changes(&last, &module).unwrap().hold,
            Some(Some(Vec::new()))
        );
        let mut master = song.clone();
        master.channels[0].rack.add(4);
        assert_eq!(changes(&last, &master).unwrap().hold, Some(None));
    }

    #[test]
    fn a_loops_first_seconds_settle_on_its_second_pass() {
        let (window, chunk) = (96_000, CHUNK as u64);
        // Play at a loop starting at bar 5 (frame 480 000): its first 2 s are early on the first pass…
        assert!(!settled(480_000, 0, window));
        assert!(!settled(480_000, 11 * chunk, window));
        assert!(settled(480_000, 12 * chunk, window));
        // …and on the next pass, back at the loop's start, the frames played count on: settled.
        assert!(settled(480_000, 40 * chunk, window));
        // A Play at the song's start needs no settling.
        assert!(settled(0, 0, window));
    }

    #[test]
    fn the_meter_steps_cover_the_segment() {
        assert_eq!(Player::steps(0, 512), 0..1);
        assert_eq!(Player::steps(500, 30), 0..2);
        assert_eq!(Player::steps(CHUNK - 1, 1), STEPS - 1..STEPS);
    }
}
