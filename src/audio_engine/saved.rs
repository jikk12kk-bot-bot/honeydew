//! Saved playback (0.0.31, anti-crackle): what the transport plays is saved as it plays, in [`CHUNK`]-frame chunks of
//! the master's output (before the click), and a part played again comes from what was saved: the racks rest
//! meanwhile, so a song too heavy to render live plays its saved parts without a crackle.
//!
//! - **Saving.** A chunk is saved while the transport rolls at the song's own tempo with nothing live going on (no key
//!   or knob for [`LIVE_HOLD_S`] seconds, no input monitor, REC not armed), once the engine has played on for
//!   [`SETTLE_S`] seconds since the last jump (Play, a seek, an edit's re-sync), so the tails before it are in it. The
//!   start of the song needs no settling.
//! - **Playing.** From a chunk boundary with the next [`AHEAD`] chunks saved, the engine stops rendering and the
//!   chunks play. [`WARM`] chunks before the saved part ends, the engine jumps back in (a re-sync where it is) and
//!   renders unheard, so the chunk after the saved part plays on from a warm engine without a seam.
//! - **Edits** forget the parts they change ([`prepare`]): a clip's notes, hits or automation, the beats it spans and
//!   [`TAIL_BEATS`] after; anything else (a module, a param, the mixer, the tempo) everything.
//! - **Memory** is the `Saved playback memory:` setting's ([`MEMORY`]), apart from the samples': `Auto` is a quarter
//!   of the memory free (with what is saved), looked at again while it saves. Full, the chunk farthest from the
//!   playhead goes. The memory is taken and given back off the audio thread ([`upkeep`]); the audio thread only fills
//!   chunks already there.
//!
//! The ruler shows the saved parts in the theme's `saved` colour and the chunk being saved in `saving` ([`view`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use honeydew_audio::device::AudioRenderer;

use super::SongAudioEngine;
use crate::song::{Lane, Song};

/// Frames per chunk: 0.17 s at 48 kHz.
pub const CHUNK: usize = 8192;
/// Bytes per chunk: stereo f32.
const CHUNK_BYTES: usize = 2 * CHUNK * 4;
/// Chunks ahead that must be saved for the engine to rest, and the chunks it renders unheard before a saved part ends.
const AHEAD: u64 = 12;
const WARM: u64 = 6;
/// Seconds of playing on before a chunk may be saved, and of quiet after a live key or knob.
const SETTLE_S: f32 = 2.0;
const LIVE_HOLD_S: f32 = 3.0;
/// Beats after a changed clip an edit forgets too: its notes' tails.
pub const TAIL_BEATS: f64 = 16.0;
/// Chunks kept free for the audio thread to fill while it saves, at most this many taken per [`upkeep`].
const SPARE: usize = 24;
const GROW: usize = 64;
/// `Auto` where the platform does not say how much memory is free.
const AUTO_FALLBACK: usize = 256 << 20;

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

struct Slot {
    chunk: u64,
    data: Box<[f32]>,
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
    /// Bumped by [`forget_all`]: a chunk begun before it is not saved.
    epoch: u64,
}

static STORE: Mutex<Store> = Mutex::new(Store {
    generation: 0,
    slots: Vec::new(),
    beats_per_frame: 0.0,
    saving: None,
    playing: 0,
    version: 0,
    epoch: 0,
});

/// Saving on (the setting is not `Off`, and there is memory for it).
static ON: AtomicBool = AtomicBool::new(false);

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
    fn has(&self, chunk: u64) -> bool {
        self.slots.iter().any(|slot| slot.chunk == chunk)
    }

    fn has_all(&self, chunks: std::ops::Range<u64>) -> bool {
        chunks.into_iter().all(|chunk| self.has(chunk))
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
}

