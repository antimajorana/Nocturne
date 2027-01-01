//! Shared controls for moving and folding the pencil case.
use super::*;
use crate::tablet_nibs::paint_case_nib;
use egui::Align2;

pub(super) const LAUNCHER: f32 = 64.0;
pub(super) const LAUNCHER_ID: &str = "studio-pencil-minimized";

/// Where the tool bar is pinned for an edge: the point, and which point of the bar goes there.
pub(super) fn dock_anchor(view: Rect, dock: ToolbarDock, clearance: f32) -> (Align2, Pos2) {
    let clear = clearance.max(0.0) + DOCK_MARGIN;
    match dock {
        ToolbarDock::Bottom => (Align2::CENTER_BOTTOM, pos2(view.center().x, (view.max.y - clear).max(view.min.y + 52.0))),
        ToolbarDock::Top => (Align2::CENTER_TOP, pos2(view.center().x, (view.min.y + clear).min(view.max.y - 52.0))),
        ToolbarDock::Left => (Align2::LEFT_CENTER, pos2(view.min.x + DOCK_MARGIN, view.center().y)),
        ToolbarDock::Right => (Align2::RIGHT_CENTER, pos2((view.max.x - clear).max(view.min.x + 52.0), view.center().y)),
    }
}

/// The edge of `view` nearest to `at`: where a tool bar let go there comes to rest.
#[must_use]
pub fn nearest_dock(view: Rect, at: Pos2) -> ToolbarDock {
    let distances = [
        (ToolbarDock::Bottom, view.max.y - at.y),
        (ToolbarDock::Top, at.y - view.min.y),
        (ToolbarDock::Left, at.x - view.min.x),
        (ToolbarDock::Right, view.max.x - at.x),
    ];
    distances.into_iter().min_by(|a, b| a.1.total_cmp(&b.1)).map_or(ToolbarDock::Bottom, |(dock, _)| dock)
}

/// The strip along an edge that is outlined while the tool bar is dragged towards it.
fn dock_target_rect(view: Rect, dock: ToolbarDock) -> Rect {
    let inner = view.shrink(DOCK_MARGIN);
    let (long, thick) = (0.6, 52.0);
    match dock {
        ToolbarDock::Bottom => Rect::from_center_size(pos2(inner.center().x, inner.max.y - thick / 2.0), vec2(inner.width() * long, thick)),
        ToolbarDock::Top => Rect::from_center_size(pos2(inner.center().x, inner.min.y + thick / 2.0), vec2(inner.width() * long, thick)),
        ToolbarDock::Left => Rect::from_center_size(pos2(inner.min.x + thick / 2.0, inner.center().y), vec2(thick, inner.height() * long)),
        ToolbarDock::Right => Rect::from_center_size(pos2(inner.max.x - thick / 2.0, inner.center().y), vec2(thick, inner.height() * long)),
    }
}

/// The grip the tool bar is dragged by. While it is dragged the edge it would land on is
/// outlined; let go, it asks to be moved there.
pub(super) fn dock_grip(ui: &mut Ui, view: Rect, vertical: bool, t: &Tokens) -> (Option<ToolbarDock>, bool) {
    let (rect, grip) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click_and_drag());
    let grip = grip.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text(crate::tl_id!("ui.move_tool_bar"));
    grip.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, crate::tl_id!("ui.move_tool_bar")));
    paint_studio_btn_chrome(ui, rect, &grip, grip.dragged(), true, t);
    let size = if vertical { vec2(22.0, 4.0) } else { vec2(4.0, 22.0) };
    let colour = if grip.dragged() {
        t.accent
    } else if grip.hovered() {
        t.text
    } else {
        t.muted
    };
    ui.painter().rect_filled(Rect::from_center_size(rect.center(), size), CornerRadius::same(3), colour);
    (drag_destination(&grip, view, t), grip.clicked() && !grip.drag_stopped())
}

