//! Logical selection and text snapshots for native keyboard bridges.

use super::{Dialog, NocturneApp, PlatformTextField};
use crate::pageedit::Caret;
use egui::text::{CCursor, CCursorRange};
use egui::{Context, Galley, Id, Pos2, TextEdit, Ui};
use std::path::PathBuf;
use std::sync::Arc;

/// Identifies the editor target that supplied a native text snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformTextTarget(Target);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Field { id: Id, owner: Option<PathBuf>, private: bool },
    Block { page: PathBuf, block: usize, cell: Option<(usize, usize)> },
}

impl PlatformTextTarget {
    /// egui fields consume queued edits during rendering, unlike the page editor.
    pub fn is_field(&self) -> bool {
        matches!(self.0, Target::Field { .. })
    }

    /// Private fields accept edit commands without exposing their contents to UIKit.
    pub fn is_private(&self) -> bool {
        matches!(self.0, Target::Field { private: true, .. })
    }
}

impl NocturneApp {
    /// The focused field or active page block, in logical character order.
    pub fn platform_text_document(&self, ctx: &Context, field: bool) -> Option<(PlatformTextTarget, PlatformTextField)> {
        if field {
            let id = ctx.memory(|m| m.focused())?;
            let target = self.platform_field_target(id);
            if target.is_private() {
                // A single placeholder is sufficient for UIKeyInput.hasText. Never read a
                // stored token, retain its length or offer its contents for text selection.
                let nonempty = TextEdit::load_state(ctx, id)
                    .and_then(|s| s.cursor.char_range())
                    .is_some_and(|r| r.primary.index.0 > 0 || r.secondary.index.0 > 0);
                let at = usize::from(nonempty);
                return Some((target, PlatformTextField { text: "•".repeat(at), selection: (at, at) }));
            }
            return Some((target, self.focused_text_field(ctx)?));
        }
        let target = self.platform_block_target()?;
        let caret = self.editor.as_ref()?.caret.as_ref()?;
        let (a, b) = caret.selection;
        Some((target, PlatformTextField { text: caret.text.clone(), selection: (a.min(b), a.max(b)) }))
    }

    /// Apply a selection only to the target and text represented by the native snapshot.
    /// The offsets are characters in `window`, beginning at character `window_start`.
    /// `document_chars` is the snapshot's length before any clipping.
    pub fn apply_platform_text_selection(
        &mut self,
        ctx: Option<&Context>,
        target: &PlatformTextTarget,
        window_start: usize,
        window: &str,
        document_chars: usize,
        selection: (usize, usize),
    ) -> bool {
        let (start, end) = selection;
        if start > end || end > window.chars().count() {
            return false;
        }
        let absolute = (window_start.saturating_add(end), window_start.saturating_add(start));
        match target.0 {
            Target::Field { id, private, .. } => {
                if private || self.platform_field_target(id) != *target {
                    return false;
                }
                let Some(ctx) = ctx.filter(|ctx| ctx.memory(|m| m.has_focus(id))) else { return false };
                let Some(field) = self.focused_text_field(ctx) else { return false };
                let Some(mut state) = TextEdit::load_state(ctx, id) else { return false };
                if !matches_window(&field.text, window_start, window, document_chars) {
                    return false;
                }
                state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(absolute.0), CCursor::new(absolute.1))));
                state.store(ctx, id);
                true
            }
            Target::Block { .. } => {
                if self.platform_block_target().as_ref() != Some(target) {
                    return false;
                }
                let Some(ed) = self.editor.as_mut() else { return false };
                let Some(caret) = ed.caret.as_mut() else { return false };
                if !matches_window(&caret.text, window_start, window, document_chars) {
                    return false;
                }
                caret.selection = absolute;
                caret.place = None;
                ed.across = None;
                ed.pending_format = None;
                ed.restore_format_selection = Some((caret.block, absolute.0, absolute.1));
                true
            }
        }
    }

    fn platform_field_target(&self, id: Id) -> PlatformTextTarget {
        // egui deliberately reuses the title and source IDs on every page. Bind
        // deferred keyboard edits to the page (or the concrete dialog item) too.
        let owner = match &self.dialog {
            Some(Dialog::Rename { path, .. }) => Some(path.clone()),
            Some(Dialog::Add { parent, .. }) => Some(parent.clone()),
            None if id == Id::unique(super::PAGE_TITLE_FIELD) || self.show_source => self.editor.as_ref().map(|ed| ed.dir.clone()),
            _ => None,
        };
        let private = matches!(self.dialog, Some(Dialog::CloudSync(_)))
            || matches!(self.dialog, Some(Dialog::MathOcrSetup(_))) && id == Id::unique("math-ocr-key");
        PlatformTextTarget(Target::Field { id, owner, private })
    }

    fn platform_block_target(&self) -> Option<PlatformTextTarget> {
        self.keyboard_caret_rect()?;
        let ed = self.editor.as_ref()?;
        let caret = ed.caret.as_ref()?;
        if ed.title_focused || caret.span.is_some() || ed.across.is_some_and(|span| !span.inside_one_block()) {
            return None;
        }
        Some(PlatformTextTarget(Target::Block { page: ed.dir.clone(), block: caret.block, cell: caret.cell }))
    }
}

