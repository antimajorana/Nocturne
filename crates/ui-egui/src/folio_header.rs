//! A small group of page actions floats above the canvas. History is adjacent
//! on wide screens, or inside the open pencil case and the options menu.
use super::*;

#[path = "canvas_menu.rs"]
mod canvas_menu;

const GAP: f32 = 2.0;
const WIDTH: f32 = 6.0 * STUDIO_TARGET + 5.0 * GAP;

type QuickAction = (bool, bool, Icon, &'static str, Act);

fn quick_actions(ctx: &Context, input: &StudioTopBarIn<'_>) -> [QuickAction; 4] {
    let prefs = crate::app::folio::options(ctx);
    [
        (prefs.quick_undo, input.view.can_undo, Icon::Undo, crate::tl_id!("ui.undo"), Act::Undo),
        (prefs.quick_redo, input.view.can_redo || input.view.can_ink_redo, Icon::Redo, crate::tl_id!("ui.redo"), Act::Redo),
        (prefs.quick_fit, input.view.has_page, Icon::ExitFullPage, crate::tl_id!("ui.fit_all_content"), Act::FitAllContent),
        (prefs.quick_settings, true, Icon::Settings, crate::tl_id!("ui.settings"), Act::Options),
    ]
}

#[derive(Clone, Copy, Default)]
pub(super) struct HeaderHistory {
    undo: bool,
    redo: bool,
}

pub fn show_header_pill(
    ctx: &Context,
    view_rect: Rect,
    input: &StudioTopBarIn<'_>,
    search: &mut String,
    focus_search: &mut bool,
    quiet: bool,
    t: &Tokens,
) -> (StudioTopBarOut, Rect) {
    let edge = DOCK_MARGIN.min(12.0);
    let pivot = crate::app::folio::anchor(crate::app::folio::options(ctx).header);
    let at = pivot.pos_in_rect(&view_rect.shrink(edge));
    let mut out = StudioTopBarOut::default();
    let mut bounds = Rect::from_min_size(view_rect.min + vec2(edge, edge), vec2(0.0, 48.0));
    if input.focused {
        egui::Area::new(Id::unique("folio-actions"))
            .order(Order::Foreground)
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(pos2(view_rect.right() - edge, view_rect.top() + edge))
            .constrain_to(view_rect)
            .movable(false)
            .show(ctx, |ui| out.focus = focus_button(ui, true, t));
        return (out, bounds);
    }
    let id = Id::unique("studio-header-pill");
    let prefs = crate::app::folio::options(ctx);
    let actions = quick_actions(ctx, input);
    let folded = input.view.tablet_tools_minimized;
    let room = (view_rect.width() - 2.0 * edge - 12.0).max(STUDIO_TARGET);
    let width = room.min(WIDTH);
    // Keep navigation compact and leave the adjacent shortcuts independently
    // configurable. On narrow screens the pencil case and menu retain history.
    let extras = ((view_rect.width() - WIDTH - 56.) / STUDIO_TARGET).floor().max(0.) as usize;
    let shown = actions.iter().filter(|(pin, _, _, _, act)| *pin && (folded || !matches!(act, Act::Undo | Act::Redo))).take(extras);
    let history = HeaderHistory {
        undo: shown.clone().any(|(_, _, _, _, act)| matches!(act, Act::Undo)),
        redo: shown.clone().any(|(_, _, _, _, act)| matches!(act, Act::Redo)),
    };
    let hovered = ctx.pointer_hover_pos().is_some_and(|p| ctx.memory(|m| m.area_rect(id)).is_some_and(|r| r.expand(10.0).contains(p)));
    let reveal = !quiet || hovered || *focus_search || !search.is_empty() || ctx.egui_wants_keyboard_input() || egui::Popup::is_any_open(ctx);
    let fade = if prefs.reduce_motion || prefs.low_power {
        if reveal { 1.0 } else { 0.0 }
    } else {
        ctx.animate_bool_with_time(id.with("emphasis"), reveal, 0.18)
    };
    let mut quiet_tokens = *t;
    quiet_tokens.text = crate::theme::mix(t.text, t.muted, 1.0 - fade);
    let area = egui::Area::new(id)
        .order(Order::Foreground)
        .pivot(pivot)
        .fixed_pos(at)
        .default_width(width + 12.0)
        .constrain_to(view_rect)
        .movable(false)
        .show(ctx, |ui| {
            let mut shadow = t.shadow_popup();
            shadow.color = shadow.color.gamma_multiply(0.55);
            egui::Frame::NONE
                .fill(crate::app::folio::surface(ctx, t))
                .stroke((1.0, crate::theme::mix(t.surface_elevated, t.border_subtle, 0.62)))
                .shadow(shadow)
                .corner_radius(t.radius(24))
                .inner_margin(egui::Margin::symmetric(5, 1))
                .show(ui, |ui| show_header(ui, width, input, search, focus_search, history, &quiet_tokens))
                .inner
        });
    bounds = area.response.rect;
    out = area.inner;
    let mut shown = shown.peekable();
    if shown.peek().is_some() {
        let right = at.x > view_rect.center().x;
        let anchor = pos2(if right { bounds.left() - 8. } else { bounds.right() + 8. }, bounds.top() + 2.);
        let actions = egui::Area::new(Id::unique("folio-actions"))
            .order(Order::Foreground)
            .pivot(if right { Align2::RIGHT_TOP } else { Align2::LEFT_TOP })
            .fixed_pos(anchor)
            .constrain_to(view_rect)
            .movable(false)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                ui.horizontal(|ui| {
                    for (_, enabled, icon, label, action) in shown.cloned() {
                        let (rect, r) =
                            ui.allocate_exact_size(egui::Vec2::splat(STUDIO_TARGET), if enabled { Sense::click() } else { Sense::hover() });
                        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
                        paint_studio_btn_chrome(ui, rect, &r, false, enabled, &quiet_tokens);
                        let fg = if enabled { quiet_tokens.text } else { t.disabled };
                        ui.painter().circle(rect.center(), 11.5, t.surface_elevated, (1.3, fg));
                        icons::paint(ui.painter(), rect.shrink(12.5), icon, fg);
                        if enabled && r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label).clicked() {
                            out.acts.push(action);
                        }
                    }
                });
            });
        // Use the real size for OCR, selection and map collision checks.
        bounds = bounds.union(actions.response.rect);
    }
    (out, bounds)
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

