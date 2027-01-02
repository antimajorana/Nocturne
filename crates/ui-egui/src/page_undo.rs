//! The last page operation and its inverse. Captured IDs keep a replacement page or
//! section at the same path from becoming the subject of an undo.

use super::*;
use nocturne_store::{ops, page, recycle, tree};

#[derive(Clone)]
pub(super) struct NodeRef {
    path: PathBuf,
    id: String,
    kind: NodeKind,
}

impl NodeRef {
    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn new(path: &Path) -> Option<Self> {
        let path = std::fs::canonicalize(path).ok()?;
        let info = tree::read_node(&path)?;
        (!info.id.is_empty()).then_some(Self { path, id: info.id, kind: info.kind })
    }

    fn exists(&self, session: &Session) -> bool {
        self.exists_at(session, &self.path)
    }

    fn exists_at(&self, session: &Session, path: &Path) -> bool {
        session.resolve(&path_str(path)).is_ok_and(|resolved| resolved == self.path)
            && tree::read_node(&self.path).is_some_and(|node| node.id == self.id && node.kind == self.kind)
    }
}

#[derive(Clone)]
pub(super) struct PageLocation {
    page: NodeRef,
    parent: NodeRef,
    notebook: NodeRef,
    order: u32,
}

impl PageLocation {
    pub(super) fn read(path: &Path) -> Option<Self> {
        let page = NodeRef::new(path)?;
        let info = tree::read_node(&page.path)?;
        if info.kind != NodeKind::Page {
            return None;
        }
        let parent = NodeRef::new(page.path.parent()?)?;
        let notebook = NodeRef::new(&notebook_for(&page.path)?)?;
        Some(Self { page, parent, notebook, order: info.order })
    }

    fn parent_exists(&self, session: &Session) -> bool {
        self.parent.exists(session) && self.notebook.exists(session) && notebook_for(&self.parent.path).as_ref() == Some(&self.notebook.path)
    }
}

#[derive(Clone)]
enum Change {
    Move { original: PageLocation, current: PageLocation },
    Reorder { location: PageLocation, neighbor: NodeRef, undo_up: bool },
    Rename { page: NodeRef, before: String, after: String },
    Recycle { original: PageLocation, receipt: String, open_suffix: Option<PathBuf> },
}

pub(super) struct UndoNotice {
    changes: Vec<Change>,
    message: String,
}

impl UndoNotice {
    pub(super) fn append(&mut self, next: Self) {
        self.changes.extend(next.changes);
        self.message = next.message;
    }
}

fn adjacent_page(path: &Path, up: bool) -> Option<NodeRef> {
    let siblings: Vec<_> = tree::child_dirs(path.parent()?).into_iter().filter(|sibling| tree::read_node(sibling).is_some()).collect();
    let index = siblings.iter().position(|sibling| sibling == path)?;
    let adjacent = if up { index.checked_sub(1)? } else { index + 1 };
    NodeRef::new(siblings.get(adjacent)?).filter(|node| node.kind == NodeKind::Page)
}

fn reorder_command(up: bool) -> &'static str {
    if up { "node.move_up" } else { "node.move_down" }
}

fn page_id_exists_elsewhere(nodes: &[Node], page: &NodeRef, allow: Option<&Path>) -> bool {
    nodes.iter().any(|node| {
        (node.info.kind == NodeKind::Page && node.info.id == page.id && Some(node.path.as_path()) != allow)
            || page_id_exists_elsewhere(&node.children, page, allow)
    })
}

fn editable_title(path: &Path) -> Option<String> {
    let loaded = page::load_page(path).ok()?;
    Some(if loaded.has_title { loaded.title } else { String::new() })
}

impl NocturneApp {
    pub(super) fn visible_page_notice(&self) -> Option<&str> {
        self.page_undo.as_ref().map(|notice| notice.message.as_str())
    }

