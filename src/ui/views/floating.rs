//! Floating module windows (0.0.25): a card's `Float` puts its module in a window of its own, in front of any view.
//! Any number can be open, each once per module (its `Float` is dimmed meanwhile). A window's title bar (channel and
//! module name) moves it, a drag on its buttons too (0.0.29); its edges resize it (0.0.26): the left or right one the
//! width, which zooms the card (its look kept), the bottom one the height, a bottom corner both. The card fits the
//! window, whole and in its proportions, smaller where the window is (0.0.29 a Lemon editor's, 0.0.30 every one). Its
//! ✕, at the bar's left, far from the card's ≡, closes it; its `–` collapses it to the title bar, and in the same
//! place its `□` brings it back (0.0.29). It closes by itself once its module or channel is gone. It draws the song's
//! module each frame, so an edit from anywhere (the rack, automation, MCP) shows at once. Windows are
//! the app's, not the song's: a song that opens starts with none.
//!
//! They draw in the views' layer, after the views, the side rack and the corner buttons, before every other overlay
//! (0.0.28): behind the main menu's file browser and the dialogs drawn there, and behind every browser, picker and
//! popup, which are layers above it. Behind the keyboard panel too: nothing of a window shows or takes a touch over the
//! transport bar and the keys, which span the screen's width, though a window may be moved down under them.
//! A press on one brings it in front of the others. A window opens no taller than most of the room above the keyboard,
//! so its bottom edge is always there to resize it (0.0.27: a tall Lemon editor filled the screen).
//!
//! A built-in Lemon plugin's window drives its editor, and the side rack's card shows the same picture and passes its
//! own touches on (0.0.27, [`lemon_card::mirror`]). Its title bar has the virtual mouse's switch (0.0.27), as the
//! editor's full screen has: on, the card is a touchpad moving an arrow cursor, and the floating Left and Right buttons
//! click at it (their grip moves them in the window).

use eframe::egui::{
    self, Align2, Color32, Id, Pos2, Rect, Sense, Stroke, StrokeKind, UiBuilder, Vec2, pos2, vec2,
};

use super::{AppCtx, Nav, rack};
use crate::metrics::FontSize;
use crate::song::{ModuleInstance, Song};
use crate::ui::rack::lemon_card;

/// A card's width in U at zoom 1: the side rack's card column.
const COLUMN: f32 = 17.0;
/// The title bar's height, in U.
const TITLE: f32 = 1.25;
/// The bottom bar's height (the resize grip's), in U.
const FOOT: f32 = 0.75;
/// The side edges' grab, in U, half inside the window.
const EDGE: f32 = 0.5;
/// The least card height shown, in U.
const LEAST: f32 = 2.0;
/// The most of the room above the keyboard a window's card takes as it opens.
const OPEN_SHARE: f32 = 0.7;
/// The zoom range.
const ZOOM: [f32; 2] = [0.5, 2.5];
/// How far each new window opens down and right of the last one, in U.
const CASCADE: f32 = 1.5;
/// Where the windows' rects are kept for [`covered`].
const RECTS: &str = "floating module windows";

/// One window: its module, by channel id and instance id (they survive channel moves), its place, zoom and height, and
/// a rack state of its own, so that it never disturbs the side rack's.
pub struct Window {
    pub channel_id: i32,
    pub instance_id: i32,
    /// The top-left corner, in points.
    at: Pos2,
    zoom: f32,
    /// The card's shown height in points, once a bottom edge set it (0.0.26); else the card's own.
    body: Option<f32>,
    /// The card's scale, in device pixels per U, while it fits a window smaller than it (0.0.30, [`show`]).
    fit_px: Option<f32>,
    /// Collapsed to its title bar (0.0.26).
    minimized: bool,
    /// A Patcher window fills the room above the keyboard (0.0.31; its title bar's maximize toggles it).
    maximized: bool,
    /// A Lemon editor's virtual mouse is on, and where its Left and Right buttons were moved to (their centre as a
    /// fraction of the card's view; `None`: its bottom right corner), 0.0.27.
    mouse: bool,
    buttons: Option<Vec2>,
    /// What keeps the window's widget ids apart from every other's.
    key: u64,
    rack: rack::State,
}

