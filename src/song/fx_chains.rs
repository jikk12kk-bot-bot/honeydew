//! FX Chains in a rack (0.0.39): which effects each chain holds, and the rack's edits that keep them held.
//!
//! An FX Chain is the Patcher the user sees: the name is only a display name, and the saved type stays `FX Chain`.
//!
//! A chain ([`honeydew_audio::fx_chain`]) holds the audio effects after it in its rack (the channel's, or a drum pad's),
//! as many as its `HOLDS` count says; a chain in it is one of them, its own effects counted too, and holds no more than
//! is left of the outer one (the engine cuts it there). The count follows the effects, not their places:
//! - a card stepped up or down (`Move up`, `Move down`, a held card's drag) steps into or out of a chain at its edges
//!   first: from just under a chain's last effect (or an empty chain) a step up goes in, and the last effect's step down
//!   goes out; a step down onto a chain's card goes in at its top, and the top effect's step up goes out over it. A
//!   chain's card carries what it holds with it ([`Rack::step`]);
//! - a module inserted next to an effect a chain holds joins that chain, and so does one under a chain's card or added
//!   into it ([`Rack::insert_held`]);
//! - a removed effect leaves the chains it was in ([`Rack::remove`]), and a removed chain leaves its effects where they
//!   are, out of it.

use std::collections::HashMap;
use std::ops::Range;

use honeydew_audio::fx_chain::{self, FX_CHAIN, HOLDS};

use super::{ModuleInstance, Rack};
use crate::params::{self, Role};

/// Whether module type `type_id` runs as an audio effect: what an FX Chain holds and counts.
pub fn audio_effect(type_id: u16) -> bool {
    type_id == super::plugin::PLUGIN_EFFECT
        || params::module_spec(type_id).is_some_and(|s| s.role == Role::Effect)
}

/// Each chain's instance id and the ids of the effects it holds, in rack order, those of a chain in it too.
pub type Held = Vec<(i32, Vec<i32>)>;

/// App-owned CSTM trailers, separate from FL Studio Mobile's settings payload.
const GRAPH_TAG: &[u8; 4] = b"HFXG";
const LAYOUT_TAG: &[u8; 4] = b"HFXP";
const MIDI_TAG: &[u8; 4] = b"HFXM";
/// The instrument and note effect ids a Patcher added ([`hold_patcher_midi`]), in the order they were added.
const NODE_TAG: &[u8; 4] = b"HFXN";
/// Each audio wire's strength, where it is not the wire as it is: from, to (i32 each) and the strength (f32).
const WIRE_TAG: &[u8; 4] = b"HFXW";

/// A node's normalized top-left position in its patcher canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodePosition {
    pub instance_id: i32,
    pub x: f32,
    pub y: f32,
}

fn payload<'a>(blob: &'a [u8], tag: &[u8; 4], stride: usize) -> Option<&'a [u8]> {
    let at = blob.windows(4).rposition(|window| window == tag)?;
    let end = [GRAPH_TAG, LAYOUT_TAG, MIDI_TAG, NODE_TAG, WIRE_TAG]
        .into_iter()
        .filter(|other| *other != tag)
        .filter_map(|other| blob[at + 4..].windows(4).position(|window| window == other))
        .map(|offset| at + 4 + offset)
        .min()
        .unwrap_or(blob.len());
    let bytes = &blob[at + 4..end];
    let count = u16::from_le_bytes(bytes.get(..2)?.try_into().ok()?);
    let size = usize::from(count).checked_mul(stride)?;
    (bytes.len() == size + 2).then_some(&bytes[2..])
}

fn strip_app_trailers(data: &mut Vec<u8>) {
    let at = [GRAPH_TAG, LAYOUT_TAG, MIDI_TAG, NODE_TAG, WIRE_TAG]
        .into_iter()
        .filter_map(|tag| data.windows(4).rposition(|window| window == tag))
        .min();
    if let Some(at) = at {
        data.truncate(at);
    }
}

/// Reads this chain's saved wiring. A malformed or obsolete graph is ignored; callers use serial routing.
pub fn graph(blob: Option<&[u8]>) -> Vec<honeydew_audio::fx_chain::FxEdge> {
    let Some(bytes) = blob.and_then(|blob| payload(blob, GRAPH_TAG, 8)) else {
        return Vec::new();
    };
    bytes
        .chunks_exact(8)
        .map(|pair| honeydew_audio::fx_chain::FxEdge {
            from: i32::from_le_bytes(pair[..4].try_into().expect("four bytes")),
            to: i32::from_le_bytes(pair[4..].try_into().expect("four bytes")),
        })
        .collect()
}

/// Reads each audio wire's strength that was set away from 1.0: from, to and the strength.
pub fn wire_gains(blob: Option<&[u8]>) -> Vec<(i32, i32, f32)> {
    let Some(bytes) = blob.and_then(|blob| payload(blob, WIRE_TAG, 12)) else {
        return Vec::new();
    };
    bytes
        .chunks_exact(12)
        .map(|entry| {
            (
                i32::from_le_bytes(entry[..4].try_into().expect("four bytes")),
                i32::from_le_bytes(entry[4..8].try_into().expect("four bytes")),
                f32::from_le_bytes(entry[8..].try_into().expect("four bytes")),
            )
        })
        .collect()
}

/// The strength of each of `edges`, by its index: the saved one, or 1.0 for a wire that has none.
pub fn gains_for(blob: Option<&[u8]>, edges: &[honeydew_audio::fx_chain::FxEdge]) -> Vec<f32> {
    let saved = wire_gains(blob);
    edges
        .iter()
        .map(|edge| {
            saved
                .iter()
                .find(|(from, to, _)| *from == edge.from && *to == edge.to)
                .map_or(1.0, |(_, _, gain)| *gain)
        })
        .collect()
}

/// Reads the note-routing wires of a Patcher canvas; empty means legacy channel MIDI routing.
pub fn midi_graph(blob: Option<&[u8]>) -> Vec<honeydew_audio::fx_chain::FxEdge> {
    let Some(bytes) = blob.and_then(|blob| payload(blob, MIDI_TAG, 8)) else {
        return Vec::new();
    };
    bytes
        .chunks_exact(8)
        .map(|pair| honeydew_audio::fx_chain::FxEdge {
            from: i32::from_le_bytes(pair[..4].try_into().expect("four bytes")),
            to: i32::from_le_bytes(pair[4..].try_into().expect("four bytes")),
        })
        .collect()
}

