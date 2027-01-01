//! Drawing preferences, and the settings for individual drawing tools.

use crate::icons::{self, Icon};
use crate::modal::{self, Modal};
use crate::ribbon::{Act, RackEdit};
use crate::tablet_chrome::{NIB_COLOURS, STUDIO_TARGET, paint_studio_btn_chrome, shown_nib_color, studio_icon_btn};
use crate::theme::{RADIUS_CARD, RADIUS_POPUP, Tokens};
use egui::{Align, Context, CornerRadius, FontId, Id, Rect, Response, RichText, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use nocturne_engine::{DockTool, StudioOptions, ToolbarDock};
use nocturne_ink::Tool;
use nocturne_ink::rack::{self, Nib};

/// The most colours one kind of pen is kept in.
pub const MAX_COLOURS_PER_TOOL: usize = 12;

/// What the screen shows: the choices as they stand.
pub struct ToolSettingsIn<'a> {
    pub finger_drawing: bool,
    pub hold_to_straighten: bool,
    pub eraser_pixel: bool,
    pub math_ocr_enabled: bool,
    pub handwriting_ocr_enabled: bool,
    pub studio: StudioOptions,
    pub rack: &'a [Nib],
    /// The place on the rack of the pen in hand.
    pub nib: usize,
}

/// The name of a tool on the bar, as the screen lists it.
fn dock_tool_label(tool: DockTool) -> &'static str {
    match tool {
        DockTool::Write => crate::tl_id!("ui.dock_tool_write"),
        DockTool::Pens => crate::tl_id!("ui.dock_tool_pens"),
        DockTool::Eraser => crate::tl_id!("ui.dock_tool_eraser"),
        DockTool::Lasso => crate::tl_id!("ui.dock_tool_lasso"),
        DockTool::Select => crate::tl_id!("ui.dock_tool_select"),
        DockTool::Shapes => crate::tl_id!("ui.dock_tool_shapes"),
        DockTool::Picture => crate::tl_id!("ui.dock_tool_picture"),
        DockTool::MathOcr => crate::tl_id!("ui.dock_tool_math_ocr"),
        DockTool::History => crate::tl_id!("ui.dock_tool_history"),
    }
}

pub(crate) fn edge_label(dock: ToolbarDock) -> &'static str {
    match dock {
        ToolbarDock::Bottom => crate::tl_id!("ui.edge_bottom"),
        ToolbarDock::Top => crate::tl_id!("ui.edge_top"),
        ToolbarDock::Left => crate::tl_id!("ui.edge_left"),
        ToolbarDock::Right => crate::tl_id!("ui.edge_right"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Gestures,
    Roster,
    Pens,
    Recognition,
}

fn section_id() -> Id {
    Id::unique("studio-tool-settings").with("section")
}

pub(crate) fn reset(ctx: &Context) {
    ctx.data_mut(|d| {
        d.remove::<Section>(section_id());
        d.remove::<Option<usize>>(rgb_picker_id());
        d.remove::<bool>(section_id().with("reveal-section"));
        d.insert_temp(section_id().with("reset-scroll"), true);
    });
}

/// The disabled recognition command links directly to the settings that can enable it.
pub(crate) fn reveal_recognition(ctx: &Context) {
    reveal(ctx, Section::Recognition);
}

fn reveal(ctx: &Context, section: Section) {
    ctx.data_mut(|d| {
        d.insert_temp(section_id(), section);
        d.insert_temp(section_id().with("reveal-section"), true);
    });
}

/// Keep the searchable labels and the sections they lead to together. The drawing
/// switches are always visible, so their search results open the top of the panel.
fn indexed_controls() -> impl Iterator<Item = (Option<Section>, &'static str)> {
    use crate::tl_id;
    [
        (None, tl_id!("ui.draw_with_finger")),
        (None, tl_id!("ui.hold_to_straighten")),
        (None, tl_id!("ui.tool_settings_eraser")),
        (None, tl_id!("ui.object_eraser")),
        (None, tl_id!("ui.pixel_eraser")),
        (Some(Section::Gestures), tl_id!("ui.writing_gestures")),
        (Some(Section::Gestures), tl_id!("ui.left_handed")),
        (Some(Section::Gestures), tl_id!("ui.auto_hide")),
        (Some(Section::Gestures), tl_id!("ui.tap_gestures")),
        (Some(Section::Gestures), tl_id!("ui.swipe_recents")),
        (Some(Section::Roster), tl_id!("ui.tools_on_the_bar")),
        (Some(Section::Pens), tl_id!("ui.pens_and_colours")),
        (Some(Section::Pens), tl_id!("ui.pen_colour")),
        (Some(Section::Pens), tl_id!("ui.pen_thickness")),
        (Some(Section::Pens), tl_id!("ui.pen_stabilization")),
        (Some(Section::Pens), tl_id!("ui.pen_opacity")),
        (Some(Section::Pens), tl_id!("ui.pen_pressure_sensitivity")),
        (Some(Section::Pens), tl_id!("ui.pen_beautify")),
        (Some(Section::Recognition), tl_id!("ui.ocr_recognition_heading")),
        (Some(Section::Recognition), tl_id!("ui.recognise_handwritten_equations")),
        (Some(Section::Recognition), tl_id!("ui.handwriting_ocr_enable")),
    ]
    .into_iter()
}

pub(crate) fn search_labels() -> Vec<&'static str> {
    indexed_controls().map(|(_, label)| label).collect()
}