pub(super) fn show_header(
    ui: &mut Ui,
    width: f32,
    input: &StudioTopBarIn<'_>,
    search: &mut String,
    focus_search: &mut bool,
    history: HeaderHistory,
    t: &Tokens,
) -> StudioTopBarOut {
    let mut out = StudioTopBarOut::default();
    let search_id = Id::unique("studio-search-open");
    let mut search_open = ui.ctx().data(|d| d.get_temp::<bool>(search_id)).unwrap_or(false) || *focus_search || !search.trim().is_empty();
    ui.set_width(width);
    ui.spacing_mut().item_spacing = vec2(GAP, 6.0);
    ui.spacing_mut().interact_size.y = STUDIO_TARGET;
    ui.horizontal_wrapped(|ui| {
        let start = ui.cursor().min;
        if input.view.has_page && input.library_view == LibraryView::StudioGrid {
            out.back_to_library = studio_navigation_btn(ui, false, false, true, crate::tl_id!("ui.back_to_library"), t).clicked();
        } else if studio_icon_btn(ui, Icon::Bars, input.drawer_open, true, crate::tl_id!("ui.studio_toggle_drawer"), t).clicked() {
            out.toggle_drawer = true;
        }
        let tools = studio_icon_btn(ui, Icon::PageStack, false, input.view.has_page, crate::tl_id!("ui.notebook_tools"), t);
        out.notebook_tools = tools.clicked();
        if !input.breadcrumb.is_empty() {
            tools.on_hover_text(input.breadcrumb);
        }
        out.add_page = studio_icon_btn(ui, Icon::AddPage, false, true, crate::tl_id!("ui.add_page"), t).clicked();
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
        let status = crate::app::folio::SaveState::for_header(ui.ctx()).filter(|_| input.view.has_page && width >= WIDTH);
        if status.is_some_and(|state| state.button(ui, t)) {
            out.acts.push(Act::Recovery);
        }
        let more = studio_more_btn(ui, false, crate::tl_id!("ui.more"), t);
        canvas_menu::popup(ui, &more, start.x, input, &mut out, history, t);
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
