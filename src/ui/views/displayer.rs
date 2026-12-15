//! The Displayer's panel and window (our own addition): the transport's Displayer button opens the panel, a floating
//! box with no backdrop over the views' right side: the source (None, Image, Video), the file and `Choose…` (`Relink`
//! when it is gone), a video's trim (which scrubs the picture while dragged), `Loop`, `Mute` and its volume, where it
//! shows (Window, Background; source None shows nothing), its opacity, the fit and, for a window, Minimized /
//! Maximized. Only the Displayer button opens it; a drag on it (off its controls) moves it.
//!
//! The media shows whether the panel is open or not ([`over_views`], which the app calls after the views and the
//! transport bar): its window, Minimized, which a drag moves and its corner resizes, or Maximized (no outline), which
//! lets every tap through to the views; either keeps its place and size as the keyboard moves; or the
//! picture behind the views ([`under_views`] keeps its place under them), which takes no input: the views' backdrops
//! turn see-through over it, their notes, clips and controls drawn on top.

use eframe::egui::layers::ShapeIdx;
use eframe::egui::{self, Align2, Color32, Id, LayerId, Rect, Sense, Shape, pos2, vec2};

use super::{AppCtx, Nav};
use crate::displayer::media::{Media, Status};
use crate::displayer::{Display, DisplayerSettings, Fit, Source, placed, song_secs};
use crate::metrics::FontSize;
use crate::ui::UiCtx;
use crate::ui::widgets::{Button, Control, ParamMenu, button, h_slider};

/// The panel's width, in U.
const PANEL_W: f32 = 11.0;
/// A row's height and the gap under it, in U.
const ROW: f32 = 1.0;
const GAP: f32 = 0.25;
/// The panel's inset, in U.
const PAD: f32 = 0.4;
/// The window's resize corner, in U.
const CORNER: f32 = 1.0;
/// The window's place before any: the work area's lower right.
const WINDOW: [f32; 4] = [0.58, 0.5, 0.4, 0.45];
/// Where the panel's rect is kept for [`super::covered`].
const PANEL_RECT: &str = "displayer panel";
/// What is left of a view's backdrop over the background picture: enough to keep a grid's rows apart.
const BACKDROP_ALPHA: f32 = 0.3;
/// A backdrop is a fill of the theme's background, control or module colour at least [`BACKDROP_LONG`] long one way and
/// [`BACKDROP_THICK`] the other (U), whatever the layout (0.0.27): a lane, a ruler, a column, a gap, a bar; not a
/// slider's track. The sizes are the screen's own, so the side panels and the keyboard's height change nothing.
const BACKDROP_LONG: f32 = 2.0;
const BACKDROP_THICK: f32 = 0.3;

/// The Displayer's run-time state: its media, the panel's scrub and a pick's error.
#[derive(Default)]
pub struct State {
    pub media: Media,
    /// The video second a trim slider's drag shows, until it is released.
    scrub: Option<f64>,
    /// The last pick's error, until the next pick.
    error: Option<String>,
    /// The background's place under the views this frame: the layer and the shape [`under_views`] kept.
    slot: Option<(LayerId, ShapeIdx)>,
    /// The background waiting for the overlays drawn in the views' layer (the rack): its place, its picture and fit,
    /// and the end of the views' shapes ([`after_overlays`], 0.0.26).
    pending: Option<Pending>,
    /// The window drew this frame: [`after_overlays`] lifts it over the overlays.
    window_shown: bool,
    /// The panel drew this frame: [`after_overlays`] lifts it over the browsers and pickers opened after it (0.0.29).
    panel_shown: bool,
    /// Where the keyboard panel's shapes start in the views' layer this pass, and its rect ([`chrome_starts`], 0.0.27):
    /// what the views drew under it is hidden, as the panel hides it without the picture.
    chrome: Option<(usize, Rect)>,
}

/// Before the keyboard panel draws (the transport bar, the keys) over `panel` in `ui`'s layer: what the views drew
/// under it stays hidden once the panel turns see-through over the background (0.0.27). `None`: the panel is hidden.
pub fn chrome_starts(state: &mut State, ui: &egui::Ui, panel: Option<Rect>) {
    state.chrome = panel.map(|r| (next_shape(ui).0, r));
}

/// The background between [`over_views`] and [`after_overlays`].
struct Pending {
    layer: LayerId,
    at: ShapeIdx,
    views_end: usize,
    /// [`State::chrome`] as the views ended.
    chrome: Option<(usize, Rect)>,
    picture: (egui::TextureId, egui::Vec2),
    fit: Fit,
    opacity: f32,
}

