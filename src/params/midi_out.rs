//! MIDI Out ([`honeydew_audio::midi_out`]), Honeydew's own instrument (0.0.38): its params, in the engine's order.

use honeydew_audio::midi_out::{self as m, CHANNEL, CHANNELS, CLOCK, DEFAULTS, PARAMS};

use super::{ModuleSpec, ParamSpec as P};

const CHANNEL_NAMES: &[&str] = &CHANNELS;

static PARAM_SPECS: [P; PARAMS] = {
    let mut p = [P::ENABLE; PARAMS];
    p[CHANNEL] = P::menu("MIDI Channel", DEFAULTS[CHANNEL], CHANNEL_NAMES);
    p[CLOCK] = P::toggle("Send Clock", DEFAULTS[CLOCK]);
    p
};

/// The module. Not in [`super::instruments`]: that is the song format's instruments.
pub static MODULE: ModuleSpec =
    ModuleSpec::instrument(m::MIDI_OUT, "MIDI Out", "MIDI Out", &PARAM_SPECS, &[]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_channel_menu_reads_1_to_16_as_the_engine_sends() {
        let spec = &MODULE.params[CHANNEL];
        assert_eq!(spec.display_text(0.0), "1");
        assert_eq!(spec.display_text(1.0), "16");
        assert_eq!(spec.display_text(5.0 / 15.0), "6");
        assert_eq!(MODULE.params.len(), PARAMS);
    }
}