fn matches_window(text: &str, start: usize, window: &str, document_chars: usize) -> bool {
    if text.chars().count() != document_chars {
        return false;
    }
    let mut chars = text.chars();
    if start > 0 && chars.nth(start - 1).is_none() {
        return false;
    }
    if window.is_empty() {
        return start == 0 && chars.next().is_none();
    }
    window.chars().all(|c| chars.next() == Some(c))
}

/// One visual row or directional run of the focused editor. Edges are in logical
/// character order and absolute egui points, including the final caret position.
pub struct PlatformTextRun {
    pub start: usize,
    pub x: Vec<f32>,
    pub top: f32,
    pub height: f32,
    pub rtl: bool,
}

enum Layout {
    Plain(Arc<Galley>),
    Bidi { drawn: Vec<crate::bidi::Drawn>, text: String, size: f32 },
}

/// A single frame's painted input, retained only until the native bridge reads it.
pub struct PlatformTextLayout {
    pass: u64,
    id: Id,
    block: Option<(usize, Option<(usize, usize)>)>,
    origin: Pos2,
    layout: Layout,
}

fn layout_key() -> Id {
    Id::unique("nocturne-native-text-layout")
}

fn record(ui: &Ui, id: Id, origin: Pos2, caret: Option<&Caret>, layout: impl FnOnce() -> Layout) {
    if ui.ctx().os() != egui::os::OperatingSystem::IOS || !ui.memory(|m| m.has_focus(id)) {
        return;
    }
    let block = caret.map(|c| (c.block, c.cell));
    let frame = PlatformTextLayout { pass: ui.ctx().cumulative_pass_nr(), id, block, origin, layout: layout() };
    ui.data_mut(|d| d.insert_temp(layout_key(), Some(Arc::new(frame))));
}

pub(crate) fn record_galley(ui: &Ui, out: &egui::text_edit::TextEditOutput, caret: Option<&Caret>) {
    record(ui, out.response.id, out.galley_pos, caret, || Layout::Plain(out.galley.clone()));
}

pub(crate) fn record_bidi(ui: &Ui, id: Id, origin: Pos2, drawn: Vec<crate::bidi::Drawn>, caret: &Caret, size: f32) {
    record(ui, id, origin, Some(caret), || Layout::Bidi { drawn, text: caret.text.clone(), size });
}

impl PlatformTextLayout {
    /// Consume the painted layout only if it still belongs to this editor and text.
    pub fn take(ctx: &Context, target: &PlatformTextTarget, text: &str) -> Option<Arc<Self>> {
        let frame = ctx.data_mut(|d| d.remove_temp::<Option<Arc<Self>>>(layout_key()))??;
        let same_target = match target.0 {
            Target::Field { id, private, .. } => !private && frame.block.is_none() && frame.id == id,
            Target::Block { block, cell, .. } => frame.block == Some((block, cell)),
        };
        let painted = match &frame.layout {
            Layout::Plain(galley) => galley.text(),
            Layout::Bidi { text, .. } => text.as_str(),
        };
        (same_target && painted == text && ctx.cumulative_pass_nr().saturating_sub(frame.pass) <= 1 && ctx.memory(|m| m.has_focus(frame.id)))
            .then_some(frame)
    }

