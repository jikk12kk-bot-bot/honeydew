//! MIDI clock in (0.0.38): the tempo of the clock a device sends, 24 pulses a beat, for Settings `Sync to MIDI clock`.
//! The device callback times each pulse as it arrives ([`pulse`]); the app reads the tempo each frame ([`bpm`]).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use honeydew_audio::midi_out::now_nanos;

/// Pulses a beat.
const PPQN: f64 = 24.0;
/// A clock that sent nothing for this long has stopped.
const STOPPED_NS: u64 = 500_000_000;
/// The pulses the average period follows: about a beat.
const SMOOTHING: f64 = 24.0;

/// Settings `Sync to MIDI clock` is on: the input reads the clock.
static LISTENING: AtomicBool = AtomicBool::new(false);

pub fn set_listening(on: bool) {
    LISTENING.store(on, Ordering::Relaxed);
}

pub fn listening() -> bool {
    LISTENING.load(Ordering::Relaxed)
}

/// What the clock's transport says ([`transport`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// From the song's start.
    Start,
    /// From where it stands.
    Continue,
    Stop,
    /// To this many sixteenths from the start.
    Position(u16),
}

/// Whether `bytes` is a clock transport message ([`transport`]).
pub fn is_transport(bytes: &[u8]) -> bool {
    transport(bytes).is_some()
}

/// The clock transport message `bytes` is: Start (0xFA), Continue (0xFB), Stop (0xFC) or Song Position (0xF2 and two
/// 7-bit bytes, low first).
pub fn transport(bytes: &[u8]) -> Option<Transport> {
    match *bytes {
        [0xFA] => Some(Transport::Start),
        [0xFB] => Some(Transport::Continue),
        [0xFC] => Some(Transport::Stop),
        [0xF2, lo, hi] if lo < 0x80 && hi < 0x80 => {
            Some(Transport::Position(u16::from(lo) | u16::from(hi) << 7))
        }
        _ => None,
    }
}

/// A clock's pulses as they came: the last one's time ([`now_nanos`], 0 for none) and the average period between them,
/// nanoseconds (f64 bits). The device callback writes, the app reads.
struct Pulses {
    last: AtomicU64,
    period: AtomicU64,
}

impl Pulses {
    const fn new() -> Self {
        Self {
            last: AtomicU64::new(0),
            period: AtomicU64::new(0),
        }
    }

    /// A pulse (0xF8) came in at `at`.
    fn pulse(&self, at: u64) {
        let last = self.last.swap(at.max(1), Ordering::AcqRel);
        let gap = at.saturating_sub(last);
        if last == 0 || gap == 0 || gap > STOPPED_NS {
            return;
        }
        let period = f64::from_bits(self.period.load(Ordering::Acquire));
        let gap = gap as f64;
        let next = if period > 0.0 {
            period + (gap - period) / SMOOTHING
        } else {
            gap
        };
        self.period.store(next.to_bits(), Ordering::Release);
    }

    /// The tempo at `now`, BPM, while the clock runs.
    fn bpm_at(&self, now: u64) -> Option<f64> {
        let last = self.last.load(Ordering::Acquire);
        let period = f64::from_bits(self.period.load(Ordering::Acquire));
        let running = last != 0 && now.saturating_sub(last) <= STOPPED_NS && period > 0.0;
        running.then(|| 60e9 / (period * PPQN))
    }
}

/// The input's clock.
static PULSES: Pulses = Pulses::new();

/// A pulse now.
pub fn pulse_now() {
    PULSES.pulse(now_nanos());
}

/// The clock's tempo now, BPM, while it runs.
pub fn bpm() -> Option<f64> {
    PULSES.bpm_at(now_nanos())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_transport_messages_are_read() {
        assert_eq!(transport(&[0xFA]), Some(Transport::Start));
        assert_eq!(transport(&[0xFB]), Some(Transport::Continue));
        assert_eq!(transport(&[0xFC]), Some(Transport::Stop));
        assert_eq!(
            transport(&[0xF2, 0x10, 0x01]),
            Some(Transport::Position(144))
        );
        assert_eq!(transport(&[0xF2, 0x80, 0]), None);
        assert_eq!(transport(&[0xF8]), None);
        assert_eq!(transport(&[0x90, 60, 100]), None);
    }

    #[test]
    fn steady_pulses_give_their_tempo_and_silence_stops_it() {
        let pulses = Pulses::new();
        // 128 BPM: 60 / 128 / 24 s apart.
        let gap = (60e9 / 128.0 / 24.0) as u64;
        let start = 1_000_000_000;
        assert_eq!(pulses.bpm_at(start), None);
        for i in 0..96 {
            pulses.pulse(start + i * gap);
        }
        let end = start + 95 * gap;
        let bpm = pulses.bpm_at(end).unwrap();
        assert!((bpm - 128.0).abs() < 0.01, "{bpm}");
        assert_eq!(pulses.bpm_at(end + STOPPED_NS + 1), None);
    }
}
