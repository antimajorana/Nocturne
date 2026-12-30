//! The anchored menu for a library page. The modal backdrop owns input outside the menu.

use super::{FAVOURITES_ROW, LibraryAction, LibraryGrid, LibraryOut, LibraryScope};
use crate::icons::{self, Icon};
use crate::library_thumbs::{CachedThumb, find_node, page_dots_id, paint_star, paint_thumb_lines, paint_thumb_strokes};
use crate::theme::{Tokens, mix, readable_on};
use egui::{
    Align2, Area, Color32, Context, FontId, Frame, Id, Modal, Order, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, UiKind, pos2, vec2,
};
use nocturne_engine::{Params, Session};
use std::path::{Path, PathBuf};

const ROW: f32 = 44.0;
const PAD: i8 = 7;
const GUTTER: f32 = 8.0;
const WIDTH: f32 = 250.0;
const MOVE_ROW: &str = "library-page-menu-move";

pub(super) struct PageMenu {
    pub path: PathBuf,
    pub anchor: Rect,
    focus_pending: bool,
    preview: bool,
}

#[derive(Clone, Copy)]
enum Choice {
    Move,
    Rename,
    Duplicate,
    Favourite,
    Delete,
}

impl LibraryGrid {
    pub(super) fn show_page_menu(&mut self, ctx: &Context, session: &mut Session, t: &Tokens, out: &mut LibraryOut) {
        let Some(menu) = self.page_menu.as_mut() else { return };
        let Some(node) = find_node(session.tree(), &menu.path) else {
            self.page_menu = None;
            return;
        };
        let path = menu.path.clone();
        let favourite = session.is_page_favourite(&path, &node.info.id);
        let thumb = menu.preview.then(|| self.thumbs.get_or_build(&path, &node.info.title).clone());
        let safe = ctx.content_rect().shrink(GUTTER);
        let width = WIDTH.min(safe.width().max(1.0));
        let menu_height = 5.0 * ROW + 2.0 * f32::from(PAD) + 18.0 + if thumb.is_some() { 150.0 } else { 0.0 };
        let height = menu_height.min(safe.height().max(1.0));
        let at = menu_origin(safe, menu.anchor, width, height);
        let area = Area::new(Id::unique("library-page-menu"))
            .kind(UiKind::Modal)
            .order(Order::Foreground)
            .fixed_pos(at)
            .default_size(vec2(width, height))
            .sense(Sense::hover())
            .constrain(false)
            .fade_in(false);
        let frame = Frame::popup(&ctx.global_style())
            .fill(t.editor)
            .stroke(Stroke::new(1.0, t.border_subtle))
            .inner_margin(egui::Margin::same(PAD))
            .corner_radius(14);
        let modal =
            Modal::new(Id::unique("library-page-menu")).area(area).frame(frame).backdrop_color(t.scrim.gamma_multiply(0.35)).show(ctx, |ui| {
                crate::ribbon::mark_popup_open(ui.ctx());
                let content_width = (width - 2.0 * (f32::from(PAD) + 1.0)).max(1.0);
                let content_height = (height - 2.0 * (f32::from(PAD) + 1.0)).max(1.0);
                ui.set_width(content_width);
                egui::ScrollArea::vertical()
                    .max_height(content_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if let Some(thumb) = &thumb {
                            preview_page(ui, thumb, &path, t);
                        }
                        menu_rows(ui, favourite, t)
                    })
                    .inner
            });
        if menu.focus_pending && ctx.read_response(Id::unique(MOVE_ROW)).is_some_and(|row| row.enabled()) {
            menu.focus_pending = false;
            ctx.memory_mut(|memory| memory.request_focus(Id::unique(MOVE_ROW)));
        }
        if modal.should_close() || modal.backdrop_response.secondary_clicked() || modal.inner.is_some() {
            self.page_menu = None;
            if matches!(modal.inner, None | Some(Choice::Favourite | Choice::Duplicate)) {
                self.restore_page_menu_focus = Some(page_dots_id(&path));
            }
            ctx.request_repaint();
        }
        match modal.inner {
            Some(Choice::Move) => out.move_page = Some(path),
            Some(Choice::Duplicate) => out.duplicate_page = Some(path),
            Some(Choice::Rename) => out.actions.push(LibraryAction::Rename { path, title: node.info.title.clone() }),
            Some(Choice::Delete) => out.actions.push(LibraryAction::Delete { path, title: node.info.title.clone(), count: node.count() }),
            Some(Choice::Favourite) => {
                let params = Params::from([("path".into(), path.to_string_lossy().into_owned()), ("enabled".into(), (!favourite).to_string())]);
                if let Err(error) = session.run("page.favourite", &params) {
                    out.notice = Some(crate::i18n::format_message_id("ui.could_not_complete_the_action_error", &[("error", &error.to_string())]));
                } else if favourite && matches!(self.scope, Some(LibraryScope::Favourites)) {
                    self.restore_page_menu_focus = Some(Id::unique(("library-pill", Path::new(FAVOURITES_ROW))));
                }
            }
            None => {}
        }
    }
}

impl PageMenu {
    pub(super) fn new(path: PathBuf, anchor: Rect, preview: bool) -> Self {
        Self { path, anchor, focus_pending: !preview, preview }
    }
}