/// Wires module `new` into FX Chain `chain`'s Patcher, where a Patcher's pick put it. On the wire `wire` (a Patcher
/// wire's `Insert module here`), else at the graph's end: after the input for a MIDI node, before the output for an audio
/// one. A MIDI node is the Patcher's own ([`hold_patcher_midi`]) and is wired in the MIDI graph. A chain with no saved
/// wiring is first given its serial one, without `new`. `replaced` is the module the browser's pick replaced (a second
/// pick in the same browser session): its wires go to `new`, which takes its place.
pub fn insert_between(
    rack: &mut Rack,
    chain: i32,
    wire: Option<(i32, i32)>,
    new: i32,
    replaced: Option<i32>,
) {
    let midi = rack.get(new).is_some_and(|m| is_midi_type(m.type_id));
    if midi {
        hold_patcher_midi(rack, chain, new);
    }
    let members: Vec<i32> = if midi {
        midi_nodes(rack, chain)
    } else {
        graph_members(rack, chain)
    }
    .into_iter()
    .filter(|&id| id != new)
    .collect();
    let Some(module) = rack.get_mut(chain) else {
        return;
    };
    let blob = &mut module.file.custom_data;
    if let Some(old) = replaced {
        // Both graphs: the replaced module's wires go to `new`, whichever graph they are in.
        let rename = |edges: &mut Vec<honeydew_audio::fx_chain::FxEdge>| {
            for edge in edges.iter_mut() {
                if edge.from == old {
                    edge.from = new;
                }
                if edge.to == old {
                    edge.to = new;
                }
            }
        };
        let mut audio = graph(blob.as_deref());
        rename(&mut audio);
        store_graph(blob, &audio);
        let mut midi_edges = midi_graph(blob.as_deref());
        rename(&mut midi_edges);
        store_midi_graph(blob, &midi_edges);
        return;
    }
    let mut edges = if midi {
        midi_graph(blob.as_deref())
    } else {
        graph(blob.as_deref())
    };
    if edges.is_empty() {
        edges = if midi {
            let mut previous = 0;
            let mut serial = Vec::with_capacity(members.len());
            for &id in &members {
                serial.push(honeydew_audio::fx_chain::FxEdge {
                    from: previous,
                    to: id,
                });
                previous = id;
            }
            serial
        } else {
            serial_edges(&members)
        };
    }
    // The wire it goes on: the given one, else the graph's last wire to the output (audio) or its first from the
    // input (MIDI).
    let at = match wire {
        Some(wire) => edges.iter().position(|edge| (edge.from, edge.to) == wire),
        None if midi => edges.iter().position(|edge| edge.from == 0),
        None => edges.iter().position(|edge| edge.to == -1),
    };
    match at {
        Some(at) => {
            let (from, to) = (edges[at].from, edges[at].to);
            edges.remove(at);
            edges.push(honeydew_audio::fx_chain::FxEdge { from, to: new });
            edges.push(honeydew_audio::fx_chain::FxEdge { from: new, to });
        }
        None if wire.is_some() => return,
        None if midi => edges.push(honeydew_audio::fx_chain::FxEdge { from: 0, to: new }),
        None => edges.push(honeydew_audio::fx_chain::FxEdge { from: new, to: -1 }),
    }
    if midi {
        store_midi_graph(blob, &edges);
    } else {
        store_graph(blob, &edges);
    }
}

/// The serial wiring of `members`: the input, each in rack order, then the output.
fn serial_edges(members: &[i32]) -> Vec<honeydew_audio::fx_chain::FxEdge> {
    let mut edges = Vec::with_capacity(members.len() + 1);
    let mut previous = 0;
    for &id in members {
        edges.push(honeydew_audio::fx_chain::FxEdge {
            from: previous,
            to: id,
        });
        previous = id;
    }
    edges.push(honeydew_audio::fx_chain::FxEdge {
        from: previous,
        to: -1,
    });
    edges
}

/// The MIDI nodes of every Patcher of `rack` (the instruments and note effects their Add nodes added): the nodes a
/// Patcher's MIDI graph routes, which are the Patcher's own rather than the channel's.
pub fn owned_midi_nodes(rack: &Rack) -> Vec<i32> {
    rack.chains_held()
        .into_iter()
        .flat_map(|(chain, _)| midi_nodes(rack, chain))
        .collect()
}

/// The audio nodes of FX Chain `chain`: its held audio effects ([`graph_members`]) and the instruments its Add node
/// added, whose audio out is a node of its graph.
pub fn audio_nodes(rack: &Rack, chain: i32) -> Vec<i32> {
    let mut nodes = graph_members(rack, chain);
    nodes.extend(midi_nodes(rack, chain).into_iter().filter(|id| {
        rack.get(*id).is_some_and(|module| {
            params::module_spec(module.type_id).is_some_and(|spec| spec.role == Role::Instrument)
        })
    }));
    nodes
}

/// The audio wiring of FX Chain `chain`: its saved graph, or its serial one when none is saved or it is stale.
pub fn audio_edges(rack: &Rack, chain: i32) -> Vec<honeydew_audio::fx_chain::FxEdge> {
    let members = audio_nodes(rack, chain);
    let blob = rack.get(chain).and_then(|m| m.file.custom_data.as_deref());
    let edges = graph(blob);
    let reaches_node = |edge: &honeydew_audio::fx_chain::FxEdge| {
        (edge.from == 0 || members.contains(&edge.from))
            && (edge.to == -1 || members.contains(&edge.to))
    };
    // A Patcher's saved wiring is the only routing it has: a wire to a node that is gone, or that is no audio node,
    // is dropped, and the rest play as wired. Never a serial route the user did not wire.
    if patcher_used(blob) {
        return edges.into_iter().filter(reaches_node).collect();
    }
    // Older projects (no Patcher data) play serially.
    if edges.is_empty() || !edges.iter().all(reaches_node) {
        return serial_edges(&graph_members(rack, chain));
    }
    edges
}

/// Saves `edges` as FX Chain `chain`'s audio wiring, keeping its MIDI wiring.
pub fn set_audio_edges(rack: &mut Rack, chain: i32, edges: &[honeydew_audio::fx_chain::FxEdge]) {
    if let Some(module) = rack.get_mut(chain) {
        store_graph(&mut module.file.custom_data, edges);
    }
}

/// Deletes the audio nodes `nodes` and the wires `wires` of FX Chain `chain`. A deleted node's input and output wires
/// are bridged, so the signal passes it by.
pub fn delete_nodes(rack: &mut Rack, chain: i32, nodes: &[i32], wires: &[(i32, i32)]) {
    // The selected wires of the note graph go too: a MIDI wire is deleted as an audio one is (no bridging).
    if let Some(module) = rack.get_mut(chain) {
        let mut midi = midi_graph(module.file.custom_data.as_deref());
        let before = midi.len();
        midi.retain(|edge| !wires.contains(&(edge.from, edge.to)));
        if midi.len() != before {
            store_midi_graph(&mut module.file.custom_data, &midi);
        }
    }
    let mut edges = audio_edges(rack, chain);
    edges.retain(|edge| !wires.contains(&(edge.from, edge.to)));
    for &node in nodes {
        let inputs: Vec<i32> = edges
            .iter()
            .filter(|e| e.to == node)
            .map(|e| e.from)
            .collect();
        let outputs: Vec<i32> = edges
            .iter()
            .filter(|e| e.from == node)
            .map(|e| e.to)
            .collect();
        edges.retain(|edge| edge.from != node && edge.to != node);
        for &from in &inputs {
            for &to in &outputs {
                if !edges.iter().any(|edge| edge.from == from && edge.to == to) {
                    edges.push(honeydew_audio::fx_chain::FxEdge { from, to });
                }
            }
        }
    }
    for &node in nodes {
        rack.remove(node);
    }
    set_audio_edges(rack, chain, &edges);
}

