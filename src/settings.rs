//! The app settings (the main menu's SETTINGS) and where they are kept.
//!
//! [`Settings`] holds every SETTINGS row that has a value of its own. The rows the app has no use for yet (MIDI driver,
//! Bluetooth, nearby sharing, cloud backup) are shown disabled in their default state and have no field. The settings
//! are stored as one JSON string under [`STORAGE_KEY`] in an [`eframe::Storage`], and the JSON field names are the
//! preference keys.
//!
//! eframe has a native storage only with its `persistence` feature, which brings in two more crates (`ron`, `home`).
//! [`storage`] is the dependency-free stand-in: a JSON file natively, the browser's local storage on the
//! web. The app owns it, loads the settings at startup and saves them when the settings tab reports a change, the same
//! way on both platforms.

use serde::{Deserialize, Serialize};

use crate::displayer::DisplayerSettings;
use crate::metrics::{DEFAULT_UI_SCALE, UI_SCALE_FACTORS, UI_SCALE_RANGE};
use crate::midi::device::ANY;
use crate::theme::{Theme, builtin_themes, theme_by_id};
use crate::ui::automation::value::ValueSnap;
use crate::ui::keyboard_settings::KeyboardMode;
use crate::ui::main_menu::Sort;
use crate::ui::modules_browser::ModuleOrdering;
use crate::ui::piano_roll::GridSize;
use crate::ui::save_dialog::ExportFormat;
use crate::ui::soundfont_picker::PatchOrdering;
use serde_json::{Map, Value};

/// The [`eframe::Storage`] key the settings are stored under, prefixed because the web's local storage is shared by
/// everything on the page's origin.
pub const STORAGE_KEY: &str = "honeydew.settings";

/// The keys the app stored its values under before its rename, each with the key that replaces it.
const LEGACY_KEYS: [(&str, &str); 2] = [
    ("studio.settings", STORAGE_KEY),
    (
        "studio.routingPrefs",
        crate::recording::routing::STORAGE_KEY,
    ),
];

/// `key` is one the app stored a value under before its rename ([`LEGACY_KEYS`]): a config folder of the former name
/// holding it is the app's ([`crate::is_legacy_app_dir`]).
pub fn is_legacy_key(key: &str) -> bool {
    LEGACY_KEYS.iter().any(|&(old, _)| old == key)
}

/// Copies each value stored under a key of the app's former name ([`LEGACY_KEYS`]) to its new key, where that holds
/// nothing yet. The old key keeps its value.
pub fn migrate_legacy_keys(storage: &mut dyn eframe::Storage) {
    for (old, new) in LEGACY_KEYS {
        if storage.get_string(new).is_none()
            && let Some(value) = storage.get_string(old)
        {
            storage.set_string(new, value);
        }
    }
}

/// The `Sound mode:` items in menu order, with their stored ids.
///
/// FL Studio Mobile exposes buffer profiles on mobile builds, but its desktop builds expose the
/// driver modes `Standard` and `Multitrack` instead.
#[cfg(desktop)]
pub const SOUND_MODES: [(u8, &str); 2] = [(0, "STANDARD"), (1, "MULTITRACK")];
/// Android's are FL Studio Mobile's, as presets of `Audio driver:` and `Audio buffer size` ([`SOUND_PRESETS`]);
/// `CUSTOM` shows once either differs from every preset.
#[cfg(target_os = "android")]
pub const SOUND_MODES: [(u8, &str); 5] = [
    (1, "FAST"),
    (0, "SAFE"),
    (2, "ULTRASAFE"),
    (3, "NATIVE"),
    (CUSTOM_SOUND_MODE, "CUSTOM"),
];
/// Android's sound mode that is no preset ([`SOUND_MODES`]).
#[cfg(target_os = "android")]
pub const CUSTOM_SOUND_MODE: u8 = 4;
/// Android's presets: (sound mode, [`AUDIO_DRIVERS`] index, [`BUFFER_SIZES`] index). `NATIVE`: AAudio, Auto;
/// `FAST`: OpenSL ES, Auto; `SAFE`: OpenSL ES, 1024 frames; `ULTRASAFE`: AudioTrack, 4096 frames.
#[cfg(target_os = "android")]
pub const SOUND_PRESETS: [(u8, u8, u8); 4] = [(3, 0, 0), (1, 1, 0), (0, 1, 5), (2, 2, 7)];
#[cfg(not(any(desktop, target_os = "android")))]
pub const SOUND_MODES: [(u8, &str); 1] = [(3, "NATIVE")];

/// The former `Grid color:` setting's colours (`gridColor`, an index; 0 was the theme's own), as `0xRRGGBB`: a stored
/// one moves into the theme's `grid` once ([`Settings::load`]). The grid colours are the theme's now.
const LEGACY_GRID_COLORS: [u32; 14] = [
    0, 0xFFFFFF, 0xB4BABE, 0x7C8286, 0x454B4F, 0x000000, 0xE0474C, 0xF08A24, 0xF2D13A, 0x4CC26B,
    0x3CC8E0, 0x4A7CF0, 0xA45CE8, 0xF06AB4,
];

/// `Analyzer refresh limit`'s top, in Hz: the slider runs over 0 (`Off`: every sub-block, as fast as the engine goes)
/// and 1 ..= this, in steps of 1.
pub const ANALYZER_REFRESH_MAX: u16 = 240;

/// `Audio driver:` items (Android), in menu order, the index stored: which of Android's audio APIs the output uses
/// (`honeydew_audio::device::set_android_driver`).
pub const AUDIO_DRIVERS: [&str; 3] = ["AAudio", "OpenSL ES", "AudioTrack"];

/// Buffer-size slider positions. Zero keeps the audio device's native/default buffer;
/// positive values are targets that the backend clamps to the device's supported range.
pub const BUFFER_SIZES: [u32; 17] = [
    0, 64, 128, 256, 512, 1024, 2048, 4096, 6144, 8192, 10240, 12288, 16384, 24576, 32768, 49152,
    65536,
];
pub const MCP_DEFAULT_PORT: u16 = 57831;

#[cfg(desktop)]
pub fn mcp_token_path() -> Option<std::path::PathBuf> {
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
        })?;
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join("Library/Application Support"))?;
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(std::path::PathBuf::from)?;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let app_dir = "honeydew";
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let app_dir = "Honeydew";
    Some(base.join(app_dir).join("control-token"))
}

#[cfg(desktop)]
pub fn load_mcp_token() -> Option<String> {
    let token = std::fs::read_to_string(mcp_token_path()?)
        .ok()?
        .trim()
        .to_owned();
    (!token.is_empty()).then_some(token)
}

#[cfg(desktop)]
pub fn save_mcp_token(token: &str) -> std::io::Result<()> {
    let path = mcp_token_path()
        .ok_or_else(|| std::io::Error::other("could not determine config directory"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, token)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// The phones keep the MCP token in the app's private data folder (our own addition: the app serves MCP itself
/// there).
#[cfg(mobile)]
pub fn mcp_token_path() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "android")]
    let base = crate::android::data_dir()?;
    #[cfg(target_os = "ios")]
    let base = crate::ios::data_dir()?;
    Some(base.join("control-token"))
}

#[cfg(mobile)]
pub fn load_mcp_token() -> Option<String> {
    let token = std::fs::read_to_string(mcp_token_path()?)
        .ok()?
        .trim()
        .to_owned();
    (!token.is_empty()).then_some(token)
}