fn preview_page(ui: &mut Ui, thumb: &CachedThumb, path: &Path, t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 142.0), Sense::hover());
    let paper = crate::theme::page_wash(t, thumb.page_colour);
    ui.painter().rect_filled(rect.shrink(5.0), 6.0, paper);
    let sheet = rect.shrink(11.0);
    let painter = ui.painter().with_clip_rect(sheet);
    if let Some(image) = &thumb.printout {
        let texture = ui.ctx().load_texture_cached(
            "library-preview-printout",
            Id::unique(("library-preview-printout", path)),
            image.clone(),
            egui::TextureOptions::LINEAR,
        );
        painter.image(texture.id(), sheet, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        paint_thumb_lines(&painter, sheet, thumb, paper, t);
    }
    paint_thumb_strokes(&painter, sheet, thumb, crate::theme::luminance(paper) < 0.35);
    ui.add_space(8.0);
}

fn menu_origin(safe: Rect, anchor: Rect, width: f32, height: f32) -> Pos2 {
    let x = if anchor.max.x + GUTTER + width <= safe.max.x {
        anchor.max.x + GUTTER
    } else if anchor.min.x - GUTTER - width >= safe.min.x {
        anchor.min.x - GUTTER - width
    } else {
        (anchor.max.x - width).clamp(safe.min.x, (safe.max.x - width).max(safe.min.x))
    };
    let y = if x < anchor.max.x && x + width > anchor.min.x {
        if anchor.max.y + GUTTER + height <= safe.max.y { anchor.max.y + GUTTER } else { anchor.min.y - GUTTER - height }
    } else {
        anchor.min.y
    };
    pos2(x.clamp(safe.min.x, (safe.max.x - width).max(safe.min.x)), y.clamp(safe.min.y, (safe.max.y - height).max(safe.min.y)))
}

fn menu_rows(ui: &mut Ui, favourite: bool, t: &Tokens) -> Option<Choice> {
    ui.spacing_mut().item_spacing.y = 0.0;
    let favourite_label = if favourite { crate::tl_id!("ui.library.remove_favourite") } else { crate::tl_id!("ui.library.add_favourite") };
    let choices = [
        (Choice::Favourite, favourite_label, None),
        (Choice::Move, crate::tl_id!("ui.page_move.title"), Some(Icon::Folder)),
        (Choice::Rename, crate::tl_id!("ui.rename"), Some(Icon::Pen)),
        (Choice::Duplicate, crate::tl_id!("ui.duplicate"), Some(Icon::PageStack)),
        (Choice::Delete, crate::tl_id!("ui.delete"), None),
    ];
    let mut result = None;
    for (choice, label, icon) in choices {
        if matches!(choice, Choice::Move | Choice::Delete) {
            let (rule, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
            ui.painter().hline(rule.min.x + 7.0..=rule.max.x - 7.0, rule.center().y, Stroke::new(1.0, t.border_subtle));
        }
        if menu_row(ui, choice, label, icon, favourite, t).clicked() {
            result = Some(choice);
        }
    }
    result
}

// i18n-ui-text: label
fn menu_row(ui: &mut Ui, choice: Choice, label: &str, icon: Option<Icon>, favourite: bool, t: &Tokens) -> Response {
    let (auto_id, rect) = ui.allocate_space(vec2(ui.available_width().max(1.0), ROW));
    let id = if matches!(choice, Choice::Move) { Id::unique(MOVE_ROW) } else { auto_id };
    let response = ui.interact(rect, id, Sense::click());
    let enabled = response.enabled();
    let name = label.to_owned();
    response.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &name));
    let painter = ui.painter_at(rect);
    let hovered = response.hovered() || response.is_pointer_button_down_on();
    let fill = if hovered {
        t.row_hover
    } else if matches!(choice, Choice::Move) {
        mix(t.editor, t.btn_primary_bg, 0.09)
    } else {
        t.editor
    };
    let ink = match choice {
        Choice::Move => readable_on(t.accent_text, fill, 4.5, t.is_dark()),
        Choice::Delete => readable_on(t.btn_danger_bg, fill, 4.5, t.is_dark()),
        _ => t.text,
    };
    painter.rect_filled(rect.shrink(1.0), 9.0, fill);
    if response.has_focus() {
        painter.rect_stroke(rect.shrink(1.0), 9.0, Stroke::new(2.0, ink), StrokeKind::Inside);
    }
    let icon_rect = Rect::from_center_size(pos2(rect.min.x + 21.0, rect.center().y), vec2(20.0, 20.0));
    if let Some(icon) = icon {
        icons::paint(&painter, icon_rect, icon, ink);
    } else if matches!(choice, Choice::Favourite) {
        paint_star(&painter, icon_rect, ink, favourite);
    } else {
        paint_trash(&painter, icon_rect.center(), ink);
    }
    let bounds = rect.with_min_x(rect.min.x + 42.0).with_max_x(rect.max.x - 7.0);
    if bounds.is_positive() {
        let mut job = egui::text::LayoutJob::simple(label.to_owned(), FontId::proportional(15.0), ink, bounds.width());
        job.wrap.max_rows = 2;
        let galley = painter.layout_job(job);
        let text_at = Align2::LEFT_CENTER.anchor_size(bounds.left_center(), galley.size()).min;
        painter.with_clip_rect(bounds.intersect(painter.clip_rect())).galley(text_at, galley, ink);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_trash(painter: &egui::Painter, c: Pos2, colour: Color32) {
    let stroke = Stroke::new(1.5, colour);
    painter.rect_stroke(Rect::from_min_max(c + vec2(-4.5, -2.0), c + vec2(4.5, 6.5)), 1.5, stroke, StrokeKind::Inside);
    painter.line_segment([c + vec2(-6.0, -3.0), c + vec2(6.0, -3.0)], stroke);
    painter.line_segment([c + vec2(-2.0, -6.0), c + vec2(2.0, -6.0)], stroke);
}
