//! Contextual actions for Pick and Lasso. Only the ink held on the page is affected.
use crate::icons::{self, Icon};
use crate::inkpad::Pad;
use crate::ribbon::Act;
use crate::ribbon_icons::{self, Mark};
use crate::theme::{RADIUS_PILL, Tokens};
use crate::tl_id;
use egui::{Align2, Color32, Context, Id, Order, Rect, RectAlign, Response, Stroke, Ui, pos2, vec2};
use nocturne_ink::Rgb;
mod arrangement;
pub(crate) use arrangement::arrange_label;

const TARGET: f32 = 44.;

fn button(ui: &mut Ui, label: &str, paint: impl FnOnce(&egui::Painter, Rect)) -> Response {
    let resp = ui.add_sized(vec2(TARGET, TARGET), egui::Button::new("").frame(false));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    paint(ui.painter(), Rect::from_center_size(resp.rect.center(), vec2(21., 21.)));
    resp.on_hover_text(label)
}

fn turn_icon(p: &egui::Painter, rect: Rect, color: Color32) {
    let line = Stroke::new(1.8, color);
    let center = rect.center();
    let arc = (0..=24).map(|i| center + egui::Vec2::angled((i as f32 * 12. - 38.).to_radians()) * 8.).collect::<Vec<_>>();
    p.add(egui::Shape::line(arc, line));
    let end = center + vec2(1.4, -7.9);
    p.line_segment([end + vec2(-3.5, -3.2), end], line);
    p.line_segment([end + vec2(-3.5, 3.2), end], line);
}

