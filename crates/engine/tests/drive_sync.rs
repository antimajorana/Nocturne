//! File-based stress coverage for the same Google Drive commands used by the app.

#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]

use nocturne_engine::{Output, Params, Session, sync};
use nocturne_ink::{Dab, Drawing, Stroke, svg};
use nocturne_model::{NodeKind, PageFormat};
use nocturne_store::{Settings, ops, page, testing::TempDir, tree};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const SECTIONS: usize = 16;
const PAGES_PER_SECTION: usize = 32;
const ATTACHMENT: &str = "assets/field-log.txt";

#[test]
fn a_large_mixed_format_notebook_converges_after_moves_and_a_relaunch() {
    let temp = TempDir::new("drive-large-notebook");
    let mut sender = device(&temp, "sender");
    let mut receiver = device(&temp, "receiver");
    let document = temp.path().join("Field notebook.zip");
    sync::DriveFile::create(&document, sender.root()).expect("create archive");
    link(&mut sender, &document);
    link(&mut receiver, &document);

    let notebook = ops::create_notebook(sender.root(), "Research", None, &sender.settings).expect("notebook");
    let archive = ops::create_notebook(sender.root(), "Archive", None, &sender.settings).expect("archive notebook");
    let target = ops::create_node(&archive, "Filed", NodeKind::Section, None, &sender.settings).expect("destination section");
    let mut moves = Vec::new();
    let mut independent_edit = PathBuf::new();
    for section_number in 0..SECTIONS {
        let group = if section_number < SECTIONS / 2 { "Desk study" } else { "Field work" };
        let group_path = notebook.join(nocturne_model::names::slug(group));
        if !group_path.exists() {
            ops::create_node(&notebook, group, NodeKind::SectionGroup, None, &sender.settings).expect("section group");
        }
        let section =
            ops::create_node(&group_path, &format!("Unit {section_number:02}"), NodeKind::Section, None, &sender.settings).expect("section");
        for number in 0..PAGES_PER_SECTION {
            let format = PageFormat::ALL[number % PageFormat::ALL.len()];
            let title = format!("Unit {section_number:02} Note {number:02}");
            let dir = ops::create_node(&section, &title, NodeKind::Page, Some(format), &sender.settings).expect("page");
            let paragraph = format!("{title} records measurements, reference links and the next sampling location.");
            let body = match format {
                PageFormat::Html => format!("<h2>Observations</h2>{}", format!("<p>{paragraph}</p>\n").repeat(36)),
                PageFormat::Cmgfm => format!("## Observations\n\n{}", format!("{paragraph}\n\n").repeat(36)),
            };
            page::save_body(&dir, &body).expect("save note content");
            if number.is_multiple_of(8) {
                let detail = ops::create_node(&dir, "Details", NodeKind::Page, Some(format), &sender.settings).expect("subpage");
                page::save_body(&detail, "Detailed measurements and their units").expect("save subpage content");
                fs::write(dir.join(ATTACHMENT), format!("{title}\nHumidity, rainfall and temperature\n").repeat(350)).expect("write attachment");
            }
            if number < 2 && section_number.is_multiple_of(5) {
                fs::write(dir.join("ink.svg"), annotated_drawing()).expect("write editable ink");
                moves.push(dir.clone());
            }
            if section_number == 3 && number == 8 {
                independent_edit = relative(sender.root(), &dir).join(ATTACHMENT);
            }
        }
    }

    let mut expected_pages = page_locations(sender.root());
    assert_eq!(expected_pages.len(), SECTIONS * (PAGES_PER_SECTION + PAGES_PER_SECTION / 8));
    let initial_files = file_inventory(sender.root());
    assert!(initial_files.len() > 650);
    assert_eq!(count(&sync_now(&mut sender), "uploaded"), initial_files.len());
    assert_eq!(count(&sync_now(&mut receiver), "downloaded"), initial_files.len());
    assert_eq!(file_inventory(receiver.root()), initial_files);
    assert_eq!(page_locations(receiver.root()), expected_pages);

    let receiver_attachment = receiver.root().join(&independent_edit);
    fs::write(&receiver_attachment, "Receiver updated the field measurements").expect("edit an unrelated attachment");
    let move_count = moves.len();
    for source in moves {
        let Output::Path(dest) = sender
            .run("node.move", &params(&[("path", source.to_str().expect("source path")), ("to", target.to_str().expect("destination path"))]))
            .expect("move note and its contents")
        else {
            panic!("the move command should return the destination path");
        };
        let previous = relative(sender.root(), &source);
        let destination = relative(sender.root(), &dest);
        for path in expected_pages.values_mut() {
            if let Ok(child) = path.strip_prefix(&previous) {
                *path = if child.as_os_str().is_empty() { destination.clone() } else { destination.join(child) };
            }
        }
    }
    assert_eq!(count(&sync_now(&mut sender), "moved_remote"), move_count);
    let incoming = sync_now(&mut receiver);
    assert_eq!(count(&incoming, "moved_local"), move_count);
    assert_eq!(count(&incoming, "uploaded"), 1);
    assert_eq!(count(&incoming, "conflicts"), 0);
    drop(sender);
    drop(receiver);

    let mut sender = device(&temp, "sender");
    let mut receiver = device(&temp, "receiver");
    assert_eq!(count(&sync_now(&mut sender), "downloaded"), 1);
    assert_eq!(fs::read_to_string(sender.root().join(independent_edit)).expect("read merged attachment"), "Receiver updated the field measurements");
    let archive_digest = sync::sha256_file(&document).expect("hash shared archive");
    let mut fresh = device(&temp, "fresh");
    link(&mut fresh, &document);
    assert_eq!(count(&sync_now(&mut fresh), "downloaded"), initial_files.len());
    let merged_files = file_inventory(sender.root());
    assert_eq!(merged_files.len(), initial_files.len());
    for device in [&mut sender, &mut receiver, &mut fresh] {
        let report = sync_now(device);
        for field in ["uploaded", "downloaded", "moved_local", "moved_remote", "conflicts"] {
            assert_eq!(count(&report, field), 0, "{field} after convergence");
        }
        assert_eq!(page_locations(device.root()), expected_pages);
        assert_eq!(file_inventory(device.root()), merged_files);
    }
    assert_eq!(sync::sha256_file(&document).expect("hash unchanged shared archive"), archive_digest);
}

