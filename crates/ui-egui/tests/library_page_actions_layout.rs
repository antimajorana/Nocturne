//! Layout and touch targets for the library page actions menu.

use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use nocturne_engine::{LibraryView, Output, Params, Session};
use nocturne_store::{Settings, testing::TempDir};
use nocturne_ui_egui::NocturneApp;

#[test]
fn page_actions_are_grouped_and_have_touch_targets_on_phone_and_tablet() {
    for width in [390.0, 1200.0] {
        let temp = TempDir::new("library-actions-layout");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("welcome setting");
        let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
        session.set_library_view(LibraryView::StudioGrid);
        let notebook =
            session.run("notebook.create", &Params::from([("name".into(), "Notes".into()), ("empty".into(), "true".into())])).expect("notebook");
        let Output::Path(notebook) = notebook else { panic!("expected notebook path") };
        let section = session
            .run(
                "node.create",
                &Params::from([
                    ("parent".into(), notebook.to_string_lossy().into_owned()),
                    ("kind".into(), "section".into()),
                    ("title".into(), "Ideas".into()),
                ]),
            )
            .expect("section");
        let Output::Path(section) = section else { panic!("expected section path") };
        session
            .run(
                "node.create",
                &Params::from([
                    ("parent".into(), section.to_string_lossy().into_owned()),
                    ("kind".into(), "page".into()),
                    ("title".into(), "Survey".into()),
                ]),
            )
            .expect("page");
        let mut app = NocturneApp::new(session);
        app.close_to_library();
        let mut h = Harness::builder().with_size(vec2(width, 720.0)).with_accessibility_check(false).build_ui_state(|ui, state| state.show(ui), app);
        h.run_steps(4);
        h.get_by_label("Page actions for Survey").click();
        h.run_steps(4);
        let labels = ["Add to favourites", "Move page", "Rename", "Duplicate", "Delete"];
        let rects: Vec<_> = labels.iter().map(|label| h.get_by_label(label).rect()).collect();
        for (label, rect) in labels.iter().zip(&rects) {
            assert!(rect.width() >= 44.0 && rect.height() >= 44.0, "{label} at {width}: {rect:?}");
            assert!(rect.min.x >= 0.0 && rect.max.x <= width, "{label} must fit the screen");
        }
        for pair in rects.windows(2) {
            assert!(pair[0].max.y <= pair[1].min.y, "actions must retain their order and not overlap");
        }
        assert!(rects[1].min.y > rects[0].max.y, "favourites is separated from page actions");
        assert!(rects[4].min.y > rects[3].max.y, "delete is separated from other actions");
    }
}
