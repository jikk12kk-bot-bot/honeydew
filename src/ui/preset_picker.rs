//! The preset picker as the side browser panel: a module's presets, the rack presets, the drum kits or the chord sets,
//! from a root down through folders.
//!
//! - The root lists `My Files`, the whole user folder (only the files the picker loads in it), then its folder shortcuts
//!   ([`PresetPicker::with_shortcuts`], [`crate::ui::shortcuts`]), then `Default` (the module's init preset; the drum kit
//!   scope's built-in kit; the chord scope's `Major`) in a module, drum kit or chord scope. A rack has no init preset.
//!   Then, after `Recently Deleted` if it is there, the factory folders' folders and presets
//!   ([`PresetPicker::with_factory`]: `My Files, 808, 909, …`): every folder, then every preset, each kind from our own
//!   bank first ([`crate::content`]), then from imported content the user dropped in, folder by folder. They are
//!   read-only: no file action applies in them.
//! - A folder lists its folders, then the scope's preset files by name (the file stem): `A-Z` in the user's files, in
//!   index order (the bytes of their paths) in a factory folder. In a factory folder a folder sharing a listed program's
//!   or preset's name holds its samples, and is left out; in the user's files only a DW program's is (`read`).
//!
//! **Ordering.** At the root: the fixed rows, then the factory folders' folders, then their presets, each factory
//! folder's in index order. Inside `My Files` (and `Recently Deleted`) the rows are `A-Z`; a factory bank keeps the
//! index order, the bytewise path order.
//!
//! Our bank's rows come before imported content's, each in a section of its own (0.0.25): a `HONEYDEW` header over
//! ours and an `ORIGINAL CONTENT` header over theirs, shown where the root lists both ([`HONEYDEW_SECTION`],
//! [`ORIGINAL_SECTION`]). Rows of the same name in both banks both list, each in its section. The `A-Z` compare
//! is natural ([`natural`]: `Grand 2` before `Grand 10`), not the file browser's. The Original Content folder lists as
//! a factory folder, so its rows keep the bytes' order, our stand-in for an index.
//! - Down the left edge: `Search`, which keeps the rows whose name holds the query. No `Sort` (the folder rule above is
//!   the only ordering; the Modules picker's is its own) and no `Filter`.
//! - The header: at the root its title (the module's name, [`RACK_TITLE`], [`DRUMSET_TITLE`] or [`CHORD_SETS_TITLE`]);
//!   inside a folder the Back arrow and the breadcrumb, the root's title then each folder down to the open one, joined
//!   with " | ". Back, Ctrl+Up (`leaveFolder`) go up a folder; at the root the arrow is hidden.
//! - A pick stays picked: the caller may keep the picker open, turn the audition strip on over its row
//!   ([`PresetPicker::audition_on`]) or show the sample strip ([`PresetPicker::set_sample`]). Every list refresh (a
//!   folder entered or left, a search, select mode) turns the audition off and stops the sample. The current row is
//!   the last pick, or, in a folder above it, the folder it was picked through.
//! - [`PresetPicker::in_modules`]: a list shown in the Modules browser's place, in the same panel. Its header has the
//!   Back arrow at its root too, where Back gives [`PickerAction::Back`].
//! - A long press then a drag on an audio file's row drags the file out to the playlist ([`crate::ui::file_drag`]).
//! - A Honeydew addition (#109, #123): each folder and file row ends in its mark ([`Mark`]): a folder's `›`,
//!   a file's extension, an audio file's too.
//!
//! - [`PresetPicker::show_mut`] adds `Select` and the ≡ options menu below them, with the file browser's actions
//!   (SONGS' [`FileActions`]) on the user's files: inside `My Files` and `Recently Deleted`, dimmed at the root, whose
//!   `Default` is no file. A secondary tap (right click) on a row there enters select mode, selects the row and opens
//!   the ≡ menu at the pointer. `Delete` puts a preset into `Recently Deleted` at its place below the user folder; the root
//!   lists that copy of `My Files` as `Recently Deleted` once it exists, where `Restore` and `Delete permanently`
//!   apply. `Create folder` and `Rename` ask for the name in a field over the list; `Delete permanently` asks first,
//!   and a failure shows its message, each in a popup over the panel, which stays open.
//!
//! The caller keeps a [`PresetPicker`] while it is open and loads what [`PresetPicker::show`] returns. A folder is
//! read when it opens, not every frame.
//!
//! **The Instruments picker** ([`PresetPicker::instruments`]) is this picker over the whole user folder and the
//! instrument categories ([`categories`]):
//! - the root lists `My Files`, then the categories; a category lists its presets in index order, unsorted;
//! - `My Files` lists every folder, and the instrument files, `.instr` and audio files ([`categories::EXTS`]), a
//!   `.flmpst` only when its `HEAD` names an instrument other than the Slicer;
//! - folders and presets alike in FontSize 4 (18 pt), as in every side browser;
//! - the left column is `Search`, with `Select` and ≡ only inside `My Files`;
//! - the search lists every folder and preset below the open folder, `My Files`' too at the root (a walk, made once a
//!   search needs it), with their folder's path from the root under the name ([`crate::ui::search_bar::paint_row`]). A
//!   found folder opens through the folders above it, and the search ends. An empty query is the open folder's normal
//!   listing, even with the search bar shown. The path's folders are joined with `/`.
//!
//! Every picker's rows are the side browsers' ([`crate::ui::search_bar::ROW_H`]).
//!
//! Honeydew change (#144, #155, #165): `My Files` ends in the library folders the user added on Android
//! ([`crate::ui::main_menu::library::library_folders`]), after its own rows: places, never selected, and read-only
//! inside, as a factory folder is. The search leaves them out.

use std::cell::OnceCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::io;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::str::Chars;

use eframe::egui::{Area, Context, Id, Order, Pos2, Sense};

use crate::content;
use crate::project_files::content::{FOLD_CASE, inside};
use crate::project_files::export::slice;
use crate::project_files::{DWP_EXT, PRESET_EXT, SAMPLE_EXTS, SFZ_EXT, fits, is_audio};
use crate::ui::main_menu::library::RECENTLY_DELETED;
use crate::ui::main_menu::{
    CONVERTING, FILE_MANAGER, FileActions, MenuState, Opt, SongEntry, SongLibrary, Step, bin_crumb,
    options_menu, shortcut_item,
};
use crate::ui::modules_browser::{
    Chrome, PanelClick, PanelRow, RowKind, SideButton, SidePanel, crumb_text, layout,
};
use crate::ui::picker_preview::{Play, SampleStrip, Sound};
use crate::ui::popup::{self, PopupItem, PopupResult};
use crate::ui::search_bar::{Found, Mark, Walk, matching};
use crate::ui::shortcuts::{self, Shortcuts};
use crate::ui::{UiCtx, views};

/// The root row that opens the user's folder for the scope.
pub const MY_FILES: &str = "My Files";
/// The root row for a module scope's init preset (the module's defaults), the drum kit scope's built-in kit or the chord
/// scope's built-in set.
pub const DEFAULT: &str = "Default";
/// The rack scope's root title (the factory folder's name).
pub const RACK_TITLE: &str = "Rack Presets";
/// The drum kit scope's root title.
pub const DRUMSET_TITLE: &str = "Drumsets";
/// The chord set scope's root title.
pub const CHORD_SETS_TITLE: &str = "Chord Sets";

/// The left buttons: `Search`, then, with the file actions, `Select` and ≡, then `Import` if offered.
const SELECT: usize = 1;
const OPTIONS: usize = 2;
/// The button that copies a file in from outside ([`PresetPicker::with_import`]).
pub const IMPORT: &str = "Import";

/// What the user did in the picker this frame. A `Close` is the end of it: drop it. After a pick the caller keeps it
/// open or drops it, as its picker's rule says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerAction {
    /// `Import` ([`PresetPicker::with_import`]): the caller brings a file in; the picker stays open.
    Import,
    /// The close X, a click outside the panel, or Escape.
    Close,
    /// Back at the root of a list shown in the Modules browser's place ([`PresetPicker::in_modules`]).
    Back,
    /// `Default`: the module's init preset, its defaults; in the drum kit scope, the built-in kit; in the chord scope, the
    /// built-in set.
    Default,
    /// A preset file, by the path its library listed it under: read it with [`SongLibrary::read`].
    Pick(PathBuf),
}

/// The Instruments picker's title.
pub const INSTRUMENTS_TITLE: &str = "Instruments";
/// The root's section of our own bank's folders and presets, where the Original Content's are listed too.
pub const HONEYDEW_SECTION: &str = "HONEYDEW";
/// The root's section of the imported Original Content's folders and presets, where ours are listed too.
pub const ORIGINAL_SECTION: &str = "ORIGINAL CONTENT";

/// Where a picker was left ([`PresetPicker::place`]): its open folders, how far each was scrolled, and the last pick.
/// A picker made again for the same scope opens there ([`PresetPicker::restore`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    folders: Vec<SongEntry>,
    /// Each folder's scroll, in points, by its path (the root's is the empty path).
    scrolls: HashMap<PathBuf, f32>,
    picked: Option<Option<PathBuf>>,
    picked_in: Vec<PathBuf>,
}

