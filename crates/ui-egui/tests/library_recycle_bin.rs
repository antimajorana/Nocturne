//! Restore deleted pages through the Studio library at desktop and compact widths.

use egui::{Event, Modifiers, PointerButton, Pos2, accesskit::Role, os::OperatingSystem, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use nocturne_engine::{LibraryView, Output, Params, Session};
use nocturne_store::{Settings, testing::TempDir, tree::read_node};
use nocturne_ui_egui::NocturneApp;
use std::path::{Path, PathBuf};

fn run(session: &mut Session, command: &str, values: &[(&str, &str)]) -> Output {
    let params: Params = values.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
    session.run(command, &params).expect(command)
}

fn create(session: &mut Session, command: &str, values: &[(&str, &str)]) -> PathBuf {
    let Output::Path(path) = run(session, command, values) else { panic!("expected a path from {command}") };
    path
}

fn deleted_page(session: &mut Session, notebook: &str, section: &str, title: &str) -> (PathBuf, String) {
    let notebook = create(session, "notebook.create", &[("name", notebook), ("empty", "true")]);
    let section = create(session, "node.create", &[("parent", &notebook.to_string_lossy()), ("kind", "section"), ("title", section)]);
    let page = create(session, "node.create", &[("parent", &section.to_string_lossy()), ("kind", "page"), ("title", title)]);
    let id = read_node(&page).expect("original page").id;
    run(session, "node.delete", &[("path", &page.to_string_lossy())]);
    assert!(!page.exists(), "page moved to its notebook's recycle bin");
    (page, id)
}

fn session(temp: &TempDir) -> Session {
    let settings = Settings::at(temp.path().join("settings.toml"));
    settings.set("privacy_welcome_seen", "true").expect("welcome setting");
    let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
    session.set_library_view(LibraryView::StudioGrid);
    session
}

fn library(session: Session, width: f32) -> Harness<'static, NocturneApp> {
    let mut app = NocturneApp::new(session);
    app.close_to_library();
    let mut h = Harness::builder().with_size(vec2(width, 720.0)).with_accessibility_check(false).build_ui_state(|ui, state| state.show(ui), app);
    h.run_steps(4);
    h
}

fn click_button(h: &mut Harness<'_, NocturneApp>, label: &str) {
    h.get_by_role_and_label(Role::Button, label).click();
    h.run_steps(4);
}

fn pointer_click(h: &mut Harness<'_, NocturneApp>, pos: Pos2) {
    h.input_mut().events.push(Event::PointerMoved(pos));
    h.step();
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(4);
}

fn assert_restored(h: &Harness<'_, NocturneApp>, path: &Path, id: &str) {
    assert_eq!(read_node(path).expect("page restored at its original path").id, id);
    let status = h.state().status();
    assert_eq!(status, "Restored to the original location");
}

#[test]
fn more_lists_deleted_entries_from_multiple_notebooks_while_viewing_recents() {
    let temp = TempDir::new("library-recycle-more");
    let mut session = session(&temp);
    let (page, id) = deleted_page(&mut session, "Field Notebook", "Observations", "Field Draft");
    let (other, _) = deleted_page(&mut session, "Research Notebook", "Archive", "Research Draft");
    let mut h = library(session, 1200.0);

    click_button(&mut h, "Recents (0)");
    click_button(&mut h, "More...");
    h.query_all_by_label("Trash").find(|node| node.rect().min.x > 300.0).expect("Deleted pages menu item").click();
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Field Notebook").count(), 1);
    assert_eq!(h.query_all_by_label("Research Notebook").count(), 1);
    click_button(&mut h, "Close");
    click_button(&mut h, "Observations (0)");
    click_button(&mut h, "Trash");

    let draft = h.get_by_label("Field Draft").rect();
    let restore = h
        .query_all_by_label("Restore")
        .filter(|node| node.rect().min.y > draft.max.y)
        .min_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y))
        .expect("restore action directly below Field Draft");
    assert!(restore.rect().height() >= 44.0);
    restore.click();
    h.run_steps(4);

    assert_restored(&h, &page, &id);
    assert!(!other.exists());
    assert_eq!(h.query_all_by_label("Restore").count(), 1);
    assert_eq!(h.query_all_by_label("Research Draft").count(), 1);
    click_button(&mut h, "Close");
    assert_eq!(h.query_all_by_label("Page actions for Field Draft").count(), 1);
}

