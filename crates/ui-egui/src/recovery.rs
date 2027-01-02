//! Notebook safety tools. Disk scans and archive operations run off the UI thread.
use super::{Dialog, Instant, NocturneApp};
use crate::{
    modal::{ButtonKind, Modal, touch_button},
    tl_id,
};
use egui::{self, Context};
use nocturne_engine::{conflicts, recovery as backups};
use nocturne_model::time;
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

#[path = "recovery/history.rs"]
mod history;
pub(super) use history::VersionView;
#[path = "recovery/inspect.rs"]
mod inspect;
#[path = "recovery/resume.rs"]
mod resume;
#[path = "recovery/view.rs"]
mod view;

fn stamp(iso: &str) -> String {
    time::long_from_iso(iso).unwrap_or_else(|| iso.to_owned())
}
fn size(bytes: u64) -> String {
    crate::i18n::format_message_id("ui.size_kb", &[("size", &bytes.div_ceil(1024).to_string())])
}

#[derive(Default, Copy, Clone, PartialEq, Eq)]
enum Tab {
    #[default]
    Backups,
    Conflicts,
    Check,
}

#[derive(Default)]
pub(super) struct Panel {
    root: PathBuf,
    tab: Tab,
    reviewed: BTreeSet<String>,
    show_reviewed: bool,
    confirm_delete: Option<String>,
    inspection: Option<inspect::Inspection>,
    last_sync: Option<String>,
    auto: bool,
    refresh: bool,
}

#[derive(Default)]
struct Results {
    root: PathBuf,
    archives: Vec<backups::Backup>,
    conflicts: Vec<conflicts::Conflict>,
    conflicts_current: bool,
    comparison: Option<(String, String, String)>,
    check: Option<nocturne_store::check::Report>,
}
struct Job {
    root: PathBuf,
    rx: mpsc::Receiver<io::Result<Outcome>>,
    publishing: bool,
    scan_invalidated: bool,
}
#[derive(Default)]
pub(super) struct State {
    journal: resume::Journal,
    pub(super) sync_pending: bool,
    /// Notebook IDs stay pending when closed or renamed. Only an open
    /// notebook can be a destination for the review button.
    pending_review: BTreeSet<String>,
    job: Option<Job>,
    results: Results,
    next_auto: Option<Instant>,
    checked_today: BTreeSet<PathBuf>,
    checked_date: String,
    message: Option<(String, bool)>,
}
impl State {
    pub(super) fn has_pending_conflicts(&self) -> bool {
        !self.pending_review.is_empty()
    }

    pub(super) fn pending_notebook<'a>(&self, session: &'a nocturne_engine::Session) -> Option<&'a PathBuf> {
        if !self.has_pending_conflicts() {
            return None;
        }
        session.tree().iter().find(|book| self.pending_review.contains(&book.info.id)).map(|book| &book.path)
    }

    pub(super) fn has_pending_conflicts_for(&self, session: &nocturne_engine::Session, root: &Path) -> bool {
        session.tree().iter().any(|book| book.path == root && self.pending_review.contains(&book.info.id))
    }

    fn update_review(&mut self, p: &Panel, session: &nocturne_engine::Session) {
        if self.results.conflicts_current
            && self.results.root == p.root
            && let Some(book) = session.tree().iter().find(|book| book.path == p.root)
        {
            if self.results.conflicts.iter().all(|row| p.reviewed.contains(&row.digest)) {
                self.pending_review.remove(&book.info.id);
            } else {
                self.pending_review.insert(book.info.id.clone());
            }
            self.persist_review(session);
        }
    }

    pub(super) fn working_on(&self, path: &Path) -> bool {
        self.job.as_ref().is_some_and(|job| job.root == path)
    }

    pub(super) fn working(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn publishing(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.publishing)
    }
}
enum Task {
    List,
    Create,
    Daily,
    Restore(String),
    Inspect(String),
    RestoreItem {
        id: String,
        digest: String,
        entry: String,
        title: String,
    },
    Delete(String),
    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    Export(String, PathBuf),
    Scan,
    Compare(conflicts::Conflict),
    Recover(conflicts::Conflict, String),
    Check,
}
enum Outcome {
    List(Vec<backups::Backup>),
    Created(bool),
    Skipped,
    Restored(PathBuf),
    Inspected(backups::BackupContents),
    RestoredItem(PathBuf),
    Deleted,
    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    Exported(PathBuf),
    Scan(Vec<conflicts::Conflict>),
    Compared(String, String, String),
    Recovered(PathBuf, String),
    Checked(nocturne_store::check::Report),
}

