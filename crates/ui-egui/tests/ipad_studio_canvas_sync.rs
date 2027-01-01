//! Integration tests for iPadOS Tablet Studio mode, 15% zoom + Fit All Content, collapsible
//! minimap, eraser auto-return on stylus lift, and non-blocking cloud sync in `NocturneApp`.

use egui::os::OperatingSystem;
use egui::{Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use nocturne_engine::{InkActiveMode, InkPenKind, Session};
use nocturne_store::Settings;
use nocturne_store::testing::TempDir;
use nocturne_ui_egui::NocturneApp;
use nocturne_ui_egui::ribbon;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

#[allow(dead_code)]
mod support;

fn step_frame(ctx: &egui::Context, app: &mut NocturneApp, mut raw: egui::RawInput) {
    if raw.screen_rect.is_none() {
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1180.0, 820.0)));
    }
    raw.events.extend(app.take_events());
    let mut out = ctx.run_ui(raw, |ui| {
        app.show(ui);
    });
    out.textures_delta.clear();
}

fn make_ipad_app(name: &str) -> (TempDir, egui::Context, NocturneApp, std::path::PathBuf) {
    let tmp = TempDir::new(name);
    let root = tmp.path().join("notebooks");
    let settings = Settings::at(tmp.path().join("cfg/settings.toml"));
    settings.set("privacy_welcome_seen", "true").expect("welcome seen");
    settings.set_default_format(nocturne_model::PageFormat::Cmgfm).expect("cmgfm default");
    let mut session = Session::new(&root, settings).expect("session");
    session.run("notebook.create", &[("name".into(), "Field Notes".into())].into_iter().collect()).expect("create nb");
    let page_dir = session.page_to_show("field-notes").expect("first page");
    let mut app = NocturneApp::new(session);
    app.open_path(&page_dir.to_string_lossy());
    let ctx = egui::Context::default();
    ctx.set_os(OperatingSystem::IOS);
    (tmp, ctx, app, page_dir)
}

fn harness(app: NocturneApp) -> Harness<'static, NocturneApp> {
    let mut h = Harness::builder()
        .with_size(vec2(1180.0, 820.0))
        .with_accessibility_check(false)
        .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
    h.ctx.set_os(OperatingSystem::IOS);
    h.run();
    h
}

fn pointer(h: &mut Harness<'_, NocturneApp>, at: Pos2, click: Option<bool>) {
    h.input_mut().events.push(egui::Event::PointerMoved(at));
    if let Some(pressed) = click {
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    h.step();
}

fn click_label(h: &mut Harness<'_, NocturneApp>, label: &str) {
    let at = h.get_by_label(label).rect().center();
    pointer(h, at, Some(true));
    pointer(h, at, Some(false));
    h.run();
}

fn draw_ink(h: &mut Harness<'_, NocturneApp>) -> Pos2 {
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPen(0));
    h.run();
    let origin = h.state().editor_origin().expect("editor origin");
    pointer(h, origin + vec2(125.0, 150.0), Some(true));
    pointer(h, origin + vec2(170.0, 150.0), None);
    pointer(h, origin + vec2(210.0, 150.0), Some(false));
    h.run();
    origin
}

#[test]
fn paste_prioritizes_editable_ink_over_its_picture_on_another_page() {
    use nocturne_ink::{Dab, Drawing, Rgb, Stroke, Tool, svg};
    use nocturne_ui_egui::clipboard::{Board, Picture};

    let (tmp, _, app, source) = make_ipad_app("tablet-ink-paste-preview");
    let mut drawing = Drawing::new(200.0, 100.0);
    let mut stroke = Stroke::new(Tool::Pen, Rgb::BLACK, 3.0);
    stroke.add(Dab::new(30.0, 40.0, 0.4));
    stroke.add(Dab::new(150.0, 60.0, 0.8));
    assert!(drawing.add(stroke));
    let picture = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255])));
    let mut png = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut png, image::ImageFormat::Png).expect("PNG preview");
    let mut board = support::clipboard::MemoryBoard::new();
    board
        .set_ink(&svg::write_selection(&drawing.strokes), Some(&Picture { png: png.into_inner(), width: 1, height: 1 }))
        .expect("clipboard item containing both formats");
    let settings = Settings::at(tmp.path().join("cfg/settings.toml"));
    let destination = nocturne_store::ops::create_untitled_page(source.parent().expect("section"), None, None, &settings).expect("destination page");
    let mut h = harness(app.with_clipboard(Box::new(board)));
    h.state_mut().open_path(&destination.to_string_lossy());
    h.run();
    h.state_mut().apply_platform_edit_action(nocturne_ui_egui::PlatformEditAction::Paste);
    h.state_mut().save_open_page();
    let pasted = nocturne_store::page::load_ink_drawing(&destination).expect("editable strokes written to the canvas");
    assert_eq!(pasted.strokes.len(), 1);
    assert_eq!(pasted.strokes[0].dabs[0].pressure, 0.4);
    assert!(nocturne_store::assets::list(&destination).is_empty(), "the PNG preview was not attached");
}

#[test]
fn scratchpad_saves_only_its_own_strokes() {
    let (_tmp, _, app, page) = make_ipad_app("tablet-scratchpad");
    let mut h = harness(app);
    draw_ink(&mut h);
    h.state_mut().save_open_page();
    let source_ink = std::fs::read(page.join("ink.svg")).expect("source ink");
    let source_body = std::fs::read(page.join("index.md")).expect("source body");

    let ctx = h.ctx.clone();
    let draw_scratchpad = |h: &mut Harness<'_, NocturneApp>| {
        h.state_mut().toggle_scratchpad(&ctx);
        h.run();
        let view = h.state().page_view_rect().expect("scratchpad view");
        let start = view.center();
        pointer(h, start, Some(true));
        pointer(h, start + vec2(45.0, 20.0), None);
        pointer(h, start + vec2(90.0, 35.0), Some(false));
        h.run();
    };
    draw_scratchpad(&mut h);
    h.state_mut().discard_scratchpad(&ctx);
    h.run();
    let discard = h.query_all_by_label("Discard scratchpad").last().expect("confirm discard").rect().center();
    pointer(&mut h, discard, Some(true));
    pointer(&mut h, discard, Some(false));
    h.run();
    assert_eq!(nocturne_store::tree::child_dirs(page.parent().expect("section")).len(), 1);

    draw_scratchpad(&mut h);
    h.state_mut().save_scratchpad(&ctx);
    h.run();
    let saved = nocturne_store::tree::child_dirs(page.parent().expect("section")).into_iter().find(|dir| dir != &page).expect("saved scratchpad");
    let drawing = nocturne_store::page::load_ink_drawing(&saved).expect("saved as editable ink");
    assert_eq!(drawing.strokes.len(), 1);
    assert!(nocturne_store::page::load_page(&saved).expect("scratchpad page").body.contains("ink.svg"));
    assert_eq!(std::fs::read(page.join("index.md")).expect("source body"), source_body);
    assert_eq!(std::fs::read(page.join("ink.svg")).expect("source ink"), source_ink);
}

