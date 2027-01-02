//! Only these three destinations may leave the in-app Updates panel via UIKit.
//! Keep the discriminants in sync with NocturnePickerKind in document_bridge.m.
use std::cell::Cell;

pub const SOURCE: &str = "https://github.com/antimajorana/Nocturne/releases/latest/download/altstore-source.json";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(i32)]
pub enum Destination {
    SideStore = -1,
    AltStore = -2,
    Releases = -3,
}

thread_local! {
    static REQUEST: Cell<Option<Destination>> = const { Cell::new(None) };
    static FAILED: Cell<bool> = const { Cell::new(false) };
}

pub fn request(destination: Destination) {
    FAILED.set(false);
    REQUEST.set(Some(destination));
}

pub fn take_request() -> Option<Destination> {
    REQUEST.take()
}

pub fn complete(failed: bool) {
    FAILED.set(failed);
}

pub fn failed() -> bool {
    FAILED.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_user_request_opens_one_installer_and_failures_allow_retry() {
        assert_eq!(take_request(), None);
        for button in [Destination::SideStore, Destination::AltStore, Destination::Releases] {
            request(button);
            assert!(!failed());
            assert_eq!(take_request(), Some(button));
            assert_eq!(take_request(), None);
            complete(true);
            assert!(failed());
        }
        complete(false);
        assert!(SOURCE.ends_with("/latest/download/altstore-source.json"));
    }
}
