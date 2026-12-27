//! Interactive notebook rows and page previews.

use super::{CachedThumb, LibraryAction};
use crate::{
    icons::{self, Icon},
    theme::{Tokens, luminance, mix, readable_on},
};
use egui::{Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use nocturne_ink::Rgb;
use nocturne_model::NodeKind;
use std::path::Path;

const ROW_HEIGHT: f32 = 44.0;

fn dots_button(ui: &mut Ui, rect: Rect, id: Id, label: String, fg: Color32, bg: Color32) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    let enabled = resp.enabled();
    let accessible = label.clone();
    resp.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &accessible));
    let painter = ui.painter_at(rect);
    if resp.hovered() || resp.is_pointer_button_down_on() {
        painter.rect_filled(rect.shrink(2.0), 8.0, bg);
    }
    for dx in [-5.0, 0.0, 5.0] {
        painter.circle_filled(rect.center() + vec2(dx, 0.0), 1.45, fg);
    }
    if resp.has_focus() {
        painter.rect_stroke(rect.shrink(2.0), 8.0, Stroke::new(2.0, fg), StrokeKind::Inside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label)
}

pub(crate) fn node_menu_items(ui: &mut Ui, kind: NodeKind, path: &Path, title: &str, count: usize, actions: &mut Vec<LibraryAction>) {
    crate::ribbon::mark_popup_open(ui.ctx());
    ui.set_min_width(160.0);
    ui.spacing_mut().interact_size.y = ROW_HEIGHT;
    if kind == NodeKind::Section && ui.button(crate::tl_id!("ui.new_page")).clicked() {
        actions.push(LibraryAction::NewPage { section: path.to_path_buf() });
        ui.close();
    } else if matches!(kind, NodeKind::Notebook | NodeKind::SectionGroup) && ui.button(crate::tl_id!("ui.new_section_button")).clicked() {
        actions.push(LibraryAction::NewSection { parent: path.to_path_buf(), parent_kind: kind });
        ui.close();
    }
    if ui.button(crate::tl_id!("ui.rename_ellipsis")).clicked() {
        actions.push(LibraryAction::Rename { path: path.to_path_buf(), title: title.to_string() });
        ui.close();
    }
    if ui.button(crate::tl_id!("ui.delete_ellipsis")).clicked() {
        actions.push(LibraryAction::Delete { path: path.to_path_buf(), title: title.to_string(), count });
        ui.close();
    }
}

/// Page preview, title, optional notebook context, and a separate management action.
pub fn draw_page_card(
    ui: &mut Ui,
    meta: (&Path, &str, usize, Option<&str>),
    thumb: &CachedThumb,
    geom: (Vec2, f32),
    t: &Tokens,
    actions: &mut Vec<LibraryAction>,
) -> bool {
    let ((page_dir, title, count, location), (size, preview_height)) = (meta, geom);
    let (_, rect) = ui.allocate_space(size);
    let cover = rect.with_max_y(rect.min.y + preview_height).shrink(1.0);
    let menu_width = ROW_HEIGHT.min(size.x * 0.28);
    let menu_rect = Rect::from_min_size(pos2(rect.max.x - menu_width - 3.0, cover.max.y + 7.0), vec2(menu_width, ROW_HEIGHT));
    let response = ui.interact(rect, Id::unique(("library-page-card", page_dir)), Sense::click());
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let enabled = response.enabled();
    let name = title.to_string();
    response.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &name));
    let painter = ui.painter_at(rect);
    let hover = response.hovered() && !ui.rect_contains_pointer(menu_rect);
    painter.rect_filled(rect, 13.0, if hover || response.is_pointer_button_down_on() { t.row_hover } else { t.surface_elevated });
    let focus_color = if response.has_focus() || hover { t.accent_text } else { t.border_subtle };
    painter.rect_stroke(rect, 13.0, Stroke::new(if response.has_focus() { 2.0 } else { 1.0 }, focus_color), StrokeKind::Inside);

    painter.rect_filled(cover, CornerRadius { nw: 12, ne: 12, sw: 0, se: 0 }, t.code_bg);
    let paper_color = thumb.page_colour.map_or(t.editor, |color| {
        let (r, g, b) = color.rgb(t.is_dark());
        mix(t.editor, Color32::from_rgb(r, g, b), 0.18)
    });
    let inset = (size.x * 0.12).clamp(4.0, 25.0);
    let sheet = cover.shrink2(vec2(inset, 12.0));
    painter.rect_filled(sheet.translate(vec2(0.0, 2.0)), 4.0, t.border_subtle);
    painter.rect_filled(sheet, 4.0, paper_color);
    painter.rect_stroke(sheet, 4.0, Stroke::new(1.0, t.border_subtle), StrokeKind::Inside);
    let sheet_clip = sheet.shrink(5.0);
    let paper = painter.with_clip_rect(sheet_clip.intersect(ui.clip_rect()));
    paint_paper_rules(&paper, sheet_clip, thumb.paper.as_deref(), t);
    if thumb.lines.is_empty() && thumb.strokes.is_empty() {
        let icon = Rect::from_center_size(sheet.center(), vec2(23.0, 23.0));
        icons::paint(&paper, icon, Icon::Page, readable_on(t.muted, paper_color, 3.0, t.is_dark()));
    } else {
        paint_thumb_lines(&paper, sheet_clip, thumb, paper_color, t);
        paint_thumb_strokes(&paper, sheet_clip, thumb, luminance(paper_color) < 0.35);
    }
    let footer = Rect::from_min_max(pos2(rect.min.x + 12.0, cover.max.y + 8.0), pos2(menu_rect.min.x - 3.0, rect.max.y - 5.0));
    let has_location = location.is_some_and(|location| !location.is_empty());
    let title_area = if has_location { footer.with_max_y(footer.max.y - 17.0) } else { footer };
    label(&painter, title_area, title, 15.0, t.text, 2);
    if let Some(location) = location.filter(|location| !location.is_empty()) {
        label(&painter, footer.with_min_y(footer.max.y - 15.0), location, 11.5, t.muted, 1);
    }

    let menu_label = format!("{title} — {}", crate::tl_id!("ui.more"));
    let menu = dots_button(ui, menu_rect, Id::unique(("library-card-menu", page_dir)), menu_label, t.text, t.row_hover);
    egui::Popup::menu(&menu).show(|ui| node_menu_items(ui, NodeKind::Page, page_dir, title, count, actions));
    response.context_menu(|ui| node_menu_items(ui, NodeKind::Page, page_dir, title, count, actions));
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() && title_area.width() < ui.painter().layout_no_wrap(title.to_string(), FontId::proportional(15.0), t.text).size().x {
        let _ = response.clone().on_hover_text(title);
    }
    response.clicked() && !menu.clicked()
}

