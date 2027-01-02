//! Shared editor header, title clearance, and status banner for Tablet Studio.

use crate::icons::{self, Icon};
use crate::ribbon::{Act, RuleLines, View};
use crate::theme::{RADIUS_POPUP, Tokens};
use egui::{Align2, Color32, Context, CornerRadius, Id, Order, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use nocturne_engine::{LibraryView, ToolbarDock};
use nocturne_ink::Rgb;

pub use nocturne_engine::UiLayoutMode;

#[path = "folio_header.rs"]
mod folio_header;
use folio_header::show_header;
pub use folio_header::show_header_pill;

pub use crate::tablet_dock::nearest_dock;
pub use crate::tablet_nibs::{
    ACTIVE_NIB_RAISE, DOCK_NIB_ALONG, DOCK_NIB_CROSS, NibColors, nib_colors_for_theme, nib_slot_size, nib_visual_rect, paint_upright_nib,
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
    let room = match studio.toolbar_dock {
        ToolbarDock::Top => view_rect.with_min_y(view_rect.top() + edge_clearance),
        ToolbarDock::Bottom => view_rect.with_max_y(view_rect.bottom() - edge_clearance),
        ToolbarDock::Right => view_rect.with_max_x(view_rect.right() - edge_clearance),
        ToolbarDock::Left => view_rect.with_min_x(view_rect.left() + edge_clearance),
    };
    let (acts, overlay) = crate::tablet_dock::show_floating_pencils(ctx, room, 0.0, 0.0, studio, settings_open, view, t);
    (acts, overlay.case)
}

pub const UI_LAYOUT_KEY: &str = "ui_layout_mode";

/// How far floating Tablet Studio chrome keeps from the edge of the page view.
pub(crate) const DOCK_MARGIN: f32 = 12.0;

pub const NIB_COLOURS: [Rgb; 8] = [
    Rgb(0x20, 0x20, 0x20),
    Rgb(0x18, 0x55, 0xc4),
    Rgb(0xd0, 0x21, 0x21),
    Rgb(0x16, 0x7f, 0x3d),
    Rgb(0xdb, 0x7c, 0x16),
    Rgb(0x84, 0x3a, 0xc4),
    Rgb(0xff, 0xdd, 0x33),
    Rgb(0x6f, 0xe3, 0x9a),
];

fn panel_is_dark(panel: Color32) -> bool {
    let luma = 0.2126 * f32::from(panel.r()) + 0.7152 * f32::from(panel.g()) + 0.0722 * f32::from(panel.b());
    luma < 128.0
}

#[must_use]
pub fn shown_nib_color(colour: Rgb, panel: Color32) -> Color32 {
    let adj = crate::inkpad::shown_colour(colour, panel_is_dark(panel));
    Color32::from_rgb(adj.0, adj.1, adj.2)
}

/// Vertical room reserved at the top of the scrollable page sheet in Tablet Studio so the
/// floating top-left header pill (and a top-docked tool bar, if chosen) never covers the page
/// title at rest, while keeping `page_view_rect` borderless to the top of the window.
#[must_use]
pub fn canvas_top_clearance(view_rect: Rect, header_pill: Option<Rect>, pencil_pill: Option<Rect>, dock: ToolbarDock) -> f32 {
    let header_pill = header_pill.filter(|r| r.center().y < view_rect.center().y);
    let mut clear_to = view_rect.min.y;
    if let Some(h) = header_pill {
        clear_to = clear_to.max(h.max.y + 8.0);
    }
    if dock == ToolbarDock::Top {
        let fallback = header_pill.map_or(view_rect.min.y + 126.0, |h| h.max.y + 70.0);
        let bar_bottom = pencil_pill.filter(|p| p.center().y < view_rect.center().y).map_or(fallback, |p| p.max.y + 8.0);
        clear_to = clear_to.max(bar_bottom);
    }
    (clear_to - view_rect.min.y).max(0.0)
}

pub struct StudioTopBarIn<'a> {
    pub drawer_open: bool,
    pub commands: bool,
    pub focused: bool,
    pub library_view: LibraryView,
    pub can_back: bool,
    pub can_forward: bool,
    pub breadcrumb: &'a str,
    pub sync_busy: bool,
    pub sync_configured: bool,
    pub show_source: bool,
    pub map_collapsed: bool,
    pub recent_tabs: bool,
    pub recent_paths: &'a [std::path::PathBuf],
    pub recently_closed: Option<&'a std::path::Path>,
    pub tree: &'a [nocturne_store::tree::Node],
    pub active_page: Option<&'a std::path::Path>,
    pub view: View<'a>,
}

#[derive(Default)]
pub struct StudioTopBarOut {
    pub notebook_tools: bool,
    pub move_page: bool,
    pub fold_map: bool,
    pub recent_tabs: Option<bool>,
    pub open_recent: Option<std::path::PathBuf>,
    pub lock_zoom: bool,
    pub paper: Option<RuleLines>,
    pub step_page: Option<bool>,

