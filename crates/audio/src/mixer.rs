use std::convert::Infallible;

use crate::playback::StereoBlock;

pub struct OwnedStereoBuffer {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

pub trait MixBuffer {
    fn stereo(&mut self) -> (&mut [f32], &mut [f32]);
}

impl MixBuffer for OwnedStereoBuffer {
    fn stereo(&mut self) -> (&mut [f32], &mut [f32]) {
        (&mut self.left, &mut self.right)
    }
}

impl MixBuffer for StereoBlock<'_> {
    fn stereo(&mut self) -> (&mut [f32], &mut [f32]) {
        (self.left, self.right)
    }
}

/// Channel params 0x1000 + id (Enable Send) and 0x2000 + id (Send Level) name the channel's send to the channel with
/// id `id` (ids are below 4096): (id, whether it is the level). `None` for any other param.
pub fn send_param(index: i32) -> Option<(i32, bool)> {
    match index {
        0x1000..=0x1fff => Some((index - 0x1000, false)),
        0x2000..=0x2fff => Some((index - 0x2000, true)),
        _ => None,
    }
}

/// One send of a channel (`SEND`): into channel `target`'s input, at `level` by the channel
/// Level law, mixing only while `enabled` > 0.5.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SendMix {
    /// The target channel's index.
    pub target: usize,
    pub enabled: f32,
    pub level: f32,
}

/// A channel's strip: Level and Pan, then its sends. Channel 0 is the master, which has none and is the output; any
/// other channel without a send has no output.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelMix {
    pub level: f32,
    pub pan: f32,
    pub sends: Vec<SendMix>,
    /// The channels (indexes, never the master) whose rack output keys this channel's effects, a sidechain each: they
    /// run before it, but none is mixed into it.
    pub keys: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MixError<E = Infallible> {
    MismatchedChannels,
    MismatchedBuffers,
    InvalidChannel(usize),
    InvalidControl(usize),
    /// A send from the master, to the channel itself or to no channel.
    InvalidRoute(usize),
    CyclicRoute,
    Process(E),
}

/// Mixes the channels into the master: each runs its rack, then its Level and Pan, then adds itself into each send's
/// target at that send's level. A target runs after all its sources, and a channel after the channels that key it
/// ([`ChannelMix::keys`]). Sends are post-fader and post-pan, with the default send to the master at unity this is the
/// plain strip.
pub struct Mixer {
    channels: Vec<ChannelMix>,
    order: Vec<usize>,
    stages: Vec<Vec<usize>>,
    stage_of: Vec<usize>,
    /// Per channel, the channels it keys.
    keyed: Vec<Vec<usize>>,
}

impl Mixer {
    pub fn new(channels: &[ChannelMix]) -> Result<Self, MixError> {
        if channels.is_empty() {
            return Err(MixError::MismatchedChannels);
        }
        // Each channel's edges: its sends' targets, then the channels it keys.
        let mut edges = Vec::with_capacity(channels.len());
        for (index, channel) in channels.iter().enumerate() {
            if !valid_controls(channel.level, channel.pan)
                || !(channel.sends.iter()).all(|s| valid_controls(s.level, s.enabled))
            {
                return Err(MixError::InvalidControl(index));
            }
            for send in &channel.sends {
                if index == 0 || send.target == index || send.target >= channels.len() {
                    return Err(MixError::InvalidRoute(index));
                }
            }
            edges.push(channel.sends.iter().map(|s| s.target).collect::<Vec<_>>());
        }
        let mut keyed = vec![Vec::new(); channels.len()];
        for (index, channel) in channels.iter().enumerate() {
            for &key in &channel.keys {
                if key == 0 || key == index || key >= channels.len() {
                    return Err(MixError::InvalidRoute(index));
                }
                edges[key].push(index);
                keyed[key].push(index);
            }
        }
        let mut incoming = vec![0; channels.len()];
        for &target in edges.iter().flatten() {
            incoming[target] += 1;
        }
        // Sources before targets (Kahn); the master, which sends nowhere, last.
        let mut queue: Vec<usize> = (1..channels.len())
            .filter(|&index| incoming[index] == 0)
            .collect();
        let mut cursor = 0;
        while cursor < queue.len() {
            for &target in &edges[queue[cursor]] {
                incoming[target] -= 1;
                if target != 0 && incoming[target] == 0 {
                    queue.push(target);
                }
            }
            cursor += 1;
        }
        if queue.len() != channels.len() - 1 {
            return Err(MixError::CyclicRoute);
        }
        queue.push(0);
        // A channel may run in parallel with its peers only after every source
        // feeding it has finished. Preserve `order` within each stage so sends
        // into one target are summed in a stable order.
        let mut stage_of = vec![0; channels.len()];
        for &source in &queue {
            for &target in &edges[source] {
                stage_of[target] = stage_of[target].max(stage_of[source] + 1);
            }
        }
        let mut stages = vec![Vec::new(); stage_of.iter().copied().max().unwrap_or(0) + 1];
        for &index in &queue {
            stages[stage_of[index]].push(index);
        }
        Ok(Self {
            channels: channels.to_vec(),
            order: queue,
            stages,
            stage_of,
            keyed,
        })
    }

