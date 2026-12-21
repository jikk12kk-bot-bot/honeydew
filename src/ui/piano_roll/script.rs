//! The `Script` panel (0.0.38): the note menu's `Script...` runs a Python script over the clip's notes
//! ([`crate::script`]), on the desktop. It sits as the Flam panel ([`super::flam`]) does, at the roll's right edge,
//! bigger: top to bottom, the title (a drag there moves the panel) with the example scripts beside it, the code, what
//! the last run printed or what went wrong, `Apply to`, then `Run` (`Stop` while it runs; Ctrl+Enter), `Cancel` and
//! `Apply`.
//!
//! `Run` runs the script on its own thread over the notes `Apply to` names, and the roll draws its result in place of
//! the notes until the code, `Apply to` or the clip changes: the song waits for `Apply`, so a run is no edit and makes
//! no undo step. `Apply` writes the last run's result as one undo step and closes; it is offered while that result is
//! still the one drawn. `Cancel`, Escape or a tap outside close it with the notes as they were. The code is kept for
//! the next time (the settings' `pianoRollScript`).

use eframe::egui::{
    self, Align2, Area, Color32, Context, FontId, Id, Key, LayerId, Modifiers, Order, Rect,
    RichText, ScrollArea, Sense, TextEdit, Ui, UiBuilder, pos2, vec2,
};

use crate::metrics::{FontSize, Metrics};
use crate::script::{self, Failure, Input, Job, Note, Output};
use crate::song::Event;
use crate::ui::widgets::{self, Button};
use crate::ui::{UiCtx, dialog};

// Sizes in U.
const WIDTH: f32 = 20.0;
const HEIGHT: f32 = 24.0;
const MARGIN: f32 = 0.5;
const GAP: f32 = 0.25;
const TITLE: f32 = 1.25;
const CHOICE: f32 = 1.25;
const OUTPUT: f32 = 3.5;
const MIN_CODE: f32 = 3.0;
const BUTTON: [f32; 2] = [3.0, 1.0];
const EXAMPLE_W: f32 = 3.25;
const DIM: f32 = 0.5;

/// The code a first `Script...` shows.
pub(crate) const DEFAULT_CODE: &str = "\
# A Python script over the clip's notes: `notes` holds the selected notes (all of
# them when none is selected) as Note(key, start, length, velocity, pan, slide),
# start and length in beats, velocity 0-1. Change them, or set `notes` to a new
# list; Run shows the result, Apply keeps it.
# Also there: bpm, beats_per_bar, steps_per_beat, clip_length, print(), math,
# random, scale_keys(root, scale, low, high), snap_to_scale(key, root, scale),
# note_name(key), key_of(name).

for n in notes:
    n.key += 12
";

/// The example scripts: their button and their code.
pub(crate) const EXAMPLES: [(&str, &str); 4] = [
    (
        "Strum",
        "\
# Strum: notes that start together play one after another, low to high.
gap = 0.04  # beats between two notes of a chord

chords = {}
for n in notes:
    chords.setdefault(round(n.start, 3), []).append(n)
for chord in chords.values():
    for i, n in enumerate(sorted(chord, key=lambda n: n.key)):
        n.start += i * gap
        n.length = max(0.05, n.length - i * gap)
",
    ),
    (
        "Arpeggio",
        "\
# Arpeggio: each chord becomes its notes one by one, a grid step each, up.
step = 1 / steps_per_beat

chords = {}
for n in notes:
    chords.setdefault(round(n.start, 3), []).append(n)
out = []
for chord in chords.values():
    chord.sort(key=lambda n: n.key)
    end = max(n.end for n in chord)
    t, i = chord[0].start, 0
    while t < end - 1e-6:
        out.append(chord[i % len(chord)].copy(start=t, length=min(step, end - t)))
        t += step
        i += 1
notes = out
",
    ),
    (
        "Melody",
        "\
# Melody: a new random melody over the whole clip, in a scale.
import random

keys = scale_keys(\"C\", \"minor pentatonic\", 60, 84)
step = 0.5  # beats a note
notes = []
t = 0.0
while t < clip_length:
    length = random.choice([step, step, 2 * step])
    notes.append(Note(random.choice(keys), t, length, random.uniform(0.6, 0.9)))
    t += length
",
    ),
    (
        "Reverse",
        "\
# Reverse: the notes backwards in time, as a tape played the other way.
if notes:
    first = min(n.start for n in notes)
    last = max(n.end for n in notes)
    for n in notes:
        n.start = first + last - n.end
",
    ),
];

/// What the roll gives a run: its clip's events and selection, and the song's time.
pub(crate) struct Clip<'a> {
    pub events: &'a [Event],
    pub selected: &'a [bool],
    pub bpm: f64,
    pub beats_per_bar: u32,
    pub steps_per_beat: u32,
    /// The clip's loop length in beats.
    pub length: f64,
    /// `random`'s seed until the script sets one.
    pub seed: u64,
}

