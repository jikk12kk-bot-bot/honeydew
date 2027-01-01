//! The Modules browser, adding to a channel's rack.

use eframe::egui::{self, Id, Pos2, vec2};

use super::{AppCtx, Nav, Overlay, preset_picker};
use crate::plugins;
use crate::song::ModuleInstance;
use crate::ui::modules_browser::{
    BrowserAction, DropdownRow, InsertAt, Marks, ModulesBrowser, Takes, add_module, add_plugin,
    dropdown, dropdown_entries, dropdown_list, dropdown_pick,
};
use crate::ui::popup;
use crate::ui::rack::{Held, Outcome, PresetTarget, hold_removal, key_layout, paste, takes};

/// The flash of a `Paste` with nothing on the clipboard that the channel takes.
pub const CANNOT_PASTE: &str = "Cannot paste module";

/// The open browser. It starts afresh on each opening, however it was last closed: the slide-in, an empty search; but
/// its list opens scrolled where the last browse left it, on any channel ([`State::scroll`]).
#[derive(Default)]
pub struct State {
    browser: ModulesBrowser,
    /// The egui pass it was last drawn in: a gap means it was closed in between.
    pass: u64,
    /// A `Replace` of a module automation lanes target, held back ([`hold_removal`]): the app asks `Delete automation?`
    /// first.
    pub(crate) ask_remove: Option<Held>,
    /// How far the list was scrolled when last drawn without a search, in points: the next opening (from any channel's
    /// rack, or back from `Rack Preset` / `Instrument`) starts there.
    scroll: f32,
    /// This opening's scroll as first drawn (the stored one, kept within this channel's list), and whether it moved
    /// since: only a move is stored, so a shorter list (a drum channel's) does not pull a longer one's place up.
    first: Option<(f32, bool)>,
    /// The module dropdown's centre (Settings `Pick modules from a dropdown`): where the tap that opened it was.
    dropdown_at: Option<Pos2>,
    /// The module dropdown's open category, by name: kept when it closes, so the next opening shows it open again
    /// (where the channel has it).
    dropdown_open: Option<String>,
    /// A multi-select's group view adds (0.0.30): what every selected rack takes
    /// ([`crate::ui::multi_select::takes`]), listed instead of the channel's. The views set it each frame.
    pub(crate) group: Option<Takes>,
}

/// Draws the browser, modal, over the left of the screen. A pick adds the module to `channel`'s rack at `at` (an
/// instrument only where the channel takes one: the instruments are not listed elsewhere) with no undo step, and the
/// browser stays open: each later pick of the session (an opening starts one) replaces the module the last one added,
/// in its slot, so the whole browse adds one module, its lists in its place included (issue #123: through `picker`'s
/// `added`, which their Back keeps). `Paste` (always enabled) copies the `clipboard` modules that fit the channel
/// ([`paste`]), a final song edit, and closes it; a `Paste` of nothing that fits flashes [`CANNOT_PASTE`]
/// instead. A `Replace` of a module automation lanes target is held back for the app's question
/// ([`State::ask_remove`]), and closes it. `Rack Preset` and `Instrument` give way to their lists in the same panel
/// (`PresetTarget::ModulesRack`, `PresetTarget::ModulesInstrument`), whose Back at their root brings the browser back
/// in place, through `picker` ([`preset_picker::State::back_to_modules`]). The X, a click outside, Escape or the
/// channel being gone close it. It opens in the ordering the stored `ModuleBrowserOrdering` names, else Category, and
/// stores what its `Sort` menu picks there at once; PINNED and RECENT come from the settings, which take their changes
/// at once too. A DW Sampler picked loads Close Grand, through `picker`
/// ([`preset_picker::load_close_grand`]).
pub fn show(
    state: &mut State,
    picker: &mut preset_picker::State,
    ui: &mut egui::Ui,
    app: &mut AppCtx,
    channel: usize,
    at: InsertAt,
    clipboard: &[ModuleInstance],
) -> Option<Nav> {
    let pass = ui.ctx().cumulative_pass_nr();
    if app.settings.module_dropdown {
        return show_dropdown(state, picker, ui, app, (channel, at), clipboard);
    }
    if state.pass + 1 != pass {
        // Its ordering is the stored one, applied at each opening. Back from a list in its place: no slide-in.
        let back = std::mem::take(&mut picker.back_to_modules);
        state.browser = match back {
            true => ModulesBrowser::in_place(),
            false => ModulesBrowser::default(),
        };
        state.browser.sort = app.settings.module_ordering();
        state.browser.marks = Marks {
            pinned: app.settings.pinned_modules.clone(),
            recent: app.settings.recent_modules.clone(),
        };
        state.browser.set_scroll(state.scroll);
        state.first = None;
        // An opening starts a browse; Back from a list goes on with it.
        if !back {
            picker.added = None;
        }
    }
    state.pass = pass;
    let action = match app.song.channels.get(channel) {
        Some(ch) => {
            let browse_takes = if matches!(at, InsertAt::Into(_)) {
                Takes::Instruments
            } else {
                takes(ch)
            };
            let action =
                (state.browser).show(ui.ctx(), &app.cx, state.group.unwrap_or(browse_takes));
            // Where it is scrolled, for the next opening: kept as it draws, so any close keeps it.
            if let Some(scroll) = state.browser.scroll() {
                let (first, moved) = state.first.get_or_insert((scroll, false));
                *moved |= scroll != *first;
                if *moved {
                    state.scroll = scroll;
                }
            }
            // A pick from `Sort`'s menu is saved as `ModuleBrowserOrdering`, the active one too; an opening saves
            // nothing.
            if let Some(sort) = state.browser.sort_picked.take() {
                app.settings.module_browser_ordering = sort.id();
            }
            // PINNED and RECENT are saved as they change.
            if std::mem::take(&mut state.browser.marks_changed) {
                let marks = &state.browser.marks;
                app.settings.pinned_modules.clone_from(&marks.pinned);
                app.settings.recent_modules.clone_from(&marks.recent);
            }
            action?
        }
        None => BrowserAction::Close,
    };
    apply(state, picker, app, (channel, at), clipboard, action)
}

