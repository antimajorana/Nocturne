use crate::commands::{self, Output, Params};
use crate::error::EngineError;
use crate::ocr::NativeOcrBackend;
use crate::sync::{SecretStore, SyncHttpClient, default_http_client, default_secret_store};
use crate::tool_state::{
    DockRoster, EraserKind, EraserToggleMode, InkActiveMode, InkOptions, InkPenKind, InkToolState, LibraryView, StudioOptions, ToolbarDock,
    UiLayoutMode,
};
use nocturne_store::tree::{self, Node};
use nocturne_store::{Settings, StoreError};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A notebooks folder, the settings, and a cached copy of the tree.
pub struct Session {
    root: PathBuf,
    /// Notebooks kept somewhere else and opened anyway. A notebook is a folder, so one can
    /// live outside the notebooks folder; opening it must not put away the others, which is
    /// why these sit beside the root rather than replacing it. Remembered in the settings.
    extra: Vec<PathBuf>,
    /// Notebooks inside the notebooks folder that have been put away. Remembered in settings.
    closed: Vec<PathBuf>,
    pub settings: Settings,
    tree: Vec<Node>,
    favourite_pages: Vec<FavouritePage>,
    saved_searches: Vec<String>,
    ink_tool: InkToolState,
    finger_drawing: bool,
    ink_options: InkOptions,
    pub(crate) pdf_text: crate::reading::PdfCache,
    studio_options: StudioOptions,
    dock_chosen: bool,
    pub(crate) drive_selection: Option<crate::sync::VerifiedDrive>,
    sync_http: Arc<dyn SyncHttpClient>,
    sync_secrets: Arc<dyn SecretStore>,
    native_ocr: Option<Arc<dyn NativeOcrBackend>>,
}

/// How the settings file keeps the list. A vertical bar cannot appear in a Windows path and
/// is vanishingly rare elsewhere, which makes it a safe separator for one line of them.
const OPEN_KEY: &str = "open_notebooks";
const CLOSED_KEY: &str = "closed_notebooks";
const SEP: char = '|';
/// Whether one finger draws. Off unless the file says `true`.
const FINGER_DRAWING_KEY: &str = "finger_drawing";
const FAVOURITE_PAGES_KEY: &str = "favourite_pages";
const SAVED_SEARCHES_KEY: &str = "library_saved_searches";

fn search_phrase(query: &str) -> String {
    query.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn load_searches(settings: &Settings) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    settings
        .get(SAVED_SEARCHES_KEY)
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|query| search_phrase(&query))
        .filter(|query| Session::valid_saved_search(query) && seen.insert(query.to_lowercase()))
        .take(Session::MAX_SAVED_SEARCHES)
        .collect()
}

#[derive(Clone, Debug)]
enum FavouritePage {
    Id(String),
    LegacyPath(PathBuf),
}

impl FavouritePage {
    fn matches(&self, path: &Path, id: &str) -> bool {
        match self {
            Self::Id(saved) => id == saved,
            Self::LegacyPath(saved) => path == saved,
        }
    }

    fn load(settings: &Settings) -> Vec<Self> {
        settings
            .get(FAVOURITE_PAGES_KEY)
            .and_then(|raw| serde_json::from_str::<Vec<(String, Option<PathBuf>)>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(id, legacy_path)| if id.is_empty() { legacy_path.map(Self::LegacyPath) } else { Some(Self::Id(id)) })
            .collect()
    }

    fn save(entries: &[Self], settings: &Settings) -> Result<(), EngineError> {
        let entries: Vec<_> = entries
            .iter()
            .map(|entry| match entry {
                Self::Id(id) => (id.as_str(), None),
                Self::LegacyPath(path) => ("", Some(path.as_path())),
            })
            .collect();
        let value = serde_json::to_string(&entries).map_err(|e| EngineError::BadParam(e.to_string()))?;
        settings.set(FAVOURITE_PAGES_KEY, &value)?;
        Ok(())
    }
}

