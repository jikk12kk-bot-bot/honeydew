//! MCP's activity (0.0.32): every call an assistant makes, reads too, as one line each — its date and time, the tool,
//! what it was asked in short, how it ended and how long it took.
//!
//! - SETTINGS' `Recent activity` shows the last [`SHOWN`] calls, newest first, a call still running included.
//! - Every call that ends is added to [`LOG_FILE`] in the user folder, beside `MCP Instructions.txt`; past
//!   [`LOG_MAX`] bytes its older half goes.
//! - With `Agent activity alerts` on, a thin strip under the transport bar names the call running, or the last one for
//!   [`ALERT_SECS`] after it ends ([`HoneydewApp::agent_alert`]).

use std::collections::VecDeque;
use std::io::Write;
use std::time::Instant;

use eframe::egui;
use serde_json::Value;

use crate::app::HoneydewApp;
use crate::metrics::{FontSize, Metrics};

/// The calls SETTINGS lists.
pub(super) const SHOWN: usize = 20;
/// The log file, in the user folder.
pub const LOG_FILE: &str = "MCP activity.log";
/// The log file's most bytes: past it, the older half is cut.
const LOG_MAX: u64 = 1 << 20;
/// How long the strip stays after a call ends, in seconds.
const ALERT_SECS: f32 = 3.0;
/// The most characters of a call's arguments and of its outcome a line keeps.
const ARGS_CHARS: usize = 90;
const OUTCOME_CHARS: usize = 140;

/// One call.
struct Call {
    /// When it started: local date and time, `YYYY-MM-DD HH:MM:SS`.
    at: String,
    action: String,
    args: String,
    started: Instant,
    /// How it ended (`Ok` with what was done, or the error) and when; `None` while it runs.
    end: Option<(Result<String, String>, Instant)>,
}

/// The calls lately, newest last ([`SHOWN`] at most), and the next id.
#[derive(Default)]
pub(in crate::app) struct Activity {
    calls: VecDeque<(u64, Call)>,
    next: u64,
}

impl Activity {
    /// A call of `action` with `args` starts now: its id, for [`Self::end`].
    pub(super) fn start(&mut self, action: &str, args: &Value) -> u64 {
        let id = self.next;
        self.next += 1;
        self.calls.push_back((
            id,
            Call {
                at: local_now(),
                action: action.to_owned(),
                args: summary(args),
                started: Instant::now(),
                end: None,
            },
        ));
        while self.calls.len() > SHOWN {
            self.calls.pop_front();
        }
        id
    }

    /// Call `id` ended with `outcome`: noted, and written to the log in `user` (the user folder on disk).
    pub(super) fn end(
        &mut self,
        id: u64,
        outcome: Result<String, String>,
        user: Option<&std::path::Path>,
    ) {
        let Some((_, call)) = self.calls.iter_mut().find(|(at, _)| *at == id) else {
            return;
        };
        call.end = Some((outcome, Instant::now()));
        if let Some(user) = user {
            append(&user.join(LOG_FILE), &line(call));
        }
    }

    /// The app closes: the calls still running are logged as unfinished.
    pub(in crate::app) fn close(&mut self, user: Option<&std::path::Path>) {
        let Some(user) = user else {
            return;
        };
        for (_, call) in self.calls.iter().filter(|(_, c)| c.end.is_none()) {
            let took = seconds(call.started.elapsed().as_secs_f64());
            let head = line(call);
            let head = head.split(" · running").next().unwrap_or_default();
            append(
                &user.join(LOG_FILE),
                &format!("{head} · unfinished (the app closed) · {took}"),
            );
        }
    }

    /// SETTINGS' lines, newest first.
    pub(super) fn lines(&self) -> Vec<String> {
        self.calls
            .iter()
            .rev()
            .map(|(_, call)| line(call))
            .collect()
    }

