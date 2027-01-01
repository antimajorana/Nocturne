//! Tablet Studio's pencil case can be folded, opened and moved on every edge.

use std::path::{Path, PathBuf};

use egui::os::OperatingSystem;
use egui::{Event, Modifiers, PointerButton, Pos2, Rect, TouchDeviceId, TouchId, TouchPhase, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use nocturne_engine::{Session, ToolbarDock};
use nocturne_store::{Settings, testing::TempDir};
use nocturne_ui_egui::{NocturneApp, ribbon};

const OPEN: &str = "Open pencil case";
const CLOSE: &str = "Close pencil case";
const MOVE: &str = "Move the tool bar";
const MAP: &str = "Canvas minimap: tap or drag to move the view across the page";

type Studio = Harness<'static, NocturneApp>;

fn settings(tmp: &TempDir) -> Settings {
    Settings::at(tmp.path().join("cfg/settings.toml"))
}

fn session(tmp: &TempDir) -> Session {
    Session::new(&tmp.path().join("notebooks"), settings(tmp)).expect("session")
}

fn make_page(tmp: &TempDir) -> PathBuf {
    let settings = settings(tmp);
    settings.set("privacy_welcome_seen", "true").expect("welcome seen");
    settings.set_default_format(nocturne_model::PageFormat::Cmgfm).expect("cmgfm default");
    let mut session = session(tmp);
    session.run("notebook.create", &[("name".into(), "Field Notes".into())].into_iter().collect()).expect("create notebook");
    session.run("view.minimap", &[("mode".into(), "expanded".into())].into_iter().collect()).expect("show the map at every size");
    session.page_to_show("field-notes").expect("first page")
}

fn launch(tmp: &TempDir, page: &Path, size: Vec2) -> Studio {
    launch_with_step(tmp, page, size, None)
}

fn launch_with_step(tmp: &TempDir, page: &Path, size: Vec2, step_dt: Option<f32>) -> Studio {
    let mut app = NocturneApp::new(session(tmp));
    app.open_path(&page.to_string_lossy());
    let builder = Harness::builder().with_size(size).with_accessibility_check(false);
    let builder = if let Some(step_dt) = step_dt { builder.with_step_dt(step_dt) } else { builder };
    let mut h = builder.build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
    h.ctx.set_os(OperatingSystem::IOS);
    if step_dt.is_some() {
        h.ctx.all_styles_mut(|style| style.animation_time = egui::Style::default().animation_time);
    }
    h.run_steps(4);
    assert!(h.state().is_tablet_studio(&h.ctx));
    h
}

fn touch(h: &mut Studio, phase: TouchPhase, at: Pos2) {
    let events = &mut h.input_mut().events;
    events.push(Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase, pos: at, force: None });
    match phase {
        TouchPhase::Start => {
            events.push(Event::PointerMoved(at));
            events.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        }
        TouchPhase::Move => events.push(Event::PointerMoved(at)),
        TouchPhase::End => {
            events.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
            events.push(Event::PointerGone);
        }
        TouchPhase::Cancel => events.push(Event::PointerGone),
    }
    h.step();
}

fn tap(h: &mut Studio, label: &str) {
    let at = h.get_by_label(label).rect().center();
    touch(h, TouchPhase::Start, at);
    touch(h, TouchPhase::End, at);
    h.run_steps(4);
}

fn drag(h: &mut Studio, start: Pos2, end: Pos2) {
    touch(h, TouchPhase::Start, start);
    for part in [0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0] {
        touch(h, TouchPhase::Move, start.lerp(end, part));
    }
    touch(h, TouchPhase::End, end);
    h.run_steps(4);
}

fn canvas(h: &Studio) -> Rect {
    h.state().page_view_rect().expect("canvas")
}

fn target(h: &Studio, edge: ToolbarDock) -> Pos2 {
    let view = canvas(h);
    let center = view.center();
    match edge {
        ToolbarDock::Top => pos2(center.x, view.top() + 24.0),
        ToolbarDock::Bottom => pos2(center.x, view.bottom() - 24.0),
        ToolbarDock::Left => pos2(view.left() + 24.0, center.y),
        ToolbarDock::Right => pos2(view.right() - 24.0, center.y),
    }
}