/// Reads valid saved node positions; malformed coordinates are ignored.
pub fn graph_positions(blob: Option<&[u8]>) -> Vec<NodePosition> {
    let Some(bytes) = blob.and_then(|blob| payload(blob, LAYOUT_TAG, 12)) else {
        return Vec::new();
    };
    bytes
        .chunks_exact(12)
        .filter_map(|entry| {
            let instance_id = i32::from_le_bytes(entry[..4].try_into().ok()?);
            let x = f32::from_le_bytes(entry[4..8].try_into().ok()?);
            let y = f32::from_le_bytes(entry[8..12].try_into().ok()?);
            // INPUT (0) and OUTPUT (-1) keep their places too, as the effects do.
            (instance_id >= -1 && x.is_finite() && y.is_finite()).then_some(NodePosition {
                instance_id,
                x: x.clamp(0.0, 1.0),
                y: y.clamp(0.0, 1.0),
            })
        })
        .collect()
}

/// Whether a Patcher has saved anything to this chain (its wires, layout, or added modules). Such a chain plays only
/// the wires it has, so none means silence, never a serial route. A chain with none of these is an older project's,
/// which plays serially.
pub fn patcher_used(blob: Option<&[u8]>) -> bool {
    blob.is_some_and(|blob| {
        [GRAPH_TAG, LAYOUT_TAG, MIDI_TAG, NODE_TAG]
            .iter()
            .any(|tag| blob.windows(4).any(|window| window == *tag))
    })
}

/// Writes the chain's trailers. An empty graph is written only when `explicit`: a saved graph with no wires is silent.
fn store_graph_and_positions(
    blob: &mut Option<Vec<u8>>,
    edges: &[honeydew_audio::fx_chain::FxEdge],
    positions: &[NodePosition],
    midi_edges: &[honeydew_audio::fx_chain::FxEdge],
    nodes: &[i32],
    explicit: bool,
    gains: &[(i32, i32, f32)],
) {
    let data = blob.get_or_insert_with(Vec::new);
    strip_app_trailers(data);
    let nodes = &nodes[..nodes.len().min(usize::from(u16::MAX))];
    if !nodes.is_empty() {
        data.extend_from_slice(NODE_TAG);
        data.extend_from_slice(&(nodes.len() as u16).to_le_bytes());
        for id in nodes {
            data.extend_from_slice(&id.to_le_bytes());
        }
    }
    let positions = &positions[..positions.len().min(usize::from(u16::MAX))];
    if !positions.is_empty() {
        data.extend_from_slice(LAYOUT_TAG);
        data.extend_from_slice(&(positions.len() as u16).to_le_bytes());
        for position in positions {
            data.extend_from_slice(&position.instance_id.to_le_bytes());
            data.extend_from_slice(&position.x.clamp(0.0, 1.0).to_le_bytes());
            data.extend_from_slice(&position.y.clamp(0.0, 1.0).to_le_bytes());
        }
    }
    let midi_edges = &midi_edges[..midi_edges.len().min(usize::from(u16::MAX))];
    if !midi_edges.is_empty() {
        data.extend_from_slice(MIDI_TAG);
        data.extend_from_slice(&(midi_edges.len() as u16).to_le_bytes());
        for edge in midi_edges {
            data.extend_from_slice(&edge.from.to_le_bytes());
            data.extend_from_slice(&edge.to.to_le_bytes());
        }
    }
    let edges = &edges[..edges.len().min(usize::from(u16::MAX))];
    if !edges.is_empty() || explicit {
        data.extend_from_slice(GRAPH_TAG);
        data.extend_from_slice(&(edges.len() as u16).to_le_bytes());
        for edge in edges {
            data.extend_from_slice(&edge.from.to_le_bytes());
            data.extend_from_slice(&edge.to.to_le_bytes());
        }
    }
    // Only the strengths of wires still saved, audio or MIDI, and only those set away from 1.0.
    let gains: Vec<_> = gains
        .iter()
        .filter(|(from, to, gain)| {
            *gain != 1.0
                && edges
                    .iter()
                    .chain(midi_edges)
                    .any(|edge| edge.from == *from && edge.to == *to)
        })
        .take(usize::from(u16::MAX))
        .collect();
    if !gains.is_empty() {
        data.extend_from_slice(WIRE_TAG);
        data.extend_from_slice(&(gains.len() as u16).to_le_bytes());
        for (from, to, gain) in gains {
            data.extend_from_slice(&from.to_le_bytes());
            data.extend_from_slice(&to.to_le_bytes());
            data.extend_from_slice(&gain.clamp(0.0, 2.0).to_le_bytes());
        }
    }
}

/// Writes graph wiring without changing the module's existing CSTM payload or node layout.
pub fn store_graph(blob: &mut Option<Vec<u8>>, edges: &[honeydew_audio::fx_chain::FxEdge]) {
    let positions = graph_positions(blob.as_deref());
    let midi_edges = midi_graph(blob.as_deref());
    let nodes = patcher_midi(blob.as_deref());
    let gains = wire_gains(blob.as_deref());
    // Wires written here are the Patcher's: removing them all saves an empty, silent graph.
    store_graph_and_positions(blob, edges, &positions, &midi_edges, &nodes, true, &gains);
}

/// Persists free node positions with the current wiring and without touching the original CSTM payload.
pub fn store_graph_positions(blob: &mut Option<Vec<u8>>, positions: &[NodePosition]) {
    let edges = graph(blob.as_deref());
    let midi_edges = midi_graph(blob.as_deref());
    let nodes = patcher_midi(blob.as_deref());
    let explicit = patcher_used(blob.as_deref());
    let gains = wire_gains(blob.as_deref());
    store_graph_and_positions(
        blob,
        &edges,
        positions,
        &midi_edges,
        &nodes,
        explicit,
        &gains,
    );
}

/// Sets the strength of audio wire `from` → `to` of the chain's graph (1.0 is the wire as it is). The other wires,
/// positions and MIDI wires are kept.
pub fn store_wire_gain(blob: &mut Option<Vec<u8>>, from: i32, to: i32, gain: f32) {
    let edges = graph(blob.as_deref());
    let positions = graph_positions(blob.as_deref());
    let midi_edges = midi_graph(blob.as_deref());
    let nodes = patcher_midi(blob.as_deref());
    let explicit = patcher_used(blob.as_deref());
    let mut gains = wire_gains(blob.as_deref());
    gains.retain(|(f, t, _)| (*f, *t) != (from, to));
    gains.push((from, to, gain));
    store_graph_and_positions(
        blob,
        &edges,
        &positions,
        &midi_edges,
        &nodes,
        explicit,
        &gains,
    );
}

/// Writes Patcher MIDI edges without touching saved audio wires or node positions.
pub fn store_midi_graph(
    blob: &mut Option<Vec<u8>>,
    midi_edges: &[honeydew_audio::fx_chain::FxEdge],
) {
    let edges = graph(blob.as_deref());
    let positions = graph_positions(blob.as_deref());
    let nodes = patcher_midi(blob.as_deref());
    let explicit = patcher_used(blob.as_deref());
    let gains = wire_gains(blob.as_deref());
    store_graph_and_positions(
        blob, &edges, &positions, midi_edges, &nodes, explicit, &gains,
    );
}

