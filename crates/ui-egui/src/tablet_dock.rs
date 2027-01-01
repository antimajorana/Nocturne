//! The Folio pencil case and its tool options.

use crate::ribbon::{Act, Pointer, RackEdit, View};
use crate::tablet_chrome::{DOCK_MARGIN, NIB_COLOURS, STUDIO_TARGET, paint_studio_btn_chrome, shown_nib_color};
use crate::theme::{RADIUS_PILL, Tokens};
use egui::{CornerRadius, Id, Order, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use nocturne_engine::ToolbarDock;

mod edge;
mod floating;
mod floating_layout;
pub use edge::nearest_dock;
pub use floating::show_floating_pencils;
pub(crate) use floating_layout::writing_column;
use nocturne_ink::{
    Tool,
    rack::{self, Nib},
    shapes::Shape,
};

fn pen_slot_label(i: usize, nib: Nib) -> String {
    let colour = nib.colour.hex();
    let index = (i + 1).to_string();
    crate::i18n::format_message_id("ui.dock_pen_slot", &[("tool", crate::tl!(nib.tool.label())), ("colour", &colour), ("slot", &index)])
}

#[allow(clippy::too_many_arguments)]
fn draw_tool_popovers(
    ui: &mut Ui,
    view: &View<'_>,
    t: &Tokens,
    popover_size: egui::Vec2,
    palette_for: &mut Option<usize>,
    eraser_open: bool,
    shapes_open: bool,
    acts: &mut Vec<Act>,
) {
    egui::ScrollArea::vertical().id_salt("studio-dock-options").max_height(popover_size.y).show(ui, |ui| {
        ui.set_max_width(popover_size.x);
        let rgb_open_id = Id::unique("studio-rgb-picker-open");
        if let Some(nib_idx) = *palette_for
            && let Some(&nib) = view.rack.get(nib_idx)
            && view.pointer == Pointer::Draw
            && view.nib == nib_idx
        {
            crate::ribbon::mark_popup_open(ui.ctx());
            let rgb_was_open = ui.ctx().data(|d| d.get_temp::<Option<usize>>(rgb_open_id)) == Some(Some(nib_idx));
            let mut rgb_open = rgb_was_open;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for tool in Tool::ALL {
                    let chosen_tool = nib.tool == tool;
                    let tool_label = crate::tl!(tool.label());
                    let btn = ui.add(
                        egui::Button::new(RichText::new(tool_label).small().color(if chosen_tool { t.strong } else { t.text }))
                            .selected(chosen_tool)
                            .min_size(vec2(56.0, STUDIO_TARGET)),
                    );
                    if btn.clicked() && !chosen_tool {
                        let mut updated = nib;
                        updated.tool = tool;
                        if tool == Tool::Highlighter && updated.tenths < 80 {
                            updated.tenths = 140;
                        } else if tool != Tool::Highlighter && updated.tenths > 100 {
                            updated.tenths = 30;
                        }
                        acts.push(Act::InkRack(RackEdit::Set(nib_idx, updated)));
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
                for rgb in NIB_COLOURS {
                    if pen_colour_swatch(ui, rgb, nib.colour == rgb, t) {
                        acts.push(Act::InkRack(RackEdit::Set(nib_idx, Nib { colour: rgb, ..nib })));
                    }
                }
                let is_preset = NIB_COLOURS.contains(&nib.colour);
                if crate::ink_color::custom_color_button(ui, vec2(STUDIO_TARGET, STUDIO_TARGET), rgb_open, nib.colour, is_preset, t).clicked() {
                    rgb_open = !rgb_open;
                }
                ui.separator();
                for tenths in rack::THICKNESSES {
                    if crate::tablet_nibs::thickness_button(ui, tenths, nib.tenths == tenths, t) {
                        acts.push(Act::InkRack(RackEdit::Set(nib_idx, Nib { tenths, ..nib })));
                    }
                }
            });
            if rgb_open {
                ui.add_space(4.0);
                let picker = ui.scope(|ui| crate::ink_color::show_rgb_picker(ui, Id::unique("studio-nib-rgb-picker"), nib.colour, t));
                if !rgb_was_open {
                    picker.response.scroll_to_me_animation(Some(egui::Align::Min), egui::style::ScrollAnimation::none());
                }
                if let Some(rgb) = picker.inner {
                    acts.push(Act::InkRack(RackEdit::Set(nib_idx, Nib { colour: rgb, ..nib })));
                }
            }
            crate::tool_settings::nib_adjustments(ui, nib_idx, nib, acts);
            crate::tool_settings::pressure_slider(ui, nib_idx, nib, acts);
            ui.ctx().data_mut(|d| d.insert_temp(rgb_open_id, rgb_open.then_some(nib_idx)));
            ui.separator();
        } else if palette_for.is_some() {
            *palette_for = None;
            ui.ctx().data_mut(|d| d.remove::<Option<usize>>(rgb_open_id));
        }

        if eraser_open {
            crate::ribbon::mark_popup_open(ui.ctx());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for (pixel, label) in [(false, crate::tl_id!("ui.object_eraser")), (true, crate::tl_id!("ui.pixel_eraser"))] {
                    let chosen = view.eraser_pixel == pixel;
                    let button = egui::Button::new(RichText::new(label).small().color(if chosen { t.strong } else { t.text }))
                        .selected(chosen)
                        .min_size(vec2(96.0, STUDIO_TARGET));
                    if ui.add(button).clicked() && !chosen {
                        acts.push(Act::EraserPixel(pixel));
                    }
                }
                ui.separator();
                for (name, width) in nocturne_engine::ERASER_SIZES {
                    let chosen = (view.eraser_width - width).abs() < 0.05;
                    let size = name.to_ascii_uppercase();
                    let label = crate::i18n::format_message_id("ui.eraser_size_named", &[("size", &size)]);
                    let (rect, resp) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, chosen, &label));
                    paint_studio_btn_chrome(ui, rect, &resp, chosen, true, t);
                    ui.painter().circle_filled(rect.center(), (width / 4.0).clamp(1.8, 11.0), if chosen { t.accent } else { t.text });
                    if resp.clicked() {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        acts.push(Act::EraserWidthTenths((width * 10.0).round() as u16));
                    }
                }
                ui.separator();
                let auto_color = if view.eraser_auto_return { t.strong } else { t.text };
                let auto_btn = egui::Button::new(RichText::new(crate::tl_id!("ui.eraser_auto_return")).small().color(auto_color))
                    .selected(view.eraser_auto_return)
                    .min_size(vec2(140.0, STUDIO_TARGET));
                if ui.add(auto_btn).on_hover_text(crate::tl_id!("ui.eraser_auto_return_tip")).clicked() {
                    acts.push(Act::ToggleEraserAutoReturn);
                }
            });
            ui.separator();
        }

        if shapes_open && let Pointer::Shape(current_shape) = view.pointer {
            crate::ribbon::mark_popup_open(ui.ctx());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for shape in Shape::ALL {
                    let here = current_shape == shape;
                    let label = crate::tl!(shape.label());
                    let (sr, resp) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, here, label));
                    paint_studio_btn_chrome(ui, sr, &resp, here, true, t);
                    let box_ = Rect::from_center_size(sr.center(), vec2(16.0, 16.0));
                    let dabs = nocturne_ink::shapes::trace(shape, (box_.min.x, box_.min.y), (box_.max.x, box_.max.y), 1.0);
                    let pts: Vec<Pos2> = dabs.iter().map(|d| pos2(d.x, d.y)).collect();
                    if pts.len() >= 2 {
                        ui.painter().add(egui::Shape::line(pts, Stroke::new(1.5, if here { t.accent } else { t.text })));
                    }
                    if resp.on_hover_text(label).clicked() {
                        acts.push(Act::InkPointer(Pointer::Shape(shape)));
                    }
                }
            });
            ui.separator();
        }
    });
}

