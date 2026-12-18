//! Frequency Shifter (`honeydew_audio::freq_shifter`), UIHeight 6 U: Honeydew's own panel (0.0.38). The Shift,
//! Feedback, Stereo and Mix knobs.

use honeydew_audio::freq_shifter::{FEEDBACK, MIX, SHIFT, STEREO};

use crate::panels::build::*;

pub(in crate::panels) fn panel() -> Panel {
    Panel::new(hstack([
        knob(1, "Shift").p(SHIFT),
        knob(2, "Feedback").p(FEEDBACK),
        knob(3, "Stereo").p(STEREO),
        knob(4, "Mix").p(MIX),
    ]))
}