fn dock(h: &Studio, edge: ToolbarDock, open: bool) {
    assert_eq!(h.state().session().studio_options().toolbar_dock, edge);
    let (absent, area_id, controls): (_, _, &[_]) =
        if open { (OPEN, "studio-apple-pencil-pill", &[CLOSE, MOVE]) } else { (CLOSE, "studio-pencil-minimized", &[OPEN]) };
    assert!(h.query_by_label(absent).is_none(), "{edge:?}: {absent} is hidden");
    let body = h.ctx.memory(|m| m.area_rect(egui::Id::unique(area_id))).expect("case area");
    let view = canvas(h);
    assert!(view.expand(0.5).contains_rect(body), "{edge:?}: case {body:?} must fit in the canvas {view:?}");
    let gap = match edge {
        ToolbarDock::Top => body.top() - view.top(),
        ToolbarDock::Bottom => view.bottom() - body.bottom(),
        ToolbarDock::Left => body.left() - view.left(),
        ToolbarDock::Right => view.right() - body.right(),
    };
    assert!((-0.5..=90.0).contains(&gap), "{edge:?}: case {body:?} must be near its edge in {view:?} (gap {gap})");

    let map = h.get_by_label(MAP).rect();
    assert!(!body.intersects(map), "{edge:?}: case {body:?} and map {map:?} must be separated");
    for label in controls {
        let control = h.get_by_label(label).rect();
        assert!(control.width() >= 44.0 && control.height() >= 44.0, "{edge:?}: {label} must have a 44-point target, got {control:?}");
        assert!(body.expand(0.5).contains_rect(control), "{edge:?}: {label} must fit inside the case, got {control:?} in {body:?}");
    }
    if !open {
        assert!(h.query_by_label(MOVE).is_none(), "{edge:?}: the open grip is hidden while folded");
    }
}

fn round_trip(size: Vec2) {
    let tmp = TempDir::new("pencil-edges");
    let page = make_page(&tmp);
    let mut h = launch(&tmp, &page, size);
    h.state_mut().set_finger_drawing(true);
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPen(0));
    h.run_steps(4);

    // Check that the touch path actually draws before exercising it against the chrome.
    let center = canvas(&h).center();
    drag(&mut h, center - vec2(30.0, 0.0), center + vec2(30.0, 15.0));
    assert_eq!(h.state().ink_stroke_count(), 1);
    let ink = h.state().ink_bounds().expect("the touch stroke bounds");
    let check_ink = |h: &Studio| {
        assert_eq!(h.state().ink_stroke_count(), 1, "moving and tapping the case must not add ink");
        let actual = h.state().ink_bounds().expect("the touch stroke remains");
        // The SVG serializer rounds coordinates before the drawing is reloaded.
        assert!(actual.into_iter().zip(ink).all(|(a, b)| (a - b).abs() <= 0.01), "stroke moved from {ink:?} to {actual:?}");
    };

    for edge in [ToolbarDock::Left, ToolbarDock::Top, ToolbarDock::Right, ToolbarDock::Bottom] {
        let launcher = h.get_by_label(OPEN).rect().center();
        let destination = target(&h, edge);
        drag(&mut h, launcher, destination);
        dock(&h, edge, false);
        check_ink(&h);

        tap(&mut h, OPEN);
        dock(&h, edge, true);
        tap(&mut h, CLOSE);
        dock(&h, edge, false);
        check_ink(&h);
    }

    // Save a folded case away from its default location and relaunch with the same local settings.
    let launcher = h.get_by_label(OPEN).rect().center();
    let destination = target(&h, ToolbarDock::Left);
    drag(&mut h, launcher, destination);
    dock(&h, ToolbarDock::Left, false);
    h.state_mut().save_open_page();
    drop(h);
    let mut h = launch(&tmp, &page, size);
    dock(&h, ToolbarDock::Left, false);
    check_ink(&h);

    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPen(0));
    h.run_steps(4);
    tap(&mut h, OPEN);
    for edge in [ToolbarDock::Bottom, ToolbarDock::Right, ToolbarDock::Top] {
        let grip = h.get_by_label(MOVE).rect().center();
        let destination = target(&h, edge);
        drag(&mut h, grip, destination);
        dock(&h, edge, true);
        check_ink(&h);
    }

    drop(h);
    let h = launch(&tmp, &page, size);
    dock(&h, ToolbarDock::Top, true);
    check_ink(&h);
}

#[test]
fn pencil_case_moves_folds_and_relaunches_on_ipad() {
    round_trip(vec2(1180.0, 820.0));
}

#[test]
fn pencil_case_moves_folds_and_relaunches_at_phone_width() {
    round_trip(vec2(390.0, 844.0));
}

