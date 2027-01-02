use egui::{Pos2, Rect, Vec2};
use nocturne_engine::{InkActiveMode, Session};
use nocturne_ios::edit_menu::{
    EditMenuAction, EditMenuBridgeState, EditMenuCapabilities, build_menu_items, compute_menu_target_rect, is_long_press_near_caret,
    should_present_native_edit_menu,
};
use nocturne_ios::gestures::{
    GestureBridgeState, GestureRect, OFFSCREEN_RELEASE_POS, PureInputEvent, PureTouchPhase, compute_incremental_pan, compute_incremental_pinch,
    egui_overlay_blocks_native_gesture, filter_pure_events, filter_pure_events_with_stylus_ids, should_begin_native_pan, should_begin_native_pinch,
    should_inject_canvas_long_press,
};
use nocturne_ios::keyboard::compute_soft_keyboard_state;
use nocturne_ios::pencil::{PencilBridgeState, PencilCommand, PencilPreferredAction, PencilSqueezePhase};
use nocturne_ios::text_input::{
    TextDocumentModel, TextEditAction, TextEditCommand, caret_rect_or_fallback, dispatch_pending_text_commands,
    dispatch_pending_text_commands_with_context, indirect_scribble_target_rect, lock_arrow_focus_if_ready, push_key_press_release, route_ime_to_egui,
    split_insert_text_commands, utf16_len,
};
use nocturne_model::NodeKind;
use nocturne_store::{Node, Settings, testing::TempDir};
use nocturne_ui_egui::clipboard::{Board, Picture};
use nocturne_ui_egui::stylus::Stylus;
use nocturne_ui_egui::touch_ux::{MAX_ZOOM_PERCENT, MIN_ZOOM_PERCENT, TouchLongPress};
use nocturne_ui_egui::{NocturneApp, PlatformEditAction, pagemenu};
use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::rc::Rc;

#[derive(Clone, Default)]
struct SharedClipboard(Rc<RefCell<Option<String>>>);

impl Board for SharedClipboard {
    fn text(&mut self) -> Option<String> {
        self.0.borrow().clone()
    }

    fn html(&mut self) -> Option<String> {
        None
    }

    fn picture(&mut self) -> Option<Picture> {
        None
    }

    fn has_picture(&mut self) -> bool {
        false
    }

    fn set_text(&mut self, text: &str) -> Result<(), String> {
        *self.0.borrow_mut() = Some(text.to_owned());
        Ok(())
    }

    fn set_html(&mut self, _html: &str, text: &str) -> Result<(), String> {
        *self.0.borrow_mut() = Some(text.to_owned());
        Ok(())
    }
}

fn first_section_path(nodes: &[Node]) -> Option<std::path::PathBuf> {
    for node in nodes {
        if node.info.kind == NodeKind::Section {
            return Some(node.path.clone());
        }
        if let Some(found) = first_section_path(&node.children) {
            return Some(found);
        }
    }
    None
}

fn make_test_app(label: &str) -> (TempDir, NocturneApp, SharedClipboard) {
    let dir = TempDir::new(label);
    let notebooks = dir.path().join("notebooks");
    let settings_path = dir.path().join("settings.toml");
    fs::create_dir_all(&notebooks).expect("create notebooks");
    let settings = Settings::at(&settings_path);
    settings.set("privacy_welcome_seen", "true").expect("set privacy_welcome_seen");
    let mut session = Session::new(&notebooks, settings).expect("create session");
    session.run("notebook.create", &[("name".to_owned(), "Notes".to_owned())].into_iter().collect()).expect("create notebook");
    let section_dir = first_section_path(session.tree()).expect("default section created by notebook.create");
    let page_out = session
        .run(
            "node.create",
            &[
                ("parent".to_owned(), section_dir.to_string_lossy().into_owned()),
                ("kind".to_owned(), "page".to_owned()),
                ("title".to_owned(), "Scratch".to_owned()),
                ("format".to_owned(), "cmgfm".to_owned()),
            ]
            .into_iter()
            .collect(),
        )
        .expect("create cmgfm page");
    let nocturne_engine::Output::Path(page_dir) = page_out else {
        panic!("expected Output::Path from node.create, got {page_out:?}");
    };
    session
        .run(
            "page.save",
            &[("path".to_owned(), page_dir.to_string_lossy().into_owned()), ("body".to_owned(), "Start\n".to_owned())].into_iter().collect(),
        )
        .expect("seed page body");
    let clip = SharedClipboard::default();
    let mut app = NocturneApp::new(session).with_clipboard(Box::new(clip.clone()));
    app.open_path(&page_dir.to_string_lossy());
    (dir, app, clip)
}

#[test]
fn pencil_bridge_drains_double_tap_and_squeeze_into_nocturne_eraser_toggle() {
    let (_dir, mut app, _clip) = make_test_app("ios-bridge-pencil");
    assert_ne!(app.session().ink_tool_state().active_mode, InkActiveMode::Erase);

    let mut pencil = PencilBridgeState::new();
    assert_eq!(pencil.record_tap(PencilPreferredAction::Ignore), PencilCommand::Ignore);
    assert_eq!(pencil.record_squeeze(PencilPreferredAction::SwitchEraser, PencilSqueezePhase::Began), PencilCommand::Ignore);
    assert_eq!(pencil.record_squeeze(PencilPreferredAction::SwitchEraser, PencilSqueezePhase::Changed), PencilCommand::Ignore);
    assert_eq!(pencil.record_tap(PencilPreferredAction::SwitchEraser), PencilCommand::ToggleEraser);
    assert_eq!(pencil.record_squeeze(PencilPreferredAction::SwitchPrevious, PencilSqueezePhase::Ended), PencilCommand::ToggleEraser);

    let count = pencil.take_toggle_eraser_count();
    assert_eq!(count, 2);
    assert_eq!(pencil.take_toggle_eraser_count(), 0);

    // First toggle activates eraser; second restores previous writing tool.
    app.toggle_eraser_tool();
    assert_eq!(app.session().ink_tool_state().active_mode, InkActiveMode::Erase);
    app.toggle_eraser_tool();
    assert_eq!(app.session().ink_tool_state().active_mode, InkActiveMode::Draw);
}

#[test]
fn gesture_bridge_and_finger_drawing_coordinate_pan_pinch_and_pencil_passthrough() {
    let (_dir, mut app, _clip) = make_test_app("ios-bridge-gestures");
    assert!(!app.is_finger_drawing());

    // Default (`!finger_drawing`): 1-finger pan begins inside canvas and preserves Apple Pencil.
    let mut gstate = GestureBridgeState {
        finger_drawing: app.is_finger_drawing(),
        canvas_rect: Some(GestureRect::from_bounds([100.0, 100.0, 900.0, 700.0])),
        egui_using_pointer: false,
        ..Default::default()
    };
    assert!(should_begin_native_pan(1, gstate.finger_drawing, gstate.point_in_canvas(300.0, 300.0), gstate.egui_using_pointer));
    assert!(!should_begin_native_pan(1, gstate.finger_drawing, gstate.point_in_canvas(20.0, 300.0), gstate.egui_using_pointer));
    assert!(should_begin_native_pinch(2, gstate.point_in_canvas(300.0, 300.0), gstate.egui_using_pointer));

    gstate.pan_active = true;
    gstate.pinch_active = true;
    gstate.needs_pointer_release = true;

    let [dx, dy] = compute_incremental_pan(12.0, -40.0);
    gstate.accumulate_pan(dx, dy);
    let (scale, focal) = compute_incremental_pinch(1.5, Some([400.0, 350.0])).expect("valid pinch");
    gstate.accumulate_pinch(scale, focal);

    if let Some([pdx, pdy]) = gstate.drain_pan_delta() {
        app.apply_external_pan(Vec2::new(pdx, pdy));
    }
    if let Some((pscale, pfocal)) = gstate.drain_pinch() {
        app.apply_external_pinch_zoom(pscale, pfocal.map(|[x, y]| Pos2::new(x, y)));
    }
    assert_eq!(app.zoom_percent(), 150);

    // Clamp zoom bounds across extreme pinch gestures.
    app.apply_external_pinch_zoom(10.0, None);
    assert_eq!(app.zoom_percent(), MAX_ZOOM_PERCENT);
    app.apply_external_pinch_zoom(0.05, None);
    assert_eq!(app.zoom_percent(), MIN_ZOOM_PERCENT);

    // Active pan/pinch suppresses finger events & Zoom while passing Apple Pencil through.
    let pencil_ev = PureInputEvent::Touch { device_id: 1, id: 77, phase: PureTouchPhase::Move, pos: [450.0, 400.0], force: Some(0.6) };
    let mut events = vec![
        PureInputEvent::Touch { device_id: 0, id: 1, phase: PureTouchPhase::Move, pos: [200.0, 220.0], force: None },
        PureInputEvent::PointerMoved([200.0, 220.0]),
        PureInputEvent::Zoom(1.2),
        pencil_ev,
    ];
    filter_pure_events(&mut events, &mut gstate, true, false);
    assert_eq!(events, vec![pencil_ev]);

    // When Finger drawing is enabled, 1-finger pan yields to drawing while 2-finger pan remains active.
    app.set_finger_drawing(true);
    assert!(app.is_finger_drawing());
    assert!(!should_begin_native_pan(1, app.is_finger_drawing(), true, false));
    assert!(should_begin_native_pan(2, app.is_finger_drawing(), true, false));
    let _ = OFFSCREEN_RELEASE_POS;
}

