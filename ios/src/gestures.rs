//! iPadOS finger-only pan & pinch-zoom gesture bridge + `RawInput` touch/pointer filter.
//!
//! Pure-Rust gating, delta/scale math, and `RawInput` event filtering live at module top level so
//! they compile and run under `cargo test -p nocturne-ios` on Windows and macOS hosts. The UIKit
//! `UIPanGestureRecognizer` / `UIPinchGestureRecognizer` bridge lives inside `#[cfg(target_os = "ios")]`.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

/// Minimum single-step pinch scale ratio accepted from UIKit before clamping.
const MIN_PINCH_STEP_SCALE: f32 = 0.2;
/// Maximum single-step pinch scale ratio accepted from UIKit before clamping.
const MAX_PINCH_STEP_SCALE: f32 = 5.0;
/// Maximum accumulated pan delta magnitude per axis to match `NocturneApp::apply_external_pan`.
const MAX_PAN_ACCUM_PTS: f32 = 1.0e6;
/// Offscreen coordinate used when synthesizing a release for a cancelled/suppressed touch pointer
/// so `egui::PointerState` clears `down[Primary]` without firing a spurious click.
pub const OFFSCREEN_RELEASE_POS: [f32; 2] = [-10_000.0, -10_000.0];

/// Axis-aligned canvas hit-test rectangle in logical UIKit / egui points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GestureRect {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

impl GestureRect {
    /// Creates a `GestureRect` from `[min_x, min_y, max_x, max_y]`.
    pub fn from_bounds(bounds: [f32; 4]) -> Self {
        Self { min_x: bounds[0], min_y: bounds[1], max_x: bounds[2], max_y: bounds[3] }
    }

    /// Returns `true` when `(x, y)` and all bounds are finite and `(x, y)` lies inside the rect.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x.is_finite()
            && y.is_finite()
            && self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
            && x >= self.min_x
            && x <= self.max_x
            && y >= self.min_y
            && y <= self.max_y
    }
}

/// Contact radius threshold (in UIKit points) at or above which a `UITouch` is classified as a
/// resting palm rather than a deliberate finger for native pan/pinch/tap recognizers.
///
/// Normal iPad fingertips report `majorRadius` around `12–30 pt`, whereas a resting palm or side
/// of the hand typically exceeds `40 pt`. Zero, negative, or non-finite values (e.g. simulator)
/// are never classified as palms.
pub const PALM_MAJOR_RADIUS_PTS: f32 = 40.0;

/// Canvas history action triggered by native iPadOS multi-finger tap gestures
/// (2-finger tap -> Undo, 3-finger tap -> Redo).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureHistoryAction {
    Undo,
    Redo,
}

/// Maps a multi-finger tap touch count to a [`GestureHistoryAction`].
#[must_use]
pub const fn resolve_multi_finger_tap_action(touch_count: usize) -> Option<GestureHistoryAction> {
    match touch_count {
        2 => Some(GestureHistoryAction::Undo),
        3 => Some(GestureHistoryAction::Redo),
        _ => None,
    }
}

/// Sanitizes `egui::Context::zoom_factor()`, falling back to `1.0` for non-finite or non-positive values.
#[must_use]
pub fn sanitize_zoom_factor(zoom_factor: f32) -> f32 {
    if zoom_factor.is_finite() && zoom_factor > 0.0 { zoom_factor } else { 1.0 }
}

/// Converts a UIKit view-point position `[x, y]` into egui logical points (`uikit_pts / zoom_factor`).
#[must_use]
pub fn uikit_point_to_egui(pos: [f32; 2], zoom_factor: f32) -> Option<[f32; 2]> {
    if !(pos[0].is_finite() && pos[1].is_finite()) {
        return None;
    }
    let z = sanitize_zoom_factor(zoom_factor);
    let out = [pos[0] / z, pos[1] / z];
    (out[0].is_finite() && out[1].is_finite()).then_some(out)
}

/// Converts a UIKit view-point translation delta `[dx, dy]` into egui logical points
/// (`uikit_delta / zoom_factor`), collapsing non-finite inputs to `[0.0, 0.0]`.
#[must_use]
pub fn uikit_delta_to_egui(delta: [f32; 2], zoom_factor: f32) -> [f32; 2] {
    if !(delta[0].is_finite() && delta[1].is_finite()) {
        return [0.0, 0.0];
    }
    let z = sanitize_zoom_factor(zoom_factor);
    let out = [delta[0] / z, delta[1] / z];
    if out[0].is_finite() && out[1].is_finite() { out } else { [0.0, 0.0] }
}

/// Returns `true` when `major_radius_pts` indicates a resting-palm contact.
#[must_use]
pub fn is_palm_touch_radius(major_radius_pts: f32) -> bool {
    major_radius_pts.is_finite() && major_radius_pts >= PALM_MAJOR_RADIUS_PTS
}

/// Contact radius threshold (in UIKit points) at or above which a `UITouch` is rejected by
/// `UIPinchGestureRecognizer` when Apple Pencil is not active.
///
/// A slightly flat thumb during a two-finger pinch on iPadOS frequently reports `majorRadius`
/// around `40–60 pt`, which exceeds [`PALM_MAJOR_RADIUS_PTS`]. Only large palm contacts
/// (`>= 65 pt`) are rejected for pinch when no stylus is active.
pub const PINCH_PALM_MAJOR_RADIUS_PTS: f32 = 65.0;

/// Returns `true` when a `UITouch` should be accepted by native finger pan/pinch/tap recognizers.
///
/// Rejects non-direct touches (such as Apple Pencil), resting palms
/// (`major_radius_pts >= PALM_MAJOR_RADIUS_PTS`), and pan touches while an Apple Pencil stroke is active.
#[must_use]
pub fn should_receive_gesture_touch(is_direct_finger: bool, major_radius_pts: f32, stylus_active: bool, is_pan_recognizer: bool) -> bool {
    if !is_direct_finger || is_palm_touch_radius(major_radius_pts) {
        return false;
    }
    !(is_pan_recognizer && stylus_active)
}

/// Returns `true` when a `UITouch` should be accepted by the native `UIPinchGestureRecognizer`.
///
/// Rejects non-direct touches (such as Apple Pencil), rejects resting palms
/// (`>= PALM_MAJOR_RADIUS_PTS`) while an Apple Pencil stroke is active, and when no stylus is
/// active only rejects large palm contacts (`>= PINCH_PALM_MAJOR_RADIUS_PTS`) so a flat thumb
/// (`40–60 pt`) during a two-finger pinch is never dropped.
#[must_use]
pub fn should_receive_pinch_touch(is_direct_finger: bool, major_radius_pts: f32, stylus_active: bool) -> bool {
    if !is_direct_finger {
        return false;
    }
    if !major_radius_pts.is_finite() {
        return true;
    }
    let threshold = if stylus_active { PALM_MAJOR_RADIUS_PTS } else { PINCH_PALM_MAJOR_RADIUS_PTS };
    major_radius_pts < threshold
}

/// Edge swipes are measured in UIKit points, independent of interface scaling.
#[must_use]
pub fn edge_history_direction(start_x: f32, width: f32, delta: [f32; 2]) -> Option<bool> {
    if !start_x.is_finite() || !width.is_finite() || width <= 0.0 || !delta[0].is_finite() || !delta[1].is_finite() {
        return None;
    }
    if delta[0].abs() < 72.0 || delta[0].abs() <= 2.0 * delta[1].abs() {
        return None;
    }
    if (0.0..=28.0).contains(&start_x) && delta[0] > 0.0 {
        Some(false)
    } else if start_x >= width - 28.0 && start_x <= width && delta[0] < 0.0 {
        Some(true)
    } else {
        None
    }
}

/// Shared state between UIKit pan/pinch/tap recognizers and the per-frame `eframe` shell hook.
#[derive(Clone, Debug, PartialEq)]
pub struct GestureBridgeState {
    pub finger_drawing: bool,
    pub history_taps_enabled: bool,
    pub edge_history_enabled: [bool; 2],
    pub edge_candidate: Option<(f32, f32, [f32; 2])>,
    pub pending_navigation: Vec<bool>,
    pub canvas_rect: Option<GestureRect>,
    pub egui_using_pointer: bool,
    pub canvas_overlay_blocked: bool,
    pub pan_active: bool,
    /// UIKit can finish a pan before egui reads the touches it cancelled.
    pub pan_awaiting_touch_filter: bool,
    pub pinch_active: bool,
    pub pending_pan_delta: [f32; 2],
    pub pending_pinch: Option<(f32, Option<[f32; 2]>)>,
    pub pending_history_actions: Vec<GestureHistoryAction>,
    pub needs_pointer_release: bool,
    pub known_stylus_ids: BTreeSet<u64>,
    pub stylus_active: bool,
    pub zoom_factor: f32,
    /// The contact the window layer is turning into the pointer: the first one down, until it
    /// lifts. Followed here because pointer events do not say which contact made them.
    pub pointer_touch: Option<u64>,
}

impl Default for GestureBridgeState {
    fn default() -> Self {
        Self {
            finger_drawing: false,
            history_taps_enabled: true,
            edge_history_enabled: [false; 2],
            edge_candidate: None,
            pending_navigation: Vec::new(),
            canvas_rect: None,
            egui_using_pointer: false,
            canvas_overlay_blocked: false,
            pan_active: false,
            pan_awaiting_touch_filter: false,
            pinch_active: false,
            pending_pan_delta: [0.0, 0.0],
            pending_pinch: None,
            pending_history_actions: Vec::new(),
            needs_pointer_release: false,
            known_stylus_ids: BTreeSet::new(),
            stylus_active: false,
            zoom_factor: 1.0,
            pointer_touch: None,
        }
    }
}

impl GestureBridgeState {
    /// Creates an idle `GestureBridgeState` with `zoom_factor = 1.0`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` while either the native finger pan or native pinch recognizer is active.
    pub fn is_native_gesture_active(&self) -> bool {
        self.pan_active || self.pinch_active
    }

    /// Returns `true` when an Apple Pencil contact is currently active.
    #[must_use]
    pub fn is_stylus_active(&self) -> bool {
        self.stylus_active || !self.known_stylus_ids.is_empty()
    }

    /// Updates the egui `zoom_factor`, falling back to `1.0` for non-finite or non-positive values.
    pub fn set_zoom_factor(&mut self, zoom_factor: f32) {
        self.zoom_factor = sanitize_zoom_factor(zoom_factor);
    }

    /// Returns the sanitized `zoom_factor` (always finite and positive).
    #[must_use]
    pub fn zoom_factor(&self) -> f32 {
        sanitize_zoom_factor(self.zoom_factor)
    }

    /// Marks the UIKit pan as the owner of its touches.
    pub fn begin_pan(&mut self) {
        self.pan_active = true;
        self.pan_awaiting_touch_filter = true;
        self.needs_pointer_release = true;
    }

    /// Drops unapplied movement from an interrupted pan. Reports whether UIKit needs to reset
    /// its recognizer.
    fn cancel_pan(&mut self) -> bool {
        let was_active = self.pan_active || self.pending_pan_delta != [0.0, 0.0];
        self.pan_active = false;
        self.edge_candidate = None;
        self.pending_pan_delta = [0.0, 0.0];
        was_active
    }

    /// Synchronizes stylus activity and immediately cancels any in-flight pan when `stylus_active`
    /// is `true`. Returns `true` if a live pan was interrupted.
    pub fn set_stylus_active(&mut self, stylus_active: bool) -> bool {
        self.stylus_active = stylus_active;
        if stylus_active { self.cancel_pan() } else { false }
    }

    /// Returns `true` when `(x, y)` (in egui logical points) lies inside the current canvas rect.
    pub fn point_in_canvas(&self, x: f32, y: f32) -> bool {
        self.canvas_rect.is_some_and(|rect| rect.contains(x, y))
    }

    /// Converts `(x_uikit, y_uikit)` from UIKit view points via `self.zoom_factor()` and checks
    /// whether the resulting egui logical point lies inside `self.canvas_rect`.
    #[must_use]
    pub fn point_in_canvas_uikit(&self, x_uikit: f32, y_uikit: f32) -> bool {
        uikit_point_to_egui([x_uikit, y_uikit], self.zoom_factor()).is_some_and(|[ex, ey]| self.point_in_canvas(ex, ey))
    }

    /// Accumulates an incremental pan delta in egui logical points.
    pub fn accumulate_pan(&mut self, dx: f32, dy: f32) {
        let [inc_x, inc_y] = compute_incremental_pan(dx, dy);
        if inc_x == 0.0 && inc_y == 0.0 {
            return;
        }
        let next_x = self.pending_pan_delta[0] + inc_x;
        let next_y = self.pending_pan_delta[1] + inc_y;
        if next_x.is_finite() && next_y.is_finite() {
            self.pending_pan_delta = [next_x.clamp(-MAX_PAN_ACCUM_PTS, MAX_PAN_ACCUM_PTS), next_y.clamp(-MAX_PAN_ACCUM_PTS, MAX_PAN_ACCUM_PTS)];
        }
    }

    /// Converts an incremental UIKit pan translation via `self.zoom_factor()` into egui logical
    /// points and accumulates it (ignoring pan deltas while a stylus stroke is active).
    pub fn accumulate_pan_uikit(&mut self, dx_uikit: f32, dy_uikit: f32) {
        if self.is_stylus_active() {
            return;
        }
        let [dx, dy] = uikit_delta_to_egui([dx_uikit, dy_uikit], self.zoom_factor());
        self.accumulate_pan(dx, dy);
    }

    /// Hold only a plausible one-finger inward swipe. When it turns into a pan,
    /// apply all its movement immediately, including the part held at the edge.
    pub fn track_pan_uikit(&mut self, delta: [f32; 2], one_finger: bool) {
        let Some((start, width, mut total)) = self.edge_candidate.take() else {
            self.accumulate_pan_uikit(delta[0], delta[1]);
            return;
        };
        total[0] += delta[0];
        total[1] += delta[1];
        let right = start > width / 2.0;
        let inward = if right { -total[0] } else { total[0] };
        if one_finger
            && !self.is_stylus_active()
            && !self.finger_drawing
            && self.edge_history_enabled[usize::from(right)]
            && inward >= -8.0
            && total[1].abs() <= 12.0_f32.max(inward * 0.5)
        {
            self.edge_candidate = Some((start, width, total));
        } else {
            self.accumulate_pan_uikit(total[0], total[1]);
        }
    }

