//! Compact, device-local sync hints. Persist only state transitions. The
//! transfer worker takes a snapshot of the queue, but a crash before apply
//! must still leave that snapshot marked as pending on the next launch.
use super::State;
use nocturne_engine::Session;
use nocturne_store::Settings;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Journal {
    key: String,
    saved: Hints,
}

#[derive(Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Hints {
    pending: bool,
    review: BTreeSet<String>,
}

impl State {
    pub(in crate::app) fn resume_sync(&mut self, session: &Session) {
        // A system update can relocate the private iPadOS app container.
        // Keep the default Documents library stable across this move while
        // still distinguishing custom library roots and desktop profiles.
        let root = session.root();
        let scoped = if cfg!(target_os = "ios") && root.ends_with("Documents/Nocturne") { std::path::Path::new("Documents/Nocturne") } else { root };
        let key = format!("sync_resume_{}", nocturne_engine::sync::sha256_bytes(scoped.as_os_str().as_encoded_bytes()));
        let saved: Hints = session.settings.get(&key).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
        self.pending_review = saved.review.clone();
        self.journal = Journal { key, saved };
        self.sync_pending = self.journal.saved.pending;
    }

    /// Keep private scratch work outside notebook folders. A leading dot
    /// also excludes this file from sync under custom storage layouts.
    pub(in crate::app) fn draft_path(&self, settings: &Settings) -> std::path::PathBuf {
        settings.path().with_file_name(format!(".nocturne-scratchpad-{}.svg", self.journal.key))
    }

    pub(in crate::app) fn mark_sync_pending(&mut self, settings: &Settings) {
        self.sync_pending = true;
        self.journal.write_pending(settings, true);
    }

    /// Queue even a download-only pass durably until the final checkpoint.
    /// On a clean cancellation the caller reinstates the original queue, and
    /// edits made while the worker is in flight remain independently pending.
    pub(in crate::app) fn begin_sync(&mut self, settings: &Settings) -> bool {
        self.journal.write_pending(settings, true);
        std::mem::take(&mut self.sync_pending)
    }

    pub(in crate::app) fn record_sync_result(&mut self, settings: &Settings) {
        self.journal.write_pending(settings, self.sync_pending);
    }

    pub(super) fn persist_review(&mut self, session: &Session) {
        if self.journal.saved.review != self.pending_review {
            self.journal.write(&session.settings, Hints { pending: self.journal.saved.pending, review: self.pending_review.clone() });
        }
    }
}

impl Journal {
    fn write_pending(&mut self, settings: &Settings, pending: bool) {
        if self.saved.pending != pending {
            self.write(settings, Hints { pending, review: self.saved.review.clone() });
        }
    }

    fn write(&mut self, settings: &Settings, hints: Hints) {
        match serde_json::to_string(&hints).map_err(|e| e.to_string()).and_then(|text| settings.set(&self.key, &text).map_err(|e| e.to_string())) {
            Ok(()) => self.saved = hints,
            Err(error) => log::warn!("Could not store sync status: {error}"),
        }
    }
}
