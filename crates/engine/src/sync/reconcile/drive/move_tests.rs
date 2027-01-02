use super::super::apply_staged_sync;
use super::{DriveFile, StagedSync, SyncReport, stage_drive_sync};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use crate::Params;
use crate::{Output, Session, sync::manifest::scan_local_tree};
use nocturne_ink::{Dab, Drawing, Stroke, svg};
use nocturne_model::{NodeKind, PageFormat};
use nocturne_store::{Settings, ops, page, testing::TempDir, tree};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const SOURCE_SECTION: &str = "source/notes";
const DESTINATION_SECTION: &str = "destination/notes";
const SOURCE_PAGE: &str = "source/notes/plan";
const DESTINATION_PAGE: &str = "destination/notes/plan";
const SUBPAGE: &str = "detail";
const ATTACHMENT: &str = "assets/attachment.txt";

fn open_device(test: &TempDir, name: &str) -> Session {
    let home = test.path().join(name);
    Session::new(&home.join("notebooks"), Settings::at(home.join("settings.toml"))).expect("open device")
}

fn prepare_devices(test: &TempDir, format: PageFormat) -> (Session, Session, DriveFile) {
    let sender = open_device(test, "sender");
    let receiver = open_device(test, "receiver");
    for title in ["Source", "Destination"] {
        let notebook = ops::create_notebook(sender.root(), title, Some(format), &sender.settings).expect("notebook");
        ops::create_node(&notebook, "Notes", NodeKind::Section, None, &sender.settings).expect("section");
    }
    let plan = ops::create_node(&sender.root().join(SOURCE_SECTION), "Plan", NodeKind::Page, None, &sender.settings).expect("page");
    ops::create_node(&plan, "Detail", NodeKind::Page, None, &sender.settings).expect("subpage");
    // Give the moved page a different order at the destination.
    ops::create_node(&sender.root().join(DESTINATION_SECTION), "Existing", NodeKind::Page, None, &sender.settings).expect("existing page");
    fs::write(plan.join(ATTACHMENT), b"background information").expect("attachment");
    fs::write(plan.join("ink.svg"), ink(300.0)).expect("original ink");
    let doc = DriveFile::create(&test.path().join("Nocturne.zip"), sender.root()).expect("create sync document");
    sync(&sender, &doc);
    sync(&receiver, &doc);
    (sender, receiver, doc)
}

fn stage(session: &Session, doc: &DriveFile) -> StagedSync {
    stage_drive_sync(session.root(), &session.settings, doc, None, None).expect("stage sync")
}

fn sync(session: &Session, doc: &DriveFile) -> SyncReport {
    apply_staged_sync(stage(session, doc), &session.settings).expect("apply sync")
}

fn transfer(session: &mut Session, command: &str) -> PathBuf {
    let args = [("path".into(), SOURCE_PAGE.into()), ("to".into(), DESTINATION_SECTION.into())].into_iter().collect();
    let Output::Path(path) = session.run(command, &args).expect("transfer page") else {
        panic!("expected the destination path");
    };
    assert_eq!(path, session.root().join(DESTINATION_PAGE));
    path
}

fn run(session: &mut Session, command: &str, values: &[(&str, &str)]) -> Output {
    let args = values.iter().map(|(key, value)| ((*key).into(), (*value).into())).collect();
    session.run(command, &args).unwrap_or_else(|error| panic!("{command}: {error}"))
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn connect(session: &mut Session, archive: &Path) {
    run(session, "sync.configure", &[("provider", "google_drive"), ("sync_file", archive.to_str().expect("archive path"))]);
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn sync_now(session: &mut Session) -> Value {
    let Output::Json(report) = run(session, "sync.now", &[]) else { panic!("expected a sync report") };
    assert_eq!(report["conflicts"], json!([]), "{report}");
    report
}

fn recycle_page(session: &mut Session, path: &str) -> String {
    let Output::Text(receipt) = run(session, "node.delete", &[("path", path), ("receipt", "true")]) else { panic!("expected a recycle receipt") };
    receipt
}

fn file_hashes(session: &Session) -> BTreeMap<String, String> {
    scan_local_tree(session.root(), None).expect("scan files").into_iter().map(|(path, file)| (path, file.sha256)).collect()
}

fn page_locations(session: &Session) -> BTreeMap<String, PathBuf> {
    let mut pending = tree::load_notebooks(session.root());
    let mut pages = BTreeMap::new();
    while let Some(node) = pending.pop() {
        if node.info.kind == NodeKind::Page {
            assert!(!node.info.id.is_empty(), "missing ID at {}", node.path.display());
            let rel = node.path.strip_prefix(session.root()).expect("page inside library");
            assert!(pages.insert(node.info.id, rel.to_owned()).is_none(), "duplicate page ID at {}", rel.display());
        }
        pending.extend(node.children);
    }
    pages
}

fn ink(end_x: f32) -> String {
    let mut drawing = Drawing::new(600.0, 400.0);
    let mut stroke = Stroke::default();
    assert!(stroke.add(Dab::new(40.0, 50.0, 0.6)));
    assert!(stroke.add(Dab::new(end_x, 100.0, 0.8)));
    drawing.strokes.push(stroke);
    svg::write(&drawing, svg::Flavour::Editable)
}

fn node_id(path: &Path) -> String {
    tree::read_node(path).expect("read node").id
}

fn assert_no_source(session: &Session) {
    let source = session.root().join(SOURCE_PAGE);
    assert!(tree::read_node(&source).is_none(), "source page returned at {}", source.display());
    assert!(!source.join(ATTACHMENT).exists(), "source attachment returned");
    assert!(!source.join(SUBPAGE).exists(), "source subpage returned");
    assert!(!source.join("ink.svg").exists(), "source ink returned");
}

fn save_edit(dir: &Path, format: PageFormat, text: &str) {
    let body = match format {
        PageFormat::Html => format!("<p>{text}</p>"),
        PageFormat::Cmgfm => text.into(),
    };
    page::save_body(dir, &body).expect("save page edit");
}

fn assert_conflict_at_destination(session: &Session, report: &SyncReport, local_edit: &str, remote_edit: &str) {
    assert_no_source(session);
    assert_eq!(report.conflicts.len(), 1, "{report:?}");
    let conflict = Path::new(&report.conflicts[0]);
    assert_eq!(conflict.parent(), Some(Path::new(DESTINATION_PAGE)));
    let page = page::load_page(&session.root().join(DESTINATION_PAGE)).expect("load moved page");
    assert!(page.body.contains(local_edit), "expected local revision, got {}", page.body);
    let contents = fs::read_to_string(session.root().join(conflict)).expect("load remote revision");
    assert!(contents.contains(remote_edit), "expected remote revision, got {contents}");
}

#[test]
fn a_move_with_attachments_subpages_and_edited_ink_survives_sync_and_relaunch() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-move-relaunch");
        let (mut sender, receiver, _) = prepare_devices(&test, format);
        let source = sender.root().join(SOURCE_PAGE);
        let page_id = node_id(&source);
        let subpage_id = node_id(&source.join(SUBPAGE));
        let moved = transfer(&mut sender, "node.move");
        let edited_ink = ink(480.0);
        fs::write(moved.join("ink.svg"), &edited_ink).expect("edit ink after move");
        assert_no_source(&sender);
        drop(sender);
        drop(receiver);

        let sender = open_device(&test, "sender");
        let receiver = open_device(&test, "receiver");
        let doc = DriveFile::open(&test.path().join("Nocturne.zip"), sender.root()).expect("reopen sync document");
        assert!(sync(&sender, &doc).conflicts.is_empty());
        assert_no_source(&sender);
        assert!(sync(&receiver, &doc).conflicts.is_empty());
        drop(sender);
        drop(receiver);

        let sender = open_device(&test, "sender");
        let receiver = open_device(&test, "receiver");
        assert!(sync(&sender, &doc).conflicts.is_empty());
        assert!(sync(&receiver, &doc).conflicts.is_empty());

        let fresh = open_device(&test, "fresh");
        assert!(sync(&fresh, &doc).conflicts.is_empty());
        for device in [&sender, &receiver, &fresh] {
            assert_no_source(device);
            let moved = device.root().join(DESTINATION_PAGE);
            assert_eq!(node_id(&moved), page_id);
            assert_eq!(node_id(&moved.join(SUBPAGE)), subpage_id);
            assert_eq!(page::load_page(&moved).expect("load moved page").format, format);
            assert_eq!(fs::read(moved.join(ATTACHMENT)).expect("read attachment"), b"background information");
            assert_eq!(fs::read_to_string(moved.join("ink.svg")).expect("read moved ink"), edited_ink);
        }
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn offline_cross_notebook_move_delete_and_restore_converge_after_reconnect() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-offline-move-delete-restore");
        let (mut sender, mut receiver, _) = prepare_devices(&test, format);
        let archive = test.path().join("Nocturne.zip");
        connect(&mut sender, &archive);
        connect(&mut receiver, &archive);
        let mut expected = page_locations(&sender);
        assert_eq!(expected.len(), 3, "parent, child and unrelated page");
        assert_eq!(page_locations(&receiver), expected);
        let parent = node_id(&sender.root().join(SOURCE_PAGE));
        let child = node_id(&sender.root().join(SOURCE_PAGE).join(SUBPAGE));

        run(&mut sender, "sync.configure", &[("provider", "off")]);
        let moved = transfer(&mut sender, "node.move");
        save_edit(&moved, format, "Sender revised the field plan offline");
        let sender_body = page::load_page(&moved).expect("sender body").body;
        let revised_ink = ink(510.0);
        fs::write(moved.join("ink.svg"), &revised_ink).expect("edit moved ink offline");
        assert!(sender.run("sync.now", &Params::new()).is_err(), "disconnected device cannot publish");
        assert_no_source(&sender);
        assert_eq!(page_locations(&receiver), expected, "receiver still has the original locations");

        let receiver_page = receiver.root().join(SOURCE_PAGE);
        save_edit(&receiver_page.join(SUBPAGE), format, "Receiver revised the subpage before reconnect");
        let receiver_body = page::load_page(&receiver_page.join(SUBPAGE)).expect("receiver body").body;
        fs::write(receiver_page.join(ATTACHMENT), b"receiver revised the attachment").expect("edit original attachment");
        sync_now(&mut receiver);
        drop(sender);
        let mut sender = open_device(&test, "sender");
        connect(&mut sender, &archive);
        let moved_paths = json!([[SOURCE_PAGE, DESTINATION_PAGE]]);
        assert_eq!(sync_now(&mut sender)["moved_remote"], moved_paths);
        assert_eq!(sync_now(&mut receiver)["moved_local"], moved_paths);
        expected.insert(parent.clone(), PathBuf::from(DESTINATION_PAGE));
        expected.insert(child.clone(), Path::new(DESTINATION_PAGE).join(SUBPAGE));
        for device in [&sender, &receiver] {
            assert_no_source(device);
            assert_eq!(page_locations(device), expected);
            let moved = device.root().join(DESTINATION_PAGE);
            let plan = page::load_page(&moved).expect("moved plan");
            assert_eq!((plan.format, plan.body.as_str()), (format, sender_body.as_str()));
            assert_eq!(page::load_page(&moved.join(SUBPAGE)).expect("moved subpage").body, receiver_body);
            assert_eq!(fs::read(moved.join(ATTACHMENT)).expect("updated attachment"), b"receiver revised the attachment");
            assert_eq!(fs::read_to_string(moved.join("ink.svg")).expect("updated ink"), revised_ink);
            assert_eq!(page::load_ink_drawing(&moved).expect("editable ink").strokes.len(), 1);
        }
        let converged = file_hashes(&sender);
        assert_eq!(file_hashes(&receiver), converged);
        let shared = fs::read(&archive).expect("shared revision");

        let receipt = recycle_page(&mut receiver, DESTINATION_PAGE);
        let mut remaining = expected.clone();
        remaining.remove(&parent);
        remaining.remove(&child);
        drop(receiver);
        let mut receiver = open_device(&test, "receiver");
        for _ in 0..2 {
            let report = sync_now(&mut receiver);
            for field in ["uploaded", "downloaded", "moved_local", "moved_remote", "trashed_local", "trashed_remote"] {
                assert_eq!(report[field], json!([]), "{field} after local recycle: {report}");
            }
            assert_no_source(&receiver);
            assert_eq!(page_locations(&receiver), remaining);
            assert!(!receiver.root().join(DESTINATION_PAGE).exists());
        }
        assert_eq!(fs::read(&archive).expect("shared revision after recycle"), shared);
        assert_eq!(page_locations(&sender), expected);
        let Output::Recycled(items) = run(&mut receiver, "recycle.list", &[("notebook", "destination")]) else { panic!("expected recycle items") };
        assert_eq!(items.len(), 1);
        assert_eq!((&items[0].id, items[0].count), (&receipt, 2));
        run(&mut receiver, "recycle.restore", &[("notebook", "destination"), ("id", &receipt)]);
        let Output::Recycled(items) = run(&mut receiver, "recycle.list", &[("notebook", "destination")]) else { panic!("expected recycle items") };
        assert!(items.is_empty(), "restored item left the recycle bin");
        assert_eq!(file_hashes(&receiver), converged, "restore preserved every synced file");

        // The restored page still participates in sync under its original ID.
        save_edit(&receiver.root().join(DESTINATION_PAGE), format, "Receiver revised the restored page");
        let index = format!("{DESTINATION_PAGE}/{}", format.file_name());
        assert_eq!(sync_now(&mut receiver)["uploaded"], json!([index]));
        assert_eq!(sync_now(&mut sender)["downloaded"], json!([index]));
        let settled_archive = fs::read(&archive).expect("converged archive");
        assert_ne!(settled_archive, shared);
        for device in [&mut sender, &mut receiver] {
            let report = sync_now(device);
            for field in ["uploaded", "downloaded", "moved_local", "moved_remote", "trashed_local", "trashed_remote"] {
                assert_eq!(report[field], json!([]), "{field} after restore: {report}");
            }
            assert_no_source(device);
            assert_eq!(page_locations(device), expected);
        }
        assert_eq!(file_hashes(&sender), file_hashes(&receiver));
        assert_eq!(fs::read(&archive).expect("unchanged converged archive"), settled_archive);
    }
}

