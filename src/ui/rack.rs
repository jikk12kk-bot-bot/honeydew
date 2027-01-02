//! The rack side panel: one channel's module cards under a channel-coloured header bar, each card's ≡ menu, the Mix /
//! Post Gain / Wet Pan dialog (an instrument's level popup), `Add Module`, the SENDS section and, on an audio-record
//! channel, the audio-input row.
//!
//! [`RackPanel::show`] draws it in the rect it is given ([`rack_rect`]: 20 U at the content area's right) and edits the
//! channel in place. What the app must do about it comes back as [`RackActions`]: the param edits to send to the
//! engine, whether the engine needs the song again, where the Modules browser should insert, the modules copied, the
//! preset picker to open and a close request.
//! The geometry ([`flow`], [`content_rect`], [`ui_height`], [`level_popup_rect`]) and the effect on the rack of the
//! card menu ([`apply`]), of `Clear Rack` ([`clear`]), of a browser pick ([`insert`]) or `Paste` ([`paste`]) and of a
//! rack preset ([`load_rack`]) are pure functions.
//!
//! The clipboard is a list of modules: a card's `Copy` puts its one, and `Copy Rack` puts every module of the rack, the
//! instrument included, top to bottom, with all settings, with no message. The Modules picker's `Paste` row pastes.
//!
//! Instrument cards are effect cards with the instrument's height, icon 2 and the `Set Range` menu row. Their panel
//! (tab strip included) is the panel tree's business: the card only gives it the module area ([`content_rect`]).
//!
//! The card's preset button shows its module's preset name and opens the preset picker, as the rack menu's `Load Rack
//! preset` does; its ▶ is drawn only, with no next-preset step.
//!
//! The cards' bound controls (module params, the enable toggle, the common params of the dialog) report their press and
//! their parameter menu's `Add automation track` as a [`Touch`], for the app's recent control. A card's `Delete` on a
//! module that automation lanes target leaves the module in place and asks the app to ask `Delete automation?`
//! ([`RackActions::ask_delete`]); so does `Clear Rack` ([`RackActions::ask_remove`]).
//!
//! A card's `Set Range` (`Set First Note` on a Slicer) learns the module's `ADD1` key range from the next keys played
//! ([`RackPanel::key_played`]); the SENDS section edits the channel's `SEND`s by the channels the host names
//! ([`RackPanel::targets`], [`send_targets`]); `Create FX Channel` asks the host ([`create_send`]).
//!
//! Honeydew's own: a dynamics card (a module that [takes a key](crate::song::ModuleInstance::takes_key), Lemon
//! Vocoder's too) has `Sidechain` in its ≡ menu, which picks the channel whose output keys its detector, or `Off`
//! ([`RackPanel::key_menu`]); a drum channel there opens a dropdown of its pads, each keying it alone. Its header shows
//! the source's name. A Modulator's ≡ menu adds `Modulate recent
//! control`, which adds a param it drives ([`add_target`], a final song edit and so an undo step), and a `Clear` for
//! each ([`clear_target`]): all at its one Amount (0.0.25). Its header shows the targets' names.

use std::collections::{HashMap, HashSet};

use eframe::egui::{
    Align2, Area, Color32, CornerRadius, FontId, Id, Mesh, Order, Painter, Pos2, Rangef, Rect,
    Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use honeydew_audio::MeterSnapshot;
use honeydew_audio::device::{AudioCommand, ModuleKey, ModuleMeter};
use honeydew_audio::instrument::KEY_LEARN;

use crate::audio_engine::settings;
use crate::icons::{IconId, draw_icon};
use crate::metrics::{FontSize, Metrics};
use crate::midi::links;
use crate::panels::inst::soundfont_player::{self, Press, SoundFonts};
use crate::panels::inst::{slicer, three_osc};
use crate::panels::{self, PanelState, cstm};
use crate::params::{COMMON_PARAMS, ParamSpec, Role, module_spec};
use crate::project_files::PresetSource;
use crate::song::{
    AutomationTarget, Channel, ChannelKind, LaneKind, MidiSend, Modulation, ModuleInstance, Rack,
    SendState, Song, SynthKind, output_bus,
};
use crate::theme::channel_color;
use crate::ui::ctrl_menu::{CtrlAction, Touch};
use crate::ui::gesture;
use crate::ui::layout::{self, Node, Size};
use crate::ui::modules_browser::{InsertAt, Takes, add_module, paste_module};
use crate::ui::popup::{self, PopupItem};
use crate::ui::scroller::{self, Axis, Scroller, Y, Zones};
use crate::ui::widgets::{self, Button, Control, ParamMenu};
use crate::ui::{UiCtx, focus_lost};

pub(crate) mod group;
pub(crate) mod lemon_card;
mod plugin_card;

pub use group::{GroupAction, GroupCard, GroupShown};
#[cfg(test)]
mod tests;

// Sizes in U unless noted.
/// The keyboard's live top, which a Patcher's edit view stores in the frame data for its zoom bar.
pub const PATCHER_KEYS_TOP: &str = "patcher keys top";

/// The header at the top, its 2 px border included: in a full-screen rack, and in a side one.
const HEADER_FULL: f32 = 1.75;
const HEADER_SIDE: f32 = 1.3;
/// The header bar's bottom corners.
const HEADER_CORNER: f32 = 0.4;
/// The margin on each side of the header and the card column: 1.5 U beside a 20 U rack, less as the rack narrows,
/// down to 0.5 U.
const MARGIN_MAX: f32 = 1.5;
const MARGIN_MIN: f32 = 0.5;
/// The gap between cards, trunc(0.35 U) px; the first card starts half of it under the header.
const CARD_GAP: f32 = 0.35;
/// How far a swipe-selected card eases sideways, in U.
const SWIPE_NUDGE_U: f32 = 0.6;

/// A card's header row; a minimized card is only that.
const CARD_HEADER: f32 = 1.5;
/// A Patcher node is its whole card, `NODE_W_U` U wide: `NODE_SCALE` of the rack's card width.
const NODE_W_U: f32 = 8.0;
/// The width of a Patcher's INPUT or OUTPUT box, in U: wide enough for its name.
const BOX_W: f32 = 4.0;
/// A Patcher node's ports sit this many U outside its card or box, clear of the card's controls.
const PORT_GAP_U: f32 = 0.8;
const NODE_SCALE: f32 = NODE_W_U / RACK_W;
/// The Patcher canvas's zoom range: the −/+ buttons and a pinch.
const ZOOM_MIN: f32 = 0.25;
const ZOOM_MAX: f32 = 4.0;
/// A card's corners.
const CARD_CORNER: f32 = 0.4;
/// The side rack's collapse tab: its size, its inset from the rack's left edge and its outline ring in device px, just
/// outside the pill.
const COLLAPSE: Vec2 = vec2(1.0, 1.6);
const COLLAPSE_INSET: f32 = 0.25;
const COLLAPSE_RING_PX: f32 = 2.0;
/// The collapse tab's icon size factor.
const COLLAPSE_ICON: f32 = 0.6;
/// The side rack's shadow over the view on its left, and its alpha at the rack's edge.
const SHADOW: f32 = 0.75;
const SHADOW_ALPHA: f32 = 0.28;
/// `Add Module`, the SENDS header, a send row and `Add Send`.
const ROW: f32 = 1.75;
/// Above the SENDS header.
const SENDS_GAP: f32 = 0.75;
/// How much lower `Add Module` sits when there are no cards and no input row.
const EMPTY_DROP: f32 = 1.0;
/// The audio-input row above the cards, and its record button.
const INPUT_ROW: f32 = 4.0;
const INPUT_BUTTON: f32 = 2.0;
/// The Multiband Compressor's type id: its soloed band goes to the engine without a `CSTM`.
const MULTIBAND: u16 = 36;
/// The Note Echo's type id: its card shows whether echoes are pending.
const NOTE_ECHO: u16 = 47;
/// An icon button's disc: 0.7 × half the rect height.
const ICON_DISC: f32 = 0.7;
/// The header's ≡ and close X: their icons' size factor, and the X's disc, this × the square's side in radius.
const HEADER_BUTTON_ICON: f32 = 0.6;
const CLOSE_DISC: f32 = 0.375;
/// Icon size factors in the card header and the send row.
const HEADER_ICON: f32 = 0.6;
const SEND_ICON: f32 = 0.75;
/// The Mix / Post Gain / Wet Pan dialog: its size and content inset.
const DIALOG: Vec2 = vec2(10.0, 8.0);
const DIALOG_INSET: f32 = 0.25;
/// A send level's default: unity.
const SEND_UNITY: f32 = 0.85312;

/// The common params in the dialog's order, with the reserved indices the engine takes.
const COMMON: [(i32, ParamSpec); 3] = [
    (-3, COMMON_PARAMS[2]),
    (-2, COMMON_PARAMS[1]),
    (-1, COMMON_PARAMS[0]),
];

/// Honeydew change (GitHub #135): the SoundFont Player's card height in a phone-size window (its shorter side
/// under [`PHONE_SIDE`]), for longer sliders, where it was 8.5 U; in a portrait one, whose full-width rack
/// is too narrow for the ten labels side by side, they take two rows of five ([`soundfont_player::TWO_ROWS`]).
const SOUNDFONT_PHONE: f32 = 11.0;
const SOUNDFONT_PORTRAIT: f32 = 15.0;
/// The shorter side of a phone-size window: phones are about 16 U across (U = 1/6 inch), tablets and a 1280 × 800
/// desktop window 25 U or more.
const PHONE_SIDE: f32 = 20.0;
/// The graph strip at the top of an FX Chain card; the held effects' full module cards are stacked below it.
const PATCHER_GRAPH_U: f32 = 17.0;

fn patcher_graph_u(nodes: usize) -> f32 {
    let rows = nodes.max(1).div_ceil(3);
    PATCHER_GRAPH_U + rows.saturating_sub(1) as f32 * 2.0
}

/// The card height of module type `type_id` in U. `None` for an unknown type.
pub fn ui_height(type_id: u16) -> Option<f32> {
    Some(match type_id {
        // Instruments.
        0 => 8.5,
        1 => 7.5,
        2 => 9.5,
        19 => 7.0,
        23 => 9.0,
        33 => 8.5,
        39 => 10.0,
        52 => 8.5,
        // Effects and note effects.
        3 | 7 | 26 | 30 | 51 => 10.0,
        35 | 36 | 43 | 46 => 9.0,
        // MultiFX: 1.5 U more for its X slider (0.0.30).
        4 => 10.5,
        5 | 9 | 28 | 48 | 49 => 6.0,
        6 | 10 | 11 | 15 | 18 => 5.5,
        8 => 7.5,
        12 | 16 | 24 | 32 | 34 | 40 => 7.0,
        13 | 14 | 25 | 27 | 44 | 45 => 8.0,
        20 => 5.0,
        29 | 50 => 6.5,
        41 | 47 => 11.0,
        42 => 8.4,
        // Plugin modules: their status, the editor button and a page of params.
        crate::song::plugin::PLUGIN_INSTRUMENT | crate::song::plugin::PLUGIN_EFFECT => 8.0,
        honeydew_audio::lemon::REVERB | honeydew_audio::lemon::LIMITER => 7.0,
        honeydew_audio::dynamic_eq::DYNAMIC_EQ => 11.0,
        honeydew_audio::modulator::MODULATOR => 8.5,
        honeydew_audio::de_esser::DE_ESSER | honeydew_audio::denoise::DENOISE => 7.5,
        honeydew_audio::half_time::HALF_TIME => 6.0,
        honeydew_audio::spectral_ceiling::SPECTRAL_CEILING => 11.0,
        honeydew_audio::spectral_ducker::SPECTRAL_DUCKER => 9.5,
        honeydew_audio::freq_shifter::FREQ_SHIFTER => 6.0,
        honeydew_audio::beat_gate::BEAT_GATE => 11.0,
        honeydew_audio::convolution::CONVOLUTION => 9.0,
        honeydew_audio::wavetable::WAVETABLE => 14.0,
        honeydew_audio::midi_out::MIDI_OUT => 5.0,
        honeydew_audio::fx_chain::FX_CHAIN => 15.0,
        _ => return None,
    })
}

/// The name a card shows: the registry's display name, or the instrument's. Empty for an unknown type.
pub fn module_name(type_id: u16) -> &'static str {
    module_spec(type_id)
        .map(|s| s.display_name)
        .or_else(|| instrument(type_id).map(SynthKind::label))
        .unwrap_or("")
}

/// The instrument of module type `type_id`, `None` for an effect or an unknown type.
pub(crate) fn instrument(type_id: u16) -> Option<SynthKind> {
    SynthKind::ALL.into_iter().find(|s| s.type_id() == type_id)
}

/// The keys instrument module `module` plays, `None` for an effect. A plugin instrument plays every key, and so does
/// the Slicer, its slices repeating up and down from its first note (0.0.35; its `ADD1` low is that note).
pub(crate) fn key_range(module: &ModuleInstance) -> Option<(i8, i8)> {
    // The Slicer's type.
    const SLICER: u16 = 33;
    match module.type_id {
        crate::song::plugin::PLUGIN_INSTRUMENT | SLICER => Some((0, 127)),
        t if is_instrument_type(t) => Some((module.file.key_low, module.file.key_high)),
        _ => None,
    }
}

/// The card icon. Instruments have icon 2 (keys), effects icon 8 (faders) and note effects icon 75 (notes).
fn module_icon(type_id: u16) -> IconId {
    match module_spec(type_id).map(|s| s.role) {
        Some(Role::Effect) => IconId::Mixer,
        Some(Role::NoteEffect) => IconId::Music,
        Some(Role::Instrument) | None => IconId::Piano,
    }
}

/// The built-in Lemon plugin module `module` hosts, if any ([`crate::plugins::builtin`]).
pub(crate) fn lemon_plugin(
    module: &ModuleInstance,
) -> Option<&'static crate::plugins::builtin::Builtin> {
    let plugin = module.file.plugin.as_deref()?;
    (crate::song::plugin::is_plugin(module.type_id))
        .then(|| crate::plugins::builtin::of(plugin))
        .flatten()
}

/// A card's height in U: its UI height, or the header alone when it is minimized or its type is unknown.
pub fn card_height(module: &ModuleInstance) -> f32 {
    match ui_height(module.type_id) {
        Some(h) if !module.minimized => h,
        _ => CARD_HEADER,
    }
}

/// The module panel's content rect in card `card` of a module `ui_height` U tall: 2 px in from the sides, 1 px under
/// the header row, (card width − 4 px) × ((`ui_height` − 2) U − 1 px), unrounded. Device pixels, like `u`.
pub fn content_rect(card: Rect, ui_height: f32, u: f32) -> Rect {
    Rect::from_min_size(
        card.min + vec2(2.0, CARD_HEADER * u + 1.0),
        vec2(card.width() - 4.0, (ui_height - 2.0) * u - 1.0),
    )
}

/// Where the rack's scrolling content goes, in device pixels. Every row is in the card column.
#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    /// The audio-input row above the first card, on an audio-record channel.
    pub input: Option<Rect>,
    pub cards: Vec<Rect>,
    pub add_module: Rect,
    /// The SENDS section, when the rack shows sends.
    pub sends: Option<SendsFlow>,
    /// Where the content ends, unrounded.
    pub bottom: f32,
}

/// What the SENDS section holds: a row per send, and whether the `Disconnected from MASTER` row shows; on a channel that
/// plays notes, a row per MIDI send and `Add MIDI Send`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SendRows {
    pub rows: usize,
    pub disconnected: bool,
    pub midi: Option<usize>,
}

/// The SENDS section's rows, in device pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct SendsFlow {
    pub header: Rect,
    /// One per send, in the channel's `SEND` order.
    pub rows: Vec<Rect>,
    /// One per MIDI send, in the channel's order.
    pub midi_rows: Vec<Rect>,
    /// `Add Send`.
    pub add: Rect,
    /// `Add MIDI Send`, the right half of `Add Send`'s row.
    pub midi_add: Option<Rect>,
    /// The `Disconnected from MASTER` label's row.
    pub disconnected: Option<Rect>,
}

/// [`flow_sends`] with `sends` one send row (a channel's default send to the master).
pub fn flow(rack: Rect, scroll: f32, u: f32, input: bool, heights: &[f32], sends: bool) -> Flow {
    let rows = SendRows {
        rows: 1,
        ..SendRows::default()
    };
    flow_sends(rack, scroll, u, input, heights, sends.then_some(rows))
}

/// Lays out the content of `rack` scrolled up by `scroll`, with cards `heights` U tall, at `u` per U (all in device
/// pixels): the column is the [`Chrome`] margin in from both sides; with `input`, the 4 U audio-input row starts half a
/// card gap under the header and the first card directly under it, else the first card starts there; the others a
/// card gap (trunc(0.35 U)) apart;
/// `Add Module` follows like another card (1 U lower when there are no cards and no input row); with `sends`, the
/// SENDS header 0.75 U under it, a row per send, a row per MIDI send, 1 px, `Add Send` (sharing its row with `Add MIDI
/// Send`, half each, on a channel that plays notes), and the `Disconnected from MASTER` row when that applies. Edges are
/// floored to whole pixels one by one.
pub fn flow_sends(
    rack: Rect,
    scroll: f32,
    u: f32,
    input: bool,
    heights: &[f32],
    sends: Option<SendRows>,
) -> Flow {
    let c = Chrome::new(rack, u);
    let x = (rack.left() + c.margin).floor()..=(rack.right() - c.margin).floor();
    let row = |y: &mut f32, h: f32, gap: f32| {
        let r = Rect::from_x_y_ranges(x.clone(), y.floor()..=(*y + h).floor());
        *y += h + gap;
        r
    };
    let gap = card_gap(u);
    let mut y = c.header_bottom - scroll + (gap / 2.0).floor();
    let input = input.then(|| row(&mut y, INPUT_ROW * u, 0.0));
    let cards: Vec<Rect> = heights
        .iter()
        .map(|&h| row(&mut y, h * u, if h > 0.0 { gap } else { 0.0 }))
        .collect();
    if cards.is_empty() && input.is_none() {
        y += EMPTY_DROP * u;
    }
    let add_module = row(&mut y, ROW * u, 0.0);
    let sends = sends.map(|sends| {
        y += SENDS_GAP * u;
        let header = row(&mut y, ROW * u, 0.0);
        let rows = (0..sends.rows).map(|_| row(&mut y, ROW * u, 0.0)).collect();
        let midi = sends.midi.unwrap_or(0);
        let midi_rows = (0..midi).map(|_| row(&mut y, ROW * u, 0.0)).collect();
        y += 1.0;
        let mut add = row(&mut y, ROW * u, 0.0);
        let midi_add = sends.midi.map(|_| {
            let (left, right) = add.split_left_right_at_x(add.center().x.floor());
            add = left;
            right
        });
        SendsFlow {
            header,
            rows,
            midi_rows,
            add,
            midi_add,
            disconnected: sends.disconnected.then(|| row(&mut y, ROW * u, 0.0)),
        }
    });
    Flow {
        input,
        cards,
        add_module,
        sends,
        bottom: y,
    }
}

/// The rack's width, in U, capped at the area's.
const RACK_W: f32 = 20.0;

/// The rack over the content `area` (the screen above the keyboard panel), slid in by `open` (0 closed … 1 open): R =
/// trunc(min(20 U, W)) wide, or W in a `portrait` window ([`is_portrait`](crate::metrics::is_portrait)), and the
/// area's height, its left edge at the area's right − `open`·R. Closed, it lies just past the area's right edge.
pub fn rack_rect(area: Rect, open: f32, portrait: bool, m: &Metrics) -> Rect {
    let ppp = m.ppp();
    // Both are whole pixels: rounding the width first keeps float noise from truncating a pixel away.
    let full = (area.width() * ppp).round();
    let w = if portrait {
        full
    } else {
        (RACK_W * m.u_px()).min(full)
    } / ppp;
    let left = area.right() - open * w;
    Rect::from_x_y_ranges(left..=left + w, area.y_range())
}

/// One frame of the rack's slide: `r` moves the share `step` of the way to `target` ([`anim::step`](crate::ui::anim::step),
/// about half at 60 fps), snapping to it once within a pixel of the area's `width_px`.
pub fn slide(r: f32, target: f32, width_px: f32, step: f32) -> f32 {
    let r = r + step * (target - r);
    if (target - r).abs() < 1.0 / width_px {
        target
    } else {
        r
    }
}

/// The gap between cards at `u` px per U, in px: trunc(0.35 U).
pub fn card_gap(u: f32) -> f32 {
    (CARD_GAP * u).trunc()
}

/// The rack's frame, in device px: the header and its buttons.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chrome {
    /// The rack covers the whole width: it is narrower than 20 U, or wider in a portrait window ([`rack_rect`]).
    pub full: bool,
    /// The header's and the card column's inset from each side: clamp(1.5 U − (20 U − R)/2, 0.5 U, 1.5 U).
    pub margin: f32,
    /// The channel-colour header bar: the margins in, at the top, 1.75 U (full screen) or 1.3 U (side) tall less its
    /// 2 px border.
    pub bar: Rect,
    /// Where the header and its border end; the content scrolls under it.
    pub header_bottom: f32,
    /// The ≡ at the bar's left end, a square of its height.
    pub menu: Rect,
    /// Full screen: the close X at the bar's right end, the same square.
    pub close: Option<Rect>,
    /// The channel name's room: between the buttons with equal insets (full screen), else right of the ≡.
    pub name: Rect,
}

impl Chrome {
    /// The frame of the rack `rack` at `u` px per U.
    pub fn new(rack: Rect, u: f32) -> Self {
        // Only the side rack is exactly 20 U wide ([`rack_rect`]).
        // ponytail: a portrait window exactly 20 U wide gets the side chrome; pass the mode in if that ever matters.
        let full = (rack.width() - RACK_W * u).abs() > 0.5;
        let margin = (MARGIN_MAX * u - (RACK_W * u - rack.width()) / 2.0)
            .clamp(MARGIN_MIN * u, MARGIN_MAX * u);
        let header = if full { HEADER_FULL } else { HEADER_SIDE } * u;
        let header_bottom = (rack.top() + header).floor();
        let bar = Rect::from_x_y_ranges(
            (rack.left() + margin).floor()..=(rack.right() - margin).floor(),
            rack.top()..=header_bottom - 2.0,
        );
        let square =
            |left: f32| Rect::from_min_size(pos2(left, bar.top()), Vec2::splat(bar.height()));
        let menu = square(bar.left());
        let close = full.then(|| square(bar.right() - bar.height()));
        let name = match full {
            true => bar.shrink2(vec2(bar.height(), 0.0)),
            false => bar.with_min_x(menu.right()),
        };
        Self {
            full,
            margin,
            bar,
            header_bottom,
            menu,
            close,
            name,
        }
    }
}

/// A side rack's collapse tab on `rack` at `u` per U (device px): 1 × 1.6 U, 0.25 U in from the rack's left edge,
/// centred on the rack tab's height `tab_y` ([`crate::ui::main_screen::rack_tab_pill`]).
pub fn collapse_tab(rack: Rect, u: f32, tab_y: f32) -> Rect {
    let size = COLLAPSE * u;
    Rect::from_center_size(
        pos2(rack.left() + COLLAPSE_INSET * u + size.x / 2.0, tab_y),
        size,
    )
}

/// What a patcher port carries: MIDI (a triangle), audio (a square), or either (a circle: the chain's INPUT and OUTPUT).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PortKind {
    Midi,
    Audio,
    Either,
}

/// A canvas node's ports as (input, output) kinds. INPUT (0) is a source of both kinds; OUTPUT (-1) takes audio. A
/// note effect takes and gives MIDI; an instrument takes MIDI and gives audio; an audio effect takes and gives audio.
/// A wire's opacity from its strength (`gains`, as [`crate::song::fx_chains::wire_gains`]): 100 % and up is solid, and
/// a weaker wire fades, but never below 15 % so it stays findable and selectable. A wire never set is solid.
fn wire_opacity(gains: &[(i32, i32, f32)], from: i32, to: i32) -> f32 {
    gains
        .iter()
        .find(|(f, t, _)| (*f, *t) == (from, to))
        .map_or(1.0, |(_, _, gain)| gain.clamp(0.15, 1.0))
}

/// How far a wire's strength is past 100% (0 at 100%, 1 at 200%, the most the slider gives): a boosted wire's outline.
fn wire_boost(gains: &[(i32, i32, f32)], from: i32, to: i32) -> f32 {
    gains
        .iter()
        .find(|(f, t, _)| (*f, *t) == (from, to))
        .map_or(0.0, |(_, _, gain)| (gain - 1.0).clamp(0.0, 1.0))
}

fn port_kinds(id: i32, is_midi: bool, is_instrument: bool) -> (PortKind, PortKind) {
    match id {
        0 => (PortKind::Either, PortKind::Either),
        -1 => (PortKind::Audio, PortKind::Either),
        _ if is_midi && is_instrument => (PortKind::Midi, PortKind::Audio),
        _ if is_midi => (PortKind::Midi, PortKind::Midi),
        _ => (PortKind::Audio, PortKind::Audio),
    }
}

/// A wire from an output of kind `out` to an input of kind `input`: `Some(true)` MIDI, `Some(false)` audio, `None`
/// when the kinds do not match (so the wire is refused).
fn wire_kind(out: PortKind, input: PortKind) -> Option<bool> {
    match (out, input) {
        (PortKind::Either, PortKind::Midi) | (PortKind::Midi, PortKind::Midi) => Some(true),
        (PortKind::Either, PortKind::Audio) | (PortKind::Audio, PortKind::Audio) => Some(false),
        _ => None,
    }
}

/// Whether the segment from `a` to `b` touches `rect`: an end inside it, or the segment crossing one of its sides. A
/// wire's area select is its line, not its bounding box.
fn segment_hits(a: Pos2, b: Pos2, rect: Rect) -> bool {
    if rect.contains(a) || rect.contains(b) {
        return true;
    }
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    let side = |p: Pos2, q: Pos2, r: Pos2| (q - p).x * (r - p).y - (q - p).y * (r - p).x;
    (0..4).any(|i| {
        let (c, d) = (corners[i], corners[(i + 1) % 4]);
        side(a, b, c) * side(a, b, d) <= 0.0 && side(c, d, a) * side(c, d, b) <= 0.0
    })
}

/// A patcher port's colour by side: an input is white, an output orange.
/// A port's colour for the card's colour `card`: an output takes it, an input its greyscale.
fn port_grey(card: Color32) -> Color32 {
    let luma = 0.299 * card.r() as f32 + 0.587 * card.g() as f32 + 0.114 * card.b() as f32;
    Color32::from_gray(luma.round() as u8)
}

/// Draws a port of `kind` at `at`, radius `r`: a triangle pointing right (into the node on an input, out of it on an
/// output), a square, or a circle.
fn draw_port(painter: &Painter, at: Pos2, r: f32, kind: PortKind, color: Color32) {
    match kind {
        PortKind::Either => {
            painter.circle_filled(at, r, color);
        }
        PortKind::Audio => {
            painter.rect_filled(Rect::from_center_size(at, vec2(r, r) * 1.8), 0.0, color);
        }
        PortKind::Midi => {
            let points = vec![at + vec2(-r, -r), at + vec2(-r, r), at + vec2(r, 0.0)];
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
    }
}

/// The y range of `rack` (px) in points.
fn rect_y(rack: Rect, ppp: f32) -> Rangef {
    Rangef::new(rack.top() / ppp, rack.bottom() / ppp)
}

/// The rack tab's pill, U.
const RACK_TAB: Vec2 = vec2(1.5, 2.43);

/// The rack tab's pill on `screen` over the content area `area` at `u` per U: its left edge 2.1 U from the screen's
/// right edge, at `place` in its room (0 at the top, 1 at the bottom, the default 0.5 centred in the space left), so a
/// dragged place keeps its share as the room changes. The room runs from the area's top, 0.25 U clear of the logo (its
/// bottom 1.7 U down) where that reaches in, down to 0.25 U above the area's bottom, or above `floor` where that is
/// higher (the show-keyboard `↖` in the corner under it, #114). In a room shorter than the pill the bottom wins (GitHub
/// #57), and only a pill forced above its room's top slides right off the edge under the logo (top < 2.75 U → x +=
/// 2.75 U − top), eased in at 4 × the overshoot so that it does not jump.
pub fn rack_tab(screen: Rect, area: Rect, floor: f32, u: f32, place: f32) -> Rect {
    let size = RACK_TAB * u;
    let room =
        area.top().max(screen.top() + 1.95 * u)..=area.bottom().min(floor) - 0.25 * u - size.y;
    let top = (room.start() + place * (room.end() - room.start())).min(*room.end());
    let nudge = (2.75 * u - (top - screen.top()))
        .min(4.0 * (room.start() - top))
        .max(0.0);
    Rect::from_min_size(pos2(screen.right() - 2.1 * u + nudge, top), size)
}

/// Where a held card goes with the finger at `finger_y` points, given the centres (points) of the card above and the card
/// below it: a slot up once the finger is above the centre of the card above, a slot down once it is below the centre of
/// the card below. A step moves the card past the centre it crossed, so the step back needs the finger to cross that
/// card's centre again, a card's height away: a finger that stays put does not flicker between two slots.
pub fn drag_step(
    prev_mid: Option<f32>,
    next_mid: Option<f32>,
    finger_y: f32,
) -> Option<CardAction> {
    if prev_mid.is_some_and(|mid| finger_y < mid) {
        Some(CardAction::MoveUp)
    } else if next_mid.is_some_and(|mid| finger_y > mid) {
        Some(CardAction::MoveDown)
    } else {
        None
    }
}

/// The centre height (points) of the nearest card above (`up`) or below card `i` that shows in `f` (a chained module has
/// no height there).
fn neighbour_mid(f: &Flow, ppp: f32, i: usize, up: bool) -> Option<f32> {
    let shown = |rect: &&Rect| rect.height() > 0.0;
    let rect = if up {
        f.cards[..i].iter().rev().find(shown)
    } else {
        f.cards.get(i + 1..)?.iter().find(shown)
    };
    rect.map(|rect| rect.center().y / ppp)
}

/// How long (s) after a step before another reorder step is allowed; shorter intervals near the next slot boundary
/// make a held drag track the finger smoothly without skipping intermediate cards.
pub fn step_interval(top: f32, finger_y: f32, u: f32) -> f64 {
    let far = ((finger_y - top).abs() / (CARD_HEADER * u)).min(1.0);
    0.18 * (1.1 - 0.7 * f64::from(far))
}

/// The items of a card's ≡ menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardAction {
    /// Minimize, or Maximize when minimized.
    Minimize,
    SavePreset,
    MoveUp,
    MoveDown,
    Copy,
    /// Copies the module (or the selection) and then deletes it.
    Cut,
    InsertAbove,
    InsertBelow,
    Replace,
    Delete,
    /// `Set Range` (`Set First Note` on a Slicer): instrument cards only.
    SetRange,
    /// `Set Full Range`: instrument cards but the Slicer's, while the key range is not 0–127.
    SetFullRange,
    /// `Sidechain`: a module that takes a key; opens its source menu ([`RackPanel::key_menu`]).
    Sidechain,
    /// A Modulator's `Modulate recent control` (a controller's `Link recent control`), which adds a target, and its
    /// `Clear`, which opens the dropdown of its clears ([`modulator_menu`], [`RackPanel::clear_menu`]).
    Modulate,
    ClearMenu,
    /// A DW Sampler's `New from samples…`: the instrument builder ([`builder_item`]).
    NewFromSamples,
    /// An FX Chain's `Add node`: the Modules browser adds a compatible module at the chain's end.
    /// Toggle the module's membership in the block-drag selection.
    ToggleSelection,
    /// `Float`: the module in a floating window of its own, over any view (0.0.25).
    Float,
}

/// What a preset picker loads into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetTarget {
    /// A card's preset button: a module preset into the module with this instance id.
    Module(i32),
    /// The rack ≡ `Load Rack preset`: a rack preset replaces the rack's modules ([`load_rack`]).
    RackReplace,
    /// The Modules browser's `Rack Preset`: its `Channel Racks` list in the browser's panel, where each pick replaces the
    /// rack's modules as [`Self::RackReplace`] does. The browser's insert point, for its Back.
    ModulesRack(InsertAt),
    /// The Modules browser's `Instrument`: the Instruments list in the browser's panel, whose pick adds a module of the
    /// preset's instrument at this insert point, loaded with it; each later pick replaces the module the last one added.
    ModulesInstrument(InsertAt),
    /// The add-channel `Rack`: a new Rack channel holding a rack preset, last or (`Insert Channel`) at this index.
    NewChannel(Option<usize>),
    /// `Load Drumset` (the rack ≡ menu's and the drums track menu's): a drum kit template replaces the channel's kit.
    Drumset,
    /// A chord set (`.chords`) replaces the song's `KEYB` set. It belongs to the song, not a channel. The keyboard
    /// settings' ChordSet ≡ `Load` opens it (`views/keyboard_settings.rs`).
    ChordSet,
    /// The Instruments picker, opened by the add-channel `Instrument`: an instrument preset into the rack's top card
    /// when it is of the preset's type, else in place of it, appended at the bottom.
    Instruments,
}

/// What a card action did to the rack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    /// The chain changed: the engine needs the song again.
    ChainChanged,
    /// The Modules browser should open to insert there.
    Browse(InsertAt),
    /// The card was minimized or maximized: a song edit the audio does not hear.
    Minimized,
    /// `Copy`: the module goes on the app clipboard, alone; the rack is unchanged.
    Copied,
    /// `Save preset`: the preset dialog opens on the module; the rack is unchanged.
    SavePreset,
}

/// Applies `action` from the menu of module `instance_id`'s card to `rack`. Moves past either end and a missing module
/// do nothing, and so does `Set Range` here: its key-learn is the panel's ([`RackPanel::key_played`]).
pub fn apply(rack: &mut Rack, instance_id: i32, action: CardAction) -> Outcome {
    let Some(index) = rack.index_of(instance_id) else {
        return Outcome::Nothing;
    };
    let chain = |changed| {
        if changed {
            Outcome::ChainChanged
        } else {
            Outcome::Nothing
        }
    };
    match action {
        CardAction::Minimize => {
            rack.modules[index].minimized ^= true;
            Outcome::Minimized
        }
        // Into and out of FX Chains at their edges, a chain with its effects (`song::fx_chains`).
        CardAction::MoveUp => chain(rack.step(instance_id, true)),
        CardAction::MoveDown => chain(rack.step(instance_id, false)),
        CardAction::Delete => chain(rack.remove_chain(instance_id).is_some()),
        CardAction::InsertAbove => Outcome::Browse(InsertAt::Above(instance_id)),
        CardAction::InsertBelow => Outcome::Browse(InsertAt::Below(instance_id)),
        CardAction::Replace => Outcome::Browse(InsertAt::Replace(instance_id)),
        CardAction::Copy => Outcome::Copied,
        // A cut is handled as a copy and a delete ([`RackActions`] in the card's group).
        CardAction::Cut => Outcome::Copied,
        CardAction::SavePreset => Outcome::SavePreset,
        CardAction::SetRange
        | CardAction::Sidechain
        | CardAction::Modulate
        | CardAction::ClearMenu
        | CardAction::NewFromSamples
        | CardAction::ToggleSelection
        | CardAction::Float => Outcome::Nothing,
        // The engine reads the key range at build.
        CardAction::SetFullRange => {
            let file = &mut rack.modules[index].file;
            (file.key_low, file.key_high) = (0, 127);
            Outcome::ChainChanged
        }
    }
}

