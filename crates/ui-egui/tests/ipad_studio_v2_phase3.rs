//! iPad Studio UX v2, phase 3: a floating pencil case on any edge, its configurable tools,
//! and a borderless page under a floating header.
//!
//! Each test drives the real `NocturneApp`. Nothing is mocked.

use egui::os::OperatingSystem;
use egui::{Event, Pos2, Rect, TouchDeviceId, TouchId, TouchPhase, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use nocturne_engine::folio::{DockEdge, FolioOptions, WorkspaceLayout};
use nocturne_engine::{Session, ToolbarDock};
use nocturne_store::Settings;
use nocturne_store::testing::TempDir;
use nocturne_ui_egui::NocturneApp;
use nocturne_ui_egui::ribbon::Act;
use nocturne_ui_egui::tablet_chrome::nearest_dock;

const SCREEN: egui::Vec2 = vec2(1180.0, 820.0);
const GRIP: &str = "Move pencil case";
const MORE: &str = "More drawing tools";
const CASE: &str = "studio-apple-pencil-pill";
const POPOVER: &str = "studio-floating-pencils-popover";

fn studio(name: &str) -> (TempDir, Harness<'static, NocturneApp>) {
    studio_with_folio(name, FolioOptions::default())
}

fn studio_with_folio(name: &str, options: FolioOptions) -> (TempDir, Harness<'static, NocturneApp>) {
    let tmp = TempDir::new(name);
    let settings = Settings::at(tmp.path().join("cfg/settings.toml"));
    settings.set("privacy_welcome_seen", "true").expect("welcome seen");
    settings.set_default_format(nocturne_model::PageFormat::Cmgfm).expect("cmgfm default");
    let mut session = Session::new(&tmp.path().join("notebooks"), settings).expect("session");
    session.run("notebook.create", &[("name".into(), "Field Notes".into())].into_iter().collect()).expect("create notebook");
    session.run("ui.folio", &options.params()).expect("set the header shortcuts");
    let page = session.page_to_show("field-notes").expect("first page");
    let mut app = NocturneApp::new(session);
    app.open_path(&page.to_string_lossy());
    let mut h = Harness::builder().with_size(SCREEN).with_accessibility_check(false).build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
    h.ctx.set_os(OperatingSystem::IOS);
    steps(&mut h, 4);
    assert!(h.state().is_tablet_studio(&h.ctx));
    (tmp, h)
}

fn steps(h: &mut Harness<'_, NocturneApp>, count: usize) {
    for _ in 0..count {
        h.step();
    }
}

fn run(h: &mut Harness<'_, NocturneApp>, command: &str, params: &[(&str, &str)]) {
    let params = params.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect();
    h.state_mut().session_mut().run(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
    steps(h, 3);
}

/// The place of the first thing on the screen whose name matches. A name's line breaks count
/// as spaces.
fn labelled(h: &Harness<'_, NocturneApp>, matches: impl Fn(&str) -> bool) -> Option<Rect> {
    let ppp = h.ctx.pixels_per_point();
    h.query_all(egui_kittest::kittest::by()).find_map(|node| {
        let label = node.accesskit_node().label()?.replace('\n', " ");
        if !matches(label.trim()) {
            return None;
        }
        let b = node.accesskit_node().bounding_box()?;
        let rect = Rect::from_min_max(pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp), pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp));
        rect.is_positive().then_some(rect)
    })
}

fn named(h: &Harness<'_, NocturneApp>, name: &str) -> Option<Rect> {
    labelled(h, |l| l.eq_ignore_ascii_case(name))
}

fn button(pressed: bool, pos: Pos2) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
}

fn click(h: &mut Harness<'_, NocturneApp>, at: Pos2) {
    h.input_mut().events.extend([egui::Event::PointerMoved(at), button(true, at)]);
    h.step();
    h.input_mut().events.extend([button(false, at)]);
    steps(h, 3);
}

fn area(h: &Harness<'_, NocturneApp>, id: &str) -> Option<Rect> {
    let id = egui::Id::unique(id);
    h.ctx.memory(|m| m.areas().visible_layer_ids().iter().any(|layer| layer.id == id).then(|| m.area_rect(id)).flatten())
}

fn tool_bar(h: &Harness<'_, NocturneApp>) -> Rect {
    area(h, CASE).expect("the floating pencil case is on the page")
}

fn click_named(h: &mut Harness<'_, NocturneApp>, label: &str) {
    let at = named(h, label).unwrap_or_else(|| panic!("expected {label}")).center();
    click(h, at);
}

fn open_case(h: &mut Harness<'_, NocturneApp>) {
    if let Some(launcher) = named(h, "Open pencil case") {
        click(h, launcher.center());
    }
    assert!(area(h, CASE).is_some(), "the case expands");
    assert!(area(h, "studio-pencil-minimized").is_none(), "there is one pencil surface");
}

