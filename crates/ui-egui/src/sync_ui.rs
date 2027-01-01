//! Non-blocking background sync job and Cloud Sync configuration modal.

use crate::theme::Tokens;
use egui::{Context, RichText};
use nocturne_engine::{
    DEFAULT_KDRIVE_ENDPOINT, DEFAULT_KDRIVE_REMOTE_PATH, KDRIVE_TOKEN_KEY, SecretStore, Session, StagedSync, SyncConfig, SyncError, SyncHttpClient,
    SyncReport, stage_sync,
};
use nocturne_store::Settings;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

/// A return to the foreground is an event, not a single-frame window. Keep one
/// request through cooldowns and running jobs, and never wake a background tab.
#[derive(Default)]
pub(crate) struct AutoSync {
    background: bool,
    resume: bool,
    launched: bool,
    last_attempt: Option<web_time::Instant>,
    paused: bool,
    retry_after: Option<(web_time::Instant, Duration)>,
}

impl AutoSync {
    pub fn focus(&mut self, focused: bool) {
        self.resume |= focused && self.background;
        self.background = !focused;
    }

    pub fn started(&mut self) {
        self.launched = true;
        self.resume = false;
        self.last_attempt = Some(web_time::Instant::now());
        self.paused = false;
        self.retry_after = None;
    }

    pub fn failure(&mut self, err: &SyncError) {
        match err {
            SyncError::RateLimited { retry_after_secs, .. } => {
                self.retry_after = Some((web_time::Instant::now(), Duration::from_secs(*retry_after_secs)));
            }
            // These require a decision or configuration change. A manual retry is
            // always available after the user resolves the problem.
            SyncError::SafetyRefused(_) | SyncError::NotConfigured(_) | SyncError::Unsupported(_) | SyncError::Auth(_) => self.paused = true,
            _ => {}
        }
    }

    pub fn reset_config(&mut self) {
        // Save-only drops a request for the old destination, not a safety stop
        // or a provider's retry deadline. Manual Sync Now remains available.
        self.resume = false;
        self.launched = true;
        self.last_attempt = Some(web_time::Instant::now());
    }

    pub fn delay(&mut self, enabled: bool, dirty: bool, quiet: Duration) -> Option<Duration> {
        if !enabled {
            self.resume = false;
            self.launched = true;
            return None;
        }
        if self.background || self.paused {
            return None;
        }
        let since_last = self.last_attempt.map_or(Duration::MAX, |t| t.elapsed());
        let next = if !self.launched || self.resume {
            Duration::from_secs(30).saturating_sub(since_last)
        } else if dirty {
            Duration::from_secs(25).saturating_sub(quiet).max(Duration::from_secs(60).saturating_sub(since_last))
        } else {
            return None;
        };
        let limit = self.retry_after.map_or(Duration::ZERO, |(at, delay)| delay.saturating_sub(at.elapsed()));
        Some(next.max(limit))
    }
}

pub struct SyncJob {
    rx: Receiver<Result<StagedSync, SyncError>>,
    cancel: Arc<AtomicBool>,
}

impl SyncJob {
    pub fn start(
        ctx: Context,
        local_root: PathBuf,
        settings: Settings,
        config: SyncConfig,
        http: Arc<dyn SyncHttpClient>,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        std::thread::Builder::new()
            .name("nocturne-cloud-sync".into())
            .spawn(move || {
                let res = stage_sync(&local_root, &settings, &config, http.as_ref(), secrets.as_ref(), Some(&cancel_bg));
                let _ = tx.send(res);
                ctx.request_repaint();
            })
            .map_err(|e| format!("could not start sync worker thread: {e}"))?;
        Ok(Self { rx, cancel })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn try_recv(&self) -> Option<Result<StagedSync, SyncError>> {
        match self.rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(SyncError::Transport("sync worker thread disconnected".into()))),
        }
    }
}

#[derive(Clone, Debug)]
pub struct CloudSyncForm {
    pub drive: crate::drive_picker::DriveForm,
    pub token_input: String,
    pub has_saved_token: bool,
    pub drive_id_input: String,
    pub remote_path: String,
    pub endpoint: String,
    pub auto_sync: bool,
    pub markdown_default: bool,
    pub propagate_deletes: bool,
    pub last_message: Option<(String, bool)>,
}

