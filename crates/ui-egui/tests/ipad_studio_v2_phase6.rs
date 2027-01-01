//! iPad Studio UX v2, phase 6 (Deliverable 6): non-overlapping floating header clearance above
//! the page title, colour-banded ceramic pens with inward active elevation across all four
//! edges, configurable `Picture` and `Math OCR` case shortcuts, and `< 600`-line
//! `tablet_chrome` module split.
//!
//! Every test drives the real `NocturneApp` and offscreen wgpu renderer. Nothing is mocked.

#[allow(dead_code)]
mod support;

use egui::accesskit::{Role, Toggled};
use egui::os::OperatingSystem;
use egui::{Color32, Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use nocturne_engine::ocr::OcrConfig;
use nocturne_engine::{Session, ToolbarDock};
use nocturne_store::Settings;
use nocturne_store::testing::TempDir;
use nocturne_ui_egui::tablet_chrome::{
    ACTIVE_NIB_RAISE, NIB_COLOURS, NibColors, UiLayoutMode, canvas_top_clearance, nearest_dock, nib_colors_for_theme,
};
use nocturne_ui_egui::theme::{Accent, Mode, Theme, Tokens, contrast, mix};
use nocturne_ui_egui::{NocturneApp, ribbon};
use std::path::PathBuf;

const SCREEN: egui::Vec2 = vec2(1180.0, 820.0);

fn studio_with_title(name: &str, title: &str, gpu: bool) -> (TempDir, Harness<'static, NocturneApp>, PathBuf) {
    let tmp = TempDir::new(name);
    let settings = Settings::at(tmp.path().join("cfg/settings.toml"));
    settings.set("privacy_welcome_seen", "true").expect("welcome seen");
    settings.set_default_format(nocturne_model::PageFormat::Cmgfm).expect("cmgfm default");
    let mut session = Session::new(&tmp.path().join("notebooks"), settings).expect("session");
    session.run("notebook.create", &[("name".into(), "Mechanics Seminar".into())].into_iter().collect()).expect("create notebook");
    let page = session.page_to_show("mechanics-seminar").expect("first page");
    let page_str = page.to_string_lossy().to_string();
    session
        .run("node.title", &[("path".into(), page_str.clone()), ("title".into(), title.into())].into_iter().collect())
        .expect("set synthetic page title");
    let mut app = NocturneApp::new(session);
    app.open_path(&page_str);
    let builder = Harness::builder().with_size(SCREEN).with_accessibility_check(false);
    let mut h = if gpu {
        builder.renderer(support::gpu::renderer()).build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app)
    } else {
        builder.build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app)
    };
    h.ctx.set_os(OperatingSystem::IOS);
    steps(&mut h, 4);
    assert!(h.state().is_tablet_studio(&h.ctx), "iPad viewport runs Tablet Studio");
    (tmp, h, page)
}

fn steps(h: &mut Harness<'_, NocturneApp>, count: usize) {
    for _ in 0..count {
        let queued = h.state_mut().take_events();
        h.input_mut().events.extend(queued);
        h.step();
    }
}

fn run(h: &mut Harness<'_, NocturneApp>, command: &str, params: &[(&str, &str)]) {
    let params = params.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect();
    h.state_mut().session_mut().run(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
    steps(h, 3);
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
    h.ctx.memory(|m| m.areas().visible_layer_ids().iter().any(|l| l.id == egui::Id::unique(id)).then(|| m.area_rect(egui::Id::unique(id))).flatten())
}

fn header_pill(h: &Harness<'_, NocturneApp>) -> Rect {
    area(h, "studio-header-pill").expect("floating header pill is shown")
}

fn tool_bar(h: &Harness<'_, NocturneApp>) -> Rect {
    area(h, "studio-apple-pencil-pill").expect("the floating pencil case is open")
}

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

fn in_rect(h: &Harness<'_, NocturneApp>, name: &str, within: Rect) -> Option<Rect> {
    let ppp = h.ctx.pixels_per_point();
    let padded = within.expand(2.0);
    h.query_all(egui_kittest::kittest::by()).find_map(|node| {
        let label = node.accesskit_node().label()?.replace('\n', " ");
        if !label.trim().eq_ignore_ascii_case(name) {
            return None;
        }
        let b = node.accesskit_node().bounding_box()?;
        let rect = Rect::from_min_max(pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp), pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp));
        (rect.is_positive() && padded.contains(rect.center())).then_some(rect)
    })
}

