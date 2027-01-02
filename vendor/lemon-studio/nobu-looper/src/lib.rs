// Copyright (C) 2027 ItsAlphaNeon
// SPDX-License-Identifier: GPL-3.0-or-later
// This file is part of Lemon Studio: https://github.com/ItsAlphaNeon/Lemon-Studio

//! Nobu Looper: Lemon Studio's pattern-controlled multi-effect sequencer (a recreation of FL's Effectrix /
//! Looperator) as a VST3 / CLAP plugin (nih-plug). The sound is `nobu_looper_dsp::NobuLooper`; a project's or
//! preset's state is loaded as it is stored, and the editor edits that state.
//!
// spec: plugins/nobu-looper.md, plugins/plugin-formats.md

#![allow(semicolon_in_expressions_from_non_local_macros)]

pub mod ctl;
#[cfg(feature = "editor")]
pub mod editor;
pub mod view;

use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use nih_plug::prelude::*;
use nobu_looper_dsp::{NobuLooper, Pattern, ROWS, STEPS, ROW_NAMES, STUTTER, REVERSE, TAPE, HALF, GATE, LOWPASS};

/// The state a stored blob stands for: Lemon Studio's starting state for none, or for one that does not read.
fn state_of(bytes: &[u8]) -> Pattern {
    (!bytes.is_empty())
        .then(|| Pattern::from_bytes(bytes))
        .flatten()
        .unwrap_or_else(Pattern::default)
}

/// A Nobu Looper state (event 213's bytes) as a persisted field: a hex string.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StateBytes(pub Vec<u8>);

impl serde::Serialize for StateBytes {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0.iter().map(|x| format!("{x:02x}")).collect::<String>())
    }
}

impl<'de> serde::Deserialize<'de> for StateBytes {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = <String as serde::Deserialize>::deserialize(d)?;
        from_hex(&text).map(StateBytes).ok_or_else(|| serde::de::Error::custom("not a hex string"))
    }
}

fn from_hex(t: &str) -> Option<Vec<u8>> {
    let t = t.as_bytes();
    if t.len() % 2 != 0 {
        return None;
    }
    t.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

/// The persisted field holding the state.
pub const STATE_FIELD: &str = "nobu-looper-state";

pub struct NobuLooperPlugin {
    params: Arc<NobuParams>,
    dsp: NobuLooper,
    rate: u32,
    seen: u64,
    playing: bool,
    /// Where the song should be at the next block, in beats (a jump is a reposition).
    next_beats: Option<f64>,
}

impl Default for NobuLooperPlugin {
    fn default() -> Self {
        NobuLooperPlugin {
            params: Arc::new(NobuParams::default()),
            dsp: NobuLooper::new(44100.0),
            rate: 44100,
            seen: 0,
            playing: false,
            next_beats: None,
        }
    }
}

impl NobuLooperPlugin {
    /// A state replaced from outside: applied as FL applies a loaded state, then FL's start (silent buffers, a
    /// reposition).
    fn pick_up_state(&mut self) {
        let v = self.params.state_version.load(Ordering::Acquire);
        if v == self.seen {
            return;
        }
        if let Ok(b) = self.params.state.try_read() {
            let st = state_of(&b.0);
            drop(b);
            self.dsp.set_pattern(st);
            self.seen = v;
        }
    }

    fn pick_up_edits(&mut self) {
        if let Ok(mut e) = self.params.edit.try_lock() {
            if let Some((v, st)) = e.take() {
                if v == self.seen {
                    self.dsp.set_pattern(st);
                }
            }
        }
    }

    /// The host's transport: starting, stopping and jumps reposition the patterns.
    fn follow_transport(&mut self, t: &Transport, frames: usize) {
        let playing = t.playing;
        let beats = t.pos_beats();
        if let Some(bpm) = t.tempo {
            self.dsp.set_tempo(bpm);
        }
        let jumped = match (beats, self.next_beats) {
            (Some(b), Some(n)) => playing && (b - n).abs() > 1e-3,
            _ => false,
        };
        if playing != self.playing || jumped {
            self.dsp.set_transport(playing, beats.unwrap_or(0.0));
        }
        self.playing = playing;
        self.next_beats = match (beats, t.tempo) {
            (Some(b), Some(bpm)) if playing => Some(b + frames as f64 / f64::from(self.rate) * bpm / 60.0),
            _ => None,
        };
    }
}

impl Plugin for NobuLooperPlugin {
    const NAME: &'static str = "Nobu Looper";
    const VENDOR: &'static str = "Lemon Studio";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] =
        &[AudioIOLayout { main_input_channels: NonZeroU32::new(2), main_output_channels: NonZeroU32::new(2), ..AudioIOLayout::const_default() }];
    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    #[cfg(feature = "editor")]
    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        Some(Box::new(editor::NobuEditor::new(self.params.clone())))
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, config: &BufferConfig, _ctx: &mut impl InitContext<Self>) -> bool {
        // The sample rate before the state (spec plugins/fruity-love-philter.md, "Applying a state").
        self.rate = config.sample_rate.round().max(1.0) as u32;
        self.dsp.set_rate(f64::from(self.rate));
        // nih-plug initializes the plugin again after the host loads a state: the editor reads it again too.
        self.params.state_version.fetch_add(1, Ordering::AcqRel);
        self.seen = 0;
        self.pick_up_state();
        true
    }

    fn reset(&mut self) {
        self.dsp.set_transport(false, 0.0);
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, ctx: &mut impl ProcessContext<Self>) -> ProcessStatus {
        self.pick_up_state();
        self.pick_up_edits();
        let frames = buffer.samples();
        self.follow_transport(ctx.transport(), frames);
        let out = buffer.as_slice();
        if out.len() < 2 {
            return ProcessStatus::Normal;
        }
        let (left, right) = out.split_at_mut(1);
        self.dsp.process(left[0], right[0]);

        // Update position for the editor
        let pos = self.dsp.position();
        self.params.position[0].store((pos >> 16) as u64, Ordering::Relaxed);
        self.params.position[1].store((pos & 0xFFFF) as u64, Ordering::Relaxed);

        // Patterns, LFOs and filters ring on after the input stops.
        ProcessStatus::KeepAlive
    }
}