/// The instrument and note effect ids a Patcher added to this chain, in the order they were added. A rack's own
/// instruments and note effects on the same pad are not among them.
pub fn patcher_midi(blob: Option<&[u8]>) -> Vec<i32> {
    let Some(bytes) = blob.and_then(|blob| payload(blob, NODE_TAG, 4)) else {
        return Vec::new();
    };
    bytes
        .chunks_exact(4)
        .map(|id| i32::from_le_bytes(id.try_into().expect("four bytes")))
        .collect()
}

/// Whether a module of this type is a Patcher's MIDI node: an instrument or a note effect.
pub fn is_midi_type(type_id: u16) -> bool {
    params::module_spec(type_id)
        .is_some_and(|spec| matches!(spec.role, Role::NoteEffect | Role::Instrument))
}

/// Records that the Patcher of FX Chain `chain` added the module `id` (an instrument or note effect), so that the
/// canvas shows it and no rack module of the same pad.
pub fn hold_patcher_midi(rack: &mut Rack, chain: i32, id: i32) {
    let Some(module) = rack.get_mut(chain) else {
        return;
    };
    let blob = &mut module.file.custom_data;
    let mut nodes = patcher_midi(blob.as_deref());
    if nodes.contains(&id) {
        return;
    }
    nodes.push(id);
    let edges = graph(blob.as_deref());
    let positions = graph_positions(blob.as_deref());
    let midi_edges = midi_graph(blob.as_deref());
    let explicit = patcher_used(blob.as_deref());
    let gains = wire_gains(blob.as_deref());
    store_graph_and_positions(
        blob,
        &edges,
        &positions,
        &midi_edges,
        &nodes,
        explicit,
        &gains,
    );
}

/// The direct nodes held by `chain`, treating a nested FX Chain and its own contents as one parent-graph node.
pub fn graph_members(rack: &Rack, chain: i32) -> Vec<i32> {
    let Some((_, held)) = rack.chains_held().into_iter().find(|(id, _)| *id == chain) else {
        return Vec::new();
    };
    let mut nodes = Vec::new();
    let mut at = 0;
    while at < held.len() {
        let id = held[at];
        nodes.push(id);
        at += 1;
        if let Some(module) = rack.get(id).filter(|module| module.type_id == FX_CHAIN) {
            at += holds(module).min(held.len() - at);
        }
    }
    nodes
}

/// The non-audio nodes a Patcher MIDI canvas shows: the instruments and note effects its own Add Module added
/// ([`hold_patcher_midi`]), that are still in the rack.
pub fn midi_nodes(rack: &Rack, chain: i32) -> Vec<i32> {
    let Some(blob) = rack
        .get(chain)
        .map(|module| module.file.custom_data.clone())
    else {
        return Vec::new();
    };
    patcher_midi(blob.as_deref())
        .into_iter()
        .filter(|id| {
            rack.get(*id)
                .is_some_and(|module| is_midi_type(module.type_id))
        })
        .collect()
}

/// All canvas nodes of `chain`, in rack order: held audio nodes plus its rack's instruments/note effects.
pub fn patcher_nodes(rack: &Rack, chain: i32) -> Vec<i32> {
    let mut nodes = graph_members(rack, chain);
    nodes.extend(midi_nodes(rack, chain));
    nodes
}

/// Whether `id` is a MIDI/note node rather than an audio effect node.
pub fn is_midi_node(rack: &Rack, chain: i32, id: i32) -> bool {
    midi_nodes(rack, chain).contains(&id)
}

/// What a module inserted joins ([`Rack::insert_held`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joins {
    /// No chain (`Add Module` at the end).
    Nothing,
    /// The chains that hold the module with this id (`Insert above`, `Replace`, a paste after the first module).
    Holding(i32),
    /// Those, and the module with this id when it is a chain (`Insert below` a chain's card, adding into it).
    HoldingOrIn(i32),
}

/// The effects chain module `m` says it holds ([`fx_chain::holds`]).
fn holds(m: &ModuleInstance) -> usize {
    fx_chain::holds(m.params.get(HOLDS).copied().unwrap_or(0.0))
}

fn set_holds(m: &mut ModuleInstance, n: usize) {
    if m.params.len() <= HOLDS {
        m.params.resize(HOLDS + 1, 0.0);
    }
    m.params[HOLDS] = fx_chain::holds_value(n);
}

/// The chains of `fx` (a rack's audio effects) in `run` and what each holds, into `out`, as the engine runs them.
fn walk(fx: &[&ModuleInstance], run: Range<usize>, out: &mut Held) {
    let mut at = run.start;
    while at < run.end {
        let m = fx[at];
        if m.type_id != FX_CHAIN {
            at += 1;
            continue;
        }
        let inner = at + 1..(at + 1 + holds(m)).min(run.end);
        let members = fx[inner.clone()].iter().map(|m| m.instance_id).collect();
        out.push((m.instance_id, members));
        walk(fx, inner.clone(), out);
        at = inner.end;
    }
}

/// The held structure of `modules` among themselves, in their order (a clipboard's, a rack preset's): each chain's
/// index and its effects' indices.
pub fn batch_held(modules: &[ModuleInstance]) -> Vec<(usize, Vec<usize>)> {
    let fx: Vec<(usize, &ModuleInstance)> = (modules.iter().enumerate())
        .filter(|(_, m)| audio_effect(m.type_id))
        .collect();
    let refs: Vec<&ModuleInstance> = fx.iter().map(|(_, m)| *m).collect();
    let mut held = Held::new();
    walk(&refs, 0..refs.len(), &mut held);
    let index = |id: i32| {
        fx.iter()
            .find(|(_, m)| m.instance_id == id)
            .map(|(i, _)| *i)
    };
    held.into_iter()
        .filter_map(|(c, members)| {
            Some((index(c)?, members.into_iter().filter_map(&index).collect()))
        })
        .collect()
}

impl Rack {
    /// The audio effects of rack `pad`, in order.
    fn effects(&self, pad: Option<u32>) -> Vec<&ModuleInstance> {
        self.chain(pad)
            .filter(|m| audio_effect(m.type_id))
            .collect()
    }

    /// Every chain of every rack (the channel's, each drum pad's) and what it holds, as the engine runs them.
    pub fn chains_held(&self) -> Held {
        let mut pads: Vec<Option<u32>> = Vec::new();
        for m in &self.modules {
            if m.type_id == FX_CHAIN && !pads.contains(&m.pad) {
                pads.push(m.pad);
            }
        }
        let mut held = Held::new();
        for pad in pads {
            let fx = self.effects(pad);
            walk(&fx, 0..fx.len(), &mut held);
        }
        held
    }

    /// Sets each chain of `held` to hold the effects listed for it that are after it, up to the last of them (any effect
    /// between goes in too: a chain holds a run). A chain or an effect no longer in the rack is skipped; a chain not in
    /// `held` keeps its count.
    pub fn rehold(&mut self, held: &Held) {
        for (chain, members) in held {
            let Some(pad) = self.get(*chain).map(|m| m.pad) else {
                continue;
            };
            let ids: Vec<i32> = self.effects(pad).iter().map(|m| m.instance_id).collect();
            let at = |id: &i32| ids.iter().position(|i| i == id);
            let Some(p) = at(chain) else {
                continue;
            };
            let n = (members.iter().filter_map(at))
                .filter(|&q| q > p)
                .map(|q| q - p)
                .max()
                .unwrap_or(0);
            if let Some(m) = self.get_mut(*chain)
                && holds(m) != n
            {
                set_holds(m, n);
            }
        }
    }