/// The module dropdown in the browser's place (Settings `Pick modules from a dropdown`): one column of the actions and
/// the categories ([`dropdown_list`]), centred where the tap that opened it was and kept on the screen. A category's
/// tap opens its modules in a dropdown beside the list, never over it, from its top, a column to each
/// [`crate::ui::modules_browser::DROPDOWN_ROWS`] ([`key_layout`], as the Sidechain menu's pads), and keeps the list
/// open; another category's tap opens that one instead. The category stays open for the next opening. With it open, a
/// tap on the list acts there; a tap outside both, or Escape, closes both. An action's or module's tap does what the
/// browser's does ([`apply`]: `Rack Preset` and `Instrument` give way to their lists, whose Back brings the dropdown
/// back) and closes it, an instrument, effect or plugin going first in RECENT; the channel being gone closes it.
fn show_dropdown(
    state: &mut State,
    picker: &mut preset_picker::State,
    ui: &mut egui::Ui,
    app: &mut AppCtx,
    (channel, at): (usize, InsertAt),
    clipboard: &[ModuleInstance],
) -> Option<Nav> {
    let ctx = ui.ctx().clone();
    let pass = ctx.cumulative_pass_nr();
    if state.pass + 1 != pass {
        // Each opening adds one module: no earlier pick to replace.
        picker.back_to_modules = false;
        picker.added = None;
        state.dropdown_at = ctx.input(|i| i.pointer.interact_pos());
    }
    state.pass = pass;
    let Some(ch) = app.song.channels.get(channel) else {
        return Some(Nav::Close);
    };
    let mut marks = Marks {
        pinned: app.settings.pinned_modules.clone(),
        recent: app.settings.recent_modules.clone(),
    };
    let (actions, categories) = dropdown(state.group.unwrap_or(takes(ch)), &marks);
    let open =
        (state.dropdown_open.as_ref()).and_then(|o| categories.iter().position(|c| c.0 == *o));
    let items = dropdown_list(&actions, &categories, open);
    let bounds = ctx.content_rect();
    let center = state.dropdown_at.unwrap_or_else(|| bounds.center());
    let m = app.cx.m;
    let entries = open.map(|i| dropdown_entries(&categories[i].1));
    // The list moves aside, if it must, so that the category's dropdown fits beside it.
    let list = popup::popup_rect(&ctx, &items, center, bounds, m);
    let (shift, entries_min) = match &entries {
        Some(e) => key_layout(
            list,
            popup::popup_rect(&ctx, e, center, bounds, m).size(),
            bounds,
        ),
        None => (0.0, list.right_top()),
    };
    let (center, list) = (center + vec2(shift, 0.0), list.translate(vec2(shift, 0.0)));
    // The list first (it dims the screen under itself and takes Escape, which closes both), then the category's
    // dropdown over it.
    let id = Id::new("modules_dropdown");
    let r = popup::show(&ctx, id, center, bounds, &items, &app.cx);
    let (mut selected, mut close) = (r.selected, r.close);
    if let Some(e) = entries {
        let size = popup::popup_rect(&ctx, &e, bounds.center(), bounds, m).size();
        // Its own popup per category: another one opens afresh.
        let sub = id.with(("category", open));
        let r = popup::show(&ctx, sub, entries_min + size / 2.0, bounds, &e, &app.cx);
        // Over the list and the list's blocker, so a tap on the list's place is outside the dropdown.
        popup::raise(&ctx, sub);
        selected = selected.or(r.selected);
        close |= r.selected.is_some();
        // A tap outside the dropdown acts on the list where it lands there, else closes both.
        let tap = ctx.input(|i| i.pointer.interact_pos());
        match tap.filter(|&q| r.close && r.selected.is_none() && list.contains(q)) {
            Some(q) => {
                selected = popup::item_at(&ctx, &items, (center, bounds), q, m);
                close = matches!(selected, Some(DropdownRow::Entry(_)));
            }
            None => close |= r.close,
        }
    }
    let entry = match selected {
        Some(DropdownRow::Category(i)) => {
            state.dropdown_open = Some(categories[i].0.clone());
            ctx.request_repaint();
            None
        }
        Some(DropdownRow::Entry(entry)) => Some(entry),
        None => None,
    };
    let Some(entry) = entry else {
        return close.then_some(Nav::Close);
    };
    let action = dropdown_pick(&mut marks, entry);
    app.settings.recent_modules = marks.recent;
    // A pick the browser stays open after closes the dropdown.
    apply(state, picker, app, (channel, at), clipboard, action).or(Some(Nav::Close))
}