#[test]
fn scratchpad_recovers_completed_strokes_after_restart_and_forgets_discarded_or_saved_drafts() {
    let (tmp, _, app, page) = make_ipad_app("tablet-scratchpad-restart");
    let source = std::fs::read(page.join("index.md")).expect("source");
    let reopen = || {
        let session = Session::new(&tmp.path().join("notebooks"), Settings::at(tmp.path().join("cfg/settings.toml"))).expect("relaunch");
        harness(NocturneApp::new(session))
    };
    let draw = |h: &mut Harness<'_, NocturneApp>| {
        let start = h.state().page_view_rect().expect("view").center();
        pointer(h, start, Some(true));
        pointer(h, start + vec2(45.0, 20.0), None);
        pointer(h, start + vec2(90.0, 35.0), Some(false));
        h.run();
    };
    let mut h = harness(app);
    let ctx = h.ctx.clone();
    h.state_mut().toggle_scratchpad(&ctx);
    h.run();
    draw(&mut h);
    // Drop without calling save or close, as when the OS stops the app.
    drop(h);
    // A cold launch can also target another notebook through a shortcut.
    // Its scratchpad must stay empty, and closing it must leave the first one intact.
    let other_settings = Settings::at(tmp.path().join("cfg/settings.toml"));
    let root = tmp.path().join("notebooks");
    let other = nocturne_store::ops::create_notebook(&root, "Other", None, &other_settings).expect("other notebook");
    let section = nocturne_store::ops::create_node(&other, "Notes", nocturne_model::NodeKind::Section, None, &other_settings).expect("section");
    let page_two = nocturne_store::ops::create_node(&section, "Other note", nocturne_model::NodeKind::Page, None, &other_settings).expect("page");
    let mut other_app = NocturneApp::new(Session::new(&root, other_settings).expect("separate launch"));
    other_app.open_path(&page_two.to_string_lossy());
    let mut second = harness(other_app);
    assert!(!second.state().scratchpad_active());
    let ctx = second.ctx.clone();
    second.state_mut().toggle_scratchpad(&ctx);
    second.run();
    assert!(second.query_by_label("Scratchpad recovered").is_none());
    second.state_mut().discard_scratchpad(&ctx);
    assert!(!second.state().scratchpad_active());
    second.state_mut().open_path(&page.to_string_lossy());
    drop(second);
    let mut h = reopen();
    assert!(h.state().scratchpad_active());
    h.get_by_label("Scratchpad recovered");
    assert_eq!(std::fs::read(page.join("index.md")).expect("source"), source);
    assert!(!page.join("ink.svg").exists(), "no draft ink belongs to the original page");
    assert!(!nocturne_store::tree::child_dirs(page.parent().expect("section")).iter().any(|dir| dir != &page));
    draw(&mut h);
    h.state_mut().save_page_now(); // Native background notification drains the draft writer.
    drop(h);
    let mut h = reopen();
    assert!(h.state().scratchpad_active());
    let ctx = h.ctx.clone();
    h.state_mut().save_scratchpad(&ctx);
    drop(h);
    let mut h = reopen();
    assert!(!h.state().scratchpad_active(), "saving retires the draft");
    let saved = nocturne_store::tree::child_dirs(page.parent().expect("section")).into_iter().find(|dir| dir != &page).expect("saved page");
    assert_eq!(nocturne_store::page::load_ink_drawing(&saved).expect("editable draft ink").strokes.len(), 2);

    let ctx = h.ctx.clone();
    h.state_mut().toggle_scratchpad(&ctx);
    h.run();
    draw(&mut h);
    draw(&mut h);
    h.state_mut().discard_scratchpad(&ctx);
    h.run();
    let discard = h.query_all_by_label("Discard scratchpad").last().expect("confirm").rect().center();
    pointer(&mut h, discard, Some(true));
    pointer(&mut h, discard, Some(false));
    h.run();
    drop(h);
    assert!(!reopen().state().scratchpad_active(), "a late write cannot bring back discarded work");
}

#[test]
fn move_current_page_to_a_different_notebook_in_tablet_studio() {
    use nocturne_model::NodeKind;

    let (tmp, _, app, page) = make_ipad_app("tablet-move-notebook");
    let settings = Settings::at(tmp.path().join("cfg/settings.toml"));
    let root = tmp.path().join("notebooks");
    let notebook = nocturne_store::ops::create_notebook(&root, "Travel", None, &settings).expect("other notebook");
    let destination = nocturne_store::ops::create_node(&notebook, "Itinerary", NodeKind::Section, None, &settings).expect("other section");
    nocturne_store::assets::attach_bytes(&page, "list.txt", b"hotel").expect("page attachment");
    nocturne_store::ops::create_node(&page, "Child", NodeKind::Page, None, &settings).expect("subpage");
    let id = nocturne_store::tree::read_node(&page).expect("source node").id;
    drop(app);
    let mut app = NocturneApp::new(Session::new(&root, settings).expect("reload notebook tree"));
    app.open_path(&page.to_string_lossy());
    let mut h = harness(app);
    draw_ink(&mut h);
    let bounds = h.state().ink_bounds().expect("handwritten strokes before move");
    click_label(&mut h, "More...");
    click_label(&mut h, "Move page");
    click_label(&mut h, "Itinerary");
    click_label(&mut h, "Move");
    assert_eq!(h.state().studio_notice(), Some("Moved to Travel / Itinerary"));
    assert!(!page.exists());
    let moved = nocturne_store::tree::child_dirs(&destination).into_iter().next().expect("moved page");
    assert_eq!(nocturne_store::tree::read_node(&moved).expect("moved node").id, id);
    assert_eq!(std::fs::read(moved.join("assets/list.txt")).expect("moved attachment"), b"hotel");
    assert!(moved.join("child/index.md").is_file(), "the page's subpage moved with it");
    assert_eq!(h.state().ink_bounds(), Some(bounds), "the editor follows the moved page with its ink");
    assert_eq!(nocturne_store::page::load_ink_drawing(&moved).expect("ink on disk").strokes.len(), 1);
    click_label(&mut h, "Back to library");
    assert!(h.get_by_label("Handwrite").rect().is_positive());
    assert!(h.query_all_by_label("Itinerary").count() > 0, "the destination stays selected");
}

#[test]
fn lasso_controls_recolour_copy_and_delete_editable_ink() {
    use nocturne_ink::{Rgb, svg};
    let board = support::clipboard::MemoryBoard::new();
    let (_tmp, _, app, page) = make_ipad_app("tablet-lasso-actions");
    let mut h = harness(app.with_clipboard(Box::new(board.clone())));
    let origin = draw_ink(&mut h);
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPointer(ribbon::Pointer::Lasso));
    h.run();
    let outline = [vec2(110.0, 125.0), vec2(230.0, 125.0), vec2(230.0, 180.0), vec2(110.0, 180.0), vec2(110.0, 125.0)];
    pointer(&mut h, origin + outline[0], Some(true));
    for point in &outline[1..] {
        pointer(&mut h, origin + *point, None);
    }
    pointer(&mut h, origin + outline[0], Some(false));
    h.run();
    assert_eq!(h.state().held_ink_count(), 1);

    click_label(&mut h, "Colour");
    let blue = Rgb(0x18, 0x55, 0xc4);
    click_label(&mut h, &blue.hex());
    click_label(&mut h, "Copy");
    let (copied, flat) = svg::read(&board.read_text()).expect("editable ink on the clipboard");
    assert_eq!(flat, 0);
    assert_eq!(copied.strokes[0].colour, blue);
    click_label(&mut h, "Delete");
    assert_eq!(h.state().ink_stroke_count(), 0);
    assert!(!page.join("ink.svg").exists());
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPaste);
    h.run();
    assert_eq!(nocturne_ui_egui::inkpad::Pad::of_page(&page).drawing.strokes[0].colour, blue);
}

#[test]
fn canvas_recents_switch_pages_and_offer_tabs_without_opening_the_library() {
    use nocturne_model::NodeKind;

    let (tmp, _, app, page) = make_ipad_app("canvas-recent-pages");
    drop(app);
    let settings = Settings::at(tmp.path().join("cfg/settings.toml"));
    let root = tmp.path().join("notebooks");
    let section = page.parent().expect("section");
    let sketch = nocturne_store::ops::create_node(section, "Sketch", NodeKind::Page, None, &settings).expect("sketch");
    let journal = nocturne_store::ops::create_node(section, "Journal", NodeKind::Page, None, &settings).expect("journal");
    let mut app = NocturneApp::new(Session::new(&root, settings.clone()).expect("reload notebook tree"));
    app.open_path(&sketch.to_string_lossy());
    let mut h = harness(app);
    draw_ink(&mut h);
    let bounds = h.state().ink_bounds().expect("ink in sketch");
    h.state_mut().open_path(&journal.to_string_lossy());
    h.run();
    assert!(h.state().ink_bounds().is_none());
    click_label(&mut h, "More...");
    assert!(h.query_by_label("More options").is_none());
    click_label(&mut h, "Recent pages");
    click_label(&mut h, "Sketch");
    assert_eq!(h.state().ink_bounds(), Some(bounds));
    assert!(h.query_by_label("Recent page tabs").is_none(), "the menu closed");
    click_label(&mut h, "More...");
    click_label(&mut h, "Recent pages");
    click_label(&mut h, "Recent page tabs");
    assert_eq!(settings.get("show_recent_tabs").as_deref(), Some("true"));
    h.key_press(egui::Key::Escape);
    h.run();
    click_label(&mut h, "Journal");
    assert!(h.state().ink_bounds().is_none());
    assert_eq!(nocturne_store::page::load_ink_drawing(&sketch).expect("saved").strokes.len(), 1);
}

