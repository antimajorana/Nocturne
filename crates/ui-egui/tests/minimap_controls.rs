use egui::{Event, Key, Modifiers, PointerButton, Pos2, TouchDeviceId, TouchId, TouchPhase, Vec2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use nocturne_ui_egui::{
    minimap::{self, MinimapOut},
    theme::Theme,
};

const FOLD: &str = "Fold the canvas minimap";
const EXPAND: &str = "Expand the canvas minimap";
const MAP: &str = "Map · Fit All Content";

#[derive(Default)]
struct MapState {
    collapsed: bool,
    output: MinimapOut,
    ink: Vec<[f32; 4]>,
    jumps: usize,
}

fn harness(size: Vec2, theme: Theme) -> Harness<'static, MapState> {
    let tokens = theme.tokens();
    Harness::builder().with_step_dt(1.0 / 60.0).with_size(size).build_ui_state(
        move |ui, state: &mut MapState| {
            let view = ui.ctx().content_rect();
            state.output = minimap::show(ui.ctx(), view, view.min, 100, state.collapsed, 28.0, 52.0, &[], &state.ink, &tokens);
            state.jumps += usize::from(state.output.last_stroke);
            state.collapsed ^= state.output.toggle_collapsed;
        },
        MapState::default(),
    )
}

fn touch(h: &mut Harness<'_, MapState>, phase: TouchPhase, pos: Pos2) {
    let events = &mut h.input_mut().events;
    events.push(Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase, pos, force: None });
    match phase {
        TouchPhase::Start | TouchPhase::End => {
            let pressed = phase == TouchPhase::Start;
            if pressed {
                events.push(Event::PointerMoved(pos));
            }
            events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            if !pressed {
                events.push(Event::PointerGone);
            }
        }
        TouchPhase::Move => events.push(Event::PointerMoved(pos)),
        TouchPhase::Cancel => events.push(Event::PointerGone),
    }
    h.step();
}

fn assert_no_pan(h: &Harness<'_, MapState>) {
    assert_eq!(h.state().output.pan_to_page_center, None);
}

#[test]
fn touch_folds_and_restores_the_minimap_without_panning() {
    touch_round_trip(vec2(640.0, 480.0), Theme::DEFAULT);
    touch_round_trip(vec2(200.0, 160.0), Theme::parse("dark-default").expect("dark theme"));
}

fn touch_round_trip(size: Vec2, theme: Theme) {
    let mut h = harness(size, theme);
    h.run_steps(3);
    let map = h.get_by_label(MAP).rect();
    let fold = h.get_by_label(FOLD).rect();
    assert!(map.contains_rect(fold));
    assert!(fold.width() >= 44.0 && fold.height() >= 44.0);
    assert!(map.right() <= size.x - 52.0 && map.top() >= 28.0);
    let map_target = map.left_bottom() + vec2(20.0, -20.0);

    touch(&mut h, TouchPhase::Start, fold.center());
    assert_no_pan(&h);
    touch(&mut h, TouchPhase::Move, map_target);
    assert_no_pan(&h);
    touch(&mut h, TouchPhase::End, map_target);
    assert_no_pan(&h);
    assert!(!h.state().collapsed, "dragging off the fold button must cancel the tap");

    let near_edge = fold.left_bottom() + vec2(2.0, -2.0);
    touch(&mut h, TouchPhase::Start, near_edge);
    assert_no_pan(&h);
    touch(&mut h, TouchPhase::End, near_edge);
    assert_no_pan(&h);
    assert!(h.state().collapsed);
    h.run_steps(3);

    assert!(h.query_by_label(MAP).is_none());
    let chip = h.get_by_label(EXPAND).rect();
    assert!(chip.width() >= 44.0 && chip.height() >= 44.0);
    assert!(chip.area() < map.area());
    assert!((chip.right() - map.right()).abs() < 1.0 && (chip.top() - map.top()).abs() < 1.0);
    touch(&mut h, TouchPhase::Start, chip.center());
    assert_no_pan(&h);
    touch(&mut h, TouchPhase::End, chip.center());
    assert_no_pan(&h);
    assert!(!h.state().collapsed);
    h.run_steps(3);

    let restored = h.get_by_label(MAP).rect();
    assert_eq!(map, restored);
    touch(&mut h, TouchPhase::Start, map_target);
    touch(&mut h, TouchPhase::Move, restored.center());
    assert!(h.state().output.pan_to_page_center.is_some(), "the map surface must remain available for panning");
    touch(&mut h, TouchPhase::End, restored.center());
    assert!(!h.state().collapsed);
}

#[test]
fn keyboard_focus_stays_with_the_minimap_toggle() {
    let mut h = harness(vec2(640.0, 480.0), Theme::DEFAULT);
    h.run_steps(3);
    h.get_by_label(FOLD).focus();
    h.step();
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.state().collapsed);
    assert!(h.query_by_label(EXPAND).is_some());

    h.key_press(Key::Space);
    h.run_steps(3);
    assert!(!h.state().collapsed);
    assert!(h.query_by_label(FOLD).is_some());
}

#[test]
fn touch_and_screen_reader_activation_find_the_last_ink() {
    let mut h = harness(vec2(1024., 768.), Theme::DEFAULT);
    h.state_mut().ink.push([12., 120., 160., 170.]);
    h.run_steps(4);
    let at = h.get_by_label("Map · Last stroke").rect().center();
    for _ in 0..2 {
        touch(&mut h, TouchPhase::Start, at);
        touch(&mut h, TouchPhase::End, at);
    }
    assert_eq!(h.state().jumps, 1);
    assert_no_pan(&h);
    h.get_by_label("Map · Last stroke").click_accesskit();
    h.run_steps(3);
    assert_eq!(h.state().jumps, 2);
    h.get_by_label("Map · Last stroke").focus();
    h.step();
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().jumps, 3);
}