#[test]
fn a_page_moved_and_recycled_offline_stays_deleted_until_restored_at_its_new_location() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-offline-move-then-recycle");
        let (mut sender, receiver, doc) = prepare_devices(&test, format);
        let original = page_locations(&sender);
        let original_files = file_hashes(&sender);
        let shared = fs::read(test.path().join("Nocturne.zip")).expect("shared revision");
        let moved = transfer(&mut sender, "node.move");
        save_edit(&moved, format, "Offline edit before recycling");
        let receipt = recycle_page(&mut sender, DESTINATION_PAGE);
        sync(&sender, &doc);
        assert_no_source(&sender);
        assert!(!sender.root().join(DESTINATION_PAGE).exists());
        assert_eq!(fs::read(test.path().join("Nocturne.zip")).expect("shared revision after recycle"), shared);
        assert_eq!(file_hashes(&receiver), original_files);
        run(&mut sender, "recycle.restore", &[("notebook", "destination"), ("id", &receipt)]);
        let expected = [(SOURCE_PAGE.to_owned(), DESTINATION_PAGE.to_owned())];
        assert_eq!(sync(&sender, &doc).moved_remote, expected);
        assert_eq!(sync(&receiver, &doc).moved_local, expected);
        assert_no_source(&receiver);
        assert_eq!(page_locations(&receiver).len(), original.len());
        assert_eq!(page_locations(&receiver), page_locations(&sender));
        assert!(page::load_page(&receiver.root().join(DESTINATION_PAGE)).expect("restored page").body.contains("Offline edit before recycling"));
        assert_eq!(file_hashes(&receiver), file_hashes(&sender));
    }
}

#[test]
fn a_moved_recycled_page_and_a_remote_edit_wait_for_restore_without_duplication() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-offline-move-recycle-and-remote-edit");
        let (mut sender, receiver, doc) = prepare_devices(&test, format);
        let moved = transfer(&mut sender, "node.move");
        save_edit(&moved, format, "Offline page revision");
        let receipt = recycle_page(&mut sender, DESTINATION_PAGE);
        fs::write(receiver.root().join(SOURCE_PAGE).join(ATTACHMENT), b"receiver revision").expect("edit remote attachment");
        sync(&receiver, &doc);
        let archive = test.path().join("Nocturne.zip");
        let shared = fs::read(&archive).expect("remote edit reached the archive");

        let result = stage_drive_sync(sender.root(), &sender.settings, &doc, None, None);
        assert!(
            matches!(result, Err(crate::sync::SyncError::SafetyRefused(message)) if message.contains(SOURCE_PAGE) && message.contains("Deleted pages"))
        );
        assert_no_source(&sender);
        assert!(!sender.root().join(DESTINATION_PAGE).exists());
        assert_eq!(fs::read(&archive).expect("remote edit still intact"), shared);

        run(&mut sender, "recycle.restore", &[("notebook", "destination"), ("id", &receipt)]);
        let expected = [(SOURCE_PAGE.to_owned(), DESTINATION_PAGE.to_owned())];
        assert_eq!(sync(&sender, &doc).moved_remote, expected);
        assert_eq!(sync(&receiver, &doc).moved_local, expected);
        assert_eq!(page_locations(&receiver), page_locations(&sender));
        assert_eq!(file_hashes(&receiver), file_hashes(&sender));
        for device in [&sender, &receiver] {
            assert_no_source(device);
            let page = device.root().join(DESTINATION_PAGE);
            assert!(page::load_page(&page).expect("restored offline edit").body.contains("Offline page revision"));
            assert_eq!(fs::read(page.join(ATTACHMENT)).expect("preserved receiver edit"), b"receiver revision");
        }
    }
}

