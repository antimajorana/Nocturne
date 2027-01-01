//! Pair UIKit delegate calls around application-originated document changes.
//! The delegate can synchronously ask for text, selection or caret geometry.

use super::TextDocumentModel;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    BeforeText,
    BeforeSelection,
    AfterSelection,
    AfterText,
}

pub(super) struct Changes {
    text: bool,
    selection: bool,
}

impl Changes {
    pub(super) fn between(before: &TextDocumentModel, after: &TextDocumentModel) -> Self {
        // Even identical strings are different input contexts after switching
        // editors. A layout-only change and the echo of native typing are silent.
        let context = before.target != after.target || before.focused != after.focused || before.window_start != after.window_start;
        Self {
            text: context || before.text != after.text,
            selection: context || before.selection != after.selection || before.marked != after.marked,
        }
    }

    pub(super) fn apply(self, mut notify: impl FnMut(Event), publish: impl FnOnce()) {
        if self.text {
            notify(Event::BeforeText);
        }
        if self.selection {
            notify(Event::BeforeSelection);
        }
        publish();
        if self.selection {
            notify(Event::AfterSelection);
        }
        if self.text {
            notify(Event::AfterText);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Changes, Event::*, TextDocumentModel};
    use std::cell::RefCell;

    #[test]
    fn delegate_can_read_the_old_and_new_document_around_publication() {
        let mut document = TextDocumentModel::new();
        document.sync_document("alpha", (1, 2), false);
        let mut next = document.clone();
        next.sync_document("βeta", (3, 3), false);
        let changes = Changes::between(&document, &next);
        let active = RefCell::new(document);
        let mut observed = Vec::new();
        changes.apply(
            |event| {
                let snapshot = active.borrow();
                observed.push((event, snapshot.text().to_owned(), snapshot.selection_utf16()));
            },
            || *active.borrow_mut() = next,
        );
        assert_eq!(
            observed,
            [
                (BeforeText, "alpha".into(), (1, 2)),
                (BeforeSelection, "alpha".into(), (1, 2)),
                (AfterSelection, "βeta".into(), (3, 3)),
                (AfterText, "βeta".into(), (3, 3)),
            ]
        );
    }

    #[test]
    fn only_application_changes_trigger_the_corresponding_pairs() {
        let mut document = TextDocumentModel::new();
        document.sync_document("abc", (3, 3), false);
        document.insert_text("d");
        let mut events = Vec::new();
        for (text, selection) in [("abcd", (4, 4)), ("abcd", (4, 4)), ("abcd", (1, 1)), ("efgh", (1, 1))] {
            let mut next = document.clone();
            next.sync_document(text, selection, false);
            Changes::between(&document, &next).apply(|event| events.push(event), || document = next);
        }
        assert_eq!(events, [BeforeSelection, AfterSelection, BeforeText, AfterText]);
    }
}
