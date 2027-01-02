//! Android NativeActivity has no system document picker. Users can put files
//! in the app's own Inbox via USB. Keep that folder outside the notebooks so
//! contact with the device cannot silently import, move or delete a document.

use super::{
    Dialog, FileChoice, NocturneApp,
    pdf_import::{Destination, ImportParent, Source},
};
use crate::modal::{ButtonKind, Modal, touch_button};
use egui::Context;
use nocturne_store::{NodeKind, assets, tree};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const BATCH: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Pdf,
    Picture,
    File,
}

impl Kind {
    fn accepts(self, name: &str) -> bool {
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) || name.chars().any(char::is_control) {
            return false;
        }
        match self {
            Self::Pdf => name.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdf")),
            Self::Picture => assets::media_kind(name) == assets::MediaKind::Image,
            Self::File => true,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Pdf => crate::tl_id!("ui.annotate_pdf"),
            Self::Picture => crate::tl_id!("ui.choose_a_picture"),
            Self::File => crate::tl_id!("ui.choose_a_file_to_attach"),
        }
    }
}

/// Accept only a direct real directory under the Android-provided root.
/// Recheck each time since a removable volume can change between frames.
fn directory(root: &Path, name: &str) -> io::Result<PathBuf> {
    // A disconnected volume can leave the old root pointing elsewhere. Check
    // it before creating the Inbox or Exports directory, even on first use.
    if !root.symlink_metadata()?.is_dir() || root.canonicalize()? != root {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let path = root.join(name);
    if let Err(error) = fs::create_dir(&path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    if !path.symlink_metadata()?.is_dir() || path.canonicalize()?.parent() != Some(root) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    Ok(path)
}

#[derive(PartialEq, Eq)]
struct File {
    name: String,
    size: u64,
    modified: Option<SystemTime>,
}

impl File {
    fn read(path: &Path, kind: Kind) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        if !kind.accepts(name) {
            return None;
        }
        let info = path.symlink_metadata().ok()?;
        if !info.is_file() || info.len() > assets::MAX_ASSET_BYTES {
            return None;
        }
        Some(Self { name: name.into(), size: info.len(), modified: info.modified().ok() })
    }

    fn current_path(&self, root: &Path, kind: Kind) -> Option<PathBuf> {
        let dir = directory(root, "Inbox").ok()?;
        let path = dir.join(&self.name);
        (Self::read(&path, kind).as_ref() == Some(self) && path.canonicalize().ok()?.parent() == Some(&dir)).then_some(path)
    }
}

fn list(root: &Path, kind: Kind) -> io::Result<Vec<File>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory(root, "Inbox")?)? {
        if let Some(file) = File::read(&entry?.path(), kind) {
            files.push(file);
        }
    }
    files.sort_by_cached_key(|file| file.name.to_lowercase());
    Ok(files)
}

enum Target {
    New(ImportParent),
    Page { path: PathBuf, id: String },
}

pub(super) struct Inbox {
    kind: Kind,
    target: Target,
    files: io::Result<Vec<File>>,
    offset: usize,
}

impl Inbox {
    fn destination_current(&self, app: &NocturneApp) -> bool {
        match &self.target {
            Target::New(parent) => parent.current(&app.session),
            Target::Page { path, id } => {
                tree::read_node(path).is_some_and(|node| node.kind == NodeKind::Page && node.id == *id)
                    && app.page_is_writable()
                    // In source view the on-disk body may be newer than the block
                    // editor. Attaching there would overwrite those source edits.
                    && !app.show_source
                    && !path.join("assets").is_symlink()
                    && app.editor.as_ref().is_some_and(|editor| {
                        editor.dir == *path
                            && editor.disk_identity.as_ref().map_or("", super::page_undo::NodeRef::id) == id.as_str()
                    })
            }
        }
    }
}

impl NocturneApp {
    /// The shell passes AndroidApp::external_data_path(), never a notebook or
    /// settings path. Desktop and web builds keep their existing file pickers.
    pub fn with_android_files(mut self, files: PathBuf) -> Self {
        self.android_files = files.canonicalize().ok().filter(|path| path.is_dir());
        if let Some(root) = &self.android_files {
            // Make the drop location discoverable on the first USB connection.
            // If unavailable, the dialog reports the error and offers a retry.
            let _ = directory(root, "Inbox");
        }
        self
    }

