//! Opt-in control for music assistants (MCP). Socket work never touches the song: commands are validated and applied
//! on the egui thread through the app's edit funnel ([`edits`]).
//!
//! One listener speaks two protocols, told apart by the first byte:
//! - **MCP over Streamable HTTP** (our own addition: the app is the MCP server itself, on the phones too): `POST /mcp`
//!   with a JSON-RPC 2.0 message (or a batch), authenticated with `Authorization: Bearer <token>` (or `?token=`, which
//!   the Settings QR code carries). The answers are plain JSON (no event stream); `GET` is 405, as the spec allows. A
//!   browser's `Origin` is let in only from this device (localhost), against DNS rebinding.
//! - **The raw JSON requests** of the desktop's Python MCP adapter (`tools/honeydew-mcp`): `{"token": …, "action": …}`,
//!   the connection's write side closed, one JSON answer. `"action": "mcp"` carries a whole JSON-RPC message, so the
//!   adapter forwards MCP as it is and lists the tools the app has.
//!
//! It listens on 127.0.0.1 (this device), or with `Allow over Wi-Fi` on every network (plain HTTP: SETTINGS warns).
//! Each connection is served on its own thread, a few at once.
//!
//! A request waits for the next frame. No frame runs while the app is in the background (Android stops drawing it, an
//! assistant in another app on the phone being the usual case), so a request still waiting after a moment is answered
//! on the control thread itself ([`background`]), under the lock every frame holds ([`frame_lock`]): the app is used
//! by one thread at a time.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::{Value, json};

use super::HoneydewApp;

pub mod activity;
mod edits;

const MAX_REQUEST: u64 = 8 * 1024 * 1024;
/// An HTTP request's head, at most.
const MAX_HEAD: usize = 16 * 1024;
/// Connections served at once; more wait in the listen queue.
const MAX_CONNECTIONS: usize = 8;
/// The most a whole request may take to arrive (its head and body): a client that sends a byte now and then cannot
/// hold a connection longer, nor all of them.
const REQUEST_TIME: Duration = Duration::from_secs(10);
/// How long the app has to take a request: past it the client is told it failed, and it never runs.
const ANSWER_TIME: Duration = Duration::from_secs(3);
/// How long a request the app took has to finish (a long edit, a whole arrangement).
const FINISH_TIME: Duration = Duration::from_secs(15);
/// How long `analyze_audio` has to finish: it renders a slice each frame, the app drawing on (0.0.32).
const ANALYZE_TIME: Duration = Duration::from_secs(180);
/// A client counts in SETTINGS' `Status` this long after its last request.
const CLIENT_TIME_MS: u64 = 5 * 60 * 1000;
/// The MCP protocol versions answered as asked, newest first; any other gets the newest.
const PROTOCOLS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The user's own instructions for assistants: a text file in the user folder, beside `My Songs`.
pub const INSTRUCTIONS_FILE: &str = "MCP Instructions.txt";
/// The most of [`INSTRUCTIONS_FILE`] that is read; the rest is left out.
const MAX_INSTRUCTIONS: u64 = 64 * 1024;
/// [`INSTRUCTIONS_FILE`]'s first lines: notes for the user (lines starting with `#` are never sent).
const INSTRUCTIONS_HEAD: &str = "\
# Honeydew's instructions for AI assistants (MCP). Edit them as you like: an assistant reads them each time it
# connects, no restart needed. Lines starting with # are notes for you and are not sent. Honeydew adds its own guide
# to its tools after this text, so you only need to describe how the assistant should work.
# Settings, MCP, Restore default instructions puts the original text back.

";
/// How an assistant should work, as [`INSTRUCTIONS_FILE`] holds it at first and when it is missing, empty or
/// unreadable.
const PRODUCER: &str = "\
You are a creative, professional music producer working inside Honeydew, a phone DAW.

Workflow: understand the request (genre, mood, tempo, length; ask one short question only if it is truly unclear),
read get_song, make a brief plan, then build in passes (song settings; drums, bass, chords, lead, effects; sounds;
mix; automation) and finish with a short summary of what you made and what the user could try next.

Craft: write in 4- or 8-bar phrases with variation and contrast between sections; pick tempos that suit the genre;
keep the bass low and simple, chords in the middle, the lead above them; give notes varied velocities and lengths so
they feel played, not pasted; respect the song's key and scale.

Sound and mix: pick or build sounds that fit, leave headroom, share one reverb on an effect channel through sends
instead of a reverb on every track, and use sidechain ducking where the kick needs room.