impl ClapPlugin for NobuLooperPlugin {
    const CLAP_ID: &'static str = "org.lemonstudio.nobu-looper";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Lemon Studio's pattern-controlled multi-effect sequencer");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Filter, ClapFeature::Stereo];
}

impl Vst3Plugin for NobuLooperPlugin {
    const VST3_CLASS_ID: [u8; 16] = *b"LemonStudioNobuL";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Filter];
}

// Built as a plugin module: the C entry points hosts look for. Linked into Lemon Studio (`linked` feature): only the
// symbol-free table, so several Lemon plugins fit in one program (spec: plugins/plugin-formats.md).
#[cfg(not(feature = "linked"))]
nih_export_clap!(NobuLooperPlugin);
#[cfg(not(feature = "linked"))]
nih_export_vst3!(NobuLooperPlugin);
os_plugkit::linked_clap_entry!(NobuLooperPlugin);

impl Pattern {
    /// Serialize pattern to bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(ROWS * 2 + 4);
        for row in self.rows {
            bytes.extend_from_slice(&row.to_le_bytes());
        }
        bytes.extend_from_slice(&self.mix.to_le_bytes());
        bytes
    }

    /// Deserialize pattern from bytes.
    pub fn from_bytes(bytes: &[u8]) -> Option<Pattern> {
        if bytes.len() < ROWS * 2 + 4 {
            return None;
        }
        let mut rows = [0u16; ROWS];
        for (i, row) in rows.iter_mut().enumerate() {
            let start = i * 2;
            *row = u16::from_le_bytes([bytes[start], bytes[start + 1]]);
        }
        let mix_start = ROWS * 2;
        let mix = f32::from_le_bytes([bytes[mix_start], bytes[mix_start + 1], bytes[mix_start + 2], bytes[mix_start + 3]]);
        Some(Pattern { rows, mix })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_states_carry_the_nobu_looper_state() {
        let fl = Pattern::default().to_bytes();
        let blob = plugin_state_from_fl(&fl);
        assert_eq!(fl_from_plugin_state(&blob), Some(fl.clone()));
        assert_eq!(fl_from_plugin_state(&blob[8..]), Some(fl.clone()));
        assert_eq!(state_of(&fl), Pattern::default());
        assert_eq!(state_of(&[]), Pattern::default());
        assert_eq!(state_of(&[1, 2, 3]), Pattern::default());
    }

    /// An editor edit reaches the sound without a restart; a state replaced from outside is applied.
    #[test]
    fn edits_and_new_states_reach_the_sound() {
        let mut p = NobuLooperPlugin::default();
        p.pick_up_state();
        let v = p.params.state_version.load(Ordering::Acquire);
        let mut st = Pattern::default();
        st.set(STUTTER, 0, true);
        st.mix = 1.0;
        assert!(p.params.edited(v, st.clone()));
        p.pick_up_edits();
        assert_eq!(p.dsp.pattern(), st);
        assert_eq!(state_of(&p.params.state.read().unwrap().0), st);
        p.params.set_state(Pattern::default().to_bytes());
        assert!(!p.params.edited(v, st), "an edit of a replaced state is refused");
        p.pick_up_state();
        assert_eq!(p.dsp.pattern(), Pattern::default());
    }
}