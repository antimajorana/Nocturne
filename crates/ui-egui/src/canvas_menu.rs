//! Page actions and the paper chooser share a single anchored popover.
//! Replacing its contents keeps both levels reachable on a phone.
use super::*;
use nocturne_model::NodeColor;

#[derive(Clone, Copy, Default, PartialEq)]
enum Panel {
    #[default]
    Page,
    Template,
    Options,
}

pub(super) fn popup(ui: &Ui, more: &egui::Response, left: f32, input: &StudioTopBarIn<'_>, out: &mut StudioTopBarOut, t: &Tokens) {
    let key = more.id.with("page-menu-panel");
    let mut panel = ui.ctx().data(|d| d.get_temp::<Panel>(key)).unwrap_or_default();
    if more.clicked() {
        panel = Panel::Page;
    }
    let screen = ui.ctx().content_rect();
    let width = (screen.width() - 48.0).clamp(
        150.0,
        match panel {
            Panel::Template => 320.0,
            Panel::Options => 290.0,
            Panel::Page => 250.0,
        },
    );
    let height = (screen.bottom() - more.rect.bottom() - 42.0).max(88.0);
    let frame = egui::Frame::NONE
        .fill(if panel == Panel::Template { t.panel } else { t.surface_elevated })
        .inner_margin(10)
        .stroke((1.0, crate::theme::mix(t.surface_elevated, t.border_subtle, 0.7)))
        .corner_radius(22)
        .shadow(t.shadow_floating());
    egui::Popup::from_toggle_button_response(more)
        .at_position(pos2(left - 4.0, more.rect.bottom() + 8.0))
        .align(egui::RectAlign::BOTTOM_START)
        .layout(egui::Layout::top_down(egui::Align::Min))
        .frame(frame)
        .width(width)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            crate::ribbon::mark_popup_open(ui.ctx());
            ui.set_width(width);
            ui.set_max_height(height);
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.spacing_mut().interact_size.y = STUDIO_TARGET;
            let previous = panel;
            // Keep the two navigation rows within reach above the software keyboard.
            // In very short windows the entire list can scroll together.
            let fixed_footer = previous == Panel::Page && height >= 4.0 * STUDIO_TARGET;
            let list_height = if fixed_footer { height - 2.0 * STUDIO_TARGET - 20.0 } else { height };
            egui::ScrollArea::vertical().id_salt(("canvas-menu", panel as u8)).max_height(list_height).show(ui, |ui| {
                ui.set_width(width);
                if panel != Panel::Page {
                    ui.horizontal(|ui| {
                        if studio_navigation_btn(ui, false, false, true, crate::tl_id!("ui.canvas_back"), t).clicked() {
                            panel = Panel::Page;
                        }
                        let title = if previous == Panel::Template { crate::tl_id!("ui.paper_title") } else { crate::tl_id!("ui.canvas_options") };
                        ui.add_sized(vec2(width - 96.0, STUDIO_TARGET), egui::Label::new(RichText::new(title).size(17.0).strong().color(t.strong)));
                    });
                    ui.separator();
                }
                match previous {
                    Panel::Template => paper(ui, input, out, t),
                    Panel::Options => {
                        ui.visuals_mut().button_frame = false;
                        ui.style_mut().text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(15.0));
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                            header_menu(ui, input, out, true);
                        });
                    }
                    Panel::Page => {
                        if row(ui, Icon::PageStack, crate::tl_id!("ui.page_move.title"), t) {
                            out.move_page = true;
                            ui.close();
                        }
                        if row(ui, Icon::Pen, crate::tl_id!("ui.paper_template"), t) {
                            panel = Panel::Template;
                        }
                        let lock = if input.view.zoom_locked { crate::tl_id!("ui.canvas_unlock") } else { crate::tl_id!("ui.canvas_lock") };
                        if row(ui, Icon::ZoomIn, lock, t) {
                            out.lock_zoom = true;
                            ui.close();
                        }
                        let map = if input.view.show_minimap { crate::tl_id!("ui.canvas_hide_map") } else { crate::tl_id!("ui.show_minimap") };
                        if row(ui, Icon::PageWidth, map, t) {
                            out.acts.push(Act::ToggleMinimap);
                            ui.close();
                        }
                        ui.separator();
                        if row(ui, Icon::Page, crate::tl_id!("ui.canvas_bookmarks"), t) {
                            out.bookmarks = true;
                            ui.close();
                        }
                        if row(ui, Icon::Clock, crate::tl_id!("ui.page_versions_2"), t) {
                            out.acts.push(Act::PageVersions);
                            ui.close();
                        }
                        if row(ui, Icon::FullPage, crate::tl_id!("ui.folio_focus"), t) {
                            out.focus = true;
                            ui.close();
                        }
                        if !fixed_footer {
                            menu_footer(ui, &mut panel, out, t);
                        }
                    }
                }
            });
            if fixed_footer {
                menu_footer(ui, &mut panel, out, t);
            }
            if previous != panel {
                ui.ctx().request_repaint();
            }
        });
    ui.ctx().data_mut(|d| d.insert_temp(key, panel));
}

