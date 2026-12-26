//! What the MCP tools do to the app, on the egui thread ([`HoneydewApp::control_call`]). Each tool validates all it
//! was given before it changes anything, and goes through the app's edit funnel ([`HoneydewApp::song_edited`]):
//! - notes, clips, channels and song settings make one undo step each, as the app's own edits do;
//! - racks (modules added, removed, moved), module knobs, presets, sidechains and mixer moves are not on the app's undo
//!   (the rack and presets never are), so each such MCP edit keeps what it changed, module by module, for
//!   `revert_sound_edit` ([`SoundStep`]), which takes it back only while nothing changed it since.
//!
//! While the app is in the background (no frames) every action is answered on the control thread, an export rendering
//! on a thread of its own (Android). With SETTINGS' `Allow edits` off, only reads and the transport are.

use std::collections::{HashMap, HashSet};

use honeydew_audio::device::AudioCommand;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::super::HoneydewApp;
use crate::history::Step;
use crate::params::{ParamKind, Role, menu_value, module_spec};
use crate::song::scales::{CHROMATIC, SCALES, scale_from_stored, scale_to_stored};
use crate::song::{
    Channel, ChannelKind, ChannelParams, Clip, CommonParams, Event, LaneKind, ModuleInstance, PPQ,
    Rack, Song, SynthKind,
};
use crate::ui::modules_browser::{
    self as browser, Entry, InsertAt, ModuleOrdering, Row, add_module, add_plugin,
};
use crate::ui::views::SongEdit;

pub(super) mod analyze;
mod more;
mod reach;

type Answer = Result<Value, String>;

/// How many sound edits `revert_sound_edit` can take back.
const SOUND_STEPS: usize = 64;
/// The most tracks one `apply_arrangement` writes.
const MAX_TRACKS: usize = 64;
/// The most notes one `apply_arrangement` writes, all tracks together.
const MAX_ARRANGED_NOTES: usize = 65_536;
/// The most parameter changes one `set_module_params` (or `add_module`) makes.
const MAX_PARAM_CHANGES: usize = 512;
const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// The answer to an edit while SETTINGS' `Allow edits` is off.
const READ_ONLY: &str = "Edits are turned off in Honeydew (Settings, MCP: Allow edits): you can read the song and \
drive the transport only";
/// The answer to a file action while SETTINGS' `Allow files` is off.
const NO_FILES: &str = "Saving, exporting, opening and new songs are turned off in Honeydew (Settings, MCP: Allow \
files): ask the user to turn it on, or to do it themselves";
/// The actions that write files or replace the song: only with SETTINGS' `Allow files` on (and `Allow edits`).
const FILES: [&str; 5] = [
    "save_song",
    "open_song",
    "new_song",
    "export_song",
    "save_preset",
];
/// The actions that change nothing: answered with `Allow edits` off too.
const READS: [&str; 17] = [
    "song",
    "analyze_audio",
    "get_transport",
    "instruments",
    "list_modules",
    "get_rack",
    "get_module_params",
    "instrument_params",
    "mixer",
    "get_clip",
    "list_presets",
    "get_drum_pads",
    "list_samples",
    "list_songs",
    "play",
    "stop",
    "seek",
];

/// Whether `action` changes the song (or the app's sound).
fn is_edit(action: &str) -> bool {
    !READS.contains(&action)
}

/// What a param edit changes of a module: its params, common params and sidechain.
#[derive(Clone, Debug, PartialEq)]
struct Dial {
    params: Vec<f32>,
    common: CommonParams,
    sidechain: Option<i32>,
    key_pad: Option<u32>,
}

impl Dial {
    fn of(module: &ModuleInstance) -> Self {
        Self {
            params: module.params.clone(),
            common: module.common,
            sidechain: module.sidechain,
            key_pad: module.key_pad,
        }
    }

    fn put(&self, module: &mut ModuleInstance) {
        module.params.clone_from(&self.params);
        (module.common, module.sidechain, module.key_pad) =
            (self.common, self.sidechain, self.key_pad);
    }
}

/// One change of a sound edit, on one channel. Each keeps only what it changed: a module, an order, the mixer values.
#[derive(Debug)]
enum Change {
    /// Module `id` was added: reverting removes it.
    Added { id: i32 },
    /// A module was removed from place `index` of the rack's modules: reverting puts it back there.
    Removed {
        index: usize,
        module: Box<ModuleInstance>,
    },
    /// The rack's order (by instance id) went from `before` to `after`.
    Order { before: Vec<i32>, after: Vec<i32> },
    /// Module `id`'s params or sidechain went from `before` to `after`.
    Dialed { id: i32, before: Dial, after: Dial },
    /// Module `id` loaded a preset; it was `before`.
    Preset {
        id: i32,
        before: Box<ModuleInstance>,
    },
    /// The mixer values went from `before` to `after`.
    Mixer {
        before: ChannelParams,
        after: ChannelParams,
    },
}

/// A sound edit MCP made: what it changed, by channel id, in order.
pub(super) struct SoundStep {
    what: String,
    changes: Vec<(i32, Change)>,
}

/// The rack's order, by instance id.
fn order(rack: &Rack) -> Vec<i32> {
    rack.modules.iter().map(|m| m.instance_id).collect()
}

/// Why `change` cannot be taken back on `channel` (`None`: the channel is gone): something changed it since.
fn conflict(channel: Option<&Channel>, change: &Change) -> Option<String> {
    let Some(ch) = channel else {
        return Some("its channel was deleted".into());
    };
    let module = |id: i32| ch.rack.get(id);
    match change {
        Change::Added { id } if module(*id).is_none() => {
            Some(format!("module {id} was removed since"))
        }
        Change::Added { id } if automated(ch, *id) => {
            Some(format!("module {id} has automation lanes now"))
        }
        Change::Order { after, .. } if order(&ch.rack) != *after => {
            Some(format!("channel {}'s rack was changed since", ch.id))
        }
        Change::Dialed { id, after, .. } if module(*id).map(Dial::of).as_ref() != Some(after) => {
            Some(format!("module {id} was changed since"))
        }
        Change::Preset { id, .. } if module(*id).is_none() => {
            Some(format!("module {id} was removed since"))
        }
        Change::Mixer { after, .. } if ch.params != *after => {
            Some(format!("channel {}'s mixer was changed since", ch.id))
        }
        _ => None,
    }
}

/// Takes `change` back on `ch`.
fn undo_change(ch: &mut Channel, change: Change) {
    match change {
        Change::Added { id } => {
            ch.rack.remove(id);
        }
        Change::Removed { index, module } => {
            let index = index.min(ch.rack.modules.len());
            ch.rack.modules.insert(index, *module);
        }
        Change::Order { before, .. } => {
            let place = |m: &ModuleInstance| {
                (before.iter().position(|&id| id == m.instance_id)).unwrap_or(usize::MAX)
            };
            ch.rack.modules.sort_by_key(place);
        }
        Change::Dialed { id, before, .. } => {
            if let Some(module) = ch.rack.get_mut(id) {
                before.put(module);
            }
        }
        Change::Preset { id, before } => {
            if let Some(module) = ch.rack.get_mut(id) {
                *module = *before;
            }
        }
        Change::Mixer { before, .. } => ch.params = before,
    }
}

fn parse<T: DeserializeOwned>(args: &Value) -> Result<T, String> {
    serde_json::from_value(args.clone()).map_err(|e| e.to_string())
}

fn arg_i32(args: &Value, name: &str) -> Result<i32, String> {
    (args.get(name).and_then(Value::as_i64))
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| format!("{name} must be an integer"))
}

fn channel_index(song: &Song, id: i32) -> Result<usize, String> {
    (song.channels.iter())
        .position(|ch| ch.id == id)
        .ok_or_else(|| format!("channel {id} is not in the open song: see get_song"))
}

fn kind_name(kind: ChannelKind) -> &'static str {
    match kind {
        ChannelKind::Master => "master",
        ChannelKind::EffectTrack => "effect",
        ChannelKind::Drums => "drums",
        ChannelKind::AudioClip | ChannelKind::AudioRecord => "audio",
        ChannelKind::Instrument
        | ChannelKind::Rack
        | ChannelKind::Patcher
        | ChannelKind::Synth(_) => "instrument",
    }
}

/// A module type's kind: `instrument`, `note_effect` or `effect`.
fn module_kind(type_id: u16) -> &'static str {
    if crate::ui::rack::is_instrument_type(type_id) {
        "instrument"
    } else if module_spec(type_id).is_some_and(|s| s.role == Role::NoteEffect) {
        "note_effect"
    } else {
        "effect"
    }
}

fn entry_kind(entry: Entry) -> &'static str {
    match entry {
        Entry::Synth(_) => "instrument",
        Entry::Module(type_id) => module_kind(type_id),
        Entry::Plugin(plugin) if plugin.instrument => "instrument",
        _ => "effect",
    }
}

/// Every module a rack can add, with its section (the Modules browser's, which channel takes it aside).
fn catalog() -> Vec<(Entry, &'static str)> {
    let mut section = "";
    let mut entries = Vec::new();
    let all = browser::rows("", ModuleOrdering::Category, browser::Takes::Instruments);
    for row in all {
        match row {
            Row::Section(name) => section = name,
            Row::Item(entry @ (Entry::Synth(_) | Entry::Module(_) | Entry::Plugin(_))) => {
                entries.push((entry, section));
            }
            Row::Item(_) => {}
        }
    }
    entries
}

/// The module `wanted` names: a [`catalog`] key (`module:32`, `synth:39`, `plugin:<uid>`), a type id, or a name
/// (any case; a plugin's without its ` (VST3)`).
fn find_entry(wanted: &str) -> Option<Entry> {
    let wanted = wanted.trim();
    // The Humanizer's name before 0.0.25.
    if wanted.eq_ignore_ascii_case("Randomizer") {
        return Some(Entry::Module(49));
    }
    let all = catalog();
    let by_key = all.iter().find(|(e, _)| e.key().as_deref() == Some(wanted));
    let by_id = wanted.parse::<u16>().ok().and_then(|id| {
        let id_of = |e: &Entry| match *e {
            Entry::Synth(kind) => Some(kind.type_id()),
            Entry::Module(type_id) => Some(type_id),
            _ => None,
        };
        all.iter().find(|(e, _)| id_of(e) == Some(id))
    });
    let by_name = || {
        all.iter()
            .find(|(e, _)| e.name().eq_ignore_ascii_case(wanted))
    };
    let plugin = || {
        let prefix = format!("{} (", wanted.to_lowercase());
        (all.iter()).find(|(e, _)| e.name().to_lowercase().starts_with(&prefix))
    };
    (by_key.or(by_id).or_else(by_name).or_else(plugin)).map(|(e, _)| *e)
}

fn built_in_instrument(type_id: u16) -> Option<&'static str> {
    SynthKind::ALL
        .iter()
        .copied()
        .find(|s| s.type_id() == type_id)
        .map(SynthKind::label)
}

fn parameter_name(type_id: u16, index: usize, name: &str) -> String {
    if !name.is_empty() {
        return name.to_owned();
    }
    if type_id == SynthKind::TransistorBass.type_id()
        && let Some(label) = [
            "Distortion",
            "Drive HP",
            "Drive",
            "Drive Vol.",
            "PW",
            "LFO Speed",
            "LFO to PW",
        ]
        .get(index.saturating_sub(7))
        .filter(|_| index >= 7)
    {
        return (*label).to_owned();
    }
    format!("Parameter {index}")
}

/// The common params a module's `parameters` list after its own (negative indices): Post Gain, Mix, Wet Pan. A note
/// effect has none.
fn common_params(module: &ModuleInstance) -> &'static [i32] {
    match module_spec(module.type_id).is_some_and(|s| s.role == Role::NoteEffect) {
        true => &[],
        false => &[-1, -2, -3],
    }
}

/// Common param `index` (−1, −2, −3) as `get_module_params` lists it.
fn common_json(module: &ModuleInstance, index: i32) -> Option<Value> {
    let spec = crate::params::COMMON_PARAMS.get(usize::try_from(-1 - index).ok()?)?;
    let value = module.param(index)?;
    Some(json!({
        "index": index,
        "name": spec.name,
        "kind": "continuous",
        "value": value,
        "default": spec.default,
        "display": spec.display_text(value),
        "min_display": spec.display_text(0.0),
        "max_display": spec.display_text(1.0),
    }))
}

/// Param `index`'s name: the registry's, else the label its module panel shows, else `Parameter <index>`.
fn param_name(module: &ModuleInstance, index: usize) -> String {
    let spec = module.param_spec(index).map_or("", |s| s.name);
    let name = parameter_name(module.type_id, index, spec);
    if !name.starts_with("Parameter ") {
        return name;
    }
    let panel = crate::panels::panel_for(module.type_id);
    let leaves = panel.map(|p| p.root.leaves()).unwrap_or_default();
    (leaves.into_iter())
        .find(|leaf| leaf.param == Some(index))
        .map(|leaf| leaf.label_for(&module.params).trim().to_owned())
        .filter(|label| !label.is_empty())
        .unwrap_or(name)
}