#[test]
fn a_synced_cross_notebook_move_can_be_undone_without_a_duplicate_after_relaunch() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-move-undo-relaunch");
        let (mut sender, receiver, doc) = prepare_devices(&test, format);
        let original = sender.root().join(SOURCE_PAGE);
        let original_info = tree::read_node(&original).expect("original page");
        let subpage_id = node_id(&original.join(SUBPAGE));
        let moved = transfer(&mut sender, "node.move");
        assert_eq!(sync(&sender, &doc).moved_remote, [(SOURCE_PAGE.to_owned(), DESTINATION_PAGE.to_owned())]);
        assert_eq!(sync(&receiver, &doc).moved_local, [(SOURCE_PAGE.to_owned(), DESTINATION_PAGE.to_owned())]);
        assert_no_source(&sender);
        assert_no_source(&receiver);

        let revised_ink = ink(510.0);
        fs::write(moved.join("ink.svg"), &revised_ink).expect("edit moved ink");
        let restored = ops::page_return_target(&original, false).expect("read destination").expect("available destination");
        ops::return_moved_page(&moved, &restored, original_info.order).expect("undo cross-notebook move");
        assert_eq!(sync(&sender, &doc).moved_remote, [(DESTINATION_PAGE.to_owned(), SOURCE_PAGE.to_owned())]);
        assert_eq!(sync(&receiver, &doc).moved_local, [(DESTINATION_PAGE.to_owned(), SOURCE_PAGE.to_owned())]);
        drop(sender);
        drop(receiver);
        drop(doc);

        let sender = open_device(&test, "sender");
        let receiver = open_device(&test, "receiver");
        let doc = DriveFile::open(&test.path().join("Nocturne.zip"), sender.root()).expect("reopen document");
        let fresh = open_device(&test, "fresh");
        for device in [&sender, &receiver, &fresh] {
            let report = sync(device, &doc);
            assert!(report.conflicts.is_empty(), "{report:?}");
            assert!(device.resolve(DESTINATION_PAGE).is_err(), "the old moved path cannot resolve after undo");
            let restored = device.resolve(SOURCE_PAGE).expect("resolve original path");
            let siblings = tree::child_dirs(&device.root().join(SOURCE_SECTION));
            assert_eq!(siblings.as_slice(), std::slice::from_ref(&restored), "only one page in the original section");
            assert_eq!(tree::read_node(&restored).expect("restored metadata"), original_info);
            assert_eq!(node_id(&restored.join(SUBPAGE)), subpage_id);
            assert_eq!(fs::read(restored.join(ATTACHMENT)).expect("preserved attachment"), b"background information");
            assert_eq!(fs::read_to_string(restored.join("ink.svg")).expect("preserved ink"), revised_ink);
            assert_eq!(page::load_ink_drawing(&restored).expect("editable ink").strokes.len(), 1);
        }
    }
}

#[test]
fn a_copy_keeps_both_pages_and_sync_still_restores_an_ordinary_missing_page() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-copy-and-ordinary-missing-file");
        let (mut sender, receiver, doc) = prepare_devices(&test, format);
        let copied = transfer(&mut sender, "node.copy");
        assert_ne!(node_id(&copied), node_id(&sender.root().join(SOURCE_PAGE)));
        assert!(sync(&sender, &doc).conflicts.is_empty());
        assert!(sync(&receiver, &doc).conflicts.is_empty());

        let original = receiver.root().join(SOURCE_PAGE);
        let copy = receiver.root().join(DESTINATION_PAGE);
        assert_eq!(node_id(&original), node_id(&sender.root().join(SOURCE_PAGE)));
        assert_eq!(node_id(&copy), node_id(&copied));
        let original_id = node_id(&original);
        fs::remove_dir_all(&original).expect("remove the original as an ordinary filesystem deletion");
        let restored = sync(&receiver, &doc);
        assert!(restored.downloaded.contains(&format!("{SOURCE_PAGE}/{}", format.file_name())));
        assert_eq!(node_id(&original), original_id);
        assert_eq!(fs::read(original.join(ATTACHMENT)).expect("restore attachment"), b"background information");
        assert!(original.join(SUBPAGE).is_dir());
        assert!(copy.join(ATTACHMENT).is_file());
    }
}

#[test]
fn a_remote_edit_or_move_waits_for_explicit_restore_of_a_recycled_page() {
    for format in PageFormat::ALL {
        for moved in [false, true] {
            let test = TempDir::new("drive-recycled-page");
            let (mut sender, mut receiver, doc) = prepare_devices(&test, format);
            let original_id = node_id(&sender.root().join(SOURCE_PAGE));
            save_edit(&receiver.root().join(SOURCE_PAGE).join(SUBPAGE), format, "Offline subpage edit");
            let receipt = recycle_page(&mut receiver, SOURCE_PAGE);
            for _ in 0..2 {
                sync(&receiver, &doc);
                assert_no_source(&receiver);
            }
            let fresh = open_device(&test, "fresh");
            sync(&fresh, &doc);
            assert_eq!(node_id(&fresh.root().join(SOURCE_PAGE)), original_id);
            drop(receiver);

            let destination = if moved {
                transfer(&mut sender, "node.move");
                DESTINATION_PAGE
            } else {
                fs::write(sender.root().join(SOURCE_PAGE).join(ATTACHMENT), b"new remote attachment").expect("edit remote attachment");
                SOURCE_PAGE
            };
            sync(&sender, &doc);
            let archive = test.path().join("Nocturne.zip");
            let revision = fs::read(&archive).expect("remote revision");
            let mut receiver = open_device(&test, "receiver");
            for _ in 0..2 {
                let result = stage_drive_sync(receiver.root(), &receiver.settings, &doc, None, None);
                assert!(matches!(result, Err(crate::sync::SyncError::SafetyRefused(message))
                    if message.contains(SOURCE_PAGE) && message.contains(destination) && message.contains("Deleted pages")));
                assert_no_source(&receiver);
                assert!(!receiver.root().join(DESTINATION_PAGE).exists());
                assert_eq!(fs::read(&archive).expect("unchanged archive"), revision);
            }

            run(&mut receiver, "recycle.restore", &[("notebook", "source"), ("id", &receipt)]);
            let report = sync(&receiver, &doc);
            assert!(report.conflicts.is_empty(), "{report:?}");
            let restored = receiver.root().join(destination);
            if moved {
                assert_no_source(&receiver);
                assert_eq!(report.moved_local, [(SOURCE_PAGE.to_owned(), DESTINATION_PAGE.to_owned())]);
            } else {
                assert_eq!(fs::read(restored.join(ATTACHMENT)).expect("attachment"), b"new remote attachment");
            }
            assert_eq!(node_id(&restored), original_id);
            assert!(page::load_page(&restored).is_ok());
            assert!(page::load_page(&restored.join(SUBPAGE)).expect("restored subpage").body.contains("Offline subpage edit"));
            assert!(sync(&sender, &doc).conflicts.is_empty());
            assert_eq!(page_locations(&receiver), page_locations(&sender));
            assert_eq!(file_hashes(&receiver), file_hashes(&sender));
        }
    }
}

#[test]
fn a_recycled_section_keeps_both_revisions_when_a_page_moves_and_changes_on_drive() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-recycled-section");
        let (mut sender, mut receiver, doc) = prepare_devices(&test, format);
        save_edit(&receiver.root().join(SOURCE_PAGE), format, "Local draft");
        let receipt = recycle_page(&mut receiver, SOURCE_SECTION);
        let moved = transfer(&mut sender, "node.move");
        save_edit(&moved, format, "Remote draft");
        sync(&sender, &doc);

        let result = stage_drive_sync(receiver.root(), &receiver.settings, &doc, None, None);
        assert!(matches!(result, Err(crate::sync::SyncError::SafetyRefused(message))
            if message.contains(DESTINATION_PAGE) && message.contains(&format!("Restore {SOURCE_SECTION} from Deleted pages"))));
        assert!(!receiver.root().join(SOURCE_SECTION).exists());
        assert!(!receiver.root().join(DESTINATION_PAGE).exists());

        run(&mut receiver, "recycle.restore", &[("notebook", "source"), ("id", &receipt)]);
        let report = sync(&receiver, &doc);
        assert_conflict_at_destination(&receiver, &report, "Local draft", "Remote draft");
        assert_eq!(page_locations(&receiver), page_locations(&sender));
        assert!(sync(&receiver, &doc).conflicts.is_empty());
        assert_eq!(crate::conflicts::list(&receiver.root().join("destination")).expect("saved conflict").len(), 1);
    }
}

#[test]
fn a_replacement_page_cannot_inherit_a_recycled_pages_files() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-recycled-path-collision");
        let (sender, mut receiver, doc) = prepare_devices(&test, format);
        let id = node_id(&sender.root().join(SOURCE_PAGE));
        let receipt = recycle_page(&mut receiver, SOURCE_PAGE);
        let replacement = ops::create_node(&receiver.root().join(SOURCE_SECTION), "Plan", NodeKind::Page, None, &receiver.settings)
            .expect("reuse the original folder");
        let new_id = node_id(&replacement);
        assert_ne!(id, new_id);
        let before = file_hashes(&receiver);
        let archive = test.path().join("Nocturne.zip");
        let revision = fs::read(&archive).expect("last good revision");
        let result = stage_drive_sync(receiver.root(), &receiver.settings, &doc, None, None);
        assert!(matches!(result, Err(crate::sync::SyncError::SafetyRefused(message)) if message.contains(SOURCE_PAGE) && message.contains("Move")));
        assert_eq!(file_hashes(&receiver), before);
        assert_eq!(fs::read(&archive).expect("protected shared copy"), revision);

        let new_location = transfer(&mut receiver, "node.move");
        assert!(sync(&receiver, &doc).conflicts.is_empty());
        assert_no_source(&receiver);
        run(&mut receiver, "recycle.restore", &[("notebook", "source"), ("id", &receipt)]);
        assert!(sync(&receiver, &doc).conflicts.is_empty());
        assert!(sync(&sender, &doc).conflicts.is_empty());
        assert_eq!(node_id(&replacement), id);
        assert_eq!(node_id(&new_location), new_id);
        assert_eq!(fs::read(replacement.join(ATTACHMENT)).expect("original files"), b"background information");
        assert!(!new_location.join(ATTACHMENT).exists());
        assert!(!new_location.join(SUBPAGE).exists());
        assert_eq!(page_locations(&receiver), page_locations(&sender));
        assert_eq!(file_hashes(&receiver), file_hashes(&sender));
    }
}