/// Where the side rack notes the shapes it drew in the views' layer this pass ([`rack_drawn`]).
const RACK_SHAPES: &str = "displayer rack shapes";
/// Where the window's rect is kept for [`window_rect`].
const WINDOW_RECT: &str = "displayer window rect";

/// The side rack drew its shapes from `from` to the end of `ui`'s layer: over the background, its backdrop turns
/// see-through as the views' do (0.0.26), its cards stay as they are.
pub fn rack_drawn(ui: &egui::Ui, from: ShapeIdx, rect: Rect) {
    let ctx = ui.ctx();
    let end = ctx.graphics_mut(|g| g.entry(ui.layer_id()).next_idx().0);
    let pass = ctx.cumulative_pass_nr();
    let drawn = RackShapes {
        pass,
        layer: ui.layer_id(),
        from: from.0,
        end,
        rect,
    };
    ctx.data_mut(|d| d.insert_temp(Id::new(RACK_SHAPES), drawn));
}

/// The place in the views' layer where the side rack drew this pass ([`rack_drawn`]).
#[derive(Clone, Copy)]
struct RackShapes {
    pass: u64,
    layer: LayerId,
    from: usize,
    end: usize,
    rect: Rect,
}

/// The next shape's place in `ui`'s layer: the side rack's first, for [`rack_drawn`].
pub fn next_shape(ui: &egui::Ui) -> ShapeIdx {
    ui.ctx().graphics_mut(|g| g.entry(ui.layer_id()).next_idx())
}

/// The Mini window's rect as last drawn: the views under it take none of its touches ([`super::covered`]).
pub fn window_rect(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|d| d.get_temp::<Option<Rect>>(Id::new(WINDOW_RECT)))
        .flatten()
}

/// Before the views: keeps the background picture's place under what they draw, filled by [`over_views`].
pub fn under_views(state: &mut State, ui: &egui::Ui, s: &DisplayerSettings) {
    state.slot = (s.display == Display::Background && s.file().is_some())
        .then(|| (ui.layer_id(), ui.painter().add(Shape::Noop)));
    let ctx = ui.ctx();
    let pass = state.slot.is_some().then(|| ctx.cumulative_pass_nr());
    ctx.data_mut(|d| d.insert_temp(Id::new(BEHIND), pass));
}

/// Where [`under_views`] notes the pass in which the picture lies behind the views.
const BEHIND: &str = "displayer behind the views";

/// The alpha a view draws a backdrop of small tiles at (the drum step grid's cells, the drum mixer's row bands), which
/// [`behind`] cannot tell from buttons: [`BACKDROP_ALPHA`] while the picture lies behind the views this pass, else 1.
pub fn backdrop_alpha(ctx: &egui::Context) -> f32 {
    let pass = ctx
        .data(|d| d.get_temp::<Option<u64>>(Id::new(BEHIND)))
        .flatten();
    match pass == Some(ctx.cumulative_pass_nr()) {
        true => BACKDROP_ALPHA,
        false => 1.0,
    }
}

/// `color` as a view's backdrop fill (0.0.35): times [`backdrop_alpha`]. Every editor paints its rows, lanes and
/// columns through this, so they stay see-through over the background at every zoom: the after-the-fact pass in
/// [`behind`] only knows a backdrop by its size, and a row zoomed out thinner than [`BACKDROP_THICK`] stayed solid.
pub fn backdrop(ctx: &egui::Context, color: Color32) -> Color32 {
    color.gamma_multiply(backdrop_alpha(ctx))
}

/// Tests: the picture lies behind the views this pass, as [`under_views`] notes it with a background shown.
#[cfg(test)]
pub fn mark_behind(ctx: &egui::Context) {
    let pass = Some(ctx.cumulative_pass_nr());
    ctx.data_mut(|d| d.insert_temp(Id::new(BEHIND), pass));
}

