//! Local notebook cover preferences and editor.
use super::LibraryGrid;
use crate::theme::{Tokens, readable_on};
use egui::{Align2, FontId, RichText, Sense, Ui, vec2};
use nocturne_model::NodeKind;
use nocturne_store::{Settings, tree::Node};
use std::path::{Path, PathBuf};

const KEY: &str = "library_covers";

#[derive(Clone, Debug, Default)]
pub(super) struct CoverEditor {
    path: PathBuf,
    key: String,
    title: String,
    symbol: String,
    plain: bool,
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
        self.cover_editor = Some(read(settings, &node.path, &node.info.id, &node.info.title));
    }

    pub(super) fn show_cover_editor(&mut self, ctx: &egui::Context, settings: &Settings) {
        let Some(editor) = self.cover_editor.as_mut() else { return };
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        egui::Window::new(crate::tl_id!("ui.cover.edit"))
            .id(egui::Id::unique("notebook-cover-editor"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(crate::tl_id!("ui.cover.title"));
                ui.add(egui::TextEdit::singleline(&mut editor.title).char_limit(80).desired_width(260.0));
                ui.checkbox(&mut editor.plain, crate::tl_id!("ui.cover.plain"));
                ui.label(crate::tl_id!("ui.cover.symbol"));
                ui.horizontal_wrapped(|ui| {
                    for (symbol, label) in [("", crate::tl_id!("ui.cover.none")), ("★", "★"), ("●", "●"), ("◆", "◆"), ("✿", "✿"), ("∑", "∑")]
                    {
                        ui.selectable_value(&mut editor.symbol, symbol.to_owned(), label);
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button(crate::tl_id!("ui.save")).clicked() {
                        save = true;
                    }
                    if ui.button(crate::tl_id!("ui.cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        if save {
            write(settings, editor);
            self.covers.insert(editor.path.clone(), editor.clone());
            open = false;
        }
        if !open || cancel {
            self.cover_editor = None;
        }
    }

    pub(super) fn notebook_cover(&mut self, ui: &mut Ui, node: &Node, settings: &Settings, t: &Tokens) {
        let cover = self.covers.entry(node.path.clone()).or_insert_with(|| read(settings, &node.path, &node.info.id, &node.info.title));
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().min(300.0), 116.0), Sense::hover());
        let fill = if cover.plain {
            t.editor
        } else {
            node.info.color.map_or(t.btn_primary_bg, |c| {
                let (r, g, b) = c.rgb(t.is_dark());
                egui::Color32::from_rgb(r, g, b)
            })
        };
        let ink = readable_on(t.strong, fill, 4.5, t.is_dark());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 9.0, fill);
        painter.rect_stroke(rect, 9.0, egui::Stroke::new(1.0, t.border_subtle), egui::StrokeKind::Inside);
        painter.line_segment([rect.left_top() + vec2(15.0, 0.0), rect.left_bottom() + vec2(15.0, 0.0)], egui::Stroke::new(1.0, ink));
        let initials: String = cover.title.split_whitespace().take(2).filter_map(|word| word.chars().next()).flat_map(char::to_uppercase).collect();
        let label = if cover.symbol.is_empty() { initials } else { cover.symbol.clone() };
        painter.text(rect.center_top() + vec2(6.0, 20.0), Align2::CENTER_TOP, label, FontId::proportional(27.0), ink);
        let label = if cover.title.trim().is_empty() { &node.info.title } else { &cover.title };
        let text_rect = rect.shrink2(vec2(24.0, 12.0)).with_min_y(rect.center().y + 6.0);
        ui.scope_builder(egui::UiBuilder::new().max_rect(text_rect), |ui| {
            ui.centered_and_justified(|ui| {
                ui.add(egui::Label::new(RichText::new(label).color(ink).strong()).truncate());
            });
        });
    }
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