#[test]
fn an_old_recycle_entry_does_not_suppress_a_different_page_at_the_same_path() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-recycled-path-reused");
        let (_, receiver, _) = prepare_devices(&test, format);
        let original = receiver.root().join(SOURCE_PAGE);
        let original_id = node_id(&original);
        nocturne_store::recycle::delete(&receiver.root().join("source"), &original).expect("recycle original page");
        let replacement = ops::create_node(&receiver.root().join(SOURCE_SECTION), "Plan", NodeKind::Page, None, &receiver.settings)
            .expect("create a replacement with the same folder name");
        assert_eq!(replacement, original);
        let replacement_id = node_id(&replacement);
        assert_ne!(replacement_id, original_id);
        // Start a new archive containing just the replacement, leaving the old archive intact.
        let doc = DriveFile::create(&test.path().join("Replacement.zip"), receiver.root()).expect("fresh sync document");
        sync(&receiver, &doc);
        // A filesystem removal has no recycle entry for this newer page.
        fs::remove_dir_all(&replacement).expect("remove replacement outside Nocturne");

        assert!(sync(&receiver, &doc).downloaded.contains(&format!("{SOURCE_PAGE}/{}", format.file_name())));
        assert_eq!(node_id(&replacement), replacement_id);
    }
}

#[test]
fn a_receivers_concurrent_page_edit_conflicts_at_the_new_path() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-move-receiver-conflict");
        let (mut sender, receiver, doc) = prepare_devices(&test, format);
        save_edit(&receiver.root().join(SOURCE_PAGE), format, "Receiver kept editing");
        let moved = transfer(&mut sender, "node.move");
        save_edit(&moved, format, "Sender edited after moving");
        assert!(sync(&sender, &doc).conflicts.is_empty());
        let report = sync(&receiver, &doc);
        assert_conflict_at_destination(&receiver, &report, "Receiver kept editing", "Sender edited after moving");
        assert!(sync(&receiver, &doc).conflicts.is_empty(), "the same revision should not create another conflict");
        assert_no_source(&receiver);
    }
}

#[test]
fn replacing_or_creating_a_page_during_download_cannot_mix_its_files() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-download-page-collision");
        let (sender, mut receiver, doc) = prepare_devices(&test, format);
        let remote = sender.root().join(SOURCE_PAGE);
        fs::write(remote.join(ATTACHMENT), b"remote change").expect("change remote attachment");
        sync(&sender, &doc);

        let incoming = stage(&receiver, &doc);
        recycle_page(&mut receiver, SOURCE_PAGE);
        let section = receiver.root().join(SOURCE_SECTION);
        let replacement = ops::create_node(&section, "Plan", NodeKind::Page, None, &receiver.settings).expect("reuse the original folder");
        assert_ne!(node_id(&remote), node_id(&replacement));
        let before = file_hashes(&receiver);
        assert!(matches!(apply_staged_sync(incoming, &receiver.settings), Err(crate::sync::SyncError::SafetyRefused(_))));
        assert_eq!(file_hashes(&receiver), before);
        assert!(!replacement.join(ATTACHMENT).exists());

        // On a first sync the incoming page had no local index to check.
        let fresh = open_device(&test, "fresh");
        let incoming = stage(&fresh, &doc);
        let notebook = ops::create_notebook(fresh.root(), "Source", Some(format), &fresh.settings).expect("local notebook");
        let section = ops::create_node(&notebook, "Notes", NodeKind::Section, None, &fresh.settings).expect("local section");
        let local = ops::create_node(&section, "Plan", NodeKind::Page, None, &fresh.settings).expect("new independent page");
        let before = file_hashes(&fresh);
        assert!(matches!(apply_staged_sync(incoming, &fresh.settings), Err(crate::sync::SyncError::SafetyRefused(_))));
        assert_eq!(file_hashes(&fresh), before);
        assert!(!local.join(ATTACHMENT).exists());
        assert!(matches!(stage_drive_sync(fresh.root(), &fresh.settings, &doc, None, None),
            Err(crate::sync::SyncError::SafetyRefused(message)) if message.contains(SOURCE_PAGE)));
    }
}

#[test]
fn a_move_during_sync_retries_the_remote_edit_at_the_new_path() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-move-in-flight");
        let (sender, mut receiver, doc) = prepare_devices(&test, format);
        let original = sender.root().join(SOURCE_PAGE);
        save_edit(&original, format, "Sender edited during sync");
        sync(&sender, &doc);
        let staged = stage(&receiver, &doc);
        assert!(staged.touched_local_paths().iter().any(|path| path.starts_with(SOURCE_PAGE)));

        let moved = transfer(&mut receiver, "node.move");
        save_edit(&moved, format, "Receiver edited after moving");
        assert!(apply_staged_sync(staged, &receiver.settings).is_err(), "staged edit must retry after a move");
        assert_no_source(&receiver);
        let report = sync(&receiver, &doc);
        assert_conflict_at_destination(&receiver, &report, "Receiver edited after moving", "Sender edited during sync");
    }
}

#[test]
fn a_subpage_detached_in_the_same_sync_interval_does_not_follow_its_old_parent() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-detached-subpage");
        let (mut sender, receiver, doc) = prepare_devices(&test, format);
        let archive = ops::create_node(&sender.root().join("source"), "Archive", NodeKind::Section, None, &sender.settings).expect("section");
        let original = sender.root().join(SOURCE_PAGE);
        let parent_id = node_id(&original);
        let child = original.join(SUBPAGE);
        let child_id = node_id(&child);
        fs::write(child.join(ATTACHMENT), b"own attachment").expect("child attachment");
        let detached = ops::move_node(&child, &archive).expect("move the child on its own");
        save_edit(&detached, format, "Detached subpage");
        transfer(&mut sender, "node.move");

        let expected =
            [(format!("{SOURCE_PAGE}/{SUBPAGE}"), format!("source/archive/{SUBPAGE}")), (SOURCE_PAGE.to_owned(), DESTINATION_PAGE.to_owned())];
        assert_eq!(sync(&sender, &doc).moved_remote, expected);
        assert_eq!(sync(&receiver, &doc).moved_local, expected);
        let fresh = open_device(&test, "fresh");
        for device in [&sender, &receiver, &fresh] {
            let report = sync(device, &doc);
            assert!(report.conflicts.is_empty(), "{report:?}");
            assert_no_source(device);
            let moved = device.root().join(DESTINATION_PAGE);
            assert_eq!(node_id(&moved), parent_id);
            assert!(!moved.join(SUBPAGE).exists());
            let child = device.root().join("source/archive").join(SUBPAGE);
            assert_eq!(node_id(&child), child_id);
            assert!(page::load_page(&child).expect("detached page").body.contains("Detached subpage"));
            assert_eq!(fs::read(child.join(ATTACHMENT)).expect("detached attachment"), b"own attachment");
        }
    }
}

#[test]
fn two_destinations_for_the_same_page_do_not_publish_a_duplicate() {
    let test = TempDir::new("drive-divergent-move");
    let format = PageFormat::Cmgfm;
    let (mut sender, receiver, doc) = prepare_devices(&test, format);
    let archive = ops::create_node(&receiver.root().join("source"), "Archive", NodeKind::Section, None, &receiver.settings).expect("section");
    let moved = ops::move_node(&receiver.root().join(SOURCE_PAGE), &archive).expect("receiver moves the page");
    save_edit(&moved, format, "Receiver revision");
    let sender_move = transfer(&mut sender, "node.move");
    save_edit(&sender_move, format, "Sender revision");
    sync(&sender, &doc);

    let archive_file = test.path().join("Nocturne.zip");
    let before = fs::read(&archive_file).expect("shared revision");
    let result = stage_drive_sync(receiver.root(), &receiver.settings, &doc, None, None);
    assert!(matches!(result, Err(crate::sync::SyncError::SafetyRefused(message)) if message.contains("different locations")));
    assert_eq!(fs::read(&archive_file).expect("shared revision kept"), before);
    assert!(page::load_page(&moved).expect("local move kept").body.contains("Receiver revision"));
    assert!(!receiver.root().join(DESTINATION_PAGE).exists());
    assert_no_source(&receiver);

    // Choosing the sender's location on the receiver also allows it to sync again.
    let moved = ops::move_node(&moved, &receiver.root().join(DESTINATION_SECTION)).expect("agree on the location");
    assert_eq!(moved, receiver.root().join(DESTINATION_PAGE));
    let report = sync(&receiver, &doc);
    assert_conflict_at_destination(&receiver, &report, "Receiver revision", "Sender revision");
}

#[test]
fn a_download_that_fails_after_a_page_move_retries_against_the_original_baseline() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-retry-after-moving-page");
        let (mut sender, receiver, doc) = prepare_devices(&test, format);
        let moved = transfer(&mut sender, "node.move");
        save_edit(&moved, format, "Remote revision after moving");
        let new_asset = "assets/new-attachment.txt";
        fs::write(moved.join(new_asset), b"new remote attachment").expect("new attachment");
        sync(&sender, &doc);

        let incoming = stage(&receiver, &doc);
        // Check the fallback for a checkpoint saved by an earlier release.
        let mut checkpoint: serde_json::Value =
            serde_json::from_slice(&fs::read(&incoming.manifest_path).expect("checkpoint")).expect("parse checkpoint");
        assert!(checkpoint.as_object_mut().expect("checkpoint object").remove("page_ids").is_some());
        fs::write(&incoming.manifest_path, serde_json::to_vec(&checkpoint).expect("older checkpoint format")).expect("write older checkpoint");
        let old_page = receiver.root().join(SOURCE_PAGE);
        let original_index = fs::read(old_page.join(format.file_name())).expect("initial local page");
        fs::create_dir(old_page.join(new_asset)).expect("directory occupying the incoming attachment path");
        let result = apply_staged_sync(incoming, &receiver.settings);
        assert!(
            matches!(result, Err(crate::sync::SyncError::SafetyRefused(message)) if message.contains(new_asset) && message.contains("sync again"))
        );
        assert_no_source(&receiver);
        let local = receiver.root().join(DESTINATION_PAGE);
        assert_eq!(fs::read(local.join(format.file_name())).expect("local revision survived"), original_index);
        fs::remove_dir(local.join(new_asset)).expect("free the attachment path");
        drop(receiver);

        let receiver = open_device(&test, "receiver");
        let report = sync(&receiver, &doc);
        assert!(report.conflicts.is_empty(), "no local page edit should conflict after retry: {report:?}");
        assert!(page::load_page(&local).expect("downloaded page").body.contains("Remote revision after moving"));
        assert_eq!(fs::read(local.join(new_asset)).expect("retried attachment"), b"new remote attachment");
        assert_no_source(&receiver);
    }
}

