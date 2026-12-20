//! Performance mode (0.0.38): the song's clips as pads to launch live, a row per track, over the content area. The
//! transport bar and the keyboard stay below it, so the keys play along.
//!
//! - A row is a track that holds clips (an automation track has no row): its channel's name, a stop button, then one
//!   pad per different clip, in song order (clips with the same content, as copies and linked clips are, share one
//!   pad). A pad shows its audio clip's sample name, else the bar its first copy starts on.
//! - A tap on a pad plays that clip on its track from the next bar line, looping, in place of what the track played;
//!   a stop button ends its track's clip at the next bar line ([`launch_tick`]). A tap less than a sixteenth before
//!   a bar line waits for the bar after, so that the engine has the new clip in time. While the transport is stopped a
//!   tap starts it, from the start of the bar the playhead is in.
//! - The pad playing is lit in its channel's colour, one waiting for its bar pulses, and so does a stop that waits.
//!   `Stop all` stops every track at the next bar line; `Close` (or Escape) ends Performance mode.
//!
//! While it is open the engine plays [`song`]: the song with every clip taken out but the launched ones, each placed
//! where it was launched, looping until its track changes ([`Perform`]). Opening and closing it stop the transport;
//! the song itself never changes.

use eframe::egui::{
    self, Align2, Area, Id, Order, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2,
};

use super::{AppCtx, Nav};
use crate::flm::chunk::ContentPath;
use crate::metrics::FontSize;
use crate::song::meter::Meter;
use crate::song::{Clip, LaneKind, PPQ, Song};
use crate::ui::widgets::pressed;

/// The ticks before a bar line under which a launch waits for the bar after: a sixteenth.
pub const LEAD_TICKS: u64 = PPQ as u64 / 4;
/// How far ahead of the playhead a launched clip is laid out, in ticks: 256 beats. The app lays it out further as
/// the playhead nears its end ([`Perform::extend`]); the engine expands every pass of a clip it plays up front, so
/// this stays short.
pub const HOLD_TICKS: u64 = 256 * PPQ as u64;

/// A track of the song: its channel's id and its lane's index there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Track {
    pub channel: i32,
    pub lane: usize,
}

/// A clip launched on a track: clip `clip` of the track's lane plays from song tick `from`, looping from its start,
/// until `until` (none: until the track changes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub track: Track,
    pub clip: u32,
    pub from: u64,
    pub until: Option<u64>,
}

/// What Performance mode plays: the launched clips, and how far ahead an open one is laid out. `version` counts the
/// changes, for the app to hand the engine each one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Perform {
    pub segments: Vec<Segment>,
    pub horizon: u64,
    pub version: u64,
}

impl Perform {
    /// Plays clip `clip` on `track` from song tick `at` (none: stops the track there): what the track plays ends at
    /// `at`, and a launch waiting past it is dropped.
    pub fn launch(&mut self, track: Track, clip: Option<u32>, at: u64) {
        self.segments.retain(|s| s.track != track || s.from < at);
        for s in self.segments.iter_mut().filter(|s| s.track == track) {
            if s.until.is_none_or(|until| until > at) {
                s.until = Some(at);
            }
        }
        if let Some(clip) = clip {
            self.segments.push(Segment {
                track,
                clip,
                from: at,
                until: None,
            });
        }
        self.horizon = self.horizon.max(at + HOLD_TICKS);
        self.version += 1;
    }

    /// Drops what ended by song tick `tick`.
    pub fn prune(&mut self, tick: u64) {
        self.segments
            .retain(|s| s.until.is_none_or(|until| until > tick));
    }

    /// The clip `track` plays at song tick `tick`.
    pub fn playing(&self, track: Track, tick: u64) -> Option<u32> {
        let at = |s: &&Segment| s.from <= tick && s.until.is_none_or(|until| tick < until);
        (self.segments.iter().filter(|s| s.track == track))
            .find(at)
            .map(|s| s.clip)
    }