/// `Clear Rack`: removes every module of the channel's rack, instruments and plugin instruments included.
pub fn clear(rack: &mut Rack) -> Outcome {
    let before = rack.modules.len();
    rack.modules.clear();
    if rack.modules.len() < before {
        Outcome::ChainChanged
    } else {
        Outcome::Nothing
    }
}

/// An edit [`hold_removal`] held back, for the app to ask `Delete automation?` and make it on the answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    /// The channel's index.
    pub channel: usize,
    /// The channel as the edit leaves it.
    pub after: Channel,
    /// The modules a rack preset's load skipped: its `Skipped N incompatible module(s)` shows once the edit is made.
    pub skipped: usize,
}

/// Puts `channel` back as it was (`before`) when an edit removed modules that its automation lanes target, and
/// returns the edited channel: the app asks `Delete automation?` first. `None` leaves the edit.
pub fn hold_removal(channel: &mut Channel, before: Channel) -> Option<Channel> {
    let gone = |id: i32| before.rack.get(id).is_some() && channel.rack.get(id).is_none();
    let automated = (before.lanes.iter()).any(|l| l.target.is_some_and(|t| gone(t.instance_id)));
    automated.then(|| std::mem::replace(channel, before))
}

/// Adds module `type_id`, picked in the Modules browser, at `at` (what [`RackActions::open_browser`] asked for), with
/// its defaults and a fresh instance id. The chain always changes: the engine needs the song again, or it drops the
/// new module's param edits.
pub fn insert(rack: &mut Rack, type_id: u16, at: InsertAt) -> Outcome {
    add_module(rack, type_id, at);
    Outcome::ChainChanged
}

/// Loads the rack preset `modules`, in file order, into `channel`'s rack, each with a fresh instance id.
/// - Without `at` (`Load Rack preset`, a new Rack channel) they replace the rack's modules, and the preset's
///   instruments the channel's, which stay when the preset has none. Each goes where `Add Module` puts it; an
///   instrument goes under the note effects and the instruments already there, above any effect.
/// - With `at` they go where [`paste`] puts the same modules: from `+` appended at the bottom, else at `at`, in file
///   order.
///
/// A module is skipped by the rule `Paste` follows ([`attaches`]): a module type this app does not know, and an
/// instrument (a plugin instrument too) where the channel does not take one ([`takes_instruments`]: Master, Effect
/// Track, audio, Drums), as the browser's SYNTH rows do; a channel that does takes all the instruments, beside the ones it has. Returns whether the chain changed (never when
/// every module is skipped, or there are none) and how many modules were skipped. [`load_rack_into`] also names the
/// channel after the instrument taken.
pub(crate) fn load_rack(
    channel: &mut Channel,
    modules: &[ModuleInstance],
    at: Option<InsertAt>,
) -> (Outcome, usize) {
    let room = takes_instruments(channel);
    let skipped = modules.iter().filter(|m| !attaches(m, room)).count();
    if let Some(at) = at {
        return (paste(channel, modules, at), skipped);
    }
    if skipped == modules.len() {
        return (Outcome::Nothing, skipped);
    }
    let is_instrument = |m: &ModuleInstance| is_instrument_type(m.type_id);
    let takes = room && modules.iter().any(is_instrument);
    let rack = &mut channel.rack;
    rack.modules.retain(|m| is_instrument(m) && !takes);
    let note =
        |m: &ModuleInstance| module_spec(m.type_id).is_some_and(|s| s.role == Role::NoteEffect);
    let mut ids = Vec::with_capacity(modules.len());
    for module in modules {
        if !attaches(module, room) {
            ids.push(None);
            continue;
        }
        let here = if is_instrument(module) {
            // Under the instruments there, else under the note effects, above any effect.
            let last = rack.modules.iter().rfind(|m| is_instrument(m));
            let first = rack.modules.iter().find(|m| !note(m));
            match (last, first) {
                (Some(m), _) => InsertAt::Below(m.instance_id),
                (None, Some(m)) => InsertAt::Above(m.instance_id),
                (None, None) => InsertAt::End,
            }
        } else {
            InsertAt::End
        };
        ids.push(Some(paste_module(rack, module, here)));
    }
    // Its FX Chains hold what they held in the preset (0.0.39).
    rack.hold_batch(modules, &ids);
    (Outcome::ChainChanged, skipped)
}

/// [`load_rack`] into channel `index` of `song`; the instrument it takes, if any, names the channel
/// ([`name_song_channel`]): its preset, or none while it is at its defaults (`Default`).
pub fn load_rack_into(
    song: &mut Song,
    index: usize,
    modules: &[ModuleInstance],
    at: Option<InsertAt>,
) -> (Outcome, usize) {
    let Some(ch) = song.channels.get_mut(index) else {
        return (Outcome::Nothing, 0);
    };
    let last = ch.rack.last_instance_id;
    let loaded = load_rack(ch, modules, at);
    let taken =
        (ch.rack.modules.iter()).find(|m| m.instance_id > last && is_instrument_type(m.type_id));
    if let Some(module) = taken {
        let preset = match module.file.preset_name.as_str() {
            "Default" => String::new(),
            name => name.to_owned(),
        };
        name_song_channel(song, index, preset);
    }
    loaded
}

/// [`name_channel`] for channel `index` of `song`, whose other channels' names are taken.
pub fn name_song_channel(song: &mut Song, index: usize, preset: String) {
    if index >= song.channels.len() {
        return;
    }
    let (before, rest) = song.channels.split_at_mut(index);
    let (ch, after) = rest.split_first_mut().expect("index is in range");
    let taken = |name: &str| before.iter().chain(after.iter()).any(|c| c.name == name);
    name_channel(ch, preset, &taken);
}

/// An instrument's preset (`preset`, "" for `Default`) is the channel's (in its `CHHD`), and so is its
/// name while it is the automatic one: a preset's name takes the place of a name no one typed (two channels may both
/// be named after one preset), and `Default` gives the writer's base name back to a name that came from the preset it
/// replaces, unless another channel has that name (`taken`): new channels are numbered `<label> N`, not by id. The name
/// then stays, and a save writes it as the custom name.
pub fn name_channel(ch: &mut Channel, preset: String, taken: &dyn Fn(&str) -> bool) {
    let automatic = match preset.as_str() {
        "" => named(ch, &ch.file.preset_name),
        _ => {
            let read = ch.file.names.0.as_ref().map(|(base, _)| base.as_str());
            let autos = [ch.file.preset_name.as_str(), ch.kind.label()];
            autos.into_iter().chain(read).any(|auto| named(ch, auto))
        }
    };
    let name = match preset.as_str() {
        "" => Some(base_name(ch)).filter(|base| !taken(base)),
        name => Some(name.to_owned()),
    };
    if let Some(name) = name.filter(|_| automatic) {
        ch.name = name;
    }
    ch.file.preset_name = preset;
}

/// The Instruments picker's channel name: the preset's name, or `<instrument> <channel id>` for an empty or `Default`
/// one, while the channel's name is an automatic one: its kind's label (`Instrument`, so the first pick renames it),
/// the last preset's, the base name read, or a name this rule gave. The preset's name is the channel's
/// ([`name_channel`]).
pub fn name_instrument_channel(song: &mut Song, index: usize, preset: &str, instrument: &str) {
    let Some(ch) = song.channels.get_mut(index) else {
        return;
    };
    let preset = match preset {
        "Default" => "",
        name => name,
    };
    let given: Vec<String> = (SynthKind::ALL.iter())
        .map(|k| format!("{} {}", k.label(), ch.id))
        .collect();
    let read = ch.file.names.0.as_ref().map(|(base, _)| base.as_str());
    let autos = [ch.kind.label(), ch.file.preset_name.as_str()].into_iter();
    let automatic =
        (autos.chain(read).chain(given.iter().map(String::as_str))).any(|a| named(ch, a));
    if automatic {
        ch.name = match preset {
            "" => format!("{instrument} {}", ch.id),
            name => name.to_owned(),
        };
    }
    ch.file.preset_name = preset.to_owned();
}

/// The base name a save writes (`flm::write`, `CHHD` vstr32 #1): the one read, else `<Kind> <id>`.
fn base_name(ch: &Channel) -> String {
    match &ch.file.names.0 {
        Some((base, _)) => base.clone(),
        None => format!("{} {}", ch.kind.base_label(), ch.id),
    }
}

/// Whether `ch`'s name is `auto`, or `auto` numbered as a new or cloned channel's is (`Synth 2`), and not a custom name
/// the file says the user typed (the `CHHD` custom name, set only on a rename).
// ponytail: nothing records a rename made in this app, so a typed name that matches `auto` counts as automatic.
fn named(ch: &Channel, auto: &str) -> bool {
    let name = ch.name.as_str();
    let unnumbered = (name.rsplit_once(' '))
        .filter(|(_, n)| n.parse::<u32>().is_ok())
        .map_or(name, |(head, _)| head);
    let typed =
        (ch.file.names.0.as_ref()).is_some_and(|(_, custom)| !custom.is_empty() && custom == name);
    !typed && !auto.is_empty() && (auto == name || auto == unnumbered)
}

/// The Modules browser's `Paste` of `clipboard` into `channel`'s rack at `at`: every compatible clipboard module goes
/// in, in clipboard order, as a new module with a fresh id and its copied settings: from the rack's add-module `+`,
/// appended at the bottom; from `Insert above` / `Insert below`, at that position; from `Replace`, in place of that
/// module, which is deleted. Instrument modules go only into a channel whose primary lane is a notes lane (not drum and
/// audio channels); a module type this app does not know is skipped ([`attaches`]).
///
/// Each module after the first goes below the one before, and the bottom is the bottom for a note effect too (a pick
/// goes up to the note effects instead). With nothing compatible it returns [`Outcome::Nothing`] and the rack is as it
/// was, a `Replace`'s module included: the caller flashes `Cannot paste module`.
pub fn paste(channel: &mut Channel, clipboard: &[ModuleInstance], at: InsertAt) -> Outcome {
    let notes = takes_instruments(channel);
    let rack = &mut channel.rack;
    // From `+`, at the bottom, in no FX Chain: the chains as they are hold the same effects after it.
    let appended = (at == InsertAt::End).then(|| rack.chains_held());
    let mut at = match (at, rack.modules.last()) {
        (InsertAt::End, Some(last)) => InsertAt::After(last.instance_id),
        _ => at,
    };
    let mut outcome = Outcome::Nothing;
    // Each module's new id, for the FX Chains among them to hold what they held (0.0.39).
    let mut ids = Vec::with_capacity(clipboard.len());
    for module in clipboard {
        if !attaches(module, notes) {
            ids.push(None);
            continue;
        }
        let id = paste_module(rack, module, at);
        ids.push(Some(id));
        at = InsertAt::After(id);
        outcome = Outcome::ChainChanged;
    }
    if let Some(held) = appended {
        rack.rehold(&held);
    }
    rack.hold_batch(clipboard, &ids);
    outcome
}

/// Whether `channel` takes instrument modules: only a channel whose primary lane is a notes lane does (not drum and
/// audio channels), with no limit on how many a rack holds. [`paste`] follows it, and so do the Modules browser's SYNTH
/// rows and a rack preset's load ([`load_rack`]).
pub fn takes_instruments(channel: &Channel) -> bool {
    (channel.lanes.first()).is_some_and(|l| l.kind == LaneKind::Notes)
}

/// What `channel`'s rack takes from the Modules browser: instruments and note effects where it
/// [takes instruments](takes_instruments); note effects where its primary lane is a drum lane (issue #40:
/// its hits pass them); else effects only.
pub fn takes(channel: &Channel) -> Takes {
    match channel.lanes.first().map(|l| l.kind) {
        Some(LaneKind::Notes) => Takes::Instruments,
        Some(LaneKind::Drums) => Takes::NoteEffects,
        _ => Takes::Effects,
    }
}

/// Whether a channel takes `module`, the one routine `Paste` and a rack preset's load share: a module type this app
/// does not know (an id above 52 that is none of Honeydew's own: plugins, Lemon Studio's effects, the Dynamic EQ …)
/// is skipped, and an instrument ([`is_instrument_type`]) goes only where `notes` (the channel
/// [takes instruments](takes_instruments)).
fn attaches(module: &ModuleInstance, notes: bool) -> bool {
    let t = module.type_id;
    let known = t <= 52 || module_spec(t).is_some();
    known && (notes || !is_instrument_type(t))
}

/// Whether module type `type_id` is an instrument: one of the synths, Honeydew's own, or a plugin instrument
/// (Lemon Studio's built-in samplers and synths among them).
pub(crate) fn is_instrument_type(type_id: u16) -> bool {
    instrument(type_id).is_some()
        || type_id == crate::song::plugin::PLUGIN_INSTRUMENT
        || own_instrument(type_id)
}

/// The modules an FX Chain holds ([`honeydew_audio::fx_chain`]), as the engine runs them, in each rack (the channel's
/// own, each drum pad's): a chain in a chain among them ([`Rack::chains_held`]).
pub(crate) fn chained(rack: &Rack) -> Vec<i32> {
    let mut held = Vec::new();
    for (_, members) in rack.chains_held() {
        for id in members {
            if !held.contains(&id) {
                held.push(id);
            }
        }
    }
    // The MIDI nodes a Patcher wires (its instruments and note effects) are its own, not the rack's.
    let chains = rack
        .modules
        .iter()
        .filter(|m| m.type_id == honeydew_audio::fx_chain::FX_CHAIN);
    for module in chains {
        let edges = crate::song::fx_chains::midi_graph(module.file.custom_data.as_deref());
        // Its MIDI nodes, wired or not yet: they are the Patcher's own, not the rack's.
        let added = crate::song::fx_chains::midi_nodes(rack, module.instance_id);
        let wired = edges.iter().flat_map(|e| [e.from, e.to]);
        for id in wired.filter(|id| *id > 0).chain(added) {
            if !held.contains(&id) {
                held.push(id);
            }
        }
    }
    held
}

/// Whether module type `type_id` is one of Honeydew's own instruments (the Wavetable, MIDI Out).
pub(crate) fn own_instrument(type_id: u16) -> bool {
    (crate::params::OWN_MODULES.iter()).any(|m| m.id == type_id && m.role == Role::Instrument)
}

/// `modules` of the channel with id `channel_id` as they are now: a plugin module's state is its running plugin's
/// (the song's copy is brought up to date only at a save), so a copy or a rack preset keeps what the plugin holds now,
/// its samples among it.
pub(crate) fn with_live_states(
    channel_id: i32,
    mut modules: Vec<ModuleInstance>,
) -> Vec<ModuleInstance> {
    for module in &mut modules {
        let id = module.instance_id;
        if let Some(plugin) = module.file.plugin.as_deref_mut()
            && let Some(state) = crate::plugins::live_state(channel_id, id)
        {
            plugin.state = state.into();
        }
    }
    modules
}

/// The ≡ menu of a card of module type `type_id`, two columns, every item enabled. An instrument's adds `Set Range`
/// (`Set First Note` on a Slicer) at the foot of the first column, and under it `Set Full Range` while its key range is
/// not `full` (never on a Slicer); a module that takes a key (`keyed`) adds `Sidechain` there.
fn card_menu(minimized: bool, type_id: u16, full: bool, keyed: bool) -> Vec<PopupItem<CardAction>> {
    use CardAction::*;
    let minimize = if minimized { "Maximize" } else { "Minimize" };
    let (set_range, full_range) = match instrument(type_id) {
        Some(SynthKind::Slicer) => (Some((SetRange, 0, 4, "Set First Note")), None),
        Some(_) => (
            Some((SetRange, 0, 4, "Set Range")),
            (!full).then_some((SetFullRange, 0, 5, "Set Full Range")),
        ),
        None if keyed => (Some((Sidechain, 0, 4, "Sidechain")), None),
        None => (None, None),
    };
    [
        (Minimize, 0, 0, minimize),
        (SavePreset, 0, 1, "Save preset"),
        (MoveUp, 0, 2, "Move up"),
        (MoveDown, 0, 3, "Move down"),
        (Copy, 1, 0, "Copy"),
        (InsertAbove, 1, 1, "Insert above"),
        (InsertBelow, 1, 2, "Insert below"),
        (Replace, 1, 3, "Replace"),
        (Delete, 1, 4, "Delete"),
        (Float, 1, 5, "Float"),
        (Cut, 1, 6, "Cut"),
    ]
    .into_iter()
    .chain(set_range)
    .chain(full_range)
    // A plugin module saves its plugin's state as a plugin preset ([`crate::plugins::presets`]).
    .map(|(action, col, row, label)| PopupItem::new(action, col, row, label))
    .collect()
}

/// A Modulator's ≡ menu items after [`card_menu`]'s, under `Sidechain`: `Modulate recent control`, enabled while there
/// is a recent control, which adds it to the targets (0.0.25: several, all at the one Amount), then `Clear` (0.0.30),
/// enabled while it has `targets` ([`modulation_names`]), which opens their dropdown in the menu's place, as `Sidechain`
/// does ([`RackPanel::clear_menu`]). A `controller` plugin's (0.4.9: its output drives the param,
/// `audio_engine::modulation`), which has no `Sidechain`, are `Link recent control` and the `Clear` there.
fn modulator_menu(
    recent: bool,
    targets: &[String],
    controller: bool,
) -> Vec<PopupItem<CardAction>> {
    let item = |action, row, label: &'static str, enabled: bool| PopupItem {
        disabled: !enabled,
        ..PopupItem::new(action, 0, row, label)
    };
    let (row, link) = match controller {
        true => (4, "Link recent control"),
        false => (5, "Modulate recent control"),
    };
    vec![
        item(CardAction::Modulate, row, link, recent),
        item(CardAction::ClearMenu, row + 1, "Clear", !targets.is_empty()),
    ]
}

/// What a Modulator's `Clear` dropdown clears ([`RackPanel::clear_menu`]): every target, or its `k`th.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearPick {
    All,
    One(usize),
}

/// What a `Clear` dropdown's item of `pick` reads, for `targets` ([`modulation_names`]): `Clear all`, or `Clear
/// <channel> · <param>` (`Clear target` for one whose param is gone).
fn clear_label(pick: ClearPick, targets: &[String]) -> String {
    match pick {
        ClearPick::All => "Clear all".to_owned(),
        ClearPick::One(k) => match targets.get(k).and_then(|n| n.strip_prefix("» ")) {
            Some(name) => format!("Clear {name}"),
            None => "Clear target".to_owned(),
        },
    }
}

/// A Modulator's `Clear` dropdown (0.0.30): `Clear all`, then a clear for each of its `targets`, in their order.
fn clear_items(targets: &[String]) -> Vec<PopupItem<ClearPick>> {
    let picks = std::iter::once(ClearPick::All).chain((0..targets.len()).map(ClearPick::One));
    (picks.enumerate())
        .map(|(row, pick)| PopupItem::new(pick, 0, row, clear_label(pick, targets)))
        .collect()
}

/// The question a `Clear` dropdown's pick asks first: its line, then `Clear` (`true`) and `Cancel`.
fn clear_question(pick: ClearPick, targets: &[String]) -> Vec<PopupItem<bool>> {
    let line = match pick {
        ClearPick::All => "Clear all targets?".to_owned(),
        ClearPick::One(_) => format!("{}?", clear_label(pick, targets)),
    };
    vec![
        PopupItem::header(0, 0, line),
        PopupItem::new(true, 0, 1, "Clear"),
        PopupItem::new(false, 0, 2, "Cancel"),
    ]
}

/// The Modulator `modulator` of a channel whose targets are `modulations` stops driving all of them (0.0.30); whether
/// it drove any.
pub fn clear_all(modulations: &mut Vec<Modulation>, modulator: i32) -> bool {
    let before = modulations.len();
    modulations.retain(|m| m.modulator != modulator);
    modulations.len() != before
}

/// A DW Sampler's ≡ menu item after [`card_menu`]'s, under `Set Range` (and `Set Full Range` while it shows):
/// `New from samples…`, the instrument builder, which picks files with the desktop's dialogs. None elsewhere.
fn builder_item(full: bool) -> Option<PopupItem<CardAction>> {
    let row = if full { 5 } else { 6 };
    let label = "New from samples…";
    let desktop = cfg!(not(any(target_arch = "wasm32", mobile)));
    desktop.then(|| PopupItem::new(CardAction::NewFromSamples, 0, row, label))
}

/// The Modulator `modulator` of a channel whose targets are `modulations` drives `to` (a channel id and a param) too,
/// besides its other targets (0.0.25); whether that changed them (not when it drives it already).
pub fn add_target(
    modulations: &mut Vec<Modulation>,
    modulator: i32,
    (channel, target): (i32, AutomationTarget),
) -> bool {
    let added = Modulation {
        modulator,
        channel,
        target,
    };
    let new = !modulations.contains(&added);
    if new {
        modulations.push(added);
    }
    new
}

/// The Modulator `modulator` of a channel whose targets are `modulations` stops driving its `k`th target, in their
/// order; whether there was one.
pub fn clear_target(modulations: &mut Vec<Modulation>, modulator: i32, k: usize) -> bool {
    let at = (modulations.iter().enumerate())
        .filter(|(_, m)| m.modulator == modulator)
        .nth(k)
        .map(|(at, _)| at);
    at.map(|at| modulations.remove(at)).is_some()
}

/// The names of the targets of channel `channel`'s Modulators, by their instance id, every one in order:
/// `» <channel> · <param>`, empty for one whose target is gone.
pub fn modulation_names(song: &Song, channel: usize) -> Vec<(i32, String)> {
    let Some(ch) = song.channels.get(channel) else {
        return Vec::new();
    };
    let name = |m: &Modulation| {
        let index = song.channels.iter().position(|c| c.id == m.channel)?;
        let label = song.automation_label(index, m.target)?;
        Some(format!("» {} · {label}", song.channels[index].name))
    };
    (ch.file.modulations.iter())
        .map(|m| (m.modulator, name(m).unwrap_or_default()))
        .collect()
}

/// Whether `module`'s key range is the full 0–127.
fn full_range(module: &ModuleInstance) -> bool {
    (module.file.key_low, module.file.key_high) == (0, 127)
}

/// The key-learn of module `instance_id` on channel `channel` turned on or off, for the engine.
fn learn(channel: usize, instance_id: i32, on: bool) -> SettingChange {
    SettingChange {
        channel,
        instance_id,
        key: KEY_LEARN,
        value: if on { 1.0 } else { 0.0 },
    }
}

/// A channel a send can go to, as the host gives it ([`send_targets`]).
#[derive(Clone, Debug, PartialEq)]
pub struct SendTarget {
    /// Its channel id (`CHHD`@1080), which `SEND`@0 names.
    pub id: i32,
    pub name: String,
    /// `Add Send` offers it: the master or a send channel that sends nothing back to the rack's channel.
    pub offered: bool,
    /// A sidechain of the rack's modules may name it: not the master, and nothing of the rack's channel (its sends and
    /// sidechains) leads to it, which would close a cycle.
    pub key: bool,
    /// Its send bus (`RHED`@8): ≥ 1 on a send channel.
    pub bus: i32,
    /// A path of its sends reaches the master (the master itself does).
    pub to_master: bool,
    /// `Add MIDI Send` offers it: an instrument or drum channel whose MIDI sends, on or off, lead back to the rack's
    /// channel by no path.
    pub midi: bool,
    /// A drum channel's pads, (slot id, name): each may key a sidechain alone ([`ModuleInstance::key_pad`]), whatever
    /// the routing, as the pads play before any channel runs.
    pub pads: Vec<(u32, String)>,
}

/// A channel in the sidechain menu ([`RackPanel::key_menu`]): its id, its name, whether the whole of it may key, and
/// its pads (slot id, name), the names cut to fit ([`key_name`]).
type KeySource = (i32, String, bool, Vec<(u32, String)>);

/// A row of the sidechain menu ([`RackPanel::key_menu`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyRow {
    Off,
    /// A channel, by id: the whole of it, and for a drum channel its pads beside it.
    Channel(i32),
    /// One pad of a drum channel, by the channel's id and the pad's slot id.
    Pad(i32, u32),
}

/// A Sidechain menu row's label: a drum channel with pads to pick shows `›`, its pads opening beside it.
fn key_row_label(name: &str, pads: &[(u32, String)]) -> String {
    match pads.is_empty() {
        true => name.to_owned(),
        false => format!("{name} \u{203a}"),
    }
}

/// A sidechain pick: the source channel's id (`None` for `Off`) and the pad's slot id (`None` for the whole channel).
type KeyPick = (Option<i32>, Option<u32>);

/// The sidechain menu's pads dropdown: at most this many pads to a column, then the next column.
const KEY_PAD_ROWS: usize = 8;

/// The widest a Sidechain menu name is drawn, in U: a longer one is cut in its middle, keeping its last
/// [`KEY_NAME_TAIL`] characters, so the list and the pads dropdown fit side by side.
const KEY_NAME_W: f32 = 8.0;

/// The characters a cut Sidechain menu name keeps of its end.
const KEY_NAME_TAIL: usize = 7;

/// `name` as the Sidechain menu draws it: at most [`KEY_NAME_W`] wide, cut in its middle past that.
fn key_name(painter: &Painter, name: &str, m: &Metrics) -> String {
    widgets::truncated_text(
        painter,
        name,
        popup::item_font(m),
        m.u(KEY_NAME_W),
        KEY_NAME_TAIL,
    )
}

/// The Sidechain pads dropdown's items: drum channel `source`'s `pads` (slot id, name, already cut to fit) from the top
/// down, [`KEY_PAD_ROWS`] to a column, each a pick ([`popup::picks`]), the `current` one shown current.
fn key_pad_items(source: i32, pads: &[(u32, String)], current: KeyRow) -> Vec<PopupItem<KeyRow>> {
    let mut items: Vec<_> = (pads.iter().enumerate())
        .map(|(i, (pad, label))| PopupItem {
            current: current == KeyRow::Pad(source, *pad),
            ..PopupItem::new(
                KeyRow::Pad(source, *pad),
                i / KEY_PAD_ROWS,
                i % KEY_PAD_ROWS,
                label.clone(),
            )
        })
        .collect();
    popup::picks(&mut items);
    items
}

/// Where the Sidechain list (at `list`) and its pads dropdown (`pads` in size) go inside `bounds`, side by side and
/// never over each other: how far the list moves across, and the dropdown's top-left. The dropdown goes right of the
/// list where it fits, else left of it, else the list moves left until both fit (the dropdown at its right). The
/// dropdown's top is the list's.
pub(crate) fn key_layout(list: Rect, pads: Vec2, bounds: Rect) -> (f32, Pos2) {
    if list.right() + pads.x <= bounds.right() {
        (0.0, list.right_top())
    } else if list.left() - pads.x >= bounds.left() {
        (0.0, pos2(list.left() - pads.x, list.top()))
    } else {
        let left = (bounds.right() - pads.x - list.width()).max(bounds.left());
        (left - list.left(), pos2(left + list.width(), list.top()))
    }
}

/// The Sidechain pads dropdown `items` of popup `menu`, its top-left at `min` inside `bounds`, over the list. Returns
/// the pad tapped and whether a tap (or Escape) landed outside it, which the caller resolves: on the list it acts
/// there, anywhere else it closes both.
fn key_pads_menu(
    ctx: &eframe::egui::Context,
    cx: &UiCtx,
    menu: Id,
    (min, bounds): (Pos2, Rect),
    items: &[PopupItem<KeyRow>],
) -> (Option<KeyRow>, bool) {
    let size = popup::popup_rect(ctx, items, bounds.center(), bounds, cx.m).size();
    let id = menu.with("pads");
    let r = popup::show(ctx, id, min + size / 2.0, bounds, items, cx);
    // Over the list and the list's blocker, so a tap on the list's place is outside the dropdown.
    popup::raise(ctx, id);
    (r.selected, r.close)
}

/// A drum channel's pads as a sidechain menu offers them: (slot id, name).
fn key_pads(channel: &Channel) -> Vec<(u32, String)> {
    let slots = channel.drum_kit.iter().flat_map(|kit| &kit.slots);
    slots
        .map(|slot| (slot.file.id, slot.display_name().to_owned()))
        .collect()
}

/// What channel `channel`'s sends can name: every other channel of `song`, in song order. `Add Send` offers each send
/// channel by its name, and the master too (it can come back after its send was removed, and the menu has no other
/// way); a channel whose sends or sidechains lead back to `channel` is not offered, nor as a sidechain source one that
/// `channel`'s lead to, nor as a MIDI send target one whose MIDI sends lead back to it, so the app never makes a cycle.
pub fn send_targets(song: &Song, channel: usize) -> Vec<SendTarget> {
    let Some(this) = song.channels.get(channel) else {
        return Vec::new();
    };
    // Each sidechain: (its source's id, its module's channel's id).
    let keys: Vec<(i32, i32)> = (song.channels.iter())
        .flat_map(|c| (c.rack.modules.iter()).filter_map(move |m| Some((m.key_source()?, c.id))))
        .collect();
    // Whether a path of sends, with `keyed` of sidechains too, leads from channel id `from` to `to`.
    let reaches = |from: i32, to: i32, keyed: bool| {
        let (mut seen, mut stack) = (Vec::new(), vec![from]);
        while let Some(id) = stack.pop() {
            if id == to {
                return true;
            }
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            let c = song.channels.iter().find(|c| c.id == id);
            stack.extend(
                c.into_iter()
                    .flat_map(|c| &c.file.sends)
                    .map(|s| s.target_channel_id),
            );
            let keyed = keys.iter().filter(|&&(source, _)| keyed && source == id);
            stack.extend(keyed.map(|&(_, channel)| channel));
        }
        false
    };
    // Whether a path of MIDI sends leads from channel id `from` to `to`.
    let midi_reaches = |from: i32, to: i32| {
        let (mut seen, mut stack) = (Vec::new(), vec![from]);
        while let Some(id) = stack.pop() {
            if id == to {
                return true;
            }
            if !seen.contains(&id) {
                seen.push(id);
                let c = song.channels.iter().find(|c| c.id == id);
                let sends = c.into_iter().flat_map(|c| &c.file.midi_sends);
                stack.extend(sends.map(|s| s.target_channel_id));
            }
        }
        false
    };
    (song.channels.iter().enumerate())
        .filter(|&(index, _)| index != channel)
        .map(|(index, c)| SendTarget {
            id: c.id,
            name: c.name.clone(),
            offered: (index == 0 || c.kind == ChannelKind::EffectTrack)
                && !reaches(c.id, this.id, true),
            key: index != 0 && !reaches(this.id, c.id, true),
            bus: c.bus_id,
            to_master: reaches(c.id, 0, false),
            midi: c.kind.plays_notes() && !midi_reaches(c.id, this.id),
            pads: key_pads(c),
        })
        .collect()
}

/// Whether `channel` no longer routes to the master: none of its sends goes there, directly or through `targets`.
pub fn disconnected(channel: &Channel, targets: &[SendTarget]) -> bool {
    !(channel.file.sends.iter()).any(|s| {
        s.target_channel_id == 0
            || (targets.iter()).any(|t| t.id == s.target_channel_id && t.to_master)
    })
}

/// `Create FX Channel` from channel `channel`'s rack ([`RackActions::create_send`]): a new send channel at the end of
/// `song`, and channel `channel`'s send `at` goes to it (`at` past the last send: a new send, at the defaults). Returns
/// the new channel's index; `None` once the channel ids are used up, or for no such channel.
pub fn create_send(song: &mut Song, channel: usize, at: usize) -> Option<usize> {
    if channel >= song.channels.len() {
        return None;
    }
    let new = song.insert_channel(song.channels.len(), ChannelKind::EffectTrack)?;
    let id = song.channels[new].id;
    let buses = song.send_buses();
    let ch = &mut song.channels[channel];
    match ch.file.sends.get_mut(at) {
        Some(send) => send.target_channel_id = id,
        None => ch.file.sends.push(SendState {
            target_channel_id: id,
            ..SendState::default()
        }),
    }
    ch.output_bus = output_bus(&ch.file.sends, &buses);
    Some(new)
}

/// `Create FX Channel` from drum pad `pad`'s SENDS (by slot id, [`RackActions::create_pad_send`]): as [`create_send`],
/// the pad's send `at` goes to the new send channel.
pub fn create_pad_send(song: &mut Song, channel: usize, pad: u32, at: usize) -> Option<usize> {
    slot_mut(song.channels.get_mut(channel)?, pad)?;
    let new = song.insert_channel(song.channels.len(), ChannelKind::EffectTrack)?;
    let id = song.channels[new].id;
    let sends = &mut slot_mut(&mut song.channels[channel], pad)?.file.sends;
    match sends.get_mut(at) {
        Some(send) => send.target_channel_id = id,
        None => sends.push(SendState {
            target_channel_id: id,
            ..SendState::default()
        }),
    }
    Some(new)
}

/// The slot with id `id` of `channel`'s kit.
fn slot_mut(channel: &mut Channel, id: u32) -> Option<&mut crate::song::SamplerSlot> {
    (channel.drum_kit.as_mut()?.slots.iter_mut()).find(|s| s.file.id == id)
}

/// The sends a rack's SENDS edit, audio and MIDI: drum pad `pad`'s (by slot id; `None` without that slot), else the
/// channel's.
fn send_lists(
    pad: Option<u32>,
    channel: &mut Channel,
) -> Option<(&mut Vec<SendState>, &mut Vec<MidiSend>)> {
    match pad {
        Some(id) => slot_mut(channel, id).map(|s| (&mut s.file.sends, &mut s.file.midi_sends)),
        None => Some((&mut channel.file.sends, &mut channel.file.midi_sends)),
    }
}

/// An item of the send-target menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SendPick {
    Target(i32),
    Create,
}

/// The items of the rack ≡ menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RackItem {
    LoadDrumset,
    LoadPreset,
    SavePreset,
    CopyRack,
    ClearRack,
    MinimizeAll,
    MaximizeAll,
}

