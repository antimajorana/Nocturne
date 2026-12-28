//! Interactive notebook rows and page previews.

use super::{CachedThumb, LibraryAction};
use crate::{
    icons::{self, Icon},
    theme::{Tokens, luminance, mix, readable_on},
};
use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use nocturne_ink::Rgb;
use nocturne_model::NodeKind;
use std::path::Path;

const ROW_HEIGHT: f32 = 44.0;

fn dots_button(ui: &mut Ui, rect: Rect, id: Id, label: String, fg: Color32, hover: Color32, surface: Option<Color32>) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    let enabled = resp.enabled();
    let accessible = label.clone();
    resp.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &accessible));
    let painter = ui.painter_at(rect);
    let capsule = Rect::from_center_size(rect.center(), vec2(rect.width().min(29.0), rect.height().min(25.0)));
    if let Some(fill) = surface {
        painter.rect_filled(capsule, 8.0, fill);
        painter.rect_stroke(capsule, 8.0, Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color), StrokeKind::Inside);
    }
    if resp.hovered() || resp.is_pointer_button_down_on() {
        painter.rect_filled(capsule, 8.0, hover);
    }
    for dx in [-5.0, 0.0, 5.0] {
        painter.circle_filled(rect.center() + vec2(dx, 0.0), 1.45, fg);
    }
    if resp.has_focus() {
        painter.rect_stroke(capsule.expand(2.0), 8.0, Stroke::new(2.0, fg), StrokeKind::Inside);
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

pub(crate) enum PageCardEvent {
    Open,
    Menu(Rect),
}

pub(crate) fn page_dots_id(path: &Path) -> Id {
    Id::unique(("library-card-menu", path))
}

/// The paper preview and its permanently visible menu are separate targets.
pub(crate) fn draw_page_card(
    ui: &mut Ui,
    meta: (&Path, &str, Option<&str>, bool),
    thumb: &CachedThumb,
    geom: (Vec2, f32),
    (t, selected): (&Tokens, bool),
) -> Option<PageCardEvent> {
    let ((page_dir, title, location, favourite), (size, preview_height)) = (meta, geom);
    let (_, rect) = ui.allocate_space(size);
    let sheet = rect.with_max_y(rect.min.y + preview_height).shrink(1.0);
    let menu_width = ROW_HEIGHT.min(sheet.width().max(1.0));
    let menu_rect = Rect::from_min_size(pos2(sheet.max.x - menu_width, sheet.max.y - ROW_HEIGHT), vec2(menu_width, ROW_HEIGHT));
    let response = ui.interact(rect, Id::unique(("library-page-card", page_dir)), Sense::click());
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let enabled = response.enabled();
    let name = title.to_owned();
    response.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &name));
    let painter = ui.painter_at(rect);
    let hover = response.hovered() && !ui.rect_contains_pointer(menu_rect);
    let paper_color = crate::theme::page_wash(t, thumb.page_colour);
    painter.rect_filled(sheet.translate(vec2(0.0, 2.0)), 6.0, mix(t.editor, t.border_subtle, 0.7));
    painter.rect_filled(sheet, 6.0, paper_color);
    let outline = if selected || response.has_focus() || hover || response.is_pointer_button_down_on() { t.accent_text } else { t.border_subtle };
    painter.rect_stroke(sheet, 6.0, Stroke::new(if selected || response.has_focus() { 2.0 } else { 1.0 }, outline), StrokeKind::Inside);
    let sheet_clip = sheet.shrink(8.0_f32.min(sheet.width() * 0.1));
    let paper = painter.with_clip_rect(sheet_clip.intersect(ui.clip_rect()));
    paint_paper_rules(&paper, sheet_clip, thumb.paper.as_deref(), t);
    if thumb.lines.is_empty() && thumb.strokes.is_empty() {
        let icon = Rect::from_center_size(sheet.center(), vec2(23.0, 23.0));
        icons::paint(&paper, icon, Icon::Page, readable_on(t.muted, paper_color, 3.0, t.is_dark()));
    } else {
        let content = sheet_clip.with_max_y(sheet_clip.max.y.min(menu_rect.min.y + 7.0));
        let paper = paper.with_clip_rect(content.intersect(paper.clip_rect()));
        paint_thumb_lines(&paper, content, thumb, paper_color, t);
        paint_thumb_strokes(&paper, content, thumb, luminance(paper_color) < 0.35);
    }
    if favourite && sheet.width() >= 60.0 {
        let mark = Rect::from_center_size(pos2(sheet.min.x + 14.0, sheet.max.y - 14.0), vec2(15.0, 15.0));
        painter.circle_filled(mark.center(), 10.0, paper_color);
        paint_star(&painter, mark, readable_on(t.accent_text, paper_color, 4.5, t.is_dark()), true);
    }
    let footer = rect.with_min_y(sheet.max.y + 7.0);
    let has_location = location.is_some_and(|location| !location.is_empty());
    let title_area = if has_location { footer.with_max_y(footer.max.y - 14.0) } else { footer };
    let height = label(&painter, title_area, title, (16.0, t.text, 2, Align2::CENTER_TOP));
    if let Some(location) = location.filter(|location| !location.is_empty()) {
        label(&painter, footer.with_min_y(footer.min.y + height + 1.0), location, (11.0, t.muted, 1, Align2::CENTER_TOP));
    }

    let menu_label = crate::i18n::format_message_id("ui.library.page_actions", &[("title", title)]);
    let menu = dots_button(ui, menu_rect, page_dots_id(page_dir), menu_label, t.text, t.row_hover, Some(t.editor));
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if hover && title_area.width() < ui.painter().layout_no_wrap(title.to_owned(), FontId::proportional(16.0), t.text).size().x {
        let _ = response.clone().on_hover_text(title);
    }
    if menu.clicked() || menu.secondary_clicked() || response.secondary_clicked() {
        Some(PageCardEvent::Menu(sheet))
    } else if response.clicked() {
        Some(PageCardEvent::Open)
    } else {
        None
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SidebarIcon {
    Icon(Icon),
    Notebook,
    Star,
}

pub(crate) fn paint_star(painter: &egui::Painter, rect: Rect, colour: Color32, filled: bool) {
    let radius = rect.width().min(rect.height()) * 0.44;
    let points: Vec<_> = (0..10)
        .map(|i| {
            let angle = i as f32 * std::f32::consts::TAU / 10.0 - std::f32::consts::FRAC_PI_2;
            let r = if i % 2 == 0 { radius } else { radius * 0.48 };
            rect.center() + vec2(angle.cos(), angle.sin()) * r
        })
        .collect();
    if filled {
        for i in 0..points.len() {
            painter.add(Shape::convex_polygon(vec![rect.center(), points[i], points[(i + 1) % points.len()]], colour, Stroke::NONE));
        }
    }
    painter.add(Shape::closed_line(points, Stroke::new(1.5, colour)));
}

pub(crate) fn sidebar_pill(
    ui: &mut Ui,
    row: (&Path, &str, usize),
    visual: SidebarIcon,
    layout: (bool, usize, Option<bool>),
    menu: Option<(NodeKind, usize)>,
    t: &Tokens,
    actions: &mut Vec<LibraryAction>,
) -> (bool, bool) {
    let ((key, title, count), (active, depth, disclosure)) = (row, layout);
    let (_, outer) = ui.allocate_space(vec2(ui.available_width().max(1.0), ROW_HEIGHT));
    let indent = (depth as f32 * 11.0).min(30.0).min(outer.width() * 0.14);
    let pill = outer.with_min_x(outer.min.x + indent);
    let disc_w = if disclosure.is_some() { 31.0_f32.min(pill.width() * 0.2) } else { 0.0 };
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
        painter.rect_filled(pill.shrink2(vec2(0.0, 2.0)), 16.0, if active { t.btn_primary_bg } else { t.row_hover });
    }
    let (fg, muted) = if active { (t.btn_primary_text, t.btn_primary_text) } else { (t.text, t.muted) };
    if resp.has_focus() {
        if disclosure.is_some() {
            ui.memory_mut(|memory| memory.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        }
        painter.rect_stroke(main.shrink(1.0), 7.0, Stroke::new(2.0, if active { t.btn_primary_text } else { t.accent_text }), StrokeKind::Inside);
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
            painter.rect_filled(rect.shrink(2.0), 8.0, if active { t.btn_primary_hover } else { t.row_hover });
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
    match visual {
        SidebarIcon::Icon(icon) => icons::paint(&painter, icon_rect, icon, fg),
        SidebarIcon::Star => paint_star(&painter, icon_rect, fg, false),
        SidebarIcon::Notebook => {
            let cover = icon_rect.shrink2(vec2(2.2, 1.5));
            let stroke = Stroke::new(1.4, fg);
            painter.rect_stroke(cover, 2.0, stroke, StrokeKind::Inside);
            painter.vline(cover.min.x + 3.5, cover.min.y + 0.5..=cover.max.y - 0.5, stroke);
        }
    }
    let mut text_area = main.with_min_x(icon_rect.max.x + 6.0).with_max_x(main.max.x - 5.0);
    if main.width() >= 76.0 {
        let count = count.to_string();
        let galley = painter.layout_no_wrap(count, FontId::proportional(13.0), muted);
        let x = main.max.x - 8.0 - galley.size().x;
        painter.galley(pos2(x, pill.center().y - galley.size().y * 0.5), galley, muted);
        text_area = text_area.with_max_x(x - 8.0);
    }
    label(&painter, text_area, title, (15.5, fg, 1, Align2::LEFT_CENTER));

    if let Some((kind, node_count)) = menu {
        let menu_rect = pill.with_min_x(main.max.x);
        let menu_label = format!("{title} — {}", crate::tl_id!("ui.more"));
        let dots = dots_button(
            ui,
            menu_rect,
            Id::unique(("library-node-menu", key)),
            menu_label,
            fg,
            if active { t.btn_primary_hover } else { t.row_hover },
            None,
        );
        egui::Popup::menu(&dots).show(|ui| node_menu_items(ui, kind, key, title, node_count, actions));
        resp.context_menu(|ui| node_menu_items(ui, kind, key, title, node_count, actions));
    }
    (resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(title).clicked(), toggle)
}

fn label(painter: &egui::Painter, rect: Rect, text: &str, (size, color, rows, align): (f32, Color32, usize, Align2)) -> f32 {
    if !rect.is_positive() {
        return 0.0;
    }
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), FontId::proportional(size), color, rect.width());
    job.wrap.max_rows = rows;
    job.halign = align.x();
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    let size = galley.size();
    let at = align.align_size_within_rect(size, rect).min - galley.rect.min.to_vec2();
    painter.with_clip_rect(rect.intersect(painter.clip_rect())).galley(at, galley, color);
    size.y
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
