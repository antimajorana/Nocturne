//! Folio keeps notebook navigation and writing actions at opposite corners of the paper.
//! In narrow panes both sets of actions remain reachable from the single More menu.
use super::*;

pub(crate) fn history_in_header(view: Rect) -> bool {
    view.width() >= 900.0
}

const GAP: f32 = 4.0;

pub fn show_header_pill(
    ctx: &Context,
    view_rect: Rect,
    input: &StudioTopBarIn<'_>,
    search: &mut String,
    focus_search: &mut bool,
    t: &Tokens,
) -> (StudioTopBarOut, Rect) {
    let split = history_in_header(view_rect) && !input.commands;
    let available = (view_rect.width() - 2.0 * DOCK_MARGIN - 12.0).max(0.0);
    let width = available.min(if split { 440.0 } else { 580.0 });
    let top = view_rect.top() + DOCK_MARGIN;
    let mut out = StudioTopBarOut::default();
    let mut bounds = Rect::from_min_size(view_rect.min + vec2(DOCK_MARGIN, DOCK_MARGIN), vec2(0.0, 54.0));
    if !input.focused {
        let area = egui::Area::new(Id::unique("studio-header-pill"))
            .order(Order::Foreground)
            .fixed_pos(pos2(view_rect.min.x + DOCK_MARGIN, top))
            .default_width(width + 12.0)
            .constrain_to(view_rect)
            .movable(false)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(t.editor)
                    .corner_radius(RADIUS_POPUP + 4)
                    .inner_margin(egui::Margin::symmetric(6, 5))
                    .show(ui, |ui| show_header(ui, width, input, search, focus_search, t, split))
                    .inner
            });
        bounds = area.response.rect;
        out = area.inner;
    }
    if split || input.focused {
        egui::Area::new(Id::unique("folio-actions"))
            .order(Order::Foreground)
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(pos2(view_rect.right() - DOCK_MARGIN, top))
            .constrain_to(view_rect)
            .movable(false)
            .show(ctx, |ui| {
                egui::Frame::NONE.fill(t.editor).corner_radius(RADIUS_POPUP + 4).inner_margin(egui::Margin::symmetric(6, 5)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(GAP, 0.0);
                    ui.horizontal(|ui| {
                        if !input.focused {
                            if studio_icon_btn(ui, Icon::Undo, false, input.view.can_undo, crate::tl_id!("ui.undo"), t).clicked() {
                                out.acts.push(Act::Undo);
                            }
                            if studio_icon_btn(ui, Icon::Redo, false, input.view.can_redo || input.view.can_ink_redo, crate::tl_id!("ui.redo"), t)
                                .clicked()
                            {
                                out.acts.push(Act::Redo);
                            }
                            out.bookmarks = bookmark(ui, t);
                        }
                        out.focus = focus_button(ui, input.focused, t);
                        if !input.focused {
                            let more = studio_more_btn(ui, false, crate::tl_id!("ui.more"), t);
                            egui::Popup::menu(&more).show(|ui| header_menu(ui, input, &mut out, true, true));
                        }
                    });
                });
            });
    }
    (out, bounds)
}

fn bookmark(ui: &mut Ui, t: &Tokens) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
    let tip = crate::tl_id!("ui.canvas_bookmarks");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
    paint_studio_btn_chrome(ui, rect, &response, false, true, t);
    let at = rect.center();
    let points = [(-5., 8.), (-5., -8.), (5., -8.), (5., 8.), (0., 4.), (-5., 8.)].map(|(x, y)| at + vec2(x, y));
    ui.painter().add(egui::Shape::line(points.to_vec(), Stroke::new(1.7, t.text)));
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

fn focus_button(ui: &mut Ui, active: bool, t: &Tokens) -> bool {
    let name = if active { crate::tl_id!("ui.folio_exit") } else { crate::tl_id!("ui.folio_focus") };
    let text = ui.painter().layout_no_wrap(name.to_owned(), egui::TextStyle::Button.resolve(ui.style()), t.text);
    let width = (text.size().x + 51.0).min(186.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, STUDIO_TARGET), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, name));
    ui.painter().rect_filled(rect, 12, t.surface_elevated);
    ui.painter().rect_stroke(rect, 12, (1.0, t.border), StrokeKind::Inside);
    paint_studio_btn_chrome(ui, rect, &response, active, true, t);
    let center = pos2(rect.left() + 20.0, rect.center().y);
    for (dx, dy) in [(1., 1.), (-1., 1.), (1., -1.), (-1., -1.)] {
        let corner = if active { 3.0 } else { 7.0 };
        let end = if active { 7.0 } else { 3.0 };
        ui.painter().add(egui::Shape::line(
            vec![center + vec2(dx * corner, dy * end), center + vec2(dx * corner, dy * corner), center + vec2(dx * end, dy * corner)],
            (1.6, t.text),
        ));
    }
    ui.painter_at(rect.shrink(4.0)).galley(pos2(rect.left() + 36.0, center.y - text.size().y / 2.0), text, t.text);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(name).clicked()
}

