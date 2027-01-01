//! Notebook dialogs for backlinks and display equation references.

use super::{Dialog, NocturneApp, Output, Params, Session, pageedit, params, path_str};
use egui::{Context, ScrollArea, Ui};
use nocturne_formats::{Block, Span, boxes, equations};
use nocturne_store::{links, page};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub(super) enum Picker {
    Backlinks(Vec<Value>),
    Equations { rows: Vec<Value>, source: PathBuf, insert: InsertAt },
}

#[derive(Clone, Copy)]
pub(super) enum InsertAt {
    Inline { block: usize, range: (usize, usize) },
    Paragraph(usize),
}

fn number_text(number: u64) -> String {
    crate::i18n::format_message_id("ui.equation_reference_number", &[("number", &number.to_string())])
}

/// External targets are resolved when the source opens, its references change, and periodically
/// on repaints. Local targets use live blocks so inserting an equation above one updates references
/// immediately, including while editing a page that has not been saved yet.
#[derive(Default)]
pub(super) struct ReferenceLabels {
    numbers: BTreeMap<String, usize>,
    local: Vec<(String, String)>,
    signature: BTreeSet<String>,
    checked_at: f64,
    check_external: bool,
}

impl ReferenceLabels {
    pub(super) fn record(&mut self, ui: &Ui, session: &Session, source: &Path, blocks: &[Block]) {
        let signature: BTreeSet<String> = blocks
            .iter()
            .filter_map(pageedit::spans_of)
            .flatten()
            .filter_map(|span| span.link.as_ref().filter(|href| equations::has_default_caption(href, &span.text)))
            .cloned()
            .collect();
        let time = ui.input(|input| input.time);
        if signature != self.signature || (self.check_external && time - self.checked_at >= 2.0) {
            self.signature = signature;
            self.checked_at = time;
            self.check_external = false;
            self.numbers.clear();
            self.local.clear();
            let roots = std::iter::once(session.root().to_path_buf()).chain(session.opened_elsewhere().iter().cloned()).collect::<Vec<_>>();
            let mut external = BTreeMap::<PathBuf, Vec<Block>>::new();
            for uri in &self.signature {
                let Some(label) = equations::fragment(uri) else { continue };
                let links::Link::Node(target) = links::resolve_in(&roots, source, uri) else {
                    self.check_external = true;
                    continue;
                };
                if target == source {
                    self.local.push((uri.clone(), label.to_owned()));
                } else {
                    self.check_external = true;
                    let formula_blocks = external
                        .entry(target.clone())
                        .or_insert_with(|| page::load_page(&target).map_or_else(|_| Vec::new(), |page| boxes::read(page.format, &page.body).0));
                    if let Some(number) = equation_number(formula_blocks, label) {
                        self.numbers.insert(uri.clone(), number);
                    }
                }
            }
        }
        let mut captions = BTreeMap::new();
        for (uri, number) in &self.numbers {
            captions.insert(uri.clone(), number_text(*number as u64));
        }
        for (uri, label) in &self.local {
            if let Some(number) = equation_number(blocks, label) {
                captions.insert(uri.clone(), number_text(number as u64));
            }
        }
        crate::preview::record_reference_captions(ui, captions);
    }
}

fn equation_number(blocks: &[Block], label: &str) -> Option<usize> {
    let block = equations::locate(blocks, label)?;
    Some(blocks[..=block].iter().filter(|block| matches!(block, Block::MathBlock(_))).count())
}

impl NocturneApp {
    pub(super) fn open_backlinks(&mut self) {
        let Some(dir) = self.editor.as_ref().map(|ed| ed.dir.clone()) else { return };
        self.save_now();
        if let Some(Output::Json(Value::Array(rows))) = self.run("page.backlinks", &params(&[("path", &path_str(&dir))])) {
            self.dialog = Some(Dialog::PageLinks(Picker::Backlinks(rows)));
        }
    }