pub(crate) fn open_search_result(ctx: &Context, query: &str) {
    reset(ctx);
    if !query.trim().is_empty()
        && let Some((Some(section), _)) = indexed_controls().find(|(_, label)| crate::app::folio::search_matches(query, &[label]))
    {
        reveal(ctx, section);
    }
}

/// Show drawing preferences first, with optional settings below them.
pub fn show(ctx: &Context, view: Rect, input: &ToolSettingsIn<'_>, t: &Tokens) -> Vec<Act> {
    let mut acts = Vec::new();
    let section_id = section_id();
    let mut section = ctx.data(|d| d.get_temp::<Section>(section_id));
    crate::ribbon::mark_popup_open(ctx);
    let res = Modal::new("studio-tool-settings", crate::tl_id!("ui.tool_settings"))
        .width((view.width() - 24.0).clamp(240.0, 464.0))
        .max_height_fraction(0.94)
        .show(ctx, t, |ui| {
            ctx.memory_mut(|m| m.set_modal_layer(ui.layer_id()));
            let reset_scroll = ctx.data_mut(|d| d.remove_temp::<bool>(section_id.with("reset-scroll"))).unwrap_or_default();
            if reset_scroll {
                ui.scroll_to_cursor(Some(Align::Min));
            }
            ui.spacing_mut().item_spacing = vec2(4.0, 8.0);
            ui.spacing_mut().interact_size.y = STUDIO_TARGET;
            heading(ui, crate::tl_id!("ui.draw"), t);
            group(ui, t, |ui| drawing(ui, input, &mut acts, t));
            ui.add_space(4.0);
            group(ui, t, |ui| sections(ui, input, &mut acts, &mut section, t));
        });
    // The minimap and pencil case also use foreground areas.
    ctx.move_to_top(res.backdrop_layer);
    if res.closed {
        reset(ctx);
        acts.push(Act::ToggleToolSettings);
    } else {
        ctx.data_mut(|d| {
            if let Some(section) = section {
                d.insert_temp(section_id, section);
            } else {
                d.remove::<Section>(section_id);
            }
        });
    }
    acts
}

fn group(ui: &mut Ui, t: &Tokens, body: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE.fill(t.panel).corner_radius(t.radius(RADIUS_CARD)).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 1.0;
        body(ui);
    });
}

// i18n-ui-text: label
fn heading(ui: &mut Ui, label: &str, t: &Tokens) {
    ui.label(RichText::new(label).size(13.0).strong().color(t.muted));
}