/// Tests: the fills of `shapes` the background pass ([`behind`]) would leave solid over the picture though they are a
/// view's backdrop: a fill of one of `backdrops` (the theme's background, control and module colours) [`BACKDROP_LONG`]
/// long one way and, the other, at least `min_px` points (thicker than the lines between rows) but thinner than
/// [`BACKDROP_THICK`], `u` points a U. Thicker ones the pass makes see-through itself; these each view must draw
/// through [`backdrop`]. An editor drawn with [`mark_behind`] must leave none, at any zoom (0.0.35).
#[cfg(test)]
pub fn solid_backdrops(
    shapes: &[egui::epaint::ClippedShape],
    backdrops: &[Color32],
    u: f32,
    min_px: f32,
) -> Vec<Rect> {
    fn walk(shape: &Shape, missed: &dyn Fn(&egui::epaint::RectShape) -> bool, out: &mut Vec<Rect>) {
        match shape {
            Shape::Vec(shapes) => {
                for s in shapes {
                    walk(s, missed, out);
                }
            }
            Shape::Rect(r) if missed(r) => out.push(r.rect),
            _ => {}
        }
    }
    let missed = |r: &egui::epaint::RectShape| {
        let (w, h) = (r.rect.width(), r.rect.height());
        let thin = w.min(h) >= min_px && w.min(h) < u * BACKDROP_THICK;
        thin && w.max(h) >= u * BACKDROP_LONG && r.brush.is_none() && backdrops.contains(&r.fill)
    };
    let mut out = Vec::new();
    for s in shapes {
        walk(&s.shape, &missed, &mut out);
    }
    out
}

/// Each frame before the views: loads what the settings show and moves the video to the transport (`tick` at `bpm`).
pub fn frame(
    state: &mut State,
    ctx: &egui::Context,
    s: &DisplayerSettings,
    tick: u64,
    bpm: f64,
    playing: bool,
) {
    let secs = song_secs(tick, bpm);
    state.media.sync(ctx, s, (secs, bpm), playing, state.scrub);
}

/// After the views and the transport bar: a finished pick into the settings, then the window or the background.
/// Neither opens the panel: only the transport's Displayer button does.
///
/// `area` is the views' (the background's room); `stage` the window's: the views and, below them, the keyboard
/// panel's room past a collapsed panel. The window's place and size are shares of the stage, which does not move
/// with the keyboard: an opening keyboard neither shrinks nor cuts the window, which stays in front of it.
pub fn over_views(
    state: &mut State,
    ui: &mut egui::Ui,
    cx: &UiCtx,
    (_area, stage): (Rect, Rect),
    s: &mut DisplayerSettings,
) {
    if let Some((source, picked)) = state.media.take_pick() {
        match picked {
            Some(Ok(location)) => {
                state.error = None;
                let same = s.source == source && s.file() == Some(location.as_str());
                match source {
                    Source::Image => s.image = location,
                    Source::Video => {
                        if s.video != location {
                            (s.start, s.end) = (0.0, 0.0);
                        }
                        s.video = location;
                    }
                    Source::None => {}
                }
                s.source = source;
                if same {
                    state.media.reload();
                }
            }
            Some(Err(err)) => state.error = Some(err),
            None => {}
        }
    }
    let slot = state.slot.take();
    state.pending = None;
    state.window_shown = false;
    ui.ctx()
        .data_mut(|d| d.insert_temp::<Option<Rect>>(Id::new(WINDOW_RECT), None));
    if s.file().is_none() {
        return;
    }
    let m = cx.m;
    match s.display {
        Display::Hidden => {}
        Display::Background => {
            if let (Some((layer, at)), Some(picture)) = (slot, state.media.picture()) {
                let opacity = s.background_opacity.clamp(0.05, 1.0);
                let views_end = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx().0);
                state.pending = Some(Pending {
                    layer,
                    at,
                    views_end,
                    chrome: state.chrome.filter(|&(from, _)| from <= views_end),
                    picture,
                    fit: s.fit,
                    opacity,
                });
            }
        }
        Display::Window => {
            let rect = if s.maxi {
                stage
            } else {
                let [l, t, w, h] = s.window.unwrap_or(WINDOW);
                let min = vec2(m.u(3.0), m.u(2.0)).min(stage.size());
                let size = vec2(w * stage.width(), h * stage.height())
                    .max(min)
                    .min(stage.size());
                let at = stage.min + vec2(l * stage.width(), t * stage.height());
                let at = at.clamp(stage.min, (stage.max - size).max(stage.min));
                Rect::from_min_size(at, size)
            };
            // Maxi over a video whose part is over: nothing at all, as the background is then, rather than black.
            if s.maxi && state.media.over() {
                return;
            }
            let id = Id::new("displayer window");
            // In front of everything (0.0.26): the keys, the racks, the browsers and pickers; only the Displayer's own
            // panel and the menus go over it. Mini is an area of its own that takes the drags that move it; Maxi a
            // layer that takes nothing, the views under it keep their taps.
            let ctx = ui.ctx().clone();
            let layer = egui::LayerId::new(egui::Order::Foreground, id);
            let mut area_ui = None;
            if !s.maxi {
                let inner = egui::Area::new(id)
                    .order(egui::Order::Foreground)
                    .fixed_pos(rect.min)
                    .constrain(false)
                    .fade_in(false)
                    .show(&ctx, |ui| {
                        ui.set_min_size(rect.size());
                        ui.set_clip_rect(rect);
                        let body = ui.interact(rect, id.with("body"), Sense::drag());
                        let corner = Rect::from_min_size(
                            rect.max - vec2(m.u(CORNER), m.u(CORNER)),
                            vec2(m.u(CORNER), m.u(CORNER)),
                        );
                        let resize = ui.interact(corner, id.with("corner"), Sense::drag());
                        (body, resize)
                    });
                area_ui = Some(inner.inner);
                ctx.data_mut(|d| d.insert_temp(Id::new(WINDOW_RECT), Some(rect)));
            }
            ctx.move_to_top(layer);
            state.window_shown = true;
            let (body, resize) = match area_ui {
                Some((body, resize)) => (Some(body), Some(resize)),
                None => (None, None),
            };
            let painter = egui::Painter::new(ctx.clone(), layer, rect);
            // On black, see-through by the opacity (the status, while there is no picture, on solid black).
            let k = (s.window_opacity.clamp(0.05, 1.0) * 255.0).round() as u8;
            let picture = state.media.picture();
            let under = if picture.is_some() { k } else { 255 };
            painter.rect_filled(rect, 0.0, Color32::from_black_alpha(under));
            if let Some((texture, size)) = picture {
                let to = placed((size.x, size.y), rect, s.fit);
                painter.image(texture, to, uv(), Color32::from_white_alpha(k));
            } else {
                let font = m.font_id(FontSize::Pt8);
                let text = status_text(state, s);
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    text,
                    font,
                    Color32::from_gray(160),
                );
            }
            let edge = cx.theme.colors.text.to_color32().gamma_multiply(0.5);
            // Maximized has no outline.
            if !s.maxi {
                painter.rect_stroke(
                    rect,
                    0.0,
                    egui::Stroke::new(1.0, edge),
                    egui::StrokeKind::Inside,
                );
            }
            if let Some(resize) = &resize {
                // The corner's grip: three short diagonals.
                for i in 1..=3 {
                    let d = m.u(CORNER) * i as f32 / 4.0;
                    let stroke = egui::Stroke::new(1.5, edge);
                    painter
                        .line_segment([rect.max - vec2(d, 2.0), rect.max - vec2(2.0, d)], stroke);
                }
                if resize.dragged() {
                    let w = s.window.get_or_insert(WINDOW);
                    let d = resize.drag_delta();
                    w[2] = (w[2] + d.x / stage.width()).clamp(0.1, 1.0);
                    w[3] = (w[3] + d.y / stage.height()).clamp(0.1, 1.0);
                }
            }
            let resizing = resize.as_ref().is_some_and(|r| r.dragged());
            if let Some(body) = body.filter(|b| b.dragged() && !resizing) {
                let d = body.drag_delta();
                let w = s.window.get_or_insert(WINDOW);
                w[0] = (w[0] + d.x / stage.width()).clamp(0.0, (1.0 - w[2]).max(0.0));
                w[1] = (w[1] + d.y / stage.height()).clamp(0.0, (1.0 - w[3]).max(0.0));
            }
        }
    }
}

