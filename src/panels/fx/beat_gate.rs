//! Beat Gate (`honeydew_audio::beat_gate`), UIHeight 11 U: Honeydew's own panel (0.0.38). The step grid #1
//! ([`grid`]) over the Pattern and Length spinners and the Smooth and Mix knobs.
//!
//! **The grid.** One column per step. The bars are the step volumes; the strip under them shows each step's time
//! move (empty for Play). It shows what plays: the drawn steps, or the preset Pattern picks. While the transport runs
//! a line marks where the pattern is.
//!
//! **Touch.** A press or drag over the bars draws the volumes (near the bottom is silent, near the top full). A tap on
//! the strip opens that step's time-move menu (Play, Repeat step, Repeat 1/2, ... as a dropdown), and a long press
//! sets the step back to Play. Editing while a preset plays first makes the preset the drawn steps ([`unfold`]), so
//! the edit starts from what is heard.

use eframe::egui::{Color32, Id, Pos2, Rect, Sense, Stroke, Ui, pos2};
use honeydew_audio::analysis;
use honeydew_audio::beat_gate::{
    LENGTH, MIX, MOVES, PATTERN, SMOOTH, STEPS, TIME, VOLUME, move_value, pattern, unfold,
};

use super::live_analysis;
use crate::panels::build::*;
use crate::ui::UiCtx;
use crate::ui::popup::{self, PopupItem};

/// The move strip's share of the grid's height.
const STRIP: f32 = 0.22;
/// Within this share of the bars' height from the bottom a drawn volume is 0, from the top 1.
const SNAP: f32 = 0.06;

pub(in crate::panels) fn panel() -> Panel {
    Panel::new(vstack([
        display(1).draw(grid),
        hstack([
            spinner(2, "Pattern").p(PATTERN).w(Size::U(4.0)),
            spinner(3, "Length").p(LENGTH).w(Size::U(3.0)),
            knob(4, "Smooth").p(SMOOTH),
            knob(5, "Mix").p(MIX),
        ])
        .h(Size::U(4.0)),
    ]))
}

/// The volume the bars give at height `y` (0 bottom, 1 top), snapped at the ends.
fn drawn_volume(y: f32) -> f32 {
    match y.clamp(0.0, 1.0) {
        y if y < SNAP => 0.0,
        y if y > 1.0 - SNAP => 1.0,
        y => (y - SNAP) / (1.0 - 2.0 * SNAP),
    }
}

/// Step `k` at `x` across `rect`.
fn step_at(rect: Rect, x: f32) -> usize {
    let f = ((x - rect.left()) / rect.width()).clamp(0.0, 0.9999);
    ((f * STEPS as f32) as usize).min(STEPS - 1)
}

/// Writes `v` to param `p` when it differs, noting it in `set`.
fn write(module: &mut ModuleInstance, p: usize, v: f32, set: &mut Vec<usize>) {
    if let Some(slot) = module.params.get_mut(p).filter(|s| **s != v) {
        *slot = v;
        if !set.contains(&p) {
            set.push(p);
        }
    }
}

/// Sets step `k`'s time move to `MOVES[i]` (the move menu's pick): a preset that plays becomes the drawn steps first.
fn set_move(module: &mut ModuleInstance, k: usize, i: usize, set: &mut Vec<usize>) {
    unfold_into(module, set);
    write(module, TIME + k, move_value(i), set);
}

/// Before the first edit while a preset plays: the preset becomes the drawn steps.
fn unfold_into(module: &mut ModuleInstance, set: &mut Vec<usize>) {
    for p in unfold(&mut module.params) {
        if !set.contains(&p) {
            set.push(p);
        }
    }
}