    /// Whether any track plays at song tick `tick`.
    pub fn playing_any(&self, tick: u64) -> bool {
        (self.segments.iter()).any(|s| s.from <= tick && s.until.is_none_or(|until| tick < until))
    }

    /// The change waiting on `track` after song tick `tick`: the song tick it comes at, and the clip it launches
    /// (none: a stop).
    pub fn waiting(&self, track: Track, tick: u64) -> Option<(u64, Option<u32>)> {
        let mine = || self.segments.iter().filter(move |s| s.track == track);
        if let Some(s) = mine().find(|s| s.from > tick) {
            return Some((s.from, Some(s.clip)));
        }
        let ends = mine().find_map(|s| s.until.filter(|&until| s.from <= tick && until > tick))?;
        Some((ends, None))
    }

    /// The tracks that play, or wait to, after song tick `tick`.
    pub fn live(&self, tick: u64) -> Vec<Track> {
        let mut tracks: Vec<Track> = Vec::new();
        for s in &self.segments {
            if s.until.is_none_or(|until| until > tick) && !tracks.contains(&s.track) {
                tracks.push(s.track);
            }
        }
        tracks
    }

    /// Lays an open clip out further once the playhead at song tick `tick` is past half its way to the horizon.
    /// Whether it did (a change for the engine).
    pub fn extend(&mut self, tick: u64) -> bool {
        let open = self.segments.iter().any(|s| s.until.is_none());
        if !open || tick + HOLD_TICKS / 2 <= self.horizon {
            return false;
        }
        self.horizon = tick + HOLD_TICKS;
        self.version += 1;
        true
    }
}

/// The song tick a launch at song tick `tick` comes at: the next bar line (the one after, when that is less than
/// [`LEAD_TICKS`] away), or while stopped the start of the bar `tick` is in.
pub fn launch_tick(meter: &Meter, tick: u64, playing: bool) -> u64 {
    let ppq = u64::from(PPQ);
    let bar = meter.bar_at(tick as f64 / ppq as f64);
    if !playing {
        return meter.bar_start(bar) * ppq;
    }
    let next = meter.bar_start(bar.saturating_add(1)) * ppq;
    if next.saturating_sub(tick) < LEAD_TICKS {
        meter.bar_start(bar.saturating_add(2)) * ppq
    } else {
        next
    }
}

/// What the engine plays in Performance mode: `song` with no play loop and every clip taken out but each segment's
/// clip, placed at its start, unmuted, shown until its end (an open one's: the horizon), so that it loops from its
/// start there. A segment whose clip or track is gone, or whose clip has no loop, plays nothing.
pub fn song(song: &Song, perform: &Perform) -> Song {
    let mut out = Song {
        play_loop: None,
        ..song.clone()
    };
    for lane in out.channels.iter_mut().flat_map(|c| &mut c.lanes) {
        lane.clips.clear();
    }
    for s in &perform.segments {
        let Some(c) = song.channels.iter().position(|c| c.id == s.track.channel) else {
            continue;
        };
        let lane = song.channels[c].lanes.get(s.track.lane);
        let Some(clip) = lane.and_then(|l| l.clips.iter().find(|clip| clip.id == s.clip)) else {
            continue;
        };
        let end = s
            .until
            .unwrap_or(perform.horizon.max(s.from + u64::from(PPQ)));
        let Ok(start) = u32::try_from(s.from) else {
            continue;
        };
        if clip.loop_ticks().is_none() || end <= s.from {
            continue;
        }
        let lane = &mut out.channels[c].lanes[s.track.lane];
        let mut placed = clip.clone();
        placed.start_tick = start;
        placed.visible_len_beats = (end - s.from) as f64 / f64::from(PPQ);
        placed.muted = false;
        (placed.file.shown_on, placed.file.link) = (None, 0);
        lane.last_clip_id += 1;
        placed.id = lane.last_clip_id;
        lane.clips.push(placed);
    }
    for lane in out.channels.iter_mut().flat_map(|c| &mut c.lanes) {
        lane.clips.sort_by_key(|c| c.start_tick);
    }
    out
}

