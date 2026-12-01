//! `Input value…` (Honeydew): the parameter menu item of every knob and slider that opens a dialog box to type the
//! value in, in the control's own text (`440 Hz`, `-6 dB`, `25% L`, `3 steps`). The control's value becomes the one
//! whose text reads nearest the typed number ([`solve`]).

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    Align, Align2, Area, Id, Key, Margin, Order, Rect, Sense, TextEdit, Ui, pos2, vec2,
};

use super::button;
use crate::metrics::FontSize;
use crate::ui::automation::value::number;
use crate::ui::{UiCtx, dialog};

/// The dialog box (U): its size, padding, the title, field and button rows (top, height) and the button width.
const PANEL: [f32; 2] = [8.0, 4.5];
const PANEL_PAD: f32 = 0.5;
const TITLE_ROW: (f32, f32) = (0.25, 1.0);
const FIELD_ROW: (f32, f32) = (1.25, 1.25);
const BUTTON_ROW: (f32, f32) = (2.75, 1.25);
const BUTTON_W: f32 = 3.0;
/// How many values [`solve`] reads across [0, 1] before it narrows down.
const SAMPLES: usize = 2048;

/// The dialog of a control while it is open: the typed text, and whether it has just opened (its text is selected
/// then, so typing replaces it).
#[derive(Clone, Debug)]
struct Typing {
    text: String,
    fresh: bool,
}

fn key(id: Id) -> Id {
    id.with("input value")
}

/// Opens control `id`'s dialog on its value text `text`.
pub(super) fn open(ui: &Ui, id: Id, text: String) {
    ui.data_mut(|d| d.insert_temp(key(id), Typing { text, fresh: true }));
}

/// Control `id`'s dialog while it is open: `Enter` or `OK` returns the value whose text (`display`) reads the typed
/// one ([`solve`], on the menu's items when `steps`), and closes it; a text that reads no number keeps it open.
/// Escape, `Cancel` or a tap outside closes it.
pub(super) fn show(
    ui: &mut Ui,
    cx: &UiCtx,
    id: Id,
    display: &dyn Fn(f32) -> String,
    steps: Option<usize>,
    current: f32,
) -> Option<f32> {
    let mut typing: Typing = ui.data(|d| d.get_temp(key(id)))?;
    let ctx = ui.ctx().clone();
    let (c, m) = (&cx.theme.colors, cx.m);
    let ink = c.text.to_color32();
    let dialog_id = key(id).with("dialog");
    let field_id = dialog_id.with("field");
    let screen = ctx.content_rect();
    let size = vec2(m.u(PANEL[0]), m.u(PANEL[1]));
    let min = screen.center() - size / 2.0;
    let rect = Rect::from_min_size(pos2(m.round_px(min.x), m.round_px(min.y)), size);
    let backdrop = dialog::dialog_box(&ctx, dialog_id, (c, m), screen, rect);
    let mut close =
        backdrop.clicked() || backdrop.secondary_clicked() || crate::ui::close_pressed(&ctx);
    let mut ok = false;
    Area::new(dialog_id)
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .fade_in(false)
        .show(&ctx, |ui| {
            ui.allocate_exact_size(rect.size(), Sense::hover());
            let pad = m.u(PANEL_PAD);
            let row = |(top, h): (f32, f32)| {
                Rect::from_x_y_ranges(
                    rect.left() + pad..=rect.right() - pad,
                    rect.top() + m.u(top)..=rect.top() + m.u(top + h),
                )
            };
            let painter = ui.painter().clone();
            let font = m.font_id(FontSize::Pt12);
            let title = row(TITLE_ROW).center();
            painter.text(title, Align2::CENTER_CENTER, "Input value", font, ink);
            let field = row(FIELD_ROW);
            painter.rect_filled(field, 0.0, c.background.to_color32());
            let visuals = ui.visuals_mut();
            visuals.text_cursor.stroke.color = ink;
            visuals.selection.bg_fill = c.accent.to_color32().gamma_multiply(0.5);
            visuals.selection.stroke.color = ink;
            let edit = TextEdit::singleline(&mut typing.text)
                .id(field_id)
                .frame(false)
                .margin(Margin::symmetric(m.u(0.25) as i8, 0))
                .font(m.font_id(FontSize::Pt10))
                .text_color(ink)
                .desired_width(f32::INFINITY)
                .min_size(field.size())
                .vertical_align(Align::Center);
            let mut response = ui.put(field, edit);
            crate::android_text::edit(&mut response, &mut typing.text, usize::MAX);
            ok = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let unfocused = !response.has_focus() && !response.lost_focus();
            if typing.fresh || (crate::android_text::REFOCUS && unfocused) {
                response.request_focus();
                let mut state = TextEditState::load(ui.ctx(), field_id).unwrap_or_default();
                let chars = typing.text.chars().count();
                let all = CCursorRange::two(CCursor::new(0), CCursor::new(chars));
                state.cursor.set_char_range(Some(all));
                state.store(ui.ctx(), field_id);
                typing.fresh = false;
            }
            let buttons = row(BUTTON_ROW);
            let w = m.u(BUTTON_W);
            for (part, x) in [("Cancel", buttons.left()), ("OK", buttons.right() - w)] {
                let at = Rect::from_x_y_ranges(x..=x + w, buttons.y_range());
                let b = dialog::button(dialog_id.with(part), at, part, c, m);
                if button(ui, cx, &b, true).clicked() {
                    (ok, close) = (ok || part == "OK", close || part == "Cancel");
                }
            }
        });
    let value = ok
        .then(|| solve(&typing.text, display, steps, current))
        .flatten();
    if value.is_some() || close {
        ctx.memory_mut(|mem| mem.surrender_focus(field_id));
        ui.data_mut(|d| d.remove::<Typing>(key(id)));
    } else {
        ui.data_mut(|d| d.insert_temp(key(id), typing));
    }
    ctx.request_repaint();
    value
}