Be honest: never delete, open or replace things unless asked, keep edits undoable, and if a call fails read the
error, fix it and retry once before telling the user.
";
/// Honeydew's guide to its tools, always after the user's instructions.
const TOOL_GUIDE: &str = "Read get_song before edits; channels, modules and clips are named by their IDs. \
Notes: apply_arrangement adds or replaces clips (one undo step, up to 256 bars); get_clip reads one, edit_notes edits \
its notes (pan, slide, a drum hit's pitch and repeat too; a slide note starts no sound of its own: the note already \
sounding glides to its key over its length, so overlap it with a held note), edit_clip moves, duplicates, resizes, offsets or mutes it, \
split_clip slices it, delete_clip removes it; add_automation draws automation (channel, send, module, drum pad or \
tempo), edit_automation edits its points, delete_automation_track removes a track. set_song sets title, tempo, time \
signature, key, scale, loop and the sections (named parts on the ruler); edit_channel renames, recolours and reorders channels. undo and redo are Honeydew's \
own Undo and Redo buttons. Drums: get_drum_pads, list_samples and edit_drum_pads add, clone, remove, move and set \
pads. Files: save_song, list_songs, open_song, new_song, export_song (audio, video, MIDI, archives) and save_preset \
(a module, rack or drum kit), only while the user allows files; opening or starting a song and replacing a preset \
ask the user first, and so do unsaved changes and a file that is there. \
Sound design: list_modules shows what a rack can take; add_module, remove_module and move_module build a channel's \
rack (the signal runs top to bottom: note effects, the instrument, then effects; a drum pad has its own rack too), so \
you can make your own synth or effect chain; get_module_params then set_module_params dial each module in, by \
parameter name or index (Mix, Post Gain and Wet Pan too; a parameter's \"controls\" says what it does where its name \
does not, as MultiFX's Axis X and Axis Y, whose meaning follows its FX Kind); list_presets and load_preset load presets, samples, \
SoundFonts and drum kits; set_sidechain keys a Modulator or Ducker from another channel or a drum pad. Mixing: \
get_mixer, set_mixer, and set_routing for sends to effect channels (a shared reverb) and the master. create_channel \
makes a synth, Drums or Effect channel; channel 0 is the master, whose rack takes effects. Racks, knobs, presets and \
mixer moves are not on Honeydew's undo: revert_sound_edit takes back your last one, unless the user changed it since. \
The user may turn edits off. Everything works while Honeydew is in the background too, exports included. play, stop and seek drive the transport. You cannot hear the result: analyze_audio measures it (loudness, low end, \
tone, tails, stereo, onsets, a spectrogram) for a section, a channel, a note or pad, or a sample; still do not claim \
to have auditioned it; ask the user to listen and give feedback.";

/// [`Request::state`]: the client waits.
const WAITING: u8 = 0;
/// The app took it: it runs, and is answered.
const TAKEN: u8 = 1;
/// The client was told it failed: it must not run.
const GIVEN_UP: u8 = 2;

struct Request {
    value: Value,
    reply: Sender<Value>,
    /// [`WAITING`], [`TAKEN`] or [`GIVEN_UP`], so that a request answered as failed never runs after all (a client
    /// retrying it would have it twice).
    state: Arc<AtomicU8>,
}

