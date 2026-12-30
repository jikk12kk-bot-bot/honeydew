//! FX Chain ([`honeydew_audio::fx_chain`]), shown to the user as the Patcher, Honeydew's own container (0.0.38): its params, in the engine's order. Both
//! counts are nameless, so no control or automation: 0.0.38's `Effects` only an older save's upgrade reads
//! (`flm::read`), and what the chain holds the rack keeps up to date as effects go in and out (`song::fx_chains`).

use honeydew_audio::fx_chain::{self as f, DEFAULTS, EFFECTS, HOLDS, PARAMS};

use super::{ModuleSpec, ParamSpec as P};

static PARAM_SPECS: [P; PARAMS] = {
    let mut p = [P::ENABLE; PARAMS];
    p[EFFECTS] = P::plain("", DEFAULTS[EFFECTS]);
    p[HOLDS] = P::plain("", DEFAULTS[HOLDS]);
    p
};

/// The module. Not in [`super::modules`]: that is the song format's effects.
pub static MODULE: ModuleSpec = ModuleSpec::effect(
    f::FX_CHAIN,
    // Shown as Patcher; the unique name stays, as the saved songs know it.
    "Patcher",
    "FX Chain",
    false,
    &PARAM_SPECS,
    &[],
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_chain_holds_nothing_and_its_counts_have_no_control() {
        assert_eq!(f::holds(MODULE.params[HOLDS].default), 0);
        assert!(MODULE.params[EFFECTS].name.is_empty() && MODULE.params[HOLDS].name.is_empty());
    }
}