/// The note events a script works on: the notes, all of them or the selected ones.
fn targets(events: &[Event], selected: &[bool], all: bool) -> Vec<bool> {
    (events.iter().enumerate())
        .map(|(i, e)| matches!(e, Event::Note { .. }) && (all || selected.get(i) == Some(&true)))
        .collect()
}

/// `events` with the targets replaced by `notes`: the others in their order, then the script's.
pub(crate) fn merge(events: &[Event], which: &[bool], notes: &[Note]) -> Vec<Event> {
    let kept = (events.iter().zip(which))
        .filter(|(_, w)| !**w)
        .map(|(e, _)| *e);
    kept.chain(notes.iter().map(|n| n.to_event())).collect()
}

/// The state of the last `Run`.
enum State {
    Idle,
    Running {
        job: Job,
        /// The clip's events, the code and `Apply to` it runs on.
        source: Vec<Event>,
        which: Vec<bool>,
        code: String,
        all: bool,
    },
    Done {
        source: Vec<Event>,
        code: String,
        all: bool,
        result: Vec<Event>,
        summary: String,
        log: String,
    },
    Failed(Failure),
}

/// The panel's state: the code, `Apply to`, and the last run.
pub(crate) struct Panel {
    pub(crate) code: String,
    all: bool,
    /// A selection showed when it opened: `Apply to` starts at `Selected`, which it offers.
    selection: bool,
    state: State,
}

/// How the panel closed: `Apply` with the clip's new events.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Close {
    Apply(Vec<Event>),
    Cancel,
}

impl Panel {
    /// The panel with `code` (the last one, or [`DEFAULT_CODE`] when empty).
    pub(crate) fn new(code: &str, selection: bool) -> Self {
        Self {
            code: if code.trim().is_empty() {
                DEFAULT_CODE.to_owned()
            } else {
                code.to_owned()
            },
            all: !selection,
            selection,
            state: State::Idle,
        }
    }

    /// The last run's result while it is still current for `events` (and the code and `Apply to`): what the roll
    /// draws, and what `Apply` writes.
    pub(crate) fn preview(&self, events: &[Event]) -> Option<&[Event]> {
        match &self.state {
            State::Done {
                source,
                code,
                all,
                result,
                ..
            } if source == events && *code == self.code && *all == self.all => Some(result),
            _ => None,
        }
    }

    /// A script runs.
    pub(crate) fn running(&self) -> bool {
        matches!(self.state, State::Running { .. })
    }

    /// Runs the code over `clip`, stopping any run first.
    pub(crate) fn run(&mut self, clip: &Clip) {
        let which = targets(clip.events, clip.selected, self.all);
        let notes = (clip.events.iter().zip(&which))
            .filter(|(_, w)| **w)
            .filter_map(|(e, _)| Note::from_event(e))
            .collect();
        let input = Input {
            notes,
            bpm: clip.bpm,
            beats_per_bar: clip.beats_per_bar,
            steps_per_beat: clip.steps_per_beat,
            clip_length: clip.length,
            selection: !self.all,
            seed: clip.seed,
        };
        self.state = State::Running {
            job: Job::spawn(self.code.clone(), input),
            source: clip.events.to_vec(),
            which,
            code: self.code.clone(),
            all: self.all,
        };
    }

    /// Stops a run.
    pub(crate) fn stop(&mut self) {
        if let State::Running { job, .. } = &mut self.state {
            job.stop();
        }
    }

    /// Takes a finished run's result; `true` when one came.
    pub(crate) fn poll(&mut self) -> bool {
        let State::Running { job, .. } = &mut self.state else {
            return false;
        };
        let Some(result) = job.poll() else {
            return false;
        };
        let State::Running {
            source,
            which,
            code,
            all,
            ..
        } = std::mem::replace(&mut self.state, State::Idle)
        else {
            return false;
        };
        self.state = match result {
            Ok(Output { notes, log }) => {
                let had = which.iter().filter(|w| **w).count();
                let summary = format!(
                    "{had} note{} in, {} out.",
                    if had == 1 { "" } else { "s" },
                    notes.len()
                );
                State::Done {
                    result: merge(&source, &which, &notes),
                    source,
                    code,
                    all,
                    summary,
                    log,
                }
            }
            Err(failure) => State::Failed(failure),
        };
        true
    }

