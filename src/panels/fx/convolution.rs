//! Convolution Reverb (`honeydew_audio::convolution`), UIHeight 9 U: Honeydew's own panel (0.0.38). The Space
//! spinner and the Decay, Pre-delay and Mix knobs over the Low Cut, High Cut and Width knobs.

use honeydew_audio::convolution::{DECAY, HIGH_CUT, LOW_CUT, MIX, PRE_DELAY, SPACE, WIDTH};

use crate::panels::build::*;

pub(in crate::panels) fn panel() -> Panel {
    Panel::new(vstack([
        hstack([
            spinner(1, "Space").p(SPACE).w(Size::U(4.0)),
            knob(2, "Decay").p(DECAY),
            knob(3, "Pre-delay").p(PRE_DELAY),
            knob(4, "Mix").p(MIX),
        ]),
        hstack([
            knob(5, "Low Cut").p(LOW_CUT),
            knob(6, "High Cut").p(HIGH_CUT),
            knob(7, "Width").p(WIDTH),
        ]),
    ]))
}