fn page_title_rect(h: &Harness<'_, NocturneApp>, expected: &str) -> Rect {
    let ppp = h.ctx.pixels_per_point();
    h.query_all_by_role(Role::MultilineTextInput)
        .chain(h.query_all_by_role(Role::TextInput))
        .find_map(|node| {
            let matches_val = node.value().is_some_and(|v| v.trim() == expected);
            let matches_lbl = node.accesskit_node().label().is_some_and(|l| l.trim() == expected);
            if !matches_val && !matches_lbl {
                return None;
            }
            let b = node.accesskit_node().bounding_box()?;
            let rect = Rect::from_min_max(pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp), pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp));
            rect.is_positive().then_some(rect)
        })
        .unwrap_or_else(|| panic!("page title '{expected}' should be visible as a text input"))
}

fn case_pen_slots(h: &Harness<'_, NocturneApp>) -> Vec<(Rect, bool)> {
    let case = tool_bar(h);
    let ppp = h.ctx.pixels_per_point();
    h.state()
        .pen_rack()
        .iter()
        .enumerate()
        .map(|(i, nib)| {
            let name = format!("{} {}, {}", nib.tool.label(), i + 1, nib.colour.hex());
            let (rect, active) = h
                .query_all_by_role(Role::Button)
                .find_map(|node| {
                    let ak = node.accesskit_node();
                    if ak.label().as_deref() != Some(name.as_str()) {
                        return None;
                    }
                    let b = ak.bounding_box()?;
                    let rect = Rect::from_min_max(pos2(b.x0 as f32 / ppp, b.y0 as f32 / ppp), pos2(b.x1 as f32 / ppp, b.y1 as f32 / ppp));
                    case.expand(1.0).contains_rect(rect).then_some((rect, ak.toggled() == Some(Toggled::True)))
                })
                .unwrap_or_else(|| panic!("{name} must be accessible inside the floating case"));
            assert!(rect.width() >= 43.5 && rect.height() >= 43.5, "a pen has a full touch target: {rect:?}");
            (rect, active)
        })
        .collect()
}

fn open_case(h: &mut Harness<'_, NocturneApp>) {
    if let Some(launcher) = named(h, "Open pencil case") {
        click(h, launcher.center());
    }
    assert!(area(h, "studio-apple-pencil-pill").is_some());
    assert!(area(h, "studio-pencil-minimized").is_none());
}

fn open_tool_settings(h: &mut Harness<'_, NocturneApp>) {
    open_case(h);
    let dots = in_rect(h, "More drawing tools", tool_bar(h)).expect("More drawing tools on the case").center();
    click(h, dots);
    let popup = area(h, "studio-floating-pencils-popover").expect("More drawing tools opened");
    let settings = in_rect(h, "Tool settings", popup).expect("Tool settings under More drawing tools").center();
    click(h, settings);
    assert!(area(h, "studio-tool-settings").is_some(), "Tool Settings modal opened");
}

