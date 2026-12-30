//! The rack side panel: [`RackPanel`] in `app.regions.rack`, 20 U at the content area's right, so the keyboard stays
//! playable; the view is laid out left of it. It slides in and out ([`State::slide`]). It draws in the background
//! layer, below the Modules browser's `Order::Middle` backdrop.

use eframe::egui::{self, Rect, UiBuilder, pos2, vec2};

/// The Patcher page's rect, kept in the frame data for the app's hit tests ([`patcher_page`]).
const PATCHER_PAGE: &str = "patcher page rect";

/// The Patcher page's rect as drawn last frame, if a Patcher page is open.
pub fn patcher_page(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|d| d.get_temp(egui::Id::new(PATCHER_PAGE)))
}

use super::{AppCtx, Nav, Overlay};
use crate::audio_engine::slicer::write_auto_clip;
use crate::flm::chunk::ContentPath;
use crate::flm::sf2d::Sf2d;
use crate::panels::inst::soundfont_player;
use crate::sf2::{Preset, Sf2Error};
use crate::song::ModuleInstance;
use crate::ui::ctrl_menu::Touch;
use crate::ui::rack::{Held, RackPanel, create_send, modulation_names, send_targets, slide};

/// The rack of the channel it was last drawn for; see [`RackPanel`] for what another channel's rack keeps.
#[derive(Default)]
pub struct State {
    panel: RackPanel,
    /// How far the rack has slid in: 0 closed … 1 open.
    open: f32,
    /// The channel the rack last showed: it slides out showing that one.
    last: Option<usize>,
    /// The egui frame the slide last stepped in.
    slid: Option<u64>,
    /// A bound control's touch, with the channel: the app takes it after the frame for its recent control.
    pub(crate) touch: Option<(usize, Touch)>,
    /// A card's `Delete` on a module (channel, instance id) that automation lanes target: the app asks first.
    pub(crate) ask_delete: Option<(usize, i32)>,
    /// The modules with a floating window, (channel id, instance id) (0.0.26): the host sets it each frame.
    pub floated: Vec<(i32, i32)>,
    /// `Clear Rack` removing a module automation lanes target, held back: the app asks `Delete automation?` first.
    pub(crate) ask_remove: Option<Held>,
    /// `Clear Rack` picked on a channel (its index): the app asks `Clear this rack?` first.
    pub(crate) ask_clear: Option<usize>,
    /// The `INPUT` menu opened: the app lists the input devices for it ([`Self::inputs`]).
    pub(crate) list_inputs: bool,
    /// An `INPUT` menu pick: the channel and its input, for the app to keep.
    pub(crate) route: Option<(usize, crate::recording::routing::Route)>,
    /// The recent control, by channel id, for a Modulator's `Modulate recent control`: the app sets it each frame.
    pub(crate) recent: Option<(i32, crate::song::AutomationTarget)>,
    /// The rack was re-pointed from a gone channel to the one now at its index, whose widgets take the same ids: a
    /// drag of the old rack's control ends before it moves the new one's ([`show`]).
    pub(crate) stop_drag: bool,
    /// Issue #68: the Lemon card (channel, instance id) whose editor shows full screen ([`super::lemon_editor`]): the
    /// overlays set it each frame.
    pub(crate) full: Option<(usize, i32)>,
    /// Issue #98: a card's ◀ or ▶, as (channel id, instance id, −1 or 1), for the overlays to load next frame
    /// ([`super::preset_picker::step_preset`]).
    pub(crate) step: Option<(i32, i32, i32)>,
    /// The drum pad whose own rack the rack and its browser and pickers show, as (channel, the pad's slot id): the
    /// drum editor's current row while it shows that channel. The app sets it each frame; else the channel's rack.
    pub(crate) pad: Option<(usize, u32)>,
    /// A card's `Float` (0.0.25): its channel's id and its instance id, for the floating windows to open.
    pub(crate) float: Option<(i32, i32)>,
    /// The channels or pads selected together (0.0.25): the app sets it each frame from the playlist or the drum
    /// editor ([`crate::ui::multi_select`]).
    pub(crate) multi: Vec<crate::ui::multi_select::Member>,
    /// The group view's add opened the Modules browser: its pick goes to every member, there (0.0.26).
    pub(crate) multi_add: Option<crate::ui::multi_select::GroupPlace>,
    /// The group view's lines (0.0.26), for [`Self::multi`].
    pub(crate) group: crate::ui::multi_select::Group,
    /// The Modules browser of [`Self::multi_add`] has shown: its close ends the add.
    pub(crate) multi_seen: bool,
}

