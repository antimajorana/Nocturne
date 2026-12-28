//! Coordinated access to a Google Drive sync document selected through Files.
use nocturne_engine::sync::{DriveDocument, SyncError};
use nocturne_ui_egui::drive_picker;
use objc2::MainThreadMarker;
use objc2_ui_kit::UIView;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

// SAFETY: the provider copies all input strings synchronously. Only the
// static picker callback is retained. Presentation runs on the main thread.
#[allow(unsafe_code)]
unsafe extern "C" {
    fn nocturne_ios_drive_access(key: *const c_char, original: *const c_char, updated: *const c_char) -> c_int;
    fn nocturne_ios_drive_forget(key: *const c_char);
    fn nocturne_ios_drive_pick(view: *const c_void, temporary: *const c_char, callback: extern "C" fn(*const c_char, bool, bool)) -> bool;
}

pub(crate) struct AppleDriveDocument(CString);

fn path_cstr(path: &Path) -> Result<CString, SyncError> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| SyncError::Io("Invalid sync file path.".into()))
}

impl AppleDriveDocument {
    pub(crate) fn open(identifier: &str) -> Result<Box<dyn DriveDocument>, SyncError> {
        let key = CString::new(identifier).map_err(|_| SyncError::NotConfigured("Choose a Google Drive sync file.".into()))?;
        Ok(Box::new(Self(key)))
    }

    pub(crate) fn forget(identifier: &str) {
        if let Ok(key) = CString::new(identifier) {
            // SAFETY: the key stays valid until the bridge returns.
            #[allow(unsafe_code)]
            unsafe {
                nocturne_ios_drive_forget(key.as_ptr());
            }
        }
    }

    fn access(&self, original: &Path, updated: Option<&Path>) -> Result<(), SyncError> {
        let original = path_cstr(original)?;
        let updated = updated.map(path_cstr).transpose()?;
        // SAFETY: all C strings live through the synchronous call. A null
        // replacement requests a read. No UIKit presentation occurs on the worker.
        #[allow(unsafe_code)]
        let result =
            unsafe { nocturne_ios_drive_access(self.0.as_ptr(), original.as_ptr(), updated.as_ref().map_or(std::ptr::null(), |s| s.as_ptr())) };
        match result {
            0 => Ok(()),
            1 => Err(SyncError::NotConfigured("Select the sync file again in Files to renew access.".into())),
            3 => Err(SyncError::SafetyRefused("Google Drive changed during sync. Wait for Drive to finish, then sync again.".into())),
            4 => Err(SyncError::SafetyRefused("Choose a Drive location outside the notebooks folder.".into())),
            _ => Err(SyncError::Io("Files could not access the sync document. Check your connection and edit access in Drive.".into())),
        }
    }
}

impl DriveDocument for AppleDriveDocument {
    fn read_into(&self, destination: &Path) -> Result<(), SyncError> {
        self.access(destination, None)
    }

    fn replace(&self, original: &Path, updated: &Path) -> Result<(), SyncError> {
        self.access(original, Some(updated))
    }
}

pub(crate) fn install() {
    nocturne_engine::sync::register_drive_opener(AppleDriveDocument::open, AppleDriveDocument::forget);
}

extern "C" fn picked(identifier: *const c_char, failed: bool, exported: bool) {
    if exported {
        drive_picker::exported();
        return;
    }
    let result = if failed {
        Err("Files could not retain access. If you exported the file, use Open sync file to select it in Drive.".to_owned())
    } else if identifier.is_null() {
        Ok(None)
    } else {
        // SAFETY: the picker supplies a NUL-terminated UUID until this callback returns.
        #[allow(unsafe_code)]
        let key = unsafe { CStr::from_ptr(identifier) }.to_string_lossy();
        Ok(Some(format!("files:{key}")))
    };
    drive_picker::complete(result);
}

/// Called by the UIKit host on the main thread, before the import picker.
pub(crate) fn present_request(view: Option<&UIView>) -> bool {
    // Both UIKit and the pending egui request belong to the main thread.
    // Leave the request queued if this is called from another thread.
    let Some(_mtm) = MainThreadMarker::new() else { return false };
    let Some(create) = drive_picker::take_request() else {
        return false;
    };
    let Some(view) = view else {
        drive_picker::complete(Err("Files is unavailable. Reopen Nocturne and try again.".into()));
        return true;
    };
    let mut temporary = None;
    if create {
        let path = std::env::temp_dir().join(format!("Nocturne-{}.sync.zip", nocturne_model::id::new_id()));
        if let Err(e) = nocturne_engine::sync::create_drive_document(&path) {
            drive_picker::complete(Err(e.to_string()));
            return true;
        }
        temporary = Some(path);
    }
    let path = match temporary.as_deref().map(path_cstr).transpose() {
        Ok(path) => path,
        Err(e) => {
            if let Some(path) = temporary {
                let _ = std::fs::remove_file(path);
            }
            drive_picker::complete(Err(e.to_string()));
            return true;
        }
    };
    // SAFETY: the host owns a live UIView on the main thread. The bridge
    // copies the path before returning and stores only a static callback.
    #[allow(unsafe_code)]
    let shown = unsafe { nocturne_ios_drive_pick(std::ptr::from_ref(view).cast(), path.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()), picked) };
    if !shown {
        if let Some(path) = temporary {
            let _ = std::fs::remove_file(path);
        }
        drive_picker::complete(Err("Close the current file picker and try again.".into()));
    }
    true
}
