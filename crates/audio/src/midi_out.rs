//! MIDI Out (module type [`MIDI_OUT`]), Honeydew's own instrument (0.0.38): every note it gets, past the channel's note
//! effects, and the channel's Pitch Bend and MIDI CCs, go to the MIDI output device (Settings `Output device:`) on its
//! MIDI channel instead of making a sound. With Clock on it also sends MIDI clock (24 a beat while the song plays)
//! and Start, Stop, Continue and the song position, so a drum machine or a synth's arpeggiator follows the song.
//!
//! The audio thread never talks to a device: each message goes into a lock-free [`queue`] with the engine frame it
//! belongs to ([`set_frame`]); the app's sender thread takes them out and sends each when its sound is heard
//! ([`mark`]: the frame of the buffer being rendered, when, and how much later it plays).
//!
//! **Params:** 0 Enable, [`CHANNEL`] `round(15v)` (MIDI channel 1…16), [`CLOCK`] on above 0.5.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use crate::ProcessContext;
use crate::instrument::Instrument;

/// The module type: Honeydew's own id, which a song file keeps apart from FL Studio Mobile's modules.
pub const MIDI_OUT: u16 = 1015;
pub const CHANNEL: usize = 1;
pub const CLOCK: usize = 2;
/// Enable and the two above.
pub const PARAMS: usize = 3;
pub const DEFAULTS: [f32; PARAMS] = [1.0, 0.0, 0.0];
/// The channel menu's items.
pub const CHANNELS: [&str; 16] = [
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
];

/// The channel params read: Pitch Bend, and the MIDI CCs from #0 at 7.
const PITCH_BEND: usize = 4;
const FIRST_CC: usize = 7;
/// MIDI clocks a beat.
const PPQN: f64 = 24.0;

/// One message for the device: the engine frame it sounds at, its bytes (1 to 3) and how many.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message {
    pub frame: u64,
    pub bytes: [u8; 3],
    pub len: u8,
}

impl Message {
    pub fn data(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len).min(3)]
    }
}

/// Messages held for the sender; more are dropped until it takes some.
const SLOTS: usize = 4096;