    /// The rack index of the last module chain `id` holds, or its own when it holds none (or is no chain): where an
    /// effect added into it goes after.
    pub fn chain_end(&self, id: i32) -> Option<usize> {
        let held = self.chains_held();
        let last = (held.iter().find(|(c, _)| *c == id)).and_then(|(_, m)| m.last().copied());
        self.index_of(last.unwrap_or(id))
    }

    /// Moves effect `id` into `chain`, appending it after that chain's last node and joining its containing chains.
    /// `false` for a missing/non-chain target, a non-effect, a cycle, or a module already in that chain.
    pub fn move_into_chain(&mut self, id: i32, chain: i32) -> bool {
        let Some(module) = self.get(id) else {
            return false;
        };
        let Some(target) = self.get(chain) else {
            return false;
        };
        if !audio_effect(module.type_id)
            || module.type_id == FX_CHAIN
            || target.type_id != FX_CHAIN
            || module.pad != target.pad
            || id == chain
        {
            return false;
        }
        let mut held = self.chains_held();
        if held
            .iter()
            .find(|(parent, _)| *parent == chain)
            .is_some_and(|(_, members)| members.contains(&id))
        {
            return false;
        }
        let source_ends: Vec<usize> = held
            .iter()
            .filter(|(_, members)| members.contains(&id))
            .filter_map(|(parent, _)| self.chain_end(*parent))
            .collect();
        let Some(from) = self.index_of(id) else {
            return false;
        };
        let module = self.modules.remove(from);
        let at = source_ends
            .into_iter()
            .max()
            .map_or(from.min(self.modules.len()), |end| {
                (end + 1)
                    .saturating_sub(usize::from(from <= end))
                    .min(self.modules.len())
            });
        self.modules.insert(at, module);
        for (_, members) in &mut held {
            members.retain(|&member| member != id);
        }
        self.rehold(&held);

        let Some(end) = self.chain_end(chain) else {
            return false;
        };
        let Some(from) = self.index_of(id) else {
            return false;
        };
        let destination = (end + 1).saturating_sub(usize::from(from <= end));
        let module = self.modules.remove(from);
        self.modules.insert(destination, module);
        let mut held = self.chains_held();
        for (parent, members) in &mut held {
            if *parent == chain || members.contains(&chain) {
                members.push(id);
            }
        }
        self.rehold(&held);
        true
    }

    /// Inserts module `type_id` at rack index `index` as [`Self::insert`] does, and an audio effect joins the chains
    /// `joins` names; every chain keeps the effects it held. Its instance id.
    pub fn insert_held(&mut self, index: usize, type_id: u16, joins: Joins) -> i32 {
        let held = self.chains_held();
        let id = self.insert(index, type_id);
        self.join_chains(held, id, joins);
        id
    }

    /// Module `id`, just put in the rack, joins the chains of `held` (the rack's before) that `joins` names, if it is an
    /// audio effect, and every chain holds its effects again.
    pub fn join_chains(&mut self, mut held: Held, id: i32, joins: Joins) {
        let effect = self.get(id).is_some_and(|m| audio_effect(m.type_id));
        let (anchor, or_in) = match joins {
            Joins::Nothing => (None, false),
            Joins::Holding(a) => (Some(a), false),
            Joins::HoldingOrIn(a) => (Some(a), true),
        };
        if let (true, Some(anchor)) = (effect, anchor) {
            for (chain, members) in &mut held {
                if members.contains(&anchor) || (or_in && *chain == anchor) {
                    members.push(id);
                }
            }
        }
        self.rehold(&held);
    }

    /// The modules pasted from `batch` (each one's new id, `None` where it was skipped) hold among themselves what they
    /// held there ([`batch_held`]); the rack's other chains keep theirs.
    pub fn hold_batch(&mut self, batch: &[ModuleInstance], ids: &[Option<i32>]) {
        let mut held = self.chains_held();
        for (chain_index, member_indices) in batch_held(batch) {
            let Some(Some(chain_id)) = ids.get(chain_index).copied() else {
                continue;
            };
            let members: Vec<i32> = member_indices
                .iter()
                .filter_map(|&i| ids.get(i).copied().flatten())
                .collect();
            let remap = |id: i32| {
                batch.iter().enumerate().find_map(|(index, module)| {
                    (module.instance_id == id)
                        .then(|| ids.get(index).copied().flatten())
                        .flatten()
                })
            };
            let custom_data = batch[chain_index].file.custom_data.as_deref();
            let mapped_edges: Vec<_> = graph(custom_data)
                .into_iter()
                .filter_map(|edge| {
                    Some(honeydew_audio::fx_chain::FxEdge {
                        from: if edge.from == 0 { 0 } else { remap(edge.from)? },
                        to: if edge.to == -1 { -1 } else { remap(edge.to)? },
                    })
                })
                .collect();
            let mapped_midi: Vec<_> = midi_graph(custom_data)
                .into_iter()
                .filter_map(|edge| {
                    Some(honeydew_audio::fx_chain::FxEdge {
                        from: if edge.from == 0 { 0 } else { remap(edge.from)? },
                        to: if edge.to == -1 { -1 } else { remap(edge.to)? },
                    })
                })
                .collect();
            let mapped_positions: Vec<_> = graph_positions(custom_data)
                .into_iter()
                .filter_map(|position| {
                    // INPUT and OUTPUT keep their ids; an effect takes its copy's.
                    let instance_id = match position.instance_id {
                        id if id <= 0 => id,
                        id => remap(id)?,
                    };
                    Some(NodePosition {
                        instance_id,
                        ..position
                    })
                })
                .collect();
            let mapped_nodes: Vec<i32> = patcher_midi(custom_data)
                .into_iter()
                .filter_map(remap)
                .collect();
            // A copied chain with no wires stays silent, as its source is.
            let explicit = patcher_used(custom_data);
            let mapped_gains: Vec<_> = wire_gains(custom_data)
                .into_iter()
                .filter_map(|(from, to, gain)| {
                    let from = if from == 0 { 0 } else { remap(from)? };
                    let to = if to == -1 { -1 } else { remap(to)? };
                    Some((from, to, gain))
                })
                .collect();
            if let Some(module) = self.get_mut(chain_id) {
                store_graph_and_positions(
                    &mut module.file.custom_data,
                    &mapped_edges,
                    &mapped_positions,
                    &mapped_midi,
                    &mapped_nodes,
                    explicit,
                    &mapped_gains,
                );
            }
            held.retain(|(c, _)| *c != chain_id);
            held.push((chain_id, members));
        }
        self.rehold(&held);
    }

    /// A chain module just pasted holds nothing until [`Self::hold_batch`] says what it holds: its copied count would
    /// take whatever effects are under it here.
    pub fn empty_chain(&mut self, id: i32) {
        if let Some(m) = self.get_mut(id).filter(|m| m.type_id == FX_CHAIN) {
            set_holds(m, 0);
        }
    }

