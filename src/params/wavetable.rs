//! Wavetable ([`honeydew_audio::wavetable`]), Honeydew's own instrument (0.0.38): its params and value texts, in
//! the engine's order and laws.

use honeydew_audio::wavetable::{
    self as w, A_DETUNE, A_FINE, A_LEVEL, A_OCT, A_POS, A_SEMI, A_TABLE, A_UNISON, AMP_ENV, BEND,
    CUTOFF, DEFAULTS, ENV_POS, FILTER, FILTER_ENV, FILTERS, GLIDE, KEY_TRACK, LEVEL, LFO_BEAT,
    LFO_CUTOFF, LFO_PITCH, LFO_POS, LFO_RATE, LFO_SHAPE, LFO_SHAPES, LFO_SYNC, MOD_ENV, MODE,
    MODES, NOISE, OSC_B, PARAMS, RESONANCE, SPREAD, SUB, SYNC_RATES, TABLES, VELOCITY,
};

use super::{Display, Fmt, ModuleSpec, ParamSpec as P, Sign};

const TABLE_NAMES: &[&str] = &TABLES;
const FILTER_NAMES: &[&str] = &FILTERS;
const SHAPE_NAMES: &[&str] = &LFO_SHAPES;
const MODE_NAMES: &[&str] = &MODES;

const SYNC_NAMES: &[&str] = &{
    let mut names = [""; SYNC_RATES.len()];
    let mut i = 0;
    while i < names.len() {
        names[i] = SYNC_RATES[i].1;
        i += 1;
    }
    names
};

/// An envelope time: milliseconds below a second, else seconds.
fn seconds_text(v: f32) -> String {
    match w::env_seconds(v) {
        s if s < 1.0 => format!("{:.0} ms", s * 1000.0),
        s => format!("{s:.2} s"),
    }
}

const PERCENT: Display = Display::linear(0.0, 100.0, 0, " %");
const SQUARED_PERCENT: Display = Display::Power {
    min: 0.0,
    max: 100.0,
    exp: 2,
    fmt: Fmt::new(0, " %"),
};
const SIGNED_PERCENT: Display = Display::Linear {
    min: -100.0,
    max: 100.0,
    fmt: Fmt::new(0, " %").sign(Sign::Positive),
};