/// A folder shortcut's root row ([`crate::ui::shortcuts`]): the folder it opens, and the line under its name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Shortcut {
    entry: SongEntry,
    /// Its path from the user folder; `None` for a folder right in it.
    sub: Option<String>,
}

/// What a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item<'a> {
    /// `My Files`, opening this folder; `None`: there is no user folder, and it is dimmed.
    MyFiles(Option<&'a Path>),
    /// A folder shortcut ([`PresetPicker::with_shortcuts`]).
    Shortcut(&'a Shortcut),
    Default,
    /// `Recently Deleted`: the bin's copy of `My Files`, at this path.
    Bin(&'a Path),
    /// A folder or a preset of the open folder.
    Entry(&'a SongEntry),
    /// A folder or a preset the search found below the open folder.
    Found(&'a Found),
    /// A section header at the root ([`HONEYDEW_SECTION`], [`ORIGINAL_SECTION`]); inert.
    Section(&'static str),
}

impl<'a> Item<'a> {
    fn name(self) -> &'a str {
        match self {
            Self::MyFiles(_) => MY_FILES,
            Self::Shortcut(shortcut) => &shortcut.entry.name,
            Self::Default => DEFAULT,
            Self::Bin(_) => RECENTLY_DELETED,
            Self::Entry(entry) => &entry.name,
            Self::Found(found) => &found.entry.name,
            Self::Section(label) => label,
        }
    }

    /// A folder row: it opens.
    fn is_folder(self) -> bool {
        match self {
            Self::MyFiles(_) | Self::Shortcut(_) | Self::Bin(_) => true,
            Self::Entry(e) => e.is_folder,
            Self::Found(f) => f.entry.is_folder,
            Self::Default | Self::Section(_) => false,
        }
    }

    /// Its mark at the row's end ([`Mark`]): a folder's, else its file's extension. `Default` and the picker's own
    /// preset files (`own`, what every plain row there is) have none; an audio file always has its extension (Honeydew
    /// change, #123: the sample picker's own files are audio).
    fn mark(self, own: &str) -> Option<Mark<'a>> {
        let path = match self {
            _ if self.is_folder() => return Some(Mark::Folder),
            Self::Entry(entry) => &entry.path,
            Self::Found(found) => &found.entry.path,
            _ => return None,
        };
        let ext = path.extension()?.to_str()?;
        (is_audio(path) || !ext.eq_ignore_ascii_case(own)).then_some(Mark::Ext(ext))
    }
}

/// What a click asks of the picker.
enum Go {
    Done(PickerAction),
    /// A preset (`None`: `Default`), with the folders it was found in below the open one.
    Pick(Option<PathBuf>, Vec<PathBuf>),
    Nothing,
    Back,
    Open(SongEntry),
    /// A found folder: these folders, outermost first, then the search ends.
    Into(Vec<SongEntry>),
    /// Select mode: the row's selection toggles.
    Toggle(PathBuf),
    /// A secondary tap: select mode with the row selected, and the ≡ menu at this point.
    Context(PathBuf, Pos2),
    /// `Select` toggles select mode.
    Select,
    /// The ≡ menu.
    Options,
    /// Enter in the name field.
    Name,
    /// A row dragged out ([`drag_out`]): nothing more.
    Dragged,
}

/// A popup over the panel.
enum Popup {
    /// The ≡ menu, centred on its button.
    Options(Pos2),
    /// A failure's message, with `OK`.
    Message(String),
    /// `Delete permanently`'s question, with `Yes` / `No`.
    Confirm(String),
}

/// The open picker's state. Make a fresh one each time it opens.
pub struct PresetPicker {
    /// The root's title.
    title: String,
    my_files: Option<PathBuf>,
    /// The scope's file types, any of them matched without case.
    exts: Vec<&'static str>,
    /// The root lists `Default`.
    default_row: bool,
    /// Only the presets that load into this module type are listed ([`Self::of_type`]).
    module_type: Option<u16>,
    /// Whose shortcuts it lists, adds and removes ([`crate::ui::shortcuts`]): the title, as every picker of the scope
    /// has it.
    scope: String,
    /// The default folder shortcuts ([`Self::with_shortcuts`]), by their paths in the user folder.
    defaults: Vec<String>,
    /// The root's shortcut rows, read with the root's listing: the folders still there.
    shortcuts: Vec<Shortcut>,
    /// Every browser's shortcuts, as this frame shares them ([`crate::ui::shortcuts::get`]).
    store: Shortcuts,
    /// `store` changed here: it is shared at the next frame ([`crate::ui::shortcuts::set`]).
    store_edited: bool,
    /// How many of the file actions' moves the shortcuts followed ([`Self::follow_moves`]).
    moves_seen: usize,
    /// The factory folders whose folders and presets the root lists after `Default`.
    factory: Vec<PathBuf>,
    /// The root's factory rows, one listing per factory folder, read once; `None` reads them again.
    factory_listing: Option<Vec<Vec<SongEntry>>>,
    /// Display category paths and the real factory folders they merge; preset paths stay unchanged.
    factory_groups: Vec<(PathBuf, Vec<PathBuf>)>,
    /// The folders opened from the root, `My Files` (or `Recently Deleted`) first; empty at the root.
    folders: Vec<SongEntry>,
    /// The open folder's rows, read once; `None` reads them again (at the root: whether the bin is there).
    listing: Option<Vec<SongEntry>>,
    panel: SidePanel,
    /// The bin's copy of `My Files` while it exists, which the root lists (only with the file actions).
    bin: Option<PathBuf>,
    /// The library's bin ([`SongLibrary::trash`]), read with the listing: a folder in it is in the bin, however it
    /// was reached (the Instruments picker's `My Files` › `Recently Deleted`).
    trash: Option<PathBuf>,
    /// The selected rows' paths while in select mode.
    selection: Option<Vec<PathBuf>>,
    /// The ≡ menu's clipboard, question and moves, as SONGS has them. It lives while the picker is open.
    actions: FileActions,
    /// The left edge offers `Import`.
    import: bool,
    /// What `Rename` renames while the name field asks; `None`: `Create folder`.
    renaming: Option<SongEntry>,
    popup: Option<Popup>,
    /// The last pick, by its path (`None` in it: `Default`): the audition strip's row.
    picked: Option<Option<PathBuf>>,
    /// The folders open at the last pick, from the root down to the one it is in: their rows are current above it.
    picked_in: Vec<PathBuf>,
    /// A list shown in the Modules browser's place ([`Self::in_modules`]).
    nested: bool,
    /// The plays [`Self::set_sample`] made, until they are taken.
    held_plays: Vec<Play>,
    /// The Instruments picker's categories ([`Self::instruments`]); `None`: another picker.
    categories: Option<Vec<categories::Category>>,
    /// The search rows below the open folder, walked once a search needs them, until the folder is read again.
    found: OnceCell<Vec<Found>>,
    /// The web: a pick of our bundled content waiting for its download ([`content::web::picked`]).
    download: Option<(PathBuf, content::web::Ticket)>,
    /// How far each folder left was scrolled, by its path (the root's is the empty path): going back to it, or opening
    /// it again, shows it there.
    scrolls: HashMap<PathBuf, f32>,
    /// A [`Place`] to open at, taken as it next shows (it needs the library to check the folders are still there).
    pending: Option<Place>,
    /// Where it keeps its place ([`Self::keep_place`]).
    place: Option<Id>,
    /// The library folders, which `My Files` lists after its own rows, read-only (Honeydew change, #144, #155, #165:
    /// [`crate::ui::main_menu::library::library_folders`]).
    roots: Vec<SongEntry>,
}

/// Where a picker was left: its folders open and its scroll.
type KeptPlace = (Vec<SongEntry>, f32);

impl PresetPicker {
    /// A picker for one scope, at its root.
    /// - `title`: the module's display name, [`RACK_TITLE`], [`DRUMSET_TITLE`] or [`CHORD_SETS_TITLE`].
    /// - `my_files`: the user's folder for the scope, which need not exist yet (it lists as empty); `None` dims
    ///   `My Files`.
    /// - `ext`: the scope's preset files, [`crate::project_files::PRESET_EXT`], [`crate::project_files::RACK_EXT`],
    ///   [`crate::project_files::DRUMSET_EXT`] or [`crate::project_files::CHORDS_EXT`], matched without case.
    /// - `default_row`: the root lists `Default` (a module, drum kit or chord set scope).
    pub fn new(
        title: impl Into<String>,
        my_files: Option<PathBuf>,
        ext: &'static str,
        default_row: bool,
    ) -> Self {
        let title = title.into();
        Self {
            scope: title.clone(),
            title,
            my_files,
            exts: vec![ext],
            default_row,
            module_type: None,
            defaults: Vec::new(),
            shortcuts: Vec::new(),
            store: Shortcuts::default(),
            store_edited: false,
            moves_seen: 0,
            factory: Vec::new(),
            factory_listing: None,
            factory_groups: Vec::new(),
            folders: Vec::new(),
            listing: None,
            panel: SidePanel::default(),
            bin: None,
            trash: None,
            selection: None,
            actions: FileActions::default(),
            import: false,
            renaming: None,
            popup: None,
            picked: None,
            picked_in: Vec::new(),
            nested: false,
            held_plays: Vec::new(),
            categories: None,
            found: OnceCell::new(),
            download: None,
            scrolls: HashMap::new(),
            pending: None,
            place: None,
            roots: crate::ui::main_menu::library::library_rows(),
        }
    }

    /// Where it is now: its open folders, their scrolls and the last pick, for [`Self::restore`].
    pub fn place(&self) -> Place {
        // Not shown yet: still where it is to open.
        if let Some(place) = &self.pending {
            return place.clone();
        }
        let mut scrolls = self.scrolls.clone();
        if self.panel.query().is_empty() {
            scrolls.insert(self.open_key(), self.panel.scroll_y);
        }
        Place {
            folders: self.folders.clone(),
            scrolls,
            picked: self.picked.clone(),
            picked_in: self.picked_in.clone(),
        }
    }

    /// Opens at `place` ([`Self::place`]) as it next shows: down the folders that are still there, scrolled where it
    /// was left.
    pub fn restore(&mut self, place: Place) {
        self.pending = Some(place);
    }

    /// The key of the open folder in [`Self::scrolls`]: its path, or the empty path at the root.
    fn open_key(&self) -> PathBuf {
        self.folders
            .last()
            .map(|f| f.path.clone())
            .unwrap_or_default()
    }

    /// Takes the [`Self::restore`]d place: the folders down to the first one gone (the root's rows read first, as a
    /// category or merged factory folder is known from them).
    fn take_pending(&mut self, library: &dyn SongLibrary) {
        let Some(place) = self.pending.take() else {
            return;
        };
        self.read_factory(library);
        self.folders.clear();
        for f in place.folders {
            let known = self.category(&f.path).is_some()
                || self.factory_groups.iter().any(|(path, _)| *path == f.path);
            if !known && !library.exists(&f.path) && library.list(Some(&f.path)).is_err() {
                break;
            }
            self.folders.push(f);
        }
        self.scrolls = place.scrolls;
        self.panel.scroll_y = self.scrolls.get(&self.open_key()).copied().unwrap_or(0.0);
        self.picked = place.picked;
        self.picked_in = place.picked_in;
        self.listing = None;
    }

    /// The Instruments picker (see the module docs): `My Files` is the whole user folder, then `categories`. Give it
    /// [`INSTRUMENTS_TITLE`], [`categories::EXTS`] and no `Default`.
    pub fn instruments(self, categories: Vec<categories::Category>) -> Self {
        Self {
            categories: Some(categories),
            ..self
        }
    }

    /// A list shown in the Modules browser's place, in its panel: no slide-in, and the Back arrow at its root too, which
    /// gives [`PickerAction::Back`].
    pub fn in_modules(self) -> Self {
        Self {
            nested: true,
            panel: SidePanel::in_place(),
            ..self
        }
    }

    /// Lists the files of any of `exts` in place of `new`'s one type (the sample picker's audio files; MiniSynth's and
    /// GMSynth's legacy presets, [`crate::project_files::preset_exts`]).
    pub fn of_exts(self, exts: &[&'static str]) -> Self {
        Self {
            exts: exts.to_vec(),
            ..self
        }
    }

    /// Lists only the presets whose `HEAD` names module type `type_id` (or that load into it: a legacy Reverb into a
    /// Reverb v2, [`crate::flm::preset_fits`]). A folder's presets are read when it opens.
    pub fn of_type(self, type_id: u16) -> Self {
        Self {
            module_type: Some(type_id),
            ..self
        }
    }

    /// Its default folder shortcuts ([`crate::ui::shortcuts`]), by their paths in the user folder (`My Files`): the
    /// folders its files are saved in (a module's `My Presets/<module>`). The root lists them after `My Files`, those
    /// not removed and still there, then the ones the user added.
    pub fn with_shortcuts<S: Into<String>>(self, defaults: impl IntoIterator<Item = S>) -> Self {
        Self {
            defaults: defaults.into_iter().map(Into::into).collect(),
            ..self
        }
    }

    /// The root's shortcut rows: the shortcuts of its scope ([`Shortcuts::of`]) whose folders are there.
    fn read_shortcuts(&self, library: &dyn SongLibrary) -> Vec<Shortcut> {
        let Some(user) = self.my_files.as_deref() else {
            return Vec::new();
        };
        let keys = self.store.of(&self.scope, &self.defaults);
        // A folder that lists nothing where nothing can tell (the web's copies) lists no row.
        let there = |path: &Path| {
            library.exists(path) || library.list(Some(path)).is_ok_and(|l| !l.is_empty())
        };
        (keys.iter())
            .map(|key| (key, shortcuts::path(user, key)))
            .filter(|(_, path)| there(path))
            .map(|(key, path)| Shortcut {
                entry: folder(shortcuts::name(key), &path),
                sub: shortcuts::sub(key),
            })
            .collect()
    }

    /// The open folder as a shortcut, for the ≡ menu: `Some(true)` while it is one (`Remove shortcut`), `Some(false)`
    /// while it can be (`Add shortcut`); `None` at the root, in `My Files` itself, a factory folder or the bin.
    fn shortcut_state(&self) -> Option<bool> {
        let open = self.folders.last()?;
        let key = shortcuts::key(self.my_files.as_deref()?, &open.path)?;
        let mine = !self.in_factory() && !self.in_trash() && !self.opened_from_bin_row();
        mine.then(|| self.store.of(&self.scope, &self.defaults).contains(&key))
    }

    /// `Add shortcut` / `Remove shortcut` on the open folder.
    fn toggle_shortcut(&mut self) {
        let user = self.my_files.as_deref();
        let open = self.folders.last().map(|f| f.path.as_path());
        let Some(key) = user
            .zip(open)
            .and_then(|(user, open)| shortcuts::key(user, open))
        else {
            return;
        };
        match self.store.of(&self.scope, &self.defaults).contains(&key) {
            true => self.store.remove(&self.scope, &self.defaults, &key),
            false => self.store.add(&self.scope, &self.defaults, &key),
        }
        self.store_edited = true;
    }

    /// The shortcuts to a folder the file actions moved or renamed follow it ([`Shortcuts::moved`]); one to a folder
    /// deleted lists no row, until it is restored.
    fn follow_moves(&mut self) {
        let Some(user) = self.my_files.as_deref() else {
            return;
        };
        let moves = self.actions.moves();
        for (from, to) in moves.get(self.moves_seen..).unwrap_or_default() {
            let from = shortcuts::key(user, from);
            let to = to.as_deref().and_then(|to| shortcuts::key(user, to));
            if let (Some(from), Some(to)) = (from, to) {
                self.store_edited |= self.store.moved(&from, &to);
            }
        }
        self.moves_seen = moves.len();
    }

    /// Lists the folders and presets of each of `folders` (content folders, read-only) at the root, after `Default`.
    pub fn with_factory(self, folders: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            factory: folders.into_iter().collect(),
            ..self
        }
    }

    /// Offers `Import` down the left edge, after the other buttons, when `import` ([`PickerAction::Import`]).
    pub fn with_import(self, import: bool) -> Self {
        Self { import, ..self }
    }

    /// Opens the folders from the root down to the file `path`'s, as taps on them would, and makes it the pick, its row
    /// scrolled into view as the list first shows (a pad's sample). It stops at the deepest folder listed on the way.
    /// Folders and the row match without case where the file system ignores it ([`FOLD_CASE`]).
    pub fn reveal(&mut self, library: &dyn SongLibrary, path: &Path) {
        self.open_to(library, path);
        self.picked = Some(Some(path.to_owned()));
        self.picked_in = self.folders.iter().map(|f| f.path.clone()).collect();
        self.panel.reveal = true;
    }

    /// Opens the folders from the root down to `path`, as taps on them would: to the folder `path` names, or a file's
    /// folder. It stops at the deepest folder listed on the way.
    pub fn open_to(&mut self, library: &dyn SongLibrary, path: &Path) {
        self.read_factory(library);
        loop {
            // The deepest folder row holding it: a factory folder lies inside the user folder.
            let rows = self.rows("").into_iter().filter_map(|item| match item {
                Item::MyFiles(Some(dir)) => Some(folder(MY_FILES, dir)),
                Item::Entry(e) if e.is_folder => Some(e.clone()),
                _ => None,
            });
            let next = rows.filter(|f| {
                inside(path, &f.path, FOLD_CASE)
                    || self.factory_groups.iter().any(|(shown, sources)| {
                        *shown == f.path && sources.iter().any(|p| inside(path, p, FOLD_CASE))
                    })
            });
            let Some(next) = next.max_by_key(|f| f.path.components().count()) else {
                break;
            };
            self.listing = Some(self.read_open(library, &next.path));
            self.folders.push(next);
        }
    }

    /// Whether a picker kept its place under `id` ([`Self::keep_place`]): it was opened before, so it opens there, not
    /// at its file.
    pub fn kept(ctx: &Context, id: Id) -> bool {
        ctx.data(|d| d.get_temp::<KeptPlace>(id).is_some())
    }

    /// Issue #131: it keeps where it is left (its folders and scroll) under `id` in `ctx`'s memory,
    /// which lasts while the app runs, and opens there while still at its root (not opened at a file). Whether it did.
    pub fn keep_place(&mut self, ctx: &Context, library: &dyn SongLibrary, id: Id) -> bool {
        self.place = Some(id);
        let place = ctx.data(|d| d.get_temp::<KeptPlace>(id));
        let Some((folders, scroll_y)) = place.filter(|_| self.folders.is_empty()) else {
            return false;
        };
        // A folder of a merged factory category lists from its sources.
        self.read_factory(library);
        (self.folders, self.listing, self.panel.scroll_y) = (folders, None, scroll_y);
        true
    }

    /// Issue #98: the preset `by` (−1 or 1) rows on from the file `current`, among the presets of the folder it is listed
    /// in ([`Self::reveal`]), round and round, in the order the rows show. From `None` (`Default`), or a file no folder
    /// lists, the first (`by` > 0) or last preset of the root's first folder (Honeydew change, #149: `My Files` where
    /// the root has none, a plugin's picker). `None` when there is no other to go to.
    pub fn step(
        &mut self,
        library: &dyn SongLibrary,
        current: Option<&Path>,
        by: i32,
    ) -> Option<PathBuf> {
        self.read_factory(library);
        if let Some(path) = current {
            self.reveal(library, path);
        }
        let presets = self.presets();
        let at = current.and_then(|c| presets.iter().position(|p| same_file(p, c)));
        let (presets, i) = match at {
            Some(at) => {
                let i = (at as i32 + by).rem_euclid(presets.len() as i32);
                (presets, i as usize)
            }
            None => {
                self.folders.clear();
                let rows = self.rows("");
                let first = (rows.iter())
                    .find_map(|item| match item {
                        Item::Entry(e) if e.is_folder => Some((*e).clone()),
                        _ => None,
                    })
                    .or_else(|| {
                        rows.iter().find_map(|item| match item {
                            Item::MyFiles(Some(dir)) => Some(folder(MY_FILES, dir)),
                            _ => None,
                        })
                    })?;
                self.listing = Some(self.read_open(library, &first.path));
                self.folders.push(first);
                let presets = self.presets();
                let i = if by > 0 {
                    0
                } else {
                    presets.len().checked_sub(1)?
                };
                (presets, i)
            }
        };
        let next = presets.into_iter().nth(i)?;
        current.is_none_or(|c| !same_file(&next, c)).then_some(next)
    }

    /// The open folder's presets, as its rows list them.
    fn presets(&self) -> Vec<PathBuf> {
        let rows = self.rows("").into_iter();
        rows.filter_map(|item| match item {
            Item::Entry(e) if !e.is_folder => Some(e.path.clone()),
            _ => None,
        })
        .collect()
    }

    /// Reads the open folder again: a file came into it from outside the picker (`Import`).
    pub fn reload(&mut self) {
        self.listing = None;
    }

    /// The module type it lists the presets of; `None` for a rack scope.
    pub fn module_type(&self) -> Option<u16> {
        self.module_type
    }

    /// Turns the audition strip on over the picked row (a pick loaded into an instrument), until the next refresh.
    pub fn audition_on(&mut self) {
        self.panel.audition.on = true;
        // Each pick moves the focus to the strip.
        self.panel.auditioned = false;
    }

    /// [`Self::audition_on`] over a drum kit's pick: the strip plays the kit's pads, their notes `pads` in pad order.
    pub fn audition_pads(&mut self, pads: Vec<u8>) {
        self.panel.audition.pads = pads;
        self.audition_on();
    }

    /// Releases the audition strip's held note (take it after).
    pub fn release(&mut self) {
        self.panel.audition.release();
    }

    /// Whether the audition strip is on.
    pub fn auditioning(&self) -> bool {
        self.panel.audition.on
    }

    /// The pick is loading on a worker: its row pulses `LOADING...`, with or without the audition strip. It does while
    /// its download runs too.
    pub fn set_loading(&mut self, loading: bool) {
        self.panel.audition.loading = loading || self.download.is_some();
    }

    /// The audition strip's notes since the last call, for the picked module's channel.
    pub fn take_sounds(&mut self) -> Vec<Sound> {
        self.panel.audition.take_sounds()
    }

    /// Shows `strip` for the last pick; any sample playing stops.
    pub fn set_sample(&mut self, strip: SampleStrip) {
        let mut plays = self.take_plays();
        if let Some(old) = &mut self.panel.sample {
            old.stop();
            plays.extend(old.take_plays());
        }
        let mut strip = strip;
        plays.extend(strip.take_plays());
        self.panel.sample = Some(strip);
        self.held_plays = plays;
    }

    /// The sample strip's sample decoded further ([`SampleStrip::grow`]).
    pub fn grow_sample(
        &mut self,
        wave: Option<crate::sample_cache::Waveform>,
        whole: Option<usize>,
    ) {
        if let Some(strip) = &mut self.panel.sample {
            strip.grow(wave, whole);
        }
    }

    /// The name the sample strip shows, if it shows one.
    #[cfg(test)]
    pub(crate) fn sample_name(&self) -> Option<&str> {
        self.panel.sample.as_ref().map(|s| s.name.as_str())
    }

    /// The sample strip's decoded sample, if it shows one.
    pub fn sample_data(&self) -> Option<std::sync::Arc<honeydew_audio::sample::SampleData>> {
        let wave = self.panel.sample.as_ref()?.wave.as_ref()?;
        Some(wave.data.clone())
    }

    /// What the sample strip asks of the preview player since the last call.
    pub fn take_plays(&mut self) -> Vec<Play> {
        let mut plays = std::mem::take(&mut self.held_plays);
        if let Some(strip) = &mut self.panel.sample {
            plays.extend(strip.take_plays());
        }
        plays
    }

    /// What the ≡ file actions moved (`Some` where to) or deleted since the last call, oldest first, for the open
    /// song's file to follow, as SONGS' moves do ([`crate::project_files::ProjectFiles::path_moved`]).
    pub fn take_moves(&mut self) -> Vec<(PathBuf, Option<PathBuf>)> {
        self.moves_seen = 0;
        self.actions.take_moves()
    }

    /// The sample strip stops, if it plays (take its plays after).
    pub fn stop_sample(&mut self) {
        if let Some(strip) = &mut self.panel.sample {
            strip.stop();
        }
    }

    /// The picker closes: the held note is released and the sample stops (take both after).
    pub fn closing(&mut self) {
        self.release();
        self.stop_sample();
    }

    /// Shows the picker over everything else, listing from `library`; call it every frame while it is open. It is
    /// modal and takes Escape as the Modules browser does (`SidePanel::show`). It offers no file action.
    pub fn show(
        &mut self,
        ctx: &Context,
        cx: &UiCtx,
        library: &dyn SongLibrary,
    ) -> Option<PickerAction> {
        let action = self.run(ctx, cx, &mut ReadOnly(library), false);
        self.downloaded(action)
    }

    /// [`Self::show`], with `Select` and the ≡ file actions on the user's files, which change `library`.
    pub fn show_mut(
        &mut self,
        ctx: &Context,
        cx: &UiCtx,
        library: &mut dyn SongLibrary,
    ) -> Option<PickerAction> {
        let action = self.run(ctx, cx, library, true);
        self.downloaded(action)
    }

    /// The web: a pick of our bundled content not in memory yet waits for its download, its row pulsing
    /// `LOADING...`, and comes out once that is done. Any other action, and the picker's close, drop it and stop the
    /// download (a close does not wait for a download, which can take tens of seconds).
    fn downloaded(&mut self, action: Option<PickerAction>) -> Option<PickerAction> {
        let pick = match action {
            Some(PickerAction::Pick(path)) => Some(path),
            Some(other) => {
                self.download = None;
                return Some(other);
            }
            None => None,
        };
        let picked = content::web::picked(&mut self.download, pick);
        self.panel.audition.loading |= self.download.is_some();
        picked.map(PickerAction::Pick)
    }

    fn run(
        &mut self,
        ctx: &Context,
        cx: &UiCtx,
        library: &mut dyn SongLibrary,
        actions: bool,
    ) -> Option<PickerAction> {
        self.take_pending(library);
        // Every browser's shortcuts: what this one changed last frame goes out, else what the app shares comes in.
        match std::mem::take(&mut self.store_edited) {
            true => shortcuts::set(ctx, self.store.clone()),
            false => self.store = shortcuts::get(ctx),
        }
        if let Some(id) = self.place {
            let place: KeptPlace = (self.folders.clone(), self.panel.scroll_y);
            ctx.data_mut(|d| d.insert_temp(id, place));
        }
        if self.listing.is_none() {
            self.found = OnceCell::new();
            self.trash = library.trash();
            self.listing = Some(match self.folders.last() {
                Some(folder) => self.read_open(library, &folder.path),
                None => {
                    let bin = self.my_files.as_deref().and_then(|f| library.bin_path(f));
                    // A `My Files` that is the whole user folder (the Instruments picker's, the DW Sampler's) has the
                    // bin as one of its folders: its bin path is none, or the bin itself.
                    let whole = |bin: &PathBuf| Some(bin) == self.trash.as_ref();
                    self.bin = bin.filter(|bin| actions && !whole(bin) && library.exists(bin));
                    self.shortcuts = self.read_shortcuts(library);
                    Vec::new()
                }
            });
        }
        // `Convert to FLAC`'s loading screen over everything, in place of the panel; its abort button or Escape stops
        // it, and the list shows the new file once it is done.
        if self.actions.converting() {
            if views::busy_abort(ctx, cx, CONVERTING) || crate::ui::close_pressed(ctx) {
                self.actions.abort_convert();
            } else if let Some(done) = self.actions.convert_step(library, &mut slice()) {
                self.changed(done);
            }
            ctx.request_repaint();
            return None;
        }
        // A list in the Modules browser's place draws in its panel: egui shows a new area only from its second frame.
        let id = Id::new(if self.nested {
            "modules_browser"
        } else {
            "preset_picker"
        });
        // Before the panel, which would take Escape.
        if let Some(popup) = &self.popup {
            let items = popup_items(popup, self.menu_state(), self.shortcut_state(), actions);
            self.popup_shown(items, ctx, cx, id, library);
        }
        if self.folders.is_empty() && self.factory_listing.is_none() {
            self.read_factory(library);
        }
        // Out of `self` while it shows, as the rows borrow `self`.
        let mut panel = std::mem::take(&mut self.panel);
        let header = self.header();
        let back = !self.folders.is_empty() || self.nested;
        let mut buttons = vec![SideButton::Search];
        // The user's presets only: a factory folder and the library folders are read-only.
        let mine = back && !self.in_factory() && !self.in_library_folder();
        let instruments = self.categories.is_some();
        // The Instruments picker shows them inside `My Files` only.
        if actions && (mine || !instruments) {
            let selecting = mine && self.selection.is_some();
            buttons.extend([
                SideButton::Toggle("Select", selecting, mine),
                SideButton::Menu(mine),
            ]);
        } else if !actions && !self.folders.is_empty() {
            // Without the file actions, inside a folder the ≡ menu has the shortcut item alone.
            buttons.push(SideButton::Menu(self.shortcut_state().is_some()));
        }
        let import = self.import.then_some(buttons.len());
        if import.is_some() {
            buttons.push(SideButton::Plain(IMPORT, true));
        }
        let chrome = Chrome {
            id,
            title: &header,
            back,
            buttons: &buttons,
            popup: self.popup.is_some(),
        };
        let lib = &*library;
        let click = panel.show(ctx, cx, &chrome, |query| {
            // An empty query is the normal folder listing, even with the bar shown; any other lists what is below
            // the open folder.
            let searching = !query.is_empty();
            let rows = match searching {
                true => self.search_rows(query, lib),
                false => self.rows(query),
            };
            rows.into_iter()
                .map(|item| PanelRow {
                    name: item.name(),
                    folder: item.is_folder(),
                    sub: match item {
                        Item::Found(found) => Some(found.place.as_str()),
                        Item::Shortcut(shortcut) => shortcut.sub.as_deref(),
                        _ => None,
                    },
                    kind: match item {
                        Item::Section(_) => RowKind::Section,
                        Item::MyFiles(None) => RowKind::Disabled,
                        Item::Entry(e) if self.selected(&e.path) => RowKind::Selected(item),
                        Item::Found(f) if self.selected(&f.entry.path) => RowKind::Selected(item),
                        _ => RowKind::Enabled(item),
                    },
                    picked: self.is_picked(item),
                    mark: item.mark(self.exts[0]),
                })
                .collect()
        });
        let selecting = mine && self.selection.is_some();
        // A library folder's row is a place: never selected.
        let place = |e: &SongEntry| self.roots.contains(e);
        let path_of = |item: Item| match item {
            Item::Entry(e) if !place(e) => Some(e.path.clone()),
            Item::Found(f) => Some(f.entry.path.clone()),
            _ => None,
        };
        let go = click.map(|click| match click {
            PanelClick::Close => Go::Done(PickerAction::Close),
            PanelClick::Button(i) if Some(i) == import => Go::Done(PickerAction::Import),
            PanelClick::Button(SELECT) if actions => Go::Select,
            PanelClick::Button(_) => Go::Options,
            PanelClick::Back if self.folders.is_empty() => Go::Done(PickerAction::Back),
            PanelClick::Back => Go::Back,
            PanelClick::Context(item, at) => match path_of(item) {
                Some(path) => Go::Context(path, at),
                None => Go::Nothing,
            },
            PanelClick::Enter => Go::Name,
            PanelClick::Row(Item::MyFiles(path)) => {
                Go::Open(folder(MY_FILES, path.unwrap_or(Path::new(""))))
            }
            PanelClick::Row(Item::Shortcut(shortcut)) => Go::Open(shortcut.entry.clone()),
            PanelClick::Row(Item::Bin(path)) => Go::Open(folder(RECENTLY_DELETED, path)),
            PanelClick::Row(Item::Default) => Go::Pick(None, Vec::new()),
            PanelClick::Row(Item::Section(_)) => Go::Nothing,
            PanelClick::Row(Item::Entry(e)) if selecting && !place(e) => Go::Toggle(e.path.clone()),
            PanelClick::Row(Item::Entry(e)) if e.is_folder => Go::Open(e.clone()),
            PanelClick::Row(Item::Entry(e)) => Go::Pick(Some(e.path.clone()), Vec::new()),
            PanelClick::Row(Item::Found(f)) if selecting => Go::Toggle(f.entry.path.clone()),
            PanelClick::Row(Item::Found(f)) if f.entry.is_folder => Go::Into(f.folders()),
            PanelClick::Row(Item::Found(f)) => {
                // The folders it was found in, below the open one.
                let mut trail: Vec<PathBuf> = f.folders().into_iter().map(|f| f.path).collect();
                trail.pop();
                Go::Pick(Some(f.entry.path.clone()), trail)
            }
            PanelClick::Drag(item) => drag_out(ctx, item),
        });
        self.panel = panel;
        // The folder it leaves, with its scroll, should it open another.
        let left = (self.open_key(), self.panel.scroll_y);
        match go? {
            Go::Dragged => return None,
            Go::Pick(path, trail) => {
                let open = self.folders.iter().map(|f| f.path.clone());
                self.picked_in = open.chain(trail).collect();
                self.picked = Some(path.clone());
                return Some(path.map_or(PickerAction::Default, PickerAction::Pick));
            }
            Go::Done(action) => return Some(action),
            Go::Nothing => return None,
            Go::Back => drop(self.folders.pop()),
            Go::Open(folder) => self.folders.push(folder),
            Go::Into(folders) => {
                self.folders.extend(folders);
                self.panel.end_search();
            }
            Go::Toggle(path) => {
                let selection = self.selection.get_or_insert_default();
                match selection.iter().position(|p| *p == path) {
                    Some(at) => drop(selection.remove(at)),
                    None => selection.push(path),
                }
                return None;
            }
            Go::Context(path, at) => {
                if self.selection.is_none() {
                    self.panel.refreshed();
                }
                let selection = self.selection.get_or_insert_default();
                if !selection.contains(&path) {
                    selection.push(path);
                }
                self.popup = Some(Popup::Options(at));
                return None;
            }
            Go::Select => {
                self.selection = self.selection.is_none().then(Vec::new);
                self.panel.refreshed();
                return None;
            }
            Go::Options => {
                // Without the file actions ≡ is the button after `Search`.
                let button = if actions { OPTIONS } else { SELECT };
                let at = layout(ctx.content_rect(), 1.0, cx.m).button(button);
                self.popup = Some(Popup::Options(at));
                return None;
            }
            Go::Name => {
                let renaming = self.renaming.take();
                if let Some(text) = self.panel.take_prompt()
                    && !text.trim().is_empty()
                {
                    let dir = self.folders.last().map(|f| f.path.clone());
                    let done = self
                        .actions
                        .name(renaming.as_ref(), &text, dir.as_deref(), library);
                    self.changed(done);
                }
                return None;
            }
        }
        // The open folder changed: read it, with nothing selected, where it was left (else from the top).
        self.listing = None;
        self.scrolls.insert(left.0, left.1);
        self.panel.scroll_y = self.scrolls.get(&self.open_key()).copied().unwrap_or(0.0);
        self.panel.refreshed();
        if let Some(selection) = &mut self.selection {
            selection.clear();
        }
        None
    }

    /// Shows the open popup, made of `items`, and does what was picked in it.
    fn popup_shown(
        &mut self,
        items: Items,
        ctx: &Context,
        cx: &UiCtx,
        id: Id,
        library: &mut dyn SongLibrary,
    ) {
        let center = ctx.content_rect().center();
        match items {
            Items::Options(at, items) => {
                let result = modal(ctx, cx, id.with("options menu"), at, &items);
                if result.close {
                    self.popup = None;
                }
                if let Some(opt) = result.selected {
                    self.apply(opt, library);
                }
            }
            Items::Answer(items) => {
                let result = modal(ctx, cx, id.with("message"), center, &items);
                if result.close {
                    self.popup = None;
                    // `OK`, or the question's answer: Escape or a click outside is no.
                    if let Some(done) = self
                        .actions
                        .answered(result.selected == Some(true), library)
                    {
                        self.changed(done);
                    }
                }
            }
        }
    }

    /// Does the ≡ menu's `opt` on the selection.
    fn apply(&mut self, opt: Opt, library: &mut dyn SongLibrary) {
        if matches!(opt, Opt::AddShortcut | Opt::RemoveShortcut) {
            self.toggle_shortcut();
            return;
        }
        let dir = self.folders.last().map(|f| f.path.clone());
        match self.actions.apply(opt, self.picked(), dir, library) {
            Step::SelectAll => {
                let paths = self.shown().into_iter().map(|e| e.path.clone());
                self.selection = Some(paths.collect());
            }
            Step::Nothing => {}
            Step::Ask(renaming, text) => {
                let title = match renaming {
                    Some(_) => "Enter name",
                    None => "Enter folder name",
                };
                self.renaming = renaming;
                self.panel.ask(title, text);
            }
            Step::Confirm(question) => self.popup = Some(Popup::Confirm(question)),
            Step::Changed(done) => self.changed(done),
            // An export may write into the folder; the selection stays.
            Step::Kept(done) => {
                self.listing = None;
                self.failed(done);
            }
        }
    }

    /// An action ran that may have changed the folder: read it again and select nothing; a failure shows its message.
    fn changed(&mut self, done: Result<(), String>) {
        self.follow_moves();
        self.listing = None;
        if let Some(selection) = &mut self.selection {
            selection.clear();
        }
        self.failed(done);
    }

    fn failed(&mut self, done: Result<(), String>) {
        if let Err(message) = done {
            self.popup = Some(Popup::Message(message));
        }
    }

    fn selected(&self, path: &Path) -> bool {
        self.selection
            .as_ref()
            .is_some_and(|s| s.iter().any(|p| p == path))
    }

    /// The files and folders the list shows: the open folder's for the query, or the search's results.
    fn shown(&self) -> Vec<&SongEntry> {
        let query = self.panel.query();
        let found = self.found.get().map(|found| matching(found, query));
        match found.filter(|_| !query.is_empty()) {
            Some(found) => found.into_iter().map(|f| &f.entry).collect(),
            None => (self.rows(query).into_iter())
                .filter_map(|item| match item {
                    Item::Entry(e) => Some(e),
                    _ => None,
                })
                .collect(),
        }
    }

    /// The selected rows in the list's order, by their file names (the rows show a preset's stem).
    fn picked(&self) -> Vec<SongEntry> {
        let shown = self.shown();
        let picked = shown.into_iter().filter(|e| self.selected(&e.path));
        let named = |e: &SongEntry| SongEntry {
            name: e
                .path
                .file_name()
                .map_or_else(|| e.name.clone(), |n| n.to_string_lossy().into_owned()),
            ..e.clone()
        };
        picked.map(named).collect()
    }

    /// The open folder is the library's bin or in it: the bin's copy of `My Files` from the root's row, or the
    /// Instruments picker's `My Files` › `Recently Deleted`. The ≡ menu then offers `Restore` and `Delete permanently`
    /// (which asks), never `Delete`, which would remove a binned file for good.
    fn in_trash(&self) -> bool {
        let open = self.folders.last().map(|f| &f.path);
        open.zip(self.trash.as_ref())
            .is_some_and(|(open, trash)| open.starts_with(trash))
    }

    /// The open folder was reached through the root's bin row (the header's trail then starts with the bin's note).
    fn opened_from_bin_row(&self) -> bool {
        self.bin.is_some() && self.folders.first().map(|f| &f.path) == self.bin.as_ref()
    }

    /// What the ≡ menu depends on.
    fn menu_state(&self) -> MenuState {
        let picked = self.picked();
        let wav = |e: &SongEntry| {
            !e.is_folder && (e.path.extension()).is_some_and(|x| x.eq_ignore_ascii_case("wav"))
        };
        MenuState {
            selected: picked.len(),
            wav: matches!(&picked[..], [e] if wav(e)),
            in_trash: self.in_trash(),
            paste: self.actions.can_paste(),
            // The web downloads each file: a folder cannot be.
            export: !cfg!(mobile)
                && (cfg!(not(target_arch = "wasm32")) || picked.iter().all(|e| !e.is_folder)),
            reveal: FILE_MANAGER,
            ..MenuState::default()
        }
    }

    /// `My Files` is the open folder.
    fn in_my_files(&self) -> bool {
        matches!(&self.folders[..], [open] if Some(&open.path) == self.my_files.as_ref())
    }

    /// The open folder is a library folder, or one inside it: read-only.
    fn in_library_folder(&self) -> bool {
        let open = self.folders.last();
        open.is_some_and(|f| self.roots.iter().any(|r| f.path.starts_with(&r.path)))
    }

    /// The open folder is a factory folder, or one inside it, or a category: read-only.
    fn in_factory(&self) -> bool {
        let first = self.folders.first().map(|f| &f.path);
        first.is_some_and(|f| self.factory.iter().any(|d| f.starts_with(d))) || self.in_category()
    }

    /// The open folder is one of the Instruments picker's categories.
    fn in_category(&self) -> bool {
        (self.folders.first()).is_some_and(|f| self.category(&f.path).is_some())
    }

    /// The category whose folder is `path`.
    fn category(&self, path: &Path) -> Option<&categories::Category> {
        let categories = self.categories.as_deref().unwrap_or_default();
        categories.iter().find(|c| c.folder.path == path)
    }

    /// The rows of `folder`, wherever it is below the root: a category's presets, or the folder's listing ([`read`]),
    /// a factory folder's samples left out; in the Instruments picker's `My Files` a `.flmpst` only when it is an
    /// instrument's ([`categories::preset_file`]).
    fn read_open(&self, library: &dyn SongLibrary, folder: &Path) -> Vec<SongEntry> {
        if let Some(category) = self.category(folder) {
            return category.items.clone();
        }
        let (exts, module_type) = (&self.exts[..], self.module_type);
        let factory = self.factory.iter().any(|d| folder.starts_with(d));
        let group = self.factory_groups.iter().find(|(path, _)| path == folder);
        let mut rows = match group {
            Some((_, sources)) => sources
                .iter()
                .flat_map(|path| read(library, path, exts, module_type, factory))
                .collect(),
            None => read(library, folder, exts, module_type, factory),
        };
        if self.categories.is_some() {
            let instrument = |e: &SongEntry| {
                let preset =
                    (e.path.extension()).is_some_and(|x| x.eq_ignore_ascii_case(PRESET_EXT));
                !preset
                    || library
                        .read(&e.path)
                        .is_ok_and(|b| categories::lists_preset(&b))
            };
            rows.retain(|e| e.is_folder || instrument(e));
        }
        rows
    }

    /// The search's folders and files below the open folder ([`search_bar::Walk`]), walked once: in a folder its rows;
    /// at the root those of `My Files`, the factory folders and the categories, as the root lists
    /// them. Each folder lists in the picker's order ([`Self::ordered`]).
    fn found(&self, library: &dyn SongLibrary) -> &[Found] {
        self.found.get_or_init(|| {
            let list = |folder: &Path| self.ordered(folder, self.read_open(library, folder));
            let mut walk = Walk::skipping(library.trash());
            match self.folders.last() {
                Some(open) => {
                    let place: Vec<&str> = self.folders.iter().map(|f| f.name.as_str()).collect();
                    walk.add(&list, list(&open.path), &place.join("/"));
                }
                None => {
                    // `Default` is a row of its own; the bin's presets are deleted, no results.
                    let rows = self.rows("").into_iter().filter_map(|item| match item {
                        Item::MyFiles(Some(path)) => Some(folder(MY_FILES, path)),
                        // A shortcut's folder is in `My Files`, which the search walks.
                        Item::Entry(e) => Some(e.clone()),
                        _ => None,
                    });
                    walk.add(&list, rows.collect(), "");
                }
            }
            walk.found
        })
    }

    /// `rows` of `folder` in the order the picker lists them: a category's as they are, a factory folder's by index
    /// ([`indexed`]), the user's folders first, then files, each `A-Z`.
    fn ordered(&self, folder: &Path, mut rows: Vec<SongEntry>) -> Vec<SongEntry> {
        if self.category(folder).is_some() {
            return rows;
        }
        match self.factory.iter().any(|d| folder.starts_with(d)) {
            true => rows
                .sort_by(|a, b| (b.is_folder.cmp(&a.is_folder)).then_with(|| a.path.cmp(&b.path))),
            false => rows.sort_by(|a, b| {
                (b.is_folder.cmp(&a.is_folder)).then_with(|| natural(&a.name, &b.name))
            }),
        }
        rows
    }

    /// The search rows for `query`: at the root `Default` if its name holds it, then the found folders and presets that
    /// do.
    fn search_rows<'a>(&'a self, query: &str, library: &dyn SongLibrary) -> Vec<Item<'a>> {
        let default = self.folders.is_empty() && self.default_row;
        let default = default && DEFAULT.to_lowercase().contains(&query.to_lowercase());
        let default = default.then_some(Item::Default);
        default
            .into_iter()
            .chain(self.found_rows(query, self.found(library)))
            .collect()
    }

    /// The search rows of `found` whose name holds `query`, ignoring case.
    fn found_rows<'a>(&self, query: &str, found: &'a [Found]) -> Vec<Item<'a>> {
        matching(found, query)
            .into_iter()
            .map(Item::Found)
            .collect()
    }

    /// Reads the root's factory rows: the folders and presets of every factory folder. Our own bank's and the imported
    /// content's list in sections of their own ([`Self::rows`]), so a row of each with the same name both show.
    fn read_factory(&mut self, library: &dyn SongLibrary) {
        let read = |folder: &PathBuf| read(library, folder, &self.exts, self.module_type, true);
        let mut listings: Vec<Vec<SongEntry>> = self.factory.iter().map(read).collect();
        self.factory_groups.clear();
        if self.module_type == Some(1) {
            for (root, listing) in self.factory.iter().zip(&mut listings) {
                let mut merged = Vec::new();
                for mut entry in std::mem::take(listing) {
                    if entry.is_folder {
                        let source = entry.path.clone();
                        entry.name = categories::category(1, &entry.name)
                            .unwrap_or(&entry.name)
                            .to_owned();
                        entry.path = root.join(&entry.name);
                        if let Some((_, sources)) = self
                            .factory_groups
                            .iter_mut()
                            .find(|(path, _)| *path == entry.path)
                        {
                            sources.push(source);
                            continue;
                        }
                        self.factory_groups.push((entry.path.clone(), vec![source]));
                    }
                    merged.push(entry);
                }
                *listing = merged;
            }
        }
        self.factory_listing = Some(listings);
    }

    /// The rows for `query`: at the root `My Files`, then `Default` in a module scope, then `Recently Deleted` once it
    /// holds the scope's presets, then the factory folders' folders, then their presets: each kind from every factory
    /// folder in turn, ours (under [`HONEYDEW_SECTION`]) before imported content's (under [`ORIGINAL_SECTION`]) where
    /// both list, each folder's in index order (the DW Sampler's `EXP` categories after the others);
    /// in a folder its folders, then its presets, each `A-Z` in the user's files and in index order in a factory
    /// folder. Only those whose name holds `query`, ignoring case.
    fn rows(&self, query: &str) -> Vec<Item<'_>> {
        if self.folders.is_empty() {
            let lower = query.to_lowercase();
            let my_files = Item::MyFiles(self.my_files.as_deref());
            let root = std::iter::once(my_files)
                .chain(self.shortcuts.iter().map(Item::Shortcut))
                .chain(self.default_row.then_some(Item::Default))
                .chain(self.bin.as_deref().map(Item::Bin));
            let root = root.filter(|item| item.name().to_lowercase().contains(&lower));
            let factory = self.factory_listing.as_deref().unwrap_or_default();
            let mut factory: Vec<_> = factory.iter().flat_map(|f| indexed(f, query)).collect();
            // At the root: every folder before every preset; the sort is stable, so each kind keeps the folders' order.
            factory.sort_by_key(|e| !e.is_folder);
            let categories = self.categories.as_deref().unwrap_or_default();
            let categories = categories
                .iter()
                .filter(|c| c.folder.name.to_lowercase().contains(&lower));
            let (own, their): (Vec<_>, Vec<_>) = categories.partition(|c| categories::is_own(c));
            // Ours, then the Original Content's, each under its header where the picker lists both.
            let (ours, theirs): (Vec<_>, Vec<_>) = factory
                .into_iter()
                .partition(|e| content::is_factory(&e.path));
            let ours: Vec<&SongEntry> = ours
                .into_iter()
                .chain(own.into_iter().map(|c| &c.folder))
                .collect();
            let theirs: Vec<&SongEntry> = theirs
                .into_iter()
                .chain(their.into_iter().map(|c| &c.folder))
                .collect();
            let both = !ours.is_empty() && !theirs.is_empty();
            let rows = root
                .chain(both.then_some(Item::Section(HONEYDEW_SECTION)))
                .chain(ours.into_iter().map(Item::Entry))
                .chain(both.then_some(Item::Section(ORIGINAL_SECTION)))
                .chain(theirs.into_iter().map(Item::Entry));
            return rows.collect();
        }
        let listing = self.listing.as_deref().unwrap_or_default();
        // A category keeps its index order.
        if self.in_category() {
            let lower = query.to_lowercase();
            let rows = listing
                .iter()
                .filter(|e| e.name.to_lowercase().contains(&lower));
            return rows.map(Item::Entry).collect();
        }
        let mut rows = indexed(listing, query);
        if !self.in_factory() {
            rows.sort_by(|a, b| {
                (b.is_folder.cmp(&a.is_folder)).then_with(|| natural(&a.name, &b.name))
            });
        }
        // `My Files` ends in the library folders.
        let lower = query.to_lowercase();
        let roots = (self
            .in_my_files()
            .then_some(&self.roots)
            .into_iter()
            .flatten())
        .filter(|e| e.name.to_lowercase().contains(&lower));
        rows.into_iter().chain(roots).map(Item::Entry).collect()
    }

    /// The rows' names, for `query`, once the folders `path` are opened from the root one by one, as clicks would.
    #[cfg(test)]
    pub(crate) fn names_in(&mut self, library: &dyn SongLibrary, path: &[&str]) -> Vec<String> {
        self.read_factory(library);
        // A section's name picks the row in that section: `[ORIGINAL_SECTION, "Bass"]`.
        let mut section = None;
        for name in path {
            if [HONEYDEW_SECTION, ORIGINAL_SECTION].contains(name) {
                section = Some(*name);
                continue;
            }
            let rows = self.rows("");
            let from = (rows.iter())
                .position(|i| matches!(i, Item::Section(s) if Some(*s) == section))
                .map_or(0, |at| at + 1);
            section = None;
            let folder = match rows.into_iter().skip(from).find(|i| i.name() == *name) {
                Some(Item::MyFiles(Some(path))) => SongEntry {
                    name: MY_FILES.into(),
                    path: path.to_owned(),
                    is_folder: true,
                    recency: 0,
                },
                Some(Item::Entry(e)) if e.is_folder => e.clone(),
                Some(Item::Shortcut(shortcut)) => shortcut.entry.clone(),
                other => panic!("{name}: {other:?}"),
            };
            self.folders.push(folder);
            let path = self.folders.last().unwrap().path.clone();
            self.listing = Some(self.read_open(library, &path));
        }
        self.rows("")
            .into_iter()
            .map(|i| i.name().to_owned())
            .collect()
    }

    /// The root's title.
    #[cfg(test)]
    pub(crate) fn root_title(&self) -> &str {
        &self.title
    }

    /// The path of the row named `name`, a file the picker would pick.
    #[cfg(test)]
    pub(crate) fn path_of(&self, name: &str) -> Option<PathBuf> {
        match self.rows("").into_iter().find(|i| i.name() == name)? {
            Item::Entry(e) if !e.is_folder => Some(e.path.clone()),
            _ => None,
        }
    }

    /// The header's text: the root's title at the root; in a folder the breadcrumb ([`crumb_text`]) from the root's
    /// title down to the open folder. The bin's crumb is its note (`Recently Deleted (automatically deleted after 30
    /// days)`), as SONGS': first in the trail from the root's bin row, or in its place below the Instruments picker's
    /// `My Files`.
    fn header(&self) -> String {
        if self.folders.is_empty() {
            // The Back arrow shows at a nested list's root too.
            return match self.nested {
                true => crumb_text([self.title.as_str()]),
                false => self.title.clone(),
            };
        }
        let (first, folders) = match self.opened_from_bin_row() {
            true => (bin_crumb(), &self.folders[1..]),
            false => (self.title.clone(), &self.folders[..]),
        };
        // The bin opened as a folder of `My Files` (the Instruments picker's) reads as the bin's note too.
        let names: Vec<String> = (folders.iter())
            .map(|f| match Some(&f.path) == self.trash.as_ref() {
                true => bin_crumb(),
                false => f.name.clone(),
            })
            .collect();
        crumb_text(std::iter::once(first.as_str()).chain(names.iter().map(String::as_str)))
    }

    /// `item` is the last pick.
    fn is_picked(&self, item: Item) -> bool {
        match (item, &self.picked) {
            (Item::Default, Some(None)) => true,
            (Item::Entry(e), Some(_)) if e.is_folder => self.holds_pick(&e.path),
            (Item::MyFiles(Some(path)) | Item::Bin(path), Some(_)) => self.holds_pick(path),
            (Item::Shortcut(shortcut), Some(_)) => self.holds_pick(&shortcut.entry.path),
            (Item::Entry(e), Some(Some(path))) => same_file(&e.path, path),
            (Item::Found(f), Some(Some(path))) => {
                !f.entry.is_folder && same_file(&f.entry.path, path)
            }
            _ => false,
        }
    }

    /// `folder`, a row of the open folder, is the one the last pick was made in, or one above it.
    fn holds_pick(&self, folder: &Path) -> bool {
        let depth = self.folders.len();
        let open = self.folders.iter().map(|f| &f.path);
        self.picked_in.get(depth).is_some_and(|f| f == folder) && open.eq(&self.picked_in[..depth])
    }
}