impl Request {
    /// Takes the request for the app: `false` once its client was told it failed.
    fn take(&self) -> bool {
        (self.state)
            .compare_exchange(WAITING, TAKEN, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

/// When the last request came, ms after [`START`] (0: none yet), for SETTINGS' `Status`.
static LAST_REQUEST: AtomicU64 = AtomicU64::new(0);
/// The clients that sent a request lately: their address and when, ms after [`START`].
static CLIENTS: Mutex<Vec<(IpAddr, u64)>> = Mutex::new(Vec::new());

/// An authenticated request from `peer` came in.
fn note_request(peer: Option<IpAddr>) {
    let now = now_ms().max(1);
    LAST_REQUEST.store(now, Ordering::Release);
    let mut clients = CLIENTS.lock().unwrap_or_else(PoisonError::into_inner);
    clients.retain(|&(ip, at)| Some(ip) != peer && now - at < CLIENT_TIME_MS);
    if let Some(ip) = peer {
        clients.push((ip, now));
    }
}

/// `Status`'s activity: the clients seen lately and the last request, or nothing before the first.
fn activity() -> Option<String> {
    let last = LAST_REQUEST.load(Ordering::Acquire);
    if last == 0 {
        return None;
    }
    let now = now_ms();
    let clients = CLIENTS.lock().unwrap_or_else(PoisonError::into_inner);
    let n = clients
        .iter()
        .filter(|&&(_, at)| now - at < CLIENT_TIME_MS)
        .count();
    let clients = match n {
        1 => "1 client".to_owned(),
        n => format!("{n} clients"),
    };
    let ago = now.saturating_sub(last) / 1000;
    let ago = match ago {
        0..=59 => format!("{ago} s ago"),
        60..=3599 => format!("{} min ago", ago / 60),
        _ => format!("{} h ago", ago / 3600),
    };
    Some(format!("{clients} · last request {ago}"))
}

/// The app, for [`background`]: set by every frame while the bridge runs, cleared on exit. Every frame holds the lock
/// for its whole length.
static APP: Mutex<Option<AppPtr>> = Mutex::new(None);
/// When the last frame ended, ms after [`START`].
static LAST_FRAME: AtomicU64 = AtomicU64::new(0);
static START: OnceLock<Instant> = OnceLock::new();
/// A request unanswered this long with no frame since is answered in the background.
const NO_FRAMES: Duration = Duration::from_millis(400);

struct AppPtr(*mut HoneydewApp);

// SAFETY: dereferenced only under `APP`'s lock, which a frame holds while it runs, and never after `forget_app` (on
// exit): one thread at a time uses the app, as if it moved to it and back.
unsafe impl Send for AppPtr {}

fn now_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Held for a frame's length ([`frame_lock`]); notes its end.
pub(super) struct FrameGuard(#[allow(dead_code)] MutexGuard<'static, Option<AppPtr>>);

impl Drop for FrameGuard {
    fn drop(&mut self) {
        LAST_FRAME.store(now_ms(), Ordering::Release);
    }
}

/// At a frame's start: holds the app away from [`background`] until the frame ends, and keeps where it is for it.
pub(super) fn frame_lock(app: &mut HoneydewApp) -> FrameGuard {
    let mut held = APP.lock().unwrap_or_else(PoisonError::into_inner);
    // Android's background notification reaches the app this way too ([`stop_in_background`]).
    let kept = app.control.is_some() || cfg!(target_os = "android");
    *held = kept.then_some(AppPtr(app));
    FrameGuard(held)
}

/// On exit, before the app goes: [`background`] never reaches it again.
pub(super) fn forget_app() {
    *APP.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// No frame runs: the requests waiting are answered here, on the control thread, unless a frame has started.
fn background() {
    let held = match APP.try_lock() {
        Ok(held) => held,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    if let Some(app) = held.as_ref() {
        // SAFETY: under the lock no frame runs (each holds it), and the app is alive (`forget_app` clears it on exit,
        // under the lock).
        unsafe { (*app.0).control_background() };
    }
}

/// Android: an export that rendered on a thread while the app is away is written once it is over, without waiting
/// for the user to come back: shortly after its thread ends, unless frames run (they write it themselves).
#[cfg(target_os = "android")]
pub(super) fn finish_away_export(ctx: egui::Context) {
    std::thread::spawn(move || {
        // The render thread hands its job back as it ends.
        std::thread::sleep(Duration::from_millis(250));
        let idle = now_ms().saturating_sub(LAST_FRAME.load(Ordering::Acquire));
        if idle < NO_FRAMES.as_millis() as u64 {
            return;
        }
        let held = match APP.try_lock() {
            Ok(held) => held,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        if let Some(app) = held.as_ref() {
            // SAFETY: as in [`background`].
            unsafe { (*app.0).export_away_done(&ctx) };
        }
    });
}

/// Android's background notification's Stop, on Java's thread: the transport stops at once, as a frame would
/// ([`HoneydewApp::notification_stop`]); while a frame runs, that frame stops it at its start instead.
#[cfg(target_os = "android")]
pub fn stop_in_background() {
    let held = match APP.try_lock() {
        Ok(held) => held,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    if let Some(app) = held.as_ref() {
        // SAFETY: as in [`background`].
        unsafe { (*app.0).notification_stop() };
    }
}

/// Where [`INSTRUCTIONS_FILE`] is (the user folder's, on disk), for the connections' threads; `None`: the built-in
/// text only.
static INSTRUCTIONS_AT: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// Notes the user folder (`user`, each frame while MCP runs) and, the first time it is seen, writes
/// [`INSTRUCTIONS_FILE`] there when it is missing, never over the user's.
fn note_instructions(user: Option<&std::path::Path>) {
    let path = user.map(|u| u.join(INSTRUCTIONS_FILE));
    let mut held = INSTRUCTIONS_AT
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if *held == path {
        return;
    }
    if let Some(path) = &path {
        let written = std::fs::File::create_new(path)
            .and_then(|mut f| f.write_all(default_instructions().as_bytes()));
        if let Err(e) = written
            && e.kind() != ErrorKind::AlreadyExists
        {
            eprintln!("{} not written: {e}", path.display());
        }
    }
    *held = path;
}

/// [`INSTRUCTIONS_FILE`]'s text at first, and after `Restore default instructions`.
fn default_instructions() -> String {
    format!("{INSTRUCTIONS_HEAD}{PRODUCER}")
}

/// SETTINGS' `Restore default instructions`: [`INSTRUCTIONS_FILE`] in the user folder `user` holds the built-in text
/// again.
pub fn restore_instructions(user: &std::path::Path) -> std::io::Result<()> {
    let path = user.join(INSTRUCTIONS_FILE);
    crate::project_files::write_atomic(&path, default_instructions().as_bytes())
}

/// The user's instructions in `text`: without the `#` note lines, trimmed; `None` when nothing is left.
fn own_instructions(text: &str) -> Option<String> {
    let lines: Vec<&str> = (text.lines())
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect();
    let text = lines.join("\n");
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// What `initialize` tells an assistant: the user's instructions ([`INSTRUCTIONS_FILE`], read fresh, at most
/// [`MAX_INSTRUCTIONS`]; the built-in ones without it), then the tool guide.
fn instructions() -> String {
    let path = (INSTRUCTIONS_AT
        .lock()
        .unwrap_or_else(PoisonError::into_inner))
    .clone();
    let read = path.and_then(|path| {
        let mut bytes = Vec::new();
        let file = std::fs::File::open(path).ok()?;
        file.take(MAX_INSTRUCTIONS).read_to_end(&mut bytes).ok()?;
        own_instructions(&String::from_utf8_lossy(&bytes))
    });
    let own = read.unwrap_or_else(|| own_instructions(PRODUCER).unwrap_or_default());
    format!("{own}\n\n{TOOL_GUIDE}")
}

/// What the app keeps for MCP besides the bridge.
#[derive(Default)]
pub(super) struct State {
    /// SETTINGS' `Status`: where the bridge listens, or why it does not.
    status: String,
    /// The sound edits MCP made, oldest first, for `revert_sound_edit` ([`edits::SoundStep`]).
    sound: Vec<edits::SoundStep>,
    /// The assistant's calls lately: SETTINGS' `Recent activity`, the log file and the alert strip.
    pub(super) activity: activity::Activity,
    /// The `analyze_audio` call rendering, a slice each frame (0.0.32).
    analysis: Option<edits::analyze::Analysis>,
}

pub(super) struct Bridge {
    requests: Receiver<Request>,
    shutdown: Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// For an undo, which ends a drag as the app's own does.
    ctx: egui::Context,
}

/// One connection being served ([`MAX_CONNECTIONS`]); counted down when its thread ends, or never starts.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(active: &Arc<AtomicUsize>) -> Self {
        active.fetch_add(1, Ordering::AcqRel);
        Self(Arc::clone(active))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Bridge {
    /// The app's egui context, for work done off the frames ([`HoneydewApp::control_background`]).
    #[cfg(target_os = "android")]
    pub(super) fn ctx(&self) -> egui::Context {
        self.ctx.clone()
    }

    /// Listens on `port` (every network with `wifi`, else this device only) with `token` (at least 24 characters).
    /// The error is SETTINGS' `Status`: why it could not start.
    fn start(ctx: egui::Context, port: u16, wifi: bool, token: &str) -> Result<Self, String> {
        if token.is_empty() {
            return Err("No token: tap Generate".into());
        }
        if token.chars().count() < 24 {
            return Err("Token too short: 24+ characters".into());
        }
        let host = if wifi { "0.0.0.0" } else { "127.0.0.1" };
        let listener = TcpListener::bind((host, port)).map_err(|err| match err.kind() {
            ErrorKind::AddrInUse => format!("Port {port} is in use by another app"),
            ErrorKind::PermissionDenied => format!("Port {port} is not allowed here"),
            ErrorKind::AddrNotAvailable => "No network address to listen on".to_owned(),
            _ => format!("Cannot listen on port {port}: {err}"),
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|err| format!("Cannot listen: {err}"))?;
        let (tx, requests) = mpsc::channel();
        let (shutdown, stop) = mpsc::channel::<()>();
        let token: Arc<str> = Arc::from(token);
        let active = Arc::new(AtomicUsize::new(0));
        let thread_ctx = ctx.clone();
        let thread = std::thread::Builder::new()
            .name("honeydew-control".into())
            .spawn(move || {
                loop {
                    if !matches!(stop.try_recv(), Err(TryRecvError::Empty)) {
                        break;
                    }
                    if active.load(Ordering::Acquire) >= MAX_CONNECTIONS {
                        std::thread::sleep(Duration::from_millis(25));
                        continue;
                    }
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let slot = Slot::take(&active);
                            let (token, tx, ctx) =
                                (Arc::clone(&token), tx.clone(), thread_ctx.clone());
                            // A thread that does not start drops its slot and the stream (closed).
                            let _ = std::thread::Builder::new()
                                .name("honeydew-mcp".into())
                                .spawn(move || {
                                    let _slot = slot;
                                    serve_stream(stream, &token, &tx, &ctx, wifi);
                                });
                        }
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        // A connection reset before it was taken, or no descriptor left for a while.
                        Err(_) => std::thread::sleep(Duration::from_millis(100)),
                    }
                }
            })
            .map_err(|err| format!("Cannot start: {err}"))?;
        eprintln!("Honeydew control enabled on {host}:{port}");
        Ok(Self {
            requests,
            shutdown,
            thread: Some(thread),
            ctx,
        })
    }

    fn drain(&self) -> Vec<Request> {
        self.requests.try_iter().take(32).collect()
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.shutdown.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl HoneydewApp {
    /// (Re)starts the bridge as the settings say, and notes SETTINGS' `Status`. The token typed or generated in
    /// SETTINGS is the one; without one, `HONEYDEW_CONTROL_TOKEN` (the old startup flow).
    pub(super) fn start_control(&mut self, ctx: &egui::Context) {
        // The old listener goes first: it frees the port.
        self.control = None;
        let s = &self.settings;
        if !s.mcp_enabled {
            self.control_state.status = "Disabled".into();
            return;
        }
        let token = match s.mcp_token.as_str() {
            "" => std::env::var("HONEYDEW_CONTROL_TOKEN").unwrap_or_default(),
            token => token.to_owned(),
        };
        match Bridge::start(ctx.clone(), s.mcp_port, s.mcp_wifi, &token) {
            Ok(bridge) => {
                let on = if s.mcp_wifi { "Wi-Fi" } else { "this device" };
                self.control_state.status = format!("Listening on {on}");
                self.control = Some(bridge);
            }
            Err(why) => {
                eprintln!("Honeydew control disabled: {why}");
                self.control_state.status = why;
            }
        }
    }

    /// SETTINGS' `Status` ([`Self::start_control`]), with the clients and the last request while it listens.
    pub(super) fn control_status(&self) -> String {
        if !self.settings.mcp_enabled {
            return "Disabled".into();
        }
        let status = &self.control_state.status;
        match activity().filter(|_| self.control.is_some()) {
            Some(activity) => format!("{status} · {activity}"),
            None => status.clone(),
        }
    }

    /// SETTINGS' `Recent activity`: what the assistant did lately, newest first.
    pub(super) fn control_activity(&self) -> Vec<String> {
        self.control_state.activity.lines()
    }

    /// The song was replaced (opened, new, a version restored): no sound edit of the old one can be taken back.
    pub(super) fn control_song_replaced(&mut self) {
        self.control_state.sound.clear();
    }
}

/// The address an MCP client connects to: `http://<this device's address on the network, or 127.0.0.1>:<port>/mcp`.
pub fn mcp_url(port: u16, wifi: bool) -> String {
    let host = wifi
        .then(lan_address)
        .flatten()
        .unwrap_or_else(|| "127.0.0.1".to_owned());
    format!("http://{host}:{port}/mcp")
}

/// This device's address on its network: the one a route out would leave from (a UDP "connect" sends nothing).
pub fn lan_address() -> Option<String> {
    let socket = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("8.8.8.8", 80)).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then(|| ip.to_string())
}

/// Whether `given` is `token`, in a time that does not tell how much of it matched (only its length).
fn same_token(given: &str, token: &str) -> bool {
    let (a, b) = (given.as_bytes(), token.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// A connection whose request must arrive by `until` ([`REQUEST_TIME`]): each read waits at most what is left.
struct Conn {
    stream: TcpStream,
    until: Instant,
    peer: Option<IpAddr>,
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        self.stream
            .set_read_timeout(Some(left.min(Duration::from_secs(5))))?;
        self.stream.read(buf)
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

/// One connection, on its own thread.
fn serve_stream(
    stream: TcpStream,
    token: &str,
    tx: &Sender<Request>,
    ctx: &egui::Context,
    wifi: bool,
) {
    // macOS and Windows hand the listener's non-blocking mode to the stream.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let peer = stream.peer_addr().ok().map(|a| a.ip());
    let mut conn = Conn {
        stream,
        until: Instant::now() + REQUEST_TIME,
        peer,
    };
    connection(&mut conn, token, tx, ctx, wifi);
    let _ = conn.flush();
}

/// One connection: an HTTP request (MCP), or a raw JSON one (the Python adapter).
fn connection(
    stream: &mut Conn,
    token: &str,
    tx: &Sender<Request>,
    ctx: &egui::Context,
    wifi: bool,
) {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    // The first bytes say which.
    match stream.read(&mut chunk) {
        Ok(n) if n > 0 => bytes.extend_from_slice(&chunk[..n]),
        _ => return,
    }
    let first = bytes.iter().find(|b| !b.is_ascii_whitespace()).copied();
    if first == Some(b'{') {
        let answer = serve(stream, bytes, token, tx, ctx);
        let _ = serde_json::to_writer(&mut *stream, &answer);
        return;
    }
    http(stream, bytes, token, tx, ctx, wifi);
}

/// The raw JSON request whose first bytes are `bytes`: read to its end, authenticated, and answered.
fn serve(
    stream: &mut Conn,
    mut bytes: Vec<u8>,
    token: &str,
    tx: &Sender<Request>,
    ctx: &egui::Context,
) -> Value {
    let left = (MAX_REQUEST + 1).saturating_sub(bytes.len() as u64);
    if Read::take(&mut *stream, left)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_REQUEST
    {
        return json!({"error": "request too large or incomplete"});
    }
    let Ok(mut value) = serde_json::from_slice::<Value>(&bytes) else {
        return json!({"error": "invalid JSON"});
    };
    let Some(provided) = value.get("token").and_then(Value::as_str) else {
        return json!({"error": "authentication required"});
    };
    if !same_token(provided, token) {
        return json!({"error": "authentication failed"});
    }
    value
        .as_object_mut()
        .expect("token was present")
        .remove("token");
    note_request(stream.peer);
    // A whole MCP message, which the Python adapter forwards: its JSON-RPC answer, or null for a notification.
    if value.get("action").and_then(Value::as_str) == Some("mcp") {
        let message = value.get("message").cloned().unwrap_or(Value::Null);
        return mcp_message(message, tx, ctx).unwrap_or(Value::Null);
    }
    // The tools as MCP lists them, and this app's version: the Python adapter lists these, not its own copy.
    if value.get("action").and_then(Value::as_str) == Some("tools") {
        return json!({"result": {"tools": tools(), "version": env!("CARGO_PKG_VERSION")}});
    }
    ask(value, tx, ctx)
}

/// `value` (an action) handed to the app, and its answer.
fn ask(value: Value, tx: &Sender<Request>, ctx: &egui::Context) -> Value {
    let analyze = value.get("action").and_then(Value::as_str) == Some("analyze_audio");
    let (reply, receive) = mpsc::channel();
    let state = Arc::new(AtomicU8::new(WAITING));
    let request = Request {
        value,
        reply,
        state: Arc::clone(&state),
    };
    if tx.send(request).is_err() {
        return json!({"error": "Honeydew closed"});
    }
    ctx.request_repaint();
    let deadline = Instant::now() + ANSWER_TIME;
    loop {
        match receive.recv_timeout(Duration::from_millis(100)) {
            Ok(answer) => return answer,
            Err(RecvTimeoutError::Disconnected) => return json!({"error": "Honeydew closed"}),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() >= deadline {
            break;
        }
        let idle = now_ms().saturating_sub(LAST_FRAME.load(Ordering::Acquire));
        if idle >= NO_FRAMES.as_millis() as u64 {
            background();
        }
    }
    // Not taken in time: it never runs, so the client may retry it.
    let given_up = state.compare_exchange(WAITING, GIVEN_UP, Ordering::AcqRel, Ordering::Acquire);
    if given_up.is_ok() {
        return json!({"error": "Honeydew did not respond in time; nothing was changed, so you may retry"});
    }
    // Taken just now: it runs, and its answer comes. One that runs over frames (`analyze_audio`) goes on without them
    // when the app leaves the screen.
    let finish = Instant::now() + if analyze { ANALYZE_TIME } else { FINISH_TIME };
    loop {
        match receive.recv_timeout(Duration::from_millis(100)) {
            Ok(answer) => return answer,
            Err(RecvTimeoutError::Disconnected) => return json!({"error": "Honeydew closed"}),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() >= finish {
            return json!({
                "error": "Honeydew is still working on it: read the song (get_song) before you retry"
            });
        }
        let idle = now_ms().saturating_sub(LAST_FRAME.load(Ordering::Acquire));
        if analyze && idle >= NO_FRAMES.as_millis() as u64 {
            background();
        }
    }
}

/// The host of an `Origin` or `Host` value's authority (`host`, `host:port`, `[v6]:port`), lower case.
fn host_name(authority: &str) -> String {
    let host = match authority.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host),
    };
    host.to_ascii_lowercase()
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// Whether a browser page from `origin` may call: only one on this device. A page anywhere else (a site whose name
/// was pointed at this device, DNS rebinding) is refused, as MCP asks.
fn origin_allowed(origin: &str) -> bool {
    let Some((_, rest)) = origin.split_once("://") else {
        return false;
    };
    is_loopback(&host_name(rest.split('/').next().unwrap_or_default()))
}

/// The body of a chunked request whose first bytes after the head are `buf`, at most [`MAX_REQUEST`]; else the HTTP
/// status to answer (400 malformed or cut short, 413 too large). Trailers are skipped.
fn read_chunked(stream: &mut impl Read, mut buf: Vec<u8>) -> Result<Vec<u8>, u16> {
    let mut chunk = [0u8; 4096];
    let mut more = |buf: &mut Vec<u8>| match stream.read(&mut chunk) {
        Ok(n) if n > 0 => {
            buf.extend_from_slice(&chunk[..n]);
            true
        }
        _ => false,
    };
    let (mut body, mut at) = (Vec::new(), 0usize);
    loop {
        let line_end = loop {
            if let Some(i) = buf[at..].windows(2).position(|w| w == b"\r\n") {
                break at + i;
            }
            if buf.len() - at > 1024 || !more(&mut buf) {
                return Err(400);
            }
        };
        let line = std::str::from_utf8(&buf[at..line_end]).map_err(|_| 400u16)?;
        let size = line.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size, 16).map_err(|_| 400u16)?;
        at = line_end + 2;
        if size == 0 {
            return Ok(body);
        }
        if (body.len() + size) as u64 > MAX_REQUEST {
            return Err(413);
        }
        while buf.len() < at + size + 2 {
            if !more(&mut buf) {
                return Err(400);
            }
        }
        body.extend_from_slice(&buf[at..at + size]);
        at += size + 2;
    }
}

/// An HTTP request whose first bytes are `bytes`: MCP's Streamable HTTP, JSON answers only.
fn http(
    stream: &mut Conn,
    mut bytes: Vec<u8>,
    token: &str,
    tx: &Sender<Request>,
    ctx: &egui::Context,
    wifi: bool,
) {
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        if bytes.len() > MAX_HEAD {
            return respond(stream, 431, "Request Header Fields Too Large", None, None);
        }
        match stream.read(&mut chunk) {
            Ok(n) if n > 0 => bytes.extend_from_slice(&chunk[..n]),
            _ => return,
        }
    };
    let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
    let mut start = head.split("\r\n").next().unwrap_or_default().split(' ');
    let (method, target) = (
        start.next().unwrap_or_default(),
        start.next().unwrap_or_default(),
    );
    let header = |name: &str| {
        head.split("\r\n").skip(1).find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_owned())
        })
    };
    let forbidden = |why: &str| Some(json!({"error": why}));
    // A browser page: from this device only. Native clients send no Origin.
    let origin = header("origin");
    if origin.as_deref().is_some_and(|o| !origin_allowed(o)) {
        let why = forbidden("origin not allowed");
        return respond(stream, 403, "Forbidden", why.as_ref(), None);
    }
    let cors = origin.as_deref();
    // Listening on this device alone, it answers only to this device's names.
    let host = header("host").map(|h| host_name(&h));
    if !wifi && host.as_deref().is_some_and(|h| !is_loopback(h)) {
        let why = forbidden("host not allowed");
        return respond(stream, 403, "Forbidden", why.as_ref(), cors);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/mcp" && path != "/" {
        return respond(stream, 404, "Not Found", None, cors);
    }
    match method {
        "OPTIONS" => return respond(stream, 204, "No Content", None, cors),
        "POST" => {}
        _ => return respond(stream, 405, "Method Not Allowed", None, cors),
    }
    let bearer = header("authorization").and_then(|v| {
        v.strip_prefix("Bearer ")
            .or_else(|| v.strip_prefix("bearer "))
            .map(|t| t.trim().to_owned())
    });
    let in_query = query
        .split('&')
        .find_map(|kv| kv.strip_prefix("token=").map(str::to_owned));
    if !bearer.or(in_query).is_some_and(|t| same_token(&t, token)) {
        let body = json!({"error": "authentication required"});
        return respond(stream, 401, "Unauthorized", Some(&body), cors);
    }
    note_request(stream.peer);
    if let Some(version) = header("mcp-protocol-version")
        && !PROTOCOLS.contains(&version.as_str())
    {
        let message = format!("Unsupported MCP-Protocol-Version: {version}");
        let error = json!({
            "jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": message}
        });
        return respond(stream, 400, "Bad Request", Some(&error), cors);
    }
    let chunked =
        header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if chunked {
        match read_chunked(stream, bytes[head_end..].to_vec()) {
            Ok(body) => body,
            Err(413) => return respond(stream, 413, "Payload Too Large", None, cors),
            Err(_) => return respond(stream, 400, "Bad Request", None, cors),
        }
    } else {
        let length: u64 = header("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if length > MAX_REQUEST {
            return respond(stream, 413, "Payload Too Large", None, cors);
        }
        let mut body = bytes[head_end..].to_vec();
        while (body.len() as u64) < length {
            match stream.read(&mut chunk) {
                Ok(n) if n > 0 => body.extend_from_slice(&chunk[..n]),
                _ => return,
            }
        }
        body.truncate(length as usize);
        body
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        let error = json!({
            "jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}
        });
        return respond(stream, 400, "Bad Request", Some(&error), cors);
    };
    match mcp_message(message, tx, ctx) {
        Some(answer) => respond(stream, 200, "OK", Some(&answer), cors),
        // Notifications and responses only.
        None => respond(stream, 202, "Accepted", None, cors),
    }
}

/// A JSON-RPC message or batch: the answer, `None` when nothing is answered (notifications, responses).
fn mcp_message(message: Value, tx: &Sender<Request>, ctx: &egui::Context) -> Option<Value> {
    match message {
        Value::Array(batch) => {
            let answers: Vec<Value> = batch.into_iter().filter_map(|m| rpc(m, tx, ctx)).collect();
            (!answers.is_empty()).then_some(Value::Array(answers))
        }
        one => rpc(one, tx, ctx),
    }
}

/// `cors`: the request's `Origin`, already allowed ([`origin_allowed`]), which may read the answer.
fn respond(stream: &mut Conn, code: u16, reason: &str, body: Option<&Value>, cors: Option<&str>) {
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let kind = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/json\r\n"
    };
    let cors = cors.map_or_else(String::new, |origin| {
        format!(
            "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n\
             Access-Control-Allow-Methods: POST, OPTIONS\r\n\
             Access-Control-Allow-Headers: authorization, content-type, accept, mcp-session-id, \
             mcp-protocol-version\r\n"
        )
    });
    let extra = match code {
        401 => "WWW-Authenticate: Bearer\r\n",
        405 => "Allow: POST, OPTIONS\r\n",
        _ => "",
    };
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\n{kind}Content-Length: {}\r\nConnection: close\r\n{cors}{extra}\r\n",
        body.len(),
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// One JSON-RPC message: its response, or `None` for a notification (or a response the client sent).
fn rpc(message: Value, tx: &Sender<Request>, ctx: &egui::Context) -> Option<Value> {
    let id = message.get("id").cloned()?;
    // A response the client sent: nothing to answer.
    let method = message.get("method")?.as_str()?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| PROTOCOLS.contains(v))
                .unwrap_or(PROTOCOLS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {
                    "name": "honeydew", "title": "Honeydew", "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": instructions(),
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !args.is_object() {
                return Some(rpc_error(id, -32602, "arguments must be an object"));
            }
            let Some(action) = tool_action(name, &args) else {
                return Some(rpc_error(id, -32602, &format!("Unknown tool: {name}")));
            };
            tool_result(ask(action, tx, ctx))
        }
        _ => return Some(rpc_error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// An app answer as a tool's result: its JSON as text, and as `structuredContent` when it is an object; an error as
/// the text of a result marked `isError` (the assistant reads it and can correct itself).
fn tool_result(response: Value) -> Value {
    if let Some(error) = response.get("error") {
        let text = error
            .as_str()
            .map_or_else(|| error.to_string(), str::to_owned);
        return json!({"content": [{"type": "text", "text": text}], "isError": true});
    }
    let mut result = response.get("result").cloned().unwrap_or(Value::Null);
    // `analyze_audio`'s spectrogram (0.0.31): an image of its own beside the text.
    let image = (result.as_object_mut()).and_then(|o| o.remove("_image"));
    let text = result.to_string();
    let mut content = vec![json!({"type": "text", "text": text})];
    if let Some(image) = image {
        let (data, mime) = (&image["data"], &image["mime"]);
        content.push(json!({"type": "image", "data": data, "mimeType": mime}));
    }
    let mut answer = json!({"content": content, "isError": false});
    if result.is_object() {
        answer["structuredContent"] = result;
    }
    answer
}

/// The app action an MCP tool call is. The first tools keep the actions older Python adapters send; the others are
/// `{"action": <tool>, "args": …}`.
fn tool_action(name: &str, args: &Value) -> Option<Value> {
    Some(match name {
        "get_song" => json!({"action": "song"}),
        "list_instruments" => json!({"action": "instruments"}),
        "get_instrument_params" => {
            json!({"action": "instrument_params", "channel_id": args.get("channel_id")})
        }
        "set_instrument_params" => json!({"action": "set_instrument_params", "edit": args}),
        "apply_arrangement" => json!({"action": "arrange", "arrangement": args}),
        "play" => json!({"action": "play"}),
        "stop" => json!({"action": "stop"}),
        "seek" => json!({"action": "seek", "bar": args.get("bar")}),
        "get_mixer" => json!({"action": "mixer"}),
        "set_mixer" => json!({"action": "set_mixer", "changes": args.get("changes")}),
        _ if tool_names().contains(&name) => json!({"action": name, "args": args}),
        _ => return None,
    })
}

/// The tools, as MCP lists them: `control/tools.json`, with their schemas and annotations.
fn tools() -> &'static Value {
    static TOOLS: OnceLock<Value> = OnceLock::new();
    TOOLS.get_or_init(|| {
        serde_json::from_str(include_str!("control/tools.json")).expect("the tools are JSON")
    })
}

fn tool_names() -> Vec<&'static str> {
    (tools().as_array().into_iter().flatten())
        .filter_map(|t| t.get("name")?.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_instructions_file_is_written_once_read_fresh_and_restored() {
        let dir =
            std::env::temp_dir().join(format!("honeydew-instructions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(INSTRUCTIONS_FILE);
        note_instructions(Some(&dir));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            default_instructions()
        );
        let built_in = instructions();
        assert!(built_in.starts_with("You are a creative"), "{built_in}");
        assert!(built_in.ends_with(TOOL_GUIDE) && !built_in.contains("# "));
        // Edited: read at the next connection, the notes left out, the tool guide still after it.
        std::fs::write(&path, "# a note\nMake lo-fi beats only.\n").unwrap();
        assert_eq!(
            instructions(),
            format!("Make lo-fi beats only.\n\n{TOOL_GUIDE}")
        );
        // Never written over when seen again; emptied, the built-in text.
        note_instructions(None);
        note_instructions(Some(&dir));
        assert!(std::fs::read_to_string(&path).unwrap().contains("lo-fi"));
        std::fs::write(&path, "# only notes\n\n").unwrap();
        assert_eq!(instructions(), built_in);
        restore_instructions(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            default_instructions()
        );
        note_instructions(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tools listed: `get_instrument_params` and `set_instrument_params` are only kept for older adapters.
    const TOOL_COUNT: usize = 46;

    #[test]
    fn every_tool_has_a_schema_annotations_and_an_action() {
        let names = tool_names();
        assert_eq!(names.len(), TOOL_COUNT);
        for tool in tools().as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
            assert!(tool["annotations"]["readOnlyHint"].is_boolean(), "{name}");
            assert!(
                tool["description"].as_str().is_some_and(|d| !d.is_empty()),
                "{name}"
            );
            assert!(tool_action(name, &json!({})).is_some(), "{name}");
        }
        assert!(tool_action("render", &json!({})).is_none());
    }

    #[test]
    fn tokens_compare_whole() {
        assert!(same_token("a".repeat(24).as_str(), &"a".repeat(24)));
        assert!(!same_token(&"a".repeat(23), &"a".repeat(24)));
        assert!(!same_token(
            &format!("{}b", "a".repeat(23)),
            &"a".repeat(24)
        ));
    }

    #[test]
    fn only_this_devices_pages_may_call() {
        assert!(origin_allowed("http://localhost:6274"));
        assert!(origin_allowed("http://127.0.0.1"));
        assert!(origin_allowed("http://[::1]:3000"));
        assert!(!origin_allowed("http://evil.example:57831"));
        assert!(!origin_allowed("null"));
        assert_eq!(host_name("LocalHost:57831"), "localhost");
        assert_eq!(host_name("192.168.1.5"), "192.168.1.5");
    }

    #[test]
    fn chunked_bodies_are_joined_and_capped() {
        let mut rest: &[u8] = b"lo\r\n0\r\n\r\n";
        let body = read_chunked(&mut rest, b"3\r\nhel\r\n2\r\n".to_vec());
        assert_eq!(body.as_deref(), Ok(&b"hello"[..]));
        let mut none: &[u8] = b"";
        assert_eq!(read_chunked(&mut none, b"zz\r\n".to_vec()), Err(400));
        let big = format!("{:x}\r\n", MAX_REQUEST + 1);
        assert_eq!(read_chunked(&mut none, big.into_bytes()), Err(413));
    }

    #[test]
    fn initialize_answers_the_newest_version_it_does_not_know() {
        let (tx, _rx) = mpsc::channel();
        let ctx = egui::Context::default();
        let ask = |version: &str| {
            let message = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": version}});
            rpc(message, &tx, &ctx).unwrap()["result"]["protocolVersion"].clone()
        };
        assert_eq!(ask("2025-06-18"), "2025-06-18");
        assert_eq!(ask("2099-01-01"), PROTOCOLS[0]);
        let unknown = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "render", "arguments": {}}});
        assert_eq!(rpc(unknown, &tx, &ctx).unwrap()["error"]["code"], -32602);
    }

    #[test]
    fn a_tool_result_carries_structured_content() {
        let ok = tool_result(json!({"result": {"playing": true}}));
        assert_eq!(ok["structuredContent"]["playing"], true);
        assert_eq!(ok["isError"], false);
        let bad = tool_result(json!({"error": "channel 9 is not in the open song"}));
        assert_eq!(bad["isError"], true);
        assert_eq!(
            bad["content"][0]["text"],
            "channel 9 is not in the open song"
        );
    }
}