/// The rack ≡ menu, one column. `Load Drumset` is only there for a drums channel. `Save Rack preset` is disabled
/// while the rack is `empty`: a preset of nothing. `Copy Rack` copies an empty rack too: nothing, which `Paste` then
/// flashes.
fn rack_menu(drums: bool, empty: bool) -> Vec<PopupItem<RackItem>> {
    use RackItem::*;
    [
        (LoadDrumset, "Load Drumset"),
        (LoadPreset, "Load Rack preset"),
        (SavePreset, "Save Rack preset"),
        (CopyRack, "Copy Rack"),
        (ClearRack, "Clear Rack"),
        (MinimizeAll, "Minimize all"),
        (MaximizeAll, "Maximize all"),
    ]
    .into_iter()
    .filter(|&(item, _)| drums || item != LoadDrumset)
    .enumerate()
    .map(|(row, (item, label))| PopupItem {
        disabled: item == SavePreset && empty,
        ..PopupItem::new(item, 0, row, label)
    })
    .collect()
}

/// A param edit, already written to the song: send it to the engine as [`ParamChange::command`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamChange {
    /// The channel's index in the song.
    pub channel: usize,
    pub instance_id: i32,
    /// The module param (0 is Enable), or −1, −2, −3 for Post Gain, Mix and Wet Pan.
    pub index: i32,
    pub value: f32,
}

impl ParamChange {
    pub fn command<R>(self) -> AudioCommand<R> {
        AudioCommand::SetParam {
            channel: self.channel,
            instance_id: self.instance_id,
            index: self.index,
            value: self.value,
        }
    }
}

/// A module setting edit (a control without a param, by its panel `#n`): send it to the engine as
/// [`SettingChange::command`], so the setting sounds without a rebuild (engine-notes item 12).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettingChange {
    /// The channel's index in the song.
    pub channel: usize,
    pub instance_id: i32,
    pub key: u32,
    pub value: f32,
}

impl SettingChange {
    pub fn command<R>(self) -> AudioCommand<R> {
        AudioCommand::SetSetting {
            channel: self.channel,
            instance_id: self.instance_id,
            key: self.key,
            value: self.value,
        }
    }
}

/// What the app must do after a pass of [`RackPanel::show`]. egui may run a frame in several passes: act on every
/// pass's actions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RackActions {
    /// A card's `Float`: its module (instance id) opens in a floating window (0.0.25).
    pub float: Option<i32>,
    /// The group view's request (0.0.26, [`GroupAction`]).
    pub group: Option<GroupAction>,
    /// Param edits of this pass, in order.
    pub params: Vec<ParamChange>,
    /// MIDI CC moves of this pass (channel params 7 + n, instance 0): a SoundFont Player's SFZ controls. The song keeps
    /// none, so they are no edit: send them to the engine.
    pub ccs: Vec<ParamChange>,
    /// The rack's chain changed (a module moved or was deleted, the rack cleared), or a note-effect edit or an edit of
    /// a setting the engine reads at build ended (note-effect events, the DW Sampler's zones and the Slicer's slices
    /// are prepared ahead of playback): build a new engine from the song and send `ReplaceSong`.
    pub replace_song: bool,
    /// Cards were minimized or maximized: the song changed, with nothing for the audio.
    pub minimized: bool,
    /// A card's settings changed its module's `CSTM`: the song changed. The audio gets the edits as
    /// [`Self::setting_changes`].
    pub settings: bool,
    /// Setting edits of this pass (the panel's hook's included), each module's in key order.
    pub setting_changes: Vec<SettingChange>,
    /// Open the Modules browser to insert a module there. Adding the picked module changes the chain: the engine
    /// needs the song again then too.
    pub open_browser: Option<InsertAt>,
    /// Open this FX Chain's dedicated Patcher page.
    pub open_patcher: Option<i32>,
    /// A card's `Copy` (its module) or the rack's `Copy Rack` (every module, top to bottom): put these on the app
    /// clipboard in place of what it held, for the browser's `Paste`. Not a song edit.
    pub copy: Option<Vec<ModuleInstance>>,
    /// A card's `Save preset` or the rack's `Save Rack preset`: open the preset dialog on this. Not a song edit.
    pub preset: Option<PresetSource>,
    /// A card's preset button or the rack's `Load Rack preset`: open the preset picker to load into this.
    pub picker: Option<PresetTarget>,
    /// Issue #98 (Honeydew addition): a card's ◀ (−1) or ▶ (1), by instance id: load the previous or next preset of
    /// its module's folder ([`crate::ui::views::preset_picker::step_preset`]).
    pub step_preset: Option<(i32, i32)>,
    /// A SoundFont Player's `Patch` spinner with no patches to list (or the tap on its error): open the SoundFont picker
    /// for the module with this instance id.
    pub soundfont: Option<i32>,
    /// `Custom` picked in a 3x Osc oscillator's Shape menu (the Shape edit itself is in [`Self::params`]), a Slicer's
    /// `LOAD SAMPLE` or a tap on its waveform, or a Lemon plugin's editor asking for a file: open the sample picker for
    /// the module with this instance id.
    pub module_sample: Option<i32>,
    /// The Slicers whose Sensitivity changed, as [`Self::replace_song`] comes: a slice re-detect, which rewrites the
    /// current clip while the module's AUTO flag is on.
    pub redetect: Vec<i32>,
    /// A Slicer's momentary `AUTO` was pressed: rewrite the current clip with its slices now.
    pub auto_clip: Option<i32>,
    /// The close X, the collapse tab or the left margin was tapped: close the rack.
    pub close: bool,
    /// The `INPUT` menu opened: list the input devices into [`RackPanel::inputs`] for it.
    pub list_inputs: bool,
    /// An `INPUT` menu pick: the channel's input from now on (kept by the host).
    pub input: Option<Route>,
    /// A bound control was pressed, or its parameter menu picked `Add automation track`: the recent control.
    pub touch: Option<Touch>,
    /// A card's `Delete` on the module with this instance id, which automation lanes target: it is still there, for the
    /// app to ask `Delete automation?` and delete it on the answer.
    pub ask_delete: Option<i32>,
    /// `Clear Rack` removing modules that automation lanes target: the channel as it leaves it, held back
    /// ([`hold_removal`]) for the app to ask `Delete automation?` first.
    pub ask_remove: Option<Channel>,
    /// `Clear Rack` picked: the app asks `Clear this rack?` first and clears the rack on yes ([`clear_rack`]).
    pub ask_clear: bool,
    /// `Create FX Channel` in the send-target menu: make a new send channel and point the channel's send at this index
    /// to it, past the last one for a new send ([`create_send`]); a final song edit.
    pub create_send: Option<usize>,
    /// `Create FX Channel` in a drum pad's send-target menu: (its slot id, the send index), as [`Self::create_send`]
    /// ([`create_pad_send`]).
    pub create_pad_send: Option<(u32, usize)>,
    /// A DW Sampler's `New from samples…`: open the instrument builder for the module with this instance id.
    pub builder: Option<i32>,
    /// Issue #68: a Lemon card's full screen button: show the editor of the module with this instance id full screen.
    pub lemon_full: Option<i32>,
    /// A Lemon card's preset menu loaded a preset into its module ([`crate::plugins::load_preset`]): a param edit of the
    /// song, its new values already on the plugin.
    pub preset_loaded: bool,
}

/// A card's panel state, and its module's `CSTM` blob as the state last matched it: a card is seeded from the blob
/// when it is made and whenever the blob changed under it (an undo or redo
/// that brings its channel back, a pick, a song opened), and its settings edits are stored into it.
#[derive(Clone, Debug)]
struct Card {
    state: PanelState,
    cstm: Option<Vec<u8>>,
}

/// What one card's pass changed ([`RackPanel::card`]).
#[derive(Default)]
struct CardEdits {
    /// The params the user changed.
    changed: Vec<i32>,
    /// The module's `CSTM` changed.
    stored: bool,
    /// Its preset button was clicked.
    presets: bool,
    /// Issue #98: its ◀ (−1) or ▶ (1) was clicked; 0: neither.
    step: i32,
    /// What a SoundFont Player's patch selector asked for.
    press: Option<Press>,
    /// The MIDI CCs a SoundFont Player's SFZ controls sent, as (channel param, value).
    ccs: Vec<(i32, f32)>,
    /// A Slicer asked for a loop ([`slicer::asks_for_loop`]), or a Lemon plugin's editor for a file
    /// ([`lemon_card::wants_file`]).
    sample: bool,
    /// A Slicer's `AUTO` was pressed ([`slicer::auto_pressed`]).
    auto: bool,
    /// A Convolution Reverb's `SPACE` dropped its file ([`panels::convolution::clear_file`]).
    cleared: bool,
    /// The touch of a bound control.
    touch: Option<Touch>,
    /// The settings the engine gets, by key, in key order.
    sent: Vec<(u32, f32)>,
    /// The press on the module-name label: a long one holds the card to reorder it.
    header: gesture::Press,
    /// A double tap on the module-name label.
    double_tap: bool,
    /// The FX Chain card's name or Open button was tapped.
    open_patcher: bool,
    /// The page requested an engine rebuild for a graph edit.
    replace_song: bool,
    /// Issue #68: a Lemon card's full screen button was clicked.
    full: bool,
}

/// A card held to reorder it.
#[derive(Clone, Copy, Debug)]
struct Drag {
    /// Its module's instance id.
    id: i32,
    /// Where the press went down (points): the drag starts once the finger is more than 0.5 U from it vertically.
    origin: Pos2,
    /// The drag has started: each move event runs the step rule.
    started: bool,
    /// When it last stepped, and for how long after that the step rule's evaluations are dropped.
    stepped: Option<(f64, f64)>,
}

/// How many frames a kept rack scroll waits for the rack to grow to it ([`RackPanel::restore`]).
const RESTORE_FRAMES: u8 = 10;

/// One item of the Patcher's selection: an effect, or a wire from one node to another (`0` the input, `-1` the output).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PatchSel {
    Node(i32),
    Wire(i32, i32),
}

/// A Patcher selection action for the page to run: `op` is the floating row's label, `nodes` the selected effects and
/// `wires` the selected wires.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PatchRequest {
    pub op: &'static str,
    pub nodes: Vec<i32>,
    pub wires: Vec<(i32, i32)>,
}

/// Toggles `item` in the Patcher's selection.
fn toggle_selected(selection: &mut Vec<PatchSel>, item: PatchSel) {
    match selection.iter().position(|s| *s == item) {
        Some(at) => {
            selection.remove(at);
        }
        None => selection.push(item),
    }
}

/// Whether node `id` of `rack` is an audio effect a Patcher copies: not a nested FX Chain.
fn is_audio_effect(rack: &Rack, id: i32) -> bool {
    rack.get(id).is_some_and(|module| {
        module.type_id != honeydew_audio::fx_chain::FX_CHAIN
            && crate::song::fx_chains::audio_effect(module.type_id)
    })
}

/// The clipboard of a card's `Copy`: the module alone, or a Patcher with its effects and instruments, in rack order, so
/// that the paste brings its modules and their wires (`Rack::hold_batch` remaps them).
fn with_patcher_nodes(rack: &Rack, id: i32) -> Vec<ModuleInstance> {
    let Some(module) = rack.get(id) else {
        return Vec::new();
    };
    if module.type_id != honeydew_audio::fx_chain::FX_CHAIN {
        return vec![module.clone()];
    }
    let mut nodes = crate::song::fx_chains::patcher_nodes(rack, id);
    nodes.sort_by_key(|&node| rack.index_of(node));
    std::iter::once(id)
        .chain(nodes)
        .filter_map(|node| rack.get(node).cloned())
        .collect()
}

/// A Patcher paste onto the audio wire `wire`: the copied effects go in on it, between its two cards. Without copied
/// wires among them they go in series, in the order copied; with some, each copy with no wire in takes the wire's start
/// and each with no wire out its end.
fn paste_on_wire(
    rack: &mut Rack,
    chain: i32,
    modules: &[ModuleInstance],
    wires: &[(i32, i32)],
    wire: (i32, i32),
) {
    let mut edges = crate::song::fx_chains::audio_edges(rack, chain);
    let Some(at) = edges.iter().position(|edge| (edge.from, edge.to) == wire) else {
        return;
    };
    let (from, to) = (edges[at].from, edges[at].to);
    edges.remove(at);
    let ids: Vec<(i32, i32)> = modules
        .iter()
        .map(|module| {
            (
                module.instance_id,
                paste_module(rack, module, InsertAt::Into(chain)),
            )
        })
        .collect();
    let new_id = |old: i32| ids.iter().find(|(from, _)| *from == old).map(|(_, to)| *to);
    let inner: Vec<(i32, i32)> = wires
        .iter()
        .filter_map(|&(a, b)| Some((new_id(a)?, new_id(b)?)))
        .collect();
    let order: Vec<i32> = ids.iter().map(|&(_, new)| new).collect();
    if inner.is_empty() {
        let mut previous = from;
        for &id in &order {
            edges.push(honeydew_audio::fx_chain::FxEdge {
                from: previous,
                to: id,
            });
            previous = id;
        }
        edges.push(honeydew_audio::fx_chain::FxEdge { from: previous, to });
    } else {
        for &id in &order {
            if !inner.iter().any(|&(_, b)| b == id) {
                edges.push(honeydew_audio::fx_chain::FxEdge { from, to: id });
            }
            if !inner.iter().any(|&(a, _)| a == id) {
                edges.push(honeydew_audio::fx_chain::FxEdge { from: id, to });
            }
        }
        for &(a, b) in &inner {
            edges.push(honeydew_audio::fx_chain::FxEdge { from: a, to: b });
        }
    }
    crate::song::fx_chains::set_audio_edges(rack, chain, &edges);
}

/// A Patcher paste: its effects go in unwired, except the wires copied between them, so nothing joins the chain's
/// graph until the user wires it.
fn paste_graph(rack: &mut Rack, chain: i32, modules: &[ModuleInstance], wires: &[(i32, i32)]) {
    paste_graph_from(rack, chain, modules, wires, None);
}

/// [`paste_graph`], and with `from` (a port a wire was dragged from into empty canvas), each copy with no wire in from
/// the copies takes `from` as its input.
fn paste_graph_from(
    rack: &mut Rack,
    chain: i32,
    modules: &[ModuleInstance],
    wires: &[(i32, i32)],
    from: Option<i32>,
) {
    let ids: Vec<(i32, i32)> = modules
        .iter()
        .map(|module| {
            (
                module.instance_id,
                paste_module(rack, module, InsertAt::Into(chain)),
            )
        })
        .collect();
    let new_id = |old: i32| ids.iter().find(|(from, _)| *from == old).map(|(_, to)| *to);
    let mut audio = crate::song::fx_chains::audio_edges(rack, chain);
    let mut midi = crate::song::fx_chains::midi_graph(
        rack.get(chain).and_then(|m| m.file.custom_data.as_deref()),
    );
    for &(from, to) in wires {
        let (Some(a), Some(b)) = (new_id(from), new_id(to)) else {
            continue;
        };
        let type_id = rack.get(a).map_or(0, |module| module.type_id);
        let edges = if crate::song::fx_chains::is_midi_type(type_id) {
            &mut midi
        } else {
            &mut audio
        };
        edges.push(honeydew_audio::fx_chain::FxEdge { from: a, to: b });
    }
    if let Some(from) = from {
        let fed: Vec<i32> = wires.iter().filter_map(|&(_, to)| new_id(to)).collect();
        for &(_, new) in &ids {
            let midi = rack
                .get(new)
                .is_some_and(|m| crate::song::fx_chains::is_midi_type(m.type_id));
            if !fed.contains(&new) && !midi {
                audio.push(honeydew_audio::fx_chain::FxEdge { from, to: new });
            }
        }
    }
    crate::song::fx_chains::set_audio_edges(rack, chain, &audio);
    if let Some(module) = rack.get_mut(chain) {
        crate::song::fx_chains::store_midi_graph(&mut module.file.custom_data, &midi);
    }
}

/// The rack panel's own state: scrolling, the open menu or dialog, and each card's panel state.
#[derive(Debug, Default)]
pub struct RackPanel {
    /// The channel index last drawn. Instance ids repeat across channels (every instrument is id 2), so another
    /// channel's rack starts afresh: open menu or dialog. Panel states are kept, and so is each rack's scroll
    /// ([`Self::scrolls`]).
    channel: usize,
    /// How far the content is scrolled up, in points: past either end while a finger pulls it there, a card is held,
    /// or it springs back.
    scroll: f32,
    /// Its scroll controller: the touch, the fling, the spring.
    scroller: Scroller,
    /// Where each channel's rack was left scrolled, by channel index, kept across the racks shown in between (as the
    /// Modules browser keeps its list's): another channel's rack opens where it was left. Not saved.
    scrolls: HashMap<usize, f32>,
    /// A kept scroll being restored, with the frames left to wait for: a rack whose cards are not all measured yet
    /// (a Lemon card's editor) is shorter on its first frames, which would clamp the scroll short of it.
    restore: Option<(f32, u8)>,
    /// Each card's panel state (its settings and tab page), by channel index, instance id and module type, so a
    /// reused id of another type starts afresh.
    panels: HashMap<(usize, i32, u16), Card>,
    /// The open card menu: its card and the point it is centred on.
    card_menu: Option<(i32, Pos2)>,
    /// The open rack menu's centre.
    rack_menu: Option<Pos2>,
    /// The open Mix / Post Gain / Wet Pan dialog: its card and the icon centre it hangs from.
    dialog: Option<(i32, Pos2)>,
    /// The open `INPUT` menu's centre.
    input_menu: Option<Pos2>,
    /// The input devices for the open `INPUT` menu, and the channel's input among them: the host lists them when
    /// [`RackActions::list_inputs`] asks. `None` until then; the menu shows once they are there.
    pub inputs: Option<(Vec<InputDevice>, Option<InputChoice>)>,
    /// The input row's: the `Enable multitrack recording` setting (it shows the arm button), and the 25 ms peaks of the
    /// channel's input, newest first, for the level meter; `None` without an open input. The host sets them each frame.
    pub multitrack: bool,
    pub input_peaks: Option<[f32; METER_RINGS]>,
    /// The `Set middle C to C4` setting: the cards' app octave offset ([`panels::flag::OCTAVE_OFFSET`]). The host sets
    /// it each frame.
    pub middle_c_is_c4: bool,
    /// The frames the input row has been shown since the rack showed this channel ([`input_appear`]), and the last
    /// egui frame (`cumulative_frame_nr`) the rack was shown in: a gap is a rack opened again.
    input_frames: u32,
    shown_frame: u64,
    /// A note effect's param, Lemon Reverb's Room Size (`honeydew_audio::lemon::rebuilds`), or a setting the engine
    /// reads at build ([`settings::rebuilds`]), changed; once the pointer is up the engine needs the song again.
    note_edit: bool,
    /// The Slicers whose rebuild setting (Sensitivity) changed since the last [`RackActions::replace_song`].
    redetect: Vec<i32>,
    /// The pointer is over an overlay: the wheel is not the rack's. The host sets it each frame.
    pub covered: bool,
    /// How many channels or pads are selected together (0.0.25, [`crate::ui::multi_select`]): with any, the host shows
    /// the group view ([`Self::show_group`], 0.0.26). The host sets it each frame.
    pub multi: usize,
    /// The group view's open ≡ menu: its line's item index and where it opens.
    group_menu: Option<(usize, Pos2)>,
    /// The group view's scroll, in points (0.0.28: its added modules are full cards).
    group_scroll: f32,
    /// This frame's module meters, the output snapshot's, or `None` without a running stream: each card posts its
    /// module's meter and analysis for the panel's draws ([`panels::post_feed`]). The host sets it each frame.
    pub meters: Option<Vec<ModuleMeter>>,
    /// The patches of the SoundFonts the SoundFont Players name, as read: the host reads each one the first time a
    /// rack shows it ([`soundfont_player::wire`] shows one it has not read yet as loading).
    pub soundfonts: SoundFonts,
    /// The channels the rack's sends can name: the host sets it each frame ([`send_targets`]).
    pub targets: Vec<SendTarget>,
    /// The drum pad whose own rack shows, by name (the channel's rack holds it alone, [`crate::song::Song::split_rack`]):
    /// the header names it after the channel, and the channel's sends do not show. The host sets it each frame.
    pub pad: Option<String>,
    /// That drum pad's slot id (`LINk`@0): its SENDS show in place of the channel's. The host sets it with [`Self::pad`].
    pub pad_slot: Option<u32>,
    /// The recent control, by channel id, for a Modulator's `Modulate recent control`, and the names of the rack's
    /// Modulators' targets ([`modulation_names`]): the host sets them each frame.
    pub recent: Option<(i32, AutomationTarget)>,
    pub modulations: Vec<(i32, String)>,
    /// The key-learn of `Set Range` / `Set First Note`: the module's instance id, and the low key once played.
    learning: Option<(i32, Option<u8>)>,
    /// The keys played on the channel since the last pass ([`Self::key_played`]).
    played: Vec<u8>,
    /// The open send-target menu: the send it retargets (`None`: `Add Send`) and its centre.
    send_menu: Option<(Option<usize>, Pos2)>,
    /// The open `Add MIDI Send` menu's centre.
    midi_menu: Option<Pos2>,
    /// The open `OUT` menu's centre (a drum pad's SENDS).
    out_menu: Option<Pos2>,
    /// The open sidechain menu: its card and its centre ([`Self::key_menu`]).
    key_menu: Option<(i32, Pos2)>,
    /// A Modulator's open `Clear` dropdown: its card and its centre, and the pick it asks about ([`Self::clear_menu`]).
    clear_menu: Option<(i32, Pos2)>,
    clear_ask: Option<ClearPick>,
    /// The drum channel (its id) whose pads dropdown the open sidechain menu shows.
    key_drum: Option<i32>,
    /// The sidechain menu's row last tapped: a double tap closes the menu only on that same row.
    key_last: Option<KeyRow>,
    /// The card held to reorder it.
    drag: Option<Drag>,
    /// Modules selected with Shift-click or Command/Ctrl-click for block dragging.
    selected_modules: HashSet<i32>,
    /// The card whose header a swipe started, and whether it selects (a swipe right) or deselects (a swipe left):
    /// while the finger is down, the cards it passes get the same change too.
    swipe_select: Option<(i32, bool)>,
    /// How far (points, across) each card is dragged by its swipe: it follows the finger, then springs back to its place.
    /// Whether each card was selected before this swipe touched it, to put it back when the finger turns back.
    swipe_orig: HashMap<i32, bool>,
    /// The swipe-select nudge per card, in U: (shown, aimed at). A selected card eases right, a deselected one left, and
    /// both ease back when the swipe is let go.
    swipe_nudge: HashMap<i32, (f32, f32)>,
    /// The swiped card and its top in the layout, at no scroll (px), as the last frame laid it out: the rack scrolls
    /// by how far that top moved as the swipe minimises the cards above it, so the card stays where it was.
    collapsed_prev: bool,
    /// The press's height within the swiped card, when a swipe began. The card's top is tracked each frame
    /// (`swipe_top`), so the anchor stays on the card as the cards around it minimise.
    swipe_anchor: f32,
    /// The swiped card's top as it was drawn last frame (screen points).
    swipe_top: f32,
    /// The furthest x the swipe reached in its current direction (screen points): a turn back by a third of a card
    /// flips a selecting swipe to deselect, and the reverse, so a swipe is not stuck in its first direction.
    swipe_extreme: f32,
    /// The pinned card's top (device px, at no scroll) as the last frame drew it.
    pin_top: Option<f32>,
    /// The card a swipe or a reorder's hold minimised the cards for: its place is kept on screen as they change size.
    collapse_pin: Option<i32>,
    /// The header strips of the cards drawn last frame: a touch that starts on one does not scroll the rack.
    header_zones: Vec<Rect>,
    /// The swap slides by instance id: how far (U) each card is drawn from its laid-out place.
    slides: HashMap<i32, f32>,
    /// The frame the slides last decayed in.
    slid: u64,
    /// The shown channel's id, for its plugin cards.
    channel_id: i32,
    /// The shown channel's drum pads, for the names of the pad sidechains on its own pads ([`key_pads`]).
    own_pads: Vec<(u32, String)>,
    /// Members of each FX Chain, refreshed from the song before drawing its node canvas.
    patcher_members: HashMap<i32, Vec<(i32, String)>>,
    /// MIDI-capable nodes, separated from the audio graph on the same canvas.
    patcher_midi_members: HashMap<i32, HashSet<i32>>,
    /// The instruments among each FX Chain's MIDI nodes: they take MIDI and give audio.
    patcher_instrument_members: HashMap<i32, HashSet<i32>>,
    /// Canvas and optional single-node inspector heights per FX Chain.
    patcher_heights: HashMap<i32, f32>,
    /// This frame's visible FX Chain card rects, including nested chains, for drag-and-drop targets.
    patcher_rects: HashMap<i32, Rect>,
    /// Each FX Chain's number in its rack, from 1: its card and its Patcher page name it so, `Patcher 2`.
    chain_numbers: HashMap<i32, usize>,
    /// First output endpoint picked while drawing a Patcher wire.
    patcher_pick: Option<i32>,
    /// A wire is being dragged from `patcher_pick`: its line follows the pointer, and its release wires or opens the menu.
    patcher_wiring: bool,
    /// The module node currently being moved on the canvas.
    patcher_drag: Option<i32>,
    /// The Patcher's Snap is off: a node dropped on the canvas stays where it is. On by default, as the editors'.
    /// The single node whose full controls are shown in the Patcher page inspector.
    patcher_inspect: Option<(i32, i32)>,
    /// The open full-page Patcher chain, if any.
    pub(crate) patcher_page: Option<i32>,
    /// Set while the Patcher overlay draws its page this frame, so the rack's body is not drawn in its place.
    pub(crate) patcher_drawing: bool,
    /// Nodes repositioned during this UI session, normalized to the chain canvas.
    patcher_positions: HashMap<(usize, i32), HashMap<i32, Pos2>>,
    /// Each Patcher canvas's zoom and pan (points), by channel and chain, for this UI session.
    patcher_views: HashMap<(usize, i32), (f32, eframe::egui::Vec2)>,
    /// The Patcher's selection: the effects and wires a tap or long press picked, which the floating row acts on.
    patcher_sel: Vec<PatchSel>,
    /// The Patcher's floating row over its selection, the piano roll's `Copy · Delete · Clone` row.
    patcher_row: crate::ui::clips::FloatingRow,
    /// The copied effects, in order, for `Paste`.
    patcher_clip: Vec<ModuleInstance>,
    /// The wires between the copied effects, by their instance ids, for `Paste`.
    patcher_clip_wires: Vec<(i32, i32)>,
    /// The Patcher's floating row is open: a long press on the selection opens it; a tap, a drag or an empty tap closes it.
    patcher_menu: bool,
    /// The effects shown full size in the Patcher. The others show minimized there, whatever the rack shows.
    /// The Patcher's cards minimised in it (a card is open by default).
    patcher_closed: HashSet<i32>,
    /// Where a long press on empty canvas opened `Paste`.
    patcher_paste: Option<Pos2>,
    /// The chain and where its next Add module or Paste lands (normalized), at the point the finger rested.
    patcher_place: Option<(i32, Pos2)>,
    /// A long press on the canvas is being held, so it is not also a tap.
    patcher_long: bool,
    /// The `patcher_paste` menu opened by a wire dragged from a port into empty canvas: `Paste` and `Add module` only.
    patcher_drop: bool,
    /// The port a wire dropped into empty canvas was dragged from: its `Paste` wires the copies to it.
    patcher_drop_from: Option<i32>,
    /// A node's fine-tune button was pressed: its module opens in its own editor (a floating window) this frame.
    patcher_float: Option<i32>,
    /// The node whose fine-tune is open full size on the Patcher page, its card in place of the canvas; the page's X
    /// goes back to the canvas first.
    pub(crate) patcher_full: Option<i32>,
    /// The Patcher's area select: a long press on empty canvas, then a slide, from the press to the finger.
    patcher_marquee: Option<(Pos2, Pos2)>,
    /// The selection action the page runs against the rack after the canvas.
    patcher_request: Option<PatchRequest>,
    /// A wire's `Insert module here`, which the page hands to the Modules browser.
    patcher_insert: Option<InsertAt>,
    /// Each plugin card's page and editor error, by channel index and instance id.
    plugin_cards: HashMap<(usize, i32), plugin_card::PluginCard>,
    /// Each built-in Lemon plugin's card: its editor's texture and the pointer's state.
    lemon_cards: HashMap<(usize, i32), lemon_card::LemonCard>,
    /// The card column's width and the U, in device pixels, as last laid out: a Lemon card's height follows its width.
    column: (f32, f32),
    /// In a phone-size window, as last laid out: the SoundFont Player's card height, and whether its controls take two
    /// rows ([`SOUNDFONT_PHONE`]).
    soundfont_phone: Option<(f32, bool)>,
    /// The pointer was over a Lemon card's editor last frame: the wheel is the editor's, not the rack's.
    lemon_wheel: bool,
    /// Issue #68: the Lemon card (channel index, instance id) whose editor shows full screen, which drives it: the card
    /// shows its last frame meanwhile.
    pub lemon_full: Option<(usize, i32)>,
    /// The modules with a floating window, as (channel id, instance id) (0.0.26): their `Float` is dimmed, and a Lemon
    /// card among them leaves its editor to the window, which drives it, showing its last frame meanwhile.
    pub floated: Vec<(i32, i32)>,
    /// This rack is a floating window's ([`Self::show_floating`]): its Lemon cards drive the editor under ids of their
    /// own.
    floating: bool,
    /// The rack tab's centre height in points ([`crate::ui::main_screen::rack_tab_pill`]): a side rack's collapse tab
    /// sits there. The host sets it each frame.
    pub tab_y: f32,
}

fn patcher_height(
    rack: &Rack,
    panel: &RackPanel,
    chain: i32,
    heights: &mut HashMap<i32, f32>,
) -> f32 {
    if let Some(&height) = heights.get(&chain) {
        return height;
    }
    let _ = (rack, panel, chain);
    // A Patcher card shows a preview of its graph in its body (`patcher_preview`): tall enough to read it.
    let height = 10.0;
    heights.insert(chain, height);
    height
}

impl RackPanel {
    /// The header's name: the channel's, and the drum pad's after it while a pad's own rack shows ([`Self::pad`]).
    fn title(&self, channel: &str) -> String {
        match &self.pad {
            Some(pad) => format!("{channel} · {pad}"),
            None => channel.to_owned(),
        }
    }

    /// Follows the channels to `channel(index)` (`None`: gone) after they moved, so that each keeps its panel states
    /// and the rack drawn keeps its scroll and open menu. A gone channel's panel states go, and so does its rack's
    /// state.
    pub fn rekey(&mut self, channel: &dyn Fn(usize) -> Option<usize>) {
        let panels = std::mem::take(&mut self.panels);
        let panels = (panels.into_iter())
            .filter_map(|((c, id, ty), state)| Some(((channel(c)?, id, ty), state)))
            .collect();
        let scrolls = std::mem::take(&mut self.scrolls);
        let scrolls = (scrolls.into_iter())
            .filter_map(|(c, scroll)| Some((channel(c)?, scroll)))
            .collect();
        match channel(self.channel) {
            Some(index) => (self.channel, self.panels, self.scrolls) = (index, panels, scrolls),
            None => {
                *self = Self {
                    panels,
                    scrolls,
                    ..Self::default()
                }
            }
        }
    }

    /// The host calls it for each live key played (keyboard, pads, MIDI), on the song's channel `channel`; a key on
    /// another channel than the rack's is not its. While a card's `Set Range` learns, the next two keys are the low and
    /// high bounds of its module's key range, in either order; a Slicer's `Set First Note` takes one, as its `ADD1` low
    /// key. The next [`Self::show`] makes the edit.
    pub fn key_played(&mut self, channel: usize, key: u8) {
        if self.learning.is_some() && channel == self.channel {
            self.played.push(key.min(127));
        }
    }

    /// Ends a running key-learn with nothing learnt (the song is going): the setting that turns it off, for the
    /// engine and the screen-only settings `AudioLink` re-sends to each new engine.
    pub fn end_learn(&mut self) -> Option<SettingChange> {
        self.played.clear();
        let (id, _) = self.learning.take()?;
        Some(learn(self.channel, id, false))
    }

