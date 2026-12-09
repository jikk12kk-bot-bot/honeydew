//! Multi-select (0.0.25): channels (the playlist's track headers) or a drum channel's pads (the drum editor's row
//! headers) selected together. The track or row menu's `Select`, or a two-finger tap on the headers (the range between
//! the fingers), starts it; a header tap then adds or takes out its row; a held header's drag moves the selected rows
//! together, one undo step, pads keeping their hits; the rack's `Top` / `Bottom` add the picked effect to every
//! selected rack (its sends untouched), one undo step. A tap on empty space, Back, Escape or the ✕ ends it. There is no
//! action bar: only moving and adding.

use eframe::egui::{self, Align2, Id, Order, Rect, pos2, vec2};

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

/// Puts a copy of each module of `added` (in order) that [`adds`] into every member's rack, each with a fresh instance
/// id: a note effect after the chain's note effects, an effect at the top of its effects (`top`) or at the end. A pad's
/// own rack is the channel's modules of that pad. The sends are untouched. Returns how many copies went in.
pub fn add_to(song: &mut Song, added: &[ModuleInstance], members: &[Member], top: bool) -> usize {
    let note =
        |m: &ModuleInstance| module_spec(m.type_id).is_some_and(|s| s.role == Role::NoteEffect);
    let effect =
        |m: &ModuleInstance| module_spec(m.type_id).is_some_and(|s| s.role == Role::Effect);
    let mut count = 0;
    for &(channel_id, pad) in members {
        let Some(ch) = song.channels.iter_mut().find(|c| c.id == channel_id) else {
            continue;
        };
        if pad.is_some_and(|p| {
            ch.drum_kit
                .as_ref()
                .is_none_or(|k| k.slot_by_id(p).is_none())
        }) {
            continue;
        }
        // Where the next copy of each kind goes, in the whole rack.
        let mut tops = 0;
        for m in added.iter().filter(|m| adds(m.type_id)) {
            let rack = &ch.rack.modules;
            let chain: Vec<usize> = (0..rack.len()).filter(|&i| rack[i].pad == pad).collect();
            let end = chain.last().map_or(rack.len(), |&i| i + 1);
            let index = if note(m) {
                let notes = chain.iter().take_while(|&&i| note(&rack[i])).count();
                chain.get(notes).copied().unwrap_or(end)
            } else if top {
                // After the copies already on top, so that they keep their order.
                let first = chain.iter().position(|&i| effect(&rack[i]));
                let at = first
                    .and_then(|k| chain.get(k + tops).copied())
                    .unwrap_or(end);
                tops += 1;
                at
            } else {
                end
            };
            let id = ch.rack.insert(index, m.type_id);
            if let Some(k) = ch.rack.index_of(id) {
                let mut copy = m.clone();
                (copy.instance_id, copy.pad) = (id, pad);
                ch.rack.modules[k] = copy;
                count += 1;
            }
        }
    }
    count
}

/// The multi-select's pill at the right end of `area` (a ruler), in front of everything: how many are selected, and
/// its ✕. Whether the ✕ was tapped.
pub fn pill(ui: &egui::Ui, id: Id, area: Rect, count: usize, cx: &UiCtx) -> bool {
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
            let accent = c.accent.to_color32();
            ui.painter().rect_filled(rect, h / 2.0, accent);
            let text = format!("{count} selected");
            let font = m.font_id(FontSize::Pt8);
            let at = pos2(rect.left() + m.u(0.5), rect.center().y);
            let ink = c.text_on_accent.to_color32();
            ui.painter().text(at, Align2::LEFT_CENTER, text, font, ink);
            let x = Rect::from_min_size(pos2(rect.right() - h, rect.top()), vec2(h, h));
            let close =
                crate::ui::buttons::close_x(ui, cx, id.with("close"), x, (accent, 0.45), 0.6);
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
    fn an_add_goes_to_every_member_rack_effects_only() {
        use crate::params::{instruments, modules};
        let effects: Vec<u16> = (modules())
            .filter(|m| m.role == Role::Effect)
            .map(|m| m.id)
            .take(2)
            .collect();
        let (fx, other) = (effects[0], effects[1]);
        let note = modules().find(|m| m.role == Role::NoteEffect).unwrap().id;
        let synth = instruments().next().unwrap().id;
        let mut song = Song::default();
        song.add_channel(ChannelKind::AudioClip);
        song.add_channel(ChannelKind::AudioClip);
        let (a, b) = (song.channels[1].id, song.channels[2].id);
        for c in 1..=2 {
            song.channels[c].rack.modules.clear();
        }
        song.channels[1].rack.add(other);
        let sends = song.channels[2].file.sends.clone();
        let added = [
            ModuleInstance::new(fx, 99),
            ModuleInstance::new(note, 98),
            ModuleInstance::new(synth, 97),
        ];
        assert!(adds(fx) && adds(note) && !adds(synth));
        let copies = add_to(&mut song, &added, &[(a, None), (b, None)], true);
        assert_eq!(copies, 4, "no instrument");
        let types = |song: &Song, c: usize| {
            (song.channels[c].rack.modules.iter())
                .map(|m| m.type_id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            types(&song, 1),
            [note, fx, other],
            "the note effect first, the effect on top"
        );
        assert_eq!(types(&song, 2), [note, fx]);
        assert_eq!(song.channels[2].file.sends, sends);
        let mut ids: Vec<i32> = (song.channels[1].rack.modules.iter())
            .map(|m| m.instance_id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 3, "fresh ids");
        add_to(&mut song, &added[..1], &[(a, None)], false);
        assert_eq!(types(&song, 1), [note, fx, other, fx], "at the bottom");
    }
}
