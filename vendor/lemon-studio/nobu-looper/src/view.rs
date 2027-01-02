// Copyright (C) 2027 ItsAlphaNeon
// SPDX-License-Identifier: GPL-3.0-or-later
// This file is part of Lemon Studio: https://github.com/ItsAlphaNeon/Lemon-Studio

//! Nobu Looper editor: painting and hit regions (platform independent). Effectrix / Looperator style layout:
//! 16-step grid with 6 effect rows, dry/wet knob, and 4 preset buttons. The Lemon "Pith" plugin look.
//!
// spec: plugins/nobu-looper.md §2, ui/lemon-design.md §11.1

use nobu_looper_dsp::{Pattern, ROWS, STEPS, ROW_NAMES, STUTTER, REVERSE, TAPE, HALF, GATE, LOWPASS};
use os_theme::design::lemon as brand;
use os_ui::kit::lemon::{self, plug};
use os_ui::kit::{eq as keq, State as Look};
use os_ui::{Canvas, Color, Font, Rect};

use crate::ctl;

/// Editor size in logical pixels.
pub const W: u32 = 580;
pub const H: u32 = 320;

const BG: Color = plug::BG;
const WELL: Color = plug::WELL;
const EDGE: Color = plug::FACE;
pub const TEXT: Color = brand::TEXT;
const DIM: Color = plug::DIM;
const FAINT: Color = plug::FAINT;
const OFF: Color = plug::OFF;
pub const ACCENT: Color = brand::MAIN;

const LABEL: Font = Font::new(10);
const SMALL: Font = Font::new(9);
const VALUE_FONT: Font = Font::new(11).bold();

/// The layout's grid: 6 px from edges and between cards.
const GAP: f32 = 6.0;
const fn edges(x0: f32, x1: f32, y0: f32, y1: f32) -> Rect {
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}
const LEFT_COL: (f32, f32) = (GAP, 420.0);
const RIGHT_COL: (f32, f32) = (426.0, W as f32 - GAP);
const HEAD: (f32, f32) = (GAP, 44.0);
const BAND: f32 = 15.0;
const FOOT: f32 = 10.0;

/// The grid area: 16 steps x 6 rows, each cell 22x22 px with 2 px gap.
const GRID_X: f32 = LEFT_COL.0 + GAP;
const GRID_Y: f32 = HEAD.1 + GAP;
const CELL: f32 = 22.0;
const CELL_GAP: f32 = 2.0;
const GRID_W: f32 = STEPS as f32 * CELL + (STEPS - 1) as f32 * CELL_GAP;
const GRID_H: f32 = ROWS as f32 * CELL + (ROWS - 1) as f32 * CELL_GAP;

/// The dry/wet knob position.
const MIX_KNOB_CX: f32 = RIGHT_COL.0 + 64.0;
const MIX_KNOB_CY: f32 = RIGHT_COL.0 + 64.0;
const MIX_KNOB_R: f32 = 28.0;

/// The preset buttons.
const PRESET_BTN_W: f32 = 70.0;
const PRESET_BTN_H: f32 = 30.0;
const PRESET_START_X: f32 = RIGHT_COL.0 + 8.0;
const PRESET_START_Y: f32 = MIX_KNOB_CY + MIX_KNOB_R + 16.0;
const PRESET_GAP_X: f32 = 8.0;
const PRESET_GAP_Y: f32 = 8.0;

/// The playhead indicator well.
const PLAYHEAD_WELL: Rect = edges(RIGHT_COL.0 + 8.0, RIGHT_COL.1 - 8.0, PRESET_START_Y + 2 * (PRESET_BTN_H + PRESET_GAP_Y) + 8.0, RIGHT_COL.1 - 8.0);

/// Row names for the hint well.
const ROW_NAME_SHORT: [&str; ROWS] = ["STUT", "REV", "TAPE", "HALF", "GATE", "LPF"];

/// The hint well at the bottom.
const HINT_WELL: Rect = edges(GAP, W as f32 - GAP, H as f32 - 30.0, H as f32 - GAP);

