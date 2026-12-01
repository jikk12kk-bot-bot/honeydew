//! The Tape Delay panel (ID 18), UIHeight 5.5 U. Honeydew's `Sync` (p5) swaps `Time` for `Steps` (p6).

use crate::panels::build::*;

/// `Sync` on: Time in steps of a 1/16 note.
const SYNC: Show = Show::Item(5, 1);
const FREE: Show = Show::Item(5, 0);
/// The `Sync` toggle's flex share beside the four knobs' one each: 1.2 U of the card's 14.
const TOGGLE_W: Size = Size::Flex(0.375);

pub fn panel() -> Option<Panel> {
    Some(Panel::new(hstack([
        knob(1, "Time").p(1).show(FREE),
        knob(6, "Steps").p(6).show(SYNC),
        knob(2, "Fdbk").p(2),
        knob(3, "Async.").p(3),
        knob(4, "Mix").p(4),
        toggle(5, "Sync").p(5).w(TOGGLE_W),
    ])))
}

/// The rows both cases show: the three knobs after the first and `Sync`.
#[cfg(test)]
const FIXED: [Row; 4] = [
    row(2, Widget::Knob, "Fdbk", [3.2, 0.0, 3.2, 3.49]).p(2),
    row(3, Widget::Knob, "Async.", [6.4, 0.0, 3.2, 3.49]).p(3),
    row(4, Widget::Knob, "Mix", [9.6, 0.0, 3.2, 3.49]).p(4),
    row(5, Widget::Toggle, "Sync", [12.8, 0.0, 1.2, 3.49])
        .p(5)
        .w(TOGGLE_W),
];

#[cfg(test)]
pub const REFERENCE: Reference = Reference {
    size: [14.0, 3.49],
    settings: &[],
    cases: &[
        Case {
            name: "Sync off",
            rows: &[
                row(1, Widget::Knob, "Time", [0.0, 0.0, 3.2, 3.49]).p(1),
                FIXED[0],
                FIXED[1],
                FIXED[2],
                FIXED[3],
            ],
            ..Case::DEFAULT
        },
        Case {
            name: "Sync on",
            params: &[(5, 1.0)],
            rows: &[
                row(6, Widget::Knob, "Steps", [0.0, 0.0, 3.2, 3.49]).p(6),
                FIXED[0],
                FIXED[1],
                FIXED[2],
                FIXED[3],
            ],
            ..Case::DEFAULT
        },
    ],
};
