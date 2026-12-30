//! Multi-select (0.0.25): channels (the playlist's track headers) or a drum channel's pads (the drum editor's row
//! headers) selected together. The track or row menu's `Select`, or a two-finger long press on the headers (0.0.26: the
//! range between the fingers, the rows between too), starts it; no channel or pad is current meanwhile; a header tap
//! then adds or takes out its row; a held header's drag moves the selected rows together, all following the finger,
//! one undo step, pads keeping their hits; the rack shows the group view ([`Group`], 0.0.26), whose adds go to every
//! selected rack (its sends untouched), one undo step each. A tap on empty space, Back, Escape or the ✕ ends it. There
//! is no action bar: only moving and adding.

use eframe::egui::{self, Align2, Color32, Id, Order, Rect, pos2, vec2};

use crate::metrics::FontSize;
use crate::params::{Role, module_spec};
use crate::song::{ModuleInstance, Song};
use crate::ui::UiCtx;

/// A member: a channel by id, or one of its drum pads (the channel's id and the pad's slot id).
pub type Member = (i32, Option<u32>);

/// Adds `item` to `set`, or takes it out if it is there.
pub fn toggle<T: PartialEq>(set: &mut Vec<T>, item: T) {
    match set.iter().position(|s| *s == item) {
        Some(k) => {
            set.remove(k);
        }
        None => set.push(item),
    }
}

/// `order` (a header drag's new order, the dragged block `dragged` where it dropped) with the `selected` blocks gathered
/// at `dragged`'s place, in their `old` order (the order before the drag).
pub fn gather(order: &[usize], selected: &[usize], dragged: usize, old: &[usize]) -> Vec<usize> {
    let mut group: Vec<usize> = (selected.iter().copied())
        .filter(|s| *s == dragged || order.contains(s))
        .collect();
    if !group.contains(&dragged) {
        group.push(dragged);
    }
    group.sort_by_key(|s| old.iter().position(|o| o == s).unwrap_or(usize::MAX));
    let mut out: Vec<usize> = (order.iter().copied())
        .filter(|b| *b == dragged || !group.contains(b))
        .collect();
    if let Some(at) = out.iter().position(|&b| b == dragged) {
        out.splice(at..=at, group);
    }
    out
}

/// The single-row moves (from, to: the row taken out at `from` goes in at `to`) that take `rows` rows to the order where
/// row `from`, dropped at `to`, has the `selected` rows gathered around it ([`gather`]), in order.
pub fn gather_moves(
    rows: usize,
    selected: &[usize],
    from: usize,
    to: usize,
) -> Vec<(usize, usize)> {
    if from >= rows || to >= rows {
        return Vec::new();
    }
    let old: Vec<usize> = (0..rows).collect();
    let mut dropped = old.clone();
    let row = dropped.remove(from);
    dropped.insert(to, row);
    let goal = gather(&dropped, selected, from, &old);
    let mut now = old;
    let mut moves = Vec::new();
    for (k, &r) in goal.iter().enumerate() {
        if let Some(i) = now.iter().position(|&x| x == r)
            && i != k
        {
            now.remove(i);
            now.insert(k, r);
            moves.push((i, k));
        }
    }
    moves
}

/// Whether module type `type_id` is added to the selected racks: a built-in effect or note effect (an instrument, or a
/// plugin, which would have to start on each channel, is not).
pub fn adds(type_id: u16) -> bool {
    !crate::song::plugin::is_plugin(type_id)
        && module_spec(type_id).is_some_and(|s| matches!(s.role, Role::Effect | Role::NoteEffect))
}

/// What a group view's `Add Module` lists (0.0.30): what every member's rack takes, note effects at most (an
/// instrument is never added, [`adds`]). With the master (or an audio channel) among them, effects only.
pub fn takes(members: &[Member], song: &Song) -> crate::ui::modules_browser::Takes {
    use crate::ui::modules_browser::Takes;
    (members.iter())
        .filter_map(|m| song.channels.iter().find(|c| c.id == m.0))
        .map(crate::ui::rack::takes)
        .fold(Takes::NoteEffects, std::cmp::min)
}

