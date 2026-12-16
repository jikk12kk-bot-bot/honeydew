//! Spectral Ducker ([`honeydew_audio::spectral_ducker`]), Honeydew's own effect: its params and value texts, in the
//! engine's order and laws.

use honeydew_audio::spectral_ducker::{
    self as d, AMOUNT, ATTACK, DEFAULTS, HIGH, LOW, OLD_ATTACK, PARAMS, RELEASE,
    RESOLUTION,
};

use super::{At, Display, ModuleSpec, ParamSpec as P};

const FREQ: Display = Display::Freq {
    min: 20.0,
    max: 20_000.0,
    hz_decimals: 0,
    khz_decimals: 1,
};

/// Attack (0.0.31): −20 to 100 ms (`honeydew_audio::spectral_ducker::attack_ms`).
const ATTACK_TEXT: Display = Display::Custom(honeydew_audio::spectral_ducker::attack_text);

/// Attack before 0.0.31, which only an older save's upgrade reads (`flm::read`): no name, so no control or automation.
const OLD_ATTACK_TEXT: Display = Display::Special {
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
    p[OLD_ATTACK] = P::cont("", DEFAULTS[OLD_ATTACK], OLD_ATTACK_TEXT);
    p[ATTACK] = P::cont("Attack", DEFAULTS[ATTACK], ATTACK_TEXT);
    p[RELEASE] = P::cont(
        "Release",
        DEFAULTS[RELEASE],
        Display::exp(10.0, 1000.0, 0, " ms"),
    );
    p[LOW] = P::cont("Low", DEFAULTS[LOW], FREQ);
    p[HIGH] = P::cont("High", DEFAULTS[HIGH], FREQ);
    // 0.0.37: `Default` follows Settings `Spectral resolution`.
    p[RESOLUTION] = P::menu(
        "Resolution",
        DEFAULTS[RESOLUTION],
        &honeydew_audio::spectral::RESOLUTION_ITEMS,
    );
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