/// The open windows, back to front: a press on one puts it last.
#[derive(Default)]
pub struct State {
    windows: Vec<Window>,
    next: u64,
}

impl State {
    /// Opens module `instance_id` of the channel with id `channel_id`, cascading in `area` (points); a module that
    /// already has a window keeps that one.
    pub fn open(&mut self, channel_id: i32, instance_id: i32, area: Rect, u: f32) {
        // Already open: it comes in front, its card shown (0.0.27: the side rack's `Float` is no longer dimmed).
        let key = (channel_id, instance_id);
        if let Some(i) = (self.windows.iter()).position(|w| (w.channel_id, w.instance_id) == key) {
            let mut w = self.windows.remove(i);
            w.minimized = false;
            self.windows.push(w);
            return;
        }
        let step = (self.windows.len() % 6) as f32 * CASCADE * u;
        let at = area.left_top() + vec2(area.width() * 0.1, area.height() * 0.1) + vec2(step, step);
        self.windows.push(Window {
            channel_id,
            instance_id,
            at,
            zoom: 1.0,
            body: None,
            fit_px: None,
            minimized: false,
            maximized: false,
            mouse: false,
            buttons: None,
            key: self.next,
            rack: rack::State::default(),
        });
        self.next += 1;
    }

    /// Closes the windows whose module or channel is gone.
    pub fn retain_live(&mut self, song: &Song) {
        self.windows
            .retain(|w| module(song, w.channel_id, w.instance_id).is_some());
    }

    /// The modules whose window shows its card (not collapsed), as (channel id, instance id): a Lemon editor's is driven
    /// there.
    pub fn shown_modules(&self) -> Vec<(i32, i32)> {
        (self.windows.iter())
            .filter(|w| !w.minimized)
            .map(|w| (w.channel_id, w.instance_id))
            .collect()
    }

    /// The open windows' modules, as (channel id, instance id), back to front.
    pub fn open_modules(&self) -> Vec<(i32, i32)> {
        (self.windows.iter())
            .map(|w| (w.channel_id, w.instance_id))
            .collect()
    }

    /// A press at `at` on a window (`rects`, as last drawn, back to front) brings it in front.
    fn raise(&mut self, rects: &[(u64, Rect)], at: Pos2) {
        let Some(&(key, _)) = rects.iter().rev().find(|(_, r)| r.contains(at)) else {
            return;
        };
        if let Some(i) = self.windows.iter().position(|w| w.key == key) {
            let w = self.windows.remove(i);
            self.windows.push(w);
        }
    }
}

/// Module `instance_id` of the channel with id `channel_id`, a drum pad's own rack's included.
fn module(song: &Song, channel_id: i32, instance_id: i32) -> Option<&ModuleInstance> {
    let channel = song.channels.iter().find(|c| c.id == channel_id)?;
    channel.rack.get(instance_id)
}

/// The windows' rects as last drawn, with their keys, back to front.
fn last_rects(ctx: &egui::Context) -> std::sync::Arc<Vec<(u64, Rect)>> {
    ctx.data(|d| d.get_temp::<std::sync::Arc<Vec<(u64, Rect)>>>(Id::new(RECTS)))
        .unwrap_or_default()
}

/// A Patcher window is open maximized and shown (0.0.31): the keyboard panel stays shown under it.
pub fn patcher_maximized(state: &State) -> bool {
    state.windows.iter().any(|w| w.maximized && !w.minimized)
}

/// The pointer is over a floating window (as the windows were last drawn): the views and racks under it take none of
/// its touches.
pub fn covered(ctx: &egui::Context, at: Pos2) -> bool {
    last_rects(ctx).iter().any(|(_, r)| r.contains(at))
}