#[test]
fn editing_one_paper_field_preserves_an_unknown_value_in_the_other() {
    use nocturne_store::page::{appearance, set_appearance};
    let temp = TempDir::new("paper-preserves-unknown-fields");
    let settings = Settings::at(temp.path().join("cfg/settings.toml"));
    let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
    let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
    let mut app = NocturneApp::new(session);
    for page in [sample.md_page, sample.html_page] {
        set_appearance(&page, Some("future-grid"), Some("indigo-v2")).expect("initial paper");
        app.open_path(&page.to_string_lossy());
        app.ribbon_act_for_test(ribbon::Act::PageColour(Some(nocturne_model::PaperColor::Rgb(11, 21, 31))));
        assert_eq!(appearance(&page).expect("new colour"), (Some("future-grid".into()), Some("#0B151F".into())));
        set_appearance(&page, Some("future-grid"), Some("indigo-v2")).expect("external edit");
        app.ribbon_act_for_test(ribbon::Act::RuleLines(ribbon::RuleLines::Dots));
        assert_eq!(appearance(&page).expect("new pattern"), (Some("dots".into()), Some("indigo-v2".into())));
    }
}

#[test]
fn canvas_menu_changes_paper_per_page_and_keeps_navigation_available() {
    let (_tmp, _, app, page) = make_ipad_app("canvas-paper");
    let mut h = harness(app);
    click_label(&mut h, "More...");
    click_label(&mut h, "Page colour and template");
    click_label(&mut h, "Blue");
    for (label, id) in [("Grid", "grid-medium"), ("Dotted", "dots"), ("Blank", "blank")] {
        click_label(&mut h, label);
        let (paper, colour) = nocturne_store::page::appearance(&page).expect("paper");
        assert_eq!(paper.as_deref(), Some(id));
        assert_eq!(colour.as_deref(), Some("blue"));
    }
    h.key_press(egui::Key::Escape);
    h.run();
    click_label(&mut h, "More...");
    click_label(&mut h, "View");
    click_label(&mut h, "Fold the canvas minimap");
    assert!(h.get_by_label("Expand the canvas minimap").rect().height() >= 44.0);
    click_label(&mut h, "More...");
    click_label(&mut h, "View");
    click_label(&mut h, "Expand the canvas minimap");
    let before = h.state().zoom_percent();
    click_label(&mut h, "More...");
    click_label(&mut h, "View");
    click_label(&mut h, "Lock zoom level");
    h.state_mut().apply_external_pinch_zoom(1.5, None);
    assert_eq!(h.state().zoom_percent(), before);
    click_label(&mut h, "More...");
    click_label(&mut h, "View");
    click_label(&mut h, "Unlock zoom level");
    h.state_mut().apply_external_pinch_zoom(1.5, None);
    assert!(h.state().zoom_percent() > before);
    assert!(h.state().ink_bounds().is_none(), "touches inside the menus must not leave ink");
}

#[test]
fn exact_paper_colour_survives_a_theme_change_and_a_failed_write() {
    use nocturne_model::PaperColor;
    use nocturne_ui_egui::theme::{Accent, Mode, Theme};
    let (temp, _, app, page) = make_ipad_app("paper-colour-scope");
    let mut h = harness(app);
    let rgb = PaperColor::Rgb(7, 15, 213);
    h.state_mut().ribbon_act_for_test(ribbon::Act::PageColour(Some(rgb)));
    h.state_mut().set_theme(Theme { mode: Mode::Dark, accent: Accent::Midnight });
    h.run();
    assert_eq!(h.state().inspect(&h.ctx)["pageColour"], "#070FD5");
    assert_eq!(nocturne_store::page::appearance(&page).expect("persisted").1.as_deref(), Some("#070FD5"));

    // Simulate an unavailable sync folder. A failed write must not become
    // the colour presented to the user or overwrite an unrelated setting.
    let away = temp.path().join("offline");
    std::fs::rename(&page, &away).expect("disconnect sample");
    h.state_mut().ribbon_act_for_test(ribbon::Act::PageColour(None));
    assert_eq!(h.state().inspect(&h.ctx)["pageColour"], "#070FD5");
    std::fs::rename(&away, &page).expect("reconnect sample");
    h.state_mut().ribbon_act_for_test(ribbon::Act::PageColour(None));
    assert_eq!(nocturne_store::page::appearance(&page).expect("theme default").1, None);
}

#[test]
fn tablet_paper_and_minimized_tools_preserve_the_open_drawing() {
    use nocturne_store::page::{CanvasLayout, canvas_layout};
    let (_temp, _, app, page) = make_ipad_app("tablet-paper-tools");
    let mut h = harness(app);
    draw_ink(&mut h);
    let bounds = h.state().ink_bounds();
    assert!(bounds.is_some());
    for layout in CanvasLayout::ALL {
        h.state_mut().ribbon_act_for_test(ribbon::Act::CanvasLayout(layout));
        h.run();
        assert_eq!(canvas_layout(&page).expect("saved layout"), layout);
        assert_eq!(h.state().ink_bounds(), bounds);
    }
    let visible = |h: &Harness<'_, NocturneApp>, id| h.ctx.memory(|m| m.areas().visible_layer_ids().iter().any(|l| l.id == egui::Id::unique(id)));
    click_label(&mut h, "Open pencil case");
    assert!(visible(&h, "studio-apple-pencil-pill"));
    h.state_mut().ribbon_act_for_test(ribbon::Act::ToggleTabletTools);
    h.run();
    assert!(!visible(&h, "studio-apple-pencil-pill"));
    assert!(visible(&h, "studio-pencil-minimized"));
    click_label(&mut h, "Open pencil case");
    assert!(visible(&h, "studio-apple-pencil-pill"));
    assert_eq!(h.state().ink_bounds(), bounds);
}

#[test]
fn studio_is_the_default_on_desktop_ipad_and_phone() {
    let (_tmp, _, mut app, page_dir) = make_ipad_app("studio-default-universal");
    assert!(page_dir.join("index.md").is_file());
    for (os, size) in [
        (OperatingSystem::Windows, vec2(1180.0, 820.0)),
        (OperatingSystem::Mac, vec2(1180.0, 820.0)),
        (OperatingSystem::Nix, vec2(1180.0, 820.0)),
        (OperatingSystem::IOS, vec2(1180.0, 820.0)),
        (OperatingSystem::IOS, vec2(390.0, 844.0)),
        (OperatingSystem::Android, vec2(390.0, 844.0)),
    ] {
        let ctx = egui::Context::default();
        ctx.set_os(os);
        for _ in 0..3 {
            step_frame(&ctx, &mut app, egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() });
        }
        assert!(app.is_tablet_studio(&ctx), "{os:?} at {size:?} uses Tablet Studio");
        assert!(app.is_studio_grid(&ctx), "{os:?} at {size:?} defaults to the grid library");
        assert!(app.page_rect().is_some(), "{os:?} at {size:?} has an active canvas");
        assert!(ctx.memory(|m| m.area_rect(egui::Id::unique("studio-header-pill")).is_some()), "{os:?} at {size:?} shows the floating header");
    }
}

