//! Interactive notebook rows and page previews.

use super::{CachedThumb, LibraryAction};
use crate::{
    icons::{self, Icon},
    theme::{Tokens, luminance, mix, readable_on},
};
use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use nocturne_ink::Rgb;
use nocturne_model::{NodeColor, NodeKind};
use std::path::Path;

const ROW_HEIGHT: f32 = 44.0;

pub(crate) fn dots_button(ui: &mut Ui, rect: Rect, id: Id, label: &str, fg: Color32, hover: Color32) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, resp.enabled(), label));
    let painter = ui.painter_at(rect);
    let capsule = Rect::from_center_size(rect.center(), vec2(rect.width().min(32.0), rect.height().min(28.0)));
    if resp.hovered() || resp.is_pointer_button_down_on() {
        painter.rect_filled(capsule, 8.0, hover);
    }
    for dx in [-5.0, 0.0, 5.0] {
        painter.circle_filled(rect.center() + vec2(dx, 0.0), 1.4, fg);
    }
    if resp.has_focus() {
        painter.rect_stroke(capsule, 8.0, Stroke::new(2.0, fg), StrokeKind::Inside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label)
}

pub(crate) fn node_menu_items(
    ui: &mut Ui,
    kind: NodeKind,
    path: &Path,
    title: &str,
    count: usize,
    colour: Option<NodeColor>,
    actions: &mut Vec<LibraryAction>,
) {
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
    if kind == NodeKind::Notebook && ui.button(crate::tl_id!("ui.cover.edit")).clicked() {
        ui.ctx().data_mut(|data| data.insert_temp(Id::unique("library-edit-cover"), (path.to_path_buf(), title.to_owned())));
        ui.close();
    }
    ui.menu_button(crate::tl_id!("ui.colour"), |ui| {
        ui.spacing_mut().interact_size.y = ROW_HEIGHT;
        egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 48.0).max(ROW_HEIGHT)).show(ui, |ui| {
            for value in std::iter::once(None).chain(NodeColor::ALL.into_iter().map(Some)) {
                let label = value.map_or(crate::tl_id!("ui.no_colour"), |c| crate::tl!(c.label()));
                if ui.selectable_label(value == colour, label).clicked() {
                    actions.push(LibraryAction::SetColor { path: path.to_path_buf(), color: value });
                    ui.close();
                }
            }
        });
    });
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
    Preview(Rect),
    Rename,
    Select,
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
    (t, selected, selecting): (&Tokens, bool, bool),
    drag_paths: Vec<std::path::PathBuf>,
) -> Option<PageCardEvent> {
    let ((page_dir, title, location, favourite), (size, preview_height)) = (meta, geom);
    let (_, rect) = ui.allocate_space(size);
    let preview = rect.with_max_y(rect.min.y + preview_height);
    let footer = rect.with_min_y(preview.max.y);
    let menu_width = ROW_HEIGHT.min(rect.width());
    let menu_rect = Rect::from_min_size(pos2(footer.max.x - menu_width, footer.min.y), vec2(menu_width, ROW_HEIGHT));
    let response = ui.interact(rect, Id::unique(("library-page-card", page_dir)), Sense::click_and_drag());
    response.dnd_set_drag_payload(drag_paths);
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, response.enabled(), selected, title));
    let painter = ui.painter_at(rect);
    let hover = response.hovered() && !ui.rect_contains_pointer(menu_rect);
    let preview_bg = if hover || response.is_pointer_button_down_on() { mix(t.editor, t.sidebar, 0.92) } else { mix(t.editor, t.sidebar, 0.58) };
    painter.rect_filled(preview, 12.0, preview_bg);
    if selected || response.has_focus() {
        painter.rect_stroke(preview, 12.0, Stroke::new(2.0, t.accent_text), StrokeKind::Inside);
    }

    let inset = 11.0_f32.min(preview.width() * 0.12);
    let page_height = (preview.height() - 2.0 * inset).max(1.0);
    let page_width = (page_height * 0.76).min((preview.width() - 2.0 * inset).max(1.0));
    let sheet = Rect::from_center_size(preview.center(), vec2(page_width, page_height));
    let paper_color = crate::theme::page_wash(t, thumb.page_colour);
    painter.rect_filled(sheet.translate(vec2(0.0, 2.0)), 4.0, mix(preview_bg, t.border_subtle, 0.45));
    painter.rect_filled(sheet, 4.0, paper_color);
    painter.rect_stroke(sheet, 4.0, Stroke::new(1.0, mix(preview_bg, t.border_subtle, 0.56)), StrokeKind::Inside);
    let sheet_clip = sheet.shrink(6.0_f32.min(sheet.width() * 0.1));
    let paper = painter.with_clip_rect(sheet_clip.intersect(ui.clip_rect()));
    paint_paper_rules(&paper, sheet_clip, thumb.paper.as_deref(), t);
    if let Some(image) = &thumb.printout {
        let texture = ui.ctx().load_texture_cached(
            "library-printout",
            Id::unique(("library-printout", page_dir, thumb.image_revision)),
            image.clone(),
            egui::TextureOptions::LINEAR,
        );
        paper.image(texture.id(), sheet_clip, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        paint_thumb_strokes(&paper, sheet_clip, thumb, luminance(paper_color) < 0.35);
    } else if thumb.lines.is_empty() && thumb.strokes.is_empty() {
        let icon = Rect::from_center_size(sheet.center(), vec2(23.0, 23.0));
        icons::paint(&paper, icon, Icon::Page, readable_on(t.muted, paper_color, 3.0, t.is_dark()));
    } else {
        paint_thumb_lines(&paper, sheet_clip, thumb, paper_color, t);
        paint_thumb_strokes(&paper, sheet_clip, thumb, luminance(paper_color) < 0.35);
    }
    if favourite && preview.width() >= 60.0 {
        let mark = Rect::from_center_size(pos2(preview.min.x + 14.0, preview.min.y + 14.0), vec2(15.0, 15.0));
        painter.circle_filled(mark.center(), 10.0, preview_bg);
        paint_star(&painter, mark, readable_on(t.accent_text, preview_bg, 4.5, t.is_dark()), true);
    }

    let title_area = footer.with_min_x(footer.min.x + 2.0).with_max_x(menu_rect.min.x).with_min_y(footer.min.y + 9.0);
    let height = label(&painter, title_area, title, (15.0, t.text, 2, Align2::LEFT_TOP));
    if let Some(location) = location.filter(|location| !location.is_empty()) {
        label(&painter, title_area.with_min_y(title_area.min.y + height + 1.0), location, (11.5, t.muted, 1, Align2::LEFT_TOP));
    }

    let menu_label = crate::i18n::format_message_id("ui.library.page_actions", &[("title", title)]);
    let menu = dots_button(ui, menu_rect, page_dots_id(page_dir), &menu_label, t.muted, t.row_hover);
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if hover && title_area.width() < ui.painter().layout_no_wrap(title.to_owned(), FontId::proportional(15.0), t.text).size().x {
        let _ = response.clone().on_hover_text(title);
    }
    if selecting && response.clicked() {
        Some(PageCardEvent::Select)
    } else if response.double_clicked() && response.interact_pointer_pos().is_some_and(|p| title_area.contains(p)) {
        Some(PageCardEvent::Rename)
    } else if response.long_touched() {
        Some(PageCardEvent::Preview(preview))
    } else if menu.clicked() || menu.secondary_clicked() {
        Some(PageCardEvent::Menu(menu_rect))
    } else if response.secondary_clicked() {
        // Anchor to the actual right-click. On narrow screens the footer menu
        // can flip upward and put Duplicate directly beneath the pointer.
        let pointer = response.interact_pointer_pos().or_else(|| ui.ctx().pointer_latest_pos()).unwrap_or(preview.center());
        Some(PageCardEvent::Menu(Rect::from_center_size(pointer, vec2(2.0, 2.0))))
    } else if response.clicked() && response.interact_pointer_pos().is_none_or(|p| !title_area.contains(p)) {
        Some(PageCardEvent::Open)
    } else {
        None
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SidebarIcon {
    Icon(Icon),
    Notebook(Option<Color32>),
    Coloured(Icon, Option<Color32>),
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
    row: (&Path, &str, Option<usize>),
    visual: SidebarIcon,
    layout: (bool, usize, Option<bool>),
    menu: Option<(NodeKind, usize, Option<NodeColor>)>,
    t: &Tokens,
    actions: &mut Vec<LibraryAction>,
) -> (bool, bool) {
    let ((key, title, count), (active, depth, disclosure)) = (row, layout);
    let (_, outer) = ui.allocate_space(vec2(ui.available_width().max(1.0), ROW_HEIGHT));
    let indent = (depth as f32 * 15.0).min(38.0).min(outer.width() * 0.18);
    let content = outer.with_min_x(outer.min.x + indent);
    let disc_w = if menu.is_some() { ROW_HEIGHT.min(content.width() * 0.32) } else { 0.0 };
    let menu_w = if menu.is_some() { ROW_HEIGHT.min(content.width() * 0.25) } else { 0.0 };
    let main = content.with_min_x(content.min.x + if disclosure.is_some() { disc_w } else { 0.0 }).with_max_x(content.max.x - menu_w);
    let resp = ui.interact(main, Id::unique(("library-pill", key)), Sense::click());
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    let enabled = resp.enabled();
    let name = count.map_or_else(|| title.to_owned(), |count| format!("{title} ({count})"));
    resp.widget_info(move || egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, &name));
    if menu.is_some_and(|(kind, _, _)| kind == NodeKind::Section)
        && let Some(paths) = resp.dnd_release_payload::<Vec<std::path::PathBuf>>()
    {
        ui.ctx().data_mut(|d| d.insert_temp(Id::unique("library-page-drop"), (paths.as_ref().clone(), key.to_path_buf())));
    }
    let hover = resp.hovered() || resp.is_pointer_button_down_on();
    let painter = ui.painter_at(outer);
    if active || hover {
        let fill = if active { if hover { t.btn_primary_hover } else { t.btn_primary_bg } } else { t.row_hover };
        painter.rect_filled(outer.shrink2(vec2(0.0, 3.0)), 9.0, fill);
    }
    let fg = if active { t.btn_primary_text } else { t.text };
    if resp.has_focus() {
        if disclosure.is_some() {
            ui.memory_mut(|memory| memory.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        }
        painter.rect_stroke(main.shrink(1.0), 7.0, Stroke::new(2.0, if active { t.btn_primary_text } else { t.accent_text }), StrokeKind::Inside);
    }

    let rect = content.with_max_x(main.min.x);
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

    let icon_rect = Rect::from_center_size(pos2(content.min.x + disc_w + 16.0, outer.center().y), vec2(18.0, 18.0));
    match visual {
        SidebarIcon::Icon(icon) => icons::paint(&painter, icon_rect, icon, fg),
        SidebarIcon::Star => paint_star(&painter, icon_rect, fg, false),
        SidebarIcon::Coloured(icon, colour) => {
            let background = if active { t.btn_primary_bg } else { t.sidebar };
            let ink = if active { fg } else { colour.map_or(fg, |c| readable_on(c, background, 3.0, t.is_dark())) };
            icons::paint(&painter, icon_rect, icon, ink);
        }
        SidebarIcon::Notebook(colour) => {
            let cover = icon_rect.shrink2(vec2(2.2, 1.5));
            let background = if active { t.btn_primary_bg } else { t.sidebar };
            let ink = if active { fg } else { colour.map_or(fg, |c| readable_on(c, background, 3.0, t.is_dark())) };
            let stroke = Stroke::new(1.4, ink);
            painter.rect_filled(cover, 2.0, mix(background, ink, 0.15));
            painter.rect_stroke(cover, 2.0, stroke, StrokeKind::Inside);
            painter.vline(cover.min.x + 3.5, cover.min.y + 0.5..=cover.max.y - 0.5, stroke);
            painter.line_segment([cover.center() + vec2(0.0, -2.0), cover.center() + vec2(3.0, -2.0)], stroke);
        }
    }
    let text_area = main.with_min_x(icon_rect.max.x + 7.0).with_max_x(main.max.x - 3.0);
    label(&painter, text_area, title, (15.0, fg, 1, Align2::LEFT_CENTER));

    if let Some((kind, node_count, colour)) = menu {
        let menu_rect = outer.with_min_x(main.max.x);
        let menu_label = format!("{title} — {}", crate::tl_id!("ui.more"));
        let dots = dots_button(
            ui,
            menu_rect,
            Id::unique(("library-node-menu", key)),
            &menu_label,
            fg,
            if active { t.btn_primary_hover } else { t.row_hover },
        );
        egui::Popup::menu(&dots).show(|ui| node_menu_items(ui, kind, key, title, node_count, colour, actions));
        resp.context_menu(|ui| node_menu_items(ui, kind, key, title, node_count, colour, actions));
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
pub(crate) fn paint_thumb_lines(painter: &egui::Painter, clip: Rect, thumb: &CachedThumb, paper: Color32, t: &Tokens) {
    let strong = readable_on(t.text, paper, 4.5, t.is_dark());
    let muted = readable_on(t.muted, paper, 4.5, t.is_dark());
    let (mut y, body_col) = (clip.min.y + 4.0, if thumb.strokes.is_empty() { strong } else { muted });
    for line in thumb.lines.iter().take(6) {
        if y + 11.0 > clip.max.y {
            break;
        }
        let col = if line.heading { strong } else { body_col };
        let width = (clip.width() - 8.0).max(1.0);
        let mut job = egui::text::LayoutJob::simple(line.text.clone(), FontId::proportional(if line.heading { 10.5 } else { 9.2 }), col, width);
        job.wrap.max_rows = 2;
        let galley = painter.layout_job(job);
        let height = galley.size().y;
        if y + height > clip.max.y {
            break;
        }
        painter.galley(pos2(clip.min.x + 4.0, y), galley, col);
        y += height + 1.0;
    }
}
pub(crate) fn paint_thumb_strokes(painter: &egui::Painter, clip: Rect, thumb: &CachedThumb, dark_page: bool) {
    if thumb.strokes.is_empty() {
        return;
    }
    let fit_w = clip.width().min(clip.height() * thumb.aspect);
    let canvas = Rect::from_center_size(clip.center(), vec2(fit_w.max(1.0), (fit_w / thumb.aspect).min(clip.height()).max(1.0)));
    for stroke in &thumb.strokes {
        let Rgb(r, g, b) = crate::inkpad::shown_colour(stroke.colour, dark_page);
        let col = Color32::from_rgb(r, g, b).gamma_multiply((if stroke.highlighter { 0.42 } else { 1.0 }) * stroke.opacity);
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