    /// The text under the code: what the last run printed, then how it ended.
    fn output(&self, events: &[Event]) -> (String, bool) {
        match &self.state {
            State::Idle => (
                "Run (Ctrl+Enter) to see the result. Nothing changes until Apply.".into(),
                false,
            ),
            State::Running { .. } => ("Running...".into(), false),
            State::Done { log, summary, .. } => {
                let stale = match self.preview(events) {
                    Some(_) => "",
                    None => " Changed since: Run again to see it.",
                };
                (format!("{log}{summary}{stale}"), false)
            }
            State::Failed(f) => (format!("{}{}", f.log, f.message), true),
        }
    }
}

/// The panel's rect on `screen` beside the roll `over`, on whole device pixels.
fn layout(screen: Rect, over: Rect, m: &Metrics) -> Rect {
    let w = m.round_px(m.u(WIDTH).min(screen.width() - m.u(2.0 * MARGIN)));
    let h = m.round_px(m.u(HEIGHT).min(screen.height() - m.u(2.0 * MARGIN)));
    let right = (over.right() - m.u(MARGIN)).min(screen.right() - m.u(MARGIN));
    let top = (over.center().y - h / 2.0)
        .min(screen.bottom() - m.u(MARGIN) - h)
        .max(screen.top() + m.u(MARGIN));
    let left = (right - w).max(screen.left() + m.u(MARGIN));
    Rect::from_min_size(pos2(m.round_px(left), m.round_px(top)), vec2(w, h))
}

fn button_rect(at: egui::Pos2, w: f32, m: &Metrics) -> Rect {
    Rect::from_min_size(at, vec2(m.u(w), m.u(BUTTON[1])))
}