#[test]
fn a_retried_move_with_conflicted_page_text_downloads_a_changed_attachment() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-conflicted-move-retry");
        let (mut sender, receiver, doc) = prepare_devices(&test, format);
        let source = receiver.root().join(SOURCE_PAGE);
        save_edit(&source, format, "Receiver revised the text before moving");
        let moved = transfer(&mut sender, "node.move");
        save_edit(&moved, format, "Sender revised the text after moving");
        fs::write(moved.join(ATTACHMENT), b"new remote attachment revision").expect("revise remote attachment");
        let obstruction = "assets/00-early-download.txt";
        fs::write(moved.join(obstruction), b"another attachment").expect("new remote file");
        sync(&sender, &doc);

        let incoming = stage(&receiver, &doc);
        fs::create_dir(source.join(obstruction)).expect("block the first file download");
        assert!(apply_staged_sync(incoming, &receiver.settings).is_err());
        assert_no_source(&receiver);
        let local = receiver.root().join(DESTINATION_PAGE);
        assert_eq!(fs::read(local.join(ATTACHMENT)).expect("attachment not downloaded yet"), b"background information");
        fs::remove_dir(local.join(obstruction)).expect("unblock the download");
        drop(receiver);

        let receiver = open_device(&test, "receiver");
        let report = sync(&receiver, &doc);
        assert_conflict_at_destination(&receiver, &report, "Receiver revised the text before moving", "Sender revised the text after moving");
        assert!(report.downloaded.contains(&format!("{DESTINATION_PAGE}/{ATTACHMENT}")));
        assert!(sync(&receiver, &doc).conflicts.is_empty());
        assert!(sync(&sender, &doc).conflicts.is_empty());
        let fresh = open_device(&test, "fresh");
        assert!(sync(&fresh, &doc).conflicts.is_empty());
        for device in [&sender, &receiver, &fresh] {
            assert_no_source(device);
            let attachment = device.root().join(DESTINATION_PAGE).join(ATTACHMENT);
            assert_eq!(fs::read(&attachment).expect("latest attachment revision"), b"new remote attachment revision");
        }
    }
}

#[test]
fn a_conflict_installed_before_a_failed_checkpoint_is_reused_on_retry() {
    let test = TempDir::new("drive-conflict-checkpoint-failed");
    let format = PageFormat::Html;
    let (sender, receiver, doc) = prepare_devices(&test, format);
    save_edit(&sender.root().join(SOURCE_PAGE), format, "Remote revision");
    sync(&sender, &doc);
    let local = receiver.root().join(SOURCE_PAGE);
    save_edit(&local, format, "Local revision");

    let staged = stage(&receiver, &doc);
    let checkpoint = staged.manifest_path.clone();
    let backup = test.path().join("previous-checkpoint.json");
    fs::rename(&checkpoint, &backup).expect("keep previous checkpoint");
    fs::create_dir(&checkpoint).expect("block the checkpoint write");
    assert!(apply_staged_sync(staged, &receiver.settings).is_err());
    let notebook = receiver.root().join("source");
    let [conflict] = crate::conflicts::list(&notebook).expect("find saved conflict").try_into().expect("exactly one copy");
    // An earlier timestamp must also be recognized on retry.
    let earlier = notebook.join("notes/plan/index.conflict-1.html");
    fs::rename(&conflict.path, &earlier).expect("age the preserved conflict");
    fs::remove_dir(&checkpoint).expect("unblock the checkpoint");
    fs::rename(backup, &checkpoint).expect("restore prior checkpoint");
    drop(receiver);

    let receiver = open_device(&test, "receiver");
    let report = sync(&receiver, &doc);
    assert_eq!(report.conflicts, ["source/notes/plan/index.conflict-1.html"]);
    let [retained] = crate::conflicts::list(&notebook).expect("still one conflict").try_into().expect("exactly one copy");
    assert_eq!(retained.path, earlier);
    assert!(fs::read_to_string(earlier).expect("remote conflict kept").contains("Remote revision"));
    assert!(page::load_page(&local).expect("local page kept").body.contains("Local revision"));
    assert!(sync(&receiver, &doc).conflicts.is_empty());
}

#[test]
fn a_new_destination_created_after_staging_prevents_the_rename() {
    let test = TempDir::new("drive-move-occupied");
    let (mut sender, receiver, doc) = prepare_devices(&test, PageFormat::Html);
    transfer(&mut sender, "node.move");
    sync(&sender, &doc);
    let incoming = stage(&receiver, &doc);
    let target = receiver.root().join(DESTINATION_PAGE);
    fs::create_dir(&target).expect("a new, unrelated directory");
    fs::write(target.join("draft.txt"), "Keep this").expect("occupy destination");
    assert!(apply_staged_sync(incoming, &receiver.settings).is_err());
    assert_eq!(fs::read_to_string(target.join("draft.txt")).expect("unrelated draft"), "Keep this");
    assert!(receiver.root().join(SOURCE_PAGE).join(ATTACHMENT).is_file());
    assert!(tree::read_node(&target).is_none());
}

#[test]
fn replacing_a_move_destination_section_after_staging_keeps_the_source_page_in_place() {
    let test = TempDir::new("drive-move-section-replaced");
    let (mut sender, receiver, doc) = prepare_devices(&test, PageFormat::Html);
    transfer(&mut sender, "node.move");
    sync(&sender, &doc);
    let incoming = stage(&receiver, &doc);
    fs::rename(receiver.root().join(DESTINATION_SECTION), test.path().join("old-section")).expect("move aside the destination");
    let section = ops::create_node(&receiver.root().join("destination"), "Notes", NodeKind::Section, None, &receiver.settings).expect("replacement");
    assert_eq!(section, receiver.root().join(DESTINATION_SECTION));
    let before = file_hashes(&receiver);
    assert!(matches!(apply_staged_sync(incoming, &receiver.settings), Err(crate::sync::SyncError::SafetyRefused(_))));
    assert_eq!(file_hashes(&receiver), before);
    assert!(!receiver.root().join(DESTINATION_PAGE).exists());
}

#[test]
fn a_replacement_page_at_the_source_after_staging_cannot_be_moved() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-move-source-replaced");
        let (mut sender, receiver, doc) = prepare_devices(&test, format);
        transfer(&mut sender, "node.move");
        sync(&sender, &doc);
        let incoming = stage(&receiver, &doc);
        let original = receiver.root().join(SOURCE_PAGE);
        let original_id = node_id(&original);
        let displaced = test.path().join("displaced");
        fs::rename(&original, &displaced).expect("move original elsewhere after staging");
        let replacement = ops::create_node(&receiver.root().join(SOURCE_SECTION), "Plan", NodeKind::Page, None, &receiver.settings)
            .expect("replace page at source");
        assert_eq!(replacement, original);
        let replacement_id = node_id(&replacement);
        assert_ne!(replacement_id, original_id);

        assert!(matches!(apply_staged_sync(incoming, &receiver.settings), Err(crate::sync::SyncError::SafetyRefused(_))));
        assert_eq!(node_id(&replacement), replacement_id);
        assert_eq!(node_id(&displaced), original_id);
        assert!(!receiver.root().join(DESTINATION_PAGE).exists());
    }
}

#[test]
fn unfinished_page_restore_blocks_staging_and_apply_until_recovered() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-pending-restore");
        let (sender, receiver, doc) = prepare_devices(&test, format);
        let local = receiver.root().join(SOURCE_PAGE);
        save_edit(&local, format, "Local work before interrupted restore");
        let checkpoint = page::versions(&local).expect("checkpoint")[0].id.clone();
        save_edit(&sender.root().join(SOURCE_PAGE), format, "Remote work");
        sync(&sender, &doc);
        let staged = stage(&receiver, &doc);
        let before = fs::read(local.join(format.file_name())).expect("local file");
        fs::write(local.join(".nocturne/restore.toml"), format!("backup = \"{checkpoint}\"\n")).expect("pending journal");
        assert!(matches!(apply_staged_sync(staged, &receiver.settings), Err(crate::sync::SyncError::SafetyRefused(_))));
        assert!(matches!(stage_drive_sync(receiver.root(), &receiver.settings, &doc, None, None), Err(crate::sync::SyncError::SafetyRefused(_))));
        assert_eq!(fs::read(local.join(format.file_name())).expect("preserved file"), before);
        page::load_page(&local).expect("finish interrupted restore");
        let report = sync(&receiver, &doc);
        assert!(report.conflicts.is_empty());
        assert!(page::load_page(&local).expect("remote page").body.contains("Remote work"));
    }
}