/// A row of pads: its track, its channel's index and the name it shows, and its pads' clip ids and labels.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub track: Track,
    pub channel: usize,
    pub name: String,
    pub pads: Vec<(u32, String)>,
}

/// The rows of `song`: each track that holds a clip with a loop (no automation track), in song order, with a pad for
/// each different clip ([`same`]).
pub fn rows(song: &Song) -> Vec<Row> {
    let meter = song.meter();
    let mut rows = Vec::new();
    for (c, channel) in song.channels.iter().enumerate() {
        let tracks = (channel.lanes.iter())
            .filter(|l| l.kind != LaneKind::Automation && !l.clips.is_empty())
            .count();
        for (l, lane) in channel.lanes.iter().enumerate() {
            if lane.kind == LaneKind::Automation {
                continue;
            }
            let mut clips: Vec<&Clip> = (lane.clips.iter())
                .filter(|c| c.loop_ticks().is_some())
                .collect();
            clips.sort_by_key(|c| (c.start_tick, c.id));
            let mut kept: Vec<&Clip> = Vec::new();
            for clip in clips {
                if !kept.iter().any(|k| same(k, clip)) {
                    kept.push(clip);
                }
            }
            if kept.is_empty() {
                continue;
            }
            let label = |clip: &Clip| match clip.file.sample.as_deref() {
                Some(slot) if !slot.name.is_empty() => slot.name.clone(),
                _ => {
                    let beat = f64::from(clip.start_tick) / f64::from(PPQ);
                    format!("Bar {}", u64::from(meter.bar_at(beat)) + 1)
                }
            };
            let name = match (tracks > 1, lane.label.is_empty()) {
                (false, _) => channel.name.clone(),
                (true, true) => format!("{} {}", channel.name, l + 1),
                (true, false) => format!("{} {}", channel.name, lane.label),
            };
            rows.push(Row {
                track: Track {
                    channel: channel.id,
                    lane: l,
                },
                channel: c,
                name,
                pads: kept.iter().map(|k| (k.id, label(k))).collect(),
            });
        }
    }
    rows
}

/// Whether two clips of a lane play the same: the same events, loop, offset and length, and the same sample.
pub fn same(a: &Clip, b: &Clip) -> bool {
    type Sound<'a> = (
        &'a String,
        &'a Option<ContentPath>,
        [f32; 11],
        &'a Vec<(f32, f32)>,
    );
    fn sound(c: &Clip) -> Option<Sound<'_>> {
        (c.file.sample.as_deref()).map(|s| (&s.name, &s.file.path, s.params, &s.file.warp))
    }
    a.events == b.events
        && a.loop_len_beats == b.loop_len_beats
        && a.offset_beats == b.offset_beats
        && a.visible_ticks() == b.visible_ticks()
        && sound(a) == sound(b)
}

/// What Performance mode keeps: the launched clips, the scroll, and the app's own marks.
#[derive(Default)]
pub struct State {
    pub perform: Perform,
    /// The engine plays [`song`] (the app sets it as the mode opens and closes).
    pub active: bool,
    /// The last [`Perform::version`] the engine got (the app's).
    pub seen: u64,
    /// A launch started the transport: the app's handover re-syncs the engine, which has nothing playing yet.
    pub started: bool,
    scroll: Vec2,
}

impl State {
    /// A fresh mode, the app's mark `active` kept.
    pub fn reset(&mut self, active: bool) {
        *self = Self {
            active,
            ..Self::default()
        };
    }
}

pub const TITLE: &str = "Performance mode";
pub const STOP_ALL: &str = "Stop all";
pub const CLOSE: &str = "Close";
const HINT: &str = "Tap a clip to play it from the next bar. Tap the square to stop a track.";
const EMPTY: &str = "No clips yet. Add clips on the playlist, then play them here.";