/// The engine's side: where it stands with the saved chunks.
pub(super) struct Player {
    /// The store generation it saves into; `u64::MAX` (an export's, a test's engine): never.
    pub generation: u64,
    mode: Mode,
    /// Its instruments and effects stood still while chunks played: a re-sync must come before it renders again.
    stale: bool,
    /// The frame it has played on from since its last jump.
    since: u64,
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
            live_until: 0,
            saving: None,
            epoch: 0,
            keep: Box::default(),
            reading: None,
            read: Box::default(),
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

    /// Takes over `old`'s place: an edit's engine, built for generation `self.generation`.
    pub(super) fn take_over(&mut self, old: &mut Self) {
        let generation = self.generation;
        std::mem::swap(self, old);
        self.generation = generation;
        // A chunk read stays good if the edit kept it; one being saved holds the old song.
        (self.saving, self.reading) = (None, None);
    }
}

/// Saved playback on now, for the render loop's chunk stops.
pub(super) fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

impl SongAudioEngine {
    /// The engine plays saved chunks and saves them: the live one, for the store's generation `generation`
    /// ([`prepare`]). Takes its two chunk buffers now.
    pub fn save_playback(&mut self, generation: u64) {
        self.saved.generation = generation;
        if self.saved.keep.is_empty() {
            self.saved.keep = vec![0.0; 2 * CHUNK].into_boxed_slice();
            self.saved.read = vec![0.0; 2 * CHUNK].into_boxed_slice();
        }
    }