#[test]
fn studio_selects_pencil_and_highlighter_and_adapts_dark_nib_colours() {
    let (_tmp, ctx, mut app, _page_dir) = make_ipad_app("studio-default-nibs");
    step_frame(&ctx, &mut app, egui::RawInput::default());

    // Verify Pencil (rack slot 4) and Highlighter (rack slot 5) from the default 7-tool rack are selectable,
    // and dark-panel nib colour adaptation lifts near-black `#202020` ink!
    assert_eq!(nocturne_ink::rack::fresh().len(), 7);
    app.ribbon_act_for_test(ribbon::Act::InkPen(4));
    step_frame(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(app.session().ink_tool_state().rack_index, 4);
    app.ribbon_act_for_test(ribbon::Act::InkPen(5));
    step_frame(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(app.session().ink_tool_state().rack_index, 5);
    let lifted = nocturne_ui_egui::inkpad::shown_colour(nocturne_ink::Rgb(0x20, 0x20, 0x20), true);
    assert!(lifted.0 > 180 && lifted.1 > 180 && lifted.2 > 180, "dark-panel adaptation must lift near-black pen: {lifted:?}");
}

#[test]
fn eraser_auto_return_waits_for_stylus_lift_after_erasing_and_preserves_previous_pen() {
    let (_tmp, ctx, mut app, _page_dir) = make_ipad_app("eraser-auto-return");
    step_frame(&ctx, &mut app, egui::RawInput::default());
    step_frame(&ctx, &mut app, egui::RawInput::default());
    let page = app.page_rect().expect("page_rect");

    // Select pen slot 1 (`FountainPen` or second nib), draw a stroke across the canvas, then lift.
    app.session_mut().select_writing_tool(InkPenKind::FountainPen, 1);
    app.ribbon_act_for_test(ribbon::Act::InkPen(1));
    app.ribbon_act_for_test(ribbon::Act::ToggleEraserAutoReturn);
    step_frame(&ctx, &mut app, egui::RawInput::default());

    let p0 = pos2(page.center().x - 40.0, page.min.y + 180.0);
    let p1 = pos2(page.center().x + 40.0, page.min.y + 180.0);
    let stylus_ev = |phase: egui::TouchPhase, pos: Pos2, force: Option<f32>| egui::Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(11),
        phase,
        pos,
        force,
    };
    let ptr_btn = |pressed: bool, pos: Pos2| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };

    // Draw 1 stroke.
    step_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            events: vec![stylus_ev(egui::TouchPhase::Start, p0, Some(0.5)), egui::Event::PointerMoved(p0), ptr_btn(true, p0)],
            ..Default::default()
        },
    );
    step_frame(
        &ctx,
        &mut app,
        egui::RawInput { events: vec![stylus_ev(egui::TouchPhase::Move, p1, Some(0.6)), egui::Event::PointerMoved(p1)], ..Default::default() },
    );
    step_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            events: vec![stylus_ev(egui::TouchPhase::End, p1, Some(0.0)), ptr_btn(false, p1), egui::Event::PointerGone],
            ..Default::default()
        },
    );
    assert_eq!(app.ink_stroke_count(), 1, "expected 1 drawn stroke");

    // Double-tap Apple Pencil -> toggle_eraser_tool() switches to Erase.
    app.toggle_eraser_tool();
    assert_eq!(app.session().ink_tool_state().active_mode, InkActiveMode::Erase);

    // Touching empty paper with the eraser and lifting without hitting ink MUST stay in Erase!
    let empty_pos = pos2(page.center().x, page.min.y + 320.0);
    step_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            events: vec![stylus_ev(egui::TouchPhase::Start, empty_pos, Some(0.4)), egui::Event::PointerMoved(empty_pos), ptr_btn(true, empty_pos)],
            ..Default::default()
        },
    );
    step_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            events: vec![stylus_ev(egui::TouchPhase::End, empty_pos, Some(0.0)), ptr_btn(false, empty_pos), egui::Event::PointerGone],
            ..Default::default()
        },
    );
    assert_eq!(app.session().ink_tool_state().active_mode, InkActiveMode::Erase, "lifting eraser without rubbing ink out must keep Eraser active");

    // Now rub across the stroke at `p0..p1`: while stylus is STILL DOWN, Eraser stays active;
    // on stylus LIFT, `eraser_auto_return` switches back to Draw (`rack_index == 1`)!
    let mid = pos2(page.center().x, page.min.y + 180.0);
    step_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            events: vec![stylus_ev(egui::TouchPhase::Start, mid, Some(0.5)), egui::Event::PointerMoved(mid), ptr_btn(true, mid)],
            ..Default::default()
        },
    );
    assert_eq!(app.ink_stroke_count(), 0, "stroke must be erased on contact");
    assert_eq!(app.session().ink_tool_state().active_mode, InkActiveMode::Erase, "must remain in Erase while stylus is still down");

    step_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            events: vec![stylus_ev(egui::TouchPhase::End, mid, Some(0.0)), ptr_btn(false, mid), egui::Event::PointerGone],
            ..Default::default()
        },
    );
    assert_eq!(app.session().ink_tool_state().active_mode, InkActiveMode::Draw, "lifting stylus after erasing must auto-return to Draw");
    assert_eq!(app.session().ink_tool_state().rack_index, 1, "must restore previous rack index");
}

#[test]
fn zoom_15_pinch_focal_fit_all_negative_ink_and_foreground_pill_guard() {
    let (_tmp, ctx, mut app, page_dir) = make_ipad_app("zoom-15-fit-all");
    // Write an SVG with strokes spanning negative coordinates (-500, -300) to far positive (3200, 2600)!
    let mut drawing = nocturne_ink::Drawing::new(820.0, 1100.0);
    let mut s1 = nocturne_ink::Stroke::new(nocturne_ink::Tool::Pen, nocturne_ink::Rgb(20, 40, 200), 3.0);
    s1.add(nocturne_ink::Dab::new(-500.0, -300.0, 0.5));
    s1.add(nocturne_ink::Dab::new(-420.0, -240.0, 0.5));
    let mut s2 = nocturne_ink::Stroke::new(nocturne_ink::Tool::Pen, nocturne_ink::Rgb(200, 40, 20), 3.0);
    s2.add(nocturne_ink::Dab::new(3100.0, 2500.0, 0.5));
    s2.add(nocturne_ink::Dab::new(3200.0, 2600.0, 0.5));
    drawing.add(s1);
    drawing.add(s2);
    std::fs::create_dir_all(page_dir.join("assets")).expect("assets");
    std::fs::write(page_dir.join("ink.svg"), nocturne_ink::svg::write(&drawing, nocturne_ink::svg::Flavour::Editable)).expect("write ink");
    app.open_path(&page_dir.to_string_lossy());

    step_frame(&ctx, &mut app, egui::RawInput::default());
    step_frame(&ctx, &mut app, egui::RawInput::default());
    let page_rect = app.page_rect().expect("page_rect");

    // 1. Pinch zoom from 100% down to 15% around a focal point on the canvas: verify focal point stays put!
    let focal = pos2(page_rect.center().x + 60.0, page_rect.center().y);
    let origin_before = app.editor_origin().expect("origin");
    let page_x_under_focal = focal.x - origin_before.x;
    app.apply_external_pinch_zoom(0.15, Some(focal));
    assert_eq!(app.zoom_percent(), 15);
    step_frame(&ctx, &mut app, egui::RawInput::default());
    step_frame(&ctx, &mut app, egui::RawInput::default());
    let origin_after = app.editor_origin().expect("origin after 15%");
    let screen_x_after = origin_after.x + page_x_under_focal * 0.15;
    assert!((screen_x_after - focal.x).abs() <= 2.5, "pinch focal X drifted: before={}, after={screen_x_after}", focal.x);

    // 2. Fit All Content in Write mode and Draw mode with negative + far-positive ink bounds,
    // starting from a deeply scrolled/panned position (`M7` regression check)!
    for mode in [ribbon::Pointer::Write, ribbon::Pointer::Draw] {
        app.ribbon_act_for_test(ribbon::Act::InkPointer(mode));
        app.ribbon_act_for_test(ribbon::Act::ZoomTo(100));
        app.apply_external_pan(vec2(-600.0, -2100.0));
        step_frame(&ctx, &mut app, egui::RawInput::default());
        step_frame(&ctx, &mut app, egui::RawInput::default());
        app.ribbon_act_for_test(ribbon::Act::FitAllContent);
        // Frame 1 applies zoom; Frame 2 reads post-zoom origin and centers pan + scroll; Frame 3 settles!
        step_frame(&ctx, &mut app, egui::RawInput::default());
        step_frame(&ctx, &mut app, egui::RawInput::default());
        step_frame(&ctx, &mut app, egui::RawInput::default());
        assert!((15..=30).contains(&app.zoom_percent()), "expected overview zoom for 3700x2900 span, got {}", app.zoom_percent());
        let z = app.zoom_percent() as f32 / 100.0;
        let orig = app.editor_origin().expect("origin");
        let pr = app.page_view_rect().expect("page_view_rect");
        // Expected center of (-500..3200, -300..2600) is ~(1350, 1150) (with container [0..780] included inside it!).
        let center_screen = orig + vec2(1350.0 * z, 1150.0 * z);
        assert!((center_screen.x - pr.center().x).abs() < 30.0, "Fit All X off-center in {mode:?}: {center_screen:?} vs {:?}", pr.center());
        assert!((center_screen.y - pr.center().y).abs() < 30.0, "Fit All Y off-center in {mode:?}: {center_screen:?} vs {:?}", pr.center());
    }

    // 3. Pressing with Pen on the Order::Foreground Pencil Tool Pill must NOT add a stroke to the page!
    app.ribbon_act_for_test(ribbon::Act::InkPen(0));
    step_frame(&ctx, &mut app, egui::RawInput::default());
    let strokes_before = app.ink_stroke_count();
    let pill = ctx.memory(|m| m.area_rect(egui::Id::unique("studio-pencil-minimized"))).expect("floating pencil button");
    assert!(app.page_view_rect().expect("page view").contains(pill.center()));
    let pill_pos = pill.center();
    assert_eq!(ctx.layer_id_at(pill_pos).map(|l| l.order), Some(egui::Order::Foreground), "Pencil tool pill must sit at Order::Foreground");
    step_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(pill_pos),
                egui::Event::PointerButton { pos: pill_pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
                egui::Event::PointerButton { pos: pill_pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
            ],
            ..Default::default()
        },
    );
    assert_eq!(app.ink_stroke_count(), strokes_before, "tapping the Foreground Pencil pill must never start an ink stroke underneath");
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn google_drive_dialog_syncs_the_open_page_and_disconnects_without_removing_files() {
    use nocturne_engine::sync::{DriveFile, SyncProvider};
    let (tmp, _, mut app, page) = make_ipad_app("drive-dialog");
    let zip = tmp.path().join("Class notes.sync.zip");
    DriveFile::create(&zip, app.session().root()).expect("create document");
    let params = [("provider".into(), "google_drive".into()), ("sync_file".into(), zip.to_str().expect("path").to_owned())].into_iter().collect();
    app.session_mut().run("sync.configure", &params).expect("connect");
    let mut h = harness(app);
    h.state_mut().set_body("An edit waiting for autosave");
    h.state_mut().open_cloud_sync_dialog();
    h.run();
    assert!(h.query_by_label("Class notes.sync.zip").is_some());
    for label in ["Create sync file", "Open sync file", "Sync Now", "Save", "Disconnect Drive"] {
        assert!(h.get_by_label(label).rect().height() >= 44.0, "touch target for {label}");
    }
    click_label(&mut h, "Sync Now");
    for _ in 0..200 {
        h.step();
        if h.state().studio_notice().is_some() {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(h.state().studio_notice().is_some_and(|s| s.contains("Google Drive")), "{}", h.state().status());
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip).expect("file")).expect("archive");
    let rel = page.strip_prefix(h.state().session().root()).expect("relative page").join("index.md");
    let mut markdown = String::new();
    archive.by_name(&rel.to_string_lossy().replace('\\', "/")).expect("page").read_to_string(&mut markdown).expect("contents");
    assert!(markdown.contains("An edit waiting for autosave"));
    drop(archive);
    h.run();
    click_label(&mut h, "Disconnect Drive");
    assert!(matches!(SyncProvider::load(&h.state().session().settings), SyncProvider::Off));
    assert!(page.join("index.md").exists() && zip.is_file());
}

