//! The rack's group view (0.0.26): while channels or pads are selected together ([`crate::ui::multi_select`]), it
//! takes the side rack's place. A header in the multi-select pill's look says how many are selected; under it one line
//! stands for every member's own modules, `Modules (n)` (not expandable; its ≡ has `Move up`, `Move down`, `Insert
//! above` and `Insert below`, no `Delete`), then the full card of each module the view added to every member (a note
//! effect's on top), and one `Add Module` row, whose pick goes to the bottom of every member's chain. A long press on
//! the line or on a card's name holds it, and its drag moves it, as the rack's cards move (0.0.28). The host applies
//! what was asked ([`GroupAction`]), each an undo step, and gives a card's edits (the first member's copy) to every
//! copy; the sends are never touched.

use eframe::egui::{Align2, Id, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::{RackActions, RackPanel, add_row};
use crate::icons::{IconId, draw_icon};
use crate::metrics::FontSize;
use crate::song::ModuleInstance;
use crate::theme::channel_color;
use crate::ui::modules_browser::InsertAt;
use crate::ui::multi_select::GroupPlace;
use crate::ui::popup::{self, PopupItem};
use crate::ui::{UiCtx, gesture};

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

/// A card the group view shows for an added line (0.0.28): the line's item, the song's channel (index, id) its copy is
/// on, and that copy (a clone, which the card edits; the host gives its edits to every copy).
pub struct GroupCard<'a> {
    pub item: usize,
    pub channel: (usize, i32),
    pub module: &'a mut ModuleInstance,
}

/// A held line or card of the group view: its place among the lines and where the press went down, in points down the
/// lines (the scroll taken out).
#[derive(Clone, Copy, Debug)]
struct GroupDrag {
    k: usize,
    origin: f32,
}

