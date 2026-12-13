//! The MCP tools beyond notes and racks: sends and routing, presets and drum kits, automation, sidechains, note-level
//! edits and clip moves. Each validates all it was given before it changes anything, as the others do.

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};

use super::super::super::HoneydewApp;
use super::super::super::tracks::LaneShift;
use super::{
    Answer, Change, Dial, Note, channel_index, common_params, count, find_any_clip, find_clip,
    find_param, parse, valid_name,
};
use crate::song::{
    AutomationTarget, Channel, Clip, Event, LaneKind, PPQ, SendState, Song, output_bus,
};
use crate::ui::views::SongEdit;
use crate::ui::views::preset_picker::{load_preset_file, preset_files, put_drumset};

/// The most bars a clip may have.
pub(super) const MAX_BARS: u32 = 256;
/// The most notes a clip may hold after an edit (and one track of `apply_arrangement` may write).
pub(super) const MAX_CLIP_NOTES: usize = 16_384;
/// The most note edits one `edit_notes` makes.
const MAX_NOTE_EDITS: usize = 16_384;
/// The most points one automation clip takes from one call.
pub(super) const MAX_POINTS: usize = 8192;
/// The most send changes one `set_routing` makes.
const MAX_SEND_CHANGES: usize = 64;
/// How many presets `list_presets` lists at once.
const PRESET_PAGE: usize = 100;

/// A channel's sends as `get_mixer` and `set_routing` list them.
pub(super) fn sends_json(song: &Song, channel: &Channel) -> Vec<Value> {
    let level = crate::params::CHANNEL_PARAMS[0];
    (channel.file.sends.iter())
        .map(|send| {
            let id = send.target_channel_id;
            let name = match id {
                0 => "Master".to_owned(),
                id => (song.channels.iter().find(|c| c.id == id))
                    .map_or_else(|| format!("channel {id}"), |c| c.name.clone()),
            };
            json!({
                "target_channel_id": id,
                "target_name": name,
                "level": send.level,
                "level_text": level.display_text(send.level),
                "enabled": send.enabled >= 0.5,
            })
        })
        .collect()
}

/// A note or drum event from an assistant's `note`, for a track of `kind` on `channel`, inside a clip `loop_ticks`
/// long.
pub(super) fn note_event(
    channel: &Channel,
    kind: LaneKind,
    note: &Note,
    loop_ticks: f64,
) -> Result<Event, String> {
    let ppq = f64::from(PPQ);
    if !note.beat.is_finite()
        || !note.length_beats.is_finite()
        || note.beat < 0.0
        || note.length_beats <= 0.0
        || (note.beat + note.length_beats) * ppq > loop_ticks + 0.5
        || note.velocity == 0
    {
        return Err("note beat/length must fit in the clip and velocity must be 1–255".into());
    }
    let pos = (note.beat * ppq).round() as u32;
    let pan = match note.pan {
        None => Event::DEFAULT_PAN,
        Some(p) if p.is_finite() && (-1.0..=1.0).contains(&p) => pan_byte(p),
        Some(_) => return Err("a note's pan must be from -1 (left) to 1 (right)".into()),
    };
    if kind == LaneKind::Drums {
        let kit = channel.drum_kit.as_ref();
        if kit.is_none_or(|kit| kit.pad_note(note.key as usize).is_none()) {
            return Err(format!(
                "drum pad {} is not present on channel {}",
                note.key, channel.id
            ));
        }
        if note.slide.is_some() {
            return Err("drum hits do not slide: slide is for pitched notes".into());
        }
        let value = match note.pitch_semitones {
            None => Event::DEFAULT_PITCH,
            Some(st) if st.is_finite() && (-12.0..=12.0).contains(&st) => pitch_value(st),
            Some(_) => return Err("a hit's pitch_semitones must be from -12 to 12".into()),
        };
        let repeat = note.repeat.unwrap_or(0);
        if repeat > 7 {
            return Err("a hit's repeat must be 0–7".into());
        }
        return Ok(Event::Drum {
            pos,
            len_beats: note.length_beats,
            pad: note.key,
            velocity: note.velocity,
            pan,
            value,
            repeat,
        });
    }
    if note.key > 127 {
        return Err("MIDI keys must be 0–127".into());
    }
    if note.pitch_semitones.is_some() || note.repeat.is_some() {
        return Err("pitch_semitones and repeat are for drum hits: change a note's key".into());
    }
    Ok(Event::Note {
        pos,
        len_beats: note.length_beats,
        key: note.key,
        velocity: note.velocity,
        pan,
        slide: note.slide.unwrap_or(false),
    })
}

