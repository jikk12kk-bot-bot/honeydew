//! The rack's group view (0.0.26): while channels or pads are selected together ([`crate::ui::multi_select`]), it
//! takes the side rack's place. A header bar in the top selected channel's colour says how many are selected; under it
//! one line stands for every member's existing effects (not expandable; its ≡ has `Move up`, `Move down`, `Insert
//! above` and `Insert below`, no `Delete`; a drag moves it), then a line for each effect the view added to every member
//! (a note effect's on top), and one `Add Module` row, whose pick goes to the bottom of every member's chain. The
//! host applies what was asked ([`GroupAction`]), each an undo step; the sends are never touched.
//!
//! A tap on an added line opens its full card under it, and another closes it (0.0.27): the card shows the first
//! member's copy, and the host gives its edits to every copy ([`RackPanel::group_open`]), one undo step each.

use eframe::egui::{Align2, Id, Rect, Sense, StrokeKind, Ui, pos2, vec2};

use super::{RackActions, RackPanel, add_row};
use crate::icons::{IconId, draw_icon};
use crate::metrics::FontSize;
use crate::song::ModuleInstance;
use crate::theme::channel_color;
use crate::ui::UiCtx;
use crate::ui::modules_browser::InsertAt;
use crate::ui::multi_select::GroupPlace;
use crate::ui::popup::{self, PopupItem};

/// A line's height, the gap under it and the view's inset, in U.
const LINE: f32 = 1.75;
const GAP: f32 = 0.25;
const INSET: f32 = 0.5;

/// What the group view shows: the top selected channel's hue, how many are selected, and its lines in order.
#[derive(Clone, Debug, Default)]
pub struct GroupShown {
    pub hue: f32,
    pub count: usize,
    pub lines: Vec<GroupLine>,
}

/// One line: its index among the group's items, its label, and whether it is the line for the existing effects or a
/// note effect's; the indices one step up and down move it to, if any.
#[derive(Clone, Debug)]
pub struct GroupLine {
    pub item: usize,
    pub label: String,
    pub line: bool,
    pub note: bool,
    pub up: Option<usize>,
    pub down: Option<usize>,
}

/// What the group view asked: an add at a place (the host opens the Modules browser), a line moved from one item
/// index to another, or an added line's effect taken out of every member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupAction {
    Add(GroupPlace),
    Move(usize, usize),
    Delete(usize),
}

/// A line's ≡ menu items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineMenu {
    Up,
    Down,
    Above,
    Below,
    Delete,
}

/// The ≡ menu of `line`.
fn line_menu(line: &GroupLine) -> Vec<PopupItem<LineMenu>> {
    let item = |action, row, label: &'static str, enabled: bool| PopupItem {
        disabled: !enabled,
        ..PopupItem::new(action, 0, row, label)
    };
    let mut items = Vec::new();
    if !line.note {
        items.push(item(LineMenu::Up, 0, "Move up", line.up.is_some()));
        items.push(item(LineMenu::Down, 1, "Move down", line.down.is_some()));
    }
    if line.line {
        items.push(item(LineMenu::Above, 2, "Insert above", true));
        items.push(item(LineMenu::Below, 3, "Insert below", true));
    } else {
        items.push(item(LineMenu::Delete, 2, "Delete", true));
    }
    items
}