#[cfg(mobile)]
pub fn save_mcp_token(token: &str) -> std::io::Result<()> {
    let path = mcp_token_path().ok_or_else(|| std::io::Error::other("no app data folder"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, token)
}

#[cfg(not(any(desktop, mobile)))]
pub fn load_mcp_token() -> Option<String> {
    None
}

#[cfg(not(any(desktop, mobile)))]
pub fn save_mcp_token(_token: &str) -> std::io::Result<()> {
    Err(std::io::Error::other(
        "MCP token storage is not available here",
    ))
}

#[cfg(desktop)]
const DEFAULT_SOUND_MODE: u8 = 0;
#[cfg(not(desktop))]
const DEFAULT_SOUND_MODE: u8 = 3;

/// Every SETTINGS value the app keeps. For the defaults see [`Settings::default`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `Input device:` (`MidiDevice`): the menu label of the chosen MIDI input, `<no midi input>`, `Any available` or
    /// a device name (`MidiChoice::label`; read it back with `MidiChoice::from_label`). A name stays when its device
    /// is not connected: the choice reconnects when the device returns.
    #[serde(rename = "MidiDevice")]
    pub midi_device: String,
    /// `Multi core processing`: parallel independent channel racks, on the desktop and (a Honeydew change, #145, #156)
    /// Android. Our own key: the older `multithreaded` moves here once, off on Android ([`migrate_keys`]).
    #[serde(rename = "multiCore")]
    pub multi_core: bool,
    /// `Output device:` (our own key, 0.0.38): the MIDI output the MIDI Out modules send to, by device name
    /// (`crate::midi::output::menu`); empty or `<no midi output>`: none. A name stays when its device is not
    /// connected: it opens when the device returns and the menu is opened.
    #[serde(rename = "midiOutput")]
    pub midi_output: String,
    /// `Sync to MIDI clock` (our own key, 0.0.38): the MIDI input's clock sets the tempo, and its Start, Stop,
    /// Continue and song position move the transport.
    #[serde(rename = "midiClockSync")]
    pub midi_clock_sync: bool,
    /// `Low-end phone mode` (our own key, 0.0.38): the lighter settings ([`Settings::set_low_end`]). Off by default.
    #[serde(rename = "lowEndMode")]
    pub low_end: bool,
    /// `Free playlist` (our own key, 0.0.38): a clip dragged or pasted onto another track shows there and keeps playing
    /// its own instrument ([`crate::ui::clips`]); off, it moves to that track's instrument. Off by default.
    #[serde(rename = "freePlaylist")]
    pub free_playlist: bool,
    /// The first-run tour showed (our own key, 0.0.38): a fresh install shows it once.
    #[serde(rename = "tourSeen")]
    pub tour_seen: bool,
    /// What `Low-end phone mode` changed, given back when it goes off.
    #[serde(rename = "lowEndRestore", skip_serializing_if = "Option::is_none")]
    pub low_end_restore: Option<LowEndRestore>,
    #[serde(rename = "mcpEnabled")]
    pub mcp_enabled: bool,
    #[serde(rename = "mcpPort")]
    pub mcp_port: u16,
    /// MCP's `Allow over Wi-Fi` (our own key): the server listens on every network, not only on this device
    /// (localhost). Off by default.
    #[serde(rename = "mcpWifi")]
    pub mcp_wifi: bool,
    /// MCP's `Allow edits` (our own key): off, an assistant can only read the song and drive the transport.
    #[serde(rename = "mcpAllowEdits")]
    pub mcp_allow_edits: bool,
    /// MCP's `Allow files` (our own key): on, an assistant may also save, export, open and start songs and save presets
    /// (with `Allow edits` on too). Off by default.
    #[serde(rename = "mcpAllowFiles")]
    pub mcp_allow_files: bool,
    /// MCP's `Keep running in background` (our own key; Android only): with MCP on, the app keeps running off the
    /// screen (its foreground service) so an assistant can go on reading and editing the song. Off by default.
    #[serde(rename = "mcpKeepRunning")]
    pub mcp_keep_running: bool,
    /// MCP's `Agent activity alerts` (our own key, 0.0.32): a thin strip under the transport bar names what an
    /// assistant is doing. On by default.
    #[serde(rename = "mcpActivityAlerts")]
    pub mcp_activity_alerts: bool,
    #[serde(skip)]
    pub mcp_token: String,
    /// The selected output buffer target: an index into [`BUFFER_SIZES`]. Zero keeps the device default.
    #[serde(rename = "lowlatency")]
    pub low_latency: u8,
    /// `Enable background audio (iOS Only)`. Stored for the iOS build; disabled elsewhere.
    #[serde(rename = "bgAudio")]
    pub background_audio: bool,
    /// `Sound mode:`, a stored id from [`SOUND_MODES`], selecting the platform's audio mode.
    #[serde(rename = "soundModeAndr")]
    pub sound_mode: u8,
    /// `Enable low latency mode` (FL Studio Mobile's; our own key): Android's `NATIVE` sound mode with the smallest
    /// buffer the phone plays. Off by default.
    #[serde(rename = "lowLatencyMode")]
    pub low_latency_mode: bool,
    /// `Audio driver:` (Android; our own key), an index into [`AUDIO_DRIVERS`]. AAudio by default.
    #[serde(rename = "audioDriverAndr")]
    pub audio_driver: u8,
    /// `Enable audio recording latency compensation` (our own key): ON compensates. Honeydew change (#129, #130): the
    /// earlier `reclatency` toggle compensated while OFF or unset; a load moves it here once, keeping whether it
    /// compensated ([`migrate_keys`]). On by default, as the earlier unset key compensated.
    #[serde(rename = "recLatencyCompensation")]
    pub latency_compensation: bool,
    /// `Enable multitrack recording`. Stored only.
    #[serde(rename = "multitrackrec")]
    pub multitrack_recording: bool,
    /// `Enable count-in when recording` (default on).
    #[serde(rename = "reccount")]
    pub count_in: bool,
    /// `Metronome when recording` (our own key; default on): REC's take clicks the beats. Off, it records silently; a
    /// count-in still clicks.
    #[serde(rename = "recMetronome")]
    pub rec_metronome: bool,
    /// `Metronome level` in [0, 1], shown as 0–100 %. Stored only.
    #[serde(rename = "mtmlevel")]
    pub metronome_level: f32,
    /// `Theme:`, a built-in theme id.
    pub theme: u32,
    /// The theme JSON of the theme in use when it is no built-in one (our own key, #67): a user theme picked in
    /// `Theme:`, or the theme creator's work. "" for none: [`Self::theme`] is the built-in one then.
    #[serde(rename = "customTheme", skip_serializing_if = "String::is_empty")]
    pub custom_theme: String,
    /// `Scaling:`, the UI scale in percent, kept in [`UI_SCALE_RANGE`]. A missing one is the older `uiscale` index's
    /// factor ([`UI_SCALE_FACTORS`]), once.
    #[serde(rename = "uiscalefactor")]
    pub ui_scale: u32,
    /// `Animation` is `Full`: panels, menus, fades and eases animate; off, they jump to their end.
    #[serde(rename = "enableAnimations")]
    pub animations: bool,
    /// `Animation` is not `Minimal`: scrolls coast after a fling.
    #[serde(rename = "enableInertia")]
    pub inertia: bool,
    /// `Enable ghost notes` (read by the piano roll).
    #[serde(rename = "ghostnotes")]
    pub ghost_notes: bool,
    /// `Show key names on keyboard and piano roll`.
    #[serde(rename = "showKeyNames")]
    pub key_names: bool,
    /// `Set middle C to C4` (off: middle C is labelled C5).
    #[serde(rename = "middlec4")]
    pub middle_c_is_c4: bool,
    /// `Show range labels on keyboard`.
    #[serde(rename = "showRangeIndexLabels")]
    pub range_labels: bool,
    /// `Continuous scrolling during playback`.
    #[serde(rename = "continuousScroll")]
    pub continuous_scroll: bool,
    /// `Show CPU and RAM meters`.
    #[serde(rename = "showHardwareMeters")]
    pub hardware_meters: bool,
    /// The format `Render` last exported, which PROJECT `Quick Render` renders: an audio format's stored id
    /// ([`ExportFormat::id`]; a hidden setting).
    #[serde(rename = "lastAudioFileFormat")]
    pub last_audio_format: u8,
    /// The keyboard panel's `lockpads`: the drum pads cannot be rearranged. On by default; the keyboard settings
    /// strip's `Lock` toggles it.
    #[serde(rename = "lockpads")]
    pub lock_pads: bool,
    /// The keyboard panel's `showTwoRows`: the piano shows a second row, an octave up, over the main one. Off by
    /// default.
    #[serde(rename = "showTwoRows")]
    pub show_two_rows: bool,
    /// The keyboard panel's `preferredKbdSizeCells`, in U: the height the panel animates to. 5 U by default; turning
    /// two rows on raises it to make room for them. A load without it takes the former `preferredKbdSize` (U too).
    #[serde(rename = "preferredKbdSizeCells")]
    pub preferred_kbd_size: f32,
    /// The keyboard panel's `recentKbdSizeCells`, in U: the last height a hand resize left above the bar alone, which
    /// the tap toggle opens the panel to again. 5 U by default. A load without it takes the former `recentKbdSize`.
    #[serde(rename = "recentKbdSizeCells")]
    pub recent_kbd_size: f32,
    /// The keyboard panel's `showWheels`: the strip's icon 12 shows the pitch and mod wheels left of the keys. Off by
    /// default, and the strip's `Reset` turns it off.
    #[serde(rename = "showWheels")]
    pub show_wheels: bool,
    /// The keyboard panel's `keyboardKind` (global, not the song's): the `Keyboard` choice, 0 `Classic`, 1 `Scale`,
    /// 2 `Chords`, 3 `Strum`.
    #[serde(rename = "keyboardKind")]
    pub keyboard_kind: u8,
    /// The demo-song set last put into the songs folder: a start copies the missing ones while it is below
    /// [`DEMO_SONGS_VERSION`] ([`crate::content::restore_demo_songs`]), and `Restore demo songs` sets it too. A load
    /// without it takes the former `demoSongsRestored` as the current set.
    #[serde(rename = "demoSongsVersion")]
    pub demo_songs_version: i32,
    /// The What's New notes version last shown at a start, "" before any.
    #[serde(rename = "whatsNewSeen")]
    pub whats_new_seen: String,
    /// The SoundFont patch picker's `Sort` (`SoundFontPatchOrdering`, a hidden setting): the id of the
    /// [`PatchOrdering`] its menu last picked, −1 (missing) until then, which is `Default` (file order).
    #[serde(rename = "SoundFontPatchOrdering")]
    pub sound_font_patch_ordering: i32,
    /// The Modules picker's ordering (`ModuleBrowserOrdering`, a hidden setting): the id of the [`ModuleOrdering`] its
    /// `Sort` menu last picked, −1 (missing) until then; one that names no ordering opens the picker in `Category`.
    #[serde(rename = "ModuleBrowserOrdering")]
    pub module_browser_ordering: i32,
    /// The SONGS page's `Sort` (`SongBrowserOrdering`, a hidden setting): a [`Sort`]'s stored id, `A-Z` by default.
    #[serde(rename = "SongBrowserOrdering")]
    pub song_browser_ordering: u8,
    /// The first-import notice's `Import` was chosen (our own key): archives dropped into the Original Content folder
    /// import without asking ([`crate::project_files::ProjectFiles::import_accepted`]).
    #[serde(rename = "importNoticeAccepted")]
    pub import_notice_accepted: bool,
    /// The plugin folders the user added in SETTINGS (our own key), searched besides the standard ones
    /// (`plugins::scan::default_folders`). Desktop only.
    #[serde(rename = "pluginFolders")]
    pub plugin_folders: Vec<String>,
    /// The shipped sound release (`sounds/release.txt`) the desktop's missing-sounds question was last shown for (our
    /// own key), "" before any: it shows again only for a newer one (`app/sounds.rs`).
    #[serde(rename = "soundsNoticeSeen")]
    pub sounds_notice_seen: String,
    /// The automation editor's value snap (our own key): on, and its grid; on with `Rows` by default.
    #[serde(rename = "automationValueSnap")]
    pub automation_value_snap: ValueSnap,
    /// The Save dialog's MIDI `Apply note effects` (our own key; #31): a MIDI export writes the notes as the channels'
    /// note effects play them. On by default.
    #[serde(rename = "midiApplyNoteEffects")]
    pub midi_note_effects: bool,
    /// The piano roll graph lane's value snap, `Vel`'s and `Pan`'s (our own keys; #32): off by default.
    #[serde(rename = "pianoRollVelocitySnap")]
    pub velocity_snap: ValueSnap,
    #[serde(rename = "pianoRollPanSnap")]
    pub pan_snap: ValueSnap,
    /// `Sample memory limit` (our own key; #38): an index into [`crate::sample_cache::MEMORY_LIMITS`], `Auto` (0) by
    /// default.
    #[serde(rename = "sampleMemoryLimit")]
    pub sample_memory_limit: u8,
    /// `Saved playback memory:` (our own key, 0.0.31): an index into [`crate::audio_engine::saved::MEMORY`], `Auto` (0)
    /// by default; apart from the sample memory limit.
    #[serde(rename = "savedPlaybackMemory")]
    pub saved_playback_memory: u8,
    /// The transport bar's play-from-saved button (our own key, 0.0.32): on, the parts saved play from their saved
    /// copy; off (the default), everything plays live, while saving goes on.
    #[serde(rename = "playFromSaved")]
    pub play_from_saved: bool,
    /// `Sample rate:` (our own key): the rate playback opens the output at and renders use, one of
    /// [`crate::song::SAMPLE_RATES`], or 0 (`Device`, the default): the output's own rate, which renders use too. A
    /// setting, not the project's: songs do not keep it.
    #[serde(rename = "sampleRate")]
    pub sample_rate: u32,
    /// `Screen orientation:` (our own key; #41, Android only): an index into [`ORIENTATIONS`], `Auto` (0) by default.
    #[serde(rename = "screenOrientation")]
    pub screen_orientation: u8,
    /// `Keep screen on:` (our own key; Android only): an index into [`SCREEN_ON`], `While playing` (1) by default.
    #[serde(rename = "keepScreenOn")]
    pub keep_screen_on: u8,
    /// `Play in background` (our own key; Android only): the song plays on when the app leaves the screen (its
    /// foreground service); off, leaving the screen stops it. On by default.
    #[serde(rename = "playInBackground")]
    pub play_in_background: bool,
    /// The song file open at the last exit (our own key; #58), which the next start opens again; ""
    /// for none.
    #[serde(rename = "lastSong")]
    pub last_song: String,
    /// A start is opening [`Self::last_song`]: still set at the next start, that one was cut short, and it opens no song.
    #[serde(rename = "interruptedWhenLoadingSong")]
    pub interrupted_loading: bool,
    /// The piano roll's `Generate` panel as it was last left (our own key): its ten choices
    /// ([`crate::ui::piano_roll::generate::Panel::to_prefs`]), empty until it first opens.
    #[serde(rename = "pianoRollGenerate")]
    pub generate_panel: Vec<u32>,
    /// The piano roll's Script panel's code as it was last left (our own key, 0.0.38); empty until it first opens.
    #[serde(rename = "pianoRollScript")]
    pub piano_roll_script: String,
    /// The editors' grid size (our own key; #53): `Auto` by default, the snap menus' `Grid` columns pick it.
    #[serde(rename = "gridSize")]
    pub grid_size: GridSize,
    /// `Project version size limit:` (our own key; #69), in MB, one of [`VERSION_SIZE_LIMITS`]: what the undo history
    /// and each branch of the project versions hold at most ([`crate::history::set_size_limit`]). 256 by default.
    #[serde(rename = "projectVersionSizeLimit")]
    pub version_size_limit: u32,
    /// `Audio input:` (our own key; #65): the input device recording takes when a channel has no `INPUT` pick of its
    /// own, by its name in the menu; "" is `Default`, the system's. A device that is gone sets it back to "".
    #[serde(rename = "audioInput")]
    pub audio_input: String,
    /// UPDATES `Check for updates automatically` (our own key; #66): a start asks GitHub for the latest release (`update`).
    /// On by default.
    #[serde(rename = "checkForUpdates")]
    pub check_updates: bool,
    /// UPDATES `Download sounds over mobile data` (our own key; #66, Android): the sound library's download goes on
    /// over a metered network. Off by default: it waits for Wi-Fi.
    #[serde(rename = "soundsOverMobileData")]
    pub sounds_mobile_data: bool,
    /// Whether the first-open question about downloading the sound library was asked (our own key; #66, Android):
    /// the base APK asks once, then leaves the download to UPDATES and Settings `Install sound library…`.
    #[serde(rename = "soundsAsked")]
    pub sounds_asked: bool,
    /// `Plugin editor resolution:` (our own key): the share of the screen's pixels, in percent, one of
    /// [`EDITOR_RESOLUTIONS`], that the full-screen plugin editor is painted at; less paints faster (landscape, the
    /// virtual mouse's zoom) and shows softer. 100 by default.
    #[serde(rename = "pluginEditorResolution")]
    pub plugin_editor_resolution: u8,
    /// `Show performance overlay` (our own key; #89): a small counter of the frames a second, their time and the
    /// audio's load over every screen (`ui::performance::overlay`). Off by default.
    #[serde(rename = "performanceOverlay")]
    pub performance_overlay: bool,
    /// `Show Displayer button` (our own key): the transport's Displayer button shows. On by default; off, its slot
    /// stays empty and the Displayer opens no more from there (a window already open stays).
    #[serde(rename = "showDisplayerButton")]
    pub show_displayer_button: bool,
    /// Where a drag left the performance overlay (our own key): its top-left corner as a share of the room the window
    /// leaves it, across and down, so that it stays on screen at any size; `None` before any, the bottom-right corner.
    #[serde(
        rename = "performanceOverlayAt",
        skip_serializing_if = "Option::is_none"
    )]
    pub performance_overlay_at: Option<[f32; 2]>,
    /// The bottom editors' close ribbon's place (our own key; PR #87): the sideways offset a drag gave it, in U from
    /// where it opens (left of the logo, else in from the editor's right edge), kept over restarts. 0 by default; the
    /// drag keeps it inside the editor's band ([`crate::ui::split::ribbon`]).
    #[serde(rename = "editorRibbonShift")]
    pub editor_ribbon_shift: f32,
    /// The channel rack's edge tab's old place (our own key; PR #87), in U from its old home. Unused since 0.5.3
    /// ([`Self::rack_tab_place`] replaces it, not converted); kept so the key still reads.
    #[serde(rename = "rackTabShift")]
    pub rack_tab_shift: f32,
    /// The editors' graph-lane tab's place (our own key; PR #87): the sideways offset a drag gave it, in U from where
    /// each editor opens it (the piano roll's key column's right edge, the drum editors' 1.4 U in from the left), kept
    /// over restarts. 0 by default; the drag keeps the tab inside the editor
    /// ([`crate::ui::graph_lane::GraphLane::tab_below`]).
    #[serde(rename = "graphTabShift")]
    pub graph_tab_shift: f32,
    /// `Keyboard in front of pickers` (our own key): while only side pickers are open, the keyboard panel (its bar,
    /// strip and keys) stays in front of them and live, and they end above it ([`crate::ui::front_panel`]). On by
    /// default; off, they cover it.
    #[serde(rename = "pickerKeys")]
    pub picker_keys: bool,
    /// `Keyboard in front of maximized/fullscreen module` (our own key): a full-screen Patcher or Lemon editor, or a
    /// maximized Patcher window, leaves the keyboard panel in front of it, and the rack's page lies under it. Off, the
    /// module covers the keyboard. On by default.
    #[serde(rename = "maximizedKeys")]
    pub maximized_keys: bool,
    /// `Pick modules from a dropdown` (our own key, 0.0.21): `Add Module`, `Insert above` / `Insert below` and `Replace`
    /// open a dropdown of the actions and the module categories, each category's modules opening beside it
    /// ([`crate::ui::modules_browser::dropdown`]), instead of the Modules side browser. Off by default.
    #[serde(rename = "moduleDropdown")]
    pub module_dropdown: bool,
    /// The channel rack's edge tab's place (our own key, 0.5.3): where a drag left it, as a share of the
    /// space the content area leaves it down the screen's right edge, 0 at the top, 1 at the bottom, kept over restarts
    /// and resizes. 0.5 (centred) by default ([`crate::ui::rack::rack_tab`]).
    #[serde(rename = "rackTabPlace")]
    pub rack_tab_place: f32,
    /// PROJECT's `Write tags on export` (our own key; #139): an audio render writes the song's title, author and other
    /// tag fields into the file ([`crate::project_files::export::tags`]). On by default.
    #[serde(rename = "writeTagsOnExport")]
    pub write_tags: bool,
    /// `Input gain` (our own key; Honeydew change, #129), in dB within [`INPUT_GAIN_DB`]: the audio input is raised or
    /// lowered by it before monitoring, recording and `Calibrate` hear it. 0 by default.
    #[serde(rename = "recInputGainDb")]
    pub input_gain_db: f32,
    /// SETTINGS `Library folders` (our own key; Honeydew change, #144, #155, #165; Android only): the folders the
    /// user added to the library, by path, in the order added ([`crate::ui::main_menu::library::library_folders`]).
    #[serde(rename = "libraryFolders")]
    pub library_folders: Vec<String>,
    /// `Analyzer refresh limit` (our own key), in Hz within 0 ..= [`ANALYZER_REFRESH_MAX`], 0 (`Off`): none. The modules' displays (the
    /// Analyzer's, the Tuner's, the Limiter's, ...) take the engine's analysis at most this many times a second
    /// (`honeydew_audio::device::set_analysis_limit`), not after every small buffer. 60 by default.
    #[serde(rename = "analyzerRefreshHz")]
    pub analyzer_refresh_hz: u16,
    /// `Spectral resolution` (our own key, 0.0.37): Hz per point of every Analyzer's spectrum and of each Spectral
    /// Ceiling and Ducker whose `Resolution` is `Default`, an index into [`honeydew_audio::spectral::RESOLUTION_TEXT`]
    /// (`honeydew_audio::spectral::set_resolution`). 23 Hz by default.
    #[serde(rename = "spectralResolution")]
    pub spectral_resolution: u8,
    /// The Analyzer's global `Pause hidden` (our own key; on the Analyzer's SETTINGS page, not the SETTINGS tab): an Analyzer whose panel is closed skips its display's work
    /// (`honeydew_audio::analysis::set_analyzer_options`); its loudness meter runs on. On by default.
    #[serde(rename = "analyzerSkipHidden")]
    pub analyzer_skip_hidden: bool,
    /// The Analyzer's global `Light pitch` (our own key; on the Analyzer's SETTINGS page, not the SETTINGS tab): the Analyzer's pitch track reads the pitch once an entry (50 ms), not
    /// every 512 samples. On by default.
    #[serde(rename = "analyzerLightPitch")]
    pub analyzer_light_pitch: bool,
    /// The folder shortcuts the user added in the browsers (our own key), each as `<scope>|<folder>`: the browsers that
    /// list it, then its path in the user folder ([`crate::ui::shortcuts::scoped`]). None by default.
    #[serde(rename = "folderShortcuts", skip_serializing_if = "Vec::is_empty")]
    pub folder_shortcuts: Vec<String>,
    /// The browsers' default folder shortcuts the user removed (our own key), each as `<scope>|<folder>`
    /// ([`crate::ui::shortcuts::scoped`]). None by default.
    #[serde(rename = "hiddenShortcuts", skip_serializing_if = "Vec::is_empty")]
    pub hidden_shortcuts: Vec<String>,
    /// The Modules browser's PINNED modules (our own key), in the order they were pinned, each a module's
    /// [`crate::ui::modules_browser::Entry::key`]. None by default.
    #[serde(rename = "pinnedModules", skip_serializing_if = "Vec::is_empty")]
    pub pinned_modules: Vec<String>,
    /// The modules last added from the Modules browser (our own key), newest first, for its RECENT. None by default.
    #[serde(rename = "recentModules", skip_serializing_if = "Vec::is_empty")]
    pub recent_modules: Vec<String>,
    /// The Displayer (our own key): its image or video, how it shows, and the MP4 render's options. It belongs to no
    /// song ([`crate::displayer`]).
    #[serde(
        rename = "displayer",
        skip_serializing_if = "DisplayerSettings::is_default"
    )]
    pub displayer: DisplayerSettings,
}