    /// Check the exact identity captured when the open editor loaded, before flushing any edits.
    pub(super) fn dirty_editor_replaced(&self) -> bool {
        self.is_dirty()
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.disk_identity.as_ref().is_some_and(|identity| !identity.exists_at(&self.session, &editor.dir)))
    }

    fn offer_page_undo(&mut self, change: Change, message: String) {
        self.studio_notice = None;
        self.page_undo = Some(UndoNotice { changes: vec![change], message });
    }

    pub(super) fn record_page_move(&mut self, original: Option<PageLocation>, new_path: &Path, message: &str) -> bool {
        let (Some(original), Some(current)) = (original, PageLocation::read(new_path)) else { return false };
        if original.page.id != current.page.id || original.page.path == current.page.path {
            return false;
        }
        self.offer_page_undo(Change::Move { original, current }, message.to_owned());
        true
    }

    pub(super) fn reorder_with_undo(&mut self, path: &Path, up: bool) {
        self.save_now();
        if self.is_dirty() {
            return;
        }
        let before = PageLocation::read(path).and_then(|location| adjacent_page(&location.page.path, up).map(|neighbor| (location, neighbor)));
        let Some(Output::Path(path)) = self.run(reorder_command(up), &params(&[("path", &path_str(path))])) else { return };
        if let Some((location, neighbor)) = before {
            let place = location_label(&path);
            let message = crate::i18n::format_message_id("ui.page_move.moved_to", &[("place", &place)]);
            self.say(&message);
            self.offer_page_undo(Change::Reorder { location, neighbor, undo_up: !up }, message);
        }
        self.selected = Some(path);
    }

    pub(super) fn rename_with_undo(&mut self, path: &Path, title: &str) -> bool {
        self.save_now();
        if self.is_dirty() {
            return false;
        }
        let previous = NodeRef::new(path).and_then(|node| editable_title(path).map(|title| (node, title)));
        if self.run("node.title", &params(&[("path", &path_str(path)), ("title", title)])).is_none() {
            return false;
        }
        if let Some((page, before)) = previous
            && let Some(after) = editable_title(path)
            && before != after
        {
            let message =
                crate::i18n::format_message_id("ui.undo_page.renamed", &[("title", if after.is_empty() { tree::UNTITLED_PAGE } else { &after })]);
            self.offer_page_undo(Change::Rename { page, before, after }, message);
        }
        true
    }

    pub(super) fn recycle_with_undo(&mut self, path: &Path) -> bool {
        let original = PageLocation::read(path);
        let open_suffix = self.editor.as_ref().and_then(|ed| ed.dir.strip_prefix(path).ok()).map(Path::to_path_buf);
        let mut args = params(&[("path", &path_str(path))]);
        if original.is_some() {
            args.insert("receipt".into(), "true".into());
        }
        let Some(result) = self.run("node.delete", &args) else { return false };
        if let (Some(original), Output::Text(receipt)) = (original, result) {
            self.offer_page_undo(
                Change::Recycle { original, receipt, open_suffix },
                crate::tl_id!("ui.moved_to_the_notebook_recycle_bin").to_owned(),
            );
        }
        true
    }

    pub(super) fn undo_page_operation(&mut self) -> bool {
        self.finish_page_undo(None)
    }

    fn finish_page_undo(&mut self, alternate: Option<&Path>) -> bool {
        if self.page_undo.is_none() {
            self.complain(crate::tl_id!("ui.undo_page.empty"));
            return false;
        }
        if self.recovery.publishing() || self.sync_job.is_some() {
            self.complain(crate::tl_id!("ui.undo_page.busy"));
            return false;
        }
        if self.dirty_editor_replaced() {
            self.complain(crate::tl_id!("ui.undo_page.changed"));
            return false;
        }
        self.save_now();
        if self.is_dirty() {
            return false;
        }
        // A sync or another app may already have restored a recycled page. Check the
        // current live tree to avoid publishing a second page with the same identity.
        self.session.refresh();
        while let Some(change) = self.page_undo.as_ref().and_then(|notice| notice.changes.last()).cloned() {
            let result = match change {
                Change::Rename { page, before, after } => {
                    if !page.exists(&self.session)
                        || page_id_exists_elsewhere(self.session.tree(), &page, Some(&page.path))
                        || editable_title(&page.path).as_deref() != Some(&after)
                    {
                        self.complain(crate::tl_id!("ui.undo_page.changed"));
                        return false;
                    }
                    if self.run("node.title", &params(&[("path", &path_str(&page.path)), ("title", &before)])).is_none() {
                        return false;
                    }
                    self.library_grid.invalidate_page(&page.path);
                    if self.editor.as_ref().is_some_and(|ed| ed.dir == page.path) {
                        self.open_page_inner(&page.path);
                    }
                    Ok(())
                }
                Change::Move { original, current } => {
                    if !current.page.exists(&self.session)
                        || !current.parent_exists(&self.session)
                        || page_id_exists_elsewhere(self.session.tree(), &current.page, Some(&current.page.path))
                    {
                        self.complain(crate::tl_id!("ui.undo_page.changed"));
                        return false;
                    }
                    let Some(target) = self.page_return_destination(&original, alternate) else {
                        return matches!(self.dialog, Some(Dialog::UndoPageCollision(_)));
                    };
                    ops::return_moved_page(&current.page.path, &target, original.order).map(|()| {
                        self.session.relocate_favourite_paths(&current.page.path, &target);
                        self.session.refresh();
                        self.follow_page_move(&current.page.path, &target);
                    })
                }
                Change::Reorder { location, neighbor, undo_up } => {
                    if !location.parent_exists(&self.session)
                        || !location.page.exists(&self.session)
                        || !neighbor.exists(&self.session)
                        || adjacent_page(&location.page.path, undo_up)
                            .is_none_or(|current| current.path != neighbor.path || current.id != neighbor.id)
                    {
                        self.complain(crate::tl_id!("ui.undo_page.changed"));
                        return false;
                    }
                    if self.run(reorder_command(undo_up), &params(&[("path", &path_str(&location.page.path))])).is_none() {
                        return false;
                    }
                    Ok(())
                }
                Change::Recycle { original, receipt, open_suffix } => {
                    if page_id_exists_elsewhere(self.session.tree(), &original.page, None) {
                        self.complain(crate::tl_id!("ui.undo_page.already_active"));
                        return false;
                    }
                    let Some(target) = self.page_return_destination(&original, alternate) else {
                        return matches!(self.dialog, Some(Dialog::UndoPageCollision(_)));
                    };
                    recycle::restore_page_at(&original.notebook.path, &receipt, &original.page.id, &target).map(|()| {
                        self.session.refresh();
                        if self.editor.is_none()
                            && let Some(suffix) = open_suffix
                        {
                            let path = if suffix.as_os_str().is_empty() { target } else { target.join(suffix) };
                            self.expand_to(&path);
                            self.open_page(&path);
                        }
                    })
                }
            };
            if let Err(error) = result {
                self.fail(&error.into());
                return false;
            }
            self.library_grid.invalidate_all();
            self.recovery.mark_sync_pending(&self.session.settings);
            self.last_local_edit_at = Some(Instant::now());
            if let Some(notice) = self.page_undo.as_mut() {
                notice.changes.pop();
            }
            // An alternate folder was confirmed for just one page of this selection.
            if alternate.is_some() && self.page_undo.as_ref().is_some_and(|notice| !notice.changes.is_empty()) {
                return self.finish_page_undo(None);
            }
        }
        self.page_undo = None;
        self.say(crate::tl_id!("ui.undo_page.done"));
        self.studio_notice = Some((self.status.clone(), Instant::now()));
        true
    }

    fn page_return_destination(&mut self, original: &PageLocation, alternate: Option<&Path>) -> Option<PathBuf> {
        if !original.parent_exists(&self.session) {
            self.complain(crate::tl_id!("ui.undo_page.original_changed"));
            return None;
        }
        match ops::page_return_target(&original.page.path, false) {
            Ok(Some(target)) => return Some(target),
            Err(error) => {
                self.fail(&error.into());
                return None;
            }
            Ok(None) => {}
        }
        match ops::page_return_target(&original.page.path, true) {
            Ok(Some(target)) if alternate == Some(&target) => Some(target),
            Ok(Some(target)) => {
                self.dialog = Some(Dialog::UndoPageCollision(target));
                None
            }
            Ok(None) => None,
            Err(error) => {
                self.fail(&error.into());
                None
            }
        }
    }

    pub(super) fn page_return_dialog(&mut self, ctx: &Context, target: &Path) -> bool {
        use crate::modal::{self, ButtonKind, touch_button};
        let tokens = self.tokens;
        let mut confirm = false;
        let mut cancel = false;
        let res = modal::Modal::new("undo-page-collision", crate::tl_id!("ui.undo_page.original_occupied")).width(440.0).show_with_footer(
            ctx,
            &tokens,
            |ui| {
                let place = location_label(target);
                let folder = tree::folder_name(target);
                ui.label(crate::i18n::format_message_id("ui.undo_page.safe_destination", &[("place", &place), ("folder", &folder)]));
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    cancel = touch_button(ui, crate::tl_id!("ui.cancel"), ButtonKind::Secondary, true, &tokens).clicked();
                    confirm = touch_button(ui, crate::tl_id!("ui.undo_page.restore_beside"), ButtonKind::Primary, true, &tokens).clicked();
                });
            },
        );
        if confirm {
            self.finish_page_undo(Some(target));
        }
        !confirm && !cancel && !res.closed
    }

    pub(super) fn page_undo_strip(&mut self, ui: &mut Ui) {
        use crate::modal::{ButtonKind, touch_button};
        if self.dialog.is_some() {
            return;
        }
        let Some(undo) = self.page_undo.as_ref() else { return };
        let tokens = self.tokens;
        let mut clicked = false;
        let mut dismissed = false;
        egui::Panel::bottom("page-operation-undo").frame(egui::Frame::NONE.fill(tokens.surface_elevated).inner_margin(8)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(tokens.text, &undo.message);
                clicked = touch_button(ui, crate::tl_id!("ui.undo_page.undo"), ButtonKind::Primary, true, &tokens).clicked();
                dismissed = touch_button(ui, crate::tl_id!("ui.close"), ButtonKind::Secondary, true, &tokens).clicked();
            });
        });
        if clicked {
            if self.dirty_editor_replaced() {
                self.complain(crate::tl_id!("ui.undo_page.changed"));
            } else if self.run("ui.undo_page_operation", &Params::new()).is_some() {
                self.undo_page_operation();
            }
        } else if dismissed {
            self.page_undo = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;
    use nocturne_store::{Settings, testing::TempDir};

    fn notebooks(settings: &Settings, root: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let first = ops::create_notebook(root, "First", None, settings).expect("first notebook");
        let second = ops::create_notebook(root, "Second", None, settings).expect("second notebook");
        let source = ops::create_node(&first, "Notes", NodeKind::Section, None, settings).expect("source");
        let target = ops::create_node(&second, "Notes", NodeKind::Section, None, settings).expect("target");
        let page = ops::create_node(&source, "Journal", NodeKind::Page, None, settings).expect("page");
        (source, target, page)
    }

    #[test]
    fn visible_undo_returns_cross_notebook_page_with_subpage_editable_ink_and_attachment() {
        let temp = TempDir::new("page-undo-cross-notebook");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let (source, target, original) = notebooks(&settings, temp.path());
        let subpage = ops::create_node(&original, "Sketches", NodeKind::Page, None, &settings).expect("subpage");
        let asset = nocturne_store::assets::attach_bytes(&original, "notes.txt", b"reference").expect("attachment");
        let mut stroke = nocturne_ink::Stroke::default();
        stroke.dabs.push(nocturne_ink::Dab { x: 10.0, y: 12.0, pressure: 0.5 });
        stroke.dabs.push(nocturne_ink::Dab { x: 30.0, y: 32.0, pressure: 0.6 });
        let drawing = nocturne_ink::Drawing { width: 820.0, height: 1100.0, strokes: vec![stroke], ..Default::default() };
        let drawing_svg = nocturne_ink::svg::write(&drawing, nocturne_ink::svg::Flavour::Editable);
        std::fs::write(original.join("ink.svg"), &drawing_svg).expect("ink file");
        let id = tree::read_node(&original).expect("original page").id;
        let mut app = NocturneApp::new(Session::new(temp.path(), settings).expect("session"));
        app.open_page(&subpage);
        assert!(app.move_or_copy(&original, &target, false, false));
        let moved = target.join("journal");
        assert!(!original.exists());
        // The store returns canonical paths. The system temp folder may be
        // reached through an alias on macOS or lack the Windows path prefix.
        let moved_child = moved.join("sketches").canonicalize().expect("moved subpage");
        assert_eq!(app.editor.as_ref().map(|ed| &ed.dir), Some(&moved_child));
        let mut harness = egui_kittest::Harness::builder()
            .with_size(vec2(1024.0, 768.0))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        for _ in 0..4 {
            harness.step();
        }
        assert!(
            harness.query_by_label_contains("Second / Notes").is_some(),
            "notice {:?}, status {:?}",
            harness.state().page_undo.as_ref().map(|u| &u.message),
            harness.state().status()
        );
        harness.query_by_label("Undo page operation").expect("visible Undo button").click();
        for _ in 0..4 {
            harness.step();
        }
        assert_eq!(tree::child_dirs(&source), vec![original.clone()]);
        assert!(tree::child_dirs(&target).is_empty());
        assert_eq!(tree::read_node(&original).expect("restored page").id, id);
        assert_eq!(std::fs::read(original.join(asset)).expect("preserved attachment"), b"reference");
        assert_eq!(page::load_ink_drawing(&original).expect("editable ink").strokes, drawing.strokes);
        let restored_child = subpage.canonicalize().expect("restored subpage");
        assert_eq!(harness.state().editor.as_ref().map(|ed| &ed.dir), Some(&restored_child));
    }

    #[test]
    fn occupied_original_is_preserved_and_alternate_requires_confirmation() {
        let temp = TempDir::new("page-undo-collision");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let (source, target, original) = notebooks(&settings, temp.path());
        let id = tree::read_node(&original).expect("original page").id;
        let mut app = NocturneApp::new(Session::new(temp.path(), settings.clone()).expect("session"));
        assert!(app.move_or_copy(&original, &target, false, false));
        let replacement = ops::create_node(&source, "Journal", NodeKind::Page, None, &settings).expect("replacement");
        let replacement_info = tree::read_node(&replacement).expect("replacement data");
        assert!(app.undo_page_operation());
        assert!(target.join("journal").is_dir());
        let Some(Dialog::UndoPageCollision(alternate)) = app.dialog.take() else { panic!("expected a choice") };
        assert_ne!(alternate, replacement);
        assert!(app.finish_page_undo(Some(&alternate)));
        assert_eq!(tree::read_node(&replacement), Some(replacement_info));
        assert_eq!(tree::read_node(&alternate).expect("restored page").id, id);
        assert!(!target.join("journal").exists());
    }

    #[test]
    fn undo_rename_preserves_subsequent_content_and_restores_untitled_state() {
        let temp = TempDir::new("page-undo-rename");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let (source, _, _) = notebooks(&settings, temp.path());
        let untitled = ops::create_untitled_page(&source, Some(PageFormat::Cmgfm), None, &settings).expect("untitled page");
        let mut app = NocturneApp::new(Session::new(temp.path(), settings).expect("session"));
        app.open_page(&untitled);
        assert!(app.rename_with_undo(&untitled, "Working title"));
        app.set_body("Additional paragraph\n");
        assert!(app.undo_page_operation());
        let restored = page::load_page(&untitled).expect("restored page");
        assert!(!restored.has_title);
        assert!(restored.body.contains("Additional paragraph"));
    }

    #[test]
    fn replaced_original_section_blocks_cross_notebook_undo() {
        let temp = TempDir::new("page-undo-changed-section");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let (source, target, original) = notebooks(&settings, temp.path());
        let mut app = NocturneApp::new(Session::new(temp.path(), settings.clone()).expect("session"));
        assert!(app.move_or_copy(&original, &target, false, false));
        std::fs::rename(&source, source.with_file_name("former-notes")).expect("rename section");
        ops::create_node(source.parent().expect("notebook"), "Notes", NodeKind::Section, None, &settings).expect("replacement section");
        assert!(!app.undo_page_operation());
        assert!(target.join("journal").is_dir());
        assert!(tree::child_dirs(&source).is_empty());
    }

    #[test]
    fn undo_delete_wont_duplicate_a_page_that_sync_has_restored() {
        let temp = TempDir::new("page-undo-sync-restored");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let (source, _, original) = notebooks(&settings, temp.path());
        let original_file = tree::page_file(&original).expect("page file").1;
        let original_bytes = std::fs::read(&original_file).expect("read original");
        let mut app = NocturneApp::new(Session::new(temp.path(), settings).expect("session"));
        assert!(app.recycle_with_undo(&original));
        assert!(!original.is_dir());
        // Drive can bring back the same ID when the remote page has newer content.
        std::fs::create_dir(&original).expect("re-created original folder");
        std::fs::write(&original_file, original_bytes).expect("return page from disk");
        assert!(!app.undo_page_operation());
        assert!(app.dialog.is_none());
        assert_eq!(tree::child_dirs(&source), [original]);
    }

    #[test]
    fn reordering_a_page_can_be_undone_in_its_original_section() {
        let temp = TempDir::new("page-undo-reorder");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let (source, _, first) = notebooks(&settings, temp.path());
        let second = ops::create_node(&source, "Experiments", NodeKind::Page, None, &settings).expect("second page");
        let mut app = NocturneApp::new(Session::new(temp.path(), settings).expect("session"));
        app.reorder_with_undo(&first, false);
        assert_eq!(tree::child_dirs(&source), [second.clone(), first.clone()]);
        assert!(app.undo_page_operation());
        assert_eq!(tree::child_dirs(&source), [first, second]);
    }

    #[test]
    fn undo_move_does_not_flush_open_subpage_edits_into_a_replacement() {
        let temp = TempDir::new("page-undo-dirty-replaced-subpage");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let (_, target, original) = notebooks(&settings, temp.path());
        let mut app = NocturneApp::new(Session::new(temp.path(), settings.clone()).expect("session"));
        ops::create_node(&original, "Sketches", NodeKind::Page, None, &settings).expect("subpage");
        assert!(app.move_or_copy(&original, &target, false, false));
        let moved = target.join("journal");
        let subpage = moved.join("sketches");
        app.open_page(&subpage);
        app.set_body("Pending text for the original subpage");
        let retired = moved.join("retired-sketches");
        std::fs::rename(&subpage, &retired).expect("another process moves the original subpage");
        let replacement = ops::create_node(&moved, "Sketches", NodeKind::Page, None, &settings).expect("replacement subpage");
        let replacement_file = tree::page_file(&replacement).expect("replacement file").1;
        let before = std::fs::read(&replacement_file).expect("replacement bytes");
        assert!(app.dirty_editor_replaced());
        assert!(!app.undo_page_operation());
        assert!(app.is_dirty(), "the pending text stays in the editor");
        assert_eq!(std::fs::read(replacement_file).expect("unchanged replacement"), before);
        assert!(retired.is_dir() && !original.exists(), "undo did not move either subpage");
    }
}