/// Where [`show_in`] draws a rack: the rack's own place, or one module alone in a floating window (0.0.25).
pub struct Place {
    pub rect: egui::Rect,
    /// The widget id scope.
    pub id: egui::Id,
    /// The module drawn alone, by instance id; `None`: the whole rack.
    pub solo: Option<i32>,
    /// The metrics to draw at (a floating window's zoom); `None`: the app's.
    pub m: Option<crate::metrics::Metrics>,
}

impl State {
    /// The rack of channel `channel` that shows: a drum pad's own ([`Self::pad`]), else `None`, the channel's.
    pub(crate) fn pad_of(&self, channel: usize) -> Option<u32> {
        self.pad.filter(|&(c, _)| c == channel).map(|(_, pad)| pad)
    }

    /// One frame of the slide: in while a rack is `shown`, else out, in an area `width_px` wide, a step per frame of
    /// `ctx` ([`anim::PANEL_KEEP`](crate::ui::anim::PANEL_KEEP)), however many passes the frame runs. Returns how far in the
    /// rack is now, 0 closed … 1 open.
    pub(crate) fn slide(&mut self, shown: bool, width_px: f32, ctx: &egui::Context) -> f32 {
        let frame = Some(ctx.cumulative_frame_nr());
        if self.slid != frame {
            self.slid = frame;
            let step = crate::ui::anim::step(ctx, crate::ui::anim::PANEL_KEEP);
            self.open = slide(self.open, if shown { 1.0 } else { 0.0 }, width_px, step);
        }
        self.open
    }

    /// After channels moved: see [`RackPanel::rekey`].
    pub(crate) fn rekey(&mut self, channel: &dyn Fn(usize) -> Option<usize>) {
        self.panel.rekey(channel);
        self.last = self.last.and_then(channel);
    }

    /// See [`RackPanel::end_learn`].
    pub(crate) fn end_learn(&mut self) -> Option<crate::ui::rack::SettingChange> {
        self.panel.end_learn()
    }

    /// A live key played on channel `channel`: see [`RackPanel::key_played`] (`Set Range`, `Set First Note`).
    pub(crate) fn key_played(&mut self, channel: usize, key: u8) {
        self.panel.key_played(channel, key);
    }

    /// Module `id`'s Lemon card state on the song's channel `channel` (0.0.27: a floating window's virtual mouse).
    pub(crate) fn lemon_card(
        &mut self,
        channel: usize,
        id: i32,
    ) -> &mut crate::ui::rack::lemon_card::LemonCard {
        self.panel.lemon_card_mut(channel, id)
    }

    /// Module `module`'s card height in U at the card column the panel last drew ([`RackPanel::card_units`]).
    pub(crate) fn card_units(&self, module: &ModuleInstance) -> f32 {
        self.panel.card_units(module)
    }

    /// A clone's rack: see [`RackPanel::copy_panels`].
    pub(crate) fn copy_panels(&mut self, from: usize, to: usize) {
        self.panel.copy_panels(from, to);
    }

    /// The module meters the panels got in the last frame: `None` without a running stream.
    #[cfg(test)]
    pub(crate) fn meters(&self) -> Option<&[honeydew_audio::device::ModuleMeter]> {
        self.panel.meters.as_deref()
    }

    /// The rack panel.
    #[cfg(test)]
    pub(crate) fn panel(&self) -> &RackPanel {
        &self.panel
    }

    /// What the rack read of the SoundFont `path` (an `SF2D` path) names; `None` before its first read.
    pub(crate) fn soundfont(&self, path: &ContentPath) -> Option<&Result<Vec<Preset>, Sf2Error>> {
        self.panel.soundfonts.get(path)
    }

    /// The SoundFont `path` (an `SF2D` path) was just read as `read` (the SoundFont picker's pick): its panels show
    /// that, not an older read.
    pub(crate) fn soundfont_read(
        &mut self,
        path: ContentPath,
        read: Result<Vec<Preset>, Sf2Error>,
    ) {
        self.panel.soundfonts.insert(path, read);
    }

    /// The input devices for the open `INPUT` menu, and the channel's input among them.
    pub(crate) fn inputs(
        &mut self,
        devices: Vec<crate::recording::input::InputDevice>,
        current: Option<crate::recording::input::InputChoice>,
    ) {
        self.panel.inputs = Some((devices, current));
    }
}

