//! Spectral Ducker ([`honeydew_audio::spectral_ducker`]), Honeydew's own effect: its params and value texts, in the
//! engine's order and laws.

use honeydew_audio::spectral_ducker::{
    self as d, AMOUNT, ATTACK, DEFAULTS, HIGH, LOW, PARAMS, RELEASE,
};

use super::{At, Display, ModuleSpec, ParamSpec as P};

const FREQ: Display = Display::Freq {
    min: 20.0,
    max: 20_000.0,
    hz_decimals: 0,
    khz_decimals: 1,
};

/// Attack: `100^v` ms, and "0 ms" (at once) at the knob's bottom (`honeydew_audio::spectral_ducker::attack_ms`).
const ATTACK_TEXT: Display = Display::Special {
    inner: &Display::exp(1.0, 100.0, 1, " ms"),
    at: At::Min,
    text: "0 ms",
};

static PARAM_SPECS: [P; PARAMS] = {
    let mut p = [P::ENABLE; PARAMS];
    p[AMOUNT] = P::cont(
        "Amount",
        DEFAULTS[AMOUNT],
        Display::linear(0.0, 60.0, 1, " dB"),
    );
    p[ATTACK] = P::cont("Attack", DEFAULTS[ATTACK], ATTACK_TEXT);
    p[RELEASE] = P::cont(
        "Release",
        DEFAULTS[RELEASE],
        Display::exp(10.0, 1000.0, 0, " ms"),
    );
    p[LOW] = P::cont("Low", DEFAULTS[LOW], FREQ);
    p[HIGH] = P::cont("High", DEFAULTS[HIGH], FREQ);
    p
};

/// The module. Not in [`super::modules`]: that is the song format's effects.
pub static MODULE: ModuleSpec = ModuleSpec::effect(
    d::SPECTRAL_DUCKER,
    "Spectral Ducker",
    "Spectral Ducker",
    false,
    &PARAM_SPECS,
    &[],
);
