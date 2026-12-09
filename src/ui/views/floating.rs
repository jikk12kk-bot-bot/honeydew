//! Floating module windows (0.0.25): a card's `Float` puts its module in a window of its own, in front of any view.
//! Any number can be open, each once per module. A window's title bar (channel and module name) moves it, the grip in
//! its bottom bar resizes it (the card zooms, its look kept), its ✕ closes it; it closes by itself once its module or
//! channel is gone. It draws the song's module each frame, so an edit from anywhere (the rack, automation, MCP)
//! shows at once. Windows are the app's, not the song's: a song that opens starts with none.

use eframe::egui::{self, Align2, Id, Order, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use super::{AppCtx, Nav, rack};
use crate::metrics::FontSize;
use crate::song::{ModuleInstance, Song};

/// A card's width in U at zoom 1: the side rack's card column.
const COLUMN: f32 = 17.0;
/// The title bar's height, in U.
const TITLE: f32 = 1.25;
/// The bottom bar's height (the resize grip's), in U.
const FOOT: f32 = 0.75;
/// The zoom range.
const ZOOM: [f32; 2] = [0.5, 2.5];
/// How far each new window opens down and right of the last one, in U.
const CASCADE: f32 = 1.5;
/// Where the windows' rects are kept for [`covered`].
const RECTS: &str = "floating module windows";

/// One window: its module, by channel id and instance id (they survive channel moves), its place and zoom, and a rack
/// state of its own, so that it never disturbs the side rack's.
pub struct Window {
    pub channel_id: i32,
    pub instance_id: i32,
    /// The top-left corner, in points.
    at: Pos2,
    zoom: f32,
    /// What keeps the window's widget ids apart from every other's.
    key: u64,
    rack: rack::State,
}

/// The open windows, in the order they opened (egui keeps which one is in front: the last one touched).
#[derive(Default)]
pub struct State {
    windows: Vec<Window>,
    next: u64,
}

impl State {
    /// Opens module `instance_id` of the channel with id `channel_id`, cascading in `area` (points); a module that
    /// already has a window keeps that one.
    pub fn open(&mut self, channel_id: i32, instance_id: i32, area: Rect, u: f32) {
        if self
            .windows
            .iter()
            .any(|w| (w.channel_id, w.instance_id) == (channel_id, instance_id))
        {
            return;
        }
        let step = (self.windows.len() % 6) as f32 * CASCADE * u;
        let at = area.left_top() + vec2(area.width() * 0.1, area.height() * 0.1) + vec2(step, step);
        self.windows.push(Window {
            channel_id,
            instance_id,
            at,
            zoom: 1.0,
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

    /// The open windows' modules, as (channel id, instance id), back to front.
    pub fn open_modules(&self) -> Vec<(i32, i32)> {
        (self.windows.iter())
            .map(|w| (w.channel_id, w.instance_id))
            .collect()
    }
}

/// Module `instance_id` of the channel with id `channel_id`, a drum pad's own rack's included.
fn module(song: &Song, channel_id: i32, instance_id: i32) -> Option<&ModuleInstance> {
    let channel = song.channels.iter().find(|c| c.id == channel_id)?;
    channel.rack.get(instance_id)
}

/// The pointer is over a floating window (as the windows were last drawn): the views and racks under it take none of
/// its touches.
pub fn covered(ctx: &egui::Context, at: Pos2) -> bool {
    let rects = ctx.data(|d| d.get_temp::<std::sync::Arc<Vec<Rect>>>(Id::new(RECTS)));
    rects.is_some_and(|r| r.iter().any(|r| r.contains(at)))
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
    let mut navs = Vec::new();
    let mut rects = Vec::new();
    let mut close = None;
    let screen = ctx.content_rect();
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
        let card_h = (w.rack.card_units(module) * wm.u_px()).round() / ppp;
        let title = format!("{} · {}", app.song.channels[channel].name, module.title());
        let hue = app.song.channels[channel].hue;
        let (title_h, foot_h) = (wm.u(TITLE), wm.u(FOOT));
        // The title bar stays on screen.
        let size = vec2(width, title_h + card_h + foot_h);
        let min = pos2(screen.left() - width + m.u(3.0), screen.top());
        let max = pos2(screen.right() - m.u(3.0), screen.bottom() - title_h);
        w.at = w.at.clamp(min, max.max(min));
        let at = (w.at.to_vec2() * ppp).round().to_pos2() / ppp;
        let rect = Rect::from_min_size(at, size);
        rects.push(rect);
        let id = Id::new(("floating module", w.key));
        let area = egui::Area::new(id)
            .order(Order::Middle)
            .fixed_pos(rect.min)
            .constrain(false)
            .movable(false);
        let response = area.show(&ctx, |ui| {
            ui.set_min_size(size);
            ui.set_clip_rect(rect);
            let colors = &theme.colors;
            let ink = crate::theme::channel_color(hue, theme).to_color32();
            let painter = ui.painter().clone();
            painter.rect_filled(rect, wm.u(0.25), colors.background.to_color32());
            // The title bar: a drag moves the window.
            let bar = Rect::from_min_size(rect.min, vec2(width, title_h));
            painter.rect_filled(bar, 0.0, ink);
            let x = Rect::from_min_size(
                pos2(bar.right() - title_h, bar.top()),
                vec2(title_h, title_h),
            );
            let drag = ui.interact(bar.with_max_x(x.left()), id.with("title"), Sense::drag());
            if drag.dragged() {
                w.at += drag.drag_delta();
            }
            let text = colors.text.to_color32();
            let font = wm.font_id(FontSize::Pt8);
            let name = bar.with_max_x(x.left()).shrink2(vec2(wm.u(0.4), 0.0));
            ui.painter().with_clip_rect(name).text(
                name.left_center(),
                Align2::LEFT_CENTER,
                &title,
                font,
                text,
            );
            let cx = crate::ui::UiCtx { theme, m: &wm };
            let surface = (ink, 0.4);
            if crate::ui::buttons::close_x(ui, &cx, id.with("close"), x, surface, 0.6).clicked() {
                close = Some(w.key);
            }
            // The card.
            let card = Rect::from_min_size(pos2(rect.left(), bar.bottom()), vec2(width, card_h));
            w.rack.recent = main.recent;
            let place = rack::Place {
                rect: card,
                id: id.with("card"),
                solo: Some(w.instance_id),
                m: Some(wm),
            };
            let nav = rack::show_in(&mut w.rack, ui, app, channel, clipboard, None, place);
            // The bottom bar: its grip zooms the window.
            let foot = Rect::from_min_size(pos2(rect.left(), card.bottom()), vec2(width, foot_h));
            let grip = Rect::from_min_max(pos2(foot.right() - foot_h * 2.0, foot.top()), foot.max);
            let resize = ui.interact(grip, id.with("grip"), Sense::drag());
            let edge = colors.text.to_color32().gamma_multiply(0.5);
            for i in 1..=3 {
                let d = foot_h * i as f32 / 4.0;
                let corner = foot.max - vec2(2.0, 2.0);
                painter.line_segment(
                    [corner - vec2(d, 0.0), corner - vec2(0.0, d)],
                    Stroke::new(1.5, edge),
                );
            }
            if resize.dragged() {
                let to = (width + resize.drag_delta().x).max(1.0);
                w.zoom = (w.zoom * to / width).clamp(ZOOM[0], ZOOM[1]);
            }
            painter.rect_stroke(rect, wm.u(0.25), Stroke::new(1.0, ink), StrokeKind::Inside);
            nav
        });
        if let Some(nav) = response
            .inner
            .filter(|n| !matches!(n, Nav::Close | Nav::Swap(_)))
        {
            navs.push(nav);
        }
        // What the card asked of the app goes the side rack's way.
        let r = &mut w.rack;
        main.touch = r.touch.take().or(main.touch.take());
        main.ask_delete = r.ask_delete.take().or(main.ask_delete.take());
        main.ask_remove = r.ask_remove.take().or(main.ask_remove.take());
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