// The input row's imports, kept next to its code.
use crate::audio_engine::LiveInput;
use crate::ui::rack::METER_RINGS;

/// The 25 ms peaks of the open input's ports that channel `id` takes, newest first: its stored port, or the louder of
/// its pair (`Input 1` without a stored input, as the monitor takes it).
fn input_peaks(input: &LiveInput, id: i32) -> [f32; METER_RINGS] {
    let ports = input.ports.iter().find(|p| p.0 == id);
    let (first, second) = ports.map_or((0, None), |&(_, first, second)| (first, second));
    let peak = |k, port| input.ring.peak(k, port);
    std::array::from_fn(|k| second.map_or(0.0, |s| peak(k, s)).max(peak(k, first)))
}

/// Draws `channel`'s rack, which no undo step covers. Param edits (the panels' and the level popup's or settings
/// dialog's common params) are already in the song and go to the audio as `SetParam`, a channel param edit (the
/// song-changed flag), as is a card minimized or maximized and a module setting (its `CSTM`; the audio gets each
/// setting edit as `SetSetting`); a changed chain, a finished note-effect edit or a finished edit of a setting the
/// engine reads at build is a final song edit, which rebuilds the engine. `Add Module` and `Insert above/below` /
/// `Replace` open the Modules browser; a card's `Copy` puts its module on `clipboard`, the rack's `Copy Rack` all of
/// them, in place of what it held; `Save preset` and `Save Rack preset` open the preset dialog (after the frame,
/// through [`AppCtx::files`]); a card's preset button and `Load Rack preset` open the preset picker, a SoundFont
/// Player's `Patch` spinner the SoundFont picker (its `Prev` / `Next` are final song edits; the SoundFonts the players
/// name are read first), and `Custom` picked in a 3x Osc Shape menu or a Slicer's `LOAD SAMPLE` or waveform the
/// module's sample picker (the Slicers' loops are handed to their waveforms first); the close X, the collapse tab, the
/// left margin, or the channel being gone, closes the rack. A Slicer's AUTO writes into `held` (the channel's piano
/// roll clip) first ([`write_auto_clip`]). A bound control's touch and a `Delete` the app must ask about first go to
/// [`State::touch`] and [`State::ask_delete`], a held `Clear Rack` to [`State::ask_remove`].
pub fn show(
    state: &mut State,
    ui: &mut egui::Ui,
    app: &mut AppCtx,
    channel: usize,
    clipboard: &mut Vec<ModuleInstance>,
    held: Option<(usize, u32)>,
) -> Option<Nav> {
    let place = Place {
        rect: app.regions.rack,
        // A fixed id scope per channel: the rack's widget ids do not depend on what the frame drew before it, and the
        // temp data egui keys by them (drags, menu positions) is not shared with another channel's same instance id.
        // (`show_in` scopes the whole rack by the tuple itself.)
        id: egui::Id::new(("rack", channel)),
        solo: None,
        m: None,
    };
    show_in(state, ui, app, channel, clipboard, held, place)
}

/// Draws an FX Chain's Patcher in `shown`, the bottom editor's slot (its rack stays the underlying overlay).
pub fn show_patcher(
    state: &mut State,
    ui: &mut egui::Ui,
    app: &mut AppCtx,
    channel: usize,
    chain: i32,
    clipboard: &mut Vec<ModuleInstance>,
    shown: Rect,
) -> Option<Nav> {
    if !app.song.channels.get(channel).is_some_and(|c| {
        c.rack
            .get(chain)
            .is_some_and(|m| m.type_id == honeydew_audio::fx_chain::FX_CHAIN)
    }) {
        return Some(Nav::Close);
    }
    // A different FX Chain's Patcher starts with no card full size.
    if state.panel.patcher_page != Some(chain) {
        state.panel.patcher_full = None;
    }
    state.panel.patcher_page = Some(chain);
    // The editor slot under the playlist, the editors' own: the right column stays free, where the logo and the rack
    // tab sit, so they take their own taps.
    // Full width under the rack: the rack slides over the right part, the canvas is not squeezed.
    let mut page = shown;
    page.max.x = page.max.x.max(app.regions.screen.right() - app.cx.m.u(2.2));
    page.max.x = page.max.x.min(app.regions.screen.right() - app.cx.m.u(2.2));
    // The page keeps the keyboard's default height: pulling the keyboard up or down does not change its border. The
    // keyboard covers the page's bottom when it is pulled up.
    let default = crate::ui::main_screen::Regions::new(app.regions.screen, &app.cx.m).editor;
    (page.min.y, page.max.y) = (default.min.y, default.max.y);
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(PATCHER_PAGE), page));
    state.panel.patcher_drawing = true;
    let nav = show_in(
        state,
        ui,
        app,
        channel,
        clipboard,
        None,
        Place {
            rect: page,
            id: egui::Id::new(("patcher", channel, chain)),
            solo: None,
            m: None,
        },
    );
    state.panel.patcher_drawing = false;
    nav
}