/// `Plugin editor resolution:`'s items, in percent.
pub const EDITOR_RESOLUTIONS: [u8; 5] = [100, 85, 70, 50, 35];

/// `Input gain`'s range in dB.
pub const INPUT_GAIN_DB: std::ops::RangeInclusive<f32> = -12.0..=24.0;

/// `Project version size limit:`'s items, in MB.
pub const VERSION_SIZE_LIMITS: [u32; 7] = [64, 128, 256, 512, 1024, 2048, 4096];

/// `Screen orientation:`'s items, each with the `ActivityInfo.SCREEN_ORIENTATION_*` the Android activity requests:
/// `Auto` turns all four ways unless the system's rotation lock is on (`FULL_USER`), `Portrait` and `Landscape` either
/// way up (`SENSOR_PORTRAIT`, `SENSOR_LANDSCAPE`).
pub const ORIENTATIONS: [(&str, i32); 3] = [("Auto", 13), ("Portrait", 7), ("Landscape", 6)];

/// `Keep screen on:`'s items: the screen never dims and locks by itself always, only while the song plays (or records),
/// or as the phone's own timeout says.
pub const SCREEN_ON: [&str; 3] = ["Always", "While playing", "Off"];

impl Default for Settings {
    /// The fresh-install state: ghost notes, range labels, the count-in, the recording's metronome and the CPU and RAM
    /// meters on, the latency toggle unset (shown ON, compensating), the other toggles off, `NATIVE`, `Classic Gray`
    /// (the fallback theme), `100 %` and `Animation` `Full`. The metronome level is half way; the drum pads are locked.
    fn default() -> Self {
        Self {
            midi_device: ANY.to_owned(),
            multi_core: false,
            midi_output: String::new(),
            midi_clock_sync: false,
            low_end: false,
            low_end_restore: None,
            free_playlist: false,
            tour_seen: false,
            mcp_enabled: false,
            mcp_port: MCP_DEFAULT_PORT,
            mcp_wifi: false,
            mcp_allow_edits: true,
            mcp_allow_files: false,
            mcp_keep_running: false,
            mcp_activity_alerts: true,
            mcp_token: String::new(),
            low_latency: 0,
            background_audio: false,
            sound_mode: DEFAULT_SOUND_MODE,
            low_latency_mode: false,
            audio_driver: 0,
            latency_compensation: true,
            multitrack_recording: false,
            count_in: true,
            rec_metronome: true,
            metronome_level: 0.5,
            theme: 0,
            custom_theme: String::new(),
            ui_scale: DEFAULT_UI_SCALE,
            animations: true,
            inertia: true,
            ghost_notes: true,
            key_names: false,
            middle_c_is_c4: false,
            range_labels: true,
            continuous_scroll: false,
            hardware_meters: true,
            lock_pads: true,
            last_audio_format: ExportFormat::Wav.id(),
            show_two_rows: false,
            preferred_kbd_size: crate::ui::keyboard_settings::PANEL_H,
            recent_kbd_size: crate::ui::keyboard_settings::PANEL_H,
            show_wheels: false,
            keyboard_kind: 0,
            demo_songs_version: 0,
            whats_new_seen: String::new(),
            sound_font_patch_ordering: -1,
            module_browser_ordering: -1,
            song_browser_ordering: Sort::AZ.id(),
            import_notice_accepted: false,
            plugin_folders: Vec::new(),
            sounds_notice_seen: String::new(),
            automation_value_snap: ValueSnap::default(),
            midi_note_effects: true,
            velocity_snap: ValueSnap::OFF,
            pan_snap: ValueSnap::OFF,
            sample_memory_limit: 0,
            saved_playback_memory: 0,
            play_from_saved: false,
            sample_rate: 0,
            screen_orientation: 0,
            keep_screen_on: 1,
            play_in_background: true,
            last_song: String::new(),
            interrupted_loading: false,
            grid_size: GridSize::Auto,
            generate_panel: Vec::new(),
            piano_roll_script: String::new(),
            version_size_limit: 256,
            audio_input: String::new(),
            check_updates: true,
            sounds_mobile_data: false,
            sounds_asked: false,
            plugin_editor_resolution: 100,
            performance_overlay: false,
            show_displayer_button: true,
            performance_overlay_at: None,
            editor_ribbon_shift: 0.0,
            rack_tab_shift: 0.0,
            graph_tab_shift: 0.0,
            picker_keys: true,
            maximized_keys: true,
            module_dropdown: false,
            rack_tab_place: 0.5,
            write_tags: true,
            input_gain_db: 0.0,
            library_folders: Vec::new(),
            analyzer_refresh_hz: 60,
            spectral_resolution: honeydew_audio::spectral::DEFAULT_RESOLUTION as u8,
            analyzer_skip_hidden: true,
            analyzer_light_pitch: true,
            folder_shortcuts: Vec::new(),
            hidden_shortcuts: Vec::new(),
            pinned_modules: Vec::new(),
            recent_modules: Vec::new(),
            displayer: DisplayerSettings::default(),
        }
    }
}