fn drag_destination(grip: &egui::Response, view: Rect, t: &Tokens) -> Option<ToolbarDock> {
    let last_id = grip.id.with("landing");
    let ctx = &grip.ctx;
    if grip.drag_stopped() {
        let last = ctx.data_mut(|d| d.remove_temp::<Pos2>(last_id));
        return grip.interact_pointer_pos().or(last).map(|p| nearest_dock(view, p));
    }
    if grip.dragged()
        && let Some(at) = grip.interact_pointer_pos()
    {
        ctx.data_mut(|d| d.insert_temp(last_id, at));
        let painter = ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("studio-dock-target")));
        let target = dock_target_rect(view, nearest_dock(view, at));
        painter.rect_filled(target, CornerRadius::same(RADIUS_PILL), t.accent.gamma_multiply(0.10));
        painter.rect_stroke(target, CornerRadius::same(RADIUS_PILL), Stroke::new(2.0, t.accent), StrokeKind::Inside);
    }
    None
}

pub(super) fn launcher(ctx: &Context, pane: Rect, rect: Rect, dock: ToolbarDock, can_expand: bool, view: &View<'_>, t: &Tokens) -> Option<Act> {
    let mut action = None;
    floating::surface(ctx, LAUNCHER_ID, rect, 32, false, t, |ui| {
        action = launcher_control(ui, ui.id().with("open"), pane, rect, dock, can_expand, view, t);
    });
    action
}

#[allow(clippy::too_many_arguments)]
pub(super) fn launcher_control(
    ui: &mut Ui,
    id: Id,
    pane: Rect,
    rect: Rect,
    dock: ToolbarDock,
    can_expand: bool,
    view: &View<'_>,
    t: &Tokens,
) -> Option<Act> {
    let label = crate::tl_id!("ui.pencils.open");
    let response = ui.interact(rect, id, Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, can_expand, label));
    if response.hovered() || response.has_focus() || response.is_pointer_button_down_on() {
        let face = rect.shrink(1.0);
        ui.painter().rect_filled(face, 31, if response.is_pointer_button_down_on() { t.row_selected } else { t.row_hover });
        if response.has_focus() {
            ui.painter().rect_stroke(face, 31, Stroke::new(2.0, t.accent), StrokeKind::Inside);
        }
    }
    let size = if dock.is_vertical() { vec2(42.0, 15.0) } else { vec2(15.0, 42.0) };
    paint_case_nib(ui.painter(), Rect::from_center_size(rect.center(), size), dock, view.in_hand(), t);
    let action = if let Some(edge) = drag_destination(&response, pane, t) {
        Some(Act::ToolbarDock(edge))
    } else if response.long_touched() {
        Some(Act::PencilWheel)
    } else if can_expand && response.clicked() {
        Some(Act::ToggleTabletTools)
    } else {
        None
    };
    response.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text(label);
    action
}

pub(super) fn close_button(ui: &mut Ui, dock: ToolbarDock, t: &Tokens) -> bool {
    let (id, rect) = ui.allocate_space(vec2(STUDIO_TARGET, STUDIO_TARGET));
    close_at(ui, id, rect, dock, t)
}

pub(super) fn close_at(ui: &mut Ui, id: Id, rect: Rect, dock: ToolbarDock, t: &Tokens) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    let label = crate::tl_id!("ui.pencils.close");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    paint_studio_btn_chrome(ui, rect, &response, false, true, t);
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let dir = match dock {
        ToolbarDock::Top => egui::Vec2::UP,
        ToolbarDock::Right => egui::Vec2::RIGHT,
        ToolbarDock::Left => egui::Vec2::LEFT,
        ToolbarDock::Bottom => egui::Vec2::DOWN,
    };
    let tip = rect.center() + dir * 3.0;
    let base = rect.center() - dir * 2.0;
    let wing = dir.rot90() * 5.0;
    ui.painter().line_segment([base + wing, tip], Stroke::new(1.8, t.text));
    ui.painter().line_segment([tip, base - wing], Stroke::new(1.8, t.text));
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label).clicked()
}