impl Session {
    /// Opens (and creates, if needed) the notebooks folder `root`.
    pub fn new(root: &Path, settings: Settings) -> Result<Session, EngineError> {
        std::fs::create_dir_all(root).map_err(|e| StoreError::io("create", root, e))?;
        let root = std::fs::canonicalize(root).map_err(|e| StoreError::io("open", root, e))?;
        let extra =
            settings.get(OPEN_KEY).map(|v| v.split(SEP).map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from).collect()).unwrap_or_default();
        let closed =
            settings.get(CLOSED_KEY).map(|v| v.split(SEP).map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from).collect()).unwrap_or_default();
        let sync_http = default_http_client();
        let sync_secrets = default_secret_store(&settings);
        let ink_options = InkOptions::load(&settings);
        let studio_options = StudioOptions::load(&settings);
        let dock_chosen = settings.get(StudioOptions::TOOLBAR_DOCK_KEY).and_then(|v| ToolbarDock::parse(&v)).is_some();
        let finger_drawing = settings.get(FINGER_DRAWING_KEY).is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
        let favourite_pages = FavouritePage::load(&settings);
        let saved_searches = load_searches(&settings);
        let mut s = Session {
            root,
            extra,
            closed,
            settings,
            tree: Vec::new(),
            favourite_pages,
            saved_searches,
            ink_tool: InkToolState::default(),
            finger_drawing,
            ink_options,
            pdf_text: crate::reading::PdfCache::default(),
            studio_options,
            dock_chosen,
            drive_selection: None,
            sync_http,
            sync_secrets,
            native_ocr: None,
        };
        s.refresh();
        Ok(s)
    }

    /// Replaces the cloud-sync HTTP and secret-storage backends (for example `NSURLSession` and
    /// Security.framework Keychain on iPadOS).
    pub fn set_sync_backends(&mut self, http: Arc<dyn SyncHttpClient>, secrets: Arc<dyn SecretStore>) {
        self.sync_http = http;
        self.sync_secrets = secrets;
    }

    /// Supply the picker result for the upcoming sync.configure command.
    pub fn set_drive_selection(&mut self, choice: Option<crate::sync::VerifiedDrive>) {
        self.drive_selection = choice;
    }

    pub fn sync_http(&self) -> Arc<dyn SyncHttpClient> {
        Arc::clone(&self.sync_http)
    }

    pub fn sync_secrets(&self) -> Arc<dyn SecretStore> {
        Arc::clone(&self.sync_secrets)
    }

    /// Installs a platform-native on-device OCR backend (for example Apple Vision on iPadOS/macOS).
    pub fn set_native_ocr_backend(&mut self, backend: Arc<dyn NativeOcrBackend>) {
        self.native_ocr = Some(backend);
    }

    /// Returns the installed platform-native on-device OCR backend, if any.
    pub fn native_ocr_backend(&self) -> Option<Arc<dyn NativeOcrBackend>> {
        self.native_ocr.clone()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The notebooks, as last read from disk. Commands that change the tree refresh it.
    pub fn tree(&self) -> &[Node] {
        &self.tree
    }

    /// Snapshot of the identities shown by the library. Batch actions can
    /// validate a large selection with one tree walk, including legacy pages
    /// that have a path but no ID.
    pub fn open_page_ids(&self) -> std::collections::HashMap<&Path, &str> {
        fn collect<'a>(nodes: &'a [Node], out: &mut std::collections::HashMap<&'a Path, &'a str>) {
            for node in nodes {
                if node.info.kind == nocturne_store::NodeKind::Page {
                    out.insert(&node.path, &node.info.id);
                }
                collect(&node.children, out);
            }
        }
        let mut ids = std::collections::HashMap::new();
        collect(&self.tree, &mut ids);
        ids
    }

    /// Favourite pages in open notebooks, most recently added first.
    pub fn favourite_pages(&self) -> Vec<(PathBuf, String)> {
        use std::collections::HashMap;

        fn collect(nodes: &[Node], ids: &HashMap<&str, usize>, paths: &HashMap<&Path, usize>, out: &mut Vec<(usize, PathBuf, String)>) {
            for node in nodes {
                if node.info.kind == nocturne_store::NodeKind::Page
                    && let Some(&index) = ids.get(node.info.id.as_str()).into_iter().chain(paths.get(node.path.as_path())).min()
                {
                    out.push((index, node.path.clone(), node.info.title.clone()));
                }
                collect(&node.children, ids, paths, out);
            }
        }

        if self.favourite_pages.is_empty() {
            return Vec::new();
        }
        // Each grid frame needs the open favourites. Index saved positions once instead
        // of scanning the whole list for every page, retaining the earliest match.
        let mut ids = HashMap::new();
        let mut paths = HashMap::new();
        for (index, entry) in self.favourite_pages.iter().enumerate() {
            match entry {
                FavouritePage::Id(id) => ids.entry(id.as_str()).or_insert(index),
                FavouritePage::LegacyPath(path) => paths.entry(path.as_path()).or_insert(index),
            };
        }
        let mut pages = Vec::new();
        collect(&self.tree, &ids, &paths, &mut pages);
        pages.sort_by_key(|(index, ..)| *index);
        pages.into_iter().map(|(_, path, title)| (path, title)).collect()
    }

    pub fn is_page_favourite(&self, path: &Path, id: &str) -> bool {
        self.favourite_pages.iter().any(|entry| entry.matches(path, id))
    }

    /// One settings write for the entire selection. Keep the original in-memory
    /// order on failure, and preserve the position of existing favourites.
    pub(crate) fn set_page_favourites(&mut self, pages: Vec<(PathBuf, String)>, enabled: bool) -> Result<(), EngineError> {
        use std::collections::HashSet;

        let mut entries = self.favourite_pages.clone();
        if enabled {
            let mut ids = HashSet::new();
            let mut paths = HashSet::new();
            for entry in &entries {
                match entry {
                    FavouritePage::Id(id) => {
                        ids.insert(id.clone());
                    }
                    FavouritePage::LegacyPath(path) => {
                        paths.insert(path.clone());
                    }
                }
            }
            let mut added = Vec::new();
            for (path, id) in pages {
                if paths.contains(&path) {
                    continue;
                }
                if id.is_empty() {
                    paths.insert(path.clone());
                    added.push(FavouritePage::LegacyPath(path));
                } else if ids.insert(id.clone()) {
                    added.push(FavouritePage::Id(id));
                }
            }
            entries.splice(0..0, added);
        } else {
            let (paths, ids): (HashSet<_>, HashSet<_>) = pages.into_iter().unzip();
            entries.retain(|entry| match entry {
                FavouritePage::Id(id) => !ids.contains(id),
                FavouritePage::LegacyPath(path) => !paths.contains(path),
            });
        }
        if entries.len() != self.favourite_pages.len() {
            FavouritePage::save(&entries, &self.settings)?;
            self.favourite_pages = entries;
        }
        Ok(())
    }

    pub const MAX_SAVED_SEARCHES: usize = 16;

    /// Queries stay on this device. Page text, snippets and paths are never saved here.
    pub fn saved_searches(&self) -> &[String] {
        &self.saved_searches
    }

    pub fn valid_saved_search(query: &str) -> bool {
        !query.trim().is_empty() && query.chars().count() <= 160 && !query.chars().any(char::is_control)
    }

    pub fn saved_search_index(&self, query: &str) -> Option<usize> {
        let term = search_phrase(query).to_lowercase();
        self.saved_searches.iter().position(|saved| saved.to_lowercase() == term)
    }

    pub(crate) fn set_saved_search(&mut self, query: &str, enabled: bool) -> Result<(), EngineError> {
        if !Self::valid_saved_search(query) {
            return Err(EngineError::BadParam("save a search of 1 to 160 printable characters".into()));
        }
        let mut updated = self.saved_searches.clone();
        match (self.saved_search_index(query), enabled) {
            (Some(index), false) => {
                updated.remove(index);
            }
            (None, true) if updated.len() < Self::MAX_SAVED_SEARCHES => updated.insert(0, search_phrase(query)),
            (None, true) => return Err(EngineError::BadParam("remove a saved search first".into())),
            _ => return Ok(()),
        }
        let value = serde_json::to_string(&updated).map_err(|error| EngineError::BadParam(error.to_string()))?;
        self.settings.set(SAVED_SEARCHES_KEY, &value)?;
        self.saved_searches = updated;
        Ok(())
    }

    /// Follows a page or container move so its favourite paths still resolve.
    pub fn relocate_favourite_paths(&mut self, from: &Path, to: &Path) {
        let mut changed = false;
        for favourite in &mut self.favourite_pages {
            if let FavouritePage::LegacyPath(path) = favourite
                && let Ok(suffix) = path.strip_prefix(from)
            {
                *path = if suffix.as_os_str().is_empty() { to.to_path_buf() } else { to.join(suffix) };
                changed = true;
            }
        }
        if changed {
            // The folder operation has committed. Keep the updated path for this session
            // even if the preferences file is currently unwritable.
            let _ = FavouritePage::save(&self.favourite_pages, &self.settings);
        }
    }

    pub fn refresh(&mut self) {
        self.tree = tree::load_notebooks(&self.root);
        self.closed.retain(|p| p.is_dir());
        self.tree.retain(|n| !self.closed.contains(&n.path));
        // The notebooks opened from elsewhere, in the order they were opened, after the
        // ones in the notebooks folder. A folder that has gone is quietly left out.
        self.extra.retain(|p| p.is_dir());
        for path in &self.extra {
            if let Some(node) = tree::load_tree(path)
                && node.info.kind == nocturne_store::NodeKind::Notebook
                && !self.tree.iter().any(|n| n.path == node.path)
            {
                self.tree.push(node);
            }
        }
    }

    /// The notebooks opened from outside the notebooks folder.
    pub fn opened_elsewhere(&self) -> &[PathBuf] {
        &self.extra
    }

    /// Opens a notebook that lives outside the notebooks folder, keeping everything that is
    /// already open. Opening one that is already there changes nothing.
    pub fn open_notebook(&mut self, path: &Path) -> Result<PathBuf, EngineError> {
        let path = std::fs::canonicalize(path).map_err(|_| StoreError::NotFound(path.display().to_string()))?;
        if nocturne_store::notebook_trash::contains(&self.root, &path) {
            return Err(EngineError::BadParam("restore this notebook from Trash before opening it".into()));
        }
        if tree::read_node(&path).is_none() {
            let title = tree::folder_name(&path);
            nocturne_store::ops::initialize_notebook(&path, &title, None, &self.settings)?;
        }
        let info = tree::read_node(&path).ok_or_else(|| EngineError::BadParam(format!("{} is not a notebook", path.display())))?;
        if info.kind != nocturne_store::NodeKind::Notebook {
            return Err(EngineError::BadParam(format!("{} is a {}, not a notebook", path.display(), info.kind.label().to_lowercase())));
        }
        if !path.starts_with(&self.root) && !self.extra.contains(&path) {
            self.extra.push(path.clone());
            self.remember();
        }
        self.closed.retain(|p| p != &path);
        self.remember_closed();
        self.refresh();
        Ok(path)
    }

    /// Puts a notebook away again. Nothing is deleted.
    pub fn close_notebook(&mut self, path: &Path) -> bool {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if canon.starts_with(&self.root) {
            if self.closed.contains(&canon) || !tree::read_node(&canon).is_some_and(|n| n.kind == nocturne_store::NodeKind::Notebook) {
                return false;
            }
            self.closed.push(canon);
            self.remember_closed();
            self.refresh();
            return true;
        }
        let before = self.extra.len();
        self.extra.retain(|p| p != &canon);
        if self.extra.len() != before {
            self.remember();
            self.refresh();
            return true;
        }
        false
    }

    fn remember(&self) {
        let line = self.extra.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join(&SEP.to_string());
        let _ = self.settings.set(OPEN_KEY, &line);
    }

    fn remember_closed(&self) {
        let line = self.closed.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join(&SEP.to_string());
        let _ = self.settings.set(CLOSED_KEY, &line);
    }

    /// The page to show for `path`: the page itself, or the first page inside a notebook,
    /// section group or section. `path` is relative to the notebooks folder or absolute. A
    /// notebook kept somewhere else is opened first, and one that was put away is opened again,
    /// so the window, the command line and an agent all open the same thing the same way.
    pub fn page_to_show(&mut self, path: &str) -> Result<PathBuf, EngineError> {
        let p = Path::new(path);
        let joined = if p.is_absolute() { p.to_path_buf() } else { self.root.join(p) };
        let canon = std::fs::canonicalize(&joined).map_err(|_| StoreError::NotFound(path.to_string()))?;
        let notebook = canon.ancestors().find(|a| tree::read_node(a).is_some_and(|n| n.kind == nocturne_store::NodeKind::Notebook));
        if let Some(notebook) = notebook.map(Path::to_path_buf) {
            let known = notebook.starts_with(&self.root) || self.extra.contains(&notebook);
            if !known || self.closed.contains(&notebook) {
                self.open_notebook(&notebook)?;
            }
        }
        let dir = self.resolve(path)?;
        let node = tree::load_tree(&dir).ok_or_else(|| EngineError::BadParam(format!("{path} is not a notebook, section group, section or page")))?;
        first_page(&node).ok_or_else(|| EngineError::BadParam(format!("there is no page in {path} yet")))
    }

    /// An absolute path or a path relative to the notebooks folder, resolved and
    /// confined to the notebooks folder.
    pub fn resolve(&self, path: &str) -> Result<PathBuf, EngineError> {
        let p = Path::new(path);
        let joined = if p.is_absolute() { p.to_path_buf() } else { self.root.join(p) };
        let canon = std::fs::canonicalize(&joined).map_err(|_| StoreError::NotFound(path.to_string()))?;
        if nocturne_store::notebook_trash::contains(&self.root, &canon) {
            return Err(EngineError::BadParam("restore this notebook from Trash first".into()));
        }
        // Inside the notebooks folder, or inside a notebook opened from somewhere else.
        if !canon.starts_with(&self.root) && !self.extra.iter().any(|n| canon.starts_with(n)) {
            return Err(EngineError::BadParam("that path is outside the notebooks folder".into()));
        }
        Ok(canon)
    }

    /// Runs a command by id. A panic inside the command becomes `EngineError::Panicked`.
    pub fn run(&mut self, id: &str, params: &Params) -> Result<Output, EngineError> {
        let spec = commands::registry().iter().find(|c| c.id == id).ok_or_else(|| EngineError::UnknownCommand(id.to_string()))?;
        let result = guarded(|| (spec.run)(self, params))?;
        if spec.changes_tree && result.is_ok() {
            self.refresh();
        }
        result
    }

    /// Stores bytes (for example a pasted picture) as an attachment of a page.
    /// Returns the relative link, `assets/<name>`.
    pub fn attach_bytes(&mut self, page: &str, name: &str, bytes: &[u8]) -> Result<String, EngineError> {
        let dir = self.resolve(page)?;
        guarded(|| nocturne_store::assets::attach_bytes(&dir, name, bytes).map_err(EngineError::from))?
    }

    /// Current synchronized ink tool state.
    pub fn ink_tool_state(&self) -> InkToolState {
        self.ink_tool
    }

    /// Sets the active pointer/ink mode without altering the remembered writing tool or rack index.
    pub fn set_ink_mode(&mut self, mode: InkActiveMode) {
        self.ink_tool.active_mode = mode;
    }

    /// Selects a writing nib at `rack_index` and enters `Draw` mode.
    pub fn select_writing_tool(&mut self, tool: InkPenKind, rack_index: usize) {
        self.ink_tool.previous_writing_tool = tool;
        self.ink_tool.rack_index = rack_index;
        self.ink_tool.active_mode = InkActiveMode::Draw;
    }

    /// Updates the remembered writing nib metadata without changing the active mode.
    pub fn sync_writing_tool_metadata(&mut self, tool: InkPenKind, rack_index: usize) {
        self.ink_tool.previous_writing_tool = tool;
        self.ink_tool.rack_index = rack_index;
    }

    /// Applies an eraser toggle transition and returns the updated [`InkToolState`].
    pub fn toggle_eraser(&mut self, mode: EraserToggleMode) -> InkToolState {
        self.ink_tool.active_mode = match mode {
            EraserToggleMode::Toggle => {
                if self.ink_tool.active_mode == InkActiveMode::Erase {
                    InkActiveMode::Draw
                } else {
                    InkActiveMode::Erase
                }
            }
            EraserToggleMode::Eraser => InkActiveMode::Erase,
            EraserToggleMode::Pen => InkActiveMode::Draw,
        };
        self.ink_tool
    }

    /// Whether single-finger touch draws on the canvas instead of scrolling/panning.
    pub fn finger_drawing(&self) -> bool {
        self.finger_drawing
    }

    /// Explicitly sets whether single-finger touch draws on the canvas, and remembers it in the
    /// settings file. A settings file that cannot be written does not undo the choice: it still
    /// holds for this session, as the other remembered tool choices do.
    pub fn set_finger_drawing(&mut self, enabled: bool) {
        self.finger_drawing = enabled;
        let _ = self.settings.set(FINGER_DRAWING_KEY, if enabled { "true" } else { "false" });
    }

    /// Toggles `finger_drawing` and returns the new state.
    pub fn toggle_finger_drawing(&mut self) -> bool {
        self.set_finger_drawing(!self.finger_drawing);
        self.finger_drawing
    }

    /// The ink choices that are not a pen: what the eraser takes, how wide it is, and whether a
    /// held pen straightens its stroke.
    pub fn ink_options(&self) -> InkOptions {
        self.ink_options
    }

    /// Sets what the eraser takes, and remembers it in the settings file.
    pub fn set_eraser_kind(&mut self, kind: EraserKind) {
        self.ink_options.eraser_kind = kind;
        let _ = self.settings.set(InkOptions::ERASER_MODE_KEY, kind.id());
    }

    /// Sets how wide the eraser is, in points across, and remembers it. A width outside the
    /// limits, or one that is not a number, is refused and changes nothing.
    pub fn set_eraser_width(&mut self, width: f32) -> bool {
        if !width.is_finite() || !(crate::tool_state::MIN_ERASER_WIDTH..=crate::tool_state::MAX_ERASER_WIDTH).contains(&width) {
            return false;
        }
        self.ink_options.eraser_width = width;
        let _ = self.settings.set(InkOptions::ERASER_WIDTH_KEY, &width.to_string());
        true
    }

    /// Sets whether a pen held still at the end of a stroke straightens it, and remembers it.
    pub fn set_hold_to_straighten(&mut self, enabled: bool) {
        self.ink_options.hold_to_straighten = enabled;
        let _ = self.settings.set(InkOptions::HOLD_TO_STRAIGHTEN_KEY, if enabled { "true" } else { "false" });
    }

    /// How Tablet Studio is laid out: the edge its tool bar sits on, and the tools on it.
    pub fn studio_options(&self) -> StudioOptions {
        self.studio_options
    }

    /// Update the live preferences only after the settings file has been written.
    pub(crate) fn save_writing_options(&mut self, options: StudioOptions) -> Result<(), StoreError> {
        let value = |on| if on { "true" } else { "false" };
        self.settings.set_many(&[
            ("left_handed", value(options.left_handed)),
            ("auto_hide", value(options.auto_hide)),
            ("tap_gestures", value(options.tap_gestures)),
            ("swipe_recents", value(options.swipe_recents)),
        ])?;
        self.studio_options = options;
        Ok(())
    }

    /// Resolve the automatic edge for this pane without saving an orientation change.
    pub fn studio_options_for(&self, wide_landscape: bool) -> StudioOptions {
        let mut options = self.studio_options;
        if !self.dock_chosen && wide_landscape {
            options.toolbar_dock = ToolbarDock::Left;
        }
        options
    }

    /// Re-read the defaults after resetting the settings file.
    pub fn reset_studio_options(&mut self) {
        self.studio_options = StudioOptions::default();
        self.dock_chosen = false;
    }

    /// Whether a user chose an edge for the floating case. Older settings use the same key.
    pub fn has_docked_tools(&self) -> bool {
        self.dock_chosen
    }

    pub fn use_floating_pencils(&mut self) {
        let _ = self.save_pencil_placement(None);
    }

    /// Move the floating pencil case to an edge of the page view and remember the choice.
    pub fn set_toolbar_dock(&mut self, dock: ToolbarDock) {
        let _ = self.save_pencil_placement(Some(dock));
    }

    /// Save a global placement and discard obsolete per-layout pen overrides together.
    pub(crate) fn save_pencil_placement(&mut self, dock: Option<ToolbarDock>) -> Result<(), StoreError> {
        let edge = dock.map_or("floating", ToolbarDock::id);
        if let Some(raw) = self.settings.get(crate::folio::KEY) {
            let mut value: serde_json::Value = serde_json::from_str(&raw).map_err(|error| StoreError::invalid(error.to_string()))?;
            let object = value.as_object_mut().ok_or_else(|| StoreError::invalid("invalid Folio preferences"))?;
            if let Some(layouts) = object.get_mut("layouts") {
                let layouts = layouts.as_array_mut().ok_or_else(|| StoreError::invalid("invalid Folio layout profiles"))?;
                for layout in layouts {
                    layout.as_object_mut().ok_or_else(|| StoreError::invalid("invalid Folio layout profile"))?.remove("pens");
                }
            }
            let folio_json = value.to_string();
            self.settings.set_many(&[(StudioOptions::TOOLBAR_DOCK_KEY, edge), (crate::folio::KEY, &folio_json)])?;
        } else {
            self.settings.set(StudioOptions::TOOLBAR_DOCK_KEY, edge)?;
        }
        self.dock_chosen = dock.is_some();
        self.studio_options.toolbar_dock = dock.unwrap_or_default();
        Ok(())
    }

    /// Sets which tools the Tablet Studio tool bar shows and in what order, and remembers it.
    pub fn set_dock_roster(&mut self, roster: DockRoster) {
        self.studio_options.roster = roster;
        let _ = self.settings.set(StudioOptions::DOCK_TOOLS_KEY, &roster.write());
    }

    /// How Tablet Studio presents notebooks and pages when browsing the library.
    pub fn library_view(&self) -> LibraryView {
        self.studio_options.library_view
    }

    /// Sets how Tablet Studio presents notebooks and pages when browsing the library, and remembers it.
    pub fn set_library_view(&mut self, view: LibraryView) {
        self.studio_options.library_view = view;
        let _ = self.settings.set(StudioOptions::LIBRARY_VIEW_KEY, view.id());
    }

    /// Reports the interface layout for compatibility with existing clients.
    pub const fn layout_mode(&self) -> UiLayoutMode {
        UiLayoutMode::TabletStudio
    }
}

/// Runs `f`, turning a panic into an error.
pub(crate) fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, EngineError> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|payload| {
        let msg = payload
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown".into());
        EngineError::Panicked(msg)
    })
}

/// The node itself if it is a page, else the first page below it in tree order.
fn first_page(n: &Node) -> Option<PathBuf> {
    if n.info.kind == nocturne_store::NodeKind::Page {
        return Some(n.path.clone());
    }
    n.children.iter().find_map(first_page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_becomes_an_error() {
        let r: Result<(), EngineError> = guarded(|| panic!("boom"));
        assert!(matches!(r, Err(EngineError::Panicked(m)) if m == "boom"));
        let r: Result<(), EngineError> = guarded(|| panic!("{}", String::from("formatted")));
        assert!(matches!(r, Err(EngineError::Panicked(m)) if m == "formatted"));
        assert_eq!(guarded(|| 7).ok(), Some(7));
    }
}