/// The settings `Low-end phone mode` lightens, as they were before it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LowEndRestore {
    pub animations: bool,
    pub inertia: bool,
    pub analyzer_refresh_hz: u16,
    pub play_from_saved: bool,
}

/// `Low-end phone mode`'s Analyzer refresh limit, at most.
pub const LOW_END_REFRESH_HZ: u16 = 20;

/// The Analyzer refresh limit `Low-end phone mode` sets over `hz` (0: none).
fn low_end_refresh(hz: u16) -> u16 {
    match hz {
        0 => LOW_END_REFRESH_HZ,
        hz => hz.min(LOW_END_REFRESH_HZ),
    }
}

impl Settings {
    /// `Low-end phone mode` on: no animations or coasting scrolls, the Analyzers refreshed at most
    /// [`LOW_END_REFRESH_HZ`] times a second, and the song played from its saved copy where
    /// it can; what was set before is kept. Off: those settings as they were (a setting changed meanwhile keeps the
    /// change where it is not the mode's value).
    pub fn set_low_end(&mut self, on: bool) {
        if on == self.low_end {
            return;
        }
        self.low_end = on;
        if on {
            self.low_end_restore = Some(LowEndRestore {
                animations: self.animations,
                inertia: self.inertia,
                analyzer_refresh_hz: self.analyzer_refresh_hz,
                play_from_saved: self.play_from_saved,
            });
            (self.animations, self.inertia) = (false, false);
            self.analyzer_refresh_hz = low_end_refresh(self.analyzer_refresh_hz);
            self.play_from_saved = true;
        } else if let Some(r) = self.low_end_restore.take() {
            if !self.animations && !self.inertia {
                (self.animations, self.inertia) = (r.animations, r.inertia);
            }
            if self.analyzer_refresh_hz == low_end_refresh(r.analyzer_refresh_hz) {
                self.analyzer_refresh_hz = r.analyzer_refresh_hz;
            }
            if self.play_from_saved {
                self.play_from_saved = r.play_from_saved;
            }
        }
    }

    /// Android: the sound mode `Audio driver:` and `Audio buffer size` match ([`SOUND_PRESETS`]), else `CUSTOM`.
    #[cfg(target_os = "android")]
    pub fn sound_preset(&self) -> u8 {
        let now = (self.audio_driver, self.low_latency);
        (SOUND_PRESETS.iter())
            .find(|&&(_, driver, buffer)| (driver, buffer) == now)
            .map_or(CUSTOM_SOUND_MODE, |&(mode, _, _)| mode)
    }

    /// Android: picks sound mode `mode`, whose preset sets `Audio driver:` and `Audio buffer size` (`CUSTOM` keeps
    /// them).
    #[cfg(target_os = "android")]
    pub fn apply_sound_preset(&mut self, mode: u8) {
        self.sound_mode = mode;
        if let Some(&(_, driver, buffer)) = SOUND_PRESETS.iter().find(|p| p.0 == mode) {
            (self.audio_driver, self.low_latency) = (driver, buffer);
        }
    }

