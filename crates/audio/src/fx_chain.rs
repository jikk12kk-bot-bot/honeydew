//! FX Chain (module type [`FX_CHAIN`]), Honeydew's own container (0.0.38): it holds the audio effects after it in its
//! rack, as many as [`HOLDS`] says, and runs them as one, so that one Enable bypasses them all and the rack's common
//! Mix, Post Gain and Wet Pan of the chain blend the whole group with the dry sound.
//!
//! **Params**, normalized, in this order (the saved one): 0 Enable, 1 the old [`EFFECTS`] (0.0.38's `1 + round(7v)`,
//! [`legacy_count`]: only an older save's [`upgrade`] reads it), 2 [`HOLDS`] (0.0.39: `round(32v)` effects, 0 to
//! [`MOST`], [`holds`]). The rack keeps [`HOLDS`] up to date as effects are dragged into and out of the chain or added
//! to it (`song::fx_chains`); it has no control of its own.
//!
//! **How.** The playback runs the chain's effects between [`ChainState::begin`] and [`ChainState::dry`]
//! (`playback::PlaybackChannel`): the chain keeps what came in in a ring and gives it back as late as its effects make
//! their sound (their latencies added), so the dry and wet sides stay lined up and the rack's delay compensation, which
//! counts those effects, holds whether the chain is on or bypassed. Bypassed, the effects do not run, and the chain
//! passes its input at that same lateness. Nothing allocates while it runs: the ring is sized at [`ChainState::new`].

/// The module type: Honeydew's own id, which a song file keeps apart from FL Studio Mobile's modules.
pub const FX_CHAIN: u16 = 1016;

/// 0.0.38's count, `1 + round(7v)` effects: read only to bring an older save up to date ([`upgrade`]).
pub const EFFECTS: usize = 1;
/// How many effects after it the chain holds ([`holds`]), each a chain in it with its own counted.
pub const HOLDS: usize = 2;
pub const PARAMS: usize = 3;
/// Enable on, holding nothing until effects go in.
pub const DEFAULTS: [f32; PARAMS] = [1.0, 1.0 / 7.0, 0.0];
/// The most effects a chain holds.
pub const MOST: usize = 32;
/// 0.0.38's most.
const LEGACY_MOST: usize = 8;

/// The ring: the frames its effects can delay plus a block's (a power of two).
const RING: usize = 1 << 17;

/// The effects a chain holds for its [`HOLDS`] value `v`: 0 to [`MOST`].
pub fn holds(v: f32) -> usize {
    let v = if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (v * MOST as f32).round() as usize
}

/// The [`HOLDS`] value for `n` effects ([`holds`]'s inverse), at most [`MOST`].
pub fn holds_value(n: usize) -> f32 {
    n.min(MOST) as f32 / MOST as f32
}

/// The effects a 0.0.38 chain held for its [`EFFECTS`] value `v`: 1 to 8.
pub fn legacy_count(v: f32) -> usize {
    let v = if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    };
    1 + (v * (LEGACY_MOST - 1) as f32).round() as usize
}

/// Brings `params` read from a save that held `saved` of them up to date: a 0.0.38 chain, which had no [`HOLDS`], holds
/// what its [`EFFECTS`] said.
pub fn upgrade(params: &mut [f32], saved: usize) {
    if saved <= HOLDS && params.len() > HOLDS {
        params[HOLDS] = holds_value(legacy_count(params[EFFECTS]));
    }
}

pub struct ChainState {
    ring: [Vec<f32>; 2],
    /// Frames written, the block's first, and the lateness the block's dry side is read at.
    written: usize,
    start: usize,
    latency: usize,
}

impl Default for ChainState {
    fn default() -> Self {
        Self::new()
    }
}

impl ChainState {
    pub fn new() -> Self {
        Self {
            ring: std::array::from_fn(|_| vec![0.0; RING]),
            written: 0,
            start: 0,
            latency: 0,
        }
    }

    /// Takes a block's input (`left`, `right`), to give back [`Self::dry`] `latency` frames late (at most what the
    /// ring holds past the block).
    pub fn begin(&mut self, left: &[f32], right: &[f32], latency: usize) {
        let mask = RING - 1;
        self.start = self.written;
        let frames = left.len().min(RING);
        for (i, (&l, &r)) in left.iter().zip(right).take(frames).enumerate() {
            let at = (self.start + i) & mask;
            self.ring[0][at] = l;
            self.ring[1][at] = r;
        }
        self.written = self.written.wrapping_add(left.len());
        self.latency = latency.min(RING - frames);
    }

    /// The dry side of the block's frame `i` ([`Self::begin`]).
    pub fn dry(&self, i: usize) -> (f32, f32) {
        let at = self.start.wrapping_add(i).wrapping_sub(self.latency) & (RING - 1);
        (self.ring[0][at], self.ring[1][at])
    }

    pub fn reset(&mut self) {
        for side in &mut self.ring {
            side.fill(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chain_holds_nothing_to_thirty_two_and_its_value_reads_back() {
        assert_eq!(holds(DEFAULTS[HOLDS]), 0);
        assert_eq!(holds(1.0), MOST);
        assert_eq!(holds(f32::NAN), 0);
        for n in 0..=MOST {
            assert_eq!(holds(holds_value(n)), n);
        }
        assert_eq!(holds_value(MOST + 5), 1.0);
    }

    #[test]
    fn a_0_0_38_chain_holds_what_its_count_said() {
        for (v, n) in [(0.0, 1), (1.0 / 7.0, 2), (1.0, 8)] {
            let mut params = DEFAULTS;
            params[EFFECTS] = v;
            upgrade(&mut params, 2);
            assert_eq!(holds(params[HOLDS]), n);
        }
        // A save that has it keeps it.
        let mut params = [1.0, 1.0, holds_value(3)];
        upgrade(&mut params, 3);
        assert_eq!(holds(params[HOLDS]), 3);
    }

    #[test]
    fn the_dry_side_comes_back_as_late_as_asked() {
        let mut chain = ChainState::new();
        let input: Vec<f32> = (1..=8).map(|i| i as f32).collect();
        chain.begin(&input, &input, 3);
        let first: Vec<f32> = (0..8).map(|i| chain.dry(i).0).collect();
        assert_eq!(first, [0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        chain.begin(&input, &input, 3);
        assert_eq!(chain.dry(0).0, 6.0);
    }
}
