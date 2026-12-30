use crate::automation::{AutomationError, AutomationPlayback, AutomationTarget};
use crate::mixer::OwnedStereoBuffer;
use crate::{AudioEffect, EffectError, ProcessContext};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutomationChange {
    pub frame: usize,
    pub target: AutomationTarget,
    pub value: f32,
}

pub struct StereoBlock<'a> {
    pub left: &'a mut [f32],
    pub right: &'a mut [f32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackError {
    InvalidTarget,
    DuplicateInstance,
    MismatchedBuffers,
    InvalidChanges,
    InvalidContext,
    Automation(AutomationError),
    Effect(EffectError),
}

struct EffectInstance {
    id: i32,
    effect: AudioEffect,
    /// Its sidechain: the slot in its channel's `keys` ([`AudioPlayback::set_key`]).
    key: Option<usize>,
}

pub struct PlaybackChannel {
    parameters: [f32; 134],
    effects: Vec<EffectInstance>,
    /// How many of `effects`, from the first, are the channel's own rack: those after it are its drum pads' own racks,
    /// which the pads run on themselves ([`Self::process_effects`] on their positions) before the channel's rack.
    chain: usize,
    /// The sidechain sources its effects read: each one's channel index and its rack output this block
    /// ([`Self::take_key`]).
    keys: Vec<(usize, OwnedStereoBuffer)>,
    /// Bounded workspaces, one per nesting level, for Patcher graph nodes (never allocated in the callback).
    graph_work: Vec<[Vec<f32>; 2]>,
    /// The sound each instrument inside a Patcher made this block, by instance id ([`Self::instrument_buffers`]): the
    /// Patcher's graph reads it at the instrument's node, as it reads an effect's output.
    instrument_sources: Vec<(i32, [Vec<f32>; 2])>,
}

pub struct AudioPlayback {
    pub automation: AutomationPlayback,
    channels: Vec<PlaybackChannel>,
}

impl AudioPlayback {
    pub fn new(channel_count: usize, automation: AutomationPlayback) -> Self {
        Self {
            automation,
            channels: (0..channel_count)
                .map(|_| PlaybackChannel {
                    parameters: {
                        let mut parameters = [0.0; 134];
                        parameters[..6].copy_from_slice(&[0.8531, 0.5, 0.0, 0.0, 0.5, 0.0]);
                        parameters
                    },
                    effects: Vec::new(),
                    chain: usize::MAX,
                    keys: Vec::new(),
                    graph_work: Vec::new(),
                    instrument_sources: Vec::new(),
                })
                .collect(),
        }
    }

    pub fn add_effect(
        &mut self,
        channel: usize,
        instance_id: i32,
        effect: AudioEffect,
    ) -> Result<(), PlaybackError> {
        let channel = self
            .channels
            .get_mut(channel)
            .ok_or(PlaybackError::InvalidTarget)?;
        if instance_id < 1 {
            return Err(PlaybackError::InvalidTarget);
        }
        if channel.effects.iter().any(|entry| entry.id == instance_id) {
            return Err(PlaybackError::DuplicateInstance);
        }
        if effect.fx_graph_len() > 0 {
            channel.prepare_graph_workspace();
        }
        let members = effect.fx_graph_members();
        channel.effects.push(EffectInstance {
            id: instance_id,
            effect,
            key: None,
        });
        channel.reserve_instruments(&members);
        Ok(())
    }

