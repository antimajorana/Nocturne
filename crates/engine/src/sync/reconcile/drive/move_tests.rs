use super::super::apply_staged_sync;
use super::{DriveFile, StagedSync, SyncReport, stage_drive_sync};
use crate::{Output, Session};
use nocturne_ink::{Dab, Drawing, Stroke, svg};
use nocturne_model::{NodeKind, PageFormat};
use nocturne_store::{Settings, ops, page, testing::TempDir, tree};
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
fn a_recycled_page_stays_deleted_locally_until_its_remote_subtree_changes() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-recycled-page");
        let (sender, receiver, doc) = prepare_devices(&test, format);
        let original_id = node_id(&sender.root().join(SOURCE_PAGE));
        nocturne_store::recycle::delete(&receiver.root().join("source"), &receiver.root().join(SOURCE_PAGE)).expect("recycle page");
        for _ in 0..2 {
            sync(&receiver, &doc);
            assert_no_source(&receiver);
        }
        let fresh = open_device(&test, "fresh");
        sync(&fresh, &doc);
        assert_eq!(node_id(&fresh.root().join(SOURCE_PAGE)), original_id);
        fs::write(sender.root().join(SOURCE_PAGE).join(ATTACHMENT), b"new remote attachment").expect("edit remote attachment");
        sync(&sender, &doc);
        sync(&receiver, &doc);
        let restored = receiver.root().join(SOURCE_PAGE);
        assert_eq!(node_id(&restored), original_id);
        assert!(page::load_page(&restored).is_ok());
        assert!(page::load_page(&restored.join(SUBPAGE)).is_ok());
        assert_eq!(fs::read(restored.join(ATTACHMENT)).expect("attachment"), b"new remote attachment");
        assert!(sync(&receiver, &doc).conflicts.is_empty());
    }
}

#[test]
fn an_old_recycle_entry_does_not_suppress_a_different_page_at_the_same_path() {
    for format in PageFormat::ALL {
        let test = TempDir::new("drive-recycled-path-reused");
        let (_, receiver, doc) = prepare_devices(&test, format);
        let original = receiver.root().join(SOURCE_PAGE);
        let original_id = node_id(&original);
        nocturne_store::recycle::delete(&receiver.root().join("source"), &original).expect("recycle original page");
        let replacement = ops::create_node(&receiver.root().join(SOURCE_SECTION), "Plan", NodeKind::Page, None, &receiver.settings)
            .expect("create a replacement with the same folder name");
        assert_eq!(replacement, original);
        let replacement_id = node_id(&replacement);
        assert_ne!(replacement_id, original_id);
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
