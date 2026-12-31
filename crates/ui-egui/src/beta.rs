//! Help, release notices and a read-only upgrade review. Checking for news
//! never enters the installer, and feedback has no network submission path.
use super::{NocturneApp, Tokens};
use crate::modal::{
    ButtonKind::{Primary, Secondary},
    Modal, touch_button,
};
use crate::{backstage, feedback, tl_id, update};
use egui::{Context, Pos2, Sense, Ui, vec2};
use nocturne_engine::{SyncHttpClient, SyncHttpMethod, SyncHttpRequest};
use nocturne_store::{Settings, check::Report};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use web_time::{Instant, SystemTime, UNIX_EPOCH};

const NOTIFY: &str = "notify_new_releases";
const LAST_CHECK: &str = "release_last_check";
const DAY: u64 = 86400;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Guide,
    Feedback,
    Updates,
}

#[derive(Default)]
pub(super) struct Guide {
    lines: Vec<Vec<Pos2>>,
    topic: u8,
}

impl Guide {
    pub(super) fn show(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.horizontal_wrapped(|ui| {
            for (index, label) in [(0, tl_id!("ui.beta.write")), (1, tl_id!("ui.beta.navigate")), (2, tl_id!("ui.beta.organize"))] {
                ui.selectable_value(&mut self.topic, index, label);
            }
        });
        match self.topic {
            1 => {
                ui.label(tl_id!("ui.beta.navigation"));
            }
            2 => {
                ui.label(tl_id!("ui.beta.organization"));
            }
            _ => {
                let hint = tl_id!("ui.beta.practice");
                ui.label(hint);
                let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 92.), Sense::drag());
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, hint));
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 10, t.faint);
                if r.drag_started() {
                    if self.lines.len() >= 64 {
                        self.lines.remove(0);
                    }
                    self.lines.push(Vec::new());
                }
                if r.dragged()
                    && let Some(pt) = r.interact_pointer_pos()
                    && let Some(line) = self.lines.last_mut()
                {
                    let point = (pt - rect.min).to_pos2();
                    if line.len() < 2048 && line.last() != Some(&point) {
                        line.push(point);
                    }
                }
                for path in &self.lines {
                    for pair in path.windows(2) {
                        p.line_segment([rect.min + pair[0].to_vec2(), rect.min + pair[1].to_vec2()], (2.5, t.accent_text));
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if touch_button(ui, tl_id!("ui.beta.try"), Secondary, self.lines.len() < 64, t).clicked() {
                        self.lines.push(vec![egui::pos2(28., 45.), egui::pos2(45., 62.), egui::pos2(78., 26.)]);
                    }
                    if touch_button(ui, tl_id!("ui.beta.undo"), Secondary, !self.lines.is_empty(), t).clicked() {
                        self.lines.pop();
                    }
                });
            }
        }
    }
}

#[derive(Debug, PartialEq)]
struct News {
    version: semver::Version,
    summary: String,
}

fn news_from_body(bytes: &[u8]) -> Option<News> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let version = update::parse_version(value.get("tag_name")?.as_str()?)?;
    let body = value.get("body").and_then(|b| b.as_str()).unwrap_or_default();
    let summary = body
        .lines()
        .map(|line| line.trim().trim_start_matches(['#', '-', '*', ' ']))
        .filter(|s| !s.is_empty() && !s.starts_with('!') && !s.contains("://"))
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(420)
        .collect();
    Some(News { version, summary })
}