/// Param `index` of `module` (on the channel with id `channel_id`) as `get_module_params` lists it.
fn param_json(channel_id: i32, module: &ModuleInstance, index: usize) -> Option<Value> {
    let spec = module.param_spec(index)?;
    let value = *module.params.get(index)?;
    let plugin = crate::song::plugin::is_plugin(module.type_id) && index > 0;
    let text = |v: f32| match plugin {
        true => crate::plugins::param_text(channel_id, module.instance_id, index, v)
            .unwrap_or_else(|| format!("{:.0}%", v * 100.0)),
        false => spec.display_text(v),
    };
    let kind = match spec.kind {
        ParamKind::Continuous { .. } => "continuous",
        ParamKind::Menu { .. } | ParamKind::MenuBy { .. } => "menu",
        ParamKind::Toggle => "toggle",
    };
    let mut param = json!({
        "index": index,
        "name": param_name(module, index),
        "kind": kind,
        "value": value,
        "default": spec.default,
        "display": text(value),
    });
    if let Some(meaning) = multi_fx_axis(module, index) {
        param["controls"] = format!(
            "{meaning}. X and Y are the XY pad's two axes; their meaning follows FX Kind; LFO Amount moves X."
        )
        .into();
    }
    match spec.kind {
        ParamKind::Continuous { .. } => {
            param["min_display"] = text(0.0).into();
            param["max_display"] = text(1.0).into();
        }
        ParamKind::Menu { .. } | ParamKind::MenuBy { .. } => {
            param["options"] = json!(spec.kind.items());
        }
        ParamKind::Toggle => {}
    }
    Some(param)
}

/// What MultiFX's (4) `Axis X` and `Axis Y` (params 2 and 3, the XY pad's two sliders) control for each FX Kind, as
/// the card labels them, for the assistant (0.0.31).
const MULTI_FX_AXES: [[&str; 2]; 8] = [
    [
        "Feedback: how long the echoes repeat (0 one echo, 1 nearly endless)",
        "Filter: darkens the echoes (0 bright, 1 dark)",
    ],
    [
        "Decay: the reverb tail's length (0 short room, 1 long hall)",
        "Filter: darkens the tail (0 bright, 1 dark)",
    ],
    [
        "Frequency: the low-pass cutoff (0 dark/muffled, 1 open)",
        "Resonance: the peak at the cutoff (0 flat, 1 ringing)",
    ],
    [
        "Frequency: the high-pass cutoff (0 open, 1 thin)",
        "Resonance: the peak at the cutoff (0 flat, 1 ringing)",
    ],
    [
        "Frequency: where the flanger's comb sits",
        "Feedback: the flanger's intensity (0 subtle, 1 metallic)",
    ],
    [
        "Frequency: where the phaser's notches sit",
        "Feedback: the phaser's intensity (0 subtle, 1 strong)",
    ],
    [
        "Panning: left (0) to right (1), 0.5 centre",
        "Distance: how far the sound seems (0 close, 1 far: quieter and duller)",
    ],
    [
        "Vowel: the formant vowel, swept A-E-I-O-U from 0 to 1",
        "Size: the formants' size (0 small/high voice, 1 big/low voice)",
    ],
];

/// For MultiFX's `Axis X` (2) and `Axis Y` (3): what the axis controls under the module's current FX Kind.
fn multi_fx_axis(module: &ModuleInstance, index: usize) -> Option<&'static str> {
    if module.type_id != 4 || !(2..=3).contains(&index) {
        return None;
    }
    let kind = module.params.get(1).map_or(0, |&v| {
        module_spec(4).map_or(0, |spec| spec.params[1].kind.item(v))
    });
    Some(MULTI_FX_AXES.get(kind)?[index - 2])
}

fn params_json(channel_id: i32, module: &ModuleInstance) -> Vec<Value> {
    let own = (0..module.params.len()).filter_map(|index| param_json(channel_id, module, index));
    let common = (common_params(module).iter()).filter_map(|&index| common_json(module, index));
    own.chain(common).collect()
}

/// A rack module as `get_rack` lists it, `position` in its own rack (the channel's, or its pad's).
fn module_json(module: &ModuleInstance, position: usize) -> Value {
    let plugin = crate::song::plugin::is_plugin(module.type_id);
    let type_key = match built_in_instrument(module.type_id) {
        _ if plugin => "plugin".to_owned(),
        Some(_) => format!("synth:{}", module.type_id),
        None => format!("module:{}", module.type_id),
    };
    json!({
        "module_id": module.instance_id,
        "name": module.title(),
        "kind": module_kind(module.type_id),
        "type": type_key,
        "position": position,
        "enabled": module.params.first().is_none_or(|&v| v >= 0.5),
        "pad": module.pad,
        "parameter_count": module.params.len(),
    })
}

fn rack_json(rack: &Rack) -> Vec<Value> {
    let mut positions: HashMap<Option<u32>, usize> = HashMap::new();
    (rack.modules.iter())
        .map(|module| {
            let position = positions.entry(module.pad).or_default();
            *position += 1;
            module_json(module, *position - 1)
        })
        .collect()
}

/// Whether automation lanes of `channel` target module `id`.
fn automated(channel: &Channel, id: i32) -> bool {
    (channel.lanes.iter()).any(|l| l.target.is_some_and(|t| t.instance_id == id))
}

/// One parameter change of `set_module_params` and `add_module`: by index or name, to a value, option or on/off.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParamChange {
    index: Option<i32>,
    name: Option<String>,
    value: Option<f64>,
    option: Option<String>,
    on: Option<bool>,
}

/// Param `name` of `module` (any case): one of its own, or a common one (Post Gain, Mix, Wet Pan).
fn find_param(module: &ModuleInstance, name: &str) -> Option<i32> {
    let name = name.trim();
    let own = (0..module.params.len())
        .filter(|&i| module.param_spec(i).is_some())
        .find(|&i| param_name(module, i).eq_ignore_ascii_case(name))
        .and_then(|i| i32::try_from(i).ok());
    own.or_else(|| {
        (common_params(module).iter().copied()).find(|&i| {
            let spec = usize::try_from(-1 - i)
                .ok()
                .and_then(|c| crate::params::COMMON_PARAMS.get(c));
            spec.is_some_and(|s| s.name.eq_ignore_ascii_case(name))
        })
    })
}

/// `changes` on `module` as (index, normalized value), every one valid, or why one is not. Negative indices are the
/// common params ([`common_params`]).
fn resolve_changes(
    module: &ModuleInstance,
    changes: &[ParamChange],
    max: usize,
) -> Result<Vec<(i32, f32)>, String> {
    if changes.is_empty() || changes.len() > max {
        return Err(format!("provide 1–{max} parameter changes"));
    }
    let title = module.title();
    let mut seen = HashSet::new();
    let mut resolved = Vec::with_capacity(changes.len());
    for change in changes {
        let index = match (change.index, &change.name) {
            (Some(index), None) => index,
            (None, Some(name)) => find_param(module, name).ok_or_else(|| {
                format!("{title} has no parameter {name:?}: see get_module_params")
            })?,
            _ => return Err("give each change an index or a name".into()),
        };
        let spec = match usize::try_from(index) {
            Ok(i) => module.param_spec(i).filter(|_| i < module.params.len()),
            Err(_) => (common_params(module).contains(&index))
                .then(|| crate::params::COMMON_PARAMS[(-1 - index) as usize]),
        };
        let spec =
            spec.ok_or_else(|| format!("{title} has no parameter {index}: see get_module_params"))?;
        let value = match (change.value, &change.option, change.on) {
            (Some(v), None, None) if v.is_finite() && (0.0..=1.0).contains(&v) => v as f32,
            (Some(_), None, None) => {
                return Err(format!("parameter {index}: the value must be from 0 to 1"));
            }
            (None, Some(option), None) => {
                let items = spec.kind.items();
                let item = (items.iter())
                    .position(|i| i.eq_ignore_ascii_case(option.trim()))
                    .ok_or_else(|| {
                        format!(
                            "parameter {index} has no option {option:?}; its options: {}",
                            items.join(", ")
                        )
                    })?;
                menu_value(item, items.len())
            }
            (None, None, Some(on)) => f32::from(u8::from(on)),
            _ => {
                return Err(format!(
                    "parameter {index}: give one of value, option or on"
                ));
            }
        };
        if !seen.insert(index) {
            return Err(format!("parameter {index} is changed twice"));
        }
        resolved.push((index, value));
    }
    Ok(resolved)
}

/// One `set_mixer` change.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MixerChange {
    channel_id: i32,
    level: Option<f64>,
    pan: Option<f64>,
    mute: Option<bool>,
    solo: Option<bool>,
}

