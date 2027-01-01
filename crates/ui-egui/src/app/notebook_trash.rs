//! One deletion flow for the notebook tree and the File > Open list.
use super::{Context, NavHistory, NocturneApp, Output, params, path_str};
use crate::{
    modal::{ButtonKind, Modal, touch_button},
    tl_id,
};
use std::path::Path;

impl NocturneApp {
    pub(super) fn confirm_notebook_trash(&mut self, ctx: &Context, path: &Path, title: &str) -> bool {
        let local = path.parent() == Some(self.session.root());
        let blocked = if self.sync_job.is_some() {
            Some(tl_id!("ui.kdrive_sync_in_progress"))
        } else if self.recovery.working_on(path) || self.import_job.is_some() {
            Some(tl_id!("ui.recovery.working"))
        } else if self.recovery.has_pending_conflicts_for(&self.session, path) {
            Some(tl_id!("ui.recovery.review"))
        } else {
            None
        };
        let action = if local { tl_id!("ui.delete_notebook") } else { tl_id!("ui.remove_from_list") };
        let t = self.tokens;
        let mut confirm = false;
        let mut cancel = false;
        let result = Modal::new("delete-notebook-modal", action).backdrop_id("delete-notebook-modal-backdrop").width(460.0).show_with_footer(
            ctx,
            &t,
            |ui| {
                if local {
                    ui.label(crate::i18n::format_message_id("ui.trash.move", &[("title", title)]));
                    ui.add_space(6.0);
                    ui.label(tl_id!("ui.trash.hint"));
                } else {
                    ui.strong(title);
                    ui.label(tl_id!("ui.trash.external"));
                }
                if let Some(reason) = blocked {
                    ui.colored_label(t.warn, reason);
                }
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    cancel = touch_button(ui, tl_id!("ui.cancel"), ButtonKind::Secondary, true, &t).clicked();
                    confirm = touch_button(ui, action, if local { ButtonKind::Danger } else { ButtonKind::Primary }, blocked.is_none(), &t).clicked();
                });
            },
        );
        if cancel || result.closed {
            return false;
        }
        if !confirm || blocked.is_some() {
            return true;
        }
        self.save_now();
        if self.is_dirty() {
            return true;
        }
        let command = if local { "notebook.trash" } else { "notebook.close" };
        if self.run(command, &params(&[("path", &path_str(path))])).is_none() {
            let message = crate::i18n::format_message_id("ui.the_notebook_could_not_be_deleted_error", &[("error", &self.status)]);
            self.alert("delete-failed", action, &message);
            return false;
        }
        self.remove_recent_notebook(path);
        if self.editor.as_ref().is_some_and(|editor| editor.dir.starts_with(path)) {
            self.editor = None;
            self.pad = None;
            self.math_ocr = None;
            self.pending_math_ocr_start = None;
            self.nav = NavHistory::default();
            self.leave_writing_focus();
            let _ = self.session.settings.set("last_page", "");
        }
        if self.selected.as_ref().is_some_and(|selected| selected.starts_with(path)) {
            self.selected = None;
        }
        self.open.retain(|p| !p.starts_with(path));
        self.library_grid.invalidate_all();
        if local {
            self.say(tl_id!("ui.deleted_notebook"));
        }
        false
    }

    pub(super) fn restore_recycled_item(&mut self, notebook: Option<&Path>, id: &str) -> bool {
        if let Some(path) = notebook {
            return self.run("recycle.restore", &params(&[("notebook", &path_str(path)), ("id", id)])).is_some();
        }
        match self.run("notebook.restore", &params(&[("id", id)])) {
            Some(Output::Path(path)) => {
                self.remember_recent_notebook(&path);
                self.open.insert(path);
                true
            }
            _ => false,
        }
    }
}