fn open_more_tools(h: &mut Harness<'_, NocturneApp>) -> Rect {
    open_case(h);
    if !area(h, POPOVER).is_some_and(|rect| any_in(h, "Tool settings", rect)) {
        click_named(h, MORE);
    }
    area(h, POPOVER).expect("the More drawing tools panel opens")
}

fn open_placement(h: &mut Harness<'_, NocturneApp>) {
    open_case(h);
    click_named(h, GRIP);
    assert!(named(h, "Landscape").is_some(), "the grip opens Workspace layout");
    assert!(area(h, "studio-tool-settings").is_none());
}

fn edge_gap(bar: Rect, view: Rect, edge: ToolbarDock) -> f32 {
    match edge {
        ToolbarDock::Bottom => view.bottom() - bar.bottom(),
        ToolbarDock::Top => bar.top() - view.top(),
        ToolbarDock::Left => bar.left() - view.left(),
        ToolbarDock::Right => view.right() - bar.right(),
    }
}

fn draw_history_sample(h: &mut Harness<'_, NocturneApp>) {
    h.state_mut().set_finger_drawing(true);
    h.state_mut().ribbon_act_for_test(Act::InkPen(0));
    steps(h, 4);
    let center = h.state().page_view_rect().expect("canvas").center();
    for (number, y) in [0.0, 40.0].into_iter().enumerate() {
        let touch = |phase, pos| Event::Touch { device_id: TouchDeviceId(1), id: TouchId(number as u64 + 1), phase, pos, force: None };
        let start = center + vec2(-30.0, y);
        h.input_mut().events.extend([touch(TouchPhase::Start, start), Event::PointerMoved(start), button(true, start)]);
        h.step();
        for x in [-15.0, 0.0, 15.0, 30.0] {
            let at = center + vec2(x, y + x / 4.0);
            h.input_mut().events.extend([touch(TouchPhase::Move, at), Event::PointerMoved(at)]);
            h.step();
        }
        let end = center + vec2(30.0, y + 7.5);
        h.input_mut().events.extend([touch(TouchPhase::End, end), button(false, end), Event::PointerGone]);
        steps(h, 4);
    }
    assert_eq!(h.state().ink_stroke_count(), 2);
}

// ---------------------------------------------------------------------------------------------
// 3A. The floating pencil case on any edge.
// ---------------------------------------------------------------------------------------------

#[test]
fn the_floating_case_runs_along_each_edge_and_keeps_history_in_one_place() {
    let (_tmp, mut h) = studio("p3-dock-edges");
    for dock in ToolbarDock::ALL {
        run(&mut h, "ui.toolbar_dock", &[("edge", dock.id())]);
        open_case(&mut h);
        let bar = tool_bar(&h);
        let view = h.state().page_view_rect().expect("the page view");
        assert!(Rect::from_min_size(Pos2::ZERO, SCREEN).contains_rect(bar), "{dock:?}: the case is on screen: {bar:?}");
        let gap = edge_gap(bar, view, dock);
        assert!((0.0..=80.0).contains(&gap), "{dock:?}: the case is {gap} points from its edge ({bar:?} in {view:?})");
        if dock.is_vertical() {
            assert!(bar.height() > bar.width() * 2.0, "{dock:?}: the sleeve runs down the page: {bar:?}");
        } else {
            assert!(bar.width() > bar.height() * 2.0, "{dock:?}: the tray runs across the page: {bar:?}");
        }
        for label in ["Undo", "Redo", "Eraser", "Lasso select", "Insert on page", MORE, GRIP, "Close pencil case"] {
            let target = named(&h, label).unwrap_or_else(|| panic!("{dock:?}: missing {label}"));
            assert!(bar.expand(1.0).contains_rect(target), "{dock:?}: {label} is inside the case");
            assert!(target.width() >= 44.0 && target.height() >= 44.0, "{dock:?}: {label} has a 44-point hit target");
        }
        let header = area(&h, "studio-header-pill").expect("the header is visible");
        for label in ["Undo", "Redo"] {
            assert!(!any_in(&h, label, header), "{dock:?}: {label} appears only in the open case");
            assert!(!area(&h, "folio-actions").is_some_and(|actions| any_in(&h, label, actions)));
        }
        assert!(!any_in(&h, "Text", bar) && !any_in(&h, "Shapes", bar));
        if !dock.is_vertical() {
            let grip = named(&h, GRIP).expect("case grip");
            let more = named(&h, MORE).expect("more drawing tools");
            assert!((grip.center().y - more.center().y).abs() <= 1.0, "{dock:?}: tray controls share a baseline");
        }

        let popup = open_more_tools(&mut h);
        assert!(!popup.intersects(bar), "{dock:?}: More leaves the case accessible");
        for label in ["Text", "Shapes", "Tool settings"] {
            assert!(any_in(&h, label, popup), "{dock:?}: {label} is available in More drawing tools");
        }
        for label in ["Undo", "Redo", "Eraser", "Lasso select"] {
            assert!(!any_in(&h, label, popup), "{dock:?}: {label} has no duplicate in More");
        }
        click_named(&mut h, "Shapes");
        let picker = area(&h, POPOVER).expect("the Shapes panel opens");
        for shape in nocturne_ink::shapes::Shape::ALL {
            assert!(any_in(&h, shape.label(), picker), "{dock:?}: {shape:?} is reachable in the Shapes panel");
        }
        open_more_tools(&mut h);
        click_named(&mut h, "Text");
        assert_eq!(h.state().inspect(&h.ctx)["ink"]["pointer"], "write");
        assert!(area(&h, POPOVER).is_none());
    }
}