/// Does what the browser's or the dropdown's `action` asks for on `channel`'s rack at `at`. `None`: a pick, after
/// which the browser stays open.
fn apply(
    state: &mut State,
    picker: &mut preset_picker::State,
    app: &mut AppCtx,
    (channel, at): (usize, InsertAt),
    clipboard: &[ModuleInstance],
    action: BrowserAction,
) -> Option<Nav> {
    let before = app.song.channels.get(channel).cloned();
    let replaces_card = matches!(at, InsertAt::Replace(_));
    let is_pick = matches!(action, BrowserAction::Pick(_) | BrowserAction::Plugin(_));
    let edited = match (action, app.song.channels.get_mut(channel)) {
        (BrowserAction::Pick(type_id), Some(ch)) => {
            let target = at;
            let at = picker.added.map_or(at, InsertAt::Replace);
            let id = add_module(&mut ch.rack, type_id, at);
            // A Patcher's pick is wired into its graph: on the wire it was made from, else at the graph's end.
            match target {
                InsertAt::Between { chain, from, to } => {
                    crate::song::fx_chains::insert_between(
                        &mut ch.rack,
                        chain,
                        Some((from, to)),
                        id,
                        picker.added,
                    );
                }
                InsertAt::Into(chain) => {
                    crate::song::fx_chains::insert_between(
                        &mut ch.rack,
                        chain,
                        None,
                        id,
                        picker.added,
                    );
                }
                _ => {}
            }
            picker.added = Some(id);
            // Every new DW Sampler loads Close Grand.
            preset_picker::load_close_grand(picker, app.files, ch.id, id, type_id);
            true
        }
        (BrowserAction::Plugin(uid), Some(ch)) => {
            let at = picker.added.map_or(at, InsertAt::Replace);
            match add_plugin(&mut ch.rack, ch.id, uid, at) {
                Ok(id) => {
                    picker.added = Some(id);
                    // Its own editor opens at once if it has one; a failure shows on its card.
                    if let Some(plugins::State::Live(info)) = plugins::state(ch.id, id)
                        && info.has_editor
                    {
                        let _ = plugins::show_editor(ch.id, id, true);
                    }
                    true
                }
                Err(why) => {
                    app.files.flash(why);
                    false
                }
            }
        }
        (BrowserAction::Paste, Some(ch)) => {
            let pasted = paste(ch, clipboard, at) == Outcome::ChainChanged;
            if !pasted {
                app.files.flash(CANNOT_PASTE);
            }
            pasted
        }
        (BrowserAction::RackPreset, Some(_)) => {
            let target = PresetTarget::ModulesRack(at);
            return Some(Nav::Swap(Overlay::PresetPicker { channel, target }));
        }
        (BrowserAction::Instrument, Some(_)) => {
            let target = PresetTarget::ModulesInstrument(at);
            return Some(Nav::Swap(Overlay::PresetPicker { channel, target }));
        }
        _ => false,
    };
    if edited {
        let ch = &mut app.song.channels[channel];
        match before.and_then(|before| hold_removal(ch, before)) {
            Some(after) => {
                state.ask_remove = Some(Held {
                    channel,
                    after,
                    skipped: 0,
                });
                return Some(Nav::Close);
            }
            // A pick that replaces a card marks the song changed, with no undo step (as it always did).
            None if is_pick && replaces_card => {
                app.files.song_changed();
                app.pick_loaded();
                return None;
            }
            // Any other pick adds a module: an undo step, like the rack's Add module.
            None => app.song_edited(true),
        }
    }
    Some(Nav::Close)
}
