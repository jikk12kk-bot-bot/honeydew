//! Where the transport was as each stretch of output was rendered (0.0.38): the playhead is drawn where the sound
//! heard now was, behind the transport by the racks' lookahead (delay compensation). Reading it back that many frames
//! gets a Play right (the line waits at the start until the first sound comes), and a loop wrap and a seek (the line
//! carries on to the loop's end and jumps when the jump is heard), where plain ticks subtracted would not.

/// The entries kept: [`STEP`] frames apart, about 2.7 s at 48 kHz.
const ENTRIES: usize = 4096;
/// The closest two entries come, frames: a shorter stretch updates the last entry.
const STEP: u64 = 32;

pub(super) struct HeardTicks {
    /// (output frames rendered by then, the transport tick then), oldest first from `next`.
    ring: Box<[(u64, u64)]>,
    next: usize,
    len: usize,
    /// Output frames rendered so far.
    frames: u64,
}

impl HeardTicks {
    pub(super) fn new() -> Self {
        Self {
            ring: vec![(0, 0); ENTRIES].into_boxed_slice(),
            next: 0,
            len: 0,
            frames: 0,
        }
    }

    /// `frames` more output frames were rendered; the transport stands at `tick` after them. Allocates nothing.
    pub(super) fn push(&mut self, frames: u64, tick: u64) {
        self.frames += frames;
        let last = (self.next + ENTRIES - 1) % ENTRIES;
        if self.len > 0 && self.frames - self.ring[last].0 < STEP {
            self.ring[last] = (self.frames, tick);
            return;
        }
        self.ring[self.next] = (self.frames, tick);
        self.next = (self.next + 1) % ENTRIES;
        self.len = (self.len + 1).min(ENTRIES);
    }

    /// The transport tick `latency` output frames back: the newest entry by then, else the oldest kept; `None` with
    /// none kept.
    pub(super) fn at(&self, latency: u64) -> Option<u64> {
        let target = self.frames.saturating_sub(latency);
        let mut tick = None;
        for k in 1..=self.len {
            let (frame, t) = self.ring[(self.next + ENTRIES - k) % ENTRIES];
            tick = Some(t);
            if frame <= target {
                break;
            }
        }
        tick
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_tick_the_latency_back_and_waits_at_a_play_start() {
        let mut heard = HeardTicks::new();
        assert_eq!(heard.at(100), None);
        // Stopped at tick 500 for 1000 frames, then playing a tick every 10 frames.
        for _ in 0..10 {
            heard.push(100, 500);
        }
        for k in 1..=100 {
            heard.push(100, 500 + 10 * k);
        }
        // No lookahead: the transport now.
        assert_eq!(heard.at(0), Some(1500));
        // 300 frames back: three stretches back.
        assert_eq!(heard.at(300), Some(1470));
        // Further back than the play: still the start.
        let mut started = HeardTicks::new();
        for _ in 0..10 {
            started.push(100, 500);
        }
        started.push(100, 510);
        assert_eq!(started.at(300), Some(500));
    }

    #[test]
    fn a_loop_wrap_is_heard_late() {
        let mut heard = HeardTicks::new();
        // Up to the loop's end at tick 1000, then back to 0.
        heard.push(100, 900);
        heard.push(100, 1000);
        heard.push(100, 10);
        heard.push(100, 20);
        assert_eq!(heard.at(200), Some(1000));
        assert_eq!(heard.at(100), Some(10));
    }

    #[test]
    fn short_stretches_update_the_last_entry_and_the_oldest_stands_in() {
        let mut heard = HeardTicks::new();
        heard.push(100, 1);
        heard.push(100, 2);
        // 10 frames on: the last entry moves to (210, 3).
        heard.push(10, 3);
        assert_eq!(heard.at(0), Some(3));
        assert_eq!(heard.at(20), Some(1));
        assert_eq!(heard.at(10_000), Some(1));
    }
}