/// What a region of the editor does when clicked or dragged.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// A grid cell (step, row).
    Cell(usize, usize),
    /// The dry/wet knob.
    Mix,
    /// A preset button (0..3).
    Preset(usize),
    /// The wordmark (the About menu).
    Logo,
}

impl Target {
    pub fn id(&self) -> String {
        match self {
            Target::Cell(step, row) => format!("cell-{}-{}", step, row),
            Target::Mix => "mix".into(),
            Target::Preset(i) => format!("preset-{}", i),
            Target::Logo => "".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub r: Rect,
    pub t: Target,
}

/// The pointer and the pressed control.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewState {
    pub mouse: Option<(f32, f32)>,
    pub pressed: Option<Target>,
    /// The pattern being shown/edited (the pending pattern, or current if no pending).
    pub pattern: Pattern,
    /// Whether the transport is playing.
    pub playing: bool,
    /// The playhead position (step 0..15, fraction 0..1).
    pub playhead_step: usize,
    pub playhead_frac: f32,
}

struct Ui<'a> {
    c: &'a mut Canvas,
    t: &'a os_theme::Palette,
    m: &'a dyn Model,
    st: &'a ViewState,
    hits: Vec<Hit>,
}

impl Ui<'_> {
    fn hit(&mut self, r: Rect, t: Target) {
        self.hits.push(Hit { r, t });
    }
    fn state(&self, r: Rect, t: &Target) -> Look {
        let pressed = self.st.pressed.as_ref() == Some(t);
        let hover = !pressed && self.st.pressed.is_none() && self.st.mouse.is_some_and(|(x, y)| r.contains(x, y));
        Look { hover, pressed, ..Look::NORMAL }
    }
}

/// Read access to parameter values by id.
pub trait Model {
    fn norm(&self, id: &str) -> f32;
    fn plain(&self, id: &str) -> f32;
    fn text(&self, id: &str) -> String;
}

impl Model for os_plugkit::vals::Vals {
    fn norm(&self, id: &str) -> f32 {
        os_plugkit::vals::Vals::norm(self, id)
    }
    fn plain(&self, id: &str) -> f32 {
        os_plugkit::vals::Vals::plain(self, id)
    }
    fn text(&self, id: &str) -> String {
        os_plugkit::vals::Vals::text(self, id)
    }
}

/// The pattern values shown (the first `n` of `MAX`).
pub fn values(m: &dyn Model) -> Pattern {
    let mut pat = Pattern::default();
    for row in 0..ROWS {
        for step in 0..STEPS {
            let id = format!("cell-{}-{}", step, row);
            let v = m.plain(&id).round() as i32;
            if v != 0 {
                pat.set(row, step, true);
            }
        }
    }
    pat.mix = m.plain("mix").round() as i32 as f32 / 128.0;
    pat.mix = pat.mix.clamp(0.0, 1.0);
    pat
}

/// Paints the editor; `hint` (empty when the host shows it) goes in the hint well.
pub fn paint(spec: &Spec, c: &mut Canvas, t: &os_theme::Palette, m: &dyn Model, st: &ViewState, hint: &str) -> Vec<Hit> {
    let mut ui = Ui { c, t, m, st, hits: Vec::new() };
    ui.c.begin_frame(None);
    ui.c.clear(BG);

    // Background panel for the grid
    let grid_bg = Rect::new(GRID_X - 8.0, GRID_Y - 8.0, GRID_W + 16.0, GRID_H + 16.0);
    lemon::plug_panel(ui.c, grid_bg);
    heading(&mut ui, GRID_X - 8.0, GRID_X + GRID_W + 8.0, GRID_Y - 20.0, "SEQUENCER");

    // Draw the grid
    draw_grid(&mut ui, &st.pattern, st.playing, st.playhead_step, st.playhead_frac);

    // Right column: dry/wet and presets
    let right_bg = Rect::new(RIGHT_COL.0 - 4.0, HEAD.1 + GAP, RIGHT_COL.1 - RIGHT_COL.0 + 8.0, PLAYHEAD_WELL.bottom() - HEAD.1 - GAP + 8.0);
    lemon::plug_panel(ui.c, right_bg);
    heading(&mut ui, RIGHT_COL.0 - 4.0, RIGHT_COL.1 + 4.0, HEAD.1 + GAP - 12.0, "MIX / PRESETS");

    // Dry/Wet knob
    draw_mix_knob(&mut ui);

    // Preset buttons
    draw_preset_buttons(&mut ui);

    // Playhead well
    draw_playhead_well(&mut ui, st.playing, st.playhead_step, st.playhead_frac);

    // Wordmark
    let _mark = logo(&mut ui, spec);

    // Hint well
    lemon::plug_well(ui.c, HINT_WELL, 6.0);
    if !hint.is_empty() {
        let lh = ui.c.line_height(LABEL);
        let hint_text = fitted(ui.c, LABEL, hint, HINT_WELL.w - 16.0);
        ui.c.text_clip(LABEL, HINT_WELL.x + 8.0, (HINT_WELL.cy() - lh / 2.0).round(), HINT_WELL.w - 16.0, brand::TEXT, &hint_text);
    }

    ui.hits
}