// Sizes in U.
const PAD: f32 = 0.5;
const HEADER_H: f32 = 1.6;
const BUTTON_W: f32 = 3.6;
const BUTTON_H: f32 = 1.2;
const BUTTON_RADIUS: f32 = 0.25;
const HINT_H: f32 = 1.0;
const ROW_H: f32 = 2.1;
const LABEL_W: f32 = 4.5;
const CELL_W: f32 = 3.4;
const CELL_H: f32 = 1.7;
const GAP: f32 = 0.25;
const CELL_RADIUS: f32 = 0.2;
const IDLE_ALPHA: f32 = 0.35;
const HINT_ALPHA: f32 = 0.6;
const DIM_ALPHA: f32 = 0.35;
/// The pulse of what waits for its bar, in radians a second.
const PULSE: f64 = 7.0;

/// Shows Performance mode over the content area; `Nav::Close` once it closes. Launches go to `state.perform`, and a
/// launch while stopped seeks to its bar and plays.
pub fn show(state: &mut State, ui: &mut egui::Ui, app: &mut AppCtx, top: bool) -> Option<Nav> {
    let ctx = ui.ctx().clone();
    let (m, c) = (app.cx.m, &app.cx.theme.colors);
    let rect = app.regions.area;
    let id = Id::new("perform");
    let tick = app.snapshot.map_or(0, |s| s.transport_tick);
    let playing = app.playing;
    let rows = rows(app.song);
    let font = m.font_id(FontSize::Pt10);
    let title_font = m.font_id(FontSize::Pt12);
    let text = c.text.to_color32();
    let now = ctx.input(|i| i.time);
    let pulse = (0.5 + 0.5 * (now * PULSE).sin()) as f32;
    let accent = c.accent.to_color32();
    let mut close = top && crate::keymap::pressed(&ctx, "close");
    let mut launches: Vec<(Track, Option<u32>)> = Vec::new();
    let mut stop_all = false;
    let mut waiting = false;

    Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .fade_in(false)
        .show(&ctx, |ui| {
            ui.set_min_size(rect.size());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, c.background.to_color32());
            // It takes every touch over the area; a drag on it scrolls the rows.
            let back = ui.interact(rect, id.with("back"), Sense::click_and_drag());
            let inner = rect.shrink(m.u(PAD));
            let header = Rect::from_min_size(inner.min, vec2(inner.width(), m.u(HEADER_H)));
            painter.text(
                pos2(header.left(), header.center().y),
                Align2::LEFT_CENTER,
                TITLE,
                title_font.clone(),
                text,
            );
            let mut x = header.right();
            for (label, main) in [(CLOSE, true), (STOP_ALL, false)] {
                x -= m.u(BUTTON_W);
                let b = Rect::from_min_size(
                    pos2(x, header.center().y - m.u(BUTTON_H) / 2.0),
                    vec2(m.u(BUTTON_W), m.u(BUTTON_H)),
                );
                x -= m.u(GAP);
                let response = ui.interact(b, id.with(label), Sense::click());
                let (fill, ink) = match main {
                    true => (accent, c.text_on_accent.to_color32()),
                    false => (c.control_fill.to_color32(), text),
                };
                let held = response.is_pointer_button_down_on();
                painter.rect_filled(
                    b,
                    m.u(BUTTON_RADIUS),
                    if held { pressed(fill) } else { fill },
                );
                painter.text(b.center(), Align2::CENTER_CENTER, label, font.clone(), ink);
                if response.clicked() {
                    match main {
                        true => close = true,
                        false => stop_all = true,
                    }
                }
            }
            let hint = Rect::from_min_size(
                pos2(inner.left(), header.bottom()),
                vec2(inner.width(), m.u(HINT_H)),
            );
            painter.text(
                pos2(hint.left(), hint.center().y),
                Align2::LEFT_CENTER,
                HINT,
                font.clone(),
                text.gamma_multiply(HINT_ALPHA),
            );
            let grid = Rect::from_min_max(pos2(inner.left(), hint.bottom()), inner.max);
            if rows.is_empty() {
                painter.text(
                    grid.center(),
                    Align2::CENTER_CENTER,
                    EMPTY,
                    font.clone(),
                    text,
                );
                return;
            }
            // The scroll, kept inside the rows.
            let pads_left = grid.left() + m.u(LABEL_W) + m.u(CELL_H) + m.u(GAP);
            let widest = rows.iter().map(|r| r.pads.len()).max().unwrap_or(0) as f32;
            let content = vec2(
                widest * (m.u(CELL_W) + m.u(GAP)),
                rows.len() as f32 * m.u(ROW_H),
            );
            let room = vec2(grid.right() - pads_left, grid.height());
            if back.dragged() {
                state.scroll -= back.drag_delta();
            }
            state.scroll = state
                .scroll
                .min((content - room).max(Vec2::ZERO))
                .max(Vec2::ZERO);
            let clipped = painter.with_clip_rect(grid);
            let pads_clip = Rect::from_min_max(pos2(pads_left, grid.top()), grid.max);
            let pads_painter = painter.with_clip_rect(pads_clip);
            for (r, row) in rows.iter().enumerate() {
                let top = grid.top() + r as f32 * m.u(ROW_H) - state.scroll.y;
                let band =
                    Rect::from_min_size(pos2(grid.left(), top), vec2(grid.width(), m.u(ROW_H)));
                if !band.intersects(grid) {
                    continue;
                }
                let color = crate::theme::channel_color(
                    app.song.channels.get(row.channel).map_or(0.0, |ch| ch.hue),
                    app.cx.theme,
                )
                .to_color32();
                let mid = band.center().y;
                let label = Rect::from_min_max(
                    pos2(grid.left(), band.top()),
                    pos2(grid.left() + m.u(LABEL_W) - m.u(GAP), band.bottom()),
                );
                let name = painter.layout_no_wrap(row.name.clone(), font.clone(), text);
                clipped.with_clip_rect(label.intersect(grid)).galley(
                    pos2(label.left(), mid - name.size().y / 2.0),
                    name,
                    text,
                );
                let playing_clip = state.perform.playing(row.track, tick);
                let wait = state.perform.waiting(row.track, tick);
                waiting |= wait.is_some();
                // The stop button.
                let stop = Rect::from_center_size(
                    pos2(grid.left() + m.u(LABEL_W) + m.u(CELL_H) / 2.0, mid),
                    Vec2::splat(m.u(CELL_H)),
                );
                let response =
                    ui.interact(stop.intersect(grid), id.with(("stop", r)), Sense::click());
                let fill = c.control_fill.to_color32();
                let held = response.is_pointer_button_down_on();
                clipped.rect_filled(
                    stop,
                    m.u(CELL_RADIUS),
                    if held { pressed(fill) } else { fill },
                );
                let ink = match playing_clip.is_some() || wait.is_some_and(|(_, c)| c.is_some()) {
                    true => text,
                    false => text.gamma_multiply(DIM_ALPHA),
                };
                clipped.rect_filled(
                    Rect::from_center_size(stop.center(), Vec2::splat(m.u(CELL_H) * 0.3)),
                    0.0,
                    ink,
                );
                if wait.is_some_and(|(_, c)| c.is_none()) {
                    let stroke = Stroke::new(2.0 / m.ppp(), accent.gamma_multiply(pulse));
                    clipped.rect_stroke(stop, m.u(CELL_RADIUS), stroke, StrokeKind::Inside);
                }
                if response.clicked() {
                    launches.push((row.track, None));
                }
                // The pads.
                for (i, (clip, name)) in row.pads.iter().enumerate() {
                    let left = pads_left + i as f32 * (m.u(CELL_W) + m.u(GAP)) - state.scroll.x;
                    let cell = Rect::from_min_size(
                        pos2(left, mid - m.u(CELL_H) / 2.0),
                        vec2(m.u(CELL_W), m.u(CELL_H)),
                    );
                    let shown = cell.intersect(pads_clip);
                    if !shown.is_positive() {
                        continue;
                    }
                    let response = ui.interact(shown, id.with(("pad", r, i)), Sense::click());
                    let lit = playing_clip == Some(*clip);
                    let fill = if lit {
                        color
                    } else {
                        color.gamma_multiply(IDLE_ALPHA)
                    };
                    let held = response.is_pointer_button_down_on();
                    pads_painter.rect_filled(
                        cell,
                        m.u(CELL_RADIUS),
                        if held { pressed(fill) } else { fill },
                    );
                    if lit {
                        let stroke = Stroke::new(2.0 / m.ppp(), text);
                        pads_painter.rect_stroke(
                            cell,
                            m.u(CELL_RADIUS),
                            stroke,
                            StrokeKind::Inside,
                        );
                    }
                    if wait.is_some_and(|(_, c)| c == Some(*clip)) {
                        let stroke = Stroke::new(2.0 / m.ppp(), accent.gamma_multiply(pulse));
                        pads_painter.rect_stroke(
                            cell,
                            m.u(CELL_RADIUS),
                            stroke,
                            StrokeKind::Inside,
                        );
                    }
                    let galley = painter.layout_no_wrap(name.clone(), font.clone(), text);
                    let at = pos2(
                        cell.left() + m.u(GAP),
                        cell.center().y - galley.size().y / 2.0,
                    );
                    pads_painter
                        .with_clip_rect(cell.shrink(m.u(GAP) / 2.0).intersect(pads_clip))
                        .galley(at, galley, text);
                    if response.clicked() {
                        launches.push((row.track, Some(*clip)));
                    }
                }
            }
        });

    if stop_all {
        launches.extend(state.perform.live(tick).into_iter().map(|t| (t, None)));
    }
    if !launches.is_empty() {
        let at = launch_tick(&app.song.meter(), tick, playing);
        state.perform.prune(tick.min(at));
        for (track, clip) in launches {
            state.perform.launch(track, clip, at);
        }
        // Stopped, a launch starts the transport at its bar.
        if !playing && state.perform.playing_any(at) {
            app.seek = Some(at);
            app.play();
            state.started = true;
        }
    }
    if waiting {
        ctx.request_repaint();
    }
    close.then_some(Nav::Close)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::{ChannelKind, Event, SynthKind, TimeSig};

    const BAR: u64 = 4 * PPQ as u64;

    fn note(pos: u32, key: u8) -> Event {
        Event::Note {
            pos,
            len_beats: 1.0,
            key,
            velocity: Event::DEFAULT_VELOCITY,
            pan: Event::DEFAULT_PAN,
            slide: false,
        }
    }

    /// Drums (1) with a clip at bar 1; MiniSynth (2) with clips at bars 1, 2 and 3, the third a copy of the first.
    fn song() -> Song {
        let mut song = Song::default();
        song.add_channel(ChannelKind::Drums);
        song.add_channel(ChannelKind::Synth(SynthKind::MiniSynth));
        song.channels[1].lanes[0].add_clip(0, 4.0);
        let synth = &mut song.channels[2].lanes[0];
        synth.add_clip(0, 4.0).events = vec![note(0, 60)];
        synth.add_clip(512, 4.0).events = vec![note(0, 64)];
        synth.add_clip(1024, 4.0).events = vec![note(0, 60)];
        song
    }

    fn synth(song: &Song) -> Track {
        Track {
            channel: song.channels[2].id,
            lane: 0,
        }
    }

    #[test]
    fn a_row_per_track_with_a_pad_per_different_clip() {
        let song = song();
        let rows = rows(&song);
        let pads: Vec<Vec<&str>> = (rows.iter())
            .map(|r| r.pads.iter().map(|(_, l)| l.as_str()).collect())
            .collect();
        assert_eq!(pads, [vec!["Bar 1"], vec!["Bar 1", "Bar 2"]]);
        assert_eq!(rows[1].pads.iter().map(|p| p.0).collect::<Vec<_>>(), [1, 2]);
        assert_eq!((rows[1].channel, rows[1].track), (2, synth(&song)));
        assert_eq!(rows[1].name, song.channels[2].name);
    }

    #[test]
    fn a_launch_comes_at_the_next_bar_line_or_the_one_after_when_it_is_too_close() {
        let meter = Meter::uniform(TimeSig::default());
        assert_eq!(launch_tick(&meter, 0, true), BAR);
        assert_eq!(launch_tick(&meter, 100, true), BAR);
        assert_eq!(launch_tick(&meter, BAR - LEAD_TICKS, true), BAR);
        assert_eq!(launch_tick(&meter, BAR - LEAD_TICKS + 1, true), 2 * BAR);
        // Stopped: the start of the bar the playhead is in.
        assert_eq!(launch_tick(&meter, BAR + 100, false), BAR);
    }

    #[test]
    fn a_launch_ends_what_its_track_plays_and_replaces_what_waits() {
        let song = song();
        let track = synth(&song);
        let mut p = Perform::default();
        p.launch(track, Some(1), 0);
        assert_eq!(p.playing(track, 10), Some(1));
        p.launch(track, Some(2), BAR);
        assert_eq!(p.waiting(track, 10), Some((BAR, Some(2))));
        // Another pick before the bar takes the waiting one's place.
        p.launch(track, Some(1), BAR);
        assert_eq!(p.waiting(track, 10), Some((BAR, Some(1))));
        assert_eq!(p.segments.len(), 2);
        p.launch(track, None, 2 * BAR);
        assert_eq!(p.playing(track, BAR + 1), Some(1));
        assert_eq!(p.waiting(track, BAR + 1), Some((2 * BAR, None)));
        assert_eq!(p.playing(track, 2 * BAR), None);
        assert_eq!(p.live(2 * BAR), []);
        p.prune(2 * BAR);
        assert!(p.segments.is_empty());
    }

    #[test]
    fn the_engine_plays_the_launched_clips_where_they_were_launched_and_nothing_else() {
        let song = song();
        let track = synth(&song);
        let mut p = Perform::default();
        p.launch(track, Some(1), 0);
        p.launch(track, Some(2), 2 * BAR);
        let played = super::song(&song, &p);
        assert_eq!(played.play_loop, None);
        assert!(played.channels[1].lanes[0].clips.is_empty());
        let clips = &played.channels[2].lanes[0].clips;
        let spans: Vec<_> = (clips.iter())
            .map(|c| (c.start_tick, c.visible_ticks(), c.events.clone()))
            .collect();
        let open = (p.horizon - 2 * BAR) as f64;
        assert_eq!(
            spans,
            [
                (0, (2 * BAR) as f64, vec![note(0, 60)]),
                ((2 * BAR) as u32, open, vec![note(0, 64)]),
            ]
        );
        assert_eq!(p.horizon, 2 * BAR + HOLD_TICKS);
        // The song itself keeps its clips.
        assert_eq!(song.channels[2].lanes[0].clips.len(), 3);
    }

    #[test]
    fn an_open_clip_is_laid_out_further_as_the_playhead_nears_its_end() {
        let song = song();
        let mut p = Perform::default();
        assert!(!p.extend(HOLD_TICKS), "nothing open");
        p.launch(synth(&song), Some(1), 0);
        let version = p.version;
        assert!(!p.extend(HOLD_TICKS / 2));
        assert!(p.extend(HOLD_TICKS / 2 + 1));
        assert_eq!(
            (p.horizon, p.version),
            (HOLD_TICKS * 3 / 2 + 1, version + 1)
        );
    }
}