    pub(super) fn open_equation_references(&mut self) {
        let Some(ed) = self.editor.as_ref().filter(|ed| ed.writable && !self.show_source) else {
            self.say(crate::tl_id!("ui.equation_reference_select_text"));
            return;
        };
        let source = ed.dir.clone();
        let fallback = ed.caret.as_ref().map_or(ed.blocks.len(), |caret| caret.block.saturating_add(1));
        let insert = ed
            .caret
            .as_ref()
            .filter(|_| !ed.title_focused && ed.across.is_none_or(|across| across.inside_one_block()))
            .and_then(|caret| {
                let spans = match ed.blocks.get(caret.block)? {
                    Block::Heading { spans, .. } | Block::Paragraph(spans) | Block::Item { spans, .. } | Block::Quote(spans) => spans,
                    _ => return None,
                };
                if spans.iter().any(|span| span.math || span.image.is_some()) {
                    return None;
                }
                let (a, b) = caret.selection;
                let range = super::pageedit::link_at(&caret.text, a.min(b), a.max(b)).map_or((a.min(b), a.max(b)), |(start, end, _, _)| (start, end));
                Some(InsertAt::Inline { block: caret.block, range })
            })
            .unwrap_or(InsertAt::Paragraph(fallback));
        self.save_now();
        if let Some(Output::Json(Value::Array(rows))) = self.run("page.equations", &Params::new()) {
            self.dialog = Some(Dialog::PageLinks(Picker::Equations { rows, source, insert }));
        }
    }

    pub(super) fn show_page_links(&mut self, ctx: &Context, picker: &Picker) -> bool {
        let (rows, title, empty) = match picker {
            Picker::Backlinks(rows) => (rows, crate::tl_id!("ui.backlinks"), crate::tl_id!("ui.no_backlinks")),
            Picker::Equations { rows, .. } => {
                (rows, crate::tl_id!("ui.insert_equation_reference"), crate::tl_id!("ui.no_equations_in_open_notebooks"))
            }
        };
        let response = crate::modal::Modal::new("notebook-page-links", title).width(500.0).show(ctx, &self.tokens, |ui| {
            let mut selected = None;
            if rows.is_empty() {
                ui.label(empty);
            }
            ScrollArea::vertical().max_height(ui.ctx().content_rect().height() * 0.45).show(ui, |ui| {
                for (i, row) in rows.iter().enumerate() {
                    let Some(title) = row["title"].as_str() else { continue };
                    let label = if let (Some(number), Some(tex)) = (row["number"].as_u64(), row["tex"].as_str()) {
                        format!("{title}\n{} · {tex}", number_text(number))
                    } else {
                        title.to_owned()
                    };
                    if ui.add_sized([ui.available_width(), 44.0], egui::Button::new(label).wrap()).clicked() {
                        selected = Some(i);
                    }
                }
            });
            selected
        });
        if let Some(row) = response.inner.and_then(|selected| rows.get(selected))
            && let Some(path) = row["path"].as_str()
        {
            match picker {
                Picker::Backlinks(_) => self.open_path(path),
                Picker::Equations { source, insert, .. } => {
                    let Some(key) = row["key"].as_str() else { return false };
                    self.insert_equation_reference(path, key, source, *insert);
                }
            }
            return false;
        }
        !response.closed
    }

    pub(super) fn insert_equation_reference(&mut self, path: &str, key: &str, source: &Path, insert: InsertAt) {
        let current = self.editor.as_ref().is_some_and(|ed| {
            ed.dir == source
                && ed.writable
                && match insert {
                    InsertAt::Inline { block, .. } => ed.caret.as_ref().is_some_and(|c| c.block == block && c.cell.is_none()),
                    InsertAt::Paragraph(_) => true,
                }
        });
        if !current {
            self.say(crate::tl_id!("ui.the_line_changed_put_the_link_in_again"));
            return;
        }
        let Some(Output::Json(link)) = self.run("page.equation_reference", &params(&[("path", path), ("key", key)])) else { return };
        let (Some(uri), Some(number)) = (link["uri"].as_str(), link["number"].as_u64()) else { return };
        if link["added"].as_bool() == Some(true) {
            let dir = Path::new(path);
            self.library_grid.invalidate_page(dir);
            self.recovery.mark_sync_pending(&self.session.settings);
            if let Some(ed) = self.editor.as_mut().filter(|ed| ed.dir == dir)
                && let (Some(index), Some(label)) = (link["block"].as_u64().and_then(|n| usize::try_from(n).ok()), link["label"].as_str())
                && let Some(Block::MathBlock(tex)) = ed.blocks.get_mut(index)
            {
                *tex = equations::with_label(tex, label);
                ed.rebuild_body();
            }
        }
        let text = number_text(number);
        let uri = equations::with_default_caption(uri, &text);
        match insert {
            InsertAt::Inline { block, range } => {
                let markup = super::pageedit::link_markup(&text, &uri);
                self.replace_in_caret_line(block, None, range, &markup);
            }
            InsertAt::Paragraph(at) => {
                let Some(ed) = self.editor.as_mut() else { return };
                let at = at.min(ed.blocks.len());
                Self::remember_step(ed);
                ed.blocks.insert(at, Block::Paragraph(vec![Span { text, link: Some(uri), ..Default::default() }]));
                let marks = ed.blocks_inserted(at, 1);
                ed.rebuild_body();
                Self::mark_dirty_from_blocks(ed);
                Self::remember_edit(ed);
                self.save_block_marks(marks);
            }
        }
        if let Some(ed) = self.editor.as_mut() {
            ed.caret = None;
            ed.across = None;
        }
    }