#[test]
fn the_page_menu_supplies_history_when_it_hides_the_open_case() {
    let (_tmp, mut h) = studio("p3-page-menu-hidden-history");
    open_case(&mut h);
    draw_history_sample(&mut h);
    assert!(any_in(&h, "Undo", tool_bar(&h)));
    for roster in ["history", "-history"] {
        run(&mut h, "ink.configure_tools", &[("tools", roster)]);
        assert_eq!(named(&h, "Undo").is_some(), roster == "history");
        click_named(&mut h, "More...");
        assert!(area(&h, CASE).is_none(), "the canvas menu takes over from the pencil case");
        assert_eq!(h.query_all_by_label("Undo").count(), 1, "{roster}: Undo is reachable in the page menu");
        assert_eq!(h.query_all_by_label("Redo").count(), 1, "{roster}: Redo is reachable in the page menu");
        click_named(&mut h, "Undo");
        assert_eq!(h.state().ink_stroke_count(), 1);
        click_named(&mut h, "More...");
        click_named(&mut h, "Redo");
        assert_eq!(h.state().ink_stroke_count(), 2);
    }
}

#[test]
fn the_page_menu_supplies_only_history_missing_from_the_header() {
    let (_tmp, mut h) = studio_with_folio("p3-page-menu-single-history-pin", FolioOptions { quick_redo: false, ..Default::default() });
    open_case(&mut h);
    draw_history_sample(&mut h);
    click_named(&mut h, "Close pencil case");
    let actions = area(&h, "folio-actions").expect("pinned header shortcuts beside the folded case");
    assert!(any_in(&h, "Undo", actions));
    assert!(named(&h, "Redo").is_none());
    click_named(&mut h, "Undo");
    assert_eq!(h.state().ink_stroke_count(), 1);
    click_named(&mut h, "More...");
    assert_eq!(h.query_all_by_label("Undo").count(), 1, "the pinned Undo stays in the header");
    assert!(any_in(&h, "Undo", actions));
    assert_eq!(h.query_all_by_label("Redo").count(), 1, "the page menu supplies the unpinned Redo");
    assert!(!any_in(&h, "Redo", actions));
    click_named(&mut h, "Redo");
    assert_eq!(h.state().ink_stroke_count(), 2);
}

#[test]
fn the_minimap_is_top_right_and_keeps_clear_of_the_tool_bar() {
    let (_tmp, mut h) = studio("p3-minimap");
    let expanded = area(&h, "infinite-canvas-minimap").expect("visible on a new tablet page");
    assert!(expanded.width() > 160.0 && expanded.height() > 108.0);
    h.state_mut().ribbon_act_for_test(nocturne_ui_egui::ribbon::Act::ToggleMinimap);
    steps(&mut h, 4);
    assert!(named(&h, "Map · Fit All Content").is_none());
    h.state_mut().ribbon_act_for_test(nocturne_ui_egui::ribbon::Act::ToggleMinimap);
    steps(&mut h, 4);
    let view = h.state().page_view_rect().expect("the page view");
    for dock in ToolbarDock::ALL {
        run(&mut h, "ui.toolbar_dock", &[("edge", dock.id())]);
        open_case(&mut h);
        let (map, bar) = (area(&h, "infinite-canvas-minimap").expect("the minimap"), tool_bar(&h));
        assert!(map.center().x > view.center().x && map.center().y < view.center().y, "{dock:?}: the minimap is top right: {map:?} in {view:?}");
        assert!(!map.intersects(bar), "{dock:?}: the minimap {map:?} does not lie under the tool bar {bar:?}");
    }
}