    pub(super) fn open_android_inbox(&mut self, destination: &Path, new_page: bool, kind: Kind) -> bool {
        let Some(root) = &self.android_files else { return false };
        if !new_page && self.show_source {
            self.complain(crate::tl_id!("ui.close_the_source_pane"));
            return true;
        }
        let target = if new_page {
            ImportParent::capture(&self.session, destination).map(Target::New)
        } else {
            tree::read_node(destination).map(|node| Target::Page { path: destination.into(), id: node.id })
        };
        let Some(target) = target else {
            self.complain(crate::tl_id!("ui.library.selection_changed"));
            return true;
        };
        let inbox = Inbox { kind, target, files: list(root, kind), offset: 0 };
        if inbox.destination_current(self) {
            self.dialog = Some(Dialog::AndroidInbox(inbox));
        } else {
            self.complain(crate::tl_id!("ui.library.selection_changed"));
        }
        true
    }

    pub(super) fn android_inbox_dialog(&mut self, ctx: &Context, inbox: &mut Inbox) -> bool {
        let Some(root) = &self.android_files else { return false };
        let tokens = self.tokens;
        let mut chosen = None;
        let mut refresh = false;
        let response = Modal::new("android-inbox", inbox.kind.title()).width(515.).max_height_fraction(0.94).show(ctx, &tokens, |ui| {
            ui.label(crate::tl_id!("ui.android.inbox_hint"));
            ui.add(
                egui::Label::new(egui::RichText::new("Android/data/io.github.antimajorana.nocturne/files/Inbox").monospace().color(tokens.muted))
                    .wrap(),
            );
            ui.horizontal_wrapped(|ui| {
                refresh = touch_button(ui, crate::tl_id!("ui.refresh"), ButtonKind::Secondary, true, &tokens).clicked();
                if let Ok(files) = &inbox.files
                    && files.len() > BATCH
                {
                    if touch_button(ui, crate::tl_id!("ui.previous"), ButtonKind::Secondary, inbox.offset > 0, &tokens).clicked() {
                        inbox.offset = inbox.offset.saturating_sub(BATCH);
                    }
                    ui.label(format!("{}–{} / {}", inbox.offset + 1, (inbox.offset + BATCH).min(files.len()), files.len()));
                    if touch_button(ui, crate::tl_id!("ui.next"), ButtonKind::Secondary, inbox.offset + BATCH < files.len(), &tokens).clicked() {
                        inbox.offset += BATCH;
                    }
                }
            });
            let Ok(files) = &inbox.files else {
                ui.colored_label(tokens.warn, crate::tl_id!("ui.android.inbox_error"));
                return;
            };
            if files.is_empty() {
                ui.label(crate::tl_id!("ui.android.inbox_empty"));
            }
            for (index, file) in files.iter().enumerate().skip(inbox.offset).take(BATCH) {
                let button = egui::Button::new(&file.name).wrap().min_size(egui::vec2(ui.available_width(), 44.));
                let row = ui.push_id(&file.name, |ui| ui.add(button)).inner;
                if row.gained_focus() {
                    row.scroll_to_me(None);
                }
                if row.clicked() {
                    chosen = Some(index);
                }
            }
        });
        if response.closed || response.backdrop_clicked {
            return false;
        }
        if refresh {
            inbox.files = list(root, inbox.kind);
            inbox.offset = 0;
            ctx.request_repaint();
        } else if let Some(index) = chosen {
            let path = inbox.files.as_ref().ok().and_then(|files| files.get(index)).and_then(|file| file.current_path(root, inbox.kind));
            let Some(path) = path.filter(|_| inbox.destination_current(self)) else {
                self.complain(crate::tl_id!("ui.android.inbox_changed"));
                return false;
            };
            let how = if inbox.kind == Kind::Pdf { FileChoice::Printout } else { FileChoice::Copy };
            // These are user-owned originals. In particular, the PDF worker
            // must never clean them up like temporary iOS picker copies.
            match &inbox.target {
                Target::New(parent) if inbox.kind == Kind::Pdf => {
                    let destination = Destination::New { parent: parent.clone(), title: None, shared: false };
                    self.start_pdf_import(destination, Source { path, picked: false });
                }
                Target::New(parent) => self.import_file_to_section(&parent.path, &path, how),
                Target::Page { path: page, .. } => {
                    self.add_file_interactive(page, &path, how);
                }
            }
            return false;
        }
        true
    }

    pub(super) fn export_android_picture(&mut self, name: &str, bytes: &[u8]) -> bool {
        let Some(root) = &self.android_files else { return false };
        match export_picture(root, name, bytes) {
            Ok(path) => {
                let message = crate::i18n::format_message_id("ui.saved_picture_as_path", &[("path", &self.shown(&path))]);
                self.studio_notice = Some((message.clone(), web_time::Instant::now()));
                self.say(message);
            }
            Err(error) => self.complain(&crate::i18n::format_message_id("ui.cannot_write_the_picture_error", &[("error", &error.to_string())])),
        }
        true
    }
}

