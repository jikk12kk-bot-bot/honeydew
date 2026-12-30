//! FX Chain (`honeydew_audio::fx_chain`), shown as the Patcher, Honeydew's own panel (0.0.38). The rack draws the 15 U Patcher node canvas
//! instead of this fallback body. Enable bypasses the routed effects, and the card's Mix, Post Gain and Wet Pan blend
//! the group with the dry sound.

use honeydew_audio::fx_chain::{HOLDS, holds};

use crate::panels::build::*;

/// What a new chain says.
const EMPTY: &str = "Empty. Drag effects onto it, or menu > Add effect";

/// `Holds 2 effects`, and how effects go in.
fn held(params: &[f32]) -> String {
    match holds(params.get(HOLDS).copied().unwrap_or(0.0)) {
        0 => EMPTY.into(),
        1 => "Holds 1 effect. Drag more onto it, or menu > Add effect".into(),
        n => format!("Holds {n} effects. Drag more onto it, or menu > Add effect"),
    }
}

pub(in crate::panels) fn panel() -> Panel {
    Panel::new(hstack([text(1, EMPTY).label_fn(held)]))
}
