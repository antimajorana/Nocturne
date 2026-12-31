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
    last_sync: Option<String>,
    auto: bool,
    refresh: bool,
}

#[derive(Default)]
struct Results {
    root: PathBuf,
    archives: Vec<backups::Backup>,
    conflicts: Vec<conflicts::Conflict>,
    comparison: Option<(String, String, String)>,
    check: Option<nocturne_store::check::Report>,
}
struct Job {
    root: PathBuf,
    rx: mpsc::Receiver<io::Result<Outcome>>,
    publishing: bool,
}
#[derive(Default)]
pub(super) struct State {
    job: Option<Job>,
    results: Results,
    next_auto: Option<Instant>,
    checked_today: BTreeSet<PathBuf>,
    checked_date: String,
    message: Option<(String, bool)>,
}
impl State {
    pub(super) fn publishing(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.publishing)
    }
}
enum Task {
    List,
    Create,
    Daily,
    Restore(String),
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

    pub(super) fn open_recovery(&mut self, review: bool) {
        let last_sync = self.recovery_sync_summary();
        let mut panel = Panel { tab: if review { Tab::Conflicts } else { Tab::Backups }, last_sync, ..Panel::default() };
        self.set_recovery_book(&mut panel, self.recovery_root());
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
                self.recovery.results.comparison = None;
            }
            Err(e) => self.recovery_error(e),
        }
    }

    fn start_recovery(&mut self, ctx: &Context, root: &Path, task: Task) {
        if self.recovery.job.is_some() || !self.session.tree().iter().any(|b| b.path == root) {
            return;
        }
        let publishing = matches!(task, Task::Restore(_) | Task::Recover(..));
        if publishing || matches!(task, Task::Create) {
            if self.sync_job.is_some() {
                self.recovery_error(tl_id!("ui.kdrive_sync_in_progress"));
                return;
            }
            self.save_now();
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
        self.recovery.job = Some(Job { root: root.to_owned(), rx, publishing });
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
            Ok(O::List(rows)) => {
                if current {
                    self.recovery.results.archives = rows;
                }
                None
            }
            Ok(O::Scan(rows)) => {
                if current {
                    self.recovery.results.conflicts = rows;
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
            Ok(outcome @ (O::Recovered(..) | O::Restored(_))) => {
                let path = match outcome {
                    O::Recovered(page, id) => {
                        reviewed = Some(id);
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
                self.sync_dirty_since_last = true;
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
    fn marking_a_conflict_is_local_and_changes_to_the_copy_reopen_review() {
        let (_t, mut app, sample) = setup();
        let conflict = sample.md_page.join("index.conflict-123456.md");
        std::fs::copy(sample.md_page.join("index.md"), &conflict).expect("conflict copy");
        app.open_recovery(true);
        let Some(Dialog::Recovery(mut p)) = app.dialog.take() else { panic!("expected conflict review") };
        let ctx = Context::default();
        app.start_recovery(&ctx, &p.root, Task::Scan);
        complete(&mut app, &ctx);
        let id = app.recovery.results.conflicts[0].digest.clone();
        app.mark_reviewed(&mut p, id.clone(), true);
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