    /// Keys effect `instance_id` of channel `channel` from channel `source`'s rack output, a sidechain
    /// ([`AudioEffect::process_keyed`]). Each source gets one key buffer per channel, made here `frames` long (the
    /// longest block), which the source fills once it has run ([`PlaybackChannel::take_key`]). Off the audio thread.
    pub fn set_key(
        &mut self,
        channel: usize,
        instance_id: i32,
        source: usize,
        frames: usize,
    ) -> Result<(), PlaybackError> {
        let channel = (self.channels.get_mut(channel)).ok_or(PlaybackError::InvalidTarget)?;
        let effect = (channel.effects.iter()).position(|entry| entry.id == instance_id);
        let effect = effect.ok_or(PlaybackError::InvalidTarget)?;
        let slot = match channel.keys.iter().position(|(from, _)| *from == source) {
            Some(slot) => slot,
            None => {
                let (left, right) = (vec![0.0; frames], vec![0.0; frames]);
                channel
                    .keys
                    .push((source, OwnedStereoBuffer { left, right }));
                channel.keys.len() - 1
            }
        };
        channel.effects[effect].key = Some(slot);
        Ok(())
    }

    pub fn effect(&self, channel: usize, instance_id: i32) -> Option<&AudioEffect> {
        self.channels
            .get(channel)?
            .effects
            .iter()
            .find(|entry| entry.id == instance_id)
            .map(|entry| &entry.effect)
    }

    pub fn effect_mut(&mut self, channel: usize, instance_id: i32) -> Option<&mut AudioEffect> {
        self.channels
            .get_mut(channel)?
            .effects
            .iter_mut()
            .find(|entry| entry.id == instance_id)
            .map(|entry| &mut entry.effect)
    }

    /// Configures saved FX Chain routing and its callback workspaces during engine construction.
    pub fn set_fx_graph(
        &mut self,
        channel: usize,
        instance_id: i32,
        members: &[i32],
        edges: &[crate::fx_chain::FxEdge],
    ) {
        let Some(channel) = self.channels.get_mut(channel) else {
            return;
        };
        let Some(entry) = channel
            .effects
            .iter_mut()
            .find(|entry| entry.id == instance_id)
        else {
            return;
        };
        entry.effect.set_fx_graph(members, edges);
        if entry.effect.fx_graph_len() > 0 {
            channel.prepare_graph_workspace();
        }
        channel.reserve_instruments(members);
    }

    /// Sets the strength of each wire of FX Chain `instance_id` of channel `channel`, in the order of its saved graph.
    pub fn set_fx_graph_gains(&mut self, channel: usize, instance_id: i32, gains: &[f32]) {
        let Some(channel) = self.channels.get_mut(channel) else {
            return;
        };
        if let Some(entry) = channel
            .effects
            .iter_mut()
            .find(|entry| entry.id == instance_id)
        {
            entry.effect.set_fx_graph_gains(gains);
        }
    }

    /// Marks FX Chain `instance_id` of channel `channel` silent when its saved wiring is empty.
    pub fn set_fx_graph_silent(&mut self, channel: usize, instance_id: i32, silent: bool) {
        let Some(channel) = self.channels.get_mut(channel) else {
            return;
        };
        if let Some(entry) = channel
            .effects
            .iter_mut()
            .find(|entry| entry.id == instance_id)
        {
            entry.effect.set_fx_graph_silent(silent);
        }
    }

    /// Takes over the running effects of `old`'s channel `from` (the playback this one replaces after an edit) for
    /// `channel`: each effect here of the same instance id and type as one there swaps with it, so the running one goes
    /// on here, its state and tail included, with the buffers built here for the new tempo
    /// ([`AudioEffect::take_buffers`]), and `old` keeps the one built here. `adopted` hears each instance id taken.
    /// Allocates nothing.
    pub fn adopt_effects(
        &mut self,
        channel: usize,
        old: &mut AudioPlayback,
        from: usize,
        mut adopted: impl FnMut(i32),
    ) {
        let (Some(ours), Some(theirs)) =
            (self.channels.get_mut(channel), old.channels.get_mut(from))
        else {
            return;
        };
        // An external effect is not swapped: what runs on is outside both engines, which wrap it alike.
        for entry in ours.effects.iter_mut().filter(|e| !e.effect.is_external()) {
            let same = |other: &&mut EffectInstance| {
                other.id == entry.id && other.effect.type_id() == entry.effect.type_id()
            };
            if let Some(other) = theirs.effects.iter_mut().find(same) {
                std::mem::swap(&mut entry.effect, &mut other.effect);
                entry.effect.take_buffers(&mut other.effect);
                adopted(entry.id);
            }
        }
    }

