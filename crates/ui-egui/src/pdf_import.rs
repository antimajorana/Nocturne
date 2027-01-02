//! Render a PDF off the UI thread, preview its first sheet, and publish the completed page once.

use super::*;
use crate::{modal, tl_id};
use ::std::sync::atomic::AtomicBool;
use ::std::sync::{Arc, Mutex};
use nocturne_formats::{Block, Span};

/// Keep the selected library container and its owners together while the
/// chooser or PDF renderer is open. A replacement notebook can even reuse
/// the original section, so the leaf ID alone cannot authorize an import.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ImportParent {
    pub(super) path: PathBuf,
    lineage: Vec<(NodeKind, String)>,
}

impl ImportParent {
    pub(super) fn capture(session: &Session, target: &Path) -> Option<Self> {
        let path = session.resolve(&path_str(target)).ok()?;
        let mut lineage = Vec::new();
        let mut dir = path.as_path();
        loop {
            let selected = crate::library_thumbs::find_node(session.tree(), dir)?;
            let info = nocturne_store::tree::read_node(dir)?;
            if info.kind == NodeKind::Page || info.id.is_empty() || selected.info.id != info.id || selected.info.kind != info.kind {
                return None;
            }
            lineage.push((info.kind, info.id));
            if info.kind == NodeKind::Notebook {
                break;
            }
            dir = dir.parent()?;
        }
        Some(Self { path, lineage })
    }

    pub(super) fn current(&self, session: &Session) -> bool {
        Self::capture(session, &self.path).as_ref() == Some(self)
    }
}

pub(super) enum Destination {
    Existing(PathBuf, String),
    New { parent: ImportParent, title: Option<String>, shared: bool },
}

pub(super) struct Source {
    pub(super) path: PathBuf,
    pub(super) picked: bool,
}

impl Drop for Source {
    fn drop(&mut self) {
        if self.picked {
            // The iOS picker gives each selection a private temporary directory.
            let _ = std::fs::remove_file(&self.path);
            if let Some(parent) = self.path.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        }
    }
}

#[derive(Default)]
struct Progress {
    completed: usize,
    total: usize,
    preview: Option<Arc<[u8]>>,
    context: Option<Context>,
}

#[derive(Clone, PartialEq, Eq)]
struct FileRevision {
    length: u64,
    modified: std::time::SystemTime,
    created: Option<std::time::SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl FileRevision {
    // The browser playground has no iOS Inbox or stable filesystem timestamps.
    #[cfg(target_arch = "wasm32")]
    fn read(_: &Path) -> Option<Self> {
        None
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read(path: &Path) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        if !metadata.is_file() {
            return None;
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;
        Some(Self {
            length: metadata.len(),
            modified: metadata.modified().ok()?,
            created: metadata.created().ok(),
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino(), metadata.ctime(), metadata.ctime_nsec()),
        })
    }
}

pub(super) struct Job {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
    result: Receiver<Result<printout::Rendered, String>>,
    pub(super) destination: Destination,
    path: PathBuf,
    revision: Option<FileRevision>,
    uri: String,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Imports {
    active: Option<Job>,
    cancelling: Option<Job>,
    queue: VecDeque<(ImportParent, String, PathBuf)>,
    results: Vec<SharedCompletion>,
    handled: std::collections::HashMap<PathBuf, FileRevision>,
}

impl Imports {
    pub(super) fn busy(&self) -> bool {
        self.active.is_some() || self.cancelling.is_some() || !self.queue.is_empty()
    }