// Keep the scale fixed throughout the rotation. The preview is read-only and
// sampled so that turning a large selection never re-tessellates its full SVG.
fn preview(ui: &mut Ui, pad: &Pad, degrees: i16, t: &Tokens) {
    let Some([x0, y0, x1, y1]) = pad.held_bounds() else { return };
    let height = (ui.ctx().content_rect().height() - 196.).clamp(48., 106.);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    let p = ui.painter_at(area);
    p.rect(area, 10., t.editor, (1., t.border_subtle), egui::StrokeKind::Inside);
    let scale = (area.height() - 12.) / (x1 - x0).hypot(y1 - y0).max(1.);
    let pivot = pos2((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let rotation = egui::emath::Rot2::from_angle(f32::from(degrees).to_radians());
    sample_ink(&p, pad, pivot, area.center(), rotation, scale, t);
}

fn sample_ink(p: &egui::Painter, pad: &Pad, pivot: egui::Pos2, at: egui::Pos2, rotation: egui::emath::Rot2, scale: f32, t: &Tokens) {
    let transform = |d: &nocturne_ink::Dab| at + rotation * ((pos2(d.x, d.y) - pivot) * scale);
    let budget = (4096 / pad.holding().max(1)).max(2);
    for stroke in pad.held_preview() {
        let Some(last) = stroke.dabs.last() else { continue };
        let width = (stroke.width * scale).clamp(1.4, 10.);
        let Rgb(r, g, b) = crate::inkpad::shown_colour(stroke.colour, t.is_dark());
        let colour = crate::theme::readable_on(Color32::from_rgb(r, g, b), t.editor, 3., t.is_dark());
        if stroke.dabs.len() == 1 {
            p.circle_filled(transform(last), width * 0.5, colour);
        } else {
            let step = stroke.dabs.len().div_ceil(budget);
            let points = stroke.dabs.iter().take(stroke.dabs.len() - 1).step_by(step).chain([last]).map(transform).collect();
            p.add(egui::Shape::line(points, Stroke::new(width, colour)));
        }
    }
}

/// Keep the selected drawing visible when a tablet has room beside it. In
/// narrow views, let egui place the popup relative to the tapped control.
fn selection_popup(resp: &Response, anchor: Rect, view: Rect, t: &Tokens) -> egui::Popup<'static> {
    let popup = egui::Popup::menu(resp).gap(10.).frame(crate::modal::frame(t).inner_margin(10)).style(crate::theme::picker_popup_style(*t));
    // Reserve room for six swatches plus the frame, margin and gap.
    let needed = 6. * TARGET + 36.;
    if view.right() - anchor.right() >= needed {
        popup.anchor(anchor).align(RectAlign::RIGHT).align_alternatives(&[RectAlign::RIGHT_END, RectAlign::RIGHT_START])
    } else if anchor.left() - view.left() >= needed {
        popup.anchor(anchor).align(RectAlign::LEFT).align_alternatives(&[RectAlign::LEFT_END, RectAlign::LEFT_START])
    } else {
        popup
    }
}

fn strip_edge(selection: Rect, view: Rect, below: bool) -> f32 {
    if below { selection.bottom() + 10. } else { (selection.top() - 10.).max(view.top() + 52.) }
}

/// Reserve the full row including the angle button, so folding the handle
/// into the strip never pushes a button underneath another floating control.
fn strip_position(selection: Rect, view: Rect, occupied: &[Rect], writable: bool) -> (egui::Pos2, bool) {
    let count = if writable { 7. } else { 1. };
    let width = (count * TARGET + 8.).min(view.width());
    let columns = ((width - 8.) / TARGET).floor().max(1.);
    let height = (count / columns).ceil() * TARGET + 8.;
    let first_below = selection.bottom() + 10. + height <= view.bottom();
    for below in [first_below, !first_below] {
        let edge = strip_edge(selection, view, below);
        let top = if below { edge } else { edge - height };
        let alongside = occupied.iter().flat_map(|r| [r.right() + 6., r.left() - width - 6.]);
        for x in std::iter::once(selection.center().x - width * 0.5).chain(alongside) {
            let left = x.clamp(view.left(), (view.right() - width).max(view.left()));
            let target = Rect::from_min_size(pos2(left, top), vec2(width, height));
            if view.expand(0.5).contains_rect(target) && !occupied.iter().any(|r| r.expand(3.).intersects(target)) {
                return (pos2(target.center().x, edge), below);
            }
        }
    }
    // A very small viewport can leave no unobstructed row. Keep the menu
    // within the canvas even if the user has to fold a dock to make space.
    (pos2(selection.center().x.clamp(view.left(), view.right()), strip_edge(selection, view, first_below)), first_below)
}

/// Keep the control on the far side of the ink from the action strip. A
/// clipped selection has a different visible midpoint from its page pivot,
/// so in that case we keep the angle menu in the strip instead.
fn handle_position(selection: Rect, view: Rect, strip_below: bool, occupied: &[Rect]) -> Option<(egui::Pos2, egui::Pos2)> {
    if !view.shrink(1.).contains_rect(selection) || selection.width().min(selection.height()) < 6. {
        return None;
    }
    let vertical = if strip_below { (selection.center_top(), vec2(0., -42.)) } else { (selection.center_bottom(), vec2(0., 42.)) };
    // A tall selection may not leave enough space above or below the ink.
    // Try the sides next, but never let the hit target cover the action strip.
    let strip_edge = strip_edge(selection, view, strip_below);
    let candidates = [vertical, (selection.right_center(), vec2(42., 0.)), (selection.left_center(), vec2(-42., 0.))];
    candidates.into_iter().find_map(|(attachment, offset)| {
        let center = attachment + offset;
        let target = Rect::from_center_size(center, vec2(TARGET, TARGET));
        let clear = if strip_below { target.bottom() < strip_edge } else { target.top() > strip_edge };
        (clear && view.contains_rect(target) && !occupied.iter().any(|r| r.expand(3.).intersects(target))).then_some((attachment, center))
    })
}

/// Measure from the actual press, not the centre of the icon. Recalculate
/// from the original angle each frame to avoid accumulating rounding errors.
fn angle_between(from: egui::Vec2, to: egui::Vec2) -> Option<i16> {
    if !from.is_finite() || !to.is_finite() || from.length() < 1. || to.length() < 8. {
        return None;
    }
    let angle = (from.x * to.y - from.y * to.x).atan2(from.dot(to)).to_degrees();
    let snap = (angle / 15.).round() * 15.;
    #[allow(clippy::cast_possible_truncation)]
    Some(if (snap - angle).abs() <= 2. { snap } else { angle.round() } as i16)
}

/// A preview never changes the pad. Only a primary release commits a
/// command, so Escape, a second finger and interrupted touches are harmless.
fn drag_turn(resp: &Response, selection: Rect, view: Rect, pad: &Pad, t: &Tokens, acts: &mut Vec<Act>) {
    let ctx = &resp.ctx;
    let id = resp.id.with(("turn", &pad.file));
    let state = ctx.data_mut(|d| d.remove_temp::<(egui::Vec2, i16)>(id));
    let primary = egui::PointerButton::Primary;
    let releasing = resp.drag_stopped_by(primary);
    if !(resp.dragged_by(primary) || releasing)
        || ctx.input(|i| {
            !i.focused
                || i.multi_touch().is_some()
                || i.key_pressed(egui::Key::Escape)
                || i.events.iter().any(|e| matches!(e, egui::Event::Touch { phase: egui::TouchPhase::Cancel, .. }))
        })
    {
        return;
    }
    let pivot = selection.center();
    let (from, previous) = if resp.drag_started_by(primary) {
        (ctx.input(|i| i.pointer.press_origin()).unwrap_or(resp.rect.center()) - pivot, 0)
    } else if let Some(state) = state {
        state
    } else {
        return;
    };
    let at = ctx.pointer_interact_pos();
    let degrees = at.and_then(|p| angle_between(from, p - pivot)).unwrap_or(previous);
    if releasing {
        if degrees != 0 {
            acts.push(Act::InkRotateSelection(degrees));
        }
        ctx.request_repaint();
        return;
    }
    ctx.data_mut(|d| d.insert_temp(id, (from, degrees)));
    let painter = ctx.layer_painter(resp.layer_id).with_clip_rect(view);
    let rotation = egui::emath::Rot2::from_angle(f32::from(degrees).to_radians());
    let corners = [selection.left_top(), selection.right_top(), selection.right_bottom(), selection.left_bottom()];
    let outline = corners.into_iter().map(|p| pivot + rotation * (p - pivot)).collect();
    painter.add(egui::Shape::closed_line(outline, Stroke::new(1.5, t.accent)));
    if let Some([x0, y0, x1, y1]) = pad.held_bounds() {
        let center = pos2((x0 + x1) * 0.5, (y0 + y1) * 0.5);
        // The visible selection has a three-point margin on each side.
        let scale = (selection.width().max(selection.height()) - 6.) / (x1 - x0).max(y1 - y0).max(0.001);
        sample_ink(&painter, pad, center, pivot, rotation, scale, t);
    }
    painter.circle_filled(pivot, 3., t.accent);
    let badge = Rect::from_center_size(pivot - vec2(0., 22.), vec2(54., 26.));
    painter.rect(badge, 12., t.surface_elevated, (1., t.border), egui::StrokeKind::Inside);
    painter.text(badge.center(), Align2::CENTER_CENTER, format!("{degrees}°"), egui::FontId::proportional(14.), t.text);
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
}

fn flip_icon(p: &egui::Painter, rect: Rect, horizontal: bool, color: Color32) {
    let point = |x, y| rect.center() + if horizontal { vec2(x, y) } else { vec2(y, x) };
    p.line_segment([point(0., -10.), point(0., 10.)], Stroke::new(1., color));
    for side in [-1., 1.] {
        let triangle = vec![point(side * 3., -7.), point(side * 3., 7.), point(side * 10., 7.)];
        p.add(egui::Shape::closed_line(triangle, Stroke::new(1.6, color)));
    }
}

fn rotation_menu(resp: &Response, pad: &Pad, anchor: Rect, view: Rect, t: &Tokens, acts: &mut Vec<Act>) {
    let id = resp.id.with("degrees");
    if resp.clicked() {
        resp.ctx.data_mut(|d| d.remove::<i16>(id));
    }
    selection_popup(resp, anchor, view, t).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        crate::ribbon::mark_popup_open(ui.ctx());
        let mut degrees = ui.data(|d| d.get_temp::<i16>(id).unwrap_or_default());
        let screen = ui.ctx().content_rect().size();
        let width = (screen.x - 40.).clamp(150., 254.);
        ui.set_width(width);
        ui.spacing_mut().interact_size.y = TARGET;
        egui::ScrollArea::vertical().max_height((screen.y - 36.).max(TARGET)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                let w = ((width - 16.) / 5.).max(TARGET);
                let half_turn = format!("{} 180°", tl_id!("ui.rotate_apply"));
                for (n, title, label) in
                    [(-90, "−90°", tl_id!("ui.rotate_left_90")), (90, "+90°", tl_id!("ui.rotate_right_90")), (180, "180°", half_turn.as_str())]
                {
                    let r = ui.add_sized(vec2(w, TARGET), egui::Button::new(title).corner_radius(12));
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                    if r.on_hover_text(label).clicked() {
                        acts.push(Act::InkRotateSelection(n));
                        ui.close();
                    }
                }
                for (horizontal, label) in [(true, tl_id!("ui.flip_horizontal")), (false, tl_id!("ui.flip_vertical"))] {
                    let r = ui.add_sized(vec2(w, TARGET), egui::Button::new("").corner_radius(12));
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                    flip_icon(ui.painter(), r.rect, horizontal, t.text);
                    if r.on_hover_text(label).clicked() {
                        acts.push(Act::InkFlipSelection(horizontal));
                        ui.close();
                    }
                }
            });
            if !pad.selection().grouped
                && matches!(pad.holding(), 1..=6)
                && ui.add_sized(vec2(width, TARGET), egui::Button::new(tl_id!("ui.ink_fit")).corner_radius(12)).clicked()
            {
                acts.push(Act::InkFitSelection);
                ui.close();
            }
            preview(ui, pad, degrees, t);
            ui.spacing_mut().slider_width = (width - 72.).max(60.);
            let angle = ui.add(egui::Slider::new(&mut degrees, -180..=180).suffix("°").handle_shape(egui::style::HandleShape::Circle));
            angle.widget_info(|| egui::WidgetInfo::slider(true, f64::from(degrees), tl_id!("ui.rotation_angle")));
            if angle.changed() {
                ui.ctx().request_repaint();
            }
            ui.data_mut(|d| d.insert_temp(id, degrees));
            ui.horizontal(|ui| {
                let w = (width - ui.spacing().item_spacing.x) / 2.;
                if ui.add_sized(vec2(w, TARGET), egui::Button::new(tl_id!("ui.cancel")).corner_radius(12)).clicked() {
                    ui.close();
                }
                ui.add_enabled_ui(degrees != 0, |ui| {
                    if ui
                        .add_sized(
                            vec2(w, TARGET),
                            egui::Button::new(egui::RichText::new(tl_id!("ui.rotate_apply")).color(t.btn_primary_text))
                                .fill(t.btn_primary_bg)
                                .corner_radius(12),
                        )
                        .clicked()
                    {
                        acts.push(Act::InkRotateSelection(degrees));
                        ui.close();
                    }
                });
            });
        });
    });
}