fn device(temp: &TempDir, name: &str) -> Session {
    let home = temp.path().join(name);
    Session::new(&home.join("notebooks"), Settings::at(home.join("settings.toml"))).expect("open device")
}

fn params(values: &[(&str, &str)]) -> Params {
    values.iter().map(|(key, value)| ((*key).into(), (*value).into())).collect()
}

fn link(session: &mut Session, archive: &Path) {
    session
        .run("sync.configure", &params(&[("provider", "google_drive"), ("sync_file", archive.to_str().expect("archive path"))]))
        .expect("link Drive");
}

fn sync_now(session: &mut Session) -> Value {
    let Output::Json(report) = session.run("sync.now", &Params::new()).expect("sync Drive") else {
        panic!("expected a sync report");
    };
    report
}

fn count(report: &Value, field: &str) -> usize {
    report[field].as_array().expect("sync report list").len()
}

fn relative(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root).expect("path is inside the library").to_owned()
}

fn page_locations(root: &Path) -> BTreeMap<String, PathBuf> {
    let mut pending = tree::load_notebooks(root);
    let mut pages = BTreeMap::new();
    while let Some(node) = pending.pop() {
        if node.info.kind == NodeKind::Page {
            assert!(!node.info.id.is_empty(), "missing page ID at {}", node.path.display());
            assert!(pages.insert(node.info.id, relative(root, &node.path)).is_none(), "duplicate page ID at {}", node.path.display());
        }
        pending.extend(node.children);
    }
    pages
}

fn file_inventory(root: &Path) -> BTreeMap<PathBuf, (String, u64)> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).expect("read library folder") {
            let entry = entry.expect("read library entry");
            let path = entry.path();
            let rel = relative(root, &path);
            if sync::is_excluded_rel_path(&rel.to_string_lossy().replace('\\', "/")) {
                continue;
            }
            if entry.file_type().expect("library entry type").is_dir() {
                pending.push(path);
            } else {
                files.insert(rel, sync::sha256_file(&path).expect("hash library file"));
            }
        }
    }
    files
}

fn annotated_drawing() -> String {
    let mut drawing = Drawing::new(740.0, 540.0);
    let mut stroke = Stroke::default();
    assert!(stroke.add(Dab::new(70.0, 50.0, 0.6)));
    assert!(stroke.add(Dab::new(270.0, 150.0, 0.8)));
    drawing.strokes.push(stroke);
    svg::write(&drawing, svg::Flavour::Editable)
}