    /// The channels whose effects channel `source` keys: they take its rack output, before its strip, once it has run.
    pub fn keyed(&self, source: usize) -> &[usize] {
        self.keyed.get(source).map_or(&[], Vec::as_slice)
    }

    /// The channels in the order [`Self::mix`] runs them: each after its sources and its keys.
    pub fn order(&self) -> &[usize] {
        &self.order
    }

    /// Routing levels; every channel in one stage has received all its inputs and its keys.
    pub fn stages(&self) -> &[Vec<usize>] {
        &self.stages
    }

    pub fn stage_of(&self) -> &[usize] {
        &self.stage_of
    }

    pub fn has_parallel_stage(&self) -> bool {
        self.stages.iter().any(|stage| stage.len() > 1)
    }

    pub fn set_channel_controls(
        &mut self,
        channel: usize,
        level: f32,
        pan: f32,
    ) -> Result<(), MixError> {
        if channel >= self.channels.len() {
            return Err(MixError::InvalidChannel(channel));
        }
        if !valid_controls(level, pan) {
            return Err(MixError::InvalidControl(channel));
        }
        self.channels[channel].level = level;
        self.channels[channel].pan = pan;
        Ok(())
    }

    /// Channel `channel`'s send to channel `target`: its Enable (`level` false) or its Level (`level` true). A value
    /// outside 0..=1 or a send that does not exist is refused.
    pub fn set_send(
        &mut self,
        channel: usize,
        target: usize,
        level: bool,
        value: f32,
    ) -> Result<(), MixError> {
        if !valid_controls(value, value) {
            return Err(MixError::InvalidControl(channel));
        }
        let sends = self.channels.get_mut(channel).map(|c| &mut c.sends);
        let send = sends.and_then(|sends| sends.iter_mut().find(|s| s.target == target));
        let send = send.ok_or(MixError::InvalidRoute(channel))?;
        *if level {
            &mut send.level
        } else {
            &mut send.enabled
        } = value;
        Ok(())
    }

    pub fn mix<B: MixBuffer, E>(
        &self,
        buffers: &mut [B],
        mut process: impl FnMut(usize, &mut [f32], &mut [f32]) -> Result<(), E>,
    ) -> Result<(), MixError<E>> {
        if buffers.len() != self.channels.len() {
            return Err(MixError::MismatchedChannels);
        }
        let frames = buffers[0].stereo().0.len();
        if buffers.iter_mut().any(|buffer| {
            let (left, right) = buffer.stereo();
            left.len() != frames || right.len() != frames
        }) {
            return Err(MixError::MismatchedBuffers);
        }
        for &index in &self.order {
            let (left, right) = buffers[index].stereo();
            process(index, left, right).map_err(MixError::Process)?;
            self.route_channel(buffers, index);
        }
        Ok(())
    }

    /// Apply the strip and sends for a completed stage, on the callback thread.
    /// Call stages in order, after processing all their racks.
    pub fn route_stage<B: MixBuffer>(&self, buffers: &mut [B], stage: usize) {
        for &index in &self.stages[stage] {
            self.route_channel(buffers, index);
        }
    }

    /// Channel `index`'s strip, then its sends: once it has run, in [`Self::order`].
    pub fn route_channel<B: MixBuffer>(&self, buffers: &mut [B], index: usize) {
        self.route(buffers, index, None);
    }