/// What a window's chrome asked this frame.
#[derive(Default)]
struct Chrome {
    close: bool,
    minimize: bool,
    restore: bool,
    /// The virtual mouse's switch was tapped (a Lemon editor's window).
    mouse: bool,
    /// A Patcher window's maximize was tapped (0.0.31).
    maximize: bool,
}

/// Draws the windows over the views and the racks, takes in the card `Float` of the side rack (`main`), and passes
/// what their cards asked of the app on to `main`. Returns the overlays their cards open.
pub fn show(
    state: &mut State,
    main: &mut rack::State,
    ui: &mut egui::Ui,
    app: &mut AppCtx,
    clipboard: &mut Vec<ModuleInstance>,
) -> Vec<Nav> {
    let ctx = ui.ctx().clone();
    let m = *app.cx.m;
    if let Some((channel_id, instance_id)) = main.float.take() {
        state.open(channel_id, instance_id, app.regions.area, m.u(1.0));
    }
    state.retain_live(app.song);
    if let Some(at) = ctx.input(|i| i.pointer.press_origin().filter(|_| i.pointer.any_pressed())) {
        state.raise(&last_rects(&ctx), at);
    }
    let mut navs = Vec::new();
    let mut rects = Vec::new();
    let mut close = None;
    let screen = ctx.content_rect();
    // Behind the keyboard panel (the transport bar and the keys, across the screen): nothing of a window shows or takes
    // a touch there, as if the panel lay over it.
    let room = screen.with_max_y(app.regions.transport.top().max(screen.top()));
    let covered = std::mem::replace(&mut app.covered, false);
    let theme = app.cx.theme;
    for w in &mut state.windows {
        let Some(channel) = app.song.channels.iter().position(|c| c.id == w.channel_id) else {
            continue;
        };
        let wm = m.scaled(w.zoom);
        let ppp = wm.ppp();
        let width = (COLUMN * wm.u_px()).round() / ppp;
        let Some(module) = app.song.channels[channel].rack.get(w.instance_id) else {
            continue;
        };
        // A Patcher window (its module is an FX Chain) shows the Patcher's canvas, which takes the room it has: its
        // natural size is most of the room, and maximized it fills the room.
        let is_patcher = module.type_id == honeydew_audio::fx_chain::FX_CHAIN;
        let maximized = is_patcher && w.maximized;
        let width = if maximized { room.width() } else { width };
        let units = w.rack.card_units(module);
        let natural = match is_patcher {
            true => room.height() * OPEN_SHARE,
            false => (units * wm.u_px()).round() / ppp,
        };
        let lemon = crate::ui::rack::lemon_plugin(module).is_some();
        let title = format!("{} · {}", app.song.channels[channel].name, module.title());
        let hue = app.song.channels[channel].hue;
        let (title_h, foot_h) = (wm.u(TITLE), wm.u(FOOT));
        // Until a bottom edge sets it, the card's own height, at most most of the room (0.0.27).
        let opening = natural.min((room.height().max(m.u(4.0)) * OPEN_SHARE).max(wm.u(LEAST)));
        let shown_h = match w.minimized {
            true => 0.0,
            false => w.body.unwrap_or(opening).max(wm.u(LEAST)),
        };
        let shown_h = if maximized {
            (room.height() - title_h).max(wm.u(LEAST))
        } else {
            shown_h
        };
        let shown_h = (shown_h * ppp).round() / ppp;
        let foot_h = if w.minimized || maximized {
            0.0
        } else {
            foot_h
        };
        let size = vec2(width, title_h + shown_h + foot_h);
        if maximized {
            w.at = room.left_top();
        }
        // The title bar stays on screen; it may go under the keyboard panel (0.0.28).
        let min = pos2(screen.left() - width + m.u(3.0), screen.top());
        let max = pos2(screen.right() - m.u(3.0), screen.bottom() - title_h);
        w.at = w.at.clamp(min, max.max(min));
        let at = (w.at.to_vec2() * ppp).round().to_pos2() / ppp;
        let rect = Rect::from_min_size(at, size);
        let clip = rect.intersect(room);
        rects.push((w.key, clip));
        let id = Id::new(("floating module", w.key));
        let mut wui = ui.new_child(
            UiBuilder::new()
                .id(("floating module", w.key))
                .max_rect(rect),
        );
        wui.set_clip_rect(clip);
        let ui = &mut wui;
        let colors = &theme.colors;
        let ink = crate::theme::channel_color(hue, theme).to_color32();
        let painter = ui.painter().clone();
        // The whole window first, under its parts: a touch that hits none of them stays here.
        ui.interact(rect, id.with("back"), Sense::click_and_drag());
        painter.rect_filled(rect, wm.u(0.25), colors.background.to_color32());
        let bar = Rect::from_min_size(rect.min, vec2(width, title_h));
        painter.rect_filled(bar, 0.0, ink);
        let cx = crate::ui::UiCtx { theme, m: &wm };
        let mouse = lemon.then_some(w.mouse);
        // The whole title bar moves the window, its buttons too (0.0.29): they take only taps, drawn over it, so a
        // window pushed to the side with only its buttons showing still comes back.
        let drag = ui.interact(bar, id.with("title"), Sense::drag());
        if drag.dragged() && !maximized {
            w.at += drag.drag_delta();
        }
        let maximize = is_patcher.then_some(maximized);
        let chrome = title_bar(
            ui,
            &cx,
            id,
            bar,
            (title.as_str(), ink, w.minimized),
            mouse,
            maximize,
        );
        if chrome.mouse {
            w.mouse = !w.mouse;
        }
        if chrome.maximize {
            w.maximized = !w.maximized;
        }
        if chrome.close {
            close = Some(w.key);
        }
        if chrome.minimize {
            w.minimized = true;
        }
        if chrome.restore {
            w.minimized = false;
        }
        let mut nav = None;
        if !w.minimized {
            // The card fits the room it has (0.0.29 a Lemon editor's, 0.0.30 every one): whole, at most its own size,
            // smaller in its proportions and centred, never cut or scrolled. Its scale is whole pixels per U and moves
            // only once the room has a pixel more or less for it, so a card whose height follows its scale (a Lemon
            // editor's) settles instead of going back and forth between two (its preset name with it).
            let view = Rect::from_min_size(pos2(rect.left(), bar.bottom()), vec2(width, shown_h));
            let full = wm.u_px();
            let target = full * shown_h / natural.max(1e-3);
            let fit_px = match w.fit_px {
                _ if target >= full => full,
                Some(px) if px <= target + 0.5 && px >= target - 1.5 => px,
                _ => target.floor().max(1.0),
            };
            w.fit_px = Some(fit_px);
            let cm = wm.scaled(fit_px / full);
            let card_w = (COLUMN * cm.u_px()).round() / ppp;
            let card_h = (units * cm.u_px()).round() / ppp;
            // A window the card cannot fill (the room is short) takes the card's height, so no strip shows under it.
            if !is_patcher && w.body.is_none() && card_h < shown_h - 0.5 {
                w.body = Some(card_h);
            }
            let left = ((view.center().x - card_w / 2.0) * ppp).round() / ppp;
            let card = Rect::from_min_size(pos2(left, view.top()), vec2(card_w, card_h));
            w.rack.recent = main.recent;
            // Full screen, the editor is driven there: the window paints its last frame, as the side rack does.
            w.rack.full = main.full;
            // A Lemon editor's virtual mouse: the card's view is its pad, but for the Left and Right buttons.
            let pill =
                (lemon && w.mouse).then(|| super::lemon_editor::buttons_rect(view, w.buttons, &wm));
            if lemon {
                let lc = w.rack.lemon_card(channel, w.instance_id);
                lemon_card::set_mouse(lc, w.mouse);
                let parts = pill.map(|p| super::lemon_editor::button_parts(p, &wm));
                lemon_card::set_buttons(lc, parts);
                lemon_card::set_pad_area(lc, view, pill.into_iter().collect());
            }
            let place = rack::Place {
                rect: card,
                id: id.with("card"),
                solo: Some(w.instance_id),
                m: Some(cm),
            };
            let mut card_ui = ui.new_child(UiBuilder::new().max_rect(view));
            card_ui.set_clip_rect(view.intersect(clip));
            nav = if is_patcher {
                rack::show_patcher_window(
                    &mut w.rack,
                    &mut card_ui,
                    app,
                    channel,
                    w.instance_id,
                    clipboard,
                    view,
                )
            } else {
                rack::show_in(
                    &mut w.rack,
                    &mut card_ui,
                    app,
                    channel,
                    clipboard,
                    None,
                    place,
                )
            };
            // The Patcher's canvas has the cards' outline, in the channel colour, round its edges.
            if is_patcher {
                ui.painter()
                    .rect_stroke(view, 0.0, Stroke::new(1.5, ink), StrokeKind::Inside);
            }
            if let Some(pill) = pill {
                let lc = w.rack.lemon_card(channel, w.instance_id);
                let painter = ui.painter().with_clip_rect(view.intersect(clip));
                super::lemon_editor::paint_buttons(&painter, pill, lc, &cx, &wm);
                // A finger on their grip moves them, kept in the view.
                let moved = lemon_card::take_buttons_moved(lc);
                if moved != Vec2::ZERO {
                    let at = super::lemon_editor::fraction(view, pill.center() + moved);
                    let r = super::lemon_editor::buttons_rect(view, Some(at), &wm);
                    w.buttons = Some(super::lemon_editor::fraction(view, r.center()));
                }
            }
            // The bottom bar: its corners resize both ways, the rest the height.
            let foot = Rect::from_min_size(pos2(rect.left(), view.bottom()), vec2(width, foot_h));
            let edge = colors.text.to_color32().gamma_multiply(0.5);
            for corner in [
                foot.max - vec2(2.0, 2.0),
                foot.left_bottom() + vec2(2.0, -2.0),
            ] {
                let dx = if corner.x > foot.center().x {
                    -1.0
                } else {
                    1.0
                };
                for i in 1..=3 {
                    let d = foot_h * i as f32 / 4.0;
                    painter.line_segment(
                        [corner + vec2(dx * d, 0.0), corner - vec2(0.0, d)],
                        Stroke::new(1.5, edge),
                    );
                }
            }
            let grab = wm.u(EDGE);
            let side = |x: f32| {
                Rect::from_x_y_ranges(x - grab / 2.0..=x + grab / 2.0, bar.bottom()..=foot.top())
            };
            let parts = [
                ("left", side(rect.left()), (-1.0, 0.0)),
                ("right", side(rect.right()), (1.0, 0.0)),
                ("bottom", foot.shrink2(vec2(foot_h * 2.0, 0.0)), (0.0, 1.0)),
                (
                    "bottom left",
                    Rect::from_min_size(foot.min, vec2(foot_h * 2.0, foot_h)),
                    (-1.0, 1.0),
                ),
                (
                    "bottom right",
                    Rect::from_min_max(pos2(foot.right() - foot_h * 2.0, foot.top()), foot.max),
                    (1.0, 1.0),
                ),
            ];
            // A maximized Patcher window has no edges to drag: it fills the room.
            for (name, grip, (sx, sy)) in parts.into_iter().filter(|_| !maximized) {
                let r = ui.interact(grip, id.with(name), Sense::drag());
                if r.hovered() || r.dragged() {
                    ctx.set_cursor_icon(match (sx != 0.0, sy != 0.0) {
                        (true, true) if sx < 0.0 => egui::CursorIcon::ResizeNeSw,
                        (true, true) => egui::CursorIcon::ResizeNwSe,
                        (true, false) => egui::CursorIcon::ResizeHorizontal,
                        _ => egui::CursorIcon::ResizeVertical,
                    });
                }
                if !r.dragged() {
                    continue;
                }
                let d = r.drag_delta();
                if sx != 0.0 {
                    let to = (width + sx * d.x).max(1.0);
                    let zoom = (w.zoom * to / width).clamp(ZOOM[0], ZOOM[1]);
                    let grown = width * zoom / w.zoom - width;
                    // The left edge keeps the right one in place.
                    if sx < 0.0 {
                        w.at.x -= grown;
                    }
                    w.zoom = zoom;
                }
                if sy != 0.0 {
                    let least = wm.u(LEAST);
                    w.body = Some((shown_h + d.y).max(least));
                }
            }
        }
        painter.rect_stroke(rect, wm.u(0.25), Stroke::new(1.0, ink), StrokeKind::Inside);
        if let Some(nav) = nav.filter(|n| !matches!(n, Nav::Close | Nav::Swap(_))) {
            navs.push(nav);
        }
        // What the card asked of the app goes the side rack's way.
        let r = &mut w.rack;
        main.touch = r.touch.take().or(main.touch.take());
        main.ask_delete = r.ask_delete.take().or(main.ask_delete.take());
        main.ask_remove = r.ask_remove.take().or(main.ask_remove.take());
        main.ask_clear = r.ask_clear.take().or(main.ask_clear.take());
        main.list_inputs |= std::mem::take(&mut r.list_inputs);
        main.route = r.route.take().or(main.route.take());
        main.step = r.step.take().or(main.step.take());
        if let Some(float) = r.float.take() {
            main.float = Some(float);
        }
    }
    app.covered = covered;
    if let Some(key) = close {
        state.windows.retain(|w| w.key != key);
    }
    ctx.data_mut(|d| d.insert_temp(Id::new(RECTS), std::sync::Arc::new(rects)));
    navs
}

