use nocturne_engine::{Output, Session};
use nocturne_ink::{Dab, Drawing, Stroke, svg};
use nocturne_model::PageFormat;
use nocturne_store::{Settings, page, testing::TempDir, tree};
use std::fs;

const NOTEBOOK: &str = "field-notes";
const PAGE: &str = "field-notes/observations/survey";
const CHILD: &str = "field-notes/observations/survey/measurements";

fn open(temp: &TempDir) -> Session {
    Session::new(&temp.path().join("notebooks"), Settings::at(temp.path().join("settings.toml"))).expect("open notebook library")
}

fn run(session: &mut Session, command: &str, values: &[(&str, &str)]) -> Output {
    let params = values.iter().map(|(key, value)| ((*key).into(), (*value).into())).collect();
    session.run(command, &params).unwrap_or_else(|error| panic!("{command}: {error}"))
}

fn ink(end_x: f32) -> String {
    let mut drawing = Drawing::new(300.0, 200.0);
    let mut stroke = Stroke::default();
    assert!(stroke.add(Dab::new(20.0, 30.0, 0.6)));
    assert!(stroke.add(Dab::new(end_x, 70.0, 0.8)));
    drawing.strokes.push(stroke);
    svg::write(&drawing, svg::Flavour::Editable)
}

fn body(format: PageFormat, text: &str) -> String {
    match format {
        PageFormat::Html => format!("<p>{text}</p>"),
        PageFormat::Cmgfm => text.into(),
    }
}

fn read_page(session: &mut Session, path: &str) -> page::Page {
    let Output::Page(page) = run(session, "page.load", &[("path", path)]) else { panic!("expected a page") };
    page
}

fn newest_version(session: &mut Session) -> String {
    let Output::Versions(versions) = run(session, "page.versions", &[("path", PAGE)]) else { panic!("expected page versions") };
    versions.first().expect("checkpoint").id.clone()
}

#[test]
fn restored_text_ink_attachment_and_subpage_survive_recycling_and_reopen() {
    for format in PageFormat::ALL {
        let temp = TempDir::new("command-page-recovery");
        let mut session = open(&temp);
        run(&mut session, "notebook.create", &[("name", "Field notes"), ("format", format.id()), ("empty", "true")]);
        run(&mut session, "node.create", &[("parent", NOTEBOOK), ("kind", "section"), ("title", "Observations")]);
        let Output::Path(path) = run(&mut session, "node.create", &[("parent", "field-notes/observations"), ("kind", "page"), ("title", "Survey")])
        else {
            panic!("expected the new page path");
        };
        let page_id = tree::read_node(&path).expect("new page metadata").id;
        let ink_path = path.join("ink.svg");
        let original_ink = ink(90.0);
        let later_ink = ink(180.0);
        run(&mut session, "page.save", &[("path", PAGE), ("body", &body(format, "Original observations"))]);
        let original = read_page(&mut session, PAGE);
        // The editor writes and removes ink through the store. Removing an ink layer
        // saves an immediate checkpoint without waiting for the history interval.
        page::write_atomic(&ink_path, &original_ink).expect("save original ink");
        page::remove_ink_file(&ink_path).expect("erase with a checkpoint");
        let checkpoint = newest_version(&mut session);

        run(&mut session, "page.save", &[("path", PAGE), ("body", &body(format, "Later observations"))]);
        let later = read_page(&mut session, PAGE);
        page::write_atomic(&ink_path, &later_ink).expect("save later ink");
        let source = temp.path().join("sample.bin");
        let bytes = [0, 20, 200, 255];
        fs::write(&source, bytes).expect("attachment source");
        let Output::Text(link) = run(&mut session, "page.attach", &[("path", PAGE), ("source", &source.to_string_lossy())]) else {
            panic!("expected an attachment link");
        };
        let attachment = path.join(link);
        run(&mut session, "node.create", &[("parent", PAGE), ("kind", "page"), ("title", "Measurements")]);
        run(&mut session, "page.save", &[("path", CHILD), ("body", &body(format, "Depth 14 cm"))]);
        let child = read_page(&mut session, CHILD);
        fs::remove_file(source).expect("verify recovery uses the stored attachment");

        run(&mut session, "page.version.restore", &[("path", PAGE), ("id", &checkpoint)]);
        assert_eq!(read_page(&mut session, PAGE).body, original.body);
        assert_eq!(fs::read_to_string(&ink_path).expect("restored ink"), original_ink);
        assert_eq!(fs::read(&attachment).expect("attachment survives version restore"), bytes);
        let undo_checkpoint = newest_version(&mut session);
        assert_ne!(undo_checkpoint, checkpoint);

        let Output::Text(receipt) = run(&mut session, "node.delete", &[("path", PAGE), ("receipt", "true")]) else {
            panic!("expected a recycle receipt");
        };
        assert!(!path.exists());
        drop(session);

        let mut session = open(&temp);
        let Output::Recycled(items) = run(&mut session, "recycle.list", &[("notebook", NOTEBOOK)]) else { panic!("expected the recycle list") };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, receipt);
        assert_eq!(items[0].count, 2);
        run(&mut session, "recycle.restore", &[("notebook", NOTEBOOK), ("id", &receipt)]);
        drop(session);

        let mut session = open(&temp);
        assert_eq!(read_page(&mut session, PAGE), original);
        assert_eq!(tree::read_node(&path).expect("recovered page metadata").id, page_id);
        assert_eq!(read_page(&mut session, CHILD), child);
        assert_eq!(fs::read_to_string(&ink_path).expect("reopened ink"), original_ink);
        assert_eq!(fs::read(&attachment).expect("reopened attachment"), bytes);
        let Output::Json(undo) = run(&mut session, "page.version.preview", &[("path", PAGE), ("id", &undo_checkpoint)]) else {
            panic!("expected the undo checkpoint preview");
        };
        assert_eq!(undo["page"]["body"], later.body);
        assert_eq!(undo["ink"][0]["svg"], later_ink);
        let Output::Recycled(items) = run(&mut session, "recycle.list", &[("notebook", NOTEBOOK)]) else { panic!("expected the recycle list") };
        assert!(items.is_empty(), "the recovered item left the recycle bin");
    }
}
