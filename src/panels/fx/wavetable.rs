//! Wavetable (`honeydew_audio::wavetable`), UIHeight 14 U: Honeydew's own instrument panel (0.0.38). Six pages: each
//! oscillator (its table and position over its tuning and unison), the filter, the two envelopes, the LFO and the
//! voice settings.
//! Ids: page · 10000 + row · 100 + the control's place in its row.

use honeydew_audio::wavetable::{
    A_DETUNE, A_FINE, A_LEVEL, A_OCT, A_POS, A_SEMI, A_TABLE, A_UNISON, AMP_ENV, BEND, CUTOFF,
    ENV_POS, FILTER, FILTER_ENV, GLIDE, KEY_TRACK, LEVEL, LFO_BEAT, LFO_CUTOFF, LFO_PITCH, LFO_POS,
    LFO_RATE, LFO_SHAPE, LFO_SYNC, MOD_ENV, MODE, NOISE, OSC_B, RESONANCE, SPREAD, SUB, VELOCITY,
};

use crate::panels::build::*;

/// LFO Sync on: the Beat spinner takes the Rate knob's place.
const SYNCED: Show = Show::Item(LFO_SYNC, 1);

/// Oscillator page `page` (0 for A, 1 for B), its params from `A_TABLE + b`.
fn osc(page: usize, b: usize) -> Part {
    let id = |row: u32, n: u32| 10_000 * (page as u32 + 1) + 100 * row + n;
    vstack([
        hstack([
            spinner(id(1, 1), "Table").p(A_TABLE + b).w(Size::U(4.0)),
            knob(id(1, 2), "Position").p(A_POS + b),
            knob(id(1, 3), "Level").p(A_LEVEL + b),
        ])
        .h(Size::U(4.0)),
        vstack([
            hstack([
                knob(id(2, 1), "Octave").p(A_OCT + b),
                knob(id(2, 2), "Semi").p(A_SEMI + b),
                knob(id(2, 3), "Fine").p(A_FINE + b),
            ])
            .h(Size::U(3.0)),
            hstack([
                knob(id(2, 4), "Unison").p(A_UNISON + b),
                knob(id(2, 5), "Detune").p(A_DETUNE + b),
            ])
            .h(Size::U(3.0)),
        ]),
    ])
    .show(Show::Tab(page))
}

/// An envelope's four sliders from `first`, labelled `names`, ids from `id`.
fn env(id: u32, first: usize, names: [&'static str; 4]) -> [Part; 4] {
    [
        v_slider(id + 1, names[0]).p(first),
        v_slider(id + 2, names[1]).p(first + 1),
        v_slider(id + 3, names[2]).p(first + 2),
        v_slider(id + 4, names[3]).p(first + 3),
    ]
}

pub(in crate::panels) fn panel() -> Panel {
    let [a1, a2, a3, a4] = env(40_100, AMP_ENV, ["Attack", "Decay", "Sustain", "Release"]);
    let [m1, m2, m3, m4] = env(
        40_200,
        MOD_ENV,
        ["Mod Atk", "Mod Dec", "Mod Sus", "Mod Rel"],
    );
    Panel::new(vstack([
        tabs(1, "OSC A · OSC B · FILTER · ENV · LFO · VOICE").h(Size::U(1.25)),
        osc(0, 0),
        osc(1, OSC_B),
        vstack([
            hstack([
                spinner(30_101, "Filter").p(FILTER).w(Size::U(4.0)),
                knob(30_102, "Cutoff").p(CUTOFF),
                knob(30_103, "Resonance").p(RESONANCE),
            ]),
            hstack([
                knob(30_201, "Key Track").p(KEY_TRACK),
                knob(30_202, "Env Amount").p(FILTER_ENV),
            ]),
        ])
        .show(Show::Tab(2)),
        vstack([
            text(40_001, "Amplitude envelope").h(Size::U(0.75)).ml(0.35),
            hstack([a1, a2, a3, a4])
                .h(Size::Flex(1.0))
                .margins(0.0, 0.25, 0.0, 0.25),
            text(40_002, "Modulation envelope")
                .h(Size::U(0.75))
                .ml(0.35),
            hstack([m1, m2, m3, m4, knob(40_300, "Env > Pos").p(ENV_POS)])
                .h(Size::Flex(1.0))
                .margins(0.0, 0.25, 0.0, 0.25),
        ])
        .show(Show::Tab(3)),
        vstack([
            hstack([
                spinner(50_101, "Shape").p(LFO_SHAPE).w(Size::U(4.0)),
                toggle_right(50_102, "Sync").p(LFO_SYNC),
                knob(50_103, "Rate").p(LFO_RATE).show(Show::Not(&SYNCED)),
                spinner(50_104, "Beat").p(LFO_BEAT).show(SYNCED),
            ]),
            hstack([
                knob(50_201, "> Position").p(LFO_POS),
                knob(50_202, "> Cutoff").p(LFO_CUTOFF),
                knob(50_203, "> Pitch").p(LFO_PITCH),
            ]),
        ])
        .show(Show::Tab(4)),
        vstack([
            hstack([
                spinner(60_101, "Mode").p(MODE).w(Size::U(4.0)),
                knob(60_102, "Glide").p(GLIDE),
                knob(60_103, "Bend Range").p(BEND),
                knob(60_104, "Velocity").p(VELOCITY),
            ]),
            hstack([
                knob(60_201, "Spread").p(SPREAD),
                knob(60_202, "Sub").p(SUB),
                knob(60_203, "Noise").p(NOISE),
                knob(60_204, "Level").p(LEVEL),
            ]),
        ])
        .show(Show::Tab(5)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::{PanelState, place};
    use eframe::egui::{Rect, pos2, vec2};

    #[test]
    fn envelope_page_uses_even_sized_rows_and_aligned_controls() {
        let panel = panel();
        let module = ModuleInstance::new(honeydew_audio::wavetable::WAVETABLE, 1);
        let state = PanelState {
            tab: 3,
            ..PanelState::default()
        };
        let placed = place(
            &panel,
            &module,
            &state,
            Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 799.0)),
            100.0,
        );
        let rect = |id| {
            placed
                .iter()
                .find(|(leaf, _)| leaf.id == id)
                .map(|(_, rect)| *rect)
                .unwrap_or_else(|| panic!("missing Wavetable control {id}"))
        };
        assert_eq!(rect(40_001).height(), 75.0);
        assert_eq!(rect(40_002).height(), 75.0);
        // The two rows share the page's height left over under the labels, so the envelope fills the tab rather
        // than leaving it empty below (at least the 3 U rows' height each).
        assert!(rect(40_101).height() >= 300.0);
        assert!(
            rect(40_201).bottom() <= 799.0,
            "the modulation row stays on the page"
        );
        for id in 40_101..=40_104 {
            assert_eq!(
                rect(id).height(),
                rect(40_101).height(),
                "amplitude control {id}"
            );
            assert_eq!(rect(id).top(), rect(40_101).top(), "amplitude control {id}");
        }
        for id in 40_201..=40_204 {
            assert_eq!(
                rect(id).height(),
                rect(40_201).height(),
                "modulation control {id}"
            );
            assert_eq!(
                rect(id).top(),
                rect(40_201).top(),
                "modulation control {id}"
            );
        }
        assert!(rect(40_300).height() >= 250.0);
    }
}