fn section_button(ui: &mut Ui, width: f32, input: &StudioTopBarIn<'_>, t: &Tokens) -> bool {
    let enabled = input.view.has_page;
    let tip = crate::tl_id!("ui.notebook_tools");
    let (rect, response) = ui.allocate_exact_size(vec2(width, STUDIO_TARGET), if enabled { Sense::click() } else { Sense::hover() });
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, tip));
    paint_studio_btn_chrome(ui, rect, &response, false, enabled, t);
    let fg = if enabled { t.text } else { t.muted };
    let section = if enabled && !input.breadcrumb.is_empty() { input.breadcrumb } else { crate::tl_id!("ui.notebooks") };
    if width > 86.0 {
        ui.painter().vline(rect.left(), rect.top() + 10.0..=rect.bottom() - 10.0, (1.0, t.border_subtle));
        let painter = ui.painter_at(rect.shrink2(vec2(7.0, 0.0)));
        let id = egui::FontId::new(19.0, crate::fonts::folio_title_family(ui.ctx()));
        let mut job = egui::text::LayoutJob::simple_singleline(section.to_owned(), id, fg);
        job.wrap.max_width = width - 36.0;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let x = rect.left() + 9.0;
        let mid = rect.center().y;
        let chevron = pos2(x + galley.size().x + 13.0, mid);
        painter.galley(pos2(x, mid - galley.size().y / 2.0), galley, fg);
        painter.add(egui::Shape::line(vec![chevron + vec2(-4., -2.), chevron + vec2(0., 2.), chevron + vec2(4., -2.)], (1.6, fg)));
    } else {
        icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(19., 19.)), Icon::Notebook, fg);
    }
    if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() } else { false }
}

fn library(ui: &mut Ui, t: &Tokens) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
    let tip = crate::tl_id!("ui.back_to_library");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
    paint_studio_btn_chrome(ui, rect, &response, false, true, t);
    let at = rect.center();
    for x in [-8.0, -2.0] {
        ui.painter().rect_stroke(Rect::from_center_size(at + vec2(x, 0.), vec2(3.0, 16.0)), 0.6, (1.4, t.text), StrokeKind::Middle);
    }
    ui.painter().add(egui::Shape::closed_line(vec![at + vec2(2., -7.), at + vec2(5., -8.), at + vec2(10., 7.), at + vec2(7., 8.)], (1.4, t.text)));
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

pub(super) fn show_header(
    ui: &mut Ui,
    width: f32,
    input: &StudioTopBarIn<'_>,
    search: &mut String,
    focus_search: &mut bool,
    t: &Tokens,
    split: bool,
) -> StudioTopBarOut {
    let mut out = StudioTopBarOut::default();
    let search_id = Id::unique("studio-search-open");
    let mut search_open = ui.ctx().data(|d| d.get_temp::<bool>(search_id)).unwrap_or(false) || *focus_search || !search.trim().is_empty();
    ui.set_width(width);
    ui.spacing_mut().item_spacing = vec2(GAP, 6.0);
    ui.spacing_mut().interact_size.y = STUDIO_TARGET;
    let history_visible = split || width >= 512.;
    let fixed = 3 + usize::from(!split) + if history_visible { 2 } else { 0 };
    let title_width = (width - (fixed as f32) * (STUDIO_TARGET + GAP) - 1.).clamp(STUDIO_TARGET, 208.);
    ui.horizontal_wrapped(|ui| {
        if input.view.has_page && input.library_view == LibraryView::StudioGrid {
            out.back_to_library = library(ui, t);
        } else if studio_icon_btn(ui, Icon::Bars, input.drawer_open, true, crate::tl_id!("ui.studio_toggle_drawer"), t).clicked() {
            out.toggle_drawer = true;
        }
        let title = if title_width <= 86.0 { STUDIO_TARGET } else { title_width };
        out.notebook_tools = section_button(ui, title, input, t);
        if studio_icon_btn(ui, Icon::Plus, false, true, crate::tl_id!("ui.add_page"), t).clicked() {
            out.add_page = true;
        }
        let search_label = if search_open { crate::tl_id!("ui.library_clear_search") } else { crate::tl_id!("ui.search_all_pages") };
        if studio_icon_btn(ui, Icon::Search, search_open, true, search_label, t).clicked() {
            search_open = !search_open;
            if search_open {
                *focus_search = true;
                out.clear_page_caret = true;
            } else {
                search.clear();
            }
        }
        if history_visible {
            out.nav_back = studio_navigation_btn(ui, false, true, input.can_back, crate::tl_id!("ui.back"), t).clicked();
            out.nav_forward = studio_navigation_btn(ui, true, true, input.can_forward, crate::tl_id!("ui.forward"), t).clicked();
        }
        if !split {
            let more = studio_more_btn(ui, false, crate::tl_id!("ui.more"), t);
            egui::Popup::menu(&more).show(|ui| header_menu(ui, input, &mut out, history_visible, false));
        }
    });

    let search_field = Id::unique(crate::app::SEARCH_FIELD);
    // TextEdit may surrender keyboard focus before reporting the Escape key.
    // Dismiss its results at the same time so they cannot cover the page title.
    if search_open
        && ui.memory(|m| m.has_focus(search_field) || m.had_focus_last_frame(search_field))
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        ui.memory_mut(|m| m.surrender_focus(search_field));
        search.clear();
        search_open = false;
    }
    if search_open {
        let label = crate::tl_id!("ui.search_all_pages");
        let field = egui::TextEdit::singleline(search).id(search_field).hint_text(label).desired_width(width);
        let edit = ui.add_sized(vec2(width, STUDIO_TARGET), field).on_hover_text(label);
        if std::mem::take(focus_search) {
            edit.request_focus();
            out.clear_page_caret = true;
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(search_id, search_open));
    out
}
