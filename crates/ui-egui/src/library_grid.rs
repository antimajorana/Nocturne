//! Studio library state, recent pages, and native import entry points.

#[cfg(any(target_os = "android", target_os = "ios"))]
use crate::filepicker as rfd;
pub use crate::library_thumbs::{CachedThumb, ImportKind, LibraryAction, ThumbLine, ThumbStroke};
use crate::library_thumbs::{ThumbCache, auto_expand_new_containers, dedup_paths, enclosing_container_path, first_node_of_kind, rewrite_prefix};
use crate::ribbon::Act;
use nocturne_model::NodeKind;
use nocturne_store::Settings;
use nocturne_store::tree::Node;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[path = "library_grid/cover.rs"]
mod cover;
#[path = "library_grid/page_menu.rs"]
mod page_menu;
#[path = "library_grid/transition.rs"]
mod transition;
pub(crate) use transition::paint as paint_transition;
#[path = "library_grid/view.rs"]
mod view;
pub(crate) use view::breadcrumb;

pub const LIBRARY_SEARCH_FIELD: &str = "library-grid-search-field";
pub const RECENT_PAGES_KEY: &str = "recent_pages";
const FAVOURITES_ROW: &str = "__favourites__";
pub const NARROW_BREAKPOINT: f32 = 600.0;
const MAX_RECENT_PAGES: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LibraryScope {
    Recents,
    Favourites,
    Node(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewPageMode {
    Handwrite,
    Type,
}

#[derive(Default)]
pub struct LibraryOut {
    pub open_page: Option<PathBuf>,
    pub move_page: Option<PathBuf>,
    pub duplicate_page: Option<PathBuf>,
    pub move_pages_to: Option<(Vec<PathBuf>, PathBuf)>,
    pub batch_move: Vec<PathBuf>,
    pub batch_duplicate: Vec<PathBuf>,
    pub batch_delete: Vec<PathBuf>,
    pub reopen_closed: bool,
    pub new_page: Option<(Option<PathBuf>, NewPageMode)>,
    pub import: Option<(Option<PathBuf>, ImportKind)>,
    pub new_notebook: bool,
    pub new_section_in: Option<(PathBuf, NodeKind)>,
    pub actions: Vec<LibraryAction>,
    pub notice: Option<String>,
    pub sync_now: bool,
    pub ribbon_acts: Vec<Act>,
}

#[derive(Default)]
pub struct LibraryGrid {
    pub can_reopen: bool,
    selecting_pages: bool,
    // A synced page may replace a selected one at the same path.
    selected_pages: HashMap<PathBuf, String>,
    scope: Option<LibraryScope>,
    expanded: HashSet<PathBuf>,
    seen_containers: HashSet<PathBuf>,
    recent_pages: Vec<PathBuf>,
    search_query: String,
    last_searched: String,
    search_cards: std::sync::Arc<[(PathBuf, String)]>,
    thumbs: ThumbCache,
    cover_editor: Option<cover::CoverEditor>,
    covers: std::collections::HashMap<PathBuf, cover::CoverEditor>,
    sidebar_collapsed: bool,
    drawer_open: bool,
    drawer_focus_pending: bool,
    page_menu: Option<page_menu::PageMenu>,
    restore_page_menu_focus: Option<egui::Id>,
}

impl LibraryGrid {
    #[must_use]
    pub fn load(settings: &Settings) -> Self {
        let mut recent_pages: Vec<PathBuf> = settings
            .get(RECENT_PAGES_KEY)
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|s| (!s.trim().is_empty()).then(|| PathBuf::from(s.trim())))
            .collect();
        dedup_paths(&mut recent_pages);
        recent_pages.truncate(MAX_RECENT_PAGES);
        if recent_pages.is_empty()
            && let Some(last) = settings.get("last_page").map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        {
            recent_pages.push(PathBuf::from(last));
        }
        Self { recent_pages, ..Self::default() }
    }
    pub fn record_recent_page(&mut self, page_dir: &Path, settings: &Settings) {
        self.recent_pages.retain(|p| p != page_dir);
        self.recent_pages.insert(0, page_dir.to_path_buf());
        self.recent_pages.truncate(MAX_RECENT_PAGES);
        self.persist_recents(settings);
    }
    pub fn invalidate_page(&mut self, page_dir: &Path) {
        self.thumbs.invalidate_page(page_dir);
        self.last_searched.clear();
        self.search_cards = Default::default();
    }
    pub fn invalidate_all(&mut self) {
        self.thumbs.invalidate_all();
        self.last_searched.clear();
        self.search_cards = Default::default();
    }
    pub fn relocate(&mut self, from: &Path, to: &Path, settings: &Settings) {
        cover::relocate(settings, from, to);
        self.covers.clear();
        let mut changed = false;
        for entry in &mut self.recent_pages {
            if let Some(updated) = rewrite_prefix(entry, from, to) {
                *entry = updated;
                changed = true;
            }
        }
        if changed {
            dedup_paths(&mut self.recent_pages);
            self.persist_recents(settings);
        }
        if let Some(LibraryScope::Node(cur)) = &self.scope
            && let Some(updated) = rewrite_prefix(cur, from, to)
        {
            self.scope = Some(LibraryScope::Node(updated));
        }
        self.expanded = self.expanded.iter().map(|p| rewrite_prefix(p, from, to).unwrap_or_else(|| p.clone())).collect();
        self.seen_containers = self.seen_containers.iter().map(|p| rewrite_prefix(p, from, to).unwrap_or_else(|| p.clone())).collect();
        self.thumbs.drop_prefix(from);
        self.last_searched.clear();
        self.search_cards = Default::default();
    }
    pub fn select_for_page(&mut self, page_dir: &Path) {
        if !matches!(self.scope, Some(LibraryScope::Recents | LibraryScope::Favourites))
            && let Some(parent) = page_dir.parent()
        {
            self.scope = Some(LibraryScope::Node(parent.to_path_buf()));
        }
    }
    fn selection_paths(selected: &HashMap<PathBuf, String>) -> Vec<PathBuf> {
        let mut paths: Vec<_> = selected.keys().cloned().collect();
        paths.sort();
        paths
    }
    #[must_use]
    pub fn search_query(&self) -> &str {
        &self.search_query
    }
    pub fn clear_search(&mut self) {
        self.search_query.clear();
        self.last_searched.clear();
        self.search_cards = Default::default();
    }
    #[must_use]
    pub fn scope(&self) -> Option<&LibraryScope> {
        self.scope.as_ref()
    }
    #[must_use]
    pub fn drawer_open(&self) -> bool {
        self.drawer_open
    }
    pub fn set_drawer_open(&mut self, open: bool) {
        self.drawer_open = open;
    }
    #[must_use]
    pub fn cached_counts(&self, page_dir: &Path) -> Option<(usize, usize)> {
        self.thumbs.cached_counts(page_dir)
    }
    pub(crate) fn recent_paths(&self) -> &[PathBuf] {
        &self.recent_pages
    }
    fn persist_recents(&self, settings: &Settings) {
        let list: Vec<String> = self.recent_pages.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        if let Ok(serialized) = serde_json::to_string(&list) {
            let _ = settings.set(RECENT_PAGES_KEY, &serialized);
        }
    }

    fn sync_tree_state(&mut self, session: &nocturne_engine::Session, out: &mut LibraryOut) {
        let tree = session.tree();
        if !self.selected_pages.is_empty() {
            let ids = session.open_page_ids();
            if self.selected_pages.iter().any(|(path, id)| ids.get(path.as_path()).copied() != Some(id.as_str())) {
                self.selected_pages.clear();
                self.last_searched.clear();
                out.notice = Some(crate::tl_id!("ui.library.selection_changed").into());
            }
        }
        auto_expand_new_containers(tree, &mut self.seen_containers, &mut self.expanded);
        let next = match &self.scope {
            Some(LibraryScope::Recents) => Some(LibraryScope::Recents),
            Some(LibraryScope::Favourites) => Some(LibraryScope::Favourites),
            Some(LibraryScope::Node(path)) => enclosing_container_path(tree, path).map(LibraryScope::Node),
            None => None,
        };
        self.scope = Some(next.unwrap_or_else(|| default_scope(tree)));
    }

    fn scope_node_path(&self) -> Option<&Path> {
        match &self.scope {
            Some(LibraryScope::Node(path)) => Some(path.as_path()),
            _ => None,
        }
    }
}

/// Opens the native file picker for a library import without creating any page first.
#[must_use]
pub fn pick_import_file(kind: ImportKind) -> Option<PathBuf> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = kind;
        None
    }
    #[cfg(not(target_arch = "wasm32"))]
    match kind {
        ImportKind::Document => rfd::FileDialog::new().set_title(crate::tl_id!("ui.choose_a_pdf_or_office_document_to_print_out")).add_filter(
            crate::tl_id!("ui.pdf_and_office_documents"),
            &["pdf", "doc", "docx", "ppt", "pptx", "xls", "xlsx", "odt", "odp", "ods", "rtf"],
        ),
        ImportKind::Picture => rfd::FileDialog::new()
            .set_title(crate::tl_id!("ui.choose_a_picture"))
            .add_filter(crate::tl_id!("ui.pictures"), &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "jxl"]),
    }
    .pick_file()
}
fn default_scope(tree: &[Node]) -> LibraryScope {
    first_node_of_kind(tree, NodeKind::Section)
        .or_else(|| first_node_of_kind(tree, NodeKind::Notebook))
        .map_or(LibraryScope::Recents, LibraryScope::Node)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Theme, contrast};
    use egui::{Rect, pos2, vec2};
    use nocturne_engine::Session;
    use nocturne_store::testing::TempDir;

    #[test]
    fn relocate_rewrites_recents_and_scope_across_reload() {
        let tmp = TempDir::new("library-grid-recents");
        let settings = Settings::at(tmp.path().join("settings.toml"));
        let mut grid = LibraryGrid::load(&settings);
        grid.record_recent_page(Path::new("/nb/atlas/lectures/p1"), &settings);
        grid.select_for_page(Path::new("/nb/atlas/lectures/p1"));
        assert_eq!(grid.scope(), Some(&LibraryScope::Node(PathBuf::from("/nb/atlas/lectures"))));
        grid.relocate(Path::new("/nb/atlas/lectures"), Path::new("/nb/atlas/archive"), &settings);
        assert_eq!(grid.scope(), Some(&LibraryScope::Node(PathBuf::from("/nb/atlas/archive"))));
        assert_eq!(LibraryGrid::load(&settings).recent_pages, vec![PathBuf::from("/nb/atlas/archive/p1")]);
    }

    #[test]
    fn library_selection_invalidates_the_entire_group_after_page_replacement() {
        let temp = TempDir::new("library-selection-stale");
        let mut session = Session::new(&temp.path().join("notebooks"), Settings::at(temp.path().join("settings.toml"))).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
        let mut grid = LibraryGrid::default();
        for path in [&sample.md_page, &sample.deep_page] {
            let info = nocturne_store::tree::read_node(path).expect("page");
            grid.selected_pages.insert(path.clone(), info.id);
        }
        let mut out = LibraryOut::default();
        grid.sync_tree_state(&session, &mut out);
        assert_eq!(grid.selected_pages.len(), 2);
        std::fs::rename(&sample.md_page, temp.path().join("moved")).expect("moved");
        std::fs::rename(&sample.html_page, &sample.md_page).expect("replacement");
        session.refresh();
        grid.sync_tree_state(&session, &mut out);
        assert!(grid.selected_pages.is_empty());
        assert!(out.notice.is_some());
    }

    #[test]
    fn active_pill_and_secondary_text_tokens_pass_contrast_in_all_fourteen_themes() {
        for theme in Theme::all() {
            let t = theme.tokens();
            assert!(contrast(t.btn_primary_text, t.btn_primary_bg) >= 4.5, "{} active pill contrast < 4.5", theme.id());
            assert!(contrast(t.muted, t.sidebar) >= 4.5, "{} sidebar secondary text contrast < 4.5", theme.id());
            assert!(contrast(t.strong, t.editor) >= 4.5, "{} heading contrast < 4.5", theme.id());
        }
    }

    #[test]
    fn ios_import_and_narrow_drawer_behave_safely() {
        let ctx = egui::Context::default();
        ctx.set_os(egui::os::OperatingSystem::IOS);
        let mut out = LibraryOut::default();
        view::trigger_import(&ctx, &Some(PathBuf::from("/nb/sec")), ImportKind::Document, &mut out);
        assert!(out.import.is_none() && out.new_page.is_none() && out.actions.is_empty() && out.notice.is_some());

        let tmp = TempDir::new("library-grid-narrow");
        let mut session = Session::new(&tmp.path().join("nb"), Settings::at(tmp.path().join("cfg/settings.toml"))).expect("session");
        let (mut grid, t) = (LibraryGrid::default(), Theme::DEFAULT.tokens());
        grid.set_drawer_open(true);
        for (w, want_open) in [(460.0, true), (800.0, false)] {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, 700.0))), ..Default::default() };
            let mut r = ctx.run_ui(input, |ui| {
                grid.show(ui, &mut session, &t, false, false);
            });
            r.textures_delta.clear();
            assert_eq!(grid.drawer_open(), want_open, "width={w}");
        }
    }
}
