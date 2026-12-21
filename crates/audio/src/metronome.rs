//! The metronome click: a square wave at 2500 Hz on a bar's
//! first beat and 2000 Hz on the others, amplitude ±0.631·level·env, env 1 when the click starts and 0.001 lower
//! each sample. The engine decides when a click starts (each beat, the count-in's beats).

/// The accent: a bar's first beat.
pub const ACCENT_HZ: f32 = 2500.0;
/// Every other beat.
pub const BEAT_HZ: f32 = 2000.0;
const AMPLITUDE: f32 = 0.631;
/// What the envelope loses each sample; it is silent from 1/DECAY samples on.
const DECAY: f32 = 0.001;

/// The click level for the normalized `Metronome level` setting v: 0.1 + 0.9·v².
pub fn level(v: f32) -> f32 {
    0.1 + 0.9 * v * v
}

/// The clicks that can wait at once ([`Metronome::click_after`]); a further one drops the soonest.
const WAITING: usize = 8;

/// One click voice: a new click cuts the sounding one off.
pub struct Metronome {
    sample_rate: f32,
    hz: f32,
    /// The click's level (see [`level`]).
    gain: f32,
    /// Samples since the click started.
    n: u32,
    /// Clicks still to start, soonest first: (samples to wait, accent, level).
    waiting: [(u32, bool, f32); WAITING],
    waits: usize,
}

impl Metronome {
    /// A silent metronome at `sample_rate`.
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            hz: BEAT_HZ,
            gain: 0.0,
            n: 0,
            waiting: [(0, false, 0.0); WAITING],
            waits: 0,
        }
    }

    /// Starts a click at the next sample: 2500 Hz if `accent`, else 2000 Hz, at `level`.
    pub fn click(&mut self, accent: bool, level: f32) {
        self.hz = if accent { ACCENT_HZ } else { BEAT_HZ };
        self.gain = level;
        self.n = 0;
    }

    /// [`Self::click`] `delay` samples from the next (0.0.38: the song sounds that late for the racks' lookahead, delay
    /// compensation, so its beats click with it). Never allocates.
    pub fn click_after(&mut self, delay: u32, accent: bool, level: f32) {
        if delay == 0 {
            self.click(accent, level);
            return;
        }
        if self.waits == WAITING {
            self.waiting.copy_within(1.., 0);
            self.waits -= 1;
        }
        // A later click waits as long as one before it after the same latency: the queue stays soonest first.
        self.waiting[self.waits] = (delay, accent, level);
        self.waits += 1;
    }

    /// Adds the sounding click to both sides, starting the waiting ones as they come due; equal lengths. Never
    /// allocates.
    pub fn add(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            if self.waits > 0 {
                if self.waiting[0].0 == 0 {
                    let (_, accent, level) = self.waiting[0];
                    self.waiting.copy_within(1.., 0);
                    self.waits -= 1;
                    self.click(accent, level);
                }
                for wait in &mut self.waiting[..self.waits] {
                    wait.0 = wait.0.saturating_sub(1);
                }
            }
            let env = 1.0 - DECAY * self.n as f32;
            if env <= 0.0 || self.gain == 0.0 {
                if self.waits == 0 {
                    return;
                }
                continue;
            }
            // The high half of each period first.
            let high = (self.n as f32 * self.hz / self.sample_rate).fract() < 0.5;
            let sample = AMPLITUDE * self.gain * env * if high { 1.0 } else { -1.0 };
            *l += sample;
            *r += sample;
            self.n += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first sample index `add` makes sound at.
    fn first_sound(m: &mut Metronome, frames: usize) -> Option<usize> {
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        m.add(&mut l, &mut r);
        l.iter().position(|&x| x != 0.0)
    }

    #[test]
    fn a_click_after_a_delay_starts_that_many_samples_on() {
        let mut m = Metronome::new(48_000.0);
        m.click_after(0, true, 1.0);
        assert_eq!(first_sound(&mut m, 64), Some(0));
        let mut m = Metronome::new(48_000.0);
        m.click_after(100, true, 1.0);
        assert_eq!(first_sound(&mut m, 64), None);
        assert_eq!(first_sound(&mut m, 64), Some(36));
    }

    #[test]
    fn waiting_clicks_start_in_turn() {
        let mut m = Metronome::new(48_000.0);
        m.click_after(10, true, 1.0);
        let (mut l, mut r) = (vec![0.0; 2000], vec![0.0; 2000]);
        m.add(&mut l[..5], &mut r[..5]);
        m.click_after(1500, false, 1.0);
        m.add(&mut l[5..], &mut r[5..]);
        assert_eq!(l.iter().position(|&x| x != 0.0), Some(10));
        // The second click cuts the first's silent tail at 5 + 1500.
        assert!(l[1504] == 0.0 && l[1505] != 0.0);
    }
}