/// A factory folder's rows for `query` (a factory bank keeps the index order): those whose name holds `query`, ignoring
/// case; folders first, then files, each by the bytes of their paths.
fn indexed<'a>(entries: &'a [SongEntry], query: &str) -> Vec<&'a SongEntry> {
    let query = query.to_lowercase();
    let mut rows: Vec<_> = (entries.iter())
        .filter(|e| e.name.to_lowercase().contains(&query))
        .collect();
    rows.sort_by(|a, b| (b.is_folder.cmp(&a.is_folder)).then_with(|| a.path.cmp(&b.path)));
    rows
}

/// The `A-Z` compare of the user's files, natural alphanumeric: a run of digits by its value, anything else without
/// case, so `Grand 2` comes before `Grand 10`; names that tie so (`Grand 02`, `Grand 2`) compare by their bytes.
pub(crate) fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let order = match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let (n, m) = (number(&mut x), number(&mut y));
                n.len().cmp(&m.len()).then_with(|| n.cmp(&m))
            }
            (Some(c), Some(d)) => {
                x.next();
                y.next();
                c.to_lowercase().cmp(d.to_lowercase())
            }
        };
        if order.is_ne() {
            return order;
        }
    }
}

/// The digits at the start of `chars`, taken off it, without their leading zeros.
fn number(chars: &mut Peekable<Chars>) -> String {
    let digits: String = std::iter::from_fn(|| chars.next_if(char::is_ascii_digit)).collect();
    digits.trim_start_matches('0').to_owned()
}

