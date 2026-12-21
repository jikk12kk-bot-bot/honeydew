//! The first-run tour (0.0.38): a few cards on what is where, one at a time, over the screen dimmed as What's New's.
//! It opens by itself once on a fresh install ([`Settings::tour_seen`]) and from SETTINGS' `Show tour`.
//!
//! The card is What's New's dialog ([`super::whats_new`]): `menuFill` in a 2 px border, min(12 U, W - 2.5 U) wide, a
//! title, a step count (`2 / 6`, alpha 0.6), a divider and the step's text, then `Skip` (a light button) and `Next`
//! (`Done` on the last card, an `accent` button). `Skip`, `Done`, a tap outside and Escape close it; the arrow keys step.
//!
//! [`Settings::tour_seen`]: crate::settings::Settings::tour_seen

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Area, Color32, Galley, Id, LayerId, Order, Rect, Sense, pos2, vec2,
};

use super::{AppCtx, Nav};
use crate::metrics::FontSize;
use crate::ui::anim;
use crate::ui::widgets::pressed;

/// Each card's title and text.
pub const STEPS: [(&str, &str); 6] = [
    (
        "Welcome to Honeydew",
        "A quick look at what is where. Tap Next to go on, or Skip to start right away. You can see this again from Settings, Show tour.",
    ),
    (
        "The playlist",
        "Each row is a track. Long press an empty spot to add a clip, tap a clip to select it and drag it to move it. Double tap a clip to edit its notes, hits or audio.",
    ),
    (
        "Play and record",
        "The transport bar plays, stops and records. Tap the tempo to change it. Drag on the ruler to pick a range to loop.",
    ),
    (
        "Instruments and effects",
        "Each channel has a rack: its instrument, then its effects. Add modules to it from the modules browser. The CTRL menu acts on the last knob you touched: automate it, link it to a MIDI controller or fine tune it.",
    ),
    (
        "The keyboard and pads",
        "Open the keyboard to play the current track live, or the pads on a drum track. Record what you play straight into a clip.",
    ),
    (
        "Menu and settings",
        "The main menu opens your songs, exports audio and MIDI, and holds the settings: themes, scaling, audio, MIDI and Low-end phone mode for slower phones.",
    ),
];

// Sizes in U, as What's New's.
const WIDTH: f32 = 12.0;
const SIDE_ROOM: f32 = 2.5;
const PAD: f32 = 0.8;
const RADIUS: f32 = 0.4;
const GAP: f32 = 0.55;
const BUTTON_GAP: f32 = 0.85;
const BUTTON_H: f32 = 1.35;
const BUTTON_RADIUS: f32 = 0.25;
const BUTTON_SPACE: f32 = 0.4;
const BORDER_PX: f32 = 2.0;
const BORDER_TEXT: f32 = 0.45;
const COUNT_ALPHA: f32 = 0.6;
const BODY_ALPHA: f32 = 0.8;
const DIVIDER_ALPHA: f32 = 0.18;

/// What the tour keeps while it shows: the card shown.
#[derive(Default)]
pub struct State {
    pub step: usize,
}

/// `a` mixed into `b` by `t`.
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let ch = |x: u8, y: u8| (f32::from(x) * (1.0 - t) + f32::from(y) * t).round() as u8;
    Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

