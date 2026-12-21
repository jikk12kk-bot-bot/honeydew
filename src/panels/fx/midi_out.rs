//! MIDI Out (`honeydew_audio::midi_out`), UIHeight 5 U: Honeydew's own instrument panel (0.0.38). The MIDI channel
//! the notes go out on, and whether the song's clock goes out too.

use honeydew_audio::midi_out::{CHANNEL, CLOCK};

use crate::panels::build::*;

pub(in crate::panels) fn panel() -> Panel {
    Panel::new(hstack([
        spinner(1, "MIDI Channel").p(CHANNEL).w(Size::U(4.0)),
        toggle_right(2, "Send Clock").p(CLOCK),
    ]))
}