    /// Extract only the character window retained by the keyboard. Use the already
    /// shaped glyphs, including wrap positions, line heights and directional runs.
    pub fn runs(&self, start: usize, count: usize) -> Vec<PlatformTextRun> {
        let end = start.saturating_add(count);
        let mut runs = Vec::new();
        match &self.layout {
            Layout::Plain(galley) => {
                let mut at = 0;
                for row in &galley.rows {
                    if at > end {
                        break;
                    }
                    let to = at + row.glyphs.len();
                    if to >= start {
                        let left = self.origin.x + row.pos.x;
                        let x = (start.saturating_sub(at)..=end.min(to) - at)
                            .map(|column| left + row.glyphs.get(column).map_or(row.size.x, |g| g.pos.x))
                            .collect();
                        runs.push(PlatformTextRun {
                            start: at.max(start) - start,
                            x,
                            top: self.origin.y + row.pos.y,
                            height: row.height(),
                            rtl: false,
                        });
                    }
                    at = to + usize::from(row.ends_with_newline);
                }
            }
            Layout::Bidi { drawn, text, size } => {
                // Visual order is not byte order. Binary searches avoid rescanning
                // the entire prefix for every run on a long mixed-script page.
                let bytes: Vec<_> = text.char_indices().map(|(i, _)| i).chain([text.len()]).skip(start).take(count.saturating_add(1)).collect();
                for run in drawn {
                    let (Some(first), Some(last)) = (bytes.first(), bytes.last()) else { break };
                    if run.text.end <= *first || run.text.start >= *last {
                        continue;
                    }
                    let Some(row) = run.galley.rows.first() else { continue };
                    let at = bytes.partition_point(|b| *b < run.text.start);
                    let to = bytes.partition_point(|b| *b < run.text.end).min(count);
                    let skip = text.get(run.text.start..*first).map_or(0, |s| s.chars().count());
                    let origin = self.origin + run.at;
                    let mut x: Vec<_> = row
                        .glyphs
                        .iter()
                        .filter(|g| g.advance_width > 0.0)
                        .map(|g| origin.x + g.pos.x - run.galley.rect.min.x)
                        .chain([origin.x + run.galley.rect.width()])
                        .collect();
                    if run.rtl {
                        x.reverse();
                    }
                    let edge = x.last().copied().unwrap_or(origin.x);
                    let edges = (0..=to.saturating_sub(at)).map(|i| x.get(skip + i).copied().unwrap_or(edge)).collect();
                    runs.push(PlatformTextRun { start: at, x: edges, top: origin.y, height: run.galley.rect.height().max(*size), rtl: run.rtl });
                }
            }
        }
        runs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_engine::Session;
    use nocturne_store::{NodeKind, Settings, ops, testing::TempDir};

    #[test]
    fn identical_titles_and_source_files_do_not_share_native_selections() {
        let temp = TempDir::new("native-field-owner");
        let root = temp.path().join("notes");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("welcome");
        let book = ops::create_notebook(&root, "Notes", None, &settings).expect("notebook");
        let pages = ["Spring", "Summer"].map(|season| {
            let section = ops::create_node(&book, season, NodeKind::Section, None, &settings).expect("section");
            let page = ops::create_node(&section, "Plan", NodeKind::Page, None, &settings).expect("page");
            std::fs::write(page.join("assets/plan.mmd"), "graph LR\nA-->B").expect("diagram");
            page
        });
        let mut app = NocturneApp::new(Session::new(&root, settings).expect("session"));
        let ctx = Context::default();
        for source in [false, true] {
            let name = "assets/plan.mmd";
            let id = if source { Id::unique(("code-text-edit", name)) } else { Id::unique(super::super::PAGE_TITLE_FIELD) };
            let [old, new] = pages.each_ref().map(|page| {
                app.open_page(page);
                app.set_show_source(source);
                if source {
                    app.code.picked = Some(name.to_string());
                    app.code.text = crate::codeview::read_for_view(&page.join(name)).0;
                }
                let mut output = ctx.run_ui(Default::default(), |ui| {
                    let mut text = if source { app.code.text.clone() } else { app.title_draft().expect("title").to_string() };
                    ui.add(TextEdit::singleline(&mut text).id(id)).request_focus();
                });
                output.textures_delta.clear();
                app.platform_text_document(&ctx, true).expect("focused field")
            });
            assert_eq!(old.1.text, new.1.text);
            assert_ne!(old.0, new.0);
            let len = new.1.text.chars().count();
            assert!(len > 0);
            assert!(!app.apply_platform_text_selection(Some(&ctx), &old.0, 0, &old.1.text, len, (0, 1)));
            assert!(app.apply_platform_text_selection(Some(&ctx), &new.0, 0, &new.1.text, len, (0, 1)));
        }
    }
}