    /// The strip's text: the newest call running, else the last one ended within [`ALERT_SECS`]; and how long until it
    /// goes (`None` while one runs).
    fn alert(&self) -> Option<(String, Option<f32>)> {
        let (_, call) = (self.calls.iter().rev())
            .find(|(_, c)| c.end.is_none())
            .or_else(|| self.calls.back())?;
        let what = gerund(&call.action);
        match &call.end {
            None => Some((format!("Agent · {what}…"), None)),
            Some((outcome, at)) => {
                let left = ALERT_SECS - at.elapsed().as_secs_f32();
                let how = match outcome {
                    Ok(_) => "done".to_owned(),
                    Err(e) => format!("failed: {}", cut(e, 60)),
                };
                (left > 0.0).then(|| (format!("Agent · {what} · {how}"), Some(left)))
            }
        }
    }
}

/// A call's line: `2026-12-13 09:16:03  analyze_audio (channel_id=3, bars=8) · ok: … · 1.2 s`.
fn line(call: &Call) -> String {
    let args = match call.args.as_str() {
        "" => String::new(),
        args => format!(" ({args})"),
    };
    let tail = match &call.end {
        None => format!("running… {}", seconds(call.started.elapsed().as_secs_f64())),
        Some((outcome, at)) => {
            let took = seconds(at.duration_since(call.started).as_secs_f64());
            match outcome {
                Ok(done) if done.is_empty() => format!("ok · {took}"),
                Ok(done) => format!("ok: {} · {took}", cut(done, OUTCOME_CHARS)),
                Err(e) => format!("error: {} · {took}", cut(e, OUTCOME_CHARS)),
            }
        }
    };
    format!("{}  {}{args} · {tail}", call.at, call.action)
}

fn seconds(s: f64) -> String {
    if s < 1.0 {
        format!("{} ms", (s * 1000.0).round() as u64)
    } else {
        format!("{s:.1} s")
    }
}