#[test]
fn background_sync_flushes_dirty_open_page_and_uploads_cleanly() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let addr = listener.local_addr().expect("addr");
    let uploaded_body: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let stop = Arc::new(AtomicBool::new(false));

    let up_bg = Arc::clone(&uploaded_body);
    let stop_bg = Arc::clone(&stop);
    let srv_thread = thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_nonblocking(false);
                let Ok(cloned) = stream.try_clone() else { continue };
                let mut reader = BufReader::new(cloned);
                let mut req_line = String::new();
                let _ = reader.read_line(&mut req_line);
                let mut clen = 0usize;
                loop {
                    let mut l = String::new();
                    if reader.read_line(&mut l).is_err() || l == "\r\n" || l.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = l.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        clen = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; clen];
                if clen > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                let parts: Vec<&str> = req_line.split_whitespace().collect();
                if parts.len() < 2 {
                    continue;
                }
                let (method, target) = (parts[0], parts[1]);
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                let reply_json = |s: &mut std::net::TcpStream, val: serde_json::Value| {
                    let txt = val.to_string();
                    let head =
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", txt.len());
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(txt.as_bytes());
                };
                if method == "POST" && path.ends_with("/upload") {
                    if query.contains("index.md") {
                        *up_bg.lock().expect("lock") = Some(String::from_utf8_lossy(&body).into_owned());
                    }
                    reply_json(
                        &mut stream,
                        serde_json::json!({ "result": "success", "data": { "id": 501, "name": "index.md", "type": "file", "size": body.len(), "hash": "h1" } }),
                    );
                } else if method == "POST" && path.ends_with("/directory") {
                    reply_json(&mut stream, serde_json::json!({ "result": "success", "data": { "id": 100, "name": "dir", "type": "dir" } }));
                } else if method == "GET" && path == "/3/drive/88/files/1/files" {
                    reply_json(
                        &mut stream,
                        serde_json::json!({ "result": "success", "data": [{ "id": 2, "name": "Private", "type": "dir", "visibility": "is_private_space" }], "has_more": false }),
                    );
                } else if method == "GET" && path.ends_with("/files") {
                    reply_json(&mut stream, serde_json::json!({ "result": "success", "data": [], "has_more": false }));
                } else {
                    reply_json(&mut stream, serde_json::json!({ "result": "success", "data": [] }));
                }
            } else {
                thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    });

    let (_tmp, ctx, mut app, _page_dir) = make_ipad_app("bg-sync-dirty-flush");
    let endpoint = format!("http://{addr}");
    app.session_mut()
        .run(
            "sync.configure",
            &[
                ("endpoint".into(), endpoint),
                ("drive_id".into(), "88".into()),
                ("remote_path".into(), "The Oracle/Nocturne".into()),
                ("token".into(), "tok".into()),
            ]
            .into_iter()
            .collect(),
        )
        .expect("cfg");

    // Dirty the open page in memory WITHOUT manually saving, then start background sync!
    app.set_body("Fresh iPad Pencil + Markdown note");
    step_frame(&ctx, &mut app, egui::RawInput::default());
    // Started by hand, as Sync now does: the user is told when it is done.
    app.sync_now(&ctx);
    assert_eq!(app.studio_notice(), None, "nothing is announced before the sync ends");

    for _ in 0..80 {
        step_frame(&ctx, &mut app, egui::RawInput::default());
        if uploaded_body.lock().expect("lock").is_some() {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(15));
    }
    // The sync the user started says that it finished, on one line, in Tablet Studio.
    for _ in 0..200 {
        step_frame(&ctx, &mut app, egui::RawInput::default());
        if app.studio_notice().is_some() || app.status_banner_showing() {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(15));
    }
    let said = app.studio_notice().map(str::to_string);
    stop.store(true, Ordering::Relaxed);
    let _ = srv_thread.join();

    let uploaded = uploaded_body.lock().expect("lock").clone().expect("dirty open page must be flushed and uploaded by start_background_sync");
    assert!(uploaded.contains("Fresh iPad Pencil + Markdown note"), "uploaded markdown missing in-memory edit: {uploaded}");
    assert!(said.is_some(), "a sync started by hand announces its result when it ends (status: {:?})", app.status());
    assert!(
        ctx.memory(|m| m.area_rect(egui::Id::unique("studio-error-banner"))).is_some_and(|r| r.width() >= 240.0 && r.height() <= 48.0),
        "on one line"
    );
}

