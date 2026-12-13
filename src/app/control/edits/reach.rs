//! The MCP tools that reach the rest of the app: automation edits, drum pads, clip splits, channel order and colour,
//! saved presets, songs (save, open, new) and exports. Each validates all it was given before it changes anything,
//! as the others do. Nothing here touches the app's settings.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::super::super::HoneydewApp;
use super::{Answer, channel_index, find_any_clip, parse, valid_name};
use crate::params::DRUM_SLOT_PARAMS;
use crate::project_files::{FileKind, PresetSource, Replace, file_kind, plain_name};
use crate::song::points::{self, PointKey};
use crate::song::{Channel, Clip, LaneKind, PPQ, SamplerSlot};
use crate::ui::drums::PAD_COUNT;
use crate::ui::save_dialog::ExportFormat;
use crate::ui::step_seq::StepAction;
use crate::ui::views::SongEdit;
use crate::ui::views::drum_editor::edit_pads;
use crate::ui::views::sample_picker::{load_sample, sample_files};

/// How many samples or songs a list gives at once.
const PAGE: usize = 100;
/// The built-in one-shots a pad can play without a file (the default kit's), drawn from code.
const BUILT_IN_PADS: [&str; 8] = [
    "Kick",
    "Snare",
    "Clap",
    "Closed Hat",
    "Open Hat",
    "Tom",
    "Perc",
    "Crash",
];