fn export_picture(root: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    if !Kind::Picture.accepts(name) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let folder = directory(root, "Exports")?;
    let name = nocturne_model::names::safe_file_name(name);
    let (base, extension) = nocturne_model::names::split_extension(&name);
    for index in 1..=9999 {
        let path =
            if index == 1 { folder.join(&name) } else { folder.join(nocturne_model::names::fit_file_name(base, extension, &format!("-{index}"))) };
        let mut output = match fs::File::create_new(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        if let Err(error) = output.write_all(bytes).and_then(|()| output.sync_all()) {
            drop(output);
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        return Ok(path);
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use nocturne_store::{Settings, testing::TempDir};

    fn root(temp: &TempDir) -> PathBuf {
        let path = temp.path().join("files");
        fs::create_dir(&path).expect("files");
        path.canonicalize().expect("root")
    }

    #[test]
    fn android_inbox_filters_files_and_detects_changes_before_import() {
        let temp = TempDir::new("android-inbox-list");
        let files = root(&temp);
        let inbox = directory(&files, "Inbox").expect("folder");
        for name in ["picture.JpG", "notes.PDF", "readme.txt", ".hidden.pdf"] {
            fs::write(inbox.join(name), "data").expect("fixture");
        }
        fs::create_dir(inbox.join("folder.pdf")).expect("directory");
        let names = |kind| list(&files, kind).expect("read").into_iter().map(|f| f.name).collect::<Vec<_>>();
        assert_eq!(names(Kind::Pdf), ["notes.PDF"]);
        assert_eq!(names(Kind::Picture), ["picture.JpG"]);
        assert_eq!(names(Kind::File), ["notes.PDF", "picture.JpG", "readme.txt"]);
        let pdf = list(&files, Kind::Pdf).expect("pdf").remove(0);
        assert!(pdf.current_path(&files, Kind::Pdf).is_some());
        fs::write(inbox.join("notes.PDF"), "replacement").expect("replace");
        assert!(pdf.current_path(&files, Kind::Pdf).is_none());
    }

    #[test]
    fn android_inbox_touch_picker_copies_original_into_the_requested_page() {
        let temp = TempDir::new("android-inbox-pick");
        let files = root(&temp);
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("settings");
        let mut session = nocturne_engine::Session::new(&files.join("Nocturne"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
        let mut app = NocturneApp::new(session).with_android_files(files.clone());
        app.open_page(&sample.md_page);
        app.ribbon_act(crate::ribbon::Act::AddFile);
        let mut h = Harness::builder()
            .with_size(egui::vec2(360., 690.))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.dialogs(ui.ctx()), app);
        h.run_steps(4);
        let source = files.join("Inbox").join("handout.txt");
        fs::write(&source, "a handout").expect("source");
        h.get_by_label("Refresh").click_accesskit();
        h.run_steps(4);
        let row = h.get_by_label("handout.txt");
        assert!(row.rect().height() >= 43.9 && row.rect().right() <= 360.);
        row.click();
        h.run_steps(3);
        h.state_mut().save_page_now();
        assert_eq!(fs::read_to_string(source).expect("source intact"), "a handout");
        assert_eq!(fs::read_to_string(sample.md_page.join("assets/handout.txt")).expect("attached copy"), "a handout");
        assert!(nocturne_store::page::load_page(&sample.md_page).expect("saved").body.contains("handout.txt"));
    }

    #[test]
    fn android_inbox_imports_pictures_into_containers_without_sections() {
        use nocturne_store::ops;
        for group in [false, true] {
            let temp = TempDir::new("android-inbox-container");
            let files = root(&temp);
            let settings = Settings::at(temp.path().join("settings.toml"));
            settings.set("privacy_welcome_seen", "true").expect("settings");
            let mut session = nocturne_engine::Session::new(&files.join("Nocturne"), settings.clone()).expect("session");
            let book = ops::create_notebook(session.root(), "Notes", None, &settings).expect("notebook");
            let target = if group { ops::create_node(&book, "Work", NodeKind::SectionGroup, None, &settings).expect("group") } else { book };
            session.refresh();
            let parent = crate::library_thumbs::target_section_for_path(session.tree(), Some(&target)).expect("library target");
            assert_eq!(parent, target);
            let mut app = NocturneApp::new(session).with_android_files(files.clone());
            let source = files.join("Inbox/diagram.png");
            image::RgbaImage::new(2, 2).save(&source).expect("image");
            assert!(app.open_android_inbox(&parent, true, Kind::Picture));
            let mut h = Harness::builder()
                .with_size(egui::vec2(360., 690.))
                .with_accessibility_check(false)
                .build_ui_state(|ui, app: &mut NocturneApp| app.dialogs(ui.ctx()), app);
            h.run_steps(4);
            h.get_by_label("diagram.png").click();
            h.run_steps(3);
            h.state_mut().save_page_now();
            let [page]: [PathBuf; 1] = tree::child_dirs(&parent).try_into().expect("one new page");
            assert_eq!(fs::read(page.join("assets/diagram.png")).expect("copy"), fs::read(source).expect("original"));
            assert!(nocturne_store::page::load_page(&page).expect("new page").body.contains("diagram.png"));
        }
    }

    #[test]
    fn android_inbox_rechecks_the_parent_after_a_library_refresh() {
        let temp = TempDir::new("android-inbox-reused-parent");
        let files = root(&temp);
        let settings = Settings::at(temp.path().join("settings.toml"));
        let mut session = nocturne_engine::Session::new(&files.join("Nocturne"), settings.clone()).expect("session");
        let book = nocturne_store::ops::create_notebook(session.root(), "Work", None, &settings).expect("notebook");
        session.refresh();
        let mut app = NocturneApp::new(session).with_android_files(files);
        assert!(app.open_android_inbox(&book, true, Kind::Pdf));
        let Some(Dialog::AndroidInbox(inbox)) = app.dialog.take() else { panic!("picker") };
        assert!(inbox.destination_current(&app));
        fs::rename(&book, temp.path().join("previous")).expect("move aside");
        let replacement = nocturne_store::ops::create_notebook(app.session.root(), "Work", None, &settings).expect("replacement");
        assert_eq!(replacement, book);
        app.session.refresh();
        assert!(!inbox.destination_current(&app));
    }

    #[test]
    fn android_picture_exports_choose_fresh_names_and_reject_paths() {
        let temp = TempDir::new("android-picture-export");
        let files = root(&temp);
        for bad in ["../escape.png", "/escape.jpg", ".hidden.png", "program.apk", r"..\other.png"] {
            assert!(export_picture(&files, bad, b"x").is_err());
        }
        let first = export_picture(&files, "chart.png", b"first").expect("first");
        let second = export_picture(&files, "chart.png", b"second").expect("second");
        assert_eq!(first, files.join("Exports/chart.png"));
        assert_eq!(second, files.join("Exports/chart-2.png"));
        assert_eq!(fs::read(first).expect("first intact"), b"first");
        assert_eq!(fs::read(second).expect("second intact"), b"second");
    }

    #[cfg(unix)]
    #[test]
    fn android_inbox_and_exports_reject_symbolic_links() {
        use std::os::unix::fs::symlink;
        let temp = TempDir::new("android-inbox-link");
        let files = root(&temp);
        let inbox = directory(&files, "Inbox").expect("folder");
        let outside = temp.path().join("outside.pdf");
        fs::write(&outside, "private").expect("file");
        symlink(outside, inbox.join("link.pdf")).expect("link");
        assert!(list(&files, Kind::File).expect("list").is_empty());
        symlink(temp.path(), files.join("Exports")).expect("link");
        assert!(export_picture(&files, "other.png", b"data").is_err());
        assert!(!temp.path().join("other.png").exists());

        fs::rename(&files, temp.path().join("disconnected")).expect("unmount");
        symlink(temp.path(), &files).expect("redirected root");
        assert!(list(&files, Kind::File).is_err());
        assert!(export_picture(&files, "other.png", b"data").is_err());
        assert!(!temp.path().join("Inbox").exists());
        assert!(!temp.path().join("Exports").exists());
    }

    #[test]
    fn android_inbox_rejects_source_edits_and_replaced_pages() {
        let temp = TempDir::new("android-inbox-target");
        let files = root(&temp);
        let mut session = nocturne_engine::Session::new(&files.join("Nocturne"), Settings::at(temp.path().join("settings.toml"))).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
        let mut app = NocturneApp::new(session).with_android_files(files);
        app.open_page(&sample.md_page);
        let mut inbox = Inbox {
            kind: Kind::File,
            target: Target::Page { path: sample.md_page.clone(), id: tree::read_node(&sample.md_page).expect("page").id },
            files: Ok(Vec::new()),
            offset: 0,
        };
        assert!(inbox.destination_current(&app));
        app.set_show_source(true);
        assert!(!inbox.destination_current(&app));
        app.set_show_source(false);
        let old_page = temp.path().join("previous");
        fs::rename(&sample.md_page, old_page).expect("moved");
        fs::rename(&sample.html_page, &sample.md_page).expect("replacement");
        assert!(!inbox.destination_current(&app));
        // Even a picker opened after the replacement must not attach to an
        // unrelated page at the editor's stale path.
        inbox.target = Target::Page { path: sample.md_page.clone(), id: tree::read_node(&sample.md_page).expect("replacement").id };
        assert!(!inbox.destination_current(&app));
    }
}