pub(crate) fn sidebar_pill(
    ui: &mut Ui,
    row: (&Path, &str, usize),
    visual: (Icon, Color32),
    layout: (bool, usize, Option<bool>),
    menu: Option<(NodeKind, usize)>,
    t: &Tokens,
    actions: &mut Vec<LibraryAction>,
) -> (bool, bool) {
    let ((key, title, count), (active, depth, disclosure)) = (row, layout);
    let (_, outer) = ui.allocate_space(vec2(ui.available_width().max(1.0), ROW_HEIGHT));
    let indent = (depth as f32 * 11.0).min(30.0).min(outer.width() * 0.14);
    let pill = outer.with_min_x(outer.min.x + indent);
    let disc_w = if disclosure.is_some() { 38.0_f32.min(pill.width() * 0.25) } else { 0.0 };
    let menu_w = if menu.is_some() { 40.0_f32.min(pill.width() * 0.25) } else { 0.0 };
    let main = pill.with_min_x(pill.min.x + disc_w).with_max_x(pill.max.x - menu_w);
    let resp = ui.interact(main, Id::unique(("library-pill", key)), Sense::click());
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    let enabled = resp.enabled();
    let name = format!("{title} ({count})");
    resp.widget_info(move || egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, &name));
    let hover = resp.hovered() || resp.is_pointer_button_down_on();
    let painter = ui.painter_at(pill);
    if active || hover {
        painter.rect_filled(pill, 9.0, if active { t.band } else { t.row_hover });
    }
    let (fg, muted, icon_color) = if active { (t.band_text, t.band_text, t.band_text) } else { (t.text, t.muted, visual.1) };
    if resp.has_focus() {
        if disclosure.is_some() {
            ui.memory_mut(|memory| memory.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        }
        painter.rect_stroke(main.shrink(1.0), 7.0, Stroke::new(2.0, if active { t.band_text } else { t.accent_text }), StrokeKind::Inside);
    }

    let rect = pill.with_max_x(main.min.x);
    let toggle = disclosure.is_some_and(|expanded| {
        let disc = ui.interact(rect, Id::unique(("library-disc", key)), Sense::click());
        let label = format!("{} {title}", if expanded { crate::tl_id!("ui.collapse") } else { crate::tl_id!("ui.expand") });
        if disc.gained_focus() {
            disc.scroll_to_me(None);
        }
        let enabled = disc.enabled();
        disc.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &label));
        if disc.hovered() {
            painter.rect_filled(rect.shrink(2.0), 8.0, if active { t.band_hover } else { t.row_hover });
        }
        if disc.has_focus() {
            painter.rect_stroke(rect.shrink(2.0), 8.0, Stroke::new(2.0, fg), StrokeKind::Inside);
        }
        let c = rect.center();
        let pts = if expanded { [vec2(-4.0, -2.0), vec2(0.0, 2.5), vec2(4.0, -2.0)] } else { [vec2(-2.0, -4.0), vec2(2.5, 0.0), vec2(-2.0, 4.0)] };
        painter.add(Shape::line(pts.into_iter().map(|p| c + p).collect(), Stroke::new(1.5, fg)));
        let arrow = if expanded { egui::Key::ArrowLeft } else { egui::Key::ArrowRight };
        disc.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
            || (resp.has_focus() && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, arrow)))
    });

    let icon_rect = Rect::from_center_size(pos2(main.min.x + 13.0, pill.center().y), vec2(17.0, 17.0));
    icons::paint(&painter, icon_rect, visual.0, icon_color);
    let mut text_area = main.with_min_x(icon_rect.max.x + 6.0).with_max_x(main.max.x - 5.0);
    if main.width() >= 135.0 {
        let count = count.to_string();
        let galley = painter.layout_no_wrap(count, FontId::proportional(11.5), muted);
        let x = main.max.x - 8.0 - galley.size().x;
        painter.galley(pos2(x, pill.center().y - galley.size().y * 0.5), galley, muted);
        text_area = text_area.with_max_x(x - 8.0);
    }
    label(&painter, text_area, title, 14.0, fg, 1);

    if let Some((kind, node_count)) = menu {
        let menu_rect = pill.with_min_x(main.max.x);
        let menu_label = format!("{title} — {}", crate::tl_id!("ui.more"));
        let dots =
            dots_button(ui, menu_rect, Id::unique(("library-node-menu", key)), menu_label, fg, if active { t.band_hover } else { t.row_hover });
        egui::Popup::menu(&dots).show(|ui| node_menu_items(ui, kind, key, title, node_count, actions));
        resp.context_menu(|ui| node_menu_items(ui, kind, key, title, node_count, actions));
    }
    (resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(title).clicked(), toggle)
}

