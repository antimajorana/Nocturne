//! Selection stays local to the dialog until Save or Sync Now. Unsaved grants
//! are released even if Escape closes the dialog while Files is presenting.
use crate::{modal, theme::Tokens};
use egui::{RichText, Ui};
use nocturne_engine::{
    Session,
    sync::{SyncProvider, VerifiedDrive, forget_drive_grant},
};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug)]
struct Choice {
    document: String,
    saved: AtomicBool,
}

#[cfg(any(target_os = "ios", target_os = "windows", target_os = "linux", target_os = "macos"))]
impl Choice {
    fn new(document: String) -> Self {
        Self { document, saved: AtomicBool::new(false) }
    }
}

impl Drop for Choice {
    fn drop(&mut self) {
        if !self.saved.load(Ordering::Relaxed) {
            forget_drive_grant(&self.document);
        }
    }
}

type Check = Arc<std::sync::Mutex<Option<Result<VerifiedDrive, String>>>>;

#[derive(Clone, Debug, Default)]
pub struct DriveForm {
    pub selected: bool,
    pub auto_sync: bool,
    current: Option<String>,
    pending: Option<Arc<Choice>>,
    verification: Option<VerifiedDrive>,
    checking: Option<Check>,
    awaiting_open: bool,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "ios"))]
    root: std::path::PathBuf,
    #[cfg(target_os = "ios")]
    response: Option<ios::Response>,
}