    /// [`Self::route_stage`], each send through its delay compensation ([`Compensation`]).
    pub fn route_stage_compensated<B: MixBuffer>(
        &self,
        buffers: &mut [B],
        stage: usize,
        compensation: &mut Compensation,
    ) {
        for &index in &self.stages[stage] {
            self.route(buffers, index, Some(&mut *compensation));
        }
    }

    /// [`Self::route_channel`], each send through its delay compensation ([`Compensation`]).
    pub fn route_compensated<B: MixBuffer>(
        &self,
        buffers: &mut [B],
        index: usize,
        compensation: &mut Compensation,
    ) {
        self.route(buffers, index, Some(compensation));
    }

    /// Channel `index`'s Level now (0: out of the mix, muted or soloed out).
    pub fn level(&self, index: usize) -> f32 {
        self.channels.get(index).map_or(0.0, |c| c.level)
    }

    fn route<B: MixBuffer>(
        &self,
        buffers: &mut [B],
        index: usize,
        mut compensation: Option<&mut Compensation>,
    ) {
        let (left, right) = buffers[index].stereo();
        let channel = &self.channels[index];
        let gain = level_gain(channel.level);
        let left_gain = gain * (2.0 - 2.0 * channel.pan).min(1.0);
        let right_gain = gain * (2.0 * channel.pan).min(1.0);
        for (left, right) in left.iter_mut().zip(right.iter_mut()) {
            *left *= left_gain;
            *right *= right_gain;
        }
        for (at, send) in channel.sends.iter().enumerate() {
            if send.enabled <= 0.5 {
                continue;
            }
            let gain = level_gain(send.level);
            let (source, target) = if index < send.target {
                let (before, after) = buffers.split_at_mut(send.target);
                (&mut before[index], &mut after[0])
            } else {
                let (before, after) = buffers.split_at_mut(index);
                (&mut after[0], &mut before[send.target])
            };
            let (source_left, source_right) = source.stereo();
            let (target_left, target_right) = target.stereo();
            let delay = (compensation.as_deref_mut()).and_then(|c| c.send_mut(index, at));
            if let Some(delay) = delay.filter(|d| d.delay > 0) {
                delay.add(source_left, source_right, target_left, target_right, gain);
                continue;
            }
            for ((target_left, target_right), (left, right)) in target_left
                .iter_mut()
                .zip(target_right.iter_mut())
                .zip(source_left.iter().zip(source_right.iter()))
            {
                *target_left += gain * left;
                *target_right += gain * right;
            }
        }
    }
}

fn valid_controls(level: f32, pan: f32) -> bool {
    level.is_finite()
        && pan.is_finite()
        && (0.0..=1.0).contains(&level)
        && (0.0..=1.0).contains(&pan)
}

/// The channel Level law: dB = 66·v^0.6 − 60, so 0.8531 is unity and 1 is +6 dB;
/// v = 0 is exact silence. Send Level follows it too, `SEND`@20 stores it the same way (0.8531 = 0 dB) and
/// @8 is derived from it.
pub fn level_gain(level: f32) -> f32 {
    if level == 0.0 {
        return 0.0;
    }
    10.0_f32.powf((66.0 * level.powf(0.6) - 60.0) / 20.0)
}

/// The most one send's compensation delays, frames, before the song's modules that can wait longer are counted
/// ([`Compensation::with_capacity`]): 170 ms at 48 kHz.
pub const MAX_DELAY: usize = 8192;

/// One send's delay compensation: a ring of what it carried, read `delay` frames back.
pub struct SendDelay {
    delay: usize,
    left: Box<[f32]>,
    right: Box<[f32]>,
    /// The next frame written.
    at: usize,
}

impl Default for SendDelay {
    fn default() -> Self {
        Self::new()
    }
}

impl SendDelay {
    /// A delay line of up to [`MAX_DELAY`] − 1 frames, at 0.
    pub fn new() -> Self {
        Self::with_capacity(MAX_DELAY)
    }

    /// A delay line of up to `frames` − 1 frames (at least [`MAX_DELAY`]), at 0.
    pub fn with_capacity(frames: usize) -> Self {
        let frames = frames.max(MAX_DELAY);
        Self {
            delay: 0,
            left: vec![0.0; frames].into_boxed_slice(),
            right: vec![0.0; frames].into_boxed_slice(),
            at: 0,
        }
    }

