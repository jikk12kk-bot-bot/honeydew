//! Frequency Shifter ([`honeydew_audio::freq_shifter`]), Honeydew's own effect (0.0.38): its params and value texts,
//! in the engine's order and laws.

use honeydew_audio::freq_shifter::{
    self as f, DEFAULTS, FEEDBACK, MIX, PARAMS, SHIFT, STEREO, shift_text,
};

use super::{Display, ModuleSpec, ParamSpec as P};

static PARAM_SPECS: [P; PARAMS] = {
    let mut p = [P::ENABLE; PARAMS];
    p[SHIFT] = P::cont("Shift", DEFAULTS[SHIFT], Display::Custom(shift_text)).with_origin(0.5);
    p[MIX] = P::cont("Mix", DEFAULTS[MIX], Display::linear(0.0, 100.0, 0, " %"));
    p[FEEDBACK] = P::cont(
        "Feedback",
        DEFAULTS[FEEDBACK],
        Display::linear(0.0, 90.0, 0, " %"),
    );
    p[STEREO] = P::cont(
        "Stereo",
        DEFAULTS[STEREO],
        Display::linear(0.0, 180.0, 0, "°"),
    );
    p
};

/// The module. Not in [`super::modules`]: that is the song format's effects.
pub static MODULE: ModuleSpec = ModuleSpec::effect(
    f::FREQ_SHIFTER,
    "Frequency Shifter",
    "Frequency Shifter",
    false,
    &PARAM_SPECS,
    &[],
);