    /// How late channel `channel`'s own rack makes its sound now, frames: serial effects add their running latency and
    /// each Patcher graph contributes its longest path (delay compensation, [`crate::mixer::Compensation`]). Its drum
    /// pads' own racks are counted apart ([`PlaybackChannel::effects_latency`]).
    pub fn channel_latency(&self, channel: usize) -> usize {
        self.channels
            .get(channel)
            .map_or(0, |c| c.latency_range(0..c.chain.min(c.effects.len())))
    }

    /// Frames `channel`'s own rack still delays what its effect `instance_id` puts out: the latencies of the effects
    /// after it. `None` if the effect is not in that rack.
    pub fn latency_after(&self, channel: usize, instance_id: i32) -> Option<usize> {
        let c = self.channels.get(channel)?;
        let own = &c.effects[..c.chain.min(c.effects.len())];
        let at = own.iter().position(|e| e.id == instance_id)?;
        Some(c.latency_range(at + 1..own.len()))
    }

    /// Frames `channel`'s own rack delays what enters it below its first `above` effects (an instrument's sound).
    pub fn latency_below(&self, channel: usize, above: usize) -> usize {
        self.channels.get(channel).map_or(0, |c| {
            let own = c.chain.min(c.effects.len());
            c.latency_range(above.min(own)..own)
        })
    }

    pub fn channel_parameter(&self, channel: usize, index: usize) -> Option<f32> {
        self.channels.get(channel)?.parameters.get(index).copied()
    }

    pub fn reset_effects(&mut self) {
        for channel in &mut self.channels {
            for entry in &mut channel.effects {
                entry.effect.reset();
            }
        }
    }

    pub fn process_channel(
        &mut self,
        channel: usize,
        left: &mut [f32],
        right: &mut [f32],
        context: ProcessContext,
    ) -> Result<(), PlaybackError> {
        let chain = self.channels.get(channel).map_or(0, |c| c.chain);
        self.process_effects(channel, 0..chain, left, right, context)
    }

    /// Ends channel `channel`'s own rack after its first `chain` effects ([`PlaybackChannel::chain`]); the rest are its
    /// drum pads'. An unknown channel is ignored.
    pub fn set_chain(&mut self, channel: usize, chain: usize) {
        if let Some(channel) = self.channels.get_mut(channel) {
            channel.chain = chain;
        }
    }

    /// [`Self::process_channel`] for only the channel's effects at positions `effects` (0 is its first, in rack order):
    /// the run between two of its instruments. Positions past its last effect
    /// are ignored.
    pub fn process_effects(
        &mut self,
        channel: usize,
        effects: std::ops::Range<usize>,
        left: &mut [f32],
        right: &mut [f32],
        context: ProcessContext,
    ) -> Result<(), PlaybackError> {
        self.channels
            .get_mut(channel)
            .ok_or(PlaybackError::InvalidTarget)?
            .process_effects(effects, left, right, context)
    }

    /// The channel processors, to read.
    pub fn channels(&self) -> &[PlaybackChannel] {
        &self.channels
    }

    /// Independently owned channel processors, for routing-level parallel playback.
    pub fn channels_mut(&mut self) -> &mut [PlaybackChannel] {
        &mut self.channels
    }

