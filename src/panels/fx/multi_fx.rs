//! MultiFX (ID 4), UIHeight 10.5 U (Honeydew: 9 U, 1.5 U more for the X slider). Honeydew change (0.0.30): the XY
//! pad's params have sliders of their own too, X horizontal under the pad and Y vertical beside it, named for the
//! FX Kind as the pad's axes are: a slider takes a long press's menu (an automation clip, a Modulator's recent control)
//! where the pad, which drives two params at once, takes none.

use crate::panels::build::*;
#[cfg(test)]
use crate::params::menu_value;

const KINDS: &str = "Delay · Reverb · LP Filter · HP Filter · Flanger · Phaser · Panner · Vox";

/// The XY pad's axis names `[X, Y]` per FX Kind (p1), in the menu's order.
const AXES: [[&str; 2]; 8] = [
    ["Feedback", "Filter"],
    ["Decay", "Filter"],
    ["Frequency", "Resonance"],
    ["Frequency", "Resonance"],
    ["Frequency", "Feedback"],
    ["Frequency", "Feedback"],
    ["Panning", "Distance"],
    ["Vowel", "Size"],
];

/// The current FX Kind's axis names.
fn kind_axes(params: &[f32]) -> [&'static str; 2] {
    let kind = params.get(1).map_or(0, |&v| {
        crate::params::module_spec(4).unwrap().params[1]
            .kind
            .item(v)
    });
    AXES[kind]
}

/// The XY pad's label: its axis names for the current FX Kind, `"X · Y"`, which the pad draws beside its crosshair.
fn axes(params: &[f32]) -> String {
    kind_axes(params).join(" · ")
}

/// The X slider's label: the X axis's name.
fn x_axis(params: &[f32]) -> String {
    kind_axes(params)[0].to_owned()
}

/// The Y slider's label: the Y axis's name.
fn y_axis(params: &[f32]) -> String {
    kind_axes(params)[1].to_owned()
}

/// The X slider's height, in U.
const X_ROW: f32 = 1.5;

pub fn panel() -> Option<Panel> {
    let mut pad = xy_pad(4, 2, 3).mt(0.5).label_fn(axes);
    // `xy_pad` takes no label; the label is what `axes` gives at the defaults (Delay).
    if let PartKind::Leaf(leaf) = &mut pad.kind {
        leaf.label = "Feedback · Filter";
    }
    // The spinners and Y as high as the pad, X under it as wide.
    Some(Panel::new(vstack([
        list(1, KINDS, Bar::Bottom).p(1).h(Size::U(1.25)),
        hstack([
            vstack([spinner(2, "LFO Rate").p(4), spinner(3, "LFO Shape").p(6)]).mb(X_ROW),
            vstack([
                pad,
                h_slider(6, "Feedback")
                    .p(2)
                    .label_fn(x_axis)
                    .h(Size::U(X_ROW)),
            ])
            .w(Size::Flex(5.0)),
            v_slider(7, "Filter")
                .p(3)
                .label_fn(y_axis)
                .margins(0.5, 0.0, X_ROW, 0.0),
            v_slider(5, "LFO Amnt").p(5),
        ]),
    ])))
}

/// The rows with the XY pad named `axes` and its sliders `x` and `y`: the layout is the same for every FX Kind.
#[cfg(test)]
#[rustfmt::skip]
const fn rows(axes: &'static str, x: &'static str, y: &'static str) -> [Row; 7] {
    [
        row(1, Widget::List(Bar::Bottom), KINDS, [0.0, 0.0, 14.0, 1.25]).p(1).h(Size::U(1.25)),
        row(2, Widget::Spinner, "LFO Rate", [0.0, 1.25, 1.75, 2.87]).p(4),
        row(3, Widget::Spinner, "LFO Shape", [0.0, 4.12, 1.75, 2.87]).p(6),
        row(4, Widget::XyPad, axes, [1.75, 1.75, 8.75, 5.24]).xy(2, 3).margins(0.5, 0.0, 0.0, 0.0),
        row(6, Widget::HSlider, x, [1.75, 6.99, 8.75, 1.5]).p(2).h(Size::U(X_ROW)),
        row(7, Widget::VSlider, y, [10.5, 1.75, 1.75, 5.24]).p(3).margins(0.5, 0.0, X_ROW, 0.0),
        row(5, Widget::VSlider, "LFO Amnt", [12.25, 1.25, 1.75, 7.24]).p(5),
    ]
}

/// One case per FX Kind: the strip selects it, and the pad's axis names follow it.
#[cfg(test)]
#[rustfmt::skip]
pub const REFERENCE: Reference = Reference {
    size: [14.0, 8.49],
    settings: &[],
    cases: &[
        Case { name: "Delay", rows: &rows("Feedback · Filter", "Feedback", "Filter"), ..Case::DEFAULT },
        Case { name: "Reverb", params: &[(1, menu_value(1, 8))], rows: &rows("Decay · Filter", "Decay", "Filter"), ..Case::DEFAULT },
        Case { name: "LP Filter", params: &[(1, menu_value(2, 8))], rows: &rows("Frequency · Resonance", "Frequency", "Resonance"), ..Case::DEFAULT },
        Case { name: "HP Filter", params: &[(1, menu_value(3, 8))], rows: &rows("Frequency · Resonance", "Frequency", "Resonance"), ..Case::DEFAULT },
        Case { name: "Flanger", params: &[(1, menu_value(4, 8))], rows: &rows("Frequency · Feedback", "Frequency", "Feedback"), ..Case::DEFAULT },
        Case { name: "Phaser", params: &[(1, menu_value(5, 8))], rows: &rows("Frequency · Feedback", "Frequency", "Feedback"), ..Case::DEFAULT },
        Case { name: "Panner", params: &[(1, menu_value(6, 8))], rows: &rows("Panning · Distance", "Panning", "Distance"), ..Case::DEFAULT },
        Case { name: "Vox", params: &[(1, menu_value(7, 8))], rows: &rows("Vowel · Size", "Vowel", "Size"), ..Case::DEFAULT },
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_axes_read_the_kind_by_its_param_law() {
        // FX Kind is trunc(7v): 0.5 is HP Filter, as the DSP picks, not the nearest item Flanger.
        assert_eq!(axes(&[1.0, 0.5]), "Frequency · Resonance");
    }
}