    /// Consume the final translation, resolving an edge history gesture if one is pending.
    pub fn finish_pan_uikit(&mut self, delta: [f32; 2]) {
        if !std::mem::take(&mut self.pan_active) {
            return;
        }
        let Some((start, width, mut total)) = self.edge_candidate.take() else {
            self.accumulate_pan_uikit(delta[0], delta[1]);
            return;
        };
        if self.is_stylus_active() {
            return;
        }
        total[0] += delta[0];
        total[1] += delta[1];
        if let Some(forward) = edge_history_direction(start, width, total)
            && !self.finger_drawing
            && self.edge_history_enabled[usize::from(forward)]
        {
            self.pending_navigation.push(forward);
        } else {
            self.accumulate_pan_uikit(total[0], total[1]);
        }
    }

    /// Accumulates a multiplicative incremental pinch scale and latest focal point in egui logical points.
    pub fn accumulate_pinch(&mut self, scale: f32, focal: Option<[f32; 2]>) {
        let Some((step_scale, clean_focal)) = compute_incremental_pinch(scale, focal) else {
            return;
        };
        self.pending_pinch = Some(match self.pending_pinch {
            Some((prev_scale, prev_focal)) => {
                let combined = (prev_scale * step_scale).clamp(MIN_PINCH_STEP_SCALE, MAX_PINCH_STEP_SCALE);
                let safe_scale = if combined.is_finite() && combined > 0.0 { combined } else { step_scale };
                (safe_scale, clean_focal.or(prev_focal))
            }
            None => (step_scale, clean_focal),
        });
    }

    /// Converts a UIKit pinch focal point via `self.zoom_factor()` into egui logical points and
    /// accumulates the multiplicative pinch step.
    pub fn accumulate_pinch_uikit(&mut self, scale: f32, focal_uikit: Option<[f32; 2]>) {
        let focal_egui = focal_uikit.and_then(|pos| uikit_point_to_egui(pos, self.zoom_factor()));
        self.accumulate_pinch(scale, focal_egui);
    }

    /// Applies a final scale only when it contains movement since the last update.
    pub fn finish_pinch_uikit(&mut self, scale: f32, focal_uikit: Option<[f32; 2]>) {
        if scale != 1.0 {
            self.accumulate_pinch_uikit(scale, focal_uikit);
        }
        self.pinch_active = false;
    }

    /// Queues a native 2-finger Undo or 3-finger Redo tap action and arms stuck-pointer cleanup.
    pub fn push_history_action(&mut self, action: GestureHistoryAction) {
        self.pending_history_actions.push(action);
        self.needs_pointer_release = true;
    }

    /// Drains any accumulated finite non-zero pan delta in egui logical points.
    pub fn drain_pan_delta(&mut self) -> Option<[f32; 2]> {
        let delta = self.pending_pan_delta;
        self.pending_pan_delta = [0.0, 0.0];
        (delta[0].is_finite() && delta[1].is_finite() && (delta[0] != 0.0 || delta[1] != 0.0)).then_some(delta)
    }

    /// Drains any accumulated pinch scale factor and latest focal point in egui logical points.
    pub fn drain_pinch(&mut self) -> Option<(f32, Option<[f32; 2]>)> {
        self.pending_pinch.take()
    }

    /// Drains queued multi-finger Undo/Redo tap actions in FIFO order.
    pub fn drain_history_actions(&mut self) -> Vec<GestureHistoryAction> {
        std::mem::take(&mut self.pending_history_actions)
    }
}

/// Shared handle type used by UIKit delegates and `GestureBridge`.
pub type SharedGestureState = Rc<RefCell<GestureBridgeState>>;

/// Returns `true` when the native finger-only `UIPanGestureRecognizer` should begin.
pub fn should_begin_native_pan(touch_count: usize, finger_drawing: bool, in_canvas: bool, egui_using_pointer: bool) -> bool {
    !egui_using_pointer && in_canvas && if finger_drawing { touch_count >= 2 } else { (1..=2).contains(&touch_count) }
}

/// Extended pan-gating check that also prevents native pan from starting while an Apple Pencil
/// stroke is active.
#[must_use]
pub fn should_begin_native_pan_for_input(
    touch_count: usize,
    finger_drawing: bool,
    in_canvas: bool,
    egui_using_pointer: bool,
    stylus_active: bool,
) -> bool {
    !stylus_active && should_begin_native_pan(touch_count, finger_drawing, in_canvas, egui_using_pointer)
}

/// Returns `true` when the native `UIPinchGestureRecognizer` should begin.
pub fn should_begin_native_pinch(touch_count: usize, in_canvas: bool, egui_using_pointer: bool) -> bool {
    !egui_using_pointer && in_canvas && touch_count >= 2
}

/// Returns `true` when the native `UIPinchGestureRecognizer` should begin based on the individual
/// touch positions (in egui logical points) rather than only their midpoint.
///
/// Requires `!blocked`, at least two touches, a valid `canvas_rect`, and at least one touch (or
/// the finite midpoint of the touches) inside `canvas_rect`, so placing one finger near the canvas
/// margin/edge and the other on the page still pinches reliably.
#[must_use]
pub fn should_begin_native_pinch_for_touches(
    touch_count: usize,
    canvas_rect: Option<GestureRect>,
    touch_positions: &[[f32; 2]],
    blocked: bool,
) -> bool {
    if blocked || touch_count < 2 {
        return false;
    }
    let Some(rect) = canvas_rect else {
        return false;
    };
    if touch_positions.iter().any(|&[x, y]| rect.contains(x, y)) {
        return true;
    }
    let mut sum_x = 0.0_f32;
    let mut sum_y = 0.0_f32;
    let mut finite_count = 0usize;
    for &[x, y] in touch_positions {
        if x.is_finite() && y.is_finite() {
            sum_x += x;
            sum_y += y;
            finite_count += 1;
        }
    }
    if finite_count == 0 {
        return false;
    }
    let count_f = finite_count as f32;
    rect.contains(sum_x / count_f, sum_y / count_f)
}

/// Returns `true` when a native 2-finger Undo or 3-finger Redo tap gesture should begin/fire.
#[must_use]
pub fn should_begin_native_multi_finger_tap(required_touches: usize, in_canvas: bool, egui_using_pointer: bool, stylus_active: bool) -> bool {
    !egui_using_pointer && !stylus_active && in_canvas && resolve_multi_finger_tap_action(required_touches).is_some()
}

/// Extracts the most recent finite touch or pointer position from an `egui::RawInput` event batch.
#[must_use]
pub fn latest_pointer_pos_in_events(events: &[egui::Event]) -> Option<egui::Pos2> {
    events.iter().rev().find_map(|ev| match ev {
        egui::Event::Touch { pos, .. } | egui::Event::PointerMoved(pos) | egui::Event::PointerButton { pos, .. } if pos.is_finite() => Some(*pos),
        _ => None,
    })
}

/// Extracts the most recent finite position from *active* touch/pointer contacts in an
/// `egui::RawInput` event batch, ignoring lift/cancel events (`TouchPhase::End | Cancel`,
/// `PointerButton { pressed: false, .. }`, `PointerGone`) so releasing a finger on a foreground
/// overlay never latches `egui_using_pointer = true` into subsequent frames.
#[must_use]
pub fn latest_active_pointer_pos_in_events(events: &[egui::Event]) -> Option<egui::Pos2> {
    let mut active_touches: Vec<(egui::TouchId, egui::Pos2)> = Vec::new();
    let mut active_pointer: Option<egui::Pos2> = None;
    let mut saw_release_or_end = false;
    let mut saw_active_press = false;

    for ev in events {
        match ev {
            egui::Event::Touch { id, phase: egui::TouchPhase::Start | egui::TouchPhase::Move, pos, .. } => {
                active_touches.retain(|(tid, _)| tid != id);
                if pos.is_finite() {
                    active_touches.push((*id, *pos));
                }
            }
            egui::Event::Touch { id, phase: egui::TouchPhase::End | egui::TouchPhase::Cancel, .. } => {
                active_touches.retain(|(tid, _)| tid != id);
                active_pointer = None;
                saw_release_or_end = true;
            }
            egui::Event::PointerButton { pos, pressed: true, .. } => {
                if pos.is_finite() {
                    active_pointer = Some(*pos);
                    saw_active_press = true;
                }
            }
            egui::Event::PointerButton { pressed: false, .. } | egui::Event::PointerGone => {
                active_pointer = None;
                saw_release_or_end = true;
                saw_active_press = false;
            }
            egui::Event::PointerMoved(pos) if pos.is_finite() && (saw_active_press || !saw_release_or_end) => {
                active_pointer = Some(*pos);
            }
            _ => {}
        }
    }

    active_touches.last().map(|(_, pos)| *pos).or(active_pointer)
}

/// Returns `true` when an egui popup, modal, dialog window (`Order::Middle`+), foreground overlay,
/// source view, or active touch resize/ink handle owns the pointer inside the canvas, so native
/// pan/pinch recognizers should yield.
///
/// Unlike `ctx.egui_is_using_pointer()`, this does NOT fire for `potential_click_id` or
/// `potential_drag_id` from normal `Sense::click()` / `Sense::click_and_drag()` canvas widgets
/// (`open-paper`, `ink-layer`, `ink-overlay`, text blocks), allowing 1-finger pan and 2-finger
/// pan/pinch to begin.
#[must_use]
pub fn egui_overlay_blocks_native_gesture(ctx: &egui::Context, show_source: bool, touch_pos: Option<egui::Pos2>) -> bool {
    egui_overlay_blocks_native_gesture_with_held_body(ctx, show_source, touch_pos, true)
}

/// Like [`egui_overlay_blocks_native_gesture`], with control over whether the held-ink selection
/// box body blocks the gesture (`false` for long press and two-finger pan so a large selection
/// never swallows the context menu or prevents panning away; corner resize handles always block).
#[must_use]
pub fn egui_overlay_blocks_native_gesture_with_held_body(
    ctx: &egui::Context,
    show_source: bool,
    touch_pos: Option<egui::Pos2>,
    block_held_body: bool,
) -> bool {
    if show_source || ctx.any_popup_open() || ctx.memory(|m| m.top_modal_layer().is_some()) {
        return true;
    }
    let pos = touch_pos.or_else(|| ctx.input(|i| i.pointer.any_down().then(|| i.pointer.interact_pos()).flatten()));
    if let Some(pos) = pos.filter(|p| p.is_finite()) {
        if ctx.layer_id_at(pos).is_some_and(|layer| layer.order >= egui::Order::Middle) {
            return true;
        }
        let ink_blocks =
            if block_held_body { nocturne_ui_egui::inkpad::held_handle_at(ctx, pos) } else { nocturne_ui_egui::inkpad::held_corner_at(ctx, pos) };
        if nocturne_ui_egui::containers::active_touch_handle_at(ctx, pos) || ink_blocks {
            return true;
        }
    }
    false
}

/// UIKit asks whether to *begin* a pan only after the finger has moved.
/// A quick drag may already be outside a rotation handle, pen case or
/// resize grip by then. Give those controls ownership at touch-down.
/// The body of a selection still allows a second finger to join the pan.
#[cfg(any(test, target_os = "ios"))]
fn pan_accepts_origin(ctx: &egui::Context, uikit: [f32; 2], zoom_factor: f32) -> bool {
    let Some([x, y]) = uikit_point_to_egui(uikit, zoom_factor) else { return false };
    !egui_overlay_blocks_native_gesture_with_held_body(ctx, false, Some(egui::pos2(x, y)), false)
}

/// Returns `true` when an egui popup, modal, canvas-blocking overlay, or foreground UI chrome
/// should block a native two-finger pinch gesture.
///
/// Unlike [`egui_overlay_blocks_native_gesture`]:
/// - Single-finger resize/held-ink handles are ignored because a two-finger pinch is never a
///   one-finger handle drag.
/// - Individual finger positions are inspected so straddling a floating pill (midpoint on the pill,
///   fingers on the canvas) or touching one finger on open canvas does not block pinch; pinch is
///   blocked only when *all* finite touch positions land on `Order::Middle`+ UI chrome.
#[must_use]
pub fn egui_overlay_blocks_native_pinch(ctx: &egui::Context, canvas_overlay_blocked: bool, touch_positions: &[egui::Pos2]) -> bool {
    if canvas_overlay_blocked || ctx.any_popup_open() || ctx.memory(|m| m.top_modal_layer().is_some()) {
        return true;
    }
    let mut saw_finite = false;
    for &pos in touch_positions {
        if !pos.is_finite() {
            continue;
        }
        saw_finite = true;
        let on_overlay = ctx.layer_id_at(pos).is_some_and(|layer| layer.order >= egui::Order::Middle);
        if !on_overlay {
            return false;
        }
    }
    if saw_finite {
        return true;
    }
    ctx.input(|i| i.pointer.any_down().then(|| i.pointer.interact_pos()).flatten())
        .filter(|p| p.is_finite())
        .is_some_and(|pos| ctx.layer_id_at(pos).is_some_and(|layer| layer.order >= egui::Order::Middle))
}

/// Returns `true` when a long-press at `pos` lands inside the open page canvas and no modal,
/// dialog, backstage screen, source view, popup, or foreground overlay (`Order::Middle`+) owns
/// `pos`.
///
/// Outside the open page canvas (modal confirmation buttons such as Delete notebook, top bar,
/// ribbon, backstage, drawer), synthetic `PointerButton::Secondary` injection must be suppressed:
/// in `egui 0.37`, any `PointerButton { pressed: false }` clears `PointerState::press_origin`
/// while the finger is still down, canceling deliberate taps (>= 0.50 s), whereas egui's built-in
/// `LONG_TOUCHED` flag already opens `.context_menu(...)` on `Sense::click()` widgets.
#[must_use]
pub fn should_inject_canvas_long_press(ctx: &egui::Context, page_rect: Option<egui::Rect>, canvas_overlay_open: bool, pos: egui::Pos2) -> bool {
    if canvas_overlay_open || !pos.is_finite() {
        return false;
    }
    let Some(rect) = page_rect else {
        return false;
    };
    if !rect.contains(pos) {
        return false;
    }
    // Allow long press inside a held-ink box body (blocking only corner handles and overlays)
    // so a stationary hold on a lasso selection opens the menu instead of being swallowed.
    !egui_overlay_blocks_native_gesture_with_held_body(ctx, false, Some(pos), false)
}