    /// Schedules the scroll inside the page's actual body layout once the target is painted.
    pub(super) fn jump_to_equation(&mut self, ctx: &Context, dir: &Path, label: &str) {
        let Some(ed) = self.editor.as_mut().filter(|ed| ed.dir == dir) else { return };
        if let Some(block) = equations::locate(&ed.blocks, label) {
            ed.caret = None;
            ed.across = None;
            ctx.data_mut(|data| data.insert_temp(crate::preview::equation_jump_id(), (dir.to_path_buf(), block)));
            ctx.request_repaint();
        } else {
            self.complain(crate::tl_id!("ui.equation_reference_missing"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{Settings, testing::TempDir};

    #[test]
    fn inserted_reference_opens_target_equation_and_backlinks_return_to_the_source() {
        let temp = TempDir::new("equation-reference-workflow");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy setting");
        let mut session = super::super::Session::new(&temp.path().join("notebooks"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample notebook");
        let source = sample.md_page;
        let target = sample.html_page;
        page::save_body(&source, "See ").expect("source");
        page::save_body(&target, "<p class=\"math\">x=1</p>\n").expect("equation");
        let mut app = NocturneApp::new(session);
        app.open_path(&path_str(&source));

        app.open_equation_references();
        let Some(Dialog::PageLinks(Picker::Equations { rows, source, insert })) = app.dialog.take() else {
            panic!("expected equation picker");
        };
        let row = rows.iter().find(|row| row["tex"] == "x=1").expect("target equation");
        app.insert_equation_reference(row["path"].as_str().expect("target page"), row["key"].as_str().expect("key"), &source, insert);
        let contains_reference = |span: &Span| span.link.as_deref().is_some_and(|href| equations::fragment(href).is_some());
        let ed = app.editor.as_ref().expect("editor");
        let Some(Block::Paragraph(spans)) = ed.blocks.last() else { panic!("expected source paragraph") };
        let href = spans.iter().find(|span| contains_reference(span)).and_then(|span| span.link.clone()).expect("inserted live link");

        app.save_now();
        let before_renumbering = page::load_page(&source).expect("saved source").body;
        let saved_target = page::load_page(&target).expect("labelled target");
        let (mut target_blocks, arrangement) = boxes::read(saved_target.format, &saved_target.body);
        assert!(arrangement.is_none());
        target_blocks.insert(0, Block::MathBlock("x=0".into()));
        page::save_body(&target, &boxes::write(saved_target.format, &target_blocks, None)).expect("renumbered target");

        let ctx = Context::default();
        let mut labels = ReferenceLabels::default();
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            let blocks = &app.editor.as_ref().expect("source editor").blocks;
            labels.record(ui, &app.session, &source, blocks);
            let block = blocks.last().expect("source reference paragraph");
            let displayed = crate::preview::project_reference_block(ui, block);
            let span = &pageedit::spans_of(&displayed).expect("displayed reference")[0];
            assert_eq!(span.text, number_text(2));
            assert_eq!(pageedit::spans_of(block).expect("stored reference")[0].text, number_text(1));

            let custom = Block::Paragraph(vec![Span { text: "My result".into(), link: Some(href.clone()), ..Default::default() }]);
            assert_eq!(crate::preview::project_reference_block(ui, &custom).as_ref(), &custom);
        });
        frame.textures_delta.clear();

        app.follow_link(&ctx, &href);
        assert_eq!(app.editor.as_ref().expect("equation page").dir, target);
        assert_eq!(ctx.data(|data| data.get_temp::<(PathBuf, usize)>(crate::preview::equation_jump_id())), Some((target, 1)),);

        app.open_backlinks();
        let Some(Dialog::PageLinks(Picker::Backlinks(rows))) = app.dialog.take() else { panic!("expected backlinks") };
        assert_eq!(rows.len(), 1);
        assert_eq!(Path::new(rows[0]["path"].as_str().expect("source path")), source);
        let source_page = page::load_page(&source).expect("saved on navigation");
        assert_eq!(source_page.body, before_renumbering);
        assert_eq!(boxes::read(source_page.format, &source_page.body).0.len(), 2);
    }
}