/// One frame of the panel beside the roll `over`, over `clip`; `Some` when it closes.
pub(crate) fn show(
    ctx: &Context,
    cx: &UiCtx,
    id: Id,
    over: Rect,
    panel: &mut Panel,
    clip: &Clip,
) -> Option<Close> {
    let (m, c) = (cx.m, &cx.theme.colors);
    // The roll drew the preview before this: a finished run or a change draws it again.
    let was = (panel.code.clone(), panel.all, panel.running());
    if panel.poll() {
        ctx.request_repaint();
    }
    if panel.running() {
        ctx.request_repaint_after_secs(0.05);
    }
    let screen = ctx.content_rect();
    let rect = dialog::moved(ctx, id, layout(screen, over, m), screen);
    dialog::panel(
        &ctx.layer_painter(LayerId::new(Order::Foreground, id)),
        c,
        m,
        rect,
    );
    let backdrop = crate::ui::backdrop(ctx, id);
    let outside = backdrop.clicked() || backdrop.secondary_clicked();
    let mut close = (crate::ui::close_pressed(ctx) || outside).then_some(Close::Cancel);
    let run_key = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
    Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.allocate_exact_size(rect.size(), Sense::hover());
            let inner = rect.shrink(m.u(MARGIN));
            let text = c.text.to_color32();
            let title = inner.with_max_y(inner.top() + m.u(TITLE));
            dialog::drag_to_move(ui, id, title, rect, screen);
            ui.painter().text(
                pos2(title.left(), title.center().y),
                Align2::LEFT_CENTER,
                "Script",
                m.font_id(FontSize::Pt12),
                text,
            );
            // The examples, right-aligned on the title row.
            for (k, (name, code)) in EXAMPLES.iter().enumerate().rev() {
                let from_right = (EXAMPLES.len() - k) as f32;
                let x = title.right() - from_right * m.u(EXAMPLE_W) - (from_right - 1.0) * m.u(GAP);
                let at = pos2(x, title.center().y - m.u(BUTTON[1]) / 2.0);
                let b = Button {
                    font: FontSize::Pt10,
                    fill_off: c.control_fill.to_color32(),
                    text_off: Some(text),
                    ..dialog::button(
                        id.with(("example", k)),
                        button_rect(at, EXAMPLE_W, m),
                        name,
                        c,
                        m,
                    )
                };
                if widgets::button(ui, cx, &b, false).clicked() {
                    panel.code = (*code).to_owned();
                }
            }
            let bottom = inner.bottom();
            let buttons = Rect::from_x_y_ranges(inner.x_range(), bottom - m.u(CHOICE)..=bottom);
            let apply_to = buttons.translate(vec2(0.0, -m.u(CHOICE + GAP)));
            let output = Rect::from_x_y_ranges(
                inner.x_range(),
                apply_to.top() - m.u(GAP + OUTPUT)..=apply_to.top() - m.u(GAP),
            );
            let code_top = title.bottom() + m.u(GAP);
            let code_rect = Rect::from_x_y_ranges(
                inner.x_range(),
                code_top..=(output.top() - m.u(GAP)).max(code_top + m.u(MIN_CODE)),
            );
            code_editor(ui, cx, id, code_rect, &mut panel.code);
            let (said, failed) = panel.output(clip.events);
            output_text(ui, cx, id, output, &said, failed);
            apply_to_row(ui, cx, id, apply_to, panel);

            let button = |ui: &mut Ui, x: f32, name: &str, label: &str, enabled: bool| {
                let at = pos2(x, buttons.center().y - m.u(BUTTON[1]) / 2.0);
                let b = Button {
                    disabled: !enabled,
                    text_off: (!enabled).then(|| text.gamma_multiply(DIM)),
                    ..dialog::button(id.with(name), button_rect(at, BUTTON[0], m), label, c, m)
                };
                widgets::button(ui, cx, &b, enabled).clicked() && enabled
            };
            let running = panel.running();
            let label = if running { "Stop" } else { "Run" };
            if button(ui, inner.left(), "run", label, true) || run_key {
                if running {
                    panel.stop();
                } else {
                    panel.run(clip);
                }
                ctx.request_repaint();
            }
            let step = m.u(BUTTON[0] + MARGIN);
            let cancel_x = inner.right() - step - m.u(BUTTON[0]);
            if button(ui, cancel_x, "cancel", "Cancel", true) {
                close = Some(Close::Cancel);
            }
            let result = panel.preview(clip.events).map(<[Event]>::to_vec);
            let apply_x = inner.right() - m.u(BUTTON[0]);
            if button(ui, apply_x, "apply", "Apply", result.is_some())
                && let Some(events) = result
            {
                close = Some(Close::Apply(events));
            }
        });
    if close.is_some() {
        panel.stop();
    }
    if was.0 != panel.code || was.1 != panel.all || was.2 != panel.running() {
        ctx.request_repaint();
    }
    close
}

/// The code: a monospace text field filling `rect`, scrolling.
fn code_editor(ui: &mut Ui, cx: &UiCtx, id: Id, rect: Rect, code: &mut String) {
    let (m, c) = (cx.m, &cx.theme.colors);
    let text = c.text.to_color32();
    ui.painter()
        .rect_filled(rect, m.u(0.15), c.background.to_color32());
    let font = FontId::monospace(m.font_id(FontSize::Pt10).size);
    let inside = rect.shrink(m.u(GAP));
    ui.scope_builder(UiBuilder::new().max_rect(inside), |ui| {
        let v = ui.visuals_mut();
        v.selection.bg_fill = text.gamma_multiply(0.35);
        v.selection.stroke.color = text;
        v.text_cursor.stroke.color = text;
        ScrollArea::both()
            .id_salt(id.with("code scroll"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let edit = TextEdit::multiline(code)
                    .id(id.with("code"))
                    .code_editor()
                    .font(font)
                    .text_color(text)
                    .frame(false)
                    .desired_width(f32::INFINITY)
                    .desired_rows(1)
                    .lock_focus(true);
                ui.add_sized(vec2(ui.available_width(), ui.available_height()), edit);
            });
    });
}

/// What the last run printed and how it ended, in `rect`, scrolled to its end.
fn output_text(ui: &mut Ui, cx: &UiCtx, id: Id, rect: Rect, said: &str, failed: bool) {
    let (m, c) = (cx.m, &cx.theme.colors);
    let text = c.text.to_color32();
    ui.painter()
        .rect_filled(rect, m.u(0.15), c.control_fill.to_color32());
    let color = if failed {
        Color32::from_rgb(0xFF, 0x7A, 0x6E)
    } else {
        text
    };
    let font = FontId::monospace(m.font_id(FontSize::Pt8).size);
    ui.scope_builder(UiBuilder::new().max_rect(rect.shrink(m.u(GAP))), |ui| {
        ScrollArea::vertical()
            .id_salt(id.with("output scroll"))
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(said).font(font).color(color)).wrap());
            });
    });
}