fn follow_focus(response: &Response) {
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
}

/// A flat choice uses an outline and a tinted surface to mark the current value.
// i18n-ui-text: label
pub(crate) fn choice(ui: &mut Ui, label: &str, chosen: bool, t: &Tokens) -> bool {
    sized_choice(ui, label, chosen, None, t)
}

// i18n-ui-text: label
pub(crate) fn sized_choice(ui: &mut Ui, label: &str, chosen: bool, width: Option<f32>, t: &Tokens) -> bool {
    let text_color = t.text;
    let padding = if width.is_some() { 12. } else { 22. };
    let mut job = egui::text::LayoutJob::simple(
        label.to_owned(),
        FontId::proportional(14.0),
        text_color,
        (width.unwrap_or(ui.max_rect().width()) - padding).max(0.0),
    );
    job.halign = Align::Center;
    let face = ui.painter().layout_job(job);
    let size = vec2(width.unwrap_or(face.size().x + padding), face.size().y + 12.).max(vec2(STUDIO_TARGET, STUDIO_TARGET));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, label));
    follow_focus(&response);
    if chosen {
        let fill = t.selected_control();
        ui.painter().rect_filled(rect.shrink(2.0), CornerRadius::same(t.radius(RADIUS_POPUP)), fill);
        ui.painter().rect_stroke(rect.shrink(2.0), t.radius(RADIUS_POPUP), Stroke::new(1.0, t.accent_text), StrokeKind::Inside);
    }
    paint_studio_btn_chrome(ui, rect, &response, false, true, t);
    ui.painter().galley(rect.center() - face.rect.center().to_vec2(), face, text_color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn drawing(ui: &mut Ui, input: &ToolSettingsIn<'_>, acts: &mut Vec<Act>, t: &Tokens) {
    if switch(ui, crate::tl_id!("ui.draw_with_finger"), input.finger_drawing, t).clicked() {
        acts.push(Act::ToggleFingerDrawing);
    }
    modal::hairline(ui, t);
    if switch(ui, crate::tl_id!("ui.hold_to_straighten"), input.hold_to_straighten, t).clicked() {
        acts.push(Act::ToggleHoldToStraighten);
    }
    modal::hairline(ui, t);
    settings_choices(ui, crate::tl_id!("ui.tool_settings_eraser"), t, |ui| {
        for (pixel, label) in [(false, crate::tl_id!("ui.object_eraser")), (true, crate::tl_id!("ui.pixel_eraser"))] {
            if choice(ui, label, input.eraser_pixel == pixel, t) && input.eraser_pixel != pixel {
                acts.push(Act::EraserPixel(pixel));
            }
        }
    });
}

// i18n-ui-text: label
fn settings_choices(ui: &mut Ui, label: &str, t: &Tokens, options: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        let face = ui.painter().layout(label.to_owned(), FontId::proportional(14.0), t.text, (ui.available_width() - 12.0).max(0.0));
        let size = vec2(face.size().x + 12.0, STUDIO_TARGET.max(face.size().y + 8.0));
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, label));
        ui.painter().galley(pos2(rect.left() + 10.0, rect.center().y - face.size().y / 2.0), face, t.text);
        options(ui);
    });
}