    /// What the keyboard panel shows while a key-learn waits.
    pub fn learn_prompt(&self) -> Option<&'static str> {
        match self.learning? {
            (_, None) => Some("Play a note to set the lower range bound..."),
            (_, Some(_)) => Some("Play a note to set the upper range bound..."),
        }
    }

    /// Gives channel `to` a copy of channel `from`'s panel states (a cloned channel's rack), replacing its own. A
    /// Multiband's soloed band stays behind: it is screen-only state that only the source's engine holds, so the
    /// clone's card works it out and sends it on its first pass.
    pub fn copy_panels(&mut self, from: usize, to: usize) {
        self.panels.retain(|&(c, ..), _| c != to);
        let copies: Vec<_> = (self.panels.iter())
            .filter(|&(&(c, ..), _)| c == from)
            .map(|(&(_, id, ty), card)| {
                let mut card = card.clone();
                if ty == MULTIBAND {
                    card.state.settings.remove(&cstm::MULTIBAND_SOLO_BAND);
                }
                ((to, id, ty), card)
            })
            .collect();
        self.panels.extend(copies);
    }

    /// Module `id`'s Lemon card state on the song's channel `channel`, for a floating window's virtual mouse (0.0.27).
    pub(crate) fn lemon_card_mut(&mut self, channel: usize, id: i32) -> &mut lemon_card::LemonCard {
        self.lemon_cards.entry((channel, id)).or_default()
    }

    /// [`Self::card_height`], for a floating window's size.
    pub(crate) fn card_units(&self, module: &ModuleInstance) -> f32 {
        self.card_height(module)
    }

    /// A card's height in U ([`card_height`]). A built-in Lemon plugin's card is as tall as its editor at the card
    /// column's width, its aspect kept.
    fn card_height(&self, module: &ModuleInstance) -> f32 {
        self.card_height_in(module, self.swipe_select.is_some() || self.drag.is_some())
    }

    /// [`Self::card_height`] with the cards minimised (`collapsed`) or not: a swipe or a reorder's hold minimises them all.
    fn card_height_in(&self, module: &ModuleInstance, collapsed: bool) -> f32 {
        let (column, u) = self.column;
        if collapsed {
            return CARD_HEADER;
        }
        if let (Some((h, _)), soundfont_player::TYPE_ID, false) =
            (self.soundfont_phone, module.type_id, module.minimized)
        {
            return h;
        }
        if module.type_id == honeydew_audio::fx_chain::FX_CHAIN
            && !module.minimized
            && let Some(&height) = self.patcher_heights.get(&module.instance_id)
        {
            return height;
        }
        match lemon_plugin(module) {
            Some(b) if !module.minimized && u > 0.0 => {
                // The body is 4 px narrower than the column and its rect 1 px shorter than its rows ([`content_rect`]).
                let card = self.lemon_cards.get(&(self.channel, module.instance_id));
                let size = lemon_card::shown_size(card, b);
                2.0 + (lemon_card::body_height(size, column - 4.0) + 1.0) / u
            }
            _ => card_height(module),
        }
    }

    /// Draws the rack of `channel` (the song's channel `index`) in `rect` and returns what the app must do. Edits go
    /// to the channel directly.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        rect: Rect,
        index: usize,
        channel: &mut Channel,
    ) -> RackActions {
        let (m, colors) = (cx.m, &cx.theme.colors);
        let (ppp, u) = (m.ppp(), m.u_px());
        let hue = channel_color(channel.hue, cx.theme);
        let ink = hue.to_color32();
        // The theme colour that stands out most against the channel colour.
        let contrast = colors
            .best_contrasting(hue, &colors.contrast_candidates())
            .to_color32();
        let px = rect * ppp;
        let rack = Rect::from_min_max(px.min.round(), px.max.round());
        let rect = rack / ppp;
        let mut actions = RackActions::default();
        self.channel_id = channel.id;
        // Named only while a pad keys a module (a frame's allocations otherwise).
        self.own_pads = match channel.rack.modules.iter().any(|m| m.pad_key().is_some()) {
            true => key_pads(channel),
            false => Vec::new(),
        };
        // The links of the channel's `CCLK`: its bound controls' `Unlink from MIDI CC`.
        panels::set_cc_links(ui.ctx(), links::links(&channel.file.cc_links));
        ui.painter().rect_filled(rect, 0.0, contrast);
        if self.channel != index {
            // Another channel's rack: a key-learn ends on the channel it was on.
            if let Some((id, _)) = self.learning {
                actions.setting_changes.push(learn(self.channel, id, false));
            }
            // What the host set for this frame stays, and so does a pending note-effect rebuild: a keyboard switch of
            // the current channel mid-drag still builds the edit in once the pointer is up.
            let panels = std::mem::take(&mut self.panels);
            // The rack left keeps its scroll; the one shown opens where it was left.
            let mut scrolls = std::mem::take(&mut self.scrolls);
            scrolls.insert(self.channel, self.scroll.max(0.0));
            let restore = scrolls.get(&index).map(|&scroll| (scroll, RESTORE_FRAMES));
            // The Patcher's session goes with the switch: its page (the canvas drawn in the editor, which the rack
            // overlay's own draw of another channel must not clear), its canvas's views and positions, its closed
            // cards and its clipboard.
            let patcher_page = self.patcher_page;
            let patcher_drawing = self.patcher_drawing;
            let patcher_positions = std::mem::take(&mut self.patcher_positions);
            let patcher_views = std::mem::take(&mut self.patcher_views);
            let patcher_closed = std::mem::take(&mut self.patcher_closed);
            let patcher_clip = std::mem::take(&mut self.patcher_clip);
            let patcher_clip_wires = std::mem::take(&mut self.patcher_clip_wires);
            *self = Self {
                channel: index,
                panels,
                scrolls,
                restore,
                note_edit: self.note_edit,
                meters: std::mem::take(&mut self.meters),
                soundfonts: std::mem::take(&mut self.soundfonts),
                targets: std::mem::take(&mut self.targets),
                covered: self.covered,
                multi: self.multi,
                floated: std::mem::take(&mut self.floated),
                multitrack: self.multitrack,
                input_peaks: self.input_peaks,
                middle_c_is_c4: self.middle_c_is_c4,
                tab_y: self.tab_y,
                patcher_page,
                patcher_drawing,
                patcher_positions,
                patcher_views,
                patcher_closed,
                patcher_clip,
                patcher_clip_wires,
                ..Self::default()
            };
        }
        self.panels.retain(|&(ch, id, ty), _| {
            ch != index || channel.rack.get(id).is_some_and(|m| m.type_id == ty)
        });
        self.selected_modules
            .retain(|id| channel.rack.get(*id).is_some());

        // Scrolling first: the content is placed from the new offset, by the editors' law: the controls get the touch
        // first, as they are on top.
        // While a card is held, the cards keep their sizes: only the order changes.
        let held = self.drag.map(|d| d.id);
        let chrome = Chrome::new(rack, u);
        let column = (rack.right() - chrome.margin).floor() - (rack.left() + chrome.margin).floor();
        self.column = (column, u);
        let screen = ui.ctx().viewport_rect();
        self.soundfont_phone =
            (screen.width().min(screen.height()) * ppp < PHONE_SIDE * u).then(|| {
                match crate::metrics::is_portrait(screen) {
                    true => (SOUNDFONT_PORTRAIT, true),
                    false => (SOUNDFONT_PHONE, false),
                }
            });
        let held_chains = channel.rack.chains_held();
        self.patcher_members = held_chains
            .iter()
            .map(|(chain, _)| {
                let named = crate::song::fx_chains::patcher_nodes(&channel.rack, *chain)
                    .into_iter()
                    .filter_map(|id| {
                        channel
                            .rack
                            .get(id)
                            .map(|module| (id, module_name(module.type_id).to_owned()))
                    })
                    .collect();
                (*chain, named)
            })
            .collect();
        self.patcher_midi_members = held_chains
            .iter()
            .map(|(chain, _)| {
                (
                    *chain,
                    crate::song::fx_chains::midi_nodes(&channel.rack, *chain)
                        .into_iter()
                        .collect(),
                )
            })
            .collect();
        self.patcher_instrument_members = held_chains
            .iter()
            .map(|(chain, _)| {
                let instruments = crate::song::fx_chains::midi_nodes(&channel.rack, *chain)
                    .into_iter()
                    .filter(|id| {
                        channel
                            .rack
                            .get(*id)
                            .is_some_and(|module| is_instrument_type(module.type_id))
                    })
                    .collect();
                (*chain, instruments)
            })
            .collect();
        let mut patcher_heights = HashMap::new();
        for (chain, _) in &held_chains {
            patcher_height(&channel.rack, self, *chain, &mut patcher_heights);
        }
        self.patcher_heights = patcher_heights;
        self.patcher_rects.clear();
        self.chain_numbers = (channel.rack.modules.iter())
            .filter(|m| m.type_id == honeydew_audio::fx_chain::FX_CHAIN)
            .enumerate()
            .map(|(n, m)| (m.instance_id, n + 1))
            .collect();
        // The Patcher page is drawn in the editor slot by its overlay, in place of the rack's body.
        if let Some(chain) = self.patcher_page.filter(|_| self.patcher_drawing) {
            return self.show_patcher_page(ui, cx, rack, index, channel, chain);
        }
        // The page is not cleared here: the rack is also drawn while the Patcher is not (its rack closed, or the editor
        // drawn after the rack). The page is drawn only while `patcher_drawing` (above).
        let chained = chained(&channel.rack);
        let heights: Vec<f32> = channel
            .rack
            .modules
            .iter()
            .map(|module| {
                if chained.contains(&module.instance_id) {
                    0.0
                } else {
                    self.card_height(module)
                }
            })
            .collect();
        // A drum pad's own rack: its SENDS, its `OUT` row first.
        let slot = (self.shown_pad()).and_then(|id| channel.drum_kit.as_ref()?.slot_by_id(id));
        let sends = match (&self.pad, slot) {
            (Some(_), Some(slot)) => Some(SendRows {
                rows: 1 + slot.file.sends.len(),
                disconnected: false,
                midi: Some(slot.file.midi_sends.len()),
            }),
            (Some(_), None) => None,
            (None, _) => (channel.kind != ChannelKind::Master).then(|| SendRows {
                rows: channel.file.sends.len(),
                disconnected: disconnected(channel, &self.targets),
                midi: (channel.kind.plays_notes()).then_some(channel.file.midi_sends.len()),
            }),
        };
        let input = channel.kind == ChannelKind::AudioRecord;
        let end = flow_sends(rack, 0.0, u, input, &heights, sends).bottom;
        // A swipe or a reorder's hold minimises the cards, and the card it is for keeps its place: when the cards change
        // size the scroll moves by how far that card's top moved, from its top as the last frame drew it (so a reorder's
        // landing does not count).
        let collapsed = self.swipe_select.is_some() || self.drag.is_some();
        if let Some(id) = self
            .swipe_select
            .map(|(id, _)| id)
            .or(self.drag.map(|d| d.id))
        {
            self.collapse_pin = Some(id);
        }
        if collapsed != self.collapsed_prev {
            if let (Some(was), Some(id)) = (self.pin_top, self.collapse_pin)
                && let Some(i) = channel
                    .rack
                    .modules
                    .iter()
                    .position(|m| m.instance_id == id)
            {
                let now = flow_sends(rack, 0.0, u, input, &heights, sends).cards[i].top();
                self.scroll += (now - was) / ppp;
            }
            if !collapsed {
                self.collapse_pin = None;
            }
            self.collapsed_prev = collapsed;
        }
        // One axis, y in points over the whole rack. Not while a card is held: neither its finger nor the wheel scrolls
        // (the card steps instead), and the offset is not clamped, keeping the card in place as the cards shrink and
        // grow, until the scroller lets go of the touch with the hold and springs back from there.
        // A touch that starts on a card's header strip is the card's (its swipe, its reorder), not the rack's scroll.
        let pressed_on_header = ui
            .input(|i| i.pointer.press_origin())
            .is_some_and(|o| self.header_zones.iter().any(|z| z.contains(o)));
        let axes = |scroll: f32| {
            let y = Axis {
                pos: f64::from(scroll),
                zoom: 1.0,
                range: [0.0, f64::from((end - rack.top()) / ppp)],
                zoom_range: [1.0; 2],
                view: rect.y_range(),
            };
            [Axis::OFF, y]
        };
        let scroll_id = ui.id().with("rack");
        // A swipe that selects scrolls the rack while the finger is in the view's top or bottom band, both ways: this
        // runs every frame of the rack, whichever card is drawn, and the scroller keeps it in range.
        if self.swipe_select.is_some()
            && ui.input(|i| i.pointer.primary_down())
            && let Some(pos) = ui.input(|i| i.pointer.latest_pos())
        {
            let band = m.u(1.5);
            let push = if pos.y < rect.top() + band {
                pos.y - (rect.top() + band)
            } else if pos.y > rect.bottom() - band {
                pos.y - (rect.bottom() - band)
            } else {
                0.0
            };
            if push != 0.0 {
                // The same law as the reorder's edge scroll: 0.3 of the distance per frame, up to 40 points.
                self.scroll = (self.scroll + push.clamp(-40.0, 40.0) * 0.3).max(0.0);
                ui.ctx().request_repaint();
            }
        }
        if held.is_none() {
            // Over a Lemon card's editor the wheel is the editor's.
            let wheel = if std::mem::take(&mut self.lemon_wheel) {
                Rect::NOTHING
            } else {
                rect
            };
            let zones = Zones {
                // While a swipe is on, the finger does not scroll the rack: only the swipe's edge scroll does.
                touch: if self.swipe_select.is_some() || pressed_on_header {
                    [Rect::NOTHING; 2]
                } else {
                    [Rect::NOTHING, rect]
                },
                wheel_scroll: wheel,
                ..Zones::NONE
            };
            // No new touch or wheel under an overlay (an open menu or dialog's backdrop is one), nor in a rack sliding
            // out, which is drawn disabled.
            let opts = scroller::Options {
                covered: self.covered || !ui.is_enabled(),
                follow: false,
            };
            let mut axes = axes(self.scroll);
            // A kept scroll comes back as far as the rack reaches, until it reaches it or the wait is over.
            if let Some((scroll, frames)) = self.restore.take() {
                let max = axes[Y].max() as f32;
                axes[Y].pos = f64::from(scroll.min(max));
                if scroll > max && frames > 0 {
                    self.restore = Some((scroll, frames - 1));
                }
            }
            (self.scroller).update(ui, scroll_id, m.u(1.0), &zones, &mut axes, opts);
            self.scroll = axes[Y].pos as f32;
        }
        // Clicks that nothing on the rack takes are the rack's (not a control a few points off, such as the collapse
        // tab).
        ui.interact(rect, ui.id().with("rack clicks"), Sense::click());
        let at = (self.scroll * ppp).round();
        let f = flow_sends(rack, at, u, input, &heights, sends);

        // The scrolling content ends where the first card starts, half a card gap under the header bar: a card scrolled
        // up is gone before it reaches the bar's rounded corners (GitHub #123).
        let outer = ui.clip_rect();
        let header_bottom = Chrome::new(rack, u).header_bottom;
        let top = header_bottom + (card_gap(u) / 2.0).floor();
        ui.set_clip_rect(outer.intersect(rect.with_min_y(top / ppp)));
        let (mut confirmed, mut held_rect) = (None, None);
        let mut patcher_cards = Vec::new();
        // The held card draws last, over a neighbour sliding past it.
        let mut headers: Vec<Rect> = Vec::new();
        let mut cards: Vec<_> = channel.rack.modules.iter_mut().zip(&f.cards).collect();
        cards.sort_by_key(|(m, _)| held == Some(m.instance_id));
        for (module, card) in cards {
            let id = module.instance_id;
            if chained.contains(&id) {
                continue;
            }
            let slide = self.slides.get(&id).map_or(0.0, |o| o * u);
            let nudge = self
                .swipe_nudge
                .get(&id)
                .map_or(0.0, |(shown, _)| shown * u * ppp);
            let drift = nudge;
            let card = card.translate(vec2(drift, slide)) / ppp;
            // The held card goes on taking its press wherever it is.
            if held != Some(id) && !ui.clip_rect().intersects(card) {
                continue;
            }
            // While a swipe or a reorder is on, every card shows minimised: the rack's layout does the same.
            let collapsed = self.swipe_select.is_some() || self.drag.is_some();
            let edits = self.card(
                ui,
                cx,
                card,
                module,
                collapsed,
                ink,
                if input { 1 } else { 2 },
            );
            // A module an FX Chain holds has a bar in the channel colour down its left edge.
            if chained.contains(&id) {
                let corner = m.u(CARD_CORNER);
                let bar = Rect::from_min_max(
                    card.left_top() + vec2(0.0, corner),
                    card.left_bottom() + vec2(m.u(0.15), -corner),
                );
                ui.painter().rect_filled(bar, 0.0, ink);
            }
            // The name label's gestures: a double tap is the menu's `Minimize` / `Maximize`, a long press holds the
            // card, and its release lets go.
            let header = edits.header;
            let select_modifier =
                ui.input(|input| input.modifiers.shift || input.modifiers.command);
            if header.tap && select_modifier && !self.selected_modules.remove(&id) {
                self.selected_modules.insert(id);
            }
            let strip = Rect::from_min_size(card.min, vec2(card.width(), m.u(CARD_HEADER)));
            self.swipe_select(ui, id, card, header, strip);
            headers.push(strip);
            if self.selected_modules.contains(&id) {
                ui.painter().rect_stroke(
                    card.shrink(2.0),
                    m.u(CARD_CORNER),
                    Stroke::new(2.0, ink),
                    StrokeKind::Inside,
                );
            }
            if edits.double_tap {
                module.minimized ^= true;
                actions.minimized = true;
            }
            if module.type_id == honeydew_audio::fx_chain::FX_CHAIN && !module.minimized {
                self.patcher_rects.insert(id, card);
                patcher_cards.push((id, card));
            }
            if header.long && header.held {
                let origin = ui.input(|i| i.pointer.press_origin());
                self.drag = Some(Drag {
                    id,
                    origin: origin.unwrap_or(card.center()),
                    started: false,
                    stepped: None,
                });
                confirmed = Some(id);
            } else if !header.held && self.drag.is_some_and(|d| d.id == id) {
                self.drag = None;
            }
            if held == Some(id) {
                held_rect = Some(card);
            }
            self.absorb(&mut actions, index, module, edits);
        }
        // FX Chains have no inline inspector: all edits happen on the dedicated Patcher page.
        self.patcher_inspect = None;
        for (chain, rect) in patcher_cards {
            self.patcher_body(ui, cx, rect, chain, &mut channel.rack, ink, &mut actions);
            self.embedded_cards(
                ui,
                cx,
                rect,
                chain,
                &mut channel.rack,
                index,
                ink,
                if input { 1 } else { 2 },
                held,
                &mut confirmed,
                &mut held_rect,
                &mut actions,
            );
        }
        if let Some(row) = f.input {
            let row = InputRow {
                row: row / ppp,
                rack_width: rect.width(),
                ink,
                contrast,
                monitoring: channel.file.input_monitoring,
                armed: channel.file.record_armed,
                multitrack: self.multitrack,
                peaks: self.input_peaks,
            };
            self.input(ui, cx, &row, channel, &mut actions);
        }
        let add = f.add_module / ppp;
        // While channels or pads are selected together the group view shows instead (0.0.26, [`Self::show_group`]).
        add_row(ui, cx, add, "Add Module", ink, Some(contrast));
        // Outlined as the cards are (0.0.27).
        ui.painter()
            .rect_stroke(add, m.u(CARD_CORNER), card_outline(cx), StrokeKind::Inside);
        if ui
            .interact(add, ui.id().with("add module"), Sense::click())
            .clicked()
        {
            actions.open_browser = Some(InsertAt::End);
        }
        if let Some(sends) = &f.sends {
            match self.shown_pad() {
                Some(pad) => self.pad_sends(ui, cx, sends, index, channel, pad, ink, &mut actions),
                None => self.sends(ui, cx, sends, index, channel, ink, &mut actions),
            }
        }
        // The held card's 5 px outline in the channel colour, outside its rounded rect, over its neighbours.
        if let (Some(r), Some(_)) = (held_rect, self.drag) {
            let stroke = Stroke::new(card_gap(u) / ppp, ink);
            ui.painter()
                .rect_stroke(r, m.u(CARD_CORNER), stroke, StrokeKind::Outside);
        }
        ui.set_clip_rect(outer);
        // The swap slides decay once a drawn frame, by 0.7 each 1/60 s.
        let frame = ui.ctx().cumulative_frame_nr();
        if self.slid != frame {
            self.slid = frame;
            let keep = 1.0 - crate::ui::anim::step(ui.ctx(), 0.7);
            self.slides.retain(|_, o| {
                *o *= keep;
                (*o * u).abs() >= 1.0
            });
            // The nudge eases toward its aim, and lets go with the swipe.
            let released = self.swipe_select.is_none();
            self.swipe_nudge.retain(|_, (shown, aim)| {
                if released {
                    *aim = 0.0;
                }
                *shown += (*aim - *shown) * 0.3;
                if (*shown - *aim).abs() > 0.01 {
                    ui.ctx().request_repaint();
                }
                *aim != 0.0 || shown.abs() > 0.01
            });
        }
        self.header_zones = headers;
        let view = rack.with_min_y(header_bottom);
        self.step(ui, cx, &f, view, held_rect, &mut channel.rack, &mut actions);
        // The held drag keeps cards at their normal size; only their order and smoothly animated positions change.
        let modules = &channel.rack.modules;
        let slot = |id| modules.iter().position(|m| m.instance_id == id);
        if confirmed.and_then(slot).is_some() {
            let max_scroll = ((f.bottom + self.scroll * ppp - rack.top()) / ppp).max(0.0);
            self.scroll = self.scroll.clamp(0.0, max_scroll);
        }
        if let (Some(id), None) = (held, self.drag) {
            if let Some(i) = slot(id) {
                let shown: Vec<f32> = modules.iter().map(|m| self.card_height(m)).collect();
                let top = flow_sends(rack, at, u, input, &shown, sends).cards[i].top();
                let y = top / ppp - view.top();
                if y < m.u(1.0) || y > view.height() - m.u(1.0) {
                    let max_scroll = ((f.bottom + self.scroll * ppp - rack.top()) / ppp).max(0.0);
                    self.scroll =
                        (self.scroll + (top - f.cards[i].top()) / ppp).clamp(0.0, max_scroll);
                }
            }
            // Out of the held layout's range springs back (the full layout's range holds it: the spring may find
            // nothing to do).
            self.scroller.let_go(&axes(self.scroll));
        }

        // The pinned card's top in the layout drawn this frame, for the next frame's change of size (a gesture that began
        // in this frame pins its card now).
        if let Some(id) = self
            .swipe_select
            .map(|(id, _)| id)
            .or(self.drag.map(|d| d.id))
        {
            self.collapse_pin = Some(id);
        }
        self.pin_top = self.collapse_pin.and_then(|id| {
            let drawn: Vec<f32> = (channel.rack.modules.iter())
                .map(|m| match chained.contains(&m.instance_id) {
                    true => 0.0,
                    false => self.card_height_in(m, collapsed),
                })
                .collect();
            let i = channel
                .rack
                .modules
                .iter()
                .position(|m| m.instance_id == id)?;
            Some(flow_sends(rack, 0.0, u, input, &drawn, sends).cards[i].top())
        });
        let title = self.title(&channel.name);
        actions.close = self.chrome(ui, cx, rack, &title, ink, contrast);
        // Closing the rack (its tab, its pill or the margin) ends the selection and any swipe.
        if actions.close {
            self.selected_modules.clear();
            self.swipe_select = None;
        }
        self.popups(ui, cx, index, channel, &mut actions);
        // A control that took the drag (an Equalizer handle claims it), or a popup open over the rack (a long press's
        // dialog with the finger still down), has the touch: the scroller yields it, as to a held track header, and no
        // scroll, tap or fling comes of it. (A held card's touch the scroller does not see: it lets go of it with the
        // hold.)
        let taken = ui.ctx().dragged_id().is_some_and(|id| id != scroll_id);
        let popup = self.card_menu.is_some()
            || self.rack_menu.is_some()
            || self.dialog.is_some()
            || self.send_menu.is_some()
            || self.midi_menu.is_some()
            || self.key_menu.is_some()
            || self.input_menu.is_some();
        if taken || popup {
            self.scroller.yield_touch();
        }
        self.learn(index, channel, &mut actions);
        self.settle(ui, &mut actions);
        if !self.slides.is_empty() {
            ui.ctx().request_repaint();
        }
        actions
    }

    /// Draws module `id` of `channel` (the song's channel `index`) alone in `rect`, a floating window's body (0.0.25):
    /// its card and its menus, nothing of the rack around it. Returns what the app must do, as [`Self::show`] does.
    pub fn show_floating(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        rect: Rect,
        index: usize,
        channel: &mut Channel,
        id: i32,
    ) -> RackActions {
        let ink = channel_color(channel.hue, cx.theme).to_color32();
        let mut actions = RackActions::default();
        (self.channel, self.channel_id) = (index, channel.id);
        self.patcher_members = channel
            .rack
            .chains_held()
            .into_iter()
            .map(|(chain, _)| {
                let named = crate::song::fx_chains::graph_members(&channel.rack, chain)
                    .into_iter()
                    .filter_map(|id| {
                        channel
                            .rack
                            .get(id)
                            .map(|module| (id, module_name(module.type_id).to_owned()))
                    })
                    .collect();
                (chain, named)
            })
            .collect();
        self.floating = true;
        self.column = ((rect.width() * cx.m.ppp()).floor(), cx.m.u_px());
        self.own_pads = match channel.rack.modules.iter().any(|m| m.pad_key().is_some()) {
            true => key_pads(channel),
            false => Vec::new(),
        };
        panels::set_cc_links(ui.ctx(), links::links(&channel.file.cc_links));
        self.panels.retain(|&(ch, id, ty), _| {
            ch != index || channel.rack.get(id).is_some_and(|m| m.type_id == ty)
        });
        let kind = if channel.kind == ChannelKind::AudioRecord {
            1
        } else {
            2
        };
        if let Some(module) = channel.rack.get_mut(id) {
            let edits = self.card(ui, cx, rect, module, false, ink, kind);
            if edits.double_tap {
                module.minimized ^= true;
                actions.minimized = true;
            }
            self.absorb(&mut actions, index, module, edits);
        }
        self.popups(ui, cx, index, channel, &mut actions);
        self.settle(ui, &mut actions);
        actions
    }

    /// The held card's step rule. Nothing runs until the finger first moves more than 0.5 U vertically from where it
    /// went down; then the rule runs at once and on each move event after, never on a timer, and a run within d of the
    /// last step is dropped. A run reads the card's drawn rect (`held`, points: its layout plus its slide); a step is
    /// the card menu's `Move up` / `Move down`, which slides, and with y′ the card's new top, the offset p moves by
    /// y′ − y when y′ is out of [p, p + 0.9·H] (y′ measured down the viewport `view`, H its height, in px). A release,
    /// a focus loss or a second finger lets go.
    #[allow(clippy::too_many_arguments)]
    fn step(
        &mut self,
        ui: &Ui,
        cx: &UiCtx,
        f: &Flow,
        view: Rect,
        held: Option<Rect>,
        rack: &mut Rack,
        actions: &mut RackActions,
    ) {
        let Some(mut drag) = self.drag else {
            // A swipe let go while the rack scrolls at an edge ends here: its card may have scrolled out of view, so
            // the card's own release never runs.
            if self.swipe_select.is_some() && !ui.input(|i| i.pointer.primary_down()) {
                self.swipe_select = None;
                self.swipe_orig.clear();
                return;
            }
            // A swipe held in the view's top or bottom band scrolls the rack toward that edge, as a held drag does.
            if let Some(finger) = self
                .swipe_select
                .and_then(|_| ui.input(|i| i.pointer.latest_pos()))
            {
                self.edge_scroll(ui, cx, f, view, finger);
            }
            return;
        };
        let (down, cancel, finger, now) = ui.input(|i| {
            let cancel = focus_lost(i) || i.multi_touch().is_some();
            let p = &i.pointer;
            (p.primary_down(), cancel, p.latest_pos(), i.time)
        });
        if !down || cancel {
            self.drag = None;
            return;
        }
        // The frame that confirms the hold has no held rect yet.
        let (Some(_), Some(finger)) = (held, finger) else {
            return;
        };
        let (m, ppp) = (cx.m, cx.m.ppp());
        if !drag.started {
            if gesture::vertical(finger - drag.origin) <= m.u(gesture::CALM_U) {
                return;
            }
            drag.started = true;
            self.drag = Some(drag);
        }
        self.edge_scroll(ui, cx, f, view, finger);
        if drag.stepped.is_some_and(|(t, d)| now - t < d) {
            return;
        }
        // A card released over the open Patcher is not moved in the rack: a drop there does nothing.
        if crate::ui::views::rack::patcher_page(ui.ctx()).is_some_and(|page| page.contains(finger))
        {
            return;
        }
        let Some(i) = rack.index_of(drag.id) else {
            return;
        };
        let prev = neighbour_mid(f, ppp, i, true);
        let next = neighbour_mid(f, ppp, i, false);
        let Some(action) = drag_step(prev, next, finger.y) else {
            return;
        };
        let mut ids: Vec<i32> = if self.selected_modules.contains(&drag.id) {
            let pad = rack.get(drag.id).and_then(|module| module.pad);
            rack.modules
                .iter()
                .filter(|module| module.pad == pad)
                .filter(|module| self.selected_modules.contains(&module.instance_id))
                .map(|module| module.instance_id)
                .collect()
        } else {
            vec![drag.id]
        };
        ids.sort_by_key(|id| rack.index_of(*id).unwrap_or(usize::MAX));
        if action == CardAction::MoveDown {
            ids.reverse();
        }
        for id in ids {
            if self.act(rack, id, action) == Outcome::ChainChanged {
                actions.replace_song = true;
            }
        }
        // The reorder layout preserves full card heights, so the moved card's new slot is still this pass's layout.
        let Some(i) = rack.index_of(drag.id) else {
            return;
        };
        let top = f.cards[i].top();
        drag.stepped = Some((now, step_interval(top / ppp, finger.y, m.u(1.0))));
        self.drag = Some(drag);
        ui.ctx().request_repaint();
    }

    /// [`apply`], and the swap slide of a `Move up` / `Move down` that swapped, the menu's and a held card's: the moved
    /// card starts offset toward its old place by its neighbour's shown height (U), the neighbour by the moved card's
    /// the other way.
    fn act(&mut self, rack: &mut Rack, id: i32, action: CardAction) -> Outcome {
        let from = rack.index_of(id);
        let outcome = apply(rack, id, action);
        let swap = matches!(action, CardAction::MoveUp | CardAction::MoveDown);
        // A step into or out of an FX Chain leaves the card where it is.
        if let (true, Outcome::ChainChanged, Some(from), Some(to)) =
            (swap, outcome, from, rack.index_of(id))
            && from != to
        {
            // A step past a whole FX Chain moves the card over every module it held: the card slides over all of
            // them, each slides back by the card's height. Chained modules hold no height in the rack.
            let chained = chained(rack);
            let shown = |m: &ModuleInstance| match chained.contains(&m.instance_id) {
                true => 0.0,
                false => self.card_height(m),
            };
            let ids: Vec<i32> = rack.modules.iter().map(|m| m.instance_id).collect();
            let passed: &[i32] = match to < from {
                true => &ids[to + 1..=from],
                false => &ids[from..to],
            };
            let toward = if to < from { 1.0 } else { -1.0 };
            let moved = rack.get(id).map_or(0.0, shown);
            let over: f32 = passed.iter().filter_map(|&p| rack.get(p)).map(shown).sum();
            let mut offsets = vec![(id, toward * over)];
            offsets.extend(passed.iter().map(|&p| (p, -toward * moved)));
            self.slides.extend(offsets);
        }
        outcome
    }

    /// The keys played since the last pass, for the running key-learn ([`Self::key_played`]). A learn whose module is
    /// gone just ends: its engine is rebuilt without it.
    fn learn(&mut self, index: usize, channel: &mut Channel, actions: &mut RackActions) {
        for key in std::mem::take(&mut self.played) {
            let Some((id, low)) = self.learning else {
                break;
            };
            let Some(module) = channel.rack.get_mut(id) else {
                self.learning = None;
                break;
            };
            let file = &mut module.file;
            let key = key as i8;
            match low {
                _ if instrument(module.type_id) == Some(SynthKind::Slicer) => file.key_low = key,
                Some(low) => {
                    let low = low as i8;
                    (file.key_low, file.key_high) = (low.min(key), low.max(key));
                }
                None => {
                    self.learning = Some((id, Some(key as u8)));
                    continue;
                }
            }
            self.learning = None;
            actions.setting_changes.push(learn(index, id, false));
            actions.replace_song = true;
        }
    }

    /// The SENDS section in `f`: the header, one row per `SEND` of `channel` (the song's channel `index`) and
    /// `Add Send`, then `Disconnected from MASTER` when it applies. A row's toggle and slider are its Enable Send and
    /// Send Level (channel params 0x1000 / 0x2000 + the target's id), live param edits; its swap icon retargets it and
    /// its X removes it, final edits (the routing changes). A removed send's automation lanes stay, inert until a send
    /// to that channel is back.
    #[allow(clippy::too_many_arguments)]
    fn sends(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        f: &SendsFlow,
        index: usize,
        channel: &mut Channel,
        ink: Color32,
        actions: &mut RackActions,
    ) {
        let m = cx.m;
        let (ppp, text) = (m.ppp(), cx.theme.colors.text.to_color32());
        let header = f.header / ppp;
        let (icon, label) = header.split_left_right_at_x(header.left() + header.width() / 10.0);
        draw_icon(ui.painter(), icon, IconId::Routing, text, 1.0, m);
        widgets::text_label(
            ui,
            cx,
            label,
            "SENDS",
            FontSize::Pt10,
            Align2::LEFT_CENTER,
            text,
        );
        let base = ui.id().with("sends");
        let mut remove = None;
        // The rows' params are channel params: their `Unlink from MIDI CC` follows the channel's `CCLK`.
        let linked = links::links(&channel.file.cc_links);
        let menu = |param| ParamMenu::bound(links::has(&linked, 0, param));
        for (i, (send, &row)) in channel.file.sends.iter_mut().zip(&f.rows).enumerate() {
            let [toggle, swap, name, level, x] = send_row(ui, cx, row / ppp);
            let target = send.target_channel_id;
            let id = base.with(i);
            let mut control = |param: i32, value: &mut f32, changed: bool, signal| {
                if changed {
                    actions.params.push(ParamChange {
                        channel: index,
                        instance_id: 0,
                        index: param,
                        value: *value,
                    });
                }
                let target = AutomationTarget {
                    instance_id: 0,
                    param,
                };
                actions.touch = Touch::new(target, signal).or(actions.touch);
            };
            let c = Control {
                menu: menu(0x1000 + target),
                ..Control::new(id.with("enable"), toggle, "", ink, 1.0)
            };
            let changed =
                widgets::toggle(ui, cx, &c, &mut send.enabled, |_| String::new()).changed();
            control(
                0x1000 + target,
                &mut send.enabled,
                changed,
                widgets::signal(ui, c.id),
            );
            let c = Control {
                menu: menu(0x2000 + target),
                fine_tune: crate::ui::fine_tune::channel_param(0x2000 + target),
                value_above: Some(eframe::egui::Align::Center),
                ..Control::new(id.with("level"), level, "", ink, SEND_UNITY)
            };
            // Honeydew change: its value over the thumb, read as the channel Level.
            let level = |v| crate::params::CHANNEL_PARAMS[0].display_text(v);
            let changed = widgets::h_slider(ui, cx, &c, &mut send.level, level).changed();
            control(
                0x2000 + target,
                &mut send.level,
                changed,
                widgets::signal(ui, c.id),
            );
            if icon_button(ui, cx, id.with("swap"), swap, IconId::Swap, ink) {
                self.send_menu = Some((Some(i), swap.center()));
            }
            let named = self.targets.iter().find(|t| t.id == target);
            // Without the host's names: the master's, else the name a new send channel gets.
            let fallback = || match target {
                0 => "MASTER".to_owned(),
                id => format!("Effect {id}"),
            };
            let name_text = named.map_or_else(fallback, |t| t.name.clone());
            widgets::text_label(
                ui,
                cx,
                name,
                &name_text,
                FontSize::Pt10,
                Align2::CENTER_CENTER,
                ink,
            );
            if icon_button(ui, cx, id.with("remove"), x, IconId::Close, ink) {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            channel.file.sends.remove(i);
            self.settle_output(channel);
            actions.replace_song = true;
        }
        self.midi_sends(ui, cx, f, channel, ink, actions);
        // The four trailing spaces shift the group left.
        let add = f.add / ppp;
        add_row(ui, cx, add, "Add Send    ", ink, None);
        if ui.interact(add, base.with("add"), Sense::click()).clicked() {
            self.send_menu = Some((None, add.center()));
        }
        if let Some(add) = f.midi_add.map(|r| r / ppp) {
            add_row(ui, cx, add, "Add MIDI Send    ", ink, None);
            if ui
                .interact(add, base.with("add midi"), Sense::click())
                .clicked()
            {
                self.midi_menu = Some(add.center());
            }
        }
        if let Some(row) = f.disconnected {
            let label = "Disconnected from MASTER";
            widgets::text_label(
                ui,
                cx,
                row / ppp,
                label,
                FontSize::Pt10,
                Align2::CENTER_CENTER,
                text,
            );
        }
    }

    /// A drum pad's SENDS in `f` (its own rack shows; `pad` its slot id), as a channel's: the header; the `OUT` row,
    /// where the pad plays (its channel, or the send channel its AUX, `LINk`@10, names), its swap icon picking that; a
    /// row per send of the pad's, past its own rack, beside its output; a row per MIDI send, which sends the pad's hits
    /// as notes of its own note; `Add Send` and `Add MIDI Send`. A send row's toggle and slider are slot params 0x1000
    /// / 0x2000 + the target's id (instance −`pad`), live param edits; every other edit is final.
    #[allow(clippy::too_many_arguments)]
    fn pad_sends(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        f: &SendsFlow,
        index: usize,
        channel: &mut Channel,
        pad: u32,
        ink: Color32,
        actions: &mut RackActions,
    ) {
        let m = cx.m;
        let (ppp, text) = (m.ppp(), cx.theme.colors.text.to_color32());
        let header = f.header / ppp;
        let (icon, label) = header.split_left_right_at_x(header.left() + header.width() / 10.0);
        draw_icon(ui.painter(), icon, IconId::Routing, text, 1.0, m);
        let align = Align2::LEFT_CENTER;
        widgets::text_label(ui, cx, label, "SENDS", FontSize::Pt10, align, text);
        let base = ui.id().with("pad sends").with(pad);
        let channel_name = channel.name.clone();
        let Some(slot) = slot_mut(channel, pad) else {
            return;
        };
        let name_of = |target: i32| {
            let named = self.targets.iter().find(|t| t.id == target);
            // Without the host's names: the master's, else the name a new send channel gets.
            named.map_or_else(
                || match target {
                    0 => "MASTER".to_owned(),
                    id => format!("Effect {id}"),
                },
                |t| t.name.clone(),
            )
        };
        let label = |ui: &mut Ui, rect, text: &str| {
            let align = Align2::CENTER_CENTER;
            widgets::text_label(ui, cx, rect, text, FontSize::Pt10, align, ink);
        };
        if let Some(&row) = f.rows.first() {
            let [tag, swap, name, rest, x] = send_row(ui, cx, row / ppp);
            label(ui, tag, "OUT");
            let target = slot.file.send_target;
            let out = if target >= 0 {
                name_of(target)
            } else {
                channel_name
            };
            label(ui, name.union(rest).union(x), &out);
            if icon_button(ui, cx, base.with("out"), swap, IconId::Swap, ink) {
                self.out_menu = Some(swap.center());
            }
        }
        let instance_id = -(pad as i32);
        let mut remove = None;
        let rows = f.rows.iter().skip(1);
        for (i, (send, &row)) in slot.file.sends.iter_mut().zip(rows).enumerate() {
            let [toggle, swap, name, level, x] = send_row(ui, cx, row / ppp);
            let target = send.target_channel_id;
            let id = base.with(i);
            let mut control = |param: i32, value: f32| {
                actions.params.push(ParamChange {
                    channel: index,
                    instance_id,
                    index: param,
                    value,
                });
            };
            let c = Control {
                menu: ParamMenu::Unbound,
                ..Control::new(id.with("enable"), toggle, "", ink, 1.0)
            };
            if widgets::toggle(ui, cx, &c, &mut send.enabled, |_| String::new()).changed() {
                control(0x1000 + target, send.enabled);
            }
            let c = Control {
                menu: ParamMenu::Unbound,
                value_above: Some(eframe::egui::Align::Center),
                ..Control::new(id.with("level"), level, "", ink, SEND_UNITY)
            };
            let text = |v| crate::params::CHANNEL_PARAMS[0].display_text(v);
            if widgets::h_slider(ui, cx, &c, &mut send.level, text).changed() {
                control(0x2000 + target, send.level);
            }
            if icon_button(ui, cx, id.with("swap"), swap, IconId::Swap, ink) {
                self.send_menu = Some((Some(i), swap.center()));
            }
            label(ui, name, &name_of(target));
            if icon_button(ui, cx, id.with("remove"), x, IconId::Close, ink) {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            slot.file.sends.remove(i);
            actions.replace_song = true;
        }
        self.midi_sends(ui, cx, f, channel, ink, actions);
        let add = f.add / ppp;
        add_row(ui, cx, add, "Add Send    ", ink, None);
        if ui.interact(add, base.with("add"), Sense::click()).clicked() {
            self.send_menu = Some((None, add.center()));
        }
        if let Some(add) = f.midi_add.map(|r| r / ppp) {
            add_row(ui, cx, add, "Add MIDI Send    ", ink, None);
            if ui
                .interact(add, base.with("add midi"), Sense::click())
                .clicked()
            {
                self.midi_menu = Some(add.center());
            }
        }
    }

    /// The MIDI send rows in `f`, one per MIDI send of `channel`: as a send row, its toggle switches it on and off, a
    /// `MIDI` tag stands where the swap icon would, its target's name takes the rest of the room and its X removes it.
    /// Every edit is final: the engine prepares the forwarded notes ahead.
    fn midi_sends(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        f: &SendsFlow,
        channel: &mut Channel,
        ink: Color32,
        actions: &mut RackActions,
    ) {
        let ppp = cx.m.ppp();
        let base = ui.id().with("midi sends");
        let mut remove = None;
        let Some((_, list)) = send_lists(self.shown_pad(), channel) else {
            return;
        };
        for (i, (send, &row)) in list.iter_mut().zip(&f.midi_rows).enumerate() {
            let [toggle, tag, name, rest, x] = send_row(ui, cx, row / ppp);
            let id = base.with(i);
            let c = Control::new(id.with("enable"), toggle, "", ink, 1.0);
            let mut on = if send.enabled { 1.0 } else { 0.0 };
            if widgets::toggle(ui, cx, &c, &mut on, |_| String::new()).changed() {
                send.enabled = on > 0.5;
                actions.replace_song = true;
            }
            let label = |rect, text: &str| {
                let align = Align2::CENTER_CENTER;
                widgets::text_label(ui, cx, rect, text, FontSize::Pt10, align, ink);
            };
            label(tag, "MIDI");
            let target = send.target_channel_id;
            let named = self.targets.iter().find(|t| t.id == target);
            let fallback = || format!("Channel {target}");
            let name_text = named.map_or_else(fallback, |t| t.name.clone());
            label(name.union(rest), &name_text);
            if icon_button(ui, cx, id.with("remove"), x, IconId::Close, ink) {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            list.remove(i);
            actions.replace_song = true;
        }
    }

    /// The open `Add MIDI Send` menu, one column: the instrument and drum channels it may name ([`SendTarget::midi`])
    /// that the channel (or the shown drum pad, [`Self::pad_slot`]) does not send to yet, or a dimmed `No channel to
    /// send to`. A pick adds a MIDI send, on; a final edit.
    fn midi_menu(&mut self, ui: &Ui, cx: &UiCtx, channel: &mut Channel, actions: &mut RackActions) {
        let Some(at) = self.midi_menu else {
            return;
        };
        let Some((_, sends)) = send_lists(self.shown_pad(), channel) else {
            self.midi_menu = None;
            return;
        };
        let free = |t: &&SendTarget| t.midi && !sends.iter().any(|s| s.target_channel_id == t.id);
        let mut items: Vec<_> = (self.targets.iter().filter(free).enumerate())
            .map(|(row, t)| PopupItem::new(t.id, 0, row, t.name.clone()))
            .collect();
        if items.is_empty() {
            items.push(PopupItem {
                disabled: true,
                ..PopupItem::new(0, 0, 0, "No channel to send to")
            });
        }
        let ctx = ui.ctx();
        let r = popup::show(
            ctx,
            ui.id().with("midi menu"),
            at,
            ctx.content_rect(),
            &items,
            cx,
        );
        if r.close {
            self.midi_menu = None;
            ctx.request_repaint();
        }
        if let Some(id) = r.selected {
            sends.push(MidiSend {
                target_channel_id: id,
                enabled: true,
            });
            actions.replace_song = true;
        }
    }

    /// `channel`'s output bus as its sends now say (`RHED`[12]), by the targets' buses.
    fn settle_output(&self, channel: &mut Channel) {
        let buses: Vec<(i32, i32)> = (self.targets.iter())
            .filter(|t| t.bus >= 1)
            .map(|t| (t.id, t.bus))
            .collect();
        channel.output_bus = output_bus(&channel.file.sends, &buses);
    }

    /// The drum pad whose own rack and SENDS show ([`Self::pad_slot`]), by slot id; `None` for the channel's rack.
    fn shown_pad(&self) -> Option<u32> {
        self.pad_slot.filter(|_| self.pad.is_some())
    }

    /// The open send-target menu, one column: the offered targets the channel (or the shown drum pad) does not send to
    /// yet (for a swap, its own target shown current), then `Create FX Channel`. A pick adds a send at the defaults, or
    /// retargets the swapped one keeping its Enable and Level; a final edit.
    fn send_menu(&mut self, ui: &Ui, cx: &UiCtx, channel: &mut Channel, actions: &mut RackActions) {
        let Some((swap, at)) = self.send_menu else {
            return;
        };
        let pad = self.shown_pad();
        let Some((sends, _)) = send_lists(pad, channel) else {
            self.send_menu = None;
            return;
        };
        let own = swap.and_then(|i| sends.get(i)).map(|s| s.target_channel_id);
        let free = |t: &&SendTarget| {
            t.offered && (Some(t.id) == own || !sends.iter().any(|s| s.target_channel_id == t.id))
        };
        let mut items: Vec<_> = (self.targets.iter().filter(free).enumerate())
            .map(|(row, t)| PopupItem {
                current: Some(t.id) == own,
                ..PopupItem::new(SendPick::Target(t.id), 0, row, t.name.clone())
            })
            .collect();
        items.push(PopupItem::new(
            SendPick::Create,
            0,
            items.len(),
            "Create FX Channel",
        ));
        let ctx = ui.ctx();
        let r = popup::show(
            ctx,
            ui.id().with("send menu"),
            at,
            ctx.content_rect(),
            &items,
            cx,
        );
        if r.close {
            self.send_menu = None;
            ctx.request_repaint();
        }
        let at = swap.unwrap_or(sends.len());
        match r.selected {
            Some(SendPick::Create) => match pad {
                Some(pad) => actions.create_pad_send = Some((pad, at)),
                None => actions.create_send = Some(at),
            },
            Some(SendPick::Target(id)) if Some(id) != own => {
                match sends.get_mut(at) {
                    Some(send) => send.target_channel_id = id,
                    None => sends.push(SendState {
                        target_channel_id: id,
                        ..SendState::default()
                    }),
                }
                if pad.is_none() {
                    self.settle_output(channel);
                }
                actions.replace_song = true;
            }
            _ => {}
        }
    }

    /// The open `OUT` menu of the shown drum pad: where it plays, its channel (`LINk`@10 −1) or a send channel
    /// ([`SendTarget::offered`], not the master), its pick shown current. A pick is a final edit.
    fn out_menu(&mut self, ui: &Ui, cx: &UiCtx, channel: &mut Channel, actions: &mut RackActions) {
        let Some(at) = self.out_menu else {
            return;
        };
        let name = channel.name.clone();
        let slot = self.shown_pad().and_then(|id| slot_mut(channel, id));
        let Some(slot) = slot else {
            self.out_menu = None;
            return;
        };
        let current = slot.file.send_target;
        let offered = (self.targets.iter()).filter(|t| t.id != 0 && (t.offered || t.id == current));
        let picks = std::iter::once((-1, name)).chain(offered.map(|t| (t.id, t.name.clone())));
        let items: Vec<_> = (picks.enumerate())
            .map(|(row, (id, name))| PopupItem {
                current: id == current || (id == -1 && current < 0),
                ..PopupItem::new(id, 0, row, name)
            })
            .collect();
        let ctx = ui.ctx();
        let r = popup::show(
            ctx,
            ui.id().with("out menu"),
            at,
            ctx.content_rect(),
            &items,
            cx,
        );
        if r.close {
            self.out_menu = None;
            ctx.request_repaint();
        }
        if let Some(id) = r.selected.filter(|&id| id != current.max(-1)) {
            slot.file.send_target = id;
            actions.replace_song = true;
        }
    }

    /// A Modulator's (or a controller's) open `Clear` dropdown (0.0.30), in its ≡ menu's place as `Sidechain`'s:
    /// `Clear all`, then a clear for each target ([`clear_items`]). Each pick asks first, in a popup over the dropdown
    /// ([`clear_question`]): its `Clear` clears (a final edit) and closes both; its `Cancel`, a tap outside or Escape
    /// goes back to the dropdown. A tap outside the dropdown, or Escape, closes it; so does its last target going.
    fn clear_menu(
        &mut self,
        ui: &Ui,
        cx: &UiCtx,
        channel: &mut Channel,
        actions: &mut RackActions,
    ) {
        let Some((id, at)) = self.clear_menu else {
            self.clear_ask = None;
            return;
        };
        let targets: Vec<String> = (self.modulations.iter())
            .filter(|(m, _)| *m == id)
            .map(|(_, name)| name.clone())
            .collect();
        if channel.rack.get(id).is_none() || targets.is_empty() {
            (self.clear_menu, self.clear_ask) = (None, None);
            return;
        }
        let ctx = ui.ctx();
        let bounds = ctx.content_rect();
        let menu = ui.id().with(("clear menu", id));
        let items = clear_items(&targets);
        // The question first (it takes Escape), over the dropdown, which waits under it.
        if let Some(pick) = self.clear_ask {
            let ask = menu.with("ask");
            let r = popup::show(ctx, ask, at, bounds, &clear_question(pick, &targets), cx);
            popup::show(ctx, menu, at, bounds, &items, cx);
            popup::raise(ctx, ask);
            match r.selected {
                Some(true) => {
                    let modulations = &mut channel.file.modulations;
                    actions.replace_song |= match pick {
                        ClearPick::All => clear_all(modulations, id),
                        ClearPick::One(k) => clear_target(modulations, id, k),
                    };
                    (self.clear_menu, self.clear_ask) = (None, None);
                }
                Some(false) => self.clear_ask = None,
                None if r.close => self.clear_ask = None,
                None => return,
            }
            ctx.request_repaint();
            return;
        }
        let r = popup::show(ctx, menu, at, bounds, &items, cx);
        if let Some(pick) = r.selected {
            self.clear_ask = Some(pick);
            ctx.request_repaint();
        } else if r.close {
            self.clear_menu = None;
            ctx.request_repaint();
        }
    }

    /// The open sidechain menu of a card's module: `Off`, then each channel that may key it ([`SendTarget::key`]) by
    /// name, and each drum channel whose pads may key it alone ([`ModuleInstance::key_pad`]; the rack's own channel's
    /// first, and those are only that). Every row is a pick ([`popup::picks`]): a tap picks and keeps the menu open, a
    /// second tap on the same row soon after (a double tap; one on another row only picks that) picks and closes it.
    /// Names are cut to [`KEY_NAME_W`]. A drum channel's row (marked `›`) picks the whole of it (where it may key it)
    /// and opens a dropdown of its pads beside the list, never over it ([`key_layout`]), from its top, [`KEY_PAD_ROWS`]
    /// to a column ([`key_pads_menu`]); the menu opens with it showing for a drum that keys the module already. With
    /// the dropdown open, a tap on the list acts there; a tap outside both, or Escape, closes both. The current pick
    /// shows current (a pad's drum too). A pick is a final edit, which rebuilds the engine.
    fn key_menu(&mut self, ui: &Ui, cx: &UiCtx, channel: &mut Channel, actions: &mut RackActions) {
        let Some((id, at)) = self.key_menu else {
            (self.key_drum, self.key_last) = (None, None);
            return;
        };
        let painter = ui.painter();
        let cut = |pads: Vec<(u32, String)>| -> Vec<(u32, String)> {
            (pads.into_iter())
                .map(|(pad, name)| (pad, key_name(painter, &name, cx.m)))
                .collect()
        };
        let own = (channel.id, channel.name.clone(), cut(key_pads(channel)));
        let Some(module) = channel.rack.get_mut(id) else {
            self.key_menu = None;
            return;
        };
        let current = match (module.sidechain, module.key_pad) {
            (None, _) => KeyRow::Off,
            (Some(source), None) => KeyRow::Channel(source),
            (Some(source), Some(pad)) => KeyRow::Pad(source, pad),
        };
        let mut rows: Vec<KeySource> = Vec::new();
        if !own.2.is_empty() {
            rows.push((own.0, own.1, false, own.2));
        }
        for t in &self.targets {
            let whole = t.key || current == KeyRow::Channel(t.id);
            if whole || !t.pads.is_empty() {
                rows.push((t.id, t.name.clone(), whole, cut(t.pads.clone())));
            }
        }
        let off = PopupItem {
            current: current == KeyRow::Off,
            ..PopupItem::new(KeyRow::Off, 0, 0, "Off")
        };
        let mut items = vec![off];
        for (row, (source, name, _, pads)) in rows.iter().enumerate() {
            let label = key_row_label(&key_name(painter, name, cx.m), pads);
            items.push(PopupItem {
                current: current == KeyRow::Channel(*source)
                    || matches!(current, KeyRow::Pad(s, _) if s == *source),
                ..PopupItem::new(KeyRow::Channel(*source), 0, row + 1, label)
            });
        }
        popup::picks(&mut items);
        let ctx = ui.ctx();
        let bounds = ctx.content_rect();
        let menu = ui.id().with("key menu");
        let pads = (self.key_drum)
            .and_then(|drum| rows.iter().find(|r| r.0 == drum && !r.3.is_empty()))
            .map(|r| key_pad_items(r.0, &r.3, current));
        // The list moves aside, if it must, so that the dropdown fits beside it.
        let list = popup::popup_rect(ctx, &items, at, bounds, cx.m);
        let (shift, pads_min) = match &pads {
            Some(p) => key_layout(
                list,
                popup::popup_rect(ctx, p, at, bounds, cx.m).size(),
                bounds,
            ),
            None => (0.0, list.right_top()),
        };
        let (at, list) = (at + vec2(shift, 0.0), list.translate(vec2(shift, 0.0)));
        // The list first (it dims the screen under itself; it takes Escape, which closes both), then the pads' dropdown
        // over it.
        let r = popup::show(ctx, menu, at, bounds, &items, cx);
        let (mut selected, mut close) = (r.selected, r.close);
        if let Some(p) = pads {
            let (pad, outside) = key_pads_menu(ctx, cx, menu, (pads_min, bounds), &p);
            selected = selected.or(pad);
            // A tap outside the dropdown acts on the list where it lands there, else closes both.
            let tap = ctx.input(|i| i.pointer.interact_pos());
            match tap.filter(|&q| outside && list.contains(q)) {
                Some(q) => selected = popup::item_at(ctx, &items, (at, bounds), q, cx.m),
                None => close |= outside,
            }
        }
        // A double tap closes the menu only when both taps landed on the same row (another row's tap just picks).
        if let Some(row) = selected {
            let double = ctx.input(|i| {
                i.pointer
                    .button_double_clicked(eframe::egui::PointerButton::Primary)
            });
            close |= double && self.key_last == Some(row);
            self.key_last = Some(row);
        }
        let mut pick: Option<KeyPick> = match selected {
            Some(KeyRow::Pad(s, pad)) => Some((Some(s), Some(pad))),
            _ => None,
        };
        match selected {
            Some(KeyRow::Off) => pick = Some((None, None)),
            Some(KeyRow::Channel(source)) => {
                let (_, _, whole, pads) = rows.iter().find(|r| r.0 == source).expect("listed");
                self.key_drum = (!pads.is_empty()).then_some(source);
                if *whole {
                    pick = Some((Some(source), None));
                }
            }
            Some(KeyRow::Pad(..)) | None => {}
        }
        if let Some(pick) = pick.filter(|&p| p != (module.sidechain, module.key_pad)) {
            (module.sidechain, module.key_pad) = pick;
            actions.replace_song = true;
        }
        if close {
            (self.key_menu, self.key_drum, self.key_last) = (None, None, None);
            ctx.request_repaint();
        }
    }

    /// Adds what one card's pass changed, `edits` on `module` of the song's channel `index`, to `actions`.
    fn absorb(
        &mut self,
        actions: &mut RackActions,
        index: usize,
        module: &ModuleInstance,
        edits: CardEdits,
    ) {
        actions.settings |= edits.stored;
        actions.open_patcher = edits
            .open_patcher
            .then_some(module.instance_id)
            .or(actions.open_patcher);
        actions.replace_song |= edits.replace_song;
        actions.touch = edits.touch.or(actions.touch);
        // A setting the engine derives app-thread data from at build rebuilds it once the pointer is up, as a
        // note-effect edit does; the others go out live.
        let (id, type_id) = (module.instance_id, module.type_id);
        let (rebuild, live): (Vec<_>, Vec<_>) =
            (edits.sent.into_iter()).partition(|&(key, _)| settings::rebuilds(type_id, key));
        self.note_edit |= !rebuild.is_empty();
        if type_id == slicer::TYPE_ID && !rebuild.is_empty() && !self.redetect.contains(&id) {
            self.redetect.push(id);
        }
        if edits.auto {
            actions.auto_clip = Some(id);
        }
        actions.replace_song |= edits.cleared;
        actions
            .setting_changes
            .extend(live.into_iter().map(|(key, value)| SettingChange {
                channel: index,
                instance_id: id,
                key,
                value,
            }));
        if edits.presets {
            actions.picker = Some(PresetTarget::Module(id));
        }
        if edits.step != 0 {
            actions.step_preset = Some((id, edits.step));
        }
        if edits.full {
            actions.lemon_full = Some(id);
        }
        let ccs = edits.ccs.into_iter().map(|(param, value)| ParamChange {
            channel: index,
            instance_id: 0,
            index: param,
            value,
        });
        actions.ccs.extend(ccs);
        match edits.press {
            Some(Press::Picker) => actions.soundfont = Some(id),
            // Another patch: a final edit, as a picked one is.
            Some(Press::Stepped) => actions.replace_song = true,
            None => {}
        }
        if edits.sample || three_osc::custom_picked(module, &edits.changed) {
            actions.module_sample = Some(id);
        }
        self.report(actions, index, module, edits.changed);
    }

    /// A pending note-effect edit, or one of a setting the engine reads at build, asks for a new song once the pointer
    /// is up.
    fn settle(&mut self, ui: &Ui, actions: &mut RackActions) {
        if self.note_edit && !ui.input(|i| i.pointer.any_down()) {
            actions.replace_song = true;
            actions.redetect = std::mem::take(&mut self.redetect);
            self.note_edit = false;
        }
    }

    /// Adds the params `changed` on `module` to `actions`; a note effect's also call for a new song.
    fn report(
        &mut self,
        actions: &mut RackActions,
        channel: usize,
        module: &ModuleInstance,
        changed: Vec<i32>,
    ) {
        let note = module_spec(module.type_id).is_some_and(|s| s.role == Role::NoteEffect);
        for index in changed {
            self.note_edit |= note || honeydew_audio::lemon::rebuilds(module.type_id, index);
            actions.params.push(ParamChange {
                channel,
                instance_id: module.instance_id,
                index,
                value: module.param(index).unwrap_or_default(),
            });
        }
    }

    /// One card in `card` (points): background, header row and, unless minimized (or `minimized`, every card while one
    /// is held), the module panel, and over it all its outline (0.0.27): a t-wide rim inside its edge, the floating
    /// buttons' (`background` mixed 30 % toward `text`), so that each module's end shows. `channel_kind` is the panel's
    /// flag of that name: 1 on an audio-input channel, 2 on any other.
    #[allow(clippy::too_many_arguments)]
    fn card(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        card: Rect,
        module: &mut ModuleInstance,
        minimized: bool,
        ink: Color32,
        channel_kind: usize,
    ) -> CardEdits {
        let edits = self.card_inner(ui, cx, card, module, minimized, ink, channel_kind);
        ui.painter().rect_stroke(
            card,
            cx.m.u(CARD_CORNER),
            card_outline(cx),
            StrokeKind::Inside,
        );
        edits
    }

    /// [`Self::card`] without its outline.
    #[allow(clippy::too_many_arguments)]
    fn card_inner(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        card: Rect,
        module: &mut ModuleInstance,
        minimized: bool,
        ink: Color32,
        channel_kind: usize,
    ) -> CardEdits {
        let (m, colors) = (cx.m, &cx.theme.colors);
        let (ppp, u) = (m.ppp(), m.u_px());
        let (text, fill) = (colors.text.to_color32(), colors.module_fill.to_color32());
        let id = module.instance_id;
        let base = ui.id().with(("rack card", id));
        // A `moduleFill` rounded rect, with nothing framing it.
        let corner = m.u(CARD_CORNER);
        ui.painter().rect_filled(card, corner, fill);

        // A plugin module is named after its plugin, and its presets and window are its own (its editor). A built-in
        // Lemon plugin's card shows its editor itself; an installed plugin with an editor window has the pop-out
        // button, the only cards that do, `Some(open)` here.
        let plugin = crate::song::plugin::is_plugin(module.type_id);
        let lemon = lemon_plugin(module);
        let window = match crate::plugins::state(self.channel_id, id) {
            Some(crate::plugins::State::Live(info))
                if lemon.is_none()
                    && info.has_editor
                    && info.stopped.is_none()
                    && info.editor_failed.is_none() =>
            {
                Some(info.editor_open)
            }
            _ => None,
        };
        // Issue #68: a Lemon card showing its editor has the full screen button in that cell.
        // Not in the Patcher: its cards have no maximize. A nested Patcher keeps its edit button there: it opens that
        // Patcher to edit.
        let nested_patcher = module.type_id == honeydew_audio::fx_chain::FX_CHAIN;
        let lemon_open =
            lemon.is_some() && crate::plugins::lemon_open(self.channel_id, id).is_some();
        let full = nested_patcher || (!self.patcher_drawing && lemon_open);
        let has_popout = window.is_some() || full;
        // A built-in Lemon plugin has the preset button too: the preset picker, over its presets and the user's
        // ([`crate::plugins::presets`]), as a native module's.
        let lemon_clap = lemon.map(|b| b.clap_id());
        let preset = match (lemon_clap, module.file.preset_name.as_str()) {
            (Some(_), "") => "Presets".to_owned(),
            (_, name) => name.to_owned(),
        };
        let preset_w = preset_width(text_width(ui, &preset, m.font_id(FontSize::Pt10)), m.u(1.0));
        let [toggle, icon, name, preset_rect, menu, popout, ..] =
            header_row(card * ppp, u, preset_w, false, has_popout).map(|r| r / ppp);
        // The module-name label (its cell in the header row) takes the card's own gestures, not the header's buttons.
        let header_id = base.with("header");
        // In the Patcher the name label takes no press (a node moves by its drag, and a header long press does not reorder
        // the rack): only an FX Chain node's name still takes a tap, which opens its own Patcher.
        let in_patcher_node =
            self.patcher_drawing && module.type_id != honeydew_audio::fx_chain::FX_CHAIN;
        let mut held = ui.interact(
            name,
            header_id,
            if in_patcher_node {
                Sense::hover()
            } else {
                Sense::click()
            },
        );
        let header = gesture::press(ui, &mut held, m, Vec2::length);
        let double_tap = widgets::double_tap(ui, header_id, &held);
        let mut edits = CardEdits {
            header,
            double_tap,
            open_patcher: module.type_id == honeydew_audio::fx_chain::FX_CHAIN && held.clicked(),
            ..CardEdits::default()
        };

        // Enable, p0. A module without params (an unknown type) shows it on and inert.
        let has_enable = !module.params.is_empty();
        let mut on = 1.0;
        let enable = module.params.first_mut().unwrap_or(&mut on);
        let linked = links::has(&panels::cc_links(ui), id, 0);
        let c = Control {
            disabled: !has_enable,
            menu: ParamMenu::bound(linked),
            ..Control::new(base.with("enable"), toggle, "", ink, 1.0)
        };
        if widgets::toggle(ui, cx, &c, enable, |_| String::new()).changed() {
            edits.changed.push(0);
        }
        let target = AutomationTarget {
            instance_id: id,
            param: 0,
        };
        edits.touch = Touch::new(target, widgets::signal(ui, c.id));
        // The header's icon buttons: a `text` icon on a `moduleFill` background, which is invisible on the card. A disc
        // would cut the icon down to fit it (`Button`'s rule), so the background is the rect and the icon a fixed size.
        // Rounded as the card is, so the ≡ (8 px in from its side) stays inside the card's corners.
        let icon_button = |id: Id, rect: Rect, icon: IconId| Button {
            icon: Some(icon),
            icon_scale: HEADER_ICON,
            corner,
            fill_on: fill,
            fill_off: fill,
            text_on: text,
            text_off: Some(text),
            ..Button::new(id, rect, "", false, colors)
        };
        let b = icon_button(base.with("icon"), icon, module_icon(module.type_id));
        let mut r = widgets::button(ui, cx, &b, true);
        // The dialog opens on a tap, a long press (mouse or touch) or a secondary click. Issue #68: an
        // instrument's level popup on a tap too, as an effect's.
        let long = gesture::long_press(ui, &mut r, m);
        if r.clicked_by(eframe::egui::PointerButton::Secondary) || long || r.clicked() {
            self.dialog = Some((id, icon.center()));
        }
        // Truncated, keeping 5 tail characters.
        let numbered = self
            .chain_numbers
            .get(&module.instance_id)
            .map(|n| format!("Patcher {n}"));
        let label = match &numbered {
            Some(name) => name.as_str(),
            None if plugin => module.title(),
            None => module_name(module.type_id),
        };
        let (label, font) = (label.to_owned(), m.font_id(FontSize::Pt12));
        // A sidechain's source and a Modulator's target, by name: 10 pt in the channel colour, at the label cell's right
        // 0.5 U short of the preset button, in at most half the cell, or with a target what the title leaves of it.
        let source = (module.key_source())
            .and_then(|id| self.targets.iter().find(|t| t.id == id))
            .map(|source| format!("SC: {}", source.name));
        // A pad's: its name (its channel's too when that is another).
        let pad_name = |(source, pad): (i32, u32)| {
            let named = |pads: &[(u32, String)]| {
                pads.iter()
                    .find(|(id, _)| *id == pad)
                    .map(|(_, name)| name.clone())
            };
            match self.targets.iter().find(|t| t.id == source) {
                Some(t) => named(&t.pads).map(|name| format!("SC: {} › {name}", t.name)),
                None => named(&self.own_pads).map(|name| format!("SC: {name}")),
            }
        };
        let source = source.or_else(|| module.pad_key().and_then(pad_name));
        // Every target it drives (0.0.25), those still there.
        let targets: Vec<&str> = (self.modulations.iter())
            .filter(|(k, name)| *k == id && !name.is_empty())
            .map(|(_, name)| name.as_str())
            .collect();
        let target = (!targets.is_empty()).then(|| targets.join("   "));
        let tags = [source, target.clone()];
        let tag = tags.into_iter().flatten().collect::<Vec<_>>().join("   ");
        let name = match (!tag.is_empty()).then_some(tag) {
            Some(tag) => {
                let small = m.font_id(FontSize::Pt10);
                let right = name.right() - m.u(0.5);
                let room = match target {
                    Some(_) => name.width() - text_width(ui, &label, font.clone()) - m.u(1.0),
                    None => 0.0,
                };
                let w = text_width(ui, &tag, small.clone()).min(room.max(name.width() / 2.0));
                let at = name.with_min_x(right - w).with_max_x(right);
                widgets::truncated(ui.painter(), at, Align2::RIGHT_CENTER, &tag, small, ink, 0);
                name.with_max_x(at.left() - m.u(0.25))
            }
            None => name,
        };
        widgets::truncated(
            ui.painter(),
            name,
            Align2::LEFT_CENTER,
            &label,
            font,
            text,
            5,
        );
        if !plugin || lemon_clap.is_some() {
            // The name alone, a button that opens the preset browser: no ◀ / ▶ stepping (#98's are gone).
            preset_button(ui, cx, preset_rect, &preset, text);
        }
        let preset_tap = (!plugin || lemon_clap.is_some())
            && (ui.interact(preset_rect, base.with("preset"), Sense::click())).clicked();
        edits.presets = preset_tap;
        // The pop-out (icon 11) opens the plugin's own editor window, or brings it to the front; lit as a button is on
        // (`text`, its icon `moduleFill`) while the window is open.
        if let Some(open) = window {
            let b = Button {
                fill_on: text,
                text_on: fill,
                ..icon_button(base.with("popout"), popout, IconId::Detach)
            };
            if widgets::button(ui, cx, &b, open).clicked() {
                // A failure is kept by the host (`Info::editor_failed`) and shown on the card.
                let _ = crate::plugins::show_editor(self.channel_id, id, true);
            }
            crate::ui::tooltip::tip(ui, popout, "Open editor", None);
        }
        if full {
            // A Patcher card's button is an edit button: it opens the graph to edit, not a maximise.
            let patcher = module.type_id == honeydew_audio::fx_chain::FX_CHAIN;
            let icon = if patcher {
                IconId::Pencil
            } else {
                IconId::Expand
            };
            let b = icon_button(base.with("full screen"), popout, icon);
            let pressed = widgets::button(ui, cx, &b, true).clicked();
            match patcher {
                true => edits.open_patcher |= pressed,
                false => edits.full = pressed,
            }
            crate::ui::tooltip::tip(
                ui,
                popout,
                if patcher { "Edit" } else { "Full screen" },
                None,
            );
        }
        let b = icon_button(base.with("menu"), menu, IconId::Menu);
        if widgets::button(ui, cx, &b, true).clicked() {
            self.card_menu = Some((id, menu.center()));
        }

        let shown = !(module.minimized || minimized);
        if let (true, Some(plugin)) = (shown, lemon) {
            let content = content_rect(card * ppp, self.card_height(module), u) / ppp;
            let state = self.lemon_cards.entry((self.channel, id)).or_default();
            if self.lemon_full == Some((self.channel, id)) {
                lemon_card::paint(ui, content, state);
                return edits;
            }
            // Its floating window drives the editor (two cards at two sizes would open it again each frame); this card
            // shows the same picture and takes touches too (0.0.27), as every other module works in both.
            let pair = (self.channel_id, id);
            if !self.floating
                && self.floated.contains(&pair)
                && lemon_card::mirror(ui, content, pair, state, m)
            {
                self.lemon_wheel |= lemon_card::over(state);
                return edits;
            }
            state.floating = self.floating;
            let running = lemon_card::show(ui, content, self.channel_id, id, plugin, state, m);
            self.lemon_wheel |= lemon_card::over(state);
            if running {
                edits.sample = lemon_card::wants_file(state);
                return edits;
            }
        }
        if shown && ui_height(module.type_id).is_some() {
            let content = content_rect(card * ppp, self.card_height(module), u) / ppp;
            if module.type_id == honeydew_audio::fx_chain::FX_CHAIN {
                // Its body is the Patcher's canvas, drawn by the rack (`patcher_body`).
            } else if plugin {
                let key = (self.channel, id);
                let state = self.plugin_cards.entry(key).or_default();
                let (moved, pressed) =
                    plugin_card::show(ui, cx, content, self.channel_id, module, state, ink);
                edits.changed.extend(moved);
                if let Some(p) = pressed {
                    edits.touch = Some(Touch {
                        target: AutomationTarget {
                            instance_id: id,
                            param: p,
                        },
                        pick: None,
                    });
                }
            } else {
                self.body(ui, cx, content, module, ink, channel_kind, &mut edits);
            }
        }
        edits
    }

    /// The Patcher page in the editor slot: a header with the close X and the chain's name, then the node canvas.
    fn show_patcher_page(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        _rack_px: Rect,
        index: usize,
        channel: &mut Channel,
        chain: i32,
    ) -> RackActions {
        let mut actions = RackActions::default();
        let rect = ui.max_rect();
        // Everything the page draws stays inside it, and the page takes every tap over it (the widgets added after
        // this one win), so nothing behind it, the view or the logo, is pressed through it.
        ui.set_clip_rect(rect);
        ui.interact(rect, ui.id().with("patcher page"), Sense::click_and_drag());
        let colors = &cx.theme.colors;
        // Over the background as the views are: the Displayer's backdrop blends it in.
        let fill = crate::ui::views::displayer::backdrop(ui.ctx(), colors.background.to_color32());
        ui.painter().rect_filled(rect, 0.0, fill);

        // No header of its own: the editor's close ribbon closes the Patcher, and the page starts at its top.
        let separator = rect.top();

        // The canvas takes the whole page: a node's card is maximised or minimised from its menu, inside the node.
        let graph_h = rect.height();
        let graph = Rect::from_min_max(
            pos2(rect.left(), separator),
            pos2(rect.right(), (separator + graph_h).min(rect.bottom())),
        );
        // The nodes' cards are drawn on copies, which go back into the rack, with their edits, after the canvas.
        let mut node_ids = crate::song::fx_chains::patcher_nodes(&channel.rack, chain);
        // A nested Patcher's nodes come too: its preview in the canvas draws them.
        let mut scan = 0;
        while scan < node_ids.len() {
            let id = node_ids[scan];
            scan += 1;
            if channel
                .rack
                .get(id)
                .is_some_and(|m| m.type_id == honeydew_audio::fx_chain::FX_CHAIN)
            {
                node_ids.extend(crate::song::fx_chains::patcher_nodes(&channel.rack, id));
            }
        }
        let mut cards: Vec<ModuleInstance> = (node_ids.iter())
            .filter_map(|&id| channel.rack.get(id).cloned())
            .collect();
        if let Some(at) = self.patcher_full.and_then(|id| channel.rack.index_of(id)) {
            // A node's fine-tune, full size: its own card, edited here, in place of the canvas.
            let module = &mut channel.rack.modules[at];
            let edits = self.card(ui, cx, graph, module, false, colors.accent.to_color32(), 2);
            // `absorb` takes the channel's index (its edits address the channel), not the module's.
            self.absorb(&mut actions, index, module, edits);
        } else if let Some(module) = channel.rack.get_mut(chain) {
            let mut graph_edits = CardEdits::default();
            let ink = channel_color(channel.hue, cx.theme).to_color32();
            let card_edits =
                self.patcher_canvas(ui, cx, graph, module, &mut graph_edits, &mut cards, ink);
            for card in cards {
                if let Some(index) = channel.rack.index_of(card.instance_id) {
                    channel.rack.modules[index] = card;
                }
            }
            for (id, edits) in card_edits {
                if let Some(at) = channel.rack.index_of(id) {
                    // The channel's index, as every other card's: the edit's param and setting changes address it.
                    self.absorb(&mut actions, index, &channel.rack.modules[at], edits);
                }
            }
            actions.settings |= graph_edits.stored;
            actions.replace_song |= graph_edits.replace_song;
            if let Some(at) = self.patcher_insert.take() {
                actions.open_browser = Some(at);
            }
            // A fine-tune press opens the module in its own editor, the card's `Float`.
            actions.float = self.patcher_float.take().or(actions.float);
        } else {
            self.patcher_page = None;
            actions.close = true;
            return actions;
        }

        // A node's menu opens its card full size here. A rack card's menu is the rack's: it is drawn here too, as the
        // rack draws it, so that it stays open.
        // A node's menu is the card's own: Minimise or Maximise opens its card inside the node (see `popups`).
        self.popups(ui, cx, index, channel, &mut actions);
        if let Some(request) = self.patcher_request.take()
            && self.run_patch_request(channel, chain, request)
        {
            actions.settings = true;
            actions.replace_song = true;
        }
        // A note effect's edit in the canvas asks for a new song too, as in the rack: its notes are built at the song's.
        self.settle(ui, &mut actions);

        actions
    }

    /// Runs a Patcher selection action on FX Chain `chain` of `channel`'s rack: `Copy` keeps the effects, `Delete` removes
    /// them and their wires, `Duplicate` and `Paste` add copies in series before the output. True when the rack changed.
    fn run_patch_request(
        &mut self,
        channel: &mut Channel,
        chain: i32,
        request: PatchRequest,
    ) -> bool {
        let rack = &mut channel.rack;
        match request.op {
            "Copy" | "Clone" | "Cut" => {
                let mut nodes = request.nodes.clone();
                nodes.retain(|&id| is_audio_effect(rack, id));
                nodes.sort_by_key(|&id| rack.index_of(id));
                let copies: Vec<ModuleInstance> = nodes
                    .iter()
                    .filter_map(|&id| rack.get(id).cloned())
                    .collect();
                // Only the wires between the copied effects go with them.
                let wires: Vec<(i32, i32)> = request
                    .wires
                    .iter()
                    .copied()
                    .filter(|(from, to)| nodes.contains(from) && nodes.contains(to))
                    .collect();
                if request.op == "Copy" || request.op == "Cut" {
                    self.patcher_clip = copies.clone();
                    self.patcher_clip_wires = wires.clone();
                }
                match request.op {
                    "Copy" => false,
                    // A cut is the copy, then the selected cards and wires go.
                    "Cut" => {
                        crate::song::fx_chains::delete_nodes(
                            rack,
                            chain,
                            &request.nodes,
                            &request.wires,
                        );
                        self.patcher_sel.clear();
                        true
                    }
                    _ => {
                        paste_graph(rack, chain, &copies, &wires);
                        self.patcher_sel.clear();
                        true
                    }
                }
            }
            "PasteOnWire" => {
                let copies = self.patcher_clip.clone();
                let wires = self.patcher_clip_wires.clone();
                if let Some(&wire) = request.wires.first() {
                    paste_on_wire(rack, chain, &copies, &wires, wire);
                }
                self.patcher_sel.clear();
                true
            }
            "PasteWired" => {
                let copies = self.patcher_clip.clone();
                let wires = self.patcher_clip_wires.clone();
                let from = request.wires.first().map(|&(from, _)| from);
                paste_graph_from(rack, chain, &copies, &wires, from);
                self.patcher_paste = None;
                self.patcher_drop = false;
                self.patcher_sel.clear();
                true
            }
            "Delete" => {
                crate::song::fx_chains::delete_nodes(rack, chain, &request.nodes, &request.wires);
                self.patcher_sel.clear();
                true
            }
            "Paste" => {
                let copies = self.patcher_clip.clone();
                let wires = self.patcher_clip_wires.clone();
                paste_graph(rack, chain, &copies, &wires);
                self.patcher_paste = None;
                self.patcher_drop = false;
                self.patcher_sel.clear();
                true
            }
            _ => false,
        }
    }

    /// Swipe-select: a swipe right on a card's header (before its long press, so the reorder is not touched) selects the
    /// card, a swipe left deselects it. The card follows the finger across and springs back when let go; the swipe
    /// selects once it has gone a third of the card's width, and it must be more sideways than up or down. With the
    /// finger still down, the cards its finger passes get the same change, and held in the view's top or bottom band the
    /// rack scrolls toward that edge (the further in, the faster, as the reorder does).
    fn swipe_select(&mut self, ui: &Ui, id: i32, card: Rect, header: gesture::Press, strip: Rect) {
        let (origin, pos, down) = ui.input(|i| {
            (
                i.pointer.press_origin(),
                i.pointer.latest_pos(),
                i.pointer.primary_down(),
            )
        });
        if !down {
            if self.swipe_select.is_some_and(|(swiping, _)| swiping == id) {
                self.swipe_select = None;
                self.swipe_orig.clear();
            }
            return;
        }
        let (Some(pos), Some(origin)) = (pos, origin) else {
            return;
        };
        match self.swipe_select {
            None => {
                let d = pos - origin;
                // The header's own press law measures vertical travel only, so the swipe is the pointer's movement.
                let swiping = !header.long
                    && !header.held
                    && self.drag.is_none()
                    // Only from the title strip: a swipe on the card's body (a plugin's keys) is the card's.
                    && strip.contains(origin)
                    && d.x.abs() > 2.0 * d.y.abs();
                if !swiping {
                    return;
                }
                let far = card.width() / 3.0;
                // The span counts from where the swipe began: the cards between that point and the finger take the
                // swipe's change. The swiped card's own top follows the scroll, so the point stays on it.
                if d.x > far {
                    self.swipe_select = Some((id, true));
                    self.swipe_anchor = origin.y - card.top();
                    self.swipe_top = card.top();
                    self.swipe_extreme = pos.x;
                } else if d.x < -far {
                    self.swipe_select = Some((id, false));
                    self.swipe_anchor = origin.y - card.top();
                    self.swipe_top = card.top();
                    self.swipe_extreme = pos.x;
                }
            }
            Some((swiping, select)) => {
                let mut select = select;
                if swiping == id {
                    self.swipe_top = card.top();
                    // A turn back by a third of a card, from the furthest the swipe went, flips it: right then left
                    // deselects, left then right selects, without lifting the finger.
                    let far = card.width() / 3.0;
                    if select {
                        self.swipe_extreme = self.swipe_extreme.max(pos.x);
                        if pos.x < self.swipe_extreme - far {
                            select = false;
                            self.swipe_extreme = pos.x;
                        }
                    } else {
                        self.swipe_extreme = self.swipe_extreme.min(pos.x);
                        if pos.x > self.swipe_extreme + far {
                            select = true;
                            self.swipe_extreme = pos.x;
                        }
                    }
                    self.swipe_select = Some((swiping, select));
                }
                // The cards between where the swipe began and where the finger is take the swipe's change. A card the
                // finger has turned back from goes back to how it was before the swipe touched it.
                // Only the cards between where the swipe began and the finger, so a plain swipe takes its own card.
                let anchor = self.swipe_top + self.swipe_anchor;
                let (lo, hi) = (anchor.min(pos.y), anchor.max(pos.y));
                if card.bottom() >= lo && card.top() <= hi {
                    let was = self.selected_modules.contains(&id);
                    self.swipe_orig.entry(id).or_insert(was);
                    if select {
                        self.selected_modules.insert(id);
                    } else {
                        self.selected_modules.remove(&id);
                    }
                    // Selected eases right, deselected left, and both hold until the swipe is let go.
                    let aim = if select {
                        SWIPE_NUDGE_U
                    } else {
                        -SWIPE_NUDGE_U
                    };
                    self.swipe_nudge.entry(id).or_insert((0.0, 0.0)).1 = aim;
                } else if let Some(was) = self.swipe_orig.remove(&id) {
                    if was {
                        self.selected_modules.insert(id);
                    } else {
                        self.selected_modules.remove(&id);
                    }
                    if let Some((_, aim)) = self.swipe_nudge.get_mut(&id) {
                        *aim = 0.0;
                    }
                }
            }
        }
    }

    /// Held in the view's top or bottom band, the rack scrolls toward that edge, whether the finger moves or not. The
    /// further the finger is into the band, the faster the scroll: 0.3 of its distance per frame, up to 40 points.
    fn edge_scroll(&mut self, ui: &Ui, cx: &UiCtx, f: &Flow, view: Rect, finger: Pos2) {
        let ppp = cx.m.ppp();
        // The view is in device pixels, the finger in points.
        let view = view / ppp;
        let band = cx.m.u(1.5);
        let push = if finger.y < view.top() + band {
            finger.y - (view.top() + band)
        } else if finger.y > view.bottom() - band {
            finger.y - (view.bottom() - band)
        } else {
            0.0
        };
        if push != 0.0 {
            // The scroll that puts the content's bottom at the view's bottom, from where it is now.
            let max_scroll = (self.scroll + f.bottom / ppp - view.bottom()).max(0.0);
            self.scroll = (self.scroll + push.clamp(-40.0, 40.0) * 0.3).clamp(0.0, max_scroll);
            ui.ctx().request_repaint();
        }
    }

    /// Patcher-style graph editor for an FX Chain: drag wires between ports or tap output then input.
    #[allow(clippy::too_many_arguments)]
    fn patcher_canvas(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        rect: Rect,
        module: &mut ModuleInstance,
        edits: &mut CardEdits,
        cards: &mut [ModuleInstance],
        ink: Color32,
    ) -> Vec<(i32, CardEdits)> {
        use eframe::egui::{Align2, Sense};
        use honeydew_audio::fx_chain::FxEdge;

        let all_members = self
            .patcher_members
            .get(&module.instance_id)
            .cloned()
            .unwrap_or_default();
        let all_ids: Vec<i32> = all_members.iter().map(|(id, _)| *id).collect();
        let midi_ids = self
            .patcher_midi_members
            .get(&module.instance_id)
            .cloned()
            .unwrap_or_default();
        // One canvas holds both kinds: MIDI nodes (note effects, instruments) and audio nodes. A wire's kind is its
        // node's; the chain's input and output sit at either end of both.
        let is_midi = |id: i32| midi_ids.contains(&id);
        let instrument_ids = self
            .patcher_instrument_members
            .get(&module.instance_id)
            .cloned()
            .unwrap_or_default();
        // Each port has its kind (`port_kinds`); a wire's kind is the one its ports agree on, or it is refused.
        let kinds = |id: i32| port_kinds(id, is_midi(id), instrument_ids.contains(&id));
        let wire_midi = |from: i32, to: i32| wire_kind(kinds(from).1, kinds(to).0);
        // MIDI wires and ports are the theme's text colour; audio ones are the accent. Neither is a fixed orange.
        let midi_color = cx.theme.colors.text.to_color32();
        let members = all_members;
        let member_ids: Vec<i32> = all_ids.clone();
        let midi_node_ids: Vec<i32> = all_ids.iter().copied().filter(|&id| is_midi(id)).collect();
        // The audio graph's nodes: the audio nodes and the instruments (their audio out).
        let audio_graph_ids: Vec<i32> = all_ids
            .iter()
            .copied()
            .filter(|&id| !is_midi(id) || instrument_ids.contains(&id))
            .collect();
        let mut audio_edges = crate::song::fx_chains::graph(module.file.custom_data.as_deref());
        let mut midi_edges = crate::song::fx_chains::midi_graph(module.file.custom_data.as_deref());
        let stale = |edges: &[FxEdge], ids: &[i32]| {
            edges.iter().any(|edge| {
                (edge.from != 0 && !ids.contains(&edge.from))
                    || (edge.to != -1 && !ids.contains(&edge.to))
            })
        };
        // A wire to a node that is gone is not drawn, and the audio plays without it (`audio_edges`): the card and the
        // sound show the same wires.
        audio_edges.retain(|edge| {
            (edge.from == 0 || audio_graph_ids.contains(&edge.from))
                && (edge.to == -1 || audio_graph_ids.contains(&edge.to))
        });
        if stale(&midi_edges, &midi_node_ids) {
            midi_edges.clear();
        }
        let edges: Vec<FxEdge> = audio_edges
            .iter()
            .chain(midi_edges.iter())
            .cloned()
            .collect();
        // The canvas draws across the whole page (the page itself clips it): wires and dots that run past the canvas's
        // own edges, above it or below, are not cut off.
        let clip = ui.clip_rect();
        let painter = ui.painter_at(clip);
        let colors = &cx.theme.colors;
        let text = colors.text.to_color32();
        let muted = colors.text.to_color32().gamma_multiply(0.55);
        let unit = cx.m.u(1.0);
        // The canvas's border: a line round its edge, so the canvas reads as a whole. The nodes are drawn over it.
        // An effect is a full card; INPUT and OUTPUT are dots (their rects below).
        // An effect is its whole card at `NODE_SCALE` of the rack's; INPUT and OUTPUT are dots.
        let w = NODE_W_U * unit;
        let mut card_edits: Vec<(i32, CardEdits)> = Vec::new();
        let heights: HashMap<i32, f32> = cards
            .iter()
            .map(|m| {
                let mut draft = m.clone();
                draft.minimized = self.patcher_closed.contains(&m.instance_id);
                // A nested Patcher is drawn at the rack's Patcher height (`patcher_height`): its node box is that card.
                let height = match draft.type_id == honeydew_audio::fx_chain::FX_CHAIN {
                    true => self.card_height(&draft),
                    false => card_height(&draft),
                };
                (m.instance_id, NODE_SCALE * height * unit)
            })
            .collect();
        // The canvas is the whole page: a node's normalised position runs from 0 to 1 across it and down it, so every
        // edge of the page is reachable at any zoom. The page's size is fixed (the keyboard's default), so nodes stay
        // put.
        // Nodes stay in this area, which leaves the page's corners to the rack's pill (2.1 U in from the right), the
        // logo (top right) and the editor's tab (top middle), so no node hides under one. The border is the page's.
        let area = Rect::from_min_max(
            rect.min + vec2(0.3 * unit, 2.0 * unit),
            rect.max - vec2(0.3 * unit, 0.3 * unit),
        );
        let top = area.top();
        let travel = vec2(area.width().max(1.0), area.height().max(1.0));
        // A node's size in points at zoom 1: INPUT and OUTPUT are boxes, an effect its card.
        // A node's room: its box or card, with the ports' gap on either side of it.
        let gap = PORT_GAP_U * unit;
        let size_of = |id: i32| {
            if id <= 0 {
                vec2(BOX_W * unit + 2.0 * gap, 1.6 * unit)
            } else {
                vec2(
                    w + 2.0 * gap,
                    heights.get(&id).copied().unwrap_or(3.4 * unit),
                )
            }
        };
        // The largest x and y a node may have: its edges kept on the canvas, so no card is cut off by the page's edge.
        let max_x = |id: i32| (1.0 - size_of(id).x / travel.x).max(0.0);
        let max_y = |id: i32| (1.0 - size_of(id).y / travel.y).max(0.0);
        let key = (self.channel, module.instance_id);
        let positions = self.patcher_positions.entry(key).or_insert_with(|| {
            crate::song::fx_chains::graph_positions(module.file.custom_data.as_deref())
                .into_iter()
                .map(|position| (position.instance_id, pos2(position.x, position.y)))
                .collect()
        });
        // A node that Add module or Paste just made lands where the finger rested, and is saved with the canvas.
        if let Some((chain, at)) = self.patcher_place
            && chain == module.instance_id
        {
            let fresh: Vec<i32> = (members.iter())
                .map(|&(id, _)| id)
                .filter(|id| !positions.contains_key(id))
                .collect();
            if !fresh.is_empty() {
                self.patcher_place = None;
                for (n, id) in fresh.iter().enumerate() {
                    let y = (at.y + 0.12 * n as f32).min(1.0);
                    positions.insert(*id, pos2(at.x.clamp(0.0, max_x(*id)), y));
                }
                let saved: Vec<crate::song::fx_chains::NodePosition> = (positions.iter())
                    .map(|(&instance_id, p)| crate::song::fx_chains::NodePosition {
                        instance_id,
                        x: p.x,
                        y: p.y,
                    })
                    .collect();
                crate::song::fx_chains::store_graph_positions(&mut module.file.custom_data, &saved);
            }
        }
        positions.entry(0).or_insert(pos2(0.015, 0.08));
        positions.entry(-1).or_insert(pos2(max_x(-1), 0.68));
        for (i, &(id, _)) in members.iter().enumerate() {
            // Cards sit in two columns at the canvas's two edges, so a default layout never overlaps.
            let col = i % 2;
            let row = i / 2;
            positions.entry(id).or_insert(pos2(
                if col == 0 { 0.02 } else { max_x(id) },
                0.08 + row as f32 * 0.4,
            ));
        }
        positions.retain(|id, _| *id == 0 || *id == -1 || all_ids.contains(id));
        // Zoom and pan: wheel or pinch zooms about the canvas, dragging its empty part pans, and a double tap there
        // resets the view. The background is added before the nodes, so a node or port takes its own press.
        let view_key = (self.channel, module.instance_id);
        let (mut view_zoom, mut view_pan) = self
            .patcher_views
            .get(&view_key)
            .copied()
            .unwrap_or((1.0, eframe::egui::Vec2::ZERO));
        // The border is the limit a node stays inside, and it moves with the view: the area as the zoom and pan place it
        // (the nodes use the same mapping). A thin line in the grid colour, drawn before the nodes.
        let limit = Rect::from_min_size(
            pos2(area.left() + view_pan.x, area.top() + view_pan.y),
            vec2(area.width().max(1.0), area.height().max(1.0)) * view_zoom,
        );
        painter.rect_stroke(
            limit,
            0.0,
            Stroke::new(1.5, colors.grid.to_color32()),
            StrokeKind::Inside,
        );
        let background = ui.interact(
            rect,
            ui.id().with(("fx graph background", module.instance_id)),
            Sense::click_and_drag(),
        );
        // A pinch zooms about the finger (or the pointer), which stays over the same point of the canvas. The check
        // is the touch's position, not the hover: a touch screen has none.
        let pinch = ui.input(|input| input.zoom_delta());
        let touch_at = ui
            .input(|input| input.pointer.interact_pos())
            .filter(|p| rect.contains(*p));
        if pinch != 1.0
            && let Some(anchor) = touch_at
        {
            let origin = pos2(area.left(), top);
            let old = view_zoom;
            view_zoom = (view_zoom * pinch).clamp(ZOOM_MIN, ZOOM_MAX);
            let world = (anchor - origin - view_pan) / old;
            view_pan = anchor - origin - world * view_zoom;
        }
        if background.dragged()
            && self.patcher_drag.is_none()
            && self.patcher_pick.is_none()
            && self.patcher_marquee.is_none()
        {
            view_pan += background.drag_delta();
        }
        self.patcher_views.insert(view_key, (view_zoom, view_pan));
        let mut nodes = Vec::with_capacity(members.len() + 2);
        for id in std::iter::once(0)
            .chain(member_ids.iter().copied())
            .chain(std::iter::once(-1))
        {
            let stored = positions.get(&id).copied().unwrap_or(pos2(0.5, 0.5));
            let normalized = pos2(
                stored.x.clamp(0.0, max_x(id)),
                stored.y.clamp(0.0, max_y(id)),
            );
            // The drawn node is its card or box; the gap on either side of it holds its ports.
            let size = size_of(id) - vec2(2.0 * gap, 0.0);
            nodes.push((
                id,
                Rect::from_min_size(
                    pos2(
                        area.left()
                            + normalized.x * travel.x * view_zoom
                            + view_pan.x
                            + gap * view_zoom,
                        top + normalized.y * travel.y * view_zoom + view_pan.y,
                    ),
                    size * view_zoom,
                ),
            ));
        }
        let scale = view_zoom;
        let port_center = |id: i32, output: bool| {
            nodes.iter().find(|(node, _)| *node == id).map(|(_, node)| {
                let x = match output {
                    true => node.right() + gap * scale,
                    false => node.left() - gap * scale,
                };
                pos2(x, node.center().y)
            })
        };
        // The chain's instrument sounds in at INPUT, so an audio wire from INPUT is drawn from the instrument's output.
        let instrument_out = instrument_ids
            .iter()
            .copied()
            .filter(|&inst| port_center(inst, true).is_some())
            .min();
        // A wire's opacity follows its strength (`wire_opacity`), MIDI or audio; its colour is its kind's.
        let gains = crate::song::fx_chains::wire_gains(module.file.custom_data.as_deref());
        for edge in &edges {
            let from = match instrument_out {
                Some(inst) if edge.from == 0 && wire_midi(edge.from, edge.to) != Some(true) => inst,
                _ => edge.from,
            };
            if let (Some(a), Some(b)) = (port_center(from, true), port_center(edge.to, false)) {
                let direction = (b - a).normalized();
                let tip = b - direction * (0.18 * unit * view_zoom);
                let base = tip - direction * (0.17 * unit * view_zoom);
                let wing = vec2(-direction.y, direction.x) * (0.1 * unit * view_zoom);
                // A wire's colour is its kind's (the ink when selected); its opacity is its strength's, MIDI or audio.
                let selected_wire = self
                    .patcher_sel
                    .contains(&PatchSel::Wire(edge.from, edge.to));
                let midi_wire = wire_midi(edge.from, edge.to) == Some(true);
                let alpha = wire_opacity(&gains, edge.from, edge.to);
                let wire = match (selected_wire, midi_wire) {
                    (true, _) => ink.gamma_multiply(alpha),
                    (false, true) => midi_color.gamma_multiply(alpha),
                    (false, false) => port_grey(ink).gamma_multiply(alpha),
                };
                // A wire stronger than 100% has a white outline, gapped from the wire as a selected dot's is, and faint at
                // 100% up to full at 200% (its opacity is the strength past 100%).
                let boost = wire_boost(&gains, edge.from, edge.to);
                if boost > 0.0 {
                    let gap_w = 0.18 * unit * view_zoom;
                    painter.line_segment(
                        [a, tip],
                        Stroke::new(
                            3.5 * view_zoom + 2.0 * gap_w,
                            colors.background.to_color32(),
                        ),
                    );
                    painter.line_segment(
                        [a, tip],
                        Stroke::new(
                            3.5 * view_zoom + 2.0 * gap_w + 4.0 * view_zoom,
                            Color32::WHITE.gamma_multiply(boost),
                        ),
                    );
                }
                painter.line_segment([a, tip], Stroke::new(3.5 * view_zoom, wire));
                painter.add(Shape::convex_polygon(
                    vec![tip, base + wing, base - wing],
                    wire,
                    Stroke::NONE,
                ));
            }
        }
        let mut requested_wire = None;
        let card_id = module.instance_id;
        // Each output port's touch zone (as its own widget's, below): a drag that starts in one is that port's wire,
        // whichever card's widget egui gave the press (a card drawn later can overlap the port).
        let out_zones: Vec<(i32, Rect)> = nodes
            .iter()
            .filter(|(id, _)| *id != -1)
            .filter_map(|&(id, _)| {
                let at = port_center(id, true)?;
                let radius = 0.22 * unit * view_zoom;
                let hit = if id <= 0 {
                    4.0 * radius
                } else {
                    (4.0 * radius).max(1.8 * unit * view_zoom)
                };
                Some((id, Rect::from_center_size(at, vec2(hit, hit))))
            })
            .collect();
        for (id, node_rect) in nodes.iter().copied() {
            // The card is outlined when selected; a wire drawn from its output outlines that dot instead.
            let selected = self.patcher_sel.contains(&PatchSel::Node(id));
            let picked = self.patcher_pick == Some(id);
            // The Patcher's colour is the channel's (the rack pill's): the selection, the ports and the wires take it.
            let accent = ink;
            // The dots read as ports (0.36 U radius, 0.72 U across).
            let port_radius = 0.22 * unit * view_zoom;
            // The whole card is the node's grab, registered before the card is drawn: its controls win their own taps
            // (the toggle, the ⋮ menu, the mix), and a drag anywhere else on the card moves the node. INPUT and OUTPUT
            // are grabbed by their box.
            // A card's grab is its title strip only (at least 2 U tall, whatever the zoom): a drag on the card's body
            // belongs to the card (a plugin's keys, its controls), not to the node. INPUT and OUTPUT are their boxes.
            // A compact node (its card closed in the Patcher) is a box, grabbed whole.
            let compact = id > 0 && self.patcher_closed.contains(&id);
            let grab = match id > 0 && !compact {
                true => {
                    let strip =
                        cx.m.scaled(NODE_SCALE * view_zoom)
                            .u(CARD_HEADER)
                            .max(2.0 * unit);
                    let strip = strip.min(node_rect.height());
                    Rect::from_min_size(node_rect.min, vec2(node_rect.width(), strip))
                }
                false => node_rect,
            };
            let body = ui.interact(
                grab,
                ui.id().with(("fx graph node", card_id, id)),
                Sense::click_and_drag(),
            );
            if compact {
                // A compact node is a box, as INPUT and OUTPUT are, outlined in the card's colour with its name wrapped
                // inside. A double tap opens the card.
                let corner = CARD_CORNER * unit * view_zoom;
                let fill = cx.theme.colors.control_fill.to_color32();
                painter.rect_filled(node_rect, corner, fill);
                painter.rect_stroke(
                    node_rect.shrink(1.0),
                    corner,
                    card_outline(cx),
                    StrokeKind::Inside,
                );
                if let Some(card) = cards.iter().find(|m| m.instance_id == id) {
                    let inside = node_rect.shrink(0.2 * unit);
                    let galley = painter.layout(
                        card.title().to_owned(),
                        cx.m.font_id(FontSize::Pt10),
                        text,
                        inside.width().max(1.0),
                    );
                    painter
                        .with_clip_rect(node_rect)
                        .galley(inside.min, galley, text);
                }
                if selected {
                    painter.rect_stroke(
                        node_rect.shrink(1.0),
                        corner,
                        Stroke::new(2.0, accent),
                        StrokeKind::Inside,
                    );
                }
                if body.double_clicked() {
                    self.patcher_closed.remove(&id);
                }
            } else if id > 0 {
                // The whole card, drawn at the node's scale: its controls take their own taps; the header moves it.
                let scaled = cx.m.scaled(NODE_SCALE * view_zoom);
                let node_cx = crate::ui::UiCtx {
                    theme: cx.theme,
                    m: &scaled,
                };
                // A nested Patcher's nodes, for its preview: its members among the canvas's copies.
                let kids: Vec<ModuleInstance> = {
                    let ids: Vec<i32> = (self.patcher_members.get(&id))
                        .map(|members| members.iter().map(|(i, _)| *i).collect())
                        .unwrap_or_default();
                    cards
                        .iter()
                        .filter(|m| ids.contains(&m.instance_id))
                        .cloned()
                        .collect()
                };
                if let Some(card) = cards.iter_mut().find(|m| m.instance_id == id) {
                    let original = card.minimized;
                    let shown = !self.patcher_closed.contains(&id);
                    card.minimized = !shown;
                    // Cut at the canvas's border: an open card does not show past it.
                    let outer = ui.clip_rect();
                    ui.set_clip_rect(outer.intersect(clip));
                    let drawn = self.card(ui, &node_cx, node_rect, card, false, ink, 2);
                    ui.set_clip_rect(outer);
                    // A nested Patcher shows its graph in its body, as a rack's Patcher does (`patcher_body`).
                    if shown && card.type_id == honeydew_audio::fx_chain::FX_CHAIN {
                        let (ppp, u) = (node_cx.m.ppp(), node_cx.m.u_px());
                        let height = self.card_height(card);
                        let body = content_rect(node_rect * ppp, height, u) / ppp;
                        self.patcher_preview(ui, &node_cx, body, card, &kids, ink);
                    }
                    card.minimized = original;
                    card_edits.push((id, drawn));
                }
                if selected {
                    // The card's own corner (its scale's `CARD_CORNER`), drawn over the card's edge.
                    painter.rect_stroke(
                        node_rect.shrink(1.0),
                        CARD_CORNER * unit * NODE_SCALE * view_zoom,
                        Stroke::new(2.0, accent),
                        StrokeKind::Inside,
                    );
                }
            }
            // INPUT and OUTPUT are boxes with their name in them: the box is what moves, and its dot is the port.
            if id <= 0 {
                let fill = cx.theme.colors.control_fill.to_color32();
                painter.rect_filled(node_rect, CARD_CORNER * unit * view_zoom, fill);
                painter.rect_stroke(
                    node_rect.shrink(1.0),
                    CARD_CORNER * unit * view_zoom,
                    Stroke::new(2.0, accent),
                    StrokeKind::Inside,
                );
                let name = if id == 0 { "Input" } else { "Output" };
                painter.text(
                    node_rect.center(),
                    Align2::CENTER_CENTER,
                    name,
                    cx.m.scaled(view_zoom).font_id(FontSize::Pt10),
                    text,
                );
            }
            let in_port = pos2(node_rect.left() - gap * view_zoom, node_rect.center().y);
            let out_port = pos2(node_rect.right() + gap * view_zoom, node_rect.center().y);
            // A triangle is MIDI, a square audio, a circle either (the chain's INPUT and OUTPUT). The colour follows the
            // side: an input is white, an output orange, so a port's direction reads at a glance.
            let (in_kind, out_kind) = kinds(id);
            let in_kind = if id == -1 { PortKind::Either } else { in_kind };
            let out_kind = if id == 0 { PortKind::Either } else { out_kind };
            // A connector from each dot to its card's edge, so the dot reads as that card's.
            if id != 0 {
                painter.line_segment(
                    [in_port, pos2(node_rect.left(), in_port.y)],
                    Stroke::new(2.0 * view_zoom, accent),
                );
                draw_port(&painter, in_port, port_radius, in_kind, port_grey(accent));
            }
            if id != -1 {
                painter.line_segment(
                    [out_port, pos2(node_rect.right(), out_port.y)],
                    Stroke::new(2.0 * view_zoom, accent),
                );
                draw_port(&painter, out_port, port_radius, out_kind, accent);
                if picked {
                    painter.circle_stroke(
                        out_port,
                        port_radius * 1.8,
                        Stroke::new(2.0 * view_zoom, accent),
                    );
                }
            }
            // A long press on a selected card opens the floating row over the selection, as a wire's does.
            let now = ui.input(|input| input.time);
            let press = ui.input(|input| input.pointer.press_start_time());
            // A press on a port's dot is that port's wire, not the card's long press (the header strip can overlap it).
            let hit = (4.0 * port_radius).max(1.8 * unit * view_zoom);
            let press_at_port = ui
                .input(|input| input.pointer.press_origin())
                .is_some_and(|at| {
                    [in_port, out_port]
                        .iter()
                        .any(|&port| Rect::from_center_size(port, vec2(hit, hit)).contains(at))
                });
            if id > 0
                && body.is_pointer_button_down_on()
                && !body.dragged()
                && !self.patcher_long
                && !press_at_port
                && press.is_some_and(|start| now - start >= 0.5)
            {
                self.patcher_long = true;
                // The long press on the name strip selects the card, and its menu opens over the selection.
                if !self.patcher_sel.contains(&PatchSel::Node(id)) {
                    self.patcher_sel.push(PatchSel::Node(id));
                }
                self.patcher_menu = true;
                if let Some(at) = ui.input(|input| input.pointer.interact_pos()) {
                    self.patcher_row.hold_at(at);
                }
                ui.ctx().request_repaint();
            }
            crate::ui::tooltip::tip(ui, node_rect, "Drag to move · drag a port to wire", None);
            // A tap on a card selects nothing and opens nothing: selection is by area or a long press's menu.
            if body.clicked() && id > 0 && !self.patcher_long {
                self.patcher_menu = false;
            }
            // A drag moves its card anywhere on the page, without selecting it; the empty canvas pans. INPUT and OUTPUT
            // move by their dots. Selection is by area or the card's Select module.
            if body.drag_started() {
                // A long press's menu stays up through the drag it may have started (the finger's slide).
                if !self.patcher_long {
                    self.patcher_menu = false;
                }
                let press = ui.input(|input| input.pointer.press_origin());
                match press.and_then(|at| out_zones.iter().find(|(_, zone)| zone.contains(at))) {
                    // A press on an output port is that port's wire, though egui gave the press to this card.
                    Some(&(port, _)) => {
                        self.patcher_pick = Some(port);
                        self.patcher_wiring = true;
                    }
                    None => {
                        self.patcher_drag = Some(id);
                        self.patcher_pick = None;
                    }
                }
            }
            // The moved nodes follow the finger by their own movement, so they stay under it at any zoom and pan.
            if self.patcher_drag == Some(id) && body.dragged() {
                let step = body.drag_delta() / (travel * view_zoom).max(vec2(1.0, 1.0));
                let selected_card = id > 0 && self.patcher_sel.contains(&PatchSel::Node(id));
                let movers: Vec<i32> = if selected_card {
                    (self.patcher_sel.iter())
                        .filter_map(|item| match item {
                            PatchSel::Node(node) if *node > 0 => Some(*node),
                            _ => None,
                        })
                        .collect()
                } else {
                    vec![id]
                };
                if let Some(saved) = self.patcher_positions.get_mut(&key) {
                    for mover in movers {
                        let at = saved.entry(mover).or_insert(pos2(0.5, 0.5));
                        *at = pos2(
                            (at.x + step.x).clamp(0.0, max_x(mover)),
                            (at.y + step.y).clamp(0.0, max_y(mover)),
                        );
                    }
                }
                ui.ctx().request_repaint();
            }
            if body.drag_stopped() && self.patcher_drag == Some(id) {
                self.patcher_drag = None;
                let saved: Vec<_> = self
                    .patcher_positions
                    .get(&key)
                    .into_iter()
                    .flat_map(|positions| positions.iter())
                    .filter(|(node, _)| all_ids.contains(*node) || **node <= 0)
                    .map(
                        |(&instance_id, position)| crate::song::fx_chains::NodePosition {
                            instance_id,
                            x: position.x,
                            y: position.y,
                        },
                    )
                    .collect();
                crate::song::fx_chains::store_graph_positions(&mut module.file.custom_data, &saved);
                edits.stored = true;
            }
            for (is_output, at) in [(false, in_port), (true, out_port)] {
                if (is_output && id == -1) || (!is_output && id == 0) {
                    continue;
                }
                // A port's touch target is wider than its dot, so a finger lands on it. A box's is only its dot's own,
                // so the rest of the box is the node's grab.
                let hit = if id <= 0 {
                    4.0 * port_radius
                } else {
                    (4.0 * port_radius).max(1.8 * unit * view_zoom)
                };
                let port = Rect::from_center_size(at, vec2(hit, hit));
                let response = ui.interact(
                    port,
                    ui.id().with(("fx graph port", card_id, id, is_output)),
                    Sense::click_and_drag(),
                );
                if is_output && response.drag_started() {
                    self.patcher_pick = Some(id);
                    self.patcher_wiring = true;
                }
                if is_output && response.clicked() {
                    if let Some(from) = self.patcher_pick.take() {
                        requested_wire = Some((from, id));
                    } else {
                        self.patcher_pick = Some(id);
                    }
                }
                if !is_output
                    && response.clicked()
                    && let Some(from) = self.patcher_pick.take()
                {
                    requested_wire = Some((from, id));
                }
            }
        }
        // The bar sits just above the keyboard's top, which the edit view reports each frame (`views/mod.rs`); pulled
        // down past the canvas's bottom, it stays at the canvas's bottom.
        let keys_top = ui
            .ctx()
            .data(|d| d.get_temp::<f32>(Id::new(PATCHER_KEYS_TOP)))
            .unwrap_or(rect.bottom())
            .min(rect.bottom());
        // The zoom in figures: − and + step it, and a tap on the figure resets it to 100 %. Drawn last, so no node
        // under them takes their taps. Each step keeps the canvas's centre in place.
        let bar = |x: f32, w: f32| {
            Rect::from_min_size(pos2(x, keys_top - 1.5 * unit), vec2(w, 1.1 * unit))
        };
        let minus = bar(rect.left() + 0.4 * unit, 1.2 * unit);
        let figure = bar(minus.right() + 0.15 * unit, 2.4 * unit);
        let plus = bar(figure.right() + 0.15 * unit, 1.2 * unit);
        let mut zoom_by: Option<f32> = None;
        for (r, label, name, by) in [
            (minus, "\u{2212}", "fx graph zoom out", 0.8),
            (plus, "+", "fx graph zoom in", 1.25),
        ] {
            let response = ui.interact(r, ui.id().with((name, card_id)), Sense::click());
            painter.rect_filled(r, 0.3 * unit, colors.module_fill.to_color32());
            painter.text(
                r.center(),
                Align2::CENTER_CENTER,
                label,
                cx.m.font_id(FontSize::Pt14),
                text,
            );
            if response.clicked() {
                zoom_by = Some(by);
            }
        }
        let reset = ui.interact(
            figure,
            ui.id().with(("fx graph zoom figure", card_id)),
            Sense::click(),
        );
        painter.rect_filled(figure, 0.3 * unit, colors.module_fill.to_color32());
        painter.text(
            figure.center(),
            Align2::CENTER_CENTER,
            format!("{:.0}%", view_zoom * 100.0),
            cx.m.font_id(FontSize::Pt12),
            text,
        );
        // A double click on the figure goes back to 100 % and the default place.
        if reset.double_clicked() {
            (view_zoom, view_pan) = (1.0, eframe::egui::Vec2::ZERO);
        }
        if let Some(by) = zoom_by {
            let anchor = rect.center();
            let origin = pos2(area.left(), top);
            let world = (anchor - origin - view_pan) / view_zoom;
            view_zoom = (view_zoom * by).clamp(ZOOM_MIN, ZOOM_MAX);
            view_pan = anchor - origin - world * view_zoom;
            self.patcher_views.insert(view_key, (view_zoom, view_pan));
            ui.ctx().request_repaint();
        }
        // The selection, as the piano roll's: a tap toggles a wire or effect in it and a tap on empty canvas clears it. A
        // long press does the same for a wire, or on empty canvas opens `Paste`. The floating row acts on it.
        self.patcher_closed.retain(|id| all_ids.contains(id));
        self.patcher_sel.retain(|item| match item {
            PatchSel::Node(id) => all_ids.contains(id),
            PatchSel::Wire(from, to) => edges.iter().any(|e| e.from == *from && e.to == *to),
        });
        // A wire is the straight segment its ports draw: the nearest one within reach, measured from the segment itself
        // (not its box), so a press on a wire picks that wire and not its neighbour.
        let reach = (1.0 * unit).max(8.0);
        let near_wire = |pointer: Pos2| {
            edges
                .iter()
                .filter_map(|edge| {
                    let (a, b) = port_center(edge.from, true).zip(port_center(edge.to, false))?;
                    let (ab, ap) = (b - a, pointer - a);
                    let t = (ap.dot(ab) / ab.length_sq().max(1.0)).clamp(0.0, 1.0);
                    let distance = (a + ab * t).distance(pointer);
                    (distance <= reach).then_some((distance, edge))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, edge)| PatchSel::Wire(edge.from, edge.to))
        };
        // The area select goes on while the button is held, whichever widget egui gave the press (a drag from the long
        // press would otherwise end at its first move).
        let held = ui.input(|input| input.pointer.primary_down());
        let down =
            background.is_pointer_button_down_on() || (self.patcher_marquee.is_some() && held);
        let pointer = ui.input(|input| input.pointer.interact_pos());
        if down
            && !background.dragged()
            && let Some(press) = ui.input(|input| input.pointer.press_start_time())
            && ui.input(|input| input.time) - press >= 0.5
        {
            ui.ctx().request_repaint();
            if !self.patcher_long
                && let Some(at) = pointer
            {
                self.patcher_long = true;
                match near_wire(at) {
                    Some(item) => {
                        if !self.patcher_sel.contains(&item) {
                            toggle_selected(&mut self.patcher_sel, item);
                        }
                        self.patcher_menu = true;
                        self.patcher_row.hold_at(at);
                    }
                    // A press on a card (its keys, a plugin's pad) is the card's, not the canvas's.
                    None if nodes.iter().any(|(_, r)| r.contains(at)) => {}
                    None => {
                        // A long press on empty canvas starts the area select: a slide boxes what it touches. Its row
                        // (`Paste`, `Add module`) shows at once, anchored where the finger rests, not on release.
                        self.patcher_sel.clear();
                        self.patcher_paste = Some(at);
                        self.patcher_drop = false;
                        self.patcher_row.hold_at(at);
                        self.patcher_marquee = Some((at, at));
                    }
                }
            }
        }
        if !down {
            let long = std::mem::take(&mut self.patcher_long);
            if background.clicked()
                && !long
                && let Some(at) = pointer
            {
                self.patcher_menu = false;
                match near_wire(at) {
                    // A tap selects nothing: a wire is selected by a long press or an area select.
                    Some(_) => {}
                    None => {
                        self.patcher_sel.clear();
                        self.patcher_paste = None;
                        self.patcher_drop = false;
                    }
                }
            }
        }
        // A wire drag: its line follows the pointer, and its release wires or opens the menu. Here, not on a port's
        // widget, so a drag egui gave to a card still wires.
        if self.patcher_wiring {
            if let Some(at) = ui.input(|input| input.pointer.interact_pos())
                && let Some(start) = self.patcher_pick.and_then(|from| port_center(from, true))
            {
                painter.line_segment([start, at], Stroke::new(3.5, ink));
            }
            if ui.input(|input| input.pointer.primary_down()) {
                ui.ctx().request_repaint();
            } else {
                self.patcher_wiring = false;
                let from = self.patcher_pick.take();
                let pointer = ui.input(|input| input.pointer.interact_pos());
                // The input port nearest the release, within reach: a wire never lands on a port further off.
                let reach = (1.6 * unit).max(0.36 * unit * 1.5);
                let to = pointer.and_then(|pointer| {
                    nodes
                        .iter()
                        .filter(|(node, _)| *node != 0)
                        .filter_map(|(node, _)| {
                            port_center(*node, false)
                                .map(|target| (*node, target.distance(pointer)))
                        })
                        .filter(|(_, distance)| *distance <= reach)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(node, _)| node)
                });
                // Or on a card's body: the card's input, as a port's release does.
                let to = to.or_else(|| {
                    let pointer = pointer?;
                    nodes
                        .iter()
                        .filter(|(node, _)| *node > 0 && Some(*node) != from)
                        .find(|(_, rect)| rect.contains(pointer))
                        .map(|(node, _)| *node)
                });
                // A wire dropped in empty canvas opens `Paste` or `Add module` where it was let go.
                if from.is_some()
                    && to.is_none()
                    && let Some(pointer) = pointer
                    && !nodes.iter().any(|(_, r)| r.contains(pointer))
                {
                    self.patcher_sel.clear();
                    self.patcher_menu = false;
                    self.patcher_paste = Some(pointer);
                    self.patcher_drop = true;
                    self.patcher_drop_from = from;
                    // The row shows at once where the wire was let go, as a long press's does.
                    self.patcher_row.hold_at(pointer);
                }
                if let (Some(from), Some(to)) = (from, to) {
                    requested_wire = Some((from, to));
                }
            }
        }
        // The area select, live: the nodes and wires its box touches are the selection. Its release with nothing caught
        // opens `Paste`, the empty canvas's long press as before.
        if let Some((from, to)) = self.patcher_marquee {
            let to = if down { pointer.unwrap_or(to) } else { to };
            let region = Rect::from_two_pos(from, to);
            let mut picked = Vec::new();
            for (id, node) in nodes.iter() {
                if *id > 0 && node.intersects(region) {
                    picked.push(PatchSel::Node(*id));
                }
            }
            for edge in &edges {
                let ends = port_center(edge.from, true).zip(port_center(edge.to, false));
                if let Some((a, b)) = ends
                    && segment_hits(a, b, region)
                {
                    picked.push(PatchSel::Wire(edge.from, edge.to));
                }
            }
            self.patcher_sel = picked;
            self.patcher_marquee = Some((from, to));
            crate::ui::clips::paint_marquee(&painter, region, cx);
            // A drag that has started is an area select: the long press's menu goes, and its release opens none.
            let dragged = from.distance(to) > 8.0;
            if dragged {
                self.patcher_paste = None;
                self.patcher_drop = false;
                self.patcher_menu = false;
            }
            if down {
                ui.ctx().request_repaint();
            } else {
                self.patcher_marquee = None;
                if self.patcher_sel.is_empty() && !dragged {
                    self.patcher_paste = Some(to);
                    self.patcher_drop = false;
                }
            }
        }
        let selected_nodes: Vec<i32> = (self.patcher_sel.iter())
            .filter_map(|item| match item {
                PatchSel::Node(id) => Some(*id),
                PatchSel::Wire(..) => None,
            })
            .collect();
        let selected_wires: Vec<(i32, i32)> = (self.patcher_sel.iter())
            .filter_map(|item| match item {
                PatchSel::Wire(from, to) => Some((*from, *to)),
                PatchSel::Node(_) => None,
            })
            .collect();
        let mut bounds: Option<Rect> = None;
        for item in &self.patcher_sel {
            let around = match *item {
                PatchSel::Node(id) => nodes.iter().find(|(n, _)| *n == id).map(|(_, r)| *r),
                PatchSel::Wire(from, to) => {
                    match (port_center(from, true), port_center(to, false)) {
                        (Some(a), Some(b)) => Some(Rect::from_two_pos(a, b).expand(4.0)),
                        _ => None,
                    }
                }
            };
            bounds = match (bounds, around) {
                (Some(x), Some(y)) => Some(x.union(y)),
                (None, y) => y,
                (x, None) => x,
            };
        }
        // The screen point as a canvas position (normalized), at the view the canvas is drawn with.
        let (zoom, pan) = (view_zoom, view_pan);
        let to_canvas = |p: Pos2| {
            pos2(
                ((p.x - area.left() - pan.x) / (travel.x * zoom)).clamp(0.0, 1.0),
                ((p.y - top - pan.y) / (travel.y * zoom)).clamp(0.0, 1.0),
            )
        };
        let only_wires = !self.patcher_sel.is_empty()
            && self
                .patcher_sel
                .iter()
                .all(|item| matches!(item, PatchSel::Wire(..)));
        // A long press on empty canvas (or an area select that caught nothing) opens `Paste`, or `Select All` when
        // there is nothing copied to paste.
        if self.patcher_sel.is_empty() {
            self.patcher_menu = false;
        }
        let labels: Vec<&str> = if self.patcher_sel.is_empty() {
            match self.patcher_paste {
                Some(_) if self.patcher_drop => match self.patcher_clip.is_empty() {
                    true => vec!["Add module"],
                    false => vec!["Paste", "Add module"],
                },
                Some(_) if !self.patcher_clip.is_empty() => {
                    vec!["Paste", "Select All", "Add module"]
                }
                Some(_) => vec!["Select All", "Add module"],
                _ => Vec::new(),
            }
        } else if !self.patcher_menu {
            Vec::new()
        } else if only_wires {
            // A wire's long press offers `Add module` between its two nodes, for one wire.
            match selected_wires[..] {
                [(from, to)]
                    if wire_midi(from, to) == Some(false) && !self.patcher_clip.is_empty() =>
                {
                    vec!["Add module", "Paste", "Delete"]
                }
                [_] => vec!["Add module", "Delete"],
                _ => vec!["Delete"],
            }
        } else if self.patcher_clip.is_empty() {
            vec!["Copy", "Cut", "Delete"]
        } else {
            vec!["Copy", "Cut", "Paste", "Delete"]
        };
        if labels.is_empty() {
            self.patcher_row.hide();
        } else {
            let anchor = bounds.or_else(|| {
                self.patcher_paste
                    .map(|at| Rect::from_min_size(at, vec2(1.0, 1.0)))
            });
            let sel = anchor.map(|rect| crate::ui::clips::Selection {
                rect,
                one_row: false,
                handles: &[],
            });
            let view = crate::ui::clips::GridView {
                grid: rect,
                map: [0.0, 0.0, 1.0, 1.0],
            };
            if let Some((i, _)) =
                self.patcher_row
                    .show(ui, "fx patcher row", sel, view, &labels, cx)
            {
                self.patcher_menu = false;
                let drop_from = self.patcher_drop_from.take();
                match labels[i] {
                    "Add module" if only_wires => {
                        if let [(from, to)] = selected_wires[..] {
                            // The new card lands midway between the wire's two cards, where the canvas puts it.
                            let nodes = self.patcher_positions.get(&(self.channel, card_id));
                            let spot = nodes.and_then(|at| {
                                let (a, b) = (at.get(&from)?, at.get(&to)?);
                                Some(((a.to_vec2() + b.to_vec2()) / 2.0).to_pos2())
                            });
                            self.patcher_place = spot.map(|mid| (card_id, mid));
                            self.patcher_insert = Some(InsertAt::Between {
                                chain: card_id,
                                from,
                                to,
                            });
                        }
                    }
                    "Add module" => {
                        self.patcher_place = self.patcher_paste.map(|p| (card_id, to_canvas(p)));
                        self.patcher_insert = Some(InsertAt::Into(card_id));
                        // The menu is spent: it does not stay up once the browser is open.
                        self.patcher_paste = None;
                        self.patcher_drop = false;
                    }
                    // A clipboard goes onto the selected wire, as Add module does, between its two cards.
                    "Paste" if only_wires => {
                        if let [(from, to)] = selected_wires[..] {
                            self.patcher_request = Some(PatchRequest {
                                op: "PasteOnWire",
                                nodes: Vec::new(),
                                wires: vec![(from, to)],
                            });
                        }
                    }
                    "Select All" => {
                        self.patcher_paste = None;
                        self.patcher_drop = false;
                        self.patcher_sel = member_ids
                            .iter()
                            .map(|&id| PatchSel::Node(id))
                            .chain(edges.iter().map(|e| PatchSel::Wire(e.from, e.to)))
                            .collect();
                    }
                    op => {
                        if op == "Paste" {
                            self.patcher_place =
                                self.patcher_paste.map(|p| (card_id, to_canvas(p)));
                            self.patcher_paste = None;
                            self.patcher_drop = false;
                        }
                        // A copy takes the wires between the selected effects with it, not only the selected wires.
                        let mut wires = selected_wires;
                        if op == "Copy" || op == "Clone" || op == "Cut" {
                            for edge in &edges {
                                let pair = (edge.from, edge.to);
                                if selected_nodes.contains(&edge.from)
                                    && selected_nodes.contains(&edge.to)
                                    && !wires.contains(&pair)
                                {
                                    wires.push(pair);
                                }
                            }
                        }
                        // A `Paste` of a wire dropped in empty canvas is wired from that wire's port.
                        let (op, wires) = match drop_from {
                            Some(from) if op == "Paste" => ("PasteWired", vec![(from, 0)]),
                            _ => (op, wires),
                        };
                        self.patcher_request = Some(PatchRequest {
                            op,
                            nodes: selected_nodes,
                            wires,
                        });
                    }
                }
            }
        }
        if let Some((from, to)) = requested_wire
            && wire_midi(from, to).is_some()
        {
            let changed = if wire_midi(from, to) == Some(true) {
                honeydew_audio::fx_chain::toggle_edge(&midi_node_ids, &mut midi_edges, from, to)
            } else {
                honeydew_audio::fx_chain::toggle_edge(&audio_graph_ids, &mut audio_edges, from, to)
            };
            if changed {
                crate::song::fx_chains::store_graph(&mut module.file.custom_data, &audio_edges);
                crate::song::fx_chains::store_midi_graph(&mut module.file.custom_data, &midi_edges);
                edits.stored = true;
                edits.replace_song = true;
            }
        }
        if members.is_empty() {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Add effects to this chain to create nodes",
                cx.m.font_id(FontSize::Pt10),
                muted,
            );
        }
        // A selected wire's strength: with exactly one wire selected, a slider in the zoom bar's row above the keyboard
        // (0–200 %, 100 % at its middle), right of the zoom figures. It drags freely; release makes the one undo step.
        if let [PatchSel::Wire(from, to)] = self.patcher_sel.as_slice() {
            let (from, to) = (*from, *to);
            let slider_id = Id::new(("patcher wire strength", module.instance_id, from, to));
            let saved = crate::song::fx_chains::wire_gains(module.file.custom_data.as_deref())
                .into_iter()
                .find(|(f, t, _)| (*f, *t) == (from, to))
                .map_or(1.0, |(_, _, gain)| gain);
            let mut value = ui
                .data(|d| d.get_temp::<f32>(slider_id))
                .unwrap_or(saved / 2.0);
            // The zoom controls' row (`bar` below) ends 5.5 U from the canvas's left edge.
            let left = rect.left() + 6.0 * unit;
            let width = (rect.right() - 0.4 * unit - left).clamp(4.0 * unit, 14.0 * unit);
            let cell =
                Rect::from_min_size(pos2(left, keys_top - 1.75 * unit), vec2(width, 1.6 * unit));
            // The number over the thumb: the strength in percent.
            let control = widgets::Control {
                value_above: Some(eframe::egui::Align::Center),
                ..widgets::Control::new(slider_id, cell, "Strength", ink, 0.5)
            };
            let response = widgets::h_slider(ui, cx, &control, &mut value, |v| {
                format!("{:.0}%", v * 200.0)
            });
            if response.drag_stopped() || (response.changed() && !response.dragged()) {
                ui.data_mut(|d| d.remove::<f32>(slider_id));
                let gain = value * 2.0;
                if (gain - saved).abs() > 1e-4 {
                    crate::song::fx_chains::store_wire_gain(
                        &mut module.file.custom_data,
                        from,
                        to,
                        gain,
                    );
                    edits.stored = true;
                    edits.replace_song = true;
                }
            } else if response.dragged() || response.changed() {
                ui.data_mut(|d| d.insert_temp(slider_id, value));
            }
        }
        card_edits
    }

    /// Draws only the selected node's full module card as a canvas inspector. Other modules remain graph nodes rather
    /// than becoming a stacked rack below the canvas.
    #[allow(clippy::too_many_arguments)]
    /// Draws FX Chain `chain`'s Patcher canvas in its card's body (`parent_rect`, the card's whole rect), as the Patcher
    /// page draws it, with the body's own edits: the card shows its nodes and wires, its full screen button opens them.
    fn patcher_body(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        parent_rect: Rect,
        chain: i32,
        rack: &mut Rack,
        ink: Color32,
        actions: &mut RackActions,
    ) {
        let (ppp, u) = (cx.m.ppp(), cx.m.u_px());
        let Some(parent) = rack.get(chain) else {
            return;
        };
        let body = content_rect(parent_rect * ppp, self.card_height(parent), u) / ppp;
        let node_ids = crate::song::fx_chains::patcher_nodes(rack, chain);
        let cards: Vec<ModuleInstance> = node_ids
            .iter()
            .filter_map(|&id| rack.get(id).cloned())
            .collect();
        let graph_edits = CardEdits::default();
        // The card's body is a preview of the graph, as VS Code's minimap is of the code: no touches, no zoom. The edit
        // button opens the graph to edit (`Overlay::PatcherFull`).
        if let Some(module) = rack.get(chain) {
            self.patcher_preview(ui, cx, body, module, &cards, ink);
        }
        let card_edits: Vec<(i32, CardEdits)> = Vec::new();
        for card in cards {
            if let Some(i) = rack.index_of(card.instance_id) {
                rack.modules[i] = card;
            }
        }
        for (id, edits) in card_edits {
            if let Some(i) = rack.index_of(id) {
                self.absorb(actions, i, &rack.modules[i], edits);
            }
        }
        actions.settings |= graph_edits.stored;
        actions.replace_song |= graph_edits.replace_song;
        if let Some(at) = self.patcher_insert.take() {
            actions.open_browser = Some(at);
        }
        actions.float = self.patcher_float.take().or(actions.float);
    }

    /// The card's preview of the graph: each node a small box and each wire a line, scaled into `rect` (the card's
    /// body). It paints only: it takes no touches and has no zoom.
    fn patcher_preview(
        &self,
        ui: &Ui,
        cx: &UiCtx,
        rect: Rect,
        module: &ModuleInstance,
        cards: &[ModuleInstance],
        ink: Color32,
    ) {
        let blob = module.file.custom_data.as_deref();
        let ids: Vec<i32> = (self.patcher_members.get(&module.instance_id))
            .map(|members| members.iter().map(|(id, _)| *id).collect())
            .unwrap_or_default();
        // A Patcher with no saved wiring is silent: its preview shows no audio wires.
        let audio = crate::song::fx_chains::graph(blob);
        let mut edges = audio;
        edges.extend(crate::song::fx_chains::midi_graph(blob));
        let saved: HashMap<i32, Pos2> = (crate::song::fx_chains::graph_positions(blob).into_iter())
            .map(|p| (p.instance_id, pos2(p.x, p.y)))
            .collect();
        let unit = cx.m.u(1.0);
        let inner = rect.shrink(0.4 * unit);
        // INPUT and OUTPUT are narrow boxes at either end; an effect is a box of the body's share.
        let size = |id: i32| match id <= 0 {
            true => vec2(0.08 * inner.width(), 0.22 * inner.height()),
            false => vec2(0.2 * inner.width(), 0.3 * inner.height()),
        };
        // The canvas's defaults (`patcher_canvas`): INPUT at the top left, OUTPUT at the right, the effects in two columns.
        let fallback = |id: i32| -> Pos2 {
            match id {
                0 => pos2(0.015, 0.08),
                -1 => pos2(1.0, 0.68),
                _ => {
                    let i = ids.iter().position(|&x| x == id).unwrap_or(0);
                    let x = if i % 2 == 0 { 0.02 } else { 1.0 };
                    pos2(x, 0.08 + (i / 2) as f32 * 0.4)
                }
            }
        };
        let mut boxes: HashMap<i32, Rect> = HashMap::new();
        for &id in ids.iter().chain([0, -1].iter()) {
            let at = saved.get(&id).copied().unwrap_or_else(|| fallback(id));
            // The canvas's place: the normalised position across the body, the whole node kept inside it.
            let node = size(id);
            let most = vec2(
                (1.0 - node.x / inner.width().max(1.0)).max(0.0),
                (1.0 - node.y / inner.height().max(1.0)).max(0.0),
            );
            let normal = pos2(at.x.clamp(0.0, most.x), at.y.clamp(0.0, most.y));
            let top_left = inner.min + vec2(normal.x * inner.width(), normal.y * inner.height());
            boxes.insert(id, Rect::from_min_size(top_left, node));
        }
        let painter = ui.painter_at(ui.clip_rect().intersect(rect));
        // Thin lines: a wire and a box's outline are a fraction of a U, so a small box stays a box.
        let line = Stroke::new(0.08 * unit, ink);
        let gains = crate::song::fx_chains::wire_gains(blob);
        for edge in &edges {
            let (Some(from), Some(to)) = (boxes.get(&edge.from), boxes.get(&edge.to)) else {
                continue;
            };
            let opacity = wire_opacity(&gains, edge.from, edge.to);
            let boost = wire_boost(&gains, edge.from, edge.to);
            if boost > 0.0 {
                let outline = Stroke::new(line.width + 2.5 * boost, Color32::WHITE);
                painter.line_segment([from.right_center(), to.left_center()], outline);
            }
            let stroke = Stroke::new(line.width, ink.gamma_multiply(opacity));
            painter.line_segment([from.right_center(), to.left_center()], stroke);
        }
        let label_ink = cx.theme.colors.text.to_color32();
        for (id, node) in &boxes {
            if *id == 0 || *id == -1 || ids.contains(id) {
                painter.rect_filled(*node, 0.0, ink.gamma_multiply(0.2));
                painter.rect_stroke(*node, 0.0, line, StrokeKind::Inside);
            }
            // An effect's name, wrapped inside its box.
            if let Some(card) = cards
                .iter()
                .find(|m| m.instance_id == *id)
                .filter(|_| *id > 0)
            {
                let inside = node.shrink(0.2 * unit);
                let galley = painter.layout(
                    card.title().to_owned(),
                    cx.m.font_id(FontSize::Pt10),
                    label_ink,
                    inside.width().max(1.0),
                );
                painter
                    .with_clip_rect(*node)
                    .galley(inside.min, galley, label_ink);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn embedded_cards(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        parent_rect: Rect,
        chain: i32,
        rack: &mut Rack,
        index: usize,
        ink: Color32,
        channel_kind: usize,
        held: Option<i32>,
        confirmed: &mut Option<i32>,
        held_rect: &mut Option<Rect>,
        actions: &mut RackActions,
    ) {
        let (ppp, u) = (cx.m.ppp(), cx.m.u_px());
        let Some(parent) = rack.get(chain) else {
            return;
        };
        let parent_height = self.card_height(parent);
        let content = content_rect(parent_rect * ppp, parent_height, u) / ppp;
        let members = crate::song::fx_chains::patcher_nodes(rack, chain);
        let mut y = content.top() + (patcher_graph_u(members.len()) * u + card_gap(u)) / ppp;
        let chained_ids = chained(rack);
        for id in members {
            if self.patcher_inspect != Some((chain, id)) {
                continue;
            }
            let Some(module) = rack.get(id) else {
                continue;
            };
            let child_height = self.card_height(module);
            let child_rect = Rect::from_min_size(
                pos2(content.left(), y),
                vec2(content.width(), child_height * u / ppp),
            );
            let (module_type, minimized, edits) = {
                let Some(module) = rack.get_mut(id) else {
                    continue;
                };
                let edits = self.card(ui, cx, child_rect, module, false, ink, channel_kind);
                if edits.double_tap {
                    module.minimized ^= true;
                    actions.minimized = true;
                }
                (module.type_id, module.minimized, edits)
            };
            if module_type == honeydew_audio::fx_chain::FX_CHAIN && !minimized {
                self.patcher_rects.insert(id, child_rect);
            }
            if chained_ids.contains(&id) {
                let corner = cx.m.u(CARD_CORNER);
                let bar = Rect::from_min_max(
                    child_rect.left_top() + vec2(0.0, corner),
                    child_rect.left_bottom() + vec2(cx.m.u(0.15), -corner),
                );
                ui.painter().rect_filled(bar, 0.0, ink);
            }
            let header = edits.header;
            // A Patcher card never reorders the rack: its header's long press does nothing here.
            if header.long && header.held && !self.patcher_drawing {
                let origin = ui.input(|i| i.pointer.press_origin());
                self.drag = Some(Drag {
                    id,
                    origin: origin.unwrap_or(child_rect.center()),
                    started: false,
                    stepped: None,
                });
                *confirmed = Some(id);
            } else if !header.held && self.drag.is_some_and(|drag| drag.id == id) {
                self.drag = None;
            }
            if held == Some(id) {
                *held_rect = Some(child_rect);
            }
            if let Some(module) = rack.get_mut(id) {
                self.absorb(actions, index, module, edits);
            }
            if module_type == honeydew_audio::fx_chain::FX_CHAIN && !minimized {
                self.embedded_cards(
                    ui,
                    cx,
                    child_rect,
                    id,
                    rack,
                    index,
                    ink,
                    channel_kind,
                    held,
                    confirmed,
                    held_rect,
                    actions,
                );
            }
            y += child_height * u / ppp + card_gap(u) / ppp;
        }
    }

    /// The module panel of built-in module `module` (of the channel [`Self::channel`]) in `content` (points). Adds what
    /// it changed to `edits`. `channel_kind` as for [`Self::card`].
    #[allow(clippy::too_many_arguments)]
    fn body(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        content: Rect,
        module: &mut ModuleInstance,
        ink: Color32,
        channel_kind: usize,
        edits: &mut CardEdits,
    ) {
        let id = module.instance_id;
        let base = ui.id().with(("rack card", id));
        let Some(panel) = panels::panel_for(module.type_id) else {
            widgets::display_area(ui, cx, content);
            return;
        };
        let key = (self.channel, id, module.type_id);
        let fresh = !self.panels.contains_key(&key);
        let card = self.panels.entry(key).or_insert_with(|| Card {
            state: PanelState::new(panel),
            cstm: None,
        });
        if fresh || card.cstm != module.file.custom_data {
            cstm::seed(module, &mut card.state);
            card.cstm.clone_from(&module.file.custom_data);
        }
        let state = &mut card.state;
        // Left absent (0): `constructing` (SuperSaw), which an updated card never sets. The SoundFont
        // Player's wiring sets `loading`, the Slicer's `sample_loaded`.
        state.flags.insert(panels::flag::CHANNEL_KIND, channel_kind);
        let offset = usize::from(self.middle_c_is_c4);
        state.flags.insert(panels::flag::OCTAVE_OFFSET, offset);
        let soundfont = module.type_id == soundfont_player::TYPE_ID;
        if soundfont {
            edits.ccs = soundfont_player::wire(module, state, &self.soundfonts);
            let two_rows = self.soundfont_phone.is_some_and(|s| s.1);
            state
                .flags
                .insert(soundfont_player::TWO_ROWS, usize::from(two_rows));
        }
        if module.type_id == three_osc::TYPE_ID {
            three_osc::wire(module, state);
        }
        if module.type_id == slicer::TYPE_ID {
            slicer::wire(module, state);
        }
        let convolution = module.type_id == honeydew_audio::convolution::CONVOLUTION;
        if convolution {
            panels::convolution::wire(module, state);
        }
        let before = (state.settings.clone(), state.tab);
        // The module's meter for the panel's draws, silence when the audio has none for it; none without
        // a running stream, so the draws rest and stop polling.
        let key = ModuleKey {
            channel: self.channel,
            instance_id: id,
        };
        let feed = (self.meters.as_ref()).map(|meters| {
            let meter = meters.iter().find(|m| m.key == key);
            meter.map_or((MeterSnapshot::default(), &[][..]), |m| {
                (m.value, &m.analysis[..])
            })
        });
        panels::post_feed(ui, id, feed);
        // A Note Echo's `Stop` is enabled while echoes are pending.
        if module.type_id == NOTE_ECHO {
            let slab = feed.map(|(_, slab)| slab);
            let pending = slab.and_then(honeydew_audio::analysis::note_echo) == Some(true);
            state
                .flags
                .insert(panels::flag::PENDING, usize::from(pending));
        }
        let shown = panels::show(ui, cx, panel, module, state, content, ink);
        let pressed = shown.pressed.map(|p| (p, None));
        let picked = shown.pick.map(|(p, pick)| (p, Some(pick)));
        if let Some((p, pick)) = picked.or(pressed) {
            edits.touch = Some(Touch {
                target: AutomationTarget {
                    instance_id: id,
                    param: p as i32,
                },
                pick,
            });
        }
        // A user edit stores the settings and page, with what the panel's hook set (Pitcher 2's Scale
        // after a note edit). A hook's own correction (the Tuner's Input off) stays in the card until then.
        let edited = !shown.settings.is_empty() || !shown.params.is_empty();
        let moved = state.settings != before.0 || state.tab != before.1;
        (edits.changed).extend(shown.params.into_iter().map(|p| p as i32));
        if edited && moved && cstm::store(module, state) {
            card.cstm.clone_from(&module.file.custom_data);
            edits.stored = true;
        }
        // The engine gets what a build would read: the settings a user edit just stored in the blob (the
        // hook's among them: the Pitcher's notes after a Scale change), and a Multiband's soloed band, UI
        // state. Not a card's seeding (the new engine reads that blob), a hook's correction nothing
        // stored (the Tuner's Input off), nor a setting a hook adds on the card's first pass, except a
        // screen-only one: no build reads it, so a card that starts without it (a clone's,
        // [`Self::copy_panels`]) sends it as its hook sets it.
        let stored = edits.stored;
        let screen_only = |k: u32| settings::screen_only(module.type_id, k);
        let settings = state.settings.iter().map(|(&k, &v)| (k, v));
        edits.sent.extend(settings.filter(|&(k, v)| {
            let changed = before.0.get(&k).map_or(screen_only(k), |&b| b != v);
            (stored || screen_only(k)) && changed
        }));
        edits.sent.sort_by_key(|&(key, _)| key);
        if module.type_id == slicer::TYPE_ID {
            let (id, u) = (base.with("loop"), cx.m.u(1.0));
            let asked = slicer::asks_for_loop(ui, id, module, state, content, u, &shown.settings);
            edits.sample = asked;
            edits.auto = slicer::auto_pressed(state, &shown.settings);
        }
        // A Convolution Reverb's `LOAD IR` asks for its file; its `SPACE` drops it, a final edit.
        if convolution {
            edits.sample |= panels::convolution::asks_for_file(state, &shown.settings);
            if panels::convolution::clears_file(state, &shown.settings)
                && panels::convolution::clear_file(module)
            {
                card.cstm.clone_from(&module.file.custom_data);
                panels::convolution::wire(module, state);
                edits.cleared = true;
            }
        }
        if soundfont {
            let fonts = &self.soundfonts;
            edits.press =
                soundfont_player::press(module, state, &shown.settings, fonts).or_else(|| {
                    let id = base.with("soundfont error");
                    soundfont_player::error_tap(ui, id, content, state)
                });
            let moves = soundfont_player::cc_moves(module, state, &shown.settings, fonts);
            edits.ccs.extend(moves);
        }
    }

    /// The fixed chrome over the content ([`Chrome`]): the header bar with the rack ≡, the channel name and, full
    /// screen, the close X; a side rack's shadow, edge line and collapse tab. `rack` is in device pixels. Returns
    /// whether the X, the collapse tab or the left margin was tapped: the rack closes.
    fn chrome(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        rack: Rect,
        name: &str,
        ink: Color32,
        contrast: Color32,
    ) -> bool {
        let m = cx.m;
        let (ppp, u) = (m.ppp(), m.u_px());
        let c = Chrome::new(rack, u);
        let px = |r: Rect| r / ppp;
        let painter = ui.painter().clone();
        // The bar in the channel colour, its bottom corners rounded, inside a 2 px border of the panel's colour.
        let r = (HEADER_CORNER * u / ppp) as u8;
        let rounded = CornerRadius {
            nw: 0,
            ne: 0,
            sw: r,
            se: r,
        };
        let border = c.bar.expand2(vec2(2.0, 0.0)).with_max_y(c.header_bottom);
        painter.rect_filled(px(border), rounded, contrast);
        painter.rect_filled(px(c.bar), rounded, ink);
        let font = m.font_id(FontSize::Pt12);
        widgets::truncated(
            &painter,
            px(c.name),
            Align2::CENTER_CENTER,
            name,
            font,
            contrast,
            0,
        );
        // The ≡: the rack menu.
        let menu = ui.interact(px(c.menu), ui.id().with("rack menu button"), Sense::click());
        draw_icon(
            &painter,
            px(c.menu),
            IconId::Menu,
            contrast,
            HEADER_BUTTON_ICON,
            m,
        );
        if menu.clicked() {
            self.rack_menu = Some(px(c.menu).center());
        }
        let mut close = false;
        // Full screen: the close X, on a disc of the bar's colour that lights under the mouse.
        if let Some(x) = c.close.map(px) {
            let response = ui.interact(x, ui.id().with("rack close"), Sense::click());
            if widgets::hovered(ui, &response) {
                let lit = crate::ui::buttons::hover_lit(ink);
                painter.circle_filled(x.center(), CLOSE_DISC * x.width().min(x.height()), lit);
            }
            draw_icon(&painter, x, IconId::Close, contrast, HEADER_BUTTON_ICON, m);
            close |= response.clicked();
        }
        if !c.full {
            close |= self.side_edge(ui, cx, rack, ink, contrast);
        }
        // A tap in the left margin, under the header, closes the rack too.
        let margin = Rect::from_x_y_ranges(
            rack.left()..=rack.left() + c.margin,
            c.header_bottom..=rack.bottom(),
        );
        close |= ui
            .interact(px(margin), ui.id().with("rack margin"), Sense::click())
            .clicked();
        close
    }

    /// A side rack's edge on `rack` (device px): a shadow over the view on its left, a t-wide channel-colour line at
    /// its edge, and the collapse tab, which the rack's group view has too (0.0.29). Whether the tab was tapped.
    fn side_edge(
        &self,
        ui: &mut Ui,
        cx: &UiCtx,
        rack: Rect,
        ink: Color32,
        contrast: Color32,
    ) -> bool {
        let m = cx.m;
        let (ppp, u) = (m.ppp(), m.u_px());
        let painter = ui.painter().clone();
        let tab = collapse_tab(rack, u, self.tab_y * ppp) / ppp;
        let (left, t) = (rack.left() / ppp, m.t());
        let line = Rect::from_x_y_ranges(left - t..=left, rect_y(rack, ppp));
        painter.rect_filled(line, 0.0, ink);
        let shadow = Rect::from_x_y_ranges(line.left() - m.u(SHADOW)..=line.left(), line.y_range());
        let dark = Color32::from_black_alpha((SHADOW_ALPHA * 255.0) as u8);
        let mut mesh = Mesh::default();
        let corners = [
            (shadow.left_top(), Color32::TRANSPARENT),
            (shadow.right_top(), dark),
            (shadow.right_bottom(), dark),
            (shadow.left_bottom(), Color32::TRANSPARENT),
        ];
        for (at, color) in corners {
            mesh.colored_vertex(at, color);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter
            .with_clip_rect(ui.ctx().content_rect())
            .add(Shape::mesh(mesh));
        let response = ui.interact(tab, ui.id().with("rack collapse"), Sense::click());
        let grown = if widgets::hovered(ui, &response) {
            1.05
        } else {
            1.0
        };
        let pill = Rect::from_center_size(tab.center(), tab.size() * grown);
        // The ring: a channel-colour pill 2 px larger on every side, under the pill's own full-size fill.
        let ring = pill.expand(COLLAPSE_RING_PX / ppp);
        painter.rect_filled(ring, ring.width() / 2.0, ink);
        painter.rect_filled(pill, pill.width() / 2.0, contrast);
        // Icon 10, the small `›`.
        draw_icon(&painter, pill, IconId::Collapse, ink, COLLAPSE_ICON, m);
        response.clicked()
    }

    /// The open card menu, rack menu or dialog, and what picking from them does.
    fn popups(
        &mut self,
        ui: &Ui,
        cx: &UiCtx,
        index: usize,
        channel: &mut Channel,
        actions: &mut RackActions,
    ) {
        self.send_menu(ui, cx, channel, actions);
        self.midi_menu(ui, cx, channel, actions);
        self.out_menu(ui, cx, channel, actions);
        self.key_menu(ui, cx, channel, actions);
        self.clear_menu(ui, cx, channel, actions);
        let ctx = ui.ctx();
        let screen = ctx.content_rect();
        if let Some((id, at)) = self.card_menu {
            let Some(module) = channel.rack.get(id) else {
                self.card_menu = None;
                return;
            };
            let keyed = module.takes_key();
            // A Patcher node's card shows as the Patcher shows it: minimised unless it is open there.
            let in_patcher = self.patcher_drawing && chained(&channel.rack).contains(&id);
            let minimized = match in_patcher {
                true => self.patcher_closed.contains(&id),
                false => module.minimized,
            };
            let mut items = card_menu(minimized, module.type_id, full_range(module), keyed);
            let selecting = self.selected_modules.contains(&id);
            // A module floats once (0.0.26): its `Float` is dimmed while it has a window, the window's own and the side
            // rack's (0.0.30).
            if self.floating || self.floated.contains(&(channel.id, id)) {
                for item in (items.iter_mut()).filter(|i| i.id == Some(CardAction::Float)) {
                    item.disabled = true;
                }
            }
            let plugin = module.file.plugin.as_deref();
            let controller = plugin.is_some_and(crate::plugins::builtin::controller);
            if module.type_id == honeydew_audio::modulator::MODULATOR || controller {
                let targets: Vec<String> = (self.modulations.iter())
                    .filter(|(m, _)| *m == id)
                    .map(|(_, name)| name.clone())
                    .collect();
                items.extend(modulator_menu(self.recent.is_some(), &targets, controller));
            }
            if instrument(module.type_id) == Some(SynthKind::DwSampler) {
                items.extend(builder_item(full_range(module)));
            }
            // A Patcher node is selected by a long press on its name strip, not from this menu.
            if !in_patcher {
                // Select module takes the first free row of column 0, so the menu has no gap there (Cut is in column 1).
                let row = (0..)
                    .find(|r| !items.iter().any(|i| i.col == 0 && i.row == *r))
                    .unwrap_or(0);
                items.push(PopupItem::new(
                    CardAction::ToggleSelection,
                    0,
                    row,
                    if selecting {
                        "Unselect module"
                    } else {
                        "Select module"
                    },
                ));
            }
            let menu_id = ui.id().with(("rack card menu", id));
            let r = popup::show(ctx, menu_id, at, screen, &items, cx);
            if r.close {
                self.card_menu = None;
                ctx.request_repaint();
            }
            let automated =
                (channel.lanes.iter()).any(|l| l.target.is_some_and(|t| t.instance_id == id));
            let selected = match r.selected {
                Some(CardAction::Delete) if automated => {
                    actions.ask_delete = Some(id);
                    None
                }
                selected => selected,
            };
            // A Patcher node's Minimise or Maximise opens or closes its card in the Patcher, not the rack's.
            let selected = match selected {
                Some(CardAction::Minimize) if in_patcher => {
                    if !self.patcher_closed.remove(&id) {
                        self.patcher_closed.insert(id);
                    }
                    None
                }
                selected => selected,
            };
            if selected == Some(CardAction::Sidechain) {
                self.key_menu = Some((id, at));
                // A drum (or one of its pads) keying it opens with its pads dropdown showing too.
                self.key_drum = channel.rack.get(id).and_then(|m| m.sidechain);
                self.key_last = None;
            }
            if selected == Some(CardAction::Float) {
                actions.float = Some(id);
            }
            if selected == Some(CardAction::NewFromSamples) {
                actions.builder = Some(id);
            }
            let modulations = &mut channel.file.modulations;
            actions.replace_song |= match selected {
                Some(CardAction::Modulate) => self
                    .recent
                    .is_some_and(|to| add_target(modulations, id, to)),
                _ => false,
            };
            if selected == Some(CardAction::ClearMenu) {
                (self.clear_menu, self.clear_ask) = (Some((id, at)), None);
                self.card_menu = None;
            }
            if selected == Some(CardAction::ToggleSelection) && !self.selected_modules.remove(&id) {
                self.selected_modules.insert(id);
            }
            if selected == Some(CardAction::SetRange) {
                // One key-learn at a time: another card's ends.
                if let Some((other, _)) = self.learning.replace((id, None)) {
                    actions.setting_changes.push(learn(index, other, false));
                }
                self.played.clear();
                actions.setting_changes.push(learn(index, id, true));
            }
            // Delete, Copy and Cut act on the whole selection when this card is one of several selected, in rack order.
            let group: Vec<i32> = match selected {
                Some(CardAction::Delete | CardAction::Copy | CardAction::Cut)
                    if self.selected_modules.len() > 1 && self.selected_modules.contains(&id) =>
                {
                    let mut ids: Vec<i32> = (self.selected_modules.iter().copied())
                        .filter(|m| channel.rack.get(*m).is_some())
                        .collect();
                    ids.sort_by_key(|m| channel.rack.index_of(*m));
                    ids
                }
                _ => vec![id],
            };
            if selected == Some(CardAction::Cut) {
                let modules = group
                    .iter()
                    .filter_map(|m| channel.rack.get(*m).cloned())
                    .collect();
                actions.copy = Some(with_live_states(channel.id, modules));
                for target in group {
                    if let Outcome::ChainChanged =
                        self.act(&mut channel.rack, target, CardAction::Delete)
                    {
                        actions.replace_song = true;
                    }
                }
            } else if selected == Some(CardAction::Copy) && group.len() > 1 {
                let modules = group
                    .iter()
                    .filter_map(|m| channel.rack.get(*m).cloned())
                    .collect();
                actions.copy = Some(with_live_states(channel.id, modules));
            } else {
                for target in group {
                    match selected.map(|action| self.act(&mut channel.rack, target, action)) {
                        Some(Outcome::ChainChanged) => actions.replace_song = true,
                        Some(Outcome::Browse(at)) => actions.open_browser = Some(at),
                        Some(Outcome::Minimized) => actions.minimized = true,
                        Some(Outcome::Copied) => {
                            let module = with_patcher_nodes(&channel.rack, target);
                            actions.copy = Some(with_live_states(channel.id, module))
                        }
                        Some(Outcome::SavePreset) => {
                            let kind = channel.rack.get(target).map(|m| m.type_id);
                            if kind == Some(honeydew_audio::fx_chain::FX_CHAIN) {
                                // A Patcher's preset: the chain and its nodes, with their wiring and settings, which
                                // a load over a Patcher puts in its place.
                                let name = match channel.rack.get(target) {
                                    Some(module) => module.title().to_owned(),
                                    None => String::new(),
                                };
                                let modules = with_patcher_nodes(&channel.rack, target);
                                actions.preset = Some(PresetSource::Patcher {
                                    name,
                                    modules: with_live_states(channel.id, modules),
                                });
                            } else {
                                // A plugin module's preset is its running plugin's state now.
                                let module =
                                    channel.rack.get(target).cloned().into_iter().collect();
                                let module = with_live_states(channel.id, module).pop();
                                actions.preset = module.map(PresetSource::Module)
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(at) = self.input_menu {
            // Shown once the host has listed the devices, after the frame that opened it.
            let close = match &self.inputs {
                None => {
                    ctx.request_repaint();
                    false
                }
                Some((devices, current)) => {
                    let items = input_items(devices, *current);
                    let r = popup::show(ctx, ui.id().with("input menu"), at, screen, &items, cx);
                    // `<no input>` and the device rows pick nothing.
                    if let Some(Some(choice)) = r.selected {
                        actions.input = Route::picked(choice, devices);
                    }
                    r.close
                }
            };
            if close {
                (self.input_menu, self.inputs) = (None, None);
                ctx.request_repaint();
            }
        }
        if let Some(at) = self.rack_menu {
            let drums = channel.kind == ChannelKind::Drums;
            let r = popup::show(
                ctx,
                ui.id().with("rack menu"),
                at,
                screen,
                &rack_menu(drums, channel.rack.modules.is_empty()),
                cx,
            );
            if r.close {
                self.rack_menu = None;
                ctx.request_repaint();
            }
            match r.selected {
                Some(item @ (RackItem::MinimizeAll | RackItem::MaximizeAll)) => {
                    for module in &mut channel.rack.modules {
                        module.minimized = item == RackItem::MinimizeAll;
                    }
                    actions.minimized = true;
                }
                Some(RackItem::ClearRack) => actions.ask_clear = true,
                Some(RackItem::LoadPreset) => actions.picker = Some(PresetTarget::RackReplace),
                Some(RackItem::LoadDrumset) => actions.picker = Some(PresetTarget::Drumset),
                Some(RackItem::CopyRack) => {
                    let modules = channel.rack.modules.clone();
                    actions.copy = Some(with_live_states(channel.id, modules))
                }
                Some(RackItem::SavePreset) => {
                    // The plugins' states as they are now, as a song save writes them.
                    let modules = channel.rack.modules.clone();
                    actions.preset = Some(PresetSource::Rack {
                        name: self.pad.clone().unwrap_or_else(|| channel.name.clone()),
                        modules: with_live_states(channel.id, modules),
                    });
                }
                _ => {}
            }
        }
        if let Some((id, at)) = self.dialog {
            let Some(module) = channel.rack.get_mut(id) else {
                self.dialog = None;
                return;
            };
            let (changed, close, touch) =
                common_dialog(ui, cx, ui.id().with(("rack dialog", id)), at, module);
            actions.touch = touch.or(actions.touch);
            self.report(actions, index, module, changed);
            // A slider's `Fine tune control` hands over to the fine tune dialog, which opens over the screen: this one
            // closes, or it would stay live above that dialog's dim.
            let fine_tune = touch.is_some_and(|t| t.pick == Some(CtrlAction::FineTune));
            if close || fine_tune {
                self.dialog = None;
                ctx.request_repaint();
            }
        }
    }
}

/// The header row's items in card `card` (device pixels, as `u`): enable toggle, icon, name, preset button, ≡, with
/// `popout` the pop-out button left of the ≡, and with `steps` the ◀ and ▶ cells either side of the preset button
/// (#98), [`STEP_W`] wide (else [`Rect::NOTHING`]). `preset_w` is the preset button's width in U.
fn header_row(card: Rect, u: f32, preset_w: f32, steps: bool, popout: bool) -> [Rect; 8] {
    let (px8, px4) = (8.0 / u, 4.0 / u);
    let fixed = |id, w| Node::leaf(id).w(Size::U(w)).margins(px8, 0.0, px8, 0.0);
    let step = |id| steps.then(|| fixed(id, STEP_W));
    let row = Node::hstack(
        [
            fixed(0, 1.5),
            fixed(1, 1.5),
            Node::leaf(2).margins(px4, 0.0, px4, 0.25),
        ]
        .into_iter()
        .chain(step(6))
        .chain([fixed(3, preset_w)])
        .chain(step(7))
        .chain(popout.then(|| fixed(5, 1.5)))
        .chain([fixed(4, 1.5)]),
    );
    let rects = layout::layout(&row, card.with_max_y(card.top() + CARD_HEADER * u), u);
    std::array::from_fn(|i| layout::rect_of(&rects, i as u32).unwrap_or(Rect::NOTHING))
}

/// The ◀ and ▶ cells' width beside the preset button, in U (#98).
const STEP_W: f32 = 1.0;

/// The preset button's width in U for a name `text` wide: the text width / U + 0.4, at most 6.5 (the room the ◀ and ▶
/// cells took too). `text` and `u` in the same unit.
fn preset_width(text: f32, u: f32) -> f32 {
    (text / u + 0.4).min(6.5)
}

fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
        .size()
        .x
}

/// The preset button: the name left-aligned 0.2 U in, 10 pt, truncated with an end ellipsis, ending 0.2 U in.
fn preset_button(ui: &Ui, cx: &UiCtx, rect: Rect, name: &str, color: Color32) {
    let m = cx.m;
    let text = Rect::from_x_y_ranges(
        rect.left() + m.u(0.2)..=rect.right() - m.u(0.2),
        rect.y_range(),
    );
    let font = m.font_id(FontSize::Pt10);
    widgets::truncated(
        ui.painter(),
        text,
        Align2::LEFT_CENTER,
        name,
        font,
        color,
        0,
    );
}

/// The module settings dialog's title in its row: 12 pt, centred, its bottom on the row's, truncated keeping 5 tail
/// characters.
fn dialog_title(painter: &Painter, cx: &UiCtx, row: Rect, title: &str, color: Color32) {
    let font = cx.m.font_id(FontSize::Pt12);
    widgets::truncated(painter, row, Align2::CENTER_BOTTOM, title, font, color, 5);
}

// The input row's imports, kept next to its code.
use crate::recording::input::{InputChoice, InputDevice, input_menu};
use crate::recording::routing::Route;

/// The level meter's rings around the mic button: one per 25 ms peak of the input's history.
pub const METER_RINGS: usize = 48;
/// The input row fades in over this many frames (its opacity, so the cards below keep their places).
pub const INPUT_APPEAR_FRAMES: u32 = 12;
/// The meter's alpha while monitoring, and otherwise (faint: that alpha at the 30 % disabled alpha).
const METER_ALPHA: f32 = 0.5;
const METER_FAINT: f32 = 0.15;
/// How often a shown meter asks for a frame: once per peak window.
const METER_REPAINT: std::time::Duration = std::time::Duration::from_millis(25);

/// The level meter's alpha of ring `k` (0 the newest 25 ms window) at its window's peak `peak` (linear): f^(5/3)·(1 −
/// k/48)², f = (20·log10(peak) + 60)/66, held to [0, 1] (−60 dB and below draws nothing, +6 dB is whole).
pub fn meter_alpha(peak: f32, k: usize) -> f32 {
    let f = (20.0 * peak.log10() + 60.0) / 66.0;
    // NaN (no peak) is nothing too.
    let f = if f > 0.0 { f.min(1.0) } else { 0.0 };
    f.powf(5.0 / 3.0) * (1.0 - k as f32 / METER_RINGS as f32).powi(2)
}

/// The radius of ring `k` around a mic button of radius `r` in a rack `rack_width` wide: r + (k/48)·0.4·rack width.
pub fn meter_radius(r: f32, k: usize, rack_width: f32) -> f32 {
    r + k as f32 / METER_RINGS as f32 * 0.4 * rack_width
}

/// The input row's opacity on the `frames`-th frame it is shown (from 1): frames/12, whole from the 12th on.
pub fn input_appear(frames: u32) -> f32 {
    frames.min(INPUT_APPEAR_FRAMES) as f32 / INPUT_APPEAR_FRAMES as f32
}

/// The `INPUT` menu ([`input_menu`]) over `devices`, with `current`, the channel's input, marked.
pub fn input_items(
    devices: &[InputDevice],
    current: Option<InputChoice>,
) -> Vec<PopupItem<Option<InputChoice>>> {
    let mut items = input_menu(devices);
    for item in &mut items {
        item.current = current.is_some() && item.id == Some(current);
    }
    items
}

/// What the audio-input row draws: its rect and the rack's width (points), the channel colour and the contrast colour,
/// the channel's CHHD monitor and arm flags, the multitrack setting and the input's peaks.
struct InputRow {
    row: Rect,
    rack_width: f32,
    ink: Color32,
    contrast: Color32,
    monitoring: bool,
    armed: bool,
    multitrack: bool,
    peaks: Option<[f32; METER_RINGS]>,
}

/// What was clicked in the audio-input row.
#[derive(Default)]
struct InputClicks {
    monitor: bool,
    arm: bool,
    /// `INPUT`: the menu opens here.
    menu: Option<Pos2>,
}

impl RackPanel {
    /// The audio-input row of `channel` ([`input_row`]), faded in over its first frames ([`input_appear`]): the mic
    /// button toggles its input monitoring (CHHD@1056) and the arm button its record arm (CHHD@1060), each a final song
    /// edit (one undo step, a new engine); `INPUT` opens the menu and asks the host for the devices.
    fn input(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        row: &InputRow,
        channel: &mut Channel,
        actions: &mut RackActions,
    ) {
        let ctx = ui.ctx().clone();
        let frame = ctx.cumulative_frame_nr();
        if frame > self.shown_frame + 1 {
            self.input_frames = 0;
        }
        self.shown_frame = frame;
        self.input_frames = self.input_frames.saturating_add(1);
        let appear = input_appear(self.input_frames);
        if appear < 1.0 {
            ctx.request_repaint();
        }
        if row.peaks.is_some() {
            ctx.request_repaint_after(METER_REPAINT);
        }
        let opacity = ui.opacity();
        ui.multiply_opacity(appear);
        let clicks = input_row(ui, cx, row);
        ui.set_opacity(opacity);
        let file = &mut channel.file;
        if clicks.monitor {
            file.input_monitoring = !file.input_monitoring;
        }
        if clicks.arm {
            file.record_armed = !file.record_armed;
        }
        actions.replace_song |= clicks.monitor || clicks.arm;
        if let Some(at) = clicks.menu {
            (self.input_menu, self.inputs) = (Some(at), None);
            actions.list_inputs = true;
        }
    }
}

/// The audio-input row in `r.row`:
/// - the mic button, a 2 U icon button (icon 22) centred in the upper half: the icon buttons' light disc with a
///   `moduleFill` icon, or while monitoring a channel-colour disc with a contrast-colour icon;
/// - around it the level meter, clipped to the row: [`METER_RINGS`] concentric filled circles in the channel colour,
///   the oldest outermost, at [`meter_radius`] and [`meter_alpha`] times 0.5 while monitoring, faint otherwise;
/// - with multitrack on, the arm button (icon 5, 2 U, the mic button's look) at the upper half's right end;
/// - `INPUT` (12 pt, `text`) centred in the lower half, which opens the `INPUT` menu.
fn input_row(ui: &mut Ui, cx: &UiCtx, r: &InputRow) -> InputClicks {
    let (m, colors) = (cx.m, &cx.theme.colors);
    let (top, bottom) = r.row.split_top_bottom_at_fraction(0.5);
    let size = Vec2::splat(m.u(INPUT_BUTTON));
    let mic = Rect::from_center_size(top.center(), size);
    if let Some(peaks) = &r.peaks {
        let base = if r.monitoring {
            METER_ALPHA
        } else {
            METER_FAINT
        };
        let painter = ui.painter().with_clip_rect(r.row);
        let radius = ICON_DISC * 0.5 * mic.height();
        for (k, &peak) in peaks.iter().enumerate().rev() {
            let alpha = base * meter_alpha(peak, k);
            if alpha > 0.0 {
                let ring = meter_radius(radius, k, r.rack_width);
                painter.circle_filled(mic.center(), ring, r.ink.gamma_multiply(alpha));
            }
        }
    }
    let mut toggle = |id: &str, rect: Rect, icon: IconId, on: bool| {
        let b = Button {
            icon: Some(icon),
            shape: ICON_DISC,
            fill_on: r.ink,
            text_on: r.contrast,
            fill_off: colors.text.to_color32(),
            text_off: Some(colors.module_fill.to_color32()),
            ..Button::new(ui.id().with(id), rect, "", true, colors)
        };
        widgets::button(ui, cx, &b, on).clicked()
    };
    let monitor = toggle("record", mic, IconId::AudioRecord, r.monitoring);
    let arm = r.multitrack && {
        let arm = Rect::from_min_size(pos2(top.right() - size.x, top.top()), size);
        toggle("arm", arm, IconId::Record, r.armed)
    };
    let text = colors.text.to_color32();
    widgets::text_label(
        ui,
        cx,
        bottom,
        "INPUT",
        FontSize::Pt12,
        Align2::CENTER_CENTER,
        text,
    );
    let menu = ui.interact(bottom, ui.id().with("input"), Sense::click());
    InputClicks {
        monitor,
        arm,
        menu: menu.clicked().then(|| bottom.center()),
    }
}

/// Draws an `Add Module` / `Add Send` row, whose whole rect is the button: a centred group of a circle
/// (radius 0.4 × the row height), a 0.5 U gap and the text (10 pt) in the channel colour `ink`. With `hole`, the
/// circle is filled and the plus cut out of it in that colour; without, it is a 2 px ring with a plus in `ink`.
/// A module card's outline (0.0.27): t wide, in the floating buttons' rim colour (`background` mixed 30 % toward
/// `text`).
pub(crate) fn card_outline(cx: &UiCtx) -> Stroke {
    let (bg, text) = (cx.theme.colors.background, cx.theme.colors.text);
    let mix = |a: f32, b: f32| 0.7 * a + 0.3 * b;
    let rim = crate::theme::Rgba::rgb(mix(bg.r, text.r), mix(bg.g, text.g), mix(bg.b, text.b));
    Stroke::new(cx.m.t(), rim.to_color32())
}

fn add_row(ui: &Ui, cx: &UiCtx, row: Rect, text: &str, ink: Color32, hole: Option<Color32>) {
    let m = cx.m;
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(text.to_owned(), m.font_id(FontSize::Pt10), ink);
    let r = 0.4 * row.height();
    let left = row.center().x - (2.0 * r + m.u(0.5) + galley.size().x) / 2.0;
    let c = pos2(left + r, row.center().y);
    let plus = match hole {
        Some(hole) => {
            painter.circle_filled(c, r, ink);
            hole
        }
        None => {
            let ring = 2.0 / m.ppp();
            painter.circle_stroke(c, r - ring / 2.0, Stroke::new(ring, ink));
            ink
        }
    };
    let (len, t) = (1.2 * r, m.t());
    painter.rect_filled(Rect::from_center_size(c, vec2(len, t)), 0.0, plus);
    painter.rect_filled(Rect::from_center_size(c, vec2(t, len)), 0.0, plus);
    let text_at = pos2(left + 2.0 * r + m.u(0.5), c.y - galley.size().y / 2.0);
    painter.galley(text_at, galley, ink);
}

/// A send row in `row`: its 1 px `text` outline, and the rects of its pill toggle (1.5 U), swap icon (2 U),
/// target name and level slider (flex 1 each) and remove icon (2 U).
fn send_row(ui: &Ui, cx: &UiCtx, row: Rect) -> [Rect; 5] {
    let (m, text) = (cx.m, cx.theme.colors.text.to_color32());
    let ppp = m.ppp();
    ui.painter()
        .rect_stroke(row, 0.0, Stroke::new(1.0 / ppp, text), StrokeKind::Inside);
    let items = Node::hstack([
        Node::leaf(0).w(Size::U(1.5)),
        Node::leaf(1).w(Size::U(2.0)),
        Node::leaf(2),
        Node::leaf(3),
        Node::leaf(4).w(Size::U(2.0)),
    ]);
    let rects = layout::layout(&items, row * ppp, m.u_px());
    std::array::from_fn(|i| layout::rect_of(&rects, i as u32).expect("shown") / ppp)
}

/// A send row's icon button: `icon` in the channel colour `ink`, no disc. Whether it was clicked.
fn icon_button(ui: &mut Ui, cx: &UiCtx, id: Id, rect: Rect, icon: IconId, ink: Color32) -> bool {
    draw_icon(ui.painter(), rect, icon, ink, SEND_ICON, cx.m);
    ui.interact(rect, id, Sense::click()).clicked()
}

/// Where the Mix / Post Gain / Wet Pan dialog goes, in points: 10 U × 8 U with its top-left corner at the icon centre
/// `at`, moved up as far as its bottom would leave `screen`, on whole pixels.
pub fn level_popup_rect(at: Pos2, screen: Rect, m: &Metrics) -> Rect {
    let size = DIALOG * m.u(1.0);
    let min = pos2(
        m.round_px(at.x),
        m.round_px(at.y.min(screen.bottom() - size.y)),
    );
    Rect::from_min_size(min, size)
}

/// The Mix / Post Gain / Wet Pan dialog: 10 U × 8 U with its top-left corner at `at`, moved up to stay on screen. Inset
/// 0.25 U, rows weighted 1 : 5 : 5 : 5: the module name (12 pt), then the `Wet Pan`, `Mix` and `Post Gain` sliders with
/// value text, all in `text`. The fill is `menuFill`. Modal like the popups: a click outside it or Escape closes it,
/// drawing no dialog (and on Escape no backdrop) in that frame. Returns the common params changed, whether to close and
/// a slider's touch.
fn common_dialog(
    ui: &Ui,
    cx: &UiCtx,
    id: Id,
    at: Pos2,
    module: &mut ModuleInstance,
) -> (Vec<i32>, bool, Option<Touch>) {
    let (m, colors) = (cx.m, &cx.theme.colors);
    let (ppp, u) = (m.ppp(), m.u_px());
    let ctx = ui.ctx();
    let screen = ctx.content_rect();
    let rect = level_popup_rect(at, screen, m);

    // Closing draws nothing. Escape returns before the backdrop: egui hit-tests a frame against the last one's
    // widgets, so a backdrop drawn now would take a press in the next frame.
    if crate::ui::close_pressed(ctx) {
        return (Vec::new(), true, None);
    }
    // Below the dialog, above the screens: it takes every click outside the dialog.
    let backdrop = crate::ui::backdrop(ctx, id);
    if backdrop.clicked() || backdrop.secondary_clicked() {
        return (Vec::new(), true, None);
    }

    let instance_id = module.instance_id;
    let (changed, touch) = Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            // As large as the dialog, so it swallows the clicks between the sliders.
            ui.allocate_exact_size(rect.size(), Sense::hover());
            ui.painter()
                .rect_filled(rect, 0.0, colors.menu_fill.to_color32());
            let text = colors.text.to_color32();
            let column = Node::vstack(
                [1.0, 5.0, 5.0, 5.0]
                    .into_iter()
                    .zip(0..)
                    .map(|(w, i)| Node::leaf(i).h(Size::Flex(w))),
            );
            let content = (rect * ppp).shrink((DIALOG_INSET * u).round());
            let rows = layout::layout(&column, content, u);
            let row = |i: u32| layout::rect_of(&rows, i).expect("shown") / ppp;
            // The 12 pt title is taller than its row; it may spill over the dialog's padding, not out of it.
            // A plugin module by its plugin's name, as its card.
            dialog_title(&ui.painter_at(rect), cx, row(0), module.title(), text);
            let (mut changed, mut touch) = (Vec::new(), None);
            let linked = panels::cc_links(ui);
            for (&(index, spec), i) in COMMON.iter().zip(1..) {
                let value = module.param_mut(index).expect("a common param");
                let c = Control {
                    value_text: true,
                    menu: ParamMenu::bound(links::has(&linked, instance_id, index)),
                    fine_tune: crate::ui::fine_tune::module_param(&spec),
                    ..Control::new(id.with(index), row(i), spec.name, text, spec.default)
                };
                if widgets::h_slider(ui, cx, &c, value, |v| spec.display_text(v)).changed() {
                    changed.push(index);
                }
                let target = AutomationTarget {
                    instance_id,
                    param: index,
                };
                touch = Touch::new(target, widgets::signal(ui, c.id)).or(touch);
            }
            (changed, touch)
        })
        .inner;
    (changed, false, touch)
}