/// `Apply to`: `Selected` (offered with a selection) or `All`.
fn apply_to_row(ui: &mut Ui, cx: &UiCtx, id: Id, r: Rect, panel: &mut Panel) {
    let (m, c) = (cx.m, &cx.theme.colors);
    let text = c.text.to_color32();
    ui.painter().text(
        pos2(r.left(), r.center().y),
        Align2::LEFT_CENTER,
        "Apply to",
        m.font_id(FontSize::Pt10),
        text,
    );
    let choice = |ui: &mut Ui, k: usize, name: &str, s: &str, on: bool, enabled: bool| {
        let at = pos2(
            r.right() - m.u(BUTTON[0]) - k as f32 * m.u(BUTTON[0] + MARGIN),
            r.center().y - m.u(BUTTON[1]) / 2.0,
        );
        let b = Button {
            fill_off: c.control_fill.to_color32(),
            text_off: Some(text.gamma_multiply(if enabled { 1.0 } else { DIM })),
            disabled: !enabled,
            ..dialog::button(id.with(name), button_rect(at, BUTTON[0], m), s, c, m)
        };
        widgets::button(ui, cx, &b, on).clicked()
    };
    let all = panel.all;
    if choice(ui, 1, "selected", "Selected", !all, panel.selection) {
        panel.all = false;
    }
    if choice(ui, 0, "all", "All", all, true) {
        panel.all = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(pos: u32, key: u8) -> Event {
        Event::Note {
            pos,
            len_beats: 0.5,
            key,
            velocity: Event::DEFAULT_VELOCITY,
            pan: Event::DEFAULT_PAN,
            slide: false,
        }
    }

    #[test]
    fn the_targets_are_the_selected_notes_or_all_and_merge_keeps_the_rest_in_order() {
        let events = [note(0, 60), note(128, 62), note(256, 64)];
        let sel = [true, false, true];
        assert_eq!(targets(&events, &sel, false), [true, false, true]);
        assert_eq!(targets(&events, &sel, true), [true, true, true]);
        assert_eq!(targets(&events, &[], false), [false, false, false]);
        let which = [true, false, true];
        let new = [Note::from_event(&note(64, 70)).unwrap()];
        assert_eq!(merge(&events, &which, &new), [note(128, 62), note(64, 70)]);
    }

    #[test]
    fn a_new_panel_shows_the_last_code_or_the_default_and_no_preview() {
        let panel = Panel::new("", true);
        assert_eq!(panel.code, DEFAULT_CODE);
        assert!(!panel.all);
        assert!(Panel::new("", false).all);
        let panel = Panel::new("notes = []\n", false);
        assert_eq!(panel.code, "notes = []\n");
        assert!(panel.preview(&[]).is_none());
        assert!(!panel.running());
    }

    #[cfg(python)]
    #[test]
    fn a_run_previews_until_the_code_changes_and_every_example_runs() {
        let events = vec![note(0, 60), note(0, 64), note(0, 67), note(256, 62)];
        let selected = vec![false; 4];
        let clip = Clip {
            events: &events,
            selected: &selected,
            bpm: 120.0,
            beats_per_bar: 4,
            steps_per_beat: 4,
            length: 4.0,
            seed: 1,
        };
        let wait = |panel: &mut Panel| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !panel.poll() {
                assert!(std::time::Instant::now() < until, "the run did not end");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let mut panel = Panel::new("", false);
        panel.run(&clip);
        assert!(panel.running());
        wait(&mut panel);
        let shown = panel.preview(&events).expect("a preview");
        let keys: Vec<u8> = shown
            .iter()
            .filter_map(|e| Note::from_event(e).map(|n| n.key))
            .collect();
        assert_eq!(keys, [72, 76, 79, 74]);
        panel.code.push_str("\n# changed\n");
        assert!(panel.preview(&events).is_none());
        for (name, code) in EXAMPLES {
            panel.code = code.to_owned();
            panel.run(&clip);
            wait(&mut panel);
            let (said, failed) = panel.output(&events);
            assert!(!failed, "{name}: {said}");
            assert!(panel.preview(&events).is_some(), "{name}");
        }
    }
}
