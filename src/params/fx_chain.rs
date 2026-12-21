//! FX Chain ([`honeydew_audio::fx_chain`]), Honeydew's own container (0.0.38): its params, in the engine's order.

use honeydew_audio::fx_chain::{self as f, DEFAULTS, EFFECTS, NAMES, PARAMS};

use super::{ModuleSpec, ParamSpec as P};

const EFFECT_NAMES: &[&str] = &NAMES;

static PARAM_SPECS: [P; PARAMS] = {
    let mut p = [P::ENABLE; PARAMS];
    p[EFFECTS] = P::menu("Effects", DEFAULTS[EFFECTS], EFFECT_NAMES);
    p
};

/// The module. Not in [`super::modules`]: that is the song format's effects.
pub static MODULE: ModuleSpec = ModuleSpec::effect(
    f::FX_CHAIN,
    "FX Chain",
    "FX Chain",
    false,
    &PARAM_SPECS,
    &[],
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_effects_menu_reads_what_the_engine_runs() {
        let spec = &MODULE.params[EFFECTS];
        for k in 0..f::MOST {
            let v = k as f32 / (f::MOST - 1) as f32;
            assert_eq!(spec.display_text(v), NAMES[f::count(v) - 1]);
        }
        assert_eq!(spec.display_text(DEFAULTS[EFFECTS]), "2 effects");
    }
}