impl RackPanel {
    /// Draws the group view in `rect` (the side rack's place) and returns what it asked, in [`RackActions::group`]; an
    /// add also opens the Modules browser ([`RackActions::open_browser`]). Each added line is its module's full card
    /// (0.0.28, `cards`), edited as in the rack, its edits in the actions as a card's are; a long press on a card's name
    /// or on the modules' line holds it, and the drag moves it among the others (not above a note effect's, which stays
    /// on top). Taller than the rect, the lines scroll (a drag on the background, the wheel).
    pub fn show_group(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        rect: Rect,
        shown: &GroupShown,
        mut cards: Vec<GroupCard<'_>>,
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
        // The whole rack's place first: the touches that hit none of its parts stay here, and its drag scrolls.
        let back = ui.interact(rect, id.with("back"), Sense::click_and_drag());
        painter.rect_filled(rect, 0.0, contrast);
        let inner = rect.shrink(m.u(INSET));
        let (line_h, gap) = (m.u(LINE), m.u(GAP));
        let ppp = m.ppp();
        // The header, as the multi-select's pill (0.0.28): `moduleFill` in the floating buttons' rim, its text in the
        // top selected channel's colour.
        let header = Rect::from_min_size(inner.min, vec2(inner.width(), line_h));
        let t = m.t();
        let rim = super::card_outline(cx).color;
        painter.rect_filled(header.expand(t), line_h / 2.0 + t, rim);
        painter.rect_filled(header, line_h / 2.0, colors.module_fill.to_color32());
        painter.text(
            header.left_center() + vec2(m.u(0.75), 0.0),
            Align2::LEFT_CENTER,
            format!("{} selected", shown.count),
            m.font_id(FontSize::Pt10),
            ink,
        );
        let body = rect.with_min_y(header.bottom() + gap * 2.0);
        self.column = ((inner.width() * ppp).floor(), m.u_px());
        // Each line's height: a card's as the rack's, the modules' line and a card-less line 1.75 U.
        let card_of =
            |cards: &[GroupCard<'_>], item: usize| cards.iter().position(|c| c.item == item);
        let kept = (self.channel, self.channel_id);
        let mut heights = Vec::with_capacity(shown.lines.len());
        for l in &shown.lines {
            heights.push(match card_of(&cards, l.item) {
                Some(c) => {
                    let card = &mut cards[c];
                    card.module.minimized = false;
                    (self.channel, self.channel_id) = card.channel;
                    self.card_height(&*card.module) * m.u_px() / ppp
                }
                None => line_h,
            });
        }
        (self.channel, self.channel_id) = kept;
        let n = shown.lines.len();
        let first_body = shown.lines.iter().take_while(|l| l.note).count();
        // The held line (not a note effect's) and where the finger is.
        let drag_id = id.with("drag");
        let mut drag = ui
            .data(|d| d.get_temp::<Option<GroupDrag>>(drag_id))
            .flatten();
        drag = drag.filter(|d| d.k < n && d.k >= first_body);
        let finger = ui.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()));
        let content = n as f32 * gap + heights.iter().sum::<f32>() + line_h + gap;
        // The scroll: the background's drag, the wheel over the view, a held line near the view's ends; kept to the
        // lines.
        let most = (content - body.height() + m.u(INSET)).max(0.0);
        if back.dragged() && drag.is_none() {
            self.group_scroll -= back.drag_delta().y;
        }
        if ui.rect_contains_pointer(body) && drag.is_none() {
            self.group_scroll -= ui.input(|i| i.smooth_scroll_delta.y);
        }
        if let (Some(_), Some(p)) = (drag, finger) {
            let (edge, speed) = (m.u(1.5), m.u(0.3));
            if p.y < body.top() + edge {
                self.group_scroll -= speed;
            } else if p.y > body.bottom() - edge {
                self.group_scroll += speed;
            }
        }
        self.group_scroll = self.group_scroll.clamp(0.0, most);
        let y0 = body.top() - self.group_scroll;
        // The held line follows the finger (its press point kept in the lines' own coordinates, so a scroll under it
        // moves its drop place); the others are laid out as if it were where it would drop.
        let dy = match (drag, finger) {
            (Some(d), Some(p)) => p.y - y0 - d.origin,
            _ => 0.0,
        };
        let stack = |order: &[usize]| -> Vec<f32> {
            let mut tops = vec![0.0; n];
            let mut y = 0.0;
            for &k in order {
                tops[k] = y;
                y += heights[k] + gap;
            }
            tops
        };
        let natural: Vec<usize> = (0..n).collect();
        let home = stack(&natural);
        let to = drag.map(|d| {
            let centre = home[d.k] + dy + heights[d.k] / 2.0;
            let above = (first_body..n)
                .filter(|&j| j != d.k && home[j] + heights[j] / 2.0 < centre)
                .count();
            first_body + above
        });
        let order: Vec<usize> = match (drag, to) {
            (Some(d), Some(to)) => {
                let mut o: Vec<usize> = (0..n).filter(|&k| k != d.k).collect();
                o.insert(to.min(o.len()), d.k);
                o
            }
            _ => natural,
        };
        let tops = stack(&order);
        let clip = body.intersect(ui.clip_rect());
        let old_clip = ui.clip_rect();
        ui.set_clip_rect(clip);
        let painter = painter.with_clip_rect(clip);
        let mut menu_at = None;
        let mut held_rect = None;
        let mut released = false;
        // The held one last, over the others.
        let mut draw: Vec<usize> = (0..n).collect();
        draw.sort_by_key(|&k| drag.is_some_and(|d| d.k == k));
        for k in draw {
            let line = &shown.lines[k];
            let held = drag.is_some_and(|d| d.k == k);
            let top = match held {
                true => y0 + home[k] + dy,
                false => y0 + tops[k],
            };
            let r = Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), heights[k]));
            if !held && !r.intersects(clip) {
                continue;
            }
            if held {
                held_rect = Some(r);
            }
            if let Some(c) = card_of(&cards, line.item) {
                // The added module's full card, as the rack draws it.
                // Always open (0.0.28): its double tap and its menu's `Minimize` do nothing here.
                let GroupCard {
                    channel: (index, channel_id),
                    ref mut module,
                    ..
                } = cards[c];
                (self.channel, self.channel_id) = (index, channel_id);
                let edits = self.card(ui, cx, r, module, false, ink, 2);
                let header = edits.header;
                if header.long && header.held && !line.note {
                    let origin = ui
                        .input(|i| i.pointer.press_origin())
                        .map_or(r.top(), |p| p.y)
                        - y0;
                    drag = Some(GroupDrag { k, origin });
                }
                released |= held && header.long_released;
                // Its ≡ is its line's in the group: for every copy.
                if let Some((menu_id, at)) = self.card_menu
                    && menu_id == module.instance_id
                {
                    self.card_menu = None;
                    menu_at = Some((line.item, at));
                }
                self.absorb(&mut actions, index, module, edits);
                (self.channel, self.channel_id) = kept;
                continue;
            }
            // The modules' line: every member's own modules, the channel colour's bar down its left.
            painter.rect_filled(r, m.u(0.2), colors.module_fill.to_color32());
            if line.line {
                let bar = r.with_max_x(r.left() + m.u(0.3));
                painter.rect_filled(bar, m.u(0.1), ink);
            }
            painter.rect_stroke(r, m.u(0.2), super::card_outline(cx), StrokeKind::Inside);
            let menu = Rect::from_min_size(pos2(r.right() - line_h, r.top()), vec2(line_h, line_h));
            let name = Rect::from_x_y_ranges(r.left() + m.u(0.6)..=menu.left(), r.y_range());
            painter.with_clip_rect(name.intersect(clip)).text(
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
            // A long press holds it, as a card's name does.
            let mut grab = ui.interact(
                r.with_max_x(menu.left()),
                id.with(("line", line.item)),
                Sense::click(),
            );
            let p = gesture::press(ui, &mut grab, m, gesture::vertical);
            if p.long {
                let origin = ui
                    .input(|i| i.pointer.press_origin())
                    .map_or(r.top(), |p| p.y)
                    - y0;
                drag = Some(GroupDrag { k, origin });
            }
            released |= held && p.long_released;
        }
        // The held one's outline in the channel colour, over its neighbours.
        if let (Some(r), Some(_)) = (held_rect, drag) {
            let stroke = Stroke::new(m.u(0.12), ink);
            painter.rect_stroke(r, m.u(0.25), stroke, StrokeKind::Outside);
            ui.ctx().request_repaint();
        }
        // The drop: the held line goes where it shows.
        let up = !ui.input(|i| i.pointer.any_down());
        if let (Some(d), Some(to), true) = (drag, to, released || up) {
            if to != d.k {
                actions.group = Some(GroupAction::Move(
                    shown.lines[d.k].item,
                    shown.lines[to].item,
                ));
            }
            drag = None;
        }
        ui.data_mut(|d| d.insert_temp(drag_id, drag));
        // One `Add Module` row under the lines: its pick goes to the bottom of every member's chain.
        let last = order.last().map_or(0.0, |&k| tops[k] + heights[k] + gap);
        let add = Rect::from_min_size(
            pos2(inner.left(), y0 + last + gap),
            vec2(inner.width(), line_h),
        );
        add_row(ui, cx, add, "Add Module", ink, Some(contrast));
        painter.rect_stroke(add, m.u(0.2), super::card_outline(cx), StrokeKind::Inside);
        if ui.interact(add, id.with("add"), Sense::click()).clicked() {
            actions.group = Some(GroupAction::Add(GroupPlace::End));
        }
        ui.set_clip_rect(old_clip);
        if let Some(open) = menu_at {
            self.group_menu = Some(open);
        }
        self.group_popup(ui, cx, shown, &mut actions);
        // A note effect's edit asks for a new song once the pointer is up, as in the rack (0.0.28).
        self.settle(ui, &mut actions);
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
                GroupItem::Line => (format!("Modules ({})", group.existing(song)), true, false),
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
