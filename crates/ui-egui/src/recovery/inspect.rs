//! Search a verified archive without loading its contents into the live editor.
use super::*;
use crate::{i18n::format_message_id, theme::Tokens};

const PER_BATCH: usize = 10;

pub(super) struct Inspection {
    contents: backups::BackupContents,
    query: String,
    attachments_only: bool,
    matches: Vec<usize>,
    start: usize,
    pub(super) recovered: Option<PathBuf>,
}

impl Inspection {
    pub(super) fn new(contents: backups::BackupContents) -> Self {
        let matches = (0..contents.files.len()).collect();
        Self { contents, query: String::new(), attachments_only: false, matches, start: 0, recovered: None }
    }

    fn filter(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.start = 0;
        self.matches.clear();
        // Keep only indices. Large inventories are filtered once per change,
        // never laid out or searched in their entirety every frame.
        for (i, file) in self.contents.files.iter().enumerate() {
            if (!self.attachments_only || file.attachment)
                && (query.is_empty() || file.title.to_lowercase().contains(&query) || file.path.to_lowercase().contains(&query))
            {
                self.matches.push(i);
            }
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, t: &Tokens, can_recover: bool) -> Option<Task> {
        ui.strong(stamp(&self.contents.created));
        ui.label(format_message_id(
            "ui.recovery.verified",
            &[("count", &self.contents.files.len().to_string()), ("size", &size(self.contents.bytes))],
        ));
        ui.weak(tl_id!("ui.recovery.item_hint"));
        let search = ui.add_sized([ui.available_width(), 44.], egui::TextEdit::singleline(&mut self.query).hint_text(tl_id!("ui.search")));
        let attachments = ui.checkbox(&mut self.attachments_only, tl_id!("ui.recovery.assets_only"));
        if search.changed() || attachments.changed() {
            self.filter();
        }
        if self.matches.is_empty() {
            ui.label(tl_id!("ui.folio.no_matches"));
            return None;
        }
        if self.matches.len() > PER_BATCH {
            ui.horizontal_wrapped(|ui| {
                if touch_button(ui, tl_id!("ui.previous"), ButtonKind::Secondary, self.start > 0, t).clicked() {
                    self.start = self.start.saturating_sub(PER_BATCH);
                }
                if touch_button(ui, tl_id!("ui.next"), ButtonKind::Secondary, self.start + PER_BATCH < self.matches.len(), t).clicked() {
                    self.start += PER_BATCH;
                }
                ui.weak(format!("{}–{} / {}", self.start + 1, (self.start + PER_BATCH).min(self.matches.len()), self.matches.len()));
            });
        }
        let mut task = None;
        for i in self.matches.iter().skip(self.start).take(PER_BATCH) {
            let item = &self.contents.files[*i];
            ui.push_id(*i, |ui| {
                ui.separator();
                ui.strong(&item.title);
                ui.weak(&item.path);
                ui.horizontal_wrapped(|ui| {
                    let label = if item.page { tl_id!("ui.recovery.recover_page") } else { tl_id!("ui.recovery.recover_file") };
                    if touch_button(ui, label, ButtonKind::Secondary, can_recover, t).clicked() {
                        let name: String = item.title.chars().take(160).collect();
                        let title = format_message_id("ui.recovery.recovered_name", &[("name", &name)]);
                        task = Some(Task::RestoreItem {
                            id: self.contents.id.clone(),
                            digest: self.contents.digest.clone(),
                            entry: item.path.clone(),
                            title,
                        });
                    }
                    ui.weak(size(item.bytes));
                });
            });
        }
        task
    }
}

impl NocturneApp {
    pub(super) fn inspection_panel(&mut self, ctx: &Context, panel: &mut Panel) -> bool {
        let Some(view) = panel.inspection.as_mut() else { return true };
        let t = self.tokens;
        let busy = self.recovery.job.is_some();
        let recovered = view.recovered.is_some();
        let mut task = None;
        let mut back = false;
        let mut open = false;
        let res = Modal::new(("inspect-backup", &view.contents.id, recovered), tl_id!("ui.recovery.inspect"))
            .width(524.)
            .max_height_fraction(0.94)
            .show_with_footer(
                ctx,
                &t,
                |ui| {
                    ui.spacing_mut().interact_size.y = 44.;
                    if busy {
                        ui.spinner();
                        ui.label(tl_id!("ui.recovery.working"));
                    } else if let Some((message, error)) = &self.recovery.message
                        && (*error || recovered)
                    {
                        ui.colored_label(if *error { t.warn } else { t.accent_text }, message);
                    }
                    if !recovered {
                        if self.sync_job.is_some() {
                            ui.label(tl_id!("ui.kdrive_sync_in_progress"));
                        }
                        ui.add_enabled_ui(!busy, |ui| task = view.show(ui, &t, self.sync_job.is_none()));
                    }
                },
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        back = touch_button(ui, tl_id!("ui.back"), ButtonKind::Secondary, !busy, &t).clicked();
                        if recovered {
                            open = touch_button(ui, tl_id!("ui.open"), ButtonKind::Primary, true, &t).clicked();
                        }
                    });
                },
            );
        if res.closed {
            return false;
        }
        if back {
            if view.recovered.take().is_none() {
                panel.inspection = None;
            }
        } else if open && let Some(path) = view.recovered.as_ref() {
            self.open_page(path);
            return false;
        } else if let Some(task) = task {
            self.start_recovery(ctx, &panel.root, task);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{Settings, ops, testing::TempDir};

    #[test]
    fn search_covers_titles_and_paths_beyond_the_first_batch() {
        let t = TempDir::new("backup-filter");
        let settings = Settings::at(t.path().join("settings.toml"));
        let root = ops::create_notebook(t.path(), "Book", None, &settings).expect("notebook");
        let page = ops::create_node(&root, "Étude de terrain", nocturne_model::NodeKind::Page, None, &settings).expect("page");
        for i in 0..=PER_BATCH {
            std::fs::write(page.join(format!("assets/img{i}.jpg")), [i as u8]).expect("image");
        }
        let backup = backups::create_backup(&root, false).expect("backup");
        let mut view = Inspection::new(backups::inspect_backup(&root, &backup.id).expect("inspect"));
        assert!(view.matches.len() > PER_BATCH);
        view.start = PER_BATCH;
        view.query = "ASSETS/img9".into();
        view.filter();
        assert_eq!(view.start, 0);
        assert_eq!(view.matches.len(), 1);
        assert_eq!(view.contents.files[view.matches[0]].title, "img9.jpg");
        view.query = "ÉTUDE DE".to_owned();
        view.filter();
        assert_eq!(view.matches.len(), 1);
        assert!(view.contents.files[view.matches[0]].page);
        view.attachments_only = true;
        view.filter();
        assert!(view.matches.is_empty());
    }
}