    pub focus: bool,
    pub bookmarks: bool,
    pub toggle_drawer: bool,
    pub back_to_library: bool,
    pub nav_back: bool,
    pub nav_forward: bool,
    pub add_page: bool,
    pub clear_page_caret: bool,
    pub acts: Vec<Act>,
}

/// Paints hover, active, pressed, and keyboard-focus background/outline chrome for a 44×44
/// Tablet Studio icon button.
pub(crate) fn paint_studio_btn_chrome(ui: &Ui, rect: Rect, resp: &egui::Response, active: bool, enabled: bool, t: &Tokens) {
    let pressed = enabled && resp.is_pointer_button_down_on();
    let hovered = enabled && resp.hovered();
    let r = CornerRadius::same(t.radius(if rect.width() <= STUDIO_TARGET { 22 } else { RADIUS_POPUP }));
    if pressed {
        ui.painter().rect_filled(rect, r, t.row_selected);
        ui.painter().rect_stroke(rect, r, Stroke::new(1.5, t.accent), StrokeKind::Inside);
    } else if active {
        ui.painter().rect_filled(rect, r, t.selected_control());
        ui.painter().rect_stroke(rect.shrink(1.0), r, Stroke::new(1.0, t.accent_text), StrokeKind::Inside);
    } else if hovered {
        ui.painter().rect_filled(rect, r, t.row_hover);
        ui.painter().rect_stroke(rect, r, Stroke::new(1.0, t.border_subtle), StrokeKind::Inside);
    }
    if enabled && resp.has_focus() {
        ui.painter().rect_stroke(rect.shrink(1.0), r, Stroke::new(2.0, t.accent_text), StrokeKind::Inside);
    }
}

// i18n-ui-text: tip
pub(crate) fn studio_icon_btn(ui: &mut Ui, icon: Icon, active: bool, enabled: bool, tip: &str, t: &Tokens) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, tip));
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    paint_studio_btn_chrome(ui, rect, &resp, active, enabled, t);
    let fg = if !enabled {
        t.disabled
    } else if active || resp.is_pointer_button_down_on() {
        t.accent
    } else {
        t.text
    };
    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(22.0, 22.0)), icon, fg);
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip) } else { resp.on_hover_text(tip) }
}

// i18n-ui-text: tip
fn studio_navigation_btn(ui: &mut Ui, right: bool, history: bool, enabled: bool, tip: &str, t: &Tokens) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), if enabled { Sense::click() } else { Sense::hover() });
    let tip_owned = tip.to_string();
    resp.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &tip_owned));
    paint_studio_btn_chrome(ui, rect, &resp, false, enabled, t);
    let fg = if !enabled {
        t.disabled
    } else if resp.is_pointer_button_down_on() {
        t.accent
    } else {
        t.text
    };
    let c = rect.center();
    let dir = if right { 1.0 } else { -1.0 };
    let stroke = Stroke::new(2.0, fg);
    let head = c + vec2(dir * if history { 6.0 } else { 3.0 }, 0.0);
    ui.painter().line_segment([head - vec2(dir * 6.0, 6.0), head], stroke);
    ui.painter().line_segment([head, head + vec2(dir * -6.0, 6.0)], stroke);
    if history {
        ui.painter().line_segment([head - vec2(dir * 12.0, 0.0), head], stroke);
    }
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip) } else { resp.on_hover_text(tip) }
}

/// Renders the header band when there is no floating page header.
pub fn show_top_bar(ui: &mut Ui, input: &StudioTopBarIn<'_>, search: &mut String, focus_search: &mut bool, t: &Tokens) -> StudioTopBarOut {
    let width = (ui.available_width() - 16.0).max(0.0);
    let result = egui::Frame::NONE
        .fill(t.panel)
        .inner_margin(egui::Margin { left: 8, right: 8, top: 5, bottom: 5 })
        .show(ui, |ui| show_header(ui, width, input, search, focus_search, folio_header::HeaderHistory::default(), t));
    let rect = result.response.rect;
    ui.painter().hline(rect.x_range(), rect.max.y, Stroke::new(1.0, t.border));
    result.inner
}

/// The narrowest the failure banner is drawn.
pub const ERROR_BANNER_MIN_WIDTH: f32 = 240.0;

