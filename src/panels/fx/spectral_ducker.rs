//! Spectral Ducker (`honeydew_audio::spectral_ducker`), UIHeight 9.5 U: Honeydew's own panel. The display #1
//! ([`graph`]) over the knobs.
//!
//! The display reads like the Analyzer's Spectrum: x is 20 Hz to 20 kHz on a log axis, y is [`BOTTOM_DB`] to
//! [`TOP_DB`]. The key's level per band (the sidechain's spectrum) is the faint line, what each band of the audio is
//! turned down by hangs from the top, and outside the Low…High range is shaded. Without a sidechain it shows
//! `Set a sidechain`.

use eframe::egui::{Color32, Id, Rect, Shape, Stroke, Ui, pos2};
use honeydew_audio::analysis;
use honeydew_audio::spectral_ducker::{
    AMOUNT, ATTACK, BANDS, BANDS_PER_OCTAVE, DEFAULTS, FLOOR_DB, HIGH, LOW, RELEASE, RESOLUTION,
    band_hz,
};

use super::live_analysis;
use crate::panels::build::*;
use crate::ui::UiCtx;

/// The display's dB span, top and bottom.
const TOP_DB: f32 = 0.0;
const BOTTOM_DB: f32 = -72.0;
/// The grid's step, dB.
const GRID_DB: f32 = 12.0;
/// The lines' widths, U.
const LINE_U: f32 = 0.07;

/// Param `p` of `params`, normalized (the default when it is missing or not a number).
fn value(params: &[f32], p: usize) -> f32 {
    match params.get(p) {
        Some(v) if v.is_finite() => v.clamp(0.0, 1.0),
        _ => DEFAULTS[p],
    }
}

/// Low and High, Hz, low first.
fn range(params: &[f32]) -> (f32, f32) {
    let hz = |p| 20.0 * 1000f32.powf(value(params, p));
    let (a, b) = (hz(LOW), hz(HIGH));
    (a.min(b), a.max(b))
}

/// The display: grid, the range's shade, the cuts and the key's level.
fn graph(
    ui: &mut Ui,
    cx: &UiCtx,
    _id: Id,
    rect: Rect,
    module: &mut ModuleInstance,
    _state: &mut PanelState,
    ink: Color32,
) -> Vec<usize> {
    let (m, colors, params) = (cx.m, &cx.theme.colors, &module.params[..]);
    let live = live_analysis(ui, module.instance_id);
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, colors.control_fill.to_color32());
    let x_of = |hz: f32| {
        let x = ((hz / 20.0).log10() / 3.0).clamp(0.0, 1.0);
        rect.left() + x * rect.width()
    };
    let y_of = |db: f32| {
        let y = ((TOP_DB - db) / (TOP_DB - BOTTOM_DB)).clamp(0.0, 1.0);
        rect.top() + y * rect.height()
    };
    // The theme's grid ([`crate::theme::graph_grid`]): every 12 dB, and 100 Hz, 1 kHz, 10 kHz.
    let (v_line, h_line) = crate::theme::graph_grid(cx.theme, m.ppp());
    let mut db = TOP_DB - GRID_DB;
    while db > BOTTOM_DB && h_line.width > 0.0 {
        let y = m.floor_px(y_of(db));
        let rows = y..=y + h_line.width;
        painter.rect_filled(
            Rect::from_x_y_ranges(rect.x_range(), rows),
            0.0,
            h_line.color,
        );
        db -= GRID_DB;
    }
    for hz in [100.0, 1000.0, 10_000.0]
        .into_iter()
        .filter(|_| v_line.width > 0.0)
    {
        let x = m.floor_px(x_of(hz));
        let columns = x..=x + v_line.width;
        painter.rect_filled(
            Rect::from_x_y_ranges(columns, rect.y_range()),
            0.0,
            v_line.color,
        );
    }
    // Outside Low…High nothing is touched: shaded.
    let (low, high) = range(params);
    let (left, right) = (x_of(low), x_of(high));
    let shade = colors.menu_fill.to_color32().gamma_multiply(0.6);
    for (a, b) in [(rect.left(), left), (right, rect.right())] {
        if b > a {
            painter.rect_filled(Rect::from_x_y_ranges(a..=b, rect.y_range()), 0.0, shade);
        }
    }
    let text = colors.text.to_color32();
    if module.sidechain.is_none() {
        let font = m.font_id(FontSize::Pt8);
        let hint = text.gamma_multiply(0.6);
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Set a sidechain",
            font,
            hint,
        );
        return Vec::new();
    }
    // While it runs, the engine's key levels and cuts.
    let running = params.first().is_some_and(|&on| on >= 0.5);
    if let Some((levels, cuts)) = live.as_deref().and_then(analysis::spectral_ducker) {
        let edge = 2f32.powf(0.5 / BANDS_PER_OCTAVE);
        let per_db = rect.height() / (TOP_DB - BOTTOM_DB);
        let fill = ink.gamma_multiply(0.45);
        for (k, &c) in cuts.iter().enumerate().take(BANDS) {
            let c = if running && c.is_finite() {
                c.max(0.0)
            } else {
                0.0
            };
            if c > 0.05 {
                let hz = band_hz(k);
                let (a, b) = (x_of(hz / edge), x_of(hz * edge));
                let bottom = rect.top() + (c * per_db).min(rect.height());
                painter.rect_filled(Rect::from_x_y_ranges(a..=b, rect.top()..=bottom), 0.0, fill);
            }
        }
        let key: Vec<_> = (levels.iter().enumerate().take(BANDS))
            .map(|(k, &l)| {
                let l = if l.is_finite() { l } else { FLOOR_DB };
                pos2(x_of(band_hz(k)), y_of(l))
            })
            .collect();
        painter.add(Shape::line(
            key,
            Stroke::new(m.u(LINE_U), text.gamma_multiply(0.6)),
        ));
    }
    Vec::new()
}

pub(in crate::panels) fn panel() -> Panel {
    Panel::new(vstack([
        display(1).draw(graph),
        hstack([
            knob(2, "Amount").p(AMOUNT),
            knob(3, "Attack").p(ATTACK),
            knob(4, "Release").p(RELEASE),
            knob(5, "Low").p(LOW),
            knob(6, "High").p(HIGH),
            spinner(7, "Resolution").p(RESOLUTION).w(Size::U(3.0)),
        ])
        .h(Size::U(4.0)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_range_reads_low_first_and_the_defaults_span_the_audio_band() {
        assert_eq!(range(&DEFAULTS), (20.0, 20_000.0));
        let mut params = DEFAULTS;
        (params[LOW], params[HIGH]) = (1.0, 0.0);
        assert_eq!(range(&params), (20.0, 20_000.0));
        assert_eq!(value(&[f32::NAN; 6], AMOUNT), DEFAULTS[AMOUNT]);
    }
}