/// A long press then a drag on `item`: an audio file's row drags the file out to the playlist
/// ([`crate::ui::file_drag`]).
fn drag_out(ctx: &Context, item: Item) -> Go {
    let entry = match item {
        Item::Entry(e) => e,
        Item::Found(f) => &f.entry,
        _ => return Go::Dragged,
    };
    if !entry.is_folder && crate::project_files::is_audio(&entry.path) {
        crate::ui::file_drag::start(ctx, &entry.path, &entry.name);
    }
    Go::Dragged
}

/// `a` and `b` name the same file: component by component, without case where the file system ignores it
/// ([`FOLD_CASE`]), as a revealed pad sample's path may be written ([`PresetPicker::reveal`]).
fn same_file(a: &Path, b: &Path) -> bool {
    inside(a, b, FOLD_CASE) && inside(b, a, FOLD_CASE)
}

fn folder(name: &str, path: &Path) -> SongEntry {
    SongEntry {
        name: name.into(),
        path: path.to_owned(),
        is_folder: true,
        recency: 0,
    }
}

/// A popup's items: the ≡ menu at its button, or a message's lines and choices (`true` is `OK` or `Yes`).
enum Items {
    Options(Pos2, Vec<PopupItem<Opt>>),
    Answer(Vec<PopupItem<bool>>),
}