/// A pan from −1 (left) to 1 (right) as an event stores it: 0…254, 127 the centre.
fn pan_byte(pan: f64) -> u8 {
    (127.0 + pan.clamp(-1.0, 1.0) * 127.0).round() as u8
}

/// An event's stored pan as −1 (left) … 1 (right), to three places.
pub(super) fn pan_of(pan: u8) -> f64 {
    let pan = ((f64::from(pan) - 127.0) / 127.0).clamp(-1.0, 1.0);
    (pan * 1000.0).round() / 1000.0
}

/// A drum hit's pitch of `semitones` (−12 … 12) as it stores it: 0…65534, `0x7FFF` the centre, as the graph lane
/// paints it.
fn pitch_value(semitones: f64) -> u16 {
    let v = ((semitones / 12.0 + 1.0) / 2.0).clamp(0.0, 1.0);
    (65534.0 * v).trunc() as u16
}

/// A drum hit's stored pitch as semitones, to two places.
pub(super) fn pitch_of(value: u16) -> f64 {
    let st = (f64::from(value.min(65534)) / 65534.0 * 2.0 - 1.0) * 12.0;
    (st * 100.0).round() / 100.0
}

/// A note or hit as an assistant's [`Note`] gives it, every field set that its kind has.
fn note_of(event: &Event) -> Option<Note> {
    let ppq = f64::from(PPQ);
    match *event {
        Event::Note {
            pos,
            len_beats,
            key,
            velocity,
            pan,
            slide,
        } => Some(Note {
            beat: f64::from(pos) / ppq,
            length_beats: len_beats,
            key,
            velocity,
            pan: Some(pan_of(pan)),
            slide: Some(slide),
            pitch_semitones: None,
            repeat: None,
        }),
        Event::Drum {
            pos,
            len_beats,
            pad,
            velocity,
            pan,
            value,
            repeat,
        } => Some(Note {
            beat: f64::from(pos) / ppq,
            length_beats: len_beats,
            key: pad,
            velocity,
            pan: Some(pan_of(pan)),
            slide: None,
            pitch_semitones: Some(pitch_of(value)),
            repeat: Some(repeat.min(7)),
        }),
        _ => None,
    }
}

/// A note or hit's (position, key or pad).
fn note_at(event: &Event) -> Option<(u32, u8)> {
    match *event {
        Event::Note { pos, key, .. } => Some((pos, key)),
        Event::Drum { pos, pad, .. } => Some((pos, pad)),
        _ => None,
    }
}

/// A beat as the tick a note there starts on.
fn tick_of(beat: f64) -> Result<u32, String> {
    if !beat.is_finite() || beat < 0.0 {
        return Err("a beat must be 0 or more".into());
    }
    Ok((beat * f64::from(PPQ)).round() as u32)
}

/// A song bar (zero-based, fractions allowed) as a tick, in bars of `bar_beats`.
fn bar_tick(bar: f64, bar_beats: f64) -> Result<u32, String> {
    if !bar.is_finite() || !(0.0..=4095.0).contains(&bar) {
        return Err("a bar must be 0–4095".into());
    }
    Ok((bar * bar_beats * f64::from(PPQ)).round() as u32)
}