/// After the overlays: the background ([`over_views`] kept it), now that the side rack, which draws in the views'
/// layer, has drawn too.
pub fn after_overlays(state: &mut State, ctx: &egui::Context, cx: &UiCtx) {
    // The window over every overlay opened this frame (a browser, a picker, a floating module), and the Displayer's
    // panel over it, for the next frame's touches as for this one's picture (0.0.26).
    let window = LayerId::new(egui::Order::Foreground, Id::new("displayer window"));
    let panel = LayerId::new(egui::Order::Foreground, Id::new(PANEL_RECT));
    if std::mem::take(&mut state.window_shown) {
        ctx.move_to_top(window);
        ctx.move_to_top(panel);
    }
    // The panel in front of every browser and picker, from the frame one opens (0.0.29): a new layer went on top of
    // it until a touch on it lifted it.
    if std::mem::take(&mut state.panel_shown) {
        ctx.move_to_top(panel);
    }
    let Some(p) = state.pending.take() else {
        return;
    };
    let rack = ctx
        .data(|d| d.get_temp::<RackShapes>(Id::new(RACK_SHAPES)))
        .filter(|r| r.pass == ctx.cumulative_pass_nr() && r.layer == p.layer);
    behind(ctx, cx, &p, rack);
}

/// The background: the picture at its opacity into the place kept under the views, over the whole screen whatever the
/// keyboard does (0.0.26), and the views' backdrops drawn since made see-through over it ([`BACKDROP_ALPHA`]), so that
/// their notes, clips and controls show on the picture; of the side rack's shapes (`rack`, a range in the layer) its
/// backdrop alone. What the keyboard panel or the side rack covers of the views is hidden (0.0.27): through a
/// see-through panel it would show, and stack into a solid black.
fn behind(ctx: &egui::Context, cx: &UiCtx, p: &Pending, rack: Option<RackShapes>) {
    let c = &cx.theme.colors;
    let backdrops = [
        c.background.to_color32(),
        c.control_fill.to_color32(),
        c.module_fill.to_color32(),
    ];
    let screen = ctx.content_rect();
    let u = cx.m.u(1.0);
    let size = (u * BACKDROP_LONG, u * BACKDROP_THICK);
    let ((texture, texture_size), at) = (p.picture, p.at);
    let tint = Color32::from_white_alpha((p.opacity * 255.0).round() as u8);
    let to = placed((texture_size.x, texture_size.y), screen, p.fit);
    let picture = Shape::image(texture, to, uv(), tint);
    ctx.graphics_mut(|g| {
        let list = g.entry(p.layer);
        let end = list.next_idx().0;
        if at.0 >= end {
            return;
        }
        let rack_from = rack.map_or(end, |r| r.from.max(p.views_end));
        // The views' own end where the keyboard panel's shapes start.
        let views = p.chrome.map_or(p.views_end, |(from, _)| from);
        for i in at.0 + 1..p.views_end.min(end) {
            list.mutate_shape(ShapeIdx(i), |clipped| {
                // The views' own under the keyboard panel or the side rack. Not the panel's (0.0.28): their clip is
                // the screen, which the rack's cut left of it, so the keys and the bar ended at the rack's left edge,
                // the picture showing in the rest.
                let mut clip = clipped.clip_rect;
                if let Some((_, panel)) = p.chrome
                    && i < views
                {
                    clip = hidden_under(clip, panel);
                }
                if let Some(r) = rack.filter(|_| i < rack_from && i < views) {
                    clip = hidden_under(clip, r.rect);
                }
                clipped.clip_rect = clip;
                see_through(&mut clipped.shape, &backdrops, size);
            });
        }
        // The rack's backdrop, the fill of its whole rect in whatever colour stands out against the channel's, and
        // not its cards (0.0.26).
        if let Some(r) = rack {
            let whole = r.rect.shrink(1.0);
            for i in rack_from..r.end.min(end) {
                list.mutate_shape(ShapeIdx(i), |clipped| {
                    if let Shape::Rect(s) = &mut clipped.shape
                        && s.brush.is_none()
                        && s.rect.contains_rect(whole)
                    {
                        s.fill = s.fill.gamma_multiply(BACKDROP_ALPHA);
                    }
                });
            }
        }
        list.set(at, screen, picture);
    });
}