    /// Removes module `id` (`None` when absent): every chain keeps the other effects it held.
    pub fn remove(&mut self, instance_id: i32) -> Option<ModuleInstance> {
        let held = self.chains_held();
        let index = self.index_of(instance_id)?;
        let module = self.modules.remove(index);
        self.rehold(&held);
        Some(module)
    }

    /// Deletes Patcher (FX Chain) `id` with everything it holds: the effects after it that it holds, nested chains and
    /// their contents included. A Patcher is not one-way processing, so its inside goes with it. Any other module is
    /// removed as [`Rack::remove`] does. `None` when absent.
    pub fn remove_chain(&mut self, instance_id: i32) -> Option<ModuleInstance> {
        let module = self.get(instance_id)?;
        if module.type_id != FX_CHAIN {
            return self.remove(instance_id);
        }
        let pad = module.pad;
        let fx = self.effects(pad);
        let at = fx.iter().position(|m| m.instance_id == instance_id)?;
        let end = (at + 1 + holds(fx[at])).min(fx.len());
        let mut gone: Vec<i32> = fx[at + 1..end].iter().map(|m| m.instance_id).collect();
        gone.push(instance_id);
        let mut removed = None;
        for id in gone {
            let module = self.remove(id);
            if id == instance_id {
                removed = module;
            }
        }
        removed
    }

    /// `Move up` (`up`) or `Move down` of module `id` in its own rack, a chain with the effects it holds: a step into or
    /// out of a chain at its edges, else a swap with the module past it (module doc). False when it is first (last)
    /// there, held by no chain it could leave, or absent.
    pub fn step(&mut self, id: i32, up: bool) -> bool {
        let Some(pad) = self.get(id).map(|m| m.pad) else {
            return false;
        };
        let mut held = self.chains_held();
        let mut seq: Vec<i32> = self.chain(pad).map(|m| m.instance_id).collect();
        let effect = |rack: &Rack, i: i32| rack.get(i).is_some_and(|m| audio_effect(m.type_id));
        let place = |seq: &[i32], i: i32| seq.iter().position(|&s| s == i);
        let Some(a) = place(&seq, id) else {
            return false;
        };
        // The block that moves: the module, and what it holds when it is a chain.
        let own = (held.iter().find(|(c, _)| *c == id)).map_or(&[][..], |(_, m)| &m[..]);
        let b = (own.last().and_then(|&l| place(&seq, l))).map_or(a, |b| b.max(a));
        let block: Vec<i32> = (seq[a..=b].iter().copied())
            .filter(|&i| effect(self, i))
            .collect();
        if up {
            let Some(&above) = a.checked_sub(1).and_then(|i| seq.get(i)) else {
                return false;
            };
            if effect(self, id) && effect(self, above) {
                // Up past a chain's bottom (or an empty chain just above): the card goes over the whole chain, out of
                // it. A reorder never puts a card into a chain, so the Patcher's own nodes are not changed by it.
                let over = (held.iter())
                    .filter(|(c, m)| *c != id && !m.contains(&id))
                    .filter(|(c, m)| m.last() == Some(&above) || (*c == above && m.is_empty()))
                    .map(|(c, _)| *c)
                    .min_by_key(|&c| place(&seq, c));
                if let Some(at) = over.and_then(|chain| place(&seq, chain)) {
                    let mut next: Vec<i32> = seq[..at].to_vec();
                    next.extend_from_slice(&seq[a..=b]);
                    next.extend_from_slice(&seq[at..a]);
                    next.extend_from_slice(&seq[b + 1..]);
                    for (_, m) in &mut held {
                        m.retain(|i| !block.contains(i));
                    }
                    self.reorder(pad, &next);
                    self.rehold(&held);
                    return true;
                }
            }
            // Past it, the module above goes under the block (a chain above it, whose top it was, no longer holds it).
            let moved = seq.remove(a - 1);
            seq.insert(b, moved);
        } else {
            if effect(self, id) {
                // Out at the bottom: the innermost chain whose last effect is the block's.
                let last = block.last().copied();
                let leaves = (held.iter())
                    .filter(|(c, m)| *c != id && m.contains(&id) && m.last().copied() == last)
                    .map(|(c, _)| *c)
                    .max_by_key(|&c| place(&seq, c));
                if let Some(chain) = leaves {
                    for (c, m) in &mut held {
                        if *c == chain {
                            m.retain(|i| !block.contains(i));
                        }
                    }
                    self.rehold(&held);
                    return true;
                }
            }
            let Some(&below) = seq.get(b + 1) else {
                return false;
            };
            // Past it, the module below goes over the block. A chain below is passed whole, with the effects it holds,
            // so the block lands after the chain, never in it.
            let end = (held.iter())
                .find(|(c, _)| *c == below)
                .and_then(|(_, m)| m.iter().filter_map(|&i| place(&seq, i)).max())
                .unwrap_or(b + 1)
                .max(b + 1);
            let mut next: Vec<i32> = seq[..a].to_vec();
            next.extend_from_slice(&seq[b + 1..=end]);
            next.extend_from_slice(&seq[a..=b]);
            next.extend_from_slice(&seq[end + 1..]);
            seq = next;
        }
        self.reorder(pad, &seq);
        self.rehold(&held);
        true
    }