#[test]
fn text_input_edit_menu_and_keyboard_visibility_integrate_cleanly() {
    let (_dir, mut app, clip) = make_test_app("ios-bridge-text");
    let mut doc = TextDocumentModel::new();
    let mut menu = EditMenuBridgeState::new();

    // Docked vs floating keyboard coordination drives formatting-bar visibility state.
    let (vis_docked, inset_docked) = compute_soft_keyboard_state(1024.0, Some((0.0, 710.0, 768.0, 314.0)), 20.0);
    assert!(vis_docked);
    assert!((inset_docked - 314.0).abs() < 1e-4);
    app.set_soft_keyboard_visible(vis_docked, inset_docked);

    let (vis_float, inset_float) = compute_soft_keyboard_state(1024.0, Some((200.0, 360.0, 320.0, 280.0)), 20.0);
    assert!(vis_float);
    assert!((inset_float - 20.0).abs() < 1e-4);

    // Split newlines into InsertText + PressEnter before dispatching to NocturneApp.
    let cmds = doc.insert_text("Alpha\nBeta");
    assert_eq!(
        cmds,
        vec![TextEditCommand::InsertText("Alpha".to_owned()), TextEditCommand::PressEnter, TextEditCommand::InsertText("Beta".to_owned()),]
    );
    assert_eq!(
        split_insert_text_commands("x\r\ny"),
        vec![TextEditCommand::InsertText("x".to_owned()), TextEditCommand::PressEnter, TextEditCommand::InsertText("y".to_owned()),]
    );

    app.insert_platform_text("Alpha");
    app.insert_platform_text("!");
    app.delete_backward_platform();
    assert!(
        app.body().is_some_and(|b| b.contains("Alpha")),
        "expected Alpha in body, got body={:?}, caret={:?}",
        app.body(),
        app.keyboard_caret_rect()
    );

    // Edit menu capability & presentation gating with TouchLongPress.
    let mut lp = TouchLongPress::default();
    let press = egui::Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(1),
        phase: egui::TouchPhase::Start,
        pos: Pos2::new(240.0, 300.0),
        force: None,
    };
    assert_eq!(lp.update(0.0, &[press]), None);
    let fired = lp.update(0.55, &[]).expect("long press fires");
    assert!(should_present_native_edit_menu(true, true));
    let target = compute_menu_target_rect(Some([240.0, 300.0, 2.0, 18.0]), Some([fired.x, fired.y]));
    menu.set_presentation(target, EditMenuCapabilities { has_selection: true, can_paste: true, is_writable: true });
    assert_eq!(build_menu_items(true, true, true).len(), 5);

    // SelectAll + Copy -> Paste roundtrip through NocturneApp platform edit hooks.
    app.apply_platform_edit_action(PlatformEditAction::SelectAll);
    assert_eq!(app.selected_text_for_platform(), "StartAlpha");
    app.apply_platform_edit_action(PlatformEditAction::Copy);
    assert_eq!(clip.0.borrow().as_deref(), Some("StartAlpha"));

    // Caret sanitization and Scribble gating respect pointer_is_write.
    assert_eq!(caret_rect_or_fallback(None, [0.0, 0.0, 1024.0, 768.0]), [512.0, 192.0, 2.0, 18.0]);
    assert!(indirect_scribble_target_rect(Some([240.0, 300.0, 2.0, 18.0]), true).is_some());
    assert!(indirect_scribble_target_rect(Some([240.0, 300.0, 2.0, 18.0]), false).is_none());
    let _ = Rect::from_min_size(Pos2::ZERO, Vec2::new(10.0, 10.0));
    let _ = EditMenuAction::Paste;
}

fn step_app_frame(ctx: &egui::Context, app: &mut NocturneApp, mut raw_input: egui::RawInput) {
    raw_input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 768.0)));
    raw_input.events.extend(app.take_events());
    let mut out = ctx.run_ui(raw_input, |ui| {
        app.show(ui);
    });
    out.textures_delta.clear();
}

#[test]
fn canvas_click_and_drag_widget_does_not_block_native_pan_or_pinch() {
    let ctx = egui::Context::default();
    let press_pos = Pos2::new(400.0, 300.0);

    // Frame 0: Layout canvas widgets (`open-paper` Sense::click + `ink-layer` Sense::click_and_drag)
    // so egui records their hit-test rects for the next frame's press.
    let raw0 = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 768.0))), ..Default::default() };
    let mut out0 = ctx.run_ui(raw0, |ui| {
        let rect = ui.available_rect_before_wrap();
        ui.interact(rect, ui.scope_id().with("open-paper"), egui::Sense::click());
        ui.interact(rect, ui.scope_id().with("ink-layer"), egui::Sense::click_and_drag());
    });
    out0.textures_delta.clear();

    // Frame 1: Touch-down (`PointerButton::Primary` pressed) over the canvas widgets.
    let mut raw1 = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 768.0))), ..Default::default() };
    raw1.events.push(egui::Event::PointerMoved(press_pos));
    raw1.events.push(egui::Event::PointerButton {
        pos: press_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    let mut out1 = ctx.run_ui(raw1, |ui| {
        let rect = ui.available_rect_before_wrap();
        ui.interact(rect, ui.scope_id().with("open-paper"), egui::Sense::click());
        ui.interact(rect, ui.scope_id().with("ink-layer"), egui::Sense::click_and_drag());
    });
    out1.textures_delta.clear();

    // `ctx.egui_is_using_pointer()` IS true because touch-down set potential_click_id/potential_drag_id,
    // which previously killed native UIKit pan/pinch!
    assert!(ctx.egui_is_using_pointer());

    let blocked = egui_overlay_blocks_native_gesture(&ctx, false, Some(press_pos));
    assert!(!blocked, "canvas Sense::click_and_drag must NOT block native pan/pinch");
    assert!(should_begin_native_pan(1, false, true, blocked));
    assert!(should_begin_native_pinch(2, true, blocked));

    // When show_source is active, native gestures yield.
    assert!(egui_overlay_blocks_native_gesture(&ctx, true, Some(press_pos)));

    // When a Foreground overlay covers the pointer position, native gestures yield.
    for _ in 0..2 {
        let mut raw2 = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 768.0))), ..Default::default() };
        raw2.events.push(egui::Event::PointerMoved(press_pos));
        let mut out2 = ctx.run_ui(raw2, |ui| {
            egui::Area::new(ui.scope_id().with("overlay-menu")).order(egui::Order::Foreground).fixed_pos(Pos2::new(350.0, 250.0)).show(
                ui.ctx(),
                |ui| {
                    ui.allocate_exact_size(Vec2::new(140.0, 120.0), egui::Sense::click());
                },
            );
        });
        out2.textures_delta.clear();
    }
    let blocked_overlay = egui_overlay_blocks_native_gesture(&ctx, false, Some(press_pos));
    assert!(blocked_overlay);
    assert!(!should_begin_native_pan(1, false, true, blocked_overlay));
    assert!(!should_begin_native_pinch(2, true, blocked_overlay));
}

#[test]
fn touch_phase_end_during_active_pan_unblocks_long_press_and_clears_stylus() {
    // 1. TouchPhase::End while pan_active == true must pass through to TouchLongPress.
    let mut gstate = GestureBridgeState { pan_active: true, ..Default::default() };
    let mut lp = TouchLongPress::default();
    let f1_start = PureInputEvent::Touch { device_id: 0, id: 1, phase: PureTouchPhase::Start, pos: [200.0, 200.0], force: None };
    let f1_end = PureInputEvent::Touch { device_id: 0, id: 1, phase: PureTouchPhase::End, pos: [200.0, 200.0], force: None };
    assert_eq!(
        lp.update(
            0.0,
            &[egui::Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(1),
                phase: egui::TouchPhase::Start,
                pos: Pos2::new(200.0, 200.0),
                force: None
            }]
        ),
        None
    );

    let mut frame_end = vec![f1_end];
    filter_pure_events(&mut frame_end, &mut gstate, false, false);
    assert_eq!(frame_end, vec![f1_end]);
    assert_eq!(
        lp.update(
            0.1,
            &[egui::Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(1),
                phase: egui::TouchPhase::End,
                pos: Pos2::new(200.0, 200.0),
                force: None
            }]
        ),
        None
    );

    // Subsequent single-finger long-press must still fire because contact #1 was not leaked.
    let _ = f1_start;
    assert_eq!(
        lp.update(
            1.0,
            &[egui::Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(2),
                phase: egui::TouchPhase::Start,
                pos: Pos2::new(220.0, 220.0),
                force: None
            }]
        ),
        None
    );
    assert_eq!(lp.update(1.55, &[]), Some(Pos2::new(220.0, 220.0)));

    // 2. Stylus TouchId Move/End with force: None during pan_active == true clears Stylus::has_active_stylus().
    let mut stylus = Stylus::default();
    let mut stylus_gstate = GestureBridgeState { pan_active: true, needs_pointer_release: true, ..Default::default() };
    let mut active_ids = BTreeSet::from([99u64]);

    let p_start = egui::Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(99),
        phase: egui::TouchPhase::Start,
        pos: Pos2::new(300.0, 300.0),
        force: Some(0.4),
    };
    stylus.update(&[p_start]);
    assert!(stylus.has_active_stylus());

    let mut pure_move = vec![PureInputEvent::Touch { device_id: 1, id: 99, phase: PureTouchPhase::Move, pos: [310.0, 310.0], force: None }];
    filter_pure_events_with_stylus_ids(&mut pure_move, &mut stylus_gstate, true, &active_ids);
    assert_eq!(pure_move.len(), 1);
    stylus.update(&[egui::Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(99),
        phase: egui::TouchPhase::Move,
        pos: Pos2::new(310.0, 310.0),
        force: None,
    }]);
    assert!(stylus.has_active_stylus());

    let mut pure_end = vec![PureInputEvent::Touch { device_id: 1, id: 99, phase: PureTouchPhase::End, pos: [315.0, 315.0], force: None }];
    filter_pure_events_with_stylus_ids(&mut pure_end, &mut stylus_gstate, true, &active_ids);
    assert_eq!(pure_end.len(), 1);
    active_ids.clear();
    stylus.update(&[egui::Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(99),
        phase: egui::TouchPhase::End,
        pos: Pos2::new(315.0, 315.0),
        force: None,
    }]);
    assert!(!stylus.has_active_stylus(), "Stylus must not get stuck active after force: None TouchPhase::End");
}