/// Validates every change; returns each (channel index, param index, value) to set.
fn plan_mixer(song: &Song, changes: Vec<MixerChange>) -> Result<Vec<(usize, usize, f32)>, String> {
    if changes.is_empty() || changes.len() > 32 {
        return Err("provide 1–32 mixer changes".into());
    }
    let mut set = Vec::new();
    for change in &changes {
        let channel = channel_index(song, change.channel_id)?;
        for (index, value) in [(0, change.level), (1, change.pan)] {
            if let Some(v) = value {
                if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                    return Err("level and pan must be from 0 to 1".into());
                }
                set.push((channel, index, v as f32));
            }
        }
        for (index, on) in [(2, change.mute), (3, change.solo)] {
            if let Some(on) = on {
                set.push((channel, index, f32::from(u8::from(on))));
            }
        }
    }
    if set.is_empty() {
        return Err("each change needs level, pan, mute or solo".into());
    }
    Ok(set)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arrangement {
    tempo_bpm: Option<f64>,
    tracks: Vec<TrackPattern>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackPattern {
    target: Target,
    /// Zero-based bar in the song.
    start_bar: u32,
    bars: u32,
    notes: Vec<Note>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Target {
    Existing {
        channel_id: i32,
        replace_clip_id: Option<u32>,
    },
    New {
        instrument: String,
        name: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    /// Position from the start of this clip, measured in quarter-note beats.
    beat: f64,
    length_beats: f64,
    /// MIDI key for a pitched instrument; drum pad index for a drum kit.
    key: u8,
    velocity: u8,
    /// −1 (left) … 1 (right), 0 the centre (the default).
    pan: Option<f64>,
    /// A slide note (pitched tracks only): the notes sounding glide to it.
    slide: Option<bool>,
    /// A drum hit's own pitch, −12 … 12 semitones (drum tracks only).
    pitch_semitones: Option<f64>,
    /// A drum hit's repeat count, 0–7 (drum tracks only).
    repeat: Option<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParameterEdit {
    index: usize,
    value: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetInstrumentParams {
    channel_id: i32,
    module_id: i32,
    changes: Vec<ParameterEdit>,
}

/// Validate every change before touching the song, so a bad index/value cannot leave a partial patch.
fn set_instrument_params(
    song: &mut Song,
    request: SetInstrumentParams,
) -> Result<(usize, Vec<(usize, f32)>), String> {
    if request.changes.is_empty() || request.changes.len() > 32 {
        return Err("provide 1–32 parameter changes".into());
    }
    let channel_index = song
        .channels
        .iter()
        .position(|ch| ch.id == request.channel_id && ch.id != 0)
        .ok_or_else(|| format!("channel {} is not in the open song", request.channel_id))?;
    let channel = &mut song.channels[channel_index];
    let module = channel.rack.get_mut(request.module_id).ok_or_else(|| {
        format!(
            "module {} is not on channel {}",
            request.module_id, request.channel_id
        )
    })?;
    if built_in_instrument(module.type_id).is_none() {
        return Err("module is not a built-in instrument: use set_module_params".into());
    }
    let mut seen = HashSet::new();
    let mut changes = Vec::with_capacity(request.changes.len());
    for change in request.changes {
        if !seen.insert(change.index)
            || module.param_spec(change.index).is_none()
            || module.params.get(change.index).is_none()
            || !change.value.is_finite()
            || !(0.0..=1.0).contains(&change.value)
        {
            return Err(format!(
                "invalid or duplicate parameter {}: use a unique index and a normalized value from 0 to 1",
                change.index
            ));
        }
        changes.push((change.index, change.value as f32));
    }
    for &(index, value) in &changes {
        module.params[index] = value;
        module.init_follows(index as i32);
    }
    Ok((channel_index, changes))
}

/// A channel kind by name: a built-in synth's label, `Drums`, or (`effect`) `Effect` / `FX` / `Send`.
fn channel_kind(label: &str, effect: bool) -> Option<ChannelKind> {
    let label = label.trim();
    if label.eq_ignore_ascii_case("Drums") {
        return Some(ChannelKind::Drums);
    }
    if effect && ["effect", "fx", "send"].contains(&label.to_lowercase().as_str()) {
        return Some(ChannelKind::EffectTrack);
    }
    SynthKind::ALL
        .iter()
        .copied()
        .find(|s| s.label().eq_ignore_ascii_case(label))
        .map(ChannelKind::Synth)
}

fn valid_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err("a channel name must be 1–80 characters".into());
    }
    Ok(name.to_owned())
}

/// A clip's end, in song ticks (its visible length: a length ≤ 0 shows its loop).
fn clip_end(clip: &Clip) -> f64 {
    f64::from(clip.start_tick) + clip.visible_ticks()
}

/// Mutates only a clone. If any track is invalid, the caller's song stays untouched.
fn arrange(song: &Song, request: Arrangement) -> Result<(Song, Vec<Value>), String> {
    if request.tracks.is_empty() || request.tracks.len() > MAX_TRACKS {
        return Err(format!("provide 1–{MAX_TRACKS} tracks"));
    }
    let mut result = song.clone();
    if let Some(bpm) = request.tempo_bpm {
        if !bpm.is_finite() || !(10.0..=999.0).contains(&bpm) {
            return Err("tempo_bpm must be 10–999".into());
        }
        result.set_tempo(bpm);
    }
    let bar_beats = f64::from(song.time_sig.bar_beats());
    let mut made = Vec::new();
    let mut event_count = 0usize;
    for pattern in request.tracks {
        if pattern.bars == 0 || pattern.bars > more::MAX_BARS || pattern.start_bar > 4095 {
            return Err(format!(
                "bars must be 1–{} and start_bar at most 4095",
                more::MAX_BARS
            ));
        }
        if pattern.notes.len() > more::MAX_CLIP_NOTES {
            return Err(format!(
                "at most {} notes per track: add more with edit_notes",
                more::MAX_CLIP_NOTES
            ));
        }
        event_count += pattern.notes.len();
        if event_count > MAX_ARRANGED_NOTES {
            return Err(format!(
                "at most {MAX_ARRANGED_NOTES} notes per arrangement"
            ));
        }
        let (index, replace) = match pattern.target {
            Target::Existing {
                channel_id,
                replace_clip_id,
            } => (channel_index(&result, channel_id)?, replace_clip_id),
            Target::New { instrument, name } => {
                let kind = channel_kind(&instrument, false)
                    .ok_or_else(|| format!("unknown built-in instrument: {instrument}"))?;
                let index = result
                    .insert_channel(result.channels.len(), kind)
                    .ok_or("channel limit reached")?;
                if let Some(name) = name {
                    result.channels[index].name = valid_name(&name)?;
                }
                (index, None)
            }
        };
        let channel = &result.channels[index];
        let kind = channel.lanes.first().ok_or("channel has no track")?.kind;
        if !matches!(kind, LaneKind::Notes | LaneKind::Drums) {
            return Err(format!(
                "channel {} is not a note or drum track",
                channel.id
            ));
        }
        let start = f64::from(pattern.start_bar) * bar_beats * f64::from(PPQ);
        let start_tick = u32::try_from(start as u64).map_err(|_| "clip start out of range")?;
        let length = f64::from(pattern.bars) * bar_beats;
        let max_ticks = length * f64::from(PPQ);
        let mut events = Vec::with_capacity(pattern.notes.len());
        for note in &pattern.notes {
            events.push(more::note_event(channel, kind, note, max_ticks)?);
        }
        let channel = &mut result.channels[index];
        let lane = channel.lanes.first_mut().expect("checked above");
        events.sort_by_key(Event::pos);
        // No clip may overlap another on the track (the replaced one aside).
        let end = f64::from(start_tick) + max_ticks;
        let overlap = (lane.clips.iter())
            .filter(|c| Some(c.id) != replace)
            .find(|c| f64::from(c.start_tick) < end && f64::from(start_tick) < clip_end(c));
        if let Some(other) = overlap {
            return Err(format!(
                "channel {} already has clip {} there: use replace_clip_id, or another start_bar",
                channel.id, other.id
            ));
        }
        let clip = if let Some(clip_id) = replace {
            let clip = lane
                .clips
                .iter_mut()
                .find(|c| c.id == clip_id)
                .ok_or_else(|| format!("clip {clip_id} is not on channel {}", channel.id))?;
            if clip.start_tick != start_tick || (clip.loop_len_beats - length).abs() > 0.001 {
                return Err("replacement clip must have the given start_bar and bars".into());
            }
            clip
        } else {
            lane.add_clip(start_tick, length)
        };
        clip.events = events;
        let clip_id = clip.id;
        made.push(
            json!({"channel_id": channel.id, "channel_name": channel.name, "clip_id": clip_id}),
        );
    }
    Ok((result, made))
}

/// A key name (`C`, `C#`, `Db`, … `B`) as a root note, 0 = C.
fn parse_key(text: &str) -> Option<i32> {
    let mut chars = text.trim().chars();
    let base = match chars.next()?.to_ascii_uppercase() {
        'C' => 0_i32,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let shift = match chars.as_str().trim().to_lowercase().as_str() {
        "" => 0,
        "#" | "♯" | "sharp" => 1,
        "b" | "♭" | "flat" => -1,
        _ => return None,
    };
    Some((base + shift).rem_euclid(12))
}

/// A scale name as its [`SCALES`] index, with the usual other names (`minor`, `harmonic minor`, `off`).
fn parse_scale(text: &str) -> Option<usize> {
    let name = text.trim().to_lowercase();
    let name = match name.as_str() {
        "minor" | "natural minor" | "aeolian" => "minor natural".to_owned(),
        "ionian" => "major".to_owned(),
        "off" | "none" => "chromatic".to_owned(),
        _ => match name.strip_suffix(" minor") {
            Some(kind) => format!("minor {kind}"),
            None => name.clone(),
        },
    };
    SCALES.iter().position(|s| s.eq_ignore_ascii_case(&name))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SongSettings {
    /// The song's title, which a save names its file after.
    title: Option<String>,
    tempo_bpm: Option<f64>,
    beats_per_bar: Option<u8>,
    steps_per_beat: Option<u8>,
    key: Option<String>,
    scale: Option<String>,
    loop_start_bar: Option<f64>,
    loop_end_bar: Option<f64>,
    clear_loop: Option<bool>,
    /// The song's sections (named parts on the ruler: Intro, Verse…), all replaced; `[]` removes them.
    sections: Option<Vec<SectionArg>>,
}

/// One section of `set_song`: its name and bars (zero-based, end exclusive).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SectionArg {
    name: String,
    start_bar: f64,
    end_bar: f64,
}

/// Applies `settings` to `song` once all of them are valid; returns what it set.
fn set_song(song: &mut Song, settings: SongSettings) -> Result<Vec<&'static str>, String> {
    let tempo = settings.tempo_bpm;
    if tempo.is_some_and(|bpm| !bpm.is_finite() || !(10.0..=999.0).contains(&bpm)) {
        return Err("tempo_bpm must be 10–999".into());
    }
    let key = (settings.key.as_deref())
        .map(|k| parse_key(k).ok_or_else(|| format!("unknown key {k:?}: use C, C#, Db … B")))
        .transpose()?;
    let scale = (settings.scale.as_deref())
        .map(|s| {
            parse_scale(s)
                .ok_or_else(|| format!("unknown scale {s:?}; the scales: {}", SCALES.join(", ")))
        })
        .transpose()?;
    let (beats, steps) = (settings.beats_per_bar, settings.steps_per_beat);
    if [beats, steps]
        .iter()
        .flatten()
        .any(|n| !(1..=16).contains(n))
    {
        return Err("beats_per_bar and steps_per_beat must be 1–16".into());
    }
    // Loop bars are in the new bars.
    let bar_beats = beats.map_or(song.time_sig.bar_beats(), u32::from);
    let bar_ticks = f64::from(bar_beats) * f64::from(PPQ);
    let (start, end) = (settings.loop_start_bar, settings.loop_end_bar);
    let play_loop = match (settings.clear_loop == Some(true), start, end) {
        (true, None, None) => Some(None),
        (true, _, _) => return Err("give clear_loop or loop bars, not both".into()),
        (false, None, None) => None,
        (false, start, end) => {
            let current = song.play_loop.map(|(a, b)| (f64::from(a), f64::from(b)));
            let (a, b) = match (start, end, current) {
                (Some(a), Some(b), _) => (a * bar_ticks, b * bar_ticks),
                (Some(a), None, Some((_, b))) => (a * bar_ticks, b),
                (None, Some(b), Some((a, _))) => (a, b * bar_ticks),
                _ => {
                    return Err("there is no loop yet: give loop_start_bar and loop_end_bar".into());
                }
            };
            if !(a.is_finite() && b.is_finite() && 0.0 <= a && a < b && b <= 4096.0 * bar_ticks) {
                return Err("the loop must start before it ends, within 4096 bars".into());
            }
            Some(Some((a.round() as u32, b.round() as u32)))
        }
    };
    let sections = match &settings.sections {
        None => None,
        Some(list) => {
            let mut out = Vec::new();
            for s in list {
                let (a, b) = (s.start_bar * bar_ticks, s.end_bar * bar_ticks);
                if !(a.is_finite() && b.is_finite() && 0.0 <= a && a < b && b <= 4096.0 * bar_ticks)
                {
                    return Err(format!(
                        "section {:?} must start before it ends, within 4096 bars",
                        s.name
                    ));
                }
                let name = s.name.trim();
                if name.is_empty() || name.chars().count() > 64 {
                    return Err("a section's name must be 1–64 characters".into());
                }
                out.push((a.round() as u32, b.round() as u32, name.to_owned()));
            }
            if out.len() > 256 {
                return Err("at most 256 sections".into());
            }
            Some(out)
        }
    };
    let title = settings.title.as_deref().map(valid_name).transpose()?;
    let mut set = Vec::new();
    if let Some(title) = title {
        song.title = title;
        set.push("title");
    }
    if let Some(bpm) = tempo {
        song.set_tempo(bpm);
        set.push("tempo_bpm");
    }
    if let Some(beats) = beats {
        song.time_sig.beats_per_bar = beats;
        set.push("beats_per_bar");
    }
    if let Some(steps) = steps {
        song.time_sig.subdivision = steps;
        set.push("steps_per_beat");
    }
    if let Some(key) = key {
        song.key_root = key;
        set.push("key");
    }
    if let Some(scale) = scale {
        song.set_key_scale(scale_to_stored(scale));
        set.push("scale");
    }
    if let Some(play_loop) = play_loop {
        song.play_loop = play_loop;
        set.push("loop");
    }
    if let Some(sections) = sections {
        song.set_sections(sections);
        set.push("sections");
    }
    if set.is_empty() {
        return Err(
            "give title, tempo_bpm, beats_per_bar, steps_per_beat, key, scale, loop bars, clear_loop or sections"
                .into(),
        );
    }
    Ok(set)
}

/// The note or drum clip `clip_id` of `channel`, on track `lane` or the first track holding one with that id.
fn find_clip(
    channel: &Channel,
    clip_id: u32,
    lane: Option<usize>,
) -> Result<(usize, &Clip), String> {
    (channel.lanes.iter().enumerate())
        .filter(|(i, _)| lane.is_none_or(|n| n == *i))
        .filter(|(_, l)| matches!(l.kind, LaneKind::Notes | LaneKind::Drums))
        .find_map(|(i, l)| Some((i, l.clips.iter().find(|c| c.id == clip_id)?)))
        .ok_or_else(|| {
            format!(
                "clip {clip_id} is not on channel {}: see get_song",
                channel.id
            )
        })
}

/// [`find_clip`], or an automation clip: a note or drum clip first when no `lane` is given (each track numbers its
/// own clips).
fn find_any_clip(
    channel: &Channel,
    clip_id: u32,
    lane: Option<usize>,
) -> Result<(usize, &Clip), String> {
    find_clip(channel, clip_id, lane).or_else(|err| {
        (channel.lanes.iter().enumerate())
            .filter(|(i, _)| lane.is_none_or(|n| n == *i))
            .filter(|(_, l)| l.kind == LaneKind::Automation)
            .find_map(|(i, l)| Some((i, l.clips.iter().find(|c| c.id == clip_id)?)))
            .ok_or(err)
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipArgs {
    channel_id: i32,
    clip_id: u32,
    lane: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddModule {
    channel_id: i32,
    module: String,
    position: Option<usize>,
    before_module_id: Option<i32>,
    after_module_id: Option<i32>,
    replace_module_id: Option<i32>,
    /// A drum pad's index: the module goes into that pad's own rack.
    pad: Option<usize>,
    #[serde(default)]
    changes: Vec<ParamChange>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetModuleParams {
    channel_id: i32,
    module_id: i32,
    changes: Vec<ParamChange>,
}

impl HoneydewApp {
    /// The requests that came in, answered. Returns a `seek`'s tick, for the transport to go to this frame.
    pub(in crate::app) fn control_frame(&mut self, tick: u64) -> Option<u64> {
        if self.control.is_some() {
            super::note_instructions(self.files.disk_user_dir());
        }
        self.control_requests(tick, false)
    }

    /// [`Self::control_frame`]; `background`: no frame runs (every action is answered all the same). A
    /// request its client gave up on is dropped unanswered: it was told it failed, and may send it again.
    fn control_requests(&mut self, tick: u64, background: bool) -> Option<u64> {
        let requests = (self.control.as_ref())
            .map(super::Bridge::drain)
            .unwrap_or_default();
        let mut seek = None;
        for request in requests {
            if !request.take() {
                continue;
            }
            // It renders over frames, answered once it is over (0.0.32).
            if request.value.get("action").and_then(Value::as_str) == Some("analyze_audio") {
                self.analysis_start(&request.value, request.reply);
                continue;
            }
            let seeking = request.value.get("action").and_then(Value::as_str) == Some("seek");
            if seeking && let Ok(at) = self.control_seek(&request.value) {
                seek = Some(at);
            }
            let response = self.control_call_as(request.value, tick, background);
            let _ = request.reply.send(response);
        }
        self.analysis_step(background);
        seek
    }

    /// The requests answered while no frame runs ([`super::background`]), and the transport moved as a frame would:
    /// Play, Stop and a seek go to the engine at once. An edit made here is kept in the working copy at once, as no
    /// frame keeps it before the user comes back.
    pub(super) fn control_background(&mut self) {
        #[cfg(target_os = "android")]
        self.notification_stop();
        let tick = self.audio.poll().map_or(0, |s| s.transport_tick);
        let was_playing = self.main_screen.playing;
        let seek = self.control_requests(tick, true);
        // An export asked for here renders at once, on a thread of its own as when the app leaves the screen (no
        // frame runs to render it), and is written once it is over.
        #[cfg(target_os = "android")]
        if let Some(ctx) = self.control.as_ref().map(super::Bridge::ctx) {
            self.export_started(&ctx);
            self.export_leave_with(Some(ctx.clone()));
            self.export_away_done(&ctx);
        }
        let _ = self.files.keep_session(&self.song, self.now, true);
        let playing = self.main_screen.playing;
        if playing != was_playing {
            if playing {
                self.main_screen.play_start = tick;
            }
            self.audio.send(if playing {
                AudioCommand::Play
            } else {
                AudioCommand::Stop
            });
        }
        if let Some(at) = seek {
            self.audio.send(AudioCommand::Seek(at));
            self.main_screen.play_start = at;
            // As a frame's seek: one while playing turns recording off.
            self.main_screen.armed &= !playing;
        }
    }

    /// A `seek`'s tick: `bar` (zero-based, fractions allowed) in the song's bars.
    fn control_seek(&self, value: &Value) -> Result<u64, String> {
        let bar = value
            .get("bar")
            .and_then(Value::as_f64)
            .ok_or("bar must be a number")?;
        if !bar.is_finite() || !(0.0..=4096.0).contains(&bar) {
            return Err("bar must be 0–4096".into());
        }
        let beats = bar * f64::from(self.song.time_sig.bar_beats());
        Ok((beats * f64::from(PPQ)).round() as u64)
    }

    #[cfg(test)]
    fn control_call(&mut self, value: Value, tick: u64) -> Value {
        self.control_call_as(value, tick, false)
    }

    /// One action, answered. An edit is refused with `Allow edits` off (every edit works in the `background` too,
    /// exports and drum pad removals included). Every call, reads and refusals too, is noted ([`super::activity`]),
    /// and the undo step an edit made is named for it.
    fn control_call_as(&mut self, value: Value, tick: u64, _background: bool) -> Value {
        let action = value
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let none = json!({});
        let args = value.get("args").unwrap_or(&none);
        let id = self.control_state.activity.start(&action, args);
        let edit = is_edit(&action);
        let answer = if edit && !self.settings.mcp_allow_edits {
            Err(READ_ONLY.to_owned())
        } else if FILES.contains(&action.as_str()) && !self.settings.mcp_allow_files {
            Err(NO_FILES.to_owned())
        } else {
            let pushed = self.history.pushed();
            let answer = self.control_answer(&value, tick);
            if edit && answer.is_ok() && self.history.pushed() != pushed {
                let done = (answer.as_ref().ok())
                    .and_then(|r| r.get("done"))
                    .and_then(Value::as_str);
                let what = done.map_or_else(|| action.replace('_', " "), str::to_owned);
                self.history.label_current(format!("Assistant: {what}"));
            }
            answer
        };
        let outcome = match &answer {
            Ok(result) => {
                let done = result.get("done").and_then(Value::as_str);
                Ok(done.unwrap_or_default().to_owned())
            }
            Err(error) => Err(error.clone()),
        };
        let user = self.files.disk_user_dir().map(std::path::Path::to_path_buf);
        (self.control_state.activity).end(id, outcome, user.as_deref());
        match answer {
            Ok(result) => json!({"result": result}),
            Err(error) => json!({"error": error}),
        }
    }

    fn control_answer(&mut self, value: &Value, tick: u64) -> Answer {
        let value = value.clone();
        let args = value.get("args").cloned().unwrap_or_else(|| json!({}));
        match value.get("action").and_then(Value::as_str) {
            Some("song") => Ok(self.control_song(tick)),
            Some("get_transport") => Ok(self.control_transport(tick)),
            Some("set_song") => parse(&args).and_then(|settings| {
                let set = set_song(&mut self.song, settings)?;
                self.song_edited(SongEdit::Final, tick);
                let done = format!("set the song's {}", set.join(", ").replace('_', " "));
                let song = self.control_song_settings(tick);
                Ok(json!({"set": set, "song": song, "undo_steps": 1, "done": done}))
            }),
            Some("instruments") => Ok(self.control_instruments()),
            Some("list_modules") => self.control_modules(&args),
            Some("get_rack") => self.control_rack(&args),
            Some("get_module_params") => self.control_module_params(&args),
            // Over frames instead ([`Self::analysis_start`]), but for a test's call.
            Some("analyze_audio") => self.control_analyze_now(&args),
            Some("instrument_params") => {
                arg_i32(&value, "channel_id").and_then(|id| self.control_instrument_params(id))
            }
            Some("add_module") => self.control_add_module(&args, tick),
            Some("remove_module") => self.control_remove_module(&args, tick),
            Some("move_module") => self.control_move_module(&args, tick),
            Some("set_module_params") => self.control_set_module_params(&args, tick),
            Some("set_instrument_params") => self.control_set_instrument_params(&value, tick),
            Some("revert_sound_edit") => self.control_revert_sound(&args, tick),
            Some("mixer") => Ok(self.control_mixer()),
            Some("set_mixer") => self.control_set_mixer(&value, tick),
            Some("create_channel") => self.control_create_channel(&args, tick),
            Some("rename_channel") => self.control_rename_channel(&args, tick),
            Some("delete_channel") => self.control_delete_channel(&args, tick),
            Some("get_clip") => self.control_clip(&args),
            Some("arrange") => self.control_arrange(&value, tick),
            Some("delete_clip") => self.control_delete_clip(&args, tick),
            Some("undo") => self.control_step(Step::Undo, tick),
            Some("redo") => self.control_step(Step::Redo, tick),
            Some("set_routing") => self.control_set_routing(&args, tick),
            Some("list_presets") => self.control_list_presets(&args),
            Some("load_preset") => self.control_load_preset(&args, tick),
            Some("add_automation") => self.control_add_automation(&args, tick),
            Some("set_sidechain") => self.control_set_sidechain(&args, tick),
            Some("edit_notes") => self.control_edit_notes(&args, tick),
            Some("edit_clip") => self.control_edit_clip(&args, tick),
            Some("edit_automation") => self.control_edit_automation(&args, tick),
            Some("delete_automation_track") => self.control_delete_automation_track(&args, tick),
            Some("get_drum_pads") => self.control_drum_pads(&args),
            Some("list_samples") => self.control_list_samples(&args),
            Some("edit_drum_pads") => self.control_edit_drum_pads(&args, tick),
            Some("split_clip") => self.control_split_clip(&args, tick),
            Some("edit_channel") => self.control_edit_channel(&args, tick),
            Some("save_preset") => self.control_save_preset(&args),
            Some("list_songs") => self.control_list_songs(&args),
            Some("save_song") => self.control_save_song(&args, tick),
            Some("open_song") => self.control_open_song(&args),
            Some("new_song") => self.control_new_song(),
            Some("export_song") => self.control_export_song(&args),
            Some("play") => {
                self.main_screen.playing = true;
                Ok(json!({"playing": true}))
            }
            Some("stop") => {
                self.main_screen.playing = false;
                Ok(json!({"playing": false}))
            }
            // The transport goes there this frame ([`Self::control_frame`]).
            Some("seek") => self
                .control_seek(&value)
                .map(|tick| json!({"bar": value.get("bar"), "tick": tick})),
            _ => Err("unknown action".into()),
        }
    }

    fn control_transport(&self, tick: u64) -> Value {
        let bar_ticks = f64::from(self.song.time_sig.bar_beats()) * f64::from(PPQ);
        json!({
            "playing": self.main_screen.playing,
            "bar": tick as f64 / bar_ticks,
            "tick": tick,
            "tempo_bpm": self.song.tempo_bpm,
            "loop": self.control_loop(),
        })
    }

    fn control_loop(&self) -> Value {
        let bar_ticks = f64::from(self.song.time_sig.bar_beats()) * f64::from(PPQ);
        let bars = |(a, b): (u32, u32)| json!({"start_bar": f64::from(a) / bar_ticks, "end_bar": f64::from(b) / bar_ticks});
        self.song.play_loop.map_or(Value::Null, bars)
    }

    /// The song's settings, as `get_song` and `set_song` show them.
    fn control_song_settings(&self, tick: u64) -> Value {
        let song = &self.song;
        let scale = scale_from_stored(song.key_scale);
        json!({
            "title": song.title,
            "tempo_bpm": song.tempo_bpm,
            "beats_per_bar": song.time_sig.bar_beats(),
            "steps_per_beat": song.time_sig.subdivision,
            "key": NOTE_NAMES[song.key_root.rem_euclid(12) as usize],
            "scale": SCALES[scale],
            "scale_lock": scale != CHROMATIC,
            "loop": self.control_loop(),
            "sections": self.control_sections(),
            "transport": self.control_transport(tick),
        })
    }

    /// The song's sections (named parts on the ruler), in bars: zero-based start, end exclusive.
    fn control_sections(&self) -> Vec<Value> {
        let bar = f64::from(self.song.time_sig.bar_beats()) * f64::from(PPQ);
        (self.song.sections.iter())
            .map(|s| {
                json!({
                    "name": s.name,
                    "start_bar": f64::from(s.start) / bar,
                    "end_bar": f64::from(s.end) / bar,
                })
            })
            .collect()
    }

    fn control_song(&self, tick: u64) -> Value {
        let song = &self.song;
        let bar_beats = f64::from(song.time_sig.bar_beats());
        let channel = |ch: &Channel| {
            let clips: Vec<Value> = (ch.lanes.iter().enumerate())
                .filter(|(_, l)| matches!(l.kind, LaneKind::Notes | LaneKind::Drums))
                .flat_map(|(lane, l)| {
                    l.clips.iter().map(move |c| {
                        json!({
                            "id": c.id,
                            "lane": lane,
                            "start_bar": f64::from(c.start_tick) / f64::from(PPQ) / bar_beats,
                            "bars": c.loop_len_beats / bar_beats,
                            "length_bars": c.visible_ticks() / f64::from(PPQ) / bar_beats,
                            "muted": c.muted,
                            "note_count": c.events.len(),
                        })
                    })
                })
                .collect();
            let instruments: Vec<&str> = (ch.rack.modules.iter())
                .filter(|m| crate::ui::rack::is_instrument_type(m.type_id))
                .map(ModuleInstance::title)
                .collect();
            let pads = ch.drum_kit.as_ref().map(|kit| {
                (0..kit.slots.len())
                    .map(|index| json!({"index": index, "name": kit.numbered_name(index)}))
                    .collect::<Vec<_>>()
            });
            let automation: Vec<Value> = (ch.lanes.iter().enumerate())
                .filter(|(_, l)| l.kind == LaneKind::Automation)
                .map(|(lane, l)| {
                    let clips: Vec<Value> = (l.clips.iter())
                        .map(|c| {
                            json!({
                                "id": c.id,
                                "start_bar": f64::from(c.start_tick) / f64::from(PPQ) / bar_beats,
                                "bars": c.loop_len_beats / bar_beats,
                                "length_bars": c.visible_ticks() / f64::from(PPQ) / bar_beats,
                            })
                        })
                        .collect();
                    json!({
                        "lane": lane,
                        "label": l.label,
                        "target": l.target.map(|t| json!({"module_id": t.instance_id, "parameter": t.param})),
                        "clips": clips,
                    })
                })
                .collect();
            json!({
                "id": ch.id,
                "name": ch.name,
                "kind": kind_name(ch.kind),
                "lane_kind": ch.lanes.first().map(|l| format!("{:?}", l.kind).to_lowercase()),
                "instrument": instruments,
                "module_count": ch.rack.modules.len(),
                "drum_pads": pads,
                "clips": clips,
                "automation": automation,
                "color_hue": ch.hue,
            })
        };
        let mut answer = self.control_song_settings(tick);
        answer["master"] = channel(song.master());
        answer["file"] = (self.files.song_file())
            .map(|p| p.to_string_lossy().into_owned())
            .into();
        answer["unsaved_changes"] = self.files.modified().into();
        answer["channels"] = song.channels.iter().skip(1).map(channel).collect();
        answer
    }

    fn control_instruments(&self) -> Value {
        let lemon = (crate::plugins::builtin::all().iter())
            .filter(|p| p.instrument())
            .map(|p| json!({"name": p.name, "module": format!("plugin:{}", p.uid)}));
        let installed = (crate::plugins::available().into_iter())
            .filter(|p| p.kind == crate::plugins::PluginKind::Instrument)
            .map(|p| {
                let module = format!("plugin:{}", p.uid);
                json!({"uid": p.uid, "name": p.name, "format": p.format, "module": module})
            });
        let built_in = SynthKind::ALL.iter().map(|s| s.label()).chain(["Drums"]);
        json!({
            "built_in": built_in.collect::<Vec<_>>(),
            "lemon_studio": lemon.collect::<Vec<_>>(),
            "plugins": installed.collect::<Vec<_>>(),
        })
    }

    fn control_modules(&self, args: &Value) -> Answer {
        let fitting = match args.get("channel_id") {
            None | Some(Value::Null) => None,
            Some(_) => {
                let index = channel_index(&self.song, arg_i32(args, "channel_id")?)?;
                let takes = crate::ui::rack::takes(&self.song.channels[index]);
                Some(browser::rows("", ModuleOrdering::Category, takes))
            }
        };
        let modules: Vec<Value> = (catalog().into_iter())
            .map(|(entry, section)| {
                let mut module = json!({
                    "module": entry.key(),
                    "name": entry.name(),
                    "kind": entry_kind(entry),
                    "category": section.to_lowercase(),
                });
                if let Some(rows) = &fitting {
                    module["fits"] = rows.contains(&Row::Item(entry)).into();
                }
                module
            })
            .collect();
        Ok(json!({"modules": modules}))
    }

    fn control_rack(&self, args: &Value) -> Answer {
        let index = channel_index(&self.song, arg_i32(args, "channel_id")?)?;
        let ch = &self.song.channels[index];
        let takes = match crate::ui::rack::takes(ch) {
            browser::Takes::Instruments => "instruments, note effects and effects",
            browser::Takes::NoteEffects => "note effects and effects",
            browser::Takes::Effects => "effects",
        };
        Ok(json!({
            "channel_id": ch.id,
            "channel_name": ch.name,
            "takes": takes,
            "modules": rack_json(&ch.rack),
        }))
    }

    fn control_module_params(&self, args: &Value) -> Answer {
        let (channel_id, module_id) = (arg_i32(args, "channel_id")?, arg_i32(args, "module_id")?);
        let ch = &self.song.channels[channel_index(&self.song, channel_id)?];
        let module = (ch.rack.get(module_id)).ok_or_else(|| {
            format!("module {module_id} is not on channel {channel_id}: see get_rack")
        })?;
        Ok(json!({
            "channel_id": channel_id,
            "module_id": module_id,
            "name": module.title(),
            "kind": module_kind(module.type_id),
            "parameters": params_json(channel_id, module),
        }))
    }

    fn control_instrument_params(&self, channel_id: i32) -> Answer {
        let channel = (self.song.channels.iter())
            .find(|ch| ch.id == channel_id && ch.id != 0)
            .ok_or_else(|| format!("channel {channel_id} is not in the open song"))?;
        let modules = (channel.rack.modules.iter())
            .filter_map(|module| {
                let instrument = built_in_instrument(module.type_id)?;
                Some(json!({
                    "module_id": module.instance_id,
                    "instrument": instrument,
                    "parameters": params_json(channel_id, module),
                }))
            })
            .collect::<Vec<_>>();
        Ok(json!({"channel_id": channel_id, "channel_name": channel.name, "modules": modules}))
    }

    /// Keeps sound edit `what`'s `changes` (by channel id), for `revert_sound_edit` to take back.
    fn remember_sound(&mut self, what: String, changes: Vec<(i32, Change)>) {
        if changes.is_empty() {
            return;
        }
        let steps = &mut self.control_state.sound;
        steps.push(SoundStep { what, changes });
        if steps.len() > SOUND_STEPS {
            steps.remove(0);
        }
    }

    /// Keeps module `id` of channel `channel` as `before` → as it is now, for `revert_sound_edit`.
    fn remember_dial(&mut self, what: String, channel: usize, id: i32, before: Dial) {
        let ch = &self.song.channels[channel];
        let Some(after) = ch.rack.get(id).map(Dial::of) else {
            return;
        };
        if after != before {
            let change = Change::Dialed { id, before, after };
            self.remember_sound(what, vec![(ch.id, change)]);
        }
    }

    /// Takes back the last sound edit, unless something changed what it changed since (`force` takes it back anyway).
    fn control_revert_sound(&mut self, args: &Value, tick: u64) -> Answer {
        let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
        let step = (self.control_state.sound.last())
            .ok_or("nothing to revert: no sound edit made through MCP is left")?;
        if !force {
            for (id, change) in &step.changes {
                let channel = self.song.channels.iter().find(|c| c.id == *id);
                if let Some(why) = conflict(channel, change) {
                    return Err(format!(
                        "cannot revert \"{}\": {why}, so reverting would undo the user's own change; pass \
                         force: true to revert anyway",
                        step.what
                    ));
                }
            }
        }
        let step = self.control_state.sound.pop().expect("checked");
        let mut channels = Vec::new();
        for (id, change) in step.changes.into_iter().rev() {
            if let Some(ch) = self.song.channels.iter_mut().find(|c| c.id == id) {
                undo_change(ch, change);
                if !channels.contains(&id) {
                    channels.push(id);
                }
            }
        }
        // The engine takes the racks and the mixer values at its build.
        self.song_edited(SongEdit::Untracked, tick);
        let left = self.control_state.sound.len();
        let done = format!("reverted {}", step.what);
        Ok(json!({"reverted": step.what, "channels": channels, "steps_left": left, "done": done}))
    }

    /// Sets each (index, value) of `changes` on module `module_id` of channel `channel`, live.
    fn apply_params(&mut self, channel: usize, module_id: i32, changes: &[(i32, f32)], tick: u64) {
        let Some(module) = self.song.channels[channel].rack.get_mut(module_id) else {
            return;
        };
        let type_id = module.type_id;
        // A note effect's edit, or one the engine reads at build, needs a new engine, as the rack's own does.
        let note = module_spec(type_id).is_some_and(|s| s.role == Role::NoteEffect);
        let mut rebuild = false;
        for &(index, value) in changes {
            if let Some(param) = module.param_mut(index) {
                *param = value;
            }
            module.init_follows(index);
            rebuild |= note || honeydew_audio::lemon::rebuilds(type_id, index);
        }
        for &(index, value) in changes {
            self.audio.send(AudioCommand::SetParam {
                channel,
                instance_id: module_id,
                index,
                value,
            });
        }
        let edit = match rebuild {
            true => SongEdit::RackRebuild,
            false => SongEdit::ChannelParam,
        };
        self.song_edited(edit, tick);
    }

    /// Every new DW Sampler of channel `channel` loads Close Grand, as the app's own new ones do.
    fn load_close_grands(&mut self, channel: usize, modules: &[i32]) {
        let ch = &self.song.channels[channel];
        for module in (ch.rack.modules.iter()).filter(|m| modules.contains(&m.instance_id)) {
            crate::ui::views::preset_picker::load_close_grand(
                &mut self.slots.preset_picker,
                &self.files,
                ch.id,
                module.instance_id,
                module.type_id,
            );
        }
    }

    fn control_add_module(&mut self, args: &Value, tick: u64) -> Answer {
        let request: AddModule = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        let entry = find_entry(&request.module)
            .ok_or_else(|| format!("unknown module {:?}: see list_modules", request.module))?;
        let ch = &self.song.channels[index];
        // A drum pad's own rack (by its index, as get_song lists the pads): effects and note effects.
        let pad = match request.pad {
            None => None,
            Some(n) => {
                let slot = (ch.drum_kit.as_ref()).and_then(|kit| kit.slots.get(n));
                let slot = slot.ok_or_else(|| {
                    format!(
                        "channel {} has no drum pad {n}: see get_song's drum_pads",
                        ch.id
                    )
                })?;
                if entry_kind(entry) == "instrument" {
                    return Err("a drum pad's rack takes effects and note effects only".into());
                }
                Some(slot.file.id)
            }
        };
        let fits = browser::rows("", ModuleOrdering::Category, crate::ui::rack::takes(ch));
        if pad.is_none() && !fits.contains(&Row::Item(entry)) {
            return Err(format!(
                "{} cannot go on channel {} ({}): instruments and note effects go only on note \
                 channels, note effects also on drum channels",
                entry.name(),
                ch.id,
                kind_name(ch.kind)
            ));
        }
        let places = [
            request.position.is_some(),
            request.before_module_id.is_some(),
            request.after_module_id.is_some(),
            request.replace_module_id.is_some(),
        ];
        if places.iter().filter(|&&given| given).count() > 1 {
            return Err(
                "give at most one of position, before_module_id, after_module_id, replace_module_id"
                    .into(),
            );
        }
        let own = |id: i32| {
            (ch.rack.get(id).filter(|m| m.pad == pad))
                .map(|_| id)
                .ok_or_else(|| format!("module {id} is not in that rack of channel {}", ch.id))
        };
        let chain: Vec<&ModuleInstance> = ch.rack.chain(pad).collect();
        let at = if let Some(id) = request.before_module_id {
            InsertAt::Above(own(id)?)
        } else if let Some(id) = request.after_module_id {
            InsertAt::Below(own(id)?)
        } else if let Some(id) = request.replace_module_id {
            if automated(ch, own(id)?) {
                return Err(format!(
                    "module {id} has automation lanes: remove them in Honeydew first"
                ));
            }
            InsertAt::Replace(id)
        } else if let Some(position) = request.position {
            chain
                .get(position)
                .map_or(InsertAt::End, |m| InsertAt::Above(m.instance_id))
        } else if entry_kind(entry) == "instrument" {
            // An instrument goes before the effects, where the notes reach it and it reaches them.
            let effect = |m: &&&ModuleInstance| module_kind(m.type_id) == "effect";
            chain
                .iter()
                .find(effect)
                .map_or(InsertAt::End, |m| InsertAt::Above(m.instance_id))
        } else {
            InsertAt::End
        };
        let channel_id = ch.id;
        let replaced = match at {
            InsertAt::Replace(id) => ch.rack.index_of(id).zip(ch.rack.get(id).cloned()),
            _ => None,
        };
        let before = ch.rack.clone();
        let rack = &mut self.song.channels[index].rack;
        let others = pad.map(|p| rack.split(Some(p)));
        let added = match entry {
            Entry::Synth(kind) => Ok(add_module(rack, kind.type_id(), at)),
            Entry::Module(type_id) => Ok(add_module(rack, type_id, at)),
            Entry::Plugin(plugin) => add_plugin(rack, channel_id, plugin.uid, at),
            _ => Err("not a module".to_owned()),
        };
        if let Some(others) = others {
            rack.join(pad, others);
        }
        let module_id = match added {
            Ok(id) => id,
            Err(why) => {
                self.song.channels[index].rack = before;
                return Err(why);
            }
        };
        let module = self.song.channels[index]
            .rack
            .get(module_id)
            .expect("just added");
        let changes = match request.changes.is_empty() {
            true => Ok(Vec::new()),
            false => resolve_changes(module, &request.changes, MAX_PARAM_CHANGES),
        };
        let changes = match changes {
            Ok(changes) => changes,
            Err(why) => {
                // Not added after all.
                self.song.channels[index].rack = before;
                return Err(why);
            }
        };
        let module = self.song.channels[index]
            .rack
            .get_mut(module_id)
            .expect("just added");
        for &(i, value) in &changes {
            if let Some(param) = module.param_mut(i) {
                *param = value;
            }
            module.init_follows(i);
        }
        if changes.is_empty() {
            self.load_close_grands(index, &[module_id]);
        }
        let ch = &self.song.channels[index];
        let name = ch
            .rack
            .get(module_id)
            .map(|m| m.title().to_owned())
            .unwrap_or_default();
        let where_to = match request.pad {
            Some(n) => format!("{}'s pad {n}", ch.name),
            None => ch.name.clone(),
        };
        let done = format!("added {name} to {where_to}");
        let mut kept = Vec::new();
        if let Some((at, module)) = replaced {
            kept.push((
                channel_id,
                Change::Removed {
                    index: at,
                    module: Box::new(module),
                },
            ));
        }
        kept.push((channel_id, Change::Added { id: module_id }));
        self.remember_sound(done.clone(), kept);
        // A new engine plays the new chain.
        self.song_edited(SongEdit::Untracked, tick);
        let module = self.song.channels[index]
            .rack
            .get(module_id)
            .expect("just added");
        Ok(json!({
            "channel_id": channel_id,
            "module_id": module_id,
            "name": module.title(),
            "kind": module_kind(module.type_id),
            "pad": request.pad,
            "rack": rack_json(&self.song.channels[index].rack),
            "parameters": params_json(channel_id, module),
            "done": done,
        }))
    }

    fn control_remove_module(&mut self, args: &Value, tick: u64) -> Answer {
        let (channel_id, module_id) = (arg_i32(args, "channel_id")?, arg_i32(args, "module_id")?);
        let index = channel_index(&self.song, channel_id)?;
        let ch = &self.song.channels[index];
        let module = (ch.rack.get(module_id)).ok_or_else(|| {
            format!("module {module_id} is not on channel {channel_id}: see get_rack")
        })?;
        let name = module.title().to_owned();
        if automated(ch, module_id) {
            return Err(format!(
                "{name} has automation lanes on channel {channel_id}: remove them in Honeydew first"
            ));
        }
        let at = ch.rack.index_of(module_id).expect("in the rack");
        let done = format!("removed {name} from {}", ch.name);
        let removed = self.song.channels[index].rack.modules.remove(at);
        let change = Change::Removed {
            index: at,
            module: Box::new(removed),
        };
        self.remember_sound(done.clone(), vec![(channel_id, change)]);
        self.song_edited(SongEdit::Untracked, tick);
        let rack = rack_json(&self.song.channels[index].rack);
        Ok(json!({"removed": module_id, "name": name, "rack": rack, "done": done}))
    }

    fn control_move_module(&mut self, args: &Value, tick: u64) -> Answer {
        let (channel_id, module_id) = (arg_i32(args, "channel_id")?, arg_i32(args, "module_id")?);
        let position = (args.get("position").and_then(Value::as_u64))
            .ok_or("position must be a whole number from 0")? as usize;
        let index = channel_index(&self.song, channel_id)?;
        let rack = &self.song.channels[index].rack;
        let pad = (rack.get(module_id).map(|m| m.pad)).ok_or_else(|| {
            format!("module {module_id} is not on channel {channel_id}: see get_rack")
        })?;
        let chain: Vec<i32> = rack.chain(pad).map(|m| m.instance_id).collect();
        let mut from = chain
            .iter()
            .position(|&id| id == module_id)
            .expect("in its chain");
        let to = position.min(chain.len() - 1);
        let ch = &self.song.channels[index];
        let name = ch
            .rack
            .get(module_id)
            .map(|m| m.title().to_owned())
            .unwrap_or_default();
        let done = format!("moved {name} on {}", ch.name);
        if from != to {
            let before = order(&self.song.channels[index].rack);
            let rack = &mut self.song.channels[index].rack;
            while from < to && rack.move_down(module_id) {
                from += 1;
            }
            while from > to && rack.move_up(module_id) {
                from -= 1;
            }
            let after = order(rack);
            self.remember_sound(
                done.clone(),
                vec![(channel_id, Change::Order { before, after })],
            );
            self.song_edited(SongEdit::Untracked, tick);
        }
        let rack = rack_json(&self.song.channels[index].rack);
        Ok(json!({"module_id": module_id, "position": to, "rack": rack, "done": done}))
    }

    fn control_set_module_params(&mut self, args: &Value, tick: u64) -> Answer {
        let request: SetModuleParams = parse(args)?;
        let (channel_id, module_id) = (request.channel_id, request.module_id);
        let index = channel_index(&self.song, channel_id)?;
        let module = (self.song.channels[index].rack.get(module_id)).ok_or_else(|| {
            format!("module {module_id} is not on channel {channel_id}: see get_rack")
        })?;
        let changes = resolve_changes(module, &request.changes, MAX_PARAM_CHANGES)?;
        let before = Dial::of(module);
        let done = format!(
            "set {} of {} on {}",
            count(changes.len(), "parameter"),
            module.title(),
            self.song.channels[index].name
        );
        self.apply_params(index, module_id, &changes, tick);
        self.remember_dial(done.clone(), index, module_id, before);
        let module = self.song.channels[index]
            .rack
            .get(module_id)
            .expect("checked");
        let changed: Vec<Value> = (changes.iter())
            .filter_map(|&(i, _)| match usize::try_from(i) {
                Ok(i) => param_json(channel_id, module, i),
                Err(_) => common_json(module, i),
            })
            .collect();
        Ok(json!({
            "channel_id": channel_id, "module_id": module_id, "changed": changed, "done": done
        }))
    }

    fn control_set_instrument_params(&mut self, value: &Value, tick: u64) -> Answer {
        let edit: SetInstrumentParams = parse(value.get("edit").unwrap_or(&Value::Null))?;
        let module_id = edit.module_id;
        let before = channel_index(&self.song, edit.channel_id)
            .ok()
            .and_then(|i| self.song.channels[i].rack.get(module_id))
            .map(Dial::of);
        let (channel, changes) = set_instrument_params(&mut self.song, edit)?;
        if let Some(before) = before {
            let what = "set instrument parameters".to_owned();
            self.remember_dial(what, channel, module_id, before);
        }
        for &(index, value) in &changes {
            self.audio.send(AudioCommand::SetParam {
                channel,
                instance_id: module_id,
                index: index as i32,
                value,
            });
        }
        self.song_edited(SongEdit::ChannelParam, tick);
        Ok(json!({
            "channel_id": self.song.channels[channel].id,
            "module_id": module_id,
            "changed": changes.len(),
            "revert": "revert_sound_edit",
        }))
    }

    fn control_mixer(&self) -> Value {
        let spec = crate::params::CHANNEL_PARAMS;
        let channels = (self.song.channels.iter()).map(|ch| {
            let p = &ch.params.0;
            let name = if ch.id == 0 {
                "Master"
            } else {
                ch.name.as_str()
            };
            json!({
                "id": ch.id,
                "name": name,
                "level": p[0], "level_text": spec[0].display_text(p[0]),
                "pan": p[1], "pan_text": spec[1].display_text(p[1]),
                "mute": p[2] >= 0.5, "solo": p[3] >= 0.5,
                "sends": more::sends_json(&self.song, ch),
            })
        });
        json!({"channels": channels.collect::<Vec<_>>()})
    }

    fn control_set_mixer(&mut self, value: &Value, tick: u64) -> Answer {
        let changes: Vec<MixerChange> = parse(value.get("changes").unwrap_or(&Value::Null))?;
        let set = plan_mixer(&self.song, changes)?;
        let mut channels: Vec<usize> = set.iter().map(|&(channel, _, _)| channel).collect();
        channels.sort_unstable();
        channels.dedup();
        let before: Vec<ChannelParams> = channels
            .iter()
            .map(|&c| self.song.channels[c].params)
            .collect();
        for &(channel, index, value) in &set {
            self.song.channels[channel].params.0[index] = value;
            self.audio.send(AudioCommand::SetParam {
                channel,
                instance_id: 0,
                index: index as i32,
                value,
            });
        }
        let changes = (channels.iter().zip(before))
            .map(|(&c, before)| {
                let ch = &self.song.channels[c];
                (
                    ch.id,
                    Change::Mixer {
                        before,
                        after: ch.params,
                    },
                )
            })
            .collect();
        let names: Vec<&str> = (channels.iter())
            .map(|&c| match c {
                0 => "Master",
                c => self.song.channels[c].name.as_str(),
            })
            .collect();
        let done = format!("changed the mixer of {}", names.join(", "));
        self.remember_sound(done.clone(), changes);
        self.song_edited(SongEdit::ChannelParam, tick);
        Ok(json!({"changed": set.len(), "revert": "revert_sound_edit", "done": done}))
    }

    fn control_create_channel(&mut self, args: &Value, tick: u64) -> Answer {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Create {
            kind: String,
            name: Option<String>,
        }
        let request: Create = parse(args)?;
        let kind = channel_kind(&request.kind, true).ok_or_else(|| {
            format!(
                "unknown kind {:?}: use a built-in synth (see list_instruments), Drums or Effect",
                request.kind
            )
        })?;
        let name = request.name.as_deref().map(valid_name).transpose()?;
        let at = self.song.channels.len();
        let index =
            (self.song.insert_channel(at, kind)).ok_or("the song has all the channels it can")?;
        if let Some(name) = name {
            self.song.channels[index].name = name;
        }
        let modules: Vec<i32> = (self.song.channels[index].rack.modules.iter())
            .map(|m| m.instance_id)
            .collect();
        self.load_close_grands(index, &modules);
        self.song_edited(SongEdit::Final, tick);
        let ch = &self.song.channels[index];
        Ok(json!({
            "channel_id": ch.id,
            "name": ch.name,
            "kind": kind_name(ch.kind),
            "rack": rack_json(&ch.rack),
            "undo_steps": 1,
            "done": format!("created channel {}", ch.name),
        }))
    }

    fn control_rename_channel(&mut self, args: &Value, tick: u64) -> Answer {
        let channel_id = arg_i32(args, "channel_id")?;
        let name = valid_name(args.get("name").and_then(Value::as_str).unwrap_or_default())?;
        if channel_id == 0 {
            return Err("the master keeps its name".into());
        }
        let index = channel_index(&self.song, channel_id)?;
        self.song.channels[index].name = name.clone();
        self.song_edited(SongEdit::Final, tick);
        let done = format!("renamed channel {channel_id} to {name}");
        Ok(json!({"channel_id": channel_id, "name": name, "undo_steps": 1, "done": done}))
    }

    fn control_delete_channel(&mut self, args: &Value, tick: u64) -> Answer {
        let channel_id = arg_i32(args, "channel_id")?;
        if channel_id == 0 {
            return Err("the master cannot be deleted".into());
        }
        let index = channel_index(&self.song, channel_id)?;
        let name = self.song.channels[index].name.clone();
        self.delete_channel(index, tick);
        let done = format!("deleted channel {name}");
        Ok(json!({"deleted": channel_id, "name": name, "undo_steps": 1, "done": done}))
    }

    fn control_clip(&self, args: &Value) -> Answer {
        let request: ClipArgs = parse(args)?;
        let ch = &self.song.channels[channel_index(&self.song, request.channel_id)?];
        let (lane, clip) = find_any_clip(ch, request.clip_id, request.lane)?;
        let bar_beats = f64::from(self.song.time_sig.bar_beats());
        let ppq = f64::from(PPQ);
        let track = &ch.lanes[lane];
        let mut answer = json!({
            "channel_id": ch.id,
            "clip_id": clip.id,
            "lane": lane,
            "kind": format!("{:?}", track.kind).to_lowercase(),
            "start_bar": f64::from(clip.start_tick) / ppq / bar_beats,
            "bars": clip.loop_len_beats / bar_beats,
            "length_bars": clip.visible_ticks() / ppq / bar_beats,
            "offset_beats": clip.offset_beats,
            "muted": clip.muted,
        });
        if track.kind == LaneKind::Automation {
            use crate::song::points::{PointKey, points, unit};
            let points: Vec<Value> = (points(clip, PointKey::Automation).iter())
                .map(|p| json!({"beat": f64::from(p.tick) / ppq, "value": unit(p.value)}))
                .collect();
            answer["label"] = track.label.clone().into();
            answer["target"] = track.target.map_or(
                Value::Null,
                |t| json!({"module_id": t.instance_id, "parameter": t.param}),
            );
            answer["points"] = points.into();
            return Ok(answer);
        }
        let notes: Vec<Value> = (clip.events.iter())
            .filter_map(|event| match *event {
                Event::Note {
                    pos,
                    len_beats,
                    key,
                    velocity,
                    pan,
                    slide,
                } => Some(json!({
                    "beat": f64::from(pos) / ppq,
                    "length_beats": len_beats,
                    "key": key,
                    "velocity": velocity,
                    "pan": more::pan_of(pan),
                    "slide": slide,
                })),
                Event::Drum {
                    pos,
                    len_beats,
                    pad,
                    velocity,
                    pan,
                    value,
                    repeat,
                } => Some(json!({
                    "beat": f64::from(pos) / ppq,
                    "length_beats": len_beats,
                    "key": pad,
                    "velocity": velocity,
                    "pan": more::pan_of(pan),
                    "pitch_semitones": more::pitch_of(value),
                    "repeat": repeat,
                })),
                _ => None,
            })
            .collect();
        answer["notes"] = notes.into();
        Ok(answer)
    }

    fn control_arrange(&mut self, value: &Value, tick: u64) -> Answer {
        let arrangement: Arrangement = parse(value.get("arrangement").unwrap_or(&Value::Null))?;
        let (song, made) = arrange(&self.song, arrangement)?;
        let old: Vec<i32> = self.song.channels.iter().map(|c| c.id).collect();
        self.song = song;
        // The new channels' DW Samplers load Close Grand, as the app's own new ones do.
        let new: Vec<usize> = (0..self.song.channels.len())
            .filter(|&i| !old.contains(&self.song.channels[i].id))
            .collect();
        for index in new {
            let modules: Vec<i32> = (self.song.channels[index].rack.modules.iter())
                .map(|m| m.instance_id)
                .collect();
            self.load_close_grands(index, &modules);
        }
        self.song_edited(SongEdit::Final, tick);
        let done = format!("wrote {}", count(made.len(), "clip"));
        Ok(json!({"created": made, "undo_steps": 1, "done": done}))
    }

    fn control_delete_clip(&mut self, args: &Value, tick: u64) -> Answer {
        let request: ClipArgs = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        let (lane, _) = find_any_clip(&self.song.channels[index], request.clip_id, request.lane)?;
        crate::ui::clips::delete_clip(&mut self.song.channels[index].lanes[lane], request.clip_id);
        self.song_edited(SongEdit::Final, tick);
        let done = format!("deleted a clip on {}", self.song.channels[index].name);
        Ok(json!({"deleted": request.clip_id, "lane": lane, "undo_steps": 1, "done": done}))
    }

    /// Undo or redo, as the app's buttons do.
    fn control_step(&mut self, step: Step, tick: u64) -> Answer {
        let (name, can) = match step {
            Step::Undo => ("undo", self.history.can_undo()),
            Step::Redo => ("redo", self.history.can_redo()),
        };
        if !can {
            return Err(format!("nothing to {name}"));
        }
        let label = match step {
            Step::Undo => self.history.undo_label(),
            Step::Redo => self.history.redo_label(),
        };
        let done = match label {
            Some(label) => format!(
                "pressed {} ({label})",
                if name == "undo" { "Undo" } else { "Redo" }
            ),
            None => format!("pressed {}", if name == "undo" { "Undo" } else { "Redo" }),
        };
        let ctx = (self.control.as_ref()).map_or_else(egui_context, |b| b.ctx.clone());
        self.step(&ctx, step, tick);
        Ok(json!({
            "done": done,
            "can_undo": self.history.can_undo(),
            "can_redo": self.history.can_redo(),
        }))
    }
}

/// `n` `thing`s, in words: `1 clip`, `3 clips`.
fn count(n: usize, thing: &str) -> String {
    match n {
        1 => format!("1 {thing}"),
        n => format!("{n} {thing}s"),
    }
}

/// A context for an undo without a bridge (the tests).
fn egui_context() -> eframe::egui::Context {
    eframe::egui::Context::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(app: &mut HoneydewApp, action: &str, args: Value) -> Value {
        app.control_call(json!({"action": action, "args": args}), 0)
    }

    fn ok(answer: Value) -> Value {
        assert!(answer.get("error").is_none(), "{answer}");
        answer["result"].clone()
    }

    fn synth_channel(app: &mut HoneydewApp, kind: SynthKind) -> (usize, i32) {
        let index = app
            .song
            .insert_channel(1, ChannelKind::Synth(kind))
            .unwrap();
        (index, app.song.channels[index].id)
    }

    #[test]
    fn transport_and_mixer_actions() {
        let mut app = HoneydewApp::default();
        app.control_call(json!({"action": "play"}), 0);
        assert!(app.main_screen.playing);
        app.control_call(json!({"action": "stop"}), 0);
        assert!(!app.main_screen.playing);
        let bar_ticks = u64::from(app.song.time_sig.bar_beats()) * u64::from(PPQ);
        assert_eq!(app.control_seek(&json!({"bar": 2.0})), Ok(2 * bar_ticks));
        assert!(app.control_seek(&json!({"bar": -1.0})).is_err());
        let bad = app.control_call(
            json!({"action": "set_mixer", "changes": [{"channel_id": 0, "level": 2.0}]}),
            0,
        );
        assert!(bad.get("error").is_some(), "{bad}");
        let set = app.control_call(
            json!({"action": "set_mixer", "changes": [{"channel_id": 0, "level": 0.5, "mute": true}]}),
            0,
        );
        assert_eq!(ok(set)["changed"], 2);
        assert_eq!(app.song.channels[0].params.0[0], 0.5);
        let mixer = app.control_call(json!({"action": "mixer"}), 0);
        assert_eq!(mixer["result"]["channels"][0]["mute"], true);
        // The mixer move is taken back.
        ok(call(&mut app, "revert_sound_edit", json!({})));
        assert_eq!(app.song.channels[0].params.0, ChannelParams::default().0);
        assert!(
            call(&mut app, "revert_sound_edit", json!({}))
                .get("error")
                .is_some()
        );
    }

    #[test]
    fn arrangement_is_one_valid_song_with_builtin_drum_and_synth() {
        let before = Song::default();
        let request: Arrangement = serde_json::from_value(json!({"tracks": [
            {"target": {"kind": "new", "instrument": "Drums", "name": "Beat"},
             "start_bar": 0, "bars": 1, "notes": [{"beat": 0.0, "length_beats": 0.25, "key": 0, "velocity": 220}]},
            {"target": {"kind": "new", "instrument": "MiniSynth", "name": "Bass"},
             "start_bar": 0, "bars": 1, "notes": [{"beat": 0.5, "length_beats": 0.5, "key": 48, "velocity": 180}]}
        ]}))
        .unwrap();
        let (song, made) = arrange(&before, request).unwrap();
        assert_eq!(made.len(), 2);
        assert_eq!(song.channels[1].lanes[0].clips[0].events.len(), 1);
        assert_eq!(song.channels[2].lanes[0].clips[0].events.len(), 1);
        assert!(crate::flm::write(&song).is_ok());
        assert_eq!(before.channels.len(), 1);
    }

    #[test]
    fn invalid_or_overlapping_clips_do_not_change_input_song() {
        let before = Song::default();
        let request: Arrangement = serde_json::from_value(json!({"tracks": [{
            "target": {"kind": "new", "instrument": "MiniSynth"},
            "start_bar": 0, "bars": 1,
            "notes": [{"beat": 4.0, "length_beats": 1.0, "key": 60, "velocity": 100}]
        }]}))
        .unwrap();
        assert!(arrange(&before, request).is_err());
        assert_eq!(before.channels.len(), 1);
        let mut song = Song::default();
        song.add_channel(ChannelKind::Synth(SynthKind::MiniSynth));
        let id = song.channels[1].id;
        let clip = |start: u32, bars: u32| -> Arrangement {
            serde_json::from_value(json!({"tracks": [{
                "target": {"kind": "existing", "channel_id": id},
                "start_bar": start, "bars": bars, "notes": []
            }]}))
            .unwrap()
        };
        let (song, _) = arrange(&song, clip(0, 2)).unwrap();
        assert!(arrange(&song, clip(1, 1)).is_err());
        assert!(arrange(&song, clip(2, 1)).is_ok());
    }

    #[test]
    fn existing_plugin_sound_is_kept_when_adding_and_replacing_notes() {
        let mut before = Song::default();
        before.add_channel(ChannelKind::Instrument);
        let channel_id = before.channels[1].id;
        let module_id = before.channels[1]
            .rack
            .add(crate::song::plugin::PLUGIN_INSTRUMENT);
        let module = before.channels[1].rack.get_mut(module_id).unwrap();
        module.file.plugin = Some(Box::new(crate::song::plugin::PluginRef {
            name: "Vital".into(),
            format: "clap".into(),
            id: "vital.test".into(),
            state: vec![1, 2, 3].into(),
            ..Default::default()
        }));
        let first: Arrangement = serde_json::from_value(json!({"tracks": [{
            "target": {"kind": "existing", "channel_id": channel_id},
            "start_bar": 0, "bars": 1,
            "notes": [{"beat": 0.0, "length_beats": 1.0, "key": 60, "velocity": 200}]
        }]}))
        .unwrap();
        let (song, made) = arrange(&before, first).unwrap();
        let clip_id = made[0]["clip_id"].as_u64().unwrap();
        let second: Arrangement = serde_json::from_value(json!({"tracks": [{
            "target": {"kind": "existing", "channel_id": channel_id, "replace_clip_id": clip_id},
            "start_bar": 0, "bars": 1,
            "notes": [{"beat": 0.5, "length_beats": 0.5, "key": 48, "velocity": 180}]
        }]}))
        .unwrap();
        let (changed, _) = arrange(&song, second).unwrap();
        assert_eq!(changed.channels[1].lanes[0].clips.len(), 1);
        assert_eq!(changed.channels[1].rack, before.channels[1].rack);
    }

    #[test]
    fn control_action_updates_open_song_through_edit_path() {
        let mut app = HoneydewApp::default();
        let answer = app.control_call(
            json!({"action": "arrange", "arrangement": {
                "tempo_bpm": 138.0,
                "tracks": [{"target": {"kind": "new", "instrument": "Drums"},
                    "start_bar": 0, "bars": 1,
                    "notes": [{"beat": 0.0, "length_beats": 0.25, "key": 0, "velocity": 220}] }]
            }}),
            0,
        );
        assert!(answer.get("error").is_none(), "{answer}");
        assert_eq!(app.song.tempo_bpm, 138.0);
        assert_eq!(app.song.channels.len(), 2);
        assert_eq!(app.song.channels[1].lanes[0].clips.len(), 1);
        // One step, which the undo tool takes back.
        ok(call(&mut app, "undo", json!({})));
        assert_eq!(app.song.channels.len(), 1);
        assert_eq!(app.song.tempo_bpm, 120.0);
        assert!(call(&mut app, "undo", json!({})).get("error").is_some());
        ok(call(&mut app, "redo", json!({})));
        assert_eq!(app.song.channels.len(), 2);
    }

    #[test]
    fn clips_are_read_and_deleted() {
        let mut app = HoneydewApp::default();
        let made = ok(app.control_call(
            json!({"action": "arrange", "arrangement": {"tracks": [{
                "target": {"kind": "new", "instrument": "SuperSaw"}, "start_bar": 1, "bars": 1,
                "notes": [{"beat": 0.5, "length_beats": 1.0, "key": 64, "velocity": 200}]}]}}),
            0,
        ));
        let created = &made["created"][0];
        let (channel_id, clip_id) = (created["channel_id"].clone(), created["clip_id"].clone());
        let which = json!({"channel_id": channel_id, "clip_id": clip_id});
        let clip = ok(call(&mut app, "get_clip", which.clone()));
        assert_eq!(clip["start_bar"], 1.0);
        assert_eq!(clip["notes"][0]["key"], 64);
        assert_eq!(clip["notes"][0]["beat"], 0.5);
        let song = ok(call(&mut app, "song", json!({})));
        assert_eq!(song["channels"][0]["clips"][0]["id"], clip_id);
        assert_eq!(song["key"], "C");
        ok(call(&mut app, "delete_clip", which.clone()));
        assert!(call(&mut app, "get_clip", which).get("error").is_some());
    }

    #[test]
    fn song_settings_channels_and_names() {
        let mut app = HoneydewApp::default();
        let set = ok(call(
            &mut app,
            "set_song",
            json!({"tempo_bpm": 90.0, "key": "F#", "scale": "dorian", "loop_start_bar": 0, "loop_end_bar": 4}),
        ));
        assert_eq!(set["song"]["key"], "F#");
        assert_eq!(set["song"]["scale"], "Dorian");
        assert_eq!(app.song.key_root, 6);
        assert!(app.song.play_loop.is_some());
        assert!(
            call(&mut app, "set_song", json!({"key": "H"}))
                .get("error")
                .is_some()
        );
        let harmonic = SCALES.iter().position(|s| *s == "Minor Harmonic");
        assert_eq!(parse_scale("harmonic minor"), harmonic);
        let made = ok(call(
            &mut app,
            "create_channel",
            json!({"kind": "Effect", "name": "Space"}),
        ));
        let id = made["channel_id"].clone();
        assert_eq!(made["kind"], "effect");
        ok(call(
            &mut app,
            "rename_channel",
            json!({"channel_id": id, "name": "Hall"}),
        ));
        assert_eq!(app.song.channels[1].name, "Hall");
        ok(call(&mut app, "delete_channel", json!({"channel_id": id})));
        assert_eq!(app.song.channels.len(), 1);
        assert!(
            call(&mut app, "delete_channel", json!({"channel_id": 0}))
                .get("error")
                .is_some()
        );
    }

    #[test]
    fn an_assistant_builds_its_own_effect_chain() {
        let mut app = HoneydewApp::default();
        let (index, channel_id) = synth_channel(&mut app, SynthKind::MiniSynth);
        let list = ok(call(
            &mut app,
            "list_modules",
            json!({"channel_id": channel_id}),
        ));
        let modules = list["modules"].as_array().unwrap();
        assert!(
            modules
                .iter()
                .any(|m| m["kind"] == "effect" && m["fits"] == true)
        );
        let effect = modules.iter().find(|m| m["kind"] == "effect").unwrap();
        let added = ok(call(
            &mut app,
            "add_module",
            json!({"channel_id": channel_id, "module": effect["module"]}),
        ));
        let module_id = added["module_id"].as_i64().unwrap() as i32;
        assert_eq!(app.song.channels[index].rack.modules.len(), 2);
        assert_eq!(
            app.song.channels[index].rack.modules[1].instance_id,
            module_id
        );
        // Its Enable, by name and as on/off.
        let set = call(
            &mut app,
            "set_module_params",
            json!({"channel_id": channel_id, "module_id": module_id,
                "changes": [{"name": "Enable", "on": false}]}),
        );
        ok(set);
        assert_eq!(app.song.channels[index].rack.modules[1].params[0], 0.0);
        let bad = call(
            &mut app,
            "set_module_params",
            json!({"channel_id": channel_id, "module_id": module_id,
                "changes": [{"index": 0, "value": 0.5}, {"index": 999, "value": 0.5}]}),
        );
        assert!(bad.get("error").is_some(), "{bad}");
        // Moved first, then taken back, and the add too.
        ok(call(
            &mut app,
            "move_module",
            json!({"channel_id": channel_id, "module_id": module_id, "position": 0}),
        ));
        assert_eq!(
            app.song.channels[index].rack.modules[0].instance_id,
            module_id
        );
        ok(call(&mut app, "revert_sound_edit", json!({})));
        assert_eq!(
            app.song.channels[index].rack.modules[1].instance_id,
            module_id
        );
        ok(call(&mut app, "revert_sound_edit", json!({})));
        assert_eq!(app.song.channels[index].rack.modules[1].params[0], 1.0);
        ok(call(&mut app, "revert_sound_edit", json!({})));
        assert_eq!(app.song.channels[index].rack.modules.len(), 1);
        // No id comes back.
        let again = ok(call(
            &mut app,
            "add_module",
            json!({"channel_id": channel_id, "module": effect["module"]}),
        ));
        assert!(again["module_id"].as_i64().unwrap() as i32 > module_id);
        let rack = ok(call(
            &mut app,
            "get_rack",
            json!({"channel_id": channel_id}),
        ));
        assert_eq!(rack["modules"].as_array().unwrap().len(), 2);
        ok(call(
            &mut app,
            "remove_module",
            json!({"channel_id": channel_id, "module_id": again["module_id"]}),
        ));
        assert_eq!(app.song.channels[index].rack.modules.len(), 1);
    }

    #[test]
    fn instruments_go_only_where_notes_play() {
        let mut app = HoneydewApp::default();
        let fx = ok(call(&mut app, "create_channel", json!({"kind": "fx"})));
        let refused = call(
            &mut app,
            "add_module",
            json!({"channel_id": fx["channel_id"], "module": "SuperSaw"}),
        );
        assert!(refused.get("error").is_some(), "{refused}");
        assert_eq!(find_entry("synth:23"), find_entry("supersaw"));
        assert!(find_entry("no such module").is_none());
    }

    #[test]
    fn built_in_parameters_are_read_and_applied_atomically() {
        let mut app = HoneydewApp::default();
        let (channel, channel_id) = synth_channel(&mut app, SynthKind::TransistorBass);
        let module_id = app.song.channels[channel].rack.modules[0].instance_id;
        let found = app.control_call(
            json!({"action": "instrument_params", "channel_id": channel_id}),
            0,
        );
        let params = &found["result"]["modules"][0]["parameters"];
        assert_eq!(found["result"]["modules"][0]["module_id"], module_id);
        assert_eq!(params[9]["name"], "Drive");
        let bad = app.control_call(
            json!({"action": "set_instrument_params", "edit": {
                "channel_id": channel_id, "module_id": module_id,
                "changes": [{"index": 2, "value": 0.45}, {"index": 99, "value": 0.5}]
            }}),
            0,
        );
        assert!(bad.get("error").is_some(), "{bad}");
        assert_eq!(app.song.channels[channel].rack.modules[0].params[2], 1.0);
        let changed = app.control_call(
            json!({"action": "set_instrument_params", "edit": {
                "channel_id": channel_id, "module_id": module_id,
                "changes": [{"index": 2, "value": 0.45}, {"index": 9, "value": 0.8}]
            }}),
            0,
        );
        assert_eq!(changed["result"]["changed"], 2, "{changed}");
        assert_eq!(app.song.channels[channel].rack.modules[0].params[2], 0.45);
        assert_eq!(app.song.channels[channel].rack.modules[0].params[9], 0.8);
        let read = ok(call(
            &mut app,
            "get_module_params",
            json!({"channel_id": channel_id, "module_id": module_id}),
        ));
        assert_eq!(read["parameters"][9]["value"], 0.8_f32);
    }

    #[test]
    fn a_revert_never_undoes_the_users_own_change_unless_forced() {
        let mut app = HoneydewApp::default();
        let (index, channel_id) = synth_channel(&mut app, SynthKind::MiniSynth);
        let module_id = app.song.channels[index].rack.modules[0].instance_id;
        let which = json!({"channel_id": channel_id, "module_id": module_id});
        let mut set = which.clone();
        set["changes"] = json!([{"index": 0, "on": false}]);
        ok(call(&mut app, "set_module_params", set));
        // The user turns it on again, and another module of the rack is left alone by a revert.
        app.song.channels[index].rack.modules[0].params[0] = 1.0;
        let refused = call(&mut app, "revert_sound_edit", json!({}));
        assert!(
            refused["error"].as_str().unwrap().contains("force"),
            "{refused}"
        );
        assert_eq!(app.song.channels[index].rack.modules[0].params[0], 1.0);
        ok(call(&mut app, "revert_sound_edit", json!({"force": true})));
        assert_eq!(app.song.channels[index].rack.modules[0].params[0], 1.0);
        assert!(
            call(&mut app, "revert_sound_edit", json!({}))
                .get("error")
                .is_some()
        );
    }

    #[test]
    fn edits_work_in_the_background_exports_and_pad_removals_too_and_none_when_turned_off() {
        let mut app = HoneydewApp::default();
        let edit = json!({"action": "set_song", "args": {"tempo_bpm": 90.0}});
        ok(app.control_call_as(edit, 0, true));
        assert_eq!(app.song.tempo_bpm, 90.0);
        let edit = json!({"action": "set_song", "args": {"tempo_bpm": 100.0}});
        let read = app.control_call_as(json!({"action": "song"}), 0, true);
        assert!(read.get("error").is_none(), "{read}");
        app.settings.mcp_allow_edits = false;
        assert_eq!(app.control_call(edit.clone(), 0)["error"], READ_ONLY);
        assert_eq!(app.song.tempo_bpm, 90.0);
        app.control_call(json!({"action": "play"}), 0);
        assert!(app.main_screen.playing);
        app.settings.mcp_allow_edits = true;
        ok(app.control_call(edit, 0));
        assert_eq!(app.song.tempo_bpm, 100.0);
        // Noted, and its undo step named for it.
        let line = app.control_activity()[0].clone();
        assert!(
            line.contains("set_song (tempo_bpm=100.0) · ok: set the song's tempo"),
            "{line}"
        );
        let label = app.history.undo_label();
        assert_eq!(label, Some("Assistant: set the song's tempo bpm"));
    }

    #[test]
    fn mix_post_gain_and_wet_pan_are_parameters_too() {
        let mut app = HoneydewApp::default();
        let (index, channel_id) = synth_channel(&mut app, SynthKind::MiniSynth);
        let module_id = app.song.channels[index].rack.modules[0].instance_id;
        let which = json!({"channel_id": channel_id, "module_id": module_id});
        let read = ok(call(&mut app, "get_module_params", which.clone()));
        let params = read["parameters"].as_array().unwrap();
        assert!(
            params
                .iter()
                .any(|p| p["index"] == -2 && p["name"] == "Mix")
        );
        let mut set = which;
        set["changes"] = json!([{"name": "mix", "value": 0.25}, {"index": -1, "value": 0.75}]);
        ok(call(&mut app, "set_module_params", set));
        let module = &app.song.channels[index].rack.modules[0];
        assert_eq!(module.param(-2), Some(0.25));
        assert_eq!(module.param(-1), Some(0.75));
        ok(call(&mut app, "revert_sound_edit", json!({})));
        let module = &app.song.channels[index].rack.modules[0];
        assert_eq!(module.param(-2), Some(1.0));
    }

    #[test]
    fn sends_go_to_a_new_effect_channel_and_off_the_master() {
        let mut app = HoneydewApp::default();
        let (index, channel_id) = synth_channel(&mut app, SynthKind::MiniSynth);
        let routed = ok(call(
            &mut app,
            "set_routing",
            json!({"channel_id": channel_id, "changes": [
                {"new_effect_channel": "Space", "level": 0.5},
                {"target_channel_id": 0, "remove": true}
            ]}),
        ));
        let space = routed["created_channels"][0]["channel_id"]
            .as_i64()
            .unwrap() as i32;
        let sends = &app.song.channels[index].file.sends;
        assert_eq!(sends.len(), 1);
        assert_eq!((sends[0].target_channel_id, sends[0].level), (space, 0.5));
        assert_eq!(routed["reaches_master"], true);
        // A send back would be a loop.
        let looped = call(
            &mut app,
            "set_routing",
            json!({"channel_id": space, "changes": [{"target_channel_id": channel_id}]}),
        );
        assert!(looped.get("error").is_some(), "{looped}");
        let mixer = app.control_call(json!({"action": "mixer"}), 0);
        let row = (mixer["result"]["channels"].as_array().unwrap().iter())
            .find(|c| c["id"] == channel_id)
            .cloned()
            .unwrap_or_default();
        assert_eq!(row["sends"][0]["target_name"], "Space", "{mixer}");
    }

    #[test]
    fn notes_and_clips_are_edited_in_place() {
        let mut app = HoneydewApp::default();
        app.control_call(
            json!({"action": "set_song", "args": {"beats_per_bar": 3}}),
            0,
        );
        assert_eq!(app.song.time_sig.beats_per_bar, 3);
        let made = ok(app.control_call(
            json!({"action": "arrange", "arrangement": {"tracks": [{
                "target": {"kind": "new", "instrument": "SuperSaw"}, "start_bar": 0, "bars": 32,
                "notes": [{"beat": 0.0, "length_beats": 1.0, "key": 60, "velocity": 200}]}]}}),
            0,
        ));
        let created = &made["created"][0];
        let (channel_id, clip_id) = (created["channel_id"].clone(), created["clip_id"].clone());
        let which = json!({"channel_id": channel_id, "clip_id": clip_id});
        let mut edit = which.clone();
        edit["transpose"] = json!(2);
        edit["add"] = json!([{"beat": 1.0, "length_beats": 0.5, "key": 64, "velocity": 100}]);
        ok(call(&mut app, "edit_notes", edit));
        let clip = ok(call(&mut app, "get_clip", which.clone()));
        assert_eq!(clip["notes"][0]["key"], 62);
        assert_eq!(clip["notes"][1]["key"], 64);
        let mut change = which.clone();
        change["change"] = json!([{"beat": 1.0, "key": 64, "velocity": 50}]);
        change["remove"] = json!([{"beat": 0.0, "key": 62}]);
        ok(call(&mut app, "edit_notes", change));
        let clip = ok(call(&mut app, "get_clip", which.clone()));
        assert_eq!(clip["notes"].as_array().unwrap().len(), 1);
        assert_eq!(clip["notes"][0]["velocity"], 50);
        // Duplicated past it, then moved over the copy: refused.
        let mut copy = which.clone();
        copy["duplicate_to_bar"] = json!(32);
        let copied = ok(call(&mut app, "edit_clip", copy));
        assert!(copied["new_clip_id"].as_u64().is_some(), "{copied}");
        let mut over = which.clone();
        over["move_to_bar"] = json!(16);
        assert!(call(&mut app, "edit_clip", over).get("error").is_some());
        let mut muted = which;
        muted["muted"] = json!(true);
        ok(call(&mut app, "edit_clip", muted));
    }

    #[test]
    fn automation_is_drawn_on_a_new_track() {
        let mut app = HoneydewApp::default();
        let (index, channel_id) = synth_channel(&mut app, SynthKind::MiniSynth);
        let drawn = ok(call(
            &mut app,
            "add_automation",
            json!({"channel_id": channel_id, "parameter": "Pan", "start_bar": 1, "bars": 2,
                "points": [{"beat": 0.0, "value": 0.0}, {"beat": 4.0, "value": 1.0}]}),
        ));
        let lane = drawn["lane"].as_u64().unwrap() as usize;
        let track = &app.song.channels[index].lanes[lane];
        assert_eq!(track.kind, LaneKind::Automation);
        // The two points, and the steps drawn between them (0.0.32: smooth, as one drawn by hand).
        let points =
            crate::song::points::points(&track.clips[0], crate::song::points::PointKey::Automation);
        assert_eq!(points.len(), 2);
        assert!(track.clips[0].events.len() > 2);
        let bad = call(
            &mut app,
            "add_automation",
            json!({"channel_id": channel_id, "parameter": "Pan", "start_bar": 2, "bars": 1,
                "points": [{"beat": 0.0, "value": 0.5}]}),
        );
        assert!(bad.get("error").is_some(), "{bad}");
    }

    #[test]
    fn a_drum_pad_keys_a_sidechain() {
        let mut app = HoneydewApp::default();
        let (index, channel_id) = synth_channel(&mut app, SynthKind::MiniSynth);
        let drums = app.song.insert_channel(2, ChannelKind::Drums).unwrap();
        let drums_id = app.song.channels[drums].id;
        let module_id = app.song.channels[index].rack.add(8);
        ok(call(
            &mut app,
            "set_sidechain",
            json!({"channel_id": channel_id, "module_id": module_id,
                "source_channel_id": drums_id, "pad": 0}),
        ));
        let module = app.song.channels[index].rack.get(module_id).unwrap();
        assert_eq!(module.sidechain, Some(drums_id));
        assert!(module.key_pad.is_some());
        ok(call(&mut app, "revert_sound_edit", json!({})));
        let module = app.song.channels[index].rack.get(module_id).unwrap();
        assert_eq!((module.sidechain, module.key_pad), (None, None));
    }

    #[test]
    fn external_plugin_module_cannot_be_edited_as_built_in() {
        let mut song = Song::default();
        let index = song.insert_channel(1, ChannelKind::Instrument).unwrap();
        let module_id = song.channels[index]
            .rack
            .add(crate::song::plugin::PLUGIN_INSTRUMENT);
        let request: SetInstrumentParams = serde_json::from_value(json!({
            "channel_id": song.channels[index].id, "module_id": module_id,
            "changes": [{"index": 0, "value": 0.0}]
        }))
        .unwrap();
        assert!(set_instrument_params(&mut song, request).is_err());
    }
}