/// The items of `popup`, the ≡ menu's from `state` (with `files`, the file actions), then its shortcut item while
/// `shortcut` ([`PresetPicker::shortcut_state`]). A message is its line, then `OK`; the question its line, then `Yes`
/// / `No` (as the app's messages).
fn popup_items(popup: &Popup, state: MenuState, shortcut: Option<bool>, files: bool) -> Items {
    let (line, choices): (&str, &[(bool, &'static str)]) = match popup {
        Popup::Options(at) => {
            let mut items = if files {
                options_menu(state)
            } else {
                Vec::new()
            };
            if let Some(shortcut) = shortcut {
                shortcut_item(&mut items, shortcut);
            }
            return Items::Options(*at, items);
        }
        Popup::Message(line) => (line, &[(true, "OK")]),
        Popup::Confirm(line) => (line, &[(true, "Yes"), (false, "No")]),
    };
    let header = PopupItem::header(0, 0, line.to_owned());
    let choices = (1..)
        .zip(choices)
        .map(|(row, &(yes, label))| PopupItem::new(yes, 0, row, label));
    Items::Answer(std::iter::once(header).chain(choices).collect())
}

/// `items` in a popup centred on `at` inside the screen, modal over the panel too ([`popup::show`]).
pub(crate) fn modal<T: Copy>(
    ctx: &Context,
    cx: &UiCtx,
    id: Id,
    at: Pos2,
    items: &[PopupItem<T>],
) -> PopupResult<T> {
    let screen = ctx.content_rect();
    let blocker = Area::new(id.with("blocker"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .constrain(false)
        .fade_in(false)
        .sense(Sense::click_and_drag())
        .show(ctx, |ui| {
            ui.allocate_exact_size(screen.size(), Sense::hover())
        })
        .response;
    let mut result = popup::show(ctx, id, at, screen, items, cx);
    result.close |= blocker.clicked() || blocker.secondary_clicked() || blocker.middle_clicked();
    // Both above the panel, however a press raised it; the blocker, made first, stays under the popup.
    ctx.move_to_top(blocker.layer_id);
    ctx.move_to_top(popup::layer(id));
    result
}

/// A library seen through [`PresetPicker::show`]: it lists and reads, and changes nothing.
struct ReadOnly<'a>(&'a dyn SongLibrary);

impl SongLibrary for ReadOnly<'_> {
    fn list(&self, folder: Option<&Path>) -> io::Result<Vec<SongEntry>> {
        self.0.list(folder)
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.0.read(path)
    }

    fn store(&mut self, _: &str, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// The search leaves the bin out ([`crate::ui::search_bar::Walk`]).
    fn trash(&self) -> Option<PathBuf> {
        self.0.trash()
    }
}

/// `folder`'s folders and files of any of `exts`, each file named by its stem; with `module_type`, only the presets that
/// load into that module type ([`crate::project_files::fits`]). A missing or unreadable folder is empty, and so is an
/// unreadable preset.
///
/// A folder sharing a program's stem, without case, is that program's sample folder and is left out: a DW program's
/// zones are in the folder next to the `.dwp` that has the `.dwp`'s base name, and the Essential Pianos presets keep
/// theirs so too.
/// - `hide_samples` (a read-only factory or content folder): a program is any listed file but an audio file
///   ([`SAMPLE_EXTS`]); a picker that lists no programs there (the sample picker) lists the folder.
/// - Otherwise (the user's files): only a `.dwp` or `.sfz`, listed or not, without case (an `.sfz` the instrument
///   builder makes keeps its samples so). A folder the user makes beside their preset of its name is theirs, and lists.
fn read(
    library: &dyn SongLibrary,
    folder: &Path,
    exts: &[&str],
    module_type: Option<u16>,
    hide_samples: bool,
) -> Vec<SongEntry> {
    let entries = library.list(Some(folder)).unwrap_or_default();
    // The `.dwp` and `.sfz` files' stems, listed or not, before `keep` names the files by their stems.
    let program =
        |x: &std::ffi::OsStr| x.eq_ignore_ascii_case(DWP_EXT) || x.eq_ignore_ascii_case(SFZ_EXT);
    let dwps: Vec<String> = (entries.iter())
        .map(|e| e.path.as_path())
        .filter(|name| name.extension().is_some_and(program))
        .filter_map(|name| Some(name.file_stem()?.to_string_lossy().to_lowercase()))
        .collect();
    let keep = |mut entry: SongEntry| {
        if !entry.is_folder {
            let name = Path::new(&entry.name);
            if !name
                .extension()
                .is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
            {
                return None;
            }
            // ponytail: reads each `.flmpst` whole for its HEAD, once per folder opened; a header-only read on the
            // library if user folders grow large.
            if !fits(name, module_type, || library.read(&entry.path).ok()) {
                return None;
            }
            entry.name = name.file_stem()?.to_string_lossy().into_owned();
        }
        Some(entry)
    };
    let listed: Vec<SongEntry> = entries.into_iter().filter_map(keep).collect();
    let audio = |e: &SongEntry| {
        let ext = e.path.extension();
        ext.is_some_and(|x| SAMPLE_EXTS.iter().any(|a| x.eq_ignore_ascii_case(a)))
    };
    let programs: Vec<String> = match hide_samples {
        true => (listed.iter())
            .filter(|e| !e.is_folder && !audio(e))
            .filter_map(|e| Some(e.path.file_stem()?.to_string_lossy().to_lowercase()))
            .collect(),
        false => dwps,
    };
    let samples = |e: &SongEntry| e.is_folder && programs.contains(&e.name.to_lowercase());
    listed.into_iter().filter(|e| !samples(e)).collect()
}

pub mod categories;

#[cfg(test)]
mod tests;