    fn settle(&mut self, source: PathBuf, revision: Option<FileRevision>, result: Result<Option<PathBuf>, String>) {
        if let Some(revision) = &revision {
            self.handled.insert(source.clone(), revision.clone());
        }
        self.results.push(SharedCompletion { source, result, revision });
    }
}

/// The iOS host retains an Inbox document until this reports its completed page.
pub struct SharedCompletion {
    pub source: PathBuf,
    pub result: Result<Option<PathBuf>, String>,
    revision: Option<FileRevision>,
}

impl SharedCompletion {
    /// An Inbox notification may have been replaced while its first copy was rendering.
    pub fn source_is_current(&self) -> bool {
        self.revision.as_ref().is_some_and(|revision| FileRevision::read(&self.source).as_ref() == Some(revision))
    }
}

impl NocturneApp {
    pub fn queue_shared_pdf(&mut self, section: PathBuf, title: String, path: PathBuf) {
        let imports = &mut self.pdf_imports;
        imports.handled.retain(|source, revision| FileRevision::read(source).as_ref() == Some(revision));
        if !imports.handled.contains_key(&path)
            && !imports.active.as_ref().is_some_and(|job| job.path == path)
            && !imports.queue.iter().any(|(_, _, source)| source == &path)
            && !imports.results.iter().any(|completion| completion.source == path)
        {
            if let Some(parent) = ImportParent::capture(&self.session, &section) {
                imports.queue.push_back((parent, title, path));
            } else {
                let revision = FileRevision::read(&path);
                imports.settle(path, revision, Err(tl_id!("ui.paper.pdf_import_destination").into()));
            }
        }
    }

    pub fn take_shared_pdf_completions(&mut self) -> Vec<SharedCompletion> {
        std::mem::take(&mut self.pdf_imports.results)
    }

    pub(super) fn poll_shared_pdf_queue(&mut self, ctx: &Context) {
        if !matches!(self.dialog, Some(Dialog::PdfImport { .. })) {
            self.cancel_pdf_import(ctx);
        }
        // The worker requests a frame after handing over its result. While a cancellation
        // is draining there is no progress dialog and no periodic repaint.
        if self.pdf_imports.cancelling.as_ref().is_some_and(|job| !matches!(job.result.try_recv(), Err(TryRecvError::Empty))) {
            self.pdf_imports.cancelling = None;
        }
        if self.dialog.is_some()
            || self.scratchpad_active()
            || self.pdf_imports.active.is_some()
            || self.pdf_imports.cancelling.is_some()
            || self.pdf_imports.queue.is_empty()
        {
            return;
        }
        self.save_now();
        if self.is_dirty() {
            return;
        }
        let Some((parent, title, path)) = self.pdf_imports.queue.pop_front() else { return };
        let destination = Destination::New { parent, title: Some(title), shared: true };
        if !self.start_pdf_import(destination, Source { path: path.clone(), picked: false }) {
            let revision = FileRevision::read(&path);
            self.pdf_imports.settle(path, revision, Err(self.status.clone()));
            ctx.request_repaint();
        }
    }

    fn cancel_pdf_import(&mut self, ctx: &Context) {
        let Some(job) = self.pdf_imports.active.take() else { return };
        job.cancel.store(true, Ordering::Relaxed);
        if let Ok(mut progress) = job.progress.lock() {
            progress.context.get_or_insert_with(|| ctx.clone());
            progress.preview = None;
        }
        ctx.forget_image(&job.uri);
        if matches!(job.destination, Destination::New { shared: true, .. }) {
            self.pdf_imports.settle(job.path.clone(), job.revision.clone(), Ok(None));
        }
        self.pdf_imports.cancelling = Some(job);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn start_new_pdf(&mut self, section: &Path, source: Source) {
        let Some(parent) = ImportParent::capture(&self.session, section) else {
            self.complain(tl_id!("ui.paper.pdf_import_destination"));
            return;
        };
        self.start_pdf_import(Destination::New { parent, title: None, shared: false }, source);
    }

    pub(super) fn start_pdf_import(&mut self, destination: Destination, source: Source) -> bool {
        if self.pdf_imports.cancelling.is_some() {
            self.complain(tl_id!("ui.paper.pdf_import_cancelling"));
            return false;
        }
        if self.pdf_imports.active.is_some() {
            return false;
        }
        self.save_now();
        if self.is_dirty() {
            return false;
        }
        if let Destination::New { parent, .. } = &destination
            && !parent.current(&self.session)
        {
            self.complain(tl_id!("ui.paper.pdf_import_destination"));
            return false;
        }
        let path = source.path.clone();
        let revision = FileRevision::read(&path);
        let uri = format!("bytes://pdf-import-{}.png", nocturne_model::id::new_id());
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(Progress::default()));
        let (sender, result) = std::sync::mpsc::channel();
        let worker_cancel = Arc::clone(&cancel);
        let worker_progress = Arc::clone(&progress);
        let started = std::thread::Builder::new().name("pdf-import".into()).spawn(move || {
            let cancelled = || worker_cancel.load(Ordering::Relaxed);
            let result = std::panic::catch_unwind(|| {
                printout::render_progressively(&source.path, cancelled, |printout::Progress::Rendering { completed, total, first_sheet }| {
                    if cancelled() {
                        return false;
                    }
                    let context = worker_progress.lock().ok().and_then(|mut progress| {
                        progress.completed = completed;
                        progress.total = total;
                        if let Some(first_sheet) = first_sheet {
                            progress.preview = Some(Arc::from(first_sheet));
                        }
                        progress.context.clone()
                    });
                    if let Some(context) = context {
                        context.request_repaint();
                    }
                    true
                })
            })
            .unwrap_or_else(|_| Err(tl_id!("ui.paper.pdf_import_failed").into()));
            // The slot stays occupied through worker cleanup, including deleting its private
            // source and any unpublished sheets when cancellation won the race with rendering.
            drop(source);
            let result = if cancelled() {
                drop(result);
                Err(tl_id!("ui.paper.pdf_import_cancelled").into())
            } else {
                result
            };
            let _ = sender.send(result);
            let context = worker_progress.lock().ok().and_then(|progress| progress.context.clone());
            if let Some(context) = context {
                context.request_repaint();
            }
        });
        if let Err(error) = started {
            self.complain(&error.to_string());
            return false;
        }
        self.pdf_imports.active = Some(Job { cancel, progress, result, destination, path, revision, uri });
        self.dialog = Some(Dialog::PdfImport { following: None });
        true
    }

