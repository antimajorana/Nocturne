//! The Folio pencil case and its tool options.

use crate::icons::Icon;
use crate::ribbon::{Act, Pointer, RackEdit, View};
use crate::tablet_chrome::{DOCK_MARGIN, NIB_COLOURS, STUDIO_TARGET, paint_studio_btn_chrome, shown_nib_color, studio_icon_btn};
use crate::tablet_nibs::{nib_colors_for_theme, nib_slot_size, nib_visual_rect, paint_nib_state, paint_upright_nib};
use crate::theme::{RADIUS_PILL, RADIUS_POPUP, Tokens};
use egui::{Align2, Context, CornerRadius, Id, Order, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use nocturne_engine::{DockTool, ToolbarDock};

mod folio;
use folio::Slot;
use nocturne_ink::{
    Tool,
    rack::{self, Nib},
    shapes::Shape,
};

/// Renders the case with its own drawing history controls.
pub fn show_pencil_pill(
    ctx: &Context,
    view_rect: Rect,
    edge_clearance: f32,
    studio: nocturne_engine::StudioOptions,
    settings_open: bool,
    view: &View<'_>,
    t: &Tokens,
) -> (Vec<Act>, Option<Rect>) {
    show_pencil_pill_with_history(ctx, view_rect, edge_clearance, studio, settings_open, view, t, false)
}

/// Renders the case along the configured edge. Wide layouts can provide Undo and Redo in their header.
#[allow(clippy::too_many_arguments)]
pub fn show_pencil_pill_with_history(
    ctx: &Context,
    view_rect: Rect,
    edge_clearance: f32,
    studio: nocturne_engine::StudioOptions,
    settings_open: bool,
    view: &View<'_>,
    t: &Tokens,
    history_in_header: bool,
) -> (Vec<Act>, Option<Rect>) {
    let mut acts = Vec::new();
    if view_rect.width() < 160.0 || view_rect.height() < 112.0 {
        return (acts, None);
    }
    let palette_id = Id::unique("studio-nib-palette-open");
    let shapes_open_id = Id::unique("studio-shapes-palette-open");
    let mut palette_for = ctx.data(|d| d.get_temp::<Option<usize>>(palette_id)).flatten();
    let mut shapes_open = ctx.data(|d| d.get_temp::<bool>(shapes_open_id)).unwrap_or(false);
    let eraser_open_id = Id::unique("studio-eraser-options-open");
    let mut eraser_open = ctx.data(|d| d.get_temp::<bool>(eraser_open_id)).unwrap_or(false) && view.pointer == Pointer::Erase;
    if !matches!(view.pointer, Pointer::Shape(_)) {
        shapes_open = false;
    }
    if let Some(nib_idx) = palette_for
        && !(view.rack.get(nib_idx).is_some() && view.pointer == Pointer::Draw && view.nib == nib_idx)
    {
        palette_for = None;
    }

    let dock = studio.toolbar_dock;
    let vertical = dock.is_vertical();
    let mut dock_view = view_rect;
    if dock == ToolbarDock::Left {
        dock_view.min.y += edge_clearance.min((view_rect.height() - 150.0).max(0.0));
    } else if dock == ToolbarDock::Right {
        let dock_x = view_rect.max.x - edge_clearance - DOCK_MARGIN;
        let header_id = Id::unique("studio-header-pill");
        if let Some(header) = ctx.memory(|m| m.area_rect(header_id)).filter(|h| h.max.x > dock_x - 64.0) {
            dock_view.min.y = (header.max.y + 4.0).clamp(view_rect.min.y, (view_rect.max.y - 150.0).max(view_rect.min.y));
        }
    }
    let (pivot, anchor) = dock_anchor(dock_view, dock, edge_clearance);
    if view.tablet_tools_minimized {
        return crate::tablet_chrome::show_minimized_tools(ctx, view_rect, pivot, anchor, t);
    }
    let extent = if vertical { (dock_view.height() - 2.0 * DOCK_MARGIN - 14.0).min(380.0) } else { dock_view.width() - 2.0 * DOCK_MARGIN - 22.0 };
    let slots = folio::slots(studio.roster, view.rack, history_in_header);
    let natural_tools = slots
        .iter()
        .map(|slot| match slot {
            Slot::Tool(DockTool::History) => 2.0 * (STUDIO_TARGET + 4.0) + 10.0,
            _ => STUDIO_TARGET + 4.0,
        })
        .sum::<f32>()
        - 4.0;
    let popover_open = palette_for.is_some() || eraser_open || (shapes_open && matches!(view.pointer, Pointer::Shape(_)));
    let popover_w = if vertical { (view_rect.width() - 112.0).clamp(72.0, 340.0) } else { (view_rect.width() - 52.0).clamp(72.0, 560.0) };
    let popover_h = (dock_view.height() - if vertical { 40.0 } else { 132.0 + edge_clearance }).max(72.0);
    let default_area_w = if vertical { 66.0 } else { (natural_tools + 118.0).min(view_rect.width() - 2.0 * DOCK_MARGIN) };

    let last_dock_id = Id::unique("studio-pencil-last-dock");
    let dock_changed = ctx.data_mut(|d| {
        let prev = d.get_temp::<ToolbarDock>(last_dock_id);
        d.insert_temp(last_dock_id, dock);
        prev.is_some_and(|p| p != dock)
    });

    let area_resp = egui::Area::new(Id::unique("studio-apple-pencil-pill"))
        .order(Order::Foreground)
        .pivot(pivot)
        .fixed_pos(anchor)
        .default_width(default_area_w)
        .constrain_to(dock_view)
        .movable(false)
        .sizing_pass(dock_changed)
        .show(ctx, |ui| {
            let frame = egui::Frame::NONE
                .fill(t.surface_elevated)
                .stroke(Stroke::new(1.0, t.border))
                .corner_radius(CornerRadius::same(if popover_open { RADIUS_POPUP } else { RADIUS_PILL }))
                .shadow(if popover_open { t.shadow_popup() } else { t.shadow_floating() })
                .inner_margin(egui::Margin { left: if vertical { 8 } else { 10 }, right: if vertical { 8 } else { 10 }, top: 6, bottom: 6 });
            frame.show(ui, |ui| {
                let mut draw = |ui: &mut Ui, options: bool| {
                    if options {
                        draw_tool_popovers(ui, view, t, vec2(popover_w, popover_h), &mut palette_for, eraser_open, shapes_open, &mut acts);
                    } else {
                        let (moved_to, settings_tapped) = dock_row(ui, vertical, extent, natural_tools, view_rect, settings_open, t, |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for slot in &slots {
                                match *slot {
                                    Slot::Tool(DockTool::Write) => {
                                        if folio::type_button(
                                            ui,
                                            view.pointer == Pointer::Write,
                                            crate::tl_id!("ui.put_the_pointer_back_to_the_words_and_the_caret"),
                                            t,
                                        ) {
                                            palette_for = None;
                                            shapes_open = false;
                                            acts.push(Act::InkPointer(Pointer::Write));
                                        }
                                    }
                                    Slot::Nib(i) => {
                                        let nib = view.rack[i];
                                        let active = view.pointer == Pointer::Draw && view.nib == i;
                                        let tool_label = crate::tl!(nib.tool.label());
                                        let (slot_rect, slot) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
                                        let visual = Rect::from_center_size(slot_rect.center(), nib_slot_size(dock));
                                        let visual_rect = nib_visual_rect(visual, dock, active);
                                        let colour = format!("#{:02X}{:02X}{:02X}", nib.colour.0, nib.colour.1, nib.colour.2);
                                        let label = crate::i18n::format_message_id(
                                            "ui.dock_pen_slot",
                                            &[("tool", tool_label), ("colour", &colour), ("slot", &(i + 1).to_string())],
                                        );
                                        slot.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, tool_label));
                                        if slot.gained_focus() {
                                            slot.scroll_to_me(None);
                                        }
                                        paint_nib_state(
                                            ui.painter(),
                                            slot_rect,
                                            visual_rect,
                                            active,
                                            slot.hovered(),
                                            slot.is_pointer_button_down_on(),
                                            slot.has_focus(),
                                            t,
                                        );
                                        if vertical {
                                            folio::paint_pencil(ui.painter(), slot_rect, dock, nib, active, slot.hovered(), t);
                                        } else {
                                            let colors = nib_colors_for_theme(t, nib.colour, active);
                                            paint_upright_nib(ui.painter(), visual_rect, dock, nib, active, colors);
                                        }
                                        if slot.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label).clicked() {
                                            shapes_open = false;
                                            if active {
                                                palette_for = if palette_for == Some(i) { None } else { Some(i) };
                                            } else {
                                                palette_for = None;
                                                acts.push(Act::InkPen(i));
                                            }
                                        }
                                    }
                                    Slot::Tool(DockTool::Pens) => {}
                                    Slot::Tool(DockTool::Eraser) => {
                                        if studio_icon_btn(
                                            ui,
                                            Icon::Eraser,
                                            view.pointer == Pointer::Erase,
                                            true,
                                            crate::tl_id!("ui.toggle_eraser_tip"),
                                            t,
                                        )
                                        .clicked()
                                        {
                                            palette_for = None;
                                            shapes_open = false;
                                            if view.pointer == Pointer::Erase {
                                                eraser_open = !eraser_open;
                                            } else {
                                                eraser_open = false;
                                                acts.push(Act::InkPointer(Pointer::Erase));
                                            }
                                        }
                                    }
                                    Slot::Tool(DockTool::Lasso) => {
                                        if studio_icon_btn(ui, Icon::Lasso, view.pointer == Pointer::Lasso, true, crate::tl_id!("ui.lasso_select"), t)
                                            .clicked()
                                        {
                                            palette_for = None;
                                            shapes_open = false;
                                            acts.push(Act::InkPointer(Pointer::Lasso));
                                        }
                                    }
                                    Slot::Tool(DockTool::Select) => {
                                        if studio_icon_btn(ui, Icon::Pointer, view.pointer == Pointer::Pick, true, crate::tl_id!("ui.select"), t)
                                            .clicked()
                                        {
                                            palette_for = None;
                                            shapes_open = false;
                                            acts.push(Act::InkPointer(Pointer::Pick));
                                        }
                                    }
                                    Slot::Tool(DockTool::Shapes) => {
                                        let shape_active = matches!(view.pointer, Pointer::Shape(_));
                                        if studio_icon_btn(ui, Icon::Shapes, shape_active, true, crate::tl_id!("ui.shapes"), t).clicked() {
                                            palette_for = None;
                                            if shape_active {
                                                shapes_open = !shapes_open;
                                            } else {
                                                shapes_open = true;
                                                acts.push(Act::InkPointer(Pointer::Shape(Shape::Rectangle)));
                                            }
                                        }
                                    }
                                    Slot::Tool(DockTool::Picture) => {
                                        if studio_icon_btn(ui, Icon::Picture, false, true, crate::tl_id!("ui.dock_insert_picture"), t).clicked() {
                                            palette_for = None;
                                            shapes_open = false;
                                            acts.push(Act::AddPicture);
                                        }
                                    }
                                    Slot::Tool(DockTool::MathOcr) => {
                                        let ocr_ready = view.math_ocr_enabled && view.holding_ink;
                                        if studio_icon_btn(ui, Icon::Equation, ocr_ready, true, crate::tl_id!("ui.dock_math_ocr"), t).clicked() {
                                            palette_for = None;
                                            shapes_open = false;
                                            acts.push(Act::DockMathOcr);
                                        }
                                    }
                                    Slot::Tool(DockTool::History) => {
                                        if studio_icon_btn(ui, Icon::Undo, false, view.can_undo, crate::tl_id!("ui.undo"), t).clicked() {
                                            acts.push(Act::Undo);
                                        }
                                        if studio_icon_btn(ui, Icon::Redo, false, view.can_redo || view.can_ink_redo, crate::tl_id!("ui.redo"), t)
                                            .clicked()
                                        {
                                            acts.push(Act::Redo);
                                        }
                                        if vertical || view_rect.width() > 480.0 {
                                            ui.separator();
                                        }
                                    }
                                }
                            }
                        });
                        if let Some(edge) = moved_to {
                            acts.push(Act::ToolbarDock(edge));
                        }
                        if settings_tapped {
                            acts.push(Act::ToggleToolSettings);
                        }
                    }
                };
                // Open popovers sit on the canvas-facing side; unopened popovers add no layout width.
                if !popover_open {
                    draw(ui, false);
                } else {
                    match dock {
                        ToolbarDock::Bottom => {
                            draw(ui, true);
                            draw(ui, false);
                        }
                        ToolbarDock::Top => {
                            draw(ui, false);
                            draw(ui, true);
                        }
                        ToolbarDock::Left => {
                            ui.horizontal_top(|ui| {
                                draw(ui, false);
                                ui.vertical(|ui| draw(ui, true));
                            });
                        }
                        ToolbarDock::Right => {
                            ui.horizontal_top(|ui| {
                                ui.vertical(|ui| draw(ui, true));
                                draw(ui, false);
                            });
                        }
                    }
                }
            });
        });

    let dismiss_popover = popover_open
        && (ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            || ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area_resp.response.rect.contains(p))));
    if dismiss_popover {
        (palette_for, eraser_open, shapes_open) = (None, false, false);
    }
    ctx.data_mut(|d| {
        d.insert_temp(palette_id, palette_for);
        d.insert_temp(shapes_open_id, shapes_open);
        d.insert_temp(eraser_open_id, eraser_open);
        if palette_for.is_none() {
            d.remove::<Option<usize>>(Id::unique("studio-rgb-picker-open"));
        }
    });
    (acts, Some(area_resp.response.rect))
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
            let mut rgb_open = ui.ctx().data(|d| d.get_temp::<Option<usize>>(rgb_open_id)) == Some(Some(nib_idx));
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
                    let c = shown_nib_color(rgb, t.surface_elevated);
                    let (sw, sr) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
                    sr.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, crate::tl_id!("ui.pen_colour")));
                    paint_studio_btn_chrome(ui, sw, &sr, nib.colour == rgb, true, t);
                    ui.painter().circle_filled(sw.center(), 11.0, c);
                    ui.painter().circle_stroke(sw.center(), 11.0, Stroke::new(1.0, t.border));
                    if nib.colour == rgb {
                        ui.painter().circle_stroke(sw.center(), 13.5, Stroke::new(2.0, t.accent));
                    }
                    if sr.clicked() {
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
                if let Some(rgb) = crate::ink_color::show_rgb_picker(ui, Id::unique("studio-nib-rgb-picker"), nib.colour, t) {
                    acts.push(Act::InkRack(RackEdit::Set(nib_idx, Nib { colour: rgb, ..nib })));
                }
            }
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

