//! Pointer and persistence checks for the Studio library using the real app and notebook store.

use egui::{
    Color32, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, Shape, TouchDeviceId, TouchId, TouchPhase,
    accesskit::Role, pos2, vec2,
};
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

fn survey_library(temp: &TempDir) -> Session {
    let mut session = start_session(temp);
    let notebook = path_command(&mut session, "notebook.create", &[("name", "Field Notes"), ("empty", "true")]);
    let section = section(&mut session, &notebook, "Ideas");
    for index in 0..50 {
        let title = format!("Survey {index:02}");
        nocturne_store::ops::create_node(&section, &title, nocturne_store::NodeKind::Page, None, &session.settings).expect("page");
    }
    start_session(temp)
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

fn press_touch(h: &mut Harness<'_, NocturneApp>, pos: Pos2) {
    let touch = Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase: TouchPhase::Start, pos, force: None };
    let button = Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE };
    h.input_mut().events.extend([Event::PointerMoved(pos), touch, button]);
    h.step();
}

fn release_touch(h: &mut Harness<'_, NocturneApp>, pos: Pos2) {
    let touch = Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase: TouchPhase::End, pos, force: None };
    let button = Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE };
    h.input_mut().events.extend([touch, button, Event::PointerGone]);
    h.run_steps(4);
}

fn hold_touch(h: &mut Harness<'_, NocturneApp>, pos: Pos2) {
    h.input_mut().time = Some(2.0);
    press_touch(h, pos);
    h.input_mut().time = Some(2.9);
    h.run_steps(4);
}

fn page_title_at(h: &Harness<'_, NocturneApp>) -> Pos2 {
    let card = h.get_by_label("Field Survey").rect();
    let actions = h.get_by_label("Page actions for Field Survey").rect();
    let point = pos2(card.left() + 16.0, actions.top() + 16.0);
    assert!(card.contains(point) && !actions.contains(point));
    point
}

#[test]
fn a_single_touch_on_the_page_card_title_opens_the_page() {
    for width in [390.0, 1180.0] {
        let temp = TempDir::new("library-tap-title");
        let mut session = start_session(&temp);
        populate(&mut session);
        let mut h = library(NocturneApp::new(session), width);
        let pos = page_title_at(&h);
        press_touch(&mut h, pos);
        release_touch(&mut h, pos);
        assert_eq!(h.state().title(), Some("Field Survey"), "tap the caption at {width} points");
    }
}

#[test]
fn the_title_selects_the_page_and_its_ellipsis_still_opens_rename() {
    let temp = TempDir::new("library-title-select-and-rename");
    let mut session = start_session(&temp);
    let (page, _) = populate(&mut session);
    let mut h = library(NocturneApp::new(session), 390.0);
    h.get_by_label("Select pages").click();
    h.run_steps(4);

    let pos = page_title_at(&h);
    press_touch(&mut h, pos);
    release_touch(&mut h, pos);
    assert_eq!(h.state().title(), None);
    assert!(h.query_by_label("Move to section").is_some());

    let actions = h.get_by_label("Page actions for Field Survey").rect().center();
    press_touch(&mut h, actions);
    release_touch(&mut h, actions);
    assert_eq!(h.state().title(), None);
    assert!(h.query_by_label("Move to section").is_some());
    h.get_by_label("Rename").click();
    h.run_steps(4);
    let name = h.query_all_by_role(Role::TextInput).last().expect("rename field");
    assert_eq!(name.value().as_deref(), Some("Field Survey"));
    name.set_text_value_accesskit("Renamed survey");
    h.run_steps(4);
    h.query_all_by_label("Rename").last().expect("confirm rename").click();
    h.run_steps(4);
    assert_eq!(nocturne_store::tree::read_node(&page).expect("renamed page").title, "Renamed survey");
    assert_eq!(h.state().title(), None);
}

#[test]
fn accessible_page_card_activation_opens_the_page() {
    let temp = TempDir::new("library-accessible-open");
    let mut session = start_session(&temp);
    populate(&mut session);
    let mut h = library(NocturneApp::new(session), 390.0);
    h.get_by_label("Field Survey").click_accesskit();
    h.run_steps(4);
    assert_eq!(h.state().title(), Some("Field Survey"));
}