#[test]
fn held_ink_copies_and_cuts_from_platform_edit_action_page_menu_and_pill_with_png_and_cropped_svg() {
    use nocturne_ink::{Rgb, svg};
    use nocturne_ui_egui::PlatformEditAction;

    let board = support::clipboard::MemoryBoard::new();
    let (_tmp, _, app, _page) = make_ipad_app("tablet-ink-all-copy-paths");
    let mut h = harness(app.with_clipboard(Box::new(board.clone())));
    let origin = draw_ink(&mut h);
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPointer(ribbon::Pointer::Lasso));
    h.run();
    let outline = [vec2(110.0, 125.0), vec2(230.0, 125.0), vec2(230.0, 180.0), vec2(110.0, 180.0), vec2(110.0, 125.0)];
    pointer(&mut h, origin + outline[0], Some(true));
    for point in &outline[1..] {
        pointer(&mut h, origin + *point, None);
    }
    pointer(&mut h, origin + outline[0], Some(false));
    h.run();
    assert_eq!(h.state().held_ink_count(), 1);
    let blue = Rgb(0x18, 0x55, 0xc4);
    click_label(&mut h, "Colour");
    click_label(&mut h, &blue.hex());

    // 1) T2: PlatformEditAction::Copy (iOS native edit menu / Magic Keyboard copy:) copies held ink + PNG.
    board.put_text("");
    h.state_mut().apply_platform_edit_action(PlatformEditAction::Copy);
    h.run();
    let copied_xml = board.read_text();
    let (copied, flat) = svg::read(&copied_xml).expect("PlatformEditAction::Copy must write editable ink");
    assert_eq!(flat, 0);
    assert_eq!(copied.strokes.len(), 1);
    assert!(copied_xml.contains("nc:origin="), "cropped selection SVG must carry nc:origin");
    assert!(copied.view_x > 50.0 && copied.view_y > 50.0, "selection viewBox must be cropped, got ({}, {})", copied.view_x, copied.view_y);
    let (png, pw, ph) = board.read_ink_png().expect("D3: set_ink must also attach a rendered PNG");
    let decoded = image::load_from_memory(&png).expect("valid PNG").to_rgba8();
    assert_eq!(decoded.dimensions(), (pw, ph));
    assert!(
        decoded.pixels().any(|p| p.0[3] > 200 && p.0[0].abs_diff(blue.0) <= 4 && p.0[2].abs_diff(blue.2) <= 4),
        "clipboard PNG must contain the stroke's colour"
    );

    // 2) T8: Secondary-click page menu Copy copies held ink (not text-only fallback).
    board.put_text("stale");
    let outside = origin + vec2(450.0, 320.0);
    h.input_mut().events.push(egui::Event::PointerMoved(outside));
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: outside,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: outside,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run();
    assert!(nocturne_ui_egui::pagemenu::is_open(&h.ctx), "page menu must open on secondary click");
    // Trigger Act::Clipboard("copy") directly as the page menu row does.
    h.state_mut().ribbon_act_for_test(ribbon::Act::Clipboard("copy"));
    h.run();
    assert!(svg::is_ink(&board.read_text()), "page menu Copy must copy held ink");
    assert_eq!(h.state().held_ink_count(), 1);

    // 3) D4: Pill Duplicate duplicates without touching clipboard, and Cut copies then deletes.
    click_label(&mut h, "Duplicate");
    assert_eq!(h.state().ink_stroke_count(), 2, "Duplicate must add a second stroke");
    assert_eq!(h.state().held_ink_count(), 1);
    board.put_text("");
    click_label(&mut h, "Cut");
    assert!(svg::is_ink(&board.read_text()), "Cut must write held ink to clipboard");
    assert_eq!(h.state().ink_stroke_count(), 1, "Cut must remove the held stroke");
    assert_eq!(h.state().status(), "Cut", "Cut ink must report 'Cut' status, not 'Copied'");

    // 4) T2: PlatformEditAction::Cut cuts remaining held ink when selected.
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPaste);
    h.run();
    assert_eq!(h.state().held_ink_count(), 1);
    let before_cut = h.state().ink_stroke_count();
    board.put_text("");
    h.state_mut().apply_platform_edit_action(PlatformEditAction::Cut);
    h.run();
    assert!(svg::is_ink(&board.read_text()), "PlatformEditAction::Cut must copy held ink");
    assert_eq!(h.state().ink_stroke_count(), before_cut - 1, "PlatformEditAction::Cut must delete held ink");
}

#[test]
fn unavailable_clipboard_keeps_in_app_ink_copy_and_paste_working() {
    let (_tmp, _, app, _page) = make_ipad_app("android-unavailable-ink-clip");
    let mut h = harness(app.with_clipboard(Box::new(nocturne_ui_egui::clipboard::Unavailable)));
    let origin = draw_ink(&mut h);
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPointer(ribbon::Pointer::Lasso));
    h.run();
    let outline = [vec2(110.0, 125.0), vec2(230.0, 125.0), vec2(230.0, 180.0), vec2(110.0, 180.0), vec2(110.0, 125.0)];
    pointer(&mut h, origin + outline[0], Some(true));
    for point in &outline[1..] {
        pointer(&mut h, origin + *point, None);
    }
    pointer(&mut h, origin + outline[0], Some(false));
    h.run();
    assert_eq!(h.state().ink_stroke_count(), 1);

    h.state_mut().ribbon_act_for_test(ribbon::Act::InkCopySelection);
    h.run();
    assert!(!h.state().status_banner_showing(), "in-app ink fallback must not show an error: {:?}", h.state().status());
    assert_eq!(h.state().status(), "Copied", "in-app ink fallback must report Copied");
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPaste);
    h.run();
    assert_eq!(h.state().ink_stroke_count(), 2, "in-app ink paste must double the stroke count");
}

#[test]
fn paste_ink_reports_specific_reasons_for_non_editable_svg_and_full_page() {
    use nocturne_ink::{Dab, Drawing, Rgb, Stroke, Tool, svg};

    let board = support::clipboard::MemoryBoard::new();
    let (_tmp, _, app, page) = make_ipad_app("tablet-ink-paste-reasons");

    // Seed ink.svg with MAX_STROKES strokes so the page is full.
    let mut full = Drawing::new(800.0, 600.0);
    for i in 0..nocturne_ink::MAX_STROKES {
        let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 2.0);
        let x = (i % 200) as f32 * 3.0;
        let y = (i / 200) as f32 * 3.0;
        s.add(Dab::new(x, y, 1.0));
        s.add(Dab::new(x + 1.0, y, 1.0));
        full.strokes.push(s);
    }
    // Write a compact full ink file directly (nc:dabs only) so setup is instant.
    let mut xml =
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:nc=\"{}\" width=\"800\" height=\"600\" viewBox=\"0 0 800 600\">\n", svg::NS);
    for s in &full.strokes {
        xml.push_str(&format!(
            "  <path nc:tool=\"pen\" nc:width=\"2\" nc:dabs=\"{},{},1 {},{},1\" fill=\"#000000\"/>\n",
            s.dabs[0].x, s.dabs[0].y, s.dabs[1].x, s.dabs[1].y
        ));
    }
    xml.push_str("</svg>\n");
    std::fs::write(page.join("ink.svg"), &xml).expect("seed full ink.svg");

    let mut h = harness(app.with_clipboard(Box::new(board.clone())));
    // Reopen page so Pad loads the seeded ink.svg.
    let rel = page.strip_prefix(h.state().session().root()).expect("rel").to_string_lossy().replace('\\', "/");
    h.state_mut().open_path(&rel);
    h.run();
    assert_eq!(h.state().ink_stroke_count(), nocturne_ink::MAX_STROKES);

    // 1) Page-full refusal states the exact stroke count and cap.
    let mut one = Stroke::new(Tool::Pen, Rgb::BLACK, 3.0);
    one.add(Dab::new(10.0, 10.0, 1.0));
    one.add(Dab::new(40.0, 10.0, 1.0));
    board.put_text(&svg::write_selection(&[one]));
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPaste);
    h.run();
    assert!(h.state().status().contains("20000"), "page-full message must mention the 20000 limit, got: {:?}", h.state().status());

    // 2) Non-editable SVG (has xmlns:nc but a plain <path> with no nc:dabs) gives specific message.
    board.put_text(&format!("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:nc=\"{}\"><path d=\"M0 0 L10 10\"/></svg>", svg::NS));
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPaste);
    h.run();
    assert!(h.state().status().contains("not editable"), "non-editable SVG paste must say so specifically, got: {:?}", h.state().status());
}