impl DriveForm {
    pub fn from_session(session: &Session, has_token: bool) -> Self {
        let provider = SyncProvider::load(&session.settings);
        let mut form = Self {
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "ios"))]
            root: session.root().to_owned(),
            ..Self::default()
        };
        match provider {
            SyncProvider::GoogleDrive { document, auto_sync, library, .. } => {
                form.selected = true;
                if library == nocturne_engine::sync::drive_library_key(session.root()) {
                    form.current = Some(document);
                    form.auto_sync = auto_sync;
                }
            }
            SyncProvider::Off => form.selected = nocturne_engine::sync::drive_available(),
            SyncProvider::KDrive => form.selected = !has_token && nocturne_engine::sync::drive_available(),
        }
        form
    }

    pub fn verified(&self) -> Option<&str> {
        if self.awaiting_open {
            return None;
        }
        if let Some(choice) = &self.pending {
            return self.verification.as_ref().map(|_| choice.document.as_str());
        }
        self.current.as_deref()
    }

    pub fn verification(&self) -> Option<VerifiedDrive> {
        self.verification.clone()
    }

    #[cfg(any(target_os = "ios", target_os = "windows", target_os = "linux", target_os = "macos"))]
    fn inspect(&mut self, choice: Arc<Choice>, ui: &Ui) -> Result<(), String> {
        let response = Check::default();
        let reply = Arc::clone(&response);
        let file = Arc::clone(&choice);
        let root = self.root.clone();
        let ctx = ui.ctx().clone();
        std::thread::Builder::new()
            .name("nocturne-drive-check".into())
            .spawn(move || {
                let result = nocturne_engine::sync::inspect_drive_document(&root, &file.document).map_err(|e| e.to_string());
                if let Ok(mut slot) = reply.lock() {
                    *slot = Some(result);
                }
                ctx.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        self.pending = Some(choice);
        self.verification = None;
        self.auto_sync = false;
        self.checking = Some(response);
        ui.ctx().request_repaint();
        Ok(())
    }

    pub fn committed(&mut self) {
        if let Some(choice) = self.pending.take() {
            self.verification = None;
            choice.saved.store(true, Ordering::Relaxed);
            self.current = Some(choice.document.clone());
        }
    }

    pub fn clear(&mut self) {
        self.current = None;
        self.pending = None;
        self.verification = None;
        self.checking = None;
        self.awaiting_open = false;
        self.auto_sync = false;
    }

    pub fn picking(&self) -> bool {
        if self.checking.is_some() {
            return true;
        }
        #[cfg(target_os = "ios")]
        {
            self.response.is_some()
        }
        #[cfg(not(target_os = "ios"))]
        {
            false
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn choose(&mut self, create: bool, ui: &Ui) -> Result<(), String> {
        use nocturne_engine::sync::DriveFile;
        let dialog = rfd::FileDialog::new().add_filter("Nocturne", &["zip"]);
        let choice = if create { dialog.set_file_name("Nocturne.sync.zip").save_file() } else { dialog.pick_file() };
        if let Some(path) = choice {
            let path = if create && path.extension().is_none() { path.with_extension("sync.zip") } else { path };
            let document = path.to_str().ok_or_else(|| crate::tl_id!("ui.drive_path_invalid").to_string())?.to_owned();
            if create {
                DriveFile::create(&path, &self.root).map_err(|e| e.to_string())?;
            } else {
                DriveFile::open(&path, &self.root).map_err(|e| e.to_string())?;
            }
            self.inspect(Arc::new(Choice::new(document)), ui)?;
        }
        Ok(())
    }

    #[cfg(target_os = "ios")]
    fn choose(&mut self, create: bool, ui: &Ui) -> Result<(), String> {
        self.response = Some(ios::request(create, ui.ctx().clone())?);
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "ios")))]
    fn choose(&mut self, _create: bool, _ui: &Ui) -> Result<(), String> {
        Err(crate::tl_id!("ui.drive_unavailable").to_string())
    }

    pub fn draw(&mut self, ui: &mut Ui, tokens: &Tokens, message: &mut Option<(String, bool)>) -> bool {
        if !nocturne_engine::sync::drive_available() {
            ui.label(crate::tl_id!("ui.drive_unavailable"));
            return false;
        }
        #[cfg(target_os = "ios")]
        if let Some(result) = self.response.as_ref().and_then(ios::take_result) {
            self.response = None;
            match result {
                Ok(ios::Selection::File(choice)) => *message = self.inspect(choice, ui).err().map(|e| (e, true)),
                Ok(ios::Selection::Exported) => {
                    self.pending = None;
                    self.verification = None;
                    self.awaiting_open = true;
                    *message = Some((crate::tl_id!("ui.drive_exported").to_string(), false));
                    ui.ctx().request_repaint();
                }
                Ok(ios::Selection::Cancelled) => {}
                Err(err) => *message = Some((err, true)),
            }
        }
        let instruction = if cfg!(target_os = "ios") { crate::tl_id!("ui.drive_intro_ios") } else { crate::tl_id!("ui.drive_intro_desktop") };
        ui.label(RichText::new(instruction).color(tokens.text));
        ui.add_space(8.0);
        let completed = self.checking.as_ref().and_then(|check| check.lock().ok()?.take());
        if let Some(result) = completed {
            self.checking = None;
            match result {
                Ok(id) => {
                    self.verification = Some(id);
                    self.awaiting_open = false;
                }
                Err(err) => {
                    self.pending = None;
                    self.verification = None;
                    *message = Some((err, true));
                }
            }
            ui.ctx().request_repaint();
        }
        if self.checking.is_some() {
            ui.label(crate::tl_id!("ui.drive_checking"));
        } else if let Some(document) = self.verified() {
            let label = if document.starts_with("files:") {
                crate::tl_id!("ui.drive_in_files").to_string()
            } else {
                Path::new(document).file_name().unwrap_or_default().to_string_lossy().into_owned()
            };
            ui.label(RichText::new(label).strong().color(tokens.text));
            if self.pending.is_some() {
                ui.label(RichText::new(crate::tl_id!("ui.drive_pending")).color(tokens.muted));
            }
        }
        let mut disconnect = false;
        ui.add_enabled_ui(!self.picking(), |ui| {
            ui.spacing_mut().interact_size.y = 44.0;
            ui.horizontal_wrapped(|ui| {
                for (create, label) in [(true, crate::tl_id!("ui.drive_create")), (false, crate::tl_id!("ui.drive_open"))] {
                    if modal::touch_button(ui, label, modal::ButtonKind::Secondary, true, tokens).clicked() {
                        *message = self.choose(create, ui).err().map(|e| (e, true));
                    }
                }
            });
            ui.add_space(6.0);
            ui.checkbox(&mut self.auto_sync, crate::tl_id!("ui.kdrive_auto_sync_label"));
            ui.label(RichText::new(crate::tl_id!("ui.drive_scope")).color(tokens.muted));
            ui.add_space(6.0);
            ui.label(RichText::new(crate::tl_id!("ui.drive_import")).color(tokens.muted));
            if self.current.is_some() && !self.awaiting_open {
                ui.add_space(8.0);
                disconnect = modal::touch_button(ui, crate::tl_id!("ui.drive_disconnect"), modal::ButtonKind::Secondary, true, tokens).clicked();
            }
        });
        disconnect
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use super::*;
    use std::{
        cell::RefCell,
        sync::{Mutex, Weak},
    };

    #[derive(Debug)]
    pub(super) enum Selection {
        Cancelled,
        Exported,
        File(Arc<Choice>),
    }
    type ResultSlot = Option<Result<Selection, String>>;
    pub(super) type Response = Arc<Mutex<ResultSlot>>;
    struct Request {
        create: Option<bool>,
        response: Weak<Mutex<ResultSlot>>,
        ctx: egui::Context,
    }
    thread_local! {
        static REQUEST: RefCell<Option<Request>> = const { RefCell::new(None) };
    }

    pub(super) fn request(create: bool, ctx: egui::Context) -> Result<Response, String> {
        REQUEST.with_borrow_mut(|current| {
            if current.is_some() {
                return Err(crate::tl_id!("ui.drive_picker_busy").to_string());
            }
            ctx.request_repaint();
            let response = Response::default();
            *current = Some(Request { create: Some(create), response: Arc::downgrade(&response), ctx });
            Ok(response)
        })
    }

    pub(super) fn take_result(response: &Response) -> ResultSlot {
        response.lock().ok()?.take()
    }

    pub fn take_request() -> Option<bool> {
        REQUEST.with_borrow_mut(|current| {
            let pending = current.as_mut()?;
            if pending.response.strong_count() == 0 && pending.create.is_some() {
                *current = None;
                return None;
            }
            pending.create.take()
        })
    }

    pub fn complete(result: Result<Option<String>, String>) {
        deliver(result.map(|selection| match selection {
            Some(document) => Selection::File(Arc::new(Choice::new(document))),
            None => Selection::Cancelled,
        }));
    }

    pub fn exported() {
        deliver(Ok(Selection::Exported));
    }

    fn deliver(result: Result<Selection, String>) {
        if let Some(request) = REQUEST.with_borrow_mut(Option::take)
            && let Some(response) = request.response.upgrade()
        {
            if let Ok(mut slot) = response.lock() {
                *slot = Some(result);
            }
            request.ctx.request_repaint();
        }
    }
}

#[cfg(target_os = "ios")]
pub use ios::{complete, exported, take_request};