#[test]
fn the_device_paper_colour_tints_inherited_thumbnails_and_touch_previews_only() {
    use nocturne_ui_egui::theme::Theme;

    let temp = TempDir::new("library-paper-colour");
    let mut session = start_session(&temp);
    let (inherited, _) = populate(&mut session);
    let section = inherited.parent().expect("section").to_string_lossy();
    let explicit = path_command(&mut session, "node.create", &[("parent", &section), ("kind", "page"), ("title", "Explicit paper")]);
    nocturne_store::page::set_appearance(&explicit, None, Some("#F8DCAF")).expect("explicit paper");
    drop(session);

    let fill_at = |h: &Harness<'_, NocturneApp>, point: Pos2| {
        h.output()
            .shapes
            .iter()
            .rev()
            .find_map(|clipped| match &clipped.shape {
                Shape::Rect(shape) if shape.fill != Color32::TRANSPARENT && shape.rect.contains(point) && clipped.clip_rect.contains(point) => {
                    Some(shape.fill)
                }
                _ => None,
            })
            .expect("a painted fill")
    };

    let theme = Theme::DEFAULT;
    let default_paper = Color32::from_rgb(23, 45, 79);
    let explicit_paper = Color32::from_rgb(248, 220, 175);
    let mut previous_background = None;
    for (setting, expected) in [("#172D4F", default_paper), ("theme", theme.tokens().editor)] {
        let mut session = start_session(&temp);
        session.run("ui.default_paper", &Params::from([("colour".into(), setting.into())])).expect("set device paper");
        let mut app = NocturneApp::new(session);
        app.set_theme(theme);
        let mut h = library(app, 1200.0);
        let card = h.get_by_label("Field Survey").rect();
        assert_eq!(fill_at(&h, card.center()), expected);
        assert_eq!(fill_at(&h, h.get_by_label("Explicit paper").rect().center()), explicit_paper);
        let background = fill_at(&h, pos2(card.left() + 5.0, card.center().y));
        if let Some(previous) = previous_background.replace(background) {
            assert_eq!(background, previous, "device paper must not tint the card background");
        }

        if setting != "theme" {
            hold_touch(&mut h, card.center());
            assert!(h.query_by_label("Move page").is_some());
            assert!(
                h.output().shapes.iter().any(|clipped| matches!(
                    &clipped.shape,
                    Shape::Rect(shape) if shape.fill == default_paper && shape.rect.left() >= card.right() && shape.rect.width() > card.width()
                        && clipped.clip_rect.contains(shape.rect.center())
                )),
                "the long-press preview should use the device paper colour"
            );
        }
    }
    assert_eq!(nocturne_store::page::appearance(&inherited).expect("page appearance").1, None);
}

#[test]
fn phone_and_desktop_keep_creation_and_search_reachable() {
    for width in [320.0, 390.0, 768.0, 1200.0] {
        let temp = TempDir::new("library-creation-and-search");
        let mut session = start_session(&temp);
        populate(&mut session);
        let mut h = library(NocturneApp::new(session), width);

        let write = h.get_by_label("Handwrite").rect();
        let type_note = h.get_by_label("Type").rect();
        let import = h.get_by_label("Import").rect();
        assert!(write.width() >= 43.0 && type_note.width() >= 43.0 && import.width() >= 43.0, "creation target width at {width}");
        assert!(write.max.x <= type_note.min.x && type_note.max.x <= import.min.x, "creation actions stay on one row at {width}");
        assert_eq!(write.min.y, type_note.min.y);
        assert_eq!(write.min.y, import.min.y);

        let search = h.get_by_role(Role::TextInput).rect();
        let more = h.get_by_label("More...").rect();
        assert_eq!(search.center().y, more.center().y, "search and overflow share the toolbar at {width}");
        assert!(search.max.x <= more.min.x, "overflow leaves its own target at {width}");
        pointer_click(&mut h, search.center(), PointerButton::Primary);
        h.input_mut().events.push(Event::Text("Field Survey".into()));
        h.run_steps(4);
        assert_eq!(h.query_all_by_label("Search results").count(), 1);
        assert_eq!(h.query_all_by_label("Page actions for Field Survey").count(), 1);

        let clear = h.get_by_label("Clear search").rect();
        assert!(clear.width() >= 43.0 && clear.height() >= 43.0);
        pointer_click(&mut h, clear.center(), PointerButton::Primary);
        assert_eq!(h.query_all_by_label("Search results").count(), 0);
        assert_eq!(h.query_all_by_label("Handwrite").count(), 1);
    }
}

#[test]
fn desktop_sidebar_can_fold_and_reopen_without_switching_sections() {
    let temp = TempDir::new("library-sidebar-toggle");
    let mut session = start_session(&temp);
    populate(&mut session);
    let mut h = library(NocturneApp::new(session), 1200.0);

    let card = h.get_by_label("Field Survey").rect();
    let disclosure = h.get_by_label("Collapse Field Notes").rect();
    assert!(disclosure.width() >= 44.0 && disclosure.height() >= 44.0);
    let hide = h.get_by_label("Show or hide the notebooks column").rect();
    assert!(hide.width() >= 44.0 && hide.height() >= 44.0);
    pointer_click(&mut h, hide.center(), PointerButton::Primary);
    assert_eq!(h.query_all_by_label("Recents (0)").count(), 0);
    assert!(h.get_by_label("Field Survey").rect().min.x < card.min.x);

    let show = h.get_by_label("Show the notebooks again").rect();
    pointer_click(&mut h, show.center(), PointerButton::Primary);
    assert_eq!(h.query_all_by_label("Recents (0)").count(), 1);
    assert_eq!(h.get_by_label("Field Survey").rect(), card);
}

