//! Local notebook cover preferences and editor.
use super::LibraryGrid;
use crate::icons::{self, Icon};
use crate::modal::{self, ButtonKind};
use crate::theme::{Tokens, mix, readable_on};
use egui::{Align, Align2, FontId, Id, Layout, Rect, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, WidgetType, pos2, vec2};
use nocturne_model::NodeKind;
use nocturne_store::{Settings, tree::Node};
use std::path::{Path, PathBuf};

const KEY: &str = "library_covers";
const TARGET: f32 = 44.0;

#[derive(Clone, Debug, Default)]
pub(super) struct CoverEditor {
    path: PathBuf,
    key: String,
    title: String,
    symbol: String,
    plain: bool,
    focus_pending: bool,
}

fn read(settings: &Settings, path: &Path, id: &str, fallback: &str) -> CoverEditor {
    let all: serde_json::Value = settings.get(KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let key = if id.is_empty() { path.to_string_lossy().into_owned() } else { format!("id:{id}") };
    let value = all.get(&key).or_else(|| all.get(path.to_string_lossy().as_ref()));
    CoverEditor {
        path: path.to_path_buf(),
        key,
        title: value.and_then(|v| v.get("title")).and_then(|v| v.as_str()).unwrap_or(fallback).to_owned(),
        symbol: value.and_then(|v| v.get("symbol")).and_then(|v| v.as_str()).unwrap_or("").to_owned(),
        plain: value.and_then(|v| v.get("plain")).and_then(|v| v.as_bool()).unwrap_or(false),
        focus_pending: false,
    }
}

fn write(settings: &Settings, cover: &CoverEditor) {
    let mut all: serde_json::Map<String, serde_json::Value> = settings.get(KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    all.insert(cover.key.clone(), serde_json::json!({"title": cover.title, "symbol": cover.symbol, "plain": cover.plain}));
    if let Ok(value) = serde_json::to_string(&all) {
        let _ = settings.set(KEY, &value);
    }
}

pub(super) fn relocate(settings: &Settings, from: &Path, to: &Path) {
    let mut all: serde_json::Map<String, serde_json::Value> = settings.get(KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let moved: Vec<_> = all
        .keys()
        .filter_map(|key| {
            Path::new(key).strip_prefix(from).ok().map(|suffix| {
                let dest = if suffix.as_os_str().is_empty() { to.to_path_buf() } else { to.join(suffix) };
                (key.clone(), dest.to_string_lossy().into_owned())
            })
        })
        .collect();
    if moved.is_empty() {
        return;
    }
    for (old, new) in moved {
        if let Some(value) = all.remove(&old) {
            all.insert(new, value);
        }
    }
    if let Ok(value) = serde_json::to_string(&all) {
        let _ = settings.set(KEY, &value);
    }
}

impl LibraryGrid {
    /// Opens the cover editor for the notebook containing the selected scope.
    /// Returns false when no notebook is selected.
    pub fn edit_selected_cover(&mut self, tree: &[Node], settings: &Settings) -> bool {
        let Some(scope) = self.scope_node_path() else { return false };
        let Some(node) = tree.iter().find(|node| node.info.kind == NodeKind::Notebook && scope.starts_with(&node.path)) else { return false };
        self.open_cover_editor(node, settings);
        true
    }

    pub(super) fn open_cover_editor(&mut self, node: &Node, settings: &Settings) {
        let mut editor = read(settings, &node.path, &node.info.id, &node.info.title);
        editor.focus_pending = true;
        self.cover_editor = Some(editor);
    }

    pub(super) fn show_cover_editor(&mut self, ctx: &egui::Context, settings: &Settings, t: &Tokens) {
        let Some(editor) = self.cover_editor.as_mut() else { return };
        let mut save = false;
        let mut cancel = false;
        let result = modal::Modal::new("notebook-cover-editor", crate::tl_id!("ui.cover.edit")).width(366.0).show_with_footer(
            ctx,
            t,
            |ui| {
                crate::ribbon::mark_popup_open(ui.ctx());
                ui.spacing_mut().interact_size.y = TARGET;
                ui.label(crate::tl_id!("ui.cover.title"));
                let field =
                    egui::TextEdit::singleline(&mut editor.title).char_limit(80).desired_width(ui.available_width()).min_size(vec2(0.0, TARGET));
                let edit = ui.add(field);
                if editor.focus_pending && edit.enabled() && !ui.is_sizing_pass() {
                    editor.focus_pending = false;
                    edit.request_focus();
                }
                ui.checkbox(&mut editor.plain, crate::tl_id!("ui.cover.plain"));
                ui.label(crate::tl_id!("ui.cover.symbol"));
                ui.horizontal_wrapped(|ui| {
                    for (symbol, label) in [("", crate::tl_id!("ui.cover.none")), ("★", "★"), ("●", "●"), ("◆", "◆"), ("✿", "✿"), ("∑", "∑")]
                    {
                        if ui.add(egui::Button::selectable(editor.symbol == symbol, label).min_size(vec2(TARGET, TARGET))).clicked() {
                            editor.symbol = symbol.to_owned();
                        }
                    }
                });
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    cancel = modal::touch_button(ui, crate::tl_id!("ui.cancel"), ButtonKind::Secondary, true, t).clicked();
                    save = modal::touch_button(ui, crate::tl_id!("ui.save"), ButtonKind::Primary, true, t).clicked();
                });
            },
        );
        ctx.memory_mut(|memory| memory.set_modal_layer(result.modal_layer));
        if save {
            write(settings, editor);
            self.covers.insert(editor.path.clone(), editor.clone());
        }
        if result.closed || cancel || save {
            let path = editor.path.clone();
            self.cover_editor = None;
            if self.scope_node_path() == Some(path.as_path()) && self.search_query().trim().is_empty() {
                ctx.memory_mut(|memory| memory.request_focus(edit_button_id(&path)));
            }
            ctx.request_repaint();
        }
    }

    pub(super) fn notebook_cover(&mut self, ui: &mut Ui, node: &Node, settings: &Settings, t: &Tokens) {
        let cover = self.covers.entry(node.path.clone()).or_insert_with(|| read(settings, &node.path, &node.info.id, &node.info.title));
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().clamp(1.0, 382.0), 134.0), Sense::hover());
        let tint = node.info.color.map_or(t.notebook, |color| {
            let (r, g, b) = color.rgb(t.is_dark());
            egui::Color32::from_rgb(r, g, b)
        });
        let fill = if cover.plain { t.editor } else { mix(t.surface_elevated, tint, if t.is_dark() { 0.28 } else { 0.18 }) };
        let border = mix(fill, t.border, 0.47);
        let painter = ui.painter_at(rect);
        let radius = t.radius(10);
        let face = rect.with_max_y(rect.max.y - 5.0);
        let leaf = rect.shrink2(vec2(2.0, 0.0)).with_min_y(rect.min.y + 10.0);
        painter.rect(leaf, radius, t.editor, Stroke::new(1.0, border), StrokeKind::Inside);
        painter.rect(face, radius, fill, Stroke::new(1.0, border), StrokeKind::Inside);
        let seam = mix(fill, tint, if cover.plain { 0.0 } else { 0.31 });
        let spine = face.shrink(1.0).with_max_x(face.min.x + 11.0);
        let spine_radius = radius.saturating_sub(1);
        painter.rect_filled(spine, egui::CornerRadius { nw: spine_radius, sw: spine_radius, ne: 0, se: 0 }, seam);
        painter.vline(spine.max.x, face.min.y + 1.0..=face.max.y - 1.0, Stroke::new(1.0, border));

        let edit_rect = Rect::from_min_size(face.right_top() + vec2(-TARGET - 3.0, 3.0), vec2(TARGET, TARGET));
        let edit = ui.interact(edit_rect, edit_button_id(&node.path), Sense::click());
        let name = crate::tl_id!("ui.cover.edit");
        edit.widget_info(|| WidgetInfo::labeled(WidgetType::Button, edit.enabled(), name));
        let button = edit_rect.shrink(6.0);
        let button_bg = if edit.hovered() || edit.is_pointer_button_down_on() { mix(fill, tint, 0.24) } else { fill };
        let icon = Rect::from_center_size(button.center(), vec2(17.0, 17.0));
        let icon_ink = readable_on(t.muted, button_bg, 4.5, t.is_dark());
        painter.rect_filled(button, t.radius(8), button_bg);
        if edit.has_focus() {
            painter.rect_stroke(button, t.radius(8), Stroke::new(2.0, icon_ink), StrokeKind::Inside);
        }
        if edit.gained_focus() {
            edit.scroll_to_me(None);
        }
        icons::paint(&painter, icon, Icon::Pen, icon_ink);

        let title = if cover.title.trim().is_empty() { &node.info.title } else { &cover.title };
        let ink = readable_on(t.strong, fill, 4.5, t.is_dark());
        let text = face.with_min_x(spine.max.x + 12.0).with_max_x(edit_rect.min.x - 3.0);
        let font = FontId::new(if face.width() >= 280.0 { 28.0 } else { 24.0 }, crate::fonts::folio_title_family(ui.ctx()));
        let mut title_job = egui::text::LayoutJob::simple(title.to_owned(), font, ink, text.width().max(1.0));
        title_job.wrap.max_rows = 2;
        title_job.wrap.break_anywhere = true;
        let title_galley = ui.fonts_mut(|fonts| fonts.layout_job(title_job));
        let y = if cover.symbol.is_empty() { 27.0 } else { 41.0 };
        if !cover.symbol.is_empty() {
            painter.text(pos2(text.min.x, face.min.y + 16.0), Align2::LEFT_TOP, &cover.symbol, FontId::proportional(18.0), ink);
        }
        if text.is_positive() {
            let bounds = text.with_min_y(face.min.y + y).with_max_y(face.max.y - 6.0);
            let mut labels = ui.new_child(UiBuilder::new().max_rect(bounds).layout(Layout::top_down(Align::Min)));
            labels.set_clip_rect(bounds.intersect(ui.clip_rect()));
            labels.spacing_mut().item_spacing.y = 2.0;
            labels.add(egui::Label::new(title_galley).selectable(false)).on_hover_text(title);
            if title != &node.info.title {
                let colour = readable_on(t.muted, fill, 4.5, t.is_dark());
                labels.add(egui::Label::new(RichText::new(&node.info.title).size(12.0).color(colour)).truncate().selectable(false));
            }
        }
        if edit.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(name).clicked() {
            self.open_cover_editor(node, settings);
        }
    }
}

fn edit_button_id(path: &Path) -> Id {
    Id::unique(("library-cover-edit", path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::testing::TempDir;
    #[test]
    fn covers_are_local_per_notebook_and_survive_reload() {
        let tmp = TempDir::new("library-covers");
        let settings = Settings::at(tmp.path().join("settings.toml"));
        let path = tmp.path().join("one");
        let mut cover = read(&settings, &path, "", "Original");
        cover.title = "Calculus".into();
        cover.symbol = "∑".into();
        cover.plain = true;
        write(&settings, &cover);
        let restored = read(&Settings::at(tmp.path().join("settings.toml")), &path, "", "Original");
        assert_eq!((restored.title.as_str(), restored.symbol.as_str(), restored.plain), ("Calculus", "∑", true));
        assert_eq!(read(&settings, &tmp.path().join("two"), "", "Other").title, "Other");
        let destination = tmp.path().join("renamed");
        relocate(&settings, &path, &destination);
        assert_eq!(read(&settings, &destination, "", "Original").title, "Calculus");
        let mut stable = read(&settings, &path, "notebook-1", "Original");
        stable.title = "Stable".into();
        write(&settings, &stable);
        assert_eq!(read(&settings, &destination, "notebook-1", "Original").title, "Stable");
    }
}