#[test]
fn notebook_trash_keeps_the_shared_copy_and_blocks_resurrection() {
    let temp = TempDir::new("drive-notebook-trash");
    let (mut owner, other, doc) = prepare_devices(&temp, PageFormat::Cmgfm);
    let Output::Text(id) = run(&mut owner, "notebook.trash", &[("path", "source")]) else { panic!("receipt") };
    let src = owner.root().join("source");
    fs::write(owner.root().join("destination/local.txt"), b"new").expect("unrelated change");
    assert_eq!(sync(&owner, &doc).uploaded, ["destination/local.txt"]);
    assert!(!src.exists());
    let fresh = open_device(&temp, "fresh");
    sync(&fresh, &doc);
    assert!(fresh.root().join(SOURCE_PAGE).join("index.md").is_file());
    assert!(nocturne_store::notebook_trash::list(fresh.root()).expect("trash").is_empty());
    sync(&other, &doc);
    fs::write(other.root().join("source/edit.txt"), b"edit").expect("edit");
    sync(&other, &doc);
    let error = stage_drive_sync(owner.root(), &owner.settings, &doc, None, None).expect_err("requires review");
    assert!(error.to_string().contains("Trash"), "{error}");
    assert!(!src.exists());
    run(&mut owner, "notebook.restore", &[("id", &id)]);
    sync(&owner, &doc);
    assert_eq!(fs::read(src.join("edit.txt")).expect("download"), b"edit");
}

#[test]
fn notebook_trash_cannot_be_undone_by_an_in_flight_download() {
    let temp = TempDir::new("drive-notebook-trash-race");
    let (mut owner, other, doc) = prepare_devices(&temp, PageFormat::Html);
    fs::write(other.root().join("source/late.txt"), b"late").expect("edit");
    sync(&other, &doc);
    let pending = stage(&owner, &doc);
    run(&mut owner, "notebook.trash", &[("path", "source")]);
    assert!(apply_staged_sync(pending, &owner.settings).is_err());
    assert!(!owner.root().join("source").exists());
    assert_eq!(nocturne_store::notebook_trash::list(owner.root()).expect("trash").len(), 1);
}

#[test]
fn trashing_the_destination_before_sync_never_downloads_the_moved_page_into_its_old_notebook() {
    for format in PageFormat::ALL {
        let temp = TempDir::new("drive-move-then-trash-book");
        let (mut owner, other, doc) = prepare_devices(&temp, format);
        let moved = transfer(&mut owner, "node.move");
        save_edit(&moved, format, "Offline revision");
        let Output::Text(id) = run(&mut owner, "notebook.trash", &[("path", "destination")]) else { panic!("receipt") };
        // An unchanged copy at the old location must not block unrelated work.
        fs::write(owner.root().join("source/local.txt"), b"local").expect("unrelated change");
        assert_eq!(sync(&owner, &doc).uploaded, ["source/local.txt"]);
        assert_no_source(&owner);
        assert!(!moved.exists());
        fs::write(other.root().join(SOURCE_PAGE).join(ATTACHMENT), b"remote").expect("remote edit");
        sync(&other, &doc);
        let prior = fs::read(temp.path().join("Nocturne.zip")).expect("remote archive");
        let error = stage_drive_sync(owner.root(), &owner.settings, &doc, None, None).expect_err("restore required");
        assert!(matches!(error, crate::sync::SyncError::SafetyRefused(message) if message.contains("destination") && message.contains("Trash")));
        assert_eq!(fs::read(temp.path().join("Nocturne.zip")).expect("preserved archive"), prior);
        assert_no_source(&owner);
        run(&mut owner, "notebook.restore", &[("id", &id)]);
        let expected = [(SOURCE_PAGE.to_owned(), DESTINATION_PAGE.to_owned())];
        assert_eq!(sync(&owner, &doc).moved_remote, expected);
        assert_eq!(sync(&other, &doc).moved_local, expected);
        assert_eq!(page_locations(&owner), page_locations(&other));
        assert_eq!(file_hashes(&owner), file_hashes(&other));
        for device in [&owner, &other] {
            assert_no_source(device);
            let restored = device.root().join(DESTINATION_PAGE);
            assert!(page::load_page(&restored).expect("page").body.contains("Offline revision"));
            assert_eq!(fs::read(restored.join(ATTACHMENT)).expect("attachment"), b"remote");
        }
    }
}

#[test]
fn replacing_a_recycled_section_cannot_merge_unrelated_sections_on_drive() {
    for format in PageFormat::ALL {
        let temp = TempDir::new("drive-recycled-section-reuse");
        let (sender, mut receiver, doc) = prepare_devices(&temp, format);
        let receipt = recycle_page(&mut receiver, SOURCE_SECTION);
        let replacement =
            ops::create_node(&receiver.root().join("source"), "Notes", NodeKind::Section, None, &receiver.settings).expect("replacement");
        assert_eq!(replacement, receiver.root().join(SOURCE_SECTION));
        ops::create_node(&replacement, "Another page", NodeKind::Page, None, &receiver.settings).expect("unrelated page");
        let before = fs::read(&doc.path).expect("shared copy");
        let local = file_hashes(&receiver);
        let error = stage_drive_sync(receiver.root(), &receiver.settings, &doc, None, None).expect_err("unrelated section");
        assert!(error.to_string().contains("different folder"));
        assert_eq!(fs::read(&doc.path).expect("shared copy intact"), before);
        assert_eq!(file_hashes(&receiver), local);
        fs::rename(replacement, temp.path().join("other-section")).expect("move aside");
        run(&mut receiver, "recycle.restore", &[("notebook", "source"), ("id", &receipt)]);
        sync(&receiver, &doc);
        assert_eq!(file_hashes(&sender), file_hashes(&receiver));
    }
}