#[test]
fn a_bar_let_go_near_an_edge_lands_on_that_edge() {
    let view = Rect::from_min_max(pos2(100.0, 50.0), pos2(1100.0, 800.0));
    assert_eq!(nearest_dock(view, pos2(600.0, 780.0)), ToolbarDock::Bottom);
    assert_eq!(nearest_dock(view, pos2(600.0, 70.0)), ToolbarDock::Top);
    assert_eq!(nearest_dock(view, pos2(130.0, 400.0)), ToolbarDock::Left);
    assert_eq!(nearest_dock(view, pos2(1080.0, 400.0)), ToolbarDock::Right);
    assert_eq!(nearest_dock(view, pos2(-500.0, 400.0)), ToolbarDock::Left, "past the edge is still that edge");

    let (_tmp, mut h) = studio("p3-dock-drag");
    run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
    let view = h.state().page_view_rect().expect("the page view");
    open_case(&mut h);
    let grip = named(&h, GRIP).expect("the case has a grip").center();
    let target = pos2(view.min.x + 30.0, view.center().y);
    h.input_mut().events.extend([egui::Event::PointerMoved(grip), button(true, grip)]);
    h.step();
    for i in 1..=8 {
        h.input_mut().events.push(egui::Event::PointerMoved(grip.lerp(target, i as f32 / 8.0)));
        h.step();
    }
    assert_eq!(h.state().session().studio_options().toolbar_dock, ToolbarDock::Bottom, "nothing moves until the bar is let go");
    h.input_mut().events.push(button(false, target));
    steps(&mut h, 3);
    assert_eq!(h.state().session().studio_options().toolbar_dock, ToolbarDock::Left, "dragged to the left edge, it stays there");
    assert!(tool_bar(&h).height() > tool_bar(&h).width() * 2.0);
}

#[test]
fn the_case_carries_the_shortcuts_chosen_for_it_in_order() {
    let (_tmp, mut h) = studio("p3-roster");
    run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
    open_case(&mut h);
    let x_of = |h: &Harness<'_, NocturneApp>, name: &str| named(h, name).map(|r| r.center().x);
    let (eraser, lasso) = (x_of(&h, "Eraser").expect("eraser"), x_of(&h, "Lasso select").expect("lasso"));
    assert!(eraser < lasso, "the eraser comes before the lasso on a fresh case");
    assert!(x_of(&h, "Shapes").is_none(), "Shapes starts in More drawing tools");

    run(&mut h, "ink.configure_tools", &[("tools", "shapes,-lasso,-history")]);
    assert!(x_of(&h, "Lasso select").is_none(), "a hidden tool leaves the case");
    assert!(!any_in(&h, "Undo", tool_bar(&h)), "hidden history leaves the case");
    let (shapes, eraser) = (x_of(&h, "Shapes").expect("promoted Shapes"), x_of(&h, "Eraser").expect("eraser"));
    assert!(shapes < eraser, "the shapes were put first");
    let more = open_more_tools(&mut h);
    assert!(any_in(&h, "Tool settings", more), "the way to Tool Settings is always there");
    assert!(!any_in(&h, "Shapes", more) && !any_in(&h, "Lasso select", more));
}

// ---------------------------------------------------------------------------------------------
// 3B. Tool Settings.
// ---------------------------------------------------------------------------------------------

fn open_tool_settings(h: &mut Harness<'_, NocturneApp>) {
    let popup = open_more_tools(h);
    assert!(any_in(h, "Tool settings", popup), "More drawing tools contains Tool Settings");
    assert!(!any_in(h, "Draw with finger", popup), "the drawing preference belongs in Tool settings");
    click_named(h, "Tool settings");
    assert!(area(h, "studio-tool-settings").is_some(), "More drawing tools opens Tool Settings");
}

#[test]
fn tool_settings_holds_the_drawing_switches_and_eraser_choices() {
    let (_tmp, mut h) = studio("p3-settings-switches");
    assert_eq!(named(&h, "Draw with finger"), None, "the switch is not out on the page");
    open_tool_settings(&mut h);
    click_named(&mut h, "Draw with finger");
    assert!(h.state().is_finger_drawing());
    assert!(h.state().session().ink_options().hold_to_straighten);
    click_named(&mut h, "Hold 2 seconds to snap a shape");
    assert!(!h.state().session().ink_options().hold_to_straighten);
    click_named(&mut h, "Pixel eraser");
    assert_eq!(h.state().session().ink_options().eraser_kind, nocturne_engine::EraserKind::Pixel);
    assert!(area(&h, "studio-tool-settings").is_some(), "the sheet stays open while its choices are made");
    assert!(named(&h, "Left").is_none(), "placement lives in Workspace layout");
    click_named(&mut h, "Close");
    assert!(named(&h, "Draw with finger").is_none(), "Close puts the sheet away");
}

