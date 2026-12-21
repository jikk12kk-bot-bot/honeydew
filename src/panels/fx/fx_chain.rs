//! FX Chain (`honeydew_audio::fx_chain`), UIHeight 5 U: Honeydew's own panel (0.0.38). How many of the effects under it
//! the chain holds; the rack marks them. Enable bypasses them all, and the card's Mix, Post Gain and Wet Pan blend
//! the group with the dry sound.

use honeydew_audio::fx_chain::EFFECTS;

use crate::panels::build::*;

pub(in crate::panels) fn panel() -> Panel {
    Panel::new(hstack([
        spinner(1, "Effects").p(EFFECTS).w(Size::U(4.0)),
        text(2, "The effects under it, as one"),
    ]))
}