/// Keep failures at the top and transient library confirmations clear of search.
pub fn show_error_banner(ctx: &Context, view_rect: Rect, message: &str, is_error: bool, tokens: &Tokens) -> bool {
    let message = message.trim();
    if message.is_empty() {
        return false;
    }
    let margin = egui::Margin { left: 12, right: 12, top: 7, bottom: 7 };
    let widest = (view_rect.width() - 32.0).max(ERROR_BANNER_MIN_WIDTH);
    let header = ctx.memory(|m| {
        let id = Id::unique("studio-header-pill");
        m.areas().visible_layer_ids().iter().any(|l| l.id == id).then(|| m.area_rect(id)).flatten()
    });
    let (anchor, pos) = if !is_error && header.is_none() {
        (Align2::CENTER_BOTTOM, view_rect.center_bottom() - vec2(0.0, 20.0))
    } else {
        let header_clear = header.map_or(view_rect.min.y + 56.0, |h| h.max.y + 8.0);
        let y = (view_rect.min.y + 12.0).max(header_clear).min((view_rect.max.y - 52.0).max(view_rect.min.y + 12.0));
        (Align2::CENTER_TOP, pos2(view_rect.center().x, y))
    };
    let mut dismissed = false;
    egui::Area::new(Id::unique("studio-error-banner")).order(Order::Foreground).pivot(anchor).fixed_pos(pos).constrain(true).show(ctx, |ui| {
        let frame = egui::Frame::NONE
            .fill(tokens.surface_elevated)
            .stroke(Stroke::new(1.0, if is_error { tokens.warn } else { tokens.border }))
            .corner_radius(CornerRadius::same(RADIUS_POPUP))
            .shadow(tokens.shadow_popup())
            .inner_margin(margin)
            .show(ui, |ui| {
                ui.set_min_width(ERROR_BANNER_MIN_WIDTH - f32::from(margin.left + margin.right));
                ui.set_max_width(widest - f32::from(margin.left + margin.right));
                let height = STUDIO_TARGET - f32::from(margin.top + margin.bottom);
                let label = egui::Label::new(RichText::new(message).color(if is_error { tokens.warn } else { tokens.text })).selectable(false);
                ui.set_min_height(height);
                ui.add_space(((height - ui.text_style_height(&egui::TextStyle::Body)) * 0.5).max(0.));
                ui.add(label.truncate());
            });
        let tap = ui.interact(frame.response.rect, Id::unique("studio-error-banner-tap"), Sense::click());
        if tap.is_pointer_button_down_on() {
            ui.painter().rect_stroke(frame.response.rect, CornerRadius::same(RADIUS_POPUP), Stroke::new(1.5, tokens.accent), StrokeKind::Inside);
        }
        if tap.has_focus() {
            ui.painter().rect_stroke(
                frame.response.rect.expand(1.5),
                CornerRadius::same(RADIUS_POPUP + 2),
                Stroke::new(2.0, tokens.accent),
                StrokeKind::Outside,
            );
        }
        tap.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, message));
        dismissed = tap.clicked();
    });
    dismissed
}

// i18n-ui-text: label
fn row(ui: &mut Ui, icon: Icon, label: &str, t: &Tokens) -> bool {
    button_row(ui, icon, label, t, false)
}

// i18n-ui-text: label
pub(crate) fn button_row(ui: &mut Ui, icon: Icon, label: &str, t: &Tokens, more: bool) -> bool {
    let width = ui.available_width();
    let text = ui.painter().layout(label.to_owned(), egui::FontId::proportional(16.0), t.text, width - if more { 69.0 } else { 49.0 });
    let (rect, r) = ui.allocate_exact_size(vec2(width, STUDIO_TARGET.max(text.size().y + 10.0)), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    paint_studio_btn_chrome(ui, rect, &r, false, true, t);
    icons::paint(ui.painter(), Rect::from_center_size(rect.left_center() + vec2(20.0, 0.0), vec2(23.0, 23.0)), icon, t.text);
    ui.painter().galley(rect.left_center() + vec2(42.0, -text.size().y / 2.0), text, t.text);
    if more {
        let c = rect.right_center() - vec2(15.0, 0.0);
        ui.painter().line_segment([c - vec2(2.5, 5.0), c + vec2(2.5, 0.0)], Stroke::new(1.6, t.muted));
        ui.painter().line_segment([c + vec2(2.5, 0.0), c + vec2(-2.5, 5.0)], Stroke::new(1.6, t.muted));
    }
    if r.gained_focus() {
        r.scroll_to_me(None);
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

pub(crate) const STUDIO_TARGET: f32 = 44.0;

// i18n-ui-text: label
pub(crate) fn studio_more_btn(ui: &mut Ui, active: bool, label: &str, t: &Tokens) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
    let active = active || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, label));
    paint_studio_btn_chrome(ui, rect, &response, active, true, t);
    for dx in [-6.0, 0.0, 6.0] {
        ui.painter().circle_filled(rect.center() + vec2(dx, 0.0), 2.0, t.text);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_top_clearance_reserves_room_below_header_and_top_docked_bar() {
        let view = Rect::from_min_max(pos2(0.0, 0.0), pos2(1180.0, 820.0));
        let header = Rect::from_min_max(pos2(12.0, 12.0), pos2(228.0, 56.0));
        let bottom_bar = Rect::from_min_max(pos2(300.0, 754.0), pos2(880.0, 808.0));
        let top_bar = Rect::from_min_max(pos2(300.0, 62.0), pos2(880.0, 116.0));

        assert!((canvas_top_clearance(view, Some(header), Some(bottom_bar), ToolbarDock::Bottom) - 64.0).abs() < 0.01);
        assert!((canvas_top_clearance(view, Some(header), Some(top_bar), ToolbarDock::Top) - 124.0).abs() < 0.01);
        assert!(canvas_top_clearance(view, Some(header), Some(bottom_bar), ToolbarDock::Top) >= top_bar.max.y + 8.0);
    }
}