#[test]
fn the_grip_opens_workspace_layout_and_saves_an_edge_for_each_profile() {
    let (_tmp, mut h) = studio("p3-placement-profiles");
    open_placement(&mut h);
    let profiles = [
        ("Landscape", "Left", WorkspaceLayout::Landscape, DockEdge::Left, SCREEN),
        ("Portrait", "Top", WorkspaceLayout::Portrait, DockEdge::Top, vec2(820.0, 1180.0)),
        ("Split View", "Right", WorkspaceLayout::Split, DockEdge::Right, vec2(390.0, 768.0)),
    ];
    for (profile, edge, ..) in profiles {
        click_named(&mut h, profile);
        click_named(&mut h, edge);
    }
    let saved = FolioOptions::load(&h.state().session().settings);
    assert!(profiles.into_iter().all(|(_, _, profile, _, _)| saved.placement(profile).pens.is_none()), "the preview edits a draft");
    click_named(&mut h, "Save");
    let saved = FolioOptions::load(&h.state().session().settings);
    for (_, _, profile, edge, size) in profiles {
        assert_eq!(saved.placement(profile).pens, Some(edge));
        h.set_size(size);
        steps(&mut h, 5);
        let case = tool_bar(&h);
        let view = h.state().page_view_rect().expect("page view");
        let gap = edge_gap(case, view, ToolbarDock::from(edge));
        assert!((0.0..=90.0).contains(&gap), "{profile:?}: the saved edge is used: {case:?} in {view:?}");
    }
}

#[test]
fn phone_tool_settings_blocks_the_minimap_and_workspace_layout_keeps_all_edges_in_reach() {
    let (_tmp, mut h) = studio("p3-settings-phone");
    h.set_size(vec2(390.0, 768.0));
    steps(&mut h, 4);
    // A visible tablet map folds automatically rather than disappearing in a narrow pane.
    click_named(&mut h, "Expand the canvas minimap");
    click_named(&mut h, "Fold the canvas minimap");
    let map = named(&h, "Expand the canvas minimap").expect("the folded minimap has a touch target");
    let map_layer = h.ctx.layer_id_at(map.center()).expect("the map receives input before Tool Settings opens");
    assert_eq!(map_layer.id, egui::Id::unique("infinite-canvas-minimap"));
    open_tool_settings(&mut h);
    assert_ne!(h.ctx.layer_id_at(map.center()), Some(map_layer));
    click_named(&mut h, "Close");
    assert!(named(&h, "Draw with finger").is_none());
    assert!(named(&h, "Expand the canvas minimap").is_some(), "the folded minimap returns when Tool Settings closes");

    open_placement(&mut h);
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(390.0, 768.0));
    for label in ["Bottom", "Top", "Left", "Right"] {
        let edge = named(&h, label).expect("edge placement");
        assert!(screen.contains_rect(edge) && edge.width() >= 44.0 && edge.height() >= 44.0, "{label} fits with a touch target at 390pt");
        click_named(&mut h, label);
    }
    click_named(&mut h, "Save");
    assert_eq!(FolioOptions::load(&h.state().session().settings).placement(WorkspaceLayout::Split).pens, Some(DockEdge::Right));
}

#[test]
fn tool_settings_hides_and_reorders_the_tools_on_the_bar() {
    let (_tmp, mut h) = studio("p3-settings-roster");
    open_tool_settings(&mut h);
    let tools = reveal(&mut h, "Pencil case tools");
    click(&mut h, tools);
    let lasso = reveal(&mut h, "Lasso");
    click(&mut h, lasso);
    assert_eq!(h.state().session().studio_options().roster.write(), "history,write,pens,eraser,-lasso,select,shapes,picture,math_ocr");
    assert_eq!(named(&h, "Lasso select"), None, "and it is off the bar");

    let earlier = reveal(&mut h, "Move Shapes earlier");
    click(&mut h, earlier);
    assert_eq!(h.state().session().studio_options().roster.write(), "history,write,pens,eraser,-lasso,shapes,select,picture,math_ocr");
}

