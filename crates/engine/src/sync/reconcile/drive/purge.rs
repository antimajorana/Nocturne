//! Permanent deletion applies only to this device. The previously shared
//! subtree remains in Drive and other devices keep their own copies.
use super::{SyncStage, is_excluded_rel_path, load_checkpoint, make_target_key, relocation, scan_recycled_items, sha256_file};
use crate::EngineError;
use crate::sync::manifest::{SyncManifest, save_manifest};
use crate::sync::{SyncError, SyncProvider, drive_library_key};
use nocturne_store::{Settings, notebook_trash, recycle, tree};
use std::path::Path;

fn failed(error: SyncError) -> EngineError {
    EngineError::BadParam(error.to_string())
}

/// Record an omission only for the specific, previously synced Drive document.
/// Acquire the same lock as sync, including the staged apply interval. The
/// receipt stays recoverable if the local decision cannot be persisted.
pub(crate) fn purge_local_copy(root: &Path, settings: &Settings, notebook: Option<&Path>, receipt: &str) -> Result<(), EngineError> {
    let purge = || match notebook {
        Some(book) => recycle::purge(book, receipt),
        None => notebook_trash::purge(root, receipt),
    };
    let SyncProvider::GoogleDrive { archive_id, library, .. } = SyncProvider::load(settings) else {
        return purge().map_err(Into::into);
    };
    if library != drive_library_key(root) || notebook.is_some_and(|book| book.parent() != Some(root)) {
        return purge().map_err(Into::into);
    }
    if archive_id.len() != 20 || !archive_id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(EngineError::BadParam("Select the Google Drive sync document again before emptying Trash.".into()));
    }
    let _stage = SyncStage::acquire(root).map_err(failed)?;
    let path = settings.path().with_file_name(format!("drive-{archive_id}.json"));
    let key = make_target_key(root, "google-drive", 0, &archive_id);
    let mut previous = load_checkpoint(&path, &key).map_err(failed)?;
    if previous.entries.is_empty() {
        return purge().map_err(Into::into);
    }
    let folder = if let Some(book) = notebook {
        scan_recycled_items(root).into_iter().find_map(|(dir, items)| {
            let item = items.iter().find(|item| item.starts_with(book) && receipt_matches(item, receipt))?;
            matching_folder(item, &dir, &previous)
        })
    } else {
        notebook_trash::notebook_roots(root)?
            .into_iter()
            .find(|book| receipt_matches(book, receipt))
            .and_then(|book| matching_folder(&book, &tree::folder_name(&book), &previous))
    };
    let Some(folder) = folder.filter(|folder| previous.omitted_folders.insert(folder.clone())) else {
        return purge().map_err(Into::into);
    };
    let save = |manifest: &SyncManifest| save_manifest(&path, &key, &manifest.entries, &manifest.page_ids, &manifest.omitted_folders).map_err(failed);
    save(&previous)?;
    if let Err(error) = purge() {
        previous.omitted_folders.remove(&folder);
        save(&previous)?;
        return Err(error.into());
    }
    Ok(())
}

fn receipt_matches(item: &Path, receipt: &str) -> bool {
    item.parent().and_then(Path::file_name).and_then(|name| name.to_str()) == Some(receipt)
}

/// A local folder name alone never authorises skipping an incoming subtree.
/// For a page moved offline, its sole matching ID identifies its last shared
/// location. Legacy pages and folders require an exact saved metadata hash.
fn matching_folder(item: &Path, dir: &str, previous: &SyncManifest) -> Option<String> {
    if is_excluded_rel_path(dir) {
        return None;
    }
    let (index, file) = if let Some((format, file)) = tree::page_file(item) {
        (format!("{dir}/{}", format.file_name()), file)
    } else {
        (format!("{dir}/_node.toml"), item.join("_node.toml"))
    };
    if !std::fs::symlink_metadata(&file).ok()?.is_file() {
        return None;
    }
    if relocation::page_path(&index).is_some()
        && let Some(id) = relocation::read_note_id(&file, &index).ok()?
    {
        let mut matches = previous.page_ids.iter().filter(|(_, other)| *other == &id);
        if let Some((path, _)) = matches.next() {
            return if matches.next().is_none() { relocation::page_path(path).map(str::to_owned) } else { None };
        }
    }
    let old = previous.entries.get(&index)?;
    (sha256_file(&file).ok()?.0 == old.remote_fingerprint).then(|| dir.to_owned())
}

pub(super) fn folder_identity(path: &Path) -> Result<Option<(nocturne_model::NodeKind, String)>, SyncError> {
    use nocturne_model::{NodeKind, kv};
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path).and_then(|file| file.take(relocation::NOTE_ID_PREFIX as u64).read_to_string(&mut text)).map_err(super::io_err)?;
    let mut metadata = kv::parse(&text);
    let kind = metadata.get("kind").and_then(|value| NodeKind::parse(value)).unwrap_or(NodeKind::Section);
    Ok(metadata.remove("id").filter(|id| !id.is_empty()).map(|id| (kind, id)))
}

/// A notebook made under a recently purged name must never absorb the old
/// notebook's private files. Page identity is checked by protected_pages.
pub(super) fn guard_folder_reuse(
    root: &Path,
    dir: &str,
    local: &std::collections::BTreeMap<String, super::LocalEntry>,
    remote: &std::collections::BTreeMap<String, super::Entry>,
) -> Result<(), SyncError> {
    let metadata = format!("{dir}/_node.toml");
    let Some(shared) = remote.get(&metadata) else { return Ok(()) };
    let conflict =
        || super::refused(&format!("A different folder occupies {dir} on this device. Move it to another location before syncing with Drive."));
    let Some(here) = local.get(&metadata) else { return Err(conflict()) };
    if here.sha256 == shared.hash {
        return Ok(());
    }
    let identity = folder_identity(&super::local_path_for(root, &metadata)?)?.ok_or_else(conflict)?;
    if Some(identity) != folder_identity(&shared.path)? {
        return Err(conflict());
    }
    Ok(())
}
