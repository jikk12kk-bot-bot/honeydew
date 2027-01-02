// Copyright (C) 2027 ItsAlphaNeon
// SPDX-License-Identifier: GPL-3.0-or-later
// This file is part of Lemon Studio: https://github.com/ItsAlphaNeon/Lemon-Studio

//! Nobu Looper settings: names, ranges, defaults and value texts.

use nobu_looper_dsp::{Pattern, ROWS, STEPS, ROW_NAMES, STUTTER, REVERSE, TAPE, HALF, GATE, LOWPASS};

/// The setting's default.
pub fn default(id: &str) -> i32 {
    match id {
        "mix" => 0,
        id if id.starts_with("cell-") => 0,
        id if id.starts_with("preset-") => 0,
        _ => 0,
    }
}

/// The setting's shown range.
pub fn range(id: &str) -> (i32, i32) {
    match id {
        "mix" => (0, 128),
        id if id.starts_with("cell-") => (0, 1),
        id if id.starts_with("preset-") => (0, 0),
        _ => (0, 0),
    }
}

/// The knob position of a value, 0..1.
pub fn norm(id: &str, v: i32) -> f32 {
    let (lo, hi) = range(id);
    ((v - lo) as f32 / (hi - lo).max(1) as f32).clamp(0.0, 1.0)
}

/// The value at a knob position.
pub fn from_norm(id: &str, x: f32) -> i32 {
    let (lo, hi) = range(id);
    lo + (x.clamp(0.0, 1.0) * (hi - lo) as f32).round() as i32
}

/// The hint's name of setting `id`.
pub fn name(id: &str) -> String {
    match id {
        "mix" => "Dry / Wet".into(),
        id if id.starts_with("cell-") => {
            let parts: Vec<&str> = id.split('-').collect();
            if parts.len() == 3 {
                let step: usize = parts[1].parse().unwrap_or(0);
                let row: usize = parts[2].parse().unwrap_or(0);
                if row < ROW_NAMES.len() {
                    return format!("{} Step {}", ROW_NAMES[row], step + 1);
                }
            }
            "Grid Cell".into()
        }
        id if id.starts_with("preset-") => {
            let i: usize = id.split('-').nth(1).unwrap_or("0").parse().unwrap_or(0);
            format!("Preset {}", i + 1)
        }
        _ => id.to_string(),
    }
}

/// The value text of setting `id` at `v`.
pub fn text(id: &str, v: i32) -> String {
    match id {
        "mix" => format!("{}%", (v as f32 / 128.0 * 100.0).round() as i32),
        id if id.starts_with("cell-") => {
            if v != 0 { "ON".into() } else { "OFF".into() }
        }
        id if id.starts_with("preset-") => "".into(),
        _ => v.to_string(),
    }
}

/// A typed value for a setting.
pub fn parse(id: &str, s: &str) -> Option<i32> {
    let t = s.trim().to_ascii_lowercase();
    match id {
        "mix" => {
            let num: String = t.chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+')).collect();
            let x: f32 = num.parse().ok()?;
            Some((x.clamp(0.0, 100.0) / 100.0 * 128.0).round() as i32)
        }
        id if id.starts_with("cell-") => {
            if t == "on" || t == "1" || t == "true" { Some(1) }
            else if t == "off" || t == "0" || t == "false" { Some(0) }
            else { None }
        }
        _ => None,
    }
}

/// The 4 factory presets as patterns.
pub fn preset_pattern(i: usize) -> Pattern {
    let mut pat = Pattern::default();
    pat.mix = 1.0;
    match i {
        0 => {
            // Preset 1: Stutter on steps 1, 5, 9, 13; Gate on 2, 6, 10, 14
            for s in [0, 4, 8, 12] { pat.set(STUTTER, s, true); }
            for s in [1, 5, 9, 13] { pat.set(GATE, s, true); }
        }
        1 => {
            // Preset 2: Reverse on 3, 7, 11, 15; Tape stop on 4, 8, 12, 16
            for s in [2, 6, 10, 14] { pat.set(REVERSE, s, true); }
            for s in [3, 7, 11, 15] { pat.set(TAPE, s, true); }
        }
        2 => {
            // Preset 3: Half-time on 1, 9; Low-pass on 5, 13; Gate on 3, 7, 11, 15
            for s in [0, 8] { pat.set(HALF, s, true); }
            for s in [4, 12] { pat.set(LOWPASS, s, true); }
            for s in [2, 6, 10, 14] { pat.set(GATE, s, true); }
        }
        3 => {
            // Preset 4: All effects on alternating steps
            for step in 0..STEPS {
                let row = step % ROWS;
                pat.set(row, step, true);
            }
        }
        _ => {}
    }
    pat
}