    /// The most it delays, frames.
    pub fn most(&self) -> usize {
        self.left.len() - 1
    }

    /// Sets the delay, frames (at most [`Self::most`]).
    pub fn set(&mut self, delay: usize) {
        self.delay = delay.min(self.most());
    }

    /// Delays `left` and `right` in place by the delay set; at 0 they are left alone (and nothing is written, so a
    /// delay set later starts from silence rather than stale sound: a tiny skip).
    pub fn delay_in_place(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.delay == 0 {
            return;
        }
        let len = self.left.len();
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            self.left[self.at] = *l;
            self.right[self.at] = *r;
            let from = (self.at + len - self.delay) % len;
            (*l, *r) = (self.left[from], self.right[from]);
            self.at = (self.at + 1) % len;
        }
    }

    /// The source, `delay` frames late, into the target at `gain`.
    fn add(
        &mut self,
        left: &[f32],
        right: &[f32],
        to_left: &mut [f32],
        to_right: &mut [f32],
        gain: f32,
    ) {
        let len = self.left.len();
        let into = to_left.iter_mut().zip(to_right.iter_mut());
        for ((&l, &r), (to_l, to_r)) in left.iter().zip(right).zip(into) {
            self.left[self.at] = l;
            self.right[self.at] = r;
            let from = (self.at + len - self.delay) % len;
            *to_l += gain * self.left[from];
            *to_r += gain * self.right[from];
            self.at = (self.at + 1) % len;
        }
    }
}

/// Delay compensation (0.0.31): a module that looks ahead (a limiter, Spectral Ceiling and Ducker: an FFT's worth) delays
/// its channel's sound; every other path into the same bus is delayed to match, through its send, so
/// the bus hears them all together. Channels in parallel line up with the latest one, modules one after another add
/// up, and the master's own latency adds to all of it: the output is [`Self::latency`] frames late, which an export
/// trims. A channel out of the mix (muted, soloed out) and a send that is off count for nothing.
///
/// [`Self::plan`] works the delays out again each block (no allocation); a send whose delay changes jumps (a tiny skip
/// while it plays).
pub struct Compensation {
    /// Per channel, per send ([`ChannelMix::sends`]' order).
    sends: Vec<Vec<SendDelay>>,
    /// Per channel: the latency counted for its rack, and when its sound reaches its input.
    latency: Vec<usize>,
    arrive: Vec<usize>,
    total: usize,
    /// The most a send delays, a channel's rack counts, or the output comes late, frames.
    most: usize,
}

impl Compensation {
    /// For `mixer`'s channels and sends, no delay yet, each send up to [`MAX_DELAY`] − 1 frames.
    pub fn new(mixer: &Mixer) -> Self {
        Self::with_capacity(mixer, MAX_DELAY)
    }

    /// [`Self::new`], each send up to `frames` − 1 frames (at least [`MAX_DELAY`]): [`MAX_DELAY`] and the most each of
    /// the song's modules can wait (`honeydew_audio::most_latency`), so a 2.9 Hz Spectral Ceiling still lines up.
    pub fn with_capacity(mixer: &Mixer, frames: usize) -> Self {
        let frames = frames.max(MAX_DELAY);
        let sends = (mixer.channels.iter())
            .map(|c| {
                (c.sends.iter())
                    .map(|_| SendDelay::with_capacity(frames))
                    .collect()
            })
            .collect();
        let n = mixer.channels.len();
        Self {
            sends,
            latency: vec![0; n],
            arrive: vec![0; n],
            total: 0,
            most: frames - 1,
        }
    }

    /// The same channels and sends as `other`, as long: an edit's engine may take its rings over.
    pub fn same_shape(&self, other: &Self) -> bool {
        self.most == other.most
            && self.sends.len() == other.sends.len()
            && (self.sends.iter().zip(&other.sends)).all(|(a, b)| a.len() == b.len())
    }

    /// The output's latency, frames, as last planned.
    pub fn latency(&self) -> usize {
        self.total
    }

    /// Channel `channel`'s rack latency as last planned (0 for one out of the mix).
    pub fn rack(&self, channel: usize) -> usize {
        self.latency.get(channel).copied().unwrap_or(0)
    }