#[test]
fn long_press_away_from_caret_opens_pagemenu_while_near_caret_presents_edit_menu() {
    let (_dir, mut app, _clip) = make_test_app("ios-bridge-long-press");
    let ctx = egui::Context::default();

    ctx.set_os(egui::os::OperatingSystem::IOS);
    focus_block_zero(&ctx, &mut app);
    let page = app.page_rect().expect("page_rect populated");
    let caret = app.keyboard_caret_rect().expect("caret focused after clicking block 0");
    let caret_arr = [caret.min.x, caret.min.y, caret.width(), caret.height()];
    let page_arr = [page.min.x, page.min.y, page.width(), page.height()];

    // Long-press right next to caret -> native EditMenu allowed.
    let near_pos = [caret.min.x + 12.0, caret.min.y + 6.0];
    assert!(is_long_press_near_caret(near_pos, Some(caret_arr), Some(page_arr)));
    assert!(should_present_native_edit_menu(true, true));

    // Long-press on empty canvas above the dock, away from the caret.
    let canvas_pos = Pos2::new(page.center().x, page.max.y - 148.0);
    assert!(!is_long_press_near_caret([canvas_pos.x, canvas_pos.y], Some(caret_arr), Some(page_arr)));

    let mut secondary_raw = egui::RawInput::default();
    secondary_raw.events.push(egui::Event::PointerMoved(canvas_pos));
    secondary_raw.events.push(egui::Event::PointerButton {
        pos: canvas_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    secondary_raw.events.push(egui::Event::PointerButton {
        pos: canvas_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    step_app_frame(&ctx, &mut app, secondary_raw);
    assert!(pagemenu::is_open(&ctx), "pagemenu must open when long-press falls outside caret proximity");
}

#[test]
fn multiline_insert_text_and_marked_composition_preserve_blocks_in_nocturne_app() {
    let (_dir, mut app, _clip) = make_test_app("ios-bridge-multiline-ime");
    let ctx = egui::Context::default();

    ctx.set_os(egui::os::OperatingSystem::IOS);
    focus_block_zero(&ctx, &mut app);

    // SelectAll + Delete to start with an empty block 0, then dispatch "Alpha\nBeta".
    let mut doc = TextDocumentModel::new();
    let mut queue = VecDeque::new();
    let mut preedit = false;
    app.apply_platform_edit_action(PlatformEditAction::SelectAll);
    app.delete_backward_platform();
    queue.extend(doc.insert_text("Alpha\nBeta"));

    // Frame A: inserts "Alpha", pushes Key::Enter, pauses queue before "Beta".
    let mut frame_a = egui::RawInput::default();
    let needs_repaint = dispatch_pending_text_commands(&mut queue, false, &mut preedit, &mut app, &mut frame_a, || None);
    assert!(needs_repaint);
    assert_eq!(queue, VecDeque::from(vec![TextEditCommand::InsertText("Beta".to_owned())]));
    step_app_frame(&ctx, &mut app, frame_a);

    // Frame B: after Key::Enter created block 1, drains "Beta" into block 1.
    let mut frame_b = egui::RawInput::default();
    let more = dispatch_pending_text_commands(&mut queue, false, &mut preedit, &mut app, &mut frame_b, || None);
    assert!(!more);
    assert!(queue.is_empty());
    step_app_frame(&ctx, &mut app, frame_b);

    let blocks = app.editor_blocks();
    assert!(blocks.len() >= 2, "expected 2 blocks after Alpha\\nBeta, got {blocks:?}");
    assert!(app.body().is_some_and(|b| b.contains("Alpha\n\nBeta") || (b.contains("Alpha") && b.contains("Beta"))));
    assert!(!app.body().is_some_and(|b| b.contains("AlphaBeta")), "Alpha and Beta must NOT be concatenated in one block: {:?}", app.body());

    // Marked composition: setMarkedText("nihao") + deleteBackward cancels without corrupting "Beta",
    // then setMarkedText("nihao") + unmarkText commits "nihao".
    let cmd_mark1 = doc.set_marked_text(Some("nihao"), (5, 5));
    queue.push_back(cmd_mark1);
    queue.extend(doc.delete_backward());
    let mut frame_c = egui::RawInput::default();
    dispatch_pending_text_commands(&mut queue, false, &mut preedit, &mut app, &mut frame_c, || None);
    step_app_frame(&ctx, &mut app, frame_c);
    assert!(app.body().is_some_and(|b| b.contains("Beta")), "deleteBackward on uncommitted marked text must not delete Beta: {:?}", app.body());

    let cmd_mark2 = doc.set_marked_text(Some(" nihao"), (6, 6));
    queue.push_back(cmd_mark2);
    if let Some(unmark_cmd) = doc.unmark_text() {
        queue.push_back(unmark_cmd);
    }
    let mut frame_d = egui::RawInput::default();
    dispatch_pending_text_commands(&mut queue, false, &mut preedit, &mut app, &mut frame_d, || None);
    step_app_frame(&ctx, &mut app, frame_d);
    assert!(app.body().is_some_and(|b| b.contains("Beta nihao")), "unmarkText must commit marked composition into NocturneApp, got {:?}", app.body());
}

fn focus_block_zero(ctx: &egui::Context, app: &mut NocturneApp) {
    step_app_frame(ctx, app, egui::RawInput::default());
    let page = app.page_rect().expect("page_rect populated");
    let origin = app.editor_origin().unwrap_or(page.min);
    let tap_pos = Pos2::new(origin.x + 24.0, origin.y + 24.0);
    let mut click_raw = egui::RawInput::default();
    click_raw.events.push(egui::Event::PointerMoved(tap_pos));
    click_raw.events.push(egui::Event::PointerButton {
        pos: tap_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    click_raw.events.push(egui::Event::PointerButton {
        pos: tap_pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    step_app_frame(ctx, app, click_raw);
    step_app_frame(ctx, app, egui::RawInput::default());
    assert!(app.keyboard_caret_rect().is_some(), "expected focused caret in block 0");
}

fn drain_queue_with_focus_lock(ctx: &egui::Context, app: &mut NocturneApp, queue: &mut VecDeque<TextEditCommand>) {
    let mut focus_wait = 0u8;
    let mut preedit = false;
    for _ in 0..64 {
        let mut raw = egui::RawInput::default();
        if app.keyboard_caret_rect().is_some() {
            let _ = lock_arrow_focus_if_ready(ctx);
        }
        let repaint = dispatch_pending_text_commands_with_context(Some(ctx), &mut focus_wait, queue, false, &mut preedit, app, &mut raw, || None);
        step_app_frame(ctx, app, raw);
        if queue.is_empty() && !repaint {
            break;
        }
    }
    assert!(queue.is_empty(), "text command queue did not drain cleanly: {queue:?}");
}

#[test]
fn native_page_selection_targets_mixed_script_clusters_before_paste_and_typing() {
    let (_dir, mut app, clip) = make_test_app("ios-native-page-selection");
    let ctx = egui::Context::default();
    let start = "Start שָׁ ";
    focus_block_zero(&ctx, &mut app);
    app.apply_platform_edit_action(PlatformEditAction::SelectAll);
    app.insert_platform_text(&format!("{start}👩‍💻 123 end"));
    step_app_frame(&ctx, &mut app, egui::RawInput::default());

    let mut doc = TextDocumentModel::new();
    let (target, field) = app.platform_text_document(&ctx, false).expect("body text and selection");
    doc.sync_platform_document(&target, &field.text, field.selection, false);
    assert_eq!(doc.text(), format!("{start}👩‍💻 123 end"));
    let emoji = utf16_len(start);
    let select = doc.select_platform_range(emoji + 1, emoji + 3).expect("select the whole emoji");
    let mut queue = VecDeque::from([select]);
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);
    assert_eq!(doc.selected_text(), "👩‍💻");
    assert_eq!(app.selected_text_for_platform(), "👩‍💻");

    *clip.0.borrow_mut() = Some("Pasted".into());
    queue.push_back(TextEditCommand::EditAction(TextEditAction::Paste));
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);
    let (target, field) = app.platform_text_document(&ctx, false).expect("updated body");
    doc.sync_platform_document(&target, &field.text, field.selection, false);
    assert_eq!(doc.text(), format!("{start}Pasted 123 end"));

    // The UTF-16 position between a Hebrew letter and its marks also snaps to a whole glyph.
    let hebrew = utf16_len("Start ");
    queue.extend(doc.select_platform_range(hebrew + 1, hebrew + 2));
    queue.extend(doc.insert_text("שלום"));
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);
    assert_eq!(first_block_text(&app).as_deref(), Some("Start שלום Pasted 123 end"));

    // A replacement at a different location uses logical offsets, even to the other side of RTL text.
    let (target, field) = app.platform_text_document(&ctx, false).expect("updated selection");
    doc.sync_platform_document(&target, &field.text, field.selection, false);
    queue.extend(doc.replace_range(0, utf16_len("Start"), "Finish"));
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);
    assert_eq!(first_block_text(&app).as_deref(), Some("Finish שלום Pasted 123 end"));

    let (target, field) = app.platform_text_document(&ctx, false).expect("body after replacement");
    doc.sync_platform_document(&target, &field.text, field.selection, false);
    queue.extend(doc.insert_text("👩‍💻"));
    queue.extend(doc.delete_backward());
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);
    assert_eq!(first_block_text(&app).as_deref(), Some("Finish שלום Pasted 123 end"));
}

#[test]
fn native_page_selection_preserves_offsets_when_the_text_window_is_trimmed() {
    let (_dir, mut app, _clip) = make_test_app("ios-native-trimmed-selection");
    let ctx = egui::Context::default();
    let prefix = "x".repeat(4200);
    focus_block_zero(&ctx, &mut app);
    app.apply_platform_edit_action(PlatformEditAction::SelectAll);
    app.insert_platform_text(&format!("{prefix}😀 tail"));
    step_app_frame(&ctx, &mut app, egui::RawInput::default());

    let mut doc = TextDocumentModel::new();
    let (target, field) = app.platform_text_document(&ctx, false).expect("body text");
    doc.sync_platform_document(&target, &field.text, field.selection, false);
    assert!(doc.text().len() < field.text.len());
    let start = doc.utf16_len() - utf16_len("😀 tail");
    let mut queue = VecDeque::new();
    queue.extend(doc.select_platform_range(start, start));
    queue.extend(doc.insert_text("!"));
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);
    assert_eq!(first_block_text(&app), Some(format!("{prefix}!😀 tail")));

    let (target, field) = app.platform_text_document(&ctx, false).expect("updated body");
    doc.sync_platform_document(&target, &field.text, field.selection, false);
    queue.extend(doc.select_platform_range(1, 2));
    queue.extend(doc.insert_text("Never redirect this edit"));
    app.open_link_dialog();
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);
    assert_eq!(first_block_text(&app), Some(format!("{prefix}!😀 tail")));
}

#[test]
fn native_egui_field_selection_orders_typing_paste_and_marked_text() {
    let (_dir, mut app, _clip) = make_test_app("ios-native-field-selection");
    let ctx = egui::Context::default();
    focus_block_zero(&ctx, &mut app);
    let mut search = egui::RawInput::default();
    push_key_press_release(&mut search.events, egui::Key::F, egui::Modifiers::COMMAND);
    step_app_frame_with_shell_ime(&ctx, &mut app, search);
    step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    let (target, field) = app.platform_text_document(&ctx, true).expect("Search owns the keyboard");
    assert!(field.text.is_empty());
    let mut doc = TextDocumentModel::new();
    doc.sync_platform_document(&target, &field.text, field.selection, false);
    let mut queue = VecDeque::from(doc.insert_text("abc😀def"));
    queue.extend(doc.select_platform_range(4, 5));
    queue.push_back(TextEditCommand::EditAction(TextEditAction::Paste));
    let mut preedit = false;
    let mut focus_wait = 0;
    for _ in 0..4 {
        let mut frame = egui::RawInput::default();
        let repaint =
            dispatch_pending_text_commands_with_context(Some(&ctx), &mut focus_wait, &mut queue, true, &mut preedit, &mut app, &mut frame, || {
                Some("!".into())
            });
        step_app_frame_with_shell_ime(&ctx, &mut app, frame);
        if !repaint {
            break;
        }
    }
    assert!(queue.is_empty());
    let (target, field) = app.platform_text_document(&ctx, true).expect("updated Search value");
    assert_eq!(field.text, "abc!def");
    assert_eq!(first_block_text(&app).as_deref(), Some("Start"));

    doc.sync_platform_document(&target, &field.text, field.selection, false);
    queue.extend(doc.select_platform_range(1, 1));
    queue.push_back(doc.set_marked_text(Some("你呢"), (2, 2)));
    queue.extend(doc.select_platform_range(1, 2));
    assert_eq!(doc.marked_range_utf16(), Some((1, 3)));
    queue.extend(doc.unmark_text());
    let mut frame = egui::RawInput::default();
    assert!(!dispatch_pending_text_commands_with_context(Some(&ctx), &mut focus_wait, &mut queue, true, &mut preedit, &mut app, &mut frame, || None));
    step_app_frame_with_shell_ime(&ctx, &mut app, frame);
    assert!(!preedit);
    let (_, field) = app.platform_text_document(&ctx, true).expect("Search after composition");
    assert_eq!(field.text, "a你呢bc!def");
    assert_eq!(first_block_text(&app).as_deref(), Some("Start"));
}

#[test]
fn order_middle_dialog_blocks_native_gesture_while_ink_overlay_does_not() {
    let (_dir, mut app, _clip) = make_test_app("ios-bridge-order-middle");
    let ctx = egui::Context::default();

    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    let page = app.page_rect().expect("page_rect populated");

    // Open the unified modal dialog (`Dialog::Link`) and settle 2 frames.
    app.open_link_dialog();
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    step_app_frame(&ctx, &mut app, egui::RawInput::default());

    let dialog_center = Pos2::new(512.0, 384.0);
    assert_eq!(
        ctx.layer_id_at(dialog_center).map(|layer| layer.order),
        Some(egui::Order::Foreground),
        "Link dialog must register an Order::Foreground modal Area"
    );
    let blocked_in_dialog = egui_overlay_blocks_native_gesture(&ctx, false, Some(dialog_center));
    assert!(blocked_in_dialog, "Modal dialog must block native pan/pinch");
    assert!(!should_begin_native_pan(1, false, true, blocked_in_dialog));
    assert!(!should_begin_native_pinch(2, true, blocked_in_dialog));

    // Close dialog via Escape, enter Draw mode (`ink-overlay` active), and verify canvas does not block.
    let mut esc_raw = egui::RawInput::default();
    esc_raw.events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    esc_raw.events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    step_app_frame(&ctx, &mut app, esc_raw);
    app.toggle_eraser_tool();
    app.toggle_eraser_tool();
    assert_eq!(app.session().ink_tool_state().active_mode, InkActiveMode::Draw);
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    step_app_frame(&ctx, &mut app, egui::RawInput::default());

    let canvas_pos = Pos2::new(page.center().x, (page.min.y + 180.0).min(page.max.y - 40.0));
    let blocked_on_ink_canvas = egui_overlay_blocks_native_gesture(&ctx, false, Some(canvas_pos));
    assert!(!blocked_on_ink_canvas, "Draw-mode ink-overlay canvas must NOT block native gestures");
    assert!(should_begin_native_pan(1, false, true, blocked_on_ink_canvas));
    assert!(should_begin_native_pinch(2, true, blocked_on_ink_canvas));
}

fn first_block_text(app: &NocturneApp) -> Option<String> {
    match app.editor_blocks().first()? {
        nocturne_formats::markdown::Block::Paragraph(spans)
        | nocturne_formats::markdown::Block::Heading { spans, .. }
        | nocturne_formats::markdown::Block::Quote(spans)
        | nocturne_formats::markdown::Block::Item { spans, .. } => Some(spans.iter().map(|s| s.text.as_str()).collect()),
        nocturne_formats::markdown::Block::Code { text, .. } | nocturne_formats::markdown::Block::MathBlock(text) => Some(text.clone()),
        _ => None,
    }
}

#[test]
fn immediate_replace_range_and_move_cursor_keep_block_focus_in_nocturne_app() {
    let (_dir, mut app, _clip) = make_test_app("ios-bridge-move-cursor-focus");
    let ctx = egui::Context::default();
    focus_block_zero(&ctx, &mut app);

    // 1. Insert "Hello" and immediately queue `replace_range(2, 3, "X")` on the same frame.
    app.apply_platform_edit_action(PlatformEditAction::SelectAll);
    app.delete_backward_platform();
    let mut doc = TextDocumentModel::new();
    let mut queue = VecDeque::new();
    queue.extend(doc.insert_text("Hello"));
    queue.extend(doc.replace_range(2, 3, "X"));
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);

    assert_eq!(first_block_text(&app).as_deref(), Some("HeXlo"));
    assert!(app.keyboard_caret_rect().is_some(), "block 0 must retain focus across MoveCursor");

    // 1b. Verify distinct characters so an off-by-one step cannot hide ("01234" -> "01X34").
    app.apply_platform_edit_action(PlatformEditAction::SelectAll);
    app.delete_backward_platform();
    let mut doc_distinct = TextDocumentModel::new();
    queue.extend(doc_distinct.insert_text("01234"));
    queue.extend(doc_distinct.replace_range(2, 3, "X"));
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);

    assert_eq!(first_block_text(&app).as_deref(), Some("01X34"));
    assert!(app.keyboard_caret_rect().is_some(), "block 0 must retain focus across MoveCursor");

    // 2. Replace with "ABCDE", move cursor -3, and insert "*" -> "AB*CDE".
    app.apply_platform_edit_action(PlatformEditAction::SelectAll);
    app.delete_backward_platform();
    let mut doc2 = TextDocumentModel::new();
    queue.extend(doc2.insert_text("ABCDE"));
    queue.push_back(TextEditCommand::MoveCursor(-3));
    queue.push_back(TextEditCommand::InsertText("*".to_owned()));
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);

    assert_eq!(first_block_text(&app).as_deref(), Some("AB*CDE"));
    assert!(app.keyboard_caret_rect().is_some(), "block 0 must retain focus after MoveCursor(-3) + InsertText");
}