/// `clip` less what `cover` (a band across the screen's bottom, or a panel at its right) hides of it: cut at the
/// cover's edge, or nothing when the cover holds it all.
fn hidden_under(clip: Rect, cover: Rect) -> Rect {
    if !clip.intersects(cover) {
        return clip;
    }
    if cover.contains_rect(clip) {
        return Rect::NOTHING;
    }
    // Whichever cut keeps more of the clip: above the cover, or left of it.
    let above = clip.with_max_y(cover.top().max(clip.top()));
    let left = clip.with_max_x(cover.left().max(clip.left()));
    let below_spans = cover.left() <= clip.left() && cover.right() >= clip.right();
    let right_spans = cover.top() <= clip.top() && cover.bottom() >= clip.bottom();
    match (below_spans, right_spans) {
        (true, false) => above,
        (false, true) => left,
        _ if above.area() >= left.area() => above,
        _ => left,
    }
}

/// A backdrop in `shape` made see-through: a fill of one of `backdrops` at least `long` long one way and `thick` the
/// other ([`BACKDROP_LONG`]), in points.
fn see_through(shape: &mut Shape, backdrops: &[Color32], (long, thick): (f32, f32)) {
    match shape {
        Shape::Vec(shapes) => {
            for s in shapes {
                see_through(s, backdrops, (long, thick));
            }
        }
        Shape::Rect(r) => {
            let (w, h) = (r.rect.width(), r.rect.height());
            let backdrop = w.max(h) >= long && w.min(h) >= thick;
            if backdrop && r.brush.is_none() && backdrops.contains(&r.fill) {
                r.fill = r.fill.gamma_multiply(BACKDROP_ALPHA);
            }
        }
        _ => {}
    }
}

/// The panel's rect last drawn, for [`super::covered`].
pub fn panel_rect(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|d| d.get_temp::<Rect>(Id::new(PANEL_RECT)))
}

