//! The `Flam` panel (0.0.38). The note menu's `Flam` opens it over the piano roll, and the roll draws its result
//! ([`super::notes::flam`]) in place of the notes while it is open, recomputed from the clip's notes every frame: the
//! song waits for `Apply`, so a preview is no edit and makes no undo step.
//!
//! It looks and sits as the Humanize panel ([`super::humanize`]): the dialog look without the dim, at the roll's right
//! edge. Top to bottom: the title, the sliders (name left, value right, in the channel colour; double tap: the
//! default), `Apply to`, then `Reset`, `Cancel` and `Apply`. The sliders:
//! - `Hits`: 1 (a flam) to 4 softer hits before each note (1);
//! - `Gap`: 5 to 100 ms from hit to hit, log (30 ms);
//! - `Velocity`: the nearest hit's loudness, 10 to 100 % of the note's, each earlier hit that share again (50 %).
//!
//! `Apply` writes the result as one undo step and closes; `Cancel`, Escape or a tap outside close it with the notes as
//! they were.

use eframe::egui::{
    Align2, Area, Color32, Context, Id, LayerId, Order, Rect, Sense, Ui, pos2, vec2,
};

use super::notes::{Flam, flam};
use crate::metrics::{FontSize, Metrics};
use crate::song::Event;
use crate::ui::widgets::{self, Control, ParamMenu};
use crate::ui::{UiCtx, dialog};

// Sizes in U.
const WIDTH: f32 = 12.0;
const MARGIN: f32 = 0.5;
const TITLE: f32 = 1.25;
const ROW: f32 = 1.0;
const CHOICE: f32 = 1.25;
const LABEL_W: f32 = 3.25;
const VALUE_W: f32 = 2.5;
const BUTTON: [f32; 2] = [3.0, 1.0];
/// The rows: three sliders and `Apply to`.
const BODY: f32 = 3.0 * ROW + CHOICE;
const HEIGHT: f32 = 2.0 * MARGIN + TITLE + BODY + MARGIN + CHOICE;
const DIM: f32 = 0.5;

const LABELS: [&str; 3] = ["Hits", "Gap", "Velocity"];
/// 1 hit, 30 ms (5·20^v), 50 % (0.1 + 0.9v).
const DEFAULTS: [f32; 3] = [0.0, 0.598_104_6, 0.444_444_45];

/// The panel's state: its sliders and `Apply to`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Panel {
    values: [f32; 3],
    all: bool,
    /// A selection showed when it opened: `Apply to` starts at `Selected`, which it offers.
    selection: bool,
}

/// How the panel closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Close {
    Apply,
    Cancel,
}

impl Panel {
    pub(crate) fn new(selection: bool) -> Self {
        Self {
            values: DEFAULTS,
            all: !selection,
            selection,
        }
    }

    /// What the sliders and `Apply to` say ([module docs](self)).
    pub(crate) fn settings(&self) -> Flam {
        let [h, g, v] = self.values.map(|x| f64::from(x.clamp(0.0, 1.0)));
        Flam {
            hits: 1 + (3.0 * h).round() as u32,
            gap_ms: 5.0 * 20f64.powf(g),
            velocity: 0.1 + 0.9 * v,
            all: self.all,
        }
    }

    /// `events` as `Apply` would leave them, the originals first in their order; `sel` the roll's selection.
    pub(crate) fn preview(&self, events: &[Event], sel: &[bool], bpm: f64) -> Vec<Event> {
        flam(events, sel, &self.settings(), bpm)
    }
}

fn value_text(i: usize, s: &Flam) -> String {
    match i {
        0 => s.hits.to_string(),
        1 => format!("{:.0} ms", s.gap_ms),
        _ => format!("{:.0} %", s.velocity * 100.0),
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

fn button_rect(at: eframe::egui::Pos2, m: &Metrics) -> Rect {
    Rect::from_min_size(at, vec2(m.u(BUTTON[0]), m.u(BUTTON[1])))
}

/// One frame of the panel beside the roll `over`, its sliders in `ink`; `Some` when it closes.
pub(crate) fn show(
    ctx: &Context,
    cx: &UiCtx,
    id: Id,
    over: Rect,
    ink: Color32,
    panel: &mut Panel,
) -> Option<Close> {
    let (m, c) = (cx.m, &cx.theme.colors);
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
    Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.allocate_exact_size(rect.size(), Sense::hover());
            dialog::drag_to_move(ui, id, rect, rect, screen);
            let inner = rect.shrink(m.u(MARGIN));
            let text = c.text.to_color32();
            ui.painter().text(
                pos2(inner.left(), inner.top() + m.u(TITLE) / 2.0),
                Align2::LEFT_CENTER,
                "Flam",
                m.font_id(FontSize::Pt12),
                text,
            );
            let column = Rect::from_x_y_ranges(
                inner.x_range(),
                inner.top() + m.u(TITLE)..=inner.top() + m.u(TITLE + BODY),
            );
            rows(ui, cx, id, column, ink, panel);
            let buttons = inner.with_min_y(inner.bottom() - m.u(CHOICE));
            let button = |ui: &mut Ui, x: f32, name: &str, label: &str| {
                let at = pos2(x, buttons.center().y - m.u(BUTTON[1]) / 2.0);
                let b = dialog::button(id.with(name), button_rect(at, m), label, c, m);
                widgets::button(ui, cx, &b, true).clicked()
            };
            if button(ui, inner.left(), "reset", "Reset") {
                *panel = Panel::new(panel.selection);
            }
            let step = m.u(BUTTON[0] + MARGIN);
            if button(
                ui,
                inner.right() - step - m.u(BUTTON[0]),
                "cancel",
                "Cancel",
            ) {
                close = Some(Close::Cancel);
            }
            if button(ui, inner.right() - m.u(BUTTON[0]), "apply", "Apply") {
                close = Some(Close::Apply);
            }
        });
    close
}