#[test]
fn each_kind_of_pen_keeps_its_own_colours_up_to_twelve() {
    let (_tmp, mut h) = studio("p3-settings-pens");
    open_tool_settings(&mut h);
    let colors = reveal(&mut h, "Pens and colours");
    click(&mut h, colors);
    let pens = |h: &Harness<'_, NocturneApp>, tool: nocturne_ink::Tool| h.state().pen_rack().iter().filter(|n| n.tool == tool).count();
    let before = pens(&h, nocturne_ink::Tool::Pencil);
    let total = h.state().pen_rack().len();
    let add = reveal(&mut h, "Add a colour to Pencil");
    click(&mut h, add);
    assert_eq!(pens(&h, nocturne_ink::Tool::Pencil), before + 1, "the pencil has one more colour");
    assert_eq!(h.state().pen_rack().len(), total + 1, "and no other pen lost one");

    // The new colour is the pen in hand: a colour picked now is its colour.
    let slot = h.state().session().ink_tool_state().rack_index;
    let colour = nocturne_ui_egui::tablet_chrome::NIB_COLOURS[2];
    let swatch = reveal(&mut h, &format!("Pen colour {}", colour.hex()));
    click(&mut h, swatch);
    assert_eq!(h.state().pen_rack()[slot].tool, nocturne_ink::Tool::Pencil);
    assert_eq!(h.state().pen_rack()[slot].colour, colour);

    let remove = reveal(&mut h, "Remove a colour from Pencil");
    click(&mut h, remove);
    assert_eq!(pens(&h, nocturne_ink::Tool::Pencil), before);

    // Twelve is the most: the button to add is switched off there.
    for _ in 0..nocturne_ui_egui::tool_settings::MAX_COLOURS_PER_TOOL + 2 {
        {
            let add = reveal(&mut h, "Add a colour to Highlighter");
            click(&mut h, add);
        }
    }
    assert!(pens(&h, nocturne_ink::Tool::Highlighter) <= nocturne_ui_egui::tool_settings::MAX_COLOURS_PER_TOOL);
    assert!(h.state().pen_rack().len() <= nocturne_ink::rack::MAX_NIBS, "the rack as a whole keeps its limit");
}

