//! Cross-notebook transfers through the Studio library's page menu and destination picker.

use egui::{Event, accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use nocturne_engine::{LibraryView, Output, Params, Session};
use nocturne_store::{
    Settings,
    testing::TempDir,
    tree::{Node, read_node},
};
use nocturne_ui_egui::NocturneApp;
use std::path::{Path, PathBuf};

const TITLE: &str = "Field Survey";
const ACTIONS: &str = "Page actions for Field Survey";
const EMPTY: &str = "No pages in this section yet.";

fn start_session(temp: &TempDir) -> Session {
    let settings = Settings::at(temp.path().join("settings.toml"));
    settings.set("privacy_welcome_seen", "true").expect("welcome setting");
    let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
    session.set_library_view(LibraryView::StudioGrid);
    session
}

fn path_command(session: &mut Session, command: &str, values: &[(&str, &str)]) -> PathBuf {
    let params: Params = values.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
    let Output::Path(path) = session.run(command, &params).expect(command) else { panic!("expected a path from {command}") };
    path
}

fn notebook(session: &mut Session, name: &str) -> PathBuf {
    path_command(session, "notebook.create", &[("name", name), ("empty", "true")])
}

fn node(session: &mut Session, parent: &Path, kind: &str, title: &str) -> PathBuf {
    path_command(session, "node.create", &[("parent", &parent.to_string_lossy()), ("kind", kind), ("title", title)])
}

fn library(session: Session, width: f32) -> Harness<'static, NocturneApp> {
    let mut app = NocturneApp::new(session);
    app.close_to_library();
    let mut h = Harness::builder().with_size(vec2(width, 720.0)).with_accessibility_check(false).build_ui_state(|ui, state| state.show(ui), app);
    h.run_steps(4);
    h
}

fn click(h: &mut Harness<'_, NocturneApp>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(4);
}

fn open_card_and_return(h: &mut Harness<'_, NocturneApp>, expected: &Path) {
    click(h, TITLE);
    let session = h.state().session();
    let last = session.settings.get("last_page").expect("opened page");
    assert_eq!(session.root().join(last), expected);
    h.state_mut().close_to_library();
    h.run_steps(4);
}

fn choose_scope(h: &mut Harness<'_, NocturneApp>, label: &str, compact: bool) {
    if compact {
        click(h, "Notebooks");
    }
    click(h, label);
}

fn transfer(h: &mut Harness<'_, NocturneApp>, destination: &str, action: &str) {
    click(h, ACTIONS);
    click(h, "Move page");
    click(h, destination);
    click(h, action);
}

fn paths_with_id<'a>(tree: &'a [Node], id: &str) -> Vec<&'a Path> {
    tree.iter()
        .flat_map(|node| {
            let current = (node.info.id == id).then_some(node.path.as_path());
            current.into_iter().chain(paths_with_id(&node.children, id))
        })
        .collect()
}

fn assert_empty_scope(h: &mut Harness<'_, NocturneApp>, scope: &str, compact: bool) {
    choose_scope(h, scope, compact);
    assert_eq!(h.query_all_by_label(ACTIONS).count(), 0, "{scope} has no page card");
    assert_eq!(h.query_all_by_label(EMPTY).count(), 1, "{scope} shows its empty state");
}