/// A bounded lock-free queue, many producers (the engine's threads) and one consumer (the sender), after Dmitry
/// Vyukov's: each slot's sequence says whose turn it is. Kept as the sequence minus the slot's index, so the empty
/// queue is all zeros.
pub struct Queue {
    seq: [AtomicUsize; SLOTS],
    frame: [AtomicU64; SLOTS],
    msg: [AtomicU32; SLOTS],
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl Queue {
    const fn new() -> Self {
        Self {
            seq: [const { AtomicUsize::new(0) }; SLOTS],
            frame: [const { AtomicU64::new(0) }; SLOTS],
            msg: [const { AtomicU32::new(0) }; SLOTS],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    /// Adds `message`; `false` when the queue is full. Never blocks or allocates.
    pub fn push(&self, message: Message) -> bool {
        let packed = u32::from_le_bytes([
            message.bytes[0],
            message.bytes[1],
            message.bytes[2],
            message.len,
        ]);
        let mut pos = self.head.load(Ordering::Relaxed);
        loop {
            let slot = pos % SLOTS;
            let seq = self.seq[slot].load(Ordering::Acquire).wrapping_add(slot);
            match seq.wrapping_sub(pos) as isize {
                0 => match self.head.compare_exchange_weak(
                    pos,
                    pos.wrapping_add(1),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => {
                        self.frame[slot].store(message.frame, Ordering::Relaxed);
                        self.msg[slot].store(packed, Ordering::Relaxed);
                        let next = pos.wrapping_add(1).wrapping_sub(slot);
                        self.seq[slot].store(next, Ordering::Release);
                        return true;
                    }
                    Err(now) => pos = now,
                },
                d if d < 0 => return false,
                _ => pos = self.head.load(Ordering::Relaxed),
            }
        }
    }

    /// The oldest message, if any.
    pub fn pop(&self) -> Option<Message> {
        let mut pos = self.tail.load(Ordering::Relaxed);
        loop {
            let slot = pos % SLOTS;
            let seq = self.seq[slot].load(Ordering::Acquire).wrapping_add(slot);
            match seq.wrapping_sub(pos.wrapping_add(1)) as isize {
                0 => match self.tail.compare_exchange_weak(
                    pos,
                    pos.wrapping_add(1),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => {
                        let frame = self.frame[slot].load(Ordering::Relaxed);
                        let packed = self.msg[slot].load(Ordering::Relaxed);
                        let next = pos.wrapping_add(SLOTS).wrapping_sub(slot);
                        self.seq[slot].store(next, Ordering::Release);
                        let [a, b, c, len] = packed.to_le_bytes();
                        return Some(Message {
                            frame,
                            bytes: [a, b, c],
                            len,
                        });
                    }
                    Err(now) => pos = now,
                },
                d if d < 0 => return None,
                _ => pos = self.tail.load(Ordering::Relaxed),
            }
        }
    }
}

static QUEUE: Queue = Queue::new();

/// The messages for the device.
pub fn queue() -> &'static Queue {
    &QUEUE
}

/// A device is open (the sender is taking messages): without one the modules send nothing.
static OPEN: AtomicBool = AtomicBool::new(false);

pub fn set_open(open: bool) {
    OPEN.store(open, Ordering::Relaxed);
}

/// The engine frame the next rendered audio starts at, set by the engine before each part it renders.
static FRAME: AtomicU64 = AtomicU64::new(0);

pub fn set_frame(frame: u64) {
    FRAME.store(frame, Ordering::Relaxed);
}

/// The buffer the engine renders now: its first frame, the nanoseconds (since the first mark) at which it began, the
/// frames until it is heard, and the sample rate. A sequence lock: odd while it is written.
struct Mark {
    version: AtomicU64,
    frame: AtomicU64,
    nanos: AtomicU64,
    delay: AtomicU64,
    rate: AtomicU32,
}

static MARK: Mark = Mark {
    version: AtomicU64::new(0),
    frame: AtomicU64::new(0),
    nanos: AtomicU64::new(0),
    delay: AtomicU64::new(0),
    rate: AtomicU32::new(0),
};

/// Nanoseconds on the output's clock ([`crate::device::clock`]); 0 on the web, which has none (and no MIDI output).
pub fn now_nanos() -> u64 {
    crate::device::clock().map_or(0, |ns| ns.max(0) as u64)
}

/// The engine begins a buffer at `frame`, `delay` frames before it is heard, at `rate` Hz.
pub fn mark(frame: u64, delay: u64, rate: f32) {
    let nanos = now_nanos();
    MARK.version.fetch_add(1, Ordering::AcqRel);
    MARK.frame.store(frame, Ordering::Relaxed);
    MARK.nanos.store(nanos, Ordering::Relaxed);
    MARK.delay.store(delay, Ordering::Relaxed);
    MARK.rate.store(rate.to_bits(), Ordering::Relaxed);
    MARK.version.fetch_add(1, Ordering::AcqRel);
}

/// When the message at engine frame `frame` is heard, in [`now_nanos`]; `None` before the first mark.
pub fn due_nanos(frame: u64) -> Option<u64> {
    loop {
        let before = MARK.version.load(Ordering::Acquire);
        if before & 1 == 1 {
            std::hint::spin_loop();
            continue;
        }
        let at = MARK.frame.load(Ordering::Relaxed);
        let nanos = MARK.nanos.load(Ordering::Relaxed);
        let delay = MARK.delay.load(Ordering::Relaxed);
        let rate = f32::from_bits(MARK.rate.load(Ordering::Relaxed));
        if MARK.version.load(Ordering::Acquire) != before {
            continue;
        }
        if rate.is_nan() || rate <= 0.0 {
            return None;
        }
        let frames = frame as f64 - at as f64 + delay as f64;
        let due = nanos as f64 + frames * 1e9 / f64::from(rate);
        return Some(due.max(0.0) as u64);
    }
}

/// The MIDI Out instrument: no sound; its messages go into the [`queue`].
pub struct MidiOut {
    params: [f32; PARAMS],
    /// The engine frame its next frame is, and the [`FRAME`] it was worked out from.
    pos: u64,
    seen: u64,
    /// The keys it sent a note-on for and no note-off yet, by MIDI channel.
    down: [[bool; 128]; 16],
    /// The clock: the transport was playing, and the beat the next block was due at.
    playing: bool,
    next_beat: f64,
    /// The bend and each CC as last set, `None` until the first: the engine sets them all at build and on a seek,
    /// and only a change since goes out (a CC sent for every build would flood the device, and #120 to #127 change
    /// its mode).
    last_bend: Option<u16>,
    last_cc: [Option<u8>; 128],
    /// An offline render's: what it plays is not live, and sends nothing.
    offline: bool,
}

impl Default for MidiOut {
    fn default() -> Self {
        Self::new()
    }
}

impl MidiOut {
    pub fn new() -> Self {
        Self {
            params: DEFAULTS,
            pos: 0,
            seen: u64::MAX,
            down: [[false; 128]; 16],
            playing: false,
            next_beat: 0.0,
            last_bend: None,
            last_cc: [None; 128],
            offline: false,
        }
    }

    /// One for an offline render (an export): it sends nothing.
    pub fn offline() -> Self {
        Self {
            offline: true,
            ..Self::new()
        }
    }

    fn channel(&self) -> u8 {
        (self.params[CHANNEL].clamp(0.0, 1.0) * 15.0).round() as u8
    }

    /// The engine frame of what happens now: [`FRAME`] when the engine moved on since, else where its blocks left it.
    fn now(&mut self) -> u64 {
        let frame = FRAME.load(Ordering::Relaxed);
        if frame != self.seen {
            (self.seen, self.pos) = (frame, frame);
        }
        self.pos
    }

    fn send(&mut self, offset: u64, bytes: &[u8]) {
        if self.offline || !OPEN.load(Ordering::Relaxed) || bytes.is_empty() {
            return;
        }
        let mut message = Message {
            frame: self.now() + offset,
            bytes: [0; 3],
            len: bytes.len().min(3) as u8,
        };
        message.bytes[..bytes.len().min(3)].copy_from_slice(&bytes[..bytes.len().min(3)]);
        let _ = QUEUE.push(message);
    }

    /// Note-offs for every key it holds.
    fn release_all(&mut self) {
        for ch in 0..16u8 {
            for key in 0..128u8 {
                if std::mem::take(&mut self.down[usize::from(ch)][usize::from(key)]) {
                    self.send(0, &[0x80 | ch, key, 0]);
                }
            }
        }
    }

    /// Song Position Pointer: `beat` in sixteenths, 14 bits.
    fn position(&mut self, offset: u64, beat: f64) {
        let sixteenths = (beat.max(0.0) * 4.0).floor().min(16_383.0) as u16;
        self.send(
            offset,
            &[0xF2, (sixteenths & 0x7F) as u8, (sixteenths >> 7) as u8],
        );
    }

    /// The clock for a block of `frames` from `context`: Start or Continue as the song starts, Stop as it stops, the
    /// position again after a jump, and a clock on every 1/24 beat.
    fn clock(&mut self, frames: usize, context: &ProcessContext) {
        let beat = context.start_beat;
        if !context.playing {
            if self.playing {
                self.playing = false;
                self.send(0, &[0xFC]);
            }
            return;
        }
        if !self.playing || (beat - self.next_beat).abs() > 1e-6 {
            if self.playing {
                self.send(0, &[0xFC]);
            }
            self.playing = true;
            if beat.abs() < 1e-9 {
                self.send(0, &[0xFA]);
            } else {
                self.position(0, beat);
                self.send(0, &[0xFB]);
            }
        }
        let beats_per_frame = f64::from(context.tempo_bpm) / 60.0 / f64::from(context.sample_rate);
        let end = beat + beats_per_frame * frames as f64;
        if beats_per_frame > 0.0 && beats_per_frame.is_finite() {
            let mut pulse = (beat * PPQN - 1e-9).ceil();
            while pulse / PPQN < end {
                let offset = ((pulse / PPQN - beat) / beats_per_frame).round().max(0.0) as u64;
                self.send(offset, &[0xF8]);
                pulse += 1.0;
            }
        }
        self.next_beat = end;
    }
}

impl Instrument for MidiOut {
    fn set_parameter(&mut self, index: usize, value: f32) {
        if index >= PARAMS || !value.is_finite() {
            return;
        }
        let before = self.channel();
        self.params[index] = value.clamp(0.0, 1.0);
        if index == CHANNEL && self.channel() != before {
            self.release_all();
        }
        if index == CLOCK && value < 0.5 && self.playing {
            self.playing = false;
            self.send(0, &[0xFC]);
        }
    }

    fn note_on(&mut self, key: u8, velocity: f32, _pan: f32) {
        let (ch, key) = (self.channel(), key.min(127));
        let velocity = (velocity.clamp(0.0, 1.0) * 127.0).round().max(1.0) as u8;
        self.down[usize::from(ch)][usize::from(key)] = true;
        self.send(0, &[0x90 | ch, key, velocity]);
    }

    fn note_off(&mut self, key: u8) {
        let key = key.min(127);
        for ch in 0..16u8 {
            if std::mem::take(&mut self.down[usize::from(ch)][usize::from(key)]) {
                self.send(0, &[0x80 | ch, key, 0]);
            }
        }
    }

    fn all_notes_off(&mut self) {
        self.release_all();
    }

    fn reset(&mut self) {
        self.release_all();
        if self.playing {
            self.playing = false;
            self.send(0, &[0xFC]);
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], context: ProcessContext) {
        let frames = left.len().min(right.len());
        self.now();
        if self.params[CLOCK] >= 0.5 {
            self.clock(frames, &context);
        }
        self.pos += frames as u64;
    }

    fn set_controller(&mut self, index: usize, value: f32) {
        let ch = self.channel();
        let value = value.clamp(0.0, 1.0);
        match index {
            PITCH_BEND => {
                let bend = (value * 16_383.0).round() as u16;
                if self
                    .last_bend
                    .replace(bend)
                    .is_some_and(|last| last != bend)
                {
                    self.send(0, &[0xE0 | ch, (bend & 0x7F) as u8, (bend >> 7) as u8]);
                }
            }
            i if (FIRST_CC..FIRST_CC + 128).contains(&i) => {
                let cc = i - FIRST_CC;
                let byte = (value * 127.0).round() as u8;
                if self.last_cc[cc]
                    .replace(byte)
                    .is_some_and(|last| last != byte)
                {
                    self.send(0, &[0xB0 | ch, cc as u8, byte]);
                }
            }
            _ => {}
        }
    }

    /// Its pedal goes out as CC #64 and its note-offs at once: the device sustains them itself.
    fn takes_pedal(&self) -> bool {
        true
    }
}

/// A MIDI Out taken out of the song (or with the app closing) leaves nothing sounding on the device.
impl Drop for MidiOut {
    fn drop(&mut self) {
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queue_keeps_order_and_refuses_when_full() {
        let queue = Box::new(Queue::new());
        assert_eq!(queue.pop(), None);
        let message = |frame| Message {
            frame,
            bytes: [0x90, 60, 100],
            len: 3,
        };
        for round in 0..3 {
            for i in 0..SLOTS as u64 {
                assert!(queue.push(message(i)), "round {round}: {i}");
            }
            assert!(!queue.push(message(0)));
            for i in 0..SLOTS as u64 {
                assert_eq!(queue.pop(), Some(message(i)));
            }
            assert_eq!(queue.pop(), None);
        }
    }

    #[test]
    fn many_threads_push_every_message_once() {
        let queue = std::sync::Arc::new(Queue::new());
        let threads: Vec<_> = (0..4u64)
            .map(|t| {
                let queue = queue.clone();
                std::thread::spawn(move || {
                    for i in 0..500u64 {
                        let message = Message {
                            frame: t * 1000 + i,
                            bytes: [0xF8, 0, 0],
                            len: 1,
                        };
                        while !queue.push(message) {
                            std::thread::yield_now();
                        }
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let mut frames: Vec<u64> = std::iter::from_fn(|| queue.pop())
            .map(|m| m.frame)
            .collect();
        frames.sort_unstable();
        let want: Vec<u64> = (0..4u64)
            .flat_map(|t| (0..500).map(move |i| t * 1000 + i))
            .collect();
        assert_eq!(frames, want);
    }

    #[test]
    fn a_mark_gives_when_a_frame_is_heard() {
        mark(48_000, 4800, 48_000.0);
        let at = MARK.nanos.load(Ordering::Relaxed);
        // A second later, plus the 0.1 s delay.
        let due = due_nanos(96_000).unwrap();
        assert!(
            (due as i64 - (at + 1_100_000_000) as i64).abs() < 1000,
            "{due} {at}"
        );
    }

    #[test]
    fn the_clock_pulses_24_times_a_beat_and_starts_and_stops() {
        let mut out = MidiOut::new();
        out.set_parameter(CLOCK, 1.0);
        let context = |start_beat, playing| ProcessContext {
            sample_rate: 48_000.0,
            tempo_bpm: 120.0,
            start_beat,
            playing,
        };
        // Without a device nothing is queued; the transport still follows.
        let (mut l, mut r) = (vec![0.0; 24_000], vec![0.0; 24_000]);
        out.process(&mut l, &mut r, context(0.0, true));
        assert!(out.playing);
        assert!((out.next_beat - 1.0).abs() < 1e-9);
        out.process(&mut l, &mut r, context(0.0, false));
        assert!(!out.playing);
        // A CC goes out only when it changes: the first value is the build's.
        out.set_controller(FIRST_CC + 1, 0.5);
        assert_eq!(out.last_cc[1], Some(64));
        // A key stays held until its note-off, whatever the channel became.
        out.note_on(60, 1.0, 0.5);
        assert!(out.down[0][60]);
        out.note_off(60);
        assert!(!out.down[0][60]);
    }
}