#[test]
fn non_empty_selection_replace_range_end_to_end_in_nocturne_app() {
    let cases: &[(&str, usize, usize, usize, usize, &str, &str)] = &[
        // adjacent before: sel=(3,5), rep=(1,3)
        ("01234567", 3, 5, 1, 3, "XY", "0XY34567"),
        // gapped before: sel=(5,7), rep=(1,3)
        ("01234567", 5, 7, 1, 3, "XY", "0XY34567"),
        // adjacent after: sel=(1,3), rep=(3,5)
        ("01234567", 1, 3, 3, 5, "XY", "012XY567"),
        // gapped after: sel=(1,3), rep=(5,7)
        ("01234567", 1, 3, 5, 7, "XY", "01234XY7"),
        // left overlap: sel=(2,6), rep=(1,4)
        ("01234567", 2, 6, 1, 4, "XY", "0XY4567"),
        // right overlap: sel=(2,6), rep=(4,8)
        ("01234567", 2, 6, 4, 8, "XY", "0123XY"),
        // strictly interior: sel=(2,6), rep=(3,5)
        ("01234567", 2, 6, 3, 5, "XY", "012XY567"),
        // prefix interior: sel=(0,11), rep=(0,5)
        ("Hello world", 0, 11, 0, 5, "XY", "XY world"),
    ];

    for &(initial, sel_lo, sel_hi, rep_lo, rep_hi, replacement, expected) in cases {
        let (_dir, mut app, _clip) = make_test_app("ios-bridge-sel-replace");
        let ctx = egui::Context::default();
        focus_block_zero(&ctx, &mut app);

        app.apply_platform_edit_action(PlatformEditAction::SelectAll);
        app.delete_backward_platform();
        app.insert_platform_text(initial);
        step_app_frame(&ctx, &mut app, egui::RawInput::default());
        step_app_frame(&ctx, &mut app, egui::RawInput::default());

        let total_chars = initial.chars().count();
        let mut setup_queue = VecDeque::new();
        let back_steps = total_chars - sel_lo;
        if let Ok(steps) = isize::try_from(back_steps)
            && steps > 0
        {
            setup_queue.push_back(TextEditCommand::MoveCursor(-steps));
        }
        drain_queue_with_focus_lock(&ctx, &mut app, &mut setup_queue);

        for _ in sel_lo..sel_hi {
            let _ = lock_arrow_focus_if_ready(&ctx);
            let mut raw = egui::RawInput::default();
            raw.events.push(egui::Event::Key {
                key: egui::Key::ArrowRight,
                physical_key: Some(egui::Key::ArrowRight),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            });
            raw.events.push(egui::Event::Key {
                key: egui::Key::ArrowRight,
                physical_key: Some(egui::Key::ArrowRight),
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            });
            step_app_frame(&ctx, &mut app, raw);
        }

        let selected = app.selected_text_for_platform();
        let expected_selected: String = initial.chars().skip(sel_lo).take(sel_hi - sel_lo).collect();
        assert_eq!(selected, expected_selected, "failed to establish selection ({sel_lo}, {sel_hi}) on {initial:?}");

        let mut doc = TextDocumentModel::new();
        doc.insert_text(initial);
        doc.set_selection_utf16(sel_lo, sel_hi);
        let mut queue = VecDeque::from(doc.replace_range(rep_lo, rep_hi, replacement));
        drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);

        assert_eq!(first_block_text(&app).as_deref(), Some(expected), "NocturneApp mismatch for sel=({sel_lo},{sel_hi}), rep=({rep_lo},{rep_hi})");
        assert_eq!(doc.text(), expected);
    }
}

