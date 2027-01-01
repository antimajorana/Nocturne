//! Secure fields use egui's own cursor. Their UIKit document contains at most one
//! placeholder, irrespective of how much has been typed or pasted.

use super::{PlatformTextTarget, TextDocumentModel};

/// Only live IME composition needs the original value for a later unmark.
/// It is never available to textInRange, debug output, or another input.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Preedit(pub(super) String);

impl std::fmt::Debug for Preedit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<private composition>")
    }
}

impl TextDocumentModel {
    pub(super) fn is_private(&self) -> bool {
        self.target.as_ref().is_some_and(PlatformTextTarget::is_private)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_input::TextEditCommand;
    use nocturne_engine::Session;
    use nocturne_store::{Settings, testing::TempDir};
    use nocturne_ui_egui::NocturneApp;

    #[test]
    fn private_fields_forward_edits_without_mirroring_them_or_reusing_composition() {
        let temp = TempDir::new("private-field-input");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("welcome");
        let mut app = NocturneApp::new(Session::new(&temp.path().join("notes"), settings).expect("session"));
        app.open_cloud_sync_dialog();
        let ctx = egui::Context::default();
        let [first, second] = ["token", "path"].map(|name| {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.add(egui::TextEdit::singleline(&mut String::new()).id(egui::Id::unique(name)).password(true)).request_focus();
            });
            output.textures_delta.clear();
            app.platform_text_document(&ctx, true).expect("private document").0
        });
        assert!(first.is_private() && second.is_private());
        assert_ne!(first, second);
        let mut doc = TextDocumentModel::new();
        doc.sync_platform_document(&first, "sentinel", (8, 8), false);
        assert!(doc.has_text());
        assert_eq!(doc.text(), "•");
        assert_eq!(doc.insert_text("sentinel"), [TextEditCommand::InsertText("sentinel".into())]);
        assert_eq!(doc.replace_range(0, 1, "other"), [TextEditCommand::InsertText("other".into())]);
        assert_eq!(doc.text_in_range(0, 32), "•");
        assert!(doc.select_platform_range(0, 1).is_none());
        assert_eq!(doc.delete_backward(), [TextEditCommand::DeleteBackward]);
        let _ = doc.set_marked_text(Some("東京"), (2, 2));
        assert_eq!(doc.unmark_text(), Some(TextEditCommand::CommitText("東京".into())));
        let _ = doc.set_marked_text(Some("sentinel"), (8, 8));
        assert!(!format!("{doc:?}").contains("sentinel"));
        assert!(doc.sync_platform_document(&second, "", (0, 0), true));
        assert!(doc.unmark_text().is_none());
        assert!(!doc.has_text());
        assert_eq!(doc.text_in_range(0, 32), "");
    }
}