/// Draws FX Chain `chain`'s Patcher in `shown`, the body of its floating window (0.0.31): the nodes and wires, with the
/// window's own rack state. A Patcher window is a module window like a plugin's: it opens with its channel and closes
/// with it, and its maximize fills the room above the keyboard.
pub fn show_patcher_window(
    state: &mut State,
    ui: &mut egui::Ui,
    app: &mut AppCtx,
    channel: usize,
    chain: i32,
    clipboard: &mut Vec<ModuleInstance>,
    shown: Rect,
) -> Option<Nav> {
    if !app.song.channels.get(channel).is_some_and(|c| {
        c.rack
            .get(chain)
            .is_some_and(|m| m.type_id == honeydew_audio::fx_chain::FX_CHAIN)
    }) {
        return Some(Nav::Close);
    }
    if state.panel.patcher_page != Some(chain) {
        state.panel.patcher_full = None;
    }
    state.panel.patcher_page = Some(chain);
    // A card released over the Patcher is not moved in the rack (`rack.rs`, `patcher_page`).
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(PATCHER_PAGE), shown));
    state.panel.patcher_drawing = true;
    let nav = show_in(
        state,
        ui,
        app,
        channel,
        clipboard,
        None,
        Place {
            rect: shown,
            id: ui.id().with(("patcher window", chain)),
            solo: None,
            m: None,
        },
    );
    state.panel.patcher_drawing = false;
    nav
}

/// Draws FX Chain `chain`'s Patcher full screen in `shown` (its card's full screen button, as a Lemon card's editor): the
/// canvas, and a close X at the top right that returns to the rack.
pub fn show_patcher_full(
    state: &mut State,
    ui: &mut egui::Ui,
    app: &mut AppCtx,
    channel: usize,
    chain: i32,
    clipboard: &mut Vec<ModuleInstance>,
    shown: Rect,
) -> Option<Nav> {
    if let Some(nav) = show_patcher_window(state, ui, app, channel, chain, clipboard, shown) {
        return Some(nav);
    }
    let m = app.cx.m;
    let x = Rect::from_min_size(
        pos2(shown.right() - m.u(1.5), shown.top()),
        vec2(m.u(1.5), m.u(1.5)),
    );
    let cx = crate::ui::UiCtx {
        theme: app.cx.theme,
        m: app.cx.m,
    };
    let text = cx.theme.colors.text.to_color32();
    let close = crate::ui::buttons::close_x(
        ui,
        &cx,
        ui.id().with("patcher full close"),
        x,
        (text, 0.4),
        0.6,
    );
    close.clicked().then_some(Nav::Close)
}

