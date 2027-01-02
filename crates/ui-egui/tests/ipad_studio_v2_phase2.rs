//! iPad Studio UX v2, phase 2: an eraser that takes a whole stroke or only what is under it,
//! with a size of its own, and a pen that straightens its stroke when it is held still.
//!
//! Each test drives the real `NocturneApp`. Nothing is mocked.

use egui::accesskit::Role;
use egui::os::OperatingSystem;
use egui::{Key, Modifiers, Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use nocturne_engine::{EraserKind, Session};
use nocturne_ink::Rgb;
use nocturne_store::Settings;
use nocturne_store::testing::TempDir;
use nocturne_ui_egui::{NocturneApp, ribbon};
use std::path::PathBuf;

const SCREEN: egui::Vec2 = vec2(1180.0, 820.0);

fn frame_at(ctx: &egui::Context, app: &mut NocturneApp, time: f64, mut events: Vec<egui::Event>) {
    events.extend(app.take_events());
    let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)), time: Some(time), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| app.show(ui));
    out.textures_delta.clear();
}

fn session_with_page(tmp: &TempDir) -> (Session, PathBuf) {
    let settings = Settings::at(tmp.path().join("cfg/settings.toml"));
    settings.set("privacy_welcome_seen", "true").expect("welcome seen");
    settings.set_default_format(nocturne_model::PageFormat::Cmgfm).expect("cmgfm default");
    let mut session = Session::new(&tmp.path().join("notebooks"), settings).expect("session");
    session.run("notebook.create", &[("name".into(), "Field Notes".into())].into_iter().collect()).expect("create notebook");
    let page = session.page_to_show("field-notes").expect("first page");
    (session, page)
}

/// A window on an iPad with a page open, and a clock the test moves.
struct Desk {
    _tmp: TempDir,
    ctx: egui::Context,
    app: NocturneApp,
    now: f64,
}

impl Desk {
    fn new(name: &str) -> Self {
        let tmp = TempDir::new(name);
        let (session, page) = session_with_page(&tmp);
        let mut app = NocturneApp::new(session);
        app.open_path(&page.to_string_lossy());
        let ctx = egui::Context::default();
        ctx.set_os(OperatingSystem::IOS);
        let mut desk = Self { _tmp: tmp, ctx, app, now: 1.0 };
        desk.idle(3);
        desk
    }

    fn step(&mut self, dt: f64, events: Vec<egui::Event>) {
        self.now += dt;
        frame_at(&self.ctx, &mut self.app, self.now, events);
    }

    fn idle(&mut self, frames: usize) {
        for _ in 0..frames {
            self.step(0.02, Vec::new());
        }
    }

    fn run(&mut self, command: &str, params: &[(&str, &str)]) {
        let params = params.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect();
        self.app.session_mut().run(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
    }

    fn pick(&mut self, act: ribbon::Act) {
        self.app.ribbon_act_for_test(act);
        self.idle(2);
    }

    fn press(&mut self, at: Pos2) {
        self.step(0.02, vec![egui::Event::PointerMoved(at), button(true, at)]);
    }

    fn move_to(&mut self, dt: f64, at: Pos2) {
        self.step(dt, vec![egui::Event::PointerMoved(at)]);
    }

    fn lift(&mut self, at: Pos2) {
        self.step(0.02, vec![button(false, at)]);
        self.idle(3);
    }

    /// Press at the first point, pass through the rest, lift at the last.
    fn drag(&mut self, path: &[Pos2]) {
        self.press(path[0]);
        for at in &path[1..] {
            self.move_to(0.02, *at);
        }
        self.lift(path[path.len() - 1]);
    }

    /// A place on open paper, given from the page's top left corner.
    fn paper(&self, dx: f32, dy: f32) -> Pos2 {
        let page = self.app.page_rect().expect("page");
        pos2(page.min.x + dx, page.min.y + dy)
    }
}

fn button(pressed: bool, pos: Pos2) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
}

fn line(from: Pos2, to: Pos2, steps: usize) -> Vec<Pos2> {
    (0..=steps).map(|i| from.lerp(to, i as f32 / steps as f32)).collect()
}