fn move_between_notebooks(width: f32, compact: bool) {
    let temp = TempDir::new("library-cross-notebook-move");
    let mut session = start_session(&temp);
    let source = notebook(&mut session, "Field Notes");
    let ideas = node(&mut session, &source, "section", "Ideas");
    let destination = notebook(&mut session, "Research Notes");
    let archive = node(&mut session, &destination, "section", "Archive");
    let page = node(&mut session, &ideas, "page", TITLE);
    let page_id = read_node(&page).expect("source page").id;
    assert!(!page_id.is_empty());
    let moved = archive.join(page.file_name().expect("page directory name"));

    let mut h = library(session, width);
    choose_scope(&mut h, "Ideas (1)", compact);
    open_card_and_return(&mut h, &page);
    assert!(h.state().cached_library_thumb_counts(&page).is_some());
    click(&mut h, ACTIONS);
    click(&mut h, "Add to favourites");
    transfer(&mut h, "Archive", "Move");
    let notice = h.get_by_label("Moved to Research Notes / Archive").rect();
    let undo = h.get_by_label("Undo page operation").rect();
    assert!(notice.top() > h.ctx.content_rect().center().y, "move confirmation stays clear of search: {notice:?}");
    assert!(h.ctx.content_rect().contains_rect(undo), "undo is reachable: {undo:?}");

    assert!(!page.exists(), "Move removed the source folder");
    assert_eq!(read_node(&moved).expect("destination page").id, page_id);
    assert_eq!(paths_with_id(h.state().session().tree(), &page_id), vec![moved.as_path()]);
    assert_eq!(h.state().cached_library_thumb_counts(&page), None);

    choose_scope(&mut h, "Research Notes (1)", compact);
    assert_eq!(h.query_all_by_label(ACTIONS).count(), 1);
    assert_empty_scope(&mut h, "Field Notes (0)", compact);
    assert_empty_scope(&mut h, "Ideas (0)", compact);
    choose_scope(&mut h, "Recents (1)", compact);
    assert_eq!(h.query_all_by_label(ACTIONS).count(), 1);
    open_card_and_return(&mut h, &moved);
    choose_scope(&mut h, "Favourites (1)", compact);
    assert_eq!(h.query_all_by_label(ACTIONS).count(), 1);
    open_card_and_return(&mut h, &moved);
    drop(h);

    let mut h = library(start_session(&temp), width);
    assert_eq!(paths_with_id(h.state().session().tree(), &page_id), vec![moved.as_path()]);
    assert_empty_scope(&mut h, "Field Notes (0)", compact);
    assert_empty_scope(&mut h, "Ideas (0)", compact);
    for scope in ["Archive (1)", "Recents (1)", "Favourites (1)"] {
        choose_scope(&mut h, scope, compact);
        assert_eq!(h.query_all_by_label(ACTIONS).count(), 1, "{scope} shows the moved page once");
    }
}

#[test]
fn moving_between_notebooks_updates_the_wide_library_and_survives_reload() {
    move_between_notebooks(1200.0, false);
}

#[test]
fn moving_between_notebooks_updates_the_compact_library_and_survives_reload() {
    move_between_notebooks(390.0, true);
}

#[test]
fn selecting_the_old_notebook_after_moving_a_search_result_shows_its_empty_grid() {
    let temp = TempDir::new("library-move-search-result");
    let mut session = start_session(&temp);
    let source = notebook(&mut session, "Field Notes");
    let ideas = node(&mut session, &source, "section", "Ideas");
    let destination = notebook(&mut session, "Research Notes");
    let archive = node(&mut session, &destination, "section", "Archive");
    let page = node(&mut session, &ideas, "page", TITLE);
    let moved = archive.join(page.file_name().expect("page directory name"));
    let mut h = library(session, 1200.0);
    h.get_by_role(Role::TextInput).click();
    h.run_steps(4);
    h.input_mut().events.push(Event::Text(TITLE.into()));
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Search results").count(), 1);
    transfer(&mut h, "Archive", "Move");
    assert!(!page.exists());
    assert!(moved.is_dir());
    assert_eq!(h.query_all_by_label(ACTIONS).count(), 1);

    assert_empty_scope(&mut h, "Field Notes (0)", false);
    assert_eq!(h.query_all_by_label("Search results").count(), 0);
    click(&mut h, "Research Notes (1)");
    assert_eq!(h.query_all_by_label(ACTIONS).count(), 1);
}

#[test]
fn copying_to_a_new_section_keeps_the_original_and_creates_a_distinct_page() {
    let temp = TempDir::new("library-cross-notebook-copy");
    let mut session = start_session(&temp);
    let source = notebook(&mut session, "Field Notes");
    let ideas = node(&mut session, &source, "section", "Ideas");
    let destination = notebook(&mut session, "Research Notes");
    let page = node(&mut session, &ideas, "page", TITLE);
    let page_id = read_node(&page).expect("source page").id;

    let mut h = library(session, 1200.0);
    click(&mut h, "Ideas (1)");
    click(&mut h, ACTIONS);
    click(&mut h, "Add to favourites");
    transfer(&mut h, "Create New Section 1", "Copy");

    assert_eq!(read_node(&page).expect("original page remains").id, page_id);
    let copy = destination.join("new-section-1").join(page.file_name().expect("page directory name"));
    let copy_id = read_node(&copy).expect("copy exists").id;
    assert!(!copy_id.is_empty());
    assert_ne!(copy_id, page_id);
    assert_eq!(paths_with_id(h.state().session().tree(), &page_id), vec![page.as_path()]);
    assert_eq!(paths_with_id(h.state().session().tree(), &copy_id), vec![copy.as_path()]);
    click(&mut h, "Favourites (1)");
    assert_eq!(h.query_all_by_label(ACTIONS).count(), 1);
    open_card_and_return(&mut h, &page);
}