/// [`show`] at `place`: the whole rack, or one module alone (a floating window's, which shows no drum pad's rack).
pub fn show_in(
    state: &mut State,
    ui: &mut egui::Ui,
    app: &mut AppCtx,
    channel: usize,
    clipboard: &mut Vec<ModuleInstance>,
    held: Option<(usize, u32)>,
    place: Place,
) -> Option<Nav> {
    state.panel.targets = send_targets(app.song, channel);
    (state.panel.recent, state.panel.modulations) =
        (state.recent, modulation_names(app.song, channel));
    let Some(ch) = app.song.channels.get_mut(channel) else {
        return Some(Nav::Close);
    };
    if place.solo.is_none() {
        state.last = Some(channel);
    }
    if std::mem::take(&mut state.stop_drag) {
        ui.ctx().stop_dragging();
    }
    let rect = place.rect;
    // `UiBuilder::id` hashes what it gets: the rack's own scope is the tuple, as its ids always were.
    let builder = match place.solo {
        Some(_) => UiBuilder::new().id(place.id),
        None => UiBuilder::new().id(("rack", channel)),
    };
    let mut ui = ui.new_child(builder.max_rect(rect));
    state.panel.covered = app.covered;
    state.panel.multi = match place.solo {
        Some(_) => 0,
        None => state.multi.len(),
    };
    state.panel.middle_c_is_c4 = app.middle_c_is_c4;
    let tab_place = app.settings.rack_tab_place;
    state.panel.tab_y = crate::ui::main_screen::rack_tab_pill(&app.regions, tab_place, app.cx.m)
        .center()
        .y;
    state.panel.lemon_full = state.full;
    state.panel.floated.clone_from(&state.floated);
    // The input row's (an Audio Record channel's): the arm button with multitrack on, the meter while the input is open.
    state.panel.multitrack = app.settings.multitrack_recording;
    let records = ch.kind == crate::song::ChannelKind::AudioRecord;
    let input = app.audio.input.as_ref().filter(|_| records);
    state.panel.input_peaks = input.map(|input| input_peaks(input, ch.id));
    // A failed stream's meters are stale: as without a stream, the panels get none.
    match (
        app.snapshot.filter(|s| !s.stream_failed),
        &mut state.panel.meters,
    ) {
        (Some(s), Some(meters)) => meters.clone_from(&s.module_meters),
        (live, meters) => *meters = live.map(|s| s.module_meters.clone()),
    }
    // The SoundFonts the channel's players name, each read the first time.
    // ponytail: never read again, so a file changed on disk shows once the app restarts or the picker picks it.
    let players = ch.rack.modules.iter();
    let players = players.filter(|m| m.type_id == soundfont_player::TYPE_ID);
    for sf2d in players.filter_map(|m| m.file.custom_data.as_deref().and_then(Sf2d::read)) {
        let files = &*app.files;
        let entry = state.panel.soundfonts.entry(sf2d.path);
        entry.or_insert_with_key(|path| files.soundfont(path));
    }
    for module in &ch.rack.modules {
        crate::panels::post_loop(ui.ctx(), module, &app.audio.samples);
    }
    let rate = app.audio.sample_rate().map_or(0.0, |r| r as f32);
    crate::panels::set_text_env(ui.ctx(), app.song.tempo_bpm, rate);
    // A drum pad's own rack, or the channel's: the rack holds it alone while the panel draws it.
    let pad = state.pad_of(channel).filter(|_| place.solo.is_none());
    let pad = pad.filter(|&p| {
        ch.drum_kit
            .as_ref()
            .is_some_and(|k| k.slot_by_id(p).is_some())
    });
    state.panel.pad = pad.map(|p| ch.pad_name(p).map_or("Pad".to_owned(), |n| n.into_owned()));
    state.panel.pad_slot = pad;
    // While channels or pads are selected together, the group view instead of the rack (0.0.26).
    let group = (place.solo.is_none() && !state.multi.is_empty()).then(|| {
        state.group.sync(&state.multi, app.song);
        crate::ui::rack::GroupShown {
            // The current channel's colour, as the "n selected" pill's and the Displayer's sliders' (0.0.30).
            hue: app.song.channels[channel].hue,
            lines: crate::ui::rack::group::lines(&state.group, app.song),
        }
    });
    // The group view's added lines' cards (0.0.28): each line's copies as (channel index, channel id, instance id), the
    // first's card shown (a clone, edited there), its edits then given to every copy. Found before a pad's own rack
    // splits off.
    let mut group_cards: Vec<(usize, Copies, ModuleInstance)> = Vec::new();
    if group.is_some() {
        for item in 0..state.group.items.len() {
            let copies = group_copies(&state.group, item, app.song);
            let first = copies.first();
            let module = first.and_then(|&(c, _, id)| app.song.channels[c].rack.get(id).cloned());
            if let Some(module) = module {
                group_cards.push((item, copies, module));
            }
        }
    }
    // A floating window finds its module in the whole channel rack, a pad's own included.
    let split = match place.solo {
        Some(_) => None,
        None => app.song.split_rack(channel, pad),
    };
    let ch = &mut app.song.channels[channel];
    let channel_id = ch.id;
    let m = place.m.unwrap_or(*app.cx.m);
    let cx = crate::ui::UiCtx {
        theme: app.cx.theme,
        m: &m,
    };
    let mut actions = match (place.solo, &group) {
        (Some(id), _) => (state.panel).show_floating(&mut ui, &cx, rect, channel, ch, id),
        (None, Some(shown)) => {
            let cards = (group_cards.iter_mut())
                .map(|(item, copies, module)| crate::ui::rack::GroupCard {
                    item: *item,
                    channel: (copies[0].0, copies[0].1),
                    module,
                })
                .collect();
            state.panel.show_group(&mut ui, &cx, rect, shown, cards)
        }
        (None, None) => state.panel.show(&mut ui, &cx, rect, channel, ch),
    };
    app.song.join_rack(split);
    for (_, copies, module) in &group_cards {
        fan_out(app.song, copies, module, &mut actions);
    }
    // The group view's moves and deletes, each an undo step; its adds wait for the Modules browser's pick.
    use crate::ui::rack::GroupAction;
    match actions.group {
        Some(GroupAction::Add(at)) => state.multi_add = Some(at),
        Some(GroupAction::Move(from, to)) => {
            if state.group.move_item(app.song, from, to) {
                app.song_edited(true);
            }
        }
        Some(GroupAction::Delete(item)) => {
            if state.group.delete(app.song, item) {
                app.song_edited(true);
            }
        }
        None => {}
    }
    state.touch = actions.touch.map(|t| (channel, t)).or(state.touch);
    state.ask_delete = actions
        .ask_delete
        .map(|id| (channel, id))
        .or(state.ask_delete);
    state.list_inputs |= actions.list_inputs;
    if let Some(route) = actions.input {
        state.route = Some((channel, route));
    }
    if let Some(after) = actions.ask_remove {
        state.ask_remove = Some(Held {
            channel,
            after,
            skipped: 0,
        });
    }
    if actions.ask_clear {
        state.ask_clear = Some(channel);
    }
    if let Some(id) = actions.float {
        state.float = Some((channel_id, id));
    }
    if let Some((id, by)) = actions.step_preset {
        state.step = Some((channel_id, id, by));
    }
    if !actions.params.is_empty() || actions.minimized || actions.settings || actions.preset_loaded
    {
        app.channel_param_edited();
    }
    // A module's knob or setting is an undo step per gesture (a drag is one, closed on release), with no rebuild.
    if !actions.params.is_empty() || actions.settings {
        app.param_edited();
    }
    for change in actions.params {
        // A DW Sampler's kept Attack or Release init value follows its control.
        if let Some(module) = app.song.channels[channel].rack.get_mut(change.instance_id) {
            module.init_follows(change.index);
        }
        app.audio.send(change.command());
    }
    for change in actions.ccs {
        app.audio.send(change.command());
    }
    for change in actions.setting_changes {
        // A GMSynth's new OSC shape is built here, on the app thread, before the audio thread takes it.
        if let Some(module) = app.song.channels[channel].rack.get(change.instance_id) {
            crate::audio_engine::settings::prepare(module.type_id, change.key, change.value);
        }
        app.audio.send(change.command());
    }
    // A Slicer's `Set First Note` stores the key slice 0 plays, which its slice count may clamp.
    if actions.replace_song {
        crate::audio_engine::settle_first_notes(
            &mut app.song.channels[channel],
            &app.audio.samples,
        );
    }
    // AUTO's clip, in this edit's undo step: a Sensitivity re-detect while the AUTO flag is on; the `AUTO` button
    // whatever the flag says.
    let auto = (actions.redetect.iter().map(|&id| (id, false)))
        .chain(actions.auto_clip.map(|id| (id, true)));
    let mut rewrote = false;
    for (id, always) in auto {
        let read = crate::sample_cache::reader(app.files);
        let samples = &mut app.audio.samples;
        rewrote |= write_auto_clip(app.song, channel, id, samples, &read, always, held);
    }
    // `Create FX Channel`: the new send channel goes last, so no channel index moves.
    let created = (actions.create_send)
        .and_then(|at| create_send(app.song, channel, at))
        .or_else(|| {
            let (pad, at) = actions.create_pad_send?;
            crate::ui::rack::create_pad_send(app.song, channel, pad, at)
        });
    if actions.replace_song || created.is_some() || rewrote {
        app.song_edited(true);
    }
    if let Some(copy) = actions.copy {
        *clipboard = copy;
    }
    if let Some(preset) = actions.preset {
        app.files.ask_preset(preset, channel_id);
    }
    if let Some(target) = actions.picker {
        return Some(Nav::Open(Overlay::PresetPicker { channel, target }));
    }
    if let Some(module) = actions.soundfont {
        return Some(Nav::Open(Overlay::SoundFontPicker { channel, module }));
    }
    if let Some(module) = actions.builder {
        let files = Vec::new();
        return Some(Nav::Open(Overlay::InstrumentBuilder {
            channel,
            module,
            files,
        }));
    }
    if let Some(module) = actions.module_sample {
        return Some(Nav::Open(Overlay::ModuleSamplePicker { channel, module }));
    }
    // The Patcher opens full screen, as a Lemon card's editor does ([`show_patcher_full`]).
    if let Some(chain) = actions.open_patcher {
        return Some(Nav::Open(Overlay::PatcherFull { channel, chain }));
    }
    if let Some(at) = actions.open_browser {
        return Some(Nav::Open(Overlay::ModulesBrowser { channel, at }));
    }
    if let Some(module) = actions.lemon_full {
        return Some(Nav::Open(Overlay::LemonEditor { channel, module }));
    }
    actions.close.then_some(Nav::Close)
}