#[test]
fn compact_drawer_can_restore_from_favourites_after_cancelling_permanent_delete() {
    let temp = TempDir::new("library-recycle-drawer");
    let mut session = session(&temp);
    let (page, id) = deleted_page(&mut session, "Field Notebook", "Observations", "Field Draft");
    let mut h = library(session, 390.0);

    click_button(&mut h, "Notebooks");
    let favourites = h.get_by_label("Favourites (0)").rect().center();
    pointer_click(&mut h, favourites);
    click_button(&mut h, "Notebooks");
    let deleted = h.get_by_label("Trash").rect();
    assert!(deleted.height() >= 44.0);
    pointer_click(&mut h, deleted.center());

    click_button(&mut h, "Delete permanently");
    assert!(!page.exists());
    assert_eq!(h.query_all_by_label("This cannot be undone.").count(), 1);
    click_button(&mut h, "Cancel");
    assert_eq!(h.query_all_by_label("Field Draft").count(), 1);
    click_button(&mut h, "Restore");
    assert_restored(&h, &page, &id);
    assert_eq!(h.query_all_by_label("No deleted pages.").count(), 1);
    click_button(&mut h, "Close");
    assert_eq!(h.query_all_by_label("Favourites").count(), 1);

    click_button(&mut h, "Notebooks");
    let section = h.get_by_label("Observations (1)").rect().center();
    pointer_click(&mut h, section);
    assert_eq!(h.query_all_by_label("Page actions for Field Draft").count(), 1);
}

#[test]
fn canvas_more_can_restore_a_page_in_another_open_notebook() {
    let temp = TempDir::new("canvas-recycle-more");
    let mut session = session(&temp);
    let (page, id) = deleted_page(&mut session, "Field Notebook", "Observations", "Field Draft");
    create(&mut session, "notebook.create", &[("name", "Research Notebook")]);
    let current = session.page_to_show("research-notebook").expect("first page of the second notebook");
    let mut app = NocturneApp::new(session);
    app.open_path(&current.to_string_lossy());
    let mut h = Harness::builder().with_size(vec2(1180.0, 820.0)).with_accessibility_check(false).build_ui_state(|ui, state| state.show(ui), app);
    h.ctx.set_os(OperatingSystem::IOS);
    h.run_steps(4);

    let more = h.get_by_label("More...").rect().center();
    pointer_click(&mut h, more);
    let deleted = h.get_by_label("Deleted pages").rect().center();
    pointer_click(&mut h, deleted);
    assert_eq!(h.query_all_by_label("Field Draft").count(), 1);
    click_button(&mut h, "Restore");
    assert_restored(&h, &page, &id);
}

#[test]
fn notebook_trash_survives_restart_and_restores_the_only_notebook_with_its_deleted_pages() {
    let temp = TempDir::new("library-trash-empty");
    let mut first = session(&temp);
    let (page, id) = deleted_page(&mut first, "Travel", "Plans", "Route");
    run(&mut first, "notebook.trash", &[("path", "travel")]);
    drop(first);
    let mut h = library(session(&temp), 390.0);
    click_button(&mut h, "Notebooks");
    let trash = h.get_by_label("Trash").rect().center();
    pointer_click(&mut h, trash);
    let _ = h.get_by_label("Deleted notebooks");
    let _ = h.get_by_label("Travel");
    click_button(&mut h, "Delete permanently");
    assert!(h.query_all_by_label_contains("its backups and its deleted pages").next().is_some());
    click_button(&mut h, "Cancel");
    click_button(&mut h, "Restore");
    let _ = h.get_by_label("Route");
    assert!(!page.exists(), "recycled pages are still in the restored notebook's bin");
    click_button(&mut h, "Restore");
    assert_restored(&h, &page, &id);
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
fn drive_purge_warning_explains_local_deletion_and_cancel_keeps_restore_available() {
    let temp = TempDir::new("drive-purge-confirmation");
    let mut session = session(&temp);
    let path = temp.path().join("Nocturne.zip");
    nocturne_engine::sync::DriveFile::create(&path, session.root()).expect("drive document");
    run(&mut session, "sync.configure", &[("provider", "google_drive"), ("sync_file", path.to_str().expect("file name"))]);
    let (page, id) = deleted_page(&mut session, "Field Notebook", "Observations", "Field Draft");
    let mut h = library(session, 390.0);
    click_button(&mut h, "Notebooks");
    let deleted = h.get_by_label("Trash").rect().center();
    pointer_click(&mut h, deleted);
    click_button(&mut h, "Delete permanently");
    assert_eq!(h.query_all_by_label_contains("Google Drive keeps its copy").count(), 1);
    click_button(&mut h, "Cancel");
    click_button(&mut h, "Restore");
    assert_restored(&h, &page, &id);
}
