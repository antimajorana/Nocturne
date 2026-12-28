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
    let mut app = NocturneApp::new(session(tmp));
    app.open_path(&page.to_string_lossy());
    let mut h = Harness::builder().with_size(size).with_accessibility_check(false).build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
    h.ctx.set_os(OperatingSystem::IOS);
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
