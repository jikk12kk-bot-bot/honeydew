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

/// A node in a Patcher-style FX Chain graph is a held effect, identified by its rack instance id. `0` is the chain
/// input and `-1` is its output. Edges are kept in the chain module's CSTM by the app; no edges means legacy serial
/// routing, preserving existing projects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FxEdge {
    pub from: i32,
    pub to: i32,
}

/// Connects two existing nodes, or removes their wire if it is already present. Multiple outgoing wires are valid;
/// self-links, invalid endpoints and any edge that would introduce a directed cycle are rejected.
pub fn toggle_edge(members: &[i32], edges: &mut Vec<FxEdge>, from: i32, to: i32) -> bool {
    if let Some(at) = edges
        .iter()
        .position(|edge| edge.from == from && edge.to == to)
    {
        edges.remove(at);
        return true;
    }
    if from == to
        || from == -1
        || to == 0
        || !(from == 0 || members.contains(&from))
        || !(to == -1 || members.contains(&to))
    {
        return false;
    }
    let mut pending = vec![to];
    let mut seen = std::collections::HashSet::new();
    while let Some(node) = pending.pop() {
        if node == from {
            return false;
        }
        if seen.insert(node) {
            pending.extend(
                edges
                    .iter()
                    .filter(|edge| edge.from == node)
                    .map(|edge| edge.to),
            );
        }
    }
    edges.push(FxEdge { from, to });
    true
}

/// A validated execution order for a graph. Invalid, cyclic, or dangling graphs are rejected and callers fall back to
/// the legacy serial order instead of silencing a project.
/// The strength of wire `index`: its entry in `gains`, or 1.0 when there is none.
fn gain_at(gains: &[f32], index: usize) -> f32 {
    gains.get(index).copied().unwrap_or(1.0)
}