/// The sliders and `Apply to` in `column`.
fn rows(ui: &mut Ui, cx: &UiCtx, id: Id, column: Rect, ink: Color32, panel: &mut Panel) {
    let (m, c) = (cx.m, &cx.theme.colors);
    let (font, text) = (m.font_id(FontSize::Pt10), c.text.to_color32());
    let mut y = column.top();
    let mut next = |h: f32| {
        y += m.u(h);
        Rect::from_x_y_ranges(column.x_range(), y - m.u(h)..=y)
    };
    let label = |ui: &Ui, r: Rect, s: &str| {
        let at = pos2(r.left(), r.center().y);
        ui.painter()
            .text(at, Align2::LEFT_CENTER, s, font.clone(), text);
    };
    let settings = panel.settings();
    for (i, name) in LABELS.iter().enumerate() {
        let r = next(ROW);
        label(ui, r, name);
        let track = r
            .with_min_x(r.left() + m.u(LABEL_W))
            .with_max_x(r.right() - m.u(VALUE_W));
        let control = Control {
            menu: ParamMenu::Off,
            ..Control::new(id.with(("row", i)), track, "", ink, DEFAULTS[i])
        };
        widgets::h_slider(ui, cx, &control, &mut panel.values[i], |_| String::new());
        let at = pos2(r.right(), r.center().y);
        ui.painter().text(
            at,
            Align2::RIGHT_CENTER,
            value_text(i, &settings),
            font.clone(),
            text,
        );
    }
    let r = next(CHOICE);
    label(ui, r, "Apply to");
    let choice = |ui: &mut Ui, k: usize, name: &str, s: &str, on: bool, enabled: bool| {
        let at = pos2(
            r.right() - m.u(BUTTON[0]) - k as f32 * m.u(BUTTON[0] + MARGIN),
            r.center().y - m.u(BUTTON[1]) / 2.0,
        );
        let b = widgets::Button {
            fill_off: c.control_fill.to_color32(),
            text_off: Some(text.gamma_multiply(if enabled { 1.0 } else { DIM })),
            disabled: !enabled,
            ..dialog::button(id.with(name), button_rect(at, m), s, c, m)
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

    fn note(pos: u32, key: u8, velocity: u8) -> Event {
        Event::Note {
            pos,
            len_beats: 0.5,
            key,
            velocity,
            pan: Event::DEFAULT_PAN,
            slide: false,
        }
    }

    #[test]
    fn the_defaults_are_one_hit_30_ms_before_at_half_the_velocity() {
        let s = Panel::new(true).settings();
        assert_eq!(s.hits, 1);
        assert!((s.gap_ms - 30.0).abs() < 0.01, "{}", s.gap_ms);
        assert!((s.velocity - 0.5).abs() < 1e-6);
        assert!(!s.all);
        assert!(Panel::new(false).settings().all);
    }

    #[test]
    fn a_flam_adds_softer_hits_after_the_originals() {
        // 120 BPM: 1 beat (128 ticks) is 500 ms, so 31.25 ms is 8 ticks.
        let events = vec![note(256, 60, 200), note(512, 62, 100), note(4, 64, 100)];
        let s = Flam {
            hits: 2,
            gap_ms: 31.25,
            velocity: 0.5,
            all: false,
        };
        let out = flam(&events, &[true, false, true], &s, 120.0);
        assert_eq!(&out[..3], &events[..]);
        // Note 0: two hits; note 2 at tick 4 has no room for even one.
        assert_eq!(out.len(), 5);
        let hit = |e: &Event| match *e {
            Event::Note {
                pos,
                key,
                velocity,
                len_beats,
                ..
            } => (pos, key, velocity, (len_beats * 128.0).round() as u32),
            _ => unreachable!(),
        };
        assert_eq!(hit(&out[3]), (248, 60, 100, 8));
        assert_eq!(hit(&out[4]), (240, 60, 50, 8));
        // `All` flams the unselected one too.
        let out = flam(
            &events,
            &[true, false, true],
            &Flam { all: true, ..s },
            120.0,
        );
        assert_eq!(out.len(), 7);
    }
}