/// `text`'s first `n` characters, `…` after a cut.
fn cut(text: &str, n: usize) -> String {
    let text = text.replace('\n', " ");
    match text.char_indices().nth(n) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

/// A call's arguments in short: `key=value` for each plain value, `key=[n]` for a list, `key={…}` for an object.
fn summary(args: &Value) -> String {
    let Some(map) = args.as_object() else {
        return String::new();
    };
    let parts: Vec<String> = map
        .iter()
        .map(|(key, value)| match value {
            Value::Array(items) => format!("{key}=[{}]", items.len()),
            Value::Object(_) => format!("{key}={{…}}"),
            Value::String(s) => format!("{key}={}", cut(s, 30)),
            other => format!("{key}={other}"),
        })
        .collect();
    cut(&parts.join(", "), ARGS_CHARS)
}

/// A tool's name as what the assistant is doing: `analyze_audio` → `analyzing audio`.
fn gerund(action: &str) -> String {
    let (verb, rest) = action.split_once('_').unwrap_or((action, ""));
    let verb = match verb {
        "get" | "list" | "song" | "read" | "find" => "reading",
        "add" => "adding",
        "set" => "setting",
        "edit" => "editing",
        "delete" | "remove" => "removing",
        "move" => "moving",
        "analyze" => "analyzing",
        "export" => "exporting",
        "create" | "new" => "creating",
        "save" => "saving",
        "open" => "opening",
        "play" => "playing",
        "stop" => "stopping",
        "seek" => "seeking",
        "undo" => "undoing",
        "redo" => "redoing",
        "revert" => "reverting",
        "clone" => "cloning",
        "replace" => "replacing",
        "load" => "loading",
        "render" => "rendering",
        "mute" => "muting",
        "solo" => "soloing",
        "rename" => "renaming",
        "draw" => "drawing",
        "generate" => "generating",
        other => other,
    };
    let rest = rest.replace('_', " ");
    match (verb, rest.as_str()) {
        ("reading", "") if action == "song" => "reading the song".to_owned(),
        (verb, "") => verb.to_owned(),
        (verb, rest) => format!("{verb} {rest}"),
    }
}

/// Appends `line` to the log at `path`, cutting its older half once it is past [`LOG_MAX`]. Errors are ignored: the
/// log is a convenience.
fn append(path: &std::path::Path, line: &str) {
    if cfg!(test) {
        return;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > LOG_MAX)
        && let Ok(text) = std::fs::read_to_string(path)
    {
        let half = text.len() / 2;
        let from = text[half..]
            .find('\n')
            .map_or(text.len(), |at| half + at + 1);
        let _ = std::fs::write(path, &text[from..]);
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path);
    if let Ok(mut file) = file {
        let _ = writeln!(file, "{line}");
    }
}

/// Now as local date and time, `YYYY-MM-DD HH:MM:SS` (UTC where the platform gives no time zone).
fn local_now() -> String {
    let secs = crate::project_files::now_secs();
    crate::ui::main_menu::meta_time(secs + utc_offset(secs))
}

/// The local time zone's offset from UTC at `secs`, in seconds.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn utc_offset(secs: i64) -> i64 {
    let t = secs as libc::time_t;
    // SAFETY: `localtime_r` writes only the `tm` it is given, and reads the time zone.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            0
        } else {
            // A `c_long`: 32 bits on 32-bit Android.
            #[allow(clippy::useless_conversion)]
            i64::from(tm.tm_gmtoff)
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn utc_offset(_secs: i64) -> i64 {
    0
}

impl HoneydewApp {
    /// After the screens, each frame: with `Agent activity alerts` on, the strip under the transport bar
    /// ([`Activity::alert`]), in the theme's menu colours, at its left.
    pub(in crate::app) fn agent_alert(&mut self, ctx: &egui::Context, m: &Metrics) {
        if !self.settings.mcp_activity_alerts {
            return;
        }
        let Some((text, left)) = self.control_state.activity.alert() else {
            return;
        };
        match left {
            Some(left) => ctx.request_repaint_after(std::time::Duration::from_secs_f32(left)),
            None => ctx.request_repaint_after(std::time::Duration::from_millis(250)),
        }
        let transport = ctx
            .data(|d| d.get_temp::<egui::Rect>(egui::Id::new(TRANSPORT_KEY)))
            .unwrap_or_else(|| ctx.content_rect());
        let colors = &self.theme.colors;
        let fade = left.map_or(1.0, |l| (l / 0.5).clamp(0.0, 1.0));
        let fill = colors.menu_fill.to_color32().gamma_multiply(0.92 * fade);
        let ink = colors.text.to_color32().gamma_multiply(fade);
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("agent alert"),
        ));
        let font = m.font_id(FontSize::Pt10);
        let galley = painter.layout_no_wrap(text, font, ink);
        let pad = egui::vec2(m.u(0.4), m.u(0.15));
        let width = (galley.size().x + 2.0 * pad.x).min(transport.width());
        let height = galley.size().y + 2.0 * pad.y;
        // Above the bar when nothing is under it (the keyboard panel hidden).
        let top = match transport.bottom() + height > ctx.content_rect().bottom() {
            true => transport.top() - height,
            false => transport.bottom(),
        };
        let rect =
            egui::Rect::from_min_size(egui::pos2(transport.left(), top), egui::vec2(width, height));
        painter.rect_filled(rect, 0.0, fill);
        let clip = painter.with_clip_rect(rect);
        clip.galley(rect.min + pad, galley, ink);
    }
}

/// The temp-data key the frame keeps the transport bar's rect under, for [`HoneydewApp::agent_alert`].
pub const TRANSPORT_KEY: &str = "agent alert transport";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_line_has_the_time_the_tool_its_args_and_how_it_ended() {
        let mut activity = Activity::default();
        let id = activity.start(
            "analyze_audio",
            &json!({"channel_id": 3, "bars": 8, "points": [1, 2]}),
        );
        assert!(
            activity.lines()[0]
                .contains("analyze_audio (bars=8, channel_id=3, points=[2]) · running")
        );
        activity.end(id, Ok("measured".into()), None);
        let line = &activity.lines()[0];
        assert!(line.contains("· ok: measured ·"), "{line}");
        // `YYYY-MM-DD HH:MM:SS` first.
        assert_eq!(line.as_bytes()[4], b'-');
        assert_eq!(line.as_bytes()[13], b':');
        assert_eq!(gerund("analyze_audio"), "analyzing audio");
        assert_eq!(gerund("get_song"), "reading song");
        for n in 0..30 {
            activity.start(&format!("t{n}"), &json!({}));
        }
        assert_eq!(activity.lines().len(), SHOWN);
    }
}