    /// Frames from channel `channel`'s rack output to the output: its sends' delays and what lies past them.
    pub fn after_rack(&self, channel: usize) -> usize {
        let out = self.arrive.get(channel).copied().unwrap_or(0) + self.rack(channel);
        self.total.saturating_sub(out)
    }

    /// Works the delays out for `mixer` now, `rack(c)` channel `c`'s rack latency and `input(c)` how late what plays
    /// straight into its buffer comes (its drum pads' racks'). Returns whether one changed.
    // ponytail: the sends into a channel wait for its pads, but not the other way round: pads come early on a bus
    // whose sends come later than they do. Delay them in the kit too if that is ever heard.
    pub fn plan(
        &mut self,
        mixer: &Mixer,
        rack: impl Fn(usize) -> usize,
        input: impl Fn(usize) -> usize,
    ) -> bool {
        let n = self.latency.len().min(mixer.channels.len());
        for c in 0..n {
            let on = c == 0 || mixer.channels[c].level > 0.0;
            self.latency[c] = if on { rack(c).min(self.most) } else { 0 };
            self.arrive[c] = if on { input(c).min(self.most) } else { 0 };
        }
        let counts = |mixer: &Mixer, c: usize, send: &SendMix| {
            send.enabled > 0.5 && send.level > 0.0 && (c == 0 || mixer.channels[c].level > 0.0)
        };
        for &c in &mixer.order {
            if c >= n {
                continue;
            }
            let out = self.arrive[c] + self.latency[c];
            for send in &mixer.channels[c].sends {
                if send.target < n && counts(mixer, c, send) {
                    self.arrive[send.target] = self.arrive[send.target].max(out);
                }
            }
        }
        let mut changed = false;
        for c in 0..n {
            let out = self.arrive[c] + self.latency[c];
            for (send, delay) in mixer.channels[c].sends.iter().zip(&mut self.sends[c]) {
                let want = match send.target < n {
                    true => self.arrive[send.target].saturating_sub(out).min(self.most),
                    false => 0,
                };
                changed |= delay.delay != want;
                delay.delay = want;
            }
        }
        self.total = self.arrive[0] + self.latency[0];
        changed
    }

    fn send_mut(&mut self, channel: usize, send: usize) -> Option<&mut SendDelay> {
        self.sends.get_mut(channel)?.get_mut(send)
    }
}

#[cfg(test)]
mod compensation_tests {
    use super::*;

    fn mix(sends: &[usize]) -> ChannelMix {
        ChannelMix {
            level: 0.8531,
            pan: 0.5,
            sends: (sends.iter())
                .map(|&target| SendMix {
                    target,
                    enabled: 1.0,
                    level: 0.8531,
                })
                .collect(),
            keys: Vec::new(),
        }
    }

    #[test]
    fn parallel_paths_line_up_and_series_add() {
        // 1 and 2 into the master, 3 into bus 2: 1 looks 100 ahead, 3 looks 30 and bus 2 another 20.
        let mixer = Mixer::new(&[mix(&[]), mix(&[0]), mix(&[0]), mix(&[2])]).unwrap();
        let mut c = Compensation::new(&mixer);
        let rack = [10, 100, 20, 30];
        c.plan(&mixer, |i| rack[i], |_| 0);
        // 3 reaches the master after 50, 1 after 100: 2's send waits 50, 1's none; the master's own 10 on top.
        assert_eq!(c.sends[1][0].delay, 0);
        assert_eq!(c.sends[2][0].delay, 50);
        assert_eq!(c.sends[3][0].delay, 0);
        assert_eq!(c.latency(), 110);
    }

    #[test]
    fn a_delayed_send_arrives_late_by_its_delay() {
        let mixer = Mixer::new(&[mix(&[]), mix(&[0]), mix(&[0])]).unwrap();
        let mut c = Compensation::new(&mixer);
        c.plan(&mixer, |i| [0, 3, 0][i], |_| 0);
        let mut buffers: Vec<OwnedStereoBuffer> = (0..3)
            .map(|_| OwnedStereoBuffer {
                left: vec![0.0; 8],
                right: vec![0.0; 8],
            })
            .collect();
        buffers[2].left[0] = 1.0;
        mixer.route_compensated(&mut buffers, 2, &mut c);
        let master = &buffers[0].left;
        let at = master.iter().position(|&x| x != 0.0);
        assert_eq!(at, Some(3));
    }
}