/// Validates an incremental pan delta in logical points matching `NocturneApp::apply_external_pan`.
///
/// Positive `(dx, dy)` moves the canvas/scroll in the direction of the finger drag (natural scrolling),
/// and any non-finite input collapses to `[0.0, 0.0]`.
pub fn compute_incremental_pan(dx: f32, dy: f32) -> [f32; 2] {
    if dx.is_finite() && dy.is_finite() { [dx, dy] } else { [0.0, 0.0] }
}

/// Validates and clamps an incremental pinch scale factor and optional focal point.
///
/// Non-finite or non-positive scales return `None`; non-finite focal coordinates sanitize to `None`.
pub fn compute_incremental_pinch(scale: f32, focal: Option<[f32; 2]>) -> Option<(f32, Option<[f32; 2]>)> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let clamped = scale.clamp(MIN_PINCH_STEP_SCALE, MAX_PINCH_STEP_SCALE);
    let clean_focal = focal.filter(|[x, y]| x.is_finite() && y.is_finite());
    Some((clamped, clean_focal))
}

/// Pure-Rust touch phase mirroring `egui::TouchPhase`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PureTouchPhase {
    Start,
    Move,
    End,
    Cancel,
}

/// Pure-Rust input event mirroring the `egui::Event` variants inspected by the gesture filter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PureInputEvent {
    Touch { device_id: u64, id: u64, phase: PureTouchPhase, pos: [f32; 2], force: Option<f32> },
    PointerMoved([f32; 2]),
    PointerButton { pos: [f32; 2], primary: bool, pressed: bool },
    PointerGone,
    Zoom(f32),
    Other,
}

enum EventKind {
    Touch { id: u64, phase: PureTouchPhase, is_stylus_force: bool, pos: [f32; 2] },
    PointerMoved([f32; 2]),
    PointerButton { primary: bool, pressed: bool, pos: [f32; 2] },
    PointerGone,
    Zoom,
    Other,
}