fn colour_menu(ui: &mut Ui, anchor: Rect, view: Rect, t: &Tokens, acts: &mut Vec<Act>) {
    let resp = button(ui, tl_id!("ui.colour"), |p, rect| {
        p.circle_stroke(rect.center(), 8.5, (1.7, t.text));
        p.circle_filled(rect.center(), 5.5, t.accent);
    });
    selection_popup(&resp, anchor, view, t).show(|ui| {
        crate::ribbon::mark_popup_open(ui.ctx());
        let target = ((ui.ctx().content_rect().width() - 36.) / 6.).clamp(28., TARGET);
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        for row in nocturne_ink::rack::PALETTE {
            ui.horizontal(|ui| {
                for colour in row {
                    let Rgb(r, g, b) = colour;
                    let response = ui.add_sized(vec2(target, target), egui::Button::new("").frame(false));
                    ui.painter().circle_filled(response.rect.center(), target * 0.34, Color32::from_rgb(r, g, b));
                    ui.painter().circle_stroke(response.rect.center(), target * 0.34, (1., t.border));
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, colour.hex()));
                    if response.on_hover_text(colour.hex()).clicked() {
                        acts.push(Act::InkColourSelection(colour));
                        ui.close();
                    }
                }
            });
        }
    });
}

pub(crate) fn selection_actions(
    ctx: &Context,
    selection: Rect,
    view: Rect,
    occupied: &[Rect],
    pad: &Pad,
    writable: bool,
    t: &Tokens,
    acts: &mut Vec<Act>,
) -> Rect {
    let locked = pad.locked();
    let (position, below) = strip_position(selection, view, occupied, writable);
    let handle = if writable && !locked { handle_position(selection, view, below, occupied) } else { None };
    let strip = egui::Area::new(Id::unique("ink-selection-actions"))
        .order(Order::Foreground)
        .movable(false)
        .pivot(if below { Align2::CENTER_TOP } else { Align2::CENTER_BOTTOM })
        .fixed_pos(position)
        .constrain_to(view)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(t.surface_elevated)
                .shadow(t.shadow_popup())
                .stroke(Stroke::new(1., t.border))
                .corner_radius(RADIUS_PILL)
                .inner_margin(egui::Margin::same(3))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    ui.set_max_width((view.width() - 8.).max(TARGET));
                    ui.horizontal_wrapped(|ui| {
                        if button(ui, tl_id!("ui.copy"), |p, rect| ribbon_icons::paint(p, rect, Mark::Copy, t.text)).clicked() {
                            acts.push(Act::InkCopySelection);
                        }
                        if !writable {
                            return;
                        }
                        if locked {
                            if ui.add_sized(vec2(118., TARGET), egui::Button::new(tl_id!("ui.ink_unlock")).frame(false)).clicked() {
                                acts.push(Act::InkArrangeSelection(nocturne_ink::arrange::Arrange::Unlock));
                            }
                            return;
                        }
                        if button(ui, tl_id!("ui.cut"), |p, rect| ribbon_icons::paint(p, rect, Mark::Cut, t.text)).clicked() {
                            acts.push(Act::InkCutSelection);
                        }
                        if button(ui, tl_id!("ui.duplicate"), |p, rect| {
                            let a = rect.shrink(4.);
                            let line = Stroke::new(1.6, t.text);
                            p.rect_stroke(a.translate(vec2(-3., -3.)), 2., line, egui::StrokeKind::Middle);
                            let b = a.translate(vec2(3., 3.));
                            p.rect(b, 2., t.surface_elevated, line, egui::StrokeKind::Middle);
                            p.line_segment([b.center() - vec2(3., 0.), b.center() + vec2(3., 0.)], line);
                            p.line_segment([b.center() - vec2(0., 3.), b.center() + vec2(0., 3.)], line);
                        })
                        .clicked()
                        {
                            acts.push(Act::InkDuplicateSelection);
                        }
                        let slots = if handle.is_some() { 6. } else { 7. };
                        let toolbar = Rect::from_min_size(ui.min_rect().min, vec2(slots * TARGET, TARGET));
                        let anchor = selection.union(toolbar.expand(4.));
                        if handle.is_none() {
                            let resp = button(ui, tl_id!("ui.rotate_selection"), |p, rect| turn_icon(p, rect, t.text));
                            rotation_menu(&resp, pad, anchor, view, t, acts);
                        }
                        arrangement::menu(ui, pad, anchor, view, t, acts);
                        colour_menu(ui, anchor, view, t, acts);
                        if button(ui, tl_id!("ui.delete"), |p, rect| icons::paint(p, rect, Icon::RecycleBin, t.text)).clicked() {
                            acts.push(Act::InkDeleteSelection);
                        }
                    });
                });
        })
        .response
        .rect;
    let Some((attachment, center)) = handle else { return strip };
    let response = egui::Area::new(Id::unique("ink-rotation-handle"))
        .order(Order::Foreground)
        .movable(false)
        .pivot(Align2::CENTER_CENTER)
        .fixed_pos(center)
        .default_size(vec2(TARGET, TARGET))
        .constrain_to(view)
        .show(ctx, |ui| {
            let resp = ui.add_sized(vec2(TARGET, TARGET), egui::Button::new("").frame(false).corner_radius(22).sense(egui::Sense::click_and_drag()));
            let label = tl_id!("ui.rotate_selection");
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
            let p = ctx.layer_painter(resp.layer_id).with_clip_rect(view);
            let center = resp.rect.center();
            p.line_segment([attachment, center], Stroke::new(1.5, t.accent));
            p.circle(center, 16., t.surface_elevated, Stroke::new(1.5, t.accent));
            turn_icon(&p, Rect::from_center_size(center, vec2(21., 21.)), t.accent);
            let resp = resp.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text(label);
            drag_turn(&resp, selection, view, pad, t, acts);
            rotation_menu(&resp, pad, selection.union(strip).union(resp.rect), view, t, acts);
        })
        .response;
    strip.union(response.rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_turn_snaps_in_both_directions_and_ignores_the_pivot() {
        let from = vec2(0., -100.);
        assert_eq!(angle_between(from, vec2(100., -2.)), Some(90));
        assert_eq!(angle_between(from, vec2(-100., 2.)), Some(-90));
        assert_eq!(angle_between(from, vec2(75., -100.)), Some(37));
        assert_eq!(angle_between(from, vec2(1., -1.)), None);
        assert_eq!(angle_between(from, vec2(f32::NAN, 1.)), None);
    }

    #[test]
    fn drag_turn_avoids_the_map_side_case_and_bottom_tray() {
        let view = Rect::from_min_size(egui::Pos2::ZERO, vec2(640., 420.));
        let ink = Rect::from_center_size(pos2(500., 200.), vec2(72., 108.));
        let map = Rect::from_min_max(pos2(450., 0.), pos2(640., 132.));
        let case = Rect::from_min_max(pos2(560., 140.), pos2(640., 380.));
        let occupied = [map, case];
        let (position, below) = strip_position(ink, view, &occupied, true);
        assert!(below && position.x + 136. < case.left());
        let (_, handle) = handle_position(ink, view, below, &occupied).expect("free space on the left");
        assert!(handle.x < ink.left());
        let tray = Rect::from_min_max(pos2(0., 260.), view.max);
        let (position, below) = strip_position(ink, view, &[tray], true);
        assert!(!below && position.y < ink.top());
        assert!(handle_position(ink, view, below, &[tray]).is_some_and(|(_, p)| p.y + TARGET / 2. < tray.top()));
    }

    #[test]
    fn drag_turn_uses_the_side_opposite_the_toolbar_and_falls_back_when_clipped() {
        let view = Rect::from_min_size(egui::Pos2::ZERO, vec2(320., 460.));
        let ink = Rect::from_center_size(view.center(), vec2(180., 96.));
        assert!(handle_position(ink, view, true, &[]).is_some_and(|(_, p)| p.y + TARGET / 2. < ink.top()));
        assert!(handle_position(ink, view, false, &[]).is_some_and(|(_, p)| p.y - TARGET / 2. > ink.bottom()));
        let near_top = ink.translate(vec2(0., -140.));
        assert!(handle_position(near_top, view, true, &[]).is_some_and(|(_, p)| p.x - TARGET / 2. > near_top.right()));
        let near_bottom = ink.translate(vec2(48., 140.));
        assert!(handle_position(near_bottom, view, false, &[]).is_some_and(|(_, p)| p.x + TARGET / 2. < near_bottom.left()));
        assert!(handle_position(near_top.expand2(vec2(30., 0.)), view, true, &[]).is_none());
        assert!(handle_position(ink.translate(vec2(-200., 0.)), view, false, &[]).is_none());
    }
}