#[test]
fn notebook_cover_can_be_edited_from_its_own_touch_target() {
    for width in [390.0, 1200.0] {
        let temp = TempDir::new("library-edit-cover");
        let mut session = start_session(&temp);
        populate(&mut session);
        let mut h = library(NocturneApp::new(session), width);
        if width < 600.0 {
            h.get_by_label("Notebooks").click();
            h.run_steps(4);
        }
        h.get_by_label("Field Notes (1)").click();
        h.run_steps(4);

        let edit = h.get_by_label("Edit cover");
        let rect = edit.rect();
        assert!(rect.width() >= 44.0 && rect.height() >= 44.0, "cover action at {width}: {rect:?}");
        pointer_click(&mut h, rect.center(), PointerButton::Primary);
        let save = h.get_by_label("Save").rect();
        assert!(save.width() >= 44.0 && save.height() >= 44.0, "save action at {width}: {save:?}");

        let title = h.query_all_by_role(Role::TextInput).last().expect("cover title editor");
        assert_eq!(title.value().as_deref(), Some("Field Notes"));
        title.set_text_value_accesskit("Field sketches");
        h.run_steps(4);
        h.get_by_label("Save").click();
        h.run_steps(4);
        assert_eq!(h.query_all_by_label("Field sketches").count(), 1);

        h.get_by_label("Edit cover").focus();
        h.run_steps(2);
        h.key_press(Key::Enter);
        h.run_steps(4);
        assert_eq!(h.query_all_by_role(Role::TextInput).last().and_then(|title| title.value()).as_deref(), Some("Field sketches"));
        h.key_press(Key::Escape);
        h.run_steps(4);
        assert_eq!(h.query_all_by_label("Save").count(), 0);
        assert_eq!(h.query_all_by_label("Field sketches").count(), 1);
    }
}

#[test]
fn a_long_library_scrolls_to_real_cards_and_keeps_actions_reachable() {
    let temp = TempDir::new("library-scroll-cards");
    let mut h = library(NocturneApp::new(survey_library(&temp)), 1200.0);
    let first = h.get_by_label("Survey 00").rect();
    assert_eq!(h.query_all_by_label("Survey 49").count(), 0);
    h.input_mut().events.extend([
        Event::PointerMoved(first.center()),
        Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, -6_000.0),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        },
    ]);
    h.run_steps(24);
    open_actions(&mut h, "Survey 49");
    assert_eq!(h.query_all_by_label("Survey 00").count(), 0);
}

#[test]
fn tab_and_shift_tab_scroll_through_page_cards() {
    let temp = TempDir::new("library-keyboard-scroll");
    let mut h = library(NocturneApp::new(survey_library(&temp)), 1200.0);
    assert!(h.query_by_label("Survey 20").is_none());
    h.get_by_label("Survey 00").focus();
    h.run_steps(3);

    // Each card has two focus stops: its page and its contextual actions.
    for _ in 0..40 {
        h.key_press(Key::Tab);
        h.run_steps(2);
    }
    let following = h.get_by_label("Survey 20");
    assert!(following.is_focused());
    assert!(following.rect().top() >= 0.0 && following.rect().bottom() <= 720.0);

    for _ in 0..32 {
        h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
        h.run_steps(2);
    }
    let preceding = h.get_by_label("Survey 04");
    assert!(preceding.is_focused());
    assert!(preceding.rect().top() >= 0.0 && preceding.rect().bottom() <= 720.0);
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert_eq!(h.state().title(), Some("Survey 04"));
}

