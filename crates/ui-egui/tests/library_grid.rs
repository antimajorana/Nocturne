//! Pointer and persistence checks for the Studio library using the real app and notebook store.

use egui::{Event, Key, Modifiers, PointerButton, Pos2, TouchDeviceId, TouchId, TouchPhase, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use nocturne_engine::{LibraryView, Output, Params, Session};
use nocturne_store::{Settings, testing::TempDir};
use nocturne_ui_egui::NocturneApp;
use std::path::{Path, PathBuf};

fn path_command(session: &mut Session, command: &str, values: &[(&str, &str)]) -> PathBuf {
    let params: Params = values.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
    let Output::Path(path) = session.run(command, &params).expect(command) else { panic!("expected a path from {command}") };
    path
}

fn start_session(temp: &TempDir) -> Session {
    let settings = Settings::at(temp.path().join("settings.toml"));
    settings.set("privacy_welcome_seen", "true").expect("welcome setting");
    let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
    session.set_library_view(LibraryView::StudioGrid);
    session
}

fn populate(session: &mut Session) -> (PathBuf, PathBuf) {
    let notebook = path_command(session, "notebook.create", &[("name", "Field Notes"), ("empty", "true")]);
    let source = section(session, &notebook, "Ideas");
    let destination = section(session, &notebook, "Archive");
    let page = path_command(session, "node.create", &[("parent", &source.to_string_lossy()), ("kind", "page"), ("title", "Field Survey")]);
    (page, destination)
}

fn section(session: &mut Session, notebook: &Path, title: &str) -> PathBuf {
    path_command(session, "node.create", &[("parent", &notebook.to_string_lossy()), ("kind", "section"), ("title", title)])
}

fn library(mut app: NocturneApp, width: f32) -> Harness<'static, NocturneApp> {
    app.close_to_library();
    let mut h = Harness::builder().with_size(vec2(width, 720.0)).with_accessibility_check(false).build_ui_state(|ui, state| state.show(ui), app);
    h.run_steps(4);
    h
}

fn open_actions(h: &mut Harness<'_, NocturneApp>, title: &str) {
    let label = format!("Page actions for {title}");
    let dots = h.get_by_label(&label);
    assert!(dots.rect().width() >= 43.0 && dots.rect().height() >= 43.0);
    dots.click();
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Move page").count(), 1);
}

fn pointer_click(h: &mut Harness<'_, NocturneApp>, pos: Pos2, button: PointerButton) {
    h.input_mut().events.push(Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(4);
}

#[test]
fn a_stationary_touch_opens_the_page_menu_and_lifting_keeps_it_open() {
    let temp = TempDir::new("library-page-long-press");
    let mut session = start_session(&temp);
    populate(&mut session);
    let mut h = library(NocturneApp::new(session), 390.0);
    let body = h.get_by_label("Field Survey").rect();
    let pos = Pos2::new(body.center().x, body.min.y + 55.0);
    let touch = |phase| Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase, pos, force: None };
    let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };

    h.input_mut().time = Some(2.0);
    h.input_mut().events.extend([Event::PointerMoved(pos), touch(TouchPhase::Start), button(true)]);
    h.step();
    h.input_mut().time = Some(2.9);
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Move page").count(), 1);
    h.input_mut().events.extend([touch(TouchPhase::End), button(false), Event::PointerGone]);
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Move page").count(), 1);

    h.input_mut().events.push(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Move page").count(), 0);
}

#[test]
fn each_page_has_a_move_menu_and_the_backdrop_blocks_a_page_open() {
    for width in [390.0, 1200.0] {
        let temp = TempDir::new("library-page-move");
        let mut session = start_session(&temp);
        let (page, destination) = populate(&mut session);
        let mut h = library(NocturneApp::new(session), width);

        let body = h.get_by_label("Field Survey").rect();
        let pos = Pos2::new(body.center().x, body.min.y + 55.0);
        pointer_click(&mut h, pos, PointerButton::Secondary);
        assert_eq!(h.query_all_by_label("Move page").count(), 1, "right-click opens the page menu");
        pointer_click(&mut h, pos, PointerButton::Primary);
        assert_eq!(h.query_all_by_label("Move page").count(), 0, "a click away dismisses the menu");
        assert_eq!(h.query_all_by_label("Page actions for Field Survey").count(), 1, "the backdrop shields the page underneath");

        open_actions(&mut h, "Field Survey");
        h.get_by_label("Move page").click();
        h.run_steps(4);
        h.query_all_by_label("Archive").last().expect("Archive destination").click();
        h.run_steps(4);
        h.get_by_label("Move").click();
        h.run_steps(4);
        assert!(!page.exists(), "the source page moved at {width} points");
        assert!(destination.join(page.file_name().expect("page name")).exists(), "the chosen section contains the page at {width} points");
    }
}

#[test]
fn favourite_survives_reload_move_and_rename() {
    let temp = TempDir::new("library-favourite");
    let mut session = start_session(&temp);
    let (page, destination) = populate(&mut session);
    let mut h = library(NocturneApp::new(session), 1200.0);
    open_actions(&mut h, "Field Survey");
    h.get_by_label("Add to favourites").click();
    h.run_steps(4);
    drop(h);

    let mut session = start_session(&temp);
    let moved = path_command(&mut session, "node.move", &[("path", &page.to_string_lossy()), ("to", &destination.to_string_lossy())]);
    session
        .run("node.title", &Params::from([("path".into(), moved.to_string_lossy().into_owned()), ("title".into(), "Survey Archive".into())]))
        .expect("rename");
    let mut h = library(NocturneApp::new(session), 1200.0);
    h.get_by_label("Favourites (1)").click();
    h.run_steps(4);
    open_actions(&mut h, "Survey Archive");
    h.get_by_label("Remove from favourites").click();
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Favourites (0)").count(), 1);
    assert_eq!(h.query_all_by_label("No favourite pages yet.").count(), 1);
}
