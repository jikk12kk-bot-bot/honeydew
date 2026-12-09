//! Plugins: Lemon Studio's own, built into the app on every platform ([`builtin`]), and third-party ones (VST3, VST2,
//! CLAP) on the desktop: scanning, an instance per plugin module of the song, the engines' share of it, the plugins'
//! own editors. Built on Lemon Studio's plugin hosts (`vendor/lemon-studio`).
//!
//! On the web and Android only the built-in plugins are hosted: a song's other plugin modules are kept as they are
//! (their state saved back untouched) and play nothing.
//!
//! Windows plugins on Linux: yabridge and its fork vstbridge wrap them as native Linux VST2 and VST3 plugins in
//! `~/.vst/yabridge` and `~/.vst3/yabridge`, which the default search folders include ([`scan::default_folders`]), so
//! they load like any Linux plugin.

pub mod builtin;
pub mod citrus_presets;
mod engine;
pub(crate) use engine::{begin_callback, lock_stats};
mod host;
pub mod presets;
#[cfg(plugin_host)]
pub mod scan;
mod window;
pub use host::*;

/// Lemon Studio's plugins' ids before upstream named them `org.lemonstudio.*` (Lemon Studio `385da7a`), by the id they
/// have now: what songs, presets and plugin lists written before then know them by. The rest of `org.openstudio.*` is
/// `org.lemonstudio.*` with the same name.
const RENAMED_IDS: [(&str, &str); 3] = [
    (
        "org.openstudio.open-sampler",
        "org.lemonstudio.lemon-sampler",
    ),
    (
        "org.openstudio.open-parametric-eq-2",
        "org.lemonstudio.lemon-parametric-eq",
    ),
    ("org.openstudio.open-3x-osc", "org.lemonstudio.lemon-trio"),
];

/// A plugin id (a CLAP id, `clap:` before it or not) as Lemon Studio names its plugins now: an old `org.openstudio.*`
/// id is its `org.lemonstudio.*` one ([`RENAMED_IDS`]); any other id is itself.
pub fn canonical_id(id: &str) -> std::borrow::Cow<'_, str> {
    const OLD: &str = "org.openstudio.";
    let (prefix, bare) = match id.split_once(':') {
        Some((format, bare)) => (&id[..=format.len()], bare),
        None => ("", id),
    };
    if let Some((_, new)) = RENAMED_IDS
        .iter()
        .find(|(old, _)| bare.eq_ignore_ascii_case(old))
    {
        return format!("{prefix}{new}").into();
    }
    match bare.get(..OLD.len()) {
        Some(head) if head.eq_ignore_ascii_case(OLD) && bare.len() > OLD.len() => {
            format!("{prefix}org.lemonstudio.{}", &bare[OLD.len()..]).into()
        }
        _ => id.into(),
    }
}

/// Whether plugin ids `a` and `b` name the same plugin, without case and taking an old Lemon Studio id for its new one
/// ([`canonical_id`]).
pub fn same_id(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || canonical_id(a).eq_ignore_ascii_case(&canonical_id(b))
}

/// The settings store's key for the scan results.
pub const CACHE_KEY: &str = "honeydew.pluginCache";

/// What a plugin is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PluginKind {
    Instrument,
    Effect,
}

/// The editor and processing facts a rack card shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    /// The plugin has an editor, and this platform has editor windows.
    pub has_editor: bool,
    pub editor_open: bool,
    /// Processing latency in frames; the engine has no delay compensation, so it is shown, not compensated.
    pub latency: u32,
    /// The plugin crashed or stopped itself: it plays silence (an instrument) or passes the sound (an effect).
    pub stopped: Option<String>,
    /// Its editor could not be opened, and why: the card offers it no more.
    pub editor_failed: Option<String>,
}

/// A rack module's plugin as the app thread sees it.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Live(Info),
    /// Not installed here, or it failed to start: the module keeps its state and saves it back.
    Missing(String),
}

/// An installed plugin the Modules browser offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Available {
    /// `format:id`.
    pub uid: String,
    pub name: String,
    pub vendor: String,
    /// "CLAP", "VST3" or "VST2".
    pub format: &'static str,
    pub kind: PluginKind,
}

/// A param change a plugin made itself (its editor), for the song: module param `param` (≥ 1) of the module with
/// instance id `instance_id` on the channel with id `channel_id`. `gesture`: 0 a press began, 1 a value, 2 the press
/// ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PluginMove {
    pub channel_id: i32,
    pub instance_id: i32,
    pub param: i32,
    pub value: f32,
    pub gesture: u8,
}

#[cfg(test)]
mod id_tests {
    use super::{canonical_id, same_id};

    /// Songs and presets from before Lemon Studio renamed its plugins still find them.
    #[test]
    fn an_old_lemon_studio_id_is_the_plugins_id_now() {
        assert_eq!(
            canonical_id("org.openstudio.open-3x-osc"),
            "org.lemonstudio.lemon-trio"
        );
        assert_eq!(
            canonical_id("clap:org.openstudio.open-sampler"),
            "clap:org.lemonstudio.lemon-sampler"
        );
        assert_eq!(
            canonical_id("ORG.OPENSTUDIO.open-parametric-eq-2"),
            "org.lemonstudio.lemon-parametric-eq"
        );
        assert_eq!(
            canonical_id("org.openstudio.press"),
            "org.lemonstudio.press"
        );
        assert_eq!(canonical_id("org.openstudio."), "org.openstudio.");
        assert_eq!(canonical_id("com.other.plugin"), "com.other.plugin");
        assert!(same_id("org.openstudio.tesla", "org.lemonstudio.tesla"));
        assert!(same_id(
            "clap:org.openstudio.open-3x-osc",
            "clap:org.lemonstudio.lemon-trio"
        ));
        assert!(!same_id("org.openstudio.press", "org.lemonstudio.tesla"));
        let trio = super::builtin::find("clap", "org.openstudio.open-3x-osc").map(|b| b.name);
        assert_eq!(trio, Some("Lemon Trio"));
        let eq = super::builtin::find("vst3", "4F70656E53747564696F506172455132").map(|b| b.name);
        assert_eq!(eq, Some("Lemon Parametric EQ"));
    }
}