/// The title bar in `bar`: the ✕ at its left (far from the card's ≡ under its right end, 0.0.26), the name, then one
/// button in one place (0.0.29): `–` (collapse to the bar), which collapsed is `□` (bring the window back). What they
/// asked; a drag anywhere on the bar, its buttons too, moves the window ([`show`]).
/// `mouse`: a Lemon editor's window, its virtual mouse on or off; its switch goes left of `–` (0.0.27).
fn title_bar(
    ui: &mut egui::Ui,
    cx: &crate::ui::UiCtx,
    id: Id,
    bar: Rect,
    (title, ink, minimized): (&str, Color32, bool),
    mouse: Option<bool>,
    maximize: Option<bool>,
) -> Chrome {
    let wm = cx.m;
    let h = bar.height();
    let mut chrome = Chrome::default();
    // The bar's text and buttons are the theme's dark, as the MASTER bar's, so they read on the channel colour.
    let text = cx.theme.colors.background.to_color32();
    let x = Rect::from_min_size(bar.min, vec2(h, h));
    if crate::ui::buttons::close_x(ui, cx, id.with("close"), x, (text, 0.4), 0.6).clicked() {
        chrome.close = true;
    }
    // One button at the bar's right end (0.0.29): `–` minimizes the window, and minimized it is `□`, which brings it
    // back.
    let toggle = Rect::from_min_size(pos2(bar.right() - h, bar.top()), vec2(h, h));
    let response = ui.interact(toggle, id.with("minimize"), Sense::click());
    if response.hovered() {
        let lit = Color32::from_white_alpha(40);
        ui.painter().circle_filled(toggle.center(), h * 0.4, lit);
    }
    let stroke = Stroke::new(wm.u(0.08).max(1.0), text);
    let (s, c) = (h * 0.22, toggle.center());
    match minimized {
        false => {
            let y = c.y + s * 0.6;
            ui.painter()
                .line_segment([pos2(c.x - s, y), pos2(c.x + s, y)], stroke);
        }
        true => {
            let square = Rect::from_center_size(c, Vec2::splat(s * 2.0));
            ui.painter()
                .rect_stroke(square, 0.0, stroke, StrokeKind::Middle);
        }
    }
    if response.clicked() {
        match minimized {
            false => chrome.minimize = true,
            true => chrome.restore = true,
        }
    }
    // The virtual mouse's switch: lit (a `text` disc, the icon in the bar's colour) while it is on.
    let mut name_end = toggle.left();
    // A Patcher window's maximize (0.0.31): two squares while it fills the room, one square otherwise.
    if let Some(on) = maximize {
        let r = toggle.translate(vec2(-h, 0.0));
        name_end = r.left();
        let response = ui.interact(r, id.with("maximize"), Sense::click());
        if response.hovered() {
            ui.painter()
                .circle_filled(r.center(), h * 0.4, Color32::from_white_alpha(40));
        }
        let (s, c) = (h * 0.22, r.center());
        match on {
            true => {
                let back =
                    Rect::from_center_size(c + vec2(s * 0.4, -s * 0.4), Vec2::splat(s * 1.6));
                let front =
                    Rect::from_center_size(c + vec2(-s * 0.4, s * 0.4), Vec2::splat(s * 1.6));
                ui.painter()
                    .rect_stroke(back, 0.0, stroke, StrokeKind::Middle);
                ui.painter()
                    .rect_stroke(front, 0.0, stroke, StrokeKind::Middle);
            }
            false => {
                let square = Rect::from_center_size(c, Vec2::splat(s * 2.0));
                ui.painter()
                    .rect_stroke(square, 0.0, stroke, StrokeKind::Middle);
            }
        }
        chrome.maximize = response.clicked();
    }
    if let Some(on) = mouse {
        let r = toggle.translate(vec2(-h, 0.0));
        name_end = r.left();
        let response = ui.interact(r, id.with("mouse"), Sense::click());
        let disc = r.shrink(h * 0.12);
        let icon_ink = match on {
            true => {
                ui.painter()
                    .circle_filled(disc.center(), disc.width() / 2.0, text);
                ink
            }
            false => {
                if response.hovered() {
                    let lit = Color32::from_white_alpha(40);
                    ui.painter().circle_filled(r.center(), h * 0.4, lit);
                }
                text
            }
        };
        super::lemon_editor::mouse_icon(ui.painter(), disc, icon_ink, wm);
        chrome.mouse = response.clicked();
    }
    let name = Rect::from_x_y_ranges(x.right()..=name_end, bar.y_range());
    let font = wm.font_id(FontSize::Pt8);
    let shown = name.shrink2(vec2(wm.u(0.3), 0.0));
    (ui.painter().with_clip_rect(shown.intersect(ui.clip_rect()))).text(
        shown.left_center(),
        Align2::LEFT_CENTER,
        title,
        font,
        text,
    );
    chrome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::ChannelKind;

    #[test]
    fn a_module_opens_once_cascading_and_its_window_goes_with_it() {
        let mut song = Song::default();
        song.add_channel(ChannelKind::AudioClip);
        let ch = song.channels.len() - 1;
        let (a, b) = (
            song.channels[ch].rack.add(6),
            song.channels[ch].rack.add(11),
        );
        let id = song.channels[ch].id;
        let area = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 500.0));
        let mut state = State::default();
        state.open(id, a, area, 10.0);
        state.open(id, a, area, 10.0);
        state.open(id, b, area, 10.0);
        assert_eq!(state.open_modules(), [(id, a), (id, b)]);
        assert_eq!(state.windows[0].at, pos2(100.0, 50.0));
        assert_eq!(
            state.windows[1].at,
            pos2(115.0, 65.0),
            "the next one cascades"
        );
        state.retain_live(&song);
        assert_eq!(state.open_modules().len(), 2);
        song.channels[ch].rack.remove(a);
        state.retain_live(&song);
        assert_eq!(state.open_modules(), [(id, b)]);
        song.channels.remove(ch);
        state.retain_live(&song);
        assert_eq!(state.open_modules(), []);
    }

    #[test]
    fn a_zoomed_window_keeps_whole_pixels() {
        let m =
            crate::metrics::Metrics::from_pixels_per_point(2.0, crate::metrics::DEFAULT_UI_SCALE);
        let z = m.scaled(1.37);
        assert_eq!(z.u_px(), (m.u_px() * 1.37).round());
        assert_eq!(z.u(1.0), z.u_px() / 2.0);
        assert_eq!(m.scaled(1.0).u_px(), m.u_px());
    }
}