/// Where a group view's add goes (0.0.26): `Add Module`'s at the bottom, after everything; the line's `Insert above` /
/// `Insert below` before or after every member's existing modules. A note effect goes there too (0.0.29), as any other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupPlace {
    End,
    Before,
    After,
}

/// A group view line (0.0.26): the one line for every member's existing effects, or an effect the group view added to
/// every member, by its copies' instance ids.
#[derive(Clone, Debug, PartialEq)]
pub enum GroupItem {
    Line,
    Added {
        title: String,
        /// A note effect (0.0.29: in the lines' order as any other).
        note: bool,
        ids: Vec<(Member, i32)>,
    },
}

/// The rack's group view while channels or pads are selected together (0.0.26): its lines in order, for its members.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    members: Vec<Member>,
    pub items: Vec<GroupItem>,
}

/// Whether `m` is a note effect.
fn is_note(m: &ModuleInstance) -> bool {
    module_spec(m.type_id).is_some_and(|s| s.role == Role::NoteEffect)
}

impl Group {
    /// The group of `members`: a new one once they changed, its lines what their racks share ([`Self::found`]); added
    /// lines whose copies are all gone (deleted elsewhere, an undo) go.
    pub fn sync(&mut self, members: &[Member], song: &Song) {
        let same =
            members.len() == self.members.len() && members.iter().all(|m| self.members.contains(m));
        if !same || self.items.is_empty() {
            *self = Group {
                members: members.to_vec(),
                items: Self::found(members, song),
            };
            return;
        }
        let live = |&((channel_id, _), id): &(Member, i32)| {
            (song.channels.iter()).any(|c| c.id == channel_id && c.rack.get(id).is_some())
        };
        for item in &mut self.items {
            if let GroupItem::Added { ids, .. } = item {
                ids.retain(live);
            }
        }
        self.items
            .retain(|i| !matches!(i, GroupItem::Added { ids, .. } if ids.is_empty()));
        if !self.items.contains(&GroupItem::Line) {
            self.items.insert(0, GroupItem::Line);
        }
    }

    /// The lines of a new group of `members` (0.0.30): what every member's rack has in the same place, read from the
    /// top and then from the bottom of their effects (instruments aside), each module an added line of its own, the
    /// line standing for what lies between. Each read stops at the first place where a member has none, or a module
    /// of another type, with other settings, or one the group view does not add ([`adds`]): so a group's adds come
    /// back once its channels are selected again.
    fn found(members: &[Member], song: &Song) -> Vec<GroupItem> {
        let mut chains: Vec<(Member, Vec<&ModuleInstance>)> = Vec::new();
        for &member in members {
            let (channel_id, pad) = member;
            let Some(ch) = song.channels.iter().find(|c| c.id == channel_id) else {
                continue;
            };
            let chain = (ch.rack.modules.iter())
                .filter(|m| m.pad == pad && !crate::ui::rack::is_instrument_type(m.type_id))
                .collect();
            chains.push((member, chain));
        }
        let same = |a: &ModuleInstance, b: &ModuleInstance| {
            a.type_id == b.type_id
                && a.params == b.params
                && a.common == b.common
                && a.file.custom_data == b.file.custom_data
        };
        // The modules at `at` (an index into each chain) when they all match, as an added line.
        let line_at = |at: &dyn Fn(usize) -> Option<usize>| -> Option<GroupItem> {
            let (_, first) = chains.first()?;
            let m = *first.get(at(first.len())?)?;
            let mut ids = Vec::new();
            for (member, chain) in &chains {
                let other = *chain.get(at(chain.len())?)?;
                if !adds(other.type_id) || !same(m, other) {
                    return None;
                }
                ids.push((*member, other.instance_id));
            }
            Some(GroupItem::Added {
                title: m.title().to_owned(),
                note: is_note(m),
                ids,
            })
        };
        let shortest = chains.iter().map(|(_, c)| c.len()).min().unwrap_or(0);
        let mut top = Vec::new();
        while top.len() < shortest {
            let k = top.len();
            match line_at(&|_| Some(k)) {
                Some(item) => top.push(item),
                None => break,
            }
        }
        let mut bottom = Vec::new();
        while top.len() + bottom.len() < shortest {
            let k = bottom.len();
            match line_at(&|len| len.checked_sub(k + 1)) {
                Some(item) => bottom.push(item),
                None => break,
            }
        }
        bottom.reverse();
        top.into_iter()
            .chain([GroupItem::Line])
            .chain(bottom)
            .collect()
    }