impl RackPanel {
    /// Draws the group view in `rect` (the side rack's place) and returns what it asked, in [`RackActions::group`]; an
    /// add also opens the Modules browser ([`RackActions::open_browser`]). `open`: the open line's module (a copy, on
    /// the song's channel of that index and id), whose card shows under it and edits it, its edits in the actions as a
    /// card's are.
    pub fn show_group(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        rect: Rect,
        shown: &GroupShown,
        mut open: Option<((usize, i32), &mut ModuleInstance)>,
    ) -> RackActions {
        let (m, colors) = (cx.m, &cx.theme.colors);
        let mut actions = RackActions::default();
        let hue = channel_color(shown.hue, cx.theme);
        let ink = hue.to_color32();
        let contrast = colors
            .best_contrasting(hue, &colors.contrast_candidates())
            .to_color32();
        let text = colors.text.to_color32();
        let painter = ui.painter().clone();
        let id = ui.id().with("group view");
        // The whole rack's place first: the touches that hit none of its parts stay here.
        ui.interact(rect, id.with("back"), Sense::click_and_drag());
        painter.rect_filled(rect, 0.0, contrast);
        let inner = rect.shrink(m.u(INSET));
        let (line_h, pitch) = (m.u(LINE), m.u(LINE + GAP));
        // The header bar, in the top selected channel's colour.
        let header = Rect::from_min_size(inner.min, vec2(inner.width(), line_h));
        painter.rect_filled(header, m.u(0.25), ink);
        painter.text(
            header.left_center() + vec2(m.u(0.5), 0.0),
            Align2::LEFT_CENTER,
            format!("{} selected", shown.count),
            m.font_id(FontSize::Pt10),
            contrast,
        );
        let top = header.bottom() + m.u(GAP * 2.0);
        // The open line's card: its height in points, the lines below it moved down by it and a gap.
        let ppp = m.ppp();
        self.column = ((inner.width() * ppp).floor(), m.u_px());
        let open_k = (self.group_open)
            .and_then(|item| shown.lines.iter().position(|l| l.item == item && !l.line))
            .filter(|_| open.is_some());
        if open_k.is_none() {
            self.group_open = None;
        }
        let card_h = match (&open, open_k) {
            (Some((_, module)), Some(_)) => self.card_height(module) * m.u_px() / ppp + m.u(GAP),
            _ => 0.0,
        };
        let slot = |k: usize| {
            let below = open_k.is_some_and(|o| k > o);
            Rect::from_min_size(
                pos2(
                    inner.left(),
                    top + k as f32 * pitch + if below { card_h } else { 0.0 },
                ),
                vec2(inner.width(), line_h),
            )
        };
        // The drag of a line (not a note effect's): which one, and how far the finger went.
        let drag_id = id.with("drag");
        let mut dragging: Option<(usize, f32)> = ui.data(|d| d.get_temp(drag_id));
        let first_body = shown.lines.iter().take_while(|l| l.note).count();
        let mut menu_at = None;
        let mut order: Vec<usize> = (0..shown.lines.len()).collect();
        // The dragged line last, over the others.
        order.sort_by_key(|&k| dragging.is_some_and(|(d, _)| d == k));
        for k in order {
            let line = &shown.lines[k];
            let mut r = slot(k);
            if let Some((_, dy)) = dragging.filter(|&(d, _)| d == k) {
                let lo = slot(first_body).top() - r.top();
                let hi = slot(shown.lines.len().saturating_sub(1)).top() - r.top();
                r = r.translate(vec2(0.0, dy.clamp(lo, hi)));
            }
            let fill = colors.module_fill.to_color32();
            painter.rect_filled(r, m.u(0.2), fill);
            if line.line {
                // The line for every existing effect: the channel colour's bar down its left, stacked cards' look.
                let bar = r.with_max_x(r.left() + m.u(0.3));
                painter.rect_filled(bar, m.u(0.1), ink);
            }
            // Outlined as the rack's cards are (0.0.27).
            painter.rect_stroke(r, m.u(0.2), super::card_outline(cx), StrokeKind::Inside);
            let menu = Rect::from_min_size(pos2(r.right() - line_h, r.top()), vec2(line_h, line_h));
            let name = Rect::from_x_y_ranges(r.left() + m.u(0.6)..=menu.left(), r.y_range());
            painter.with_clip_rect(name.intersect(ui.clip_rect())).text(
                name.left_center(),
                Align2::LEFT_CENTER,
                &line.label,
                m.font_id(FontSize::Pt10),
                text,
            );
            draw_icon(&painter, menu, IconId::Menu, text, 0.6, m);
            if ui
                .interact(menu, id.with(("menu", line.item)), Sense::click())
                .clicked()
            {
                menu_at = Some((line.item, menu.center()));
            }
            if line.note {
                continue;
            }
            // An added line's tap opens its card, or closes it.
            let sense = match line.line {
                true => Sense::drag(),
                false => Sense::click_and_drag(),
            };
            let grab = ui.interact(
                slot(k).with_max_x(menu.left()),
                id.with(("line", line.item)),
                sense,
            );
            if grab.clicked() && !line.line {
                self.group_open = match self.group_open == Some(line.item) {
                    true => None,
                    false => Some(line.item),
                };
            }
            if grab.drag_started() {
                dragging = Some((k, 0.0));
            }
            let Some((d, mut dy)) = dragging.filter(|&(d, _)| d == k) else {
                continue;
            };
            if grab.dragged() {
                dy += grab.drag_delta().y;
                ui.ctx().request_repaint();
            }
            dragging = Some((d, dy));
            if grab.drag_stopped() {
                let steps = (dy / pitch).round() as isize;
                let last = shown.lines.len().saturating_sub(1) as isize;
                let to = (d as isize + steps).clamp(first_body as isize, last) as usize;
                if to != d {
                    actions.group = Some(GroupAction::Move(line.item, shown.lines[to].item));
                }
                dragging = None;
            }
        }
        if dragging.is_some() && !ui.input(|i| i.pointer.any_down()) {
            dragging = None;
        }
        ui.data_mut(|d| d.insert_temp(drag_id, dragging));
        // The open line's card, under it, as the rack shows it; its edits are the first copy's, which the host gives to
        // every copy.
        if let (Some(((index, channel_id), module)), Some(k)) = (open.as_mut(), open_k) {
            let line = slot(k);
            let height = self.card_height(module) * m.u_px() / ppp;
            let card = Rect::from_min_size(
                pos2(inner.left(), line.bottom() + m.u(GAP)),
                vec2(inner.width(), height),
            );
            let kept = (self.channel, self.channel_id);
            (self.channel, self.channel_id) = (*index, *channel_id);
            let edits = self.card(ui, cx, card, module, false, ink, 2);
            self.absorb(&mut actions, *index, module, edits);
            (self.channel, self.channel_id) = kept;
        }
        // One `Add Module` row: its pick goes to the bottom of every member's chain.
        let add = slot(shown.lines.len()).translate(vec2(0.0, m.u(GAP)));
        let add = match open_k {
            Some(k) if k + 1 == shown.lines.len() => add.translate(vec2(0.0, card_h)),
            _ => add,
        };
        add_row(ui, cx, add, "Add Module", ink, Some(contrast));
        painter.rect_stroke(add, m.u(0.2), super::card_outline(cx), StrokeKind::Inside);
        if ui.interact(add, id.with("add"), Sense::click()).clicked() {
            actions.group = Some(GroupAction::Add(GroupPlace::End));
        }
        if let Some(open) = menu_at {
            self.group_menu = Some(open);
        }
        self.group_popup(ui, cx, shown, &mut actions);
        if let Some(GroupAction::Add(_)) = actions.group {
            actions.open_browser = Some(InsertAt::End);
        }
        actions
    }