/// Draws one long level stroke with the first pen and returns its two ends on the screen.
fn draw_a_long_stroke(desk: &mut Desk) -> (Pos2, Pos2) {
    desk.pick(ribbon::Act::InkPen(0));
    let (a, b) = (desk.paper(160.0, 300.0), desk.paper(460.0, 300.0));
    desk.drag(&line(a, b, 30));
    assert_eq!(desk.app.ink_stroke_count(), 1, "one stroke is on the page");
    (a, b)
}

// ---------------------------------------------------------------------------------------------
// 2A. Two erasers, and a size of the eraser's own.
// ---------------------------------------------------------------------------------------------

#[test]
fn the_object_eraser_takes_the_whole_stroke_it_crosses() {
    let mut desk = Desk::new("p2-object-eraser");
    let (a, b) = draw_a_long_stroke(&mut desk);
    assert_eq!(desk.app.session().ink_options().eraser_kind, EraserKind::Object, "the eraser takes whole strokes unless told otherwise");
    desk.pick(ribbon::Act::InkPointer(ribbon::Pointer::Erase));
    let mid = a.lerp(b, 0.5);
    desk.drag(&line(mid - vec2(0.0, 40.0), mid + vec2(0.0, 40.0), 10));
    assert_eq!(desk.app.ink_stroke_count(), 0, "crossing a stroke rubs all of it out");
}

#[test]
fn the_pixel_eraser_cuts_the_stroke_and_one_undo_puts_it_back() {
    let mut desk = Desk::new("p2-pixel-eraser");
    let (a, b) = draw_a_long_stroke(&mut desk);
    let whole = desk.app.ink_bounds().expect("ink");
    desk.run("ink.eraser_mode", &[("mode", "pixel")]);
    desk.pick(ribbon::Act::InkPointer(ribbon::Pointer::Erase));

    // One drag that crosses the stroke twice, a third and two thirds of the way along.
    let (first, second) = (a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0));
    let mut path = line(first - vec2(0.0, 40.0), first + vec2(0.0, 40.0), 10);
    path.extend(line(first + vec2(0.0, 40.0), second + vec2(0.0, 40.0), 10));
    path.extend(line(second + vec2(0.0, 40.0), second - vec2(0.0, 40.0), 10));
    desk.drag(&path);

    assert_eq!(desk.app.ink_stroke_count(), 3, "two cuts leave three pieces");
    let pieces = desk.app.ink_bounds().expect("ink is left");
    assert!((pieces[0] - whole[0]).abs() < 0.5 && (pieces[2] - whole[2]).abs() < 0.5, "both ends of the stroke are still there");
    let points: usize = desk.app.ink_dab_counts().iter().sum();
    assert!(points < 120, "the pieces are not swollen with points: {points}");

    desk.pick(ribbon::Act::Undo);
    assert_eq!(desk.app.ink_stroke_count(), 1, "the whole drag is one step to undo");
    assert_eq!(desk.app.ink_bounds().expect("ink"), whole);
}

#[test]
fn the_eraser_has_a_size_of_its_own() {
    let mut desk = Desk::new("p2-eraser-size");
    let (a, b) = draw_a_long_stroke(&mut desk);
    desk.pick(ribbon::Act::InkPointer(ribbon::Pointer::Erase));
    let beside = a.lerp(b, 0.5) + vec2(0.0, 14.0);

    // The small eraser, 6 points across, misses a stroke 14 points away.
    desk.drag(&[beside, beside + vec2(1.0, 0.0)]);
    assert_eq!(desk.app.ink_stroke_count(), 1, "the small eraser does not reach it");

    // The largest, 40 points across, reaches it from the same place. The pen is still a thin pen.
    desk.run("ink.eraser_width", &[("width", "xl")]);
    desk.drag(&[beside, beside + vec2(1.0, 0.0)]);
    assert_eq!(desk.app.ink_stroke_count(), 0, "the large eraser does");
}

// ---------------------------------------------------------------------------------------------
// 2B. Hold the pen still for two seconds to make the stroke straight.
// ---------------------------------------------------------------------------------------------

