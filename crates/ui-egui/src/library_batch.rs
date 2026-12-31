//! Execute a library selection with the same move, copy and recycle commands
//! as a single page. A selected subpage travels with its selected ancestor.
use super::*;

pub(super) enum Operation<'a> {
    Move(&'a Path),
    Duplicate,
    Recycle,
}

impl NocturneApp {
    fn page_roots(&self, mut pages: Vec<PathBuf>) -> Option<Vec<PathBuf>> {
        pages.sort();
        pages.dedup();
        let mut roots: Vec<PathBuf> = Vec::new();
        for path in pages {
            let item = crate::library_thumbs::find_node(self.session.tree(), &path)?;
            if item.info.kind != NodeKind::Page || !nocturne_store::tree::read_node(&path).is_some_and(|node| node.kind == NodeKind::Page) {
                return None;
            }
            if !roots.last().is_some_and(|parent| path.starts_with(parent)) {
                roots.push(path);
            }
        }
        Some(roots)
    }

    pub(super) fn library_batch(&mut self, pages: Vec<PathBuf>, op: Operation<'_>) {
        if self.editor.is_some() || pages.is_empty() {
            return;
        }
        let Some(roots) = self.page_roots(pages) else {
            self.complain(crate::tl_id!("ui.library.selection_changed"));
            return;
        };
        if let Operation::Move(dest) = op
            && !crate::library_thumbs::find_node(self.session.tree(), dest).is_some_and(|n| n.info.kind == NodeKind::Section)
        {
            self.complain(crate::tl_id!("ui.library.selection_changed"));
            return;
        }
        let total = roots.len();
        let mut done = 0usize;
        let keep_previous = self.page_undo.take();
        let mut batch: Option<page_undo::UndoNotice> = None;
        for path in &roots {
            let ok = match op {
                Operation::Move(dest) => path.parent() == Some(dest) || self.move_or_copy(path, dest, false, false),
                Operation::Duplicate => path.parent().is_some_and(|parent| self.move_or_copy(path, parent, false, true)),
                Operation::Recycle => {
                    let success = self.recycle_with_undo(path);
                    if success && self.selected.as_ref().is_some_and(|p| p.starts_with(path)) {
                        self.selected = None;
                    }
                    success
                }
            };
            if let Some(change) = self.page_undo.take() {
                if let Some(batch) = batch.as_mut() {
                    batch.append(change);
                } else {
                    batch = Some(change);
                }
            }
            if !ok {
                break;
            }
            done += 1;
        }
        let undo_offered = batch.is_some();
        self.page_undo = batch.or(keep_previous);
        self.library_grid.invalidate_all();
        if done != total {
            let error = self.status.clone();
            let count = crate::i18n::format_message_id("ui.library.batch_result", &[("done", &done.to_string()), ("total", &total.to_string())]);
            self.studio_notice = None;
            self.complain(&format!("{count}. {error}"));
        } else if matches!(op, Operation::Recycle) {
            self.say(crate::tl_id!("ui.moved_to_the_notebook_recycle_bin"));
            if !undo_offered {
                self.studio_notice = Some((self.status.clone(), Instant::now()));
            }
        } else if matches!(op, Operation::Duplicate) && total > 1 {
            self.say(crate::i18n::format_message_id("ui.library.duplicates", &[("count", &done.to_string())]));
            self.studio_notice = Some((self.status.clone(), Instant::now()));
        }
    }