/// Scrolls the Tool Settings list until the control with this name is inside the screen, as a
/// finger would, and returns where it is.
fn reveal(h: &mut Harness<'_, NocturneApp>, name: &str) -> Pos2 {
    for _ in 0..12 {
        let screen = area(h, "studio-tool-settings").expect("Tool Settings is open");
        let at = named(h, name).unwrap_or_else(|| panic!("{name} is in Tool Settings"));
        let body = Rect::from_min_max(screen.min + vec2(12.0, 76.0), screen.max - vec2(12.0, 12.0));
        if body.contains_rect(at) {
            return at.center();
        }
        let over = screen.center();
        let down = if at.center().y > screen.center().y { -90.0 } else { 90.0 };
        h.input_mut().events.extend([
            egui::Event::PointerMoved(over),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, down),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        steps(h, 3);
    }
    panic!("{name} could not be scrolled into Tool Settings");
}

// ---------------------------------------------------------------------------------------------
// 3C. A page with no bar across its top.
// ---------------------------------------------------------------------------------------------

#[test]
fn an_open_page_reaches_the_top_of_the_screen_under_a_small_floating_header() {
    let (_tmp, mut h) = studio("p3-header");
    steps(&mut h, 3);
    let view = h.state().page_view_rect().expect("the page view");
    assert!(view.min.y < 24.0, "no bar across the window: the page view starts at the top, at {}", view.min.y);
    let header = area(&h, "studio-header-pill").expect("the floating header");
    assert!(header.min.x - view.min.x < 30.0 && header.min.y - view.min.y < 30.0, "it is at the top left of the page: {header:?} in {view:?}");
    assert!(header.width() < view.width() * 0.6, "it is a pill, not a bar: {header:?}");
    assert!(labelled(&h, |l| l.eq_ignore_ascii_case("Add page")).is_some(), "a new page is one tap away");
    assert!(any_in(&h, "Add page", header), "and it is on the header");
    assert!(any_in(&h, "Back to library", header));
    assert!(any_in(&h, "Notebook tools", header));
    assert!(any_in(&h, "Search all pages", header));
    assert!(any_in(&h, "More...", header));
    let status = labelled(&h, |l| l.starts_with("Save and sync status")).expect("save status next to More");
    assert!(header.contains_rect(status));
    assert!(status.width() >= 44.0 && status.height() >= 44.0);
    assert!(!status.intersects(named(&h, "More...").expect("menu")));
    assert!(!status.intersects(named(&h, "Search all pages").expect("search")));
    // Keep the five navigation targets within their original width budget.
    // The added status target needs one 44-point slot plus its 2-point gap.
    assert!(header.width() - 46.0 < 260.0 && header.height() < 52.0, "{header:?}");
    assert!(named(&h, "Reference").is_none(), "reference tab is quiet until pinned");
    let actions = area(&h, "folio-actions").expect("history beside the header");
    assert!(!actions.intersects(header));
    for label in ["Undo", "Redo"] {
        assert!(any_in(&h, label, actions), "{label} is next to the navigation pill");
    }

    // The full command group and settings remain reachable from More.
    let more = named(&h, "More...").expect("more").center();
    click(&mut h, more);
    for entry in ["Move page", "Recent pages", "Page colour and template", "Canvas bookmarks", "Focus", "All commands"] {
        assert!(named(&h, entry).is_some(), "{entry} is directly in the page menu");
    }
    assert!(named(&h, "More options").is_none(), "canvas actions have no second options menu");
    for entry in ["File", "Settings", "Deleted pages", "Cloud Sync…"] {
        assert!(named(&h, entry).is_some(), "{entry} stays directly reachable");
    }
    assert!(named(&h, "Fit all content").is_none());
    let recent = named(&h, "Recent pages").expect("history").center();
    click(&mut h, recent);
    for entry in ["Back", "Forward", "Previous page", "Next page"] {
        assert!(named(&h, entry).is_some(), "{entry} sits with the recent pages");
    }
    let previous = named(&h, "Page menu").expect("back to page menu").center();
    click(&mut h, previous);
    let view = named(&h, "View").expect("view controls").center();
    click(&mut h, view);
    for entry in ["Use notebook tree", "Show the page source", "Fit all content"] {
        assert!(labelled(&h, |l| l.eq_ignore_ascii_case(entry)).is_some(), "{entry} is in the header's menu");
    }
    assert!(labelled(&h, |l| l.eq_ignore_ascii_case("Switch to classic ribbon")).is_none());
    click(&mut h, more);
    let search = named(&h, "Search all pages").expect("search").center();
    click(&mut h, search);
    steps(&mut h, 2);
    assert!(h.state().focused_text_field(&h.ctx).is_some(), "the direct search action opens and focuses the search field");

    // The top-edge case sits below the header.
    click_named(&mut h, "Clear search");
    run(&mut h, "ui.toolbar_dock", &[("edge", "top")]);
    open_case(&mut h);
    let (header, bar) = (area(&h, "studio-header-pill").expect("header"), tool_bar(&h));
    assert!(!header.intersects(bar), "the header {header:?} and the tool bar {bar:?} do not overlap");
}

#[test]
fn narrow_studio_preserves_header_actions_and_the_scrolling_pencil_tray() {
    let (_tmp, mut h) = studio("p3-responsive-header");
    run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
    open_case(&mut h);
    for width in [320.0, 400.0, 480.0, 820.0] {
        h.set_size(vec2(width, 720.0));
        steps(&mut h, 5);
        let view = h.state().page_view_rect().expect("page view");
        let header = area(&h, "studio-header-pill").expect("editor header");
        let dock = tool_bar(&h);
        assert!(view.expand(1.0).contains_rect(header), "header {header:?} spills outside a {width}pt view");
        assert!(view.expand(1.0).contains_rect(dock), "dock {dock:?} spills outside a {width}pt view");
        for action in ["Back to library", "Add page", "Notebook tools", "Search all pages", "More..."] {
            assert!(any_in(&h, action, header), "{action} is missing at {width}pt");
        }
        if width == 320.0 {
            let ppp = h.ctx.pixels_per_point();
            assert!(
                h.query_all_by_role(egui::accesskit::Role::ScrollBar).any(|node| {
                    node.accesskit_node().bounding_box().is_some_and(|b| {
                        let rect = Rect::from_min_max(pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp), pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp));
                        rect.width() > rect.height() && dock.expand(1.0).contains_rect(rect)
                    })
                }),
                "the narrow dock shows a horizontal scrollbar"
            );
            let rack = h.state().pen_rack();
            let last = rack.last().expect("stock pens");
            let label = format!("{} {}, {}", last.tool.label(), rack.len(), last.colour.hex());
            let over = dock.center_top() + vec2(0., 30.);
            h.input_mut().events.extend([
                egui::Event::PointerMoved(over),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(-140.0, 0.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            steps(&mut h, 5);
            let last = named(&h, &label).expect("last pen remains accessible when the tray scrolls");
            assert!(dock.contains_rect(last), "scrolling brings the last pen into the tray: {last:?} in {dock:?}");
            click(&mut h, last.center());
            assert_eq!(h.state().session().ink_tool_state().rack_index, h.state().pen_rack().len() - 1);
            let more = open_more_tools(&mut h);
            for label in ["Undo", "Redo"] {
                assert!(any_in(&h, label, more), "{label} is reachable from the narrow tray");
                assert!(!any_in(&h, label, dock) && !any_in(&h, label, header), "{label} has one location at 320pt");
            }
            click_named(&mut h, MORE);
        }
    }
}

/// Whether something with this name lies inside `within`. The same name can be on the screen
/// more than once (the drawer has an Add page of its own).
fn any_in(h: &Harness<'_, NocturneApp>, name: &str, within: Rect) -> bool {
    let ppp = h.ctx.pixels_per_point();
    h.query_all(egui_kittest::kittest::by()).any(|node| {
        let named = node.accesskit_node().label().is_some_and(|l| l.replace('\n', " ").trim().eq_ignore_ascii_case(name));
        let inside = node.accesskit_node().bounding_box().is_some_and(|b| {
            within
                .expand(1.0)
                .contains_rect(Rect::from_min_max(pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp), pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp)))
        });
        named && inside
    })
}

// ---------------------------------------------------------------------------------------------
// Found in review.
// ---------------------------------------------------------------------------------------------