#[test]
fn ocr_convert_pill_does_not_overlap_selection_actions_pill_near_top_or_bottom_edges() {
    let (_tmp, _, mut app, _page) = make_ipad_app("tablet-t10-ocr-pill-no-overlap");
    app.session_mut().settings.set(nocturne_engine::ocr::MATH_OCR_ENABLED_KEY, "true").expect("enable math ocr");
    app.session_mut().settings.set(nocturne_engine::ocr::HANDWRITING_OCR_ENABLED_KEY, "true").expect("enable handwriting ocr");
    let mut h = harness(app);

    let view = h.state().page_view_rect().expect("page view");
    // Exercise the free stretch of the top edge between the header and the minimap.
    let header = h.ctx.memory(|m| m.area_rect(egui::Id::unique("studio-header-pill"))).expect("header");
    let history = h.ctx.memory(|m| m.area_rect(egui::Id::unique("folio-actions"))).expect("history");
    let top_x = header.union(history).right() + 42.0;

    let draw_stroke = |h: &mut Harness<'_, NocturneApp>, x_screen: f32, y_screen: f32| {
        h.state_mut().ribbon_act_for_test(ribbon::Act::InkPen(0));
        h.run();
        let a = egui::pos2(x_screen, y_screen);
        let b = egui::pos2(x_screen + 80.0, y_screen + 8.0);
        pointer(h, a, Some(true));
        pointer(h, b, None);
        pointer(h, b, Some(false));
        h.run();
    };
    let lasso_around = |h: &mut Harness<'_, NocturneApp>, x_screen: f32, y_screen: f32| {
        h.state_mut().ribbon_act_for_test(ribbon::Act::InkPointer(ribbon::Pointer::Lasso));
        h.run();
        let pts = [
            egui::pos2(x_screen - 16.0, y_screen - 14.0),
            egui::pos2(x_screen + 96.0, y_screen - 14.0),
            egui::pos2(x_screen + 96.0, y_screen + 22.0),
            egui::pos2(x_screen - 16.0, y_screen + 22.0),
            egui::pos2(x_screen - 16.0, y_screen - 14.0),
        ];
        pointer(h, pts[0], Some(true));
        for &pt in &pts[1..] {
            pointer(h, pt, None);
        }
        pointer(h, pts[0], Some(false));
        h.run();
    };

    for (label, x_screen, y_screen) in [("top-edge", top_x, view.top() + 24.0), ("bottom-edge", view.left() + 30.0, view.bottom() - 44.0)] {
        draw_stroke(&mut h, x_screen, y_screen);
        lasso_around(&mut h, x_screen, y_screen);
        assert!(h.state().held_ink_count() >= 1, "{label}: stroke should be held");
        let sel_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("ink-selection-actions"))).expect("selection pill");
        let ocr_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("math-ocr-convert"))).expect("ocr convert pill");
        assert!(!sel_rect.intersects(ocr_rect), "{label}: selection pill {sel_rect:?} and OCR convert pill {ocr_rect:?} must not overlap");
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn a_page_open_on_the_receiving_device_follows_a_drive_move() {
    check_open_page_follows_drive_move(false);
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn an_open_page_follows_a_drive_move_when_a_later_download_fails() {
    check_open_page_follows_drive_move(true);
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn check_open_page_follows_drive_move(block_download: bool) {
    use nocturne_engine::{Output, Params, sync::DriveFile};
    let (tmp, _, mut app, page) = make_ipad_app("drive-open-page-move");
    let page_id = nocturne_store::tree::read_node(&page).expect("original page").id;
    let zip = tmp.path().join("Notebooks.zip");
    DriveFile::create(&zip, app.session().root()).expect("drive document");
    let config: Params = [("provider".into(), "google_drive".into()), ("sync_file".into(), zip.to_string_lossy().to_string())].into_iter().collect();
    app.session_mut().run("sync.configure", &config).expect("connect receiver");
    app.session_mut().run("sync.now", &Params::new()).expect("sync baseline");
    let mut sender = Session::new(&tmp.path().join("sender"), Settings::at(tmp.path().join("other/config.toml"))).expect("second device");
    sender.run("sync.configure", &config).expect("connect second device");
    sender.run("sync.now", &Params::new()).expect("receive baseline");
    let mut h = harness(app);
    let old = page.strip_prefix(h.state().session().root()).expect("page path");
    let section = nocturne_store::ops::create_notebook(sender.root(), "Travel", None, &sender.settings).expect("create notebook");
    let dest = nocturne_store::ops::create_node(&section, "Trips", nocturne_model::NodeKind::Section, None, &sender.settings).expect("section");
    let args = [("path".into(), old.to_string_lossy().into_owned()), ("to".into(), dest.to_string_lossy().into_owned())].into_iter().collect();
    let Output::Path(new) = sender.run("node.move", &args).expect("move page") else { panic!("missing new path") };
    let attachment = "assets/travel-log.txt";
    if block_download {
        std::fs::create_dir_all(new.join("assets")).expect("create attachment folder on the sender");
        std::fs::write(new.join(attachment), "Travel log from the sender").expect("add remote attachment");
        std::fs::create_dir_all(page.join(attachment)).expect("create a local directory in the download's way");
    }
    sender.run("sync.now", &Params::new()).expect("sync moved page");
    let ctx = h.ctx.clone();
    h.state_mut().sync_now(&ctx);
    if block_download {
        h.state_mut().set_body("Local edit made while the background sync is pending");
        assert!(h.state().is_dirty());
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let completed = |app: &NocturneApp| {
        if block_download { app.status().contains(attachment) } else { app.studio_notice().is_some_and(|s| s.contains("Google Drive")) }
    };
    while std::time::Instant::now() < deadline {
        h.step();
        if completed(h.state()) {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(completed(h.state()), "{}", h.state().status());
    assert!(!page.exists());
    let moved = h.state().session().root().join(new.strip_prefix(sender.root()).expect("relative move"));
    assert_eq!(nocturne_store::tree::read_node(&moved).expect("moved page").id, page_id);
    if block_download {
        assert!(moved.join(attachment).is_dir());
        assert!(nocturne_store::page::load_page(&moved).expect("saved page").body.contains("Local edit made while the background sync is pending"));
    }
    h.state_mut().set_body("Still editing on the iPad");
    h.state_mut().save_open_page();
    assert!(nocturne_store::page::load_page(&moved).expect("received").body.contains("Still editing on the iPad"));
    assert!(!page.exists(), "saving the open note must not recreate its old directory");
}

#[test]
fn page_menu_keeps_everyday_actions_in_view_and_separates_layout_controls() {
    for (os, size) in
        [(OperatingSystem::IOS, vec2(1180.0, 820.0)), (OperatingSystem::Android, vec2(390.0, 770.0)), (OperatingSystem::Windows, vec2(1024.0, 768.0))]
    {
        let (_tmp, _, app, page) = make_ipad_app("folio-switch-menu");
        let mut h = harness(app);
        h.ctx.set_os(os);
        h.set_size(size);
        h.run();
        click_label(&mut h, "More...");
        for label in ["Page", "View", "Recent pages", "Move page", "Deleted pages", "File", "Settings", "Cloud Sync…", "All commands"] {
            let rect = h.get_by_label(label).rect();
            assert!(h.ctx.content_rect().contains_rect(rect), "{os:?}: {label} offscreen {rect:?}");
            assert!(rect.width() >= 43.9 && rect.height() >= 43.9, "{os:?}: {label} too small {rect:?}");
        }
        assert!(h.query_by_label("Canvas layout").is_none());
        click_label(&mut h, "View");
        for label in ["File", "Settings", "Cloud Sync…", "All commands"] {
            let rect = h.get_by_label(label).rect();
            assert!(h.ctx.content_rect().contains_rect(rect), "{os:?}: {label} offscreen {rect:?}");
            assert!(rect.width() >= 43.9 && rect.height() >= 43.9, "{os:?}: {label} too small {rect:?}");
        }
        assert!(h.query_by_label("Move page").is_none());
        for label in ["Canvas layout", "Theme", "Tool settings"] {
            assert!(h.query_by_label(label).is_none(), "{label} has one home in the menu");
        }
        click_label(&mut h, "Page");
        click_label(&mut h, "Page colour and template");
        click_label(&mut h, "Canvas layout");
        click_label(&mut h, "Back");
        click_label(&mut h, "Canvas layout");
        click_label(&mut h, "Portrait pages");
        assert_eq!(nocturne_store::page::canvas_layout(&page).expect("stored layout"), nocturne_store::page::CanvasLayout::Portrait);
        click_label(&mut h, "More...");
        assert!(h.query_by_label("Recent pages").is_some());
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.query_by_label("Recent pages").is_none());
        assert!(h.state().ink_bounds().is_none());
    }
}

#[test]
fn compact_menu_keeps_the_footer_usable_and_omits_empty_source_tabs() {
    let (_tmp, _, app, _) = make_ipad_app("folio-menu-source");
    let mut h = harness(app);
    h.set_size(vec2(344., 440.));
    h.run();
    click_label(&mut h, "More...");
    let mut previous: Option<egui::Rect> = None;
    for label in ["File", "Cloud Sync…", "Settings", "All commands"] {
        let rect = h.get_by_label(label).rect();
        assert!(h.ctx.content_rect().contains_rect(rect), "{label} offscreen {rect:?}");
        assert!(rect.width() >= 44. && rect.height() >= 44.);
        if let Some(before) = previous {
            assert!(before.right() <= rect.left() + 0.1);
        }
        previous = Some(rect);
    }
    click_label(&mut h, "Settings");
    assert!(h.query_by_label("Search settings").is_some());
    h.key_press(egui::Key::Escape);
    h.run();
    h.set_size(vec2(1024., 768.));
    h.state_mut().ribbon_act_for_test(ribbon::Act::ToggleSource);
    h.run();
    click_label(&mut h, "More...");
    assert!(h.query_by_label("View").is_none());
    assert!(h.query_by_label("Page colour and template").is_none());
    assert!(h.query_by_label("Recent pages").is_some());
    click_label(&mut h, "Hide the page source");
    click_label(&mut h, "More...");
    assert!(h.query_by_label("View").is_some());
}

#[test]
fn explicit_paper_gives_rendered_titles_and_paragraphs_contrast_in_both_modes() {
    use egui::{Color32, Shape};
    use nocturne_model::PaperColor;
    use nocturne_ui_egui::theme::{Accent, Mode, Theme, contrast};
    let (temp, ctx, app, page) = make_ipad_app("paper-rendered-contrast");
    drop(app);
    let title = "Kepler orbits";
    let body = "The orbital period";
    nocturne_store::ops::set_title(&page, title).expect("title");
    nocturne_store::page::save_body(&page, body).expect("paragraph");
    let settings = Settings::at(temp.path().join("cfg/settings.toml"));
    let session = Session::new(&temp.path().join("notebooks"), settings).expect("reopen");
    let mut app = NocturneApp::new(session);
    app.open_path(&page.to_string_lossy());
    for (mode, accent, (r, g, b)) in [(Mode::Dark, Accent::Obsidian, (255, 249, 230)), (Mode::Light, Accent::Notion, (12, 14, 24))] {
        app.set_theme(Theme { mode, accent });
        app.ribbon_act_for_test(ribbon::Act::PageColour(Some(PaperColor::Rgb(r, g, b))));
        for _ in 0..4 {
            step_frame(&ctx, &mut app, Default::default());
        }
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1180., 820.))), ..Default::default() };
        let out = ctx.run_ui(input, |ui| app.show(ui));
        for phrase in [title, body] {
            let mut found = false;
            for shape in &out.shapes {
                let Shape::Text(text) = &shape.shape else { continue };
                if !text.galley.text().contains(phrase) {
                    continue;
                }
                for section in &text.galley.job.sections {
                    let fg = text.override_text_color.unwrap_or(section.format.color);
                    let fg = if fg == Color32::PLACEHOLDER { text.fallback_color } else { fg };
                    assert!(contrast(Color32::from_rgb(r, g, b), fg) >= 4.5, "{phrase}: {fg:?} on {mode:?}");
                    found = true;
                }
            }
            assert!(found, "missing {phrase} on {mode:?}");
        }
    }
}