fn step_app_frame_with_shell_ime(ctx: &egui::Context, app: &mut NocturneApp, mut raw_input: egui::RawInput) -> (Option<Rect>, bool, Vec<String>) {
    raw_input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 768.0)));
    raw_input.events.extend(app.take_events());
    let mut ime_cursor_rect = None;
    let mut egui_wants_ime = false;
    let mut copied_texts = Vec::new();
    let mut out = ctx.run_ui(raw_input, |ui| {
        app.show(ui);
        let inner_ctx = ui.ctx().clone();
        ime_cursor_rect = inner_ctx.output_mut(|o| o.ime.take().map(|ime| ime.cursor_rect));
        egui_wants_ime = route_ime_to_egui(app.title_is_focused(), ime_cursor_rect, app.keyboard_caret_rect(), app.page_rect(), &inner_ctx);
        copied_texts = inner_ctx.output(|o| nocturne_ios::pasteboard_codec::copy_commands_to_forward(&o.commands));
    });
    out.textures_delta.clear();
    (ime_cursor_rect, egui_wants_ime, copied_texts)
}

fn painted_text_rect(shape: &egui::Shape, label: &str) -> Option<Rect> {
    match shape {
        egui::Shape::Text(text) if text.galley.text() == label => Some(text.galley.rect.translate(text.pos.to_vec2())),
        egui::Shape::Vec(children) => children.iter().find_map(|child| painted_text_rect(child, label)),
        _ => None,
    }
}

// Use the measured control bounds. The page title also appears in the header in a smaller font.
fn text_bounds(ctx: &egui::Context, app: &mut NocturneApp, label: &str) -> Rect {
    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 768.0))), ..Default::default() };
    let mut frame = ctx.run_ui(input, |ui| app.show(ui));
    frame.textures_delta.clear();
    frame
        .shapes
        .iter()
        .filter_map(|painted| painted_text_rect(&painted.shape, label).map(|rect| rect.intersect(painted.clip_rect)))
        .filter(Rect::is_positive)
        .max_by(|a, b| a.height().total_cmp(&b.height()))
        .unwrap_or_else(|| panic!("expected visible control with text {label}"))
}