    /// A jump (Play, a seek, a count-in's end), before its re-sync: it plays on from here. An engine that rested
    /// while saved chunks played is silenced first: its voices and effects stood still.
    pub(super) fn saved_jump(&mut self) {
        if self.saved.stale {
            self.reset_sound();
        }
        let saved = &mut self.saved;
        (saved.since, saved.saving, saved.reading) = (self.frame, None, None);
        if saved.mode != Mode::Render {
            saved.mode = Mode::Render;
        }
        saved.stale = false;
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
        if self.saved.generation == u64::MAX || self.saved.read.is_empty() {
            return Heard::Engine;
        }
        let chunk = self.frame / CHUNK as u64;
        let offset = (self.frame % CHUNK as u64) as usize;
        let quiet = self.rendered >= self.saved.live_until
            && self.monitor.is_none()
            && !self.armed
            && self.ping.is_none();
        let ok = on()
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
                if let Some(slot) = store.slots.iter().find(|slot| slot.chunk == chunk) {
                    self.saved.read.copy_from_slice(&slot.data);
                    self.saved.reading = Some(chunk);
                    have = true;
                    let next = chunk + 1;
                    match self.saved.mode {
                        Mode::Render if offset == 0 && !self.saved.stale => {
                            if store.has_all(next..next + AHEAD) {
                                self.saved.mode = Mode::Rest;
                            }
                        }
                        Mode::Rest if offset == 0 && !store.has_all(next..next + WARM) => {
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
                    // The saved chunks stopped short (a live key, a knob, an edit): the engine jumps back in here.
                    self.reset_sound();
                    self.resync();
                    self.saved.stale = false;
                    self.saved.since = self.frame;
                }
                Heard::Engine
            }
            Mode::Rest => {
                self.saved.stale = true;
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

    /// After a segment of `frames` the engine rendered and was heard: the master's sound (before the click) into the
    /// chunk being saved, which goes into the store once whole.
    pub(super) fn saved_keep(&mut self, frames: usize) {
        if self.saved.generation == u64::MAX || self.saved.keep.is_empty() {
            return;
        }
        let chunk = self.frame / CHUNK as u64;
        let offset = (self.frame % CHUNK as u64) as usize;
        let master = &self.buffers[0];
        let frames = frames.min(master.left.len()).min(master.right.len());
        let settled = self.saved.since == 0
            || chunk * CHUNK as u64 >= self.saved.since + (SETTLE_S * self.sample_rate) as u64;
        let ok = on()
            && self.rolling()
            && self.tempo_bpm == self.built_bpm
            && self.rendered >= self.saved.live_until
            && self.monitor.is_none()
            && !self.armed
            && !self.saved.stale
            && settled
            && offset + frames <= CHUNK;
        if !ok {
            self.saved.saving = None;
            return;
        }
        if offset == 0 && self.saved.reading != Some(chunk) {
            self.saved.saving = Some((chunk, 0));
        }
        let Some((at_chunk, done)) = self.saved.saving else {
            return;
        };
        if at_chunk != chunk || done != offset {
            self.saved.saving = None;
            return;
        }
        let pairs = self.saved.keep[2 * offset..2 * (offset + frames)].chunks_exact_mut(2);
        for ((pair, &l), &r) in pairs
            .zip(&master.left[..frames])
            .zip(&master.right[..frames])
        {
            (pair[0], pair[1]) = (l, r);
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
        if store.generation != self.saved.generation || store.has(chunk) || !begun {
            return;
        }
        if let Some(at) = store.farthest(chunk) {
            let slot = &mut store.slots[at];
            slot.data.copy_from_slice(&self.saved.keep);
            slot.chunk = chunk;
            store.version += 1;
        }
    }
}

/// Before the live engine for `song` is built: forgets what the edit from `last` (the song the playing engine plays;
/// `None`: a song opened) changes, and returns the generation the new engine saves into. `rate`: the output's.
pub fn prepare(last: Option<&Song>, song: &Song, rate: u32) -> u64 {
    let beats_per_frame = song.tempo_bpm / (60.0 * f64::from(rate.max(1)));
    let changed = match last {
        Some(last) => changes(last, song),
        None => None,
    };
    let mut store = store();
    store.generation += 1;
    store.saving = None;
    let same = store.beats_per_frame == beats_per_frame;
    store.beats_per_frame = beats_per_frame;
    let mut forgot = false;
    for slot in store.slots.iter_mut().filter(|slot| slot.chunk != FREE) {
        let (from, to) = (
            slot.chunk as f64 * CHUNK as f64 * beats_per_frame,
            (slot.chunk + 1) as f64 * CHUNK as f64 * beats_per_frame,
        );
        let forget = match (&changed, same) {
            (Some(spans), true) => spans.iter().any(|&(a, b)| a < to && from < b),
            _ => true,
        };
        if forget {
            slot.chunk = FREE;
            forgot = true;
        }
    }
    if forgot {
        store.version += 1;
    }
    store.generation
}

/// A knob or a setting changed the sound (the app's thread): nothing saved stays.
pub fn forget_all() {
    let mut store = store();
    let mut forgot = false;
    for slot in store.slots.iter_mut().filter(|slot| slot.chunk != FREE) {
        slot.chunk = FREE;
        forgot = true;
    }
    store.saving = None;
    store.epoch += 1;
    if forgot {
        store.version += 1;
    }
}

/// The beats an edit from `last` to `song` changes the sound in, or `None` for all of it: only clip changes are
/// placed (their spans, and [`TAIL_BEATS`] after).
fn changes(last: &Song, song: &Song) -> Option<Vec<(f64, f64)>> {
    if last.tempo_bpm != song.tempo_bpm || last.channels.len() != song.channels.len() {
        return None;
    }
    let mut spans = Vec::new();
    for (a, b) in last.channels.iter().zip(&song.channels) {
        if a.id != b.id || !same_but_lanes(a, b) {
            return None;
        }
        if a.lanes == b.lanes {
            continue;
        }
        if a.lanes.len() != b.lanes.len() {
            spans.extend(a.lanes.iter().chain(&b.lanes).flat_map(lane_spans));
            continue;
        }
        for (x, y) in a.lanes.iter().zip(&b.lanes) {
            if x == y {
                continue;
            }
            if x.kind != y.kind || x.target != y.target {
                spans.extend(lane_spans(x).chain(lane_spans(y)));
                continue;
            }
            // The clips one has and the other has not, as they are.
            let gone = x.clips.iter().filter(|c| !y.clips.contains(c));
            let new = y.clips.iter().filter(|c| !x.clips.contains(c));
            spans.extend(gone.chain(new).map(clip_span));
        }
    }
    Some(spans)
}

/// A channel's everything but its lanes is the same: its rack, params, sends, kit.
fn same_but_lanes(a: &crate::song::Channel, b: &crate::song::Channel) -> bool {
    let mut a = a.clone();
    a.lanes.clone_from(&b.lanes);
    a == *b
}

fn lane_spans(lane: &Lane) -> impl Iterator<Item = (f64, f64)> + '_ {
    lane.clips.iter().map(clip_span)
}

/// A clip's beats, with its tail.
fn clip_span(clip: &crate::song::Clip) -> (f64, f64) {
    let ppq = f64::from(crate::song::PPQ);
    let start = f64::from(clip.start_tick) / ppq;
    let end = start + clip.visible_len_beats.max(0.0);
    (start, end + TAIL_BEATS)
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
/// farthest from the playhead first. Looks at the free memory every second at most.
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
    let (count, free, playing) = {
        let store = store();
        (store.slots.len(), store.free(), store.playing)
    };
    let room = budget(choice, count * CHUNK_BYTES) / CHUNK_BYTES;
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
    let take = (room - count).min(GROW).min(SPARE.saturating_sub(free));
    if take == 0 {
        return;
    }
    let new: Vec<Slot> = (0..take)
        .map(|_| Slot {
            chunk: FREE,
            data: vec![0.0; 2 * CHUNK].into_boxed_slice(),
        })
        .collect();
    store().slots.extend(new);
}

/// What the ruler shows: the saved beats as spans, merged, and the chunk being saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub saved: Vec<(f64, f64)>,
    pub saving: Option<(f64, f64)>,
}

/// [`View`] now (worked out again only after a change).
pub fn view() -> View {
    static CACHE: Mutex<(u64, f64, View)> = Mutex::new((
        u64::MAX,
        0.0,
        View {
            saved: Vec::new(),
            saving: None,
        },
    ));
    let (version, beats_per_frame, mut chunks, saving) = {
        let store = store();
        let mut cache = CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.0 == store.version && cache.1 == store.beats_per_frame {
            let now = store.saving.map(|c| span(c, c + 1, store.beats_per_frame));
            cache.2.saving = now;
            return cache.2.clone();
        }
        let chunks: Vec<u64> = (store.slots.iter())
            .map(|slot| slot.chunk)
            .filter(|&chunk| chunk != FREE)
            .collect();
        (store.version, store.beats_per_frame, chunks, store.saving)
    };
    chunks.sort_unstable();
    let mut saved: Vec<(f64, f64)> = Vec::new();
    let mut run: Option<(u64, u64)> = None;
    for chunk in chunks {
        run = match run {
            Some((from, to)) if to == chunk => Some((from, chunk + 1)),
            Some((from, to)) => {
                saved.push(span(from, to, beats_per_frame));
                Some((chunk, chunk + 1))
            }
            None => Some((chunk, chunk + 1)),
        };
    }
    if let Some((from, to)) = run {
        saved.push(span(from, to, beats_per_frame));
    }
    let view = View {
        saved,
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
        let slot = |chunk| Slot {
            chunk,
            data: Box::default(),
        };
        let store = Store {
            generation: 0,
            slots: vec![slot(3), slot(40), slot(9)],
            beats_per_frame: 0.0,
            saving: None,
            playing: 0,
            version: 0,
            epoch: 0,
        };
        assert_eq!(store.farthest(10), Some(1));
        assert_eq!(store.farthest(38), Some(0));
        assert!(store.has_all(9..10));
        assert!(!store.has_all(3..5));
    }

    #[test]
    fn a_clip_edit_forgets_its_beats_and_a_module_edit_everything() {
        let song = Song::default();
        let last = song.clone();
        assert_eq!(changes(&last, &song), Some(Vec::new()));
        let mut tempo = song.clone();
        tempo.tempo_bpm += 1.0;
        assert_eq!(changes(&last, &tempo), None);
    }
}