/// Oscillator A's eight params (`b` = 0), or B's (`b` = [`OSC_B`]), into `p`.
const fn osc(mut p: [P; PARAMS], b: usize, names: [&'static str; 8]) -> [P; PARAMS] {
    p[A_TABLE + b] = P::menu(names[0], DEFAULTS[A_TABLE + b], TABLE_NAMES);
    p[A_POS + b] = P::cont(names[1], DEFAULTS[A_POS + b], PERCENT);
    p[A_OCT + b] = P::cont(
        names[2],
        DEFAULTS[A_OCT + b],
        Display::Steps {
            min: -3,
            count: 7,
            fmt: Fmt::new(0, "").sign(Sign::Positive),
        },
    )
    .with_origin(0.5);
    p[A_SEMI + b] = P::cont(
        names[3],
        DEFAULTS[A_SEMI + b],
        Display::Steps {
            min: -12,
            count: 25,
            fmt: Fmt::new(0, " st").sign(Sign::Positive),
        },
    )
    .with_origin(0.5);
    p[A_FINE + b] = P::cont(
        names[4],
        DEFAULTS[A_FINE + b],
        Display::Linear {
            min: -100.0,
            max: 100.0,
            fmt: Fmt::new(0, " ct").sign(Sign::Positive),
        },
    )
    .with_origin(0.5);
    p[A_LEVEL + b] = P::cont(names[5], DEFAULTS[A_LEVEL + b], SQUARED_PERCENT);
    p[A_UNISON + b] = P::cont(
        names[6],
        DEFAULTS[A_UNISON + b],
        Display::Steps {
            min: 1,
            count: 8,
            fmt: Fmt::new(0, ""),
        },
    );
    p[A_DETUNE + b] = P::cont(
        names[7],
        DEFAULTS[A_DETUNE + b],
        Display::linear(0.0, 50.0, 0, " ct"),
    );
    p
}

/// An envelope's four params from `first`, named `names`.
const fn env(mut p: [P; PARAMS], first: usize, names: [&'static str; 4]) -> [P; PARAMS] {
    p[first] = P::cont(names[0], DEFAULTS[first], Display::Custom(seconds_text));
    p[first + 1] = P::cont(names[1], DEFAULTS[first + 1], Display::Custom(seconds_text));
    p[first + 2] = P::cont(names[2], DEFAULTS[first + 2], PERCENT);
    p[first + 3] = P::cont(names[3], DEFAULTS[first + 3], Display::Custom(seconds_text));
    p
}

static PARAM_SPECS: [P; PARAMS] = {
    let mut p = [P::ENABLE; PARAMS];
    p = osc(
        p,
        0,
        [
            "A Table",
            "A Position",
            "A Octave",
            "A Semi",
            "A Fine",
            "A Level",
            "A Unison",
            "A Detune",
        ],
    );
    p = osc(
        p,
        OSC_B,
        [
            "B Table",
            "B Position",
            "B Octave",
            "B Semi",
            "B Fine",
            "B Level",
            "B Unison",
            "B Detune",
        ],
    );
    p[SPREAD] = P::cont("Spread", DEFAULTS[SPREAD], PERCENT);
    p[SUB] = P::cont("Sub", DEFAULTS[SUB], SQUARED_PERCENT);
    p[NOISE] = P::cont("Noise", DEFAULTS[NOISE], SQUARED_PERCENT);
    p[FILTER] = P::menu("Filter", DEFAULTS[FILTER], FILTER_NAMES);
    p[CUTOFF] = P::cont(
        "Cutoff",
        DEFAULTS[CUTOFF],
        Display::Freq {
            min: 20.0,
            max: 20_000.0,
            hz_decimals: 0,
            khz_decimals: 1,
        },
    );
    p[RESONANCE] = P::cont(
        "Resonance",
        DEFAULTS[RESONANCE],
        Display::Exp {
            min: 0.5,
            max: 20.0,
            fmt: Fmt::new(1, ""),
        },
    );
    p[KEY_TRACK] = P::cont("Key Track", DEFAULTS[KEY_TRACK], PERCENT);
    p[FILTER_ENV] = P::cont(
        "Filter Env",
        DEFAULTS[FILTER_ENV],
        Display::Linear {
            min: -6.0,
            max: 6.0,
            fmt: Fmt::new(1, " oct").sign(Sign::Positive),
        },
    )
    .with_origin(0.5);
    p = env(p, AMP_ENV, ["Attack", "Decay", "Sustain", "Release"]);
    p = env(
        p,
        MOD_ENV,
        ["Mod Attack", "Mod Decay", "Mod Sustain", "Mod Release"],
    );
    p[ENV_POS] = P::cont("Env > Position", DEFAULTS[ENV_POS], SIGNED_PERCENT).with_origin(0.5);
    p[LFO_SHAPE] = P::menu("LFO Shape", DEFAULTS[LFO_SHAPE], SHAPE_NAMES);
    p[LFO_RATE] = P::cont(
        "LFO Rate",
        DEFAULTS[LFO_RATE],
        Display::exp(0.05, 20.0, 2, " Hz"),
    );
    p[LFO_SYNC] = P::toggle("LFO Sync", DEFAULTS[LFO_SYNC]);
    p[LFO_BEAT] = P::menu("LFO Beat", DEFAULTS[LFO_BEAT], SYNC_NAMES);
    p[LFO_POS] = P::cont("LFO > Position", DEFAULTS[LFO_POS], SIGNED_PERCENT).with_origin(0.5);
    p[LFO_CUTOFF] = P::cont(
        "LFO > Cutoff",
        DEFAULTS[LFO_CUTOFF],
        Display::Linear {
            min: -4.0,
            max: 4.0,
            fmt: Fmt::new(1, " oct").sign(Sign::Positive),
        },
    )
    .with_origin(0.5);
    p[LFO_PITCH] = P::cont(
        "LFO > Pitch",
        DEFAULTS[LFO_PITCH],
        Display::linear(0.0, 2.0, 2, " st"),
    );
    p[VELOCITY] = P::cont("Velocity", DEFAULTS[VELOCITY], PERCENT);
    p[MODE] = P::menu("Mode", DEFAULTS[MODE], MODE_NAMES);
    p[GLIDE] = P::cont(
        "Glide",
        DEFAULTS[GLIDE],
        Display::Power {
            min: 0.0,
            max: 1000.0,
            exp: 2,
            fmt: Fmt::new(0, " ms"),
        },
    );
    p[LEVEL] = P::cont(
        "Level",
        DEFAULTS[LEVEL],
        Display::Power {
            min: 0.0,
            max: 200.0,
            exp: 2,
            fmt: Fmt::new(0, " %"),
        },
    );
    p[BEND] = P::cont(
        "Bend Range",
        DEFAULTS[BEND],
        Display::Steps {
            min: 1,
            count: 12,
            fmt: Fmt::new(0, " st"),
        },
    );
    p
};

/// The module. Not in [`super::instruments`]: that is the song format's instruments.
pub static MODULE: ModuleSpec = ModuleSpec::instrument(
    w::WAVETABLE,
    "Wavetable",
    "Wavetable",
    &PARAM_SPECS,
    &["OSC A", "OSC B", "FILTER", "ENV", "LFO", "VOICE"],
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_has_the_engines_params_and_defaults() {
        assert_eq!(MODULE.params.len(), PARAMS);
        for (index, (param, &dsp)) in MODULE.params.iter().zip(&DEFAULTS).enumerate() {
            assert_eq!(param.default, dsp, "param {index} ({})", param.name);
        }
    }

    #[test]
    fn the_texts_follow_the_engines_laws() {
        let text = |p: usize, v: f32| MODULE.params[p].display_text(v);
        assert_eq!(text(A_TABLE, 1.0), TABLES[TABLES.len() - 1]);
        assert_eq!(text(A_OCT, 0.5), "0");
        assert_eq!(text(A_OCT, 1.0), "+3");
        assert_eq!(text(A_SEMI, 0.0), "-12 st");
        assert_eq!(text(A_UNISON, 1.0), "8");
        assert_eq!(text(BEND, DEFAULTS[BEND]), "2 st");
        assert_eq!(text(AMP_ENV, 0.0), "1 ms");
        assert_eq!(text(AMP_ENV, 1.0), "10.00 s");
        assert_eq!(text(LFO_BEAT, 1.0), SYNC_RATES[SYNC_RATES.len() - 1].1);
        assert_eq!(text(MODE, 0.5), "Mono");
    }
}