    pub(super) fn existing_pdf_destination(&self, dir: &Path) -> Option<Destination> {
        if !self.editor.as_ref().is_some_and(|ed| ed.dir == dir && ed.writable) || self.show_source {
            return None;
        }
        let id = nocturne_store::tree::read_node(dir)?.id;
        Some(Destination::Existing(dir.to_path_buf(), id))
    }

    // The preview reads the staged image bytes. It never writes a partial printout to the
    // notebook or uploads it through sync. Repeating while loading uses only one texture.
    pub(super) fn pdf_import_dialog(&mut self, ctx: &Context) -> bool {
        let Some(job) = &self.pdf_imports.active else { return false };
        let tokens = self.tokens;
        let (completed, total, preview) = job
            .progress
            .lock()
            .map(|mut progress| {
                progress.context.get_or_insert_with(|| ctx.clone());
                (progress.completed, progress.total, progress.preview.clone())
            })
            .unwrap_or_default();
        let title = job.path.file_name().unwrap_or_default().to_string_lossy();
        let res = modal::Modal::new("pdf-import-progress", tl_id!("ui.paper.pdf_import"))
            .width(720.0)
            .max_height_fraction(0.94)
            .closable(false)
            .show_with_footer(
                ctx,
                &tokens,
                |ui| {
                    ui.label(egui::RichText::new(title).color(tokens.strong));
                    if total == 0 {
                        ui.label(tl_id!("ui.paper.pdf_import_preparing"));
                    } else {
                        ui.add(egui::ProgressBar::new(completed as f32 / total as f32).fill(tokens.accent).show_percentage());
                        ui.label(crate::i18n::format_message_id(
                            "ui.paper.pdf_import_progress",
                            &[("completed", &completed.to_string()), ("total", &total.to_string())],
                        ));
                    }
                    if let Some(bytes) = preview {
                        ui.add(egui::Image::from_bytes(job.uri.clone(), bytes).max_width(ui.available_width()).maintain_aspect_ratio(true));
                    }
                },
                |ui| modal::touch_button(ui, tl_id!("ui.cancel_import"), modal::ButtonKind::Secondary, true, &tokens).clicked(),
            );
        if res.closed || res.inner.1 {
            self.say(tl_id!("ui.paper.pdf_import_cancelled"));
            self.cancel_pdf_import(ctx);
            // Handle a result that was already waiting before Escape.
            ctx.request_repaint();
            return false;
        }
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Disconnected) => Err(tl_id!("ui.paper.pdf_import_failed").into()),
            Err(TryRecvError::Empty) => return true,
        };
        let Some(job) = self.pdf_imports.active.take() else { return false };
        ctx.forget_image(&job.uri);
        let result = result.and_then(|rendered| self.finish_pdf_import(&job.destination, &rendered)).map(Some);
        if let Err(error) = &result {
            self.complain(&crate::i18n::format_message_id("ui.paper.pdf_import_error", &[("error", error)]));
        }
        if matches!(&job.destination, Destination::New { shared: true, .. }) {
            self.pdf_imports.settle(job.path.clone(), job.revision.clone(), result);
        }
        ctx.request_repaint();
        false
    }