    pub fn set_target(
        &mut self,
        target: AutomationTarget,
        value: f32,
    ) -> Result<(), PlaybackError> {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(PlaybackError::InvalidTarget);
        }
        self.validate_target(target)?;
        let channel = &mut self.channels[target.channel];
        if target.instance_id == 0 {
            channel.parameters[target.parameter_index as usize] = value;
            return Ok(());
        }
        let effect = &mut channel
            .effects
            .iter_mut()
            .find(|entry| entry.id == target.instance_id)
            .unwrap()
            .effect;
        if target.parameter_index >= 0 {
            effect
                .set_parameter(target.parameter_index as usize, value)
                .map_err(PlaybackError::Effect)
        } else {
            effect
                .set_common_parameter((0x7fc0 - target.parameter_index - 1) as u16, value)
                .map_err(PlaybackError::Effect)
        }
    }

    pub fn seek(&mut self, song_tick: u64) -> Result<(), PlaybackError> {
        for lane in &self.automation.lanes {
            self.validate_target(lane.target)?;
            if !lane.initial_value.is_finite() || !(0.0..=1.0).contains(&lane.initial_value) {
                return Err(PlaybackError::InvalidTarget);
            }
        }
        let mut changes = Vec::new();
        self.automation
            .seek(song_tick, |target, value| changes.push((target, value)));
        for (target, value) in changes {
            self.set_target(target, value)?;
        }
        Ok(())
    }

    pub fn collect_changes(
        &self,
        context: ProcessContext,
        frame_count: usize,
    ) -> Result<Vec<AutomationChange>, PlaybackError> {
        let mut changes = Vec::new();
        self.automation
            .dispatch_block(
                context.start_beat,
                frame_count,
                f64::from(context.sample_rate),
                f64::from(context.tempo_bpm),
                |frame, target, value| {
                    changes.push(AutomationChange {
                        frame,
                        target,
                        value,
                    });
                },
            )
            .map_err(PlaybackError::Automation)?;
        Ok(changes)
    }

    pub fn process_block(
        &mut self,
        buffers: &mut [StereoBlock<'_>],
        context: ProcessContext,
        changes: &[AutomationChange],
    ) -> Result<(), PlaybackError> {
        if buffers.len() != self.channels.len()
            || !context.sample_rate.is_finite()
            || context.sample_rate <= 0.0
            || !context.tempo_bpm.is_finite()
            || context.tempo_bpm <= 0.0
            || !context.start_beat.is_finite()
        {
            return Err(PlaybackError::InvalidContext);
        }
        let frames = buffers.first().map_or(0, |buffer| buffer.left.len());
        if buffers
            .iter()
            .any(|buffer| buffer.left.len() != frames || buffer.right.len() != frames)
        {
            return Err(PlaybackError::MismatchedBuffers);
        }
        if self
            .channels
            .iter()
            .flat_map(|channel| &channel.effects)
            .any(|entry| entry.effect.sample_rate != context.sample_rate)
        {
            return Err(PlaybackError::Effect(EffectError::InvalidSampleRate));
        }
        let mut previous = 0;
        for change in changes {
            if change.frame < previous || change.frame >= frames {
                return Err(PlaybackError::InvalidChanges);
            }
            self.validate_target(change.target)?;
            if !change.value.is_finite() || !(0.0..=1.0).contains(&change.value) {
                return Err(PlaybackError::InvalidChanges);
            }
            previous = change.frame;
        }
        let mut cursor = 0;
        for (position, change) in changes.iter().enumerate() {
            self.process_segment(buffers, context, cursor, change.frame)?;
            cursor = change.frame;
            // Only the last of several changes of one target at one frame acts (a Pitcher 2 Low Latency switch
            // rebuilds).
            let superseded = changes[position + 1..]
                .iter()
                .take_while(|next| next.frame == cursor)
                .any(|next| next.target == change.target);
            if !superseded {
                self.set_target(change.target, change.value)?;
            }
        }
        self.process_segment(buffers, context, cursor, frames)
    }

    fn validate_target(&self, target: AutomationTarget) -> Result<(), PlaybackError> {
        let channel = self
            .channels
            .get(target.channel)
            .ok_or(PlaybackError::InvalidTarget)?;
        if target.instance_id == 0 {
            if (0..channel.parameters.len() as i32).contains(&target.parameter_index) {
                return Ok(());
            }
        } else if target.instance_id > 0
            && let Some(effect) = channel
                .effects
                .iter()
                .find(|entry| entry.id == target.instance_id)
                .map(|entry| &entry.effect)
            && ((target.parameter_index >= 0
                && effect.parameter(target.parameter_index as usize).is_some())
                || (-3..=-1).contains(&target.parameter_index))
        {
            return Ok(());
        }
        Err(PlaybackError::InvalidTarget)
    }

    fn process_segment(
        &mut self,
        buffers: &mut [StereoBlock<'_>],
        context: ProcessContext,
        start: usize,
        end: usize,
    ) -> Result<(), PlaybackError> {
        if start == end {
            return Ok(());
        }
        let segment_context = ProcessContext {
            start_beat: context.start_beat
                + start as f64 * f64::from(context.tempo_bpm)
                    / (60.0 * f64::from(context.sample_rate)),
            ..context
        };
        for (index, buffer) in buffers.iter_mut().enumerate() {
            self.process_channel(
                index,
                &mut buffer.left[start..end],
                &mut buffer.right[start..end],
                segment_context,
            )?;
        }
        Ok(())
    }
}

impl PlaybackChannel {
    /// How many effects, from the first, are the channel's own rack; the rest are its drum pads' own racks.
    pub fn chain(&self) -> usize {
        self.chain
    }

    /// Allocates the buffers of each of `members` that is an instrument (not an effect of this channel), when its graph is
    /// set: the audio callback then only uses them ([`Self::instrument_buffers`]).
    fn reserve_instruments(&mut self, members: &[i32]) {
        for &id in members {
            let known = self.effects.iter().any(|entry| entry.id == id)
                || self
                    .instrument_sources
                    .iter()
                    .any(|(source, _)| *source == id);
            if !known {
                self.instrument_sources
                    .push((id, std::array::from_fn(|_| vec![0.0; 8192])));
            }
        }
    }

    /// Instrument `id`'s buffers for this block (`frames`, up to a graph's block): the instrument renders into them, and
    /// its Patcher's graph reads them ([`Self::run_inner`]). Allocated once per instrument, never in the callback's
    /// steady state.
    pub fn instrument_buffers(&mut self, id: i32, frames: usize) -> [&mut [f32]; 2] {
        let at = match self
            .instrument_sources
            .iter()
            .position(|(source, _)| *source == id)
        {
            Some(at) => at,
            None => {
                let buffers = std::array::from_fn(|_| vec![0.0; 8192]);
                self.instrument_sources.push((id, buffers));
                self.instrument_sources.len() - 1
            }
        };
        let frames = frames.min(8192);
        let [left, right] = &mut self.instrument_sources[at].1;
        [&mut left[..frames], &mut right[..frames]]
    }

    /// Whether the boundary before effect `at` lies inside an FX Chain's run: an instrument there is a node of that
    /// chain, rendered by its graph ([`Self::instrument_buffers`]) rather than into the channel's audio at its position.
    pub fn inside_chain(&self, at: usize) -> bool {
        for (start, entry) in self.effects.iter().enumerate() {
            if let Some(span) = entry.effect.chain_span()
                && start < at
                && at <= start + span
            {
                return true;
            }
        }
        false
    }

    fn prepare_graph_workspace(&mut self) {
        if self.graph_work.is_empty() {
            self.graph_work = (0..32)
                .map(|_| std::array::from_fn(|_| vec![0.0; 8192]))
                .collect();
        }
    }

    /// Channel `source`'s rack output this block, `left` and `right`, into its key buffer if this channel's effects read
    /// it: once the source has run, before its strip (fader, pan, mute) and before this channel runs. Allocates nothing;
    /// a block longer than the key buffer keys nothing.
    pub fn take_key(&mut self, source: usize, left: &[f32], right: &[f32]) {
        let Some((_, key)) = self.keys.iter_mut().find(|(from, _)| *from == source) else {
            return;
        };
        let frames = left.len();
        if let (Some(key_left), Some(key_right)) =
            (key.left.get_mut(..frames), key.right.get_mut(..frames))
        {
            key_left.copy_from_slice(left);
            key_right.copy_from_slice(right);
        }
    }

    /// How late the running effects at positions `effects` make their sound, frames (nested serial runs and graph paths
    /// are accounted for): a drum pad's own rack's.
    pub fn effects_latency(&self, effects: std::ops::Range<usize>) -> usize {
        self.latency_range(effects)
    }

    fn latency_range(&self, range: std::ops::Range<usize>) -> usize {
        Self::latency_inner(&self.effects, range)
    }

    fn latency_inner(effects: &[EffectInstance], range: std::ops::Range<usize>) -> usize {
        let end = range.end.min(effects.len());
        let mut at = range.start.min(end);
        let mut latency = 0usize;
        while at < end {
            if let Some(span) = effects[at].effect.chain_span() {
                let inner = at + 1..(at + 1 + span).min(end);
                let nodes = effects[at].effect.fx_graph_len();
                if nodes == 0 {
                    latency = latency.saturating_add(Self::latency_inner(effects, inner.clone()));
                } else {
                    let mut node_latencies = [(0i32, 0usize); 32];
                    for (i, entry) in node_latencies.iter_mut().take(nodes).enumerate() {
                        let id = effects[at]
                            .effect
                            .fx_graph_node(i)
                            .expect("valid graph node");
                        // A node that is not an effect (an instrument, whose sound is the chain's input) adds none.
                        let position = effects[inner.clone()]
                            .iter()
                            .position(|module| module.id == id);
                        let latency = match position {
                            Some(position) => {
                                let node_at = inner.start + position;
                                let node_end = effects[node_at]
                                    .effect
                                    .chain_span()
                                    .map_or(node_at + 1, |count| {
                                        (node_at + 1 + count).min(inner.end)
                                    });
                                Self::latency_inner(effects, node_at..node_end)
                            }
                            None => 0,
                        };
                        *entry = (id, latency);
                    }
                    latency = latency.saturating_add(
                        effects[at]
                            .effect
                            .fx_graph_latency(&node_latencies[..nodes]),
                    );
                }
                at = inner.end;
            } else {
                latency = latency.saturating_add(effects[at].effect.running_latency());
                at += 1;
            }
        }
        latency
    }

    /// The effects at positions `effects` in this channel's rack, a keyed one reading its key ([`Self::take_key`]).
    pub fn process_effects(
        &mut self,
        effects: std::ops::Range<usize>,
        left: &mut [f32],
        right: &mut [f32],
        context: ProcessContext,
    ) -> Result<(), PlaybackError> {
        if left.len() != right.len() {
            return Err(PlaybackError::MismatchedBuffers);
        }
        if !context.sample_rate.is_finite()
            || context.sample_rate <= 0.0
            || !context.tempo_bpm.is_finite()
            || context.tempo_bpm <= 0.0
            || !context.start_beat.is_finite()
        {
            return Err(PlaybackError::InvalidContext);
        }
        self.run(effects, left, right, context)
    }

    /// [`Self::process_effects`]' run: each effect in turn, an FX Chain's effects (the next ones it holds, cut at the
    /// run's end) between its [`AudioEffect::chain_begin`] and [`AudioEffect::chain_end`], or skipped while it is
    /// bypassed. A chain inside a chain runs the same way.
    fn run(
        &mut self,
        effects: std::ops::Range<usize>,
        left: &mut [f32],
        right: &mut [f32],
        context: ProcessContext,
    ) -> Result<(), PlaybackError> {
        Self::run_inner(
            &mut self.effects,
            &self.keys,
            &self.instrument_sources,
            &mut self.graph_work,
            effects,
            left,
            right,
            context,
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the run's effects, sidechain keys and instrument sources, its workspaces and its block"
    )]
    fn run_inner(
        effects: &mut [EffectInstance],
        keys: &[(usize, OwnedStereoBuffer)],
        sources: &[(i32, [Vec<f32>; 2])],
        workspaces: &mut [[Vec<f32>; 2]],
        range: std::ops::Range<usize>,
        left: &mut [f32],
        right: &mut [f32],
        context: ProcessContext,
    ) -> Result<(), PlaybackError> {
        let end = range.end.min(effects.len());
        let mut at = range.start;
        while at < end {
            if effects[at].effect.sample_rate != context.sample_rate {
                return Err(PlaybackError::Effect(EffectError::InvalidSampleRate));
            }
            if let Some(span) = effects[at].effect.chain_span() {
                let inner = at + 1..(at + 1 + span).min(end);
                let graph_nodes = effects[at].effect.fx_graph_len();
                let latency = Self::latency_inner(effects, inner.clone());
                let frames = left.len();
                let runs = effects[at]
                    .effect
                    .chain_begin(left, right, latency, context)
                    .map_err(PlaybackError::Effect)?;
                if runs {
                    let nodes = graph_nodes;
                    // A silent chain (saved wiring with no wires) has no nodes to run: its output is silence.
                    let silent = effects[at].effect.fx_graph_silent();
                    // A node that is not an effect (an instrument) passes its input on: the chain's input is its sound.
                    let valid_graph = (nodes > 0 || silent)
                        && frames <= 8192
                        && (silent || !workspaces.is_empty());
                    if valid_graph {
                        if nodes > 0 {
                            let (workspace, nested) =
                                workspaces.split_first_mut().expect("checked");
                            for i in 0..nodes {
                                let id = effects[at]
                                    .effect
                                    .fx_graph_node(i)
                                    .expect("validated graph node");
                                if !effects[at].effect.fx_graph_input(id, left, right) {
                                    break;
                                }
                                let (left_workspace, right_workspace) = workspace.split_at_mut(1);
                                let (left_work, right_work) = (
                                    &mut left_workspace[0][..frames],
                                    &mut right_workspace[0][..frames],
                                );
                                effects[at].effect.fx_graph_copy_work(left_work, right_work);
                                // An instrument's node carries its own sound, made this block, not its wires' input.
                                let source = sources.iter().find(|(source, _)| *source == id);
                                if let Some((_, source)) = source {
                                    let frames = frames.min(source[0].len()).min(source[1].len());
                                    left_work[..frames].copy_from_slice(&source[0][..frames]);
                                    right_work[..frames].copy_from_slice(&source[1][..frames]);
                                }
                                // An instrument is not an effect: it runs nothing, and its output is its input.
                                let position = effects[inner.clone()]
                                    .iter()
                                    .position(|member| member.id == id);
                                if let Some(position) = position {
                                    let node_at = inner.start + position;
                                    let node_end = effects[node_at]
                                        .effect
                                        .chain_span()
                                        .map_or(node_at + 1, |span| {
                                            (node_at + 1 + span).min(inner.end)
                                        });
                                    Self::run_inner(
                                        effects,
                                        keys,
                                        sources,
                                        nested,
                                        node_at..node_end,
                                        left_work,
                                        right_work,
                                        context,
                                    )?;
                                }
                                effects[at].effect.fx_graph_store(id, left_work, right_work);
                            }
                        }
                        effects[at].effect.fx_graph_output(left, right);
                    } else {
                        Self::run_inner(
                            effects,
                            keys,
                            sources,
                            workspaces,
                            inner.clone(),
                            left,
                            right,
                            context,
                        )?;
                    }
                }
                effects[at].effect.chain_end(left, right, runs);
                at = inner.end;
                continue;
            }
            let frames = left.len();
            let key = effects[at]
                .key
                .and_then(|slot| keys.get(slot))
                .and_then(|(_, key)| Some((key.left.get(..frames)?, key.right.get(..frames)?)));
            effects[at]
                .effect
                .process_keyed(left, right, key, context)
                .map_err(PlaybackError::Effect)?;
            at += 1;
        }
        Ok(())
    }
}
