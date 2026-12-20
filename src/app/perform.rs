//! Performance mode's engine (0.0.38, [`crate::ui::views::perform`]): while its overlay is open the engine plays the
//! clips launched ([`HoneydewApp::solo`]), handed over at each launch.

use honeydew_audio::device::AudioCommand;

use super::HoneydewApp;
use crate::audio_link::Handover;
use crate::ui::views::Overlay;

impl HoneydewApp {
    /// After the frame's transport, at song tick `tick`: Performance mode opening or closing stops the transport and
    /// gives the engine the launched clips (none yet) or the song again; while it is open each launch, and each
    /// stretch of an open clip further ahead ([`crate::ui::views::perform::Perform::extend`]), goes to the engine.
    /// A launch takes over the playing engine without a re-sync, so what plays carries on to its bar line; one that
    /// started the transport re-syncs, as nothing played before it. Preview stays off meanwhile.
    pub(super) fn perform_mode(&mut self, tick: u64) {
        let open = self.nav.overlays.contains(&Overlay::Perform);
        if open != self.slots.perform.active {
            self.slots.perform.reset(open);
            self.preview = None;
            if self.main_screen.playing {
                self.main_screen.playing = false;
                self.audio.send(AudioCommand::Stop);
            }
            self.rebuild_as(tick, Handover::Fresh);
            return;
        }
        if !open {
            return;
        }
        // The SOLO CLIP tap turned Preview on: the launched clips again.
        if self.preview.take().is_some() {
            self.rebuild_as(tick, Handover::Preview { seek: None });
        }
        let state = &mut self.slots.perform;
        if self.main_screen.playing {
            state.perform.extend(tick);
        }
        if state.perform.version != state.seen {
            state.seen = state.perform.version;
            let how = match std::mem::take(&mut state.started) {
                true => Handover::Undo,
                false => Handover::Quiet,
            };
            self.rebuild_as(tick, how);
        }
    }
}