/// A hand-drawn line: nearly straight, with a wobble.
fn wobbly(from: Pos2, to: Pos2) -> Vec<Pos2> {
    line(from, to, 24).into_iter().enumerate().map(|(i, p)| p + vec2(0.0, if i % 2 == 0 { 1.5 } else { -1.5 })).collect()
}

fn draw_and_hold(desk: &mut Desk, path: &[Pos2], hold_secs: f64) {
    desk.press(path[0]);
    for at in &path[1..] {
        desk.move_to(0.02, *at);
    }
    let mut held = 0.0;
    while held < hold_secs {
        desk.step(0.1, Vec::new());
        held += 0.1;
    }
}

#[test]
fn a_pen_held_still_for_two_seconds_straightens_a_nearly_straight_stroke() {
    let mut desk = Desk::new("p2-straighten");
    desk.pick(ribbon::Act::InkPen(0));
    let (a, b) = (desk.paper(160.0, 300.0), desk.paper(360.0, 300.0));
    let path = wobbly(a, b);
    let end = path[path.len() - 1];

    draw_and_hold(&mut desk, &path, 1.5);
    desk.lift(end);
    assert!(desk.app.ink_dab_counts()[0] > 10, "lifted before two seconds, it stays as it was drawn");

    desk.pick(ribbon::Act::Undo);
    assert_eq!(desk.app.ink_stroke_count(), 0);
    draw_and_hold(&mut desk, &path, 2.2);
    // Still down: the end of the straight line follows the pen until it lifts.
    let new_end = end + vec2(30.0, 60.0);
    desk.move_to(0.05, end + vec2(15.0, 30.0));
    desk.move_to(0.05, new_end);
    desk.lift(new_end);
    assert_eq!(desk.app.ink_stroke_count(), 1);
    assert_eq!(desk.app.ink_dab_counts(), vec![2], "a straight stroke is its two ends");
    let [x0, y0, x1, y1] = desk.app.ink_bounds().expect("ink");
    assert!((y1 - y0) > (x1 - x0) * 0.2, "the line runs to where the pen was lifted, not where it paused: {x0},{y0} to {x1},{y1}");
}

#[test]
fn a_small_arrowhead_survives_the_hold_and_undo() {
    let mut desk = Desk::new("held-small-arrow");
    desk.pick(ribbon::Act::InkPen(0));
    let tip = desk.paper(300., 304.);
    let path = [tip - vec2(40., 0.), tip, tip + vec2(-4., 2.1), tip, tip + vec2(-4., -2.1)];
    draw_and_hold(&mut desk, &path, 2.4);
    desk.lift(path[4]);
    let cleaned = desk.app.ink_dab_counts();
    assert_eq!(cleaned.len(), 1);
    assert!(cleaned[0] > path.len(), "both barbs are part of the snapped arrow: {cleaned:?}");
    desk.pick(ribbon::Act::Undo);
    assert_eq!(desk.app.ink_dab_counts(), vec![path.len()], "undo restores the full freehand head");
}

#[test]
fn hold_a_rough_triangle_and_undo_just_the_correction() {
    let mut desk = Desk::new("held-triangle");
    desk.pick(ribbon::Act::InkPen(0));
    let vertices = [desk.paper(150., 330.), desk.paper(245., 205.), desk.paper(358., 324.), desk.paper(153., 331.)];
    let path: Vec<_> = vertices.windows(2).flat_map(|w| line(w[0], w[1], 14)).collect();
    draw_and_hold(&mut desk, &path, 2.4);
    desk.lift(vertices[3]);
    let cleaned = desk.app.ink_dab_counts();
    assert_eq!(cleaned.len(), 1);
    assert!(cleaned[0] > path.len(), "regular edges are resampled with pinned corners: {cleaned:?}");
    desk.pick(ribbon::Act::Undo);
    let original = desk.app.ink_dab_counts();
    assert_eq!(original.len(), 1);
    assert!(original[0] > 15 && original[0] < cleaned[0], "undo recovers the freehand outline");
    desk.pick(ribbon::Act::Undo);
    assert_eq!(desk.app.ink_stroke_count(), 0);
}