/// The step grid: draws and edits the pattern (the module doc's **The grid** and **Touch**).
fn grid(
    ui: &mut Ui,
    cx: &UiCtx,
    id: Id,
    rect: Rect,
    module: &mut ModuleInstance,
    _state: &mut PanelState,
    ink: Color32,
) -> Vec<usize> {
    let (m, colors) = (cx.m, &cx.theme.colors);
    let split = rect.bottom() - STRIP * rect.height();
    let bars = Rect::from_x_y_ranges(rect.x_range(), rect.top()..=split);
    let strip = Rect::from_x_y_ranges(rect.x_range(), split..=rect.bottom());
    let mut set = Vec::new();
    let menu_id = id.with("move menu");

    // Touch.
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let origin = ui.input(|i| i.pointer.press_origin());
    let at = response.interact_pointer_pos();
    let in_bars = origin.is_some_and(|o| bars.contains(o));
    // The last point drawn, so a fast drag fills the steps it crossed.
    let last_id = id.with("last");
    match at {
        Some(at) if in_bars && response.is_pointer_button_down_on() => {
            unfold_into(module, &mut set);
            let y = (bars.bottom() - at.y) / bars.height();
            let (k, v) = (step_at(bars, at.x), drawn_volume(y));
            let last: Option<(usize, f32)> = ui.data(|d| d.get_temp(last_id));
            let (from, from_v) = last.unwrap_or((k, v));
            let (lo, hi) = (from.min(k), from.max(k));
            for j in lo..=hi {
                let t = if hi == lo {
                    1.0
                } else {
                    (j as f32 - from as f32) / (k as f32 - from as f32)
                };
                write(module, VOLUME + j, from_v + (v - from_v) * t, &mut set);
            }
            ui.data_mut(|d| d.insert_temp(last_id, (k, v)));
        }
        _ => ui.data_mut(|d| d.remove::<(usize, f32)>(last_id)),
    }
    if let Some(at) = at.filter(|&p| !in_bars && strip.contains(p)) {
        let k = step_at(strip, at.x);
        if response.long_touched() {
            set_move(module, k, 0, &mut set);
        } else if response.clicked() {
            // The move menu opens over the step, and its pick sets the move.
            let at = pos2(
                strip.left() + (k as f32 + 0.5) * strip.width() / STEPS as f32,
                strip.center().y,
            );
            ui.data_mut(|d| d.insert_temp(menu_id, (k, at)));
        }
    }
    if let Some((k, at)) = ui.data(|d| d.get_temp::<(usize, Pos2)>(menu_id)) {
        let items: Vec<PopupItem<usize>> = (MOVES.iter().enumerate())
            .map(|(i, &(_, name, _))| PopupItem::new(i, 0, i, name))
            .collect();
        let result = popup::show(ui.ctx(), menu_id, at, ui.ctx().content_rect(), &items, cx);
        if let Some(i) = result.selected {
            set_move(module, k, i, &mut set);
        }
        if result.close || result.selected.is_some() {
            ui.data_mut(|d| d.remove::<(usize, Pos2)>(menu_id));
        }
    }

    // Drawing: what plays now, after the edit.
    let (volumes, kinds) = pattern(&module.params);
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, colors.control_fill.to_color32());
    let column = rect.width() / STEPS as f32;
    let gap = (0.06 * column).max(1.0 / m.ppp());
    let x_of = |k: usize| rect.left() + k as f32 * column;
    // A faint band on every other beat (four steps), so the bar reads at a glance.
    let band = colors.menu_fill.to_color32().gamma_multiply(0.35);
    for beat in (1..STEPS / 4).step_by(2) {
        let (a, b) = (x_of(4 * beat), x_of(4 * beat + 4));
        painter.rect_filled(Rect::from_x_y_ranges(a..=b, rect.y_range()), 0.0, band);
    }
    let fill = ink.gamma_multiply(0.8);
    let moved = ink.gamma_multiply(0.35);
    let text = colors.text.to_color32();
    let font = m.font_id(FontSize::Pt8);
    for (k, (volume, &kind)) in volumes.iter().zip(&kinds).enumerate() {
        let (a, b) = (x_of(k) + gap, x_of(k + 1) - gap);
        let top = bars.bottom() - volume.clamp(0.0, 1.0) * bars.height();
        if bars.bottom() - top > 0.5 / m.ppp() {
            painter.rect_filled(Rect::from_x_y_ranges(a..=b, top..=bars.bottom()), 0.0, fill);
        }
        let cell = Rect::from_x_y_ranges(a..=b, strip.top() + gap..=strip.bottom() - gap);
        let tag = MOVES[kind].2;
        if !tag.is_empty() {
            painter.rect_filled(cell, 0.0, moved);
            painter.text(
                cell.center(),
                Align2::CENTER_CENTER,
                tag,
                font.clone(),
                text,
            );
        }
    }
    painter.hline(
        rect.x_range(),
        split,
        Stroke::new(1.0 / m.ppp(), text.gamma_multiply(0.3)),
    );
    // The playhead while the engine runs.
    let running = module.params.first().is_some_and(|&on| on >= 0.5);
    if let Some(position) = live_analysis(ui, module.instance_id)
        .as_deref()
        .and_then(analysis::beat_gate)
        .filter(|_| running)
    {
        let x = rect.left() + position * rect.width();
        painter.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(m.u(0.06), text.gamma_multiply(0.8)),
        );
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_pick_sets_only_its_step() {
        let mut module = crate::song::ModuleInstance::new(honeydew_audio::beat_gate::BEAT_GATE, 0);
        let mut set = Vec::new();
        let (_, before) = pattern(&module.params);
        set_move(&mut module, 3, 2, &mut set);
        let (_, after) = pattern(&module.params);
        assert_eq!(after[3], 2, "Repeat 1/2 on step 4");
        assert!(
            (0..STEPS)
                .filter(|&k| k != 3)
                .all(|k| after[k] == before[k]),
            "the other steps keep their moves"
        );
        assert_eq!(set, [TIME + 3]);
    }

    #[test]
    fn drawn_volumes_snap_at_the_ends_and_steps_cover_the_width() {
        assert_eq!(drawn_volume(0.01), 0.0);
        assert_eq!(drawn_volume(0.99), 1.0);
        assert!((drawn_volume(0.5) - 0.5).abs() < 1e-6);
        let rect = Rect::from_min_max(pos2(10.0, 0.0), pos2(170.0, 10.0));
        assert_eq!(step_at(rect, 10.0), 0);
        assert_eq!(step_at(rect, 25.0), 1);
        assert_eq!(step_at(rect, 170.0), STEPS - 1);
        assert_eq!(step_at(rect, 500.0), STEPS - 1);
    }
}