/// Whether a clip from `start` lasting `len` ticks would overlap one of `clips` but `except`.
fn overlaps(clips: &[Clip], except: Option<u32>, start: f64, len: f64) -> Option<u32> {
    (clips.iter())
        .filter(|c| Some(c.id) != except)
        .find(|c| {
            let a = f64::from(c.start_tick);
            a < start + len && start < a + c.visible_ticks()
        })
        .map(|c| c.id)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Routing {
    channel_id: i32,
    changes: Vec<SendChange>,
}

/// One `set_routing` change: a send to an existing channel (or to a new effect channel) added, set or removed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendChange {
    target_channel_id: Option<i32>,
    new_effect_channel: Option<String>,
    level: Option<f64>,
    enabled: Option<bool>,
    #[serde(default)]
    remove: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetArgs {
    channel_id: i32,
    module_id: Option<i32>,
    query: Option<String>,
    offset: Option<usize>,
    preset: Option<String>,
}

/// One automation point: where in the clip (beats) and the value (0–1).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    beat: f64,
    value: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddAutomation {
    channel_id: i32,
    module_id: Option<i32>,
    parameter: Option<Value>,
    send_to_channel_id: Option<i32>,
    /// A drum pad's index: the parameter is one of the pad's own (Level, Pan, Speed …).
    pad: Option<usize>,
    start_bar: f64,
    bars: u32,
    points: Vec<Point>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetSidechain {
    channel_id: i32,
    module_id: i32,
    source_channel_id: Option<i32>,
    pad: Option<usize>,
}

/// A note an edit names: where it starts (beats in the clip) and its key or pad.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteRef {
    beat: f64,
    key: u8,
}

/// A note an edit changes: the one at `beat` / `key`, to the values given.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteChange {
    beat: f64,
    key: u8,
    new_beat: Option<f64>,
    new_key: Option<u8>,
    length_beats: Option<f64>,
    velocity: Option<u8>,
    pan: Option<f64>,
    slide: Option<bool>,
    pitch_semitones: Option<f64>,
    repeat: Option<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditNotes {
    channel_id: i32,
    clip_id: u32,
    lane: Option<usize>,
    #[serde(default)]
    clear: bool,
    #[serde(default)]
    remove: Vec<NoteRef>,
    #[serde(default)]
    change: Vec<NoteChange>,
    #[serde(default)]
    add: Vec<Note>,
    transpose: Option<i32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditClip {
    channel_id: i32,
    clip_id: u32,
    lane: Option<usize>,
    move_to_bar: Option<f64>,
    duplicate_to_bar: Option<f64>,
    length_bars: Option<f64>,
    loop_bars: Option<f64>,
    offset_beats: Option<f64>,
    muted: Option<bool>,
}

impl HoneydewApp {
    /// `set_routing`: a channel's sends, to effect channels (a new one too) and the master. One undo step.
    pub(super) fn control_set_routing(&mut self, args: &Value, tick: u64) -> Answer {
        let request: Routing = parse(args)?;
        if request.channel_id == 0 {
            return Err("the master plays to the device: route other channels".into());
        }
        if request.changes.is_empty() || request.changes.len() > MAX_SEND_CHANGES {
            return Err(format!("provide 1–{MAX_SEND_CHANGES} send changes"));
        }
        let mut song = self.song.clone();
        let index = channel_index(&song, request.channel_id)?;
        let mut made = Vec::new();
        for change in request.changes {
            if change
                .level
                .is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
            {
                return Err("a send level must be from 0 to 1 (0.8531 is 0 dB)".into());
            }
            let target = match (change.target_channel_id, change.new_effect_channel) {
                (Some(id), None) => id,
                (None, Some(name)) if !change.remove => {
                    let name = valid_name(&name)?;
                    let at = song.channels[index].file.sends.len();
                    let new = crate::ui::rack::create_send(&mut song, index, at)
                        .ok_or("the song has all the channels it can")?;
                    song.channels[new].name.clone_from(&name);
                    made.push(json!({"channel_id": song.channels[new].id, "name": name}));
                    song.channels[new].id
                }
                _ => {
                    return Err(
                        "give each change a target_channel_id, or a new_effect_channel to add"
                            .into(),
                    );
                }
            };
            let ch = &song.channels[index];
            let at = ch
                .file
                .sends
                .iter()
                .position(|s| s.target_channel_id == target);
            if change.remove {
                let at =
                    at.ok_or_else(|| format!("channel {} has no send to channel {target}", ch.id))?;
                song.channels[index].file.sends.remove(at);
                continue;
            }
            if at.is_none() {
                let targets = crate::ui::rack::send_targets(&song, index);
                let found = (targets.iter().find(|t| t.id == target))
                    .ok_or_else(|| format!("channel {target} is not in the open song"))?;
                if !found.offered {
                    return Err(format!(
                        "channel {target} cannot take a send from channel {}: only effect channels \
                         and the master can, and never in a loop",
                        ch.id
                    ));
                }
                (song.channels[index].file.sends).push(SendState {
                    target_channel_id: target,
                    ..SendState::default()
                });
            }
            let sends = &mut song.channels[index].file.sends;
            let send = (sends.iter_mut().find(|s| s.target_channel_id == target)).expect("added");
            if let Some(level) = change.level {
                send.level = level as f32;
            }
            if let Some(on) = change.enabled {
                send.enabled = f32::from(u8::from(on));
            }
        }
        let buses = song.send_buses();
        let ch = &mut song.channels[index];
        ch.output_bus = output_bus(&ch.file.sends, &buses);
        self.song = song;
        self.song_edited(SongEdit::Final, tick);
        let ch = &self.song.channels[index];
        let to_master = crate::ui::rack::send_targets(&self.song, index);
        let silent = crate::ui::rack::disconnected(ch, &to_master);
        Ok(json!({
            "channel_id": ch.id,
            "sends": sends_json(&self.song, ch),
            "created_channels": made,
            "reaches_master": !silent,
            "undo_steps": 1,
            "done": format!("changed the sends of {}", ch.name),
        }))
    }

    /// The channel and module type a preset tool names: a module's, or (no module) a drum channel's kit (`None`).
    fn preset_owner(&self, request: &PresetArgs) -> Result<(usize, Option<u16>), String> {
        let index = channel_index(&self.song, request.channel_id)?;
        let ch = &self.song.channels[index];
        match request.module_id {
            Some(id) => {
                let module = ch.rack.get(id).ok_or_else(|| {
                    format!("module {id} is not on channel {}: see get_rack", ch.id)
                })?;
                Ok((index, Some(module.type_id)))
            }
            None if ch.drum_kit.is_some() => Ok((index, None)),
            None => Err("give a module_id; without one, a drum channel's kits are listed".into()),
        }
    }

    /// `list_presets`: the presets (or drum kits) a module (or a drum channel) can load, a page at a time.
    pub(super) fn control_list_presets(&mut self, args: &Value) -> Answer {
        let request: PresetArgs = parse(args)?;
        let (_, type_id) = self.preset_owner(&request)?;
        let query = request
            .query
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let all: Vec<PathBuf> = preset_files(&mut self.files, type_id, 20_000)
            .into_iter()
            .filter(|p| query.is_empty() || p.to_string_lossy().to_lowercase().contains(&query))
            .collect();
        let offset = request.offset.unwrap_or(0);
        let presets: Vec<Value> = (all.iter().skip(offset).take(PRESET_PAGE))
            .map(|path| {
                let name = path.file_stem().unwrap_or_default().to_string_lossy();
                let folder = (path.parent().and_then(|p| p.file_name())).unwrap_or_default();
                json!({
                    "name": name,
                    "folder": folder.to_string_lossy(),
                    "preset": path.to_string_lossy(),
                })
            })
            .collect();
        Ok(json!({
            "channel_id": request.channel_id,
            "module_id": request.module_id,
            "total": all.len(),
            "offset": offset,
            "presets": presets,
        }))
    }

    /// `load_preset`: a preset `list_presets` listed into a module, or a drum kit into a drum channel.
    pub(super) fn control_load_preset(&mut self, args: &Value, tick: u64) -> Answer {
        let request: PresetArgs = parse(args)?;
        let (index, type_id) = self.preset_owner(&request)?;
        let wanted = request.preset.as_deref().map(str::trim).unwrap_or_default();
        if wanted.is_empty() {
            return Err("give the preset, as list_presets lists it".into());
        }
        let all = preset_files(&mut self.files, type_id, 20_000);
        let stem = |p: &PathBuf| {
            p.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase()
        };
        let path = (all.iter().find(|p| p.to_string_lossy() == wanted))
            .or_else(|| all.iter().find(|p| stem(p) == wanted.to_lowercase()))
            .cloned()
            .ok_or_else(|| format!("no preset {wanted:?} here: see list_presets"))?;
        let name = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let channel_name = self.song.channels[index].name.clone();
        let Some(module_id) = request.module_id else {
            let kit = [crate::project_files::DRUMSET_EXT];
            let bytes = (self.files)
                .with_preset_files("", &kit, |library| library.read(&path))
                .map_err(|e| format!("the kit could not be read: {e}"))?;
            let kit = crate::flm::read_drumset(&bytes).map_err(|e| e.to_string())?;
            if !put_drumset(&mut self.song, index, kit) {
                return Err("the kit has no pads".into());
            }
            self.song_edited(SongEdit::Final, tick);
            let done = format!("loaded the drum kit {name} on {channel_name}");
            return Ok(json!({"loaded": name, "undo_steps": 1, "done": done}));
        };
        let before = (self.song.channels[index].rack.get(module_id).cloned()).expect("checked");
        let module_name = before.title().to_owned();
        let state = &mut self.slots.preset_picker;
        let at = (index, module_id);
        let on_worker = load_preset_file(state, &mut self.files, &mut self.song, at, &path)?;
        let channel_id = self.song.channels[index].id;
        let done = format!("loaded {name} into {module_name} on {channel_name}");
        let change = Change::Preset {
            id: module_id,
            before: Box::new(before),
        };
        self.remember_sound(done.clone(), vec![(channel_id, change)]);
        self.song_edited(SongEdit::Untracked, tick);
        let note = match on_worker {
            true => "it lands in a moment: read get_module_params after",
            false => "",
        };
        Ok(json!({
            "loaded": name,
            "module_id": module_id,
            "loading": on_worker,
            "note": note,
            "revert": "revert_sound_edit",
            "done": done,
        }))
    }

    /// `add_automation`: a clip of points on the automation track of a channel or module param (a new track if there
    /// is none). One undo step.
    pub(super) fn control_add_automation(&mut self, args: &Value, tick: u64) -> Answer {
        let request: AddAutomation = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        let ch = &self.song.channels[index];
        let pad = match request.pad {
            None => None,
            Some(_) if request.module_id.is_some() || request.send_to_channel_id.is_some() => {
                return Err("give pad, module_id or send_to_channel_id: one of them".into());
            }
            Some(n) => {
                let slot = (ch.drum_kit.as_ref()).and_then(|k| k.slots.get(n));
                let slot = slot.ok_or_else(|| {
                    format!("channel {} has no drum pad {n}: see get_drum_pads", ch.id)
                })?;
                Some(slot.file.id)
            }
        };
        let tempo = index == 0
            && matches!(&request.parameter, Some(Value::String(p)) if p.trim().eq_ignore_ascii_case("tempo"));
        let module_id = match pad {
            Some(id) => -i32::try_from(id).map_err(|_| "pad id out of range")?,
            None => request.module_id.unwrap_or(0),
        };
        let param = match (module_id, request.send_to_channel_id, &request.parameter) {
            (_, None, Some(p)) if pad.is_some() => {
                let names = crate::params::DRUM_SLOT_PARAMS;
                let found = match p {
                    Value::String(name) => names
                        .iter()
                        .position(|s| s.name.eq_ignore_ascii_case(name.trim())),
                    Value::Number(n) => n.as_u64().map(|n| n as usize).filter(|&n| n < names.len()),
                    _ => None,
                };
                let all: Vec<&str> = names.iter().map(|s| s.name).collect();
                let found =
                    found.ok_or_else(|| format!("a drum pad's parameters: {}", all.join(", ")))?;
                found as i32
            }
            (0, None, Some(_)) if tempo => crate::song::TEMPO_PARAM,
            (0, Some(to), None) => {
                if !ch.file.sends.iter().any(|s| s.target_channel_id == to) {
                    return Err(format!("channel {} has no send to channel {to}", ch.id));
                }
                0x2000 + to
            }
            (0, None, Some(p)) => {
                let names = crate::params::CHANNEL_PARAMS;
                let found = match p {
                    Value::String(name) => names
                        .iter()
                        .position(|s| s.name.eq_ignore_ascii_case(name.trim())),
                    Value::Number(n) => n.as_u64().map(|n| n as usize).filter(|&n| n < names.len()),
                    _ => None,
                };
                let all: Vec<&str> = names.iter().map(|s| s.name).collect();
                let found = found.ok_or_else(|| {
                    format!("a channel's automation parameters: {}", all.join(", "))
                })?;
                found as i32
            }
            (id, None, Some(p)) => {
                let module = ch.rack.get(id).ok_or_else(|| {
                    format!("module {id} is not on channel {}: see get_rack", ch.id)
                })?;
                let found = match p {
                    Value::String(name) => find_param(module, name),
                    Value::Number(n) => {
                        n.as_i64().and_then(|n| i32::try_from(n).ok()).filter(|&n| {
                            usize::try_from(n).map_or(common_params(module).contains(&n), |i| {
                                i < module.params.len() && module.param_spec(i).is_some()
                            })
                        })
                    }
                    _ => None,
                };
                found.ok_or_else(|| {
                    format!(
                        "{} has no parameter {p}: see get_module_params",
                        module.title()
                    )
                })?
            }
            _ => {
                return Err(
                    "give parameter (a name or index), or send_to_channel_id for a send level"
                        .into(),
                );
            }
        };
        let target = AutomationTarget {
            instance_id: module_id,
            param,
        };
        if request.bars == 0 || request.bars > MAX_BARS {
            return Err(format!("bars must be 1–{MAX_BARS}"));
        }
        if request.points.is_empty() || request.points.len() > MAX_POINTS {
            return Err(format!("provide 1–{MAX_POINTS} points"));
        }
        let bar_beats = f64::from(self.song.time_sig.bar_beats());
        let start = bar_tick(request.start_bar, bar_beats)?;
        let beats = f64::from(request.bars) * bar_beats;
        let mut events = Vec::with_capacity(request.points.len());
        for point in &request.points {
            let pos = tick_of(point.beat)?;
            if f64::from(pos) > beats * f64::from(PPQ) {
                return Err("every point must lie inside the clip".into());
            }
            if !point.value.is_finite() || !(0.0..=1.0).contains(&point.value) {
                return Err("a point's value must be from 0 to 1".into());
            }
            events.retain(|e: &Event| e.pos() != pos);
            events.push(Event::Automation {
                pos,
                value: point.value as f32,
                control: true,
            });
        }
        events.sort_by_key(Event::pos);
        let label = self
            .song
            .automation_label(index, target)
            .unwrap_or_default();
        let ch = &mut self.song.channels[index];
        let existing = (ch.lanes.iter())
            .position(|l| l.kind == LaneKind::Automation && l.target == Some(target));
        let len = beats * f64::from(PPQ);
        if let Some(lane) = existing
            && let Some(other) = overlaps(&ch.lanes[lane].clips, None, f64::from(start), len)
        {
            return Err(format!(
                "that automation track already has clip {other} there: pick another start_bar"
            ));
        }
        let (lane, inserted) = match existing {
            Some(lane) => (lane, false),
            None => {
                let new = ch.add_automation_lane(target);
                new.label = label.clone();
                let new: *const crate::song::Lane = new;
                let at = (ch.lanes.iter()).position(|l| std::ptr::eq(l, new));
                (at.expect("just added"), true)
            }
        };
        let clip = ch.lanes[lane].add_clip(start, beats);
        clip.events.clear();
        // The points, and the steps between them that play and draw the curve (0.0.32: the points alone drew boxy).
        let pts = (events.iter())
            .filter_map(|e| match *e {
                Event::Automation { pos, value, .. } => Some(crate::song::points::Point {
                    tick: pos,
                    value: crate::song::points::raw(value),
                    shape: Default::default(),
                }),
                _ => None,
            })
            .collect();
        crate::song::points::set_points(clip, crate::song::points::PointKey::Automation, pts);
        let clip_id = clip.id;
        if inserted {
            self.rekey(&[LaneShift::new(index, lane, true)]);
        }
        self.song_edited(SongEdit::Final, tick);
        let ch = &self.song.channels[index];
        let what = match label.as_str() {
            "" => "automation".to_owned(),
            label => format!("{label} automation"),
        };
        Ok(json!({
            "channel_id": ch.id,
            "lane": lane,
            "clip_id": clip_id,
            "target": {"module_id": module_id, "parameter": param},
            "label": label,
            "undo_steps": 1,
            "done": format!("drew {what} on {}", ch.name),
        }))
    }

    /// `set_sidechain`: what keys a module that takes a key (the Modulator, Spectral Ducker …): another channel, a
    /// drum pad of one, or its own input.
    pub(super) fn control_set_sidechain(&mut self, args: &Value, tick: u64) -> Answer {
        let request: SetSidechain = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        let ch = &self.song.channels[index];
        let module = (ch.rack.get(request.module_id)).ok_or_else(|| {
            format!(
                "module {} is not on channel {}: see get_rack",
                request.module_id, ch.id
            )
        })?;
        if !module.takes_key() {
            return Err(format!("{} takes no sidechain", module.title()));
        }
        let (sidechain, key_pad, source_name) = match request.source_channel_id {
            None if request.pad.is_some() => {
                return Err("a pad needs the source_channel_id of its drum channel".into());
            }
            None => (None, None, "its own input".to_owned()),
            Some(source) => {
                let at = channel_index(&self.song, source)?;
                let source_ch = &self.song.channels[at];
                let pad = match request.pad {
                    None => None,
                    Some(n) => {
                        let slot = (source_ch.drum_kit.as_ref()).and_then(|k| k.slots.get(n));
                        let slot = slot.ok_or_else(|| {
                            format!("channel {source} has no drum pad {n}: see get_song")
                        })?;
                        Some(slot.file.id)
                    }
                };
                // A pad plays before every channel: it closes no loop, its own channel's too.
                if pad.is_none() {
                    let targets = crate::ui::rack::send_targets(&self.song, index);
                    if !targets.iter().any(|t| t.id == source && t.key) {
                        return Err(format!(
                            "channel {source} cannot key channel {}: not the master, itself, nor a \
                             channel it sends to (that would make a loop)",
                            ch.id
                        ));
                    }
                }
                let name = match request.pad {
                    Some(n) => format!("{}'s pad {n}", source_ch.name),
                    None => source_ch.name.clone(),
                };
                (Some(source), pad, name)
            }
        };
        let before = Dial::of(module);
        let done = format!("keyed {} on {} from {source_name}", module.title(), ch.name);
        let module = (self.song.channels[index].rack.get_mut(request.module_id)).expect("checked");
        (module.sidechain, module.key_pad) = (sidechain, key_pad);
        self.remember_dial(done.clone(), index, request.module_id, before);
        // The engine reads the keys at its build.
        self.song_edited(SongEdit::Untracked, tick);
        Ok(json!({
            "channel_id": request.channel_id,
            "module_id": request.module_id,
            "source_channel_id": sidechain,
            "pad": request.pad,
            "revert": "revert_sound_edit",
            "done": done,
        }))
    }

    /// `edit_notes`: notes of one clip removed, changed, added or transposed, in one undo step.
    pub(super) fn control_edit_notes(&mut self, args: &Value, tick: u64) -> Answer {
        let request: EditNotes = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        let ch = &self.song.channels[index];
        let (lane, clip) = find_clip(ch, request.clip_id, request.lane)?;
        let kind = ch.lanes[lane].kind;
        let loop_ticks = clip.loop_len_beats * f64::from(PPQ);
        let mut events = clip.events.clone();
        let edits = request.remove.len() + request.change.len() + request.add.len();
        if edits == 0 && !request.clear && request.transpose.is_none() {
            return Err("give clear, remove, change, add or transpose".into());
        }
        if edits > MAX_NOTE_EDITS {
            return Err(format!("at most {MAX_NOTE_EDITS} note edits at once"));
        }
        let find = |events: &[Event], beat: f64, key: u8| -> Result<usize, String> {
            let pos = tick_of(beat)?;
            (events.iter())
                .position(|e| note_at(e) == Some((pos, key)))
                .ok_or_else(|| format!("no note with key {key} at beat {beat}: see get_clip"))
        };
        if request.clear {
            events.retain(|e| note_at(e).is_none());
        }
        for note in &request.remove {
            let at = find(&events, note.beat, note.key)?;
            events.remove(at);
        }
        for change in &request.change {
            let at = find(&events, change.beat, change.key)?;
            let mut note = note_of(&events[at]).expect("a note");
            if let Some(beat) = change.new_beat {
                note.beat = beat;
            }
            note.key = change.new_key.unwrap_or(change.key);
            note.length_beats = change.length_beats.unwrap_or(note.length_beats);
            note.velocity = change.velocity.unwrap_or(note.velocity);
            note.pan = change.pan.or(note.pan);
            note.slide = change.slide.or(note.slide);
            note.pitch_semitones = change.pitch_semitones.or(note.pitch_semitones);
            note.repeat = change.repeat.or(note.repeat);
            if kind != LaneKind::Drums
                && (change.pitch_semitones.is_some() || change.repeat.is_some())
            {
                return Err("pitch_semitones and repeat are for drum hits".into());
            }
            if kind == LaneKind::Drums && change.slide.is_some() {
                return Err("drum hits do not slide: slide is for pitched notes".into());
            }
            // A pitch not given stays as stored, exactly.
            let mut event = note_event(ch, kind, &note, loop_ticks)?;
            if let (Event::Drum { value, .. }, Event::Drum { value: was, .. }) =
                (&mut event, events[at])
                && change.pitch_semitones.is_none()
            {
                *value = was;
            }
            events[at] = event;
        }
        if let Some(by) = request.transpose {
            if kind == LaneKind::Drums {
                return Err("drum hits have no pitch to transpose: change their pads".into());
            }
            for event in &mut events {
                if let Event::Note { key, .. } = event {
                    let to = i32::from(*key) + by;
                    *key = u8::try_from(to)
                        .ok()
                        .filter(|&k| k <= 127)
                        .ok_or("the transpose takes a note outside 0–127")?;
                }
            }
        }
        for note in &request.add {
            events.push(note_event(ch, kind, note, loop_ticks)?);
        }
        if events.len() > MAX_CLIP_NOTES {
            return Err(format!("a clip holds at most {MAX_CLIP_NOTES} notes"));
        }
        events.sort_by_key(Event::pos);
        let notes = events.iter().filter(|e| note_at(e).is_some()).count();
        let clip = (self.song.channels[index].lanes[lane].clips.iter_mut())
            .find(|c| c.id == request.clip_id)
            .expect("found");
        clip.events = events;
        self.song_edited(SongEdit::Final, tick);
        let name = &self.song.channels[index].name;
        Ok(json!({
            "channel_id": request.channel_id,
            "clip_id": request.clip_id,
            "lane": lane,
            "note_count": notes,
            "undo_steps": 1,
            "done": format!("edited {} in a clip on {name}", count(edits.max(1), "note")),
        }))
    }

    /// `edit_clip`: a clip moved or duplicated to another bar, its length or loop changed, or muted. One undo step.
    pub(super) fn control_edit_clip(&mut self, args: &Value, tick: u64) -> Answer {
        let request: EditClip = parse(args)?;
        let index = channel_index(&self.song, request.channel_id)?;
        let ch = &self.song.channels[index];
        let (lane, clip) = find_any_clip(ch, request.clip_id, request.lane)?;
        if request.move_to_bar.is_some() && request.duplicate_to_bar.is_some() {
            return Err("give move_to_bar or duplicate_to_bar, not both".into());
        }
        let bar_beats = f64::from(self.song.time_sig.bar_beats());
        let ppq = f64::from(PPQ);
        let bars = |b: f64| -> Result<f64, String> {
            if !b.is_finite() || b < 1.0 / 16.0 || b > f64::from(MAX_BARS) {
                return Err(format!("clip lengths must be 1/16–{MAX_BARS} bars"));
            }
            Ok(b * bar_beats)
        };
        let mut edited = clip.clone();
        let mut what = Vec::new();
        if let Some(b) = request.loop_bars {
            edited.loop_len_beats = bars(b)?;
            let end = edited.loop_len_beats * ppq;
            // An automation point may sit on the loop's end.
            let past = (edited.events.iter())
                .filter(|e| match e {
                    Event::Automation { .. } | Event::Envelope { .. } => f64::from(e.pos()) > end,
                    _ => note_at(e).is_some() && f64::from(e.pos()) >= end,
                })
                .count();
            if past > 0 {
                return Err(format!(
                    "{past} note(s) or point(s) lie past the new loop: remove them first"
                ));
            }
            what.push("looped");
        }
        if let Some(offset) = request.offset_beats {
            if !offset.is_finite() || offset < 0.0 {
                return Err("offset_beats must be 0 or more".into());
            }
            edited.offset_beats = match edited.loop_len_beats {
                l if l > 0.0 => offset.rem_euclid(l),
                _ => offset,
            };
            what.push("offset");
        }
        if let Some(b) = request.length_bars {
            edited.visible_len_beats = bars(b)?;
            what.push("resized");
        }
        if let Some(muted) = request.muted {
            edited.muted = muted;
            what.push(if muted { "muted" } else { "unmuted" });
        }
        let clips = &ch.lanes[lane].clips;
        let mut copy = None;
        if let Some(bar) = request.duplicate_to_bar {
            let start = bar_tick(bar, bar_beats)?;
            let len = edited.visible_ticks();
            if let Some(other) = overlaps(clips, None, f64::from(start), len) {
                return Err(format!("clip {other} is already there: pick another bar"));
            }
            copy = Some(Clip {
                start_tick: start,
                ..edited.clone()
            });
            edited = clip.clone();
            what.push("duplicated");
        }
        if let Some(bar) = request.move_to_bar {
            edited.start_tick = bar_tick(bar, bar_beats)?;
            what.push("moved");
        }
        let len = edited.visible_ticks();
        if let Some(other) = overlaps(clips, Some(edited.id), f64::from(edited.start_tick), len) {
            return Err(format!(
                "it would overlap clip {other}: pick another bar or length"
            ));
        }
        if what.is_empty() {
            return Err(
                "give move_to_bar, duplicate_to_bar, length_bars, loop_bars, offset_beats or muted"
                    .into(),
            );
        }
        let name = ch.name.clone();
        let track = &mut self.song.channels[index].lanes[lane];
        let at = (track.clips.iter())
            .position(|c| c.id == request.clip_id)
            .expect("found");
        track.clips[at] = edited;
        let mut made = None;
        if let Some(copy) = copy {
            let new = track.add_clip(copy.start_tick, copy.loop_len_beats);
            let id = new.id;
            *new = Clip { id, ..copy };
            made = Some(id);
        }
        self.song_edited(SongEdit::Final, tick);
        let clip = self.control_clip(&json!({
            "channel_id": request.channel_id, "clip_id": request.clip_id, "lane": lane
        }))?;
        Ok(json!({
            "clip": clip,
            "new_clip_id": made,
            "undo_steps": 1,
            "done": format!("{} a clip on {name}", what.join(", ")),
        }))
    }
}
