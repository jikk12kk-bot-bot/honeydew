//! Humanizer (ID 49, the file's Randomizer), UIHeight 6 U. Four tabs in the card's size (0.0.25):
//! - RANDOM: Pitch, Velocity, Pan, Gate, Time, Shift and Length, drawn per note;
//! - MODULATORS: Velocity, Pitch and Pan each lengthen or shorten the note, −100 … +100 %;
//! - BASE: Velocity ±50 %, Length ×0.25 … ×4, Timing ±0.25 beat and Pan L100 … R100, on every note;
//! - SEED: the seed (0 … 99999), `New seed` (a random one) and `Vary each loop`.
//!
//! The params past the file's seven are `honeydew_audio::note_effects::humanizer`'s.

use honeydew_audio::note_effects::humanizer::{NEW_SEED, SEED};

use crate::panels::build::*;

/// The tab strip.
const TABS: u32 = 1;
/// The `New seed` button.
const NEW: u32 = 17;

pub fn panel() -> Option<Panel> {
    Some(
        Panel::new(vstack([
            tabs(TABS, TAB_NAMES).h(Size::U(1.25)),
            hstack([
                knob(2, "Pitch").p(1),
                knob(3, "Velocity").p(2),
                knob(4, "Pan").p(3),
                knob(5, "Gate").p(4),
                knob(6, "Time").p(5),
                knob(7, "Shift").p(6),
                knob(8, "Length").p(7),
            ])
            .show(Show::Tab(0)),
            hstack([
                knob(9, "Velocity > Length").p(8),
                knob(10, "Pitch > Length").p(9),
                knob(11, "Pan > Length").p(10),
            ])
            .show(Show::Tab(1)),
            hstack([
                knob(12, "Velocity").p(11),
                knob(13, "Length").p(12),
                knob(14, "Timing").p(13),
                knob(15, "Pan").p(14),
            ])
            .show(Show::Tab(2)),
            hstack([
                knob(16, "Seed").p(SEED),
                button(NEW, "New seed", false)
                    .p(NEW_SEED)
                    .momentary()
                    .h(Size::U(1.25)),
                toggle(18, "Vary each loop").p(16).value_text(),
            ])
            .show(Show::Tab(3)),
        ]))
        .hook(new_seed),
    )
}

/// The pages' tabs.
const TAB_NAMES: &str = "RANDOM · MODULATORS · BASE · SEED";

/// `New seed` pressed: one random seed per press. The button stays down while held and comes up on release (it is
/// momentary), so a hold draws once: before 0.0.36 the hook put it back up at once, the held button went down again
/// the next frame, and a hold drew a new seed every frame.
fn new_seed(module: &mut ModuleInstance, _: &mut PanelState, edited: &[u32]) -> Vec<usize> {
    let pressed = module.params.get(NEW_SEED).is_some_and(|&v| v >= 0.5);
    if !edited.contains(&NEW) || !pressed {
        return Vec::new();
    }
    crate::ui::modules_browser::new_seed(&mut module.params);
    vec![SEED]
}

#[cfg(test)]
const TAB_ROW: Row = row(TABS, Widget::Tabs, TAB_NAMES, [0.0, 0.0, 21.0, 1.25]).h(Size::U(1.25));

#[cfg(test)]
pub const REFERENCE: Reference = Reference {
    size: [21.0, 3.99],
    settings: &[],
    cases: &[
        Case {
            name: "RANDOM",
            rows: &[
                TAB_ROW,
                row(2, Widget::Knob, "Pitch", [0.0, 1.25, 3.0, 2.74]).p(1),
                row(3, Widget::Knob, "Velocity", [3.0, 1.25, 3.0, 2.74]).p(2),
                row(4, Widget::Knob, "Pan", [6.0, 1.25, 3.0, 2.74]).p(3),
                row(5, Widget::Knob, "Gate", [9.0, 1.25, 3.0, 2.74]).p(4),
                row(6, Widget::Knob, "Time", [12.0, 1.25, 3.0, 2.74]).p(5),
                row(7, Widget::Knob, "Shift", [15.0, 1.25, 3.0, 2.74]).p(6),
                row(8, Widget::Knob, "Length", [18.0, 1.25, 3.0, 2.74]).p(7),
            ],
            ..Case::DEFAULT
        },
        Case {
            name: "MODULATORS",
            tab: 1,
            rows: &[
                TAB_ROW,
                row(9, Widget::Knob, "Velocity > Length", [0.0, 1.25, 7.0, 2.74]).p(8),
                row(10, Widget::Knob, "Pitch > Length", [7.0, 1.25, 7.0, 2.74]).p(9),
                row(11, Widget::Knob, "Pan > Length", [14.0, 1.25, 7.0, 2.74]).p(10),
            ],
            ..Case::DEFAULT
        },
        Case {
            name: "BASE",
            tab: 2,
            rows: &[
                TAB_ROW,
                row(12, Widget::Knob, "Velocity", [0.0, 1.25, 5.25, 2.74]).p(11),
                row(13, Widget::Knob, "Length", [5.25, 1.25, 5.25, 2.74]).p(12),
                row(14, Widget::Knob, "Timing", [10.5, 1.25, 5.25, 2.74]).p(13),
                row(15, Widget::Knob, "Pan", [15.75, 1.25, 5.25, 2.74]).p(14),
            ],
            ..Case::DEFAULT
        },
        Case {
            name: "SEED",
            tab: 3,
            rows: &[
                TAB_ROW,
                row(16, Widget::Knob, "Seed", [0.0, 1.25, 7.0, 2.74]).p(15),
                row(
                    17,
                    Widget::Button { round: false },
                    "New seed",
                    [7.0, 1.99, 7.0, 1.25],
                )
                .p(17)
                .momentary()
                .h(Size::U(1.25)),
                row(
                    18,
                    Widget::Toggle,
                    "Vary each loop",
                    [14.0, 1.25, 7.0, 2.74],
                )
                .p(16)
                .value_text(),
            ],
            ..Case::DEFAULT
        },
    ],
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::{PanelState, panel_for};

    #[test]
    fn a_held_new_seed_draws_once() {
        let mut module = ModuleInstance::new(49, 2);
        let mut state = PanelState::new(panel_for(49).unwrap());
        // A value no draw gives, to see whether one happened.
        const MARK: f32 = -1.0;
        module.params[SEED] = MARK;
        // The press: the button goes down, a seed is drawn and the button stays down.
        module.params[NEW_SEED] = 1.0;
        assert_eq!(new_seed(&mut module, &mut state, &[NEW]), vec![SEED]);
        assert_ne!(module.params[SEED], MARK);
        assert_eq!(module.params[NEW_SEED], 1.0);
        // Held: no edit, no draw, frame after frame.
        module.params[SEED] = MARK;
        for _ in 0..30 {
            assert!(new_seed(&mut module, &mut state, &[]).is_empty());
        }
        // The release: the button comes up, no draw.
        module.params[NEW_SEED] = 0.0;
        assert!(new_seed(&mut module, &mut state, &[NEW]).is_empty());
        assert_eq!(module.params[SEED], MARK);
    }
}
