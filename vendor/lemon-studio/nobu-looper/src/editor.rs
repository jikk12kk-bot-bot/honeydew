// Copyright (C) 2027 ItsAlphaNeon
// SPDX-License-Identifier: GPL-3.0-or-later
// This file is part of Lemon Studio: https://github.com/ItsAlphaNeon/Lemon-Studio

//! Nobu Looper editor logic: the window that paints `view` with the os-ui canvas, and the editor logic
//! (platform independent). The editor keeps the state it shows; every edit writes it back as the plugin's
//! saved state and hands it to the audio thread (`NobuParams::edited`). A state replaced from outside
//! (a preset, the host) is read again on the next tick.
//!
// spec: plugins/nobu-looper.md §2 .. §3, plugins/host-link.md

use std::any::Any;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::Arc;

use nih_plug::prelude::*;
use os_plugkit::MenuDef;
use os_ui::kit::menu::{Mark, MenuItem, MenuStyle};

use crate::ctl::{preset_pattern, range};
use crate::view::{self, Hit, Model, Target, ViewState, Spec};

use crate::NobuParams;

pub struct NobuEditor {
    pub params: Arc<NobuParams>,
    /// DPI scale as f32 bits.
    pub scale: AtomicU32,
    /// The open editor window (0 = closed).
    #[cfg_attr(not(windows), allow(dead_code))]
    hwnd: Arc<AtomicIsize>,
    #[cfg(any(target_os = "linux", target_os = "macos", feature = "embed"))]
    slot: os_plugkit::gui::Slot,
}

impl NobuEditor {
    pub fn new(params: Arc<NobuParams>) -> Self {
        NobuEditor {
            params,
            scale: AtomicU32::new(1f32.to_bits()),
            hwnd: Arc::new(AtomicIsize::new(0)),
            #[cfg(any(target_os = "linux", all(feature = "embed", not(target_os = "macos"))))]
            slot: Default::default(),
        }
    }
}

impl Editor for NobuEditor {
    fn spawn(&self, parent: ParentWindowHandle, context: Arc<dyn GuiContext>) -> Box<dyn Any + Send> {
        let scale = f32::from_bits(self.scale.load(Ordering::Relaxed));
        let params = self.params.clone();
        match parent {
            #[cfg(windows)]
            ParentWindowHandle::Win32Hwnd(hwnd) => Box::new(win32::open(hwnd, scale, params, context, self.hwnd.clone())),
            #[cfg(any(target_os = "linux", all(feature = "embed", not(target_os = "macos"))))]
            ParentWindowHandle::X11Window(window) => Box::new(gui::open(window, scale, params, context, &self.slot)),
            #[cfg(target_os = "macos")]
            ParentWindowHandle::AppKitNsView(v) => {
                let scale = os_plugkit::gui::backing_scale(v as usize);
                Box::new(gui::open(v as usize, scale, params, context, &self.slot))
            }
            _ => {
                let _ = (context, scale, params);
                Box::new(())
            }
        }
    }

    fn size(&self) -> (u32, u32) {
        (view::W, view::H)
    }

    fn set_scale_factor(&self, factor: f32) -> bool {
        self.scale.store(factor.to_bits(), Ordering::Relaxed);
        true
    }

    // The state's settings are not parameters.
    fn param_value_changed(&self, _id: &str, _normalized_value: f32) {}
    fn param_modulation_changed(&self, _id: &str, _modulation_offset: f32) {}
    fn param_values_changed(&self) {}
}

// Platform-specific window implementations
#[cfg(windows)]
mod win32 {
    use super::*;
    use os_plugkit::gui::Win32Window;
    use std::sync::Arc;

    pub fn open(
        hwnd: isize,
        scale: f32,
        params: Arc<NobuParams>,
        context: Arc<dyn GuiContext>,
        _editor_hwnd: Arc<AtomicIsize>,
    ) -> Win32Window<Logic> {
        let logic = Logic::new(params);
        Win32Window::new(hwnd as _, scale, logic, context)
    }
}

#[cfg(any(target_os = "linux", all(feature = "embed", not(target_os = "macos"))))]
mod gui {
    use super::*;
    use os_plugkit::gui::{GuiWindow, Slot};
    use std::sync::Arc;

    pub fn open(
        window: u64,
        scale: f32,
        params: Arc<NobuParams>,
        context: Arc<dyn GuiContext>,
        slot: &Slot,
    ) -> GuiWindow<Logic> {
        let logic = Logic::new(params);
        GuiWindow::new(window, scale, logic, context, slot)
    }
}

#[cfg(target_os = "macos")]
mod gui {
    use super::*;
    use os_plugkit::gui::{GuiWindow, Slot};
    use std::sync::Arc;