/// The rack sliding out after it closed: the channel it last showed, drawn as it was and taking no input.
pub fn show_closing(
    state: &mut State,
    ui: &mut egui::Ui,
    app: &mut AppCtx,
    clipboard: &mut Vec<ModuleInstance>,
) {
    let Some(channel) = state
        .last
        .filter(|_| app.regions.rack.left() < app.regions.area.right())
    else {
        return;
    };
    let (mut ui, opacity) = (ui.new_child(UiBuilder::new()), ui.opacity());
    ui.disable();
    // Without the disabled look.
    ui.set_opacity(opacity);
    show(state, &mut ui, app, channel, clipboard, None);
}

/// An added line's copies, as (channel index, channel id, instance id).
type Copies = Vec<(usize, i32, i32)>;

/// The copies of the group's added line `item` still in `song`, as (channel index, channel id, instance id), its first
/// member's first (0.0.27).
fn group_copies(
    group: &crate::ui::multi_select::Group,
    item: usize,
    song: &crate::song::Song,
) -> Vec<(usize, i32, i32)> {
    let Some(crate::ui::multi_select::GroupItem::Added { ids, .. }) = group.items.get(item) else {
        return Vec::new();
    };
    (ids.iter())
        .filter_map(|&((channel_id, _), id)| {
            let c = song.channels.iter().position(|c| c.id == channel_id)?;
            song.channels[c].rack.get(id).map(|_| (c, channel_id, id))
        })
        .collect()
}