pub fn graph_order(members: &[i32], edges: &[FxEdge]) -> Option<Vec<i32>> {
    use std::collections::{HashMap, VecDeque};

    if edges.is_empty() {
        return None;
    }
    let mut indegree: HashMap<i32, usize> = members.iter().copied().map(|id| (id, 0)).collect();
    let mut outgoing: HashMap<i32, Vec<i32>> = HashMap::new();
    for edge in edges {
        if !(edge.from == 0 || indegree.contains_key(&edge.from))
            || !(edge.to == -1 || indegree.contains_key(&edge.to))
            || edge.from == edge.to
            || edge.to == 0
            || edge.from == -1
        {
            return None;
        }
        if edge.to != -1 && edge.from != 0 {
            *indegree.get_mut(&edge.to)? += 1;
        }
        outgoing.entry(edge.from).or_default().push(edge.to);
    }
    let mut queue = VecDeque::new();
    queue.extend(
        members
            .iter()
            .copied()
            .filter(|id| indegree.get(id) == Some(&0)),
    );
    let mut order = Vec::with_capacity(members.len());
    while let Some(node) = queue.pop_front() {
        order.push(node);
        for &to in outgoing.get(&node).into_iter().flatten() {
            if to == -1 {
                continue;
            }
            let degree = indegree.get_mut(&to)?;
            *degree -= 1;
            if *degree == 0 {
                queue.push_back(to);
            }
        }
    }
    (order.len() == members.len()).then_some(order)
}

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
    graph: Vec<FxEdge>,
    /// Each wire's strength, by its index in `graph` (1.0 when absent): what the wire carries is scaled by it.
    gains: Vec<f32>,
    graph_members: Vec<i32>,
    graph_order: Vec<i32>,
    graph_buffers: Vec<[Vec<f32>; 2]>,
    graph_source: [Vec<f32>; 2],
    graph_work: [Vec<f32>; 2],
    /// Saved wiring with no wires: nothing reaches the output, so the chain is silent (not serial).
    silent: bool,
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
            graph: Vec::new(),
            gains: Vec::new(),
            graph_members: Vec::new(),
            graph_order: Vec::new(),
            graph_buffers: Vec::new(),
            graph_source: std::array::from_fn(|_| vec![0.0; 8192]),
            graph_work: std::array::from_fn(|_| vec![0.0; 8192]),
            silent: false,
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

    /// Replaces routing and allocates its bounded scratch buffers off the audio thread.
    pub fn set_graph(&mut self, members: &[i32], edges: &[FxEdge]) {
        self.graph.clear();
        self.gains.clear();
        self.graph_members.clear();
        self.graph_order.clear();
        self.graph_buffers.clear();
        if let Some(order) = graph_order(members, edges) {
            self.graph.extend_from_slice(edges);
            self.graph_members.extend_from_slice(members);
            self.graph_order = order;
            self.graph_buffers = (0..members.len())
                .map(|_| std::array::from_fn(|_| vec![0.0; 8192]))
                .collect();
        }
    }

    /// Sets each wire's strength, by its index in the graph the last [`Self::set_graph`] took: 1.0 is the wire as it
    /// is, 0.0 mutes it, 2.0 doubles it. A missing or non-finite strength is 1.0.
    pub fn set_graph_gains(&mut self, gains: &[f32]) {
        self.gains.clear();
        self.gains.extend(gains.iter().map(|g| {
            if g.is_finite() {
                g.clamp(0.0, 2.0)
            } else {
                1.0
            }
        }));
    }

    /// Marks the chain silent when its saved wiring is empty ([`Self::silent`]).
    pub fn set_silent(&mut self, silent: bool) {
        self.silent = silent;
    }

    /// Whether the chain is silent: its saved wiring is empty, so no wire reaches its output.
    pub fn silent(&self) -> bool {
        self.silent
    }

    /// Takes a freshly-built graph without allocating during engine adoption.
    pub fn take_graph(&mut self, built: &mut Self) {
        std::mem::swap(&mut self.silent, &mut built.silent);
        std::mem::swap(&mut self.graph, &mut built.graph);
        std::mem::swap(&mut self.gains, &mut built.gains);
        std::mem::swap(&mut self.graph_members, &mut built.graph_members);
        std::mem::swap(&mut self.graph_order, &mut built.graph_order);
        std::mem::swap(&mut self.graph_buffers, &mut built.graph_buffers);
    }

    pub fn graph(&self) -> &[FxEdge] {
        &self.graph
    }

    pub fn graph_members(&self) -> &[i32] {
        &self.graph_members
    }

    pub fn graph_len(&self) -> usize {
        self.graph_order.len()
    }

    /// Longest graph path in frames, used to align the chain's dry path with its wet output.
    pub fn graph_latency(&self, latencies: &[(i32, usize)]) -> usize {
        let mut paths = [0usize; 32];
        for (at, &id) in self.graph_order.iter().take(32).enumerate() {
            let input = self
                .graph
                .iter()
                .filter(|edge| edge.to == id)
                .filter_map(|edge| {
                    if edge.from == 0 {
                        Some(0)
                    } else {
                        self.graph_order
                            .iter()
                            .position(|&source| source == edge.from)
                            .and_then(|source| (source < at).then_some(paths[source]))
                    }
                })
                .max()
                .unwrap_or(0);
            let own = latencies
                .iter()
                .find(|(node, _)| *node == id)
                .map_or(0, |(_, frames)| *frames);
            paths[at] = input.saturating_add(own);
        }
        self.graph
            .iter()
            .filter(|edge| edge.to == -1)
            .filter_map(|edge| {
                if edge.from == 0 {
                    Some(0)
                } else {
                    self.graph_order
                        .iter()
                        .position(|&source| source == edge.from)
                        .map(|source| paths[source])
                }
            })
            .max()
            .unwrap_or(0)
    }

    pub fn graph_node(&self, index: usize) -> Option<i32> {
        self.graph_order.get(index).copied()
    }

    pub fn graph_work(&self) -> [&[f32]; 2] {
        [&self.graph_work[0], &self.graph_work[1]]
    }

    /// Fills a node's work buffers from Input and all upstream node outputs, without allocating.
    pub fn graph_input(&mut self, id: i32, input: [&[f32]; 2]) -> bool {
        let Some(node) = self.graph_members.iter().position(|&n| n == id) else {
            return false;
        };
        let frames = input[0].len().min(8192);
        for (saved, source) in self.graph_source.iter_mut().zip(input.iter()) {
            saved[..frames].copy_from_slice(&source[..frames]);
        }
        for work in &mut self.graph_work {
            work[..frames].fill(0.0);
        }
        for (index, edge) in self
            .graph
            .iter()
            .enumerate()
            .filter(|(_, edge)| edge.to == id)
        {
            let gain = gain_at(&self.gains, index);
            if edge.from == 0 {
                for (work, source) in self.graph_work.iter_mut().zip(input.iter()) {
                    for (out, &sample) in work[..frames].iter_mut().zip(source[..frames].iter()) {
                        *out += sample * gain;
                    }
                }
            } else if let Some(source) = self.graph_members.iter().position(|&n| n == edge.from) {
                for (work, samples) in self.graph_work.iter_mut().zip(&self.graph_buffers[source]) {
                    for (out, &sample) in work[..frames].iter_mut().zip(samples[..frames].iter()) {
                        *out += sample * gain;
                    }
                }
            }
        }
        // `node` is checked above; silence the output before processing it.
        for side in &mut self.graph_buffers[node] {
            side[..frames].fill(0.0);
        }
        true
    }

    pub fn graph_work_mut(&mut self) -> [&mut [f32]; 2] {
        let (left, right) = self.graph_work.split_at_mut(1);
        [&mut left[0], &mut right[0]]
    }

    pub fn graph_store(&mut self, id: i32, output: [&[f32]; 2]) {
        if let Some(index) = self.graph_members.iter().position(|&n| n == id) {
            let frames = output[0].len().min(8192);
            for (buffer, source) in self.graph_buffers[index].iter_mut().zip(output.iter()) {
                buffer[..frames].copy_from_slice(&source[..frames]);
            }
        }
    }

    pub fn graph_output(&self, mut output: [&mut [f32]; 2]) {
        let frames = output[0].len().min(8192);
        for side in &mut output {
            side[..frames].fill(0.0);
        }
        for (wire, edge) in self
            .graph
            .iter()
            .enumerate()
            .filter(|(_, edge)| edge.to == -1)
        {
            let gain = gain_at(&self.gains, wire);
            if let Some(index) = self.graph_members.iter().position(|&n| n == edge.from) {
                for (out, source) in output.iter_mut().zip(&self.graph_buffers[index]) {
                    for (dst, &sample) in out[..frames].iter_mut().zip(source[..frames].iter()) {
                        *dst += sample * gain;
                    }
                }
            } else if edge.from == 0 {
                for (out, source) in output.iter_mut().zip(&self.graph_source) {
                    for (dst, &sample) in out[..frames].iter_mut().zip(source[..frames].iter()) {
                        *dst += sample * gain;
                    }
                }
            }
        }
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
    fn graph_order_accepts_parallel_paths_and_rejects_invalid_graphs() {
        let members = [10, 20, 30];
        let edges = [
            FxEdge { from: 0, to: 10 },
            FxEdge { from: 0, to: 20 },
            FxEdge { from: 10, to: 30 },
            FxEdge { from: 20, to: 30 },
            FxEdge { from: 30, to: -1 },
        ];
        let order = graph_order(&members, &edges).unwrap();
        let pos = |id| order.iter().position(|n| *n == id).unwrap();
        assert!(pos(10) < pos(30) && pos(20) < pos(30));
        let mut state = ChainState::new();
        state.set_graph(&members, &edges);
        assert_eq!(state.graph_latency(&[(10, 5), (20, 3), (30, 7)]), 12);
        assert!(
            graph_order(
                &members,
                &[FxEdge { from: 0, to: 10 }, FxEdge { from: 10, to: 0 }]
            )
            .is_none()
        );
        assert!(
            graph_order(
                &members,
                &[FxEdge { from: 0, to: 99 }, FxEdge { from: 10, to: -1 }]
            )
            .is_none()
        );
        assert!(
            graph_order(
                &members,
                &[
                    FxEdge { from: 0, to: 10 },
                    FxEdge { from: 10, to: 20 },
                    FxEdge { from: 20, to: 10 },
                    FxEdge { from: 20, to: -1 },
                ]
            )
            .is_none()
        );
        assert!(
            graph_order(
                &members,
                &[FxEdge { from: 0, to: 10 }, FxEdge { from: 10, to: -1 }]
            )
            .is_some()
        );
        assert!(graph_order(&members, &[]).is_none());
    }

    #[test]
    fn graph_wires_fan_out_and_reject_cycles_and_invalid_ports() {
        let members = [10, 20];
        let mut edges = Vec::new();
        assert!(toggle_edge(&members, &mut edges, 0, 10));
        assert!(toggle_edge(&members, &mut edges, 0, 20));
        assert!(toggle_edge(&members, &mut edges, 10, -1));
        assert!(toggle_edge(&members, &mut edges, 20, -1));
        assert_eq!(edges.len(), 4);
        assert!(!toggle_edge(&members, &mut edges, 10, 0));
        assert!(!toggle_edge(&members, &mut edges, -1, 10));
        assert!(!toggle_edge(&members, &mut edges, 10, 10));
        assert!(toggle_edge(&members, &mut edges, 0, 10));
        assert!(toggle_edge(&members, &mut edges, 10, 20));
        assert!(!toggle_edge(&members, &mut edges, 20, 10));
        assert!(graph_order(&members, &edges).is_some());
    }

    #[test]
    fn direct_input_bypass_adds_to_parallel_effect_output() {
        let members = [10];
        let edges = [
            FxEdge { from: 0, to: 10 },
            FxEdge { from: 10, to: -1 },
            FxEdge { from: 0, to: -1 },
        ];
        let mut state = ChainState::new();
        state.set_graph(&members, &edges);
        let input = [1.0, 2.0, 3.0];
        assert!(state.graph_input(10, [&input, &input]));
        let work = state.graph_work();
        let left = work[0][..input.len()].to_vec();
        let right = work[1][..input.len()].to_vec();
        state.graph_store(10, [&left, &right]);
        let mut output_left = [0.0; 3];
        let mut output_right = [0.0; 3];
        state.graph_output([&mut output_left, &mut output_right]);
        assert_eq!(output_left, [2.0, 4.0, 6.0]);
        assert_eq!(output_right, [2.0, 4.0, 6.0]);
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

    /// A node whose output reaches no OUTPUT is silent in it: the signal flows only along paths to OUTPUT, so a
    /// dead-end branch (a module nothing wires on to the output) adds nothing, and what runs below it gets nothing.
    #[test]
    fn a_dead_end_branch_adds_nothing_to_the_output() {
        let mut chain = ChainState::new();
        // Input -> 10 -> OUTPUT, and 10 -> 20, which goes nowhere. 20 doubles what it is given.
        let edges = [
            FxEdge { from: 0, to: 10 },
            FxEdge { from: 10, to: -1 },
            FxEdge { from: 10, to: 20 },
        ];
        chain.set_graph(&[10, 20], &edges);
        let (left, right) = (vec![1.0f32; 4], vec![1.0f32; 4]);
        for id in chain.graph_members().to_vec() {
            let gain = if id == 20 { 2.0 } else { 1.0 };
            chain.graph_input(id, [&left[..], &right[..]]);
            for side in chain.graph_work_mut() {
                side[..4].iter_mut().for_each(|s| *s *= gain);
            }
            let [work_left, work_right] = {
                let work = chain.graph_work();
                [work[0][..4].to_vec(), work[1][..4].to_vec()]
            };
            chain.graph_store(id, [&work_left[..], &work_right[..]]);
        }
        let (mut out_left, mut out_right) = (vec![0.0f32; 4], vec![0.0f32; 4]);
        chain.graph_output([&mut out_left[..], &mut out_right[..]]);
        assert_eq!(out_left, [1.0; 4]);
        assert_eq!(out_right, [1.0; 4]);
    }
}
