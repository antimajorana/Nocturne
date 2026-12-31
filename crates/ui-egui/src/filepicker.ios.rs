//! File and folder dialogs on iOS / iPadOS, under the name `rfd` that `app.rs` calls.
//!
//! UIKit pickers return through the run loop. Requests carry the original destination with
//! them so a callback can never accidentally insert into a different page.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

thread_local! {
    static NOTICE: RefCell<Option<String>> = const { RefCell::new(None) };
    static PICKER: RefCell<PickerState> = const { RefCell::new(PickerState::Idle) };
}

/// Native picker to present.
#[derive(Clone, Copy)]
#[repr(i32)]
pub enum PickerKind {
    File,
    Pdf,
    ImageFile,
    Photo,
}

pub(crate) enum Destination {
    Citations,
    Attach(PathBuf),
    Printout(PathBuf),
    NewPrintout(PathBuf),
    NewPicture(PathBuf),
}

/// UIKit reports cancellation separately from failure.
pub enum Selection {
    Picked(PathBuf),
    Cancelled,
    Failed,
}

enum PickerState {
    Idle,
    Requested(PickerKind, Destination),
    Presented(Destination),
    Completed(Destination, Selection),
}

pub(crate) fn request(kind: PickerKind, destination: Destination) {
    PICKER.with_borrow_mut(|state| {
        if matches!(state, PickerState::Idle) {
            *state = PickerState::Requested(kind, destination);
        }
    });
}

/// Takes the next main-thread request and waits for its delegate callback.
pub fn take_request() -> Option<PickerKind> {
    PICKER.with_borrow_mut(|state| match std::mem::replace(state, PickerState::Idle) {
        PickerState::Requested(request, destination) => {
            *state = PickerState::Presented(destination);
            Some(request)
        }
        other => {
            *state = other;
            None
        }
    })
}

/// Delivers the main-thread callback for the presented picker.
pub fn complete(selection: Selection) {
    PICKER.with_borrow_mut(|state| {
        if matches!(state, PickerState::Presented(_))
            && let PickerState::Presented(destination) = std::mem::replace(state, PickerState::Idle)
        {
            *state = PickerState::Completed(destination, selection);
        }
    });
}

pub(crate) fn take_selection() -> Option<(Destination, Selection)> {
    PICKER.with_borrow_mut(|state| match std::mem::replace(state, PickerState::Idle) {
        PickerState::Completed(destination, selection) => Some((destination, selection)),
        other => {
            *state = other;
            None
        }
    })
}

/// The note left by the last dialog that could not open, taken once.
pub fn take_notice() -> Option<String> {
    NOTICE.with(|notice| notice.borrow_mut().take())
}

fn unavailable() {
    let note = crate::tl_id!("ui.ios_no_file_picker").to_string();
    log::info!("file dialog requested on iOS: {note}");
    NOTICE.with(|notice| *notice.borrow_mut() = Some(note));
}

/// The subset of `rfd::FileDialog` that Nocturne uses.
#[derive(Default)]
pub struct FileDialog;

impl FileDialog {
    pub fn new() -> FileDialog {
        FileDialog
    }
    pub fn set_title(self, _title: impl Into<String>) -> FileDialog {
        self
    }
    pub fn set_directory(self, _path: impl AsRef<Path>) -> FileDialog {
        self
    }
    pub fn set_file_name(self, _name: impl Into<String>) -> FileDialog {
        self
    }
    pub fn add_filter(self, _name: impl Into<String>, _extensions: &[impl ToString]) -> FileDialog {
        self
    }
    pub fn pick_file(self) -> Option<PathBuf> {
        unavailable();
        None
    }
    pub fn pick_folder(self) -> Option<PathBuf> {
        unavailable();
        None
    }
    pub fn save_file(self) -> Option<PathBuf> {
        unavailable();
        None
    }
}
