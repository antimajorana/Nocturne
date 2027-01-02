//! Events from the native document, photo, and incoming URL callbacks.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use objc2::MainThreadMarker;
use objc2_ui_kit::UIView;

use nocturne_ui_egui::{
    filepicker::{self, Selection},
    update::ios as updates,
};

pub(crate) const DELEGATE: &str = "NocturneAppDelegate";

thread_local! {
    static CONTEXT: RefCell<Option<egui::Context>> = const { RefCell::new(None) };
    static INCOMING: Cell<Incoming> = const { Cell::new(Incoming { quick_notes: 0, inbox_changed: false, failed: false }) };
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Incoming {
    pub quick_notes: usize,
    pub inbox_changed: bool,
    pub failed: bool,
}

// SAFETY: These signatures match the C functions in document_bridge.m. Picker
// callbacks run on the UIKit main queue and borrow their path only for the call.
// The handler and result function pointers remain valid for the app's lifetime.
#[allow(unsafe_code)]
unsafe extern "C" {
    fn nocturne_ios_set_incoming_handler(handler: extern "C" fn(c_int));
    fn nocturne_ios_pick_document(view: *const c_void, kind: c_int, callback: extern "C" fn(*const c_char, bool));
}

pub(crate) fn install(_mtm: MainThreadMarker) {
    crate::drive::install();
    // SAFETY: the C bridge retains only this static function pointer.
    #[allow(unsafe_code)]
    unsafe {
        nocturne_ios_set_incoming_handler(on_incoming);
    }
}

pub(crate) fn set_context(ctx: &egui::Context) {
    CONTEXT.with_borrow_mut(|current| *current = Some(ctx.clone()));
}

pub(crate) fn take_incoming() -> Incoming {
    INCOMING.take()
}

fn repaint() {
    CONTEXT.with_borrow(|current| {
        if let Some(ctx) = current {
            ctx.request_repaint();
        }
    });
}

extern "C" fn on_incoming(event: c_int) {
    let mut incoming = INCOMING.get();
    match event {
        0 => {
            log::info!("Quick Note URL received");
            incoming.quick_notes += 1;
        }
        1 => incoming.inbox_changed = true,
        _ => incoming.failed = true,
    }
    INCOMING.set(incoming);
    repaint();
}

extern "C" fn on_selection(path: *const c_char, failed: bool) {
    let selection = if failed {
        Selection::Failed
    } else if path.is_null() {
        Selection::Cancelled
    } else {
        // SAFETY: NSURL.fileSystemRepresentation is borrowed only for this native callback.
        #[allow(unsafe_code)]
        let path = unsafe { CStr::from_ptr(path) };
        Selection::Picked(PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes())))
    };
    filepicker::complete(selection);
    repaint();
}

extern "C" fn on_update_link(_path: *const c_char, failed: bool) {
    updates::complete(failed);
    repaint();
}

pub(crate) fn present_request(view: Option<&UIView>) {
    if crate::drive::present_request(view) {
        return;
    }
    let callback: extern "C" fn(*const c_char, bool);
    let kind = if let Some(dest) = updates::take_request() {
        callback = on_update_link;
        dest as c_int
    } else if let Some(request) = filepicker::take_request() {
        callback = on_selection;
        request as c_int
    } else {
        return;
    };
    let Some(view) = view else {
        callback(std::ptr::null(), true);
        return;
    };
    // SAFETY: the UIView is live and main-thread bound. UIKit retains it for its presentation.
    #[allow(unsafe_code)]
    unsafe {
        nocturne_ios_pick_document(std::ptr::from_ref(view).cast(), kind, callback);
    }
}