#[test]
fn a_pause_after_a_loop_does_not_flatten_it_and_the_setting_turns_straightening_off() {
    let mut desk = Desk::new("p2-straighten-guard");
    desk.pick(ribbon::Act::InkPen(0));
    // Most of a circle, 80 points across, ending 30 points from where it began.
    let centre = desk.paper(300.0, 320.0);
    let around: Vec<Pos2> = (0..=40)
        .map(|i| {
            let angle = 0.4 + (i as f32 / 40.0) * (std::f32::consts::TAU - 0.8);
            centre + vec2(angle.cos(), angle.sin()) * 40.0
        })
        .collect();
    let end = around[around.len() - 1];
    draw_and_hold(&mut desk, &around, 2.4);
    desk.lift(end);
    assert!(desk.app.ink_dab_counts()[0] > 10, "a letter or a loop is not a line, however long the pen rests");

    desk.pick(ribbon::Act::Undo);
    desk.run("ink.hold_to_straighten", &[("enabled", "false")]);
    let (a, b) = (desk.paper(160.0, 500.0), desk.paper(360.0, 500.0));
    let path = wobbly(a, b);
    draw_and_hold(&mut desk, &path, 2.4);
    desk.lift(path[path.len() - 1]);
    assert!(desk.app.ink_dab_counts()[0] > 10, "with the setting off the stroke is left as drawn");
}

// ---------------------------------------------------------------------------------------------
// Tool options in the floating pencil case.
// ---------------------------------------------------------------------------------------------

fn labelled(h: &Harness<'_, NocturneApp>, matches: impl Fn(&str) -> bool) -> Option<Rect> {
    let ppp = h.ctx.pixels_per_point();
    h.query_all(egui_kittest::kittest::by()).find_map(|node| {
        let label = node.accesskit_node().label()?;
        if !matches(label.trim()) {
            return None;
        }
        let b = node.accesskit_node().bounding_box()?;
        let rect = Rect::from_min_max(pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp), pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp));
        rect.is_positive().then_some(rect)
    })
}

fn click(h: &mut Harness<'_, NocturneApp>, at: Pos2) {
    h.input_mut().events.extend([egui::Event::PointerMoved(at), button(true, at)]);
    h.step();
    h.input_mut().events.extend([button(false, at)]);
    h.step();
    h.step();
    h.step();
}

fn label_rect(h: &Harness<'_, NocturneApp>, expected: &str) -> Option<Rect> {
    let ppp = h.ctx.pixels_per_point();
    h.query_all(egui_kittest::kittest::by()).find_map(|node| {
        let ak = node.accesskit_node();
        let text = ak.label().or_else(|| (ak.role() == Role::Label).then(|| ak.value()).flatten())?;
        if text.trim() != expected {
            return None;
        }
        let b = ak.bounding_box()?;
        let rect = Rect::from_min_max(pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp), pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp));
        rect.is_positive().then_some(rect)
    })
}

fn text_input_with_value(h: &Harness<'_, NocturneApp>, expected: &str) -> Option<Rect> {
    let ppp = h.ctx.pixels_per_point();
    h.query_all(egui_kittest::kittest::by()).find_map(|node| {
        let ak = node.accesskit_node();
        if ak.role() != Role::TextInput || ak.value().as_deref().map(str::trim) != Some(expected) {
            return None;
        }
        let b = ak.bounding_box()?;
        let rect = Rect::from_min_max(pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp), pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp));
        rect.is_positive().then_some(rect)
    })
}