/// Shows the tour over everything; returns `Nav::Close` once it closes.
pub fn show(state: &mut State, ui: &mut egui::Ui, app: &mut AppCtx) -> Option<Nav> {
    let ctx = ui.ctx().clone();
    let (cx, screen) = (&app.cx, app.regions.screen);
    let (m, c) = (cx.m, &cx.theme.colors);
    let id = Id::new("tour");
    let outside = crate::ui::backdrop(&ctx, id).clicked();
    let dim = ctx.layer_painter(LayerId::new(Order::Middle, id.with("backdrop")));
    dim.rect_filled(
        screen,
        0.0,
        anim::dim(c.background.to_color32(), anim::DIM_ALPHA),
    );
    state.step = state.step.min(STEPS.len() - 1);
    let (title, body) = STEPS[state.step];
    let last = state.step + 1 == STEPS.len();

    let font = m.font_id(FontSize::Pt10);
    let text = c.text.to_color32();
    let line_h = ctx.fonts_mut(|f| f.row_height(&font));
    let pad = m.round_px(m.u(PAD).max(line_h));
    let w = (m.u(WIDTH).min(screen.width() - m.u(SIDE_ROOM))).max(2.0 * pad);
    let inner_w = w - 2.0 * pad;
    let wrapped = |s: &str, color: Color32| -> Arc<Galley> {
        ctx.fonts_mut(|f| f.layout(s.to_owned(), font.clone(), color, inner_w))
    };
    let body = wrapped(body, text.gamma_multiply(BODY_ALPHA));
    let content_h =
        line_h + 2.0 * m.u(GAP) + 1.0 / m.ppp() + body.size().y + m.u(BUTTON_GAP) + m.u(BUTTON_H);
    let h = (content_h + 2.0 * pad).min(screen.height()).max(2.0 * pad);
    let rect = Rect::from_center_size(screen.center(), vec2(w, h));
    let view = rect.shrink(pad);

    let mut close = outside || crate::keymap::pressed(&ctx, "close");
    let (back, forward) = ctx.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowLeft),
            i.key_pressed(egui::Key::ArrowRight),
        )
    });
    let mut step = state.step;
    if back {
        step = step.saturating_sub(1);
    }
    if forward && !last {
        step += 1;
    }
    Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .fade_in(false)
        .show(&ctx, |ui| {
            ui.set_min_size(rect.size());
            let painter = ctx.layer_painter(ui.layer_id());
            let radius = m.u(RADIUS).min(rect.width().min(rect.height()) / 2.0);
            let fill = c.menu_fill.to_color32();
            let border = BORDER_PX / m.ppp();
            painter.rect_filled(
                rect.expand(border),
                radius + border,
                mix(fill, text, BORDER_TEXT),
            );
            painter.rect_filled(rect, radius, fill);
            let clipped = painter.with_clip_rect(view);
            let mut y = view.top();
            let (left, right) = (view.left(), view.right());
            clipped.text(pos2(left, y), Align2::LEFT_TOP, title, font.clone(), text);
            let count = format!("{} / {}", state.step + 1, STEPS.len());
            let faint = text.gamma_multiply(COUNT_ALPHA);
            clipped.text(
                pos2(right, y),
                Align2::RIGHT_TOP,
                count,
                font.clone(),
                faint,
            );
            y += line_h + m.u(GAP);
            let divider = Rect::from_x_y_ranges(left..=right, y..=y + 1.0 / m.ppp());
            clipped.rect_filled(divider, 0.0, text.gamma_multiply(DIVIDER_ALPHA));
            y += 1.0 / m.ppp() + m.u(GAP);
            let body_h = body.size().y;
            clipped.galley(pos2(left, y), body, text);
            y += body_h + m.u(BUTTON_GAP);
            let half = (view.width() - m.u(BUTTON_SPACE)) / 2.0;
            let buttons = [
                ("Skip", left, false),
                (if last { "Done" } else { "Next" }, right - half, true),
            ];
            for (label, x, main) in buttons {
                let b = Rect::from_min_size(pos2(x, y), vec2(half, m.u(BUTTON_H)));
                let response = ui.interact(b.intersect(view), id.with(label), Sense::click());
                let held = response.is_pointer_button_down_on() || response.hovered();
                let (fill, ink) = match main {
                    true => (c.accent.to_color32(), c.text_on_accent.to_color32()),
                    false => (c.control_fill.to_color32(), text),
                };
                let fill = if held { pressed(fill) } else { fill };
                clipped.rect_filled(b, m.u(BUTTON_RADIUS), fill);
                clipped.text(b.center(), Align2::CENTER_CENTER, label, font.clone(), ink);
                if response.clicked() {
                    match (main, last) {
                        (true, false) => step += 1,
                        _ => close = true,
                    }
                }
            }
        });
    state.step = step;
    if close {
        state.step = 0;
        return Some(Nav::Close);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_card_has_a_title_and_plain_text() {
        for (title, body) in STEPS {
            assert!(!title.is_empty() && body.len() > 40, "{title}");
            assert!(body.is_ascii() && title.is_ascii(), "{title}");
        }
    }
}
