//! Convolution Reverb (`honeydew_audio::convolution`), UIHeight 9 U: Honeydew's own panel (0.0.38). The Space
//! spinner and the Decay, Pre-delay and Mix knobs over the Low Cut, High Cut and Width knobs and the response's
//! buttons:
//! - `LOAD IR` asks for the module's sample picker: the audio file picked is the response, in place of the Space
//!   (the module's `CSTM` `PATH`, `honeydew_audio::convolution::Impulse`). Once one is, the button shows its name
//!   (a press picks another) and `SPACE` shows by it, which drops the file for the Space again.

use std::path::Path;

use honeydew_audio::convolution::{DECAY, HIGH_CUT, LOW_CUT, MIX, PRE_DELAY, SPACE, WIDTH};

use crate::flm::chunk::ContentPath;
use crate::panels::build::*;

/// `LOAD IR`, which shows the file's name once one is loaded.
pub const LOAD: u32 = 8;
/// `SPACE`: the Space again, the file dropped.
pub const CLEAR: u32 = 9;

/// The card wiring: `sample_loaded` while `module` names a response file, and the file's name on [`LOAD`].
pub fn wire(module: &ModuleInstance, state: &mut PanelState) {
    let name = crate::audio_engine::samples::impulse_path(module).and_then(|path| {
        let (ContentPath::Shorthand { relative: text, .. } | ContentPath::Plain(text)) = path;
        Some(Path::new(&text).file_stem()?.to_string_lossy().into_owned())
    });
    state
        .flags
        .insert(flag::SAMPLE_LOADED, usize::from(name.is_some()));
    match name {
        Some(name) => drop(state.texts.insert(LOAD, name)),
        None => drop(state.texts.remove(&LOAD)),
    }
}

/// Whether the user's edits this pass (`edited`, the controls without a param edited) pressed [`LOAD`]: the wiring
/// then opens the module's sample picker.
pub fn asks_for_file(state: &PanelState, edited: &[u32]) -> bool {
    pressed(state, edited, LOAD)
}

/// Whether they pressed [`CLEAR`]: the wiring then drops the file.
pub fn clears_file(state: &PanelState, edited: &[u32]) -> bool {
    pressed(state, edited, CLEAR)
}

fn pressed(state: &PanelState, edited: &[u32], n: u32) -> bool {
    edited.contains(&n) && state.settings.get(&n).is_some_and(|&v| v >= 0.5)
}

/// Drops `module`'s response file, so it plays its Space again. Whether it had one.
pub fn clear_file(module: &mut ModuleInstance) -> bool {
    let had = crate::audio_engine::samples::impulse_path(module).is_some();
    if had {
        module.file.custom_data = None;
    }
    had
}

/// `SPACE` shows while a file is loaded.
const LOADED: Show = Show::Flag(flag::SAMPLE_LOADED, 1);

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
            text_toggle(LOAD, "LOAD IR").momentary().mt(0.5),
            text_toggle(CLEAR, "SPACE").momentary().mt(0.5).show(LOADED),
        ]),
    ]))
}
