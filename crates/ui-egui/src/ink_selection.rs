//! Contextual actions for Pick and Lasso. Only the ink held on the page is affected.
use crate::icons::{self, Icon};
use crate::inkpad::Pad;
use crate::ribbon::Act;
use crate::ribbon_icons::{self, Mark};
use crate::theme::{RADIUS_PILL, Tokens};
use crate::tl_id;
use egui::{Align2, Color32, Context, Id, Order, Rect, RectAlign, Response, Stroke, Ui, pos2, vec2};
use nocturne_ink::Rgb;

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
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 106.), egui::Sense::hover());
    let p = ui.painter_at(area);
    p.rect(area, 10., t.editor, (1., t.border_subtle), egui::StrokeKind::Inside);
    let scale = (area.height() - 12.) / (x1 - x0).hypot(y1 - y0).max(1.);
    let pivot = pos2((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let rotation = egui::emath::Rot2::from_angle(f32::from(degrees).to_radians());
    let transform = |d: &nocturne_ink::Dab| area.center() + rotation * ((pos2(d.x, d.y) - pivot) * scale);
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

fn rotation_menu(ui: &mut Ui, pad: &Pad, anchor: Rect, view: Rect, t: &Tokens, acts: &mut Vec<Act>) {
    let resp = button(ui, tl_id!("ui.rotate_selection"), |p, rect| turn_icon(p, rect, t.text));
    let id = resp.id.with("degrees");
    if resp.clicked() {
        ui.data_mut(|d| d.remove::<i16>(id));
    }
    selection_popup(&resp, anchor, view, t).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        crate::ribbon::mark_popup_open(ui.ctx());
        let mut degrees = ui.data(|d| d.get_temp::<i16>(id).unwrap_or_default());
        let width = (ui.ctx().content_rect().width() - 40.).clamp(150., 254.);
        ui.set_width(width);
        ui.spacing_mut().interact_size.y = TARGET;
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                let w = (width - ui.spacing().item_spacing.x * 2.) / 3.;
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
            });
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

pub(crate) fn selection_actions(ctx: &Context, selection: Rect, view: Rect, pad: &Pad, writable: bool, t: &Tokens, acts: &mut Vec<Act>) -> Rect {
    let below = selection.bottom() + 62. <= view.bottom();
    let x = selection.center().x.clamp(view.left(), view.right());
    let y = if below { selection.bottom() + 10. } else { (selection.top() - 10.).max(view.top() + 52.) };
    egui::Area::new(Id::unique("ink-selection-actions"))
        .order(Order::Foreground)
        .movable(false)
        .pivot(if below { Align2::CENTER_TOP } else { Align2::CENTER_BOTTOM })
        .fixed_pos(pos2(x, y))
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
                        let toolbar = Rect::from_min_size(ui.min_rect().min, vec2(6. * TARGET, TARGET));
                        let anchor = selection.union(toolbar.expand(4.));
                        rotation_menu(ui, pad, anchor, view, t, acts);
                        colour_menu(ui, anchor, view, t, acts);
                        if button(ui, tl_id!("ui.delete"), |p, rect| icons::paint(p, rect, Icon::RecycleBin, t.text)).clicked() {
                            acts.push(Act::InkDeleteSelection);
                        }
                    });
                });
        })
        .response
        .rect
}