// i18n-ui-text: label
fn menu_footer(ui: &mut Ui, panel: &mut Panel, out: &mut StudioTopBarOut, t: &Tokens) {
    ui.separator();
    if row(ui, Icon::Bars, crate::tl_id!("ui.all_commands"), t) {
        out.acts.push(Act::Tab("Home".into()));
        ui.close();
    }
    if row(ui, Icon::ListBullet, crate::tl_id!("ui.canvas_options"), t) {
        *panel = Panel::Options;
    }
}

fn row(ui: &mut Ui, icon: Icon, label: &str, t: &Tokens) -> bool {
    let width = ui.available_width();
    let text = ui.painter().layout(label.to_owned(), egui::FontId::proportional(16.0), t.text, width - 49.0);
    let (rect, r) = ui.allocate_exact_size(vec2(width, STUDIO_TARGET.max(text.size().y + 10.0)), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    paint_studio_btn_chrome(ui, rect, &r, false, true, t);
    icons::paint(ui.painter(), Rect::from_center_size(rect.left_center() + vec2(20.0, 0.0), vec2(23.0, 23.0)), icon, t.text);
    ui.painter().galley(rect.left_center() + vec2(42.0, -text.size().y / 2.0), text, t.text);
    r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn heading(ui: &mut Ui, text: &str, t: &Tokens) {
    ui.add_space(12.0);
    ui.label(RichText::new(text).color(t.text).size(14.0));
    ui.add_space(8.0);
}

fn paper(ui: &mut Ui, input: &StudioTopBarIn<'_>, out: &mut StudioTopBarOut, t: &Tokens) {
    let tray = egui::Frame::NONE.fill(t.surface_elevated).corner_radius(16).inner_margin(8);
    heading(ui, crate::tl_id!("ui.colours"), t);
    tray.show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let width = ((ui.available_width() - 2.0) / 5.0).floor().max(STUDIO_TARGET);
        for colours in [
            [None, Some(NodeColor::Yellow), Some(NodeColor::Gray), Some(NodeColor::Blue), Some(NodeColor::Teal)],
            [Some(NodeColor::Purple), Some(NodeColor::Green), Some(NodeColor::Orange), Some(NodeColor::Red), Some(NodeColor::Magenta)],
        ] {
            ui.horizontal_wrapped(|ui| {
                for colour in colours {
                    let name = colour.map_or_else(|| crate::tl_id!("ui.paper_default"), |c| crate::tl!(c.label()));
                    let selected = input.view.page_colour == colour;
                    let (rect, r) = ui.allocate_exact_size(vec2(width, STUDIO_TARGET), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, name));
                    let fill = crate::theme::page_wash(t, colour);
                    let edge = if r.has_focus() || r.hovered() { t.accent } else { t.border_subtle };
                    ui.painter().circle(rect.center(), 16.0, fill, (1.0, edge));
                    if selected {
                        ui.painter().circle_stroke(rect.center(), 12.0, (2.5, t.accent));
                    }
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(name).clicked() {
                        out.acts.push(Act::PageColour(colour));
                    }
                }
            });
        }
    });
    heading(ui, crate::tl_id!("ui.paper_lines"), t);
    tray.show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
        let w = ((ui.available_width() - 8.0) / 2.0).floor();
        for pair in [
            [(RuleLines::None, crate::tl_id!("ui.template_category_blank")), (RuleLines::GridMedium, crate::tl_id!("ui.template_grid"))],
            [(RuleLines::College, crate::tl_id!("ui.paper_ruled")), (RuleLines::Dots, crate::tl_id!("ui.paper_dotted"))],
        ] {
            ui.horizontal(|ui| {
                for (rules, label) in pair {
                    let selected = input.view.rules == rules;
                    let (rect, r) = ui.allocate_exact_size(vec2(w, w * 0.6 + 38.0), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label));
                    let tile = rect.with_max_y(rect.bottom() - 34.0).shrink(1.0);
                    let edge = if r.hovered() || r.has_focus() || selected { t.accent } else { t.border_subtle };
                    ui.painter().rect_filled(tile, 5, crate::theme::page_wash(t, input.view.page_colour));
                    crate::ribbon::paint_paper(ui.painter(), tile.shrink(2.0), rules, 0.46, t.rule_line, t.rule_line_strong);
                    ui.painter().rect_stroke(tile, 5, (if selected { 2.0 } else { 1.0 }, edge), StrokeKind::Inside);
                    let fg = if selected { t.btn_primary_text } else { t.text };
                    let text = ui.painter().layout(label.to_string(), egui::FontId::proportional(15.0), fg, w - 10.0);
                    let at = rect.center_bottom() - vec2(0.0, 18.0);
                    if selected {
                        ui.painter().rect_filled(Rect::from_center_size(at, vec2((text.size().x + 20.0).min(w), 27.0)), 9, t.btn_primary_bg);
                    }
                    ui.painter().galley(at - text.size() * 0.5, text, fg);
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        out.paper = Some(rules);
                    }
                }
            });
        }
    });
}