    fn finish_pdf_import(&mut self, destination: &Destination, rendered: &printout::Rendered) -> Result<PathBuf, String> {
        let unavailable = || tl_id!("ui.paper.pdf_import_destination").to_string();
        self.save_now();
        if self.is_dirty() {
            return Err(self.status.clone());
        }
        match destination {
            Destination::Existing(path, id) => {
                if !matches!(self.existing_pdf_destination(path), Some(Destination::Existing(_, current)) if current == *id) {
                    return Err(unavailable());
                }
                self.commit_printout(path, rendered)?;
                Ok(path.clone())
            }
            Destination::New { parent, title, shared } => {
                if !parent.current(&self.session) {
                    return Err(unavailable());
                }
                let section = &parent.path;
                let old_page = self.editor.as_ref().map(|ed| ed.dir.clone());
                let page = if let Some(title) = title {
                    let format = self.session.settings.global_format().0;
                    let args = params(&[("parent", &path_str(section)), ("kind", "page"), ("title", title), ("format", format.id())]);
                    let Some(Output::Path(page)) = self.run("node.create", &args) else { return Err(unavailable()) };
                    self.open_page(&page);
                    page
                } else {
                    self.create_page_in(section).ok_or_else(unavailable)?
                };
                if let Err(error) = self.commit_printout(&page, rendered) {
                    if self.editor.as_ref().is_some_and(|editor| editor.dir == page) {
                        if let Some(old_page) = old_page {
                            self.open_page(&old_page);
                        } else {
                            self.close_to_library();
                        }
                    }
                    self.rollback_pdf_note(&page);
                    return Err(error);
                }
                self.backstage = None;
                if *shared {
                    self.ink_insert();
                }
                Ok(page)
            }
        }
    }

    /// The note may have been created in an opened notebook outside the default root.
    pub(in crate::app) fn rollback_pdf_note(&mut self, page: &Path) {
        let remove = || -> Result<(), String> {
            let resolved = self.session.resolve(&path_str(page)).map_err(|error| error.to_string())?;
            let notebook = notebook_for(&resolved).ok_or_else(|| "could not find the note's notebook".to_owned())?;
            nocturne_store::ops::delete_node(&notebook, &resolved).map_err(|error| error.to_string())?;
            Ok(())
        };
        if let Err(error) = remove() {
            log::warn!("could not roll back PDF note {page:?}: {error}");
        }
        self.session.refresh();
    }

    pub(super) fn commit_printout(&mut self, dir: &Path, rendered: &printout::Rendered) -> Result<(), String> {
        if self.editor.as_ref().is_none_or(|ed| ed.dir != dir || !ed.writable) {
            return Err(tl_id!("ui.paper.pdf_import_destination").into());
        }
        let staged = nocturne_store::assets::stage_printout(dir, rendered.original(), rendered.pages()).map_err(|error| error.to_string())?;
        let name = rendered.original().file_name().unwrap_or_default().to_string_lossy();
        let link = staged.original();
        let Some(file_name) = link.strip_prefix("assets/") else { return Err(tl_id!("ui.paper.pdf_import_destination").into()) };
        let icon = attachment_icon_link(dir, file_name);
        let mut added = vec![Block::Paragraph(vec![
            Span { link: Some(link.clone()), image: Some(icon), ..Span::default() },
            Span { text: name.to_string(), link: Some(link), ..Span::default() },
        ])];
        added.extend(staged.sheets().enumerate().map(|(index, src)| Block::Image {
            alt: format!("{} {}", tl_id!("ui.page"), index + 1),
            src,
            width: None,
            height: None,
        }));
        self.commit_pdf_blocks(dir, added, true)?;
        staged.commit();
        self.say(crate::i18n::format_message_id(
            "ui.inserted_name_and_count_printout_pages",
            &[("name", &name), ("count", &rendered.pages().len().to_string())],
        ));
        Ok(())
    }