    /// A line's ≡ menu while it is open.
    fn group_popup(&mut self, ui: &Ui, cx: &UiCtx, shown: &GroupShown, actions: &mut RackActions) {
        let Some((item, at)) = self.group_menu else {
            return;
        };
        let Some(line) = shown.lines.iter().find(|l| l.item == item) else {
            self.group_menu = None;
            return;
        };
        let ctx = ui.ctx();
        let items = line_menu(line);
        let menu_id: Id = ui.id().with(("group line menu", item));
        let r = popup::show(ctx, menu_id, at, ctx.content_rect(), &items, cx);
        if r.close {
            self.group_menu = None;
            ctx.request_repaint();
        }
        actions.group = match r.selected {
            Some(LineMenu::Up) => line.up.map(|to| GroupAction::Move(item, to)),
            Some(LineMenu::Down) => line.down.map(|to| GroupAction::Move(item, to)),
            Some(LineMenu::Above) => Some(GroupAction::Add(GroupPlace::Before)),
            Some(LineMenu::Below) => Some(GroupAction::Add(GroupPlace::After)),
            Some(LineMenu::Delete) => Some(GroupAction::Delete(item)),
            None => actions.group,
        };
    }
}

/// The group view's lines for `group` of the multi-select's members in `song` ([`crate::ui::multi_select::Group`]).
pub fn lines(group: &crate::ui::multi_select::Group, song: &crate::song::Song) -> Vec<GroupLine> {
    use crate::ui::multi_select::GroupItem;
    (group.shown().into_iter())
        .map(|k| {
            let (label, line, note) = match &group.items[k] {
                GroupItem::Line => (format!("Effects ({})", group.existing(song)), true, false),
                GroupItem::Added { title, note, .. } => (title.clone(), false, *note),
            };
            GroupLine {
                item: k,
                label,
                line,
                note,
                up: (!note).then(|| group.step(k, true)).flatten(),
                down: (!note).then(|| group.step(k, false)).flatten(),
            }
        })
        .collect()
}

/// The colour a group view header takes is the top selected channel's: of `members`, the one first in `song`'s
/// channels.
pub fn top_hue(members: &[crate::ui::multi_select::Member], song: &crate::song::Song) -> f32 {
    (song.channels.iter())
        .find(|c| members.iter().any(|m| m.0 == c.id))
        .map_or(0.0, |c| c.hue)
}