    pub fn open(
        view: usize,
        scale: f32,
        params: Arc<NobuParams>,
        context: Arc<dyn GuiContext>,
        slot: &Slot,
    ) -> GuiWindow<Logic> {
        let logic = Logic::new(params);
        GuiWindow::new(view, scale, logic, context, slot)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Editor logic

/// Something the window has to do after an event.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Repaint,
    /// Hide the cursor and hold it in place (knob drags).
    Lock,
    /// Keep the mouse while the button is down (grid drags).
    Capture,
    Menu(MenuReq, f32, f32),
    TypeIn(TypeTarget, f32, f32),
}

/// What a type-in box sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TypeTarget {
    Mix,
    Cell(usize, usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Btn {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    /// The mix knob: the unrounded value it has reached.
    Mix(f32),
    /// A grid cell being dragged over.
    Cell(usize, usize),
}

pub struct Logic {
    pub params: Arc<NobuParams>,
    /// The state shown and edited.
    pub st: ViewState,
    /// The state version `st` was read at.
    version: u64,
    pub hits: Vec<Hit>,
    drag: Option<Drag>,
    /// Hint text (a tab before the value).
    pub hint: String,
    /// Edits written to the state, and how many of them the host was told of (`take_edit`).
    made: u64,
    told: u64,
}

impl Logic {
    pub fn new(params: Arc<NobuParams>) -> Self {
        let mut l = Logic {
            params,
            st: ViewState {
                mouse: None,
                pressed: None,
                pattern: Pattern::default(),
                playing: false,
                playhead_step: 0,
                playhead_frac: 0.0,
            },
            version: 0,
            hits: Vec::new(),
            drag: None,
            hint: String::new(),
            made: 0,
            told: 0,
        };
        l.reload();
        l
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn reload(&mut self) {
        self.version = self.params.state_version.load(Ordering::Acquire);
        let bytes = self.params.state.read().map(|s| s.0.clone()).unwrap_or_default();
        self.st.pattern = crate::state_of(&bytes);
    }

    /// Timer: a state replaced from outside is read again. True when the editor has to repaint.
    pub fn poll(&mut self) -> bool {
        if self.params.state_version.load(Ordering::Acquire) != self.version {
            self.reload();
            return true;
        }
        // Update playhead position from audio thread
        let step = self.params.position[0].load(Ordering::Relaxed) as usize;
        let frac = self.params.position[1].load(Ordering::Relaxed) as f32 / 65535.0;
        self.st.playing = self.params.position[0].load(Ordering::Relaxed) < 16; // hack: if not playing, step is 0
        if step != self.st.playhead_step || frac != self.st.playhead_frac {
            self.st.playhead_step = step.min(15);
            self.st.playhead_frac = frac;
            return true;
        }
        false
    }

    /// An edit: the edited state becomes the plugin's at once and the audio thread plays it.
    /// Whether the host is to be told of edits made since the last call (host link `Edited`): once a drag is let go,
    /// so a drag is one edit.
    pub fn take_edit(&mut self) -> bool {
        if self.made == self.told || self.drag.is_some() {
            return false;
        }
        self.told = self.made;
        true
    }

    fn commit(&mut self) {
        if self.params.edited(self.version, self.st.pattern) {
            self.made += 1;
        } else {
            self.reload();
        }
    }

    // Mouse handling
    pub fn mouse_move(&mut self, x: f32, y: f32, mods: Mods) -> Act {
        self.st.mouse = Some((x, y));
        if let Some(drag) = self.drag {
            match drag {
                Drag::Mix(v) => {
                    let id = "mix";
                    let (lo, hi) = range(id);
                    let nv = lo + (v.clamp(0.0, 1.0) * (hi - lo) as f32).round() as i32;
                    self.set_mix(nv);
                    Act::Lock
                }
                Drag::Cell(step, row) => {
                    // Toggle cells as we drag over them
                    let id = format!("cell-{}-{}", step, row);
                    let cur = self.st.pattern.on(row, step);
                    self.set_cell(step, row, !cur);
                    Act::Capture
                }
            }
        } else {
            Act::Repaint
        }
    }

    pub fn mouse_down(&mut self, x: f32, y: f32, btn: Btn, mods: Mods) -> Act {
        // Find what was hit
        for hit in &self.hits {
            if hit.r.contains(x, y) {
                match &hit.t {
                    Target::Cell(step, row) => {
                        if btn == Btn::Left {
                            let cur = self.st.pattern.on(*row, *step);
                            self.set_cell(*step, *row, !cur);
                            self.drag = Some(Drag::Cell(*step, *row));
                            return Act::Capture;
                        } else if btn == Btn::Right {
                            // Context menu for cell
                            return Act::Menu(MenuReq::Cell(*step, *row), x, y);
                        }
                    }
                    Target::Mix => {
                        if btn == Btn::Left {
                            let norm = self.params.norm("mix");
                            self.drag = Some(Drag::Mix(norm));
                            return Act::Lock;
                        }
                    }
                    Target::Preset(i) => {
                        if btn == Btn::Left {
                            self.load_preset(*i);
                            return Act::Repaint;
                        }
                    }
                    Target::Logo => {
                        if btn == Btn::Right {
                            return Act::Menu(MenuReq::About, x, y);
                        }
                    }
                }
                break;
            }
        }
        Act::Repaint
    }

    pub fn mouse_up(&mut self, x: f32, y: f32, btn: Btn, _mods: Mods) -> Act {
        self.drag = None;
        Act::Repaint
    }

    pub fn mouse_wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32, mods: Mods) -> Act {
        for hit in &self.hits {
            if hit.r.contains(x, y) {
                match &hit.t {
                    Target::Mix => {
                        let id = "mix";
                        let (lo, hi) = range(id);
                        let cur = self.params.plain(id);
                        let step = (hi - lo) as f32 / 32.0; // WHEEL_PART
                        let nv = (cur - dy * step).round() as i32;
                        self.set_mix(nv.clamp(lo, hi));
                        return Act::Lock;
                    }
                    Target::Cell(step, row) => {
                        let cur = self.st.pattern.on(*row, *step);
                        self.set_cell(*step, *row, !cur);
                        return Act::Repaint;
                    }
                    _ => {}
                }
                break;
            }
        }
        Act::Repaint
    }

    pub fn double_click(&mut self, x: f32, y: f32, _btn: Btn, _mods: Mods) -> Act {
        for hit in &self.hits {
            if hit.r.contains(x, y) {
                match &hit.t {
                    Target::Mix => {
                        self.set_mix(0); // Reset to dry
                        return Act::Repaint;
                    }
                    Target::Cell(step, row) => {
                        // Toggle
                        let cur = self.st.pattern.on(*row, *step);
                        self.set_cell(*step, *row, !cur);
                        return Act::Repaint;
                    }
                    _ => {}
                }
                break;
            }
        }
        Act::Repaint
    }

    pub fn key_down(&mut self, key: &str, _mods: Mods) -> Act {
        match key {
            "Escape" => {
                if self.drag.is_some() {
                    self.drag = None;
                    Act::Repaint
                } else {
                    Act::Repaint // Let host handle close
                }
            }
            "Delete" | "Backspace" => {
                // Clear the pattern
                self.st.pattern.clear();
                self.commit();
                Act::Repaint
            }
            " " => {
                // Space toggles play (handled by host transport)
                Act::Repaint
            }
            _ => Act::Repaint,
        }
    }

    fn set_mix(&mut self, v: i32) {
        let (lo, hi) = range("mix");
        let v = v.clamp(lo, hi);
        if self.st.pattern.mix != v as f32 / 128.0 {
            self.st.pattern.mix = v as f32 / 128.0;
            self.commit();
        }
    }

    fn set_cell(&mut self, step: usize, row: usize, on: bool) {
        if self.st.pattern.on(row, step) != on {
            self.st.pattern.set(row, step, on);
            self.commit();
        }
    }

    fn load_preset(&mut self, i: usize) {
        let pat = preset_pattern(i);
        if self.st.pattern != pat {
            self.st.pattern = pat;
            self.commit();
        }
    }
}

// Menu handling
#[derive(Clone, Debug, PartialEq)]
pub enum MenuReq {
    Cell(usize, usize),
    About,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuCmd {
    None,
    ToggleCell(usize, usize),
    ClearPattern,
    LoadPreset(usize),
}

impl Logic {
    pub fn menu(&mut self, req: MenuReq, items: &mut Vec<MenuItem<MenuCmd>>) {
        match req {
            MenuReq::Cell(step, row) => {
                let on = self.st.pattern.on(row, step);
                items.push(MenuItem::new(
                    if on { "Turn Off" } else { "Turn On" },
                    MenuCmd::ToggleCell(step, row),
                    on,
                    false,
                ));
                items.push(MenuItem::new("Clear Pattern", MenuCmd::ClearPattern, false, false));
                for i in 0..4 {
                    items.push(MenuItem::new(
                        &format!("Load Preset {}", i + 1),
                        MenuCmd::LoadPreset(i),
                        false,
                        false,
                    ));
                }
            }
            MenuReq::About => {
                items.push(MenuItem::new("About Nobu Looper", MenuCmd::None, false, false));
            }
        }
    }

    pub fn menu_command(&mut self, cmd: MenuCmd) -> Act {
        match cmd {
            MenuCmd::ToggleCell(step, row) => {
                let cur = self.st.pattern.on(row, step);
                self.set_cell(step, row, !cur);
                Act::Repaint
            }
            MenuCmd::ClearPattern => {
                self.st.pattern.clear();
                self.commit();
                Act::Repaint
            }
            MenuCmd::LoadPreset(i) => {
                self.load_preset(i);
                Act::Repaint
            }
            MenuCmd::None => Act::Repaint,
        }
    }
}