fn pos_matches(a: [f32; 2], b: [f32; 2]) -> bool {
    a[0].is_finite() && a[1].is_finite() && b[0].is_finite() && b[1].is_finite() && (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
}

struct ReleaseEventFns<M, R, G> {
    pointer_moved: M,
    primary_release: R,
    pointer_gone: G,
}

fn filter_events_core<E, M, R, G>(
    events: &mut Vec<E>,
    state: &mut GestureBridgeState,
    pointer_was_down: bool,
    stylus_active_hint: bool,
    active_stylus_ids: &BTreeSet<u64>,
    classify: impl Fn(&E) -> EventKind,
    release_fns: ReleaseEventFns<M, R, G>,
) where
    M: Fn([f32; 2]) -> E,
    R: Fn([f32; 2]) -> E,
    G: Fn() -> E,
{
    let native_active = state.is_native_gesture_active();
    let finished_pan_pending = state.pan_awaiting_touch_filter && !native_active;

    for ev in events.iter() {
        if let EventKind::Touch { id, phase: PureTouchPhase::Start | PureTouchPhase::Move, is_stylus_force: true, .. } = classify(ev) {
            state.known_stylus_ids.insert(id);
        }
    }

    let mut frame_stylus_ids = state.known_stylus_ids.clone();
    frame_stylus_ids.extend(active_stylus_ids.iter().copied());
    let stylus_active = stylus_active_hint || !frame_stylus_ids.is_empty();

    let mut frame_has_stylus_touch = false;
    let mut stylus_positions = Vec::new();
    let mut ended_stylus_ids = Vec::new();
    let mut native_cancelled_fingers = BTreeSet::new();
    for ev in events.iter() {
        if let EventKind::Touch { id, phase, is_stylus_force, pos } = classify(ev) {
            let is_stylus = is_stylus_force || frame_stylus_ids.contains(&id);
            if is_stylus {
                frame_has_stylus_touch = true;
                stylus_positions.push(pos);
                if matches!(phase, PureTouchPhase::End | PureTouchPhase::Cancel) {
                    ended_stylus_ids.push(id);
                }
            } else if finished_pan_pending && phase == PureTouchPhase::Cancel {
                native_cancelled_fingers.insert(id);
            }
        }
    }
    let should_suppress_pointer = |pos: [f32; 2]| -> bool {
        if !native_active {
            return false;
        }
        // While native finger pan/pinch is active, suppress all pointer events unless they match
        // a stylus touch position in this frame.
        !stylus_positions.iter().any(|&p| pos_matches(p, pos))
    };

    let mut filtered = Vec::with_capacity(events.len() + 3);
    let mut saw_non_stylus_cancel = false;
    let mut suppressed_non_stylus_pointer = false;
    let mut kept_non_stylus_primary_press = false;
    let mut already_released_in_frame = false;
    // The window layer makes a pointer of the first contact alone. A palm that landed before
    // the pen is that contact: while the pen writes, the palm's pointer must not move or press
    // anything. Which contact owns the pointer is followed from the touches themselves, in the
    // order the window layer sends them (a touch, then the pointer events made from it), and
    // not from positions: a contact's lift can be reported a little away from its last move.
    let mut pointer_owner = state.pointer_touch;

    for ev in events.drain(..) {
        if let EventKind::Touch { id, phase, .. } = classify(&ev) {
            match phase {
                PureTouchPhase::Start if state.pointer_touch.is_none() => {
                    state.pointer_touch = Some(id);
                    pointer_owner = Some(id);
                }
                // The pointer events of a lift come after its touch, so the owner is remembered
                // until the frame ends.
                PureTouchPhase::End | PureTouchPhase::Cancel if state.pointer_touch == Some(id) => state.pointer_touch = None,
                _ => {}
            }
        }
        let palm_owns_pointer = stylus_active && pointer_owner.is_some_and(|id| !frame_stylus_ids.contains(&id));
        let native_pan_owns_pointer = pointer_owner.is_some_and(|id| native_cancelled_fingers.contains(&id));
        match classify(&ev) {
            EventKind::Touch { id, is_stylus_force, .. } => {
                let is_stylus = is_stylus_force || frame_stylus_ids.contains(&id);
                if is_stylus {
                    // Apple Pencil (`force: Some(_)` or known stylus `TouchId`) must never be suppressed or delayed.
                    filtered.push(ev);
                } else if let EventKind::Touch { phase, .. } = classify(&ev) {
                    let is_cancel = matches!(phase, PureTouchPhase::Cancel);
                    let is_release = matches!(phase, PureTouchPhase::End | PureTouchPhase::Cancel);
                    if is_release {
                        if is_cancel {
                            saw_non_stylus_cancel = true;
                        }
                        // Keep both `TouchPhase::End` and `TouchPhase::Cancel` so `TouchLongPress`
                        // and `egui::TouchState` never leak active touch contacts.
                        filtered.push(ev);
                    } else if !native_active && !native_cancelled_fingers.contains(&id) {
                        filtered.push(ev);
                    }
                }
            }
            EventKind::PointerMoved(pos) => {
                if should_suppress_pointer(pos) || palm_owns_pointer || native_pan_owns_pointer {
                    suppressed_non_stylus_pointer = true;
                } else {
                    filtered.push(ev);
                }
            }
            EventKind::PointerButton { primary: true, pressed, pos } => {
                // A palm's release is let through: it only lets go of the palm's own press.
                if should_suppress_pointer(pos) || (palm_owns_pointer && pressed) || native_pan_owns_pointer {
                    suppressed_non_stylus_pointer = true;
                } else {
                    if pressed {
                        if !stylus_active && !frame_has_stylus_touch {
                            kept_non_stylus_primary_press = true;
                            already_released_in_frame = false;
                        }
                    } else {
                        already_released_in_frame = true;
                    }
                    filtered.push(ev);
                }
            }
            EventKind::PointerButton { primary: false, .. } | EventKind::PointerGone | EventKind::Other => {
                filtered.push(ev);
            }
            EventKind::Zoom => {
                if !state.pinch_active {
                    filtered.push(ev);
                }
            }
        }
    }

    let release_triggered = saw_non_stylus_cancel || suppressed_non_stylus_pointer || state.needs_pointer_release;
    if finished_pan_pending || saw_non_stylus_cancel {
        state.pan_awaiting_touch_filter = false;
    }
    let had_down_pointer = pointer_was_down || kept_non_stylus_primary_press;
    let stylus_blocking_release = stylus_active || frame_has_stylus_touch;
    let mut synthesized_release = false;
    if release_triggered && had_down_pointer && !stylus_blocking_release && !already_released_in_frame {
        filtered.push((release_fns.pointer_moved)(OFFSCREEN_RELEASE_POS));
        filtered.push((release_fns.primary_release)(OFFSCREEN_RELEASE_POS));
        filtered.push((release_fns.pointer_gone)());
        synthesized_release = true;
    }
    if synthesized_release || already_released_in_frame || !had_down_pointer {
        state.needs_pointer_release = false;
    } else if release_triggered && had_down_pointer && stylus_blocking_release {
        state.needs_pointer_release = true;
    }

    for id in ended_stylus_ids {
        state.known_stylus_ids.remove(&id);
    }

    *events = filtered;
}

fn classify_pure_event(ev: &PureInputEvent) -> EventKind {
    match ev {
        PureInputEvent::Touch { id, phase, pos, force, .. } => {
            EventKind::Touch { id: *id, phase: *phase, is_stylus_force: force.is_some_and(f32::is_finite), pos: *pos }
        }
        PureInputEvent::PointerMoved(pos) => EventKind::PointerMoved(*pos),
        PureInputEvent::PointerButton { pos, primary, pressed } => EventKind::PointerButton { primary: *primary, pressed: *pressed, pos: *pos },
        PureInputEvent::PointerGone => EventKind::PointerGone,
        PureInputEvent::Zoom(_) => EventKind::Zoom,
        PureInputEvent::Other => EventKind::Other,
    }
}

/// Filters pure-Rust input events for active native pan/pinch gestures and stuck-pointer recovery.
pub fn filter_pure_events(events: &mut Vec<PureInputEvent>, state: &mut GestureBridgeState, pointer_was_down: bool, stylus_active: bool) {
    let empty_ids = BTreeSet::new();
    filter_events_core(
        events,
        state,
        pointer_was_down,
        stylus_active,
        &empty_ids,
        classify_pure_event,
        ReleaseEventFns {
            pointer_moved: PureInputEvent::PointerMoved,
            primary_release: |pos| PureInputEvent::PointerButton { pos, primary: true, pressed: false },
            pointer_gone: || PureInputEvent::PointerGone,
        },
    );
}

/// Filters pure-Rust input events using an explicit set of active stylus `TouchId`s (captured
/// before removing `End`/`Cancel` for the current frame).
pub fn filter_pure_events_with_stylus_ids(
    events: &mut Vec<PureInputEvent>,
    state: &mut GestureBridgeState,
    pointer_was_down: bool,
    active_stylus_ids: &BTreeSet<u64>,
) {
    filter_events_core(
        events,
        state,
        pointer_was_down,
        !active_stylus_ids.is_empty(),
        active_stylus_ids,
        classify_pure_event,
        ReleaseEventFns {
            pointer_moved: PureInputEvent::PointerMoved,
            primary_release: |pos| PureInputEvent::PointerButton { pos, primary: true, pressed: false },
            pointer_gone: || PureInputEvent::PointerGone,
        },
    );
}

/// Keep the last reading of each live contact. UIKit can interrupt a
/// sequence without sending a terminal touch to the window. egui clears its
/// keys on focus loss but needs an explicit cancellation for every touch.
#[cfg(any(test, target_os = "ios"))]
#[derive(Default)]
pub(crate) struct Contacts {
    live: std::collections::BTreeMap<egui::TouchId, (egui::TouchDeviceId, egui::Pos2, Option<f32>)>,
}

#[cfg(any(test, target_os = "ios"))]
impl Contacts {
    pub(crate) fn prepare(&mut self, events: &mut Vec<egui::Event>, interrupted: bool, pointer_was_down: bool) -> BTreeSet<egui::TouchId> {
        use egui::{Event, TouchPhase};
        let mut pens: BTreeSet<_> = self.live.iter().filter_map(|(&id, (_, _, p))| p.map(|_| id)).collect();
        let mut down = pointer_was_down;
        for event in events.iter() {
            match *event {
                Event::Touch { id, device_id, pos, phase: TouchPhase::Start | TouchPhase::Move, force } => {
                    let force = force.filter(|p| p.is_finite());
                    if force.is_some() {
                        pens.insert(id);
                    }
                    self.live.insert(id, (device_id, pos, force.or_else(|| pens.contains(&id).then_some(0.))));
                }
                Event::Touch { id, phase: TouchPhase::End | TouchPhase::Cancel, .. } => {
                    self.live.remove(&id);
                }
                Event::PointerButton { button: egui::PointerButton::Primary, pressed, .. } => down = pressed,
                _ => {}
            }
        }
        if interrupted {
            for (id, (device_id, pos, force)) in std::mem::take(&mut self.live) {
                events.push(Event::Touch { id, device_id, phase: TouchPhase::Cancel, pos, force });
            }
            if down {
                let pos = egui::pos2(OFFSCREEN_RELEASE_POS[0], OFFSCREEN_RELEASE_POS[1]);
                events.push(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
                events.push(Event::PointerGone);
            }
        }
        pens
    }
}

#[cfg(any(test, target_os = "ios"))]
fn filter_egui_events(events: &mut Vec<egui::Event>, state: &mut GestureBridgeState, pointer_was_down: bool, active_stylus_ids: &BTreeSet<u64>) {
    filter_events_core(
        events,
        state,
        pointer_was_down,
        !active_stylus_ids.is_empty(),
        active_stylus_ids,
        |ev| match ev {
            egui::Event::Touch { id, phase, pos, force, .. } => EventKind::Touch {
                id: id.0,
                phase: match phase {
                    egui::TouchPhase::Start => PureTouchPhase::Start,
                    egui::TouchPhase::Move => PureTouchPhase::Move,
                    egui::TouchPhase::End => PureTouchPhase::End,
                    egui::TouchPhase::Cancel => PureTouchPhase::Cancel,
                },
                is_stylus_force: force.is_some_and(f32::is_finite),
                pos: [pos.x, pos.y],
            },
            egui::Event::PointerMoved(pos) => EventKind::PointerMoved([pos.x, pos.y]),
            egui::Event::PointerButton { pos, button, pressed, .. } => {
                EventKind::PointerButton { primary: *button == egui::PointerButton::Primary, pressed: *pressed, pos: [pos.x, pos.y] }
            }
            egui::Event::PointerGone => EventKind::PointerGone,
            egui::Event::Zoom(_) => EventKind::Zoom,
            _ => EventKind::Other,
        },
        ReleaseEventFns {
            pointer_moved: |[x, y]: [f32; 2]| egui::Event::PointerMoved(egui::pos2(x, y)),
            primary_release: |[x, y]: [f32; 2]| egui::Event::PointerButton {
                pos: egui::pos2(x, y),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
            pointer_gone: || egui::Event::PointerGone,
        },
    );
    // The frame ID set includes the Pencil lift so its final events pass
    // through. UIKit can ask about the next finger before another frame
    // runs. Only contacts still down may block that new pan.
    state.stylus_active = !state.known_stylus_ids.is_empty();
}

#[cfg(target_os = "ios")]
pub mod ios {
    use super::{
        GestureBridgeState, GestureHistoryAction, GestureRect, SharedGestureState, egui_overlay_blocks_native_gesture,
        egui_overlay_blocks_native_gesture_with_held_body, egui_overlay_blocks_native_pinch, filter_egui_events, pan_accepts_origin,
        should_begin_native_multi_finger_tap, should_begin_native_pan_for_input, should_begin_native_pinch_for_touches, should_receive_gesture_touch,
        should_receive_pinch_touch, uikit_point_to_egui,
    };
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_core_foundation::CGPoint;
    use objc2_foundation::{NSArray, NSNumber};
    use objc2_ui_kit::{
        UIGestureRecognizer, UIGestureRecognizerDelegate, UIGestureRecognizerState, UIPanGestureRecognizer, UIPinchGestureRecognizer,
        UITapGestureRecognizer, UITouch, UITouchType, UIView,
    };
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;
    use std::rc::Rc;

    #[allow(unsafe_code)]
    // SAFETY: `NocturneGestureDelegate` subclasses `NSObject` with `MainThreadOnly` thread kind,
    // has no custom `Drop`, and only exposes UIKit target-action and `UIGestureRecognizerDelegate` methods.
    mod delegate_class {
        use super::*;

        pub(super) struct GestureDelegateIvars {
            state: SharedGestureState,
            egui_ctx: egui::Context,
            pan_addr: Cell<usize>,
            pinch_addr: Cell<usize>,
            two_finger_tap_addr: Cell<usize>,
            three_finger_tap_addr: Cell<usize>,
        }

        define_class!(
            #[unsafe(super(NSObject))]
            #[thread_kind = MainThreadOnly]
            #[ivars = GestureDelegateIvars]
            pub(super) struct NocturneGestureDelegate;

            impl NocturneGestureDelegate {
                #[unsafe(method(handlePan:))]
                fn __handle_pan(&self, recognizer: &UIPanGestureRecognizer) {
                    let cancel_pan_now = {
                        let Ok(mut state) = self.ivars().state.try_borrow_mut() else {
                            return;
                        };
                        match recognizer.state() {
                            UIGestureRecognizerState::Began | UIGestureRecognizerState::Changed => {
                                if state.is_stylus_active() {
                                    state.cancel_pan();
                                    true
                                } else {
                                    let is_began = recognizer.state() == UIGestureRecognizerState::Began;
                                    if is_began {
                                        state.begin_pan();
                                    } else if !state.pan_active {
                                        return;
                                    }
                                    let view = recognizer.view();
                                    let delta = recognizer.translationInView(view.as_deref());
                                    let delta = [delta.x as f32, delta.y as f32];
                                    let one_finger = recognizer.numberOfTouches() == 1;
                                    if is_began && one_finger && !state.finger_drawing && let Some(view) = view.as_deref() {
                                        let loc = recognizer.locationInView(Some(view));
                                        let width = view.bounds().size.width as f32;
                                        let start = loc.x as f32 - delta[0];
                                        if (state.edge_history_enabled[0] && (0.0..=28.0).contains(&start))
                                            || (state.edge_history_enabled[1] && start >= width - 28.0 && start <= width) {
                                            state.edge_candidate = Some((start, width, [0.0, 0.0]));
                                        }
                                    }
                                    state.track_pan_uikit(delta, one_finger);
                                    recognizer.setTranslation_inView(CGPoint::ZERO, view.as_deref());
                                    false
                                }
                            }
                            UIGestureRecognizerState::Ended => {
                                let view = recognizer.view();
                                let delta = recognizer.translationInView(view.as_deref());
                                state.finish_pan_uikit([delta.x as f32, delta.y as f32]);
                                false
                            }
                            UIGestureRecognizerState::Cancelled | UIGestureRecognizerState::Failed => {
                                if state.pan_active {
                                    state.cancel_pan();
                                }
                                false
                            }
                            _ => false,
                        }
                    };
                    if cancel_pan_now {
                        recognizer.setEnabled(false);
                        recognizer.setEnabled(true);
                    }
                    // The recognizer cancels its touches out of `WinitView`, so no winit event follows to
                    // run the frame that drains this pan; request it here once the borrow is released.
                    self.ivars().egui_ctx.request_repaint();
                }

                #[unsafe(method(handlePinch:))]
                fn __handle_pinch(&self, recognizer: &UIPinchGestureRecognizer) {
                    let Ok(mut state) = self.ivars().state.try_borrow_mut() else {
                        return;
                    };
                    match recognizer.state() {
                        UIGestureRecognizerState::Began => {
                            state.pinch_active = true;
                            state.needs_pointer_release = true;
                            let view = recognizer.view();
                            let loc = recognizer.locationInView(view.as_deref());
                            state.accumulate_pinch_uikit(recognizer.scale() as f32, Some([loc.x as f32, loc.y as f32]));
                            recognizer.setScale(1.0);
                        }
                        UIGestureRecognizerState::Changed => {
                            state.pinch_active = true;
                            let view = recognizer.view();
                            let loc = recognizer.locationInView(view.as_deref());
                            state.accumulate_pinch_uikit(recognizer.scale() as f32, Some([loc.x as f32, loc.y as f32]));
                            recognizer.setScale(1.0);
                        }
                        UIGestureRecognizerState::Ended => {
                            let view = recognizer.view();
                            let loc = recognizer.locationInView(view.as_deref());
                            state.finish_pinch_uikit(recognizer.scale() as f32, Some([loc.x as f32, loc.y as f32]));
                        }
                        UIGestureRecognizerState::Cancelled | UIGestureRecognizerState::Failed => {
                            state.pinch_active = false;
                        }
                        _ => {}
                    }
                    drop(state);
                    // The recognizer cancels its touches out of `WinitView`, so no winit event follows to
                    // run the frame that drains this pinch; request it here once the borrow is released.
                    self.ivars().egui_ctx.request_repaint();
                }

                #[unsafe(method(handleTwoFingerTap:))]
                fn __handle_two_finger_tap(&self, recognizer: &UITapGestureRecognizer) {
                    self.handle_multi_finger_tap(recognizer, 2, GestureHistoryAction::Undo);
                }

                #[unsafe(method(handleThreeFingerTap:))]
                fn __handle_three_finger_tap(&self, recognizer: &UITapGestureRecognizer) {
                    self.handle_multi_finger_tap(recognizer, 3, GestureHistoryAction::Redo);
                }
            }

            unsafe impl NSObjectProtocol for NocturneGestureDelegate {}

            unsafe impl UIGestureRecognizerDelegate for NocturneGestureDelegate {
                #[unsafe(method(gestureRecognizer:shouldReceiveTouch:))]
                fn __should_receive_touch(&self, gesture_recognizer: &UIGestureRecognizer, touch: &UITouch) -> bool {
                    let is_direct = touch.r#type() == UITouchType::Direct;
                    let major_radius_pts = touch.majorRadius() as f32;
                    let stylus_active = self.ivars().state.try_borrow().is_ok_and(|s| s.is_stylus_active());
                    if self.is_pinch(gesture_recognizer) {
                        should_receive_pinch_touch(is_direct, major_radius_pts, stylus_active)
                    } else {
                        let is_pan = self.is_pan(gesture_recognizer);
                        if !should_receive_gesture_touch(is_direct, major_radius_pts, stylus_active, is_pan) {
                            false
                        } else if !is_pan {
                            true
                        } else {
                            let point = touch.locationInView(gesture_recognizer.view().as_deref());
                            let zoom = self.ivars().state.try_borrow().map_or(1.0, |state| state.zoom_factor());
                            pan_accepts_origin(&self.ivars().egui_ctx, [point.x as f32, point.y as f32], zoom)
                        }
                    }
                }

                #[unsafe(method(gestureRecognizerShouldBegin:))]
                fn __gesture_recognizer_should_begin(&self, gesture_recognizer: &UIGestureRecognizer) -> bool {
                    self.should_begin(gesture_recognizer)
                }

                #[unsafe(method(gestureRecognizer:shouldRecognizeSimultaneouslyWithGestureRecognizer:))]
                fn __should_recognize_simultaneously(
                    &self,
                    gesture_recognizer: &UIGestureRecognizer,
                    other_gesture_recognizer: &UIGestureRecognizer,
                ) -> bool {
                    (self.is_pan(gesture_recognizer) && self.is_pinch(other_gesture_recognizer))
                        || (self.is_pinch(gesture_recognizer) && self.is_pan(other_gesture_recognizer))
                }
            }
        );

        impl NocturneGestureDelegate {
            pub(super) fn new(mtm: MainThreadMarker, state: SharedGestureState, egui_ctx: egui::Context) -> Retained<Self> {
                let this = Self::alloc(mtm).set_ivars(GestureDelegateIvars {
                    state,
                    egui_ctx,
                    pan_addr: Cell::new(0),
                    pinch_addr: Cell::new(0),
                    two_finger_tap_addr: Cell::new(0),
                    three_finger_tap_addr: Cell::new(0),
                });
                // SAFETY: `NSObject::init` is the designated initializer of superclass `NSObject`,
                // and `MainThreadMarker` guarantees execution on the UIKit main thread.
                unsafe { msg_send![super(this), init] }
            }

            pub(super) fn set_recognizer_addrs(&self, pan_addr: usize, pinch_addr: usize, two_finger_tap_addr: usize, three_finger_tap_addr: usize) {
                self.ivars().pan_addr.set(pan_addr);
                self.ivars().pinch_addr.set(pinch_addr);
                self.ivars().two_finger_tap_addr.set(two_finger_tap_addr);
                self.ivars().three_finger_tap_addr.set(three_finger_tap_addr);
            }

            fn handle_multi_finger_tap(&self, recognizer: &UITapGestureRecognizer, required_touches: usize, action: GestureHistoryAction) {
                if recognizer.state() != UIGestureRecognizerState::Ended {
                    return;
                }
                let queued = {
                    let Ok(mut state) = self.ivars().state.try_borrow_mut() else {
                        return;
                    };
                    let view = recognizer.view();
                    let loc = recognizer.locationInView(view.as_deref());
                    let Some([ex, ey]) = uikit_point_to_egui([loc.x as f32, loc.y as f32], state.zoom_factor()) else {
                        return;
                    };
                    let in_canvas = state.point_in_canvas(ex, ey);
                    let blocked = egui_overlay_blocks_native_gesture(&self.ivars().egui_ctx, state.canvas_overlay_blocked, Some(egui::pos2(ex, ey)));
                    if state.history_taps_enabled
                        && should_begin_native_multi_finger_tap(required_touches, in_canvas, blocked, state.is_stylus_active())
                    {
                        state.push_history_action(action);
                        true
                    } else {
                        false
                    }
                };
                if queued {
                    self.ivars().egui_ctx.request_repaint();
                }
            }

            fn should_begin(&self, gesture_recognizer: &UIGestureRecognizer) -> bool {
                let Ok(state) = self.ivars().state.try_borrow() else {
                    return false;
                };
                let view = gesture_recognizer.view();
                let zoom = state.zoom_factor();
                let touch_count = gesture_recognizer.numberOfTouches();

                if self.is_pinch(gesture_recognizer) {
                    let mut touch_arrs = Vec::with_capacity(touch_count);
                    let mut touch_pts = Vec::with_capacity(touch_count);
                    for idx in 0..touch_count {
                        let pt = gesture_recognizer.locationOfTouch_inView(idx, view.as_deref());
                        if let Some([ex, ey]) = uikit_point_to_egui([pt.x as f32, pt.y as f32], zoom) {
                            touch_arrs.push([ex, ey]);
                            touch_pts.push(egui::pos2(ex, ey));
                        }
                    }
                    if touch_pts.is_empty() {
                        let loc = gesture_recognizer.locationInView(view.as_deref());
                        if let Some([ex, ey]) = uikit_point_to_egui([loc.x as f32, loc.y as f32], zoom) {
                            touch_arrs.push([ex, ey]);
                            touch_pts.push(egui::pos2(ex, ey));
                        }
                    }
                    let blocked = egui_overlay_blocks_native_pinch(&self.ivars().egui_ctx, state.canvas_overlay_blocked, &touch_pts);
                    return should_begin_native_pinch_for_touches(touch_count, state.canvas_rect, &touch_arrs, blocked);
                }

                let loc = gesture_recognizer.locationInView(view.as_deref());
                let Some([ex, ey]) = uikit_point_to_egui([loc.x as f32, loc.y as f32], zoom) else {
                    return false;
                };
                let in_canvas = state.point_in_canvas(ex, ey);
                let block_held_body = !(self.is_pan(gesture_recognizer) && touch_count >= 2);
                let blocked = egui_overlay_blocks_native_gesture_with_held_body(
                    &self.ivars().egui_ctx,
                    state.canvas_overlay_blocked,
                    Some(egui::pos2(ex, ey)),
                    block_held_body,
                );
                if self.is_pan(gesture_recognizer) {
                    should_begin_native_pan_for_input(touch_count, state.finger_drawing, in_canvas, blocked, state.is_stylus_active())
                } else if self.is_two_finger_tap(gesture_recognizer) {
                    state.history_taps_enabled && should_begin_native_multi_finger_tap(2, in_canvas, blocked, state.is_stylus_active())
                } else if self.is_three_finger_tap(gesture_recognizer) {
                    state.history_taps_enabled && should_begin_native_multi_finger_tap(3, in_canvas, blocked, state.is_stylus_active())
                } else {
                    false
                }
            }

            fn is_pan(&self, recognizer: &UIGestureRecognizer) -> bool {
                let addr = std::ptr::from_ref(recognizer) as usize;
                addr != 0 && addr == self.ivars().pan_addr.get()
            }

            fn is_pinch(&self, recognizer: &UIGestureRecognizer) -> bool {
                let addr = std::ptr::from_ref(recognizer) as usize;
                addr != 0 && addr == self.ivars().pinch_addr.get()
            }

            fn is_two_finger_tap(&self, recognizer: &UIGestureRecognizer) -> bool {
                let addr = std::ptr::from_ref(recognizer) as usize;
                addr != 0 && addr == self.ivars().two_finger_tap_addr.get()
            }

            fn is_three_finger_tap(&self, recognizer: &UIGestureRecognizer) -> bool {
                let addr = std::ptr::from_ref(recognizer) as usize;
                addr != 0 && addr == self.ivars().three_finger_tap_addr.get()
            }
        }
    }

    use delegate_class::NocturneGestureDelegate;

    /// Owns native UIKit finger-only pan, pinch, 2-finger Undo tap, and 3-finger Redo tap
    /// gesture recognizers attached to `WinitView`.
    pub struct GestureBridge {
        pan: Retained<UIPanGestureRecognizer>,
        pinch: Retained<UIPinchGestureRecognizer>,
        two_finger_tap: Retained<UITapGestureRecognizer>,
        three_finger_tap: Retained<UITapGestureRecognizer>,
        _delegate: Retained<NocturneGestureDelegate>,
        state: SharedGestureState,
    }

    impl GestureBridge {
        /// Attaches finger-only `UIPanGestureRecognizer`, `UIPinchGestureRecognizer`, and 2-/3-finger
        /// `UITapGestureRecognizer` instances onto `view`.
        pub fn attach(view: &UIView, mtm: MainThreadMarker, egui_ctx: &egui::Context) -> Self {
            let state = Rc::new(RefCell::new(GestureBridgeState::new()));
            let delegate = NocturneGestureDelegate::new(mtm, Rc::clone(&state), egui_ctx.clone());
            let delegate_ns: &NSObject = delegate.as_ref();
            let target_obj: &AnyObject = delegate_ns.as_ref();

            let pan = {
                let alloc = mtm.alloc::<UIPanGestureRecognizer>();
                #[allow(unsafe_code)]
                // SAFETY: `target_obj` is a retained `NocturneGestureDelegate` implementing `handlePan:`
                // with signature `fn(&self, &UIPanGestureRecognizer)` on the main thread.
                unsafe {
                    UIPanGestureRecognizer::initWithTarget_action(alloc, Some(target_obj), Some(sel!(handlePan:)))
                }
            };
            let pinch = {
                let alloc = mtm.alloc::<UIPinchGestureRecognizer>();
                #[allow(unsafe_code)]
                // SAFETY: `target_obj` is a retained `NocturneGestureDelegate` implementing `handlePinch:`
                // with signature `fn(&self, &UIPinchGestureRecognizer)` on the main thread.
                unsafe {
                    UIPinchGestureRecognizer::initWithTarget_action(alloc, Some(target_obj), Some(sel!(handlePinch:)))
                }
            };
            let two_finger_tap = {
                let alloc = mtm.alloc::<UITapGestureRecognizer>();
                #[allow(unsafe_code)]
                // SAFETY: `target_obj` is a retained `NocturneGestureDelegate` implementing `handleTwoFingerTap:`
                // with signature `fn(&self, &UITapGestureRecognizer)` on the main thread.
                unsafe {
                    UITapGestureRecognizer::initWithTarget_action(alloc, Some(target_obj), Some(sel!(handleTwoFingerTap:)))
                }
            };
            let three_finger_tap = {
                let alloc = mtm.alloc::<UITapGestureRecognizer>();
                #[allow(unsafe_code)]
                // SAFETY: `target_obj` is a retained `NocturneGestureDelegate` implementing `handleThreeFingerTap:`
                // with signature `fn(&self, &UITapGestureRecognizer)` on the main thread.
                unsafe {
                    UITapGestureRecognizer::initWithTarget_action(alloc, Some(target_obj), Some(sel!(handleThreeFingerTap:)))
                }
            };

            delegate.set_recognizer_addrs(
                Retained::as_ptr(&pan) as usize,
                Retained::as_ptr(&pinch) as usize,
                Retained::as_ptr(&two_finger_tap) as usize,
                Retained::as_ptr(&three_finger_tap) as usize,
            );

            let direct_touch = NSNumber::new_isize(UITouchType::Direct.0);
            let allowed_types = NSArray::from_slice(&[&*direct_touch]);
            let delegate_proto = ProtocolObject::from_ref(&*delegate);

            pan.setAllowedTouchTypes(&allowed_types);
            pan.setDelaysTouchesBegan(false);
            pan.setCancelsTouchesInView(true);
            pan.setMinimumNumberOfTouches(1);
            pan.setMaximumNumberOfTouches(2);
            pan.setDelegate(Some(delegate_proto));

            pinch.setAllowedTouchTypes(&allowed_types);
            pinch.setDelaysTouchesBegan(false);
            pinch.setCancelsTouchesInView(true);
            pinch.setDelegate(Some(delegate_proto));

            two_finger_tap.setAllowedTouchTypes(&allowed_types);
            two_finger_tap.setDelaysTouchesBegan(false);
            two_finger_tap.setCancelsTouchesInView(true);
            two_finger_tap.setNumberOfTapsRequired(1);
            two_finger_tap.setNumberOfTouchesRequired(2);
            two_finger_tap.setDelegate(Some(delegate_proto));

            three_finger_tap.setAllowedTouchTypes(&allowed_types);
            three_finger_tap.setDelaysTouchesBegan(false);
            three_finger_tap.setCancelsTouchesInView(true);
            three_finger_tap.setNumberOfTapsRequired(1);
            three_finger_tap.setNumberOfTouchesRequired(3);
            three_finger_tap.setDelegate(Some(delegate_proto));

            // Prevent a 3-finger Redo tap from prematurely firing 2-finger Undo.
            two_finger_tap.requireGestureRecognizerToFail(&three_finger_tap);

            view.addGestureRecognizer(&pan);
            view.addGestureRecognizer(&pinch);
            view.addGestureRecognizer(&two_finger_tap);
            view.addGestureRecognizer(&three_finger_tap);

            Self { pan, pinch, two_finger_tap, three_finger_tap, _delegate: delegate, state }
        }

        /// Synchronizes `finger_drawing`, visible canvas viewport bounds, egui overlay ownership,
        /// `zoom_factor`, and active stylus state each frame.
        ///
        /// If `stylus_active` is `true` while a finger/palm pan is in flight, immediately cancels
        /// the UIKit `UIPanGestureRecognizer` and drops any unapplied pan delta so Apple Pencil
        /// strokes never drift under a resting palm.
        #[allow(clippy::too_many_arguments)]
        pub fn sync_from_app(
            &self,
            finger_drawing: bool,
            canvas_rect: Option<egui::Rect>,
            egui_using_pointer: bool,
            canvas_overlay_blocked: bool,
            zoom_factor: f32,
            stylus_active: bool,
            history_taps_enabled: bool,
            edge_history_enabled: [bool; 2],
        ) {
            let cancel_pan = if let Ok(mut state) = self.state.try_borrow_mut() {
                state.finger_drawing = finger_drawing;
                state.history_taps_enabled = history_taps_enabled;
                state.edge_history_enabled = edge_history_enabled;
                if !history_taps_enabled {
                    state.pending_history_actions.clear();
                }
                state.pending_navigation.retain(|forward| edge_history_enabled[usize::from(*forward)]);
                state.canvas_rect =
                    canvas_rect.filter(|r| r.is_finite()).map(|r| GestureRect { min_x: r.min.x, min_y: r.min.y, max_x: r.max.x, max_y: r.max.y });
                state.egui_using_pointer = egui_using_pointer;
                state.canvas_overlay_blocked = canvas_overlay_blocked;
                state.set_zoom_factor(zoom_factor);
                state.set_stylus_active(stylus_active)
            } else {
                false
            };
            // Drop `RefCell` borrow before touching UIKit recognizer state, since toggling
            // `setEnabled(false)` may synchronously fire `handlePan:` with `State::Cancelled`.
            if cancel_pan {
                self.pan.setEnabled(false);
                self.pan.setEnabled(true);
            }
            if self.two_finger_tap.isEnabled() != history_taps_enabled {
                self.two_finger_tap.setEnabled(history_taps_enabled);
            }
            if self.three_finger_tap.isEnabled() != history_taps_enabled {
                self.three_finger_tap.setEnabled(history_taps_enabled);
            }
            let min_touches = if finger_drawing { 2 } else { 1 };
            if self.pan.minimumNumberOfTouches() != min_touches {
                self.pan.setMinimumNumberOfTouches(min_touches);
            }
        }

        pub fn drain_navigation(&self) -> Vec<bool> {
            self.state.try_borrow_mut().map(|mut state| std::mem::take(&mut state.pending_navigation)).unwrap_or_default()
        }

        /// Drains any accumulated pan delta in egui logical points.
        pub fn drain_pan_delta(&self) -> Option<egui::Vec2> {
            let mut state = self.state.try_borrow_mut().ok()?;
            state.drain_pan_delta().map(|[dx, dy]| egui::vec2(dx, dy))
        }

        /// Drains any accumulated pinch zoom factor and optional focal position in egui logical points.
        pub fn drain_pinch(&self) -> Option<(f32, Option<egui::Pos2>)> {
            let mut state = self.state.try_borrow_mut().ok()?;
            state.drain_pinch().map(|(scale, focal)| (scale, focal.map(|[x, y]| egui::pos2(x, y))))
        }

        /// Drains queued native 2-finger Undo and 3-finger Redo tap actions in FIFO order.
        pub fn drain_history_actions(&self) -> Vec<GestureHistoryAction> {
            self.state.try_borrow_mut().map(|mut s| s.drain_history_actions()).unwrap_or_default()
        }

        /// Filters `raw_input.events` while native pan/pinch is active and synthesizes clean pointer release
        /// on `TouchPhase::Cancel` or suppressed pointer events without touching Apple Pencil events.
        pub fn filter_raw_input(&self, raw_input: &mut egui::RawInput, pointer_was_down: bool, active_stylus_ids: &BTreeSet<egui::TouchId>) {
            let Ok(mut state) = self.state.try_borrow_mut() else { return };
            let pure_ids = active_stylus_ids.iter().map(|id| id.0).collect();
            filter_egui_events(&mut raw_input.events, &mut state, pointer_was_down, &pure_ids);
        }

        /// Discard queued motion, history actions and contact ownership at
        /// the app boundary. Recognizer callbacks can run synchronously.
        pub(crate) fn interrupt(&self) {
            let Ok(mut state) = self.state.try_borrow_mut() else { return };
            let active = state.is_native_gesture_active();
            *state = GestureBridgeState::default();
            drop(state);
            if active {
                self.pan.setEnabled(false);
                self.pinch.setEnabled(false);
                self.pan.setEnabled(true);
                self.pinch.setEnabled(true);
            }
        }

        /// Returns `true` when either native pan or native pinch is currently active.
        pub fn is_native_gesture_active(&self) -> bool {
            self.state.try_borrow().map(|s| s.is_native_gesture_active()).unwrap_or(false)
        }
    }

    impl Drop for GestureBridge {
        fn drop(&mut self) {
            self.pan.setDelegate(None);
            self.pinch.setDelegate(None);
            self.two_finger_tap.setDelegate(None);
            self.three_finger_tap.setDelegate(None);
            #[allow(unsafe_code)]
            // SAFETY: Clearing all targets/actions (`None, None`) on live recognizers on the main thread
            // prevents UIKit from sending actions after `self._delegate` is dropped.
            unsafe {
                self.pan.removeTarget_action(None, None);
                self.pinch.removeTarget_action(None, None);
                self.two_finger_tap.removeTarget_action(None, None);
                self.three_finger_tap.removeTarget_action(None, None);
            }
            if let Some(view) = self.pan.view() {
                view.removeGestureRecognizer(&self.pan);
            }
            if let Some(view) = self.pinch.view() {
                view.removeGestureRecognizer(&self.pinch);
            }
            if let Some(view) = self.two_finger_tap.view() {
                view.removeGestureRecognizer(&self.two_finger_tap);
            }
            if let Some(view) = self.three_finger_tap.view() {
                view.removeGestureRecognizer(&self.three_finger_tap);
            }
        }
    }
}

#[cfg(target_os = "ios")]
pub use ios::GestureBridge;

#[cfg(test)]
mod tests {
    use super::*;

    fn touch_event(id: u64, phase: PureTouchPhase, pos: [f32; 2], force: Option<f32>) -> PureInputEvent {
        PureInputEvent::Touch { device_id: 0, id, phase, pos, force }
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() <= 1e-5, "expected {expected}, got {actual}");
    }

    #[test]
    fn interrupted_pencil_and_pan_rearm_without_an_idle_frame() {
        use egui::{Event, TouchPhase};
        let touch =
            |id, phase, force| Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(id), phase, pos: egui::pos2(230., 380.), force };
        let mut contacts = Contacts::default();
        let mut state = GestureBridgeState::default();
        for index in 0..256 {
            state.begin_pan();
            state.track_pan_uikit([0., -30.], true);
            let mut landing = vec![touch(1, TouchPhase::Start, Some(0.7))];
            let ids = contacts.prepare(&mut landing, false, false);
            assert!(state.set_stylus_active(!ids.is_empty()));
            filter_egui_events(&mut landing, &mut state, false, &ids.into_iter().map(|id| id.0).collect());
            assert!(state.is_stylus_active());
            assert_eq!(state.drain_pan_delta(), None);
            let interrupted = index % 3 == 2;
            let mut ending = match index % 3 {
                0 => vec![touch(1, TouchPhase::End, None)],
                1 => vec![touch(1, TouchPhase::Cancel, None)],
                _ => vec![touch(1, TouchPhase::Move, None), touch(2, TouchPhase::Start, None)],
            };
            let ids = contacts.prepare(&mut ending, interrupted, true);
            assert!(contacts.live.is_empty());
            if interrupted {
                assert_eq!(ending.iter().filter(|e| matches!(e, Event::Touch { phase: TouchPhase::Cancel, .. })).count(), 2);
                assert!(matches!(ending.last(), Some(Event::PointerGone)));
            }
            state.set_stylus_active(!ids.is_empty());
            filter_egui_events(&mut ending, &mut state, true, &ids.into_iter().map(|id| id.0).collect());
            // No intervening repaint before UIKit asks about the new finger.
            assert!(should_receive_gesture_touch(true, 12., state.is_stylus_active(), true));
            state.begin_pan();
            for y in [-12., 7., -3., 1.] {
                state.track_pan_uikit([0., y], y != 7.);
                assert_eq!(state.drain_pan_delta(), Some([0., y]));
            }
            state.finish_pan_uikit([0., 0.]);
            assert_eq!(state.drain_pan_delta(), None);
        }
    }

    #[test]
    fn ordinary_edge_pans_follow_the_finger_before_release() {
        for (start, delta, one_finger) in [(12., [2., 19.], true), (990., [15., 0.], true), (12., [3., 0.], false)] {
            let mut state =
                GestureBridgeState { edge_history_enabled: [true, true], edge_candidate: Some((start, 1000., [0., 0.])), ..Default::default() };
            state.begin_pan();
            state.track_pan_uikit([2., 0.], true);
            assert_eq!(state.drain_pan_delta(), None);
            state.track_pan_uikit(delta, one_finger);
            assert_eq!(state.drain_pan_delta(), Some([2. + delta[0], delta[1]]));
            state.track_pan_uikit([85., 0.], true);
            assert_eq!(state.drain_pan_delta(), Some([85., 0.]));
            state.finish_pan_uikit([0., 0.]);
            assert!(state.pending_navigation.is_empty());
        }
    }

    #[test]
    fn edge_swipes_navigate_once_unless_pencil_intervenes() {
        let mut state = GestureBridgeState { edge_history_enabled: [true, true], edge_candidate: Some((12., 1000., [0., 0.])), ..Default::default() };
        state.begin_pan();
        state.track_pan_uikit([60., 3.], true);
        state.finish_pan_uikit([15., 0.]);
        state.finish_pan_uikit([15., 0.]);
        assert_eq!(state.pending_navigation, vec![false]);
        assert_eq!(state.drain_pan_delta(), None);
        state.begin_pan();
        state.edge_candidate = Some((984., 1000., [0., 0.]));
        state.track_pan_uikit([-84., 0.], true);
        state.set_stylus_active(true);
        state.finish_pan_uikit([-8., 0.]);
        assert_eq!(state.pending_navigation, vec![false]);
        assert_eq!(state.drain_pan_delta(), None);
    }

    #[test]
    fn history_edge_swipe_requires_inward_horizontal_travel() {
        assert_eq!(super::edge_history_direction(20.0, 1000.0, [72.0, 20.0]), Some(false));
        assert_eq!(super::edge_history_direction(980.0, 1000.0, [-90.0, 10.0]), Some(true));
        assert_eq!(super::edge_history_direction(20.0, 1000.0, [-90.0, 0.0]), None);
        assert_eq!(super::edge_history_direction(20.0, 1000.0, [71.0, 0.0]), None);
        assert_eq!(super::edge_history_direction(20.0, 1000.0, [90.0, 45.0]), None);
        assert_eq!(super::edge_history_direction(30.0, 1000.0, [90.0, 0.0]), None);
    }

    #[test]
    fn gesture_rect_contains_checks_bounds_and_finiteness() {
        let rect = GestureRect { min_x: 10.0, min_y: 20.0, max_x: 110.0, max_y: 220.0 };
        assert!(rect.contains(10.0, 20.0));
        assert!(rect.contains(110.0, 220.0));
        assert!(rect.contains(50.0, 100.0));
        assert!(!rect.contains(9.9, 100.0));
        assert!(!rect.contains(50.0, 220.1));
        assert!(!rect.contains(f32::NAN, 100.0));
        assert!(!rect.contains(50.0, f32::INFINITY));

        let non_finite = GestureRect::from_bounds([f32::NAN, 0.0, 100.0, 100.0]);
        assert!(!non_finite.contains(50.0, 50.0));
    }

    #[test]
    fn pan_gating_respects_finger_drawing_touch_count_canvas_and_egui_pointer() {
        // Finger drawing OFF: 1-2 touches inside canvas begin when egui doesn't own pointer.
        assert!(!should_begin_native_pan(0, false, true, false));
        assert!(should_begin_native_pan(1, false, true, false));
        assert!(should_begin_native_pan(2, false, true, false));
        assert!(!should_begin_native_pan(3, false, true, false));

        // Finger drawing ON: 1-finger yields to drawing; 2-finger pan still begins.
        assert!(!should_begin_native_pan(1, true, true, false));
        assert!(should_begin_native_pan(2, true, true, false));

        // Outside canvas or egui already using pointer: never begins.
        assert!(!should_begin_native_pan(1, false, false, false));
        assert!(!should_begin_native_pan(2, true, false, false));
        assert!(!should_begin_native_pan(1, false, true, true));
        assert!(!should_begin_native_pan(2, true, true, true));
    }

    #[test]
    fn pinch_gating_requires_two_touches_in_canvas_and_idle_egui_pointer() {
        assert!(!should_begin_native_pinch(0, true, false));
        assert!(!should_begin_native_pinch(1, true, false));
        assert!(should_begin_native_pinch(2, true, false));
        assert!(!should_begin_native_pinch(2, false, false));
        assert!(!should_begin_native_pinch(2, true, true));
    }

    #[test]
    fn incremental_pan_preserves_sign_and_filters_non_finite() {
        assert_eq!(compute_incremental_pan(14.5, -32.25), [14.5, -32.25]);
        assert_eq!(compute_incremental_pan(f32::NAN, 10.0), [0.0, 0.0]);
        assert_eq!(compute_incremental_pan(10.0, f32::INFINITY), [0.0, 0.0]);
        assert_eq!(compute_incremental_pan(f32::NEG_INFINITY, f32::NAN), [0.0, 0.0]);

        let mut state = GestureBridgeState::new();
        state.accumulate_pan(5.0, -3.0);
        state.accumulate_pan(2.5, -7.0);
        state.accumulate_pan(f32::NAN, 100.0);
        assert_eq!(state.drain_pan_delta(), Some([7.5, -10.0]));
        assert_eq!(state.drain_pan_delta(), None);
    }

    #[test]
    fn incremental_pinch_validates_clamps_and_accumulates_multiplicatively() {
        assert_eq!(compute_incremental_pinch(0.0, Some([50.0, 60.0])), None);
        assert_eq!(compute_incremental_pinch(-1.5, Some([50.0, 60.0])), None);
        assert_eq!(compute_incremental_pinch(f32::NAN, Some([50.0, 60.0])), None);
        assert_eq!(compute_incremental_pinch(f32::INFINITY, Some([50.0, 60.0])), None);

        assert_eq!(compute_incremental_pinch(100.0, Some([50.0, 60.0])), Some((MAX_PINCH_STEP_SCALE, Some([50.0, 60.0]))));
        assert_eq!(compute_incremental_pinch(0.01, Some([f32::NAN, 60.0])), Some((MIN_PINCH_STEP_SCALE, None)));

        let mut state = GestureBridgeState::new();
        state.accumulate_pinch(1.2, Some([100.0, 200.0]));
        state.accumulate_pinch(1.25, Some([110.0, 210.0]));
        state.accumulate_pinch(f32::NAN, Some([999.0, 999.0]));
        let drained = state.drain_pinch();
        assert!(drained.is_some());
        if let Some((scale, focal)) = drained {
            assert_close(scale, 1.5);
            assert_eq!(focal, Some([110.0, 210.0]));
        }
        assert_eq!(state.drain_pinch(), None);
    }

    #[test]
    fn filter_passes_pencil_through_during_active_pan_while_suppressing_finger_events() {
        let mut state = GestureBridgeState { pan_active: true, ..Default::default() };
        let pencil_start = touch_event(99, PureTouchPhase::Start, [150.0, 260.0], Some(0.45));
        let pencil_move = touch_event(99, PureTouchPhase::Move, [154.0, 265.0], Some(0.50));
        let pencil_pointer = PureInputEvent::PointerMoved([154.0, 265.0]);
        let mut events = vec![
            touch_event(1, PureTouchPhase::Move, [20.0, 30.0], None),
            PureInputEvent::PointerMoved([20.0, 30.0]),
            PureInputEvent::PointerButton { pos: [20.0, 30.0], primary: true, pressed: true },
            pencil_start,
            pencil_move,
            pencil_pointer,
            PureInputEvent::Zoom(1.1),
        ];

        // Even with pan active, Pencil touches/pointer and frame zoom (pinch_active == false) pass through,
        // while finger touch and finger-emulated pointer events are suppressed.
        filter_pure_events(&mut events, &mut state, false, false);
        assert_eq!(events, vec![pencil_start, pencil_move, pencil_pointer, PureInputEvent::Zoom(1.1)]);
    }

    #[test]
    fn filter_suppresses_zoom_only_when_native_pinch_active() {
        let mut state = GestureBridgeState { pinch_active: true, ..Default::default() };
        let mut events = vec![
            PureInputEvent::Zoom(1.25),
            PureInputEvent::PointerMoved([40.0, 50.0]),
            PureInputEvent::PointerButton { pos: [40.0, 50.0], primary: false, pressed: true },
        ];
        filter_pure_events(&mut events, &mut state, false, false);
        assert_eq!(events, vec![PureInputEvent::PointerButton { pos: [40.0, 50.0], primary: false, pressed: true }]);
    }

    #[test]
    fn filter_keeps_touch_cancel_and_synthesizes_single_stuck_pointer_release() {
        let mut state = GestureBridgeState { pan_active: true, needs_pointer_release: true, ..Default::default() };
        let cancel = touch_event(7, PureTouchPhase::Cancel, [80.0, 90.0], None);
        let mut events = vec![cancel, PureInputEvent::PointerMoved([82.0, 92.0]), PureInputEvent::PointerGone];

        filter_pure_events(&mut events, &mut state, true, false);
        assert_eq!(
            events,
            vec![
                cancel,
                PureInputEvent::PointerGone,
                PureInputEvent::PointerMoved(OFFSCREEN_RELEASE_POS),
                PureInputEvent::PointerButton { pos: OFFSCREEN_RELEASE_POS, primary: true, pressed: false },
                PureInputEvent::PointerGone,
            ]
        );
        assert!(!state.needs_pointer_release);

        // Next frame after egui cleared `primary_down`: suppressed pointer move emits zero extra releases.
        let mut frame2 = vec![PureInputEvent::PointerMoved([90.0, 100.0])];
        filter_pure_events(&mut frame2, &mut state, false, false);
        assert!(frame2.is_empty());
    }

    #[test]
    fn filter_avoids_double_release_when_frame_already_contains_primary_release() {
        let mut state = GestureBridgeState { pan_active: false, needs_pointer_release: true, ..Default::default() };
        let cancel = touch_event(3, PureTouchPhase::Cancel, [60.0, 70.0], None);
        let real_release = PureInputEvent::PointerButton { pos: [60.0, 70.0], primary: true, pressed: false };
        let mut events = vec![cancel, real_release, PureInputEvent::PointerGone];

        filter_pure_events(&mut events, &mut state, true, false);
        assert_eq!(events, vec![cancel, real_release, PureInputEvent::PointerGone]);
        assert!(!state.needs_pointer_release);
    }

    #[test]
    fn filter_does_not_release_pointer_while_stylus_is_active() {
        let mut state = GestureBridgeState { pan_active: true, needs_pointer_release: true, ..Default::default() };
        let palm_cancel = touch_event(5, PureTouchPhase::Cancel, [200.0, 200.0], None);
        let pencil_move = touch_event(6, PureTouchPhase::Move, [300.0, 300.0], Some(0.6));
        let mut events = vec![palm_cancel, pencil_move, PureInputEvent::PointerMoved([300.0, 300.0])];

        filter_pure_events(&mut events, &mut state, true, true);
        assert_eq!(events, vec![palm_cancel, pencil_move, PureInputEvent::PointerMoved([300.0, 300.0])]);
    }

    #[test]
    fn filter_releases_when_needs_pointer_release_armed_even_without_events() {
        let mut state = GestureBridgeState { pan_active: true, needs_pointer_release: true, ..Default::default() };
        let mut events = Vec::new();
        filter_pure_events(&mut events, &mut state, true, false);
        assert_eq!(
            events,
            vec![
                PureInputEvent::PointerMoved(OFFSCREEN_RELEASE_POS),
                PureInputEvent::PointerButton { pos: OFFSCREEN_RELEASE_POS, primary: true, pressed: false },
                PureInputEvent::PointerGone,
            ]
        );
        assert!(!state.needs_pointer_release);

        // Calling again with empty events does not double-release spam even if pointer_was_down is still true.
        let mut frame2 = Vec::new();
        filter_pure_events(&mut frame2, &mut state, true, false);
        assert!(frame2.is_empty());
    }

    #[test]
    fn filter_preserves_touch_end_during_active_pan_for_long_press_cleanup() {
        let mut state = GestureBridgeState { pan_active: true, needs_pointer_release: false, ..Default::default() };
        let finger_end = touch_event(11, PureTouchPhase::End, [120.0, 220.0], None);
        let mut events = vec![finger_end, PureInputEvent::PointerMoved([120.0, 220.0])];
        filter_pure_events(&mut events, &mut state, false, false);
        assert_eq!(events, vec![finger_end]);
    }

    /// iPad Studio UX v2, phase 1. The window layer turns only the first contact into a pointer.
    /// A palm that lands before the pen is that contact: while the pen writes, the palm's
    /// pointer must not reach the page, native gesture or not.
    #[test]
    fn palm_pointer_is_suppressed_while_a_stylus_writes_without_a_native_gesture() {
        let press = |pos, pressed| PureInputEvent::PointerButton { pos, primary: true, pressed };
        let mut state = GestureBridgeState::default();
        let none = BTreeSet::new();
        let stylus_ids = BTreeSet::from([2]);

        // The palm lands first and becomes the pointer. Nothing is held back yet.
        let palm_start = touch_event(1, PureTouchPhase::Start, [20.0, 20.0], None);
        let mut landing = vec![palm_start, PureInputEvent::PointerMoved([20.0, 20.0]), press([20.0, 20.0], true)];
        filter_pure_events_with_stylus_ids(&mut landing, &mut state, false, &none);
        assert_eq!(landing.len(), 3);
        assert_eq!(state.pointer_touch, Some(1));

        // The pen lands and writes; the palm rolls. The palm's pointer move is dropped, both touches stay.
        let pen_start = touch_event(2, PureTouchPhase::Start, [300.0, 300.0], Some(0.5));
        let pen_move = touch_event(2, PureTouchPhase::Move, [305.0, 300.0], Some(0.5));
        let palm_move = touch_event(1, PureTouchPhase::Move, [20.0, 21.0], None);
        let mut frame = vec![pen_start, palm_move, PureInputEvent::PointerMoved([20.0, 21.0]), pen_move];
        filter_pure_events_with_stylus_ids(&mut frame, &mut state, true, &stylus_ids);
        assert_eq!(frame, vec![pen_start, palm_move, pen_move]);
        assert_eq!(state.pointer_touch, Some(1), "the pen did not take the pointer from the palm");

        // The palm lifts while the pen still writes: its release goes through, so nothing is left pressed.
        let palm_end = touch_event(1, PureTouchPhase::End, [20.0, 21.0], None);
        let mut lift = vec![palm_end, press([20.0, 21.0], false), PureInputEvent::PointerGone, pen_move];
        filter_pure_events_with_stylus_ids(&mut lift, &mut state, true, &stylus_ids);
        assert_eq!(lift, vec![palm_end, press([20.0, 21.0], false), PureInputEvent::PointerGone, pen_move]);
        assert!(!state.needs_pointer_release);
        assert_eq!(state.pointer_touch, None);
    }

    /// A pen that lands first is the pointer itself. All of its pointer events are kept, the
    /// release too when the lift is reported a little away from the last move.
    #[test]
    fn a_pen_that_owns_the_pointer_keeps_every_pointer_event_of_its_own() {
        let press = |pos, pressed| PureInputEvent::PointerButton { pos, primary: true, pressed };
        let mut state = GestureBridgeState::default();
        let stylus_ids = BTreeSet::from([7]);
        let (a, b) = ([300.0, 300.0], [300.6, 300.4]);
        let pen_start = touch_event(7, PureTouchPhase::Start, a, Some(0.4));
        let mut landing = vec![pen_start, PureInputEvent::PointerMoved(a), press(a, true)];
        filter_pure_events_with_stylus_ids(&mut landing, &mut state, false, &stylus_ids);
        assert_eq!(landing, vec![pen_start, PureInputEvent::PointerMoved(a), press(a, true)]);

        // A palm comes down afterwards: it makes no pointer, and changes nothing.
        let palm_start = touch_event(1, PureTouchPhase::Start, [20.0, 20.0], None);
        let mut palm = vec![palm_start];
        filter_pure_events_with_stylus_ids(&mut palm, &mut state, true, &stylus_ids);
        assert_eq!(state.pointer_touch, Some(7));

        // The lift is at `b`; the window layer sends the release at the last move, `a`.
        let pen_end = touch_event(7, PureTouchPhase::End, b, Some(0.0));
        let mut lift = vec![pen_end, press(a, false), PureInputEvent::PointerGone];
        filter_pure_events_with_stylus_ids(&mut lift, &mut state, true, &stylus_ids);
        assert_eq!(lift, vec![pen_end, press(a, false), PureInputEvent::PointerGone], "the pen's own release is never dropped");
        assert!(!state.needs_pointer_release);
    }

    #[test]
    fn filter_passes_known_stylus_move_and_end_with_none_force_and_suppresses_stray_pointer() {
        let mut state = GestureBridgeState { pan_active: true, needs_pointer_release: true, ..Default::default() };
        let pencil_start = touch_event(99, PureTouchPhase::Start, [300.0, 300.0], Some(0.4));
        let palm_cancel = touch_event(1, PureTouchPhase::Cancel, [20.0, 20.0], None);
        let mut frame1 = vec![palm_cancel, pencil_start, PureInputEvent::PointerMoved([300.0, 300.0])];
        let mut stylus_ids = BTreeSet::from([99]);
        filter_pure_events_with_stylus_ids(&mut frame1, &mut state, true, &stylus_ids);
        assert_eq!(frame1, vec![palm_cancel, pencil_start, PureInputEvent::PointerMoved([300.0, 300.0])]);
        // Release was skipped because stylus was active, so needs_pointer_release must remain armed!
        assert!(state.needs_pointer_release);
        assert!(state.known_stylus_ids.contains(&99));

        // Frame 2: Pencil Move arrives with force: None alongside a stray finger PointerMoved([20, 20]).
        let pencil_move_light = touch_event(99, PureTouchPhase::Move, [305.0, 310.0], None);
        let stray_pointer = PureInputEvent::PointerMoved([20.0, 20.0]);
        let pencil_pointer = PureInputEvent::PointerMoved([305.0, 310.0]);
        let mut frame2 = vec![pencil_move_light, stray_pointer, pencil_pointer];
        filter_pure_events_with_stylus_ids(&mut frame2, &mut state, true, &stylus_ids);
        assert_eq!(frame2, vec![pencil_move_light, pencil_pointer]);

        // Frame 3: Pencil End arrives with force: None; passes through and removes ID 99 from known_stylus_ids.
        let pencil_end_light = touch_event(99, PureTouchPhase::End, [310.0, 315.0], None);
        let mut frame3 = vec![pencil_end_light];
        filter_pure_events_with_stylus_ids(&mut frame3, &mut state, true, &stylus_ids);
        assert_eq!(frame3, vec![pencil_end_light]);
        assert!(!state.known_stylus_ids.contains(&99));

        // Frame 4: Stylus is now gone, palm pointer still stuck -> deferred OFFSCREEN_RELEASE_POS fires once.
        stylus_ids.clear();
        let mut frame4 = Vec::new();
        filter_pure_events_with_stylus_ids(&mut frame4, &mut state, true, &stylus_ids);
        assert_eq!(
            frame4,
            vec![
                PureInputEvent::PointerMoved(OFFSCREEN_RELEASE_POS),
                PureInputEvent::PointerButton { pos: OFFSCREEN_RELEASE_POS, primary: true, pressed: false },
                PureInputEvent::PointerGone,
            ]
        );
        assert!(!state.needs_pointer_release);
    }

    #[test]
    fn two_finger_undo_and_three_finger_redo_tap_gating_and_fifo_queue() {
        assert_eq!(resolve_multi_finger_tap_action(1), None);
        assert_eq!(resolve_multi_finger_tap_action(2), Some(GestureHistoryAction::Undo));
        assert_eq!(resolve_multi_finger_tap_action(3), Some(GestureHistoryAction::Redo));
        assert_eq!(resolve_multi_finger_tap_action(4), None);

        // Allowed only inside canvas when egui overlay and stylus are inactive.
        assert!(should_begin_native_multi_finger_tap(2, true, false, false));
        assert!(should_begin_native_multi_finger_tap(3, true, false, false));
        assert!(!should_begin_native_multi_finger_tap(1, true, false, false));
        assert!(!should_begin_native_multi_finger_tap(4, true, false, false));
        assert!(!should_begin_native_multi_finger_tap(2, false, false, false));
        assert!(!should_begin_native_multi_finger_tap(2, true, true, false));
        assert!(!should_begin_native_multi_finger_tap(2, true, false, true));
        assert!(!should_begin_native_multi_finger_tap(3, true, false, true));

        let mut state = GestureBridgeState::new();
        assert!(state.drain_history_actions().is_empty());
        assert!(!state.needs_pointer_release);

        state.push_history_action(GestureHistoryAction::Undo);
        state.push_history_action(GestureHistoryAction::Redo);
        assert!(state.needs_pointer_release, "multi-finger tap must arm pointer-release cleanup");
        assert_eq!(state.drain_history_actions(), vec![GestureHistoryAction::Undo, GestureHistoryAction::Redo]);
        assert!(state.drain_history_actions().is_empty());
    }

    #[test]
    fn resting_palm_major_radius_filters_palm_touches_while_keeping_fingers_and_simulator() {
        // Normal fingertips & thumbs (< PALM_MAJOR_RADIUS_PTS) are NOT palms.
        assert!(!is_palm_touch_radius(0.0));
        assert!(!is_palm_touch_radius(16.0));
        assert!(!is_palm_touch_radius(28.0));
        assert!(!is_palm_touch_radius(PALM_MAJOR_RADIUS_PTS - 0.1));
        // Non-finite / negative (unavailable radius) fail open for fingers.
        assert!(!is_palm_touch_radius(-5.0));
        assert!(!is_palm_touch_radius(f32::NAN));
        assert!(!is_palm_touch_radius(f32::INFINITY));

        // Resting palm at or above threshold is rejected.
        assert!(is_palm_touch_radius(PALM_MAJOR_RADIUS_PTS));
        assert!(is_palm_touch_radius(55.0));
        assert!(is_palm_touch_radius(90.0));

        // `should_receive_gesture_touch` enforces direct finger + non-palm + stylus-free pan.
        assert!(should_receive_gesture_touch(true, 18.0, false, true));
        assert!(should_receive_gesture_touch(true, 0.0, false, true));
        assert!(!should_receive_gesture_touch(false, 18.0, false, true), "non-direct (Apple Pencil) must be rejected");
        assert!(!should_receive_gesture_touch(true, 45.0, false, true), "resting palm must be rejected for pan");
        assert!(!should_receive_gesture_touch(true, 45.0, false, false), "resting palm must be rejected for pinch/tap too");
        assert!(!should_receive_gesture_touch(true, 18.0, true, true), "pan touches must be rejected while stylus is active");
        assert!(should_receive_gesture_touch(true, 18.0, true, false), "non-pan recognizers remain gated separately");
    }

    #[test]
    fn pinch_end_preserves_final_scale_without_replacing_anchor_for_no_movement() {
        let mut state = GestureBridgeState::new();
        state.set_zoom_factor(2.0);
        state.pinch_active = true;
        state.accumulate_pinch_uikit(1.2, Some([200.0, 100.0]));
        state.finish_pinch_uikit(1.0, Some([0.0, 0.0]));
        assert!(!state.pinch_active);
        assert_eq!(state.drain_pinch(), Some((1.2, Some([100.0, 50.0]))));

        state.pinch_active = true;
        state.finish_pinch_uikit(1.1, Some([400.0, 200.0]));
        assert_eq!(state.drain_pinch(), Some((1.1, Some([200.0, 100.0]))));
        assert!(!state.pinch_active);
    }

    #[test]
    fn pan_end_preserves_final_translation_and_respects_stylus_and_zoom() {
        let mut state = GestureBridgeState::new();
        state.set_zoom_factor(2.0);
        state.begin_pan();
        state.track_pan_uikit([10.0, -4.0], false);
        state.finish_pan_uikit([6.0, 8.0]);
        assert_eq!(state.drain_pan_delta(), Some([8.0, 2.0]));

        state.begin_pan();
        state.track_pan_uikit([4.0, 12.0], true);
        state.set_stylus_active(true);
        state.set_stylus_active(false);
        state.finish_pan_uikit([12.0, 4.0]);
        assert_eq!(state.drain_pan_delta(), None);
    }

    #[test]
    fn completed_native_pan_filters_buffered_finger_moves_and_preserves_the_next_tap() {
        use egui::{Event, TouchPhase, pos2};

        let touch = |id, phase, pos| Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(id), phase, pos, force: None };
        let primary = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let start = pos2(320.0, 440.0);
        let moving = pos2(322.0, 452.0);
        let tap = pos2(360.0, 460.0);
        let mut state = GestureBridgeState::new();
        state.begin_pan();
        state.track_pan_uikit([2.0, 28.0], true);
        state.finish_pan_uikit([0.0, -4.0]);
        // The shell drains the UIKit delta before filtering the same frame's egui events.
        assert_eq!(state.drain_pan_delta(), Some([2.0, 24.0]));
        let next_tap = vec![
            touch(2, TouchPhase::Start, tap),
            Event::PointerMoved(tap),
            primary(tap, true),
            touch(2, TouchPhase::End, tap),
            primary(tap, false),
            Event::PointerGone,
        ];
        let mut events = vec![
            touch(1, TouchPhase::Start, start),
            Event::PointerMoved(start),
            primary(start, true),
            touch(1, TouchPhase::Move, moving),
            Event::PointerMoved(moving),
            touch(1, TouchPhase::Cancel, moving),
            Event::PointerGone,
        ];
        events.extend(next_tap.iter().cloned());

        filter_egui_events(&mut events, &mut state, false, &BTreeSet::new());

        assert_eq!(&events[..2], &[touch(1, TouchPhase::Cancel, moving), Event::PointerGone]);
        assert_eq!(&events[2..], next_tap.as_slice());
        assert_eq!(state.drain_pan_delta(), None);
    }

    #[test]
    fn stylus_cancels_in_flight_pan_drops_pending_delta_and_blocks_new_pan_until_lift() {
        let mut state = GestureBridgeState::new();
        state.canvas_rect = Some(GestureRect::from_bounds([0.0, 0.0, 800.0, 600.0]));

        // Resting palm/finger starts panning before Pencil lands.
        state.pan_active = true;
        state.accumulate_pan_uikit(24.0, -36.0);
        assert!(state.is_native_gesture_active());
        assert!(should_begin_native_pan_for_input(1, false, true, false, false));

        // Apple Pencil lands -> immediately cancels pan and clears pending pan delta!
        assert!(state.set_stylus_active(true), "should report that an in-flight pan was cancelled");
        assert!(!state.pan_active);
        assert_eq!(state.drain_pan_delta(), None, "pending pan delta must be dropped when stylus cancels pan");
        assert!(!should_begin_native_pan_for_input(1, false, true, false, state.is_stylus_active()));

        // Stray UIKit pan deltas arriving while stylus is active are ignored.
        state.accumulate_pan_uikit(50.0, 50.0);
        assert_eq!(state.drain_pan_delta(), None);
        assert!(!state.set_stylus_active(true), "no active pan left to cancel");

        // Pencil lifts -> finger pan works again.
        assert!(!state.set_stylus_active(false));
        assert!(should_begin_native_pan_for_input(1, false, true, false, state.is_stylus_active()));
        state.accumulate_pan_uikit(10.0, -20.0);
        assert_eq!(state.drain_pan_delta(), Some([10.0, -20.0]));
    }

    #[test]
    fn zoom_factor_converts_gesture_positions_deltas_pinch_focal_and_canvas_hit_tests() {
        assert_eq!(uikit_point_to_egui([250.0, 125.0], 1.25), Some([200.0, 100.0]));
        assert_eq!(uikit_delta_to_egui([25.0, -50.0], 1.25), [20.0, -40.0]);

        // Bad zoom factors safely fall back to 1.0; non-finite coordinates fail closed.
        for bad_zoom in [0.0, -1.5, f32::NAN, f32::INFINITY] {
            assert_eq!(sanitize_zoom_factor(bad_zoom), 1.0);
            assert_eq!(uikit_point_to_egui([250.0, 125.0], bad_zoom), Some([250.0, 125.0]));
            assert_eq!(uikit_delta_to_egui([25.0, -50.0], bad_zoom), [25.0, -50.0]);
        }
        assert_eq!(uikit_point_to_egui([f32::NAN, 10.0], 1.25), None);
        assert_eq!(uikit_delta_to_egui([f32::INFINITY, 10.0], 1.25), [0.0, 0.0]);

        // End-to-end state conversion at zoom_factor = 1.25:
        // Canvas rect in egui logical points is [100..500, 100..400], which in UIKit view points
        // is [125..625, 125..500].
        let mut state = GestureBridgeState::new();
        assert_close(state.zoom_factor(), 1.0);
        state.canvas_rect = Some(GestureRect::from_bounds([100.0, 100.0, 500.0, 400.0]));
        state.set_zoom_factor(1.25);

        assert!(state.point_in_canvas_uikit(600.0, 450.0), "(600, 450) UIKit == (480, 360) egui -> inside canvas");
        assert!(!state.point_in_canvas_uikit(120.0, 450.0), "(120, 450) UIKit == (96, 360) egui -> outside left edge");

        state.accumulate_pan_uikit(25.0, -50.0);
        assert_eq!(state.drain_pan_delta(), Some([20.0, -40.0]));

        state.accumulate_pinch_uikit(1.5, Some([500.0, 375.0]));
        let drained = state.drain_pinch();
        assert!(drained.is_some());
        if let Some((scale, focal)) = drained {
            assert_close(scale, 1.5);
            assert_eq!(focal, Some([400.0, 300.0]));
        }
    }

    #[test]
    fn flat_thumb_pinch_touch_is_accepted_while_huge_palms_and_stylus_are_rejected() {
        // Flat thumb radii (40–60 pt) must be accepted for pinch when no stylus is active.
        assert!(should_receive_pinch_touch(true, 18.0, false));
        assert!(should_receive_pinch_touch(true, PALM_MAJOR_RADIUS_PTS, false));
        assert!(should_receive_pinch_touch(true, 52.0, false));
        assert!(should_receive_pinch_touch(true, PINCH_PALM_MAJOR_RADIUS_PTS - 0.1, false));
        // Simulator / unavailable / non-finite radii fail open for direct finger touches.
        assert!(should_receive_pinch_touch(true, 0.0, false));
        assert!(should_receive_pinch_touch(true, -3.0, false));
        assert!(should_receive_pinch_touch(true, f32::NAN, false));
        assert!(should_receive_pinch_touch(true, f32::INFINITY, false));

        // Huge palm contacts (>= PINCH_PALM_MAJOR_RADIUS_PTS) are rejected even without stylus.
        assert!(!should_receive_pinch_touch(true, PINCH_PALM_MAJOR_RADIUS_PTS, false));
        assert!(!should_receive_pinch_touch(true, 80.0, false));

        // Non-direct touches (Apple Pencil) are always rejected.
        assert!(!should_receive_pinch_touch(false, 12.0, false));
        assert!(!should_receive_pinch_touch(false, 12.0, true));

        // While Apple Pencil is active, resting palms use the stricter PALM_MAJOR_RADIUS_PTS cutoff.
        assert!(should_receive_pinch_touch(true, 24.0, true));
        assert!(!should_receive_pinch_touch(true, PALM_MAJOR_RADIUS_PTS, true));
        assert!(!should_receive_pinch_touch(true, 52.0, true));
    }

    #[test]
    fn latest_active_pointer_pos_ignores_lift_and_cancel_events() {
        let pill = egui::pos2(500.0, 740.0);
        let canvas = egui::pos2(300.0, 300.0);
        let touch = |id: u64, phase: egui::TouchPhase, pos: egui::Pos2| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos,
            force: None,
        };
        let btn = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };

        // Active Start / Move / pressed:true report their latest active position.
        assert_eq!(latest_active_pointer_pos_in_events(&[touch(1, egui::TouchPhase::Start, pill), btn(pill, true)]), Some(pill));
        assert_eq!(latest_active_pointer_pos_in_events(&[touch(1, egui::TouchPhase::Move, canvas)]), Some(canvas));
        assert_eq!(latest_active_pointer_pos_in_events(&[egui::Event::PointerMoved(canvas)]), Some(canvas));

        // Lift / cancel / single-frame tap releases MUST return None so foreground overlays do not latch.
        assert_eq!(latest_active_pointer_pos_in_events(&[touch(1, egui::TouchPhase::End, pill)]), None);
        assert_eq!(latest_active_pointer_pos_in_events(&[touch(1, egui::TouchPhase::Cancel, pill)]), None);
        assert_eq!(latest_active_pointer_pos_in_events(&[egui::Event::PointerMoved(pill), btn(pill, false), egui::Event::PointerGone]), None);
        assert_eq!(
            latest_active_pointer_pos_in_events(&[touch(1, egui::TouchPhase::End, pill), egui::Event::PointerMoved(pill), btn(pill, false)]),
            None
        );
        assert_eq!(latest_active_pointer_pos_in_events(&[egui::Event::PointerMoved(pill), btn(pill, true), btn(pill, false)]), None);

        // If finger 1 lifts while finger 2 stays active in the same frame, finger 2's active position wins.
        assert_eq!(
            latest_active_pointer_pos_in_events(&[touch(1, egui::TouchPhase::End, pill), touch(2, egui::TouchPhase::Move, canvas)]),
            Some(canvas)
        );
        assert_eq!(
            latest_active_pointer_pos_in_events(&[touch(2, egui::TouchPhase::Start, canvas), touch(1, egui::TouchPhase::End, pill)]),
            Some(canvas)
        );
    }

    #[test]
    fn a_fast_drag_from_a_rotation_handle_cannot_be_taken_over_by_native_pan() {
        let ctx = egui::Context::default();
        let origin = egui::pos2(296.0, 320.0);
        for _ in 0..2 {
            let raw =
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 768.0))), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::Area::new(ui.scope_id().with("rotation-handle"))
                    .movable(false)
                    .order(egui::Order::Foreground)
                    .fixed_pos(origin - egui::vec2(22.0, 22.0))
                    .show(ui.ctx(), |ui| {
                        ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::click_and_drag());
                    });
            });
            out.textures_delta.clear();
        }
        let zoom = 1.5;
        let to_uikit = |pt: egui::Pos2| [pt.x * zoom, pt.y * zoom];
        let moved = origin + egui::vec2(48.0, 8.0);
        assert!(!egui_overlay_blocks_native_gesture(&ctx, false, Some(moved)), "the later UIKit begin position is already on paper");
        assert!(!pan_accepts_origin(&ctx, to_uikit(origin), zoom), "the handle owns the initial finger");
        assert!(pan_accepts_origin(&ctx, to_uikit(moved), zoom), "a new touch on the canvas can pan immediately");
    }

    #[test]
    fn pinch_overlay_gating_allows_straddling_pill_and_handles_and_edge_placement() {
        let ctx = egui::Context::default();
        let pill_rect = egui::Rect::from_min_size(egui::pos2(420.0, 680.0), egui::vec2(180.0, 48.0));
        // Settle two frames with a Foreground floating pill over an open canvas.
        for _ in 0..2 {
            let raw =
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 768.0))), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::Area::new(ui.scope_id().with("floating-pill")).order(egui::Order::Foreground).fixed_pos(pill_rect.min).show(ui.ctx(), |ui| {
                    ui.allocate_exact_size(pill_rect.size(), egui::Sense::click());
                });
            });
            out.textures_delta.clear();
        }

        // 1. Two fingers straddling the floating pill: midpoint hits the pill, but both fingers are on canvas.
        let left_finger = egui::pos2(300.0, 704.0);
        let right_finger = egui::pos2(720.0, 704.0);
        let midpoint = egui::pos2(510.0, 704.0);
        assert!(pill_rect.contains(midpoint));
        assert!(egui_overlay_blocks_native_gesture(&ctx, false, Some(midpoint)), "midpoint lands on foreground pill");
        assert!(
            !egui_overlay_blocks_native_pinch(&ctx, false, &[left_finger, right_finger]),
            "straddling a floating pill must NOT block 2-finger pinch"
        );

        // 2. One finger on the floating pill + one finger on the open canvas -> pinch still allowed.
        assert!(!egui_overlay_blocks_native_pinch(&ctx, false, &[midpoint, left_finger]));

        // 3. BOTH fingers inside the floating pill -> pinch yields to the overlay (e.g. minimap).
        let pill_left = egui::pos2(450.0, 704.0);
        let pill_right = egui::pos2(560.0, 704.0);
        assert!(egui_overlay_blocks_native_pinch(&ctx, false, &[pill_left, pill_right]));

        // 4. Canvas-blocking overlay (e.g. source view / modal) still blocks pinch.
        assert!(egui_overlay_blocks_native_pinch(&ctx, true, &[left_finger, right_finger]));

        // 5. Held-ink handle & touch resize handle block 1-finger pan, but MUST NOT block 2-finger pinch.
        let handle_pos = egui::pos2(260.0, 260.0);
        let handle_rect = egui::Rect::from_center_size(handle_pos, egui::vec2(48.0, 48.0));
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::unique("inkpad-held-area"), handle_rect);
            d.insert_temp(egui::Id::unique("containers-touch-handles"), vec![handle_rect]);
        });
        assert!(egui_overlay_blocks_native_gesture(&ctx, false, Some(handle_pos)), "1-finger gesture yields to active handle");
        assert!(
            !egui_overlay_blocks_native_pinch(&ctx, false, &[handle_pos, egui::pos2(360.0, 320.0)]),
            "2-finger pinch over held-ink/resize handle must NOT be blocked"
        );

        // 6. `should_begin_native_pinch_for_touches` allows one finger in the margin + one on canvas.
        let canvas = Some(GestureRect::from_bounds([100.0, 100.0, 900.0, 700.0]));
        // Even when the midpoint [80, 300] falls outside the left edge, touch [110, 300] is on canvas -> allowed!
        assert!(should_begin_native_pinch_for_touches(2, canvas, &[[50.0, 300.0], [110.0, 300.0]], false));
        // Midpoint inside canvas when touches span across it -> allowed!
        assert!(should_begin_native_pinch_for_touches(2, canvas, &[[50.0, 300.0], [950.0, 300.0]], false));
        // Both touches and midpoint outside canvas -> rejected!
        assert!(!should_begin_native_pinch_for_touches(2, canvas, &[[20.0, 20.0], [60.0, 40.0]], false));
        // Blocked, single-touch, missing canvas rect, or non-finite positions -> rejected!
        assert!(!should_begin_native_pinch_for_touches(2, canvas, &[[300.0, 300.0], [400.0, 300.0]], true));
        assert!(!should_begin_native_pinch_for_touches(1, canvas, &[[300.0, 300.0]], false));
        assert!(!should_begin_native_pinch_for_touches(2, None, &[[300.0, 300.0], [400.0, 300.0]], false));
        assert!(!should_begin_native_pinch_for_touches(2, canvas, &[[f32::NAN, 300.0], [f32::INFINITY, 300.0]], false));
    }

    #[test]
    fn canvas_long_press_and_two_finger_pan_are_allowed_inside_held_ink_body_but_blocked_on_corners() {
        let ctx = egui::Context::default();
        let view = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1180.0, 820.0));
        let corner = egui::Rect::from_center_size(egui::pos2(20.0, 20.0), egui::vec2(32.0, 32.0));
        // Populate the exact `Id::new` keys written by `nocturne_ui_egui::inkpad::update_held_hit_cache`.
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::unique("inkpad-held-area"), view);
            d.insert_temp(
                egui::Id::unique("inkpad-held-handles"),
                [
                    corner,
                    egui::Rect::from_center_size(egui::pos2(1160.0, 20.0), egui::vec2(32.0, 32.0)),
                    egui::Rect::from_center_size(egui::pos2(20.0, 800.0), egui::vec2(32.0, 32.0)),
                    egui::Rect::from_center_size(egui::pos2(1160.0, 800.0), egui::vec2(32.0, 32.0)),
                ],
            );
        });
        let center = view.center();
        assert!(nocturne_ui_egui::inkpad::held_handle_at(&ctx, center));
        assert!(!nocturne_ui_egui::inkpad::held_corner_at(&ctx, center));
        assert!(nocturne_ui_egui::inkpad::held_corner_at(&ctx, corner.center()));

        // Long press at the centre of a full-view selection MUST still inject so the menu opens.
        assert!(should_inject_canvas_long_press(&ctx, Some(view), false, center));
        // Two-finger pan (`block_held_body = false`) is also unblocked over the body.
        assert!(!egui_overlay_blocks_native_gesture_with_held_body(&ctx, false, Some(center), false));
        assert!(pan_accepts_origin(&ctx, [center.x, center.y], 1.0));
        // Corner handles still block both long press and pan so resize drags stay responsive.
        assert!(!should_inject_canvas_long_press(&ctx, Some(view), false, corner.center()));
        assert!(egui_overlay_blocks_native_gesture_with_held_body(&ctx, false, Some(corner.center()), false));
        assert!(!pan_accepts_origin(&ctx, [corner.center().x, corner.center().y], 1.0));
    }
}