    /// The settings stored in `storage`. Anything missing or unreadable is the default, field by field, and so is an
    /// out-of-range value: an unknown theme is Classic Gray, an unknown scale 100 %.
    pub fn load(storage: &dyn eframe::Storage) -> Self {
        let mut fields: Map<String, Value> = storage
            .get_string(STORAGE_KEY)
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        // `uiscalefactor` replaces the `uiscale` index: a missing (or zero) one takes the index's factor, an unknown
        // index 100 %.
        if fields
            .get("uiscalefactor")
            .is_none_or(|v| v.as_u64().is_none_or(|p| p < 1))
        {
            let index = fields.get("uiscale").and_then(Value::as_u64);
            let factor = index.and_then(|i| UI_SCALE_FACTORS.get(i as usize).copied());
            if let Some(factor) = factor {
                fields.insert(
                    "uiscalefactor".into(),
                    ((factor * 100.0).round() as u32).into(),
                );
            } else {
                fields.remove("uiscalefactor");
            }
        }
        migrate_keys(&mut fields, cfg!(target_os = "android"));
        // The former `Grid color:` setting: its colour becomes the theme's vertical grid, below.
        let legacy_grid = (fields.remove("gridColor").and_then(|v| v.as_u64()))
            .filter(|&i| i > 0)
            .and_then(|i| LEGACY_GRID_COLORS.get(usize::try_from(i).ok()?))
            .copied();
        // Older versions stored this setting as a boolean toggle. Preserve an enabled toggle as the
        // smallest target when loading those settings into the buffer-size slider.
        if let Some(enabled) = fields.get("lowlatency").and_then(Value::as_bool) {
            fields.insert("lowlatency".into(), u64::from(enabled).into());
        }
        // Field by field: one unreadable value (wrong type, out of its type's range) is dropped on its own instead of
        // failing the whole object.
        fields.retain(|k, v| {
            let one = Map::from_iter([(k.clone(), v.clone())]);
            serde_json::from_value::<Self>(Value::Object(one)).is_ok()
        });
        let mut s: Self = serde_json::from_value(Value::Object(fields)).unwrap_or_default();
        let d = Self::default();
        if s.theme as usize >= builtin_themes().len() {
            s.theme = d.theme;
        }
        if Theme::from_json(&s.custom_theme).is_err() {
            s.custom_theme.clear();
        }
        if let Some(rgb) = legacy_grid {
            let mut theme = s.theme();
            theme.colors.grid = crate::theme::Rgba::hex(rgb);
            s.custom_theme = theme.to_json();
        }
        s.ui_scale = s
            .ui_scale
            .clamp(*UI_SCALE_RANGE.start(), *UI_SCALE_RANGE.end());
        s.low_latency = s.low_latency.min((BUFFER_SIZES.len() - 1) as u8);
        // Pinned and recent plugins saved by a Lemon Studio plugin's id before its rename, by its id now.
        for keys in [&mut s.pinned_modules, &mut s.recent_modules] {
            let mut seen = std::collections::HashSet::new();
            let renamed =
                std::mem::take(keys)
                    .into_iter()
                    .map(|key| match key.strip_prefix("plugin:") {
                        Some(uid) => format!("plugin:{}", crate::plugins::canonical_id(uid)),
                        None => key,
                    });
            *keys = renamed.filter(|key| seen.insert(key.clone())).collect();
        }
        if !SOUND_MODES.iter().any(|&(id, _)| id == s.sound_mode) {
            s.sound_mode = d.sound_mode;
        }
        if s.analyzer_refresh_hz > ANALYZER_REFRESH_MAX {
            s.analyzer_refresh_hz = d.analyzer_refresh_hz;
        }
        if usize::from(s.spectral_resolution) >= honeydew_audio::spectral::RESOLUTIONS {
            s.spectral_resolution = d.spectral_resolution;
        }
        if usize::from(s.audio_driver) >= AUDIO_DRIVERS.len() {
            s.audio_driver = d.audio_driver;
        }
        if !(0.0..=1.0).contains(&s.metronome_level) {
            s.metronome_level = d.metronome_level;
        }
        if !(0.0..=1.0).contains(&s.rack_tab_place) {
            s.rack_tab_place = d.rack_tab_place;
        }
        s.displayer.sanitize();
        // A a height must be a size, which the panel then keeps within its range.
        for (h, default) in [
            (&mut s.preferred_kbd_size, d.preferred_kbd_size),
            (&mut s.recent_kbd_size, d.recent_kbd_size),
        ] {
            if !(h.is_finite() && *h >= 0.0) {
                *h = default;
            }
        }
        // A hand-moved control's place must be a number of U; a corrupt one opens at its default.
        for (shift, default) in [
            (&mut s.editor_ribbon_shift, d.editor_ribbon_shift),
            (&mut s.rack_tab_shift, d.rack_tab_shift),
            (&mut s.graph_tab_shift, d.graph_tab_shift),
        ] {
            if !shift.is_finite() {
                *shift = default;
            }
        }
        if !ExportFormat::from_id(s.last_audio_format).is_some_and(ExportFormat::is_audio) {
            s.last_audio_format = d.last_audio_format;
        }
        if usize::from(s.keyboard_kind) >= KeyboardMode::ALL.len() {
            s.keyboard_kind = d.keyboard_kind;
        }
        if Sort::from_id(s.song_browser_ordering).is_none() {
            s.song_browser_ordering = d.song_browser_ordering;
        }
        if !GridSize::ALL.contains(&s.grid_size) {
            s.grid_size = d.grid_size;
        }
        // No device is called "": it would never connect.
        if s.midi_device.is_empty() {
            s.midi_device = d.midi_device;
        }
        if usize::from(s.sample_memory_limit) >= crate::sample_cache::MEMORY_LIMITS.len() {
            s.sample_memory_limit = d.sample_memory_limit;
        }
        if usize::from(s.saved_playback_memory) >= crate::audio_engine::saved::MEMORY.len() {
            s.saved_playback_memory = d.saved_playback_memory;
        }
        if s.sample_rate != 0 && !crate::song::SAMPLE_RATES.contains(&s.sample_rate) {
            s.sample_rate = d.sample_rate;
        }
        if usize::from(s.screen_orientation) >= ORIENTATIONS.len() {
            s.screen_orientation = d.screen_orientation;
        }
        if usize::from(s.keep_screen_on) >= SCREEN_ON.len() {
            s.keep_screen_on = d.keep_screen_on;
        }
        if !VERSION_SIZE_LIMITS.contains(&s.version_size_limit) {
            s.version_size_limit = d.version_size_limit;
        }
        if !INPUT_GAIN_DB.contains(&s.input_gain_db) {
            s.input_gain_db = d.input_gain_db;
        }
        if !EDITOR_RESOLUTIONS.contains(&s.plugin_editor_resolution) {
            s.plugin_editor_resolution = d.plugin_editor_resolution;
        }
        s
    }

    /// The full-screen plugin editor's resolution as a factor of the screen's pixels (`Plugin editor resolution:`).
    pub fn editor_resolution(&self) -> f32 {
        let percent = match EDITOR_RESOLUTIONS.contains(&self.plugin_editor_resolution) {
            true => self.plugin_editor_resolution,
            false => 100,
        };
        f32::from(percent) / 100.0
    }

    /// The theme in use: [`Self::custom_theme`]'s, else the built-in one `theme` names.
    pub fn theme(&self) -> Theme {
        Theme::from_json(&self.custom_theme).unwrap_or_else(|_| theme_by_id(self.theme))
    }

    /// The `ActivityInfo.SCREEN_ORIENTATION_*` constant `Screen orientation:` asks the Android activity for (an
    /// unknown index is `Auto`'s).
    pub fn android_orientation(&self) -> i32 {
        let item = ORIENTATIONS.get(usize::from(self.screen_orientation));
        item.unwrap_or(&ORIENTATIONS[0]).1
    }

    /// Whether `Keep screen on:` keeps the screen on now, `playing` or not (an unknown index is the default's).
    pub fn screen_on(&self, playing: bool) -> bool {
        match self.keep_screen_on {
            0 => true,
            2 => false,
            _ => playing,
        }
    }

    /// The `Keyboard` choice the `keyboardKind` setting names (an unknown one is `Classic`).
    pub fn keyboard_kind(&self) -> KeyboardMode {
        (KeyboardMode::ALL.get(usize::from(self.keyboard_kind)))
            .copied()
            .unwrap_or_default()
    }

    /// The Modules picker's ordering at an opening: the one `ModuleBrowserOrdering` names, else `Category`.
    pub fn module_ordering(&self) -> ModuleOrdering {
        ModuleOrdering::from_id(self.module_browser_ordering).unwrap_or_default()
    }

    /// The SoundFont patch picker's ordering at an opening: the one `SoundFontPatchOrdering` names, else `Default`.
    pub fn patch_ordering(&self) -> PatchOrdering {
        PatchOrdering::from_id(self.sound_font_patch_ordering)
    }

    /// The SONGS page's order the `SongBrowserOrdering` setting names (an unknown one is `A-Z`).
    pub fn song_ordering(&self) -> Sort {
        Sort::from_id(self.song_browser_ordering).unwrap_or_default()
    }

    /// Writes the settings to `storage`. The caller flushes it.
    pub fn save(&self, storage: &mut dyn eframe::Storage) {
        let json = serde_json::to_string(self).expect("plain data always serialises");
        storage.set_string(STORAGE_KEY, json);
    }
}

/// The demo-song set this build puts into the songs folder ([`Settings::demo_songs_version`]).
pub const DEMO_SONGS_VERSION: i32 = 2;

/// Moves the values of the preference keys that newer ones replaced to those, where they hold nothing yet: the panel
/// heights move to the `…Cells` keys (ours were in U already), and `demoSongsRestored` becomes the current demo-song
/// set. The former keys are read no more and go with the next save.
fn migrate_keys(fields: &mut Map<String, Value>, android: bool) {
    for (old, new) in [
        ("preferredKbdSize", "preferredKbdSizeCells"),
        ("recentKbdSize", "recentKbdSizeCells"),
    ] {
        if let Some(value) = fields.remove(old)
            && !fields.contains_key(new)
        {
            fields.insert(new.into(), value);
        }
    }
    if fields.remove("demoSongsRestored") == Some(Value::Bool(true))
        && !fields.contains_key("demoSongsVersion")
    {
        fields.insert("demoSongsVersion".into(), DEMO_SONGS_VERSION.into());
    }
    // Honeydew change (#129, #130): the earlier inverted latency toggle, which compensated unless TRUE, becomes the
    // ON-compensates one, compensation kept.
    if let Some(toggle) = fields.remove("reclatency")
        && !fields.contains_key("recLatencyCompensation")
    {
        let compensates = toggle != Value::Bool(true);
        fields.insert("recLatencyCompensation".into(), compensates.into());
    }
    // Honeydew change (#145, #156): `multithreaded` did nothing on Android before 0.5.5; there an On saved then loads
    // off once, so nobody lands in the experimental multi-core racks unknowingly. The desktop keeps its choice.
    if let Some(on) = fields.remove("multithreaded")
        && !fields.contains_key("multiCore")
    {
        let kept = on == Value::Bool(true) && !android;
        fields.insert("multiCore".into(), kept.into());
    }
}

/// The key a settings store answers (with anything) while its last flush failed: what it could not write waits in
/// memory, and [`eframe::Storage::flush`] returns nothing to say so.
pub const UNFLUSHED_KEY: &str = "honeydew.unflushed";

/// `storage`'s last flush failed ([`UNFLUSHED_KEY`]): the app tries again.
pub fn unflushed(storage: &dyn eframe::Storage) -> bool {
    storage.get_string(UNFLUSHED_KEY).is_some()
}

/// The app's settings store: a JSON file natively, local storage on the web. `None` when there is nowhere to keep
/// a file (no `XDG_CONFIG_HOME`, `APPDATA` or `HOME`); the settings then last for the session. What the app kept under
/// its former name carries over: the folder ([`open_storage`]) and the keys ([`migrate_legacy_keys`]).
pub fn storage() -> Option<Box<dyn eframe::Storage>> {
    #[cfg(target_arch = "wasm32")]
    {
        let mut storage = WebStorage::default();
        migrate_legacy_keys(&mut storage);
        Some(Box::new(storage))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        #[cfg(target_os = "android")]
        let dir = crate::android::data_dir();
        #[cfg(target_os = "ios")]
        let dir = crate::ios::data_dir();
        #[cfg(not(mobile))]
        let dir = config_dir(|key| std::env::var_os(key));
        dir.map(|dir| open_storage(&dir))
    }
}

/// The settings file's name in the app's folder. On Android that folder is the app data folder, the user folder before
/// it moved out ([`crate::ui::main_menu::user_dir`]), which leaves the file there.
#[cfg(not(target_arch = "wasm32"))]
pub const SETTINGS_FILE: &str = "storage.json";

/// The settings file in the app's folder in the config folder `dir`, which the folder of the app's former name becomes
/// the first time ([`crate::migrate_legacy_dir_once`]), with the values of the former keys carried over.
#[cfg(not(target_arch = "wasm32"))]
fn open_storage(dir: &std::path::Path) -> Box<dyn eframe::Storage> {
    let app = crate::migrate_legacy_dir_once(
        &dir.join(crate::LEGACY_APP_NAME),
        &dir.join(crate::APP_NAME),
    );
    let mut storage = FileStorage::open(app.join(SETTINGS_FILE));
    migrate_legacy_keys(&mut storage);
    Box::new(storage)
}