/// A dialog over the page must not bring the bar across the window back: the page would jump
/// down by the bar's height and up again when the dialog closed.
#[test]
fn a_dialog_over_the_page_does_not_move_the_page() {
    let (_tmp, mut h) = studio("p3-dialog-no-jump");
    steps(&mut h, 3);
    let before = h.state().page_view_rect().expect("the page view");
    h.state_mut().open_new_notebook_dialog();
    steps(&mut h, 4);
    let during = h.state().page_view_rect().expect("the page view under the dialog");
    assert_eq!(during.min.y, before.min.y, "the page stays where it was while a dialog is open");
}

/// A colour added in Tool Settings is a pen on the bar, however many there are.
#[test]
fn every_colour_added_in_tool_settings_is_on_the_bar() {
    let (_tmp, mut h) = studio("p3-all-pens-on-bar");
    run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
    open_case(&mut h);
    let on_bar = |h: &Harness<'_, NocturneApp>| {
        let bar = tool_bar(h);
        h.state()
            .pen_rack()
            .iter()
            .enumerate()
            .filter(|(index, nib)| {
                let name = format!("{} {}, {}", nib.tool.label(), index + 1, nib.colour.hex());
                named(h, &name).is_some_and(|rect| bar.expand(2.).contains(rect.center()))
            })
            .count()
    };
    let before = h.state().pen_rack().len();
    assert_eq!(on_bar(&h), before, "every pen of a fresh rack is on the bar");
    open_tool_settings(&mut h);
    let colors = reveal(&mut h, "Pens and colours");
    click(&mut h, colors);
    for _ in 0..3 {
        let add = reveal(&mut h, "Add a colour to Pen");
        click(&mut h, add);
    }
    let close = named(&h, "Close").expect("a way out").center();
    click(&mut h, close);
    steps(&mut h, 3);
    assert_eq!(h.state().pen_rack().len(), before + 3);
    assert_eq!(on_bar(&h), before + 3, "the three new colours are pens on the bar");
}

/// On the iPad a finger's lift arrives as the touch ending, the button's release and the pointer
/// leaving, all in one frame. The bar still lands where the finger was.
#[test]
fn a_bar_dragged_by_a_finger_lands_where_the_finger_lifted() {
    let (_tmp, mut h) = studio("p3-dock-drag-touch");
    run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
    let view = h.state().page_view_rect().expect("the page view");
    open_case(&mut h);
    let grip = named(&h, GRIP).expect("the case has a grip").center();
    let target = pos2(view.center().x, view.min.y + 90.0);
    h.state_mut().set_finger_drawing(true);
    h.state_mut().ribbon_act_for_test(nocturne_ui_egui::ribbon::Act::InkPen(0));
    steps(&mut h, 3);
    let touch = |phase, pos| egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(5), phase, pos, force: None };
    h.input_mut().events.extend([touch(egui::TouchPhase::Start, grip), egui::Event::PointerMoved(grip), button(true, grip)]);
    h.step();
    for i in 1..=8 {
        let at = grip.lerp(target, i as f32 / 8.0);
        h.input_mut().events.extend([touch(egui::TouchPhase::Move, at), egui::Event::PointerMoved(at)]);
        h.step();
    }
    h.input_mut().events.extend([touch(egui::TouchPhase::End, target), button(false, target), egui::Event::PointerGone]);
    steps(&mut h, 3);
    assert_eq!(h.state().session().studio_options().toolbar_dock, ToolbarDock::Top);
    assert_eq!(h.state().ink_stroke_count(), 0, "the case owns the touch from grip to release");
    // And a case down the left edge keeps clear of the header.
    run(&mut h, "ui.toolbar_dock", &[("edge", "left")]);
    let (header, bar) = (area(&h, "studio-header-pill").expect("header"), tool_bar(&h));
    assert!(!header.intersects(bar), "the header {header:?} and a left bar {bar:?} do not overlap");
}

#[test]
fn preview_selects_one_layout_group_and_cancel_discards_every_change() {
    let (_tmp, mut h) = studio("p3-layout-preview");
    open_placement(&mut h);
    let before = FolioOptions::load(&h.state().session().settings);
    assert!(named(&h, "Top left").is_none());
    for name in ["Page controls", "Map", "Pencil case"] {
        let rect = named(&h, name).expect("select a preview control");
        assert!(rect.width() >= 44. && rect.height() >= 44.);
        click_named(&mut h, name);
        assert_eq!(named(&h, "Top left").is_some(), name != "Pencil case");
        assert_eq!(h.query_by_label("Header quick actions").is_some(), name == "Page controls");
        click_named(&mut h, if name == "Pencil case" { "Left" } else { "Bottom right" });
    }
    click_named(&mut h, "Cancel");
    assert_eq!(before, FolioOptions::load(&h.state().session().settings));
}