fn perform(root: &Path, task: Task) -> io::Result<Outcome> {
    use Outcome as O;
    match task {
        Task::List => backups::backups(root).map(O::List),
        Task::Create => backups::create_backup(root, false).map(|_| O::Created(false)),
        Task::Daily => {
            if !backups::daily_due(root)? {
                return Ok(O::Skipped);
            }
            backups::create_backup(root, true).map(|_| O::Created(true))
        }
        Task::Inspect(id) => backups::inspect_backup(root, &id).map(O::Inspected),
        Task::RestoreItem { id, digest, entry, title } => backups::restore_item(root, &id, &digest, &entry, &title).map(O::RestoredItem),
        Task::Restore(id) => backups::restore_backup(root, &id).map(O::Restored),
        Task::Delete(id) => backups::delete_backup(root, &id).map(|_| O::Deleted),
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        Task::Export(id, path) => backups::export_backup(root, &id, &path).map(|_| O::Exported(path)),
        Task::Scan => conflicts::list(root).map(O::Scan),
        Task::Compare(c) => conflicts::preview(root, &c).map(|(a, b)| {
            if c.original.file_name().is_some_and(|name| name == "index.md") {
                let body = |s: &str| nocturne_formats::frontmatter::split_front(s).1;
                let (left, right) = (body(&a), body(&b));
                // Keep the headers visible when they contain the only difference.
                if left != right {
                    return O::Compared(c.digest, left, right);
                }
            }
            O::Compared(c.digest, a, b)
        }),
        Task::Recover(c, title) => conflicts::recover(root, &c, &title).map(|path| O::Recovered(path, c.digest)),
        Task::Check => Ok(O::Checked(nocturne_store::check::check_tree(root))),
    }
}