/// The value in [0, 1] (one of the `steps` menu items k/(n − 1) when given) whose text `display` reads nearest to
/// `typed`: the same text, else the nearest number ([`number`]: `k` thousands, `ms`, `L` for left). A typed number
/// without a unit takes the unit the value has now (`3` on a knob at `2.5 kHz` is 3 kHz). Of equally near values the
/// one nearest `current` wins. `None` when `typed` reads no number and names no text.
pub(super) fn solve(
    typed: &str,
    display: &dyn Fn(f32) -> String,
    steps: Option<usize>,
    current: f32,
) -> Option<f32> {
    let typed = typed.trim();
    let mut want = number(typed);
    // No unit typed: the one the value shows now.
    if typed.chars().all(|c| !c.is_alphabetic()) {
        let now = display(current);
        let plain = number(&strip_units(&now));
        if let (Some(w), Some(shown), Some(plain)) = (want, number(&now), plain)
            && plain != 0.0
            && shown != 0.0
        {
            want = Some(w * (shown / plain).abs());
        }
    }
    let distance = |v: f32| {
        let text = display(v);
        if text.trim().eq_ignore_ascii_case(typed) {
            return 0.0;
        }
        match (want, number(&text)) {
            (Some(a), Some(b)) => (a - b).abs(),
            _ => f64::INFINITY,
        }
    };
    let candidates: Vec<f32> = match steps {
        Some(n) if n > 1 => (0..n).map(|k| k as f32 / (n - 1) as f32).collect(),
        Some(_) => vec![0.0],
        None => (0..=SAMPLES).map(|k| k as f32 / SAMPLES as f32).collect(),
    };
    let mut best: Option<(f64, f32)> = None;
    for &v in &candidates {
        let d = distance(v);
        let nearer = |(bd, bv): (f64, f32)| {
            d < bd || (d == bd && (v - current).abs() < (bv - current).abs())
        };
        if d.is_finite() && best.is_none_or(nearer) {
            best = Some((d, v));
        }
    }
    let (d, mut v) = best?;
    // Continuous: narrow down between the neighbours by halving, while the text's number brackets the typed one.
    if steps.is_none()
        && d > 0.0
        && let Some(want) = want
    {
        let step = 1.0 / SAMPLES as f32;
        let read = |v: f32| number(&display(v)).map(|n| n - want);
        for (lo, hi) in [((v - step).max(0.0), v), (v, (v + step).min(1.0))] {
            let (Some(a), Some(b)) = (read(lo), read(hi)) else {
                continue;
            };
            if a.signum() == b.signum() {
                continue;
            }
            let (mut lo, mut hi, mut a) = (lo, hi, a);
            for _ in 0..24 {
                let mid = 0.5 * (lo + hi);
                let Some(x) = read(mid) else { break };
                if x.signum() == a.signum() {
                    (lo, a) = (mid, x);
                } else {
                    hi = mid;
                }
            }
            v = if read(hi).is_some_and(|x| x.abs() <= a.abs()) {
                hi
            } else {
                lo
            };
            break;
        }
    }
    Some(v.clamp(0.0, 1.0))
}

/// `text` with the letters after its number dropped: what its number reads without a unit.
fn strip_units(text: &str) -> String {
    let lower = text.trim().to_lowercase();
    let start = lower.find(|c: char| c.is_ascii_digit() || c == '.');
    let Some(start) = start else {
        return lower;
    };
    let end = lower[start..]
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .map_or(lower.len(), |len| start + len);
    lower[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::solve;

    fn hz(v: f32) -> String {
        let f = 20.0 + 19_980.0 * v;
        if f >= 1000.0 {
            format!("{:.1} kHz", f / 1000.0)
        } else {
            format!("{f:.0} Hz")
        }
    }

    #[test]
    fn a_typed_value_lands_on_the_text_nearest_it() {
        let f = |v: f32| 20.0 + 19_980.0 * v;
        let v = solve("1000 Hz", &hz, None, 0.5).unwrap();
        assert!((f(v) - 1000.0).abs() < 60.0, "{}", f(v));
        let v = solve("440", &hz, None, 0.0).unwrap();
        assert!((f(v) - 440.0).abs() < 1.0, "{}", f(v));
        // No unit: the one shown now.
        let v = solve("3", &hz, None, 0.5).unwrap();
        assert!((f(v) - 3000.0).abs() < 60.0, "{}", f(v));
        assert_eq!(solve("loud", &hz, None, 0.5), None);
    }

    #[test]
    fn a_menu_takes_one_of_its_items() {
        let steps = |v: f32| format!("{} steps", (v * 15.0).round() as u32 + 1);
        assert_eq!(solve("4", &steps, Some(16), 0.0), Some(3.0 / 15.0));
    }
}