#[test]
fn a_stationary_touch_opens_the_page_menu_and_lifting_keeps_it_open() {
    let temp = TempDir::new("library-page-long-press");
    let mut session = start_session(&temp);
    populate(&mut session);
    let mut h = library(NocturneApp::new(session), 390.0);
    let body = h.get_by_label("Field Survey").rect();
    let pos = Pos2::new(body.center().x, body.min.y + 55.0);
    hold_touch(&mut h, pos);
    assert_eq!(h.query_all_by_label("Move page").count(), 1);
    release_touch(&mut h, pos);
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
        assert!(!h.get_by_label("Duplicate").rect().contains(pos), "the menu must not put Duplicate under its trigger at {width}");
        pointer_click(&mut h, pos, PointerButton::Primary);
        assert_eq!(h.query_all_by_label("Move page").count(), 0, "a click away dismisses the menu");
        assert_eq!(h.query_all_by_label("Page actions for Field Survey").count(), 1, "the backdrop shields the page underneath");

        let source = page.parent().expect("source section");
        let pages =
            std::fs::read_dir(source).expect("section entries").flatten().filter(|e| nocturne_store::tree::page_file(&e.path()).is_some()).count();
        assert_eq!(pages, 1, "dismissing the menu must leave one page on disk at {width}");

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

#[test]
fn library_saved_searches_reopen_against_current_notebook_content() {
    let temp = TempDir::new("library-saved-query");
    let mut session = start_session(&temp);
    let (page, _) = populate(&mut session);
    nocturne_store::page::save_body(&page, "Stellar chemistry").expect("body");
    let mut h = library(NocturneApp::new(session), 1180.);
    h.ctx.memory_mut(|m| m.request_focus(egui::Id::unique(nocturne_ui_egui::library_grid::LIBRARY_SEARCH_FIELD)));
    h.run_steps(3);
    h.input_mut().events.push(Event::Text("Stellar".into()));
    h.run_steps(3);
    h.get_by_label("Save search").click();
    h.run_steps(4);
    assert_eq!(h.state().session().saved_searches(), ["Stellar"]);
    assert!(h.query_by_label("Field Survey").is_some());
    drop(h);

    let mut h = library(NocturneApp::new(start_session(&temp)), 1180.);
    let saved = h.get_by_label("Stellar");
    assert!(saved.rect().height() >= 43.);
    saved.click_accesskit();
    h.run_steps(4);
    assert!(h.query_by_label("Field Survey").is_some());
    assert!(h.query_by_label("Remove saved search").is_some());
    nocturne_store::page::save_body(&page, "New material").expect("changed elsewhere");
    h.get_by_label("Stellar").click();
    h.run_steps(4);
    assert!(h.query_by_label("Field Survey").is_none());
    h.get_by_label("Remove saved search").click();
    h.run_steps(4);
    assert!(start_session(&temp).saved_searches().is_empty());
    assert!(page.exists());
}

#[test]
fn library_selection_marks_and_unmarks_a_group_on_a_narrow_screen() {
    let temp = TempDir::new("library-batch-favourite");
    let mut session = start_session(&temp);
    let (first, _) = populate(&mut session);
    let parent = first.parent().expect("section").to_string_lossy();
    path_command(&mut session, "node.create", &[("parent", &parent), ("kind", "page"), ("title", "Second")]);
    let mut h = library(NocturneApp::new(session), 375.);
    for (action, expected) in [("Add to favourites", 2), ("Remove from favourites", 0)] {
        for label in ["Select pages", "Select all shown", "Deselect shown", "Select all shown", action] {
            let item = h.get_by_label(label);
            assert!(item.rect().width() >= 43.9 && item.rect().height() >= 43.9 && item.rect().right() <= 375., "{label}: {:?}", item.rect());
            item.click();
            h.run_steps(4);
        }
        assert_eq!(h.state().session().favourite_pages().len(), expected);
        assert_eq!(start_session(&temp).favourite_pages().len(), expected);
    }
}

#[test]
fn library_search_batch_never_targets_a_hidden_section() {
    let temp = TempDir::new("library-search-batch");
    let mut session = start_session(&temp);
    let (_page, second_section) = populate(&mut session);
    path_command(&mut session, "node.create", &[("parent", &second_section.to_string_lossy()), ("kind", "page"), ("title", "Field Survey Two")]);
    let save = Params::from([("q".into(), "Field Survey".into()), ("enabled".into(), "true".into())]);
    session.run("search.saved", &save).expect("save search");
    let mut h = library(NocturneApp::new(session), 1180.);
    h.ctx.memory_mut(|m| m.request_focus(egui::Id::unique(nocturne_ui_egui::library_grid::LIBRARY_SEARCH_FIELD)));
    h.run_steps(3);
    h.input_mut().events.push(Event::Text(format!("Field{}Survey", " ".repeat(170))));
    h.run_steps(4);
    h.get_by_label("Remove saved search").click();
    h.run_steps(4);
    assert!(start_session(&temp).saved_searches().is_empty());
    for label in ["Select pages", "Select all shown"] {
        h.get_by_label(label).click();
        h.run_steps(4);
    }
    assert!(h.query_by_label("Move to section").is_some());
    assert!(h.query_by_label("Move here").is_none());
    h.get_by_label("Add to favourites").click();
    h.run_steps(4);
    assert_eq!(start_session(&temp).favourite_pages().len(), 2);
}