/// The user's config directory, from the environment variables `var` reads: `XDG_CONFIG_HOME`, else `APPDATA`, else
/// `HOME/.config`. Unset, empty and relative values are skipped (the XDG spec ignores a relative `XDG_CONFIG_HOME`).
#[cfg(all(not(target_arch = "wasm32"), not(mobile)))]
fn config_dir(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    // ponytail: ~/.config on macOS too, rather than ~/Library/Application Support.
    let path = |key| {
        var(key)
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    path("XDG_CONFIG_HOME")
        .or_else(|| path("APPDATA"))
        .or_else(|| Some(path("HOME")?.join(".config")))
}

/// The browser's local storage, through eframe's helpers. Writes stay in memory until [`flush`](Self::flush), as in
/// [`FileStorage`], so a slider drag doesn't write local storage every frame.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct WebStorage(std::collections::BTreeMap<String, String>);

#[cfg(target_arch = "wasm32")]
impl eframe::Storage for WebStorage {
    /// [`UNFLUSHED_KEY`] while a value waits for the next flush.
    fn get_string(&self, key: &str) -> Option<String> {
        if key == UNFLUSHED_KEY {
            return (!self.0.is_empty()).then(String::new);
        }
        let unflushed = self.0.get(key).cloned();
        unflushed.or_else(|| eframe::web::storage::local_storage_get(key))
    }

    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }

    /// Stores each value with `setItem`, whose failure (the quota full, storage disabled) is logged and keeps the
    /// value for the next flush ([`write_unsaved`]).
    fn flush(&mut self) {
        let storage = web_sys::window().and_then(|w| w.local_storage().ok().flatten());
        write_unsaved(&mut self.0, |key, value| {
            let stored = match &storage {
                Some(storage) => storage.set_item(key, value),
                None => Err("no local storage".into()),
            };
            stored
                .map_err(|err| web_sys::console::error_2(&format!("{key} not saved:").into(), &err))
                .is_ok()
        });
    }
}

/// Writes each of `unsaved` with `set`, which says whether it was stored. What was not (the web's quota full) stays
/// unsaved: it reads back from memory, and the next flush tries it again.
#[cfg(any(test, target_arch = "wasm32"))]
fn write_unsaved(
    unsaved: &mut std::collections::BTreeMap<String, String>,
    mut set: impl FnMut(&str, &str) -> bool,
) {
    unsaved.retain(|key, value| !set(key, value));
}