    /// Puts rack `pad`'s modules in the order `seq` (their ids), in the places its modules had among the others'.
    fn reorder(&mut self, pad: Option<u32>, seq: &[i32]) {
        let ours: Vec<bool> = self.modules.iter().map(|m| m.pad == pad).collect();
        let mut taken: Vec<Option<ModuleInstance>> = std::mem::take(&mut self.modules)
            .into_iter()
            .map(Some)
            .collect();
        let index: HashMap<i32, usize> = (taken.iter().enumerate())
            .filter_map(|(i, m)| Some((m.as_ref()?.instance_id, i)))
            .collect();
        let mut next = seq.iter();
        let mut out = Vec::with_capacity(taken.len());
        for (i, mine) in ours.iter().enumerate() {
            let from = match mine {
                true => next
                    .next()
                    .and_then(|id| index.get(id).copied())
                    .unwrap_or(i),
                false => i,
            };
            out.extend(taken[from].take());
        }
        // Anything `seq` left out stays (it never does).
        out.extend(taken.into_iter().flatten());
        self.modules = out;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rack of `types` (an FX Chain holding `holds[i]` where given), and their ids.
    fn rack(types: &[(u16, usize)]) -> (Rack, Vec<i32>) {
        let mut rack = Rack::default();
        let ids = types
            .iter()
            .map(|&(t, n)| {
                let id = rack.add(t);
                if t == FX_CHAIN {
                    set_holds(rack.get_mut(id).unwrap(), n);
                }
                id
            })
            .collect();
        (rack, ids)
    }

    fn order(rack: &Rack) -> Vec<i32> {
        rack.modules.iter().map(|m| m.instance_id).collect()
    }

    fn held_by(rack: &Rack, chain: i32) -> Vec<i32> {
        (rack.chains_held().into_iter())
            .find(|(c, _)| *c == chain)
            .map(|(_, m)| m)
            .unwrap_or_default()
    }

    // 9 Chorus, 11 Compressor, 13 Distortion, 0 MiniSynth (an instrument).
    const FX: [u16; 3] = [9, 11, 13];

    #[test]
    fn a_card_stepped_up_past_a_chain_goes_over_it_and_is_not_joined() {
        let (mut r, ids) = rack(&[(FX_CHAIN, 1), (FX[0], 0), (FX[1], 0)]);
        let (chain, a, b) = (ids[0], ids[1], ids[2]);
        assert_eq!(held_by(&r, chain), [a]);
        // Up from under the chain's last effect: over the chain, not into it.
        assert!(r.step(b, true));
        assert_eq!(
            (order(&r), held_by(&r, chain)),
            (vec![b, chain, a], vec![a])
        );
        // The top one cannot go up.
        assert!(!r.step(b, true));
        // The last one down: out of the chain, in place; then nothing under it.
        assert!(r.step(a, false));
        assert_eq!((order(&r), held_by(&r, chain)), (vec![b, chain, a], vec![]));
        assert!(!r.step(a, false));
    }

    #[test]
    fn a_card_stepped_down_onto_a_chain_goes_in_at_its_top_and_an_empty_one_is_joined_from_under() {
        let (mut r, ids) = rack(&[(FX[0], 0), (FX_CHAIN, 1), (FX[1], 0)]);
        let (a, chain, b) = (ids[0], ids[1], ids[2]);
        assert!(r.step(a, false));
        assert_eq!(
            (order(&r), held_by(&r, chain)),
            (vec![chain, b, a], vec![b])
        );
        // An empty chain: a step down passes it, a step up from just under it goes in.
        let (mut r, ids) = rack(&[(FX[0], 0), (FX_CHAIN, 0)]);
        let (a, chain) = (ids[0], ids[1]);
        assert!(r.step(a, false));
        assert_eq!((order(&r), held_by(&r, chain)), (vec![chain, a], vec![]));
        assert!(r.step(a, true));
        assert_eq!((order(&r), held_by(&r, chain)), (vec![a, chain], vec![]));
    }

    #[test]
    fn a_chains_card_carries_its_effects() {
        let (mut r, ids) = rack(&[(FX[0], 0), (FX_CHAIN, 2), (FX[1], 0), (FX[2], 0), (0, 0)]);
        let (a, chain, b, c, synth) = (ids[0], ids[1], ids[2], ids[3], ids[4]);
        assert!(r.step(chain, true));
        assert_eq!(order(&r), [chain, b, c, a, synth]);
        assert_eq!(held_by(&r, chain), [b, c]);
        assert!(r.step(chain, false));
        assert!(
            r.step(chain, false),
            "past the instrument, which is no effect"
        );
        assert_eq!(order(&r), [a, synth, chain, b, c]);
        assert_eq!(held_by(&r, chain), [b, c]);
    }

    #[test]
    fn nested_chains_are_left_innermost_first_and_joined_outermost_first() {
        let (mut r, ids) = rack(&[
            (FX_CHAIN, 3),
            (FX[0], 0),
            (FX_CHAIN, 1),
            (FX[1], 0),
            (FX[2], 0),
        ]);
        let (outer, a, inner, b, c) = (ids[0], ids[1], ids[2], ids[3], ids[4]);
        assert_eq!(
            (held_by(&r, outer), held_by(&r, inner)),
            (vec![a, inner, b], vec![b])
        );
        assert_eq!(graph_members(&r, outer), [a, inner]);
        assert_eq!(graph_members(&r, inner), [b]);
        // Up past the chains' bottom: over the outermost chain that ends there, never into one.
        assert!(r.step(c, true));
        assert_eq!(
            (order(&r), held_by(&r, outer), held_by(&r, inner)),
            (vec![c, outer, a, inner, b], vec![a, inner, b], vec![b])
        );
        // Down again: back past the chain, still outside it.
        assert!(r.step(c, false));
        assert_eq!(
            (order(&r), held_by(&r, outer), held_by(&r, inner)),
            (vec![outer, a, inner, b, c], vec![a, inner, b], vec![b])
        );
    }

    #[test]
    fn dropping_an_effect_on_a_chain_moves_it_inside_and_updates_ancestors() {
        let (mut r, ids) = rack(&[
            (FX_CHAIN, 4),
            (FX_CHAIN, 1),
            (FX[0], 0),
            (FX[1], 0),
            (FX[2], 0),
            (FX[0], 0),
        ]);
        let (outer, inner, held, after_a, after_b, move_me) =
            (ids[0], ids[1], ids[2], ids[3], ids[4], ids[5]);
        assert!(r.move_into_chain(move_me, inner));
        assert_eq!(order(&r), [outer, inner, held, move_me, after_a, after_b]);
        assert_eq!(held_by(&r, inner), [held, move_me]);
        assert_eq!(held_by(&r, outer), [inner, held, move_me, after_a, after_b]);
        assert!(
            r.move_into_chain(after_b, inner),
            "move out of a containing chain"
        );
        assert_eq!(graph_members(&r, inner), [held, move_me, after_b]);
        assert_eq!(graph_members(&r, outer), [inner, after_a]);
        assert!(!r.move_into_chain(move_me, inner), "already held");
        assert!(
            !r.move_into_chain(move_me, after_a),
            "target is not a chain"
        );
        assert!(!r.move_into_chain(held, 999), "missing target");
    }

    #[test]
    fn an_insert_next_to_a_held_effect_joins_and_a_removal_leaves() {
        let (mut r, ids) = rack(&[(FX_CHAIN, 1), (FX[0], 0), (FX[1], 0)]);
        let (chain, a, b) = (ids[0], ids[1], ids[2]);
        // Under the chain's card: in at the top.
        let top = r.insert_held(1, FX[2], Joins::HoldingOrIn(chain));
        assert_eq!(held_by(&r, chain), [top, a]);
        // Into it: after its last effect.
        let end = r.chain_end(chain).unwrap() + 1;
        let last = r.insert_held(end, FX[2], Joins::HoldingOrIn(chain));
        assert_eq!(held_by(&r, chain), [top, a, last]);
        // Above an effect it does not hold, or at the end: out.
        let i = r.index_of(b).unwrap();
        r.insert_held(i, FX[2], Joins::Holding(b));
        r.insert_held(r.modules.len(), FX[2], Joins::Nothing);
        assert_eq!(held_by(&r, chain), [top, a, last]);
        // An instrument next to a held effect holds nothing, and the effects stay held.
        let i = r.index_of(a).unwrap();
        r.insert_held(i, 0, Joins::Holding(a));
        assert_eq!(held_by(&r, chain), [top, a, last]);
        // Removed: the rest stay held, and nothing slides in.
        r.remove(a);
        assert_eq!(held_by(&r, chain), [top, last]);
        // The chain removed: its effects stay, held by nothing.
        r.remove(chain);
        assert!(r.chains_held().is_empty());
        assert!(r.get(top).is_some() && r.get(last).is_some());
    }

    #[test]
    fn a_chain_without_saved_wiring_or_with_stale_or_cyclic_wiring_routes_in_series() {
        use honeydew_audio::fx_chain::{FxEdge, graph_order};
        // No wiring saved (an older project), or a malformed blob: no edges, so the chain plays in series.
        assert!(graph(None).is_empty());
        assert!(graph(Some(&[1, 2, 3])).is_empty());
        let members = [5, 6];
        // A wire to a node since removed (stale), and a cycle: neither validates, so the engine falls back to series.
        let stale = [FxEdge { from: 0, to: 5 }, FxEdge { from: 5, to: 99 }];
        assert_eq!(graph_order(&members, &stale), None);
        let cycle = [
            FxEdge { from: 0, to: 5 },
            FxEdge { from: 5, to: 6 },
            FxEdge { from: 6, to: 5 },
        ];
        assert_eq!(graph_order(&members, &cycle), None);
        // A valid wiring of the same members orders them.
        let valid = [FxEdge { from: 0, to: 6 }, FxEdge { from: 6, to: 5 }];
        assert_eq!(graph_order(&members, &valid), Some(vec![6, 5]));
    }

    #[test]
    fn graph_storage_round_trips_without_losing_other_cstm() {
        let edges = [
            honeydew_audio::fx_chain::FxEdge { from: 0, to: 101 },
            honeydew_audio::fx_chain::FxEdge { from: 101, to: -1 },
        ];
        let midi_edges = [
            honeydew_audio::fx_chain::FxEdge { from: 0, to: 501 },
            honeydew_audio::fx_chain::FxEdge { from: 501, to: -1 },
        ];
        let mut blob = Some(vec![1, 2, 3, 4]);
        store_graph(&mut blob, &edges);
        store_midi_graph(&mut blob, &midi_edges);
        let saved = blob.clone().unwrap();
        assert_eq!(&saved[..4], &[1, 2, 3, 4]);
        assert_eq!(graph(blob.as_deref()), edges.to_vec());
        assert_eq!(midi_graph(blob.as_deref()), midi_edges.to_vec());
        let positions = [NodePosition {
            instance_id: 101,
            x: 0.25,
            y: 0.75,
        }];
        store_graph_positions(&mut blob, &positions);
        assert_eq!(graph(blob.as_deref()), edges.to_vec());
        assert_eq!(graph_positions(blob.as_deref()), positions.to_vec());
        assert_eq!(midi_graph(blob.as_deref()), midi_edges.to_vec());
        store_graph(&mut blob, &[]);
        assert!(graph(blob.as_deref()).is_empty());
        assert_eq!(midi_graph(blob.as_deref()), midi_edges.to_vec());
        assert_eq!(graph_positions(blob.as_deref()), positions.to_vec());
        assert!(blob.unwrap().starts_with(&[1, 2, 3, 4]));
        assert!(graph(Some(b"HFXG\x04\x00")).is_empty());
    }

    #[test]
    fn a_saved_graph_with_no_wires_is_silent_while_a_legacy_chain_is_serial() {
        // A chain that never had a graph routes serially, as an old project does.
        let mut legacy = Some(vec![1, 2, 3, 4]);
        assert!(!patcher_used(legacy.as_deref()));
        // Removing every wire saves the empty graph, which stays: the chain is silent.
        store_graph(&mut legacy, &[]);
        assert!(patcher_used(legacy.as_deref()));
        assert!(graph(legacy.as_deref()).is_empty());
        // Moving a node keeps the empty graph as it is.
        let positions = [NodePosition {
            instance_id: 7,
            x: 0.5,
            y: 0.5,
        }];
        store_graph_positions(&mut legacy, &positions);
        assert!(patcher_used(legacy.as_deref()));
    }

    #[test]
    fn a_pasted_batch_remaps_patcher_node_ids() {
        let (mut source, source_ids) = rack(&[(FX_CHAIN, 2), (FX[0], 0), (FX[1], 0)]);
        let wires = [
            honeydew_audio::fx_chain::FxEdge {
                from: 0,
                to: source_ids[1],
            },
            honeydew_audio::fx_chain::FxEdge {
                from: source_ids[1],
                to: source_ids[2],
            },
            honeydew_audio::fx_chain::FxEdge {
                from: source_ids[2],
                to: -1,
            },
        ];
        store_graph(
            &mut source.get_mut(source_ids[0]).unwrap().file.custom_data,
            &wires,
        );
        store_midi_graph(
            &mut source.get_mut(source_ids[0]).unwrap().file.custom_data,
            &[honeydew_audio::fx_chain::FxEdge {
                from: 0,
                to: source_ids[1],
            }],
        );
        let positions = [
            NodePosition {
                instance_id: source_ids[1],
                x: 0.3,
                y: 0.2,
            },
            NodePosition {
                instance_id: source_ids[2],
                x: 0.7,
                y: 0.6,
            },
        ];
        store_graph_positions(
            &mut source.get_mut(source_ids[0]).unwrap().file.custom_data,
            &positions,
        );
        let mut target = Rack::default();
        let new_ids: Vec<_> = source
            .modules
            .iter()
            .enumerate()
            .map(|(at, m)| Some(target.insert_held(at, m.type_id, Joins::Nothing)))
            .collect();
        target.hold_batch(&source.modules, &new_ids);
        let mapped = [
            honeydew_audio::fx_chain::FxEdge {
                from: 0,
                to: new_ids[1].unwrap(),
            },
            honeydew_audio::fx_chain::FxEdge {
                from: new_ids[1].unwrap(),
                to: new_ids[2].unwrap(),
            },
            honeydew_audio::fx_chain::FxEdge {
                from: new_ids[2].unwrap(),
                to: -1,
            },
        ];
        assert_eq!(
            graph(
                target
                    .get(new_ids[0].unwrap())
                    .unwrap()
                    .file
                    .custom_data
                    .as_deref()
            ),
            mapped
        );
        assert_eq!(
            midi_graph(
                target
                    .get(new_ids[0].unwrap())
                    .unwrap()
                    .file
                    .custom_data
                    .as_deref()
            ),
            [honeydew_audio::fx_chain::FxEdge {
                from: 0,
                to: new_ids[1].unwrap(),
            }]
        );
        assert_eq!(
            graph_positions(
                target
                    .get(new_ids[0].unwrap())
                    .unwrap()
                    .file
                    .custom_data
                    .as_deref()
            ),
            vec![
                NodePosition {
                    instance_id: new_ids[1].unwrap(),
                    x: 0.3,
                    y: 0.2,
                },
                NodePosition {
                    instance_id: new_ids[2].unwrap(),
                    x: 0.7,
                    y: 0.6,
                },
            ]
        );
    }

    #[test]
    fn a_pasted_batch_holds_among_itself_what_it_held() {
        let (src, _) = rack(&[(FX_CHAIN, 1), (FX[0], 0), (FX[1], 0)]);
        assert_eq!(batch_held(&src.modules), [(0, vec![1])]);
        // Pasted under an effect that is held by nothing, over another.
        let (mut r, ids) = rack(&[(FX[2], 0), (FX[2], 0)]);
        let mut at = 1;
        let mut new = Vec::new();
        for m in &src.modules {
            let id = r.insert_held(at, m.type_id, Joins::Holding(ids[0]));
            if m.type_id == FX_CHAIN {
                set_holds(r.get_mut(id).unwrap(), 5);
                r.empty_chain(id);
            }
            new.push(Some(id));
            at += 1;
        }
        r.hold_batch(&src.modules, &new);
        assert_eq!(held_by(&r, new[0].unwrap()), [new[1].unwrap()]);
    }
}