/// A card's heading.
fn heading(ui: &mut Ui, x0: f32, x1: f32, y: f32, s: &str) {
    let lh = ui.c.line_height(LABEL);
    let w = lemon::spaced_width(ui.c, LABEL, s, 1.0);
    let tx = ((x0 + x1 + 1.0) / 2.0 - w / 2.0).round();
    lemon::spaced(ui.c, LABEL, tx, (y - lh / 2.0).round(), DIM, s, 1.0);
    let old = ui.c.rescale(1.0);
    let w1 = lemon::spaced_width(ui.c, LABEL, s, 1.0);
    ui.c.unscale(old);
    if ((x0 + x1 + 1.0) / 2.0 - w1 / 2.0).round() - 7.0 > x0 + 8.0 {
        ui.c.fill_rect(Rect::span(x0 + 4.0, tx - 7.0, y, y + 1.0), Color::rgb(0x3c3c3c));
        ui.c.fill_rect(Rect::span((tx + w + 6.0).round(), x1 - 4.0, y, y + 1.0), Color::rgb(0x3c3c3c));
    }
}

/// Draw the 16x6 grid.
fn draw_grid(ui: &mut Ui, pattern: &Pattern, playing: bool, playhead_step: usize, playhead_frac: f32) {
    for row in 0..ROWS {
        for step in 0..STEPS {
            let x = GRID_X + step as f32 * (CELL + CELL_GAP);
            let y = GRID_Y + row as f32 * (CELL + CELL_GAP);
            let r = Rect::new(x, y, CELL, CELL);

            let on = pattern.on(row, step);
            let is_playhead = playing && step == playhead_step;

            // Cell background
            let bg_col = if on {
                if is_playhead {
                    ACCENT.with_alpha(200)
                } else {
                    ACCENT.with_alpha(160)
                }
            } else {
                WELL
            };
            lemon::plug_well(ui.c, r, 3.0);
            ui.c.fill_rrect(r, 3.0, bg_col);

            // Row label on the left of first column
            if step == 0 {
                let label_r = Rect::new(GRID_X - 40.0, y, 38.0, CELL);
                let lh = ui.c.line_height(SMALL);
                ui.c.text(SMALL, label_r.x + 2.0, (label_r.cy() - lh / 2.0).round(), DIM, ROW_NAME_SHORT[row]);
            }

            // Step number at top of first row
            if row == 0 {
                let label_r = Rect::new(x, GRID_Y - 18.0, CELL, 16.0);
                let lh = ui.c.line_height(SMALL);
                ui.c.text_center(SMALL, label_r, DIM, &format!("{}", step + 1));
            }

            // Playhead indicator line at top of cell
            if is_playhead {
                let line_x = r.x + r.w * playhead_frac;
                ui.c.fill_rect(Rect::new(line_x, r.y, 2.0, r.h), ACCENT);
            }

            ui.hit(r, Target::Cell(step, row));
        }
    }
}

