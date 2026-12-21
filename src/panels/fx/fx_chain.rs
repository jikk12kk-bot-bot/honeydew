//! FX Chain (`honeydew_audio::fx_chain`), UIHeight 5 U: Honeydew's own panel (0.0.38). What the chain holds: the
//! effects under it the rack marks, which go in by a drag onto it or its ≡ `Add effect` and out by a drag past its
//! edges (0.0.39, `song::fx_chains`). Enable bypasses them all, and the card's Mix, Post Gain and Wet Pan blend the group
//! with the dry sound.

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