/// The group view's open card edited `module`, the first of `copies` (0.0.27): every copy takes its params, its common
/// params and its settings, and the engine each copy's edits, in the same undo step.
fn fan_out(
    song: &mut crate::song::Song,
    copies: &[(usize, i32, i32)],
    module: &ModuleInstance,
    actions: &mut crate::ui::rack::RackActions,
) {
    let Some(&(first, _, first_id)) = copies.first() else {
        return;
    };
    // Only the card that was edited: every card's edits are in the same actions.
    let ours = |c: usize, id: i32| (c, id) == (first, first_id);
    let edited = actions
        .params
        .iter()
        .any(|p| ours(p.channel, p.instance_id))
        || (actions.setting_changes.iter()).any(|s| ours(s.channel, s.instance_id))
        || actions.settings;
    if !edited && !actions.replace_song {
        return;
    }
    for &(c, _, id) in copies {
        if let Some(m) = song.channels.get_mut(c).and_then(|ch| ch.rack.get_mut(id)) {
            m.params.clone_from(&module.params);
            m.common = module.common;
            m.file.custom_data.clone_from(&module.file.custom_data);
        }
    }
    let params: Vec<_> = (actions.params.iter())
        .filter(|p| ours(p.channel, p.instance_id))
        .copied()
        .collect();
    let settings: Vec<_> = (actions.setting_changes.iter())
        .filter(|s| ours(s.channel, s.instance_id))
        .copied()
        .collect();
    for &(c, _, id) in &copies[1..] {
        for p in &params {
            let change = crate::ui::rack::ParamChange {
                channel: c,
                instance_id: id,
                ..*p
            };
            actions.params.push(change);
        }
        for s in &settings {
            let change = crate::ui::rack::SettingChange {
                channel: c,
                instance_id: id,
                ..*s
            };
            actions.setting_changes.push(change);
        }
    }
}