fn settings_key(root: &Path, kind: &str) -> Option<String> {
    let id = nocturne_store::tree::read_node(root)?.id;
    (!id.is_empty() && id.len() <= 128 && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')))
        .then(|| format!("recovery_{kind}_{id}"))
}

impl NocturneApp {
    fn recovery_root(&self) -> PathBuf {
        let here = self.editor.as_ref().map(|ed| &ed.dir).or_else(|| match self.library_grid.scope() {
            Some(crate::library_grid::LibraryScope::Node(path)) => Some(path),
            _ => self.selected.as_ref(),
        });
        let tree = self.session.tree();
        tree.iter()
            .find(|book| here.is_some_and(|p| p.starts_with(&book.path)))
            .or_else(|| tree.first())
            .map(|book| book.path.clone())
            .unwrap_or_default()
    }

    fn set_recovery_book(&mut self, p: &mut Panel, root: PathBuf) {
        p.root = root;
        p.confirm_delete = None;
        p.inspection = None;
        p.show_reviewed = false;
        p.auto = self.daily_enabled(&p.root);
        p.reviewed = settings_key(&p.root, "reviewed")
            .and_then(|k| self.session.settings.get(&k))
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        p.refresh = p.tab != Tab::Check;
        self.recovery.results = Results { root: p.root.clone(), ..Results::default() };
    }

    fn daily_enabled(&self, root: &Path) -> bool {
        settings_key(root, "daily").and_then(|k| self.session.settings.get(&k)).as_deref() == Some("true")
    }

    fn recovery_sync_summary(&self) -> Option<String> {
        let (when, summary) = nocturne_engine::SyncConfig::last_sync_info(&self.session.settings);
        summary.map(|text| match when.and_then(|ts| i64::try_from(ts).ok()) {
            Some(ts) => format!("{} · {text}", stamp(&time::iso_from_secs(ts))),
            None => text,
        })
    }

    pub(super) fn refresh_recovery_sync(&mut self) {
        if matches!(self.dialog, Some(Dialog::Recovery(_))) {
            let summary = self.recovery_sync_summary();
            if let Some(Dialog::Recovery(panel)) = &mut self.dialog {
                panel.last_sync = summary;
            }
        }
    }

    pub(super) fn note_sync_conflicts(&mut self, paths: &[String]) {
        // A transfer covers the entire library, even notebooks put away
        // locally. Resolve each affected root once and never scan its pages.
        let roots: BTreeSet<_> = paths
            .iter()
            .filter_map(|path| {
                let std::path::Component::Normal(name) = Path::new(path).components().next()? else { return None };
                Some(self.session.root().join(name))
            })
            .collect();
        for root in roots {
            let id = self.session.tree().iter().find(|book| book.path == root).map(|book| book.info.id.clone()).or_else(|| {
                if !std::fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
                    return None;
                }
                nocturne_store::tree::read_node(&root).filter(|n| n.kind == nocturne_store::NodeKind::Notebook).map(|n| n.id)
            });
            let Some(id) = id.filter(|id| !id.is_empty()) else { continue };
            self.recovery.pending_review.insert(id);
            // A scan started before this transfer cannot clear the new alert.
            if self.recovery.results.root == root {
                self.recovery.results.conflicts_current = false;
            }
            if let Some(job) = &mut self.recovery.job
                && job.root == root
            {
                job.scan_invalidated = true;
            }
            if let Some(Dialog::Recovery(panel)) = &mut self.dialog
                && panel.tab == Tab::Conflicts
                && panel.root == root
            {
                panel.refresh = true;
            }
        }
        self.recovery.persist_review(&self.session);
    }

    pub(super) fn open_recovery(&mut self, review: bool) {
        let last_sync = self.recovery_sync_summary();
        let pending = self.recovery.pending_notebook(&self.session);
        let tab = if review || pending.is_some() { Tab::Conflicts } else { Tab::Backups };
        let mut panel = Panel { tab, last_sync, ..Panel::default() };
        self.set_recovery_book(&mut panel, pending.cloned().unwrap_or_else(|| self.recovery_root()));
        self.dialog = Some(Dialog::Recovery(Box::new(panel)));
    }

    fn recovery_error(&mut self, error: impl ToString) {
        let text = error.to_string();
        self.complain(&text);
        self.recovery.message = Some((text, true));
    }

    fn mark_reviewed(&mut self, p: &mut Panel, digest: String, reviewed: bool) {
        let Some(key) = settings_key(&p.root, "reviewed") else {
            self.recovery_error(tl_id!("ui.recovery.bad_book"));
            return;
        };
        let mut set = p.reviewed.clone();
        set.retain(|d| self.recovery.results.conflicts.iter().any(|c| &c.digest == d));
        if reviewed {
            set.insert(digest);
        } else {
            set.remove(&digest);
        }
        let text = set.iter().cloned().collect::<Vec<_>>().join(" ");
        match self.session.settings.set(&key, &text) {
            Ok(()) => {
                p.reviewed = set;
                self.recovery.update_review(p, &self.session);
                self.recovery.results.comparison = None;
            }
            Err(e) => self.recovery_error(e),
        }
    }

    fn start_recovery(&mut self, ctx: &Context, root: &Path, task: Task) {
        if self.recovery.job.is_some() || !self.session.tree().iter().any(|b| b.path == root) {
            return;
        }
        // Keep sync out of both sides of the snapshot boundary. Otherwise a
        // new transfer could begin between the initial and final scans.
        let publishing = matches!(task, Task::Create | Task::Daily | Task::Restore(_) | Task::RestoreItem { .. } | Task::Recover(..));
        if publishing {
            if self.sync_job.is_some() {
                self.recovery_error(tl_id!("ui.kdrive_sync_in_progress"));
                return;
            }
            if !matches!(task, Task::Daily) {
                self.save_now();
            }
            if self.is_dirty() {
                self.recovery_error(self.status.clone());
                return;
            }
        }
        if !matches!(task, Task::List | Task::Daily) {
            self.recovery.message = None;
        }
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let book = root.to_owned();
        let work = move || {
            let _ = tx.send(perform(&book, task));
            wake.request_repaint();
        };
        #[cfg(target_arch = "wasm32")]
        work();
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = std::thread::Builder::new().name("notebook-recovery".to_owned()).spawn(work) {
            self.recovery_error(e);
            return;
        }
        self.recovery.job = Some(Job { root: root.to_owned(), rx, publishing, scan_invalidated: false });
        ctx.request_repaint();
    }

    pub(super) fn poll_recovery(&mut self, ctx: &Context) {
        let Some(job) = self.recovery.job.as_ref() else {
            // Only the active notebook is eligible. Idle checks are throttled even
            // when the setting is off, and never run while a sync is applying.
            if !self.session_only_storage && self.dialog.is_none() && self.sync_job.is_none() && !self.is_dirty() {
                let now = Instant::now();
                let idle_at = self.last_local_edit_at.map_or(now, |at| at + Duration::from_secs(8));
                let check_at = self.recovery.next_auto.unwrap_or(now).max(idle_at);
                if check_at > now {
                    ctx.request_repaint_after(check_at - now);
                    return;
                }
                let book = self.recovery_root();
                let interval = Duration::from_secs(60);
                self.recovery.next_auto = Some(now + interval);
                ctx.request_repaint_after(interval);
                let date = time::iso_now().chars().take(10).collect::<String>();
                if self.recovery.checked_date != date {
                    self.recovery.checked_today.clear();
                    self.recovery.checked_date = date;
                }
                if !book.as_os_str().is_empty() && !self.recovery.checked_today.contains(&book) && self.daily_enabled(&book) {
                    self.start_recovery(ctx, &book, Task::Daily);
                }
            }
            return;
        };
        let result = match job.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(300));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(io::Error::other(tl_id!("ui.recovery.interrupted"))),
        };
        let root = job.root.clone();
        let scan_invalidated = job.scan_invalidated;
        self.recovery.job = None;
        if matches!(result, Ok(Outcome::Created(true) | Outcome::Skipped)) {
            self.recovery.checked_today.insert(root.clone());
        }
        let current = self.recovery.results.root == root;
        let mut refresh = false;
        let mut reviewed = None;
        use Outcome as O;
        let message = match result {
            Err(e) => {
                self.recovery_error(e);
                return;
            }
            Ok(O::Inspected(contents)) => {
                if current
                    && let Some(Dialog::Recovery(panel)) = &mut self.dialog
                    && panel.tab == Tab::Backups
                    && panel.root == root
                {
                    panel.inspection = Some(inspect::Inspection::new(contents));
                }
                None
            }
            Ok(O::List(rows)) => {
                // A manual refresh can reveal a deleted or damaged daily
                // archive. Let the next idle check replace it without a restart.
                if !rows.iter().any(|b| b.automatic && b.problem.is_none() && b.created.get(..10) == Some(self.recovery.checked_date.as_str())) {
                    self.recovery.checked_today.remove(&root);
                    self.recovery.next_auto = None;
                }
                if current {
                    self.recovery.results.archives = rows;
                }
                None
            }
            Ok(O::Scan(rows)) => {
                if current && !scan_invalidated {
                    self.recovery.results.conflicts = rows;
                    self.recovery.results.conflicts_current = true;
                    if let Some(Dialog::Recovery(p)) = &self.dialog {
                        self.recovery.update_review(p, &self.session);
                    }
                    self.recovery.results.comparison = None;
                }
                None
            }
            Ok(O::Checked(report)) => {
                if current {
                    self.recovery.results.check = Some(report);
                }
                None
            }
            Ok(O::Compared(id, a, b)) => {
                if current {
                    self.recovery.results.comparison = Some((id, a, b));
                }
                None
            }
            Ok(O::Skipped) => None,
            Ok(O::Created(auto)) => {
                refresh = true;
                (!auto).then(|| tl_id!("ui.recovery.created").to_owned())
            }
            Ok(O::Deleted) => {
                self.recovery.checked_today.remove(&root);
                self.recovery.next_auto = None;
                refresh = true;
                Some(tl_id!("ui.recovery.deleted").to_owned())
            }
            #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
            Ok(O::Exported(path)) => {
                #[cfg(target_os = "ios")]
                let name = format!("Backups/{}", path.file_name().unwrap_or_default().to_string_lossy());
                #[cfg(not(target_os = "ios"))]
                let name = self.shown(&path);
                Some(crate::i18n::format_message_id("ui.recovery.exported", &[("file", &name)]))
            }
            Ok(outcome @ (O::Recovered(..) | O::RestoredItem(_) | O::Restored(_))) => {
                let path = match outcome {
                    O::Recovered(page, id) => {
                        reviewed = Some(id);
                        page
                    }
                    O::RestoredItem(page) => {
                        if current
                            && let Some(Dialog::Recovery(panel)) = &mut self.dialog
                            && panel.root == root
                            && let Some(view) = panel.inspection.as_mut()
                        {
                            view.recovered = Some(page.clone());
                        }
                        page
                    }
                    O::Restored(book) => {
                        if !book.starts_with(self.session.root())
                            && let Err(e) = self.session.open_notebook(&book)
                        {
                            self.recovery_error(e);
                            return;
                        }
                        book
                    }
                    _ => return,
                };
                self.session.refresh();
                self.library_grid.invalidate_all();
                self.recovery.mark_sync_pending(&self.session.settings);
                self.last_local_edit_at = Some(Instant::now());
                Some(crate::i18n::format_message_id("ui.recovery.kept", &[("name", &self.shown(&path))]))
            }
        };
        if let Some(text) = message {
            self.say(text.clone());
            self.recovery.message = Some((text, false));
        }
        if current && let Some(Dialog::Recovery(mut p)) = self.dialog.take_if(|d| matches!(d, Dialog::Recovery(_))) {
            if refresh && p.tab == Tab::Backups {
                p.refresh = true;
            }
            if let Some(id) = reviewed {
                self.mark_reviewed(&mut p, id, true);
            }
            self.dialog = Some(Dialog::Recovery(p));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable as _};
    use nocturne_store::{Settings, page, testing::TempDir};

    fn setup() -> (TempDir, NocturneApp, nocturne_engine::sample::Sample) {
        let t = TempDir::new("recovery-app");
        let settings = Settings::at(t.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let mut session = nocturne_engine::Session::new(&t.path().join("notes"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample notebook");
        let mut app = NocturneApp::new(session);
        app.open_page(&sample.md_page);
        (t, app, sample)
    }

    fn complete(app: &mut NocturneApp, ctx: &Context) {
        let start = Instant::now();
        while app.recovery.job.is_some() {
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(5));
            app.poll_recovery(ctx);
        }
        assert!(!app.status_is_error, "{}", app.status);
    }

    fn wait_for_sync(app: &mut NocturneApp, ctx: &Context) {
        let start = Instant::now();
        while app.sync_job.is_some() {
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(5));
            app.poll_sync(ctx);
        }
    }

    fn restart(app: &NocturneApp) -> NocturneApp {
        let session = nocturne_engine::Session::new(app.session.root(), app.session.settings.clone()).expect("reopen library");
        NocturneApp::new(session)
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn offline_edits_survive_restart_and_only_retire_after_a_completed_drive_sync() {
        let (tmp, mut app, sample) = setup();
        let zip = tmp.path().join("library.zip");
        let ctx = Context::default();
        nocturne_engine::sync::DriveFile::create(&zip, app.session.root()).expect("document");
        let config = serde_json::json!({"command":"sync.configure","params":{"provider":"google_drive","sync_file":zip}});
        app.control_method(&ctx, "engine.execute", &config).expect("connect");
        let offline = tmp.path().join("unavailable.zip");
        std::fs::rename(&zip, &offline).expect("disconnect document");
        app.set_body("Edited offline\n");
        app.save_page_now();
        assert_eq!(page::load_page(&sample.md_page).expect("saved locally").body, "Edited offline\n");
        let mut app = restart(&app);
        assert!(app.recovery.sync_pending, "unsent edits must survive quitting the app");
        app.sync_now(&ctx);
        wait_for_sync(&mut app, &ctx);
        assert!(app.folio.sync_failure.is_some(), "the document is unavailable");
        let mut app = restart(&app);
        assert!(app.recovery.sync_pending, "failed transfers must not clear the pending status");
        std::fs::rename(&offline, &zip).expect("reconnect document");
        let other = nocturne_engine::Session::new(&tmp.path().join("other"), app.session.settings.clone()).expect("another root");
        assert!(!NocturneApp::new(other).recovery.sync_pending, "do not leak status across libraries");
        app.sync_now(&ctx);
        assert!(restart(&app).recovery.sync_pending, "starting the worker does not acknowledge the edits");
        wait_for_sync(&mut app, &ctx);
        assert!(app.folio.sync_failure.is_none(), "{}", app.status);
        assert!(!restart(&app).recovery.sync_pending, "the successful transfer acknowledged all changes");
        app.open_page(&sample.md_page);
        app.set_body("Another pending edit\n");
        app.save_page_now();
        app.sync_now(&ctx);
        app.set_body("Changed while the transfer is running\n");
        app.save_page_now();
        wait_for_sync(&mut app, &ctx);
        assert!(restart(&app).recovery.sync_pending, "a live edit during sync needs the next transfer");
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn a_partial_drive_apply_exposes_conflicts_before_retry_and_after_restart() {
        let (tmp, mut app, sample) = setup();
        let ctx = Context::default();
        let zip = tmp.path().join("shared.zip");
        nocturne_engine::sync::DriveFile::create(&zip, app.session.root()).expect("drive document");
        let config = serde_json::json!({"command":"sync.configure","params":{"provider":"google_drive","sync_file":zip}});
        app.control_method(&ctx, "engine.execute", &config).expect("connect");
        app.sync_now(&ctx);
        wait_for_sync(&mut app, &ctx);
        assert!(app.folio.sync_failure.is_none(), "{}", app.status);
        assert!(!restart(&app).recovery.sync_pending, "successful first sync");
        app.sync_now(&ctx);
        assert!(restart(&app).recovery.sync_pending, "an interrupted download-only pass needs a retry too");
        wait_for_sync(&mut app, &ctx);
        assert!(!restart(&app).recovery.sync_pending, "completed download-only pass");
        let remote_root = tmp.path().join("other");
        let mut other = nocturne_engine::Session::new(&remote_root, Settings::at(tmp.path().join("remote/settings.toml"))).expect("other device");
        let params = super::super::params(&[("provider", "google_drive"), ("sync_file", &zip.to_string_lossy())]);
        other.run("sync.configure", &params).expect("connect second library");
        other.run("sync.now", &Default::default()).expect("download");
        let remote = remote_root.join(sample.md_page.strip_prefix(app.session.root()).expect("relative page"));
        page::save_body(&remote, "Remote draft").expect("remote edit");
        let obstruction = "z-later-download.bin";
        std::fs::write(remote.join(obstruction), b"remote bytes").expect("remote file");
        other.run("sync.now", &Default::default()).expect("upload");
        app.set_body("My draft");
        app.save_now();
        let blocker = sample.md_page.join(obstruction);
        std::fs::create_dir(&blocker).expect("block a later download");
        app.sync_now(&ctx);
        wait_for_sync(&mut app, &ctx);
        assert!(app.folio.sync_failure.is_some(), "later file blocked");
        assert!(app.recovery.has_pending_conflicts_for(&app.session, &sample.notebook));
        assert_eq!(app.body(), Some("My draft"));
        assert!(app.recovery.sync_pending);
        let mut app = restart(&app);
        assert!(app.recovery.has_pending_conflicts_for(&app.session, &sample.notebook));
        assert!(app.recovery.sync_pending);
        std::fs::remove_dir(&blocker).expect("unblock");
        app.sync_now(&ctx);
        wait_for_sync(&mut app, &ctx);
        assert!(app.folio.sync_failure.is_none(), "{}", app.status);
        assert_eq!(std::fs::read(blocker).expect("retried file"), b"remote bytes");
        assert_eq!(conflicts::list(&sample.notebook).expect("conflicts").len(), 1);
        assert_eq!(page::load_page(&sample.md_page).expect("current").body, "My draft");
    }

    #[test]
    fn closing_a_notebook_hides_but_preserves_new_and_existing_conflict_alerts() {
        let (_tmp, mut app, sample) = setup();
        app.close_to_library();
        let book = super::super::params(&[("path", &sample.notebook.to_string_lossy())]);
        let page = super::super::params(&[("path", &sample.md_page.to_string_lossy())]);
        app.run("notebook.close", &book).expect("close notebook");
        let conflict = sample.md_page.join("index.conflict-123456.md");
        std::fs::copy(sample.md_page.join("index.md"), &conflict).expect("copy delivered to a closed notebook");
        let relative = conflict.strip_prefix(app.session.root()).expect("within library").to_string_lossy().to_string();
        app.note_sync_conflicts(&[relative]);
        assert!(app.recovery.has_pending_conflicts());
        assert!(app.recovery.pending_notebook(&app.session).is_none(), "no dead-end action on a closed notebook");
        let mut app = restart(&app);
        app.run("notebook.open", &book).expect("open notebook");
        assert_eq!(app.recovery.pending_notebook(&app.session), Some(&sample.notebook));
        app.run("notebook.close", &book).expect("close again");
        app.note_sync_conflicts(&[]);
        let mut app = restart(&app);
        app.run("open.page", &page).expect("reopen through page");
        assert!(!app.recovery.sync_pending, "navigation must never queue uploads");
        app.open_recovery(false);
        let Some(Dialog::Recovery(panel)) = app.dialog else { panic!("review") };
        assert!(panel.tab == Tab::Conflicts);
        assert_eq!(panel.root, sample.notebook);
    }

    #[test]
    fn pending_marker_precedes_autosave_acknowledgement() {
        let (_tmp, mut app, sample) = setup();
        app.set_body("Autosaved changes\n");
        app.save_in_background();
        assert!(restart(&app).recovery.sync_pending, "relaunch before the UI drains the worker");
        app.take_saves(true);
        assert_eq!(page::load_page(&sample.md_page).expect("local page").body, "Autosaved changes\n");
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn control_sync_acknowledges_local_edits_only_on_success() {
        let (tmp, mut app, _) = setup();
        let zip = tmp.path().join("library.zip");
        let ctx = Context::default();
        let sync = serde_json::json!({"command":"sync.now"});
        app.set_body("Local edit\n");
        assert!(app.control_method(&ctx, "engine.execute", &sync).is_err());
        assert!(restart(&app).recovery.sync_pending);
        nocturne_engine::sync::DriveFile::create(&zip, app.session.root()).expect("document");
        let config = serde_json::json!({"command":"sync.configure","params":{"provider":"google_drive","sync_file":zip}});
        app.control_method(&ctx, "engine.execute", &config).expect("connect");
        app.control_method(&ctx, "engine.execute", &sync).expect("sync");
        assert!(!restart(&app).recovery.sync_pending);
    }

    #[test]
    fn conflict_status_returns_on_launch_until_every_copy_is_reviewed() {
        let (_tmp, mut app, sample) = setup();
        let conflict = sample.md_page.join("index.conflict-123456.md");
        std::fs::copy(sample.md_page.join("index.md"), &conflict).expect("conflict copy");
        let relative = conflict.strip_prefix(app.session.root()).expect("within library").to_string_lossy().to_string();
        app.note_sync_conflicts(&[relative]);
        let mut app = restart(&app);
        assert!(app.recovery.has_pending_conflicts_for(&app.session, &sample.notebook));
        app.open_recovery(false);
        let Some(Dialog::Recovery(mut p)) = app.dialog.take() else { panic!("review") };
        assert!(p.tab == Tab::Conflicts);
        let ctx = Context::default();
        app.start_recovery(&ctx, &p.root, Task::Scan);
        complete(&mut app, &ctx);
        let digest = app.recovery.results.conflicts[0].digest.clone();
        app.mark_reviewed(&mut p, digest.clone(), true);
        assert!(!restart(&app).recovery.has_pending_conflicts());
        app.mark_reviewed(&mut p, digest, false);
        assert!(restart(&app).recovery.has_pending_conflicts(), "undoing a review must restore the warning");
    }

    #[test]
    fn idle_backup_schedules_a_wakeup_and_only_writes_once() {
        let (_t, mut app, sample) = setup();
        let ctx = Context::default();
        let key = settings_key(&sample.notebook, "daily").expect("book");
        app.session.settings.set(&key, "true").expect("opt in");
        app.last_local_edit_at = Some(Instant::now());
        for _ in 0..3 {
            let mut frame = ctx.run_ui(Default::default(), |ui| app.poll_recovery(ui.ctx()));
            frame.textures_delta.clear();
            assert!(frame.viewport_output[&egui::ViewportId::ROOT].repaint_delay <= Duration::from_secs(8));
        }
        assert!(app.recovery.job.is_none());
        app.last_local_edit_at = None;
        app.poll_recovery(&ctx);
        complete(&mut app, &ctx);
        assert!(app.recovery.checked_today.contains(&sample.notebook));
        app.recovery.next_auto = None;
        app.poll_recovery(&ctx);
        assert!(app.recovery.job.is_none());
        let archives = backups::backups(&sample.notebook).expect("daily archive");
        assert_eq!(archives.len(), 1);
        assert!(archives[0].automatic);
    }

    #[test]
    fn deleted_or_damaged_daily_backups_are_replaced_on_the_next_idle_check() {
        let (_tmp, mut app, sample) = setup();
        let ctx = Context::default();
        let book = &sample.notebook;
        let key = settings_key(book, "daily").expect("book");
        app.session.settings.set(&key, "true").expect("opt in");
        app.last_local_edit_at = None;
        app.poll_recovery(&ctx);
        complete(&mut app, &ctx);
        let first = backups::backups(book).expect("daily")[0].id.clone();
        app.start_recovery(&ctx, book, Task::Delete(first));
        complete(&mut app, &ctx);
        assert!(backups::backups(book).expect("deleted").is_empty());
        app.poll_recovery(&ctx);
        complete(&mut app, &ctx);
        let second = backups::backups(book).expect("replacement")[0].id.clone();
        assert!(app.recovery.checked_today.contains(book));
        std::fs::write(book.join(".nocturne/backups").join(format!("{second}.zip")), b"damaged").expect("damage");
        app.start_recovery(&ctx, book, Task::List);
        complete(&mut app, &ctx);
        assert!(!app.recovery.checked_today.contains(book));
        app.poll_recovery(&ctx);
        complete(&mut app, &ctx);
        let rows = backups::backups(book).expect("replacement after inspection");
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|b| b.id == second && b.problem.is_some()));
        assert!(rows.iter().any(|b| b.id != second && b.automatic && b.problem.is_none()));
    }

    #[test]
    fn inspect_backup_and_recover_a_single_attachment_on_a_tablet() {
        let (_tmp, mut app, sample) = setup();
        let file = sample.md_page.join("assets/field.txt");
        std::fs::write(&file, b"saved in snapshot").expect("attachment");
        backups::create_backup(&sample.notebook, false).expect("snapshot");
        std::fs::write(&file, b"current file").expect("edit");
        app.open_recovery(false);
        let mut h = Harness::builder().with_size(egui::vec2(810., 1170.)).with_accessibility_check(false).build_ui_state(
            |ui, app: &mut NocturneApp| {
                app.poll_recovery(ui.ctx());
                app.dialogs(ui.ctx());
            },
            app,
        );
        let ctx = h.ctx.clone();
        h.run_steps(3);
        complete(h.state_mut(), &ctx);
        h.run_steps(5);
        h.get_by_label("Inspect backup").click();
        h.run_steps(3);
        complete(h.state_mut(), &ctx);
        h.run_steps(5);
        assert!(h.get_all_by_label("Recover page").next().is_some());
        h.get_by_label("Attachments only").click();
        h.run_steps(5);
        assert!(h.query_by_label("Recover page").is_none());
        let target = h.get_by_label("Recover file").rect();
        assert!(target.left() >= 0. && target.right() <= 810. && target.height() >= 43.9, "{target:?}");
        h.get_by_label("Recover file").click();
        h.run_steps(3);
        complete(h.state_mut(), &ctx);
        h.run_steps(5);
        assert!(h.state().recovery.sync_pending);
        assert_eq!(h.state().editor.as_ref().expect("editor").dir, sample.md_page);
        h.get_by_label("Open").click();
        h.run_steps(4);
        let restored = &h.state().editor.as_ref().expect("recovered page").dir;
        assert_ne!(restored, &sample.md_page);
        assert_eq!(restored.parent(), Some(sample.notebook.as_path()));
        assert_eq!(std::fs::read(restored.join("assets/field.txt")).expect("recovered attachment"), b"saved in snapshot");
        assert_eq!(std::fs::read(&file).expect("unchanged original"), b"current file");
    }

    #[test]
    fn backup_includes_dirty_page_and_restore_never_replaces_newer_edits() {
        let (_t, mut app, sample) = setup();
        let ctx = Context::default();
        app.open_recovery(false);
        assert_eq!(app.recovery.results.root, sample.notebook);
        let before = app.session.tree().iter().map(|n| n.path.clone()).collect::<BTreeSet<_>>();
        app.set_body("Text at backup\n");
        app.start_recovery(&ctx, &sample.notebook, Task::Create);
        complete(&mut app, &ctx);
        app.start_recovery(&ctx, &sample.notebook, Task::List);
        complete(&mut app, &ctx);
        let id = app.recovery.results.archives[0].id.clone();
        app.set_body("Newer edits\n");
        app.start_recovery(&ctx, &sample.notebook, Task::Restore(id));
        assert!(app.recovery.publishing());
        complete(&mut app, &ctx);
        assert_eq!(app.body(), Some("Newer edits\n"));
        assert_eq!(page::load_page(&sample.md_page).expect("current").body, "Newer edits\n");
        let restored = app.session.tree().iter().find(|n| !before.contains(&n.path)).expect("restored notebook");
        let copy = restored.path.join(sample.md_page.strip_prefix(&sample.notebook).expect("page path"));
        assert_eq!(page::load_page(&copy).expect("copy").body, "Text at backup\n");
    }

    #[test]
    fn new_sync_conflicts_outlive_an_older_scan_and_review() {
        let (_t, mut app, sample) = setup();
        let ctx = Context::default();
        let a = sample.md_page.join("index.conflict-123457.md");
        std::fs::write(&a, "First copy").expect("first conflict");
        app.open_recovery(true);
        let Some(Dialog::Recovery(mut p)) = app.dialog.take() else { panic!("review") };
        app.start_recovery(&ctx, &p.root, Task::Scan);
        complete(&mut app, &ctx);
        let first = app.recovery.results.conflicts[0].digest.clone();
        app.start_recovery(&ctx, &p.root, Task::Scan);
        let b = sample.md_page.join("index.conflict-123458.md");
        std::fs::write(&b, "Another edit").expect("second conflict");
        p.refresh = false;
        app.dialog = Some(Dialog::Recovery(p));
        app.note_sync_conflicts(&[b.strip_prefix(app.session.root()).expect("in library").to_string_lossy().to_string()]);
        complete(&mut app, &ctx);
        let Some(Dialog::Recovery(mut p)) = app.dialog.take() else { panic!("review") };
        assert!(p.refresh);
        app.mark_reviewed(&mut p, first.clone(), true);
        assert!(app.recovery.has_pending_conflicts());
        app.start_recovery(&ctx, &p.root, Task::Scan);
        complete(&mut app, &ctx);
        let next = app.recovery.results.conflicts.iter().find(|row| row.digest != first).expect("latest copy").digest.clone();
        app.mark_reviewed(&mut p, next, true);
        assert!(!app.recovery.has_pending_conflicts());
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn a_running_sync_keeps_its_destination_until_the_result_is_applied() {
        let (tmp, mut app, _) = setup();
        let zip = tmp.path().join("library.zip");
        let ctx = Context::default();
        nocturne_engine::sync::DriveFile::create(&zip, app.session.root()).expect("document");
        let config = serde_json::json!({"command":"sync.configure","params":{"provider":"google_drive","sync_file":zip}});
        app.control_method(&ctx, "engine.execute", &config).expect("connect");
        app.sync_now(&ctx);
        let off = serde_json::json!({"command":"sync.configure","params":{"provider":"off"}});
        assert_eq!(app.control_method(&ctx, "engine.execute", &off), Err(tl_id!("ui.recovery.working").to_owned()));
        wait_for_sync(&mut app, &ctx);
        assert!(app.folio.sync_failure.is_none(), "{}", app.status);
        app.control_method(&ctx, "engine.execute", &off).expect("disconnect after completion");
    }

    #[test]
    fn a_failed_sync_keeps_local_edits_pending_after_reconfiguration() {
        let (_t, mut app, _) = setup();
        let ctx = Context::default();
        app.recovery.sync_pending = true;
        app.sync_now(&ctx);
        wait_for_sync(&mut app, &ctx);
        assert!(app.folio.sync_failure.is_some());
        assert!(app.recovery.sync_pending);
        let off = serde_json::json!({"command":"sync.configure","params":{"provider":"off"}});
        app.control_method(&ctx, "engine.execute", &off).expect("change settings");
        assert!(app.recovery.sync_pending);
    }

    #[test]
    fn marking_a_conflict_is_local_and_changes_to_the_copy_reopen_review() {
        let (_t, mut app, sample) = setup();
        let conflict = sample.md_page.join("index.conflict-123456.md");
        std::fs::copy(sample.md_page.join("index.md"), &conflict).expect("conflict copy");
        let relative = conflict.strip_prefix(app.session.root()).expect("within library").to_string_lossy().to_string();
        app.note_sync_conflicts(&[relative]);
        app.note_sync_conflicts(&[]);
        assert!(app.recovery.has_pending_conflicts(), "another sync must not clear a review");
        app.open_recovery(false);
        let Some(Dialog::Recovery(mut p)) = app.dialog.take() else { panic!("expected conflict review") };
        assert!(p.tab == Tab::Conflicts && conflict.starts_with(&p.root));
        let ctx = Context::default();
        app.start_recovery(&ctx, &p.root, Task::Scan);
        complete(&mut app, &ctx);
        let id = app.recovery.results.conflicts[0].digest.clone();
        app.mark_reviewed(&mut p, id.clone(), true);
        assert!(!app.recovery.has_pending_conflicts());
        app.open_recovery(true);
        let Some(Dialog::Recovery(p)) = app.dialog.take() else { panic!("review") };
        assert!(p.reviewed.contains(&id));
        assert!(conflict.is_file());
        std::fs::write(&conflict, "Changed remotely\n").expect("edit conflict");
        assert!(!p.reviewed.contains(&conflicts::list(&p.root).expect("rescan")[0].digest));
    }

    #[test]
    fn recovery_fits_a_narrow_touch_view_and_history_requires_preview() {
        let (_t, mut app, sample) = setup();
        app.set_body("My newest text\n");
        app.save_now();
        app.open_recovery(false);
        let mut h = Harness::builder().with_size(egui::vec2(320., 820.)).with_accessibility_check(false).build_ui_state(
            |ui, app: &mut NocturneApp| {
                app.poll_recovery(ui.ctx());
                app.dialogs(ui.ctx());
            },
            app,
        );
        h.run_steps(8);
        let target = h.get_by_label("Back up now").rect();
        assert!(target.left() >= 0.0 && target.right() <= 320.0 && target.height() >= 43.9, "{target:?}");
        h.get_by_label("Page versions").click();
        h.run_steps(6);
        assert!(h.query_by_label("Restore").is_none());
        h.get_all_by_label("Preview").next().expect("preview").click();
        h.run_steps(6);
        assert!(h.query_by_label("Restore").is_some());
        h.get_by_label("Back").click();
        h.run_steps(4);
        assert_eq!(page::load_page(&sample.md_page).expect("page after cancelling").body, "My newest text\n");
    }
}