impl CloudSyncForm {
    pub fn from_session(session: &Session) -> Self {
        let cfg = SyncConfig::load(&session.settings);
        let has_saved_token = session.sync_secrets().get_secret(KDRIVE_TOKEN_KEY).ok().flatten().is_some();
        let (_, summary) = SyncConfig::last_sync_info(&session.settings);
        Self {
            drive: crate::drive_picker::DriveForm::from_session(session, has_saved_token),
            token_input: String::new(),
            has_saved_token,
            drive_id_input: cfg.drive_id.map(|id| id.to_string()).unwrap_or_default(),
            remote_path: cfg.remote_path,
            endpoint: cfg.endpoint,
            auto_sync: cfg.auto_sync,
            markdown_default: cfg.markdown_default,
            propagate_deletes: cfg.propagate_deletes,
            last_message: summary.map(|s| (s, false)),
        }
    }
}

#[derive(Default)]
pub struct CloudSyncDialogOut {
    pub review: bool,
    pub save_only: bool,
    pub save_and_sync_now: bool,
    pub disconnect_drive: bool,
    pub clear_token: bool,
    pub convert_existing_to_markdown: bool,
    pub cancel_running: bool,
    pub close: bool,
}

pub fn format_sync_report_summary(report: &SyncReport) -> String {
    crate::i18n::format_message_id(
        if report.drive_id == 0 && report.remote_path == "Google Drive" { "ui.drive_summary" } else { "ui.kdrive_sync_finished_summary" },
        &[
            ("up", &report.uploaded.len().to_string()),
            ("down", &report.downloaded.len().to_string()),
            ("conflicts", &report.conflicts.len().to_string()),
        ],
    )
}