/// A storage kept as one JSON object of strings in a file. Writes stay in memory until [`flush`](Self::flush).
#[cfg(not(target_arch = "wasm32"))]
pub struct FileStorage {
    path: std::path::PathBuf,
    map: std::collections::BTreeMap<String, String>,
    /// The last flush failed ([`UNFLUSHED_KEY`]).
    unflushed: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileStorage {
    /// The storage in the file at `path`. A missing or damaged file reads as empty; the first flush creates or
    /// replaces it.
    pub fn open(path: std::path::PathBuf) -> Self {
        let map = std::fs::read_to_string(&path)
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        Self {
            path,
            map,
            unflushed: false,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl eframe::Storage for FileStorage {
    /// [`UNFLUSHED_KEY`] while the last flush failed.
    fn get_string(&self, key: &str) -> Option<String> {
        if key == UNFLUSHED_KEY {
            return self.unflushed.then(String::new);
        }
        self.map.get(key).cloned()
    }

    fn set_string(&mut self, key: &str, value: String) {
        self.map.insert(key.to_owned(), value);
    }

    /// Writes the file whole or not at all ([`crate::project_files::write_atomic`]: a new temp file, synced, renamed
    /// over the old one). A failure is logged, and the values stay in memory for the next flush ([`UNFLUSHED_KEY`]).
    fn flush(&mut self) {
        let json = serde_json::to_string_pretty(&self.map).expect("strings always serialise");
        let result = (self.path.parent())
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| crate::project_files::write_atomic(&self.path, json.as_bytes()));
        self.unflushed = result.is_err();
        if let Err(err) = result {
            eprintln!("settings not saved to {}: {err}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// An in-memory storage.
    #[derive(Default)]
    struct Mem(HashMap<String, String>);

    impl eframe::Storage for Mem {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }

        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_owned(), value);
        }

        fn flush(&mut self) {}
    }

    fn stored(json: &str) -> Mem {
        let mut mem = Mem::default();
        mem.0.insert(STORAGE_KEY.into(), json.into());
        mem
    }

    /// Every field away from its default.
    fn changed() -> Settings {
        let d = Settings::default();
        Settings {
            midi_device: "Keys 49".into(),
            multi_core: !d.multi_core,
            mcp_enabled: !d.mcp_enabled,
            mcp_port: 57999,
            mcp_wifi: !d.mcp_wifi,
            mcp_allow_edits: !d.mcp_allow_edits,
            mcp_allow_files: !d.mcp_allow_files,
            mcp_keep_running: !d.mcp_keep_running,
            mcp_activity_alerts: !d.mcp_activity_alerts,
            mcp_token: String::new(),
            low_latency: if d.low_latency == 0 { 1 } else { 0 },
            background_audio: !d.background_audio,
            sound_mode: SOUND_MODES
                .get(1)
                .map(|&(id, _)| id)
                .unwrap_or(d.sound_mode),
            low_latency_mode: !d.low_latency_mode,
            audio_driver: 2,
            latency_compensation: !d.latency_compensation,
            multitrack_recording: !d.multitrack_recording,
            count_in: !d.count_in,
            rec_metronome: !d.rec_metronome,
            metronome_level: 0.25,
            theme: 6,
            custom_theme: crate::theme::theme_by_id(4).to_json(),
            ui_scale: 145,
            animations: false,
            inertia: false,
            ghost_notes: !d.ghost_notes,
            key_names: !d.key_names,
            middle_c_is_c4: !d.middle_c_is_c4,
            range_labels: !d.range_labels,
            continuous_scroll: !d.continuous_scroll,
            hardware_meters: !d.hardware_meters,
            lock_pads: !d.lock_pads,
            last_audio_format: 5,
            show_two_rows: !d.show_two_rows,
            preferred_kbd_size: 7.5,
            recent_kbd_size: 9.25,
            show_wheels: !d.show_wheels,
            keyboard_kind: 3,
            demo_songs_version: 2,
            whats_new_seen: "5.0".into(),
            sound_font_patch_ordering: 1,
            module_browser_ordering: 1,
            song_browser_ordering: 2,
            import_notice_accepted: !d.import_notice_accepted,
            plugin_folders: vec!["/plugins".into()],
            sounds_notice_seen: "0.1.4".into(),
            automation_value_snap: ValueSnap {
                on: false,
                grid: crate::ui::automation::value::ValueGrid::Percent(10),
            },
            midi_note_effects: !d.midi_note_effects,
            velocity_snap: ValueSnap {
                on: true,
                grid: crate::ui::automation::value::ValueGrid::Steps,
            },
            pan_snap: ValueSnap {
                on: true,
                grid: crate::ui::automation::value::ValueGrid::Percent(25),
            },
            sample_memory_limit: 3,
            saved_playback_memory: 4,
            play_from_saved: !d.play_from_saved,
            sample_rate: 48_000,
            screen_orientation: 2,
            keep_screen_on: 0,
            play_in_background: !d.play_in_background,
            last_song: "/songs/Beat.flm".into(),
            interrupted_loading: true,
            grid_size: GridSize::Note(16, true),
            generate_panel: vec![2, 7, 0, 0, 1, 1, 0, 0, 0, 0],
            piano_roll_script: "notes = []\n".into(),
            version_size_limit: 4096,
            audio_input: "USB".into(),
            check_updates: !d.check_updates,
            sounds_mobile_data: !d.sounds_mobile_data,
            sounds_asked: !d.sounds_asked,
            plugin_editor_resolution: 50,
            performance_overlay: !d.performance_overlay,
            show_displayer_button: !d.show_displayer_button,
            performance_overlay_at: Some([0.25, 0.5]),
            editor_ribbon_shift: -1.5,
            rack_tab_shift: 2.25,
            graph_tab_shift: -3.5,
            picker_keys: !d.picker_keys,
            maximized_keys: !d.maximized_keys,
            module_dropdown: !d.module_dropdown,
            rack_tab_place: 0.25,
            write_tags: !d.write_tags,
            input_gain_db: 6.5,
            library_folders: vec!["/storage/emulated/0/Music".into()],
            analyzer_refresh_hz: 0,
            spectral_resolution: 5,
            midi_output: "Synth".into(),
            midi_clock_sync: !d.midi_clock_sync,
            low_end: !d.low_end,
            free_playlist: !d.free_playlist,
            tour_seen: !d.tour_seen,
            low_end_restore: Some(LowEndRestore {
                animations: true,
                inertia: false,
                analyzer_refresh_hz: 45,
                play_from_saved: true,
            }),
            analyzer_skip_hidden: !d.analyzer_skip_hidden,
            analyzer_light_pitch: !d.analyzer_light_pitch,
            folder_shortcuts: vec!["Songs|My Samples/Drums".into()],
            hidden_shortcuts: vec!["SuperSaw|My Presets/SuperSaw".into()],
            pinned_modules: vec!["module:32".into()],
            recent_modules: vec!["synth:4".into(), "module:8".into()],
            displayer: crate::displayer::DisplayerSettings {
                source: crate::displayer::Source::Video,
                video: "/videos/clip.mp4".into(),
                start: 1.5,
                looped: false,
                display: crate::displayer::Display::Background,
                window: Some([0.1, 0.2, 0.5, 0.4]),
                ..Default::default()
            },
        }
    }

    #[test]
    fn defaults_are_the_device_state() {
        let d = Settings::default();
        // The rows that default on, and the count-in.
        assert!(
            d.ghost_notes && d.range_labels && d.hardware_meters && d.count_in && d.rec_metronome
        );
        assert!(d.picker_keys && d.maximized_keys);
        // The latency toggle is ON: it compensates.
        assert!(d.latency_compensation);
        // The other toggles are off.
        assert!(!d.multi_core && d.low_latency == 0 && !d.background_audio);
        assert!(!d.multitrack_recording);
        assert!(!d.key_names && !d.middle_c_is_c4 && !d.continuous_scroll);
        assert!(!d.module_dropdown);
        // `NATIVE`, `Classic Gray`, `100%`.
        assert_eq!(d.sound_mode, DEFAULT_SOUND_MODE);
        assert_eq!(d.theme, 0);
        assert_eq!(d.ui_scale, 100);
        // `Animation`: `Full`.
        assert!(d.animations && d.inertia);
        assert_eq!(d.metronome_level, 0.5);
        // The last export format: WAV.
        assert_eq!(d.last_audio_format, 2);
        // One keyboard row, a 5 U panel.
        assert!(!d.show_two_rows);
        assert_eq!(d.preferred_kbd_size, 5.0);
        // Both panel sizes default to 5 U.
        assert_eq!(d.recent_kbd_size, 5.0);
        assert!(!d.show_wheels);
        assert_eq!(
            (d.keyboard_kind, d.keyboard_kind()),
            (0, KeyboardMode::Classic)
        );
        // The drum pads are locked.
        assert!(d.lock_pads);
        // The demo songs are not out until the first run puts them there.
        assert_eq!(d.demo_songs_version, 0);
        assert_eq!(
            (d.whats_new_seen.as_str(), d.sound_font_patch_ordering),
            ("", -1)
        );
        // The first import asks first.
        assert!(!d.import_notice_accepted);
    }

    #[test]
    fn low_end_mode_lightens_and_gives_back_what_it_changed() {
        let d = Settings::default();
        let mut s = d.clone();
        s.set_low_end(true);
        assert!(s.low_end && !s.animations && !s.inertia && s.play_from_saved);
        assert_eq!(s.analyzer_refresh_hz, LOW_END_REFRESH_HZ);
        s.set_low_end(false);
        assert_eq!(s, d);
        // A setting changed meanwhile keeps the change.
        s.set_low_end(true);
        s.animations = true;
        s.set_low_end(false);
        assert!(s.animations && !s.inertia);
        assert_eq!(s.analyzer_refresh_hz, d.analyzer_refresh_hz);
        s.inertia = true;
        // No limit before: none again.
        s.analyzer_refresh_hz = 0;
        s.set_low_end(true);
        assert_eq!(s.analyzer_refresh_hz, LOW_END_REFRESH_HZ);
        s.set_low_end(false);
        assert_eq!(s.analyzer_refresh_hz, 0);
    }

    #[test]
    fn settings_survive_a_save_and_load() {
        let mut mem = Mem::default();
        let s = changed();
        assert_ne!(s, Settings::default());
        s.save(&mut mem);
        assert_eq!(Settings::load(&mem), s);
    }

    #[test]
    fn nothing_stored_or_garbage_loads_the_defaults() {
        assert_eq!(Settings::load(&Mem::default()), Settings::default());
        assert_eq!(Settings::load(&stored("not json")), Settings::default());
        assert_eq!(Settings::load(&stored("[1, 2]")), Settings::default());
    }

    /// Honeydew change (#129, #130): the latency toggle is ON while it compensates. The earlier inverted `reclatency`
    /// (compensating while FALSE or unset) moves to its own key once, compensation kept: shown ON where it ran.
    #[test]
    fn the_inverted_latency_toggle_moves_once_and_keeps_whether_it_compensates() {
        for (json, want) in [
            (r#"{"reclatency": true}"#, false),
            (r#"{"reclatency": false}"#, true),
            ("{}", true),
            (r#"{"recLatencyCompensation": false}"#, false),
            // Moved already: the old key, left by an older version, changes nothing.
            (
                r#"{"recLatencyCompensation": true, "reclatency": true}"#,
                true,
            ),
        ] {
            let s = Settings::load(&stored(json));
            assert_eq!(s.latency_compensation, want, "{json}");
            let mut mem = Mem::default();
            s.save(&mut mem);
            let saved = mem.0.get(STORAGE_KEY).cloned().unwrap_or_default();
            assert!(!saved.contains("\"reclatency\""), "{saved}");
            assert_eq!(Settings::load(&mem).latency_compensation, want, "{json}");
        }
    }

    #[test]
    fn missing_fields_are_defaults_and_unknown_ones_are_ignored() {
        let s = Settings::load(&stored(r#"{"middlec4": true, "someday": 7}"#));
        assert_eq!(
            s,
            Settings {
                middle_c_is_c4: true,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn one_unreadable_field_does_not_take_the_others_with_it() {
        let s = Settings::load(&stored(
            r#"{"soundModeAndr":300,"uiscale":-1,"ghostnotes":false}"#,
        ));
        assert_eq!(
            s,
            Settings {
                ghost_notes: false,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn out_of_range_values_load_as_defaults() {
        let s = Settings::load(&stored(
            r#"{"theme": 9, "uiscale": 9, "soundModeAndr": 4, "mtmlevel": 1.5, "recInputGainDb": 30, "ghostnotes": false}"#,
        ));
        assert_eq!(
            s,
            Settings {
                ghost_notes: false,
                ..Settings::default()
            }
        );
        // A keyboard height that is no size: 5 U.
        for json in [
            r#"{"preferredKbdSizeCells": -1, "recentKbdSizeCells": -2}"#,
            r#"{"preferredKbdSizeCells": "6", "recentKbdSizeCells": "7"}"#,
        ] {
            let s = Settings::load(&stored(json));
            assert_eq!(
                (s.preferred_kbd_size, s.recent_kbd_size),
                (5.0, 5.0),
                "{json}"
            );
        }
        // A kind past `Strum` is `Classic`; `Strum` stays.
        for (json, want) in [(r#"{"keyboardKind": 4}"#, 0), (r#"{"keyboardKind": 3}"#, 3)] {
            assert_eq!(Settings::load(&stored(json)).keyboard_kind, want, "{json}");
        }
        // The last valid ones stay.
        let s = Settings::load(&stored(
            r#"{"theme": 8, "uiscale": 8, "soundModeAndr": 0, "mtmlevel": 1.0}"#,
        ));
        assert_eq!(
            (s.theme, s.ui_scale, s.sound_mode, s.metronome_level),
            (8, 60, 0, 1.0)
        );
        // `uiscalefactor` is kept in 60–200 %; a missing or zero one takes the old `uiscale` index's factor.
        for (json, want) in [
            (r#"{"uiscalefactor": 250}"#, 200),
            (r#"{"uiscalefactor": 30, "uiscale": 2}"#, 60),
            (r#"{"uiscalefactor": 0, "uiscale": 2}"#, 125),
            (r#"{"uiscalefactor": 145, "uiscale": 2}"#, 145),
            (r#"{"uiscale": 6}"#, 175),
        ] {
            assert_eq!(Settings::load(&stored(json)).ui_scale, want, "{json}");
        }
        // The last export format is an audio format's id: FLM (0), MIDI (1) and no format (4) are WAV; FLAC (5) stays.
        for (id, want) in [(0, 2), (1, 2), (4, 2), (9, 2), (5, 5), (3, 3)] {
            let s = Settings::load(&stored(&format!(r#"{{"lastAudioFileFormat": {id}}}"#)));
            assert_eq!(s.last_audio_format, want, "{id}");
        }
    }

    #[test]
    fn the_keys_newer_ones_replaced_are_read_once_into_those() {
        // The panel heights (ours in U already) keep their values; a set demo flag is the current set. A save writes
        // only the new keys.
        let mut mem = stored(
            r#"{"preferredKbdSize": 7.5, "recentKbdSize": 6.25, "demoSongsRestored": true}"#,
        );
        let s = Settings::load(&mem);
        assert_eq!((s.preferred_kbd_size, s.recent_kbd_size), (7.5, 6.25));
        assert_eq!(s.demo_songs_version, DEMO_SONGS_VERSION);
        s.save(&mut mem);
        for old in ["KbdSize\"", "demoSongsRestored"] {
            assert!(!mem.0[STORAGE_KEY].contains(old), "{old}");
        }
        // A new key wins over its old one.
        let s = Settings::load(&stored(
            r#"{"preferredKbdSize": 7.5, "preferredKbdSizeCells": 6.0, "demoSongsRestored": false}"#,
        ));
        assert_eq!((s.preferred_kbd_size, s.demo_songs_version), (6.0, 0));
    }

    #[test]
    fn keep_screen_on_is_while_playing_by_default_and_an_unknown_index_is_that_too() {
        let d = Settings::default();
        assert_eq!(SCREEN_ON[usize::from(d.keep_screen_on)], "While playing");
        assert!(d.screen_on(true) && !d.screen_on(false));
        assert!(d.play_in_background && !d.mcp_keep_running);
        let mem = stored(r#"{"keepScreenOn": 9}"#);
        assert_eq!(Settings::load(&mem).keep_screen_on, 1);
        let always = Settings {
            keep_screen_on: 0,
            ..d.clone()
        };
        assert!(always.screen_on(false));
        let off = Settings {
            keep_screen_on: 2,
            ..d
        };
        assert!(!off.screen_on(true));
    }

    #[test]
    fn the_screen_orientation_is_stored_by_index_and_asks_android_for_its_constant() {
        // `ActivityInfo`: FULL_USER 13, SENSOR_PORTRAIT 7, SENSOR_LANDSCAPE 6. An unknown index loads as `Auto`.
        assert_eq!(Settings::default().android_orientation(), 13);
        for (index, want) in [(1, 7), (2, 6), (0, 13)] {
            let mut mem = Mem::default();
            Settings {
                screen_orientation: index,
                ..Settings::default()
            }
            .save(&mut mem);
            let json: serde_json::Value = serde_json::from_str(&mem.0[STORAGE_KEY]).unwrap();
            assert_eq!(json["screenOrientation"], index);
            assert_eq!(Settings::load(&mem).android_orientation(), want, "{index}");
        }
        let s = Settings::load(&stored(r#"{"screenOrientation": 3}"#));
        assert_eq!((s.screen_orientation, s.android_orientation()), (0, 13));
    }

    #[test]
    fn the_modules_sort_is_stored_under_module_browser_ordering_by_its_id() {
        use crate::ui::modules_browser::ModuleOrdering::{self, AZ, Category, TopLevel};
        // Missing is −1, which names no ordering, so the Modules picker opens in Category; a stored id (A-Z 1, Top
        // Level 2, Category 3) opens in that ordering.
        let d = Settings::default();
        assert_eq!(ModuleOrdering::from_id(d.module_browser_ordering), None);
        assert_eq!(d.module_ordering(), Category);
        let mut mem = Mem::default();
        Settings {
            module_browser_ordering: AZ.id(),
            ..d
        }
        .save(&mut mem);
        let json: serde_json::Value = serde_json::from_str(&mem.0[STORAGE_KEY]).unwrap();
        assert_eq!(json["ModuleBrowserOrdering"], 1);
        assert_eq!(Settings::load(&mem).module_ordering(), AZ);
        for (id, want) in [
            (-1, Category),
            (0, Category),
            (2, TopLevel),
            (3, Category),
            (7, Category),
        ] {
            let s = Settings::load(&stored(&format!(r#"{{"ModuleBrowserOrdering": {id}}}"#)));
            assert_eq!(s.module_ordering(), want, "{id}");
        }
    }

    #[test]
    fn the_soundfont_patch_sort_is_stored_under_sound_font_patch_ordering_by_its_id() {
        // Missing is −1, `Default` (file order); `Default` is stored as 0, `A-Z` as 1; any other id is `Default`.
        let d = Settings::default();
        assert_eq!(d.patch_ordering(), PatchOrdering::Default);
        let mut mem = Mem::default();
        Settings {
            sound_font_patch_ordering: PatchOrdering::AZ.id(),
            ..d
        }
        .save(&mut mem);
        let json: serde_json::Value = serde_json::from_str(&mem.0[STORAGE_KEY]).unwrap();
        assert_eq!(json["SoundFontPatchOrdering"], 1);
        assert_eq!(Settings::load(&mem).patch_ordering(), PatchOrdering::AZ);
        for (id, want) in [
            (-1, PatchOrdering::Default),
            (0, PatchOrdering::Default),
            (7, PatchOrdering::Default),
        ] {
            let s = Settings::load(&stored(&format!(r#"{{"SoundFontPatchOrdering": {id}}}"#)));
            assert_eq!(s.patch_ordering(), want, "{id}");
        }
        assert_eq!(PatchOrdering::Default.id(), 0);
    }

    #[test]
    fn the_songs_sort_is_stored_under_song_browser_ordering_a_z_by_default() {
        use crate::ui::main_menu::Sort;
        // Stored by its place in `Sort`'s menu.
        assert_eq!(Settings::default().song_ordering(), Sort::AZ);
        let mut mem = Mem::default();
        Settings {
            song_browser_ordering: Sort::Recent.id(),
            ..Settings::default()
        }
        .save(&mut mem);
        let json: serde_json::Value = serde_json::from_str(&mem.0[STORAGE_KEY]).unwrap();
        assert_eq!(json["SongBrowserOrdering"], 2);
        assert_eq!(Settings::load(&mem).song_ordering(), Sort::Recent);
        // An ordering past `Recent` is `A-Z`.
        let s = Settings::load(&stored(r#"{"SongBrowserOrdering": 3}"#));
        assert_eq!(s.song_browser_ordering, 0);
    }

    #[test]
    fn the_midi_device_defaults_to_any_and_is_stored_under_midi_device() {
        use crate::midi::device::MidiChoice;
        let d = Settings::default();
        assert_eq!(d.midi_device, "Any available");
        assert_eq!(MidiChoice::from_label(&d.midi_device), MidiChoice::Any);
        let mut mem = Mem::default();
        for label in ["<no midi input>", "Keys 49"] {
            Settings {
                midi_device: label.into(),
                ..Settings::default()
            }
            .save(&mut mem);
            let json: serde_json::Value = serde_json::from_str(&mem.0[STORAGE_KEY]).unwrap();
            assert_eq!(json["MidiDevice"], label);
            assert_eq!(Settings::load(&mem).midi_device, label);
        }
    }

    #[test]
    fn a_stored_device_name_survives_a_load_and_a_save_when_the_device_is_gone() {
        // Nothing here knows which devices exist: the name is kept so that the device reconnects when it returns.
        let mut mem = stored(r#"{"MidiDevice":"Gone Keys 49","ghostnotes":false}"#);
        let s = Settings::load(&mem);
        assert_eq!(s.midi_device, "Gone Keys 49");
        s.save(&mut mem);
        assert_eq!(Settings::load(&mem).midi_device, "Gone Keys 49");
    }

    #[test]
    fn an_empty_or_unreadable_device_name_loads_as_any_available() {
        for json in [
            r#"{"MidiDevice":""}"#,
            r#"{"MidiDevice":5}"#,
            r#"{"MidiDevice":null}"#,
            r#"{}"#,
        ] {
            assert_eq!(Settings::load(&stored(json)), Settings::default(), "{json}");
        }
        // One bad field does not take the device with it.
        let s = Settings::load(&stored(r#"{"MidiDevice":"Keys 49","theme":"x"}"#));
        assert_eq!(s.midi_device, "Keys 49");
    }

    #[test]
    fn values_under_the_former_keys_move_to_the_new_ones_and_stay_under_the_old() {
        use crate::recording::routing;
        use eframe::Storage as _;
        let mut mem = Mem::default();
        mem.set_string("studio.settings", r#"{"MidiDevice":"Keys 49"}"#.into());
        mem.set_string("studio.routingPrefs", "{}".into());
        migrate_legacy_keys(&mut mem);
        assert_eq!(Settings::load(&mem).midi_device, "Keys 49");
        assert_eq!(mem.get_string(routing::STORAGE_KEY).as_deref(), Some("{}"));
        assert!(mem.0.contains_key("studio.settings") && mem.0.contains_key("studio.routingPrefs"));
        // A value under the new key wins, and nothing is made from nothing.
        let mut mem = stored(r#"{"MidiDevice":"New"}"#);
        mem.set_string("studio.settings", r#"{"MidiDevice":"Old"}"#.into());
        migrate_legacy_keys(&mut mem);
        assert_eq!(Settings::load(&mem).midi_device, "New");
        assert_eq!(mem.get_string(routing::STORAGE_KEY), None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_settings_of_the_former_name_open_from_the_renamed_folder() {
        let dir = std::env::temp_dir().join(format!("br-open-storage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let old = dir.join("Studio");
        std::fs::create_dir_all(&old).unwrap();
        let file = serde_json::json!({ "studio.settings": r#"{"MidiDevice":"Keys 49"}"# });
        std::fs::write(old.join("storage.json"), file.to_string()).unwrap();
        let storage = open_storage(&dir);
        assert_eq!(Settings::load(&*storage).midi_device, "Keys 49");
        assert!(dir.join("Honeydew").join("storage.json").is_file());
        assert!(!old.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_config_dir_skips_unset_empty_and_relative_variables() {
        use std::path::PathBuf;
        let dir = |vars: &[(&str, &str)]| {
            let vars: Vec<(String, String)> =
                vars.iter().map(|&(k, v)| (k.into(), v.into())).collect();
            config_dir(|key| vars.iter().find(|(k, _)| k == key).map(|(_, v)| v.into()))
        };
        assert_eq!(dir(&[]), None);
        assert_eq!(
            dir(&[("HOME", "/home/a")]),
            Some(PathBuf::from("/home/a/.config"))
        );
        assert_eq!(
            dir(&[("XDG_CONFIG_HOME", "/cfg"), ("HOME", "/home/a")]),
            Some(PathBuf::from("/cfg"))
        );
        // The XDG spec: a relative XDG_CONFIG_HOME is invalid and ignored.
        for xdg in ["", "relative/cfg"] {
            assert_eq!(
                dir(&[("XDG_CONFIG_HOME", xdg), ("HOME", "/home/a")]),
                Some(PathBuf::from("/home/a/.config")),
                "{xdg:?}"
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_file_storage_keeps_values_across_opens_once_flushed() {
        use eframe::Storage as _;
        let dir =
            std::env::temp_dir().join(format!("honeydew-settings-test-{}", std::process::id()));
        let path = dir.join("nested").join("storage.json");
        let _ = std::fs::remove_dir_all(&dir);

        let mut file = FileStorage::open(path.clone());
        assert_eq!(file.get_string(STORAGE_KEY), None);
        changed().save(&mut file);
        assert_eq!(Settings::load(&file), changed());
        // Not on disk until flushed.
        assert_eq!(
            Settings::load(&FileStorage::open(path.clone())),
            Settings::default()
        );
        file.flush();
        assert_eq!(Settings::load(&FileStorage::open(path.clone())), changed());
        assert!(
            !path.with_file_name(".storage.json.tmp").exists(),
            "the temp file is left behind"
        );

        // A damaged file reads as empty, and the next flush replaces it.
        std::fs::write(&path, "{").unwrap();
        let mut file = FileStorage::open(path.clone());
        assert_eq!(file.get_string(STORAGE_KEY), None);
        file.set_string("k", "v".into());
        file.flush();
        assert_eq!(
            FileStorage::open(path).get_string("k").as_deref(),
            Some("v")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The settings file goes through the shared atomic writer, whose temp file is made new: a link left at a temp name
    /// (by a crash or another program) is never written through.
    #[cfg(unix)]
    #[test]
    fn a_flush_never_writes_through_a_link_at_a_temp_name() {
        use eframe::Storage as _;
        let tmp = crate::project_files::content::tests::Temp::new("fd4-settings-link");
        let path = tmp.0.join("storage.json");
        let victim = tmp.0.join("victim.txt");
        std::fs::write(&victim, b"mine").unwrap();
        for name in ["storage.json.tmp", ".storage.json.tmp"] {
            std::os::unix::fs::symlink(&victim, tmp.0.join(name)).unwrap();
        }
        let mut file = FileStorage::open(path.clone());
        file.set_string("k", "v".into());
        file.flush();
        assert_eq!(std::fs::read(&victim).unwrap(), b"mine");
        assert!(!std::fs::symlink_metadata(&path).unwrap().is_symlink());
        assert_eq!(
            FileStorage::open(path).get_string("k").as_deref(),
            Some("v")
        );
    }

    /// What the web's local storage refuses (its quota full) stays unsaved, to read back and to try again at the next
    /// flush; what it stored is done.
    #[test]
    fn a_value_the_storage_refuses_stays_for_the_next_flush() {
        let mut unsaved: std::collections::BTreeMap<String, String> = [("a", "1"), ("b", "2")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into();
        write_unsaved(&mut unsaved, |key, _| key == "a");
        assert_eq!(unsaved, [("b".to_owned(), "2".to_owned())].into());
        write_unsaved(&mut unsaved, |_, _| true);
        assert!(unsaved.is_empty());
    }

    /// A flush that fails says so ([`unflushed`]), for the app to try again, until one works.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_file_storage_says_its_flush_failed_until_one_works() {
        use eframe::Storage as _;
        let tmp = crate::project_files::content::tests::Temp::new("fo5-settings-flush");
        // The settings' folder is a file: nothing can be written there.
        let folder = tmp.0.join("app");
        std::fs::write(&folder, b"").unwrap();
        let mut file = FileStorage::open(folder.join("storage.json"));
        file.set_string("k", "v".into());
        assert!(!unflushed(&file));
        file.flush();
        assert!(unflushed(&file));
        std::fs::remove_file(&folder).unwrap();
        file.flush();
        assert!(!unflushed(&file));
        let stored = FileStorage::open(folder.join("storage.json"));
        assert_eq!(stored.get_string("k").as_deref(), Some("v"));
    }
}
