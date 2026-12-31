//! iPad Studio UX v2, phase 3: a tool bar that sits on any edge and carries the tools chosen
//! for it, a Tool Settings screen, and a page with no bar across its top.
//!
//! Each test drives the real `NocturneApp`. Nothing is mocked.

use egui::os::OperatingSystem;
use egui::{Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use nocturne_engine::{Session, ToolbarDock};
use nocturne_store::Settings;
use nocturne_store::testing::TempDir;
use nocturne_ui_egui::NocturneApp;
use nocturne_ui_egui::tablet_chrome::nearest_dock;

const SCREEN: egui::Vec2 = vec2(1180.0, 820.0);

fn studio(name: &str) -> (TempDir, Harness<'static, NocturneApp>) {
    let tmp = TempDir::new(name);
    let settings = Settings::at(tmp.path().join("cfg/settings.toml"));
    settings.set("privacy_welcome_seen", "true").expect("welcome seen");
    settings.set_default_format(nocturne_model::PageFormat::Cmgfm).expect("cmgfm default");
    let mut session = Session::new(&tmp.path().join("notebooks"), settings).expect("session");
    session.run("notebook.create", &[("name".into(), "Field Notes".into())].into_iter().collect()).expect("create notebook");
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
    h.ctx.memory(|m| m.area_rect(egui::Id::unique(id)))
}

fn tool_bar(h: &Harness<'_, NocturneApp>) -> Rect {
    area(h, "studio-apple-pencil-pill").expect("the tool bar is on the page")
}

// ---------------------------------------------------------------------------------------------
// 3A. The tool bar on any edge.
// ---------------------------------------------------------------------------------------------

#[test]
fn the_tool_bar_sits_on_the_edge_it_is_given_and_runs_along_it() {
    let (_tmp, mut h) = studio("p3-dock-edges");
    let view = h.state().page_view_rect().expect("the page view");
    for dock in ToolbarDock::ALL {
        run(&mut h, "ui.toolbar_dock", &[("edge", dock.id())]);
        let bar = tool_bar(&h);
        assert!(Rect::from_min_size(Pos2::ZERO, SCREEN).contains_rect(bar), "{dock:?}: the bar is on the screen: {bar:?}");
        let gap = match dock {
            ToolbarDock::Bottom => view.max.y - bar.max.y,
            ToolbarDock::Top => bar.min.y - view.min.y,
            ToolbarDock::Left => bar.min.x - view.min.x,
            ToolbarDock::Right => view.max.x - bar.max.x,
        };
        assert!((0.0..=80.0).contains(&gap), "{dock:?}: the bar is against its edge, {gap} points from it ({bar:?} in {view:?})");
        if dock.is_vertical() {
            assert!(bar.height() > bar.width() * 2.0, "{dock:?}: the bar runs down the page: {bar:?}");
        } else {
            assert!(bar.width() > bar.height() * 2.0, "{dock:?}: the bar runs across the page: {bar:?}");
        }
        let actions = area(&h, "folio-actions").expect("wide Folio header actions");
        assert!(any_in(&h, "Undo", actions), "{dock:?}: Undo is available in the header");
        assert!(any_in(&h, "Redo", actions), "{dock:?}: Redo is available in the header");
        assert!(!any_in(&h, "Undo", bar), "{dock:?}: drawing history has one visible location");
        assert!(any_in(&h, "Put the pointer back to the words and the caret", bar), "{dock:?}: Write is contained in the dock");
        if !dock.is_vertical() {
            let grip = named(&h, "Move the tool bar").expect("dock grip");
            let write = named(&h, "Put the pointer back to the words and the caret").expect("write action");
            assert!((grip.center().y - write.center().y).abs() <= 1.0, "{dock:?}: dock lane and drag grip share a baseline");
        }
    }
}

#[test]
fn the_minimap_is_top_right_and_keeps_clear_of_the_tool_bar() {
    let (_tmp, mut h) = studio("p3-minimap");
    let expanded = area(&h, "infinite-canvas-minimap").expect("visible on a new tablet page");
    assert!(expanded.width() > 160.0 && expanded.height() > 108.0);
    h.state_mut().ribbon_act_for_test(nocturne_ui_egui::ribbon::Act::ToggleMinimap);
    steps(&mut h, 4);
    assert!(named(&h, "Canvas minimap: tap or drag to move the view across the page").is_none());
    h.state_mut().ribbon_act_for_test(nocturne_ui_egui::ribbon::Act::ToggleMinimap);
    steps(&mut h, 4);
    let view = h.state().page_view_rect().expect("the page view");
    for dock in ToolbarDock::ALL {
        run(&mut h, "ui.toolbar_dock", &[("edge", dock.id())]);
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
    let grip = named(&h, "Move the tool bar").expect("the bar has a grip").center();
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
fn the_bar_carries_the_tools_chosen_for_it_in_the_order_chosen() {
    let (_tmp, mut h) = studio("p3-roster");
    run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
    let x_of = |h: &Harness<'_, NocturneApp>, name: &str| named(h, name).map(|r| r.center().x);
    let eraser_x = |h: &Harness<'_, NocturneApp>| labelled(h, |l| l.starts_with("Switch between the eraser")).map(|r| r.center().x);
    let (lasso, shapes) = (x_of(&h, "Lasso select").expect("lasso"), x_of(&h, "Shapes").expect("shapes"));
    assert!(lasso < shapes, "the lasso comes before the shapes on a fresh bar");

    run(&mut h, "ink.configure_tools", &[("tools", "shapes,-lasso,-history")]);
    assert_eq!(x_of(&h, "Lasso select"), None, "a hidden tool is off the bar");
    assert!(!any_in(&h, "Undo", tool_bar(&h)), "hidden history leaves the dock");
    let (shapes, eraser) = (x_of(&h, "Shapes").expect("shapes"), eraser_x(&h).expect("eraser"));
    assert!(shapes < eraser, "the shapes were put first");
    assert!(named(&h, "Tool settings").is_some(), "the way to Tool Settings is always there");
    let _ = click;
}

// ---------------------------------------------------------------------------------------------
// 3B. Tool Settings.
// ---------------------------------------------------------------------------------------------

fn open_tool_settings(h: &mut Harness<'_, NocturneApp>) {
    if let Some(launcher) = named(h, "Open pencil case") {
        click(h, launcher.center());
        let tools = named(h, "More drawing tools").expect("tools menu");
        click(h, tools.center());
    }
    let more = named(h, "Tool settings").expect("the more tools button on the case").center();
    click(h, more);
    assert!(area(h, "studio-tool-settings").is_some(), "more tools opens Tool Settings");
}

#[test]
fn tool_settings_holds_the_switches_the_eraser_and_the_bars_edge() {
    let (_tmp, mut h) = studio("p3-settings-switches");
    assert_eq!(named(&h, "Draw with finger"), None, "the switch is not out on the page");
    open_tool_settings(&mut h);

    let finger = named(&h, "Draw with finger").expect("Draw with finger").center();
    click(&mut h, finger);
    assert!(h.state().is_finger_drawing());

    assert!(h.state().session().ink_options().hold_to_straighten);
    let straighten = named(&h, "Hold 2 seconds to snap a line or square").expect("hold to snap").center();
    click(&mut h, straighten);
    assert!(!h.state().session().ink_options().hold_to_straighten);

    let pixel = named(&h, "Pixel eraser").expect("the eraser's kinds").center();
    click(&mut h, pixel);
    assert_eq!(h.state().session().ink_options().eraser_kind, nocturne_engine::EraserKind::Pixel);

    let left = named(&h, "Left").expect("the bar's edges").center();
    click(&mut h, left);
    assert_eq!(h.state().session().studio_options().toolbar_dock, ToolbarDock::Left);
    assert!(area(&h, "studio-tool-settings").is_some(), "the screen stays open while its choices are made");

    let close = named(&h, "Close").expect("a way out").center();
    click(&mut h, close);
    steps(&mut h, 2);
    assert_eq!(named(&h, "Draw with finger"), None, "Close puts the screen away");
}

#[test]
fn phone_tool_settings_blocks_the_minimap_and_keeps_each_edge_in_reach() {
    let (_tmp, mut h) = studio("p3-settings-phone");
    h.set_size(vec2(390.0, 768.0));
    run(&mut h, "view.minimap", &[("mode", "collapsed")]);
    open_tool_settings(&mut h);

    let area = area(&h, "infinite-canvas-minimap").expect("the minimap still has a position");
    assert_ne!(h.ctx.layer_id_at(area.center()).map(|layer| layer.id), Some(egui::Id::unique("infinite-canvas-minimap")));

    let floating = named(&h, "Floating").expect("floating placement");
    for label in ["Bottom", "Top", "Left", "Right"] {
        let edge = named(&h, label).expect("edge placement");
        assert_eq!(edge.center().y, floating.center().y, "{label} fits beside Floating at 390pt");
    }

    let close = named(&h, "Close").expect("close tool settings").center();
    click(&mut h, close);
    assert!(named(&h, "Draw with finger").is_none());
}

#[test]
fn tool_settings_hides_and_reorders_the_tools_on_the_bar() {
    let (_tmp, mut h) = studio("p3-settings-roster");
    open_tool_settings(&mut h);
    let tools = reveal(&mut h, "Tools on the bar");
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

    // A tool bar docked along the top sits under the header, not across it.
    run(&mut h, "ui.toolbar_dock", &[("edge", "top")]);
    let (header, bar) = (area(&h, "studio-header-pill").expect("header"), tool_bar(&h));
    assert!(!header.intersects(bar), "the header {header:?} and the tool bar {bar:?} do not overlap");
}

#[test]
fn narrow_studio_preserves_header_actions_and_the_drawing_dock() {
    let (_tmp, mut h) = studio("p3-responsive-header");
    run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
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
    let on_bar = |h: &Harness<'_, NocturneApp>| {
        let bar = tool_bar(h);
        let ppp = h.ctx.pixels_per_point();
        h.query_all(egui_kittest::kittest::by())
            .filter(|node| {
                let is_pen =
                    node.accesskit_node().label().is_some_and(|l| ["Pen", "Pencil", "Fountain Pen", "Brush Pen", "Highlighter"].contains(&l.trim()));
                let inside = node
                    .accesskit_node()
                    .bounding_box()
                    .is_some_and(|b| bar.expand(2.0).contains(pos2((b.x0 + b.x1) as f32 / 2.0 / ppp, (b.y0 + b.y1) as f32 / 2.0 / ppp)));
                is_pen && inside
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
    let grip = named(&h, "Move the tool bar").expect("the bar has a grip").center();
    let target = pos2(view.center().x, view.min.y + 90.0);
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
    // And a bar down the left edge keeps clear of the header.
    run(&mut h, "ui.toolbar_dock", &[("edge", "left")]);
    let (header, bar) = (area(&h, "studio-header-pill").expect("header"), tool_bar(&h));
    assert!(!header.intersects(bar), "the header {header:?} and a left bar {bar:?} do not overlap");
}
