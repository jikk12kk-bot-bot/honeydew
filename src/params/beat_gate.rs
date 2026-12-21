//! Beat Gate ([`honeydew_audio::beat_gate`]), Honeydew's own effect (0.0.38): its params and value texts, in the
//! engine's order and laws.

use honeydew_audio::beat_gate::{
    self as b, DEFAULTS, LENGTH, LENGTHS, MIX, MOVES, PARAMS, PATTERN, PRESETS, SMOOTH, STEPS,
    TIME, VOLUME,
};

use super::{Display, ModuleSpec, ParamSpec as P};

const LENGTH_NAMES: &[&str] = &{
    let mut names = [""; LENGTHS.len()];
    let mut i = 0;
    while i < names.len() {
        names[i] = LENGTHS[i].1;
        i += 1;
    }
    names
};

/// The time moves' names, in param order.
const MOVE_NAMES: &[&str] = &{
    let mut names = [""; MOVES.len()];
    let mut i = 0;
    while i < names.len() {
        names[i] = MOVES[i].1;
        i += 1;
    }
    names
};

/// Pattern's items: the drawn steps, then the presets.
const PATTERN_NAMES: &[&str] = &{
    let mut names = ["Drawn"; PRESETS.len() + 1];
    let mut i = 0;
    while i < PRESETS.len() {
        names[i + 1] = PRESETS[i].name;
        i += 1;
    }
    names
};

const VOLUME_NAMES: [&str; STEPS] = [
    "Step 1 Volume",
    "Step 2 Volume",
    "Step 3 Volume",
    "Step 4 Volume",
    "Step 5 Volume",
    "Step 6 Volume",
    "Step 7 Volume",
    "Step 8 Volume",
    "Step 9 Volume",
    "Step 10 Volume",
    "Step 11 Volume",
    "Step 12 Volume",
    "Step 13 Volume",
    "Step 14 Volume",
    "Step 15 Volume",
    "Step 16 Volume",
];

const MOVE_PARAM_NAMES: [&str; STEPS] = [
    "Step 1 Move",
    "Step 2 Move",
    "Step 3 Move",
    "Step 4 Move",
    "Step 5 Move",
    "Step 6 Move",
    "Step 7 Move",
    "Step 8 Move",
    "Step 9 Move",
    "Step 10 Move",
    "Step 11 Move",
    "Step 12 Move",
    "Step 13 Move",
    "Step 14 Move",
    "Step 15 Move",
    "Step 16 Move",
];

static PARAM_SPECS: [P; PARAMS] = {
    let mut p = [P::ENABLE; PARAMS];
    p[LENGTH] = P::menu("Length", DEFAULTS[LENGTH], LENGTH_NAMES);
    p[SMOOTH] = P::cont(
        "Smooth",
        DEFAULTS[SMOOTH],
        Display::linear(0.0, 20.0, 1, " ms"),
    );
    p[MIX] = P::cont("Mix", DEFAULTS[MIX], Display::linear(0.0, 100.0, 0, " %"));
    let mut k = 0;
    while k < STEPS {
        p[VOLUME + k] = P::cont(
            VOLUME_NAMES[k],
            DEFAULTS[VOLUME + k],
            Display::linear(0.0, 100.0, 0, " %"),
        );
        p[TIME + k] = P::menu(MOVE_PARAM_NAMES[k], DEFAULTS[TIME + k], MOVE_NAMES);
        k += 1;
    }
    p[PATTERN] = P::menu("Pattern", DEFAULTS[PATTERN], PATTERN_NAMES);
    p
};

/// The module. Not in [`super::modules`]: that is the song format's effects.
pub static MODULE: ModuleSpec = ModuleSpec::effect(
    b::BEAT_GATE,
    "Beat Gate",
    "Beat Gate",
    false,
    &PARAM_SPECS,
    &[],
);