fn label(painter: &egui::Painter, rect: Rect, text: &str, size: f32, color: Color32, rows: usize) {
    if !rect.is_positive() {
        return;
    }
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), FontId::proportional(size), color, rect.width());
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    let at = Align2::LEFT_CENTER.anchor_size(rect.left_center(), galley.size()).min;
    painter.with_clip_rect(rect.intersect(painter.clip_rect())).galley(at, galley, color);
}

fn paint_paper_rules(painter: &egui::Painter, clip: Rect, paper: Option<&str>, t: &Tokens) {
    let Some(paper) = paper.filter(|p| *p != "none") else { return };
    let (mut y, mut x, stroke) = (clip.min.y + 16.0, clip.min.x + 16.0, Stroke::new(0.7, t.rule_line));
    while y < clip.max.y {
        painter.line_segment([pos2(clip.min.x, y), pos2(clip.max.x, y)], stroke);
        y += 16.0;
    }
    if paper.starts_with("grid") || paper == "craft-grid" {
        while x < clip.max.x {
            painter.line_segment([pos2(x, clip.min.y), pos2(x, clip.max.y)], stroke);
            x += 16.0;
        }
    }
}
fn paint_thumb_lines(painter: &egui::Painter, clip: Rect, thumb: &CachedThumb, paper: Color32, t: &Tokens) {
    let strong = readable_on(t.text, paper, 4.5, t.is_dark());
    let muted = readable_on(t.muted, paper, 4.5, t.is_dark());
    let (mut y, body_col) = (clip.min.y + 4.0, if thumb.strokes.is_empty() { strong } else { muted });
    for line in thumb.lines.iter().take(6) {
        if y + 11.0 > clip.max.y {
            break;
        }
        let col = if line.heading { strong } else { body_col };
        let g = painter.layout_no_wrap(line.text.clone(), FontId::proportional(if line.heading { 10.5 } else { 9.2 }), col);
        painter.galley(pos2(clip.min.x + 4.0, y), g, col);
        y += 13.0;
    }
}
fn paint_thumb_strokes(painter: &egui::Painter, clip: Rect, thumb: &CachedThumb, dark_page: bool) {
    if thumb.strokes.is_empty() {
        return;
    }
    let fit_w = clip.width().min(clip.height() * thumb.aspect);
    let canvas = Rect::from_center_size(clip.center(), vec2(fit_w.max(1.0), (fit_w / thumb.aspect).min(clip.height()).max(1.0)));
    for stroke in &thumb.strokes {
        let Rgb(r, g, b) = crate::inkpad::shown_colour(stroke.colour, dark_page);
        let col = Color32::from_rgb(r, g, b).gamma_multiply(if stroke.highlighter { 0.42 } else { 1.0 });
        let w = (stroke.width * (canvas.width() / 620.0)).clamp(1.1, if stroke.highlighter { 4.8 } else { 2.6 });
        let pts: Vec<Pos2> =
            stroke.pts.iter().map(|&[nx, ny]| pos2(canvas.min.x + nx * canvas.width(), canvas.min.y + ny * canvas.height())).collect();
        if let [only] = pts.as_slice() {
            painter.circle_filled(*only, w * 0.6, col);
        } else if pts.len() >= 2 {
            painter.add(Shape::line(pts, Stroke::new(w, col)));
        }
    }
}