#[test]
fn tapping_the_eraser_again_offers_object_or_pixel_and_a_size() {
    let tmp = TempDir::new("p2-eraser-popover");
    let (session, page) = session_with_page(&tmp);
    let mut app = NocturneApp::new(session);
    app.open_path(&page.to_string_lossy());
    let mut h = Harness::builder().with_size(SCREEN).with_accessibility_check(false).build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
    h.ctx.set_os(OperatingSystem::IOS);
    for _ in 0..4 {
        h.step();
    }
    let launcher = labelled(&h, |l| l == "Open pencil case").expect("floating pencil launcher");
    click(&mut h, launcher.center());
    assert_eq!(labelled(&h, |l| l == "Auto"), None, "eraser auto-return stays in the options");
    assert_eq!(labelled(&h, |l| l == "Auto-return to pen"), None, "auto-return stays inside the eraser popover");
    let eraser = labelled(&h, |l| l == "Eraser").expect("the eraser in the pencil case");
    click(&mut h, eraser.center());
    assert_eq!(labelled(&h, |l| l == "Pixel eraser"), None, "the first tap only picks the eraser up");
    assert_eq!(labelled(&h, |l| l == "Auto"), None, "picking the eraser keeps the options closed");
    assert_eq!(labelled(&h, |l| l == "Auto-return to pen"), None, "the first tap does not open the eraser popover");
    click(&mut h, eraser.center());
    let pixel = labelled(&h, |l| l == "Pixel eraser").expect("a second tap offers the pixel eraser");
    click(&mut h, pixel.center());
    assert_eq!(h.state().session().ink_options().eraser_kind, EraserKind::Pixel);
    let large = labelled(&h, |l| l == "Eraser size L").expect("and its sizes");
    click(&mut h, large.center());
    assert_eq!(h.state().session().ink_options().eraser_width, 24.0);
    let object = labelled(&h, |l| l == "Object eraser").expect("and the object eraser");
    click(&mut h, object.center());
    assert_eq!(h.state().session().ink_options().eraser_kind, EraserKind::Object);
    let auto_return = labelled(&h, |l| l == "Auto-return to pen").expect("auto-return toggle inside the eraser popover");
    click(&mut h, auto_return.center());
    assert_eq!(h.state().session().settings.get("eraser_auto_return").as_deref(), Some("true"));
    let auto_return = labelled(&h, |l| l == "Auto-return to pen").expect("auto-return stays open to toggle off");
    click(&mut h, auto_return.center());
    assert_eq!(h.state().session().settings.get("eraser_auto_return").as_deref(), Some("false"));
}

#[test]
fn tapping_an_active_pen_opens_rgb_picker_and_updates_nib_colour() {
    let tmp = TempDir::new("p2-pen-rgb-picker");
    let (session, page) = session_with_page(&tmp);
    let mut app = NocturneApp::new(session);
    app.open_path(&page.to_string_lossy());
    let mut h = Harness::builder().with_size(SCREEN).with_accessibility_check(false).build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
    h.ctx.set_os(OperatingSystem::IOS);
    for _ in 0..4 {
        h.step();
    }
    let launcher = labelled(&h, |l| l == "Open pencil case").expect("floating pencil launcher");
    click(&mut h, launcher.center());
    let initial = h.state().pen_rack()[0].colour;
    let pen_label = format!("Pen 1, {}", initial.hex());
    let pen = labelled(&h, |l| l == pen_label).expect("first rack pen in the pencil case");
    click(&mut h, pen.center());
    assert!(labelled(&h, |l| l == "More Colours").is_none(), "the first tap selects the pen");
    click(&mut h, pen.center());
    h.step();
    let more = labelled(&h, |l| l == "More Colours").expect("active pen popover offers More Colours");
    assert_eq!(label_rect(&h, "R"), None, "RGB picker starts collapsed until More Colours is tapped");
    click(&mut h, more.center());
    h.step();
    assert!(label_rect(&h, "R").is_some(), "More Colours reveals the R channel slider");
    assert!(label_rect(&h, "G").is_some(), "More Colours reveals the G channel slider");
    assert!(label_rect(&h, "B").is_some(), "More Colours reveals the B channel slider");

    let popup = h.ctx.memory(|m| m.area_rect(egui::Id::unique("studio-floating-pencils-popover"))).expect("pen options are open");
    let hex_box = text_input_with_value(&h, &initial.hex()).expect("hex input inside RGB picker");
    assert!(popup.shrink(8.0).contains(hex_box.center()), "opening More Colours brings the hex input into view");
    click(&mut h, hex_box.center());
    let key = |k, pressed, modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };
    h.input_mut().events.extend([
        key(Key::A, true, Modifiers::COMMAND),
        key(Key::A, false, Modifiers::COMMAND),
        key(Key::Backspace, true, Modifiers::NONE),
        key(Key::Backspace, false, Modifiers::NONE),
    ]);
    h.step();
    h.input_mut().events.push(egui::Event::Text("#1a9c7e".to_string()));
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(h.state().pen_rack()[0].colour, Rgb(0x1a, 0x9c, 0x7e), "custom RGB colour updates the active rack nib");
    let edited = labelled(&h, |l| l == "Pen 1, #1a9c7e").expect("first rack pen after changing its colour");
    assert_eq!(edited, pen, "editing a stock pen keeps its position in the case");
    assert!(labelled(&h, |l| l == "More Colours").is_some(), "setting a custom colour keeps the popover open");
    assert!(label_rect(&h, "R").is_some(), "setting a custom colour keeps the RGB picker open");
}