/// The whole texture.
fn uv() -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
}

/// What the media's status says.
fn status_text(state: &State, s: &DisplayerSettings) -> String {
    if let Some(err) = &state.error {
        return err.clone();
    }
    let media = &state.media;
    match &media.status {
        Status::Empty if s.source == Source::None => "Nothing shown".into(),
        Status::Empty => "No file chosen".into(),
        Status::Loading => "Loading…".into(),
        Status::Ready => {
            let size = media
                .size
                .map_or_else(String::new, |(w, h)| format!("{w}×{h}"));
            if s.source == Source::Video {
                let hw = if media.hardware { " · hardware" } else { "" };
                format!("{} · {size}{hw}", clock(media.duration))
            } else {
                size
            }
        }
        Status::NotFound => "The file is gone: Relink it".into(),
        Status::Failed(err) => format!("Cannot open: {err}"),
        Status::NoVideo => "This version shows images only".into(),
    }
}

/// Seconds as `m:ss.t`.
fn clock(secs: f64) -> String {
    let secs = secs.max(0.0);
    let tenths = (secs * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// Shows the panel. Its X, Escape or the Displayer button close it.
/// `top`: no overlay is over it, so Escape and Back are its own.
pub fn show(state: &mut State, ui: &mut egui::Ui, app: &mut AppCtx, top: bool) -> Option<Nav> {
    let ctx = ui.ctx().clone();
    let (theme, m) = (app.cx.theme, app.cx.m);
    let c = &theme.colors;
    let (text, bg, fill) = (
        c.text.to_color32(),
        c.background.to_color32(),
        c.menu_fill.to_color32(),
    );
    // The sliders in the current channel's colour, as the rack tab's icon (0.0.27).
    let hue = app
        .song
        .channels
        .get(*app.selected)
        .map_or(0.0, |ch| ch.hue);
    let accent = crate::theme::channel_color(hue, theme).to_color32();
    let s = &mut app.settings.displayer;
    let video = s.source == Source::Video;
    // Source, file, the picks, Display, Opacity and Fit, the video's four, and the window's size for a window.
    let rows = 7.0
        + if video { 4.0 } else { 0.0 }
        + if s.display == Display::Window {
            1.0
        } else {
            0.0
        };
    let want = m.u(2.0 * PAD + rows * (ROW + GAP) + 0.5);
    let area = app.regions.area;
    // As the Humanize panel (0.0.27): over the whole screen, the keyboard included, so the keyboard never cuts it; at
    // most the screen less 1 U tall, its rows scrolling when they do not fit.
    let screen = ctx.content_rect();
    let width = m.u(PANEL_W).min(screen.width() - m.u(1.0));
    let height = want.min(screen.height() - m.u(1.0));
    let id = Id::new("displayer panel");
    // At the views' top right, or where its drags moved it.
    let home = Rect::from_min_size(
        pos2(
            area.right() - width,
            area.top().max(screen.top() + m.u(0.5)),
        ),
        vec2(width, height),
    );
    let rect = crate::ui::dialog::moved(&ctx, id, home, screen);
    ctx.data_mut(|d| d.insert_temp(Id::new(PANEL_RECT), rect));
    state.panel_shown = true;
    let mut close = top && crate::ui::close_pressed(&ctx);
    let mut scrub = None;
    let mut pick = None;
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .fade_in(false)
        .show(&ctx, |ui| {
            ui.set_clip_rect(rect);
            // The whole panel first, under its controls: the touches that hit none stay here (none reaches the main
            // menu button or the views under it), and a drag moves the panel.
            ui.allocate_exact_size(rect.size(), Sense::hover());
            crate::ui::dialog::drag_to_move(ui, id, rect, rect, screen);
            let painter = ui.painter().clone();
            painter.rect_filled(rect, m.u(0.15), fill);
            painter.rect_stroke(
                rect,
                m.u(0.15),
                egui::Stroke::new(1.0, text.gamma_multiply(0.3)),
                egui::StrokeKind::Inside,
            );
            let inner = rect.shrink(m.u(PAD));
            // The title and the X.
            let title = Rect::from_min_size(inner.min, vec2(inner.width(), m.u(ROW)));
            painter.text(
                title.left_center(),
                Align2::LEFT_CENTER,
                "Displayer",
                m.font_id(FontSize::Pt12),
                text,
            );
            let x = Rect::from_min_size(
                title.right_top() - vec2(m.u(ROW), 0.0),
                vec2(m.u(ROW), m.u(ROW)),
            );
            close |=
                crate::ui::buttons::close_x(ui, &app.cx, id.with("close"), x, (fill, 0.375), 0.6)
                    .clicked();
            let body = Rect::from_min_max(pos2(inner.left(), title.bottom() + m.u(GAP)), inner.max);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
            egui::ScrollArea::vertical()
                .id_salt(id.with("scroll"))
                .show(&mut child, |ui| {
                    let cx = &app.cx;
                    let next = |ui: &mut egui::Ui| {
                        let (r, _) =
                            ui.allocate_exact_size(vec2(body.width(), m.u(ROW)), Sense::hover());
                        ui.add_space(m.u(GAP));
                        r
                    };
                    let label = |ui: &egui::Ui, r: Rect, s: &str| {
                        let (l, rest) = r.split_left_right_at_x(r.left() + r.width() * 0.3);
                        ui.painter().text(
                            l.left_center(),
                            Align2::LEFT_CENTER,
                            s,
                            m.font_id(FontSize::Pt10),
                            text,
                        );
                        rest
                    };
                    let style = Style {
                        bg,
                        corner: m.u(0.15),
                    };

                    let r = next(ui);
                    let r = label(ui, r, "Source");
                    choices(
                        ui,
                        cx,
                        &style,
                        id.with("source"),
                        r,
                        &[
                            ("None", Source::None),
                            ("Image", Source::Image),
                            ("Video", Source::Video),
                        ],
                        &mut s.source,
                    );

                    let r = next(ui);
                    if s.source != Source::None {
                        let (name_r, choose_r) = r.split_left_right_at_x(r.right() - m.u(3.0));
                        let name = s
                            .file()
                            .map_or_else(|| "No file".to_owned(), |f| state.media.file_name(f));
                        crate::ui::widgets::shrink(
                            ui.painter(),
                            m,
                            name_r,
                            Align2::LEFT_CENTER,
                            &name,
                            FontSize::Pt10.points() as u8,
                            text,
                        );
                        let relink = state.media.status == Status::NotFound;
                        let label = if relink { "Relink" } else { "Choose…" };
                        let b = Button {
                            fill_off: bg,
                            corner: m.u(0.15),
                            ..Button::new(id.with("choose"), choose_r, label, false, c)
                        };
                        if button(ui, cx, &b, relink).clicked() {
                            pick = Some(s.source);
                        }
                    }
                    let r = next(ui);
                    let status = status_text(state, s);
                    crate::ui::widgets::shrink(
                        ui.painter(),
                        m,
                        r,
                        Align2::LEFT_CENTER,
                        &status,
                        FontSize::Pt8.points() as u8,
                        text.gamma_multiply(0.7),
                    );

                    if video {
                        let duration = state.media.duration;
                        let known = duration > 0.0;
                        let trim = s.trim(duration);
                        for (n, name) in [(0, "Start"), (1, "End")] {
                            let r = next(ui);
                            let secs = if n == 0 {
                                trim.start
                            } else if known {
                                trim.end
                            } else {
                                0.0
                            };
                            let (l, rest) = r.split_left_right_at_x(r.left() + r.width() * 0.3);
                            ui.painter().text(
                                l.left_center(),
                                Align2::LEFT_CENTER,
                                format!("{name} {}", clock(secs)),
                                m.font_id(FontSize::Pt8),
                                text,
                            );
                            let mut v = if known { (secs / duration) as f32 } else { 0.0 };
                            let control = Control {
                                menu: ParamMenu::Off,
                                bipolar: false,
                                disabled: !known,
                                ..Control::new(
                                    id.with(("trim", n)),
                                    rest,
                                    "",
                                    accent,
                                    if n == 0 { 0.0 } else { 1.0 },
                                )
                            };
                            let response = h_slider(ui, cx, &control, &mut v, |_| String::new());
                            // Only a drag moves the trim: the slider's own value, rounded to f32, would creep.
                            if known && (response.dragged() || response.changed()) {
                                let at = f64::from(v.clamp(0.0, 1.0)) * duration;
                                if response.dragged() {
                                    scrub = Some(at.min((duration - 0.05).max(0.0)));
                                }
                                if n == 0 && (at - trim.start).abs() > 1e-6 {
                                    s.start = at.min(trim.end - 0.1).max(0.0);
                                } else if n == 1 && (at - trim.end).abs() > 1e-6 {
                                    // The video's end is 0, so a later length still runs to it.
                                    s.end = if at >= duration - 0.05 {
                                        0.0
                                    } else {
                                        at.max(trim.start + 0.1)
                                    };
                                }
                            }
                        }
                        let r = next(ui);
                        let (a, b) = r.split_left_right_at_x(r.center().x - m.u(0.1));
                        let b = b.with_min_x(b.left() + m.u(0.2));
                        let looped = Button {
                            fill_off: bg,
                            corner: style.corner,
                            ..Button::new(id.with("loop"), a, "Loop", false, c)
                        };
                        if button(ui, cx, &looped, s.looped).clicked() {
                            s.looped = !s.looped;
                        }
                        let muted = Button {
                            fill_off: bg,
                            corner: style.corner,
                            ..Button::new(id.with("mute"), b, "Mute", false, c)
                        };
                        if button(ui, cx, &muted, s.muted).clicked() {
                            s.muted = !s.muted;
                        }
                        let r = next(ui);
                        let rest = label(ui, r, &format!("Volume {}%", (s.volume * 100.0).round()));
                        let control = Control {
                            menu: ParamMenu::Off,
                            bipolar: false,
                            disabled: s.muted,
                            ..Control::new(id.with("volume"), rest, "", accent, 0.8)
                        };
                        h_slider(ui, cx, &control, &mut s.volume, |_| String::new());
                        s.volume = s.volume.clamp(0.0, 1.0);
                    }

                    let r = next(ui);
                    let r = label(ui, r, "Display");
                    choices(
                        ui,
                        cx,
                        &style,
                        id.with("display"),
                        r,
                        &[
                            ("Window", Display::Window),
                            ("Background", Display::Background),
                        ],
                        &mut s.display,
                    );
                    // The window's opacity, or the background's.
                    let opacity = match s.display {
                        Display::Window => Some(&mut s.window_opacity),
                        Display::Background => Some(&mut s.background_opacity),
                        Display::Hidden => None,
                    };
                    if let Some(opacity) = opacity {
                        let r = next(ui);
                        let percent = (*opacity * 100.0).round();
                        let rest = label(ui, r, &format!("Opacity {percent}%"));
                        let control = Control {
                            menu: ParamMenu::Off,
                            bipolar: false,
                            ..Control::new(id.with("opacity"), rest, "", accent, 1.0)
                        };
                        h_slider(ui, cx, &control, opacity, |_| String::new());
                        *opacity = opacity.clamp(0.05, 1.0);
                    }
                    let r = next(ui);
                    let r = label(ui, r, "Fit");
                    choices(
                        ui,
                        cx,
                        &style,
                        id.with("fit"),
                        r,
                        &[
                            ("Fit", Fit::Fit),
                            ("Fill", Fit::Fill),
                            ("Stretch", Fit::Stretch),
                        ],
                        &mut s.fit,
                    );
                    // The window's size, for a window only.
                    if s.display == Display::Window {
                        let r = next(ui);
                        let r = label(ui, r, "Window");
                        let mut maxi = s.maxi;
                        choices(
                            ui,
                            cx,
                            &style,
                            id.with("size"),
                            r,
                            &[("Minimized", false), ("Maximized", true)],
                            &mut maxi,
                        );
                        s.maxi = maxi;
                    }
                });
        });
    state.scrub = scrub;
    if let Some(source) = pick {
        state.error = None;
        state.media.pick(source, &ctx);
    }
    if close {
        state.scrub = None;
        ctx.data_mut(|d| d.remove::<Rect>(Id::new(PANEL_RECT)));
    }
    close.then_some(Nav::Close)
}

/// The choice buttons' look.
struct Style {
    bg: Color32,
    corner: f32,
}

/// A row of equal buttons, the chosen one lit; a tap chooses. Returns whether it changed.
fn choices<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    cx: &UiCtx,
    style: &Style,
    id: Id,
    rect: Rect,
    items: &[(&str, T)],
    value: &mut T,
) -> bool {
    let gap = cx.m.u(0.15);
    let n = items.len().max(1) as f32;
    let w = (rect.width() - gap * (n - 1.0)) / n;
    let mut changed = false;
    for (i, (name, item)) in items.iter().enumerate() {
        let r = Rect::from_min_size(
            pos2(rect.left() + i as f32 * (w + gap), rect.top()),
            vec2(w, rect.height()),
        );
        let b = Button {
            fill_off: style.bg,
            corner: style.corner,
            font: FontSize::Pt8,
            ..Button::new(id.with(i), r, name, false, &cx.theme.colors)
        };
        if button(ui, cx, &b, *value == *item).clicked() && *value != *item {
            *value = *item;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_reads_minutes_seconds_and_tenths() {
        assert_eq!(clock(0.0), "0:00.0");
        assert_eq!(clock(61.26), "1:01.3");
        assert_eq!(clock(-3.0), "0:00.0");
    }
}