#[test]
fn custom_paper_changes_only_on_apply_and_preserves_its_page_on_return() {
    let (_temp, _, app, page) = make_ipad_app("paper-rgb-popover");
    let mut h = harness(app);
    click_label(&mut h, "More...");
    click_label(&mut h, "Page colour and template");
    click_label(&mut h, "Black");
    assert_eq!(nocturne_store::page::appearance(&page).expect("black").1.as_deref(), Some("#000000"));
    click_label(&mut h, "Custom colour");
    let id = egui::Id::unique("paper-colour-picker").with("hex-input");
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.run_steps(3);
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::A,
            physical_key: Some(egui::Key::A),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
    }
    h.input_mut().events.push(egui::Event::Text("#E6F2FF".into()));
    h.run_steps(3);
    assert_eq!(nocturne_store::page::appearance(&page).expect("draft").1.as_deref(), Some("#000000"));
    click_label(&mut h, "Apply colour");
    assert_eq!(nocturne_store::page::appearance(&page).expect("applied").1.as_deref(), Some("#E6F2FF"));
}

fn choose_default_paper(h: &mut Harness<'_, NocturneApp>) {
    click_label(h, "More...");
    click_label(h, "Settings");
    click_label(h, "Default paper");
}

fn enter_default_hex(h: &mut Harness<'_, NocturneApp>, value: &str) {
    let id = egui::Id::unique("folio-paper-picker").with("hex-input");
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.run_steps(3);
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::A,
            physical_key: Some(egui::Key::A),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
    }
    h.input_mut().events.push(egui::Event::Text(value.into()));
    h.run_steps(4);
}

fn canvas_shows(h: &Harness<'_, NocturneApp>, colour: egui::Color32) -> bool {
    let center = h.ctx.content_rect().center();
    h.output().shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == colour && r.rect.contains(center) && r.rect.width() > 0.7 * h.ctx.content_rect().width()))
}

#[test]
fn device_paper_previews_cancels_and_survives_theme_and_page_switches() {
    use egui::Color32;
    use nocturne_model::PaperColor;
    use nocturne_ui_egui::theme::{Accent, Mode, Theme};
    let (temp, _, app, page) = make_ipad_app("paper-default");
    let file = nocturne_store::tree::page_file(&page).expect("page file").1;
    let original = std::fs::read(&file).expect("page bytes");
    let mut h = harness(app);
    let inherited = Color32::from_rgb(0x17, 0x29, 0x37);
    let global = || nocturne_engine::folio::default_paper(&Settings::at(temp.path().join("cfg/settings.toml")));
    choose_default_paper(&mut h);
    click_label(&mut h, "Custom colour");
    enter_default_hex(&mut h, "#172937");
    assert!(canvas_shows(&h, inherited));
    assert_eq!(global(), None);
    click_label(&mut h, "Follow theme");
    assert!(!canvas_shows(&h, inherited));
    click_label(&mut h, "Custom colour");
    assert!(canvas_shows(&h, inherited));
    click_label(&mut h, "Cancel");
    assert!(!canvas_shows(&h, inherited));
    click_label(&mut h, "Default paper");
    click_label(&mut h, "Custom colour");
    enter_default_hex(&mut h, "#not-rgb");
    click_label(&mut h, "Save");
    assert_eq!(global(), None);
    assert!(h.query_by_label("Follow theme").is_some());
    enter_default_hex(&mut h, "#172937");
    click_label(&mut h, "Save");
    assert_eq!(global(), Some(PaperColor::Rgb(0x17, 0x29, 0x37)));
    for (mode, accent) in [(Mode::Dark, Accent::Obsidian), (Mode::Light, Accent::Notion)] {
        h.state_mut().set_theme(Theme { mode, accent });
        h.run_steps(5);
        assert!(canvas_shows(&h, inherited));
        assert_eq!(h.state().theme(), Theme { mode, accent });
    }
    assert_eq!(std::fs::read(&file).expect("page unchanged"), original);
    drop(h);
    let settings = Settings::at(temp.path().join("cfg/settings.toml"));
    let session = Session::new(&temp.path().join("notebooks"), settings).expect("reopen");
    let other = nocturne_store::ops::create_node(
        page.parent().expect("section"),
        "Second",
        nocturne_model::NodeKind::Page,
        Some(nocturne_model::PageFormat::Html),
        &session.settings,
    )
    .expect("new page");
    let mut app = NocturneApp::new(session);
    app.open_path(&other.to_string_lossy());
    let mut h = harness(app);
    assert!(canvas_shows(&h, inherited));
    h.state_mut().ribbon_act_for_test(ribbon::Act::PageColour(Some(PaperColor::Rgb(245, 224, 177))));
    h.run_steps(5);
    assert!(canvas_shows(&h, Color32::from_rgb(245, 224, 177)));
    h.state_mut().open_path(&page.to_string_lossy());
    h.run_steps(6);
    assert!(canvas_shows(&h, inherited));
    h.state_mut().open_path(&other.to_string_lossy());
    h.run_steps(6);
    assert!(canvas_shows(&h, Color32::from_rgb(245, 224, 177)));
    click_label(&mut h, "More...");
    click_label(&mut h, "Page colour and template");
    click_label(&mut h, "Default paper");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(canvas_shows(&h, inherited));
    assert_eq!(nocturne_store::page::appearance(&other).expect("inherit").1, None);
    choose_default_paper(&mut h);
    click_label(&mut h, "Follow theme");
    click_label(&mut h, "Save");
    assert_eq!(global(), None);
    assert!(!canvas_shows(&h, inherited));
    assert_eq!(std::fs::read(&file).expect("original page"), original);
}

#[test]
fn default_paper_is_reachable_in_split_view_and_back_discards_the_preview() {
    let (_temp, _, app, _) = make_ipad_app("paper-narrow");
    let mut h = harness(app);
    h.set_size(vec2(375., 690.));
    h.run_steps(5);
    choose_default_paper(&mut h);
    for title in ["Follow theme", "Custom colour", "Save", "Cancel"] {
        let rect = h.get_by_label(title).rect();
        assert!(rect.height() >= 44. && h.ctx.content_rect().contains_rect(rect), "{title} {rect:?}");
    }
    click_label(&mut h, "Custom colour");
    enter_default_hex(&mut h, "#CEF2FF");
    let custom = egui::Color32::from_rgb(206, 242, 255);
    assert!(canvas_shows(&h, custom));
    assert!(h.state_mut().system_back());
    h.run_steps(5);
    assert!(h.query_by_label("Search settings").is_some());
    assert!(!canvas_shows(&h, custom));
    assert_eq!(nocturne_engine::folio::default_paper(&h.state().session().settings), None);
}