    /// Apply a PDF insertion and any moved layout metadata in one page write, before
    /// changing the live editor or its undo history.
    pub(super) fn commit_pdf_blocks(&mut self, dir: &Path, added: Vec<Block>, wide: bool) -> Result<(), String> {
        let Some(ed) = self.editor.as_mut().filter(|ed| ed.dir == dir && ed.writable) else {
            return Err(tl_id!("ui.paper.pdf_import_destination").into());
        };
        let mut blocks = ed.blocks.clone();
        let mut boxes = ed.boxes.clone();
        let mut columns = ed.columns.clone();
        let mut justified = ed.justified.clone();
        let sheet = boxes.first().map_or(360.0, |c| c.width);
        let mut moved = (false, false);
        if let Some((index, at)) =
            ed.caret.as_ref().and_then(|c| nocturne_model::container::place(&boxes, c.block).map(|(index, _)| (index, c.block + 1)))
        {
            boxes[index].blocks += added.len();
            if wide {
                boxes[index].width = boxes[index].width.max(sheet);
            }
            for offset in 0..added.len() {
                moved.0 |= columns.insert_block(at + offset);
                moved.1 |= justified.insert_block(at + offset);
            }
            blocks.splice(at..at, added);
        } else {
            let below = ed.content_bottom.unwrap_or_else(|| boxes.iter().map(|c| c.y + 60.0).fold(0.0, f32::max));
            boxes = nocturne_model::container::append(&boxes, blocks.len(), added.len(), sheet, below, 12.0);
            blocks.extend(added);
        }
        let body = nocturne_formats::boxes::write(ed.format, &blocks, Some(&boxes));
        let timestamp = nocturne_store::page::save_body_with_marks(dir, &body, moved.0.then_some(&columns), moved.1.then_some(&justified))
            .map_err(|error| error.to_string())?;
        ed.columns = columns;
        ed.justified = justified;
        ed.arranged = true;
        ed.blocks = blocks;
        ed.boxes = boxes;
        ed.body = body.clone();
        ed.saved_body = body;
        ed.dirty_since = None;
        ed.last_saved = Some(timestamp);
        ed.attachments = nocturne_store::assets::list(dir);
        Self::remember_edit(ed);
        self.library_grid.invalidate_page(dir);
        self.recovery.mark_sync_pending(&self.session.settings);
        self.last_local_edit_at = Some(Instant::now());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{page, testing::TempDir};

    #[test]
    fn escape_cancels_import_without_creating_a_notebook_page() {
        let temp = TempDir::new("cancel-pdf-import");
        let mut session =
            Session::new(&temp.path().join("notebooks"), nocturne_store::Settings::at(temp.path().join("settings.toml"))).expect("session");
        let note = nocturne_engine::sample::create_sample(&mut session, None).expect("sample notebook").md_page;
        let section = note.parent().expect("section containing the sample").to_path_buf();
        let before = nocturne_store::tree::child_dirs(&section);
        let source = temp.path().join("cancel.pdf");
        std::fs::write(&source, printout::tests::sample_pdf(2)).expect("source");
        let mut app = NocturneApp::new(session);
        let destination = Destination::New { parent: ImportParent::capture(&app.session, &section).expect("parent"), title: None, shared: false };
        assert!(app.start_pdf_import(destination, Source { path: source.clone(), picked: false }));
        let cancel = Arc::clone(&app.pdf_imports.active.as_ref().expect("active import").cancel);
        let ctx = Context::default();
        let input = egui::RawInput {
            events: vec![egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }],
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input, |_| app.dialogs(&ctx));
        frame.textures_delta.clear();
        assert!(cancel.load(Ordering::Relaxed));
        assert!(app.pdf_imports.active.is_none());
        assert_eq!(nocturne_store::tree::child_dirs(&section), before);
        assert!(source.is_file(), "the original remains available for retry");
        assert!(app.pdf_imports.cancelling.is_some(), "the canceled worker keeps its slot until the queue drains it");
        let destination = Destination::New { parent: ImportParent::capture(&app.session, &section).expect("parent"), title: None, shared: false };
        assert!(
            !app.start_pdf_import(destination, Source { path: source.clone(), picked: false }),
            "an immediate retry cannot start a second worker"
        );
        app.queue_shared_pdf(section.clone(), "Retry".into(), source.clone());

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let mut frame = ctx.run_ui(egui::RawInput::default(), |_| {
                app.poll_shared_pdf_queue(&ctx);
                app.dialogs(&ctx);
            });
            frame.textures_delta.clear();
            if let Some(completion) = app.take_shared_pdf_completions().into_iter().next() {
                let page = completion.result.expect("retry succeeds").expect("saved page");
                assert_eq!(page.parent(), Some(section.as_path()));
                assert!(page::load_page(&page).expect("retry body").body.contains(".printout-002.png"));
                break;
            }
            assert!(Instant::now() < deadline, "timed out draining canceled worker or retrying import");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn failed_pdf_commit_rolls_back_the_new_page_in_an_open_external_notebook() {
        let temp = TempDir::new("external-printout-rollback");
        let settings = nocturne_store::Settings::at(temp.path().join("settings.toml"));
        let mut session = Session::new(&temp.path().join("notebooks"), settings.clone()).expect("session");
        let external = temp.path().join("external");
        let notebook = nocturne_store::ops::create_notebook(&external, "Opened elsewhere", None, &settings).expect("external notebook");
        let section = nocturne_store::ops::create_node(&notebook, "PDFs", NodeKind::Section, None, &settings).expect("section");
        session.open_notebook(&notebook).expect("open and authorize external notebook");
        let before = nocturne_store::tree::child_dirs(&section);
        let source = temp.path().join("original.pdf");
        std::fs::write(&source, printout::tests::sample_pdf(2)).expect("source");
        let rendered = printout::render(&source).expect("render");
        std::fs::remove_file(&rendered.pages()[1]).expect("lose the second sheet before publication");
        let destination = Destination::New {
            parent: ImportParent::capture(&session, &section).expect("parent"),
            title: Some("Attempted import".into()),
            shared: false,
        };
        let mut app = NocturneApp::new(session);
        assert!(app.finish_pdf_import(&destination, &rendered).is_err());
        assert_eq!(nocturne_store::tree::child_dirs(&section), before, "the failed import leaves no blank page in the external notebook");
        assert!(source.is_file());
    }

    #[test]
    fn rendered_pdf_cannot_enter_a_replacement_section_or_notebook_at_the_same_path() {
        use nocturne_store::{ops, tree};
        for replace_notebook in [false, true] {
            let temp = TempDir::new("pdf-new-parent-replaced");
            let settings = nocturne_store::Settings::at(temp.path().join("settings.toml"));
            let mut session = Session::new(&temp.path().join("notebooks"), settings.clone()).expect("session");
            let book = ops::create_notebook(session.root(), "Lab", None, &settings).expect("notebook");
            let section = ops::create_node(&book, "Papers", NodeKind::Section, None, &settings).expect("section");
            session.refresh();
            let parent = ImportParent::capture(&session, &section).expect("initial location");
            let mut app = NocturneApp::new(session);
            let source = temp.path().join("original.pdf");
            let bytes = printout::tests::sample_pdf(1);
            std::fs::write(&source, &bytes).expect("source");
            let destination = Destination::New { parent, title: None, shared: false };
            assert!(app.start_pdf_import(destination, Source { path: source.clone(), picked: false }));
            let job = app.pdf_imports.active.take().expect("worker");
            let prior = temp.path().join("previous");
            if replace_notebook {
                std::fs::rename(&book, &prior).expect("move notebook away");
                let replacement = ops::create_notebook(app.session.root(), "Lab", None, &settings).expect("replacement notebook");
                assert_eq!(replacement, book);
                // Even when the original section itself has been transferred,
                // the new notebook is not the selected destination.
                std::fs::rename(prior.join("papers"), &section).expect("reuse section");
            } else {
                std::fs::rename(&section, &prior).expect("move section away");
                let replacement = ops::create_node(&book, "Papers", NodeKind::Section, None, &settings).expect("replacement section");
                assert_eq!(replacement, section);
            }
            app.session.refresh();
            let rendered = job.result.recv_timeout(Duration::from_secs(10)).expect("worker finishes").expect("rendered PDF");
            let error = app.finish_pdf_import(&job.destination, &rendered).expect_err("reject different parent");
            assert_eq!(error, tl_id!("ui.paper.pdf_import_destination"));
            assert!(tree::child_dirs(&section).is_empty());
            assert!(tree::child_dirs(&prior).is_empty());
            assert_eq!(std::fs::read(&source).expect("source intact"), bytes);
        }
    }

    #[test]
    fn a_queued_pdf_rechecks_its_selected_parent_before_rendering() {
        use nocturne_store::{ops, tree};
        let temp = TempDir::new("pdf-queued-parent-replaced");
        let settings = nocturne_store::Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("settings");
        let mut session = Session::new(&temp.path().join("notebooks"), settings.clone()).expect("session");
        let book = ops::create_notebook(session.root(), "Notes", None, &settings).expect("notebook");
        session.refresh();
        let mut app = NocturneApp::new(session);
        let source = temp.path().join("shared.pdf");
        std::fs::write(&source, printout::tests::sample_pdf(1)).expect("source");
        app.queue_shared_pdf(book.clone(), "Notes".into(), source.clone());
        assert_eq!(app.pdf_imports.queue.len(), 1);
        std::fs::rename(&book, temp.path().join("previous")).expect("move aside");
        let replacement = ops::create_notebook(app.session.root(), "Notes", None, &settings).expect("replacement");
        assert_eq!(replacement, book);
        app.session.refresh();
        app.poll_shared_pdf_queue(&Context::default());
        assert!(!app.pdf_imports.busy());
        let completions = app.take_shared_pdf_completions();
        assert_eq!(completions.len(), 1);
        assert!(completions[0].result.is_err());
        assert!(source.is_file());
        assert!(tree::child_dirs(&book).is_empty());
    }

    #[test]
    fn complete_family_does_not_replace_an_existing_sheet() {
        let temp = TempDir::new("import-complete-pdf");
        let mut session =
            Session::new(&temp.path().join("notebooks"), nocturne_store::Settings::at(temp.path().join("settings.toml"))).expect("session");
        let note = nocturne_engine::sample::create_sample(&mut session, None).expect("sample notebook").md_page;
        let mut app = NocturneApp::new(session);
        app.open_page(&note);
        let source = temp.path().join("two-page.pdf");
        let original = printout::tests::sample_pdf(2);
        std::fs::write(&source, &original).expect("PDF");
        let destination = app.existing_pdf_destination(&note).expect("saved editable page");
        let existing_sheet = note.join("assets/two-page.pdf.printout-002.png");
        std::fs::create_dir_all(existing_sheet.parent().expect("assets folder")).expect("create assets");
        std::fs::write(&existing_sheet, b"owner asset").expect("same-named asset");
        let before = page::load_page(&note).expect("read before import");
        assert!(app.start_pdf_import(destination, Source { path: source, picked: false }));
        let job = app.pdf_imports.active.take().expect("active import");
        let rendered = job.result.recv_timeout(Duration::from_secs(10)).expect("worker finishes").expect("raster pages");
        assert_eq!(page::load_page(&note).expect("read while pending"), before);
        assert!(!note.join("assets/two-page.pdf").exists());
        app.finish_pdf_import(&job.destination, &rendered).expect("commit complete import");
        let after = page::load_page(&note).expect("read committed page");
        assert!(after.body.contains("assets/two-page-2.pdf.printout-001.png"));
        assert!(after.body.contains("assets/two-page-2.pdf.printout-002.png"));
        assert_eq!(std::fs::read(note.join("assets/two-page-2.pdf")).expect("attached bytes"), original);
        assert_eq!(std::fs::read(existing_sheet).expect("owner file"), b"owner asset");
    }
}