/// Where the tool bar is pinned for an edge: the point, and which point of the bar goes there.
fn dock_anchor(view: Rect, dock: ToolbarDock, clearance: f32) -> (Align2, Pos2) {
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

/// Lays the tool bar out along its length, across the page or down it: the grip it is dragged
/// by, then its tools, then the plus for Tool settings.
#[allow(clippy::too_many_arguments)]
fn dock_row(
    ui: &mut Ui,
    vertical: bool,
    room: f32,
    natural_tools: f32,
    view: Rect,
    settings_open: bool,
    t: &Tokens,
    add: impl FnOnce(&mut Ui),
) -> (Option<ToolbarDock>, bool) {
    let room = (room - 2.0 * STUDIO_TARGET - 8.0).max(STUDIO_TARGET);
    let content_extent = natural_tools.min(room);
    let mut ends = (None, false);
    let row = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        let (dock, grip_clicked) = dock_grip(ui, view, vertical, t);
        ends.0 = dock;
        ui.spacing_mut().scroll = egui::style::ScrollStyle {
            bar_width: 6.0,
            floating_allocated_width: 5.0,
            dormant_handle_opacity: 0.22,
            ..egui::style::ScrollStyle::floating()
        };
        if vertical {
            egui::ScrollArea::vertical()
                .id_salt("studio-dock-scroll-down")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .max_height(room)
                .min_scrolled_height(content_extent)
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_max_width(STUDIO_TARGET);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        add(ui);
                    });
                });
        } else {
            egui::ScrollArea::horizontal()
                .id_salt("studio-dock-scroll")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .max_width(room)
                .max_height(STUDIO_TARGET + ui.spacing().scroll.allocated_width())
                .min_scrolled_width(content_extent)
                .show(ui, |ui| {
                    // Give the tool lane its own top-aligned row rather than centering a nested row.
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), add);
                });
        }
        ends.1 = studio_icon_btn(ui, Icon::Plus, settings_open, true, crate::tl_id!("ui.tool_settings"), t).clicked() || grip_clicked;
    };
    if vertical {
        ui.vertical(|ui| {
            ui.set_max_width(STUDIO_TARGET);
            row(ui);
        });
    } else {
        ui.horizontal_top(row);
    }
    ends
}

/// The grip the tool bar is dragged by. While it is dragged the edge it would land on is
/// outlined; let go, it asks to be moved there.
fn dock_grip(ui: &mut Ui, view: Rect, vertical: bool, t: &Tokens) -> (Option<ToolbarDock>, bool) {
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
    let last_id = Id::unique("studio-dock-grip-at");
    let at = ui.ctx().pointer_interact_pos().or_else(|| ui.data(|d| d.get_temp::<Pos2>(last_id)));
    let Some(at) = at else { return (None, grip.clicked()) };
    if grip.dragged() {
        ui.data_mut(|d| d.insert_temp(last_id, at));
        let painter = ui.ctx().layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("studio-dock-target")));
        let target = dock_target_rect(view, nearest_dock(view, at));
        painter.rect_filled(target, CornerRadius::same(RADIUS_PILL), t.accent.gamma_multiply(0.10));
        painter.rect_stroke(target, CornerRadius::same(RADIUS_PILL), Stroke::new(2.0, t.accent), StrokeKind::Inside);
    }
    if grip.drag_stopped() {
        ui.data_mut(|d| d.remove::<Pos2>(last_id));
        return (Some(nearest_dock(view, at)), false);
    }
    (None, grip.clicked())
}
