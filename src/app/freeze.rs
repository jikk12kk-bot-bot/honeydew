//! `Freeze Channel` (0.0.31), from a channel's long-press menu: the channel as it sounds, rendered once into a WAV
//! in `My Recordings`, plays from a new Audio channel right after it, and the channel itself is muted, so a heavy rack
//! costs nothing while it plays. It renders behind the busy screen [`FREEZING`] a slice a frame (its ✕ cancels), then
//! the file is placed as a dropped one is (`app/file_drop.rs`): one undo step brings the channel back as it was.
//!
//! What is frozen: the channel soloed, as a stem renders it (with its sends' effect channels), its fader and pan in it,
//! without the master's effects (they play on the new channel), from its first clip to its last clip's end and the
//! tail past it (0.0.39: the song start to its end before), its clip placed where its first clip starts.
//! The new channel is named `<name> (Frozen)`, at unity level and centre pan, so it sounds as the channel did.

use eframe::egui;
use honeydew_audio::wav_writer::float32_wav;

use super::HoneydewApp;
use super::file_drop::Importing;
use crate::project_files::export::slice;
use crate::render::Freeze;
use crate::song::Song;
use crate::ui::views::{Nav, Overlay};

/// The busy screen's title.
pub(super) const FREEZING: &str = "Freezing channel...";

/// The engine's Level for unity gain (`honeydew_audio::mixer::level_gain`: dB = 66·v^0.6 − 60).
const UNITY_LEVEL: f32 = 0.8531;

/// A channel freezing.
pub(super) struct Freezing {
    render: Freeze,
    /// The channel's id and name.
    id: i32,
    name: String,
    rate: u32,
    tick: u64,
}

impl HoneydewApp {
    /// `Freeze Channel` on channel `channel`: its render starts behind the busy screen. Nothing for the master, or
    /// while another freeze or a drop's import is under way.
    pub(super) fn freeze_channel(&mut self, channel: usize, tick: u64) {
        let Some(ch) = self.song.channels.get(channel).filter(|_| channel > 0) else {
            return;
        };
        if self.freezing.is_some() || self.importing.is_some() {
            return;
        }
        let (id, name) = (ch.id, ch.name.clone());
        let rate = self.audio.sample_rate().unwrap_or(48_000);
        match Freeze::new(&self.song, &self.audio.samples, channel, rate) {
            Ok(render) => {
                self.stop_edit_sounds();
                let title = FREEZING.into();
                self.navigate(Nav::Open(Overlay::Busy { title }));
                self.freezing = Some(Freezing {
                    render,
                    id,
                    name,
                    rate,
                    tick,
                });
            }
            Err(error) => self.files.render_failed(&error),
        }
    }

    /// Before the screens, each frame while a channel freezes: a slice of its render, and once it is over its file
    /// written and placed. The busy screen's ✕ drops it.
    pub(super) fn freeze_slice(&mut self, ctx: &egui::Context) {
        let Some(freezing) = &mut self.freezing else {
            return;
        };
        ctx.request_repaint();
        crate::ui::views::busy_abortable(ctx);
        if crate::ui::views::take_busy_aborted(ctx) {
            self.freezing = None;
            self.close_freezing();
            return;
        }
        let mut spent = slice();
        let mut over = false;
        while !over && !spent() {
            over = freezing.render.step(4096);
        }
        crate::ui::views::busy_progress(ctx, Some(freezing.render.progress()));
        if !over {
            return;
        }
        let Freezing {
            render,
            id,
            name,
            rate,
            tick,
        } = self.freezing.take().expect("freezing");
        let render_start = render.start;
        let audio = match render.finish() {
            Ok(audio) => audio,
            Err(error) => {
                self.close_freezing();
                return self.files.render_failed(&error);
            }
        };
        let kept = self.files.keep_frozen(&name, float32_wav(rate, &audio));
        let at = self.song.channels.iter().position(|c| c.id == id);
        match (kept, at) {
            (Some(path), Some(at)) => {
                // The busy screen stays up until the file has decoded and is placed.
                let start = render_start;
                self.importing = Some(Importing::frozen(self, path, at + 1, id, (start, tick)));
            }
            _ => self.close_freezing(),
        }
    }

    fn close_freezing(&mut self) {
        let screen = |o: &Overlay| matches!(o, Overlay::Busy { title } if title == FREEZING);
        self.nav.overlays.retain(|o| !screen(o));
    }
}

/// The frozen file placed on the new channel `new` (the current one): it takes the name `<name> (Frozen)`, the
/// channel of id `id` (the frozen one) its colour, unity level and centre pan; that channel is muted.
pub(super) fn frozen(song: &mut Song, id: i32, new: usize) {
    let Some(from) = song.channels.iter().position(|c| c.id == id) else {
        return;
    };
    if new == from || new >= song.channels.len() {
        return;
    }
    let (name, hue) = (song.channels[from].name.clone(), song.channels[from].hue);
    song.channels[from].params.0[2] = 1.0;
    let ch = &mut song.channels[new];
    ch.name = format!("{name} (Frozen)");
    ch.hue = hue;
    ch.params.0[0] = UNITY_LEVEL;
    ch.params.0[1] = 0.5;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::ChannelKind;

    #[test]
    fn the_frozen_channel_is_muted_and_its_copy_takes_its_name_at_unity() {
        let mut song = Song::default();
        let synth = song.insert_channel(1, ChannelKind::AudioClip).unwrap();
        let copy = song.insert_channel(2, ChannelKind::AudioClip).unwrap();
        song.channels[synth].name = "Bass".into();
        song.channels[synth].params.0[0] = 0.4;
        let id = song.channels[synth].id;
        frozen(&mut song, id, copy);
        assert_eq!(song.channels[synth].params.0[2], 1.0);
        assert_eq!(song.channels[copy].name, "Bass (Frozen)");
        assert_eq!(song.channels[copy].params.0[0], UNITY_LEVEL);
        let gain = honeydew_audio::mixer::level_gain(UNITY_LEVEL);
        assert!((gain - 1.0).abs() < 1e-3, "{gain}");
    }
}