// i18n-ui-text: label
fn row(ui: &mut Ui, label: &str, leading: f32, trailing: f32, t: &Tokens) -> Response {
    let width = ui.available_width();
    let face = ui.painter().layout(label.to_owned(), FontId::proportional(15.0), t.text, (width - leading - trailing - 20.0).max(0.0));
    let height = STUDIO_TARGET.max(face.size().y + 12.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    follow_focus(&response);
    paint_studio_btn_chrome(ui, rect, &response, false, true, t);
    ui.painter().galley(pos2(rect.left() + leading + 10.0, rect.center().y - face.size().y / 2.0), face, t.text);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// i18n-ui-text: label
pub(crate) fn switch(ui: &mut Ui, label: &str, on: bool, t: &Tokens) -> Response {
    let response = row(ui, label, 0.0, 36.0, t);
    response.widget_info(|| WidgetInfo::selected(Role::Switch, true, on, label));
    let track = Rect::from_center_size(response.rect.right_center() - vec2(25.0, 0.0), vec2(32.0, 18.0));
    let face = if on { if response.is_pointer_button_down_on() { t.btn_primary_hover } else { t.btn_primary_bg } } else { t.surface_elevated };
    ui.painter().rect_filled(track, 9.0, face);
    if !on {
        ui.painter().rect_stroke(track, 9.0, Stroke::new(1.0, t.border), StrokeKind::Inside);
    }
    let options = crate::app::folio::options(ui.ctx());
    let progress =
        if options.reduce_motion || options.low_power { f32::from(on) } else { ui.ctx().animate_bool_with_time(response.id.with(label), on, 0.12) };
    let center = track.center() + vec2(egui::lerp(-7.0..=7.0, progress), 0.0);
    ui.painter().circle_filled(center, 6.0, if on { t.btn_primary_text } else { t.muted });
    response
}

fn sections(ui: &mut Ui, input: &ToolSettingsIn<'_>, acts: &mut Vec<Act>, section: &mut Option<Section>, t: &Tokens) {
    let scroll_to_section = ui.ctx().data_mut(|d| d.remove_temp::<bool>(section_id().with("reveal-section"))).unwrap_or_default();
    for (panel, icon, label) in [
        (Section::Gestures, Icon::Hand, crate::tl_id!("ui.writing_gestures")),
        (Section::Roster, Icon::ToolGrid, crate::tl_id!("ui.tools_on_the_bar")),
        (Section::Pens, Icon::Pen, crate::tl_id!("ui.pens_and_colours")),
        (Section::Recognition, Icon::InkToText, crate::tl_id!("ui.ocr_recognition_heading")),
    ] {
        if panel != Section::Gestures {
            modal::hairline(ui, t);
        }
        ui.push_id(panel as u8, |ui| {
            let response = row(ui, label, 28.0, 20.0, t);
            let was_open = *section == Some(panel);
            if response.clicked() {
                *section = (!was_open).then_some(panel);
            }
            let open = *section == Some(panel);
            if open && (response.clicked() || scroll_to_section) {
                response.scroll_to_me(Some(Align::Min));
            }
            response.widget_info(|| WidgetInfo::labeled(Role::DisclosureTriangle, true, label));
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_expanded(open));
            let icon_at = response.rect.left_center() + vec2(18.0, 0.0);
            icons::paint(ui.painter(), Rect::from_center_size(icon_at, vec2(18.0, 18.0)), icon, t.accent_text);
            chevron(ui, response.rect.right_center() - vec2(16.0, 0.0), open, t);
            if open {
                modal::hairline(ui, t);
                match panel {
                    Section::Gestures => writing_gestures(ui, input, acts, t),
                    Section::Roster => roster(ui, input, acts, t),
                    Section::Pens => pens(ui, input, acts, t),
                    Section::Recognition => recognition(ui, input, acts, t),
                }
            }
        });
    }
}

fn chevron(ui: &Ui, at: egui::Pos2, open: bool, t: &Tokens) {
    let along = if open { egui::Vec2::DOWN } else { egui::Vec2::RIGHT };
    let across = along.rot90() * 4.0;
    let tail = at - along * 2.0;
    let tip = at + along * 2.0;
    let stroke = Stroke::new(1.5, t.muted);
    ui.painter().line_segment([tail + across, tip], stroke);
    ui.painter().line_segment([tip, tail - across], stroke);
}

fn writing_gestures(ui: &mut Ui, input: &ToolSettingsIn<'_>, acts: &mut Vec<Act>, t: &Tokens) {
    for (label, on, action) in [
        (crate::tl_id!("ui.left_handed"), input.studio.left_handed, Act::LeftHanded(!input.studio.left_handed)),
        (crate::tl_id!("ui.auto_hide"), input.studio.auto_hide, Act::AutoHide(!input.studio.auto_hide)),
        (crate::tl_id!("ui.tap_gestures"), input.studio.tap_gestures, Act::TapGestures(!input.studio.tap_gestures)),
        (crate::tl_id!("ui.swipe_recents"), input.studio.swipe_recents, Act::SwipeRecents(!input.studio.swipe_recents)),
    ] {
        if switch(ui, label, on, t).clicked() {
            acts.push(action);
        }
    }
}

fn recognition(ui: &mut Ui, input: &ToolSettingsIn<'_>, acts: &mut Vec<Act>, t: &Tokens) {
    if switch(ui, crate::tl_id!("ui.recognise_handwritten_equations"), input.math_ocr_enabled, t).clicked() {
        acts.push(Act::ToggleMathOcr);
    }
    if switch(ui, crate::tl_id!("ui.handwriting_ocr_enable"), input.handwriting_ocr_enabled, t)
        .on_hover_text(crate::tl_id!("ui.handwriting_ocr_enable_tip"))
        .clicked()
    {
        acts.push(Act::ToggleHandwritingOcr);
    }
    let label = crate::tl_id!("ui.recognition_service_open");
    let response = row(ui, label, 0.0, 20.0, t);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    chevron(ui, response.rect.right_center() - vec2(16.0, 0.0), false, t);
    if response.clicked() {
        acts.push(Act::OpenMathOcrSetup);
    }
}

/// Which tools are on the bar, and in what order.
fn roster(ui: &mut Ui, input: &ToolSettingsIn<'_>, acts: &mut Vec<Act>, t: &Tokens) {
    let all = input.studio.roster.all();
    for (place, (tool, shown)) in all.into_iter().enumerate() {
        let label = dock_tool_label(tool);
        ui.push_id(tool.id(), |ui| {
            ui.horizontal(|ui| {
                let label_width = (ui.available_width() - 2.0 * (STUDIO_TARGET + ui.spacing().item_spacing.x)).max(0.0);
                let checked = ui.allocate_ui_with_layout(vec2(label_width, STUDIO_TARGET), egui::Layout::top_down(Align::Min), |ui| {
                    ui.set_width(label_width);
                    switch(ui, label, shown, t)
                });
                if checked.inner.clicked() {
                    let mut edited = input.studio.roster;
                    edited.set_shown(tool, !shown);
                    acts.push(Act::DockRoster(edited));
                }
                for (sign, earlier, id) in [(Icon::MoveUp, true, "ui.move_earlier_named"), (Icon::MoveDown, false, "ui.move_later_named")] {
                    let enabled = if earlier { place > 0 } else { place + 1 < all.len() };
                    let name = crate::i18n::format_message_id(id, &[("tool", label)]);
                    if studio_icon_btn(ui, sign, false, enabled, &name, t).clicked() {
                        let mut edited = input.studio.roster;
                        if edited.shift(tool, earlier) {
                            acts.push(Act::DockRoster(edited));
                        }
                    }
                }
            });
        });
    }
}

fn rgb_picker_id() -> Id {
    Id::unique("studio-tool-settings").with("rgb-picker-open")
}

/// Each kind of pen with the colours it is kept in. The colour of the pen in hand can be
/// changed from the row of colours under its kind.
fn pens(ui: &mut Ui, input: &ToolSettingsIn<'_>, acts: &mut Vec<Act>, t: &Tokens) {
    for tool in Tool::ALL {
        let label = crate::tl!(tool.label());
        let places: Vec<usize> = input.rack.iter().enumerate().filter(|(_, nib)| nib.tool == tool).map(|(i, _)| i).collect();
        if tool != Tool::Pen {
            modal::hairline(ui, t);
        }
        settings_choices(ui, label, t, |ui| {
            for (n, &place) in places.iter().enumerate() {
                let nib = input.rack[place];
                let in_hand = place == input.nib;
                let (rect, swatch) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
                let name = crate::i18n::format_message_id("ui.colour_slot_named", &[("tool", label), ("n", &(n + 1).to_string())]);
                swatch.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, in_hand, &name));
                follow_focus(&swatch);
                paint_studio_btn_chrome(ui, rect, &swatch, false, true, t);
                ui.painter().circle_filled(rect.center(), 10.5, shown_nib_color(nib.colour, t.surface_elevated));
                ui.painter().circle_stroke(rect.center(), 10.5, Stroke::new(1.0, t.border));
                if in_hand {
                    ui.painter().circle_stroke(rect.center(), 13.0, Stroke::new(1.8, t.accent));
                }
                if swatch.clicked() {
                    acts.push(Act::InkPen(place));
                }
            }
            let can_add = places.len() < MAX_COLOURS_PER_TOOL && input.rack.len() < rack::MAX_NIBS;
            let add = crate::i18n::format_message_id("ui.add_colour_named", &[("tool", label)]);
            if studio_icon_btn(ui, Icon::Plus, false, can_add, &add, t).clicked() {
                acts.push(Act::InkRack(RackEdit::Add(tool)));
            }
            let can_remove = !places.is_empty() && input.rack.len() > 1;
            let remove = crate::i18n::format_message_id("ui.remove_colour_named", &[("tool", label)]);
            if studio_icon_btn(ui, Icon::Minus, false, can_remove, &remove, t).clicked()
                && let Some(&last) = places.last()
            {
                acts.push(Act::InkRack(RackEdit::Remove(last)));
            }
        });
        // The pen in hand, when it is of this kind: its colour and its thickness.
        if let Some(nib) = input.rack.get(input.nib).copied().filter(|nib| nib.tool == tool) {
            let rgb_open_id = rgb_picker_id();
            let mut rgb_open = ui.ctx().data(|d| d.get_temp::<Option<usize>>(rgb_open_id)) == Some(Some(input.nib));
            heading(ui, crate::tl_id!("ui.pen_colour"), t);
            ui.horizontal_wrapped(|ui| {
                for rgb in NIB_COLOURS {
                    let chosen = nib.colour == rgb;
                    let (rect, swatch) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
                    let name = crate::i18n::format_message_id("ui.colour_hex", &[("colour", crate::tl_id!("ui.pen_colour")), ("hex", &rgb.hex())]);
                    swatch.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, &name));
                    follow_focus(&swatch);
                    paint_studio_btn_chrome(ui, rect, &swatch, false, true, t);
                    ui.painter().circle_filled(rect.center(), 9.5, shown_nib_color(rgb, t.surface_elevated));
                    ui.painter().circle_stroke(rect.center(), 9.5, Stroke::new(1.0, t.border));
                    if chosen {
                        ui.painter().circle_stroke(rect.center(), 12.0, Stroke::new(1.8, t.accent));
                    }
                    if swatch.on_hover_text(name).clicked() {
                        acts.push(Act::InkRack(RackEdit::Set(input.nib, Nib { colour: rgb, ..nib })));
                    }
                }
                let is_preset = NIB_COLOURS.contains(&nib.colour);
                let custom = crate::ink_color::custom_color_button(ui, vec2(STUDIO_TARGET, STUDIO_TARGET), rgb_open, nib.colour, is_preset, t);
                follow_focus(&custom);
                if custom.clicked() {
                    rgb_open = !rgb_open;
                }
            });
            if rgb_open {
                ui.add_space(4.0);
                if let Some(rgb) = crate::ink_color::show_rgb_picker(ui, Id::unique("tool-settings-nib-rgb-picker"), nib.colour, t) {
                    acts.push(Act::InkRack(RackEdit::Set(input.nib, Nib { colour: rgb, ..nib })));
                }
            }
            heading(ui, crate::tl_id!("ui.pen_thickness"), t);
            ui.horizontal_wrapped(|ui| {
                for tenths in rack::THICKNESSES {
                    let chosen = nib.tenths.abs_diff(tenths) <= 3;
                    let (rect, dot) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
                    let size = (f32::from(tenths) / 10.0).to_string();
                    let label = crate::i18n::format_message_id("ui.size_pt", &[("size", &size)]);
                    dot.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, &label));
                    follow_focus(&dot);
                    paint_studio_btn_chrome(ui, rect, &dot, chosen, true, t);
                    ui.painter().circle_filled(rect.center(), (f32::from(tenths) / 20.0).clamp(1.5, 8.0), if chosen { t.accent } else { t.text });
                    if dot.on_hover_text(label).clicked() {
                        acts.push(Act::InkRack(RackEdit::Set(input.nib, Nib { tenths, ..nib })));
                    }
                }
            });
            nib_adjustments(ui, input.nib, nib, acts);
            pressure_slider(ui, input.nib, nib, acts);
            ui.ctx().data_mut(|d| d.insert_temp(rgb_open_id, rgb_open.then_some(input.nib)));
        }
    }
}