fn reveal(h: &mut Harness<'_, NocturneApp>, name: &str) -> Pos2 {
    for _ in 0..18 {
        let screen = area(h, "studio-tool-settings").expect("Tool Settings is open");
        let at = named(h, name).unwrap_or_else(|| panic!("{name} should be present in Tool Settings"));
        if screen.shrink(6.0).contains_rect(at) {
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
    panic!("{name} could not be scrolled into view inside Tool Settings");
}

fn manhattan(a: Color32, b: Color32) -> u32 {
    u32::from(a.r().abs_diff(b.r())) + u32::from(a.g().abs_diff(b.g())) + u32::from(a.b().abs_diff(b.b()))
}

fn ink_pixels(img: &image::RgbaImage, slot: Rect, ppp: f32, matches: impl Fn(&image::Rgba<u8>) -> bool) -> Vec<(u32, u32)> {
    let x = (slot.left() * ppp).ceil().max(0.0) as u32..(slot.right() * ppp).floor().min(img.width() as f32) as u32;
    let y = (slot.top() * ppp).ceil().max(0.0) as u32..(slot.bottom() * ppp).floor().min(img.height() as f32) as u32;
    let mut pixels = Vec::new();
    for y in y {
        for x in x.clone() {
            if matches(img.get_pixel(x, y)) {
                pixels.push((x, y));
            }
        }
    }
    pixels
}

fn red_ink(px: &image::Rgba<u8>) -> bool {
    // White highlights must not count as ink, even at full saturation.
    px[0].saturating_sub(px[1]) >= 45 && px[0].saturating_sub(px[2]) >= 45
}

fn red_tip(img: &image::RgbaImage, slot: Rect, edge: ToolbarDock, ppp: f32) -> f32 {
    ink_pixels(img, slot, ppp, red_ink)
        .into_iter()
        .map(|(x, y)| match edge {
            ToolbarDock::Bottom => -(y as f32),
            ToolbarDock::Top => y as f32,
            ToolbarDock::Left => x as f32,
            ToolbarDock::Right => -(x as f32),
        })
        .max_by(f32::total_cmp)
        .unwrap_or_else(|| panic!("{edge:?} case must paint a red pen in {slot:?}"))
        / ppp
}

fn render_case(h: &mut Harness<'_, NocturneApp>) -> image::RgbaImage {
    h.input_mut().events.push(egui::Event::PointerGone);
    steps(h, 2);
    support::gpu::render(h).expect("render the pencil case without hover or tooltip")
}

fn save_visual_png(img: &image::RgbaImage, filename: &str) {
    if let Some(dir) = std::env::var_os("NOCTURNE_UI_VISUAL_DIR") {
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let _ = img.save(dir.join(filename));
    }
}

// ---------------------------------------------------------------------------------------------
// 1. Top-left floating header pill vs page title clearance across docks, search, and RTL.
// ---------------------------------------------------------------------------------------------

#[test]
fn floating_header_never_overlaps_page_title_across_docks_search_and_rtl() {
    let title = "Harmonic Oscillator Notes";
    let (_tmp, mut h, page) = studio_with_title("p6-title-clearance", title, false);

    for dock in ToolbarDock::ALL {
        run(&mut h, "ui.toolbar_dock", &[("edge", dock.id())]);
        open_case(&mut h);
        let view = h.state().page_view_rect().expect("page view rect");
        assert!(view.min.y < 24.0, "{dock:?}: borderless canvas starts near top of window, got {}", view.min.y);
        let header_pill_rect = header_pill(&h);
        let pencil_pill_rect = tool_bar(&h);
        let title_rect = page_title_rect(&h, title);

        assert!(!header_pill_rect.intersects(title_rect), "{dock:?}: header pill {header_pill_rect:?} overlaps title {title_rect:?}");
        assert!(
            title_rect.min.y >= header_pill_rect.max.y + 4.0,
            "{dock:?}: title {title_rect:?} must clear header pill {header_pill_rect:?} by >= 4pt"
        );
        if dock == ToolbarDock::Top {
            assert!(!pencil_pill_rect.intersects(title_rect), "Top dock: pencil pill {pencil_pill_rect:?} overlaps title {title_rect:?}");
            assert!(
                title_rect.min.y >= pencil_pill_rect.max.y + 4.0,
                "Top dock: title {title_rect:?} must clear top-docked pencil pill {pencil_pill_rect:?}"
            );
        }
        let clearance = canvas_top_clearance(view, Some(header_pill_rect), Some(pencil_pill_rect), dock);
        assert!(
            clearance >= header_pill_rect.max.y - view.min.y + 4.0,
            "{dock:?}: canvas_top_clearance ({clearance}) must reserve room below header pill {header_pill_rect:?}"
        );
    }

    // Expand "Search all pages" inside the floating header pill and verify non-overlap.
    run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
    let before_search = header_pill(&h);
    let search = in_rect(&h, "Search all pages", before_search).expect("search button on header pill").center();
    click(&mut h, search);
    steps(&mut h, 3);
    let search_header = header_pill(&h);
    let title_while_searching = page_title_rect(&h, title);
    assert!(search_header.height() >= before_search.height() + 40.0, "search adds a dedicated field row: {search_header:?}");
    assert!(!search_header.intersects(title_while_searching), "expanded search header {search_header:?} overlaps title {title_while_searching:?}");
    assert!(title_while_searching.min.y >= search_header.max.y + 4.0);

    // Close search, switch to an Arabic RTL title, and verify non-overlap on the bidi title path.
    let close_search = in_rect(&h, "Clear search", search_header).expect("close search in the header").center();
    click(&mut h, close_search);

    let rtl_title = "\u{0645}\u{0639}\u{0627}\u{062f}\u{0644}\u{0627}\u{062a} \u{0627}\u{0644}\u{062d}\u{0631}\u{0643}\u{0629}";
    let page_str = page.to_string_lossy().to_string();
    run(&mut h, "node.title", &[("path", &page_str), ("title", rtl_title)]);
    run(&mut h, "page.direction", &[("path", &page_str), ("dir", "rtl")]);
    h.state_mut().open_path(&page_str);
    steps(&mut h, 4);
    assert!(!h.state().title_is_focused(), "RTL title starts unfocused so bidi run layout is active");
    let header_rtl = header_pill(&h);
    let rtl_rect = page_title_rect(&h, rtl_title);
    assert!(!header_rtl.intersects(rtl_rect), "header pill {header_rtl:?} overlaps Arabic RTL title {rtl_rect:?}");
    assert!(rtl_rect.min.y >= header_rtl.max.y + 4.0, "Arabic RTL title {rtl_rect:?} clears header pill {header_rtl:?}");
}

// ---------------------------------------------------------------------------------------------
// 2. Painted inward elevation on every edge, stable hit targets, and Eraser reset.
// ---------------------------------------------------------------------------------------------

#[test]
fn active_pen_artwork_moves_inward_on_every_edge_while_its_hit_target_stays_put() {
    const { assert!(ACTIVE_NIB_RAISE >= 8.0) };
    let (_tmp, mut h, _page) = studio_with_title("p6-active-elevation", "Harmonic Oscillator Notes", true);
    h.state_mut().set_theme(Theme::DEFAULT);
    let ppp = h.ctx.pixels_per_point();

    for edge in ToolbarDock::ALL {
        run(&mut h, "ui.toolbar_dock", &[("edge", edge.id())]);
        open_case(&mut h);
        let slots = case_pen_slots(&h);
        assert!(slots.len() >= 3, "{edge:?}: the case contains the pen rack");
        let red = slots[1].0;
        let black = slots[0].0;
        click(&mut h, red.center());
        let active = case_pen_slots(&h);
        assert!(active[1].1 && active.iter().filter(|(_, chosen)| *chosen).count() == 1, "only the red pen is selected");
        let active_img = render_case(&mut h);
        let picked = red_tip(&active_img, red, edge, ppp);

        click(&mut h, black.center());
        let switched = case_pen_slots(&h);
        assert!(switched[0].1 && switched.iter().filter(|(_, chosen)| *chosen).count() == 1, "only the black pen is selected");
        assert!(active.iter().zip(&switched).all(|((a, _), (b, _))| a == b), "{edge:?}: artwork moves inside stable touch targets");
        let inactive_img = render_case(&mut h);
        let rest = red_tip(&inactive_img, red, edge, ppp);
        assert!(picked - rest >= 8.0, "{edge:?}: painted red tip moves inward by at least 8pt ({picked} vs {rest})");

        click(&mut h, red.center());
        let eraser = in_rect(&h, "Eraser", tool_bar(&h)).expect("Eraser button in the case").center();
        click(&mut h, eraser);
        assert_eq!(h.state().inspect(&h.ctx)["ink"]["pointer"], "erase");
        assert!(case_pen_slots(&h).iter().all(|(_, chosen)| !chosen), "Eraser puts every pen down");
        let erased_img = render_case(&mut h);
        assert!((red_tip(&erased_img, red, edge, ppp) - rest).abs() <= 1.0, "{edge:?}: Eraser returns the red tip to its resting position");
        assert_eq!(h.state().ink_stroke_count(), 0, "switching tools through overlapping chrome leaves the paper untouched");
    }
}

// ---------------------------------------------------------------------------------------------
// 3. All-theme contrast and offscreen verification of the ceramic tray pen.
// ---------------------------------------------------------------------------------------------

#[test]
fn nib_colours_pass_all_themes_and_the_tray_renders_a_banded_ceramic_pen() {
    let themes = Theme::all();
    assert_eq!(themes.len(), 26);
    for theme in themes {
        let tokens: Tokens = theme.tokens();
        for rgb in NIB_COLOURS {
            for active in [false, true] {
                let c: NibColors = nib_colors_for_theme(&tokens, rgb, active);
                let stroke_k = contrast(c.barrel_stroke, tokens.panel);
                assert!(stroke_k >= 3.0, "{} {:?} active={active}: barrel_stroke contrast {stroke_k:.2} < 3.0", theme.label(), rgb);
                let band_k = contrast(c.band_stroke, c.barrel_fill);
                assert!(band_k >= 2.2, "{} {:?} active={active}: band_stroke contrast {band_k:.2} < 2.2", theme.label(), rgb);
            }
        }
    }

    let (_tmp, mut h, _page) = studio_with_title("p6-upright-gpu", "Harmonic Oscillator Notes", true);
    run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
    open_case(&mut h);
    h.state_mut().set_theme(Theme::DEFAULT);
    let slots = case_pen_slots(&h);
    let red = slots[1].0;
    click(&mut h, red.center());
    assert!(case_pen_slots(&h)[1].1);
    save_visual_png(&render_case(&mut h), "d6_bottom_dock_upright_nibs.png");

    // Sample the resting red pen so its coloured selection ring does not count as ink.
    click(&mut h, slots[0].0.center());
    assert!(!case_pen_slots(&h)[1].1);
    let img = render_case(&mut h);
    let ppp = h.ctx.pixels_per_point();
    let mut red_rows = std::collections::BTreeMap::new();
    for (_, y) in ink_pixels(&img, red, ppp, red_ink) {
        *red_rows.entry(y).or_insert(0_u32) += 1;
    }
    let rows: Vec<_> = red_rows.keys().copied().collect();
    let &[tip_end, band_start] = rows.windows(2).max_by_key(|pair| pair[1] - pair[0]).expect("red tip and red band have painted pixels") else {
        panic!("expected a pair of rows");
    };
    assert!(band_start - tip_end >= 3, "a ceramic gap separates the coloured tip and band: {red_rows:?}");
    let tip_width = red_rows.range(..=tip_end).map(|(_, width)| *width).max().expect("coloured writing tip");
    let band_width = red_rows.range(band_start..).map(|(_, width)| *width).max().expect("coloured barrel band");
    assert!(band_width > tip_width, "the ceramic barrel is wider than the tapered writing tip");

    let mid_x = (red.center().x * ppp).round() as u32;
    let mid_y = tip_end.midpoint(band_start);
    let mid = img.get_pixel(mid_x, mid_y);
    let mid_colour = Color32::from_rgb(mid[0], mid[1], mid[2]);
    let light = Theme::DEFAULT.tokens();
    let ceramic = mix(light.editor, light.surface_elevated, 0.30);
    assert!(!red_ink(mid) && manhattan(mid_colour, ceramic) <= 45, "the gap is the ceramic body ({mid_colour:?}, expected {ceramic:?})");

    if std::env::var_os("NOCTURNE_UI_VISUAL_DIR").is_some() {
        run(&mut h, "ui.toolbar_dock", &[("edge", "top")]);
        if let Ok(top_img) = support::gpu::render(&mut h) {
            save_visual_png(&top_img, "d6_top_dock_title_clearance.png");
        }
        run(&mut h, "ui.toolbar_dock", &[("edge", "left")]);
        open_tool_settings(&mut h);
        if let Ok(left_img) = support::gpu::render(&mut h) {
            save_visual_png(&left_img, "d6_left_dock_tool_settings.png");
        }
        let close = named(&h, "Close").expect("Close Tool Settings").center();
        click(&mut h, close);
        run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
        h.state_mut().set_theme(Theme { mode: Mode::Dark, accent: Accent::Default });
        steps(&mut h, 3);
        if let Ok(dark_img) = support::gpu::render(&mut h) {
            save_visual_png(&dark_img, "d6_dark_theme_dock.png");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// 4. Picture and Math OCR in `ink.configure_tools`, Tool Settings, and deterministic dock actions.
// ---------------------------------------------------------------------------------------------

#[test]
fn picture_and_math_ocr_are_configurable_case_shortcuts_with_deterministic_actions() {
    let (_tmp, mut h, _page) = studio_with_title("p6-dock-picture-ocr", "Harmonic Oscillator Notes", false);
    run(&mut h, "ui.toolbar_dock", &[("edge", "bottom")]);
    open_case(&mut h);

    run(&mut h, "ink.configure_tools", &[("tools", "picture,math_ocr,-shapes")]);
    let saved_roster = h.state().session().studio_options().roster.write();
    assert!(saved_roster.starts_with("picture,math_ocr,"), "roster order saved: {saved_roster}");
    assert!(saved_roster.contains("-shapes"), "hidden shapes saved: {saved_roster}");

    let bar = tool_bar(&h);
    let pic_btn = in_rect(&h, "Insert picture", bar).expect("Insert picture button on dock");
    let ocr_btn = in_rect(&h, "Recognise equation", bar).expect("Recognise equation button on dock");
    assert!(pic_btn.center().x < ocr_btn.center().x, "Insert picture precedes Recognise equation: {pic_btn:?} vs {ocr_btn:?}");
    assert!(in_rect(&h, "Shapes", bar).is_none(), "hidden Shapes tool is omitted from dock");

    // Picture and Math OCR can be enabled or hidden in the tool roster.
    open_tool_settings(&mut h);
    let tools = reveal(&mut h, "Pencil case tools");
    click(&mut h, tools);
    let picture = reveal(&mut h, "Picture");
    click(&mut h, picture);
    assert!(h.state().session().studio_options().roster.write().contains("-picture"));
    let picture = reveal(&mut h, "Picture");
    click(&mut h, picture);
    assert!(h.state().session().studio_options().roster.write().starts_with("picture,math_ocr,"));
    let _ = reveal(&mut h, "Math OCR");
    let close = named(&h, "Close").expect("Close button in Tool Settings").center();
    click(&mut h, close);
    steps(&mut h, 2);
    assert!(area(&h, "studio-tool-settings").is_none(), "Tool Settings closed");

    // When math_ocr_enabled == false, tapping "Recognise equation" opens Tool Settings without enabling OCR.
    assert!(!OcrConfig::load(&h.state().session().settings).enabled, "Math OCR starts disabled by default");
    let ocr_center = in_rect(&h, "Recognise equation", tool_bar(&h)).expect("Recognise equation button").center();
    click(&mut h, ocr_center);
    assert!(area(&h, "studio-tool-settings").is_some(), "tapping Recognise equation while disabled opens Tool Settings");
    let _ = reveal(&mut h, "Recognise handwritten equations");
    assert!(!OcrConfig::load(&h.state().session().settings).enabled, "opening Tool Settings must not silently enable Math OCR");

    let close_again = named(&h, "Close").expect("Close button in Tool Settings").center();
    click(&mut h, close_again);
    steps(&mut h, 2);

    // Enable Math OCR with zero ink held: tapping "Recognise equation" switches pointer to lasso.
    run(&mut h, "ink.math_ocr_toggle", &[("enabled", "true")]);
    assert!(OcrConfig::load(&h.state().session().settings).enabled);
    h.state_mut().ribbon_act_for_test(ribbon::Act::InkPen(0));
    steps(&mut h, 2);
    assert_eq!(h.state().inspect(&h.ctx)["ink"]["pointer"], "draw");
    assert_eq!(h.state().inspect(&h.ctx)["ink"]["holding"], 0);

    let ocr_enabled_center = in_rect(&h, "Recognise equation", tool_bar(&h)).expect("Recognise equation button").center();
    click(&mut h, ocr_enabled_center);
    assert!(area(&h, "studio-tool-settings").is_none(), "enabled Math OCR dock button does not reopen Tool Settings");
    assert_eq!(h.state().inspect(&h.ctx)["ink"]["pointer"], "lasso", "with no ink held, Recognise equation switches pointer to lasso");
}

// ---------------------------------------------------------------------------------------------
// 5. `< 600`-line module split guard and re-export verification.
// ---------------------------------------------------------------------------------------------

#[test]
fn tablet_chrome_modules_and_phase6_test_stay_under_600_lines() {
    let chrome_lines = include_str!("../src/tablet_chrome.rs").lines().count();
    let dock_lines = include_str!("../src/tablet_dock.rs").lines().count();
    let nibs_lines = include_str!("../src/tablet_nibs.rs").lines().count();
    let test_lines = include_str!("ipad_studio_v2_phase6.rs").lines().count();

    assert!(chrome_lines < 600, "tablet_chrome.rs must stay under 600 lines, got {chrome_lines}");
    assert!((20..600).contains(&dock_lines), "tablet_dock.rs must be non-empty and under 600 lines, got {dock_lines}");
    assert!((20..600).contains(&nibs_lines), "tablet_nibs.rs must be non-empty and under 600 lines, got {nibs_lines}");
    assert!(test_lines < 600, "ipad_studio_v2_phase6.rs must stay under 600 lines, got {test_lines}");

    let view = Rect::from_min_max(pos2(0.0, 0.0), pos2(1180.0, 820.0));
    assert_eq!(nearest_dock(view, pos2(590.0, 810.0)), ToolbarDock::Bottom);
    assert_eq!(nearest_dock(view, pos2(590.0, 10.0)), ToolbarDock::Top);
    assert_eq!(nearest_dock(view, pos2(10.0, 410.0)), ToolbarDock::Left);
    assert_eq!(nearest_dock(view, pos2(1170.0, 410.0)), ToolbarDock::Right);
    assert_eq!(UiLayoutMode::parse("tablet"), Some(UiLayoutMode::TabletStudio));
    assert_eq!(UiLayoutMode::parse("auto"), Some(UiLayoutMode::TabletStudio));
    assert_eq!(UiLayoutMode::default(), UiLayoutMode::TabletStudio);
}
