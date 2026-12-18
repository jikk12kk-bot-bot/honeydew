//! Convolution Reverb ([`honeydew_audio::convolution`]), Honeydew's own effect (0.0.38): its params and value texts,
//! in the engine's order and laws.

use honeydew_audio::convolution::{
    self as c, DECAY, DEFAULTS, HIGH_CUT, LOW_CUT, MIX, PARAMS, PRE_DELAY, SPACE, SPACES, WIDTH,
};

use super::{At, Display, ModuleSpec, ParamSpec as P};

const SPACE_NAMES: &[&str] = &{
    let mut names = [""; SPACES.len()];
    let mut i = 0;
    while i < names.len() {
        names[i] = SPACES[i].name;
        i += 1;
    }
    names
};

const LOW_CUT_TEXT: Display = Display::Special {
    inner: &Display::exp(20.0, 1000.0, 0, " Hz"),
    at: At::Min,
    text: "Off",
};

const HIGH_CUT_TEXT: Display = Display::Special {
    inner: &Display::Freq {
        min: 1000.0,
        max: 20_000.0,
        hz_decimals: 0,
        khz_decimals: 1,
    },
    at: At::Max,
    text: "Off",
};

static PARAM_SPECS: [P; PARAMS] = {
    let mut p = [P::ENABLE; PARAMS];
    p[SPACE] = P::menu("Space", DEFAULTS[SPACE], SPACE_NAMES);
    p[DECAY] = P::cont(
        "Decay",
        DEFAULTS[DECAY],
        Display::linear(10.0, 100.0, 0, " %"),
    );
    p[PRE_DELAY] = P::cont(
        "Pre-delay",
        DEFAULTS[PRE_DELAY],
        Display::linear(0.0, 200.0, 0, " ms"),
    );
    p[LOW_CUT] = P::cont("Low Cut", DEFAULTS[LOW_CUT], LOW_CUT_TEXT);
    p[HIGH_CUT] = P::cont("High Cut", DEFAULTS[HIGH_CUT], HIGH_CUT_TEXT);
    p[WIDTH] = P::cont(
        "Width",
        DEFAULTS[WIDTH],
        Display::linear(0.0, 100.0, 0, " %"),
    );
    p[MIX] = P::cont("Mix", DEFAULTS[MIX], Display::linear(0.0, 100.0, 0, " %"));
    p
};

/// The module. Not in [`super::modules`]: that is the song format's effects.
pub static MODULE: ModuleSpec = ModuleSpec::effect(
    c::CONVOLUTION,
    "Convolution Reverb",
    "Convolution Reverb",
    false,
    &PARAM_SPECS,
    &[],
);