#[test]
fn choosing_floating_in_tool_settings_clears_legacy_edges_and_survives_relaunch() {
    use nocturne_engine::folio::{Corner, DockEdge, FolioOptions};
    let tmp = TempDir::new("pencil-floating-after-docked");
    let page = make_page(&tmp);
    let mut setup = session(&tmp);
    let mut options = FolioOptions::default();
    options.layouts[0].pens = Some(DockEdge::Left);
    options.layouts[1].pens = Some(DockEdge::Right);
    options.layouts[2].pens = Some(DockEdge::Top);
    options.layouts[1].header = Some(Corner::BottomLeft);
    setup.run("ui.folio", &options.params()).expect("legacy layout profiles");
    setup.run("ui.toolbar_dock", &[("edge".into(), "right".into())].into_iter().collect()).expect("dock");
    // Simulate older installations with saved profile-specific edges.
    setup.run("ui.folio", &options.params()).expect("restore legacy overrides");
    settings(&tmp).set("left_handed", "true").expect("left handed");
    settings(&tmp).set("tablet_tools_minimized", "false").expect("expanded");
    drop(setup);

    let mut h = launch(&tmp, &page, vec2(1180.0, 820.0));
    assert!(h.state().session().has_docked_tools());
    tap(&mut h, "Tool settings");
    tap(&mut h, "Floating");
    assert!(!h.state().session().has_docked_tools());
    let saved = FolioOptions::load(&settings(&tmp));
    assert!(saved.layouts.iter().all(|layout| layout.pens.is_none()));
    assert_eq!(saved.layouts[1].header, Some(Corner::BottomLeft));
    assert!(h.state().session().studio_options().left_handed);
    assert_eq!(settings(&tmp).get("tablet_tools_minimized").as_deref(), Some("false"));
    tap(&mut h, "Close");
    assert!(h.query_by_label("More drawing tools").is_some(), "expanded floating case is visible");
    h.set_size(vec2(820.0, 1180.0));
    h.run_steps(5);
    assert!(h.query_by_label("More drawing tools").is_some(), "the portrait profile remains floating");
    drop(h);

    let h = launch(&tmp, &page, vec2(1180.0, 820.0));
    assert!(!h.state().session().has_docked_tools());
    assert!(h.state().session().studio_options().left_handed);
    assert!(h.query_by_label("More drawing tools").is_some(), "the expanded floating case survives restart");
}

#[test]
fn a_short_floating_tray_keeps_tools_reachable_and_shields_ink() {
    let tmp = TempDir::new("pencil-compact-floating");
    let page = make_page(&tmp);
    let mut h = launch_with_step(&tmp, &page, vec2(760.0, 280.0), Some(1.0 / 60.0));
    h.state_mut().set_finger_drawing(true);
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPen(0));
    h.run_steps(4);
    tap(&mut h, OPEN);
    h.run_steps(12);
    let case = h.ctx.memory(|m| m.area_rect(egui::Id::unique("studio-apple-pencil-pill"))).expect("floating tray");
    assert!(canvas(&h).contains_rect(case));
    assert!(case.width() > case.height() * 2.0, "short wide canvas uses a tray, got {case:?}");
    for label in ["Eraser", "Lasso\nSelect", "More drawing tools", CLOSE, MOVE] {
        let control = h.get_by_label(label).rect();
        assert!(control.width() >= 44.0 && control.height() >= 44.0, "{label} stays touch-sized in {control:?}");
        assert!(case.expand(0.5).contains_rect(control), "{label} stays inside the tray");
    }
    let first = format!("Pen 1, {}", h.state().pen_rack()[0].colour.hex());
    let second = format!("Pen 2, {}", h.state().pen_rack()[1].colour.hex());
    let first_slot = h.get_by_label(&first).rect();
    let second_slot = h.get_by_label(&second).rect();
    tap(&mut h, &second);
    assert_eq!(h.get_by_label(&first).rect(), first_slot, "switching pens leaves the neighboring target in place");
    assert_eq!(h.get_by_label(&second).rect(), second_slot, "switching pens leaves the selected target in place");
    assert!(h.query_by_label("More Colours").is_none());
    tap(&mut h, &second);
    let popup = h.ctx.memory(|m| m.area_rect(egui::Id::unique("studio-floating-pencils-popover"))).expect("active pen options");
    assert!(canvas(&h).contains_rect(popup));
    assert!(!case.intersects(popup), "options {popup:?} keep the tray {case:?} available");
    drag(&mut h, popup.center() - vec2(10.0, 5.0), popup.center() + vec2(10.0, 5.0));
    assert_eq!(h.state().ink_stroke_count(), 0, "a drag inside the options never reaches the page");
    tap(&mut h, CLOSE);
    let launcher = h.get_by_label(OPEN).rect();
    let folding = h.ctx.memory(|m| m.area_rect(egui::Id::unique("studio-pencil-minimized"))).expect("folding surface");
    assert!(folding.width() > launcher.width(), "the case is still folding at {folding:?}");
    let wing = pos2(folding.left() + 16.0, folding.center().y);
    assert!(!launcher.contains(wing));
    drag(&mut h, wing, wing + vec2(8.0, -8.0));
    assert_eq!(h.state().ink_stroke_count(), 0, "the visible fold surface shields ink until the gesture lifts");
    assert!(h.query_by_label(CLOSE).is_none());
    let at = canvas(&h).left_center() + vec2(38.0, 0.0);
    drag(&mut h, at, at + vec2(42.0, 4.0));
    assert_eq!(h.state().ink_stroke_count(), 1, "uncovered paper still accepts ink");

    let toggle = h.get_by_label(OPEN).rect().center();
    for _ in 0..2 {
        touch(&mut h, TouchPhase::Start, toggle);
        touch(&mut h, TouchPhase::End, toggle);
    }
    h.run_steps(12);
    assert!(h.query_by_label(OPEN).is_some(), "a second immediate tap reverses the opening case");
    assert_eq!(h.state().ink_stroke_count(), 1, "neither toggle creates ink");
}