#[test]
fn shell_ui_ime_routing_preserves_edit_menu_selection_copy_and_routes_external_widgets() {
    let (_dir, mut app, clip) = make_test_app("ios-bridge-shell-ime-routing");
    let ctx = egui::Context::default();

    // 1. Steady-state block 0 keeps egui_wants_ime == false even though pageedit emits o.ime = Some(...).
    focus_block_zero(&ctx, &mut app);
    let (ime_block, wants_ime_block, _) = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    assert!(ime_block.is_some(), "expected pageedit TextEdit to populate PlatformOutput.ime on steady-state frame");
    assert!(!wants_ime_block, "steady-state block 0 must keep egui_wants_ime == false");

    let caret = app.keyboard_caret_rect().expect("block 0 caret");
    let page = app.page_rect().expect("page_rect");
    let near_caret = is_long_press_near_caret(
        [caret.min.x + 10.0, caret.min.y + 6.0],
        Some([caret.min.x, caret.min.y, caret.width(), caret.height()]),
        Some([page.min.x, page.min.y, page.width(), page.height()]),
    );
    assert!(near_caret);
    assert!(should_present_native_edit_menu(!wants_ime_block && near_caret, true));

    // Mirror Shell::ui: !egui_wants_ime routes SelectAll + Copy through NocturneApp and SharedClipboard.
    app.apply_platform_edit_action(PlatformEditAction::SelectAll);
    let selected_block = if wants_ime_block { String::new() } else { app.selected_text_for_platform() };
    assert_eq!(selected_block, "Start");
    app.apply_platform_edit_action(PlatformEditAction::Copy);
    assert_eq!(clip.0.borrow().as_deref(), Some("Start"));

    // 2. The title is an egui field. Route its copy through the same command path as the shell.
    ctx.set_os(egui::os::OperatingSystem::IOS);
    let title_pos = text_bounds(&ctx, &mut app, "Scratch").center();
    let mut title_click = egui::RawInput::default();
    title_click.events.push(egui::Event::PointerMoved(title_pos));
    title_click.events.push(egui::Event::PointerButton {
        pos: title_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    title_click.events.push(egui::Event::PointerButton {
        pos: title_pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    step_app_frame_with_shell_ime(&ctx, &mut app, title_click);
    let (ime_title, wants_ime_title, _) = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    assert!(ime_title.is_some() && wants_ime_title, "the native title document belongs to the focused egui text box");
    let (target, field) = app.platform_text_document(&ctx, true).expect("focused title");
    let layout = nocturne_ui_egui::app::platform_text::PlatformTextLayout::take(&ctx, &target, &field.text).expect("rendered title");
    let mut doc = TextDocumentModel::new();
    doc.sync_platform_document(&target, &field.text, field.selection, false);
    let geometry = nocturne_ios::text_input::geometry::TextGeometry::from_layout(&doc, &layout, 1.0).expect("title geometry");
    assert_eq!(geometry.selection(0, doc.utf16_len()).len(), 1);
    let mut copy_title = egui::RawInput::default();
    nocturne_ios::text_input::push_edit_action_to_egui(&mut copy_title.events, PlatformEditAction::SelectAll, None);
    nocturne_ios::text_input::push_edit_action_to_egui(&mut copy_title.events, PlatformEditAction::Copy, None);
    let (_, _, copied) = step_app_frame_with_shell_ime(&ctx, &mut app, copy_title);
    assert_eq!(copied, ["Scratch"]);

    // 3. Re-focus block 0, then trigger top-bar Search (`Cmd+F`) -> ed.caret stays parked, Search floats over the canvas -> egui_wants_ime == true.
    focus_block_zero(&ctx, &mut app);
    let mut find_raw = egui::RawInput::default();
    find_raw.events.push(egui::Event::Key {
        key: egui::Key::F,
        physical_key: Some(egui::Key::F),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    find_raw.events.push(egui::Event::Key {
        key: egui::Key::F,
        physical_key: Some(egui::Key::F),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    let _ = step_app_frame_with_shell_ime(&ctx, &mut app, find_raw);
    let (ime_search, wants_ime_search, _) = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    assert!(ime_search.is_some(), "expected Search TextEdit to populate PlatformOutput.ime after Cmd+F");
    assert!(wants_ime_search, "floating Search TextEdit must set egui_wants_ime == true");

    // 4. Open Link dialog -> Order::Middle dialog sets egui_wants_ime == true.
    focus_block_zero(&ctx, &mut app);
    app.open_link_dialog();
    let _ = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    let (ime_link, wants_ime_link, _) = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    assert!(ime_link.is_some(), "expected Link dialog TextEdit to populate PlatformOutput.ime");
    assert!(wants_ime_link, "open_link_dialog() must set egui_wants_ime == true");
}

#[test]
fn scrolled_long_page_routes_cmd_f_search_to_egui_and_returns_cleanly_to_block() {
    let (_dir, mut app, _clip) = make_test_app("ios-bridge-scrolled-search-ime");
    let ctx = egui::Context::default();
    ctx.set_os(egui::os::OperatingSystem::IOS);

    let long_body: String = (0..120).map(|i| format!("Paragraph {i}\n\n")).collect();
    app.set_body(&long_body);
    focus_block_zero(&ctx, &mut app);

    let (ime_before, wants_before, _) = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    assert!(ime_before.is_some());
    assert!(!wants_before, "focused block 0 on unscrolled page must keep egui_wants_ime == false");
    assert_eq!(first_block_text(&app).as_deref(), Some("Paragraph 0"));

    // Scroll down via external pan until page_rect translates upward behind the top bar (min.y < 20.0).
    for _ in 0..20 {
        app.apply_external_pan(Vec2::new(0.0, -50.0));
        let _ = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
        if app.page_rect().is_some_and(|r| r.min.y < 20.0) {
            break;
        }
    }
    let scrolled_page = app.page_rect().expect("scrolled page_rect");
    assert!(scrolled_page.min.y < 20.0, "expected scrolled page_rect.min.y < 20.0, got {:?}", scrolled_page);

    // Trigger Cmd+F Search while block 0 caret is still parked; Search is in the floating header.
    let mut find_raw = egui::RawInput::default();
    find_raw.events.push(egui::Event::Key {
        key: egui::Key::F,
        physical_key: Some(egui::Key::F),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    find_raw.events.push(egui::Event::Key {
        key: egui::Key::F,
        physical_key: Some(egui::Key::F),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    let _ = step_app_frame_with_shell_ime(&ctx, &mut app, find_raw);
    let (ime_search, wants_search, _) = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    let ime_search_rect = ime_search.expect("Search TextEdit must emit PlatformOutput.ime");
    assert!(
        scrolled_page.expand(4.0).contains(ime_search_rect.center()),
        "test precondition: scrolled page_rect ({scrolled_page:?}) overlaps Search ({ime_search_rect:?})"
    );
    assert!(wants_search, "Cmd+F Search on scrolled page must set egui_wants_ime == true");

    // Typing + SelectAll + Copy while egui_wants_ime == true goes to Search (CopyText) and never mutates block 0.
    let mut type_raw = egui::RawInput::default();
    type_raw.events.push(egui::Event::Text("query".to_owned()));
    let (_, wants_after_type, _) = step_app_frame_with_shell_ime(&ctx, &mut app, type_raw);
    assert!(wants_after_type, "Search typing must keep egui_wants_ime == true");
    assert_eq!(first_block_text(&app).as_deref(), Some("Paragraph 0"), "Search typing must not mutate block 0");

    let mut copy_raw = egui::RawInput::default();
    nocturne_ios::text_input::push_edit_action_to_egui(&mut copy_raw.events, PlatformEditAction::SelectAll, None);
    nocturne_ios::text_input::push_edit_action_to_egui(&mut copy_raw.events, PlatformEditAction::Copy, None);
    let (_, wants_after_copy, copied) = step_app_frame_with_shell_ime(&ctx, &mut app, copy_raw);
    assert!(wants_after_copy);
    assert_eq!(copied, vec!["query".to_owned()]);
    assert_eq!(first_block_text(&app).as_deref(), Some("Paragraph 0"));

    // Measure the actual Font size box in Studio's command panel while the note is still scrolled.
    // The test page is unformatted and has no other standalone "11" labels.
    app.set_commands_open(true);
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    let field = text_bounds(&ctx, &mut app, "11");
    let font_size_pos = field.center();
    let mut font_size_click = egui::RawInput::default();
    font_size_click.events.push(egui::Event::PointerMoved(font_size_pos));
    font_size_click.events.push(egui::Event::PointerButton {
        pos: font_size_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    font_size_click.events.push(egui::Event::PointerButton {
        pos: font_size_pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = step_app_frame_with_shell_ime(&ctx, &mut app, font_size_click);
    let (ime_font_size, wants_font_size, _) = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    let ime_font_size_rect = ime_font_size.expect("the Studio font size TextEdit emits PlatformOutput.ime");
    assert!(
        field.expand(12.0).contains(ime_font_size_rect.center()),
        "font size supplied the IME caret ({ime_font_size_rect:?}) in the measured field ({field:?})"
    );
    assert!(app.page_rect().expect("scrolled canvas below the controls").min.y < 20.0);
    assert!(wants_font_size, "the Studio font size TextEdit on a scrolled page routes IME to egui");
    let mut copy_size = egui::RawInput::default();
    nocturne_ios::text_input::push_edit_action_to_egui(&mut copy_size.events, PlatformEditAction::SelectAll, None);
    nocturne_ios::text_input::push_edit_action_to_egui(&mut copy_size.events, PlatformEditAction::Copy, None);
    let (_, wants_after_size_copy, copied_size) = step_app_frame_with_shell_ime(&ctx, &mut app, copy_size);
    assert!(wants_after_size_copy);
    assert_eq!(copied_size, ["11"]);
    assert_eq!(first_block_text(&app).as_deref(), Some("Paragraph 0"));

    // Scroll back to top and return focus to block 0 -> egui_wants_ime returns to false.
    app.set_commands_open(false);
    for _ in 0..20 {
        app.apply_external_pan(Vec2::new(0.0, 50.0));
        let _ = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    }
    focus_block_zero(&ctx, &mut app);
    let (ime_returned, wants_returned, _) = step_app_frame_with_shell_ime(&ctx, &mut app, egui::RawInput::default());
    assert!(ime_returned.is_some());
    assert!(!wants_returned, "returning from scrolled Search to block 0 must restore egui_wants_ime == false");
}

#[test]
fn replace_range_while_marked_active_end_to_end_in_nocturne_and_egui() {
    // Part 1: NocturneApp (!egui_wants_ime) Case A & Case B
    for (label, rep_lo, rep_hi, repl, expected) in [("case-a", 5, 7, "你", "hello你"), ("case-b", 0, 2, "HE", "HElloni")] {
        let (_dir, mut app, _clip) = make_test_app(&format!("ios-bridge-marked-app-{label}"));
        let ctx = egui::Context::default();
        focus_block_zero(&ctx, &mut app);
        app.apply_platform_edit_action(PlatformEditAction::SelectAll);
        app.delete_backward_platform();

        let mut doc = TextDocumentModel::new();
        let mut queue = VecDeque::new();
        queue.extend(doc.insert_text("hello"));
        queue.push_back(doc.set_marked_text(Some("ni"), (2, 2)));
        drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);

        queue.extend(doc.replace_range(rep_lo, rep_hi, repl));
        drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);

        assert_eq!(first_block_text(&app).as_deref(), Some(expected), "NocturneApp mismatch for {label}");
        assert_eq!(doc.text(), expected, "doc mismatch for {label}");
        assert_eq!(doc.marked_range_utf16(), None);
    }

    // Part 2: Live egui::TextEdit (egui_wants_ime == true) Case A & Case B
    for (label, rep_lo, rep_hi, repl, expected) in [("case-a", 5, 7, "你", "hello你"), ("case-b", 0, 2, "HE", "HElloni")] {
        let (_dir, mut app, _clip) = make_test_app(&format!("ios-bridge-marked-egui-{label}"));
        let ctx = egui::Context::default();
        let mut buf = String::new();
        let mut preedit = false;
        let mut focus_wait = 0u8;
        let edit_id = egui::Id::unique(format!("marked-egui-{label}"));

        let mut step_egui = |queue: &mut VecDeque<TextEditCommand>, buf: &mut String, preedit: &mut bool, focus_wait: &mut u8| {
            for _ in 0..32 {
                let mut raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 480.0))), ..Default::default() };
                let repaint = dispatch_pending_text_commands_with_context(Some(&ctx), focus_wait, queue, true, preedit, &mut app, &mut raw, || None);
                let mut out = ctx.run_ui(raw, |ui| {
                    let resp = ui.add(egui::TextEdit::multiline(buf).id(edit_id));
                    if !ui.memory(|m| m.has_focus(edit_id)) {
                        resp.request_focus();
                    }
                });
                out.textures_delta.clear();
                if queue.is_empty() && !repaint {
                    break;
                }
            }
            assert!(queue.is_empty(), "egui TextEdit queue did not drain for {label}: {queue:?}");
        };

        let mut doc = TextDocumentModel::new();
        let mut queue = VecDeque::new();
        step_egui(&mut queue, &mut buf, &mut preedit, &mut focus_wait);

        queue.extend(doc.insert_text("hello"));
        queue.push_back(doc.set_marked_text(Some("ni"), (2, 2)));
        step_egui(&mut queue, &mut buf, &mut preedit, &mut focus_wait);
        assert!(preedit, "expected active preedit before replace_range for {label}");

        queue.extend(doc.replace_range(rep_lo, rep_hi, repl));
        step_egui(&mut queue, &mut buf, &mut preedit, &mut focus_wait);

        assert_eq!(buf, expected, "egui::TextEdit mismatch for {label}");
        assert_eq!(doc.text(), expected, "doc mismatch for {label}");
        assert!(!preedit, "egui_ime_preedit must be cleared after replace_range for {label}");
        assert_eq!(doc.marked_range_utf16(), None);
    }
}

#[test]
fn deliberate_0_6s_tap_on_modal_button_clicks_with_canvas_long_press_guard() {
    let (_dir, mut app, _clip) = make_test_app("ios-slow-tap-guard");
    let ctx = egui::Context::default();
    ctx.options_mut(nocturne_ui_egui::touch_ux::apply_mobile_touch_input_options);

    // Settle layout in classic or studio mode and verify open canvas allows long-press injection.
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    let page = app.page_rect().expect("page_rect");
    let open_canvas_pos = Pos2::new(page.center().x, page.min.y + 180.0);
    assert!(
        should_inject_canvas_long_press(&ctx, app.page_rect(), app.has_canvas_blocking_overlay(), open_canvas_pos),
        "open canvas must still accept long-press secondary-click injection"
    );

    // Open a modal dialog (`open_link_dialog`) and verify `should_inject_canvas_long_press` blocks injection!
    app.open_link_dialog();
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    assert!(app.has_canvas_blocking_overlay());
    assert!(
        !should_inject_canvas_long_press(&ctx, app.page_rect(), app.has_canvas_blocking_overlay(), Pos2::new(512.0, 384.0)),
        "modal dialog must suppress synthetic secondary-click injection"
    );

    // Replay a 0.58 s finger press (>= 0.50 s LONG_PRESS_SECS, < 0.80 s max_click_duration)
    // on a modal confirmation button with TouchLongPress + canvas guard:
    let modal_ctx = egui::Context::default();
    modal_ctx.options_mut(nocturne_ui_egui::touch_ux::apply_mobile_touch_input_options);
    let mut lp = TouchLongPress::default();
    let run_modal_frame = |time: f64, mut events: Vec<egui::Event>, guard_blocks: bool, lp: &mut TouchLongPress| -> (bool, Pos2) {
        if let Some(fire_pos) = lp.update(time, &events)
            && !guard_blocks
        {
            events.push(egui::Event::PointerMoved(fire_pos));
            events.push(egui::Event::PointerButton {
                pos: fire_pos,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            events.push(egui::Event::PointerButton {
                pos: fire_pos,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let mut clicked = false;
        let mut center = Pos2::new(180.0, 130.0);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut out = modal_ctx.run_ui(raw, |ui| {
            egui::Window::new("Confirm Delete").collapsible(false).fixed_pos(Pos2::new(100.0, 80.0)).show(ui.ctx(), |ui| {
                let r = ui.add_sized([140.0, 44.0], egui::Button::new("Delete"));
                center = r.rect.center();
                clicked = r.clicked();
            });
        });
        out.textures_delta.clear();
        (clicked, center)
    };

    // Two warmup frames so egui::Window completes its sizing pass and registers hit-test rects.
    let _ = run_modal_frame(0.0, Vec::new(), true, &mut lp);
    let (_, btn_pos) = run_modal_frame(0.02, Vec::new(), true, &mut lp);

    let touch_ev =
        |phase: egui::TouchPhase, pos: Pos2| egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(7), phase, pos, force: None };
    let prim_ev = |pressed: bool, pos: Pos2| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };

    assert!(
        !run_modal_frame(
            0.05,
            vec![touch_ev(egui::TouchPhase::Start, btn_pos), egui::Event::PointerMoved(btn_pos), prim_ev(true, btn_pos)],
            true,
            &mut lp
        )
        .0
    );
    // At t = 0.56 s (>= 0.50 s LONG_PRESS_SECS), TouchLongPress fires, but guard_blocks == true suppresses Secondary click injection!
    assert!(!run_modal_frame(0.56, Vec::new(), true, &mut lp).0);
    // At t = 0.63 s (0.58 s hold < 0.80 s egui max_click_duration), finger lifts -> Delete button clicks cleanly!
    let (clicked, _) =
        run_modal_frame(0.63, vec![touch_ev(egui::TouchPhase::End, btn_pos), prim_ev(false, btn_pos), egui::Event::PointerGone], true, &mut lp);
    assert!(clicked, "a 0.58s tap on a modal Delete button must click cleanly when canvas long-press guard is active");
}

#[test]
fn native_upward_pan_after_switching_from_write_to_draw() {
    let (_dir, mut app, _clip) = make_test_app("ios-native-pan-across-tools");
    let ctx = egui::Context::default();
    ctx.set_os(egui::os::OperatingSystem::IOS);
    app.set_body(&(0..120).map(|i| format!("Paragraph {i}\n\n")).collect::<String>());
    focus_block_zero(&ctx, &mut app);

    let mut bridge = GestureBridgeState::new();
    let mut pan = |app: &mut NocturneApp, dy| {
        bridge.begin_pan();
        bridge.track_pan_uikit([0.0, dy], true);
        bridge.finish_pan_uikit([0.0, 0.0]);
        let [dx, dy] = bridge.drain_pan_delta().expect("native pan delta");
        app.apply_external_pan(Vec2::new(dx, dy));
        for _ in 0..3 {
            step_app_frame(&ctx, app, egui::RawInput::default());
        }
        app.editor_origin().expect("page origin").y
    };

    let home = app.editor_origin().expect("home origin").y;
    let scrolled = pan(&mut app, -800.0);
    assert!((home - scrolled - 800.0).abs() <= 2.0, "Write mode should scroll down by 800 points: {home} -> {scrolled}");
    app.toggle_eraser_tool();
    app.toggle_eraser_tool();
    assert_eq!(app.session().ink_tool_state().active_mode, InkActiveMode::Draw);

    let up = pan(&mut app, 120.0);
    assert!((up - scrolled - 120.0).abs() <= 2.0, "Draw mode should first move up the scrolled page: {scrolled} -> {up}");
    let reversed = pan(&mut app, -60.0);
    assert!((up - reversed - 60.0).abs() <= 2.0, "reversing in Draw mode should follow the finger: {up} -> {reversed}");

    let past_top = pan(&mut app, home - reversed + 45.0);
    assert!((past_top - home - 45.0).abs() <= 2.0, "the same Draw pan should reach the top and use the canvas margin: {past_top} vs {home}");
    let back_inside = pan(&mut app, -70.0);
    assert!((home - back_inside - 25.0).abs() <= 2.0, "Draw should reverse through the top without sticking: {back_inside} vs {home}");
}

#[test]
fn scrolled_page_view_rect_and_foreground_pill_do_not_steal_or_poison_native_gestures() {
    let (_dir, mut app, _clip) = make_test_app("ios-scrolled-view-rect-guard");
    let ctx = egui::Context::default();
    ctx.set_os(egui::os::OperatingSystem::IOS);

    // Populate a tall page and scroll down so `page_rect().min.y` moves above the visible `page_view_rect().min.y`.
    let tall_body: String = (0..120).map(|i| format!("Paragraph {i}\n\n")).collect();
    app.set_body(&tall_body);
    focus_block_zero(&ctx, &mut app);
    for _ in 0..10 {
        app.apply_external_pan(Vec2::new(0.0, -60.0));
        step_app_frame(&ctx, &mut app, egui::RawInput::default());
        if app.page_rect().zip(app.page_view_rect()).is_some_and(|(r, v)| r.min.y < v.min.y - 40.0) {
            break;
        }
    }

    let raw_page = app.page_rect().expect("page_rect");
    let view_page = app.page_view_rect().expect("page_view_rect");
    assert!(raw_page.min.y < view_page.min.y, "scrolling down shifts page_rect above page_view_rect: {raw_page:?} vs {view_page:?}");

    // With a page open Tablet Studio has no bar across the window any more: the page view reaches
    // the top, and a small header floats over its top left corner. A touch above the visible
    // page view is still outside the canvas, and a touch on the floating header is inside it but
    // must block the native pan, as a touch on the tool bar does.
    let visible_rect = nocturne_ios::gestures::GestureRect::from_bounds([view_page.min.x, view_page.min.y, view_page.max.x, view_page.max.y]);
    assert!(!visible_rect.contains(view_page.center().x, view_page.min.y - 4.0), "a touch above the page view is not in the canvas");
    assert!(view_page.min.y < 40.0, "the page view reaches the top of the window: {view_page:?}");
    let header_pos = Pos2::new(view_page.min.x + 36.0, view_page.min.y + 34.0);
    assert!(
        nocturne_ios::gestures::egui_overlay_blocks_native_gesture(&ctx, app.has_canvas_blocking_overlay(), Some(header_pos)),
        "touching the floating header must block UIKit native pan"
    );

    // Touching directly on the floating Order::Foreground Pencil pill MUST block native pan,
    // and once released (`None` touch_pos on next idle frame), open canvas MUST NOT remain poisoned!
    let pill = ctx.memory(|m| m.area_rect(egui::Id::unique("studio-pencil-minimized"))).expect("floating pen button");
    assert!(view_page.contains_rect(pill));
    let pill_pos = pill.center();
    assert!(
        nocturne_ios::gestures::egui_overlay_blocks_native_gesture(&ctx, app.has_canvas_blocking_overlay(), Some(pill_pos)),
        "touching the floating Foreground Pencil pill must block UIKit native pan"
    );
    step_app_frame(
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
    // Note: intentionally omit `PointerGone` above to prove lingering `pointer_latest_pos` does NOT poison idle frames!
    let release_events = vec![
        egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(9), phase: egui::TouchPhase::End, pos: pill_pos, force: None },
        egui::Event::PointerMoved(pill_pos),
        egui::Event::PointerButton { pos: pill_pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
    ];
    assert_eq!(
        nocturne_ios::gestures::latest_active_pointer_pos_in_events(&release_events),
        None,
        "lifting a finger from the floating Foreground pill must not report an active pointer pos"
    );
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    assert!(
        !nocturne_ios::gestures::egui_overlay_blocks_native_gesture(&ctx, app.has_canvas_blocking_overlay(), None),
        "idle frame after tapping Foreground pill must not remain blocked by lingering pointer_latest_pos"
    );
    let open_canvas_pos = Pos2::new(view_page.center().x, view_page.min.y + 120.0);
    assert!(
        !nocturne_ios::gestures::egui_overlay_blocks_native_gesture(&ctx, app.has_canvas_blocking_overlay(), Some(open_canvas_pos)),
        "subsequent touch on open canvas must allow native pan/pinch immediately"
    );

    // A 2-finger pinch straddling the floating Foreground Pencil pill (midpoint on pill, fingers on canvas)
    // must NOT be blocked, and placing one finger near the canvas edge + one on canvas must begin pinch.
    // A new egui Area has one invisible sizing pass before its first interactive frame.
    step_app_frame(&ctx, &mut app, egui::RawInput::default());
    let pill = ctx.memory(|m| m.area_rect(egui::Id::unique("studio-apple-pencil-pill"))).expect("tapping the pen opens the case");
    assert!(view_page.contains_rect(pill));
    assert!(
        nocturne_ios::gestures::egui_overlay_blocks_native_gesture(&ctx, app.has_canvas_blocking_overlay(), Some(pill.center())),
        "the expanded case must also block UIKit native pan"
    );
    let pill_pos = pill.center();
    let span = Vec2::new(0.0, pill.height() / 2.0 + 6.0);
    let touches = [pill_pos - span, pill_pos + span];
    assert!(touches.iter().all(|pos| view_page.contains(*pos) && !pill.contains(*pos)));
    let pinch_blocked = nocturne_ios::gestures::egui_overlay_blocks_native_pinch(&ctx, app.has_canvas_blocking_overlay(), &touches);
    assert!(!pinch_blocked, "2-finger pinch straddling the floating Foreground pill must not be blocked");
    assert!(
        nocturne_ios::gestures::should_begin_native_pinch_for_touches(
            2,
            Some(visible_rect),
            &[[view_page.min.x - 20.0, open_canvas_pos.y], [open_canvas_pos.x, open_canvas_pos.y]],
            pinch_blocked,
        ),
        "2-finger pinch with one finger in the margin and one on the canvas must begin"
    );
}

fn render_keyboard_snapshot(
    ctx: &egui::Context,
    app: &mut NocturneApp,
    text: &str,
    scale: f32,
) -> (TextDocumentModel, nocturne_ios::text_input::geometry::TextGeometry) {
    use nocturne_ios::text_input::geometry::TextGeometry;
    use nocturne_ui_egui::app::platform_text::PlatformTextLayout;
    focus_block_zero(ctx, app);
    ctx.set_os(egui::os::OperatingSystem::IOS);
    app.apply_platform_edit_action(PlatformEditAction::SelectAll);
    app.insert_platform_text(text);
    for _ in 0..2 {
        step_app_frame(ctx, app, egui::RawInput::default());
    }
    let (target, field) = app.platform_text_document(ctx, false).expect("focused page block");
    assert_eq!(field.text, text);
    let mut doc = TextDocumentModel::new();
    doc.sync_platform_document(&target, &field.text, field.selection, false);
    let layout = PlatformTextLayout::take(ctx, &target, &field.text).expect("rendered layout for the focused block");
    let geometry = TextGeometry::from_layout(&doc, &layout, scale).expect("keyboard geometry");
    assert!(PlatformTextLayout::take(ctx, &target, &field.text).is_none(), "a frame cannot be replayed");
    (doc, geometry)
}

#[test]
fn native_selection_follows_wrapped_rows_and_scribble_targets_the_touched_column() {
    let (_dir, mut app, _) = make_test_app("ios-native-wrapped-selection");
    let ctx = egui::Context::default();
    let text = "column ".repeat(110);
    let (mut doc, geometry) = render_keyboard_snapshot(&ctx, &mut app, &text, 1.5);
    let pieces = geometry.selection(2, doc.utf16_len());
    assert!(pieces.len() > 2, "expected several wrapped text rows");
    assert!(pieces[0].contains_start && !pieces[0].contains_end);
    assert!(pieces.last().is_some_and(|p| p.contains_end && !p.contains_start));
    assert!(pieces.windows(2).all(|pair| pair[0].rect.top() < pair[1].rect.top()));
    let first = geometry.caret(2).expect("first row caret");
    let last = geometry.caret(doc.utf16_len()).expect("last row caret");
    let rendered = app.keyboard_caret_rect().expect("rendered cursor");
    assert!((last.left() - rendered.left() * 1.5).abs() < 1.0, "native cursor {last:?}, egui cursor {rendered:?}");
    assert!((last.top() - rendered.top() * 1.5).abs() < 1.0);
    assert!(first.top() < last.top());
    let below = geometry.vertical(2, 1).expect("move down one row");
    assert!(below > 2 && below < doc.utf16_len());
    let second = geometry.caret(below).expect("second row caret");
    assert_eq!(second.top(), pieces[1].rect.top());
    assert_eq!(geometry.vertical(below, -1), Some(2));
    assert_eq!(geometry.closest(second.left_center(), None), Some(below));
    assert_eq!(geometry.closest(first.left_center(), Some((4, 8))), Some(4));
    let view = pieces[1].rect;
    assert_eq!(geometry.visible_bounds(view), Some(view));
    assert!(geometry.visible_bounds(Rect::NOTHING).is_none());
    let mut queued = VecDeque::new();
    queued.extend(doc.select_platform_range(below, below));
    queued.extend(doc.insert_text("here"));
    assert!(!geometry.matches(&doc), "a pending keystroke invalidates the old geometry");
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queued);
    let mut expected = text;
    expected.insert_str(below, "here");
    assert_eq!(first_block_text(&app).as_deref(), Some(expected.as_str()));
}

#[test]
fn native_keyboard_moves_by_visual_graphemes_and_hit_tests_rtl_runs() {
    let (_dir, mut app, _) = make_test_app("ios-native-rtl-geometry");
    let ctx = egui::Context::default();
    let text = "Start שלום end";
    let (doc, geometry) = render_keyboard_snapshot(&ctx, &mut app, text, 1.0);
    let rtl = geometry.selection(6, 10);
    assert_eq!(rtl.len(), 1);
    assert!(rtl[0].rtl && rtl[0].contains_start && rtl[0].contains_end);
    assert!(rtl[0].rect.width() > 10.0);
    assert_eq!(geometry.horizontal_endpoint((6, 10), false), Some(10));
    assert_eq!(geometry.horizontal_endpoint((6, 10), true), Some(6));
    assert_eq!(geometry.horizontal(8, -1), Some(9));
    assert_eq!(geometry.horizontal(8, 1), Some(7));
    let first = geometry.caret(7).expect("RTL caret");
    let second = geometry.caret(8).expect("RTL caret");
    assert!(first.left() > second.left());
    let point = first.left_center().lerp(second.left_center(), 0.5);
    assert_eq!(geometry.character_at(point), Some((7, 8)));
    assert_eq!(geometry.closest(first.left_center(), None), Some(7));
    assert!(geometry.selection(0, doc.utf16_len()).iter().any(|r| !r.rtl));
}

#[test]
fn native_geometry_keeps_utf16_offsets_relative_to_the_clipped_window() {
    let (_dir, mut app, _) = make_test_app("ios-native-window-geometry");
    let ctx = egui::Context::default();
    let text = format!("{}abc👩‍💻de\u{301}f", "content ".repeat(540));
    let (doc, geometry) = render_keyboard_snapshot(&ctx, &mut app, &text, 1.0);
    assert!(doc.text().len() < text.len());
    let emoji = doc.utf16_len() - utf16_len("👩‍💻de\u{301}f");
    let after_emoji = emoji + utf16_len("👩‍💻");
    assert_eq!(doc.move_graphemes(emoji, 1), Some(after_emoji));
    assert_eq!(doc.move_graphemes(after_emoji, -1), Some(emoji));
    assert_eq!(geometry.horizontal(emoji, 1), Some(after_emoji));
    let pieces = geometry.selection(emoji, after_emoji);
    let mid = pieces.first().expect("emoji bounds").rect.center();
    assert_eq!(geometry.character_at(mid), Some((emoji, after_emoji)));
    assert_eq!(geometry.horizontal(after_emoji + 1, 1), Some(after_emoji + 3));
}

#[test]
fn native_interior_window_keeps_navigation_and_replacement_on_both_sides() {
    use nocturne_ios::text_input::geometry::TextGeometry;
    use nocturne_ui_egui::app::platform_text::PlatformTextLayout;
    let (_dir, mut app, _) = make_test_app("ios-native-interior-window");
    let ctx = egui::Context::default();
    let mut text = "abcde ".repeat(1500);
    render_keyboard_snapshot(&ctx, &mut app, &text, 1.0);
    let (target, field) = app.platform_text_document(&ctx, false).expect("body");
    assert!(app.apply_platform_text_selection(Some(&ctx), &target, 0, &field.text, 9000, (4500, 4500)));
    for _ in 0..2 {
        step_app_frame(&ctx, &mut app, egui::RawInput::default());
    }
    let (target, field) = app.platform_text_document(&ctx, false).expect("interior selection");
    assert_eq!(field.selection, (4500, 4500));
    let mut doc = TextDocumentModel::new();
    doc.sync_platform_document(&target, &field.text, field.selection, false);
    assert_eq!(doc.selection_utf16(), (2048, 2048));
    assert_eq!(doc.text(), &text[2452..6548]);
    let layout = PlatformTextLayout::take(&ctx, &target, &field.text).expect("interior layout");
    let geometry = TextGeometry::from_layout(&doc, &layout, 1.0).expect("interior geometry");
    assert_eq!(geometry.horizontal(2048, -1), Some(2047));
    assert_eq!(geometry.horizontal(2048, 1), Some(2049));
    assert!(geometry.vertical(2048, 1).is_some_and(|at| at > 2048 && at < 4096));
    let mut queue = VecDeque::from(doc.replace_range(2048, 2049, "🎉"));
    drain_queue_with_focus_lock(&ctx, &mut app, &mut queue);
    text.replace_range(4500..4501, "🎉");
    assert_eq!(first_block_text(&app).as_deref(), Some(text.as_str()));
}

fn check_visual_walk(geometry: &nocturne_ios::text_input::geometry::TextGeometry, offsets: &[usize]) {
    for pair in offsets.windows(2) {
        assert_eq!(geometry.horizontal(pair[0], 1), Some(pair[1]), "right from {}", pair[0]);
        assert_eq!(geometry.horizontal(pair[1], -1), Some(pair[0]), "left from {}", pair[1]);
    }
    assert_eq!(geometry.horizontal(offsets[0], -1), None);
    assert_eq!(geometry.horizontal(*offsets.last().expect("last"), 1), None);
    assert_eq!(geometry.horizontal(offsets[0], offsets.len() as isize - 1), offsets.last().copied());
}

#[test]
fn native_visual_walk_is_reversible_through_mixed_and_wrapped_rtl_text() {
    let (_dir, mut app, _) = make_test_app("ios-native-mixed-walk");
    let ctx = egui::Context::default();
    let (_, geometry) = render_keyboard_snapshot(&ctx, &mut app, "Start שלום end", 1.0);
    check_visual_walk(&geometry, &[0, 1, 2, 3, 4, 5, 10, 9, 8, 7, 6, 11, 12, 13, 14]);

    let (_dir, mut app, _) = make_test_app("ios-native-wrapped-rtl-walk");
    let ctx = egui::Context::default();
    let (doc, geometry) = render_keyboard_snapshot(&ctx, &mut app, &"שלום עולם ".repeat(50), 1.0);
    assert!(geometry.caret(0).expect("start").top() < geometry.caret(doc.utf16_len()).expect("end").top());
    check_visual_walk(&geometry, &(0..=doc.utf16_len()).rev().collect::<Vec<_>>());
}