pub(crate) fn nib_adjustments(ui: &mut Ui, index: usize, nib: Nib, acts: &mut Vec<Act>) {
    let mut stabilization = nib.stabilization;
    let caption = ui.label(crate::tl_id!("ui.pen_stabilization"));
    let response = ui.add(egui::Slider::new(&mut stabilization, 0..=100)).labelled_by(caption.id);
    follow_focus(&response);
    if response.changed() {
        acts.push(Act::InkRack(RackEdit::Set(index, Nib { stabilization, ..nib })));
    }
    let mut beautify = nib.beautify;
    if ui.checkbox(&mut beautify, crate::tl_id!("ui.pen_beautify")).changed() {
        acts.push(Act::InkRack(RackEdit::Set(index, Nib { beautify, ..nib })));
    }
    let mut opacity = nib.opacity;
    let caption = ui.label(crate::tl_id!("ui.pen_opacity"));
    let response = ui.add(egui::Slider::new(&mut opacity, 0..=100)).labelled_by(caption.id);
    follow_focus(&response);
    if response.changed() {
        acts.push(Act::InkRack(RackEdit::Set(index, Nib { opacity, ..nib })));
    }
}

pub(crate) fn pressure_slider(ui: &mut Ui, index: usize, nib: Nib, acts: &mut Vec<Act>) {
    if nib.tool != nocturne_ink::Tool::Highlighter {
        let mut sensitivity = nib.pressure_sensitivity();
        let caption = ui.label(crate::tl_id!("ui.pen_pressure_sensitivity"));
        let response = ui.add(egui::Slider::new(&mut sensitivity, 0..=100)).labelled_by(caption.id);
        follow_focus(&response);
        if response.changed() {
            acts.push(Act::InkRack(RackEdit::Set(index, Nib { sensitivity: Some(sensitivity), ..nib })));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Theme, contrast};
    use egui::Key;
    use egui_kittest::{Harness, kittest::Queryable as _};

    fn input(rack: &[Nib]) -> ToolSettingsIn<'_> {
        ToolSettingsIn {
            finger_drawing: false,
            hold_to_straighten: true,
            eraser_pixel: false,
            math_ocr_enabled: false,
            handwriting_ocr_enabled: false,
            studio: StudioOptions::default(),
            rack,
            nib: 0,
        }
    }

    #[test]
    fn narrow_sheet_keeps_primary_controls_and_discloses_pen_settings_by_keyboard() {
        let screen = vec2(320.0, 480.0);
        let theme = Theme::DEFAULT;
        let tokens = theme.tokens();
        let rack = rack::fresh();
        let mut h = Harness::builder().with_size(screen).build_ui_state(
            move |ui, acts: &mut Vec<Act>| {
                acts.extend(show(ui.ctx(), ui.ctx().content_rect(), &input(&rack), &tokens));
            },
            Vec::new(),
        );
        h.ctx.set_visuals(theme.visuals());
        h.run_steps(3);

        let modal = h.ctx.memory(|m| m.area_rect(Id::unique("studio-tool-settings"))).expect("Tool settings sheet");
        assert!(Rect::from_min_size(egui::Pos2::ZERO, screen).contains_rect(modal));
        for label in ["Floating", "Bottom", "Top", "Left", "Right"] {
            assert!(h.query_by_label(label).is_none());
        }
        for label in ["Draw with finger", "Pixel eraser"] {
            let rect = h.get_by_label(label).rect();
            assert!(rect.width() >= STUDIO_TARGET && rect.height() >= STUDIO_TARGET, "{label} is a full touch target: {rect:?}");
            assert!(modal.contains_rect(rect), "{label} starts inside the settings sheet: {rect:?}");
        }
        assert!(h.query_by_label("Add a colour to Pencil").is_none());
        assert!(h.query_by_label("Recognise handwritten equations").is_none());

        h.get_by_label("Draw with finger").focus();
        h.step();
        h.key_press(Key::Space);
        h.run_steps(3);
        assert!(h.state().contains(&Act::ToggleFingerDrawing));

        h.get_by_label("Pens and colours").focus();
        h.step();
        h.key_press(Key::Enter);
        h.run_steps(3);
        h.get_by_label("Add a colour to Pencil").focus();
        h.step();
        h.key_press(Key::Space);
        h.run_steps(3);
        assert!(h.state().contains(&Act::InkRack(RackEdit::Add(Tool::Pencil))));

        h.key_press(Key::Escape);
        h.run_steps(3);
        assert!(h.state().contains(&Act::ToggleToolSettings));
        assert!(h.query_by_label("Add a colour to Pencil").is_none());
    }

    #[test]
    fn writing_preferences_are_keyboard_accessible() {
        let rack = rack::fresh();
        let tokens = Theme::DEFAULT.tokens();
        let mut h = Harness::builder().with_size(vec2(500.0, 700.0)).build_ui_state(
            move |ui, acts: &mut Vec<Act>| {
                acts.extend(show(ui.ctx(), ui.ctx().content_rect(), &input(&rack), &tokens));
            },
            Vec::new(),
        );
        h.run_steps(3);
        h.get_by_label("Writing and gestures").focus();
        h.step();
        h.key_press(Key::Enter);
        h.run_steps(3);
        for (label, action) in [
            ("Left-handed layout", Act::LeftHanded(true)),
            ("Hide tools while writing", Act::AutoHide(true)),
            ("Two fingers undo, three redo", Act::TapGestures(!StudioOptions::default().tap_gestures)),
            ("Swipe from edge for recent pages", Act::SwipeRecents(true)),
        ] {
            let control = h.get_by_label(label);
            assert!(control.rect().height() >= STUDIO_TARGET);
            control.focus();
            h.step();
            h.key_press(Key::Space);
            h.run_steps(3);
            assert!(h.state().contains(&action), "{label}");
        }
    }

    #[test]
    fn escape_closes_tool_settings_and_selected_choice_passes_contrast_in_all_themes() {
        for theme in Theme::all() {
            let t = theme.tokens();
            assert!(contrast(t.strong, t.row_selected) >= 4.5, "{} choice selected contrast < 4.5", theme.id());
        }
        let ctx = Context::default();
        let theme = Theme::DEFAULT;
        ctx.set_visuals(theme.visuals());
        let t = theme.tokens();
        let rack = rack::fresh();
        let input = input(&rack);
        let mut raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 640.0))), ..Default::default() };
        raw.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        let mut acts = Vec::new();
        let mut out = ctx.run_ui(raw, |ui| {
            acts = show(ui.ctx(), Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 640.0)), &input, &t);
        });
        out.textures_delta.clear();
        assert!(acts.contains(&Act::ToggleToolSettings), "Escape must close Tool Settings");
    }
}