#[test]
fn interrupted_bulk_moves_into_a_new_notebook_stay_visible_and_resume_without_duplicates() {
    const MOVES: usize = 64;
    let temp = TempDir::new("drive-interrupted-bulk-moves");
    let mut sender = device(&temp, "sender");
    let mut receiver = device(&temp, "receiver");
    let document = temp.path().join("Research.zip");
    sync::DriveFile::create(&document, sender.root()).expect("create shared document");
    link(&mut sender, &document);
    link(&mut receiver, &document);

    let book = ops::create_notebook(sender.root(), "Research", None, &sender.settings).expect("source notebook");
    let source = ops::create_node(&book, "Current", NodeKind::Section, None, &sender.settings).expect("section");
    let mut originals = Vec::new();
    let drawing = annotated_drawing();
    for i in 0..MOVES {
        let format = PageFormat::ALL[i % PageFormat::ALL.len()];
        let path = ops::create_node(&source, &format!("Sample {i:03}"), NodeKind::Page, Some(format), &sender.settings).expect("note");
        let child = ops::create_node(&path, "Details", NodeKind::Page, Some(format), &sender.settings).expect("details");
        fs::write(path.join(ATTACHMENT), format!("Measurements {i}")).expect("initial attachment");
        fs::write(child.join("ink.svg"), &drawing).expect("editable drawing");
        originals.push(path);
    }
    sync_now(&mut sender);
    sync_now(&mut receiver);
    let before = page_locations(receiver.root());
    assert_eq!(before.len(), MOVES * 2);

    let archive = ops::create_notebook(sender.root(), "Archive", None, &sender.settings).expect("new notebook");
    let target = ops::create_node(&archive, "Filed", NodeKind::Section, None, &sender.settings).expect("new section");
    for (i, path) in originals.iter().enumerate() {
        let original = receiver.root().join(relative(sender.root(), path));
        if i.is_multiple_of(8) {
            fs::write(original.join(ATTACHMENT), format!("Receiver measurements {i}")).expect("receiver's offline edit");
        }
        let moved = ops::move_node(path, &target).expect("move the note and its subpage");
        page::save_body(&moved, &format!("Sender observations {i}")).expect("edit after moving");
    }
    let expected = page_locations(sender.root());
    assert!(expected.keys().eq(before.keys()));
    // A real obstruction in the earliest ordinary download interrupts apply
    // after renaming the pages, before saving the new checkpoint.
    let blocker = "00-reading.bin";
    fs::write(sender.root().join(blocker), b"instrument reading").expect("shared reading");
    fs::create_dir(receiver.root().join(blocker)).expect("block the file");
    assert_eq!(count(&sync_now(&mut sender), "moved_remote"), MOVES);
    let error = receiver.run("sync.now", &Params::new()).expect_err("download must stop at the occupied name");
    assert!(error.to_string().contains(blocker), "{error}");
    assert_eq!(page_locations(receiver.root()), expected, "the moved pages must be visible even before retry");
    assert!(receiver.root().join("archive/_node.toml").is_file());
    assert!(receiver.root().join("archive/filed/_node.toml").is_file());
    for path in &originals {
        assert!(!receiver.root().join(relative(sender.root(), path)).exists());
    }
    drop(receiver);
    let mut receiver = device(&temp, "receiver");
    fs::remove_dir(receiver.root().join(blocker)).expect("free the occupied name");
    let retry = sync_now(&mut receiver);
    assert_eq!(count(&retry, "conflicts"), 0);
    assert_eq!(count(&retry, "moved_local"), 0);
    assert_eq!(count(&retry, "downloaded"), MOVES + 1);
    assert_eq!(count(&sync_now(&mut sender), "downloaded"), MOVES / 8);
    let mut fresh = device(&temp, "fresh");
    link(&mut fresh, &document);
    sync_now(&mut fresh);
    let inventory = file_inventory(sender.root());
    let revision = sync::sha256_file(&document).expect("shared archive");
    for device in [&mut sender, &mut receiver, &mut fresh] {
        let final_pass = sync_now(device);
        for field in ["uploaded", "downloaded", "moved_local", "moved_remote", "conflicts"] {
            assert_eq!(count(&final_pass, field), 0, "{field} after retry");
        }
        assert_eq!(page_locations(device.root()), expected);
        assert_eq!(file_inventory(device.root()), inventory);
        for (i, path) in originals.iter().enumerate() {
            let note = device.root().join("archive/filed").join(path.file_name().expect("page directory"));
            assert!(page::load_page(&note).expect("merged note").body.contains(&format!("Sender observations {i}")));
            let attachment = if i.is_multiple_of(8) { format!("Receiver measurements {i}") } else { format!("Measurements {i}") };
            assert_eq!(fs::read_to_string(note.join(ATTACHMENT)).expect("merged attachment"), attachment);
            assert_eq!(fs::read_to_string(note.join("details/ink.svg")).expect("drawing"), drawing);
        }
    }
    assert_eq!(sync::sha256_file(&document).expect("steady shared archive"), revision);
}