/// Small handwriting is short and low, and still not a line: a zigzag sixteen points wide and
/// twelve tall must come through a long rest as it was written.
#[test]
fn a_rest_after_small_handwriting_leaves_it_as_written() {
    let mut desk = Desk::new("p2-straighten-small");
    desk.pick(ribbon::Act::InkPen(0));
    let start = desk.paper(200.0, 300.0);
    let zigzag: Vec<Pos2> = (0..=8).map(|i| start + vec2(2.0 * i as f32, if i % 2 == 0 { 0.0 } else { 12.0 })).collect();
    draw_and_hold(&mut desk, &zigzag, 2.4);
    desk.lift(zigzag[zigzag.len() - 1]);
    assert!(desk.app.ink_dab_counts()[0] > 4, "a zigzag is not flattened: {:?}", desk.app.ink_dab_counts());
}

/// A real pen is never quite still. While it rests it goes on reporting small shifts and
/// changes of pressure; they are not part of the line, and must not stop it being made straight
/// nor decide how heavy it is.
#[test]
fn a_pen_that_trembles_while_it_rests_still_straightens_its_line() {
    let mut desk = Desk::new("p2-straighten-tremble");
    desk.pick(ribbon::Act::InkPen(0));
    let (a, b) = (desk.paper(160.0, 300.0), desk.paper(360.0, 300.0));
    let pen = |phase, pos, force| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(9), phase, pos, force: Some(force) };
    desk.step(0.02, vec![pen(egui::TouchPhase::Start, a, 0.8), egui::Event::PointerMoved(a), button(true, a)]);
    for at in line(a, b, 20).into_iter().skip(1) {
        desk.step(0.02, vec![pen(egui::TouchPhase::Move, at, 0.8), egui::Event::PointerMoved(at)]);
    }
    // 2.4 seconds of rest: the tip wanders 0.4 of a point and the pressure flutters low.
    for i in 0..24 {
        let at = b + vec2(if i % 2 == 0 { 0.4 } else { -0.4 }, if i % 3 == 0 { 0.4 } else { 0.0 });
        let force = if i % 2 == 0 { 0.2 } else { 0.3 };
        desk.step(0.1, vec![pen(egui::TouchPhase::Move, at, force), egui::Event::PointerMoved(at)]);
    }
    desk.step(0.02, vec![pen(egui::TouchPhase::End, b, 0.0), button(false, b), egui::Event::PointerGone]);
    desk.idle(3);
    assert_eq!(desk.app.ink_dab_counts(), vec![2], "the line is made straight for all the trembling");
    assert!(
        (desk.app.ink_pressures()[0] - 0.8).abs() < 0.05,
        "at the pressure it was drawn with, not the resting one: {:?}",
        desk.app.ink_pressures()
    );
}