/// One automation point: where in the clip (beats) and the value (0–1).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AutoPoint {
    beat: f64,
    value: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditAutomation {
    channel_id: i32,
    clip_id: u32,
    lane: Option<usize>,
    #[serde(default)]
    clear: bool,
    /// The beats of the points to remove.
    #[serde(default)]
    remove: Vec<f64>,
    /// Points added, or moved to a new value where one is at that beat.
    #[serde(default)]
    set: Vec<AutoPoint>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteTrack {
    channel_id: i32,
    lane: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelArgs {
    channel_id: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditPads {
    channel_id: i32,
    changes: Vec<PadChange>,
}

/// A drum pad's parameter set: by name or index, to 0–1.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PadParam {
    name: Option<String>,
    index: Option<usize>,
    value: f64,
}

/// One `edit_drum_pads` change. Pads are named by index, as the hits' keys are, after the changes before it.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum PadChange {
    /// A new pad after the last, with a sample file or a built-in one-shot (or nothing yet).
    Add {
        sample: Option<String>,
        built_in: Option<String>,
        name: Option<String>,
    },
    /// A copy of a pad right after it, its own rack too; with its hits copied onto the new row when `with_hits`.
    Clone {
        pad: usize,
        #[serde(default)]
        with_hits: bool,
    },
    /// The pad and its hits go; the later pads move up one.
    Remove { pad: usize },
    /// The pad (with its hits) moves to place `to`.
    Move { pad: usize, to: usize },
    /// The pad's name, sample, cut group, MIDI note and parameters.
    Set {
        pad: usize,
        name: Option<String>,
        sample: Option<String>,
        built_in: Option<String>,
        cut_group: Option<u8>,
        midi_note: Option<i32>,
        #[serde(default)]
        params: Vec<PadParam>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    query: Option<String>,
    offset: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SplitClip {
    channel_id: i32,
    clip_id: u32,
    lane: Option<usize>,
    /// Where to split, in beats from the clip's start.
    at_beat: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditChannel {
    channel_id: i32,
    name: Option<String>,
    /// 0–1 around the colour wheel.
    color_hue: Option<f64>,
    /// The channel's place in get_song's channel list (0 the top).
    position: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavePreset {
    channel_id: i32,
    module_id: Option<i32>,
    #[serde(default)]
    rack: bool,
    #[serde(default)]
    drum_kit: bool,
    name: String,
    #[serde(default)]
    replace: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveSong {
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenSong {
    song: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportSong {
    format: String,
    name: Option<String>,
    /// MIDI only: that channel alone.
    channel_id: Option<i32>,
    /// Audio: one file per mixer track; an FLP: with its rendered audio.
    #[serde(default)]
    split: bool,
}

/// The automation clip `clip_id` of `channel`, on track `lane` or the first automation track holding one.
fn automation_clip(
    channel: &Channel,
    clip_id: u32,
    lane: Option<usize>,
) -> Result<(usize, &Clip), String> {
    (channel.lanes.iter().enumerate())
        .filter(|(i, _)| lane.is_none_or(|n| n == *i))
        .filter(|(_, l)| l.kind == LaneKind::Automation)
        .find_map(|(i, l)| Some((i, l.clips.iter().find(|c| c.id == clip_id)?)))
        .ok_or_else(|| {
            format!(
                "automation clip {clip_id} is not on channel {}: see get_song",
                channel.id
            )
        })
}

/// A beat in a clip as a tick, 0 or more.
fn beat_tick(beat: f64) -> Result<u32, String> {
    if !beat.is_finite() || beat < 0.0 {
        return Err("a beat must be 0 or more".into());
    }
    Ok((beat * f64::from(PPQ)).round() as u32)
}

/// The page of `all` an assistant asked for, as paths and names.
fn page(all: &[PathBuf], offset: usize) -> Value {
    let items: Vec<Value> = (all.iter().skip(offset).take(PAGE))
        .map(|path| {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            json!({"name": name, "path": path.to_string_lossy()})
        })
        .collect();
    let next = (offset + PAGE < all.len()).then_some(offset + PAGE);
    json!({"total": all.len(), "offset": offset, "items": items, "next_offset": next})
}

/// `paths` whose path holds `query` (any case; every one without).
fn matching(paths: Vec<PathBuf>, query: Option<&str>) -> Vec<PathBuf> {
    let query = query.unwrap_or_default().trim().to_lowercase();
    (paths.into_iter())
        .filter(|p| query.is_empty() || p.to_string_lossy().to_lowercase().contains(&query))
        .collect()
}

/// The one of `all` that `wanted` names: its whole path, or its name without the extension (any case).
pub(super) fn pick<'a>(
    all: &'a [PathBuf],
    wanted: &str,
    what: &str,
    list: &str,
) -> Result<&'a Path, String> {
    let stem = |p: &Path| {
        (p.file_stem().unwrap_or_default())
            .to_string_lossy()
            .to_lowercase()
    };
    let wanted = wanted.trim();
    (all.iter().find(|p| p.to_string_lossy() == wanted))
        .or_else(|| all.iter().find(|p| stem(p) == wanted.to_lowercase()))
        .map(PathBuf::as_path)
        .ok_or_else(|| format!("no {what} {wanted:?}: see {list}"))
}

/// Gives `slot` the built-in one-shot `name` ([`BUILT_IN_PADS`]), drawn from code: no file.
fn give_built_in(slot: &mut SamplerSlot, name: &str) -> Result<(), String> {
    let found = (BUILT_IN_PADS.iter())
        .find(|p| p.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| format!("the built-in sounds: {}", BUILT_IN_PADS.join(", ")))?;
    slot.name = format!("Synth {found}");
    slot.folder = format!("Built-in/{found}");
    slot.file.path = None;
    slot.file.preset_path.clear();
    slot.file.provenance.clear();
    Ok(())
}

/// A pad as `get_drum_pads` lists it.
fn pad_json(channel: &Channel, index: usize, slot: &SamplerSlot) -> Value {
    let params: Vec<Value> = (DRUM_SLOT_PARAMS.iter().zip(slot.params))
        .enumerate()
        .map(|(i, (spec, value))| {
            json!({
                "index": i,
                "name": spec.name,
                "value": value,
                "display": spec.display_text(value),
                "default": spec.default,
            })
        })
        .collect();
    let id = slot.file.id;
    let modules = (channel.rack.modules.iter())
        .filter(|m| m.pad == Some(id))
        .count();
    let sample = match &slot.file.path {
        Some(_) => slot.file.preset_path.clone(),
        None if slot.folder.starts_with("Built-in/") => format!("built-in: {}", slot.pad_name()),
        None => String::new(),
    };
    json!({
        "index": index,
        "name": channel.drum_kit.as_ref().map(|k| k.numbered_name(index)),
        "custom_name": slot.file.custom_pad_name,
        "sample_name": slot.name,
        "sample": sample,
        "cut_group": slot.cut_group,
        "midi_note": channel.drum_kit.as_ref().and_then(|k| k.pad_note(index)),
        "module_count": modules,
        "params": params,
    })
}

/// A pad parameter's index in [`DRUM_SLOT_PARAMS`], by name or index.
fn pad_param(param: &PadParam) -> Result<usize, String> {
    let all = || {
        let names: Vec<&str> = DRUM_SLOT_PARAMS.iter().map(|s| s.name).collect();
        format!("a drum pad's parameters: {}", names.join(", "))
    };
    let index = match (&param.name, param.index) {
        (Some(name), None) => (DRUM_SLOT_PARAMS.iter())
            .position(|s| s.name.eq_ignore_ascii_case(name.trim()))
            .ok_or_else(all)?,
        (None, Some(i)) if i < DRUM_SLOT_PARAMS.len() => i,
        _ => return Err(all()),
    };
    if !param.value.is_finite() || !(0.0..=1.0).contains(&param.value) {
        return Err("a pad parameter's value must be from 0 to 1".into());
    }
    Ok(index)
}

/// An export format by name or extension.
fn export_format(name: &str) -> Result<ExportFormat, String> {
    let name = name.trim().to_lowercase();
    let format = match name.as_str() {
        "wav" | "wave" => ExportFormat::Wav,
        "flac" => ExportFormat::Flac,
        "ogg" => ExportFormat::Ogg,
        "mp3" => ExportFormat::Mp3,
        "midi" | "mid" => ExportFormat::Midi,
        "mp4" | "video" => ExportFormat::Mp4,
        "zip" | "archive" => ExportFormat::Zip,
        "flp" => ExportFormat::Flp,
        _ => return Err("the formats: wav, flac, ogg, mp3, midi, mp4, zip, flp".into()),
    };
    if !format.available() {
        return Err(format!("this Honeydew cannot export {name}"));
    }
    Ok(format)
}

impl HoneydewApp {
    /// `edit_automation`: points of one automation clip removed, added or moved, as the automation editor sets them
    /// (its curve steps rebuilt). One undo step.
    pub(super) fn control_edit_automation(&mut self, args: &Value, tick: u64) -> Answer {
        let request: EditAutomation = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        let ch = &self.song.channels[index];
        let (lane, clip) = automation_clip(ch, request.clip_id, request.lane)?;
        let edits = request.remove.len() + request.set.len();
        if edits == 0 && !request.clear {
            return Err("give clear, remove or set".into());
        }
        if edits > super::more::MAX_POINTS {
            return Err(format!(
                "at most {} point edits at once",
                super::more::MAX_POINTS
            ));
        }
        let end = clip.loop_len_beats * f64::from(PPQ);
        let mut pts = match request.clear {
            true => Vec::new(),
            false => points::points(clip, PointKey::Automation),
        };
        for &beat in &request.remove {
            let at = beat_tick(beat)?;
            let before = pts.len();
            pts.retain(|p| p.tick != at);
            if pts.len() == before {
                return Err(format!("no point at beat {beat}: see get_clip"));
            }
        }
        for point in &request.set {
            let at = beat_tick(point.beat)?;
            if f64::from(at) > end + 0.5 {
                return Err("every point must lie inside the clip's loop".into());
            }
            if !point.value.is_finite() || !(0.0..=1.0).contains(&point.value) {
                return Err("a point's value must be from 0 to 1".into());
            }
            let value = points::raw(point.value as f32);
            match pts.iter().position(|p| p.tick == at) {
                Some(i) => pts[i].value = value,
                None => pts.push(points::Point {
                    tick: at,
                    value,
                    shape: Default::default(),
                }),
            }
        }
        if pts.is_empty() {
            return Err(
                "an automation clip keeps at least one point: delete the clip with delete_clip"
                    .into(),
            );
        }
        pts.sort_by_key(|p| p.tick);
        let total = pts.len();
        let name = ch.name.clone();
        let clip = (self.song.channels[index].lanes[lane].clips.iter_mut())
            .find(|c| c.id == request.clip_id)
            .expect("found");
        points::set_points(clip, PointKey::Automation, pts);
        self.song_edited(SongEdit::Final, tick);
        Ok(json!({
            "channel_id": request.channel_id,
            "clip_id": request.clip_id,
            "lane": lane,
            "point_count": total,
            "undo_steps": 1,
            "done": format!("edited automation on {name}"),
        }))
    }

    /// `delete_automation_track`: a whole automation track and its clips. One undo step.
    pub(super) fn control_delete_automation_track(&mut self, args: &Value, tick: u64) -> Answer {
        let request: DeleteTrack = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        let ch = &self.song.channels[index];
        let track = (ch.lanes.get(request.lane))
            .filter(|l| l.kind == LaneKind::Automation)
            .ok_or_else(|| {
                format!(
                    "channel {} has no automation track {}: see get_song",
                    ch.id, request.lane
                )
            })?;
        if request.lane == 0 {
            return Err("this channel's first track is its own: delete its clips instead".into());
        }
        let label = track.label.clone();
        let name = ch.name.clone();
        self.delete_track(index, request.lane, tick);
        let done = match label.as_str() {
            "" => format!("deleted an automation track of {name}"),
            label => format!("deleted the {label} automation of {name}"),
        };
        Ok(json!({"deleted_lane": request.lane, "undo_steps": 1, "done": done}))
    }

    /// `get_drum_pads`: a drum channel's pads with their samples and settings.
    pub(super) fn control_drum_pads(&self, args: &Value) -> Answer {
        let request: ChannelArgs = parse(args)?;
        let ch = &self.song.channels[channel_index(&self.song, request.channel_id)?];
        let kit =
            (ch.drum_kit.as_ref()).ok_or_else(|| format!("channel {} has no drum pads", ch.id))?;
        let pads: Vec<Value> = (kit.slots.iter().enumerate())
            .map(|(i, slot)| pad_json(ch, i, slot))
            .collect();
        Ok(json!({"channel_id": ch.id, "pads": pads, "max_pads": PAD_COUNT}))
    }

    /// `list_samples`: the sample files a drum pad can take, a page at a time.
    pub(super) fn control_list_samples(&mut self, args: &Value) -> Answer {
        let request: ListArgs = parse(args)?;
        let all = matching(
            sample_files(&mut self.files, 20_000),
            request.query.as_deref(),
        );
        let mut answer = page(&all, request.offset.unwrap_or(0));
        answer["built_in"] = json!(BUILT_IN_PADS);
        Ok(answer)
    }

    /// `edit_drum_pads`: pads added, cloned, removed, moved and set, in order. One undo step; removing a pad clears
    /// Honeydew's undo history, as the drum editor's `Delete` does.
    pub(super) fn control_edit_drum_pads(&mut self, args: &Value, tick: u64) -> Answer {
        let request: EditPads = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        if self.song.channels[index].drum_kit.is_none() {
            return Err(format!("channel {} has no drum pads", request.channel_id));
        }
        if request.changes.is_empty() || request.changes.len() > 64 {
            return Err("provide 1–64 pad changes".into());
        }
        let samples = request.changes.iter().any(|c| {
            matches!(
                c,
                PadChange::Add {
                    sample: Some(_),
                    ..
                } | PadChange::Set {
                    sample: Some(_),
                    ..
                }
            )
        });
        let known = match samples {
            true => sample_files(&mut self.files, 20_000),
            false => Vec::new(),
        };
        let mut song = self.song.clone();
        let (mut removed, mut rows) = (false, false);
        let mut done = Vec::new();
        for change in request.changes {
            let kit = song.channels[index].drum_kit.as_mut().expect("checked");
            let pads = kit.slots.len();
            let has = |pad: usize| match pad < pads {
                true => Ok(pad as u8),
                false => Err(format!(
                    "channel {} has no drum pad {pad} (it has {pads}): see get_drum_pads",
                    request.channel_id
                )),
            };
            let full = || format!("a kit holds at most {PAD_COUNT} pads");
            match change {
                PadChange::Add {
                    sample,
                    built_in,
                    name,
                } => {
                    if pads >= PAD_COUNT {
                        return Err(full());
                    }
                    let mut slot = SamplerSlot::default();
                    match (&sample, &built_in) {
                        (Some(_), Some(_)) => {
                            return Err("give sample or built_in, not both".into());
                        }
                        (None, Some(b)) => give_built_in(&mut slot, b)?,
                        _ => {}
                    }
                    if let Some(name) = name {
                        slot.file.custom_pad_name = valid_name(&name)?;
                    }
                    kit.insert_slot(pads, slot);
                    if let Some(wanted) = sample {
                        let path = pick(&known, &wanted, "sample", "list_samples")?;
                        load_sample(kit, Some(pads), path, &self.files)
                            .ok_or("that sample cannot go on a pad")?;
                    }
                    rows = true;
                    done.push(format!("added pad {pads}"));
                }
                PadChange::Clone { pad, with_hits } => {
                    let pad = has(pad)?;
                    if pads >= PAD_COUNT {
                        return Err(full());
                    }
                    let steps = with_hits;
                    edit_pads(&mut song, index, &StepAction::Clone { pad, steps });
                    rows = true;
                    done.push(format!("cloned pad {pad}"));
                }
                PadChange::Remove { pad } => {
                    let pad = has(pad)?;
                    edit_pads(&mut song, index, &StepAction::Delete { pad });
                    removed = true;
                    done.push(format!("removed pad {pad}"));
                }
                PadChange::Move { pad, to } => {
                    let (from, to) = (has(pad)?, has(to)?);
                    edit_pads(&mut song, index, &StepAction::Move { from, to });
                    rows = true;
                    done.push(format!("moved pad {from} to {to}"));
                }
                PadChange::Set {
                    pad,
                    name,
                    sample,
                    built_in,
                    cut_group,
                    midi_note,
                    params,
                } => {
                    let at = has(pad)?;
                    let pad = usize::from(at);
                    let changes: Vec<(usize, f32)> = (params.iter())
                        .map(|p| pad_param(p).map(|i| (i, p.value as f32)))
                        .collect::<Result<_, _>>()?;
                    if cut_group.is_some_and(|g| g > 3) {
                        return Err("cut_group must be 0 (none) or 1–3".into());
                    }
                    if midi_note.is_some_and(|n| !(-1..=127).contains(&n)) {
                        return Err("midi_note must be 0–127, or -1 for the default".into());
                    }
                    let slot = &mut kit.slots[pad];
                    match (&sample, &built_in) {
                        (Some(_), Some(_)) => {
                            return Err("give sample or built_in, not both".into());
                        }
                        (None, Some(b)) => give_built_in(slot, b)?,
                        _ => {}
                    }
                    if let Some(group) = cut_group {
                        slot.cut_group = group;
                    }
                    if let Some(note) = midi_note {
                        slot.file.midi_key = u16::try_from(note).unwrap_or(u16::MAX);
                    }
                    for (i, value) in changes {
                        slot.params[i] = value;
                    }
                    if let Some(wanted) = sample {
                        let path = pick(&known, &wanted, "sample", "list_samples")?;
                        load_sample(kit, Some(pad), path, &self.files)
                            .ok_or("that sample cannot go on a pad")?;
                    }
                    if let Some(name) = name {
                        let name = match name.trim() {
                            "" => String::new(),
                            name => valid_name(name)?,
                        };
                        edit_pads(&mut song, index, &StepAction::Rename { pad: at, name });
                        rows = true;
                    }
                    done.push(format!("set pad {pad}"));
                }
            }
        }
        self.song = song;
        // New samples are read again for the engine the edit builds.
        self.audio.samples.forget_missing();
        let edit = match removed || rows {
            true => SongEdit::Final,
            false => SongEdit::RackRebuild,
        };
        self.song_edited(edit, tick);
        // As the drum editor's `Delete`: a removed row's step cannot be undone.
        if removed {
            self.history = crate::history::History::new(&self.song);
        }
        let ch = &self.song.channels[index];
        let kit = ch.drum_kit.as_ref().expect("checked");
        let pads: Vec<Value> = (kit.slots.iter().enumerate())
            .map(|(i, slot)| pad_json(ch, i, slot))
            .collect();
        let undo = match (removed, rows) {
            (true, _) => "removing a pad cleared Honeydew's undo history",
            (false, true) => "one undo step",
            (false, false) => "pad settings are not on Honeydew's undo: set them back to revert",
        };
        Ok(json!({
            "channel_id": ch.id,
            "pads": pads,
            "undo": undo,
            "done": format!("{} on {}", done.join(", "), ch.name),
        }))
    }

    /// `split_clip`: a clip cut in two at a beat, as the playlist's `Slice` does. One undo step.
    pub(super) fn control_split_clip(&mut self, args: &Value, tick: u64) -> Answer {
        let request: SplitClip = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        let ch = &self.song.channels[index];
        let (lane, clip) = find_any_clip(ch, request.clip_id, request.lane)?;
        let at = u64::from(clip.start_tick) + u64::from(beat_tick(request.at_beat)?);
        let name = ch.name.clone();
        let track = &mut self.song.channels[index].lanes[lane];
        let tail = crate::ui::clips::slice(track, request.clip_id, at)
            .ok_or("split strictly inside the clip: at_beat counts from its start")?;
        self.song_edited(SongEdit::Final, tick);
        Ok(json!({
            "channel_id": request.channel_id,
            "lane": lane,
            "clip_id": request.clip_id,
            "new_clip_id": tail,
            "undo_steps": 1,
            "done": format!("split a clip on {name}"),
        }))
    }

    /// `edit_channel`: a channel's name, colour and place in the list. One undo step.
    pub(super) fn control_edit_channel(&mut self, args: &Value, tick: u64) -> Answer {
        let request: EditChannel = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        if request.name.is_none() && request.color_hue.is_none() && request.position.is_none() {
            return Err("give name, color_hue or position".into());
        }
        if index == 0 && (request.name.is_some() || request.position.is_some()) {
            return Err("the master keeps its name and place; only its colour changes".into());
        }
        let name = request.name.as_deref().map(valid_name).transpose()?;
        if request
            .color_hue
            .is_some_and(|h| !h.is_finite() || !(0.0..=1.0).contains(&h))
        {
            return Err("color_hue must be from 0 to 1".into());
        }
        let others = self.song.channels.len() - 1;
        if request.position.is_some_and(|p| p >= others) {
            return Err(format!("position must be 0–{}", others.saturating_sub(1)));
        }
        let mut what = Vec::new();
        let ch = &mut self.song.channels[index];
        if let Some(name) = name {
            ch.name = name;
            what.push("renamed");
        }
        if let Some(hue) = request.color_hue {
            ch.hue = hue as f32;
            what.push("recoloured");
        }
        let mut moved = false;
        if let Some(position) = request.position {
            let song = &self.song;
            let mut order: Vec<usize> = (1..song.channels.len()).filter(|&c| c != index).collect();
            order.insert(position, index);
            let master = (song.master_below)
                .and_then(|id| order.iter().position(|&c| song.channels[c].id == id))
                .map_or(0, |p| p + 1);
            order.insert(master, 0);
            let before: Vec<i32> = song.channels.iter().map(|c| c.id).collect();
            // As a track header's drop: one undo step, a rename or new colour in it too.
            match self.song.file.folders.is_empty() {
                true => self.set_playlist(&order, tick),
                false => self.drop_tracks(&order, None, tick),
            }
            moved = self.song.channels.iter().map(|c| c.id).ne(before);
            if moved {
                what.push("moved");
            }
        }
        if what.is_empty() {
            return Err("nothing changed: the channel is there already".into());
        }
        if !moved {
            self.song_edited(SongEdit::Final, tick);
        }
        let at = channel_index(&self.song, request.channel_id)?;
        let ch = &self.song.channels[at];
        Ok(json!({
            "channel_id": ch.id,
            "name": ch.name,
            "color_hue": ch.hue,
            "position": at.saturating_sub(1),
            "undo_steps": 1,
            "done": format!("{} {}", what.join(", "), ch.name),
        }))
    }

    /// `save_preset`: a module's, a rack's or a drum kit's preset written to the user's folders, as `Save preset`.
    pub(super) fn control_save_preset(&mut self, args: &Value) -> Answer {
        let request: SavePreset = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        let ch = &self.song.channels[index];
        let live = |modules| crate::ui::rack::with_live_states(ch.id, modules);
        let (source, what) = match (request.module_id, request.rack, request.drum_kit) {
            (Some(id), false, false) => {
                let module = ch.rack.get(id).ok_or_else(|| {
                    format!("module {id} is not on channel {}: see get_rack", ch.id)
                })?;
                let module = live(vec![module.clone()]).remove(0);
                let what = format!("{} preset", module.title());
                (PresetSource::Module(module), what)
            }
            (None, true, false) => {
                let modules: Vec<_> = (ch.rack.modules.iter())
                    .filter(|m| m.pad.is_none())
                    .cloned()
                    .collect();
                if modules.is_empty() {
                    return Err("the rack is empty".into());
                }
                let source = PresetSource::Rack {
                    name: ch.name.clone(),
                    modules: live(modules),
                };
                (source, "rack preset".to_owned())
            }
            (None, false, true) => {
                let kit = (ch.drum_kit.clone())
                    .ok_or_else(|| format!("channel {} has no drum pads", ch.id))?;
                let source = PresetSource::Drumset {
                    name: ch.name.clone(),
                    kit,
                };
                (source, "drum kit".to_owned())
            }
            _ => return Err("give one of module_id, rack: true or drum_kit: true".into()),
        };
        let channel_id = ch.id;
        let (path, asked) =
            (self.files).save_preset_now(source, channel_id, &request.name, request.replace)?;
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let done = match asked {
            true => format!("asked to replace the {what} {name}"),
            false => format!("saved the {what} {name}"),
        };
        let note = asked.then_some(
            "the preset exists: Honeydew asks the user to replace it, keep both or cancel",
        );
        Ok(json!({"path": path.to_string_lossy(), "asked": asked, "note": note, "done": done}))
    }

    /// The songs in Honeydew's song library, depth first.
    fn library_songs(&self) -> Vec<PathBuf> {
        let library = &self.files.library;
        let mut found = Vec::new();
        let mut folders: Vec<(Option<PathBuf>, usize)> = vec![(None, 0)];
        while let Some((folder, depth)) = folders.pop() {
            let mut entries = library.list(folder.as_deref()).unwrap_or_default();
            entries.retain(|e| !e.name.starts_with('.') && e.name != "Recently Deleted");
            entries.sort_by(|a, b| crate::ui::preset_picker::natural(&a.name, &b.name));
            let songs = (entries.iter())
                .filter(|e| !e.is_folder && file_kind(&e.path) == Some(FileKind::Song));
            found.extend(songs.map(|e| e.path.clone()));
            if depth < 6 {
                let inner = entries.into_iter().filter(|e| e.is_folder).rev();
                folders.extend(inner.map(|e| (Some(e.path), depth + 1)));
            }
            if found.len() >= 20_000 {
                break;
            }
        }
        found
    }

    /// `list_songs`: the songs in Honeydew's library, a page at a time, and the open one's file.
    pub(super) fn control_list_songs(&self, args: &Value) -> Answer {
        let request: ListArgs = parse(args)?;
        let all = matching(self.library_songs(), request.query.as_deref());
        let mut answer = page(&all, request.offset.unwrap_or(0));
        answer["open_song"] = (self.files.song_file())
            .map(|p| p.to_string_lossy().into_owned())
            .into();
        answer["unsaved_changes"] = self.files.modified().into();
        Ok(answer)
    }

    /// `save_song`: the song saved into the songs folder (under `title`, when given), never over another song.
    pub(super) fn control_save_song(&mut self, args: &Value, tick: u64) -> Answer {
        let request: SaveSong = parse(args)?;
        if let Some(title) = &request.title {
            let title = valid_name(title)?;
            plain_name(&title, "flm")?;
            if title != self.song.title {
                self.song.title = title;
                self.song_edited(SongEdit::Param, tick);
            }
        }
        let name = self.files.proposed_name(&self.song);
        self.files.save_quietly(&self.song);
        Ok(json!({
            "name": name,
            "note": "Honeydew shows Saved! once it is written, or why not",
            "done": format!("saved the song {name}"),
        }))
    }

    /// `open_song` and `new_song`: the user is asked first, every time (`Yes` / `Cancel`), then about unsaved
    /// changes, as for any replacement. The song is replaced once they answer, after this call.
    fn control_replace(&mut self, what: Replace, lines: Vec<String>, name: &str) -> Answer {
        self.files.ask_replace(what, lines)?;
        Ok(json!({
            "asked": true,
            "note": "Honeydew asks the user first (and about unsaved changes); read get_song later to see \
                     whether it was replaced",
            "done": format!("asked to {name}"),
        }))
    }

    pub(super) fn control_open_song(&mut self, args: &Value) -> Answer {
        let request: OpenSong = parse(args)?;
        let all = self.library_songs();
        let path = pick(&all, &request.song, "song", "list_songs")?.to_owned();
        let name = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let lines = vec![
            "The assistant wants to open this song:".into(),
            name.clone(),
        ];
        self.control_replace(Replace::Open(path), lines, &format!("open {name}"))
    }

    pub(super) fn control_new_song(&mut self) -> Answer {
        let lines = vec!["The assistant wants to start a new song.".into()];
        self.control_replace(Replace::New, lines, "start a new song")
    }

    /// `export_song`: the song rendered to audio or video, or written as MIDI or a project archive, into the user's
    /// folders, as Quick Render does. A file that is there already makes Honeydew ask the user.
    pub(super) fn control_export_song(&mut self, args: &Value) -> Answer {
        let request: ExportSong = parse(args)?;
        let format = export_format(&request.format)?;
        let name = match &request.name {
            Some(name) => plain_name(name, format.ext())?,
            None => self.files.proposed_name(&self.song),
        };
        let only = match request.channel_id {
            None => None,
            Some(_) if format != ExportFormat::Midi => {
                return Err("channel_id is for a MIDI export of one channel".into());
            }
            Some(id) => Some(channel_index(&self.song, id)?),
        };
        match only {
            Some(index) => self.files.save_as_midi(&self.song, index, &name),
            None => self.files.export(&self.song, format, &name, request.split),
        }
        let folder = format.folder();
        let note = match format.is_rendered() {
            true => "it renders behind Honeydew's busy screen; the user can cancel it",
            false => "Honeydew shows Saved! once it is written, or why not",
        };
        Ok(json!({
            "file": format!("{name}.{}", format.ext()),
            "folder": folder,
            "note": note,
            "done": format!("exported {name}.{}", format.ext()),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::{ChannelKind, SynthKind};

    fn call(app: &mut HoneydewApp, action: &str, args: Value) -> Value {
        app.control_call(json!({"action": action, "args": args}), 0)
    }

    fn ok(answer: Value) -> Value {
        assert!(answer.get("error").is_none(), "{answer}");
        answer["result"].clone()
    }

    const FILE_ACTIONS: [&str; 5] = [
        "save_song",
        "open_song",
        "new_song",
        "export_song",
        "save_preset",
    ];

    fn refused(answer: Value) {
        assert!(answer.get("error").is_some(), "{answer}");
    }

    #[test]
    fn automation_points_are_edited_and_the_track_deleted() {
        let mut app = HoneydewApp::default();
        let index = (app.song)
            .insert_channel(1, ChannelKind::Synth(SynthKind::MiniSynth))
            .unwrap();
        let channel_id = app.song.channels[index].id;
        let drawn = ok(call(
            &mut app,
            "add_automation",
            json!({"channel_id": channel_id, "parameter": "Pan", "start_bar": 0, "bars": 2,
                "points": [{"beat": 0.0, "value": 0.0}, {"beat": 4.0, "value": 1.0}]}),
        ));
        let lane = drawn["lane"].as_u64().unwrap() as usize;
        let clip_id = app.song.channels[index].lanes[lane].clips[0].id;
        let which = json!({"channel_id": channel_id, "clip_id": clip_id, "lane": lane});
        let mut edit = which.clone();
        edit["set"] = json!([{"beat": 2.0, "value": 0.5}]);
        edit["remove"] = json!([4.0]);
        assert_eq!(
            ok(call(&mut app, "edit_automation", edit))["point_count"],
            2
        );
        let clip = &app.song.channels[index].lanes[lane].clips[0];
        let ticks: Vec<u32> = points::points(clip, PointKey::Automation)
            .iter()
            .map(|p| p.tick)
            .collect();
        assert_eq!(ticks, [0, 2 * PPQ]);
        // A point that is not there, and a clip left without any: refused.
        let mut missing = which.clone();
        missing["remove"] = json!([3.0]);
        refused(call(&mut app, "edit_automation", missing));
        let mut empty = which;
        empty["clear"] = json!(true);
        refused(call(&mut app, "edit_automation", empty));
        refused(call(
            &mut app,
            "delete_automation_track",
            json!({"channel_id": channel_id, "lane": 0}),
        ));
        let lanes = app.song.channels[index].lanes.len();
        ok(call(
            &mut app,
            "delete_automation_track",
            json!({"channel_id": channel_id, "lane": lane}),
        ));
        assert_eq!(app.song.channels[index].lanes.len(), lanes - 1);
    }

    #[test]
    fn drum_pads_are_added_cloned_moved_set_and_removed() {
        let mut app = HoneydewApp::default();
        let index = app.song.insert_channel(1, ChannelKind::Drums).unwrap();
        let channel_id = app.song.channels[index].id;
        let read = ok(call(
            &mut app,
            "get_drum_pads",
            json!({"channel_id": channel_id}),
        ));
        let pads = read["pads"].as_array().unwrap().len();
        assert!(pads > 2, "{read}");
        assert_eq!(read["pads"][0]["name"], "Kick");
        let changes = json!([
            {"action": "add", "built_in": "Clap", "name": "Boom"},
            {"action": "clone", "pad": 0},
            {"action": "move", "pad": 0, "to": 2},
            {"action": "set", "pad": 2, "cut_group": 2,
                "params": [{"name": "Level", "value": 0.5}]},
        ]);
        let done = ok(call(
            &mut app,
            "edit_drum_pads",
            json!({"channel_id": channel_id, "changes": changes}),
        ));
        assert_eq!(done["pads"].as_array().unwrap().len(), pads + 2);
        let kit = app.song.channels[index].drum_kit.as_ref().unwrap();
        assert_eq!(kit.slots[pads + 1].display_name(), "Boom");
        assert_eq!(kit.slots[pads + 1].folder, "Built-in/Clap");
        assert_eq!(kit.slots[2].pad_name(), "Kick");
        assert_eq!(kit.slots[2].cut_group, 2);
        assert_eq!(kit.slots[2].params[0], 0.5);
        // A bad change refuses them all.
        let bad = json!([{"action": "remove", "pad": 0}, {"action": "move", "pad": 0, "to": 99}]);
        refused(call(
            &mut app,
            "edit_drum_pads",
            json!({"channel_id": channel_id, "changes": bad}),
        ));
        let kit = app.song.channels[index].drum_kit.as_ref().unwrap();
        assert_eq!(kit.slots.len(), pads + 2);
        let remove = json!([{"action": "remove", "pad": 0}]);
        ok(call(
            &mut app,
            "edit_drum_pads",
            json!({"channel_id": channel_id, "changes": remove}),
        ));
        let kit = app.song.channels[index].drum_kit.as_ref().unwrap();
        assert_eq!(kit.slots.len(), pads + 1);
    }

    #[test]
    fn clips_split_and_channels_are_renamed_recoloured_and_moved() {
        let mut app = HoneydewApp::default();
        let made = ok(app.control_call(
            json!({"action": "arrange", "arrangement": {"tracks": [
                {"target": {"kind": "new", "instrument": "MiniSynth", "name": "Lead"},
                 "start_bar": 0, "bars": 2, "notes": [
                    {"beat": 0.0, "length_beats": 1.0, "key": 60, "velocity": 200},
                    {"beat": 6.0, "length_beats": 1.0, "key": 62, "velocity": 200}]},
                {"target": {"kind": "new", "instrument": "MiniSynth", "name": "Bass"},
                 "start_bar": 0, "bars": 1, "notes": [
                    {"beat": 0.0, "length_beats": 1.0, "key": 36, "velocity": 200}]}]}}),
            0,
        ));
        let lead = made["created"][0]["channel_id"].clone();
        let clip_id = made["created"][0]["clip_id"].clone();
        let split = ok(call(
            &mut app,
            "split_clip",
            json!({"channel_id": lead, "clip_id": clip_id, "at_beat": 4.0}),
        ));
        assert!(split["new_clip_id"].as_u64().is_some(), "{split}");
        refused(call(
            &mut app,
            "split_clip",
            json!({"channel_id": lead, "clip_id": clip_id, "at_beat": 40.0}),
        ));
        let bass = made["created"][1]["channel_id"].as_i64().unwrap() as i32;
        let edited = ok(call(
            &mut app,
            "edit_channel",
            json!({"channel_id": bass, "name": "Sub", "color_hue": 0.25, "position": 0}),
        ));
        assert_eq!(edited["position"], 0);
        assert_eq!(app.song.channels[1].id, bass);
        assert_eq!(app.song.channels[1].name, "Sub");
        assert_eq!(app.song.channels[1].hue, 0.25);
        refused(call(
            &mut app,
            "edit_channel",
            json!({"channel_id": 0, "name": "Main"}),
        ));
        refused(call(
            &mut app,
            "edit_channel",
            json!({"channel_id": bass, "position": 9}),
        ));
    }

    #[test]
    fn file_actions_need_allow_files_and_a_new_song_asks_first() {
        use crate::project_files::ASSISTANT_TAG;
        use crate::ui::views::{Answer, Overlay};
        let mut app = HoneydewApp::default();
        assert!(!app.settings.mcp_allow_files);
        for action in FILE_ACTIONS {
            assert_eq!(
                call(&mut app, action, json!({}))["error"],
                super::super::NO_FILES
            );
        }
        app.settings.mcp_allow_files = true;
        app.song.title = "Mine".into();
        assert_eq!(ok(call(&mut app, "new_song", json!({})))["asked"], true);
        // Nothing replaced yet, and no second question on top of the first.
        assert_eq!(app.song.title, "Mine");
        refused(call(&mut app, "new_song", json!({})));
        let shown = app.files.take_overlay();
        assert!(
            matches!(
                shown,
                Some(Overlay::Message {
                    tag: ASSISTANT_TAG,
                    ..
                })
            ),
            "{shown:?}"
        );
        assert_eq!(app.files.waiting(), Some(ASSISTANT_TAG));
        let ctx = eframe::egui::Context::default();
        let mut song = app.song.clone();
        let cancelled = app.files.update(&ctx, &mut song, false, Some(Answer::No));
        assert!(cancelled.is_none());
        assert_eq!(app.files.waiting(), None);
        ok(call(&mut app, "new_song", json!({})));
        app.files.take_overlay();
        let opened = app.files.update(&ctx, &mut song, false, Some(Answer::Yes));
        assert!(opened.is_some_and(|s| s.title != "Mine"));
    }

    #[test]
    fn export_formats_and_file_names_are_checked() {
        assert_eq!(export_format("WAV"), Ok(ExportFormat::Wav));
        assert_eq!(export_format("mid"), Ok(ExportFormat::Midi));
        assert!(export_format("exe").is_err());
        assert_eq!(plain_name("Song.WAV", "wav").as_deref(), Ok("Song"));
        assert!(plain_name("a/b", "wav").is_err());
        assert!(plain_name("  ", "wav").is_err());
    }
}