/// Draw the dry/wet knob.
fn draw_mix_knob(ui: &mut Ui) {
    let target = Target::Mix;
    let hr = Rect::new(MIX_KNOB_CX - MIX_KNOB_R - 6.0, MIX_KNOB_CY - MIX_KNOB_R - 6.0, 2.0 * MIX_KNOB_R + 12.0, 2.0 * MIX_KNOB_R + 12.0);
    let st = ui.state(hr, &target);
    let mix_norm = ui.m.norm("mix").clamp(0.0, 1.0);
    lemon::dial(ui.c, MIX_KNOB_CX, MIX_KNOB_CY, MIX_KNOB_R, 3.2, mix_norm, false, ACCENT, st);

    // Caption
    let lh = ui.c.line_height(LABEL);
    let vh = ui.c.line_height(VALUE_FONT);
    let text = ui.m.text("mix");
    ui.c.text_center(LABEL, Rect::new(MIX_KNOB_CX - 50.0, MIX_KNOB_CY + MIX_KNOB_R + 8.0, 100.0, lh), ACCENT, &text);
    ui.c.text_center(VALUE_FONT, Rect::new(MIX_KNOB_CX - 50.0, MIX_KNOB_CY + MIX_KNOB_R + 8.0 + lh + 2.0, 100.0, vh), TEXT, &format!("{:.0}%", mix_norm * 100.0));

    ui.hit(hr, target);
}

/// Draw the 4 preset buttons.
fn draw_preset_buttons(ui: &mut Ui) {
    for i in 0..4 {
        let col = i % 2;
        let row = i / 2;
        let x = PRESET_START_X + col as f32 * (PRESET_BTN_W + PRESET_GAP_X);
        let y = PRESET_START_Y + row as f32 * (PRESET_BTN_H + PRESET_GAP_Y);
        let r = Rect::new(x, y, PRESET_BTN_W, PRESET_BTN_H);

        let target = Target::Preset(i);
        let st = ui.state(r, &target);

        // Button background
        let bg = if st.pressed { ACCENT.with_alpha(200) } else if st.hover { ACCENT.with_alpha(80) } else { WELL };
        ui.c.fill_rrect(r, 4.0, bg);
        ui.c.stroke_rrect(r, 4.0, 1.0, if st.hover || st.pressed { ACCENT } else { EDGE });

        // Button text
        let lh = ui.c.line_height(LABEL);
        let text = match i {
            0 => "PRESET 1",
            1 => "PRESET 2",
            2 => "PRESET 3",
            _ => "PRESET 4",
        };
        ui.c.text_center(LABEL, r, if st.pressed || st.hover { ACCENT } else { TEXT }, text);

        ui.hit(r, target);
    }
}

/// Draw the playhead position well.
fn draw_playhead_well(ui: &mut Ui, playing: bool, step: usize, frac: f32) {
    lemon::plug_well(ui.c, PLAYHEAD_WELL, 6.0);

    let lh = ui.c.line_height(LABEL);
    let title = "PLAYHEAD";
    ui.c.text_center(LABEL, Rect::new(PLAYHEAD_WELL.x, PLAYHEAD_WELL.y + 4.0, PLAYHEAD_WELL.w, lh), DIM, title);

    if playing {
        // Draw a mini playhead bar
        let bar_y = PLAYHEAD_WELL.cy();
        let bar_h = 8.0;
        let bar_r = Rect::new(PLAYHEAD_WELL.x + 8.0, bar_y - bar_h / 2.0, PLAYHEAD_WELL.w - 16.0, bar_h);
        ui.c.fill_rrect(bar_r, 2.0, WELL);

        // Current step marker
        let step_w = bar_r.w / STEPS as f32;
        let step_x = bar_r.x + step as f32 * step_w;
        ui.c.fill_rect(Rect::new(step_x, bar_r.y, 2.0, bar_r.h), ACCENT);

        // Fraction within step
        let frac_x = step_x + step_w * frac;
        ui.c.fill_rect(Rect::new(frac_x - 1.0, bar_r.y, 2.0, bar_r.h), TEXT);

        // Step number
        let val_h = ui.c.line_height(VALUE_FONT);
        ui.c.text_center(VALUE_FONT, Rect::new(PLAYHEAD_WELL.x, bar_r.bottom() + 4.0, PLAYHEAD_WELL.w, val_h), TEXT, &format!("Step {} ({:.0}%)", step + 1, frac * 100.0));
    } else {
        let val_h = ui.c.line_height(VALUE_FONT);
        ui.c.text_center(VALUE_FONT, Rect::new(PLAYHEAD_WELL.x, PLAYHEAD_WELL.cy() - val_h / 2.0, PLAYHEAD_WELL.w, val_h), DIM, "STOPPED");
    }
}