    /// The line's index in [`Self::items`].
    pub fn line(&self) -> usize {
        (self.items.iter())
            .position(|i| *i == GroupItem::Line)
            .unwrap_or(0)
    }

    /// The lines in the order they show: the items' own (0.0.29: a note effect's no longer on top by itself).
    pub fn shown(&self) -> Vec<usize> {
        (0..self.items.len()).collect()
    }

    /// How many existing modules the line stands for, over every member: its effects and note effects (0.0.28), not its
    /// instruments.
    pub fn existing(&self, song: &Song) -> usize {
        let added = self.added_ids();
        let mut n = 0;
        for &(channel_id, pad) in &self.members {
            let Some(ch) = song.channels.iter().find(|c| c.id == channel_id) else {
                continue;
            };
            n += (ch.rack.modules.iter())
                .filter(|m| m.pad == pad && !added.contains(&(channel_id, m.instance_id)))
                .filter(|m| !crate::ui::rack::is_instrument_type(m.type_id))
                .count();
        }
        n
    }

    /// Every added copy, as (channel id, instance id).
    fn added_ids(&self) -> Vec<(i32, i32)> {
        let mut out = Vec::new();
        for item in &self.items {
            if let GroupItem::Added { ids, .. } = item {
                out.extend(ids.iter().map(|&((c, _), id)| (c, id)));
            }
        }
        out
    }

    /// Puts a copy of each of `added` that [`adds`] into every member's rack at `place`, a line of its own each.
    /// Returns how many lines went in.
    pub fn add(&mut self, song: &mut Song, added: &[ModuleInstance], place: GroupPlace) -> usize {
        let mut lines = 0;
        let mut after = 0;
        for m in added.iter().filter(|m| adds(m.type_id)) {
            let mut ids = Vec::new();
            for &member in &self.members {
                let (channel_id, pad) = member;
                let Some(ch) = song.channels.iter_mut().find(|c| c.id == channel_id) else {
                    continue;
                };
                let gone = pad.is_some_and(|p| {
                    (ch.drum_kit.as_ref()).is_none_or(|k| k.slot_by_id(p).is_none())
                });
                if gone {
                    continue;
                }
                let rack = &ch.rack.modules;
                let end = (0..rack.len())
                    .filter(|&i| rack[i].pad == pad)
                    .next_back()
                    .map_or(rack.len(), |i| i + 1);
                let id = ch.rack.insert(end, m.type_id);
                if let Some(k) = ch.rack.index_of(id) {
                    let mut copy = m.clone();
                    (copy.instance_id, copy.pad) = (id, pad);
                    ch.rack.modules[k] = copy;
                    ids.push((member, id));
                }
            }
            if ids.is_empty() {
                continue;
            }
            let item = GroupItem::Added {
                title: m.title().to_owned(),
                note: is_note(m),
                ids,
            };
            let line = self.line();
            let at = match place {
                GroupPlace::End => self.items.len(),
                GroupPlace::Before => line,
                GroupPlace::After => line + 1 + after,
            };
            if place == GroupPlace::After {
                after += 1;
            }
            self.items.insert(at.min(self.items.len()), item);
            lines += 1;
        }
        self.apply(song);
        lines
    }