    pub(super) fn choose_batch_destination(&mut self, ctx: &Context, pages: &[PathBuf], dest: &mut Option<PathBuf>) -> bool {
        let Some(first) = pages.first() else { return false };
        let t = self.tokens;
        let mut confirm = false;
        let mut cancel = false;
        let mut next = None;
        let res = crate::modal::Modal::new("batch-move", crate::tl_id!("ui.library.move_to_section")).width(460.).show_with_footer(
            ctx,
            &t,
            |ui| {
                ui.spacing_mut().interact_size.y = 44.;
                ui.label(crate::i18n::format_message_id("ui.library.selected_count", &[("count", &pages.len().to_string())]));
                for (node, _) in self.move_destinations(first, NodeKind::Page) {
                    if node.info.kind != NodeKind::Section {
                        continue;
                    }
                    let label = crate::library_grid::breadcrumb(self.session.tree(), &node.path);
                    let selected = dest.as_ref() == Some(&node.path);
                    let enabled = pages.iter().any(|path| path.parent() != Some(&node.path));
                    let button = egui::Button::new(label).wrap().selected(selected).min_size(vec2(ui.available_width(), 44.));
                    if ui.add_enabled(enabled, button).clicked() {
                        next = Some(node.path.clone());
                    }
                }
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    cancel = crate::modal::secondary_button(ui, crate::tl_id!("ui.cancel"), &t).clicked();
                    confirm = crate::modal::primary_button_enabled(ui, crate::tl_id!("ui.move"), dest.is_some(), &t).clicked();
                });
            },
        );
        if let Some(selected) = next {
            *dest = Some(selected);
        }
        if confirm && let Some(section) = dest {
            self.library_batch(pages.to_vec(), Operation::Move(section));
        }
        !confirm && !cancel && !res.closed && !res.backdrop_clicked
    }

    pub(super) fn confirm_batch_delete(&mut self, ctx: &Context, pages: &[PathBuf]) -> bool {
        let t = self.tokens;
        let mut confirm = false;
        let mut cancel = false;
        let res = crate::modal::Modal::new("batch-delete", crate::tl_id!("ui.library.delete_selected")).width(420.).show_with_footer(
            ctx,
            &t,
            |ui| {
                ui.label(crate::tl_id!("ui.library.bin_confirmation"));
                ui.add_space(8.);
                egui::ScrollArea::vertical().max_height(190.).show(ui, |ui| {
                    for page in pages {
                        if let Some(node) = crate::library_thumbs::find_node(self.session.tree(), page) {
                            ui.label(egui::RichText::new(&node.info.title).strong());
                            if let Some(parent) = page.parent() {
                                ui.label(egui::RichText::new(crate::library_grid::breadcrumb(self.session.tree(), parent)).color(t.muted).small());
                            }
                            ui.add_space(4.);
                        }
                    }
                });
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    cancel = crate::modal::secondary_button(ui, crate::tl_id!("ui.cancel"), &t).clicked();
                    confirm = crate::modal::danger_button(ui, crate::tl_id!("ui.move_to_recycle_bin"), &t).clicked();
                });
            },
        );
        if confirm {
            self.library_batch(pages.to_vec(), Operation::Recycle);
        }
        !confirm && !cancel && !res.closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{Settings, testing::TempDir};
    #[test]
    fn a_batch_with_parent_and_child_moves_and_recycles_only_the_parent_tree() {
        let t = TempDir::new("batch-family");
        let mut s = Session::new(&t.path().join("notes"), Settings::at(t.path().join("settings.toml"))).expect("session");
        let mut create = |id, args: &[(&str, &str)]| {
            let Output::Path(path) = s.run(id, &params(args)).expect("create") else { panic!("path") };
            path
        };
        let nb = create("notebook.create", &[("name", "Test")]);
        let section = create("node.create", &[("parent", &path_str(&nb)), ("kind", "section"), ("title", "Target")]);
        let p = create("node.create", &[("parent", "test/new-section-1"), ("kind", "page"), ("title", "Topic")]);
        let q = create("node.create", &[("parent", &path_str(&p)), ("kind", "page"), ("title", "Aside")]);
        let other = create("node.create", &[("parent", "test/new-section-1"), ("kind", "page"), ("title", "Second")]);
        let mut app = NocturneApp::new(s);
        let all = vec![q.clone(), p.clone(), p.clone(), other.clone()];
        assert_eq!(app.page_roots(all.clone()).expect("roots").len(), 2);
        app.library_batch(all, Operation::Move(&section));
        assert!(!p.exists() && !q.exists() && !other.exists());
        let moved = section.join("topic");
        assert!(moved.join("aside").is_dir());
        app.library_batch(vec![moved.clone(), moved.join("aside"), section.join("second")], Operation::Recycle);
        assert_eq!(nocturne_store::recycle::list(&nb).expect("bin").len(), 2);
        assert!(!moved.exists() && !section.join("second").exists());
        assert!(app.undo_page_operation());
        assert!(moved.join("aside").is_dir() && section.join("second").is_dir());
        assert!(nocturne_store::recycle::list(&nb).expect("empty bin").is_empty());
    }
}