#[test]
fn recycling_an_entire_section_keeps_the_restore_path_free() {
    for format in PageFormat::ALL {
        let temp = TempDir::new("drive-section-restore-path");
        let (sender, mut receiver, doc) = prepare_devices(&temp, format);
        let receipt = recycle_page(&mut receiver, SOURCE_SECTION);
        assert!(sync(&receiver, &doc).downloaded.is_empty());
        assert!(!receiver.root().join(SOURCE_SECTION).exists(), "even the section metadata would occupy its restore path");
        run(&mut receiver, "recycle.restore", &[("notebook", "source"), ("id", &receipt)]);
        assert_eq!(file_hashes(&sender), file_hashes(&receiver));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
fn purged_page_stays_off_this_device_until_the_shared_copy_changes() {
    for format in PageFormat::ALL {
        let temp = TempDir::new("drive-local-purge");
        let (sender, mut receiver, doc) = prepare_devices(&temp, format);
        let archive = temp.path().join("Nocturne.zip");
        connect(&mut receiver, &archive);
        let shared = fs::read(&archive).expect("shared revision");
        let receipt = recycle_page(&mut receiver, SOURCE_PAGE);
        run(&mut receiver, "recycle.purge", &[("notebook", "source"), ("id", &receipt)]);
        assert_eq!(sync_now(&mut receiver)["downloaded"], json!([]));
        assert_no_source(&receiver);
        drop(receiver);
        let mut reopened = open_device(&temp, "receiver");
        assert_eq!(sync_now(&mut reopened)["downloaded"], json!([]));
        assert_no_source(&reopened);
        assert_eq!(fs::read(&archive).expect("shared revision after purge"), shared);
        let fresh = open_device(&temp, "fresh");
        sync(&fresh, &doc);
        assert_eq!(file_hashes(&sender), file_hashes(&fresh), "other devices still receive the entire shared copy");

        // A change to an attachment alone must recover the entire page, not
        // just its attachment or an incomplete directory.
        fs::write(sender.root().join(SOURCE_PAGE).join(ATTACHMENT), b"revised").expect("remote edit");
        sync(&sender, &doc);
        sync_now(&mut reopened);
        assert_eq!(file_hashes(&sender), file_hashes(&reopened));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
fn purging_a_synced_notebook_or_section_is_local_and_scoped_to_its_document() {
    for notebook in [false, true] {
        let temp = TempDir::new("drive-local-folder-purge");
        let (sender, mut receiver, doc) = prepare_devices(&temp, PageFormat::Html);
        let archive = temp.path().join("Nocturne.zip");
        connect(&mut receiver, &archive);
        let name = if notebook {
            let Output::Text(id) = run(&mut receiver, "notebook.trash", &[("path", "source")]) else { panic!("receipt") };
            run(&mut receiver, "notebook.purge", &[("id", &id)]);
            "source"
        } else {
            let id = recycle_page(&mut receiver, SOURCE_SECTION);
            run(&mut receiver, "recycle.purge", &[("notebook", "source"), ("id", &id)]);
            SOURCE_SECTION
        };
        fs::write(receiver.root().join("destination/local.txt"), b"unrelated").expect("local edit");
        assert_eq!(sync_now(&mut receiver)["uploaded"], json!(["destination/local.txt"]));
        assert!(!receiver.root().join(name).exists());
        sync(&sender, &doc);
        assert!(sender.root().join(SOURCE_PAGE).join(ATTACHMENT).exists());

        let second = temp.path().join("Second.zip");
        let second_doc = DriveFile::create(&second, sender.root()).expect("different document");
        sync(&sender, &second_doc);
        connect(&mut receiver, &second);
        sync_now(&mut receiver);
        assert_eq!(file_hashes(&receiver), file_hashes(&sender));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
fn an_active_sync_blocks_permanent_deletion_without_changing_trash_or_the_checkpoint() {
    let temp = TempDir::new("drive-purge-in-flight");
    let (sender, mut receiver, doc) = prepare_devices(&temp, PageFormat::Cmgfm);
    connect(&mut receiver, &temp.path().join("Nocturne.zip"));
    let id = recycle_page(&mut receiver, SOURCE_PAGE);
    let incoming = stage(&receiver, &doc);
    let args: Params = [("notebook".to_owned(), "source".to_owned()), ("id".to_owned(), id.clone())].into_iter().collect();
    let error = receiver.run("recycle.purge", &args).expect_err("sync owns the library");
    assert!(error.to_string().contains("already in progress"));
    drop(incoming);
    run(&mut receiver, "recycle.restore", &[("notebook", "source"), ("id", &id)]);
    sync_now(&mut receiver);
    assert_eq!(file_hashes(&sender), file_hashes(&receiver));
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
fn an_offline_move_followed_by_permanent_delete_does_not_restore_the_old_path() {
    let temp = TempDir::new("drive-recycled-offline-move");
    let (sender, mut receiver, doc) = prepare_devices(&temp, PageFormat::Html);
    connect(&mut receiver, &temp.path().join("Nocturne.zip"));
    transfer(&mut receiver, "node.move");
    let id = recycle_page(&mut receiver, DESTINATION_PAGE);
    run(&mut receiver, "recycle.purge", &[("notebook", "destination"), ("id", &id)]);
    sync_now(&mut receiver);
    assert_no_source(&receiver);
    assert!(!receiver.root().join(DESTINATION_PAGE).exists());
    sync(&sender, &doc);
    assert!(sender.root().join(SOURCE_PAGE).join(ATTACHMENT).exists());
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
fn reusing_a_purged_notebook_name_never_combines_unrelated_notebooks() {
    let temp = TempDir::new("drive-purge-reuse");
    let (sender, mut receiver, doc) = prepare_devices(&temp, PageFormat::Html);
    let archive = temp.path().join("Nocturne.zip");
    connect(&mut receiver, &archive);
    let Output::Text(id) = run(&mut receiver, "notebook.trash", &[("path", "source")]) else { panic!("receipt") };
    run(&mut receiver, "notebook.purge", &[("id", &id)]);
    let replacement = ops::create_notebook(receiver.root(), "Source", Some(PageFormat::Html), &receiver.settings).expect("replacement");
    let before = fs::read(&archive).expect("shared copy");
    let error = stage_drive_sync(receiver.root(), &receiver.settings, &doc, None, None).expect_err("unrelated notebook");
    assert!(error.to_string().contains("different folder"));
    assert_no_source(&receiver);
    assert_eq!(fs::read(&archive).expect("archive intact"), before);
    fs::rename(&replacement, receiver.root().join("new-source")).expect("resolve the conflict");
    sync_now(&mut receiver);
    assert!(!receiver.root().join("source").exists());

    // Replacing a local notebook cannot overwrite the shared identity or
    // cause the new notebook to inherit the existing shared attachments.
    let old = sender.root().join("source");
    fs::rename(&old, temp.path().join("previous")).expect("set aside previous notebook");
    let incoming = ops::create_notebook(sender.root(), "Source", Some(PageFormat::Html), &sender.settings).expect("new notebook");
    let error = stage_drive_sync(sender.root(), &sender.settings, &doc, None, None).expect_err("sender also protected");
    assert!(error.to_string().contains("different folder"));
    assert_no_source(&sender);

    // If a remote writer replaces the whole shared subtree, rather than
    // just the metadata, the old local omission must not hide a new book.
    let (zip, id, mut history) = super::archive_header(&archive).expect("shared document");
    history.insert(0, super::sha256_file(&archive).expect("revision").0);
    let mut entries = super::read_archive(zip, temp.path(), None).expect("shared files");
    entries.retain(|rel, _| !rel.starts_with("source/"));
    let path = incoming.join("_node.toml");
    let (hash, size) = super::sha256_file(&path).expect("new metadata");
    entries.insert("source/_node.toml".into(), super::Entry { path, hash, size, note_id: None });
    let updated = temp.path().join("updated.zip");
    super::write_archive(&updated, &id, &history, &mut entries, None).expect("new remote revision");
    fs::copy(updated, &archive).expect("publish updated test document");
    sync_now(&mut receiver);
    assert_eq!(node_id(&receiver.root().join("source")), node_id(&incoming));
    assert_no_source(&receiver);
}

#[test]
fn moving_pages_at_notebook_root_preserves_identity_ink_and_attachments_both_ways() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-top-level");
        let (sender, receiver, doc) = prepare_devices(&test, format);
        let id = node_id(&sender.root().join(SOURCE_PAGE));
        let moved = ops::move_node(&sender.root().join(SOURCE_PAGE), &sender.root().join("destination")).expect("move to notebook");
        assert_eq!(moved, sender.root().join("destination/plan"));
        assert_eq!(sync(&sender, &doc).moved_remote.len(), 1);
        assert_eq!(sync(&receiver, &doc).moved_local.len(), 1);
        let copy = receiver.root().join("destination/plan");
        assert_no_source(&receiver);
        assert_eq!(node_id(&copy), id);
        assert_eq!(fs::read_to_string(copy.join("ink.svg")).expect("ink"), ink(300.0));
        assert_eq!(fs::read(copy.join(ATTACHMENT)).expect("asset"), b"background information");
        ops::move_node(&copy, &receiver.root().join(SOURCE_SECTION)).expect("move back");
        sync(&receiver, &doc);
        sync(&sender, &doc);
        for device in [&sender, &receiver] {
            assert_eq!(page_locations(device).get(&id).map(PathBuf::as_path), Some(Path::new(SOURCE_PAGE)));
            assert!(!device.root().join("destination/plan").exists());
        }
    }
}

#[test]
fn interrupted_and_modified_staging_files_never_replace_live_payloads() {
    let test = TempDir::new("drive-staging-integrity");
    let (mut sender, receiver, doc) = prepare_devices(&test, PageFormat::Cmgfm);
    let moved = transfer(&mut sender, "node.move");
    fs::write(moved.join(ATTACHMENT), b"saved on sender").expect("sender attachment");
    sync(&sender, &doc);
    let incoming = stage(&receiver, &doc);
    let staged_file = &incoming.downloads.iter().find(|dl| dl.rel_path.ends_with(ATTACHMENT)).expect("transfer").staged_file;
    fs::write(staged_file, b"").expect("truncate transfer");
    let before = file_hashes(&receiver);
    assert!(matches!(apply_staged_sync(incoming, &receiver.settings), Err(crate::sync::SyncError::SafetyRefused(_))));
    assert_eq!(file_hashes(&receiver), before, "truncation must stop the batch before moving pages");
    sync(&receiver, &doc);
    for rel in [ATTACHMENT, "index.md", "ink.svg"] {
        if rel == "index.md" {
            save_edit(&moved, PageFormat::Cmgfm, "Updated page");
        } else if rel == "ink.svg" {
            fs::write(moved.join(rel), ink(470.)).expect("edit ink");
        } else {
            fs::write(moved.join(rel), b"Updated asset").expect("edit file");
        }
        sync(&sender, &doc);
        let incoming = stage(&receiver, &doc);
        let download = incoming.downloads.iter().find(|dl| dl.rel_path == format!("{DESTINATION_PAGE}/{rel}")).expect("download");
        let mut bytes = fs::read(&download.staged_file).expect("stage");
        bytes[0] ^= 1;
        fs::write(&download.staged_file, bytes).expect("same size, different content");
        let before = file_hashes(&receiver);
        assert!(matches!(apply_staged_sync(incoming, &receiver.settings), Err(crate::sync::SyncError::SafetyRefused(_))));
        assert_eq!(file_hashes(&receiver), before);
        sync(&receiver, &doc);
        assert_eq!(file_hashes(&receiver), file_hashes(&sender));
    }
}

#[test]
fn a_remote_ink_change_keeps_the_previous_editable_drawing_even_between_rapid_syncs() {
    let test = TempDir::new("drive-ink-history");
    let (sender, receiver, doc) = prepare_devices(&test, PageFormat::Html);
    let page = receiver.root().join(SOURCE_PAGE);
    for x in [325., 480.] {
        fs::write(sender.root().join(SOURCE_PAGE).join("ink.svg"), ink(x)).expect("edit ink");
        sync(&sender, &doc);
        sync(&receiver, &doc);
    }
    assert_eq!(fs::read_to_string(page.join("ink.svg")).expect("current ink"), ink(480.));
    let versions = page::versions(&page).expect("history");
    let previous = page::version_preview(&page, &versions[0].id).expect("last checkpoint");
    assert_eq!(previous.ink, vec![("ink.svg".to_owned(), ink(325.))]);
}

#[test]
fn a_damaged_local_checkpoint_cannot_restart_a_first_sync_or_merge_an_old_drive_copy() {
    let test = TempDir::new("drive-invalid-manifest");
    let (sender, receiver, doc) = prepare_devices(&test, PageFormat::Cmgfm);
    let path = stage(&receiver, &doc).manifest_path.clone();
    let original = fs::read(&path).expect("checkpoint");
    let mut missing_revision: serde_json::Value = serde_json::from_slice(&original).expect("checkpoint json");
    missing_revision["files"].as_object_mut().expect("entries").remove(super::CHECKPOINT);
    let archive_path = test.path().join("Nocturne.zip");
    let shared = fs::read(&archive_path).expect("shared copy");
    save_edit(&receiver.root().join(SOURCE_PAGE), PageFormat::Cmgfm, "Unsent");
    let local = file_hashes(&receiver);
    for broken in [b"{\"target_key\":".to_vec(), serde_json::to_vec(&missing_revision).expect("incomplete checkpoint")] {
        fs::write(&path, &broken).expect("damaged history");
        let staged = stage_drive_sync(receiver.root(), &receiver.settings, &doc, None, None);
        assert!(matches!(staged, Err(crate::sync::SyncError::SafetyRefused(_))));
        assert_eq!(fs::read(&path).expect("unmodified checkpoint"), broken);
        assert_eq!(fs::read(&archive_path).expect("unchanged archive"), shared);
        assert_eq!(file_hashes(&receiver), local);
    }
    fs::write(path, original).expect("restore old checkpoint");
    sync(&receiver, &doc);
    sync(&sender, &doc);
    assert!(page::load_page(&sender.root().join(SOURCE_PAGE)).expect("merged").body.contains("Unsent"));
}

#[test]
fn an_existing_conflict_delivered_from_another_device_is_announced_only_on_install() {
    use crate::sync::{LocalChange, apply_staged_sync_observing};
    let test = TempDir::new("drive-incoming-conflict");
    let (sender, receiver, doc) = prepare_devices(&test, PageFormat::Cmgfm);
    let rel = format!("{SOURCE_PAGE}/index.conflict-123.md");
    fs::copy(sender.root().join(SOURCE_PAGE).join("index.md"), sender.root().join(&rel)).expect("conflict on sender");
    sync(&sender, &doc);
    for expected in [vec![rel], Vec::new()] {
        let mut alerts = Vec::new();
        let result = apply_staged_sync_observing(stage(&receiver, &doc), &receiver.settings, |change| {
            if let LocalChange::Conflict(path) = change {
                alerts.push(path.to_owned());
            }
        })
        .expect("apply sync");
        assert!(result.conflicts.is_empty(), "the receiver did not generate another conflict");
        assert_eq!(alerts, expected);
    }
}

#[test]
fn same_named_notebooks_cannot_exchange_private_files_on_first_sync_or_during_apply() {
    let test = TempDir::new("drive-same-book-name");
    let (sender, _, doc) = prepare_devices(&test, PageFormat::Html);
    let receiver = open_device(&test, "unrelated");
    let book = ops::create_notebook(receiver.root(), "Source", Some(PageFormat::Html), &receiver.settings).expect("same folder, different notebook");
    fs::write(book.join("local.bin"), [7]).expect("unrelated file");
    let before = file_hashes(&receiver);
    let archive = test.path().join("Nocturne.zip");
    let shared = fs::read(&archive).expect("drive document");
    let result = stage_drive_sync(receiver.root(), &receiver.settings, &doc, None, None);
    assert!(matches!(result, Err(crate::sync::SyncError::SafetyRefused(message)) if message.contains("different folder")));
    assert_eq!(fs::read(&archive).expect("drive after refusal"), shared);
    assert_eq!(file_hashes(&receiver), before);
    let late = open_device(&test, "late");
    let staged = stage(&late, &doc);
    let local = ops::create_notebook(late.root(), "Source", Some(PageFormat::Cmgfm), &late.settings).expect("created after staging");
    let local_id = node_id(&local);
    assert!(matches!(apply_staged_sync(staged, &late.settings), Err(crate::sync::SyncError::SafetyRefused(_))));
    assert_eq!(node_id(&local), local_id);
    assert!(!late.root().join(SOURCE_PAGE).exists());
    assert!(!sender.root().join("source/local.bin").exists());
}

#[test]
fn an_index_that_lost_its_identity_does_not_replace_a_previously_synced_page() {
    let test = TempDir::new("drive-lost-id");
    let (sender, receiver, doc) = prepare_devices(&test, PageFormat::Cmgfm);
    let archive = test.path().join("Nocturne.zip");
    let before = fs::read(&archive).expect("drive document");
    fs::write(sender.root().join(SOURCE_PAGE).join("index.md"), b"truncated page").expect("damage metadata");
    let result = stage_drive_sync(sender.root(), &sender.settings, &doc, None, None);
    assert!(matches!(result, Err(crate::sync::SyncError::SafetyRefused(message)) if message.contains("Different pages")));
    assert_eq!(fs::read(&archive).expect("drive unchanged"), before);
    assert!(!node_id(&receiver.root().join(SOURCE_PAGE)).is_empty());
}

#[test]
fn pages_and_sections_at_one_location_never_merge_during_staging_or_apply() {
    for format in PageFormat::ALL {
        for (incoming, existing) in [(NodeKind::Page, NodeKind::Section), (NodeKind::Section, NodeKind::Page)] {
            let test = TempDir::new("drive-kind-collision");
            let (sender, receiver, doc) = prepare_devices(&test, format);
            let create = |device: &Session, kind| {
                let node = ops::create_node(&device.root().join("source"), "Collision", kind, None, &device.settings).expect("node");
                if kind == NodeKind::Page {
                    fs::write(node.join(ATTACHMENT), b"only for the page").expect("attachment");
                } else {
                    ops::create_node(&node, "Private", NodeKind::Page, None, &device.settings).expect("private page");
                }
            };
            create(&sender, incoming);
            sync(&sender, &doc);
            let staged = stage(&receiver, &doc);
            create(&receiver, existing);
            let local = file_hashes(&receiver);
            let shared = fs::read(&doc.path).expect("shared revision");
            assert!(matches!(apply_staged_sync(staged, &receiver.settings), Err(crate::sync::SyncError::SafetyRefused(_))));
            assert_eq!(file_hashes(&receiver), local);
            let result = stage_drive_sync(receiver.root(), &receiver.settings, &doc, None, None);
            assert!(matches!(result, Err(crate::sync::SyncError::SafetyRefused(reason)) if reason.contains("source/collision")));
            assert_eq!(file_hashes(&receiver), local);
            assert_eq!(fs::read(&doc.path).expect("unchanged revision"), shared);
        }
    }
}

#[test]
fn a_replacement_between_installs_cannot_receive_another_pages_attachment_even_after_a_move() {
    use crate::sync::{LocalChange, apply_staged_sync_observing};
    for moved in [false, true] {
        let test = TempDir::new("drive-recheck-ancestors");
        let (mut sender, receiver, doc) = prepare_devices(&test, PageFormat::Html);
        let remote = if moved { transfer(&mut sender, "node.move") } else { sender.root().join(SOURCE_PAGE) };
        let page = if moved { DESTINATION_PAGE } else { SOURCE_PAGE };
        fs::write(remote.join("assets/aaa.bin"), b"first").expect("first download");
        fs::write(remote.join("assets/zzz.bin"), b"last").expect("second download");
        sync(&sender, &doc);
        let incoming = stage(&receiver, &doc);
        let local = receiver.root().join(page);
        let previous = test.path().join("previous");
        let result = apply_staged_sync_observing(incoming, &receiver.settings, |change| {
            if let LocalChange::Installed(path) = change
                && path.ends_with("/assets/aaa.bin")
            {
                fs::rename(&local, &previous).expect("set aside previous page");
                let replacement =
                    ops::create_node(local.parent().expect("section"), "Plan", NodeKind::Page, None, &receiver.settings).expect("replacement");
                assert_eq!(replacement, local);
            }
        });
        assert!(matches!(result, Err(crate::sync::SyncError::SafetyRefused(_))));
        assert_eq!(fs::read(previous.join("assets/aaa.bin")).expect("installed first"), b"first");
        assert_ne!(node_id(&local), node_id(&previous));
        assert!(!local.join("assets/zzz.bin").exists());
    }
}

#[test]
fn a_newly_installed_page_is_protected_before_its_later_files() {
    use crate::sync::{LocalChange, apply_staged_sync_observing};
    let test = TempDir::new("drive-new-page-guard");
    let (sender, receiver, doc) = prepare_devices(&test, PageFormat::Cmgfm);
    let remote = ops::create_node(&sender.root().join(SOURCE_SECTION), "New", NodeKind::Page, None, &sender.settings).expect("new page");
    fs::write(remote.join("z-later.bin"), b"private").expect("file after index");
    sync(&sender, &doc);
    let incoming = stage(&receiver, &doc);
    let section = receiver.root().join(SOURCE_SECTION);
    let local = section.join("new");
    let previous = test.path().join("previous");
    let result = apply_staged_sync_observing(incoming, &receiver.settings, |change| {
        if let LocalChange::Installed(path) = change
            && path.ends_with("/new/index.md")
        {
            fs::rename(&local, &previous).expect("set aside just-installed page");
            let replacement = ops::create_node(&section, "New", NodeKind::Page, None, &receiver.settings).expect("replacement");
            assert_eq!(replacement, local);
        }
    });
    assert!(matches!(result, Err(crate::sync::SyncError::SafetyRefused(_))));
    assert_eq!(node_id(&previous), node_id(&remote));
    assert_ne!(node_id(&local), node_id(&previous));
    assert!(!local.join("z-later.bin").exists());
}

#[test]
fn an_interrupted_legacy_rename_into_an_unmarked_parent_keeps_the_last_shared_revision() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-retry-unmarked-parent");
        let (sender, receiver, doc) = prepare_devices(&test, format);
        let book = ops::create_notebook(sender.root(), "Archive", Some(format), &sender.settings).expect("archive");
        let section = ops::create_node(&book, "Filed", NodeKind::Section, None, &sender.settings).expect("section");
        let moved = ops::move_node(&sender.root().join(SOURCE_PAGE), &section).expect("move page");
        save_edit(&moved, format, "Update after moving");
        sync(&sender, &doc);

        // Previous releases renamed first and installed the parent metadata
        // afterwards. Reopen that on-disk state with the old checkpoint.
        let destination = receiver.root().join("archive/filed/plan");
        fs::create_dir_all(receiver.root().join("archive/filed")).expect("create the parent directories");
        fs::rename(receiver.root().join(SOURCE_PAGE), &destination).expect("interrupted rename");
        drop(receiver);
        let receiver = open_device(&test, "receiver");
        let report = sync(&receiver, &doc);
        assert!(report.conflicts.is_empty(), "{report:?}");
        assert!(page::load_page(&destination).expect("merged page").body.contains("Update after moving"));
        assert_eq!(page_locations(&receiver), page_locations(&sender));
        assert_eq!(file_hashes(&receiver), file_hashes(&sender));
        assert_no_source(&receiver);
    }
}