/// The wordmark.
fn logo(ui: &mut Ui, spec: &Spec) -> Rect {
    let mark = &spec.mark;
    let ws = lemon::spaced_width(ui.c, Font::condensed(10, 0).bold(), "LEMON", 2.5);
    let wb = lemon::spaced_width(ui.c, Font::condensed(22, 0).bold(), spec.word, 2.0);
    let total = 14.0 + ws + 8.0 + wb;
    let left = (mark.x - total * mark.anchor).round();
    let right = left + total;
    let bx = (right - wb).round();
    let sx = (bx - 8.0 - ws).round();
    let lh_b = ui.c.line_height(Font::condensed(22, 0).bold());
    let lh_s = ui.c.line_height(Font::condensed(10, 0).bold());

    lemon::spaced(ui.c, Font::condensed(22, 0).bold(), bx, (mark.y - lh_b / 2.0).round(), plug::WORDMARK, spec.word, 2.0);
    lemon::spaced(ui.c, Font::condensed(10, 0).bold(), sx, (mark.y - lh_s / 2.0).round() + 1.0, brand::MAIN, "LEMON", 2.5);
    lemon::lemon_mark(ui.c, left + 5.0, mark.y, 4.0, brand::MAIN);
    let r = Rect::span(left - 2.0, right, mark.y - 12.0, mark.y + 12.0);
    ui.hit(r, Target::Logo);
    r
}

/// A setting's hint name.
pub fn name(spec: &Spec, id: &str) -> String {
    if id == "mix" { return "Dry / Wet".into(); }
    if id.starts_with("cell-") {
        let parts: Vec<&str> = id.split('-').collect();
        if parts.len() == 3 {
            let step: usize = parts[1].parse().unwrap_or(0);
            let row: usize = parts[2].parse().unwrap_or(0);
            return format!("{} Step {}", ROW_NAME_SHORT[row], step + 1);
        }
    }
    if id.starts_with("preset-") {
        let i: usize = id.split('-').nth(1).unwrap_or("0").parse().unwrap_or(0);
        return format!("Preset {}", i + 1);
    }
    id.to_string()
}

/// The hint line for a target.
pub fn hint(spec: &Spec, t: &Target, m: &dyn Model) -> String {
    match t {
        Target::Logo => spec.name.into(),
        t => format!("{}: {}", name(spec, &t.id()), m.text(&t.id())),
    }
}

/// `s` as it fits in `max_w` px of `f`: when it is wider, cut after a whole character and ended with "…".
pub fn fitted(c: &mut Canvas, f: Font, s: &str, max_w: f32) -> String {
    if s.is_empty() || c.text_width(f, s) <= max_w {
        return s.to_string();
    }
    let ends: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
    let cut = |n: usize| format!("{}…", s[..ends[n]].trim_end());
    let (mut lo, mut hi) = (0, ends.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if c.text_width(f, &cut(mid)) <= max_w { lo = mid } else { hi = mid - 1 }
    }
    cut(lo)
}

/// The editor specification (cards, controls, display, etc.).
#[derive(Clone)]
pub struct Spec {
    pub name: &'static str,
    pub word: &'static str,
    pub about: &'static str,
    pub size: (u32, u32),
    pub mark: Mark,
    pub hint: Option<Rect>,
}

#[derive(Clone, Copy)]
pub struct Mark {
    pub x: f32,
    pub y: f32,
    pub anchor: f32,
    pub stacked: bool,
}

impl Default for Spec {
    fn default() -> Self {
        Spec {
            name: "Nobu Looper",
            word: "NOBU LOOPER",
            about: "Lemon Studio's pattern-controlled multi-effect sequencer",
            size: (W, H),
            mark: Mark { x: 290.0, y: 270.0, anchor: 0.5, stacked: true },
            hint: Some(HINT_WELL),
        }
    }
}