fn fetch_news(client: &dyn SyncHttpClient) -> Option<News> {
    let resp = client
        .request(SyncHttpRequest {
            method: SyncHttpMethod::Get,
            url: update::RELEASES_API.into(),
            headers: vec![("Accept".into(), "application/vnd.github+json".into()), ("User-Agent".into(), "Nocturne".into())],
            body: Vec::new(),
            timeout_secs: 15,
        })
        .ok()?;
    if resp.status != 200 || resp.body.len() > 2_000_000 {
        return None;
    }
    news_from_body(&resp.body)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn due(last: u64, time: u64) -> bool {
    last > time || time - last >= DAY
}

#[derive(Default)]
pub(super) struct State {
    pub(super) guide: Guide,
    pub(super) draft: String,
    consent: bool,
    crash: Option<String>,
    copied: bool,
    copy_failed: bool,
    warning: bool,
    notify: bool,
    next_check: u64,
    news: Option<News>,
    checking: Option<Receiver<Option<News>>>,
    check_failed: bool,
    scanning: Option<Receiver<Report>>,
    report: Option<Report>,
    scan_failed: bool,
}

impl State {
    pub(super) fn load(s: &Settings) -> Self {
        let last = s.get(LAST_CHECK).and_then(|n| n.parse().ok()).unwrap_or(0);
        Self {
            consent: s.get(feedback::CONSENT).as_deref() == Some("true"),
            crash: feedback::last_panic(s),
            notify: s.get(NOTIFY).as_deref() == Some("true"),
            next_check: if due(last, now()) { 0 } else { last.saturating_add(DAY) },
            ..Self::default()
        }
    }
    fn report_text(&self) -> String {
        let mut text = format!("Nocturne {} · {} / {}", backstage::VERSION, std::env::consts::OS, std::env::consts::ARCH);
        if let Some(version) = &self.crash {
            text.push_str(&format!("\n{} {version}", tl_id!("ui.beta.panic")));
        }
        if !self.draft.trim().is_empty() {
            text.push_str("\n\n");
            text.push_str(self.draft.trim());
        }
        text
    }
    fn feedback(&mut self, ui: &mut Ui, s: &Settings, t: &Tokens, board: &mut dyn crate::clipboard::Board) {
        ui.label(tl_id!("ui.beta.privacy"));
        let consent = ui.checkbox(&mut self.consent, tl_id!("ui.beta.consent"));
        if consent.changed() {
            if s.set(feedback::CONSENT, if self.consent { "true" } else { "false" }).is_err() {
                self.consent = !self.consent;
                self.warning = true;
            } else if !self.consent {
                self.crash = None;
                self.warning = feedback::forget(s).is_err();
            }
            self.copied = false;
        }
        let label = ui.label(tl_id!("ui.beta.describe"));
        let draft = ui
            .add(
                egui::TextEdit::multiline(&mut self.draft)
                    .id(egui::Id::unique("beta-feedback"))
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .char_limit(4096),
            )
            .labelled_by(label.id);
        if draft.changed() {
            self.copied = false;
        }
        ui.strong(tl_id!("ui.beta.preview"));
        let preview = self.report_text();
        ui.add(egui::Label::new(&preview).selectable(true));
        ui.horizontal_wrapped(|ui| {
            if touch_button(ui, tl_id!("ui.beta.copy"), Primary, board.is_available(), t).clicked() {
                self.copied = board.set_text(&preview).is_ok();
                self.copy_failed = !self.copied;
            }
            ui.hyperlink_to(tl_id!("ui.beta.github"), "https://github.com/antimajorana/Nocturne/issues/new");
        });
        if self.copy_failed || !board.is_available() {
            ui.label(tl_id!("ui.beta.copy_manual"));
        }
        if self.copied {
            ui.label(tl_id!("ui.beta.paste"));
        }
        if self.crash.is_some() && touch_button(ui, tl_id!("ui.beta.forget"), Secondary, true, t).clicked() {
            self.warning = feedback::forget(s).is_err();
            if !self.warning {
                self.crash = None;
                self.copied = false;
            }
        }
    }
}

impl NocturneApp {
    pub(super) fn check_release(&mut self, ctx: &Context, manual: bool) {
        let client = self.session.sync_http();
        if self.beta.checking.is_some() || !client.is_supported() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let time = now();
        self.beta.next_check = time.saturating_add(DAY);
        if self.beta.notify {
            self.beta.warning = self.session.settings.set(LAST_CHECK, &time.to_string()).is_err();
            ctx.request_repaint_after(std::time::Duration::from_secs(DAY));
        }
        if manual {
            self.beta.news = None;
        }
        self.beta.check_failed = false;
        self.beta.checking = Some(rx);
        let _ = std::thread::Builder::new().name("release-notices".into()).spawn(move || {
            let _ = tx.send(fetch_news(client.as_ref()));
            wake.request_repaint();
        });
    }

    pub(super) fn poll_beta(&mut self, ctx: &Context) {
        if self.beta.notify && self.dialog.is_none() && self.beta.checking.is_none() {
            let time = now();
            if time >= self.beta.next_check {
                if self.session.sync_http().is_supported() {
                    self.check_release(ctx, false);
                } else {
                    self.beta.notify = false;
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs(self.beta.next_check - time));
            }
        }
        if let Some(rx) = &self.beta.checking {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.beta.checking = None;
                    self.beta.news = result.ok().flatten();
                    self.beta.check_failed = self.beta.news.is_none();
                    if self.beta.notify
                        && let Some(news) = &self.beta.news
                        && update::is_newer(&news.version, backstage::VERSION)
                    {
                        let msg = crate::i18n::format_message_id("ui.beta.available", &[("version", &news.version.to_string())]);
                        self.studio_notice = Some((msg.clone(), Instant::now()));
                        self.say(msg);
                    }
                }
            }
        }
        if let Some(rx) = &self.beta.scanning {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.beta.scanning = None;
                    self.beta.report = result.ok();
                    self.beta.scan_failed = self.beta.report.is_none();
                }
            }
        }
    }

    fn scan_books(&mut self, ctx: &Context) {
        let books: Vec<_> = self.session.tree().iter().map(|b| b.path.clone()).collect();
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        self.beta.report = None;
        self.beta.scanning = Some(rx);
        self.beta.scan_failed = false;
        let _ = std::thread::Builder::new().name("notebook-preflight".into()).spawn(move || {
            let _ = tx.send(nocturne_store::check::compatibility(&books));
            wake.request_repaint();
        });
    }

    fn beta_updates(&mut self, ui: &mut Ui, t: &Tokens) -> bool {
        let supported = self.session.sync_http().is_supported();
        ui.strong(crate::i18n::format_message_id("ui.you_are_running_version", &[("version", backstage::VERSION)]));
        if supported {
            ui.label(tl_id!("ui.beta.notice"));
            if ui.checkbox(&mut self.beta.notify, tl_id!("ui.beta.notify")).changed() {
                self.beta.warning = self.session.settings.set(NOTIFY, if self.beta.notify { "true" } else { "false" }).is_err();
                if self.beta.warning {
                    self.beta.notify = !self.beta.notify;
                } else if self.beta.notify {
                    self.check_release(ui.ctx(), true);
                }
            }
            if touch_button(ui, tl_id!("ui.check_for_updates"), Secondary, self.beta.checking.is_none(), t).clicked() {
                self.check_release(ui.ctx(), true);
            }
            if self.beta.checking.is_some() {
                ui.label(tl_id!("ui.update_checking"));
            } else if self.beta.check_failed {
                ui.colored_label(t.warn, tl_id!("ui.beta.offline"));
            }
            if let Some(news) = &self.beta.news {
                let key = if update::is_newer(&news.version, backstage::VERSION) { "ui.beta.available" } else { "ui.beta.current" };
                ui.strong(crate::i18n::format_message_id(key, &[("version", &news.version.to_string())]));
                ui.label(&news.summary);
            }
        } else {
            ui.label(tl_id!("ui.beta.manual"));
        }
        ui.hyperlink_to(tl_id!("ui.open_the_releases_page"), backstage::LATEST_RELEASE);
        ui.separator();
        ui.strong(tl_id!("ui.beta.compatibility"));
        ui.label(tl_id!("ui.beta.review"));
        if cfg!(target_arch = "wasm32") {
            ui.label(tl_id!("ui.beta.native"));
            return true;
        }
        if touch_button(ui, tl_id!("ui.beta.scan"), Secondary, self.beta.scanning.is_none(), t).clicked() {
            self.scan_books(ui.ctx());
        }
        if self.beta.scanning.is_some() {
            ui.spinner();
        }
        if self.beta.scan_failed {
            ui.colored_label(t.warn, tl_id!("ui.beta.scan_failed"));
        }
        if let Some(report) = &self.beta.report {
            if !report.problems.is_empty() {
                ui.colored_label(t.warn, crate::i18n::format_message_id("ui.beta.incompatible", &[("count", &report.problems.len().to_string())]));
                for item in report.problems.iter().take(6) {
                    ui.label(format!("{} · {}", self.shown(&item.path), crate::tl!(&item.message)));
                }
                if touch_button(ui, tl_id!("ui.recovery.title"), Secondary, true, t).clicked() {
                    self.open_recovery(false);
                    return false;
                }
            } else {
                ui.label(crate::i18n::format_message_id("ui.beta.ready", &[("count", &report.nodes.to_string())]));
                if let Some(news) = self.beta.news.as_ref().filter(|n| update::is_newer(&n.version, backstage::VERSION))
                    && cfg!(any(target_os = "windows", target_os = "macos", target_os = "linux"))
                    && touch_button(ui, tl_id!("ui.beta.install"), Primary, !self.update.lock().is_ok_and(|s| s.busy()), t).clicked()
                {
                    let approved = news.version.clone();
                    self.save_now();
                    if self.is_dirty() || self.saver.busy() {
                        self.beta.warning = true;
                    } else {
                        self.backstage = Some("About");
                        update::start(ui.ctx().clone(), self.update.clone(), approved);
                        return false;
                    }
                }
            }
        }
        true
    }

    pub(super) fn beta_dialog(&mut self, ctx: &Context, panel: &mut Panel) -> bool {
        let t = self.tokens;
        let mut keep = true;
        let response = Modal::new("beta-help", tl_id!("ui.beta.help")).width(510.).max_height_fraction(0.94).show(ctx, &t, |ui| {
            ui.spacing_mut().interact_size.y = 44.;
            ui.spacing_mut().item_spacing.y = 7.;
            ui.horizontal_wrapped(|ui| {
                for (id, label) in [
                    (Panel::Guide, tl_id!("ui.beta.guide")),
                    (Panel::Feedback, tl_id!("ui.beta.feedback")),
                    (Panel::Updates, tl_id!("ui.beta.updates")),
                ] {
                    ui.selectable_value(panel, id, label);
                }
            });
            ui.separator();
            match panel {
                Panel::Guide => self.beta.guide.show(ui, &t),
                Panel::Updates => keep = self.beta_updates(ui, &t),
                Panel::Feedback => self.beta.feedback(ui, &self.session.settings, &t, self.clipboard.as_mut()),
            }
            if self.beta.warning {
                ui.colored_label(t.warn, tl_id!("ui.beta.warning"));
            }
        });
        if response.closed || !keep {
            self.beta.report = None;
            self.beta.scanning = None;
            self.beta.warning = false;
            self.beta.draft.clear();
            ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(egui::Id::unique("beta-feedback")));
            self.beta.copy_failed = false;
            self.beta.copied = false;
            self.beta.guide = Guide::default();
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable as _};
    use nocturne_store::testing::TempDir;

    #[test]
    fn release_notices_are_opt_in_and_daily() {
        let t = TempDir::new("notice-consent");
        let s = Settings::at(t.path().join("settings.toml"));
        let state = State::load(&s);
        assert!(!state.notify && state.checking.is_none());
        s.set_many(&[(NOTIFY, "true"), (LAST_CHECK, &now().to_string())]).expect("opt in");
        let state = State::load(&s);
        assert!(state.notify && state.next_check > now());
        assert!(!due(100, DAY + 99));
        assert!(due(100, DAY + 100));
        assert!(due(DAY, 100));
        let release = news_from_body(include_bytes!("../tests/fixtures/release-latest.json")).expect("published release");
        assert_eq!(release.version, semver::Version::new(0, 0, 8));
        assert!(news_from_body(b"invalid response").is_none());
    }

    #[test]
    fn narrow_guide_feedback_and_update_review_use_real_notebooks() {
        let t = TempDir::new("help-touch-layout");
        let settings = Settings::at(t.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let mut session = nocturne_engine::Session::new(&t.path().join("notes"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("notebook");
        let before = std::fs::read(sample.md_page.join("index.md")).expect("original page");
        let mut app = NocturneApp::new(session);
        app.ribbon_act(crate::ribbon::Act::BetaHelp);
        let mut h = Harness::builder().with_size(vec2(320., 820.)).build_ui_state(
            |ui, app: &mut NocturneApp| {
                app.poll_beta(ui.ctx());
                app.dialogs(ui.ctx());
            },
            app,
        );
        h.run_steps(6);
        let title = h.get_by_label("Help & feedback").rect();
        let tabs = h.get_by_label("Feedback").rect();
        assert!(tabs.top() >= title.bottom(), "tabs {tabs:?} overlap the title {title:?}");
        let target = h.get_by_label("Try a stroke").rect();
        assert!(target.left() >= 0. && target.right() <= 320. && target.height() >= 43.9, "{target:?}");
        h.get_by_label("Try a stroke").click();
        h.run_steps(4);
        assert!(!h.state().beta.guide.lines.is_empty());
        h.get_by_label("Undo stroke").click();
        h.run_steps(4);
        assert!(h.state().beta.guide.lines.is_empty());
        h.get_by_label("Feedback").click();
        h.run_steps(4);
        let preview = h.state().beta.report_text();
        assert!(!preview.contains("settings") && !preview.contains(&sample.md_page.display().to_string()));
        assert!(h.query_by_label("Copy report").is_some());
        h.get_by_label("Updates").click();
        h.run_steps(4);
        h.run_steps(6);
        let check = h.get_by_label("Check notebooks").rect();
        assert!(check.left() >= 0. && check.right() <= 320. && check.bottom() < 820., "{check:?}");
        h.get_by_label("Check notebooks").click();
        h.run_steps(4);
        let start = Instant::now();
        while h.state().beta.scanning.is_some() {
            assert!(start.elapsed() < std::time::Duration::from_secs(30));
            std::thread::sleep(std::time::Duration::from_millis(5));
            h.run_steps(1);
        }
        let report = h.state().beta.report.as_ref().expect("scanned");
        assert!(report.nodes > 0 && report.problems.is_empty(), "{report:?}");
        assert_eq!(before, std::fs::read(sample.md_page.join("index.md")).expect("unchanged"));
        assert!(h.state().beta.checking.is_none());
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert!(h.state().dialog.is_none());
    }
}
