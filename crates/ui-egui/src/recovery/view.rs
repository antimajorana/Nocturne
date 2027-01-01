use super::*;
use crate::theme::Tokens;
use ButtonKind::{Danger, Primary, Secondary};
use egui::Ui;

fn button(ui: &mut Ui, label: &str, enabled: bool, t: &Tokens) -> bool {
    touch_button(ui, label, Secondary, enabled, t).clicked()
}

enum Action {
    Start(Task),
    SetDaily,
    Save,
    History,
    Deleted,
    Sync,
    RetrySync,
    Mark(String, bool),
    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    Export(String),
}

impl NocturneApp {
    pub(in super::super) fn recovery_panel(&mut self, ctx: &Context, p: &mut Panel) -> bool {
        let t = self.tokens;
        let mut action = None;
        let busy = self.recovery.job.is_some();
        let tree = self.session.tree();
        let mut book = p.root.clone();
        let selected = tree.iter().find(|node| node.path == book);
        let mut close = false;
        let response = Modal::new("notebook-recovery", tl_id!("ui.recovery.title")).width(562.0).max_height_fraction(0.94).show_with_footer(
            ctx,
            &t,
            |ui| {
                ui.spacing_mut().interact_size.y = 44.0;
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                if let Some(ed) = self.editor.as_ref() {
                    ui.strong(&ed.title);
                    ui.weak(tl_id!("ui.folio.local"));
                    ui.label(self.page_save_state(ed));
                    if self.status_is_error && self.is_dirty() {
                        ui.colored_label(t.warn, &self.status);
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if self.is_dirty() && touch_button(ui, tl_id!("ui.save"), Primary, true, &t).clicked() {
                        action = Some(Action::Save);
                    }
                    if self.editor.is_some() && button(ui, tl_id!("ui.page_versions_2"), true, &t) {
                        action = Some(Action::History);
                    }
                    if button(ui, tl_id!("ui.deleted_pages"), true, &t) {
                        action = Some(Action::Deleted);
                    }
                    if button(ui, tl_id!("ui.kdrive_sync_title"), !self.recovery.publishing(), &t) {
                        action = Some(Action::Sync);
                    }
                });
                ui.strong(tl_id!("ui.kdrive_sync_title"));
                if self.sync_job.is_some() {
                    ui.label(tl_id!("ui.kdrive_sync_in_progress"));
                } else if let Some(summary) = p.last_sync.as_ref() {
                    ui.weak(summary);
                    if self.recovery.sync_pending {
                        ui.weak(tl_id!("ui.recovery.pending"));
                    }
                } else if self.recovery.sync_pending && self.sync_has_token == Some(true) {
                    ui.weak(tl_id!("ui.folio.pending"));
                } else {
                    ui.weak(tl_id!("ui.folio.nosync"));
                }
                if let Some(message) = self.folio.sync_failure.as_ref() {
                    ui.colored_label(t.warn, tl_id!("ui.folio.sync_error"));
                    ui.label(message);
                    if button(ui, tl_id!("ui.folio.sync_retry"), !self.recovery.publishing() && self.sync_job.is_none(), &t) {
                        action = Some(Action::RetrySync);
                    }
                }
                ui.separator();
                if tree.is_empty() {
                    ui.label(tl_id!("ui.recovery.bad_book"));
                    return;
                }
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ComboBox::from_id_salt("recovery-notebook")
                        .width(ui.available_width())
                        .selected_text(selected.map(|node| node.info.title.as_str()).unwrap_or_else(|| tl_id!("ui.notebook")))
                        .show_ui(ui, |ui| {
                            for node in tree {
                                ui.selectable_value(&mut book, node.path.clone(), &node.info.title);
                            }
                        });
                    ui.horizontal_wrapped(|ui| {
                        for (tab, label) in [
                            (Tab::Backups, tl_id!("ui.recovery.backups")),
                            (Tab::Conflicts, tl_id!("ui.recovery.conflicts")),
                            (Tab::Check, tl_id!("ui.recovery.check")),
                        ] {
                            if ui.selectable_value(&mut p.tab, tab, label).changed() {
                                p.confirm_delete = None;
                                p.refresh = true;
                            }
                        }
                    });
                });
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tl_id!("ui.recovery.working"));
                    });
                } else if let Some((text, error)) = self.recovery.message.as_ref() {
                    ui.colored_label(if *error { t.warn } else { t.accent_text }, text);
                }
                if selected.is_none() || book != p.root {
                    return;
                }
                if p.refresh && !busy {
                    p.refresh = false;
                    action = Some(Action::Start(match p.tab {
                        Tab::Backups => Task::List,
                        Tab::Conflicts => Task::Scan,
                        Tab::Check => Task::Check,
                    }));
                }
                ui.add_enabled_ui(!busy, |ui| {
                    let sub = match p.tab {
                        Tab::Backups => self.backup_rows(ui, p),
                        Tab::Conflicts => self.conflict_rows(ui, p),
                        Tab::Check => self.check_rows(ui, p),
                    };
                    if sub.is_some() {
                        action = sub;
                    }
                });
            },
            |ui| {
                close = button(ui, tl_id!("ui.close"), true, &t);
            },
        );
        if close || response.closed {
            return false;
        }
        if book != p.root {
            self.set_recovery_book(p, book);
            return true;
        }
        match action {
            Some(Action::Start(task)) => self.start_recovery(ctx, &p.root, task),
            Some(Action::Save) => self.save_now(),
            Some(Action::History) => {
                if let Some(path) = self.editor.as_ref().map(|ed| ed.dir.clone()) {
                    self.show_page_versions(&path);
                    return self.dialog.is_none();
                }
            }
            Some(Action::Deleted) => {
                self.dialog = Some(self.recycle_bin_dialog());
                return false;
            }
            Some(Action::RetrySync) => {
                self.sync_now(ctx);
                return false;
            }
            Some(Action::Sync) => {
                self.open_cloud_sync_dialog();
                return false;
            }
            Some(Action::SetDaily) => {
                let saved =
                    settings_key(&p.root, "daily").is_some_and(|k| self.session.settings.set(&k, if p.auto { "true" } else { "false" }).is_ok());
                if !saved {
                    p.auto = !p.auto;
                    self.recovery_error(tl_id!("ui.recovery.pref_error"));
                } else if p.auto {
                    self.recovery.next_auto = None;
                }
            }
            Some(Action::Mark(id, value)) => self.mark_reviewed(p, id, value),
            #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
            Some(Action::Export(id)) => self.export_archive(ctx, &p.root, id),
            None => {}
        }
        true
    }

    fn backup_rows(&self, ui: &mut Ui, p: &mut Panel) -> Option<Action> {
        let t = &self.tokens;
        let mut action = None;
        if self.session_only_storage {
            ui.label(tl_id!("ui.kept_in_this_tab"));
            return None;
        }
        if let Some(b) = self.recovery.results.archives.iter().filter(|b| b.problem.is_none()).max_by_key(|b| &b.created) {
            ui.strong(tl_id!("ui.folio.backup"));
            ui.label(stamp(&b.created));
        } else if self.recovery.job.is_none() && !p.refresh {
            ui.weak(tl_id!("ui.folio.none"));
        }
        ui.label(tl_id!("ui.recovery.backup_hint"));
        ui.horizontal_wrapped(|ui| {
            if touch_button(ui, tl_id!("ui.recovery.create"), Primary, self.sync_job.is_none(), t).clicked() {
                action = Some(Action::Start(Task::Create));
            }
            if button(ui, tl_id!("ui.refresh"), true, t) {
                action = Some(Action::Start(Task::List));
            }
        });
        if ui.checkbox(&mut p.auto, tl_id!("ui.recovery.daily")).changed() {
            action = Some(Action::SetDaily);
        }
        for b in &self.recovery.results.archives {
            ui.push_id(&b.id, |ui| {
                ui.separator();
                if let Some(problem) = &b.problem {
                    ui.colored_label(t.warn, problem);
                    ui.weak(&b.id);
                } else {
                    ui.strong(stamp(&b.created));
                    ui.weak(format!(
                        "{} · {}",
                        if b.automatic { tl_id!("ui.recovery.automatic") } else { tl_id!("ui.recovery.manual") },
                        size(b.bytes)
                    ));
                }
                if p.confirm_delete.as_ref() == Some(&b.id) {
                    ui.label(tl_id!("ui.recovery.confirm_delete"));
                    ui.horizontal_wrapped(|ui| {
                        if button(ui, tl_id!("ui.cancel"), true, t) {
                            p.confirm_delete = None;
                        }
                        if touch_button(ui, tl_id!("ui.delete"), Danger, true, t).clicked() {
                            p.confirm_delete = None;
                            action = Some(Action::Start(Task::Delete(b.id.clone())));
                        }
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        if b.problem.is_none() {
                            if button(ui, tl_id!("ui.recovery.restore_copy"), self.sync_job.is_none(), t) {
                                action = Some(Action::Start(Task::Restore(b.id.clone())));
                            }
                            #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
                            if button(ui, tl_id!("ui.recovery.export"), true, t) {
                                action = Some(Action::Export(b.id.clone()));
                            }
                        }
                        if button(ui, tl_id!("ui.delete"), true, t) {
                            p.confirm_delete = Some(b.id.clone());
                        }
                    });
                }
            });
        }
        action
    }

    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    fn export_archive(&mut self, ctx: &Context, root: &Path, id: String) {
        let filename = format!("Nocturne-{}-{}.zip", time::iso_now().replace(':', "-"), id);
        #[cfg(target_os = "ios")]
        let dest = {
            let Some(docs) = self.session.root().parent() else {
                self.recovery_error(tl_id!("ui.recovery.bad_book"));
                return;
            };
            let dir = docs.join("Backups");
            if let Err(e) = std::fs::create_dir(&dir)
                && e.kind() != io::ErrorKind::AlreadyExists
            {
                self.recovery_error(e);
                return;
            }
            if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir()) {
                self.recovery_error(tl_id!("ui.recovery.bad_book"));
                return;
            }
            dir.join(filename)
        };
        #[cfg(not(target_os = "ios"))]
        let Some(dest) =
            rfd::FileDialog::new().set_title(tl_id!("ui.recovery.export")).set_file_name(&filename).add_filter("ZIP", &["zip"]).save_file()
        else {
            return;
        };
        self.start_recovery(ctx, root, Task::Export(id, dest));
    }

    fn conflict_rows(&self, ui: &mut Ui, p: &mut Panel) -> Option<Action> {
        let t = &self.tokens;
        let mut action = None;
        let rows = &self.recovery.results.conflicts;
        ui.label(tl_id!("ui.recovery.conflict_hint"));
        ui.horizontal_wrapped(|ui| {
            if button(ui, tl_id!("ui.refresh"), true, t) {
                action = Some(Action::Start(Task::Scan));
            }
            ui.checkbox(&mut p.show_reviewed, tl_id!("ui.recovery.show_reviewed"));
        });
        let mut count = 0;
        for c in rows {
            let reviewed = p.reviewed.contains(&c.digest);
            if reviewed && !p.show_reviewed {
                continue;
            }
            count += 1;
            ui.push_id(&c.digest, |ui| {
                ui.separator();
                ui.strong(c.path.strip_prefix(&p.root).unwrap_or(&c.path).to_string_lossy().as_ref());
                ui.weak(size(c.bytes));
                if let Some((_, a, b)) = self.recovery.results.comparison.as_ref().filter(|(id, _, _)| id == &c.digest) {
                    let sides = [(tl_id!("ui.recovery.current"), a), (tl_id!("ui.recovery.incoming"), b)];
                    let show = |ui: &mut Ui, index: usize| {
                        let (label, text) = sides[index];
                        egui::Frame::NONE.fill(t.faint).corner_radius(10).inner_margin(10).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.strong(label);
                            egui::ScrollArea::vertical().id_salt(("side", index)).max_height(136.0).auto_shrink([false, true]).show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.add(egui::Label::new(text.trim()).wrap());
                                });
                            });
                        });
                    };
                    if ui.available_width() >= 430.0 {
                        ui.columns(2, |cols| {
                            show(&mut cols[0], 0);
                            show(&mut cols[1], 1);
                        });
                    } else {
                        show(ui, 0);
                        show(ui, 1);
                    }
                    if c.can_recover && touch_button(ui, tl_id!("ui.recovery.keep"), Primary, self.sync_job.is_none(), t).clicked() {
                        let name = c.original.parent().and_then(nocturne_store::tree::read_node).map(|n| n.title).unwrap_or_default();
                        let title =
                            crate::i18n::format_message_id("ui.recovery.recovered_name", &[("name", &name.chars().take(156).collect::<String>())]);
                        action = Some(Action::Start(Task::Recover(c.clone(), title)));
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if button(ui, tl_id!("ui.recovery.compare"), true, t) {
                        action = Some(Action::Start(Task::Compare(c.clone())));
                    }
                    if button(ui, if reviewed { tl_id!("ui.recovery.unmark") } else { tl_id!("ui.recovery.mark") }, true, t) {
                        action = Some(Action::Mark(c.digest.clone(), !reviewed));
                    }
                });
            });
        }
        if count == 0 && self.recovery.job.is_none() && !p.refresh && !self.recovery.message.as_ref().is_some_and(|(_, error)| *error) {
            ui.weak(tl_id!("ui.recovery.clear"));
        }
        action
    }

    fn check_rows(&self, ui: &mut Ui, p: &Panel) -> Option<Action> {
        let t = &self.tokens;
        ui.label(tl_id!("ui.recovery.check_hint"));
        if button(ui, tl_id!("ui.recovery.run_check"), true, t) {
            return Some(Action::Start(Task::Check));
        }
        if let Some(report) = &self.recovery.results.check {
            ui.label(crate::i18n::format_message_id(
                "ui.recovery.report",
                &[("count", &report.nodes.to_string()), ("issues", &report.problems.len().to_string())],
            ));
            for item in &report.problems {
                ui.separator();
                ui.strong(item.path.strip_prefix(&p.root).unwrap_or(&item.path).to_string_lossy().as_ref());
                ui.label(&item.message);
            }
        }
        None
    }
}