pub fn show_sync_dialog(ctx: &Context, form: &mut CloudSyncForm, supported: bool, sync_busy: bool, tokens: &Tokens) -> CloudSyncDialogOut {
    use crate::modal::{self, Modal};

    let mut out = CloudSyncDialogOut::default();
    let drive_available = nocturne_engine::sync::drive_available();
    let active_supported = if form.drive.selected { drive_available } else { supported };
    let ready = !form.drive.selected || (form.drive.verified().is_some() && !form.drive.picking());
    let res = Modal::new("kdrive-sync-modal", crate::tl_id!("ui.kdrive_sync_title"))
        .backdrop_id("kdrive-sync-modal-backdrop")
        .width(480.0)
        .show_with_footer(
            ctx,
            tokens,
            |ui| {
                ui.add_enabled_ui(!sync_busy && !form.drive.picking(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().interact_size.y = 44.0;
                        let drive = ui.selectable_value(&mut form.drive.selected, true, crate::tl_id!("ui.drive_name"));
                        let kdrive = ui.selectable_value(&mut form.drive.selected, false, crate::tl_id!("ui.drive_kdrive"));
                        if drive.changed() || kdrive.changed() {
                            form.last_message = None;
                            ui.ctx().request_repaint();
                        }
                    });
                });
                ui.add_space(8.0);
                if form.drive.selected {
                    ui.add_enabled_ui(!sync_busy, |ui| {
                        out.disconnect_drive = form.drive.draw(ui, tokens, &mut form.last_message);
                    });
                    out.review |= modal::secondary_button(ui, crate::tl_id!("ui.recovery.review"), tokens).clicked();
                    if let Some((ref msg, is_err)) = form.last_message {
                        ui.add_space(8.0);
                        ui.label(RichText::new(msg).color(if is_err { tokens.warn } else { tokens.muted }));
                    }
                    return;
                }
                if !supported {
                    ui.label(RichText::new(crate::tl_id!("ui.kdrive_sync_unsupported_build")).color(tokens.warn));
                    return;
                }

                let avail = ui.available_width();
                let stacked = avail < 360.0;

                ui.label(RichText::new(crate::tl_id!("ui.kdrive_sync_intro")).small().color(tokens.muted));
                ui.add_space(10.0);

                ui.add_enabled_ui(!sync_busy, |ui| {
                    ui.label(RichText::new(crate::tl_id!("ui.kdrive_token_label")).strong().color(tokens.text));
                    ui.add_space(2.0);
                    let hint =
                        if form.has_saved_token { crate::tl_id!("ui.kdrive_token_saved_hint") } else { crate::tl_id!("ui.kdrive_token_paste_hint") };
                    if stacked {
                        ui.add(
                            egui::TextEdit::singleline(&mut form.token_input).password(true).hint_text(hint).desired_width((avail - 8.0).max(120.0)),
                        );
                        if form.has_saved_token {
                            ui.add_space(4.0);
                            if modal::danger_button(ui, crate::tl_id!("ui.kdrive_clear_token"), tokens).clicked() {
                                out.clear_token = true;
                            }
                        }
                    } else {
                        ui.horizontal(|ui| {
                            let input_w = if form.has_saved_token { (avail - 124.0).max(140.0) } else { (avail - 8.0).max(140.0) };
                            ui.add(egui::TextEdit::singleline(&mut form.token_input).password(true).hint_text(hint).desired_width(input_w));
                            if form.has_saved_token && modal::danger_button(ui, crate::tl_id!("ui.kdrive_clear_token"), tokens).clicked() {
                                out.clear_token = true;
                            }
                        });
                    }

                    ui.add_space(8.0);
                    if stacked {
                        let field_w = (avail - 8.0).max(120.0);
                        ui.label(RichText::new(crate::tl_id!("ui.kdrive_remote_folder_label")).color(tokens.text));
                        ui.add(egui::TextEdit::singleline(&mut form.remote_path).hint_text(DEFAULT_KDRIVE_REMOTE_PATH).desired_width(field_w));
                        ui.add_space(6.0);
                        ui.label(RichText::new(crate::tl_id!("ui.kdrive_drive_id_label")).color(tokens.text));
                        ui.add(
                            egui::TextEdit::singleline(&mut form.drive_id_input)
                                .hint_text(crate::tl_id!("ui.kdrive_drive_id_auto_hint"))
                                .desired_width(field_w),
                        );
                    } else {
                        let remote_w = (avail * 0.62 - 8.0).max(140.0);
                        let drive_w = (avail - remote_w - 20.0).max(96.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(crate::tl_id!("ui.kdrive_remote_folder_label")).color(tokens.text));
                                ui.add(
                                    egui::TextEdit::singleline(&mut form.remote_path).hint_text(DEFAULT_KDRIVE_REMOTE_PATH).desired_width(remote_w),
                                );
                            });
                            ui.vertical(|ui| {
                                ui.label(RichText::new(crate::tl_id!("ui.kdrive_drive_id_label")).color(tokens.text));
                                ui.add(
                                    egui::TextEdit::singleline(&mut form.drive_id_input)
                                        .hint_text(crate::tl_id!("ui.kdrive_drive_id_auto_hint"))
                                        .desired_width(drive_w),
                                );
                            });
                        });
                    }

                    ui.add_space(8.0);
                    ui.collapsing(crate::tl_id!("ui.kdrive_advanced_section"), |ui| {
                        ui.label(RichText::new(crate::tl_id!("ui.kdrive_endpoint_label")).small().color(tokens.muted));
                        let ep_w = (ui.available_width() - 8.0).max(120.0);
                        ui.add(egui::TextEdit::singleline(&mut form.endpoint).hint_text(DEFAULT_KDRIVE_ENDPOINT).desired_width(ep_w));
                        ui.checkbox(&mut form.propagate_deletes, crate::tl_id!("ui.kdrive_propagate_deletes_label"));
                    });

                    ui.add_space(8.0);
                    ui.checkbox(&mut form.markdown_default, crate::tl_id!("ui.kdrive_markdown_default_label"));
                    ui.add_space(4.0);
                    if modal::secondary_button(ui, crate::tl_id!("ui.kdrive_convert_notebooks_md_btn"), tokens).clicked() {
                        out.convert_existing_to_markdown = true;
                    }
                    ui.add_space(4.0);
                    ui.checkbox(&mut form.auto_sync, crate::tl_id!("ui.kdrive_auto_sync_label"));
                });

                out.review |= modal::secondary_button(ui, crate::tl_id!("ui.recovery.review"), tokens).clicked();
                if let Some((ref msg, is_err)) = form.last_message {
                    ui.add_space(8.0);
                    ui.label(RichText::new(msg).color(if is_err { tokens.warn } else { tokens.muted }));
                }
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    if !active_supported {
                        if modal::touch_button(ui, crate::tl_id!("ui.close"), modal::ButtonKind::Secondary, true, tokens).clicked() {
                            out.close = true;
                        }
                        return;
                    }
                    if sync_busy {
                        ui.label(RichText::new(crate::tl_id!("ui.kdrive_sync_in_progress")).color(tokens.accent_text));
                        if modal::touch_button(ui, crate::tl_id!("ui.cancel"), modal::ButtonKind::Danger, true, tokens).clicked() {
                            out.cancel_running = true;
                        }
                    } else {
                        if modal::touch_button(ui, crate::tl_id!("ui.kdrive_sync_now_btn"), modal::ButtonKind::Primary, ready, tokens).clicked() {
                            out.save_and_sync_now = true;
                        }
                        if modal::touch_button(ui, crate::tl_id!("ui.save"), modal::ButtonKind::Secondary, ready, tokens).clicked() {
                            out.save_only = true;
                        }
                    }
                    if modal::touch_button(ui, crate::tl_id!("ui.close"), modal::ButtonKind::Secondary, true, tokens).clicked() {
                        out.close = true;
                    }
                });
            },
        );

    if res.closed {
        out.close = true;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use egui::vec2;

    #[test]
    fn fast_resume_waits_for_cooldown_and_coalesces_until_a_job_starts() {
        let mut schedule = AutoSync::default();
        let idle = Duration::MAX;
        assert_eq!(schedule.delay(true, false, idle), Some(Duration::ZERO));
        schedule.started();
        schedule.focus(false);
        assert!(schedule.delay(true, true, idle).is_none());
        schedule.focus(true);
        assert!(schedule.delay(true, false, idle).is_some_and(|delay| !delay.is_zero() && delay <= Duration::from_secs(30)));
        schedule.focus(true);
        schedule.last_attempt = Some(web_time::Instant::now() - Duration::from_secs(31));
        assert_eq!(schedule.delay(true, false, idle), Some(Duration::ZERO));
        schedule.started();
        assert_eq!(schedule.delay(true, false, idle), None);
        schedule.focus(false);
        schedule.focus(true);
        assert_eq!(schedule.delay(false, false, idle), None);
        assert_eq!(schedule.delay(true, false, idle), None);
    }

    #[test]
    fn auto_sync_respects_quiet_time_rate_limits_and_safety_stops() {
        let mut schedule = AutoSync::default();
        schedule.reset_config();
        assert!(schedule.delay(true, true, Duration::MAX).is_some_and(|d| !d.is_zero()));
        schedule.last_attempt = None;
        assert_eq!(schedule.delay(true, true, Duration::from_secs(4)), Some(Duration::from_secs(21)));
        schedule.started();
        schedule.failure(&SyncError::RateLimited { retry_after_secs: 180, message: String::new() });
        schedule.focus(false);
        schedule.focus(true);
        assert!(schedule.delay(true, true, Duration::MAX).is_some_and(|d| d > Duration::from_secs(60)));
        schedule.reset_config();
        assert!(schedule.delay(true, true, Duration::MAX).is_some_and(|d| d > Duration::from_secs(60)));
        schedule.failure(&SyncError::SafetyRefused(String::new()));
        schedule.reset_config();
        assert_eq!(schedule.delay(true, true, Duration::MAX), None);
        schedule.started();
        assert!(schedule.delay(true, true, Duration::MAX).is_some());
    }

    fn sample_form() -> CloudSyncForm {
        CloudSyncForm {
            drive: crate::drive_picker::DriveForm::default(),
            token_input: String::new(),
            has_saved_token: true,
            drive_id_input: "12345".into(),
            remote_path: DEFAULT_KDRIVE_REMOTE_PATH.into(),
            endpoint: DEFAULT_KDRIVE_ENDPOINT.into(),
            auto_sync: true,
            markdown_default: true,
            propagate_deletes: false,
            last_message: Some(("Last sync succeeded".into(), false)),
        }
    }

    #[test]
    fn sync_modal_renders_responsively_and_closes_on_escape() {
        for (width, google) in [(320.0, false), (900.0, false), (320.0, true), (900.0, true)] {
            let t = Theme::DEFAULT.tokens();
            let ctx = Context::default();
            ctx.set_visuals(Theme::DEFAULT.visuals());
            let mut form = sample_form();
            form.drive.selected = google;
            let mut input =
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 640.0))), ..Default::default() };
            input.events.push(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let mut closed = false;
            let mut out = ctx.run_ui(input, |ui| {
                closed = show_sync_dialog(ui.ctx(), &mut form, true, false, &t).close;
            });
            out.textures_delta.clear();
            assert!(closed, "Escape should close Cloud Sync modal at viewport width {width}");
        }
    }
}