    /// Moves line `from` (an index in [`Self::items`]) to `to`, every member's chain with it.
    pub fn move_item(&mut self, song: &mut Song, from: usize, to: usize) -> bool {
        let n = self.items.len();
        if from >= n || to >= n || from == to {
            return false;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.apply(song);
        true
    }

    /// The index the line at `from` moves to one step up (`up`) or down among the lines, if it can (0.0.29: any line,
    /// a note effect's too).
    pub fn step(&self, from: usize, up: bool) -> Option<usize> {
        let next = match up {
            true => from.checked_sub(1)?,
            false => from + 1,
        };
        (from < self.items.len() && next < self.items.len()).then_some(next)
    }

    /// Takes an added line's copies out of every member's rack.
    pub fn delete(&mut self, song: &mut Song, index: usize) -> bool {
        let Some(GroupItem::Added { ids, .. }) = self.items.get(index) else {
            return false;
        };
        for &((channel_id, _), id) in ids {
            if let Some(ch) = song.channels.iter_mut().find(|c| c.id == channel_id) {
                // A Patcher goes with what is inside it (`Rack::remove_chain`); other modules are removed alone.
                ch.rack.remove_chain(id);
            }
        }
        self.items.remove(index);
        true
    }

    /// Every member's chain in the lines' order: for each line its existing modules (in their order) for the line and
    /// its copy for an added one (0.0.29: a note effect's where its line is, as the rack lets one go anywhere; the
    /// engine runs the note effects apart, in their order), its instruments then moved up before the first effect if
    /// one came above them. Only the order moves; the sends are untouched.
    pub fn apply(&self, song: &mut Song) {
        let added = self.added_ids();
        for &(channel_id, pad) in &self.members {
            let Some(ch) = song.channels.iter_mut().find(|c| c.id == channel_id) else {
                continue;
            };
            let rack = &ch.rack.modules;
            let slots: Vec<usize> = (0..rack.len()).filter(|&i| rack[i].pad == pad).collect();
            let chain: Vec<ModuleInstance> = slots.iter().map(|&i| rack[i].clone()).collect();
            let mine = |item: &GroupItem| -> Option<i32> {
                let GroupItem::Added { ids, .. } = item else {
                    return None;
                };
                (ids.iter())
                    .find(|((c, p), _)| *c == channel_id && *p == pad)
                    .map(|&(_, id)| id)
            };
            let existing: Vec<&ModuleInstance> = (chain.iter())
                .filter(|m| !added.contains(&(channel_id, m.instance_id)))
                .collect();
            let by_id = |id: i32| chain.iter().find(|m| m.instance_id == id);
            let mut order: Vec<&ModuleInstance> = Vec::new();
            for item in &self.items {
                match item {
                    GroupItem::Line => order.extend(existing.iter().copied()),
                    GroupItem::Added { .. } => order.extend(mine(item).and_then(by_id)),
                }
            }
            // No effect above an instrument: the instruments go up to before the first effect.
            let instrument = |m: &ModuleInstance| crate::ui::rack::is_instrument_type(m.type_id);
            let effect = order.iter().position(|m| !is_note(m) && !instrument(m));
            if let (Some(e), Some(i)) = (effect, order.iter().position(|m| instrument(m)))
                && e < i
            {
                let instruments: Vec<&ModuleInstance> =
                    order.iter().copied().filter(|m| instrument(m)).collect();
                order.retain(|m| !instrument(m));
                order.splice(e..e, instruments);
            }
            // Anything the lines miss (none should) keeps its place at the end.
            for m in &chain {
                if !order.iter().any(|o| o.instance_id == m.instance_id) {
                    order.push(m);
                }
            }
            let order: Vec<ModuleInstance> = order.into_iter().cloned().collect();
            for (&slot, m) in slots.iter().zip(order) {
                ch.rack.modules[slot] = m;
            }
        }
    }
}

/// The multi-select's pill at the right end of `area` (a ruler), in front of everything: how many are selected, and
/// its ✕. Whether the ✕ was tapped.
/// `ink`: the current channel's colour, the rack tab's icon's.
pub fn pill(ui: &egui::Ui, id: Id, area: Rect, count: usize, ink: Color32, cx: &UiCtx) -> bool {
    let (m, c) = (cx.m, &cx.theme.colors);
    let h = area.height().min(m.u(1.25));
    let w = m.u(6.0).min(area.width());
    let rect = Rect::from_min_size(
        pos2(area.right() - w - m.u(0.25), area.center().y - h / 2.0),
        vec2(w, h),
    );
    let mut closed = false;
    egui::Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .show(ui.ctx(), |ui| {
            ui.set_min_size(rect.size());
            // As the rack tab (0.0.27): its `moduleFill`, its rim (`background` mixed 30 % toward `text`) and, for the
            // text and the ✕, its icon's colour, the current channel's.
            let fill = c.module_fill.to_color32();
            let (bg, text) = (c.background, c.text);
            let mix = |a: f32, b: f32| 0.7 * a + 0.3 * b;
            let rim =
                crate::theme::Rgba::rgb(mix(bg.r, text.r), mix(bg.g, text.g), mix(bg.b, text.b));
            let t = m.t();
            ui.painter()
                .rect_filled(rect.expand(t), h / 2.0 + t, rim.to_color32());
            ui.painter().rect_filled(rect, h / 2.0, fill);
            let text = format!("{count} selected");
            let font = m.font_id(FontSize::Pt8);
            let at = pos2(rect.left() + m.u(0.5), rect.center().y);
            ui.painter().text(at, Align2::LEFT_CENTER, text, font, ink);
            let x = Rect::from_min_size(pos2(rect.right() - h, rect.top()), vec2(h, h));
            let close = ui.interact(x, id.with("close"), egui::Sense::click());
            if close.hovered() {
                ui.painter()
                    .circle_filled(x.center(), 0.45 * h, ink.gamma_multiply(0.2));
            }
            crate::icons::draw_icon(ui.painter(), x, crate::icons::IconId::Close, ink, 0.6, m);
            closed = close.clicked();
        });
    closed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::ChannelKind;

    #[test]
    fn the_selected_rows_gather_at_the_dragged_ones_drop() {
        // Rows 1 and 3 selected, 1 dragged below 4.
        assert_eq!(
            gather(&[0, 2, 3, 4, 1, 5], &[3, 1], 1, &[0, 1, 2, 3, 4, 5]),
            [0, 2, 4, 1, 3, 5]
        );
        // Dragged to the top: the others follow it there.
        assert_eq!(
            gather(&[3, 0, 1, 2, 4], &[1, 3], 3, &[0, 1, 2, 3, 4]),
            [1, 3, 0, 2, 4]
        );
        let moves = gather_moves(6, &[1, 3], 1, 4);
        let mut rows: Vec<usize> = (0..6).collect();
        for (from, to) in moves {
            let r = rows.remove(from);
            rows.insert(to, r);
        }
        assert_eq!(rows, [0, 2, 4, 1, 3, 5]);
        assert_eq!(gather_moves(3, &[0], 0, 0), []);
        let mut set = vec![1, 2];
        toggle(&mut set, 1);
        toggle(&mut set, 5);
        assert_eq!(set, [2, 5]);
    }

    #[test]
    fn the_group_view_adds_to_every_member_and_moves_its_line() {
        use crate::params::modules;
        let effects: Vec<u16> = (modules())
            .filter(|m| m.role == Role::Effect)
            .map(|m| m.id)
            .take(3)
            .collect();
        let (old, fx, fx2) = (effects[0], effects[1], effects[2]);
        let note = modules().find(|m| m.role == Role::NoteEffect).unwrap().id;
        let mut song = Song::default();
        song.add_channel(ChannelKind::AudioClip);
        song.add_channel(ChannelKind::AudioClip);
        let (a, b) = (song.channels[1].id, song.channels[2].id);
        for c in 1..=2 {
            song.channels[c].rack.modules.clear();
        }
        song.channels[1].rack.add(old);
        let sends = song.channels[2].file.sends.clone();
        let members = [(a, None), (b, None)];
        let mut group = Group::default();
        group.sync(&members, &song);
        assert_eq!(group.items, [GroupItem::Line]);
        assert_eq!(group.existing(&song), 1);
        let types = |song: &Song, c: usize| {
            (song.channels[c].rack.modules.iter())
                .map(|m| m.type_id)
                .collect::<Vec<_>>()
        };
        group.add(&mut song, &[ModuleInstance::new(fx, 9)], GroupPlace::End);
        assert_eq!(types(&song, 1), [old, fx], "after the line");
        assert_eq!(types(&song, 2), [fx]);
        group.add(&mut song, &[ModuleInstance::new(note, 9)], GroupPlace::End);
        assert_eq!(
            types(&song, 1),
            [old, fx, note],
            "a note effect where it is put"
        );
        group.add(
            &mut song,
            &[ModuleInstance::new(fx2, 9)],
            GroupPlace::Before,
        );
        assert_eq!(types(&song, 1), [fx2, old, fx, note]);
        assert_eq!(types(&song, 2), [fx2, fx, note]);
        // The line past the effect under it: on every channel.
        let line = group.line();
        let down = group.step(line, false).unwrap();
        assert!(group.move_item(&mut song, line, down));
        assert_eq!(types(&song, 1), [fx2, fx, old, note]);
        // The note effect up past the line, as any line.
        let last = group.items.len() - 1;
        assert_eq!(group.step(last, false), None, "the last");
        assert!(group.move_item(&mut song, last, group.step(last, true).unwrap()));
        assert_eq!(types(&song, 1), [fx2, fx, note, old]);
        assert_eq!(song.channels[2].file.sends, sends, "sends untouched");
        // Deleted elsewhere: its line goes.
        let fx_ids: Vec<i32> = (1..=2)
            .filter_map(|c| {
                (song.channels[c].rack.modules.iter())
                    .find(|m| m.type_id == fx)
                    .map(|m| m.instance_id)
            })
            .collect();
        song.channels[1].rack.remove(fx_ids[0]);
        song.channels[2].rack.remove(fx_ids[1]);
        group.sync(&members, &song);
        assert_eq!(group.items.len(), 3);
        // Other members: a new group, of what their racks share from the top (0.0.30): one rack, all of it.
        group.sync(&members[..1], &song);
        assert_eq!(group.line(), 3);
        // Selected again: the adds come back. Channel 1 is fx2 note old, channel 2 fx2 note.
        group.sync(&members, &song);
        assert_eq!(group.line(), 2);
        assert!(matches!(&group.items[0], GroupItem::Added { ids, .. } if ids.len() == 2));
        // Other settings stop the read from the top; the one from the bottom goes on.
        let old_id = (song.channels[1].rack.modules.iter())
            .find(|m| m.type_id == old)
            .map(|m| m.instance_id)
            .unwrap();
        song.channels[1].rack.remove(old_id);
        let first = &mut song.channels[2].rack.modules[0];
        assert_eq!(first.type_id, fx2);
        first.params[0] = if first.params[0] > 0.5 { 0.0 } else { 1.0 };
        group.sync(&members[..1], &song);
        group.sync(&members, &song);
        assert_eq!(group.line(), 0);
        assert_eq!(group.items.len(), 2, "{:?}", group.items);
    }
}