/// The same round handle opens exact commands on tap and previews a rotation on drag.
#[test]
fn drag_turn_previews_then_commits_the_lasso_once_and_tap_can_flip_it() {
    use nocturne_ink::{Dab, Drawing, Stroke, Tool, svg};
    let tmp = TempDir::new("held-turn-drag");
    let (session, page) = session_with_page(&tmp);
    let mut drawing = Drawing::new(820., 1100.);
    for y in [225., 275., 485.] {
        let mut stroke = Stroke::new(Tool::Pen, Rgb::BLACK, 3.);
        stroke.add(Dab::new(150., y, 1.));
        stroke.add(Dab::new(350., y, 1.));
        drawing.add(stroke);
    }
    let file = page.join("ink.svg");
    std::fs::write(&file, svg::write(&drawing, svg::Flavour::Editable)).expect("fixture");
    let mut app = NocturneApp::new(session);
    app.open_path(&page.to_string_lossy());
    app.ribbon_act_for_test(ribbon::Act::InkPointer(ribbon::Pointer::Lasso));
    let mut h = Harness::builder().with_size(SCREEN).with_accessibility_check(false).build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
    h.ctx.set_os(OperatingSystem::IOS);
    h.run_steps(6);
    let origin = h.state().editor_origin().expect("page origin");
    let start = origin + vec2(120., 195.);
    h.hover_at(start);
    h.drag_at(start);
    h.step();
    for at in [vec2(380., 195.), vec2(380., 305.), vec2(120., 305.), vec2(120., 195.)] {
        h.hover_at(origin + at);
        h.step();
    }
    h.drop_at(start);
    h.run_steps(6);
    assert_eq!(h.state().held_ink_count(), 2);
    let handle = h.get_by_label("Rotate selection").rect();
    let pivot = origin + vec2(250., 250.);
    assert!(handle.bottom() < pivot.y - 25. && handle.width() >= 44.);
    let end = pivot + vec2(pivot.y - handle.center().y, 0.);
    let original_bounds = h.state().ink_bounds();
    h.hover_at(handle.center());
    h.drag_at(handle.center());
    h.step();
    h.hover_at(pivot + vec2(60., -60.));
    h.step();
    h.hover_at(end);
    h.run_steps(3);
    assert_eq!(h.state().ink_bounds(), original_bounds, "preview leaves the page alone");
    h.drop_at(end);
    h.run_steps(5);
    h.state_mut().save_page_now();
    let read = || svg::read(&std::fs::read_to_string(&file).expect("ink")).expect("editable").0;
    let mut expected = drawing.clone();
    assert!(nocturne_ink::pick::rotate(&mut expected, &[0, 1], 90));
    assert_eq!(read().strokes, expected.strokes);
    h.get_by_label("Rotate selection").click();
    h.run_steps(5);
    h.get_by_label("Flip Vertical").click();
    h.run_steps(5);
    h.state_mut().save_page_now();
    let rotated = expected.strokes.clone();
    assert!(nocturne_ink::pick::flip(&mut expected, &[0, 1], false));
    assert_eq!(read().strokes, expected.strokes);
    let flipped = expected.strokes.clone();
    h.get_by_label("Arrange ink").click();
    h.run_steps(5);
    assert!(h.query_by_label("Distribute horizontally").is_none());
    assert!(h.get_by_label("Align left").rect().height() >= 44.);
    h.get_by_label("Bring to front").click();
    h.run_steps(5);
    h.state_mut().save_page_now();
    assert_eq!(h.state().held_ink_count(), 2);
    assert_eq!(read().strokes, [2, 0, 1].map(|i| flipped[i].clone()));
    let reordered = read().strokes;
    h.get_by_label("Arrange ink").click();
    h.run_steps(5);
    h.get_by_label("Group ink").click();
    h.run_steps(5);
    h.state_mut().save_page_now();
    let grouped = read().strokes;
    assert_ne!(grouped[1].group, 0);
    assert_eq!(grouped[1].group, grouped[2].group);
    h.get_by_label("Arrange ink").click();
    h.run_steps(5);
    assert!(h.query_by_label("Align left").is_none());
    assert!(h.query_by_label("Ungroup ink").is_some());
    h.get_by_label("Lock ink").click();
    h.run_steps(5);
    h.state_mut().save_page_now();
    let locked = read().strokes;
    assert!(locked[1].locked && locked[2].locked);
    assert!(h.query_by_label("Rotate selection").is_none());
    h.get_by_label("Unlock ink").click();
    h.run_steps(5);
    h.state_mut().save_page_now();
    assert_eq!(read().strokes, grouped);
    for strokes in [locked, grouped, reordered, flipped, rotated, drawing.strokes] {
        h.state_mut().ribbon_act_for_test(ribbon::Act::Undo);
        h.run_steps(3);
        h.state_mut().save_page_now();
        assert_eq!(read().strokes, strokes);
    }
}