fn pen_colour_swatch(ui: &mut Ui, rgb: nocturne_ink::Rgb, selected: bool, t: &Tokens) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
    let label = format!("{} {}", crate::tl_id!("ui.pen_colour"), rgb.hex());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, response.enabled(), selected, &label));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    paint_studio_btn_chrome(ui, rect, &response, selected, true, t);
    ui.painter().circle_filled(rect.center(), 11.0, shown_nib_color(rgb, t.surface_elevated));
    ui.painter().circle_stroke(rect.center(), 11.0, Stroke::new(1.0, t.border));
    if selected {
        ui.painter().circle_stroke(rect.center(), 13.5, Stroke::new(2.0, t.accent));
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label).clicked()
}

/// Lays the tool bar out along its length, across the page or down it: the grip it is dragged
/// by, then its tools, then the plus for Tool settings.
#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    #[test]
    fn colour_swatches_have_distinct_names_selected_state_and_touch_targets() {
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let colours = [nocturne_ink::Rgb(0x20, 0x20, 0x20), nocturne_ink::Rgb(0xd0, 0x21, 0x21)];
        let mut h = Harness::new_ui_state(
            move |ui, selected: &mut usize| {
                ui.horizontal(|ui| {
                    for (i, colour) in colours.into_iter().enumerate() {
                        if pen_colour_swatch(ui, colour, *selected == i, &tokens) {
                            *selected = i;
                        }
                    }
                });
            },
            0_usize,
        );
        h.run();
        let first = h.get_by_label("Pen colour #202020");
        let second = h.get_by_label("Pen colour #d02121");
        assert_eq!(first.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
        assert_eq!(second.accesskit_node().toggled(), Some(egui::accesskit::Toggled::False));
        assert!(first.rect().width() >= 44.0 && first.rect().height() >= 44.0);
        assert!(second.rect().width() >= 44.0 && second.rect().height() >= 44.0);
        assert!(first.rect().max.x <= second.rect().min.x);
        second.click();
        h.run();
        assert_eq!(*h.state(), 1);
        assert_eq!(h.get_by_label("Pen colour #d02121").accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
    }
}
